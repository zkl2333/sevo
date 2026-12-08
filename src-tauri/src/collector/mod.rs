use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::Local;

use crate::models::{
    IngestSourceStatus, IngestState, ProjectMappingRecord, ScanSessionsResult, SyncProjectIdentity,
};
use crate::store::{
    extract_existing_anchor_paths,
    resolve_project_for_paths_with_identities, SevoStore,
};

pub const INTERNAL_RUN_MARKER: &str = "SEVO_EDITOR_INTERNAL_RUN";
const INTERNAL_DIGEST_MARKER: &str = "[SEVO_INTERNAL_DIGEST]";
const SEVO_MANAGED_COMMENT: &str = "<!-- SEVO_MANAGED -->";
const COLD_START_WINDOW_MS: i64 = 14 * 24 * 3600 * 1000;
const SINGLE_SOURCE_BACKFILL_WINDOW_MS: i64 = 30 * 24 * 3600 * 1000;
const MAX_CLUES_PER_SCAN: usize = 30;
const MAX_MEMORY_CLUES_PER_SCAN: usize = 30;
const MAX_TROUBLESHOOTING_SIGNALS_PER_SESSION: usize = 2;
pub const DEFAULT_SESSION_IDLE_SECS: u64 = 900;
const MEMORY_DEDUP_SOURCE: &str = "__memory_dedup__";
const MEMORY_DEDUP_LOCATOR: &str = "__global__";
const MAX_DEDUP_HASHES: usize = 2500;

struct IngestSourceDef {
    id: &'static str,
    category: &'static str,
    label: &'static str,
    description: &'static str,
    location_hint: &'static str,
}

const INGEST_SOURCE_CATALOG: &[IngestSourceDef] = &[
    IngestSourceDef {
        id: "tspace",
        category: "session",
        label: "TSpace 会话记录",
        description: "增量提取 TSpace 本地会话中的用户纠正与排障修复线索",
        location_hint: "~/.canvas-dev-local/data-local/agent_threads",
    },
    IngestSourceDef {
        id: "antigravity",
        category: "session",
        label: "Antigravity 会话日志",
        description: "增量解析 Antigravity 对话转录日志中的用户纠正与排障线索",
        location_hint: "~/.gemini/antigravity-cli/brain",
    },
    IngestSourceDef {
        id: "codex",
        category: "session",
        label: "Codex 终端会话",
        description: "增量读取 Codex CLI 终端会话中的工具报错修复与纠正信号",
        location_hint: "~/.codex/sessions",
    },
    IngestSourceDef {
        id: "claude",
        category: "session",
        label: "Claude Code 会话记录",
        description: "增量读取 Claude Code 本地会话日志中的用户纠正与工具报错修复信号",
        location_hint: "~/.claude/projects",
    },
    IngestSourceDef {
        id: "cursor",
        category: "session",
        label: "Cursor 对话记录",
        description: "只读检索 Cursor 本地会话数据库中的近期对话线索",
        #[cfg(target_os = "macos")]
        location_hint: "~/Library/Application Support/Cursor/User/globalStorage/state.vscdb",
        #[cfg(target_os = "windows")]
        location_hint: "%APPDATA%\\Cursor\\User\\globalStorage\\state.vscdb",
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        location_hint: "~/.config/Cursor/User/globalStorage/state.vscdb",
    },
    IngestSourceDef {
        id: "zcode",
        category: "session",
        label: "ZCode 会话记录",
        description: "只读增量读取 ZCode 本地会话数据库中的用户纠正与工具报错修复线索",
        location_hint: "~/.zcode/cli/db/db.sqlite",
    },
    IngestSourceDef {
        id: "dsh",
        category: "session",
        label: "DeepSeek Harness 会话",
        description: "增量解压读取 DeepSeek Harness (dsh) 本地会话日志中的用户纠正与排障修复线索",
        location_hint: "~/.dsh/sessions",
    },
    IngestSourceDef {
        id: "codex_memory",
        category: "memory",
        label: "Codex 长期记忆",
        description: "按任务分组与章节哈希增量采集 Codex 长期记忆与全局 AGENTS.md 规则",
        location_hint: "~/.codex/memories/MEMORY.md · ~/.codex/AGENTS.md",
    },
    IngestSourceDef {
        id: "tspace_memory",
        category: "memory",
        label: "TSpace 助手记忆",
        description: "采集 TSpace 助手配置中的长期记忆与主题页，自动跳过运行时快照",
        location_hint: "~/.canvas-dev/data/bots/bots.json · ~/.canvas-dev-local/data-local/bots/bots.json",
    },
    IngestSourceDef {
        id: "claude_memory",
        category: "memory",
        label: "Claude Code 记忆与规则",
        description: "增量采集 Claude Code 全局规则、rules 目录与项目记忆文件",
        location_hint: "~/.claude/CLAUDE.md · ~/.claude/rules/*.md",
    },
    IngestSourceDef {
        id: "gemini_memory",
        category: "memory",
        label: "Gemini / Antigravity 全局规则",
        description: "增量采集 Gemini 全局说明与 Antigravity 自定义规则目录",
        location_hint: "~/.gemini/GEMINI.md · ~/.gemini/config/rules/*.md",
    },
    IngestSourceDef {
        id: "opencode_memory",
        category: "memory",
        label: "OpenCode / Pi 全局规则",
        description: "增量采集 OpenCode 与 Pi 代理的全局 AGENTS.md 规则章节",
        location_hint: "~/.config/opencode/AGENTS.md · ~/.pi/agent/AGENTS.md",
    },
    IngestSourceDef {
        id: "zcode_memory",
        category: "memory",
        label: "ZCode 长期记忆与规则",
        description: "增量采集 ZCode 全局 AGENTS.md 与各项目长期记忆卡片",
        location_hint: "~/.zcode/AGENTS.md · ~/.zcode/cli/memories/projects/*/memory/*.md",
    },
    IngestSourceDef {
        id: "cursor_and_repo_rules",
        category: "memory",
        label: "Cursor 个人记忆",
        description: "只读采集 Cursor 全局个人偏好与候选记忆",
        location_hint: "Cursor state.vscdb",
    },
];

pub fn is_known_ingest_source(source_id: &str) -> bool {
    let norm = source_id.trim().to_ascii_lowercase();
    INGEST_SOURCE_CATALOG.iter().any(|def| def.id == norm)
}


mod note_evidence;
mod signal_extract;
mod sessions_cli;
mod sessions_ide;
mod memory_diff;
mod memory_sources;
#[cfg(test)]
mod tests;

pub use signal_extract::clean_user_message;
pub(crate) use signal_extract::is_task_delegation_or_spec_prompt;
use memory_diff::CrossSourceDedup;
use memory_sources::{
    scan_claude_memory, scan_codex_memory, scan_cursor_and_repo_rules, scan_gemini_memory,
    scan_opencode_memory, scan_tspace_memory, scan_zcode_memory,
};
use sessions_cli::{scan_claude, scan_codex, scan_dsh};
use sessions_ide::{scan_antigravity, scan_cursor, scan_tspace, scan_zcode};
pub use memory_diff::{
    compute_cross_source_hash, contains_managed_or_internal_marker, is_pointer_only_markdown,
    normalize_section_text, sha256_hex, split_markdown_sections, strip_html_comments,
    strip_yaml_frontmatter, FrontmatterMeta, MarkdownSection,
};

#[derive(Debug, Clone, Default)]
pub struct CollectorRoots {
    pub tspace_root: Option<PathBuf>,
    pub antigravity_root: Option<PathBuf>,
    pub codex_root: Option<PathBuf>,
    pub cursor_root: Option<PathBuf>,
    pub claude_root: Option<PathBuf>,
    pub gemini_root: Option<PathBuf>,
    pub opencode_root: Option<PathBuf>,
    pub pi_root: Option<PathBuf>,
    pub zcode_root: Option<PathBuf>,
    pub dsh_root: Option<PathBuf>,
}

impl CollectorRoots {
    pub fn from_env() -> Self {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok()
            .map(PathBuf::from);

        let tspace_root = home.as_ref().map(|h| {
            let candidates = [
                h.join(".canvas-dev-local").join("data-local"),
                h.join(".canvas-dev").join("data"),
            ];
            candidates
                .iter()
                .find(|p| p.join("agent_threads").is_dir() || p.join("bots").join("bots.json").is_file())
                .or_else(|| candidates.iter().find(|p| p.is_dir()))
                .cloned()
                .unwrap_or_else(|| {
                    if cfg!(windows) {
                        candidates[0].clone()
                    } else {
                        candidates[1].clone()
                    }
                })
        });

        #[cfg(target_os = "macos")]
        let cursor_root = home.as_ref().map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("Cursor")
                .join("User")
        });

        #[cfg(target_os = "windows")]
        let cursor_root = std::env::var("APPDATA")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("AppData").join("Roaming")))
            .map(|a| a.join("Cursor").join("User"));

        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        let cursor_root = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".config")))
            .map(|c| c.join("Cursor").join("User"));

        Self {
            tspace_root,
            antigravity_root: home
                .as_ref()
                .map(|h| h.join(".gemini").join("antigravity-cli")),
            codex_root: home.as_ref().map(|h| h.join(".codex")),
            cursor_root,
            claude_root: home.as_ref().map(|h| h.join(".claude")),
            gemini_root: home.as_ref().map(|h| h.join(".gemini")),
            opencode_root: home
                .as_ref()
                .map(|h| h.join(".config").join("opencode")),
            pi_root: home.as_ref().map(|h| h.join(".pi")),
            zcode_root: home.as_ref().map(|h| h.join(".zcode")),
            dsh_root: home.as_ref().map(|h| h.join(".dsh")),
        }
    }
}

fn detect_ingest_source(source_id: &str, roots: &CollectorRoots) -> bool {
    match source_id {
        "tspace" => roots
            .tspace_root
            .as_ref()
            .map(|r| r.join("agent_threads").is_dir())
            .unwrap_or(false),
        "antigravity" => roots
            .antigravity_root
            .as_ref()
            .map(|r| r.join("brain").is_dir())
            .unwrap_or(false),
        "codex" => roots
            .codex_root
            .as_ref()
            .map(|r| r.join("sessions").is_dir())
            .unwrap_or(false),
        "claude" => roots
            .claude_root
            .as_ref()
            .map(|r| r.join("projects").is_dir())
            .unwrap_or(false),
        "cursor" => roots
            .cursor_root
            .as_ref()
            .map(|r| r.join("globalStorage").join("state.vscdb").is_file())
            .unwrap_or(false),
        "zcode" => roots
            .zcode_root
            .as_ref()
            .map(|r| r.join("cli").join("db").join("db.sqlite").is_file())
            .unwrap_or(false),
        "dsh" => roots
            .dsh_root
            .as_ref()
            .map(|r| r.join("sessions").is_dir())
            .unwrap_or(false),
        "codex_memory" => roots
            .codex_root
            .as_ref()
            .map(|r| r.join("memories").join("MEMORY.md").is_file() || r.join("AGENTS.md").is_file())
            .unwrap_or(false),
        "tspace_memory" => roots
            .tspace_root
            .as_ref()
            .map(|r| r.join("bots").join("bots.json").is_file())
            .unwrap_or(false),
        "claude_memory" => roots
            .claude_root
            .as_ref()
            .map(|r| {
                r.join("CLAUDE.md").is_file()
                    || r.join("rules").is_dir()
                    || r.join("projects").is_dir()
            })
            .unwrap_or(false),
        "gemini_memory" => roots
            .gemini_root
            .as_ref()
            .map(|r| r.join("GEMINI.md").is_file() || r.join("config").join("rules").is_dir())
            .unwrap_or(false),
        "opencode_memory" => {
            roots
                .opencode_root
                .as_ref()
                .map(|r| r.join("AGENTS.md").is_file())
                .unwrap_or(false)
                || roots
                    .pi_root
                    .as_ref()
                    .map(|r| r.join("agent").join("AGENTS.md").is_file())
                    .unwrap_or(false)
        }
        "zcode_memory" => roots
            .zcode_root
            .as_ref()
            .map(|r| {
                r.join("AGENTS.md").is_file()
                    || r.join("cli").join("memories").join("projects").is_dir()
            })
            .unwrap_or(false),
        "cursor_and_repo_rules" => roots
            .cursor_root
            .as_ref()
            .map(|r| r.join("globalStorage").join("state.vscdb").is_file())
            .unwrap_or(false),
        _ => false,
    }
}

fn format_platform_location_hint(raw: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        raw.split(" · ")
            .map(|seg| {
                let s = seg.trim();
                if let Some(rest) = s.strip_prefix("~/") {
                    format!("%USERPROFILE%\\{}", rest.replace('/', "\\"))
                } else {
                    s.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
    #[cfg(not(target_os = "windows"))]
    {
        raw.to_string()
    }
}

pub fn build_ingest_state(store: &SevoStore, roots: &CollectorRoots) -> Result<IngestState, String> {
    let disabled = store.get_disabled_ingest_sources()?;
    let counts = store.count_clues_by_source()?;
    let last_scanned_at = store.get_last_ingest_scanned_at()?;

    let sources = INGEST_SOURCE_CATALOG
        .iter()
        .map(|def| IngestSourceStatus {
            id: def.id.to_string(),
            category: def.category.to_string(),
            label: def.label.to_string(),
            description: def.description.to_string(),
            location_hint: format_platform_location_hint(def.location_hint),
            detected: detect_ingest_source(def.id, roots),
            enabled: !disabled.contains(def.id),
            captured_count: counts.get(def.id).copied().unwrap_or(0),
        })
        .collect();

    Ok(IngestState {
        last_scanned_at,
        sources,
    })
}

pub fn toggle_ingest_source_with_roots(
    store: &SevoStore,
    roots: &CollectorRoots,
    source_id: &str,
    enabled: bool,
) -> Result<IngestState, String> {
    store.set_ingest_source_enabled(source_id, enabled)?;
    build_ingest_state(store, roots)
}


pub fn scan_sessions(
    data_dir: &Path,
    sources: Option<&[String]>,
) -> Result<ScanSessionsResult, String> {
    scan_sessions_with_options(data_dir, sources, 0)
}

pub fn scan_sessions_with_options(
    data_dir: &Path,
    sources: Option<&[String]>,
    idle_min_secs: u64,
) -> Result<ScanSessionsResult, String> {
    let store = SevoStore::open(data_dir.to_path_buf())?;
    let roots = CollectorRoots::from_env();
    let now_ms = Local::now().timestamp_millis();
    scan_sessions_with_roots_and_options(&store, &roots, sources, now_ms, idle_min_secs)
}

pub fn scan_sessions_with_roots(
    store: &SevoStore,
    roots: &CollectorRoots,
    sources: Option<&[String]>,
    now_ms: i64,
) -> Result<ScanSessionsResult, String> {
    scan_sessions_with_roots_and_options(store, roots, sources, now_ms, 0)
}

pub fn scan_sessions_with_roots_and_options(
    store: &SevoStore,
    roots: &CollectorRoots,
    sources: Option<&[String]>,
    now_ms: i64,
    idle_min_secs: u64,
) -> Result<ScanSessionsResult, String> {
    let disabled = store.get_disabled_ingest_sources().unwrap_or_default();
    let selected: HashSet<String> = match sources {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => INGEST_SOURCE_CATALOG
            .iter()
            .map(|d| d.id)
            .filter(|id| !disabled.contains(*id))
            .map(String::from)
            .collect(),
    };

    // Order: native richer session sources first (antigravity, codex, cursor, zcode), then tspace so cross-source dedup prefers native details
    let mappings = store.list_project_mapping_records().unwrap_or_default();
    let explicit_targeted = sources.is_some_and(|list| !list.is_empty());
    let existing_clue_counts = if explicit_targeted {
        store.count_clues_by_source().unwrap_or_default()
    } else {
        HashMap::new()
    };
    let ordered_session_sources = [
        "antigravity",
        "codex",
        "claude",
        "cursor",
        "zcode",
        "dsh",
        "tspace",
    ];
    let ordered_memory_sources = [
        "codex_memory",
        "tspace_memory",
        "claude_memory",
        "gemini_memory",
        "opencode_memory",
        "zcode_memory",
        "cursor_and_repo_rules",
    ];
    let mut stats = Vec::new();
    let mut session_budget = MAX_CLUES_PER_SCAN;
    let mut memory_budget = MAX_MEMORY_CLUES_PER_SCAN;
    let mut total_added = 0usize;

    for src in ordered_session_sources {
        if !selected.contains(src) {
            continue;
        }
        let allow_zero_backfill =
            explicit_targeted && existing_clue_counts.get(src).copied().unwrap_or(0) == 0;
        let stat = match src {
            "antigravity" => scan_antigravity(
                store,
                &mappings,
                roots.antigravity_root.as_deref(),
                now_ms,
                idle_min_secs,
                &mut session_budget,
            ),
            "codex" => scan_codex(
                store,
                &mappings,
                roots.codex_root.as_deref(),
                now_ms,
                allow_zero_backfill,
                idle_min_secs,
                &mut session_budget,
            ),
            "claude" => scan_claude(
                store,
                &mappings,
                roots.claude_root.as_deref(),
                now_ms,
                idle_min_secs,
                &mut session_budget,
            ),
            "cursor" => scan_cursor(
                store,
                &mappings,
                roots.cursor_root.as_deref(),
                now_ms,
                allow_zero_backfill,
                idle_min_secs,
                &mut session_budget,
            ),
            "zcode" => scan_zcode(
                store,
                &mappings,
                roots.zcode_root.as_deref(),
                now_ms,
                allow_zero_backfill,
                idle_min_secs,
                &mut session_budget,
            ),
            "dsh" => scan_dsh(
                store,
                &mappings,
                roots.dsh_root.as_deref(),
                now_ms,
                allow_zero_backfill,
                idle_min_secs,
                &mut session_budget,
            ),
            "tspace" => scan_tspace(
                store,
                &mappings,
                roots.tspace_root.as_deref(),
                now_ms,
                idle_min_secs,
                &mut session_budget,
            ),
            _ => continue,
        };
        total_added += stat.added_clues;
        stats.push(stat);
    }

    let any_memory_selected = ordered_memory_sources.iter().any(|s| selected.contains(*s));
    if any_memory_selected {
        let mut dedup = CrossSourceDedup::load(store);
        for src in ordered_memory_sources {
            if !selected.contains(src) {
                continue;
            }
            let allow_zero_backfill = explicit_targeted
                && selected.len() == 1
                && existing_clue_counts.get(src).copied().unwrap_or(0) == 0;
            let stat = match src {
                "codex_memory" => scan_codex_memory(
                    store,
                    &mappings,
                    roots.codex_root.as_deref(),
                    now_ms,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "tspace_memory" => scan_tspace_memory(
                    store,
                    &mappings,
                    roots.tspace_root.as_deref(),
                    now_ms,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "claude_memory" => scan_claude_memory(
                    store,
                    &mappings,
                    roots.claude_root.as_deref(),
                    now_ms,
                    allow_zero_backfill,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "gemini_memory" => scan_gemini_memory(
                    store,
                    &mappings,
                    roots.gemini_root.as_deref(),
                    now_ms,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "opencode_memory" => scan_opencode_memory(
                    store,
                    &mappings,
                    roots.opencode_root.as_deref(),
                    roots.pi_root.as_deref(),
                    now_ms,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "zcode_memory" => scan_zcode_memory(
                    store,
                    &mappings,
                    roots.zcode_root.as_deref(),
                    now_ms,
                    allow_zero_backfill,
                    &mut memory_budget,
                    &mut dedup,
                ),
                "cursor_and_repo_rules" => scan_cursor_and_repo_rules(
                    store,
                    roots.cursor_root.as_deref(),
                    now_ms,
                    &mut memory_budget,
                    &mut dedup,
                ),
                _ => continue,
            };
            total_added += stat.added_clues;
            stats.push(stat);
        }
        dedup.save(store);
    }

    let pending_clue_count = store
        .list_clues(Some("pending"))
        .map(|v| v.len())
        .unwrap_or(0);
    let scanned_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let _ = store.set_last_ingest_scanned_at(&scanned_at);
    if total_added > 0 {
        let _ = store.refresh_rsi_diagnostics();
    }

    Ok(ScanSessionsResult {
        total_added,
        pending_clue_count,
        sources: stats,
        scanned_at,
    })
}

// ==================== Public Helpers ====================

pub fn classify_project_with_context(
    mappings: &[ProjectMappingRecord],
    identities: &[SyncProjectIdentity],
    anchor_paths: &[String],
    project_path: Option<&str>,
) -> String {
    let mut candidates = extract_existing_anchor_paths(anchor_paths, project_path);
    if let Some(raw) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(raw.to_string());
    }
    resolve_project_for_paths_with_identities(mappings, identities, &candidates)
}

pub fn classify_project_with_mappings(
    mappings: &[ProjectMappingRecord],
    anchor_paths: &[String],
    project_path: Option<&str>,
) -> String {
    classify_project_with_context(mappings, &[], anchor_paths, project_path)
}

fn classify_project_for_store(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    anchor_paths: &[String],
    project_path: Option<&str>,
) -> String {
    let identities = store.list_project_identities().unwrap_or_default();
    classify_project_with_context(mappings, &identities, anchor_paths, project_path)
}

pub fn classify_project(project_path: Option<&str>) -> String {
    classify_project_with_mappings(&[], &[], project_path)
}

pub fn is_internal_run_text(text: &str) -> bool {
    text.contains(INTERNAL_RUN_MARKER) || text.contains(INTERNAL_DIGEST_MARKER)
}

fn is_ignored_internal_project_path(project_path: Option<&str>) -> bool {
    let Some(raw) = project_path else {
        return false;
    };
    let lower = raw.replace('\\', "/").to_ascii_lowercase();
    lower.contains("delegation_artifacts")
        || lower.contains("/.sevo/temp")
        || lower.contains("/sevo-curator-")
        || lower.contains("/.gemini/antigravity-cli/brain/")
}

