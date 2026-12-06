use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use rusqlite::{params, types::ValueRef, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::models::{
    IngestSourceStatus, IngestState, ProjectMappingRecord, ScanSessionsResult, ScanSourceStat,
    SourceCursor, SyncProjectIdentity,
};
use crate::store::{
    extract_existing_anchor_paths, normalize_dir_path,
    resolve_project_for_paths_with_identities, truncate_chars, SevoStore,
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

const CORRECTION_KEYWORDS: &[&str] = &[
    "不对",
    "错了",
    "搞混",
    "不是这个",
    "别再",
    "不要用",
    "应该是",
    "写反了",
    "漏了",
    "别用",
    "不是这样",
    "改回",
    "弄错了",
    "搞错了",
];

const DIRECTIVE_ZH_KEYWORDS: &[&str] = &[
    "统一",
    "禁止",
    "严禁",
    "一律",
    "默认",
    "优先",
    "以后",
    "永远",
    "避免",
    "不要",
    "不再",
    "必须",
    "记住",
    "约定",
    "原则",
    "红线",
    "看不懂",
    "不方便",
];

const DIRECTIVE_EN_KEYWORDS: &[&str] = &[
    "always",
    "never",
    "prefer",
    "must not",
    "instead of",
    "convention",
];

const QUESTION_RULE_EXEMPT_MARKERS: &[&str] = &[
    "不对",
    "错了",
    "搞混",
    "不是这个",
    "别再",
    "不要用",
    "写反了",
    "漏了",
    "别用",
    "不是这样",
    "改回",
    "弄错了",
    "搞错了",
    "禁止",
    "严禁",
    "不要",
    "不再",
    "避免",
    "统一",
    "一律",
    "必须",
    "永远",
    "记住",
    "约定",
    "原则",
    "红线",
];

const QUESTION_RULE_EXEMPT_EN_MARKERS: &[&str] =
    &["never", "must not", "don't", "do not", "avoid"];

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

#[derive(Debug, Clone)]
enum TurnEvent {
    User { text: String },
    Assistant { text: String },
    ToolError { tool: String, detail: String },
    ToolOk,
}

#[derive(Debug, Clone)]
struct ExtractedSignal {
    signal_kind: &'static str,
    title: String,
    summary: String,
    anchors: Vec<String>,
    snippet: String,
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

fn file_mtime_and_size(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    let size = meta.len() as i64;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Some((mtime_ms, size))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn decode_file_uri(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if let Some(rest) = trimmed.strip_prefix("file://") {
        rest
    } else {
        return Some(trimmed.to_string());
    };
    let decoded = percent_decode(stripped);
    let cleaned = if decoded.len() >= 3
        && decoded.starts_with('/')
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    if cfg!(windows) {
        Some(cleaned.replace('/', "\\"))
    } else {
        Some(cleaned.to_string())
    }
}

fn path_to_sqlite_ro_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    let mut encoded = String::with_capacity(raw.len() + 32);
    encoded.push_str("file:///");
    let trimmed = raw.trim_start_matches('/');
    for &b in trimmed.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(b as char);
            }
            _ => {
                encoded.push_str(&format!("%{:02X}", b));
            }
        }
    }
    encoded.push_str("?mode=ro&immutable=0");
    encoded
}

fn open_sqlite_readonly(path: &Path) -> Result<Connection, String> {
    let uri = path_to_sqlite_ro_uri(path);
    let conn = Connection::open_with_flags(
        &uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("只读打开 SQLite 失败 ({}): {e}", path.display()))?;
    let _ = conn.execute_batch("PRAGMA busy_timeout = 3000; PRAGMA query_only = ON;");
    Ok(conn)
}

fn strip_tag_blocks(input: &str, open_prefix: &str, close_tag: &str) -> String {
    let mut cur = input.to_string();
    loop {
        let Some(start) = cur.find(open_prefix) else {
            break;
        };
        if let Some(end_rel) = cur[start..].find(close_tag) {
            let end = start + end_rel + close_tag.len();
            cur.replace_range(start..end, "\n");
        } else {
            break;
        }
    }
    cur
}

pub fn clean_user_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Pure system/platform injected messages must be dropped completely
    for prefix in [
        "<SYSTEM_MESSAGE>",
        "[TSpace 子任务通知]",
        "[子任务通知]",
        "[子任务回传]",
        "<task-notification>",
        "<command-message>",
    ] {
        if trimmed.starts_with(prefix) {
            return None;
        }
    }
    if is_internal_run_text(trimmed) {
        return None;
    }

    let mut text = strip_tag_blocks(trimmed, "<tspace-mode", "</tspace-mode>");
    text = strip_tag_blocks(&text, "<SYSTEM_MESSAGE>", "</SYSTEM_MESSAGE>");
    text = strip_tag_blocks(&text, "<system-reminder>", "</system-reminder>");
    text = strip_tag_blocks(&text, "<environment_context>", "</environment_context>");
    text = strip_tag_blocks(&text, "<ADDITIONAL_METADATA>", "</ADDITIONAL_METADATA>");
    text = strip_tag_blocks(&text, "<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>");

    // Strip outer <USER_REQUEST> / </USER_REQUEST> wrapper tags while preserving user text inside
    let inner = text.trim();
    let inner = inner
        .strip_prefix("<USER_REQUEST>")
        .unwrap_or(inner)
        .trim_start();
    let inner = inner
        .strip_suffix("</USER_REQUEST>")
        .unwrap_or(inner)
        .trim();
    text = inner.to_string();

    if let Some(idx) = text.find("[TSpace 委派约定]") {
        text.truncate(idx);
        let after_trunc = text.trim();
        if let Some(stripped) = after_trunc.strip_suffix("</USER_REQUEST>") {
            text = stripped.trim().to_string();
        }
    }

    let clean = text.trim();
    if clean.chars().count() < 4 {
        return None;
    }
    // Skip pure notification lines that still got wrapped
    if clean.starts_with("[TSpace 子任务通知]") || clean.starts_with("<SYSTEM_MESSAGE>") {
        return None;
    }
    Some(clean.to_string())
}

fn is_session_still_active(now_ms: i64, session_mtime_ms: i64, idle_min_secs: u64) -> bool {
    if idle_min_secs == 0 {
        return false;
    }
    let idle_ms = (idle_min_secs as i64).saturating_mul(1_000);
    now_ms.saturating_sub(session_mtime_ms) < idle_ms
}

fn contains_ascii_phrase_boundary(haystack_lower: &str, phrase_lower: &str) -> bool {
    if phrase_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let p_len = phrase_lower.len();
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(phrase_lower) {
        let idx = start + rel;
        let end = idx + p_len;
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn strip_prompt_line_decorations(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let before = s;
        s = s.trim_start_matches(['#', '*', '-', '>', ' ']).trim_start();
        let digit_len = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_len > 0 {
            let after_digits = &s[digit_len..];
            if let Some(rest) = after_digits
                .strip_prefix('.')
                .or_else(|| after_digits.strip_prefix(')'))
                .or_else(|| after_digits.strip_prefix("、"))
            {
                s = rest.trim_start();
            }
        }
        if s == before {
            break;
        }
    }
    s.to_string()
}

pub(crate) fn is_task_delegation_or_spec_prompt(trimmed: &str) -> bool {
    let char_len = trimmed.chars().count();
    let raw_first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let stripped_raw_first = strip_prompt_line_decorations(raw_first_line);
    let first_line = first_meaningful_line(trimmed);
    let stripped_first_line = strip_prompt_line_decorations(&first_line);

    const FIRST_LINE_PREFIXES: &[&str] = &[
        "任务：",
        "任务:",
        "任务目标：",
        "任务目标:",
        "任务目标",
        "子任务：",
        "子任务:",
        "返工修改意见",
        "复审修改意见",
        "允许修改的文件范围",
        "[TSpace ",
        "【选择】",
        "【表单】",
        "【草稿",
        "Implementation Spec",
    ];
    if FIRST_LINE_PREFIXES.iter().any(|prefix| {
        stripped_raw_first.starts_with(prefix) || stripped_first_line.starts_with(prefix)
    }) || raw_first_line.starts_with("# Sevo v")
        || first_line.starts_with("# Sevo v")
        || stripped_raw_first.starts_with("Sevo v")
        || stripped_first_line.starts_with("Sevo v")
    {
        return true;
    }

    if stripped_raw_first.starts_with("请修复") || stripped_first_line.starts_with("请修复") {
        const REVIEW_SCOPE_MARKERS: &[&str] = &[
            "复审",
            "P0",
            "P1",
            "P2",
            "仅改动",
            "只改",
            "仅需改动",
            "文件范围",
        ];
        if REVIEW_SCOPE_MARKERS
            .iter()
            .any(|marker| trimmed.contains(marker))
        {
            return true;
        }
    }

    const STRUCTURED_SPEC_MARKERS: &[&str] = &[
        "## 验收标准",
        "## 任务：",
        "## 核心架构目标",
        "# 任务目标：",
        "## 允许修改的文件范围",
        "[TSpace 委派约定]",
        "[TSpace 子任务通知]",
        "## Verification Commands",
        "## Required Unit Tests",
        "## Context & Goal",
        "## Detailed Changes",
    ];
    if STRUCTURED_SPEC_MARKERS
        .iter()
        .any(|marker| trimmed.contains(marker))
    {
        return true;
    }

    if char_len > 120
        && (stripped_first_line.ends_with("规格说明")
            || stripped_first_line.ends_with("实施方案")
            || stripped_first_line.ends_with("任务清单"))
    {
        return true;
    }

    false
}

fn is_high_signal_user_directive(cleaned_user_text: &str) -> bool {
    let trimmed = cleaned_user_text.trim();
    let char_len = trimmed.chars().count();
    if char_len < 4 {
        return false;
    }
    if is_task_delegation_or_spec_prompt(trimmed) {
        return false;
    }

    // Filter out short pure consultation questions (< 25 chars ending with ?/？/吗/呢 without negation/rule words)
    let ends_like_question = trimmed.ends_with('?')
        || trimmed.ends_with('？')
        || trimmed.ends_with('吗')
        || trimmed.ends_with('呢');
    if char_len < 25 && ends_like_question {
        let lower_full = trimmed.to_ascii_lowercase();
        let has_rule_or_negation = QUESTION_RULE_EXEMPT_MARKERS
            .iter()
            .any(|kw| trimmed.contains(kw))
            || QUESTION_RULE_EXEMPT_EN_MARKERS
                .iter()
                .any(|kw| contains_ascii_phrase_boundary(&lower_full, kw));
        if !has_rule_or_negation {
            return false;
        }
    }

    let head: String = if char_len > 1500 {
        trimmed.chars().take(160).collect()
    } else {
        trimmed.chars().take(360).collect()
    };
    if CORRECTION_KEYWORDS.iter().any(|kw| head.contains(kw))
        || DIRECTIVE_ZH_KEYWORDS.iter().any(|kw| head.contains(kw))
    {
        return true;
    }
    let head_lower = head.to_ascii_lowercase();
    DIRECTIVE_EN_KEYWORDS
        .iter()
        .any(|kw| contains_ascii_phrase_boundary(&head_lower, kw))
}

fn first_meaningful_line(text: &str) -> String {
    for line in text.lines() {
        let t = line.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim();
        if t.chars().count() >= 4 {
            return t.to_string();
        }
    }
    text.trim().to_string()
}

fn looks_like_anchor_token(token: &str) -> bool {
    let clean = token
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '。' | '，' | '；'));
    if clean.len() < 3 || clean.len() > 160 || clean.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return false;
    }
    // Path with slash/backslash
    if (clean.contains('/') || clean.contains('\\')) && !lower.starts_with("http/") {
        return clean.chars().any(|c| c.is_ascii_alphanumeric());
    }
    // Code/doc file name
    const EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".vue", ".py", ".go", ".java", ".json", ".toml",
        ".md", ".sql", ".yaml", ".yml", ".sh", ".ps1", ".vscdb", ".jsonl",
    ];
    if EXTS.iter().any(|ext| lower.ends_with(ext)) {
        return true;
    }
    // Identifier / error code / index pattern with underscore or wildcard
    if (clean.contains('_') || clean.contains('*'))
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '*'))
    {
        return true;
    }
    false
}

fn extract_anchors_from_texts(texts: &[&str]) -> Vec<String> {
    let mut anchors: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_anchor = |raw: &str| {
        if anchors.len() >= 8 {
            return;
        }
        // 先拆解 Markdown 链接 `[label](file:///path#L10)`，保留真实本地路径以便后续项目归类
        let unwrapped = if let Some(idx) = raw.find("](") {
            let after = &raw[idx + 2..];
            let target = after.find(')').map(|c| &after[..c]).unwrap_or(after);
            decode_file_uri(target).unwrap_or_else(|| target.to_string())
        } else if raw.starts_with("file://") {
            decode_file_uri(raw).unwrap_or_else(|| raw.to_string())
        } else {
            raw.to_string()
        };
        let clean = unwrapped
            .trim()
            .trim_matches(|c| {
                matches!(
                    c,
                    '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '。' | '，' | '；'
                )
            });
        if clean.len() >= 3 && clean.len() <= 220 && seen.insert(clean.to_string()) {
            anchors.push(clean.to_string());
        }
    };

    for text in texts {
        // 1. Backtick-quoted spans
        let mut rest = *text;
        while let Some(start) = rest.find('`') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('`') else {
                break;
            };
            let span = after[..end].trim();
            if !span.contains('\n') && looks_like_anchor_token(span) {
                push_anchor(span);
            }
            rest = &after[end + 1..];
        }

        // 2. Whitespace-delimited path or markdown-link tokens
        for word in text.split_whitespace() {
            if word.contains("](")
                || (looks_like_anchor_token(word)
                    && (word.contains('/')
                        || word.contains('\\')
                        || word.contains(".rs")
                        || word.contains(".ts")
                        || word.contains(".py")
                        || word.contains(".vue")
                        || word.contains(".json")))
            {
                push_anchor(word);
            }
        }
    }

    anchors
}

fn has_nonzero_exit_code(text: &str) -> bool {
    for marker in [
        "Command exited with code ",
        "Process exited with code ",
        "exited with status ",
        "Exit code:",
        "exit code:",
        "exit code ",
        "exit status ",
        "\"exit_code\":",
        "\"exitCode\":",
    ] {
        for (idx, _) in text.match_indices(marker) {
            let rest = text[idx + marker.len()..].trim_start();
            let (neg, num_part) = if let Some(after) = rest.strip_prefix('-') {
                (true, after)
            } else {
                (false, rest)
            };
            let digits: String = num_part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(code) = digits.parse::<i32>() {
                let signed = if neg { -code } else { code };
                if signed != 0 {
                    return true;
                }
            }
        }
    }
    false
}

fn is_routine_probe_miss_error(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    [
        "no such file",
        "file does not exist",
        "cannot find the path",
        "target content not found",
        "failed to find target",
    ]
    .iter()
    .any(|pat| lower.contains(pat))
}

fn is_unfinished_progress_reply(clean_reply: &str) -> bool {
    const PROGRESS_PHRASES: &[&str] = &[
        "正在跑",
        "正在运行",
        "先跑一下",
        "等待执行",
        "等待结果",
        "等待完成",
        "后台运行",
        "正在显式暂存",
        "正在暂存",
        "正在提交",
        "开始读取",
        "我先查看",
        "接下来检查",
        "马上排查",
        "稍后汇报",
        "waiting for ",
        "i will inspect",
        "let me check",
        "let me run",
    ];
    let char_count = clean_reply.chars().count();
    let head_lower: String = clean_reply.chars().take(80).collect::<String>().to_ascii_lowercase();
    let tail_lower: String = if char_count > 80 {
        clean_reply
            .chars()
            .skip(char_count - 80)
            .collect::<String>()
            .to_ascii_lowercase()
    } else {
        clean_reply.to_ascii_lowercase()
    };

    let has_progress_phrase = PROGRESS_PHRASES
        .iter()
        .any(|kw| head_lower.contains(kw) || tail_lower.contains(kw));
    if !has_progress_phrase {
        return false;
    }
    if char_count > 240 {
        return false;
    }

    let lower = clean_reply.to_ascii_lowercase();
    let tail_has_progress = PROGRESS_PHRASES.iter().any(|kw| tail_lower.contains(kw));
    let has_substantive_summary = char_count >= 120
        && !tail_has_progress
        && [
            "根因",
            "原因在于",
            "原因是",
            "root cause",
            "已修复并验证",
            "全部通过",
        ]
        .iter()
        .any(|kw| lower.contains(kw));

    !has_substantive_summary
}

fn is_pure_status_or_commit_report(clean_reply: &str) -> bool {
    let lower = clean_reply.to_ascii_lowercase();
    const CAUSE_OR_MECHANISM_MARKERS: &[&str] = &[
        "根因",
        "原因",
        "因为",
        "由于",
        "导致",
        "改为",
        "改成",
        "换成",
        "补齐",
        "补充",
        "缺少",
        "冲突",
        "失效",
        "拦截",
        "修复了",
        "root cause",
        "because",
        "caused by",
        "due to",
        "fixed by",
        "changed to",
        "instead of",
        "missing",
    ];
    if CAUSE_OR_MECHANISM_MARKERS
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return false;
    }

    const REPORT_MARKERS: &[&str] = &[
        "passed cleanly",
        "all tests passed",
        "tests passed",
        "test result: ok",
        "测试已全部通过",
        "全部测试通过",
        "测试全部通过",
        "项测试通过",
        "个测试通过",
        "项通过",
        "类型检查通过",
        "构建通过",
        "编译通过",
        "已在 worktree 分支",
        "worktree 分支",
        "已暂存并提交",
        "提交 commit",
        "已提交",
        "committed",
        "commit ",
    ];
    REPORT_MARKERS.iter().any(|kw| lower.contains(kw))
}

fn has_code_identifier_token(text: &str) -> bool {
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '.' | '。' | '，' | '；'
            )
        });
        if token.len() < 5 || token.len() > 100 || !token.is_ascii() {
            continue;
        }
        if token.contains("::") || token.contains('/') || token.contains('\\') {
            return true;
        }
        let lower_tok = token.to_ascii_lowercase();
        if [
            ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".toml", ".yaml", ".yml", ".json",
            ".md", ".sh", ".sql", ".gradle",
        ]
        .iter()
        .any(|ext| lower_tok.ends_with(ext))
        {
            return true;
        }
        if token.contains('_') && token.chars().any(|c| c.is_ascii_alphabetic()) {
            return true;
        }
        // CamelCase / PascalCase identifier (e.g. MutexGuard, SevoStore)
        let upper_count = token.chars().filter(|c| c.is_ascii_uppercase()).count();
        let lower_count = token.chars().filter(|c| c.is_ascii_lowercase()).count();
        if upper_count >= 2
            && lower_count >= 2
            && token.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

fn has_substantive_root_cause_with_anchor(
    clean_reply: &str,
    joined_errors: &str,
    anchors: &[String],
) -> bool {
    if clean_reply.chars().count() < 24 {
        return false;
    }
    let lower = clean_reply.to_ascii_lowercase();
    let has_root_cause_marker = [
        "根因",
        "原因",
        "因为",
        "由于",
        "导致",
        "改为",
        "改成",
        "换成",
        "修复",
        "补充",
        "补齐",
        "缺少",
        "冲突",
        "失效",
        "拦截",
        "配置",
        "开关",
        "范围",
        "机制",
        "边界",
        "root cause",
        "because",
        "caused by",
        "due to",
        "fixed by",
        "changed to",
        "instead of",
        "missing",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !has_root_cause_marker {
        return false;
    }
    !anchors.is_empty()
        || clean_reply.contains('`')
        || has_code_identifier_token(clean_reply)
        || !extract_anchors_from_texts(&[joined_errors]).is_empty()
}

fn extract_signals_from_turns(turns: &[TurnEvent]) -> Vec<ExtractedSignal> {
    extract_signals_from_turns_with_options(turns, true)
}

fn extract_signals_from_turns_with_options(
    turns: &[TurnEvent],
    allow_user_directives: bool,
) -> Vec<ExtractedSignal> {
    let mut signals = Vec::new();
    let mut troubleshooting_candidates: Vec<(usize, usize, ExtractedSignal)> = Vec::new();

    // Split turns into segments bounded by TurnEvent::User
    let mut segments: Vec<(Option<(usize, &str)>, usize, usize)> = Vec::new();
    let mut seg_start = 0usize;
    let mut seg_user: Option<(usize, &str)> = None;
    for (idx, ev) in turns.iter().enumerate() {
        if let TurnEvent::User { text } = ev {
            if idx > seg_start || seg_user.is_some() {
                segments.push((seg_user, seg_start, idx));
            }
            seg_user = Some((idx, text.as_str()));
            seg_start = idx + 1;
        }
    }
    if seg_start < turns.len() || seg_user.is_some() {
        segments.push((seg_user, seg_start, turns.len()));
    }

    for (user_opt, body_start, body_end) in segments {
        let seg_events = &turns[body_start..body_end];

        // 1. User directive extraction (only when allow_user_directives == true)
        if allow_user_directives {
            if let Some((user_idx, user_text)) = user_opt {
                if let Some(cleaned_user) = clean_user_message(user_text) {
                    if is_high_signal_user_directive(&cleaned_user) {
                        let next_assistant = seg_events
                            .iter()
                            .rev()
                            .find_map(|ev| match ev {
                                TurnEvent::Assistant { text } => {
                                    let t = text.trim();
                                    if !t.is_empty() && !is_unfinished_progress_reply(t) {
                                        Some(t.to_string())
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            })
                            .unwrap_or_default();

                        let mut prev_assistant = String::new();
                        for prev in turns[..user_idx].iter().rev() {
                            match prev {
                                TurnEvent::Assistant { text } if !text.trim().is_empty() => {
                                    prev_assistant = truncate_chars(text.trim(), 200);
                                    break;
                                }
                                TurnEvent::User { .. } => break,
                                _ => {}
                            }
                        }

                        let user_line = first_meaningful_line(&cleaned_user);
                        let title = format!("用户纠正：{}", truncate_chars(&user_line, 36));
                        let conclusion_line = if next_assistant.trim().is_empty() {
                            "（待总编结合源码核实）".to_string()
                        } else {
                            truncate_chars(&first_meaningful_line(&next_assistant), 140)
                        };
                        let summary = format!(
                            "用户纠正「{}」；助手结论：{}",
                            truncate_chars(&user_line, 100),
                            conclusion_line
                        );

                        let anchors = extract_anchors_from_texts(&[
                            &cleaned_user,
                            &next_assistant,
                            &prev_assistant,
                        ]);
                        let mut snippet =
                            format!("[用户纠正]\n{}", truncate_chars(&cleaned_user, 450));
                        if !next_assistant.trim().is_empty() {
                            snippet.push_str("\n\n[助手结论]\n");
                            snippet.push_str(&truncate_chars(&next_assistant, 550));
                        }

                        signals.push(ExtractedSignal {
                            signal_kind: "用户纠正",
                            title,
                            summary,
                            anchors,
                            snippet,
                        });
                    }
                }
            }
        }

        // 2. End-of-segment troubleshooting extraction (enabled for ALL sessions, including workers)
        let mut error_cluster: Vec<(String, String)> = Vec::new();
        let mut first_error_pos: Option<usize> = None;
        let mut saw_recovery = false;

        for (rel_idx, ev) in seg_events.iter().enumerate() {
            match ev {
                TurnEvent::ToolError { tool, detail } => {
                    if !is_routine_probe_miss_error(detail) {
                        if first_error_pos.is_none() {
                            first_error_pos = Some(rel_idx);
                        }
                        let short_err = truncate_chars(&first_meaningful_line(detail), 140);
                        error_cluster.push((tool.clone(), short_err));
                    }
                }
                TurnEvent::ToolOk => {
                    if !error_cluster.is_empty() {
                        saw_recovery = true;
                    }
                }
                _ => {}
            }
        }

        if error_cluster.len() >= 2 {
            if let Some(err_start) = first_error_pos {
                let err_lines: Vec<String> = error_cluster
                    .iter()
                    .take(4)
                    .map(|(tool, err)| format!("{tool}: {err}"))
                    .collect();
                let joined_errors = err_lines.join("\n");

                for ev in seg_events[err_start + 1..].iter().rev() {
                    let TurnEvent::Assistant { text } = ev else {
                        continue;
                    };
                    let clean_reply = text.trim();
                    if clean_reply.chars().count() < 24 {
                        continue;
                    }
                    if is_unfinished_progress_reply(clean_reply) {
                        continue;
                    }
                    if is_pure_status_or_commit_report(clean_reply) {
                        continue;
                    }

                    let reply_looks_resolved = saw_recovery
                        || [
                            "修复",
                            "解决",
                            "通过",
                            "原因",
                            "根因",
                            "改成",
                            "改为",
                            "换成",
                            "补齐",
                            "补充",
                            "成功",
                            "恢复",
                            "已处理",
                            "定位",
                            "fixed",
                            "resolved",
                            "passed",
                            "fixed by",
                            "changed to",
                        ]
                        .iter()
                        .any(|kw| clean_reply.to_ascii_lowercase().contains(kw));
                    if !reply_looks_resolved {
                        continue;
                    }

                    let anchors = extract_anchors_from_texts(&[&joined_errors, clean_reply]);
                    if !has_substantive_root_cause_with_anchor(
                        clean_reply,
                        &joined_errors,
                        &anchors,
                    ) {
                        continue;
                    }

                    let reply_head = first_meaningful_line(clean_reply);
                    let title = format!("排障修复：{}", truncate_chars(&reply_head, 36));
                    let summary = format!(
                        "连续 {} 次工具报错后修通：{}",
                        error_cluster.len(),
                        truncate_chars(&reply_head, 160)
                    );
                    let snippet = format!(
                        "[连续报错({}次)]\n{}\n\n[最终修复]\n{}",
                        error_cluster.len(),
                        truncate_chars(&joined_errors, 450),
                        truncate_chars(clean_reply, 600)
                    );

                    let score = error_cluster.len() * 10
                        + anchors.len() * 5
                        + clean_reply.chars().count().min(200) / 20;
                    let sig = ExtractedSignal {
                        signal_kind: "踩坑排障",
                        title,
                        summary,
                        anchors,
                        snippet,
                    };
                    let slot_idx = signals.len() + troubleshooting_candidates.len();
                    troubleshooting_candidates.push((slot_idx, score, sig));
                    break;
                }
            }
        }
    }

    // Deduplicate and cap troubleshooting signals per session to at most MAX_TROUBLESHOOTING_SIGNALS_PER_SESSION (2)
    if !troubleshooting_candidates.is_empty() {
        let mut deduped: Vec<(usize, usize, ExtractedSignal)> = Vec::new();
        for (slot_idx, score, sig) in troubleshooting_candidates {
            let is_dup = deduped.iter().any(|(_, _, existing)| {
                existing.title == sig.title
                    || crate::store::text_highly_similar(&existing.summary, &sig.summary)
            });
            if !is_dup {
                deduped.push((slot_idx, score, sig));
            }
        }
        if deduped.len() > MAX_TROUBLESHOOTING_SIGNALS_PER_SESSION {
            deduped.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            deduped.truncate(MAX_TROUBLESHOOTING_SIGNALS_PER_SESSION);
            deduped.sort_by_key(|item| item.0);
        }
        for (_, _, sig) in deduped {
            signals.push(sig);
        }
    }

    signals
}

fn persist_signals(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    source: &str,
    canonical_thread_id: Option<&str>,
    project_path: Option<&str>,
    signals: Vec<ExtractedSignal>,
    remaining_budget: &mut usize,
) -> usize {
    if is_ignored_internal_project_path(project_path) {
        return 0;
    }
    let injected_note_ids = crate::agent_hub::lookup_injected_notes_for_session(
        store.data_dir(),
        canonical_thread_id,
        project_path,
    );
    let mut added = 0usize;
    for sig in signals {
        if *remaining_budget == 0 {
            break;
        }
        let project = classify_project_for_store(store, mappings, &sig.anchors, project_path);
        let anchors = if sig.anchors.is_empty() {
            vec![format!("source:{source}")]
        } else {
            sig.anchors
        };
        if let Ok(Some(clue)) = store.insert_collected_clue(
            source,
            canonical_thread_id,
            project_path,
            &project,
            sig.signal_kind,
            &sig.title,
            &sig.summary,
            &anchors,
            &sig.snippet,
        ) {
            if !injected_note_ids.is_empty() {
                let _ = store.record_clue_injected_notes(&clue.id, &injected_note_ids);
            }
            added += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
        }
    }
    added
}

// ==================== 1. TSpace Collector ====================

fn load_tspace_delegations(
    root: &Path,
    workspace_paths: &HashMap<String, String>,
) -> HashMap<String, Option<String>> {
    let mut map = HashMap::new();
    let delegations_dir = root.join("delegations");
    let Ok(entries) = fs::read_dir(&delegations_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let task_json = dir.join("task.json");
        let closed_json = dir.join("closed.json");
        if !task_json.is_file() && !closed_json.is_file() {
            continue;
        }
        let session_name = entry.file_name().to_string_lossy().to_string();
        let mut candidate_path: Option<String> = None;
        for meta_path in [&closed_json, &task_json] {
            if let Ok(text) = fs::read_to_string(meta_path) {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    let nested = val.get("delegation");
                    let extract_wt = |obj: &Value| -> Option<String> {
                        obj.get("worktree")
                            .and_then(|v| {
                                v.as_str()
                                    .or_else(|| v.get("path").and_then(|p| p.as_str()))
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    };
                    let extract_str = |obj: &Value, key: &str| -> Option<String> {
                        obj.get(key)
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    };
                    let wt = nested.and_then(extract_wt).or_else(|| extract_wt(&val));
                    let cwd = nested
                        .and_then(|d| extract_str(d, "cwd"))
                        .or_else(|| extract_str(&val, "cwd"));
                    let ws_fallback = nested
                        .and_then(|d| extract_str(d, "workspace_id"))
                        .or_else(|| extract_str(&val, "workspace_id"))
                        .and_then(|wid| workspace_paths.get(&wid).cloned());
                    candidate_path = wt.or(cwd).or(ws_fallback);
                    if candidate_path.is_some() {
                        break;
                    }
                }
            }
        }
        map.insert(session_name, candidate_path);
    }
    map
}

fn load_tspace_bot_sessions(
    root: &Path,
    workspace_paths: &HashMap<String, String>,
) -> (HashSet<String>, HashMap<String, String>) {
    let mut work_sessions = HashSet::new();
    let mut session_paths = HashMap::new();
    let bots_json_path = root.join("bots").join("bots.json");
    let Ok(raw) = fs::read_to_string(&bots_json_path) else {
        return (work_sessions, session_paths);
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return (work_sessions, session_paths);
    };
    let bots = parsed
        .get("bots")
        .and_then(|v| v.as_array())
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();

    for bot in bots {
        let bot_path = bot
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                bot.get("workspace_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "__bot__")
                    .and_then(|wid| workspace_paths.get(wid).cloned())
            });

        if let Some(ws) = bot
            .get("work_session")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            work_sessions.insert(ws.to_string());
            if let Some(ref p) = bot_path {
                session_paths.insert(ws.to_string(), p.clone());
            }
        }

        if let Some(cs) = bot
            .get("current_session")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(ref p) = bot_path {
                session_paths.insert(cs.to_string(), p.clone());
            }
        }

        if let Some(prev_arr) = bot.get("previous_sessions").and_then(|v| v.as_array()) {
            for item in prev_arr {
                let s = item
                    .as_str()
                    .or_else(|| item.get("session").and_then(|v| v.as_str()))
                    .or_else(|| item.get("name").and_then(|v| v.as_str()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let (Some(sess), Some(ref p)) = (s, &bot_path) {
                    session_paths.insert(sess.to_string(), p.clone());
                }
            }
        }
    }

    (work_sessions, session_paths)
}

fn scan_tspace(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "tspace".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 TSpace 本地会话目录".to_string());
        return stat;
    };

    let threads_dir = root.join("agent_threads");
    if !threads_dir.is_dir() {
        stat.skipped_reason = Some("未找到 agent_threads 目录".to_string());
        return stat;
    }

    // Load workspaces map: workspace_id -> project_path
    let mut workspace_paths: HashMap<String, String> = HashMap::new();
    let workspaces_dir = root.join("workspaces");
    if let Ok(entries) = fs::read_dir(&workspaces_dir) {
        for entry in entries.flatten() {
            let ws_json = entry.path().join("workspace.json");
            if let Ok(text) = fs::read_to_string(&ws_json) {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    let ws_id = entry.file_name().to_string_lossy().to_string();
                    if let Some(p) = val
                        .get("project_path")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        workspace_paths.insert(ws_id, p.to_string());
                    }
                }
            }
        }
    }

    let is_cold_start = store.count_source_cursors("tspace").unwrap_or(0) == 0;
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates: Vec<(i64, i64, String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&threads_dir) {
        for entry in entries.flatten() {
            let snap = entry.path().join("snapshot.json");
            if snap.is_file() {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&snap) {
                    let session_name = entry.file_name().to_string_lossy().to_string();
                    candidates.push((mtime_ms, size, session_name, snap));
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let sessions_dir = root.join("sessions");
    let delegation_paths = load_tspace_delegations(root, &workspace_paths);
    let (bot_work_sessions, bot_session_paths) = load_tspace_bot_sessions(root, &workspace_paths);

    for (mtime_ms, size, session_name, snap_path) in candidates {
        let locator = snap_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("tspace", &locator).ok().flatten();

        if let Some(ref cur) = prev_cursor {
            if mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "tspace".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let Ok(raw) = fs::read_to_string(&snap_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        stat.scanned_files += 1;

        let seq = val.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
        let items = val
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let prev_processed = prev_extra
            .get("processed_items")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let start_idx = if cold_skipped || items.len() < prev_processed {
            0
        } else {
            prev_processed
        };

        // Check anti-self-ingestion across first 6 items
        let is_internal = items.iter().take(6).any(|item| {
            item.get("text")
                .and_then(|v| v.as_str())
                .map(is_internal_run_text)
                .unwrap_or(false)
        });

        let mut new_processed = start_idx;
        let mut turns = Vec::new();
        if !is_internal && start_idx < items.len() {
            for (offset, item) in items[start_idx..].iter().enumerate() {
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if status.eq_ignore_ascii_case("running")
                    || status.eq_ignore_ascii_case("in_progress")
                {
                    break;
                }
                new_processed = start_idx + offset + 1;
                match item_type {
                    "userMessage" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            turns.push(TurnEvent::User {
                                text: t.to_string(),
                            });
                        }
                    }
                    "agentMessage" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                turns.push(TurnEvent::Assistant {
                                    text: t.to_string(),
                                });
                            }
                        }
                    }
                    "mcpToolCall" => {
                        let tool = item
                            .get("tool")
                            .and_then(|v| v.as_str())
                            .unwrap_or("tool")
                            .to_string();
                        let err_flag = item
                            .get("error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let failed = err_flag || status.eq_ignore_ascii_case("failed");
                        let result_text = item
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if failed || has_nonzero_exit_code(result_text) {
                            turns.push(TurnEvent::ToolError {
                                tool,
                                detail: result_text.to_string(),
                            });
                        } else if status.eq_ignore_ascii_case("completed") {
                            turns.push(TurnEvent::ToolOk);
                        }
                    }
                    _ => {}
                }
            }
        } else if is_internal {
            new_processed = items.len();
        }

        // Load session metadata for canonical_thread_id & project_path
        let session_meta = fs::read_to_string(sessions_dir.join(format!("{session_name}.json")))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());

        let canonical_thread_id = session_meta
            .as_ref()
            .and_then(|m| m.get("external_id").and_then(|v| v.as_str()))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                val.get("thread_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(&session_name)
            .to_string();

        let is_delegated_worker = delegation_paths.contains_key(&session_name);
        let is_bot_work_session = bot_work_sessions.contains(&session_name);

        let project_path = session_meta
            .as_ref()
            .and_then(|m| {
                m.get("cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        m.get("workspace_id")
                            .and_then(|v| v.as_str())
                            .and_then(|wid| workspace_paths.get(wid).cloned())
                    })
            })
            .or_else(|| {
                delegation_paths
                    .get(&session_name)
                    .and_then(|opt| opt.clone())
            })
            .or_else(|| bot_session_paths.get(&session_name).cloned());

        if !turns.is_empty() {
            let allow_user_directives = !(is_delegated_worker || is_bot_work_session);
            let signals = extract_signals_from_turns_with_options(&turns, allow_user_directives);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "tspace",
                Some(&canonical_thread_id),
                project_path.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "tspace".to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: seq,
            extra_json: json!({
                "processed_items": new_processed,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

// ==================== 2. Antigravity Collector ====================

fn load_antigravity_workspaces(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let db_path = root.join("conversation_summaries.db");
    if !db_path.is_file() {
        return map;
    }
    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT conversation_id, COALESCE(workspace_uris, '') FROM conversation_summaries",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (conv_id, uris_json) = row;
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(&uris_json) {
            if let Some(first) = arr.first() {
                if let Some(local_path) = decode_file_uri(first) {
                    map.insert(conv_id, local_path);
                }
            }
        }
    }
    map
}

fn scan_antigravity(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "antigravity".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Antigravity 本地目录".to_string());
        return stat;
    };

    let brain_dir = root.join("brain");
    if !brain_dir.is_dir() {
        stat.skipped_reason = Some("未找到 brain 日志目录".to_string());
        return stat;
    }

    let workspace_map = load_antigravity_workspaces(root);
    let is_cold_start = store.count_source_cursors("antigravity").unwrap_or(0) == 0;
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates: Vec<(i64, i64, String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&brain_dir) {
        for entry in entries.flatten() {
            let transcript = entry
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            if transcript.is_file() {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&transcript) {
                    let conv_id = entry.file_name().to_string_lossy().to_string();
                    candidates.push((mtime_ms, size, conv_id, transcript));
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, conv_id, transcript_path) in candidates {
        let locator = transcript_path.to_string_lossy().to_string();
        let prev_cursor = store
            .get_source_cursor("antigravity", &locator)
            .ok()
            .flatten();

        if let Some(ref cur) = prev_cursor {
            if mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "antigravity".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut start_offset = prev_cursor
            .as_ref()
            .map(|c| c.byte_offset.max(0) as u64)
            .unwrap_or(0);
        if (size as u64) < start_offset {
            start_offset = 0;
            is_internal = false;
        }

        let Ok(mut file) = File::open(&transcript_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut last_step = prev_cursor.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let mut turns = Vec::new();
        let mut line_buf = String::new();
        let mut parsed_lines = 0usize;

        loop {
            line_buf.clear();
            let n = match reader.read_line(&mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let trimmed = line_buf.trim();
            if trimmed.is_empty() {
                cur_offset += n as u64;
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                // Incomplete trailing line: do not advance past it
                break;
            };
            let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status.eq_ignore_ascii_case("RUNNING") {
                // Stop before running tail line so next scan picks it up when completed
                break;
            }

            cur_offset += n as u64;
            parsed_lines += 1;

            if let Some(step) = val.get("step_index").and_then(|v| v.as_i64()) {
                if step > last_step {
                    last_step = step;
                }
            }

            let content = val.get("content").and_then(|v| v.as_str()).unwrap_or("");
            if start_offset == 0 && parsed_lines <= 6 && is_internal_run_text(content) {
                is_internal = true;
            }
            if is_internal {
                continue;
            }

            let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let source_kind = val.get("source").and_then(|v| v.as_str()).unwrap_or("");
            if msg_type == "SYSTEM_MESSAGE" || source_kind == "SYSTEM" {
                continue;
            }

            match msg_type {
                "USER_INPUT" => {
                    if !content.trim().is_empty() {
                        turns.push(TurnEvent::User {
                            text: content.to_string(),
                        });
                    }
                }
                "PLANNER_RESPONSE" => {
                    if !content.trim().is_empty() {
                        turns.push(TurnEvent::Assistant {
                            text: content.to_string(),
                        });
                    }
                }
                "GENERIC" => {
                    let err_str = val
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    let is_err = status.eq_ignore_ascii_case("ERROR")
                        || !err_str.is_empty()
                        || has_nonzero_exit_code(content);
                    if is_err {
                        let detail = if !err_str.is_empty() {
                            format!("{err_str}\n{content}")
                        } else {
                            content.to_string()
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: "tool".to_string(),
                            detail,
                        });
                    } else if status.eq_ignore_ascii_case("DONE") {
                        turns.push(TurnEvent::ToolOk);
                    }
                }
                _ => {}
            }
        }

        let project_path = workspace_map.get(&conv_id).cloned();
        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "antigravity",
                Some(&conv_id),
                project_path.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "antigravity".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: last_step,
            extra_json: json!({ "internal_run": is_internal }).to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

// ==================== 3. Codex Collector ====================

fn collect_codex_rollout_files(dir: &Path, out: &mut Vec<(i64, i64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_codex_rollout_files(&p, out);
        } else if p.is_file() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with("rollout-") && name.ends_with(".jsonl") {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&p) {
                    out.push((mtime_ms, size, p));
                }
            }
        }
    }
}

fn extract_codex_message_text(payload: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(arr) = payload.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                if !t.trim().is_empty() {
                    parts.push(t);
                }
            }
        }
    } else if let Some(s) = payload.get("text").and_then(|v| v.as_str()) {
        parts.push(s);
    }
    parts.join("\n")
}

fn extract_codex_tool_output(payload: &Value) -> String {
    if let Some(s) = payload.get("output").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    if let Some(arr) = payload.get("output").and_then(|v| v.as_array()) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                parts.push(t);
            }
        }
        return parts.join("\n");
    }
    String::new()
}

fn scan_codex(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "codex".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Codex 本地目录".to_string());
        return stat;
    };

    let sessions_dir = root.join("sessions");
    if !sessions_dir.is_dir() {
        stat.skipped_reason = Some("未找到 Codex sessions 目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("codex").unwrap_or(0) == 0;
    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;

    let mut candidates = Vec::new();
    collect_codex_rollout_files(&sessions_dir, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, rollout_path) in candidates {
        let locator = rollout_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("codex", &locator).ok().flatten();
        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let was_cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let should_backfill_cold = allow_zero_backfill && was_cold_skipped && mtime_ms >= cutoff_ms;

        if let Some(ref cur) = prev_cursor {
            if !should_backfill_cold && mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "codex".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut start_offset = if should_backfill_cold {
            0
        } else {
            prev_cursor
                .as_ref()
                .map(|c| c.byte_offset.max(0) as u64)
                .unwrap_or(0)
        };
        if (size as u64) < start_offset {
            start_offset = 0;
            is_internal = false;
        }

        let Ok(mut file) = File::open(&rollout_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut last_ordinal = prev_cursor.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let mut turns = Vec::new();
        let mut line_buf = String::new();
        let mut user_msgs_seen = 0usize;

        loop {
            line_buf.clear();
            let n = match reader.read_line(&mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let trimmed = line_buf.trim();
            if trimmed.is_empty() {
                cur_offset += n as u64;
                continue;
            }
            // Fast pre-skip of huge noisy records before JSON parsing
            if trimmed.contains("\"type\":\"world_state\"")
                || trimmed.contains("\"type\": \"world_state\"")
                || trimmed.contains("\"type\":\"token_usage_record\"")
                || trimmed.contains("\"type\": \"token_usage_record\"")
            {
                cur_offset += n as u64;
                continue;
            }

            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                break;
            };
            cur_offset += n as u64;

            if let Some(ord) = val.get("ordinal").and_then(|v| v.as_i64()) {
                if ord > last_ordinal {
                    last_ordinal = ord;
                }
            }

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(payload) = val.get("payload") else {
                continue;
            };

            match rec_type {
                "world_state" | "token_usage_record" => continue,
                "session_meta" => {
                    if let Some(sid) = payload
                        .get("session_id")
                        .or_else(|| payload.get("id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_session_id = Some(sid.to_string());
                    }
                    if let Some(cwd) = payload
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_cwd = Some(cwd.to_string());
                    }
                }
                "turn_context" => {
                    if let Some(cwd) = payload
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_cwd = Some(cwd.to_string());
                    }
                }
                "response_item" => {
                    if is_internal {
                        continue;
                    }
                    let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match ptype {
                        "additional_tools" | "reasoning" => continue,
                        "message" => {
                            let role = payload.get("role").and_then(|v| v.as_str()).unwrap_or("");
                            if role == "user" {
                                let text = extract_codex_message_text(payload);
                                user_msgs_seen += 1;
                                if user_msgs_seen <= 3 && is_internal_run_text(&text) {
                                    is_internal = true;
                                    turns.clear();
                                    continue;
                                }
                                if !text.trim().is_empty() {
                                    turns.push(TurnEvent::User { text });
                                }
                            } else if role == "assistant" {
                                let text = extract_codex_message_text(payload);
                                if !text.trim().is_empty() {
                                    turns.push(TurnEvent::Assistant { text });
                                }
                            }
                        }
                        "function_call_output" | "custom_tool_call_output" => {
                            let output = extract_codex_tool_output(payload);
                            if has_nonzero_exit_code(&output) {
                                turns.push(TurnEvent::ToolError {
                                    tool: "codex_cmd".to_string(),
                                    detail: output,
                                });
                            } else {
                                turns.push(TurnEvent::ToolOk);
                            }
                        }
                        _ => {}
                    }
                }
                "event_msg" => {
                    if is_internal {
                        continue;
                    }
                    let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ptype == "task_complete" {
                        if let Some(msg) = payload
                            .get("last_agent_message")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                        {
                            let dup_last = matches!(
                                turns.last(),
                                Some(TurnEvent::Assistant { text }) if text.trim() == msg.trim()
                            );
                            if !dup_last {
                                turns.push(TurnEvent::Assistant {
                                    text: msg.to_string(),
                                });
                            }
                        }
                    } else if ptype == "turn_aborted" {
                        let reason = payload
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .unwrap_or("turn_aborted");
                        turns.push(TurnEvent::ToolError {
                            tool: "codex_turn".to_string(),
                            detail: reason.to_string(),
                        });
                    }
                }
                _ => {}
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "codex",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "codex".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: last_ordinal,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

fn collect_claude_session_files(dir: &Path, out: &mut Vec<(i64, i64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name != "memory" && !name.starts_with('.') {
                collect_claude_session_files(&p, out);
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            if let Ok(meta) = fs::metadata(&p) {
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                out.push((mtime_ms, meta.len() as i64, p));
            }
        }
    }
}

fn extract_claude_message_content(msg: &Value) -> (String, Vec<String>, bool) {
    let mut texts = Vec::new();
    let mut tool_errors = Vec::new();
    let mut saw_tool_ok = false;

    if let Some(content) = msg.get("content") {
        if let Some(s) = content.as_str() {
            if !s.trim().is_empty() {
                texts.push(s.trim().to_string());
            }
        } else if let Some(arr) = content.as_array() {
            for part in arr {
                let ptype = part.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ptype {
                    "text" => {
                        if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                texts.push(t.trim().to_string());
                            }
                        }
                    }
                    "tool_result" => {
                        let is_err = part
                            .get("is_error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let raw = part
                            .get("content")
                            .and_then(|c| {
                                c.as_str().map(str::to_string).or_else(|| {
                                    c.as_array().map(|a| {
                                        a.iter()
                                            .filter_map(|x| x.get("text").and_then(|t| t.as_str()))
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                    })
                                })
                            })
                            .unwrap_or_default();
                        if is_err || has_nonzero_exit_code(&raw) {
                            tool_errors.push(raw);
                        } else {
                            saw_tool_ok = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    (texts.join("\n"), tool_errors, saw_tool_ok)
}

fn scan_claude(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "claude".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Claude Code 本地目录".to_string());
        return stat;
    };

    let projects_dir = root.join("projects");
    if !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 Claude Code projects 会话目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("claude").unwrap_or(0) == 0;
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates = Vec::new();
    collect_claude_session_files(&projects_dir, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, session_path) in candidates {
        let locator = session_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("claude", &locator).ok().flatten();

        if let Some(ref cur) = prev_cursor {
            if mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "claude".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut start_offset = prev_cursor
            .as_ref()
            .map(|c| c.byte_offset.max(0) as u64)
            .unwrap_or(0);
        if (size as u64) < start_offset {
            start_offset = 0;
            is_internal = false;
        }

        let Ok(mut file) = File::open(&session_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut turns = Vec::new();
        let mut line_buf = String::new();
        let mut user_msgs_seen = 0usize;

        loop {
            line_buf.clear();
            let n = match reader.read_line(&mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let trimmed = line_buf.trim();
            if trimmed.is_empty() {
                cur_offset += n as u64;
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                break;
            };
            cur_offset += n as u64;

            if let Some(cwd) = val
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                cached_cwd = Some(cwd.to_string());
            }
            if let Some(sid) = val
                .get("sessionId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                cached_session_id = Some(sid.to_string());
            }

            if is_internal {
                continue;
            }

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(msg) = val.get("message") else {
                continue;
            };
            if rec_type == "user" {
                let (text, tool_errors, saw_tool_ok) = extract_claude_message_content(msg);
                for err_detail in tool_errors {
                    turns.push(TurnEvent::ToolError {
                        tool: "claude_tool".to_string(),
                        detail: err_detail,
                    });
                }
                if saw_tool_ok {
                    turns.push(TurnEvent::ToolOk);
                }
                if !text.trim().is_empty() {
                    user_msgs_seen += 1;
                    if user_msgs_seen <= 3 && is_internal_run_text(&text) {
                        is_internal = true;
                        turns.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text });
                }
            } else if rec_type == "assistant" {
                let (text, _, _) = extract_claude_message_content(msg);
                if !text.trim().is_empty() {
                    turns.push(TurnEvent::Assistant { text });
                }
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "claude",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "claude".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: 0,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

// ==================== 4. Cursor Collector ====================

fn load_cursor_workspace_map(cursor_root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let ws_root = cursor_root.join("workspaceStorage");
    let Ok(entries) = fs::read_dir(&ws_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let ws_json = entry.path().join("workspace.json");
        if let Ok(raw) = fs::read_to_string(&ws_json) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                let uri = val
                    .get("folder")
                    .or_else(|| val.get("workspace"))
                    .and_then(|v| v.as_str());
                if let Some(u) = uri {
                    if let Some(local) = decode_file_uri(u) {
                        let wid = entry.file_name().to_string_lossy().to_string();
                        map.insert(wid, local);
                    }
                }
            }
        }
    }
    map
}

fn extract_lexical_text(val: &Value, out: &mut String) {
    if let Some(t) = val.get("text").and_then(|v| v.as_str()) {
        out.push_str(t);
    }
    if let Some(children) = val.get("children").and_then(|v| v.as_array()) {
        for child in children {
            extract_lexical_text(child, out);
        }
        if val.get("type").and_then(|v| v.as_str()) == Some("paragraph") {
            out.push('\n');
        }
    }
    if let Some(root) = val.get("root") {
        extract_lexical_text(root, out);
    }
}

fn parse_bubble_ts_ms(val: &Value) -> i64 {
    if let Some(ms) = val.get("startedAtMs").and_then(|v| v.as_i64()) {
        return ms;
    }
    if let Some(iso) = val.get("createdAt").and_then(|v| v.as_str()) {
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            return dt.timestamp_millis();
        }
    }
    0
}

fn scan_cursor(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "cursor".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Cursor 本地目录".to_string());
        return stat;
    };

    let db_path = root.join("globalStorage").join("state.vscdb");
    if !db_path.is_file() {
        stat.skipped_reason = Some("未找到 Cursor globalStorage/state.vscdb".to_string());
        return stat;
    }

    let wal_path = root.join("globalStorage").join("state.vscdb-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let global_cursor = store
        .get_source_cursor("cursor", "__global__")
        .ok()
        .flatten();
    let is_cold_start = global_cursor.is_none();

    if !allow_zero_backfill {
        if let Some(ref gc) = global_cursor {
            if combined_mtime > 0 && combined_mtime <= gc.mtime_ms {
                return stat;
            }
        }
    }

    let conn = match open_sqlite_readonly(&db_path) {
        Ok(c) => c,
        Err(err) => {
            stat.skipped_reason = Some(err);
            return stat;
        }
    };

    let cutoff_ms = now_ms
        - if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
    let watermark = if is_cold_start || allow_zero_backfill {
        cutoff_ms
    } else {
        global_cursor.as_ref().map(|c| c.last_seq).unwrap_or(0)
    };

    let max_updated_in_db: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(lastUpdatedAt), 0) FROM composerHeaders",
            [],
            |row| row.get(0),
        )
        .unwrap_or(watermark);

    let mut stmt = match conn.prepare(
        "SELECT composerId, COALESCE(workspaceId, ''), COALESCE(createdAt, 0),
                COALESCE(lastUpdatedAt, 0), COALESCE(value, '')
         FROM composerHeaders
         WHERE lastUpdatedAt > ?1
           AND COALESCE(isSubagent, 0) = 0
           AND COALESCE(isArchived, 0) = 0
         ORDER BY lastUpdatedAt DESC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("查询 composerHeaders 失败: {err}"));
            return stat;
        }
    };

    let headers: Vec<(String, String, i64, i64, String)> = match stmt.query_map(params![watermark], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) {
        Ok(rows) => rows.flatten().collect(),
        Err(err) => {
            stat.skipped_reason = Some(format!("读取 composerHeaders 失败: {err}"));
            return stat;
        }
    };

    let ws_map = load_cursor_workspace_map(root);

    // Strictly indexed B-tree range scan on cursorDiskKV (NEVER LIKE / full scan)
    let mut bubble_stmt = match conn.prepare(
        "SELECT key, value FROM cursorDiskKV
         WHERE key >= 'bubbleId:' || ?1 || ':' AND key < 'bubbleId:' || ?1 || ';'",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 cursorDiskKV 范围查询失败: {err}"));
            return stat;
        }
    };

    let prev_global_mtime = global_cursor.as_ref().map(|c| c.mtime_ms).unwrap_or(0);
    let mut min_deferred_ts: Option<i64> = None;

    for (composer_id, workspace_id, _created_at, last_updated_at, header_val_str) in headers {
        if *remaining_budget == 0 {
            break;
        }

        let prev_comp = store
            .get_source_cursor("cursor", &composer_id)
            .ok()
            .flatten();
        if let Some(ref cur) = prev_comp {
            if last_updated_at <= cur.mtime_ms {
                continue;
            }
        }
        if is_session_still_active(now_ms, last_updated_at, idle_min_secs) {
            min_deferred_ts = Some(match min_deferred_ts {
                Some(prev) => prev.min(last_updated_at),
                None => last_updated_at,
            });
            continue;
        }
        let prev_bubble_ts = prev_comp.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let prev_extra: Value = prev_comp
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut seen_bubbles: HashSet<String> = prev_extra
            .get("seen_bubbles")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        // Resolve workspace path: prefer composerHeaders.value.workspaceIdentifier.uri.fsPath, fallback to workspaceStorage
        let mut project_path: Option<String> = None;
        if let Ok(hval) = serde_json::from_str::<Value>(&header_val_str) {
            project_path = hval
                .pointer("/workspaceIdentifier/uri/fsPath")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    hval.pointer("/workspaceIdentifier/uri/external")
                        .and_then(|v| v.as_str())
                        .and_then(decode_file_uri)
                });
        }
        if project_path.is_none() && !workspace_id.is_empty() {
            project_path = ws_map.get(&workspace_id).cloned();
        }

        let mut raw_bubbles: Vec<(i64, String, Value)> = Vec::new();
        if let Ok(rows) = bubble_stmt.query_map(params![composer_id], |row| {
            let key: String = row.get(0)?;
            let raw_text = match row.get_ref(1)? {
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).to_string(),
                ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).to_string(),
                _ => String::new(),
            };
            Ok((key, raw_text))
        }) {
            for (key, raw_text) in rows.flatten() {
                if let Ok(bval) = serde_json::from_str::<Value>(&raw_text) {
                    let ts = parse_bubble_ts_ms(&bval);
                    let bid = bval
                        .get("bubbleId")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| key.rsplit(':').next().unwrap_or(&key).to_string());
                    raw_bubbles.push((ts, bid, bval));
                }
            }
        }
        stat.scanned_files += 1;

        raw_bubbles.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        // Anti-self-ingestion check on early bubbles
        let is_internal = raw_bubbles.iter().take(6).any(|(_, _, v)| {
            v.get("text")
                .and_then(|t| t.as_str())
                .map(is_internal_run_text)
                .unwrap_or(false)
        });

        let mut max_bubble_ts = prev_bubble_ts;
        let mut turns = Vec::new();
        for (ts, bid, bval) in raw_bubbles {
            if ts > max_bubble_ts {
                max_bubble_ts = ts;
            }
            if seen_bubbles.contains(&bid) {
                continue;
            }
            if prev_bubble_ts > 0 && ts > 0 && ts < prev_bubble_ts {
                seen_bubbles.insert(bid);
                continue;
            }
            seen_bubbles.insert(bid);

            if is_internal {
                continue;
            }

            let btype = bval.get("type").and_then(|v| v.as_i64()).unwrap_or(0);
            if btype == 1 {
                let mut text = bval
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if text.is_empty() {
                    if let Some(rt) = bval.get("richText").and_then(|v| v.as_str()) {
                        if let Ok(lex) = serde_json::from_str::<Value>(rt) {
                            extract_lexical_text(&lex, &mut text);
                        }
                    }
                }
                if !text.trim().is_empty() {
                    turns.push(TurnEvent::User { text });
                }
            } else if btype == 2 {
                if let Some(tool_data) = bval.get("toolFormerData").filter(|v| v.is_object()) {
                    let tool_name = tool_data
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("cursor_tool")
                        .to_string();
                    let status = tool_data
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let result_str = tool_data
                        .get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let err_str = tool_data
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let has_err_field = !err_str.trim().is_empty() && err_str.trim() != "{}";
                    if status.eq_ignore_ascii_case("error")
                        || status.eq_ignore_ascii_case("failed")
                        || has_err_field
                        || has_nonzero_exit_code(result_str)
                    {
                        let detail = if !err_str.trim().is_empty() {
                            err_str.to_string()
                        } else {
                            result_str.to_string()
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: tool_name,
                            detail,
                        });
                    } else if status.eq_ignore_ascii_case("completed") {
                        turns.push(TurnEvent::ToolOk);
                    }
                } else if let Some(text) = bval
                    .get("text")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    turns.push(TurnEvent::Assistant {
                        text: text.to_string(),
                    });
                }
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "cursor",
                Some(&composer_id),
                project_path.as_deref(),
                signals,
                remaining_budget,
            );
        }

        // Keep at most last 500 bubble IDs in cursor extra_json to bound storage size
        let mut seen_vec: Vec<String> = seen_bubbles.into_iter().collect();
        if seen_vec.len() > 500 {
            seen_vec.sort();
            seen_vec = seen_vec.split_off(seen_vec.len() - 500);
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "cursor".to_string(),
            locator: composer_id,
            mtime_ms: last_updated_at,
            byte_offset: 0,
            last_seq: max_bubble_ts,
            extra_json: json!({
                "seen_bubbles": seen_vec,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    let (next_global_mtime, next_global_seq) = if let Some(deferred_ts) = min_deferred_ts {
        (
            prev_global_mtime,
            deferred_ts.saturating_sub(1).max(watermark),
        )
    } else {
        (combined_mtime, max_updated_in_db.max(watermark))
    };

    let _ = store.upsert_source_cursor(&SourceCursor {
        source: "cursor".to_string(),
        locator: "__global__".to_string(),
        mtime_ms: next_global_mtime,
        byte_offset: 0,
        last_seq: next_global_seq,
        extra_json: "{}".to_string(),
        updated_at: String::new(),
    });

    stat
}

// ==================== 4.5 ZCode Collector ====================

fn is_zcode_ephemeral_workspace(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/.zcode/workspace/")
        || norm.ends_with("/.zcode/workspace")
        || norm.contains("/.zcode/tmp/")
}

fn is_zcode_internal_user_message(meta: Option<&Value>) -> bool {
    let Some(m) = meta.and_then(|v| v.as_object()) else {
        return false;
    };
    if m.get("visibility")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("model-only"))
    {
        return true;
    }
    if m.contains_key("runtimeMessage") {
        return true;
    }
    if let Some(src) = m.get("source").and_then(|v| v.as_str()) {
        if matches!(
            src,
            "model"
                | "environment"
                | "agent_listing_delta"
                | "skills_listing"
                | "total_tokens_reminder"
                | "system"
        ) {
            return true;
        }
    }
    false
}

fn scan_zcode(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "zcode".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 ZCode 本地目录".to_string());
        return stat;
    };

    let db_path = root.join("cli").join("db").join("db.sqlite");
    if !db_path.is_file() {
        stat.skipped_reason = Some("未找到 ZCode cli/db/db.sqlite".to_string());
        return stat;
    }

    let wal_path = root.join("cli").join("db").join("db.sqlite-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let global_cursor = store
        .get_source_cursor("zcode", "__global__")
        .ok()
        .flatten();
    let is_cold_start = global_cursor.is_none();

    if !allow_zero_backfill {
        if let Some(ref gc) = global_cursor {
            if combined_mtime > 0 && combined_mtime <= gc.mtime_ms {
                return stat;
            }
        }
    }

    let conn = match open_sqlite_readonly(&db_path) {
        Ok(c) => c,
        Err(err) => {
            stat.skipped_reason = Some(err);
            return stat;
        }
    };

    let cutoff_ms = now_ms
        - if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
    let watermark = if is_cold_start || allow_zero_backfill {
        cutoff_ms
    } else {
        global_cursor.as_ref().map(|c| c.last_seq).unwrap_or(0)
    };

    let max_updated_in_db: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(time_updated), 0) FROM session WHERE time_deleted IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap_or(watermark);

    let mut sess_stmt = match conn.prepare(
        "SELECT id, COALESCE(owner_project_path, directory, path, ''), COALESCE(time_updated, 0)
         FROM session
         WHERE time_updated > ?1
           AND parent_id IS NULL
           AND time_deleted IS NULL
         ORDER BY time_updated DESC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("查询 ZCode session 失败: {err}"));
            return stat;
        }
    };

    let sessions: Vec<(String, String, i64)> = match sess_stmt.query_map(params![watermark], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    }) {
        Ok(rows) => rows.flatten().collect(),
        Err(err) => {
            stat.skipped_reason = Some(format!("读取 ZCode session 失败: {err}"));
            return stat;
        }
    };

    let mut msg_stmt = match conn.prepare(
        "SELECT id, COALESCE(sequence, 0), COALESCE(time_created, 0), COALESCE(data, '')
         FROM message
         WHERE session_id = ?1
         ORDER BY sequence ASC, time_created ASC, id ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 ZCode message 查询失败: {err}"));
            return stat;
        }
    };

    let mut part_stmt = match conn.prepare(
        "SELECT COALESCE(data, '')
         FROM part
         WHERE message_id = ?1
         ORDER BY sequence ASC, time_created ASC, id ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 ZCode part 查询失败: {err}"));
            return stat;
        }
    };

    let prev_global_mtime = global_cursor.as_ref().map(|c| c.mtime_ms).unwrap_or(0);
    let mut min_deferred_ts: Option<i64> = None;

    for (session_id, raw_dir, time_updated) in sessions {
        if *remaining_budget == 0 {
            break;
        }

        let prev_sess = store
            .get_source_cursor("zcode", &session_id)
            .ok()
            .flatten();
        if let Some(ref cur) = prev_sess {
            if time_updated <= cur.mtime_ms {
                continue;
            }
        }
        if is_session_still_active(now_ms, time_updated, idle_min_secs) {
            min_deferred_ts = Some(match min_deferred_ts {
                Some(prev) => prev.min(time_updated),
                None => time_updated,
            });
            continue;
        }
        let prev_seq = prev_sess.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let prev_extra: Value = prev_sess
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let messages: Vec<(String, i64, i64, String)> = match msg_stmt
            .query_map(params![session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            }) {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => continue,
        };
        stat.scanned_files += 1;

        let mut max_seq = prev_seq;
        let mut turns = Vec::new();
        let mut real_user_seen = 0usize;

        for (msg_id, seq, _tc, mdata) in messages {
            if seq > max_seq {
                max_seq = seq;
            }
            if seq <= prev_seq {
                continue;
            }
            if is_internal {
                continue;
            }
            let Ok(mval) = serde_json::from_str::<Value>(&mdata) else {
                continue;
            };
            let role = mval.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role == "user" && is_zcode_internal_user_message(mval.get("metadata")) {
                continue;
            }
            if role != "user" && role != "assistant" {
                continue;
            }

            let parts: Vec<String> = match part_stmt.query_map(params![msg_id], |row| row.get::<_, String>(0)) {
                Ok(rows) => rows.flatten().collect(),
                Err(_) => Vec::new(),
            };

            if role == "user" {
                let mut texts = Vec::new();
                for pstr in parts {
                    let Ok(pval) = serde_json::from_str::<Value>(&pstr) else {
                        continue;
                    };
                    if pval.get("synthetic").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    if pval.get("type").and_then(|v| v.as_str()) == Some("text") {
                        if let Some(t) = pval.get("text").and_then(|v| v.as_str()) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                texts.push(trimmed.to_string());
                            }
                        }
                    }
                }
                let combined = texts.join("\n");
                if !combined.is_empty() {
                    real_user_seen += 1;
                    if real_user_seen <= 3 && is_internal_run_text(&combined) {
                        is_internal = true;
                        turns.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text: combined });
                }
            } else if role == "assistant" {
                let mut text_chunks = Vec::new();
                for pstr in parts {
                    let Ok(pval) = serde_json::from_str::<Value>(&pstr) else {
                        continue;
                    };
                    if pval.get("synthetic").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    match pval.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = pval.get("text").and_then(|v| v.as_str()) {
                                let trimmed = t.trim();
                                if !trimmed.is_empty() {
                                    text_chunks.push(trimmed.to_string());
                                }
                            }
                        }
                        "tool" => {
                            if !text_chunks.is_empty() {
                                turns.push(TurnEvent::Assistant {
                                    text: text_chunks.join("\n"),
                                });
                                text_chunks.clear();
                            }
                            let tool_name = pval
                                .get("tool")
                                .and_then(|v| v.as_str())
                                .unwrap_or("zcode_tool")
                                .to_string();
                            let state = pval.get("state").and_then(|v| v.as_object());
                            let status = state
                                .and_then(|s| s.get("status"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let err_str = state
                                .and_then(|s| s.get("error"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let out_str = state
                                .and_then(|s| s.get("output"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if status.eq_ignore_ascii_case("error")
                                || status.eq_ignore_ascii_case("failed")
                                || !err_str.trim().is_empty()
                                || has_nonzero_exit_code(out_str)
                            {
                                let detail = if !err_str.trim().is_empty() {
                                    err_str.to_string()
                                } else {
                                    out_str.to_string()
                                };
                                turns.push(TurnEvent::ToolError {
                                    tool: tool_name,
                                    detail,
                                });
                            } else if status.eq_ignore_ascii_case("completed") {
                                turns.push(TurnEvent::ToolOk);
                            }
                        }
                        _ => {}
                    }
                }
                if !text_chunks.is_empty() {
                    turns.push(TurnEvent::Assistant {
                        text: text_chunks.join("\n"),
                    });
                }
            }
        }

        let project_path_opt = if raw_dir.trim().is_empty() || is_zcode_ephemeral_workspace(&raw_dir)
        {
            None
        } else {
            Some(raw_dir.as_str())
        };

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "zcode",
                Some(&session_id),
                project_path_opt,
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "zcode".to_string(),
            locator: session_id,
            mtime_ms: time_updated,
            byte_offset: 0,
            last_seq: max_seq,
            extra_json: json!({
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    let (next_global_mtime, next_global_seq) = if let Some(deferred_ts) = min_deferred_ts {
        (
            prev_global_mtime,
            deferred_ts.saturating_sub(1).max(watermark),
        )
    } else {
        (combined_mtime, max_updated_in_db.max(watermark))
    };

    let _ = store.upsert_source_cursor(&SourceCursor {
        source: "zcode".to_string(),
        locator: "__global__".to_string(),
        mtime_ms: next_global_mtime,
        byte_offset: 0,
        last_seq: next_global_seq,
        extra_json: "{}".to_string(),
        updated_at: String::new(),
    });

    stat
}

// ==================== 4.6 DeepSeek Harness (dsh) Collector ====================

fn collect_dsh_session_files(dir: &Path, depth: usize, out: &mut Vec<(i64, i64, PathBuf)>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_dsh_session_files(&p, depth + 1, out);
        } else if p.is_file() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let is_dsh_session = name.starts_with("session.")
                && (name.ends_with(".jsonl.zstd") || name.ends_with(".jsonl"));
            if is_dsh_session {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&p) {
                    out.push((mtime_ms, size, p));
                }
            }
        }
    }
}

fn decode_multiframe_zstd(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let is_zstd_magic = bytes.len() >= 4
        && (bytes[0..4] == [0x28, 0xB5, 0x2F, 0xFD]
            || ((bytes[0] & 0xF0) == 0x50 && bytes[1..4] == [0x2A, 0x4D, 0x18]));
    if !is_zstd_magic {
        return Ok(String::from_utf8_lossy(bytes).to_string());
    }

    let mut input = bytes;
    let mut frame_dec = ruzstd::FrameDecoder::new();
    let mut out = Vec::with_capacity(bytes.len().saturating_mul(3).min(8 * 1024 * 1024));
    let mut frame_count = 0usize;

    while !input.is_empty() {
        match ruzstd::StreamingDecoder::new_with_decoder(&mut input, &mut frame_dec) {
            Ok(mut dec) => {
                if let Err(err) = std::io::Read::read_to_end(&mut dec, &mut out) {
                    if frame_count > 0 {
                        // Tolerate partially flushed trailing frame in an active session
                        break;
                    }
                    return Err(format!("Zstd 帧解压失败: {err}"));
                }
                frame_count += 1;
            }
            Err(ruzstd::frame_decoder::FrameDecoderError::ReadFrameHeaderError(
                ruzstd::frame::ReadFrameHeaderError::SkipFrame { length, .. },
            )) => {
                let skip = length as usize;
                if input.len() < skip {
                    break;
                }
                input = &input[skip..];
            }
            Err(err) => {
                if frame_count > 0 {
                    break;
                }
                return Err(format!("Zstd 帧头解析失败: {err}"));
            }
        }
    }

    Ok(String::from_utf8_lossy(&out).to_string())
}

fn extract_dsh_text_blocks(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.trim().to_string();
    }
    let Some(arr) = val.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        if item_type == "text" {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed);
                }
            }
        }
    }
    parts.join("\n")
}

fn scan_dsh(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "dsh".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 DeepSeek Harness 本地目录".to_string());
        return stat;
    };

    let sessions_dir = root.join("sessions");
    if !sessions_dir.is_dir() {
        stat.skipped_reason = Some("未找到 DeepSeek Harness sessions 目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("dsh").unwrap_or(0) == 0;
    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;

    let mut candidates = Vec::new();
    collect_dsh_session_files(&sessions_dir, 0, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, session_path) in candidates {
        let locator = session_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("dsh", &locator).ok().flatten();
        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let was_cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let should_backfill_cold = allow_zero_backfill && was_cold_skipped && mtime_ms >= cutoff_ms;

        if let Some(ref cur) = prev_cursor {
            if !should_backfill_cold && mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "dsh".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let Ok(raw_bytes) = fs::read(&session_path) else {
            continue;
        };
        let Ok(decoded_text) = decode_multiframe_zstd(&raw_bytes) else {
            continue;
        };

        stat.scanned_files += 1;

        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(String::from);
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(String::from);
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut prev_line_count = if should_backfill_cold {
            0usize
        } else {
            prev_cursor
                .as_ref()
                .map(|c| c.last_seq.max(0) as usize)
                .unwrap_or(0)
        };
        if prev_cursor
            .as_ref()
            .is_some_and(|c| !should_backfill_cold && size < c.byte_offset)
        {
            prev_line_count = 0;
            is_internal = false;
        }

        let mut turns = Vec::new();
        let mut tool_names: HashMap<String, String> = HashMap::new();
        let mut parsed_lines = 0usize;
        let mut real_user_seen = 0usize;

        for raw_line in decoded_text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                // Stop before incomplete trailing line
                break;
            };
            parsed_lines += 1;

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if rec_type == "session" {
                if let Some(sid) = val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    cached_session_id = Some(sid.to_string());
                }
                if let Some(cwd) = val
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    cached_cwd = Some(cwd.to_string());
                }
                continue;
            }

            if rec_type == "tool/call" {
                if let Some(data) = val.get("data") {
                    if let (Some(cid), Some(name)) = (
                        data.get("callId").and_then(|v| v.as_str()),
                        data.get("name").and_then(|v| v.as_str()),
                    ) {
                        tool_names.insert(cid.to_string(), name.to_string());
                    }
                }
                continue;
            }

            if parsed_lines <= prev_line_count || is_internal {
                continue;
            }

            let Some(data) = val.get("data") else {
                continue;
            };

            match rec_type {
                "user/message" => {
                    // Only capture real user input; drop runtime/context/skill-catalog/model-selection injections
                    let source_kind = data
                        .get("source")
                        .and_then(|s| s.get("kind"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if source_kind != "user" {
                        continue;
                    }
                    let text = extract_dsh_text_blocks(data.get("content"));
                    if text.is_empty() {
                        continue;
                    }
                    real_user_seen += 1;
                    if real_user_seen <= 3 && is_internal_run_text(&text) {
                        is_internal = true;
                        turns.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text });
                }
                "assistant/message" => {
                    let msg = data.get("message").unwrap_or(data);
                    let text = extract_dsh_text_blocks(msg.get("content"));
                    if !text.is_empty() {
                        turns.push(TurnEvent::Assistant { text });
                    }
                }
                "tool/result" => {
                    let msg = data.get("message").unwrap_or(data);
                    let call_id = msg
                        .get("toolCallId")
                        .or_else(|| data.get("callId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let tool_name = tool_names
                        .get(call_id)
                        .cloned()
                        .unwrap_or_else(|| "dsh_tool".to_string());
                    let text = extract_dsh_text_blocks(msg.get("content"));
                    let is_err_flag = msg
                        .get("isError")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let err_obj = data.get("error").filter(|v| !v.is_null());
                    if is_err_flag || err_obj.is_some() || has_nonzero_exit_code(&text) {
                        let err_prefix = err_obj
                            .map(|e| {
                                let name = e.get("name").and_then(|v| v.as_str()).unwrap_or("");
                                let code = e.get("code").and_then(|v| v.as_str()).unwrap_or("");
                                let msg_s = e.get("message").and_then(|v| v.as_str()).unwrap_or("");
                                [name, code, msg_s]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                        let detail = match (err_prefix.is_empty(), text.is_empty()) {
                            (false, false) => format!("{err_prefix}\n{text}"),
                            (false, true) => err_prefix,
                            (true, _) => text,
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: tool_name,
                            detail,
                        });
                    } else {
                        turns.push(TurnEvent::ToolOk);
                    }
                }
                _ => {}
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "dsh",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "dsh".to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: parsed_lines as i64,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

// ==================== 5-10. Long-Term Memory & Repo Rules Hash-Diff Engine ====================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
    0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
    0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
    0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
    0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
    0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
    0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let base = i * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryCursorItem {
    heading_path: String,
    content_hash: String,
    updated_at_ms: i64,
    #[serde(default)]
    body_snapshot: String,
    #[serde(default)]
    last_clue_thread_id: String,
    #[serde(default)]
    section_dedup_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryCursorExtra {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    file_sha256: String,
    #[serde(default)]
    partial: bool,
    #[serde(default)]
    last_rev: i64,
    #[serde(default)]
    cold_skipped: bool,
    #[serde(default)]
    items: BTreeMap<String, MemoryCursorItem>,
}

struct CrossSourceDedup {
    seen: HashSet<String>,
    order: Vec<String>,
    dirty: bool,
}

impl CrossSourceDedup {
    fn load(store: &SevoStore) -> Self {
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        if let Ok(Some(cur)) = store.get_source_cursor(MEMORY_DEDUP_SOURCE, MEMORY_DEDUP_LOCATOR) {
            if let Ok(val) = serde_json::from_str::<Value>(&cur.extra_json) {
                if let Some(arr) = val.get("seenHashes").and_then(|v| v.as_array()) {
                    for item in arr {
                        if let Some(h) = item.as_str() {
                            if seen.insert(h.to_string()) {
                                order.push(h.to_string());
                            }
                        }
                    }
                }
            }
        }
        Self {
            seen,
            order,
            dirty: false,
        }
    }

    fn contains(&self, hash: &str) -> bool {
        self.seen.contains(hash)
    }

    fn insert(&mut self, hash: String) {
        if self.seen.insert(hash.clone()) {
            self.order.push(hash);
            if self.order.len() > MAX_DEDUP_HASHES {
                let drop_count = self.order.len() - MAX_DEDUP_HASHES;
                for old in self.order.drain(0..drop_count) {
                    self.seen.remove(&old);
                }
            }
            self.dirty = true;
        }
    }

    fn save(&mut self, store: &SevoStore) {
        if !self.dirty {
            return;
        }
        let _ = store.upsert_source_cursor(&SourceCursor {
            source: MEMORY_DEDUP_SOURCE.to_string(),
            locator: MEMORY_DEDUP_LOCATOR.to_string(),
            mtime_ms: Local::now().timestamp_millis(),
            byte_offset: 0,
            last_seq: self.order.len() as i64,
            extra_json: json!({
                "schemaVersion": 1,
                "seenHashes": self.order,
            })
            .to_string(),
            updated_at: String::new(),
        });
        self.dirty = false;
    }
}

#[derive(Debug, Clone, Default)]
pub struct FrontmatterMeta {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub globs: Option<String>,
    pub always_apply: Option<bool>,
    pub mem_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MarkdownSection {
    pub canonical_id: String,
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone)]
struct MemoryItemCandidate {
    canonical_id: String,
    section_dedup_key: String,
    heading_path: String,
    project_path: Option<String>,
    project: String,
    signal_kind: &'static str,
    title: String,
    updated_title: String,
    summary_context: Option<String>,
    base_anchors: Vec<String>,
    anchors: Vec<String>,
    body: String,
    snippet_header: String,
}

pub fn contains_managed_or_internal_marker(text: &str) -> bool {
    is_internal_run_text(text) || text.contains(SEVO_MANAGED_COMMENT)
}

fn has_sevo_managed_marker(dir: &Path) -> bool {
    if dir.join(".sevo-managed.json").symlink_metadata().is_ok() {
        return true;
    }
    let parts: Vec<String> = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    for pair in parts.windows(2) {
        if (pair[0] == "skills" || pair[0] == "skill") && pair[1].starts_with("sevo-") {
            return true;
        }
    }
    false
}

fn is_blacklisted_dir_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".next"
            | ".nuxt"
            | ".turbo"
            | ".cache"
            | "vendor"
            | ".idea"
            | ".vscode"
            | "coverage"
            | ".gradle"
            | "pods"
            | "skills"
            | "skill"
            | "sessions"
            | "session-env"
            | "backups"
            | "plugins"
            | "brain"
            | "code_tracker"
            | "rollout_summaries"
            | "contexts"
            | "homes"
            | "runs"
    ) {
        return true;
    }
    lower.contains(".bak")
        || lower.starts_with("agent.bak-")
        || lower.starts_with("zcode-import-backup-")
        || lower.starts_with("sevo-")
}

fn resolve_rule_file_safely(path: &Path) -> Option<PathBuf> {
    let sym_meta = fs::symlink_metadata(path).ok()?;
    if sym_meta.file_type().is_symlink() {
        // Check target reachability without panicking/failing on dangling symlinks
        let target_meta = fs::metadata(path).ok()?;
        if !target_meta.is_file() {
            return None;
        }
        return fs::canonicalize(path).ok();
    }
    if !sym_meta.is_file() {
        return None;
    }
    Some(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub fn is_pointer_only_markdown(content: &str) -> bool {
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return true;
    }
    let non_empty: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if non_empty.len() != 1 {
        return false;
    }
    let line = non_empty[0];
    let lower = line.to_ascii_lowercase();
    if !(lower.ends_with(".md") || lower.ends_with(".mdc")) {
        return false;
    }
    if line.starts_with('@') {
        return true;
    }
    if !line.chars().any(char::is_whitespace) {
        return true;
    }
    let bytes = line.as_bytes();
    let is_win_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    let is_unc = line.starts_with(r"\\");
    let is_unix_abs =
        line.starts_with('/') || line.starts_with("./") || line.starts_with("../");
    is_win_abs || is_unc || is_unix_abs
}

pub fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

pub fn normalize_section_text(text: &str) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut consecutive_blank = 0usize;
    for raw_line in lf.lines() {
        let trimmed_end = raw_line.trim_end();
        if trimmed_end.is_empty() {
            consecutive_blank += 1;
            if consecutive_blank <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            consecutive_blank = 0;
            lines.push(trimmed_end);
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n").trim().to_string()
}

pub fn compute_cross_source_hash(heading: &str, body: &str) -> String {
    let clean_heading = strip_html_comments(heading);
    let clean_heading = clean_heading
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let clean_body = strip_html_comments(body)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let canonical = format!("{clean_heading}\n{clean_body}");
    sha256_hex(canonical.as_bytes())
}

fn stable_heading_slug(heading: &str) -> String {
    let clean = strip_html_comments(heading);
    let trimmed = clean.trim().trim_start_matches('#').trim();
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let cleaned = out.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("sec-{}", &sha256_hex(trimmed.as_bytes())[..10])
    } else {
        cleaned
    }
}

pub fn strip_yaml_frontmatter(raw: &str) -> (FrontmatterMeta, &str) {
    let text = raw.trim_start_matches('\u{feff}');
    let rest = if let Some(r) = text.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = text.strip_prefix("---\n") {
        r
    } else {
        return (FrontmatterMeta::default(), text);
    };

    let mut meta = FrontmatterMeta::default();
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let stripped = line.trim_end_matches(&['\r', '\n'][..]);
        offset += line.len();
        if stripped.trim() == "---" {
            return (meta, &rest[offset..]);
        }
        if let Some((k, v)) = stripped.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "name" => meta.name = Some(val),
                "title" => meta.title = Some(val),
                "description" => meta.description = Some(val),
                "globs" => meta.globs = Some(val),
                "alwaysapply" => {
                    meta.always_apply = match val.to_ascii_lowercase().as_str() {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => None,
                    };
                }
                "type" => meta.mem_type = Some(val),
                _ => {}
            }
        }
    }

    // Unclosed frontmatter: treat original text as body
    (FrontmatterMeta::default(), text)
}

fn detect_code_fence_line(line: &str) -> Option<(char, usize, bool)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    let is_closing_eligible = rest.trim().is_empty();
    Some((first, count, is_closing_eligible))
}

fn update_fence_state(line: &str, active_fence: &mut Option<(char, usize)>) -> bool {
    if let Some((ch, count, closing_ok)) = detect_code_fence_line(line) {
        match *active_fence {
            None => {
                *active_fence = Some((ch, count));
                return true;
            }
            Some((open_ch, open_count)) => {
                if ch == open_ch && count >= open_count && closing_ok {
                    *active_fence = None;
                    return true;
                }
            }
        }
    }
    false
}

fn parse_atx_heading(line: &str) -> Option<(usize, String)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &trimmed[level..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let title = after
        .trim()
        .trim_end_matches('#')
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    Some((level, title))
}

fn finalize_markdown_section(
    sections: &mut Vec<MarkdownSection>,
    used_ids: &mut HashMap<String, usize>,
    heading: String,
    lines: &[&str],
) {
    let raw_body = lines.join("\n");
    let norm_body = normalize_section_text(&raw_body);
    let visible = strip_html_comments(&norm_body);
    if visible.trim().chars().count() < 4 {
        return;
    }
    let base_id = stable_heading_slug(&heading);
    let count = used_ids.entry(base_id.clone()).or_insert(0);
    *count += 1;
    let canonical_id = if *count == 1 {
        base_id
    } else {
        format!("{base_id}-{count}")
    };
    sections.push(MarkdownSection {
        canonical_id,
        heading,
        body: norm_body,
    });
}

pub fn split_markdown_sections(raw: &str) -> (FrontmatterMeta, Vec<MarkdownSection>) {
    let (meta, body_str) = strip_yaml_frontmatter(raw);
    let normalized = body_str.replace("\r\n", "\n").replace('\r', "\n");

    // First fence-aware pass: count H1 and H2 outside code fences
    let mut active_fence: Option<(char, usize)> = None;
    let mut h1_count = 0usize;
    let mut h2_count = 0usize;
    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            continue;
        }
        if active_fence.is_none() {
            if let Some((lvl, _)) = parse_atx_heading(line) {
                if lvl == 1 {
                    h1_count += 1;
                } else if lvl == 2 {
                    h2_count += 1;
                }
            }
        }
    }

    let mut sections = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();

    if h2_count == 0 && h1_count == 0 {
        let heading = meta
            .name
            .clone()
            .or_else(|| meta.description.clone().map(|d| truncate_chars(&d, 40)))
            .unwrap_or_else(|| "概览".to_string());
        let all_lines: Vec<&str> = normalized.lines().collect();
        finalize_markdown_section(&mut sections, &mut used_ids, heading, &all_lines);
        if let Some(first) = sections.first_mut() {
            first.canonical_id = "root".to_string();
        }
        return (meta, sections);
    }

    let split_level = if h2_count > 0 { 2 } else { 1 };
    let mut current_h1: Option<String> = None;
    let mut current_heading: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();
    active_fence = None;

    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            current_lines.push(line);
            continue;
        }
        if active_fence.is_none() {
            if let Some((lvl, title)) = parse_atx_heading(line) {
                if split_level == 2 && lvl == 1 {
                    if let Some(prev_h) = current_heading.take() {
                        finalize_markdown_section(&mut sections, &mut used_ids, prev_h, &current_lines);
                        current_lines.clear();
                    } else if !current_lines.is_empty() {
                        finalize_markdown_section(
                            &mut sections,
                            &mut used_ids,
                            "概览".to_string(),
                            &current_lines,
                        );
                        current_lines.clear();
                    }
                    current_h1 = Some(title.clone());
                    current_heading = Some(title);
                    continue;
                }
                if lvl == split_level {
                    if let Some(prev_h) = current_heading.take() {
                        finalize_markdown_section(&mut sections, &mut used_ids, prev_h, &current_lines);
                        current_lines.clear();
                    } else if !current_lines.is_empty() {
                        let intro_heading = current_h1
                            .clone()
                            .or_else(|| meta.name.clone())
                            .unwrap_or_else(|| "概览".to_string());
                        finalize_markdown_section(
                            &mut sections,
                            &mut used_ids,
                            intro_heading,
                            &current_lines,
                        );
                        current_lines.clear();
                    }
                    let heading = if split_level == 2 && h1_count > 1 {
                        if let Some(ref h1) = current_h1 {
                            format!("{h1} / {title}")
                        } else {
                            title
                        }
                    } else {
                        title
                    };
                    current_heading = Some(heading);
                    continue;
                }
            }
        }
        current_lines.push(line);
    }

    if let Some(last_h) = current_heading.take() {
        finalize_markdown_section(&mut sections, &mut used_ids, last_h, &current_lines);
    } else if !current_lines.is_empty() {
        let fallback_h = current_h1
            .or_else(|| meta.name.clone())
            .unwrap_or_else(|| "概览".to_string());
        finalize_markdown_section(&mut sections, &mut used_ids, fallback_h, &current_lines);
    }

    (meta, sections)
}

#[derive(Debug, Clone)]
struct CodexTaskGroupEntry {
    canonical_id: String,
    group_cwd: Option<String>,
    topic: String,
    heading_path: String,
    body: String,
}

fn looks_like_filesystem_path(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("(none)") {
        return false;
    }
    let bytes = t.as_bytes();
    let is_win = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    is_win || t.starts_with('/') || t.starts_with("~/") || t.contains('\\')
}

fn parse_codex_memory_md(raw: &str) -> Vec<CodexTaskGroupEntry> {
    let normalized = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut groups_raw: Vec<(String, Vec<&str>)> = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            if let Some((_, lines)) = groups_raw.last_mut() {
                lines.push(line);
            }
            continue;
        }
        if active_fence.is_none() {
            if let Some((1, title)) = parse_atx_heading(line) {
                let lower = title.to_ascii_lowercase();
                if lower.starts_with("task group:") {
                    let rest = title["task group:".len()..].trim().to_string();
                    groups_raw.push((rest, Vec::new()));
                    continue;
                }
            }
        }
        if let Some((_, lines)) = groups_raw.last_mut() {
            lines.push(line);
        }
    }

    let mut results = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();

    for (header_rest, lines) in groups_raw {
        let (group_cwd, topic) = if let Some((left, right)) = header_rest.split_once(" / ") {
            if looks_like_filesystem_path(left) {
                (Some(left.trim().to_string()), right.trim().to_string())
            } else {
                (None, header_rest.clone())
            }
        } else if looks_like_filesystem_path(&header_rest) {
            (Some(header_rest.clone()), header_rest.clone())
        } else {
            (None, header_rest.clone())
        };

        let mut prefs: Vec<&str> = Vec::new();
        let mut knowledge: Vec<&str> = Vec::new();
        let mut failures: Vec<&str> = Vec::new();
        let mut overview: Vec<&str> = Vec::new();

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum SubSection {
            Overview,
            Preferences,
            Knowledge,
            Failures,
            Skip,
        }

        let mut cur_sub = SubSection::Overview;
        let mut inner_fence: Option<(char, usize)> = None;

        for line in lines {
            if update_fence_state(line, &mut inner_fence) {
                match cur_sub {
                    SubSection::Preferences => prefs.push(line),
                    SubSection::Knowledge => knowledge.push(line),
                    SubSection::Failures => failures.push(line),
                    SubSection::Overview => overview.push(line),
                    SubSection::Skip => {}
                }
                continue;
            }
            if inner_fence.is_none() {
                if let Some((lvl, title)) = parse_atx_heading(line) {
                    let lower = title.to_ascii_lowercase();
                    if lvl == 2 {
                        cur_sub = if lower == "user preferences" {
                            SubSection::Preferences
                        } else if lower == "reusable knowledge" {
                            SubSection::Knowledge
                        } else if lower == "failures and how to do differently"
                            || lower.starts_with("failures")
                        {
                            SubSection::Failures
                        } else {
                            SubSection::Skip
                        };
                        continue;
                    } else if lvl == 3
                        && (lower == "rollout_summary_files" || lower == "keywords")
                    {
                        cur_sub = SubSection::Skip;
                        continue;
                    }
                }
            }
            match cur_sub {
                SubSection::Preferences => prefs.push(line),
                SubSection::Knowledge => knowledge.push(line),
                SubSection::Failures => failures.push(line),
                SubSection::Overview => overview.push(line),
                SubSection::Skip => {}
            }
        }

        let mut blocks = Vec::new();
        let prefs_norm = normalize_section_text(&prefs.join("\n"));
        if !prefs_norm.is_empty() {
            blocks.push(format!("### User preferences\n{prefs_norm}"));
        }
        let know_norm = normalize_section_text(&knowledge.join("\n"));
        if !know_norm.is_empty() {
            blocks.push(format!("### Reusable knowledge\n{know_norm}"));
        }
        let fail_norm = normalize_section_text(&failures.join("\n"));
        if !fail_norm.is_empty() {
            blocks.push(format!("### Failures and how to do differently\n{fail_norm}"));
        }
        if blocks.is_empty() {
            let ov_norm = normalize_section_text(&overview.join("\n"));
            if ov_norm.chars().count() >= 10 {
                blocks.push(ov_norm);
            }
        }
        if blocks.is_empty() {
            continue;
        }

        let base_id = format!("task-group::{}", stable_heading_slug(&header_rest));
        let cnt = used_ids.entry(base_id.clone()).or_insert(0);
        *cnt += 1;
        let canonical_id = if *cnt == 1 {
            base_id
        } else {
            format!("{base_id}-{cnt}")
        };
        let topic_clean = if topic.trim().is_empty() {
            header_rest.clone()
        } else {
            topic
        };
        results.push(CodexTaskGroupEntry {
            canonical_id,
            group_cwd,
            topic: topic_clean.clone(),
            heading_path: format!("Task Group: {topic_clean}"),
            body: blocks.join("\n\n"),
        });
    }

    results
}

fn normalize_memory_line_for_diff(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let before = s;
        if let Some(open) = s.rfind('（') {
            if s.ends_with('）') {
                let inner_start = open + '（'.len_utf8();
                let inner_end = s.len() - '）'.len_utf8();
                if inner_start < inner_end {
                    let inner = &s[inner_start..inner_end];
                    if inner.starts_with("20")
                        && inner.len() >= 6
                        && inner.as_bytes()[4] == b'-'
                    {
                        s = s[..open].trim_end();
                    }
                }
            }
        }
        if let Some(open) = s.rfind('(') {
            if s.ends_with(')') {
                let inner_start = open + 1;
                let inner_end = s.len() - 1;
                if inner_start < inner_end {
                    let inner = &s[inner_start..inner_end];
                    if inner.starts_with("20")
                        && inner.len() >= 6
                        && inner.as_bytes()[4] == b'-'
                    {
                        s = s[..open].trim_end();
                    }
                }
            }
        }
        if s == before {
            break;
        }
    }
    s.trim().to_string()
}

fn extract_memory_delta_lines(prev_snapshot: &str, curr_norm_body: &str) -> Vec<String> {
    let prev_norm_set: HashSet<String> = strip_html_comments(prev_snapshot)
        .lines()
        .map(normalize_memory_line_for_diff)
        .filter(|l| !l.is_empty())
        .collect();

    strip_html_comments(curr_norm_body)
        .lines()
        .filter_map(|raw_line| {
            let norm_line = normalize_memory_line_for_diff(raw_line);
            if norm_line.is_empty()
                || norm_line
                    .trim_matches(|c: char| matches!(c, '-' | '*' | '#' | '>' | ' ' | '\t'))
                    .is_empty()
            {
                return None;
            }
            if prev_norm_set.contains(&norm_line) {
                None
            } else {
                Some(raw_line.trim().to_string())
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn process_memory_items(
    store: &SevoStore,
    source: &str,
    locator: &str,
    mtime_ms: i64,
    byte_offset: i64,
    last_seq: i64,
    file_sha256: &str,
    prev_cursor: Option<&SourceCursor>,
    items: Vec<MemoryItemCandidate>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> usize {
    let prev_extra: MemoryCursorExtra = prev_cursor
        .and_then(|c| serde_json::from_str(&c.extra_json).ok())
        .unwrap_or_default();

    let mut next_items: BTreeMap<String, MemoryCursorItem> = BTreeMap::new();
    let mut partial = false;
    let mut added = 0usize;

    for item in items {
        if contains_managed_or_internal_marker(&item.body)
            || contains_managed_or_internal_marker(&item.heading_path)
        {
            continue;
        }
        let norm_body = normalize_section_text(&item.body);
        if strip_html_comments(&norm_body).trim().chars().count() < 4 {
            continue;
        }
        let content_hash = sha256_hex(norm_body.as_bytes());
        let body_snapshot = truncate_chars(&norm_body, 16_000);
        let prev_item = prev_extra.items.get(&item.canonical_id);

        if let Some(prev) = prev_item {
            if prev.content_hash == content_hash {
                next_items.insert(item.canonical_id, prev.clone());
                continue;
            }
        }

        let delta_lines_opt = prev_item.and_then(|prev| {
            if prev.body_snapshot.trim().is_empty() {
                None
            } else {
                Some(extract_memory_delta_lines(&prev.body_snapshot, &norm_body))
            }
        });

        if let (Some(prev), Some(delta_lines)) = (prev_item, delta_lines_opt.as_ref()) {
            if delta_lines.is_empty() {
                next_items.insert(
                    item.canonical_id,
                    MemoryCursorItem {
                        heading_path: item.heading_path,
                        content_hash,
                        updated_at_ms: now_ms,
                        body_snapshot,
                        last_clue_thread_id: prev.last_clue_thread_id.clone(),
                        section_dedup_key: item.section_dedup_key,
                    },
                );
                continue;
            }
        }

        let cross_hash = compute_cross_source_hash(&item.heading_path, &norm_body);
        let canonical_hash_id = format!("memhash:{cross_hash}");
        let already_seen = dedup.contains(&cross_hash)
            || store
                .has_clue_with_canonical_thread_id(&canonical_hash_id)
                .unwrap_or(false);

        if already_seen {
            next_items.insert(
                item.canonical_id,
                MemoryCursorItem {
                    heading_path: item.heading_path,
                    content_hash,
                    updated_at_ms: now_ms,
                    body_snapshot,
                    last_clue_thread_id: canonical_hash_id,
                    section_dedup_key: item.section_dedup_key,
                },
            );
            continue;
        }

        if *remaining_budget == 0 {
            partial = true;
            if let Some(prev) = prev_item {
                next_items.insert(item.canonical_id, prev.clone());
            }
            continue;
        }

        if let Some(prev) = prev_item {
            let _ = store.retire_superseded_pending_memory_clues(
                source,
                &prev.last_clue_thread_id,
                &item.title,
                &item.updated_title,
            );
        }

        let is_modified = prev_item.is_some();
        let title = if is_modified {
            item.updated_title
        } else {
            item.title
        };
        let change_label = if is_modified {
            "章节内容更新"
        } else {
            "新增记忆章节"
        };

        let (preview_line, final_anchors, delta_block) = match delta_lines_opt {
            Some(ref delta_lines) if !delta_lines.is_empty() => {
                let delta_text = delta_lines.join("\n");
                let first = first_meaningful_line(&delta_lines[0]);
                let preview = if first.chars().count() >= 4 {
                    first
                } else {
                    first_meaningful_line(&delta_text)
                };
                let mut d_anchors = item.base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&delta_text]) {
                    if d_anchors.len() >= 8 {
                        break;
                    }
                    if !d_anchors.iter().any(|a| a == &tok) {
                        d_anchors.push(tok);
                    }
                }
                (preview, d_anchors, Some(delta_text))
            }
            _ => (
                first_meaningful_line(&strip_html_comments(&norm_body)),
                item.anchors,
                None,
            ),
        };

        let summary = match item.summary_context {
            Some(ctx) if !ctx.trim().is_empty() => format!(
                "{change_label}（{}）：{}",
                truncate_chars(ctx.trim(), 80),
                truncate_chars(&preview_line, 180)
            ),
            _ => format!("{change_label}：{}", truncate_chars(&preview_line, 220)),
        };

        let mut snippet = String::new();
        if !item.snippet_header.trim().is_empty() {
            snippet.push_str(item.snippet_header.trim());
            snippet.push('\n');
        }
        if let Some(prev) = prev_item {
            let prev_short = &prev.content_hash[..prev.content_hash.len().min(8)];
            let next_short = &content_hash[..content_hash.len().min(8)];
            snippet.push_str(&format!("[内容哈希变更] {prev_short} -> {next_short}\n"));
        }
        if let Some(ref delta_text) = delta_block {
            snippet.push_str(&format!(
                "\n[本次新增/变更条目]\n{delta_text}\n\n[所属章节完整上下文]\n{norm_body}"
            ));
        } else {
            snippet.push('\n');
            snippet.push_str(&norm_body);
        }

        let anchors = if final_anchors.is_empty() {
            vec![format!("source:{source}")]
        } else {
            final_anchors
        };

        if let Ok(Some(_)) = store.insert_memory_clue(
            source,
            &canonical_hash_id,
            item.project_path.as_deref(),
            &item.project,
            item.signal_kind,
            &title,
            &summary,
            &anchors,
            &snippet,
        ) {
            added += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
            dedup.insert(cross_hash);
        }

        next_items.insert(
            item.canonical_id,
            MemoryCursorItem {
                heading_path: item.heading_path,
                content_hash,
                updated_at_ms: now_ms,
                body_snapshot,
                last_clue_thread_id: canonical_hash_id,
                section_dedup_key: item.section_dedup_key,
            },
        );
    }

    let extra = MemoryCursorExtra {
        schema_version: 1,
        file_sha256: file_sha256.to_string(),
        partial,
        last_rev: last_seq,
        cold_skipped: false,
        items: next_items,
    };
    let _ = store.upsert_source_cursor(&SourceCursor {
        source: source.to_string(),
        locator: locator.to_string(),
        mtime_ms,
        byte_offset,
        last_seq,
        extra_json: serde_json::to_string(&extra).unwrap_or_else(|_| "{}".to_string()),
        updated_at: String::new(),
    });

    added
}

fn should_skip_file_fast_path(
    prev_cursor: Option<&SourceCursor>,
    mtime_ms: i64,
    size: i64,
    now_ms: i64,
) -> bool {
    let Some(cur) = prev_cursor else {
        return false;
    };
    let prev_extra: MemoryCursorExtra =
        serde_json::from_str(&cur.extra_json).unwrap_or_default();
    if prev_extra.partial {
        return false;
    }
    // Within 2s of file mtime, verify file_sha256 to handle coarse filesystem timestamp granularity
    let recently_touched = (now_ms - mtime_ms).abs() <= 2_000;
    !recently_touched && mtime_ms <= cur.mtime_ms && size == cur.byte_offset
}

fn should_skip_same_file_sha(
    store: &SevoStore,
    prev_cursor: Option<&SourceCursor>,
    file_sha256: &str,
    mtime_ms: i64,
    size: i64,
    last_seq: i64,
) -> bool {
    let Some(cur) = prev_cursor else {
        return false;
    };
    let prev_extra: MemoryCursorExtra =
        serde_json::from_str(&cur.extra_json).unwrap_or_default();
    if !prev_extra.partial && !prev_extra.file_sha256.is_empty() && prev_extra.file_sha256 == file_sha256 {
        if mtime_ms != cur.mtime_ms || size != cur.byte_offset || last_seq != cur.last_seq {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: cur.source.clone(),
                locator: cur.locator.clone(),
                mtime_ms,
                byte_offset: size,
                last_seq,
                extra_json: cur.extra_json.clone(),
                updated_at: String::new(),
            });
        }
        return true;
    }
    false
}

fn first_h1_heading(markdown_body: &str) -> Option<String> {
    let mut active_fence: Option<(char, usize)> = None;
    for line in markdown_body.lines() {
        if update_fence_state(line, &mut active_fence) {
            continue;
        }
        if active_fence.is_none() {
            if let Some((1, title)) = parse_atx_heading(line) {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn scan_markdown_topic_card_file(
    store: &SevoStore,
    source: &str,
    path: &Path,
    display_label: &str,
    project: &str,
    project_path: Option<&str>,
    signal_kind: &'static str,
    title_prefix: &str,
    updated_title_prefix: &str,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    if let Some(parent) = path.parent() {
        if has_sevo_managed_marker(parent) {
            return;
        }
    }
    let Some(canonical) = resolve_rule_file_safely(path) else {
        return;
    };
    let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) else {
        return;
    };
    let locator = normalize_dir_path(&canonical.to_string_lossy());
    let prev_cursor = store.get_source_cursor(source, &locator).ok().flatten();
    let prev_extra: MemoryCursorExtra = prev_cursor
        .as_ref()
        .and_then(|c| serde_json::from_str(&c.extra_json).ok())
        .unwrap_or_default();

    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;
    let should_backfill_cold =
        allow_zero_backfill && prev_extra.cold_skipped && mtime_ms >= cutoff_ms;

    if !should_backfill_cold
        && should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms)
    {
        return;
    }

    if prev_cursor.is_none() && mtime_ms < cutoff_ms {
        let cold_extra = MemoryCursorExtra {
            schema_version: 1,
            cold_skipped: true,
            ..Default::default()
        };
        let _ = store.upsert_source_cursor(&SourceCursor {
            source: source.to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: 0,
            extra_json: serde_json::to_string(&cold_extra)
                .unwrap_or_else(|_| r#"{"coldSkipped":true}"#.to_string()),
            updated_at: String::new(),
        });
        return;
    }

    let Ok(raw) = fs::read_to_string(&canonical) else {
        return;
    };
    if is_pointer_only_markdown(&raw) || contains_managed_or_internal_marker(&raw) {
        return;
    }

    let file_sha256 = sha256_hex(raw.as_bytes());
    if !should_backfill_cold
        && should_skip_same_file_sha(store, prev_cursor.as_ref(), &file_sha256, mtime_ms, size, 0)
    {
        return;
    }

    stat.scanned_files += 1;
    let (meta, body_str) = strip_yaml_frontmatter(&raw);
    let norm_body = normalize_section_text(body_str);
    let card_body = if norm_body.chars().count() > 3200 {
        truncate_chars(&norm_body, 3199)
    } else {
        norm_body
    };

    let mut summary_ctx_parts = Vec::new();
    if let Some(ref desc) = meta.description {
        summary_ctx_parts.push(desc.clone());
    }
    if let Some(ref globs) = meta.globs {
        summary_ctx_parts.push(format!("范围: {globs}"));
    }
    let file_ctx = if summary_ctx_parts.is_empty() {
        None
    } else {
        Some(summary_ctx_parts.join(" · "))
    };

    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("记忆卡");
    let card_title = meta
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| meta.title.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map(String::from)
        .or_else(|| first_h1_heading(&card_body))
        .unwrap_or_else(|| file_stem.to_string());

    let mut anchors = vec![display_label.to_string()];
    for tok in extract_anchors_from_texts(&[&card_title, &card_body]) {
        if anchors.len() >= 8 {
            break;
        }
        if !anchors.iter().any(|a| a == &tok) {
            anchors.push(tok);
        }
    }

    let short_title = truncate_chars(&card_title, 42);
    let canonical_id = format!("topic_card:{}", display_label.to_ascii_lowercase());
    let section_dedup_key = format!("{locator}::{canonical_id}");
    let base_anchors = vec![display_label.to_string()];
    let candidate = MemoryItemCandidate {
        canonical_id,
        section_dedup_key,
        heading_path: card_title.clone(),
        project_path: project_path.map(String::from),
        project: project.to_string(),
        signal_kind,
        title: format!("{title_prefix}：{short_title}"),
        updated_title: format!("{updated_title_prefix}：{short_title}"),
        summary_context: file_ctx,
        base_anchors,
        anchors,
        body: card_body,
        snippet_header: format!("[来源] {display_label} / {card_title}"),
    };

    stat.added_clues += process_memory_items(
        store,
        source,
        &locator,
        mtime_ms,
        size,
        0,
        &file_sha256,
        prev_cursor.as_ref(),
        vec![candidate],
        now_ms,
        remaining_budget,
        dedup,
    );
}

#[allow(clippy::too_many_arguments)]
fn scan_markdown_memory_file(
    store: &SevoStore,
    source: &str,
    path: &Path,
    display_label: &str,
    project: &str,
    project_path: Option<&str>,
    signal_kind: &'static str,
    title_prefix: &str,
    updated_title_prefix: &str,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    if let Some(parent) = path.parent() {
        if has_sevo_managed_marker(parent) {
            return;
        }
    }
    let Some(canonical) = resolve_rule_file_safely(path) else {
        return;
    };
    let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) else {
        return;
    };
    let locator = normalize_dir_path(&canonical.to_string_lossy());
    let prev_cursor = store.get_source_cursor(source, &locator).ok().flatten();

    if should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms) {
        return;
    }

    let Ok(raw) = fs::read_to_string(&canonical) else {
        return;
    };
    if is_pointer_only_markdown(&raw) || contains_managed_or_internal_marker(&raw) {
        return;
    }

    let file_sha256 = sha256_hex(raw.as_bytes());
    if should_skip_same_file_sha(store, prev_cursor.as_ref(), &file_sha256, mtime_ms, size, 0) {
        return;
    }

    stat.scanned_files += 1;
    let (meta, sections) = split_markdown_sections(&raw);
    let mut summary_ctx_parts = Vec::new();
    if let Some(ref desc) = meta.description {
        summary_ctx_parts.push(desc.clone());
    }
    if let Some(ref globs) = meta.globs {
        summary_ctx_parts.push(format!("范围: {globs}"));
    }
    let file_ctx = if summary_ctx_parts.is_empty() {
        None
    } else {
        Some(summary_ctx_parts.join(" · "))
    };

    let candidates: Vec<MemoryItemCandidate> = sections
        .into_iter()
        .map(|sec| {
            let mut anchors = vec![display_label.to_string()];
            for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                if anchors.len() >= 8 {
                    break;
                }
                if !anchors.iter().any(|a| a == &tok) {
                    anchors.push(tok);
                }
            }
            let short_heading = truncate_chars(&sec.heading, 42);
            let section_dedup_key = format!("{locator}::{}", sec.canonical_id);
            MemoryItemCandidate {
                canonical_id: sec.canonical_id,
                section_dedup_key,
                heading_path: sec.heading.clone(),
                project_path: project_path.map(String::from),
                project: project.to_string(),
                signal_kind,
                title: format!("{title_prefix}：{short_heading}"),
                updated_title: format!("{updated_title_prefix}：{short_heading}"),
                summary_context: file_ctx.clone(),
                base_anchors: vec![display_label.to_string()],
                anchors,
                body: sec.body,
                snippet_header: format!("[来源] {display_label} / {}", sec.heading),
            }
        })
        .collect();

    stat.added_clues += process_memory_items(
        store,
        source,
        &locator,
        mtime_ms,
        size,
        0,
        &file_sha256,
        prev_cursor.as_ref(),
        candidates,
        now_ms,
        remaining_budget,
        dedup,
    );
}

fn collect_md_files_under(dir: &Path, max_depth: usize, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() || has_sevo_managed_marker(dir) {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            if max_depth > 0 && !is_blacklisted_dir_name(name) && !has_sevo_managed_marker(&path) {
                collect_md_files_under(&path, max_depth - 1, out);
            }
        } else {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".md") && !lower.contains(".bak") {
                out.push(path);
            }
        }
    }
}

// ==================== 5. Codex Long-Term Memory ====================

fn scan_codex_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "codex_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Codex 长期记忆目录".to_string());
        return stat;
    };

    let memory_md = root.join("memories").join("MEMORY.md");
    let agents_md = root.join("AGENTS.md");
    if !memory_md.is_file() && !agents_md.is_file() {
        stat.skipped_reason = Some("未找到 MEMORY.md 或全局 AGENTS.md".to_string());
        return stat;
    }

    // 1. Scan memories/MEMORY.md (aggregated per # Task Group)
    if let Some(canonical) = resolve_rule_file_safely(&memory_md) {
        if let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) {
            let locator = normalize_dir_path(&canonical.to_string_lossy());
            let prev_cursor = store.get_source_cursor("codex_memory", &locator).ok().flatten();
            if !should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms) {
                if let Ok(raw) = fs::read_to_string(&canonical) {
                    if !is_pointer_only_markdown(&raw) && !contains_managed_or_internal_marker(&raw) {
                        let file_sha256 = sha256_hex(raw.as_bytes());
                        if !should_skip_same_file_sha(
                            store,
                            prev_cursor.as_ref(),
                            &file_sha256,
                            mtime_ms,
                            size,
                            0,
                        ) {
                            stat.scanned_files += 1;
                            let groups = parse_codex_memory_md(&raw);
                            let candidates: Vec<MemoryItemCandidate> = if !groups.is_empty() {
                                groups
                                    .into_iter()
                                    .map(|g| {
                                        let mut anchors = vec!["~/.codex/memories/MEMORY.md".to_string()];
                                        for tok in extract_anchors_from_texts(&[&g.topic, &g.body]) {
                                            if anchors.len() >= 8 {
                                                break;
                                            }
                                            if !anchors.iter().any(|a| a == &tok) {
                                                anchors.push(tok);
                                            }
                                        }
                                        let project = classify_project_for_store(
                                            store,
                                            mappings,
                                            &anchors,
                                            g.group_cwd.as_deref(),
                                        );
                                        let short_topic = truncate_chars(&g.topic, 42);
                                        let section_dedup_key = format!("{locator}::{}", g.canonical_id);
                                        MemoryItemCandidate {
                                            canonical_id: g.canonical_id,
                                            section_dedup_key,
                                            heading_path: g.heading_path.clone(),
                                            project_path: g.group_cwd.clone(),
                                            project,
                                            signal_kind: "外部记忆",
                                            title: format!("Codex 记忆：{short_topic}"),
                                            updated_title: format!("Codex 记忆更新：{short_topic}"),
                                            summary_context: g.group_cwd.clone(),
                                            base_anchors: vec!["~/.codex/memories/MEMORY.md".to_string()],
                                            anchors,
                                            body: g.body,
                                            snippet_header: format!(
                                                "[来源] Codex MEMORY.md / {}",
                                                g.heading_path
                                            ),
                                        }
                                    })
                                    .collect()
                            } else {
                                let (_, sections) = split_markdown_sections(&raw);
                                sections
                                    .into_iter()
                                    .map(|sec| {
                                        let mut anchors = vec!["~/.codex/memories/MEMORY.md".to_string()];
                                        for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                                            if anchors.len() >= 8 {
                                                break;
                                            }
                                            if !anchors.iter().any(|a| a == &tok) {
                                                anchors.push(tok);
                                            }
                                        }
                                        let short_h = truncate_chars(&sec.heading, 42);
                                        let section_dedup_key = format!("{locator}::{}", sec.canonical_id);
                                        MemoryItemCandidate {
                                            canonical_id: sec.canonical_id,
                                            section_dedup_key,
                                            heading_path: sec.heading.clone(),
                                            project_path: None,
                                            project: "通用".to_string(),
                                            signal_kind: "外部记忆",
                                            title: format!("Codex 记忆：{short_h}"),
                                            updated_title: format!("Codex 记忆更新：{short_h}"),
                                            summary_context: None,
                                            base_anchors: vec!["~/.codex/memories/MEMORY.md".to_string()],
                                            anchors,
                                            body: sec.body,
                                            snippet_header: format!(
                                                "[来源] Codex MEMORY.md / {}",
                                                sec.heading
                                            ),
                                        }
                                    })
                                    .collect()
                            };

                            stat.added_clues += process_memory_items(
                                store,
                                "codex_memory",
                                &locator,
                                mtime_ms,
                                size,
                                0,
                                &file_sha256,
                                prev_cursor.as_ref(),
                                candidates,
                                now_ms,
                                remaining_budget,
                                dedup,
                            );
                        }
                    }
                }
            }
        }
    }

    // 2. Scan global ~/.codex/AGENTS.md
    if agents_md.is_file() {
        scan_markdown_memory_file(
            store,
            "codex_memory",
            &agents_md,
            "~/.codex/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    stat
}

// ==================== 6. TSpace Bot Memory ====================

fn read_tspace_bot_latest_rev(bots_dir: &Path, bot_id: &str) -> i64 {
    let history_path = bots_dir.join(bot_id).join("memory-history.jsonl");
    let Ok(raw) = fs::read_to_string(&history_path) else {
        return 0;
    };
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(rev) = val.get("rev").and_then(|v| v.as_i64()) {
                return rev;
            }
        }
        break;
    }
    0
}

fn extract_tspace_memory_pages(pages_val: &Value) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    match pages_val {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for slug in keys {
                let Some(val) = map.get(slug) else {
                    continue;
                };
                if let Some(s) = val.as_str() {
                    if !s.trim().is_empty() {
                        out.push((slug.clone(), slug.clone(), s.to_string()));
                    }
                } else if let Some(obj) = val.as_object() {
                    let content = obj
                        .get("content")
                        .or_else(|| obj.get("text"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !content.trim().is_empty() {
                        let title = obj
                            .get("title")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(slug)
                            .to_string();
                        out.push((slug.clone(), title, content.to_string()));
                    }
                }
            }
        }
        Value::Array(arr) => {
            for (idx, val) in arr.iter().enumerate() {
                if let Some(obj) = val.as_object() {
                    let content = obj
                        .get("content")
                        .or_else(|| obj.get("text"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if content.trim().is_empty() {
                        continue;
                    }
                    let slug = obj
                        .get("slug")
                        .or_else(|| obj.get("id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                        .unwrap_or_else(|| format!("page-{}", idx + 1));
                    let title = obj
                        .get("title")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&slug)
                        .to_string();
                    out.push((slug, title, content.to_string()));
                }
            }
        }
        _ => {}
    }
    out
}

fn is_transient_tspace_memory_heading(heading: &str) -> bool {
    matches!(heading.trim(), "进行中" | "当前进行中" | "最近的运行")
}

fn resolve_tspace_bot_project(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    existing_projects: &[String],
    anchors: &[String],
    bot_cwd: Option<&str>,
    bot_display_name: Option<&str>,
) -> String {
    let classified = classify_project_for_store(store, mappings, anchors, bot_cwd);
    if bot_cwd.is_some() || classified != "通用" {
        return classified;
    }
    let Some(name) = bot_display_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return classified;
    };
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "助手" | "bot" | "assistant" | "通用") {
        return classified;
    }
    if let Some(existing) = existing_projects
        .iter()
        .find(|p| p.eq_ignore_ascii_case(name))
    {
        return existing.clone();
    }
    if let Some(mapped) = mappings
        .iter()
        .find(|m| m.project.eq_ignore_ascii_case(name))
    {
        return mapped.project.clone();
    }
    name.to_string()
}

fn scan_tspace_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "tspace_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 TSpace 本地目录".to_string());
        return stat;
    };
    let bots_dir = root.join("bots");
    let bots_json_path = bots_dir.join("bots.json");
    if !bots_json_path.is_file() {
        stat.skipped_reason = Some("未找到 TSpace bots/bots.json".to_string());
        return stat;
    }

    let Some((bots_mtime, bots_size)) = file_mtime_and_size(&bots_json_path) else {
        return stat;
    };
    let Ok(raw_json) = fs::read_to_string(&bots_json_path) else {
        return stat;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw_json) else {
        stat.skipped_reason = Some("解析 TSpace bots.json 失败".to_string());
        return stat;
    };
    let bots = parsed
        .get("bots")
        .and_then(|v| v.as_array())
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();
    let existing_projects = store.list_projects().unwrap_or_default();

    for bot in bots {
        let Some(bot_id) = bot
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let raw_bot_name = bot
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let bot_name = raw_bot_name.unwrap_or(bot_id);
        let bot_cwd = bot
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);

        let memory_str = bot
            .get("memory")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pages = bot
            .get("memory_pages")
            .map(extract_tspace_memory_pages)
            .unwrap_or_default();

        if memory_str.trim().is_empty() && pages.is_empty() {
            continue;
        }

        let locator = format!("tspace:bot:{bot_id}");
        let latest_rev = read_tspace_bot_latest_rev(&bots_dir, bot_id);
        let prev_cursor = store.get_source_cursor("tspace_memory", &locator).ok().flatten();

        let slice_repr = serde_json::to_string(&json!({
            "memory": memory_str,
            "memory_pages": pages,
        }))
        .unwrap_or_default();
        let slice_sha = sha256_hex(slice_repr.as_bytes());

        if let Some(ref cur) = prev_cursor {
            let prev_extra: MemoryCursorExtra =
                serde_json::from_str(&cur.extra_json).unwrap_or_default();
            let recently_touched = (now_ms - bots_mtime).abs() <= 2_000;
            if !prev_extra.partial
                && !recently_touched
                && bots_mtime <= cur.mtime_ms
                && latest_rev <= cur.last_seq
            {
                continue;
            }
            if should_skip_same_file_sha(
                store,
                Some(cur),
                &slice_sha,
                bots_mtime,
                bots_size,
                latest_rev,
            ) {
                continue;
            }
        }

        stat.scanned_files += 1;
        let mut candidates = Vec::new();

        if !memory_str.trim().is_empty() && !contains_managed_or_internal_marker(memory_str) {
            let (_, sections) = split_markdown_sections(memory_str);
            for sec in sections {
                if is_transient_tspace_memory_heading(&sec.heading) {
                    continue;
                }
                let base_anchors = vec![format!("tspace:bot:{bot_id}"), "bots.json".to_string()];
                let mut anchors = base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let project = resolve_tspace_bot_project(
                    store,
                    mappings,
                    &existing_projects,
                    &anchors,
                    bot_cwd.as_deref(),
                    raw_bot_name,
                );
                let heading_display = format!("{bot_name} · {}", sec.heading);
                let short_h = truncate_chars(&heading_display, 42);
                let canonical_id = format!("memory::{}", sec.canonical_id);
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: heading_display.clone(),
                    project_path: bot_cwd.clone(),
                    project,
                    signal_kind: "外部记忆",
                    title: format!("TSpace 记忆：{short_h}"),
                    updated_title: format!("TSpace 记忆更新：{short_h}"),
                    summary_context: bot_cwd.clone(),
                    base_anchors,
                    anchors,
                    body: sec.body,
                    snippet_header: format!("[来源] TSpace 助手({bot_name}) / {}", sec.heading),
                });
            }
        }

        for (slug, page_title, page_content) in pages {
            if contains_managed_or_internal_marker(&page_content) {
                continue;
            }
            let (_, sections) = split_markdown_sections(&page_content);
            for sec in sections {
                if is_transient_tspace_memory_heading(&sec.heading) {
                    continue;
                }
                let base_anchors = vec![format!("tspace:bot:{bot_id}"), format!("page:{slug}")];
                let mut anchors = base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&page_title, &sec.heading, &sec.body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let project = resolve_tspace_bot_project(
                    store,
                    mappings,
                    &existing_projects,
                    &anchors,
                    bot_cwd.as_deref(),
                    raw_bot_name,
                );
                let heading_display = format!("{bot_name} · {page_title} / {}", sec.heading);
                let short_h = truncate_chars(&heading_display, 42);
                let canonical_id = format!("page::{slug}::{}", sec.canonical_id);
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: heading_display.clone(),
                    project_path: bot_cwd.clone(),
                    project,
                    signal_kind: "外部记忆",
                    title: format!("TSpace 记忆：{short_h}"),
                    updated_title: format!("TSpace 记忆更新：{short_h}"),
                    summary_context: bot_cwd.clone(),
                    base_anchors,
                    anchors,
                    body: sec.body,
                    snippet_header: format!(
                        "[来源] TSpace 助手({bot_name}) 主题页 {page_title} / {}",
                        sec.heading
                    ),
                });
            }
        }

        stat.added_clues += process_memory_items(
            store,
            "tspace_memory",
            &locator,
            bots_mtime,
            bots_size,
            latest_rev,
            &slice_sha,
            prev_cursor.as_ref(),
            candidates,
            now_ms,
            remaining_budget,
            dedup,
        );
    }

    stat
}

// ==================== 7. Claude Code Memory & Rules ====================

fn resolve_claude_project_slug(
    mappings: &[ProjectMappingRecord],
    proj_slug: &str,
) -> String {
    let lower_slug = proj_slug.trim().to_ascii_lowercase();
    if lower_slug.is_empty() {
        return "通用".to_string();
    }
    for m in mappings {
        let norm = normalize_dir_path(&m.dir_path).to_ascii_lowercase();
        let encoded = norm
            .replace(":/", "--")
            .replace('/', "-")
            .replace('\\', "-");
        if encoded == lower_slug || lower_slug.ends_with(&format!("-{}", m.project.to_ascii_lowercase())) {
            return m.project.clone();
        }
    }
    "通用".to_string()
}

fn scan_claude_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "claude_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Claude Code 本地目录".to_string());
        return stat;
    };

    let claude_md = root.join("CLAUDE.md");
    let rules_dir = root.join("rules");
    let projects_dir = root.join("projects");
    if !claude_md.is_file() && !rules_dir.is_dir() && !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 CLAUDE.md、rules 或 projects 目录".to_string());
        return stat;
    }

    if claude_md.is_file() {
        scan_markdown_memory_file(
            store,
            "claude_memory",
            &claude_md,
            "~/.claude/CLAUDE.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if rules_dir.is_dir() {
        let mut rule_files = Vec::new();
        collect_md_files_under(&rules_dir, 2, &mut rule_files);
        for file in rule_files {
            let rel = file
                .strip_prefix(root)
                .map(|p| format!("~/.claude/{}", p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|_| file.to_string_lossy().to_string());
            scan_markdown_memory_file(
                store,
                "claude_memory",
                &file,
                &rel,
                "通用",
                None,
                "外部记忆",
                "外部规则",
                "外部规则更新",
                now_ms,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    if projects_dir.is_dir() {
        let mut proj_entries: Vec<PathBuf> = fs::read_dir(&projects_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        proj_entries.sort();
        for proj_dir in proj_entries {
            if *remaining_budget == 0 {
                break;
            }
            if !proj_dir.is_dir() || has_sevo_managed_marker(&proj_dir) {
                continue;
            }
            let mem_dir = proj_dir.join("memory");
            if !mem_dir.is_dir() {
                continue;
            }
            let proj_slug = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let project = resolve_claude_project_slug(mappings, proj_slug);
            let mut mem_files = Vec::new();
            collect_md_files_under(&mem_dir, 2, &mut mem_files);
            for file in mem_files {
                if *remaining_budget == 0 {
                    break;
                }
                let fname = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
                // MEMORY.md in Claude project memory dir is purely a link index of sibling topic cards
                if fname.eq_ignore_ascii_case("MEMORY.md") {
                    continue;
                }
                let rel = file
                    .strip_prefix(root)
                    .map(|p| format!("~/.claude/{}", p.to_string_lossy().replace('\\', "/")))
                    .unwrap_or_else(|_| file.to_string_lossy().to_string());
                scan_markdown_topic_card_file(
                    store,
                    "claude_memory",
                    &file,
                    &rel,
                    &project,
                    None,
                    "外部记忆",
                    "Claude 记忆",
                    "Claude 记忆更新",
                    now_ms,
                    allow_zero_backfill,
                    remaining_budget,
                    dedup,
                    &mut stat,
                );
            }
        }
    }

    stat
}

// ==================== 8. Gemini / Antigravity Global Rules ====================

fn scan_gemini_memory(
    store: &SevoStore,
    _mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "gemini_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Gemini 本地目录".to_string());
        return stat;
    };

    let gemini_md = root.join("GEMINI.md");
    let config_rules_dir = root.join("config").join("rules");
    if !gemini_md.is_file() && !config_rules_dir.is_dir() {
        stat.skipped_reason = Some("未找到 GEMINI.md 或 config/rules 目录".to_string());
        return stat;
    }

    if gemini_md.is_file() {
        scan_markdown_memory_file(
            store,
            "gemini_memory",
            &gemini_md,
            "~/.gemini/GEMINI.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if config_rules_dir.is_dir() {
        let mut rule_files = Vec::new();
        collect_md_files_under(&config_rules_dir, 2, &mut rule_files);
        for file in rule_files {
            let rel = file
                .strip_prefix(root)
                .map(|p| format!("~/.gemini/{}", p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|_| file.to_string_lossy().to_string());
            scan_markdown_memory_file(
                store,
                "gemini_memory",
                &file,
                &rel,
                "通用",
                None,
                "外部记忆",
                "外部规则",
                "外部规则更新",
                now_ms,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    stat
}

// ==================== 9. OpenCode / Pi Global Rules ====================

fn scan_opencode_memory(
    store: &SevoStore,
    _mappings: &[ProjectMappingRecord],
    opencode_root: Option<&Path>,
    pi_root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "opencode_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };

    let oc_agents = opencode_root.map(|r| r.join("AGENTS.md")).filter(|p| p.is_file());
    let pi_agents = pi_root
        .map(|r| r.join("agent").join("AGENTS.md"))
        .filter(|p| p.is_file());

    if oc_agents.is_none() && pi_agents.is_none() {
        stat.skipped_reason = Some("未找到 OpenCode 或 Pi 全局 AGENTS.md".to_string());
        return stat;
    }

    if let Some(path) = oc_agents {
        scan_markdown_memory_file(
            store,
            "opencode_memory",
            &path,
            "~/.config/opencode/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if let Some(path) = pi_agents {
        scan_markdown_memory_file(
            store,
            "opencode_memory",
            &path,
            "~/.pi/agent/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    stat
}

// ==================== 9.5 ZCode Long-Term Memory & Global Rules ====================

fn extract_zcode_origin_session_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start_matches('\u{feff}');
    if !trimmed.starts_with("---") {
        return None;
    }
    for line in trimmed.lines().skip(1).take(30) {
        let lt = line.trim();
        if lt == "---" {
            break;
        }
        if let Some(rest) = lt.strip_prefix("originSessionId:") {
            let sid = rest.trim().trim_matches(|c| c == '"' || c == '\'');
            if !sid.is_empty() {
                return Some(sid.to_string());
            }
        }
    }
    None
}

fn strip_zcode_memory_dir_hash(dir_name: &str) -> Option<&str> {
    // Strip trailing -<16 hex chars>, e.g. "demo-app-14501dd5ef6eebf6" -> "demo-app"
    let (prefix, suffix) = dir_name.rsplit_once('-')?;
    if suffix.len() == 16 && suffix.chars().all(|c| c.is_ascii_hexdigit()) {
        // Skip ephemeral numeric-timestamp workspace directories like "1792740058065-c5be72eb-..."
        let first_seg = prefix.split('-').next().unwrap_or("");
        if first_seg.len() >= 10 && first_seg.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if !prefix.is_empty() {
            return Some(prefix);
        }
    }
    None
}

fn load_zcode_session_dir_map(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let db_path = root.join("cli").join("db").join("db.sqlite");
    if !db_path.is_file() {
        return map;
    }
    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, COALESCE(owner_project_path, directory, path, '') FROM session WHERE time_deleted IS NULL",
    ) else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        for (sid, dir) in rows.flatten() {
            if !dir.trim().is_empty() && !is_zcode_ephemeral_workspace(&dir) {
                map.insert(sid, dir);
            }
        }
    }
    map
}

fn scan_zcode_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "zcode_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 ZCode 本地目录".to_string());
        return stat;
    };

    let agents_md = root.join("AGENTS.md");
    let projects_dir = root.join("cli").join("memories").join("projects");
    if !agents_md.is_file() && !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 ZCode AGENTS.md 或 cli/memories/projects 目录".to_string());
        return stat;
    }

    if agents_md.is_file() {
        scan_markdown_memory_file(
            store,
            "zcode_memory",
            &agents_md,
            "~/.zcode/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if projects_dir.is_dir() {
        let session_dir_map = load_zcode_session_dir_map(root);
        let identities = store.list_project_identities().unwrap_or_default();
        let mut proj_entries: Vec<PathBuf> = fs::read_dir(&projects_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        proj_entries.sort();

        for proj_dir in proj_entries {
            if *remaining_budget == 0 {
                break;
            }
            if !proj_dir.is_dir() || has_sevo_managed_marker(&proj_dir) {
                continue;
            }
            let mem_dir = proj_dir.join("memory");
            if !mem_dir.is_dir() {
                continue;
            }
            let dir_name = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let slug_fallback = strip_zcode_memory_dir_hash(dir_name)
                .map(|slug| resolve_claude_project_slug(mappings, slug))
                .unwrap_or_else(|| "通用".to_string());

            let mut mem_files = Vec::new();
            collect_md_files_under(&mem_dir, 2, &mut mem_files);
            for file in mem_files {
                if *remaining_budget == 0 {
                    break;
                }
                let fname = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
                // MEMORY.md in ZCode project memory dir is purely a link index of sibling topic cards
                if fname.eq_ignore_ascii_case("MEMORY.md") {
                    continue;
                }

                let mut resolved_project = slug_fallback.clone();
                let mut resolved_path: Option<String> = None;
                if let Ok(raw_head) = fs::read_to_string(&file) {
                    if let Some(sid) = extract_zcode_origin_session_id(&raw_head) {
                        if let Some(sess_dir) = session_dir_map.get(&sid) {
                            resolved_project = classify_project_with_context(
                                mappings,
                                &identities,
                                &[],
                                Some(sess_dir.as_str()),
                            );
                            resolved_path = Some(sess_dir.clone());
                        }
                    }
                }

                let rel = file
                    .strip_prefix(root)
                    .map(|p| format!("~/.zcode/{}", p.to_string_lossy().replace('\\', "/")))
                    .unwrap_or_else(|_| file.to_string_lossy().to_string());

                scan_markdown_topic_card_file(
                    store,
                    "zcode_memory",
                    &file,
                    &rel,
                    &resolved_project,
                    resolved_path.as_deref(),
                    "外部记忆",
                    "ZCode 记忆",
                    "ZCode 记忆更新",
                    now_ms,
                    allow_zero_backfill,
                    remaining_budget,
                    dedup,
                    &mut stat,
                );
            }
        }
    }

    stat
}

// ==================== 10. Cursor Personal Memories ====================

fn scan_cursor_item_table_memories(
    store: &SevoStore,
    cursor_root: &Path,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    let db_path = cursor_root.join("globalStorage").join("state.vscdb");
    if !db_path.is_file() {
        return;
    }
    let wal_path = cursor_root.join("globalStorage").join("state.vscdb-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return;
    };

    // Strict key whitelist on ItemTable only (NEVER scan cursorDiskKV or secret://*)
    let Ok(mut stmt) = conn.prepare(
        "SELECT key, value FROM ItemTable
         WHERE key IN ('aicontext.personalContext', 'cursor/pendingMemories')",
    ) else {
        return;
    };

    let rows: Vec<(String, String)> = match stmt.query_map([], |row| {
        let key: String = row.get(0)?;
        let val = match row.get_ref(1)? {
            ValueRef::Text(b) => String::from_utf8_lossy(b).to_string(),
            ValueRef::Blob(b) => String::from_utf8_lossy(b).to_string(),
            _ => String::new(),
        };
        Ok((key, val))
    }) {
        Ok(iter) => iter.flatten().collect(),
        Err(_) => return,
    };

    for (key, raw_val) in rows {
        let trimmed = raw_val.trim();
        if trimmed.is_empty() {
            continue;
        }
        if key == "aicontext.personalContext" {
            let locator = "cursor:global:aicontext.personalContext";
            let prev_cursor = store
                .get_source_cursor("cursor_and_repo_rules", locator)
                .ok()
                .flatten();
            let slice_sha = sha256_hex(trimmed.as_bytes());
            if should_skip_same_file_sha(
                store,
                prev_cursor.as_ref(),
                &slice_sha,
                combined_mtime,
                trimmed.len() as i64,
                0,
            ) {
                continue;
            }
            if contains_managed_or_internal_marker(trimmed) {
                continue;
            }
            stat.scanned_files += 1;
            let (_, sections) = split_markdown_sections(trimmed);
            let candidates: Vec<MemoryItemCandidate> = sections
                .into_iter()
                .map(|sec| {
                    let mut anchors = vec!["cursor:aicontext.personalContext".to_string()];
                    for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                        if anchors.len() >= 8 {
                            break;
                        }
                        if !anchors.iter().any(|a| a == &tok) {
                            anchors.push(tok);
                        }
                    }
                    let short_h = truncate_chars(&sec.heading, 42);
                    let canonical_id = format!("personal::{}", sec.canonical_id);
                    let section_dedup_key = format!("{locator}::{canonical_id}");
                    MemoryItemCandidate {
                        canonical_id,
                        section_dedup_key,
                        heading_path: format!("Cursor 个人规则 / {}", sec.heading),
                        project_path: None,
                        project: "通用".to_string(),
                        signal_kind: "外部记忆",
                        title: format!("Cursor 个人规则：{short_h}"),
                        updated_title: format!("Cursor 个人规则更新：{short_h}"),
                        summary_context: Some("Cursor 全局个人规则".to_string()),
                        base_anchors: vec!["cursor:aicontext.personalContext".to_string()],
                        anchors,
                        body: sec.body,
                        snippet_header: "[来源] Cursor state.vscdb / aicontext.personalContext"
                            .to_string(),
                    }
                })
                .collect();

            stat.added_clues += process_memory_items(
                store,
                "cursor_and_repo_rules",
                locator,
                combined_mtime,
                trimmed.len() as i64,
                0,
                &slice_sha,
                prev_cursor.as_ref(),
                candidates,
                now_ms,
                remaining_budget,
                dedup,
            );
        } else if key == "cursor/pendingMemories" {
            let locator = "cursor:global:pendingMemories";
            let prev_cursor = store
                .get_source_cursor("cursor_and_repo_rules", locator)
                .ok()
                .flatten();
            let slice_sha = sha256_hex(trimmed.as_bytes());
            if should_skip_same_file_sha(
                store,
                prev_cursor.as_ref(),
                &slice_sha,
                combined_mtime,
                trimmed.len() as i64,
                0,
            ) {
                continue;
            }
            let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if arr.is_empty() {
                continue;
            }
            stat.scanned_files += 1;
            let mut candidates = Vec::new();
            for item in arr {
                let mem_title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let mem_body = item
                    .get("memory")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if mem_body.is_empty() && mem_title.is_empty() {
                    continue;
                }
                if contains_managed_or_internal_marker(mem_body)
                    || contains_managed_or_internal_marker(mem_title)
                {
                    continue;
                }
                let combined_body = if mem_title.is_empty() {
                    mem_body.to_string()
                } else if mem_body.is_empty() {
                    mem_title.to_string()
                } else {
                    format!("{mem_title}\n\n{mem_body}")
                };
                let canonical_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("pending-{}", &sha256_hex(combined_body.as_bytes())[..12]));
                let display_title = if !mem_title.is_empty() {
                    mem_title.to_string()
                } else {
                    first_meaningful_line(mem_body)
                };
                let short_t = truncate_chars(&display_title, 42);
                let mut anchors = vec!["cursor:pendingMemories".to_string()];
                for tok in extract_anchors_from_texts(&[mem_title, mem_body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: format!("Cursor 候选记忆 / {display_title}"),
                    project_path: None,
                    project: "通用".to_string(),
                    signal_kind: "外部记忆",
                    title: format!("Cursor 候选记忆：{short_t}"),
                    updated_title: format!("Cursor 候选记忆更新：{short_t}"),
                    summary_context: Some("Cursor 待确认候选记忆".to_string()),
                    base_anchors: vec!["cursor:pendingMemories".to_string()],
                    anchors,
                    body: combined_body,
                    snippet_header: "[来源] Cursor state.vscdb / cursor/pendingMemories（候选）"
                        .to_string(),
                });
            }

            stat.added_clues += process_memory_items(
                store,
                "cursor_and_repo_rules",
                locator,
                combined_mtime,
                trimmed.len() as i64,
                0,
                &slice_sha,
                prev_cursor.as_ref(),
                candidates,
                now_ms,
                remaining_budget,
                dedup,
            );
        }
    }
}

fn scan_cursor_and_repo_rules(
    store: &SevoStore,
    cursor_root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "cursor_and_repo_rules".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };

    let has_cursor = cursor_root
        .map(|r| r.join("globalStorage").join("state.vscdb").is_file())
        .unwrap_or(false);

    if !has_cursor {
        stat.skipped_reason = Some("未检测到 Cursor 本地数据库".to_string());
        return stat;
    }

    // 仅扫描 Cursor ItemTable 中的全局个人偏好与候选记忆，不再采集项目内受 Git 管理的静态规则文件
    if let Some(root) = cursor_root.filter(|p| p.exists()) {
        scan_cursor_item_table_memories(store, root, now_ms, remaining_budget, dedup, &mut stat);
    }

    stat
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COLL_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(name: &str) -> Self {
            let id = COLL_TEST_SEQ.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "sevo-collector-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn test_project_classification_and_system_message_noise_filtering() {
        // Without explicit mappings or .git on disk, leaf non-generic folder name is used
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\app-mobile")),
            "app-mobile"
        );
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\backend-api")),
            "backend-api"
        );
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\my-tool.code-workspace")),
            "my-tool"
        );
        assert_eq!(classify_project(Some(r"E:\workspace\work")), "通用");
        assert_eq!(classify_project(Some(r"E:\workspace")), "通用");
        assert_eq!(classify_project(None), "通用");

        // Pure system notification containing correction keywords must be filtered out
        assert!(clean_user_message("<SYSTEM_MESSAGE>子任务状态不对，请不要用旧接口</SYSTEM_MESSAGE>").is_none());
        assert!(clean_user_message("[TSpace 子任务通知] 检查错了项，请忽略").is_none());

        // Real user message wrapped after <tspace-mode> must be unwrapped cleanly
        let wrapped = "<tspace-mode v=\"1\">不要用 Markdown 表格</tspace-mode>不对，日志字段写反了，应该是 pc_client_id";
        let cleaned = clean_user_message(wrapped).expect("wrapped real user text");
        assert_eq!(cleaned, "不对，日志字段写反了，应该是 pc_client_id");
        assert!(is_high_signal_user_directive(&cleaned));

        // TSpace mode header alone containing "不要用" with benign user text must NOT trigger correction
        let benign = "<tspace-mode v=\"1\">不要用 Markdown 表格</tspace-mode>请帮我看看今天有几个需求";
        let cleaned_benign = clean_user_message(benign).expect("benign user text");
        assert!(!is_high_signal_user_directive(&cleaned_benign));
    }

    #[test]
    fn test_four_sources_incremental_collection_dedup_and_anti_self_ingestion() {
        let tmp = TestTempDir::new("four-sources");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Explicitly bind two repos via generic project_mappings; leave others unmapped to verify fallback
        store
            .add_project_path("桌面端产品", r"E:\workspace\work\desktop-app")
            .expect("bind desktop-app");
        store
            .add_project_path("Sevo", r"E:\workspace\work\sevo")
            .expect("bind sevo");

        // ---------- 1. Antigravity fixture (with shared UUID for cross-source dedup + RUNNING tail + internal run) ----------
        let ag_root = tmp.path.join("antigravity");
        fs::create_dir_all(&ag_root).unwrap();
        let ag_db = ag_root.join("conversation_summaries.db");
        {
            let conn = Connection::open(&ag_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversation_summaries (
                    conversation_id TEXT PRIMARY KEY,
                    workspace_uris TEXT
                );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_summaries (conversation_id, workspace_uris) VALUES (?1, ?2)",
                params![
                    "shared-uuid-1001",
                    r#"["file:///E:/workspace/work/desktop-app"]"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_summaries (conversation_id, workspace_uris) VALUES (?1, ?2)",
                params![
                    "internal-uuid-9999",
                    r#"["file:///E:/workspace/work/sevo"]"#
                ],
            )
            .unwrap();
        }

        let ag_shared_log = ag_root
            .join("brain")
            .join("shared-uuid-1001")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(ag_shared_log.parent().unwrap()).unwrap();
        fs::write(
            &ag_shared_log,
            concat!(
                "{\"step_index\":0,\"source\":\"SYSTEM\",\"type\":\"SYSTEM_MESSAGE\",\"status\":\"DONE\",\"content\":\"<SYSTEM_MESSAGE>不对，系统自动通知不要用旧版</SYSTEM_MESSAGE>\"}\n",
                "{\"step_index\":1,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"不对，PC 端掉线日志字段搞混了，应该是 `pc_client_id`，在 `src/main/telemetry.ts` 里\"}\n",
                "{\"step_index\":2,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"确认已在 `src/main/telemetry.ts` 核实，PC 端固定上报 `pc_client_id`，移动端为 `mobile_device_id`。\"}\n",
                "{\"step_index\":3,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"RUNNING\",\"content\":\"不对，这条还在生成中不要提前推进游标\"}\n"
            ),
        )
        .unwrap();

        // Antigravity internal curator run must be completely skipped
        let ag_internal_log = ag_root
            .join("brain")
            .join("internal-uuid-9999")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(ag_internal_log.parent().unwrap()).unwrap();
        fs::write(
            &ag_internal_log,
            "{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"<!-- SEVO_EDITOR_INTERNAL_RUN -->\\n不对，这是内部总编自跑测试，严禁自吞\"}\n",
        )
        .unwrap();

        // ---------- 2. TSpace fixture (overlapping shared-uuid-1001 + exclusive chat-pi session) ----------
        let ts_root = tmp.path.join("tspace");
        fs::create_dir_all(ts_root.join("workspaces").join("ws-mobile")).unwrap();
        fs::write(
            ts_root.join("workspaces").join("ws-mobile").join("workspace.json"),
            r#"{"project_path":"E:\\workspace\\work\\mobile-app","name":"mobile"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("sessions")).unwrap();
        // Overlapping session with same external_id = shared-uuid-1001
        fs::write(
            ts_root.join("sessions").join("chat-antigravity-dup.json"),
            r#"{"name":"chat-antigravity-dup","external_id":"shared-uuid-1001","cwd":"E:\\workspace\\work\\desktop-app"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-antigravity-dup")).unwrap();
        fs::write(
            ts_root.join("agent_threads").join("chat-antigravity-dup").join("snapshot.json"),
            r#"{"seq":5,"thread_id":"shared-uuid-1001","items":[
                {"type":"userMessage","text":"不对，PC 端掉线日志字段搞混了，应该是 `pc_client_id`，在 `src/main/telemetry.ts` 里","status":"completed"},
                {"type":"agentMessage","text":"确认已在 `src/main/telemetry.ts` 核实，PC 端固定上报 `pc_client_id`。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        // Exclusive TSpace chat-pi session with repeated tool errors then fix
        fs::write(
            ts_root.join("sessions").join("chat-pi-excl.json"),
            r#"{"name":"chat-pi-excl","workspace_id":"ws-mobile"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-pi-excl")).unwrap();
        fs::write(
            ts_root.join("agent_threads").join("chat-pi-excl").join("snapshot.json"),
            r#"{"seq":10,"thread_id":"pi-thread-2002","items":[
                {"type":"userMessage","text":"排查移动端灰度打包报错","status":"completed"},
                {"type":"mcpToolCall","tool":"run_command","result":"gradle build failed: missing signing key","error":true,"status":"failed"},
                {"type":"mcpToolCall","tool":"run_command","result":"gradle build failed: wrong keystore alias","error":true,"status":"failed"},
                {"type":"mcpToolCall","tool":"run_command","result":"BUILD SUCCESSFUL","error":false,"status":"completed"},
                {"type":"agentMessage","text":"已修复打包问题，原因是 `android/app/build.gradle` 里的 keystore alias 写错，更新配置后编译通过，联系 13800138000 勿留明文。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        // ---------- 3. Codex fixture ----------
        let codex_root = tmp.path.join("codex");
        let codex_day = codex_root.join("sessions").join("2026").join("12").join("02");
        fs::create_dir_all(&codex_day).unwrap();
        let codex_rollout = codex_day.join("rollout-2026-12-02T10-00-00-codex-uuid-3003.jsonl");
        fs::write(
            &codex_rollout,
            concat!(
                "{\"timestamp\":\"2026-12-02T10:00:00Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{\"session_id\":\"codex-uuid-3003\",\"cwd\":\"E:\\\\workspace\\\\work\\\\order-service\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:01Z\",\"ordinal\":1,\"type\":\"world_state\",\"payload\":{\"huge\":\"ignored\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:02Z\",\"ordinal\":2,\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"type\":\"input_text\",\"text\":\"不要用系统提示词误判\"}]}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:03Z\",\"ordinal\":3,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c1\",\"output\":\"Process exited with code 1\\nTypeError in src/order/export.ts\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:04Z\",\"ordinal\":4,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c2\",\"output\":\"Process exited with code 1\\nTimeout in logs-east query\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:05Z\",\"ordinal\":5,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c3\",\"output\":\"Process exited with code 0\\nAll tests passed\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:06Z\",\"ordinal\":6,\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"last_agent_message\":\"已修复 `src/order/export.ts` 导出超时，补齐 7 天分片范围后验证通过。\"}}\n"
            ),
        )
        .unwrap();

        // ---------- 4. Cursor fixture (globalStorage/state.vscdb with composerHeaders + cursorDiskKV _v=18 NAL) ----------
        let cursor_root = tmp.path.join("cursor");
        fs::create_dir_all(cursor_root.join("globalStorage")).unwrap();
        fs::create_dir_all(cursor_root.join("workspaceStorage").join("ws-hash-01")).unwrap();
        fs::write(
            cursor_root
                .join("workspaceStorage")
                .join("ws-hash-01")
                .join("workspace.json"),
            r#"{"folder":"file:///e%3A/workspace/work/sevo"}"#,
        )
        .unwrap();
        let cursor_db = cursor_root.join("globalStorage").join("state.vscdb");
        {
            let conn = Connection::open(&cursor_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE composerHeaders (
                    composerId TEXT PRIMARY KEY,
                    workspaceId TEXT,
                    createdAt INTEGER,
                    lastUpdatedAt INTEGER,
                    isArchived INTEGER,
                    isSubagent INTEGER,
                    recency INTEGER,
                    checkpointAt INTEGER,
                    value TEXT,
                    subagentTypeName TEXT
                );
                CREATE TABLE cursorDiskKV (
                    key TEXT UNIQUE ON CONFLICT REPLACE,
                    value BLOB
                );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    "comp-4004",
                    "ws-hash-01",
                    now_ms - 60_000,
                    now_ms - 10_000,
                    r#"{"name":"Cursor 排查会话"}"#
                ],
            )
            .unwrap();
            // Old composer > COLD_START_WINDOW_MS (14d) ago must be skipped on cold start
            conn.execute(
                "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    "comp-old-999",
                    "ws-hash-01",
                    now_ms - 21 * 24 * 3600 * 1000,
                    now_ms - 20 * 24 * 3600 * 1000,
                    r#"{"name":"陈旧历史会话"}"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-4004:b1",
                    format!(
                        r#"{{"type":1,"bubbleId":"b1","startedAtMs":{},"text":"不要用 LIKE 查 cursorDiskKV，应该用主键前缀范围索引 `src-tauri/src/collector.rs`"}}"#,
                        now_ms - 30_000
                    )
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-4004:b2",
                    format!(
                        r#"{{"type":2,"bubbleId":"b2","startedAtMs":{},"text":"已改为 B-tree 前缀范围查询 `key >= 'bubbleId:' || ?1 || ':'`，避免 1.97GB 全表扫描。"}}"#,
                        now_ms - 20_000
                    )
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-old-999:b1",
                    format!(
                        r#"{{"type":1,"bubbleId":"b1","startedAtMs":{},"text":"不对，这条是四天前的陈旧纠正"}}"#,
                        now_ms - 96 * 3600 * 1000
                    )
                ],
            )
            .unwrap();
        }

        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            antigravity_root: Some(ag_root),
            codex_root: Some(codex_root),
            cursor_root: Some(cursor_root),
            ..Default::default()
        };

        // First scan: should collect exactly 4 clues (1 antigravity, 1 codex, 1 cursor, 1 tspace exclusive)
        let first = scan_sessions_with_roots(&store, &roots, None, now_ms).expect("first scan");
        assert_eq!(first.total_added, 4, "stats: {:?}", first.sources);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 4);

        // Antigravity captured shared-uuid-1001 (mapped to 桌面端产品), TSpace duplicate was deduped
        let ag_clues: Vec<_> = clues.iter().filter(|c| c.source == "antigravity").collect();
        assert_eq!(ag_clues.len(), 1);
        assert_eq!(ag_clues[0].project, "桌面端产品");
        assert_eq!(ag_clues[0].signal_kind, "用户纠正");
        assert_eq!(
            ag_clues[0].canonical_thread_id.as_deref(),
            Some("shared-uuid-1001")
        );

        // TSpace captured exclusive chat-pi session (unmapped -> folder name mobile-app) without redacting snippet text
        let ts_clues: Vec<_> = clues.iter().filter(|c| c.source == "tspace").collect();
        assert_eq!(ts_clues.len(), 1);
        assert_eq!(ts_clues[0].project, "mobile-app");
        assert_eq!(ts_clues[0].signal_kind, "踩坑排障");
        assert!(ts_clues[0].snippet.contains("13800138000"));
        assert!(!ts_clues[0].snippet.contains("[REDACTED]"));

        // Codex captured order-service troubleshooting clue
        let codex_clues: Vec<_> = clues.iter().filter(|c| c.source == "codex").collect();
        assert_eq!(codex_clues.len(), 1);
        assert_eq!(codex_clues[0].project, "order-service");
        assert_eq!(codex_clues[0].signal_kind, "踩坑排障");

        // Cursor captured sevo -> Sevo (via explicit mapping) clue and skipped >48h old composer
        let cursor_clues: Vec<_> = clues.iter().filter(|c| c.source == "cursor").collect();
        assert_eq!(cursor_clues.len(), 1);
        assert_eq!(cursor_clues[0].project, "Sevo");
        assert_eq!(cursor_clues[0].signal_kind, "用户纠正");

        // Internal run clue must NEVER exist
        assert!(clues
            .iter()
            .all(|c| !c.snippet.contains("SEVO_EDITOR_INTERNAL_RUN")
                && !c.title.contains("内部总编自跑")));

        // Second scan with no file modifications must add 0 clues (idempotent cursors!)
        let second =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 5_000).expect("second scan");
        assert_eq!(second.total_added, 0);
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 4);
    }

    #[test]
    fn test_parent_cwd_resolves_child_repo_via_existing_anchor_paths() {
        let tmp = TestTempDir::new("parent-cwd-anchor");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Create a generic parent dir `work` containing two child Git repos
        let parent_work = tmp.path.join("work");
        let child_repo_a = parent_work.join("billing-engine");
        let child_repo_b = parent_work.join("payment-gateway");
        fs::create_dir_all(child_repo_a.join(".git")).unwrap();
        fs::create_dir_all(child_repo_a.join("src")).unwrap();
        let file_a = child_repo_a.join("src").join("invoice.rs");
        fs::write(&file_a, "pub fn calc() {}").unwrap();

        fs::create_dir_all(child_repo_b.join(".git")).unwrap();
        fs::create_dir_all(child_repo_b.join("src")).unwrap();
        let file_b = child_repo_b.join("src").join("checkout.ts");
        fs::write(&file_b, "export const pay = () => {}").unwrap();

        // Map child_repo_b explicitly; leave child_repo_a unmapped (Git auto-discovery)
        store
            .add_project_path("支付中心", &child_repo_b.to_string_lossy())
            .expect("bind payment-gateway");

        // Codex session opened at generic parent `.../work`, but conversation mentions real child files
        let codex_root = tmp.path.join("codex");
        let codex_day = codex_root.join("sessions").join("2026").join("12").join("02");
        fs::create_dir_all(&codex_day).unwrap();
        let parent_cwd_json = serde_json::to_string(&parent_work.to_string_lossy().to_string()).unwrap();
        let abs_file_b_json = file_b.to_string_lossy().replace('\\', "/");

        let rollout = codex_day.join("rollout-2026-12-02T11-00-00-parent-cwd.jsonl");
        fs::write(
            &rollout,
            format!(
                concat!(
                    "{{\"timestamp\":\"2026-12-02T11:00:00Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"parent-cwd-1\",\"cwd\":{cwd}}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:01Z\",\"ordinal\":1,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"不对，计费税率字段搞混了，看 `billing-engine/src/invoice.rs` 应该是 tax_cents\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:02Z\",\"ordinal\":2,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"已在 `billing-engine/src/invoice.rs` 核实，税额字段固定为 tax_cents。\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:03Z\",\"ordinal\":3,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"错了，支付回调签名校验在 `{file_b}` 里应该用 hmac_sha256\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:04Z\",\"ordinal\":4,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"已确认 `{file_b}` 使用 hmac_sha256 验签。\"}}]}}}}\n"
                ),
                cwd = parent_cwd_json,
                file_b = abs_file_b_json,
            ),
        )
        .unwrap();

        let roots = CollectorRoots {
            tspace_root: None,
            antigravity_root: None,
            codex_root: Some(codex_root),
            cursor_root: None,
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex".to_string()]),
            now_ms,
        )
        .expect("scan codex");
        assert_eq!(res.total_added, 2);

        let clues = store.list_clues(Some("pending")).unwrap();
        let invoice_clue = clues
            .iter()
            .find(|c| c.snippet.contains("tax_cents"))
            .expect("billing clue");
        assert_eq!(invoice_clue.project, "billing-engine");

        let pay_clue = clues
            .iter()
            .find(|c| c.snippet.contains("hmac_sha256"))
            .expect("payment clue");
        assert_eq!(pay_clue.project, "支付中心");
    }

    #[test]
    fn test_fence_aware_markdown_splitter_and_sha256() {
        // FIPS 180-4 SHA-256 test vectors
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let md = r#"---
description: "Desktop client build guidelines"
globs: "src/**/*.ts"
alwaysApply: false
---
# Desktop Client Guide

## 构建命令

执行以下命令启动开发环境：

```bash
# 安装依赖
pnpm install
## 这不是标题，只是代码围栏里的注释
pnpm dev
```

~~~sh
# 另一种围栏里的注释也不应切分章节
pnpm test
~~~

## 调试约定

- 日志默认输出至本地 logs 目录
"#;

        let (meta, sections) = split_markdown_sections(md);
        assert_eq!(
            meta.description.as_deref(),
            Some("Desktop client build guidelines")
        );
        assert_eq!(meta.globs.as_deref(), Some("src/**/*.ts"));
        assert_eq!(meta.always_apply, Some(false));

        assert_eq!(
            sections.len(),
            2,
            "code fence comments must NOT split sections: {:?}",
            sections.iter().map(|s| &s.heading).collect::<Vec<_>>()
        );
        assert_eq!(sections[0].heading, "构建命令");
        assert!(sections[0].body.contains("# 安装依赖"));
        assert!(sections[0]
            .body
            .contains("## 这不是标题，只是代码围栏里的注释"));
        assert!(sections[0]
            .body
            .contains("# 另一种围栏里的注释也不应切分章节"));
        assert_eq!(sections[1].heading, "调试约定");
    }

    #[test]
    fn test_section_level_hash_diff_idempotency_and_partial_update() {
        let tmp = TestTempDir::new("hash-diff-idempotency");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let desktop_repo = tmp.path.join("desktop-client");
        fs::create_dir_all(&desktop_repo).unwrap();
        store
            .add_project_path("桌面客户端", &desktop_repo.to_string_lossy())
            .expect("bind desktop-client");

        // 1. Codex MEMORY.md (Task Group aggregation) + AGENTS.md (section hash-diff)
        // Also place redundant files (raw_memories.md, memory_summary.md, rollout_summaries/) to verify they are excluded
        let codex_root = tmp.path.join("codex");
        fs::create_dir_all(codex_root.join("memories").join("rollout_summaries")).unwrap();
        fs::write(
            codex_root.join("memories").join("raw_memories.md"),
            "# Raw Memories\n\n## Thread raw-1\n不应被重复采集的原始中间产物\n",
        )
        .unwrap();
        fs::write(
            codex_root.join("memories").join("memory_summary.md"),
            "## User Profile\n不应被重复采集的汇总镜像\n",
        )
        .unwrap();
        fs::write(
            codex_root
                .join("memories")
                .join("rollout_summaries")
                .join("2026-12-02-abc.md"),
            "## Task 1\n不应被重复采集的滚动摘要\n",
        )
        .unwrap();

        let desktop_cwd = desktop_repo.to_string_lossy().to_string();
        let memory_md_path = codex_root.join("memories").join("MEMORY.md");
        fs::write(
            &memory_md_path,
            format!(
                r#"# Task Group: {desktop_cwd} / IPC 通道调试

桌面端主进程与渲染进程通信变更记录。

## Task 1: 修复 preload 声明

### rollout_summary_files
- rollout_summaries/2026-12-02-abc.md

### keywords
- ipc, preload, desktop-client

## User preferences
- 修改 IPC 后同步更新 `src/preload/index.ts` 类型声明

## Reusable knowledge
- 主进程处理器统一注册在 `src/main/ipc.ts`

## Failures and how to do differently
- 忘记重新编译 preload 会导致渲染层拿到 undefined

# Task Group: global / 通用代码评审偏好

## User preferences
- 结论优先给出具体文件路径与命令

## Reusable knowledge
- 变更前先跑 `cargo check --bins`
"#
            ),
        )
        .unwrap();

        let agents_md_path = codex_root.join("AGENTS.md");
        fs::write(
            &agents_md_path,
            r#"## 构建习惯
- 修改 Rust 后端后先运行 `cargo test`

## 响应风格
- 保持表达简洁平实，直接给出核心结论

## 目录约定
- 临时脚本统一放在 scratch 目录，不污染仓库根目录
"#,
        )
        .unwrap();

        // 2. TSpace bots.json (memory + memory_pages + memory-history.jsonl rev) + ignored contexts/chat-*.md
        let tspace_root = tmp.path.join("tspace");
        let bots_dir = tspace_root.join("bots");
        fs::create_dir_all(bots_dir.join("bot-alpha")).unwrap();
        fs::create_dir_all(bots_dir.join("contexts")).unwrap();
        fs::write(
            bots_dir.join("contexts").join("chat-snapshot.md"),
            "## Bot 记忆\n运行时拼接快照绝不可采集\n",
        )
        .unwrap();
        fs::write(
            bots_dir.join("bot-alpha").join("memory-history.jsonl"),
            "{\"rev\":1,\"op\":\"append\",\"text\":\"旧版本已覆盖内容\"}\n{\"rev\":7,\"op\":\"replace_line\",\"text\":\"最新行\"}\n",
        )
        .unwrap();
        fs::write(
            bots_dir.join("bots.json"),
            serde_json::to_string_pretty(&json!({
                "version": 1,
                "bots": [
                    {
                        "id": "bot-alpha",
                        "name": "研发助手",
                        "cwd": desktop_cwd,
                        "memory": "## 常用路径\n- 桌面端入口在 `src/main/index.ts`\n",
                        "memory_pages": {
                            "release": "## 发版核查\n- 发布前先检查版本号与更新日志\n"
                        }
                    },
                    {
                        "id": "bot-empty",
                        "name": "空白助手",
                        "memory": "",
                        "memory_pages": null
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        // 3. Cursor ItemTable (aicontext.personalContext + cursor/pendingMemories)
        let cursor_root = tmp.path.join("cursor");
        fs::create_dir_all(cursor_root.join("globalStorage")).unwrap();
        let cursor_db = cursor_root.join("globalStorage").join("state.vscdb");
        {
            let conn = Connection::open(&cursor_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB);
                 CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "aicontext.personalContext",
                    "请始终使用中文交流，并优先执行最小改动验证。"
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "cursor/pendingMemories",
                    r#"[{"id":"pm-1","title":"偏好 pnpm","memory":"前端仓库统一使用 pnpm 管理依赖，不混用 npm lockfile","requestId":"r1","composerId":"c1","timestamp":1764700000000}]"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params!["secret://token", "不应读取敏感键"],
            )
            .unwrap();
        }

        let roots = CollectorRoots {
            codex_root: Some(codex_root.clone()),
            tspace_root: Some(tspace_root),
            cursor_root: Some(cursor_root),
            ..Default::default()
        };

        // First scan:
        // - codex_memory: 2 Task Groups + 3 AGENTS.md sections = 5
        // - tspace_memory: 1 memory section + 1 memory_page section = 2
        // - cursor_and_repo_rules: 1 personalContext + 1 pendingMemory = 2
        let scan1 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "tspace_memory".to_string(),
                "cursor_and_repo_rules".to_string(),
            ]),
            now_ms,
        )
        .expect("first memory scan");
        assert_eq!(scan1.total_added, 9, "stats: {:?}", scan1.sources);

        let clues1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues1.len(), 9);
        assert!(clues1.iter().all(|c| c.signal_kind == "外部记忆"));
        // Verify excluded redundant / snapshot files never leaked into clues
        assert!(clues1.iter().all(|c| !c.snippet.contains("原始中间产物")
            && !c.snippet.contains("汇总镜像")
            && !c.snippet.contains("滚动摘要")
            && !c.snippet.contains("运行时拼接快照")
            && !c.snippet.contains("旧版本已覆盖内容")
            && !c.snippet.contains("不应读取敏感键")));
        // Verify Task Group project classification & skipped rollout_summary_files/keywords
        let desktop_group_clue = clues1
            .iter()
            .find(|c| c.source == "codex_memory" && c.title.contains("IPC 通道调试"))
            .expect("codex desktop task group clue");
        assert_eq!(desktop_group_clue.project, "桌面客户端");
        assert!(!desktop_group_clue.snippet.contains("rollout_summaries/"));
        assert!(!desktop_group_clue.snippet.contains("keywords"));
        // Verify TSpace bot history rev watermark recorded on cursor
        let bot_cursor = store
            .get_source_cursor("tspace_memory", "tspace:bot:bot-alpha")
            .unwrap()
            .expect("tspace bot cursor");
        assert_eq!(bot_cursor.last_seq, 7);

        // Second scan with NO modifications -> strictly 0 added (idempotent!)
        let scan2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "tspace_memory".to_string(),
                "cursor_and_repo_rules".to_string(),
            ]),
            now_ms + 5_000,
        )
        .expect("second memory scan");
        assert_eq!(scan2.total_added, 0, "second scan stats: {:?}", scan2.sources);

        // Third scan: modify ONLY 1 section ("响应风格") in AGENTS.md -> must emit ONLY that 1 section!
        fs::write(
            &agents_md_path,
            r#"## 构建习惯
- 修改 Rust 后端后先运行 `cargo test`

## 响应风格
- 保持表达简洁平实，结论附带验证命令与结果

## 目录约定
- 临时脚本统一放在 scratch 目录，不污染仓库根目录
"#,
        )
        .unwrap();

        let scan3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("third memory scan after 1-section edit");
        assert_eq!(scan3.total_added, 1, "only modified section should emit: {:?}", scan3.sources);

        let clues3 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues3.len(), 9);
        let updated_clue = &clues3[0];
        assert!(updated_clue.title.contains("响应风格"));
        assert!(updated_clue.title.contains("更新"));
        assert!(updated_clue.snippet.contains("[内容哈希变更]"));
        assert!(updated_clue.snippet.contains("[本次新增/变更条目]"));
        assert!(updated_clue.snippet.contains("结论附带验证命令与结果"));
        let dismissed3 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed3.len(), 1);
        assert_eq!(dismissed3[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // Fourth scan with no further changes -> 0 added
        let scan4 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 15_000,
        )
        .expect("fourth memory scan");
        assert_eq!(scan4.total_added, 0);
    }

    #[test]
    fn test_cross_harness_identical_section_dedup_ignores_html_comments() {
        let tmp = TestTempDir::new("cross-harness-dedup");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let codex_root = tmp.path.join("codex");
        let claude_root = tmp.path.join("claude");
        let gemini_root = tmp.path.join("gemini");
        let opencode_root = tmp.path.join("opencode");
        fs::create_dir_all(&codex_root).unwrap();
        fs::create_dir_all(&claude_root).unwrap();
        fs::create_dir_all(&gemini_root).unwrap();
        fs::create_dir_all(&opencode_root).unwrap();

        // Identical CodeGraph section across 4 harnesses with different HTML comments and blank lines
        fs::write(
            codex_root.join("AGENTS.md"),
            "<!-- CODEGRAPH_START -->\n## CodeGraph\n\nIn repositories indexed by CodeGraph, call codegraph explore first.\n<!-- CODEGRAPH_END -->\n\n## Codex 独有偏好\n- 终端命令优先使用非交互参数\n",
        )
        .unwrap();
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore first.\n\n## Claude 独有偏好\n- 每次修改后检查未使用的导入\n",
        )
        .unwrap();
        fs::write(
            gemini_root.join("GEMINI.md"),
            "<!-- CODEGRAPH_START -->\n## CodeGraph\n\nIn repositories indexed by CodeGraph, call codegraph explore first.\n\n<!-- CODEGRAPH_END -->\n",
        )
        .unwrap();
        fs::write(
            opencode_root.join("AGENTS.md"),
            "<!-- context7 -->\n<!-- From: global-template -->\n## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore first.\n",
        )
        .unwrap();

        let roots = CollectorRoots {
            codex_root: Some(codex_root),
            claude_root: Some(claude_root.clone()),
            gemini_root: Some(gemini_root),
            opencode_root: Some(opencode_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "claude_memory".to_string(),
                "gemini_memory".to_string(),
                "opencode_memory".to_string(),
            ]),
            now_ms,
        )
        .expect("cross-harness scan");

        // 1 shared CodeGraph + 1 Codex unique + 1 Claude unique = 3 total!
        assert_eq!(res.total_added, 3, "stats: {:?}", res.sources);
        let clues = store.list_clues(Some("pending")).unwrap();
        let cg_clues: Vec<_> = clues
            .iter()
            .filter(|c| c.title.contains("CodeGraph"))
            .collect();
        assert_eq!(cg_clues.len(), 1, "CodeGraph must only be ingested once across all 4 harnesses");
        assert_eq!(cg_clues[0].source, "codex_memory");
        assert_eq!(cg_clues[0].project, "通用");

        // Re-scan must add 0
        let res2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "claude_memory".to_string(),
                "gemini_memory".to_string(),
                "opencode_memory".to_string(),
            ]),
            now_ms + 5_000,
        )
        .expect("rescan");
        assert_eq!(res2.total_added, 0);

        // Updating CodeGraph in claude_root produces 1 updated clue
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore before grep or find.\n\n## Claude 独有偏好\n- 每次修改后检查未使用的导入\n",
        )
        .unwrap();
        let res3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["claude_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("update scan");
        assert_eq!(res3.total_added, 1);
    }

    #[test]
    fn test_repo_rules_pointers_dangling_symlink_and_anti_feedback_guardrails() {
        let tmp = TestTempDir::new("repo-rules-guardrails");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Direct unit check on pointer detection
        assert!(is_pointer_only_markdown("@AGENTS.md"));
        assert!(is_pointer_only_markdown("  @./AGENTS.md \n"));
        assert!(is_pointer_only_markdown("E:/workspace/work/desktop-client/AGENTS.md"));
        assert!(is_pointer_only_markdown("D:\\workspace\\mobile-app\\AGENTS.md"));
        assert!(is_pointer_only_markdown("../AGENTS.md"));
        assert!(is_pointer_only_markdown("   \n  "));
        assert!(!is_pointer_only_markdown(
            "请先阅读 AGENTS.md 再开始修改代码"
        ));
        assert!(!is_pointer_only_markdown(
            "## 规则\n- 参考 AGENTS.md\n"
        ));

        // Build a bound repo with valid rules + pointers + worktree copy + .sevo-managed.json + internal marker + dangling symlink
        let repo = tmp.path.join("desktop-client");
        fs::create_dir_all(&repo).unwrap();
        fs::write(
            repo.join("AGENTS.md"),
            "# Desktop Client\n\n## 打包校验\n```bash\n# 编译前检查\npnpm build\n```\n",
        )
        .unwrap();
        // Single-line @AGENTS.md pointer must be skipped
        fs::write(repo.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();

        // Git textified symlink path in subdir must be skipped
        fs::create_dir_all(repo.join("packages").join("ptr")).unwrap();
        fs::write(
            repo.join("packages").join("ptr").join("CLAUDE.md"),
            "E:/workspace/work/desktop-client/AGENTS.md\n",
        )
        .unwrap();

        // Independent CLAUDE.md in subdir must be ingested
        fs::create_dir_all(repo.join("packages").join("renderer")).unwrap();
        fs::write(
            repo.join("packages").join("renderer").join("CLAUDE.md"),
            "## 渲染层规范\n- 状态管理模块统一位于 `src/renderer/store`\n",
        )
        .unwrap();

        // .cursor/rules/*.mdc with YAML frontmatter must be ingested
        fs::create_dir_all(repo.join(".cursor").join("rules")).unwrap();
        fs::write(
            repo.join(".cursor").join("rules").join("ipc-style.mdc"),
            "---\ndescription: \"IPC 命名规范\"\nglobs: \"src/ipc/**/*.ts\"\nalwaysApply: false\n---\n## 命名约定\n- 所有 IPC 事件名使用小写短横线分隔\n",
        )
        .unwrap();

        // .claude/worktrees copy must be skipped
        fs::create_dir_all(repo.join(".claude").join("worktrees").join("wt-1")).unwrap();
        fs::write(
            repo.join(".claude")
                .join("worktrees")
                .join("wt-1")
                .join("AGENTS.md"),
            "## Worktree 副本\n- 这条来自 worktree 副本不应被采集\n",
        )
        .unwrap();

        // Directory with .sevo-managed.json must be unconditionally skipped
        fs::create_dir_all(repo.join("managed-export")).unwrap();
        fs::write(
            repo.join("managed-export").join(".sevo-managed.json"),
            r#"{"managedBy":"sevo","project":"桌面客户端"}"#,
        )
        .unwrap();
        fs::write(
            repo.join("managed-export").join("AGENTS.md"),
            "## Sevo 托管输出\n- 严禁回流采集\n",
        )
        .unwrap();

        // skills/sevo-* directory must be skipped
        fs::create_dir_all(repo.join("skills").join("sevo-desktop-client")).unwrap();
        fs::write(
            repo.join("skills")
                .join("sevo-desktop-client")
                .join("AGENTS.md"),
            "## 技能同步副本\n- 严禁回流采集\n",
        )
        .unwrap();

        // File with SEVO_EDITOR_INTERNAL_RUN must be skipped
        fs::create_dir_all(repo.join("internal-dir")).unwrap();
        fs::write(
            repo.join("internal-dir").join("AGENTS.md"),
            "<!-- SEVO_EDITOR_INTERNAL_RUN -->\n## 内部整理\n- 绝不应采集\n",
        )
        .unwrap();

        // Dangling symlink test (try real OS symlink if permitted; always verify safe resolver on missing path)
        let dangling_dir = repo.join("packages").join("dangling");
        fs::create_dir_all(&dangling_dir).unwrap();
        let dangling_link = dangling_dir.join("CLAUDE.md");
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(
            repo.join("non-existent-target").join("AGENTS.md"),
            &dangling_link,
        );
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(
            repo.join("non-existent-target").join("AGENTS.md"),
            &dangling_link,
        );
        assert!(resolve_rule_file_safely(&dangling_link).is_none());

        store
            .add_project_path("桌面客户端", &repo.to_string_lossy())
            .expect("bind repo");

        let roots = CollectorRoots::default();
        // Bound repository alone without Cursor state.vscdb must NOT mark cursor_and_repo_rules detected
        let state_without_cursor = build_ingest_state(&store, &roots).expect("ingest state");
        assert!(
            !state_without_cursor
                .sources
                .iter()
                .find(|s| s.id == "cursor_and_repo_rules")
                .unwrap()
                .detected,
            "bound repo alone must not detect cursor_and_repo_rules"
        );

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["cursor_and_repo_rules".to_string()]),
            now_ms,
        )
        .expect("scan without cursor db");

        // Repository static AGENTS.md / CLAUDE.md / .cursor/rules/*.mdc must never produce clues
        assert_eq!(res.total_added, 0, "repo rules must be ignored: {:?}", res.sources);
        assert!(store.list_clues(Some("pending")).unwrap().is_empty());

        // Cursor state.vscdb personal memory must still be detected and ingested normally
        let cursor_root = tmp.path.join("cursor-user");
        let cursor_db_dir = cursor_root.join("globalStorage");
        fs::create_dir_all(&cursor_db_dir).unwrap();
        {
            let conn = Connection::open(cursor_db_dir.join("state.vscdb")).unwrap();
            conn.execute_batch(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "aicontext.personalContext",
                    "- 始终保留现有文档注释与类型约束，不擅自删除外部接口注释"
                ],
            )
            .unwrap();
        }
        let roots_with_cursor = CollectorRoots {
            cursor_root: Some(cursor_root),
            ..Default::default()
        };
        let state_with_cursor = build_ingest_state(&store, &roots_with_cursor).expect("state with cursor");
        assert!(
            state_with_cursor
                .sources
                .iter()
                .find(|s| s.id == "cursor_and_repo_rules")
                .unwrap()
                .detected
        );
        let res_cursor = scan_sessions_with_roots(
            &store,
            &roots_with_cursor,
            Some(&["cursor_and_repo_rules".to_string()]),
            now_ms + 1_000,
        )
        .expect("scan cursor memory");
        assert_eq!(res_cursor.total_added, 1, "stats: {:?}", res_cursor.sources);
        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 1);
        assert_eq!(clues[0].source, "cursor_and_repo_rules");
        assert!(clues[0].snippet.contains("始终保留现有文档注释"));
        assert!(clues.iter().all(|c| c.signal_kind != "仓库规则"));
    }

    #[test]
    fn test_ingest_state_and_toggle_source_skips_disabled_on_scan() {
        let tmp = TestTempDir::new("ingest-state-toggle");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let codex_root = tmp.path.join("codex");
        let claude_root = tmp.path.join("claude");
        let gemini_root = tmp.path.join("gemini");
        fs::create_dir_all(&codex_root).unwrap();
        fs::create_dir_all(&claude_root).unwrap();
        fs::create_dir_all(&gemini_root).unwrap();

        fs::write(
            codex_root.join("AGENTS.md"),
            "## Codex 专属规则\n- 使用非交互式构建参数\n",
        )
        .unwrap();
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## Claude 专属规则\n- 保持模块边界清晰，避免跨层直接引用\n",
        )
        .unwrap();
        fs::write(
            gemini_root.join("GEMINI.md"),
            "## Gemini 专属规则\n- 修改接口类型后同步更新前端定义\n",
        )
        .unwrap();

        let roots = CollectorRoots {
            codex_root: Some(codex_root),
            claude_root: Some(claude_root),
            gemini_root: Some(gemini_root),
            ..Default::default()
        };

        // 1. Default ingest state has 14 sources (7 session + 7 memory), all enabled
        let initial = build_ingest_state(&store, &roots).expect("initial ingest state");
        assert_eq!(initial.sources.len(), 14);
        assert_eq!(
            initial
                .sources
                .iter()
                .filter(|s| s.category == "session")
                .count(),
            7
        );
        assert_eq!(
            initial
                .sources
                .iter()
                .filter(|s| s.category == "memory")
                .count(),
            7
        );
        assert!(initial.sources.iter().all(|s| s.enabled));
        assert!(initial
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .detected);
        assert!(!initial
            .sources
            .iter()
            .find(|s| s.id == "tspace")
            .unwrap()
            .detected);

        // 2. Unknown source toggle must fail cleanly
        assert!(toggle_ingest_source_with_roots(&store, &roots, "unknown_src", false).is_err());

        // 3. Disable codex_memory and gemini_memory
        let after_disable =
            toggle_ingest_source_with_roots(&store, &roots, "codex_memory", false)
                .expect("disable codex_memory");
        assert!(!after_disable
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .enabled);
        let after_disable2 =
            toggle_ingest_source_with_roots(&store, &roots, "gemini_memory", false)
                .expect("disable gemini_memory");
        assert!(!after_disable2
            .sources
            .iter()
            .find(|s| s.id == "gemini_memory")
            .unwrap()
            .enabled);

        // 4. Persistence across store reopen
        drop(store);
        let reopened = SevoStore::open(data_dir).expect("reopen store");
        let persisted = build_ingest_state(&reopened, &roots).expect("persisted state");
        assert!(!persisted
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .enabled);
        assert!(!persisted
            .sources
            .iter()
            .find(|s| s.id == "gemini_memory")
            .unwrap()
            .enabled);
        assert!(persisted
            .sources
            .iter()
            .find(|s| s.id == "claude_memory")
            .unwrap()
            .enabled);

        // 5. Auto scan (sources = None) skips disabled sources and scans only enabled ones
        let scan_res = scan_sessions_with_roots(&reopened, &roots, None, now_ms).expect("auto scan");
        assert_eq!(scan_res.total_added, 1, "stats: {:?}", scan_res.sources);
        assert!(scan_res.sources.iter().all(|s| s.source != "codex_memory" && s.source != "gemini_memory"));
        assert!(scan_res.sources.iter().any(|s| s.source == "claude_memory" && s.added_clues == 1));

        let post_scan_state = build_ingest_state(&reopened, &roots).expect("post scan state");
        assert!(!post_scan_state.last_scanned_at.is_empty());
        assert_eq!(
            post_scan_state
                .sources
                .iter()
                .find(|s| s.id == "claude_memory")
                .unwrap()
                .captured_count,
            1
        );
        assert_eq!(
            post_scan_state
                .sources
                .iter()
                .find(|s| s.id == "codex_memory")
                .unwrap()
                .captured_count,
            0
        );

        // 6. Explicit single-source scan still works on demand
        let targeted = scan_sessions_with_roots(
            &reopened,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 1_000,
        )
        .expect("targeted codex_memory scan");
        assert_eq!(targeted.total_added, 1);
        assert_eq!(targeted.sources.len(), 1);
        assert_eq!(targeted.sources[0].source, "codex_memory");

        // 7. Re-enable gemini_memory and run auto scan
        toggle_ingest_source_with_roots(&reopened, &roots, "gemini_memory", true)
            .expect("re-enable gemini_memory");
        let scan_after_enable =
            scan_sessions_with_roots(&reopened, &roots, None, now_ms + 2_000)
                .expect("scan after re-enable");
        assert_eq!(scan_after_enable.total_added, 1);
        assert!(scan_after_enable
            .sources
            .iter()
            .any(|s| s.source == "gemini_memory" && s.added_clues == 1));
    }

    #[test]
    fn test_codex_json_exit_code_and_zcode_session_and_memory_collection() {
        // 1. Codex new JSON exit_code format (including multi-item array with first 0 then 1)
        assert!(has_nonzero_exit_code(
            r#"[{"status":"fulfilled","value":{"exit_code":0}},{"status":"fulfilled","value":{"exit_code":1}}]"#
        ));
        assert!(!has_nonzero_exit_code(
            r#"{"chunk_id":"abc","exit_code":0,"output":"ok"}"#
        ));
        assert!(has_nonzero_exit_code("Exit code: 2\nfailed"));

        // 2. ZCode SQLite session + project memory collection
        let tmp = TestTempDir::new("zcode-e2e");
        let data_dir = tmp.path.join("sevo-data");
        let zcode_root = tmp.path.join(".zcode");
        let db_path = zcode_root.join("cli").join("db").join("db.sqlite");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();

        let now_ms: i64 = 1_796_370_000_000;
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                parent_id TEXT,
                directory TEXT,
                path TEXT,
                owner_project_path TEXT,
                time_created INTEGER,
                time_updated INTEGER,
                time_deleted INTEGER
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                time_created INTEGER,
                data TEXT,
                sequence INTEGER
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                message_id TEXT,
                session_id TEXT,
                time_created INTEGER,
                data TEXT,
                sequence INTEGER
            );",
        )
        .unwrap();

        let repo_dir = tmp.path.join("my-zcode-app");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_dir_str = repo_dir.to_string_lossy().to_string();

        conn.execute(
            "INSERT INTO session (id, parent_id, directory, path, owner_project_path, time_created, time_updated, time_deleted)
             VALUES (?1, NULL, ?2, ?2, ?2, ?3, ?4, NULL)",
            params!["sess_demo_1", &repo_dir_str, now_ms - 10_000, now_ms - 1_000],
        )
        .unwrap();

        // Internal model-only user message (must be ignored even if containing correction keywords)
        conn.execute(
            "INSERT INTO message VALUES ('m0','sess_demo_1',?1,?2,0)",
            params![
                now_ms - 9_000,
                json!({"role":"user","metadata":{"visibility":"model-only","runtimeMessage":{"source":"skills_listing"}}}).to_string()
            ],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p0','m0','sess_demo_1',?1,?2,0)",
            params![now_ms - 9_000, json!({"type":"text","text":"不对，这是内部注入消息","synthetic":true}).to_string()],
        ).unwrap();

        // Real user message + 2 tool errors + recovery + assistant summary
        conn.execute(
            "INSERT INTO message VALUES ('m1','sess_demo_1',?1,?2,1)",
            params![now_ms - 8_000, json!({"role":"user","metadata":{"inputIntent":"chat"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p1','m1','sess_demo_1',?1,?2,0)",
            params![now_ms - 8_000, json!({"type":"text","text":"不对，不要用 fetch 直接请求后端，应该走 preload 代理 src/preload/api.ts"}).to_string()],
        ).unwrap();

        conn.execute(
            "INSERT INTO message VALUES ('m2','sess_demo_1',?1,?2,2)",
            params![now_ms - 7_000, json!({"role":"assistant"}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p2','m2','sess_demo_1',?1,?2,0)",
            params![now_ms - 7_000, json!({"type":"tool","tool":"Bash","state":{"status":"error","error":"ERR_CONNECTION_REFUSED on direct fetch"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p3','m2','sess_demo_1',?1,?2,1)",
            params![now_ms - 6_500, json!({"type":"tool","tool":"Bash","state":{"status":"error","error":"CORS blocked"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p4','m2','sess_demo_1',?1,?2,2)",
            params![now_ms - 6_000, json!({"type":"tool","tool":"Bash","state":{"status":"completed","output":"ok"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p5','m2','sess_demo_1',?1,?2,3)",
            params![now_ms - 5_500, json!({"type":"text","text":"已改为通过 src/preload/api.ts 走 IPC 代理请求，彻底解决跨域报错。"}).to_string()],
        ).unwrap();
        drop(conn);

        // ZCode project memory cards + MEMORY.md index (index must be skipped)
        let mem_dir = zcode_root
            .join("cli")
            .join("memories")
            .join("projects")
            .join("my-zcode-app-14501dd5ef6eebf6")
            .join("memory");
        fs::create_dir_all(&mem_dir).unwrap();
        fs::write(
            mem_dir.join("MEMORY.md"),
            "- [代理规则](proxy-rule.md) — 索引项\n",
        )
        .unwrap();
        fs::write(
            mem_dir.join("proxy-rule.md"),
            "---\nname: proxy-rule\ndescription: 前端代理规范\nmetadata:\n  type: project\n  originSessionId: sess_demo_1\n---\n\n## 背景\n\n渲染进程直连会触发 CORS 拦截。\n\n## 根因\n\nElectron 默认启用同源策略校验。\n\n## 命令\n\n所有接口请求统一通过 `src/preload/api.ts` 转发，禁止在渲染进程裸调 fetch。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        let roots = CollectorRoots {
            zcode_root: Some(zcode_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["zcode".to_string(), "zcode_memory".to_string()]),
            now_ms,
        )
        .expect("zcode scan");

        let zcode_stat = res.sources.iter().find(|s| s.source == "zcode").unwrap();
        let zmem_stat = res.sources.iter().find(|s| s.source == "zcode_memory").unwrap();
        assert!(zcode_stat.added_clues >= 1, "zcode_stat={:?}", zcode_stat);
        assert_eq!(zmem_stat.added_clues, 1, "zmem_stat={:?}", zmem_stat);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert!(clues.iter().all(|c| !c.title.contains("内部注入消息")));
        assert!(clues.iter().any(|c| c.source == "zcode" && c.project == "my-zcode-app"));
        let zmem_clues: Vec<_> = clues
            .iter()
            .filter(|c| c.source == "zcode_memory")
            .collect();
        assert_eq!(zmem_clues.len(), 1);
        assert_eq!(zmem_clues[0].project, "my-zcode-app");
        assert!(zmem_clues[0].snippet.contains("## 背景"));
        assert!(zmem_clues[0].snippet.contains("## 根因"));
        assert!(zmem_clues[0].snippet.contains("## 命令"));
    }

    fn make_raw_zstd_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::with_capacity(payload.len() + 9);
        // RFC 8878 Zstd magic number
        frame.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
        // Frame_Header_Descriptor = 0x00 (Single_Segment=0, no checksum, no dict, no FCS)
        frame.push(0x00);
        // Window_Descriptor = 0x00 (1 KB window)
        frame.push(0x00);
        // Block_Header (24-bit LE): Last_Block=1, Block_Type=0 (Raw), Block_Size=payload.len()
        let block_hdr: u32 = ((payload.len() as u32) << 3) | 1;
        frame.push((block_hdr & 0xFF) as u8);
        frame.push(((block_hdr >> 8) & 0xFF) as u8);
        frame.push(((block_hdr >> 16) & 0xFF) as u8);
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn test_dsh_multiframe_zstd_session_collection_and_filtering() {
        let tmp = TestTempDir::new("dsh-e2e");
        let data_dir = tmp.path.join("sevo-data");
        let dsh_root = tmp.path.join(".dsh");
        let repo_dir = tmp.path.join("my-dsh-app");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_dir_str = repo_dir.to_string_lossy().to_string();

        let sess_dir = dsh_root
            .join("sessions")
            .join("encoded-cwd")
            .join("019d0000-0000-7000-8000-000000000001");
        fs::create_dir_all(&sess_dir).unwrap();
        let sess_file = sess_dir.join("session.v4.jsonl.zstd");

        // Frame 1: session header + injected non-user messages (must be filtered) + real user correction
        let frame1_lines = [
            json!({
                "type": "session",
                "id": "019d0000-0000-7000-8000-000000000001",
                "cwd": &repo_dir_str,
                "createdAt": 1_796_369_990_000_i64,
                "version": 4,
                "agentPreset": "default"
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "agent-instructions" },
                    "content": [{ "type": "text", "text": "不对，不要用这个，这是系统注入的指令" }]
                }
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "skill-catalog" },
                    "content": [{ "type": "text", "text": "错了，这是技能目录注入" }]
                }
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "user" },
                    "content": [{ "type": "text", "text": "不对，不要用 npm install，这个项目统一用 pnpm install 管理 src/App.tsx 依赖" }]
                }
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";

        // Frame 2: 2 consecutive tool errors + recovery + assistant fix summary
        let frame2_lines = [
            json!({
                "type": "tool/call",
                "data": { "callId": "call_1", "name": "shell", "arguments": "{\"cmd\":\"cargo test\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_1",
                        "isError": true,
                        "content": [{ "type": "text", "text": "error[E0433]: failed to resolve in src/lib.rs" }]
                    },
                    "error": { "name": "ShellError", "code": "EXIT_1" }
                }
            })
            .to_string(),
            json!({
                "type": "tool/call",
                "data": { "callId": "call_2", "name": "shell", "arguments": "{\"cmd\":\"cargo test\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_2",
                        "isError": true,
                        "content": [{ "type": "text", "text": "missing feature flag in Cargo.toml" }]
                    }
                }
            })
            .to_string(),
            json!({
                "type": "tool/call",
                "data": { "callId": "call_3", "name": "shell", "arguments": "{\"cmd\":\"cargo test --all-features\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_3",
                        "isError": false,
                        "content": [{ "type": "text", "text": "test result: ok. 12 passed" }]
                    }
                }
            })
            .to_string(),
            json!({
                "type": "assistant/message",
                "data": {
                    "message": {
                        "role": "assistant",
                        "content": [
                            { "type": "reasoning", "text": "internal thought" },
                            { "type": "text", "text": "已修复 Cargo.toml 特性开关问题，补充 --all-features 后全部测试通过。" }
                        ]
                    }
                }
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";

        let mut multi_frame = make_raw_zstd_frame(frame1_lines.as_bytes());
        multi_frame.extend_from_slice(&make_raw_zstd_frame(frame2_lines.as_bytes()));
        fs::write(&sess_file, &multi_frame).unwrap();

        let (file_mtime_ms, _) = file_mtime_and_size(&sess_file).unwrap();
        let now_ms = file_mtime_ms + 5_000;

        let store = SevoStore::open(data_dir).unwrap();
        let roots = CollectorRoots {
            dsh_root: Some(dsh_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["dsh".to_string()]),
            now_ms,
        )
        .expect("dsh scan");
        let dsh_stat = res.sources.iter().find(|s| s.source == "dsh").unwrap();
        assert_eq!(dsh_stat.scanned_files, 1);
        assert_eq!(dsh_stat.added_clues, 2, "dsh_stat={:?}", dsh_stat);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert!(clues.iter().all(|c| !c.title.contains("系统注入")));
        assert!(clues.iter().all(|c| !c.title.contains("技能目录")));
        assert!(clues.iter().any(|c| c.source == "dsh" && c.project == "my-dsh-app" && c.signal_kind == "用户纠正"));
        assert!(clues.iter().any(|c| c.source == "dsh" && c.project == "my-dsh-app" && c.signal_kind == "踩坑排障"));

        // Second scan without file change must be a no-op (incremental cursor hit)
        let res2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["dsh".to_string()]),
            now_ms + 1_000,
        )
        .expect("dsh rescan");
        assert_eq!(res2.total_added, 0);
        assert_eq!(res2.sources[0].scanned_files, 0);
    }

    #[test]
    fn test_decode_file_uri_and_wrapper_stripping_and_noise_filters() {
        // 1. decode_file_uri preserves leading '/' on macOS/Linux while stripping leading '/' before Windows drive
        assert_eq!(
            decode_file_uri("file:///Users/foo/repo/src/a.ts").as_deref(),
            Some(if cfg!(windows) {
                "\\Users\\foo\\repo\\src\\a.ts"
            } else {
                "/Users/foo/repo/src/a.ts"
            })
        );
        assert_eq!(
            decode_file_uri("file:///C:/work/repo/a.ts").as_deref(),
            Some(if cfg!(windows) {
                "C:\\work\\repo\\a.ts"
            } else {
                "C:/work/repo/a.ts"
            })
        );
        assert_eq!(
            decode_file_uri("file:///e%3A/workspace/work/sevo").as_deref(),
            Some(if cfg!(windows) {
                "e:\\workspace\\work\\sevo"
            } else {
                "e:/workspace/work/sevo"
            })
        );

        // 2. clean_user_message strips <USER_REQUEST> shell & <ADDITIONAL_METADATA> block while preserving real user content
        let wrapped_req = "<USER_REQUEST>\n<tspace-mode v=\"1\">可视化回复已开启</tspace-mode>不对，不要再把 iOS 仓库前缀丢掉了\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-05T00:08:40+08:00.\n</ADDITIONAL_METADATA>";
        let cleaned_req = clean_user_message(wrapped_req).expect("should keep real user request");
        assert_eq!(cleaned_req, "不对，不要再把 iOS 仓库前缀丢掉了");
        assert!(is_high_signal_user_directive(&cleaned_req));
        assert!(!cleaned_req.contains("<USER_REQUEST>"));
        assert!(!cleaned_req.contains("ADDITIONAL_METADATA"));

        // 3. Routine probe miss errors must NOT enter error_cluster
        let probe_turns = vec![
            TurnEvent::ToolError {
                tool: "read_file".to_string(),
                detail: "open /repo/missing.rs: No such file or directory".to_string(),
            },
            TurnEvent::ToolError {
                tool: "edit_file".to_string(),
                detail: "Failed to find target content in file".to_string(),
            },
            TurnEvent::ToolError {
                tool: "read_file".to_string(),
                detail: "Target content not found".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已定位正确文件路径，修复完成并验证通过。".to_string(),
            },
        ];
        let probe_signals = extract_signals_from_turns(&probe_turns);
        assert!(
            probe_signals.iter().all(|s| s.signal_kind != "踩坑排障"),
            "routine probe misses should not emit troubleshooting signal: {probe_signals:?}"
        );

        // 4. Unfinished progress replies must NOT emit troubleshooting signal prematurely
        let unfinished_turns = vec![
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "cargo test failed: lifetime mismatch".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "cargo check failed: borrowed value does not live long enough".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已初步定位问题，正在跑 cargo test 等待结果，稍后汇报。".to_string(),
            },
        ];
        let unfinished_signals = extract_signals_from_turns(&unfinished_turns);
        assert!(
            unfinished_signals.iter().all(|s| s.signal_kind != "踩坑排障"),
            "unfinished progress reply should not emit troubleshooting signal: {unfinished_signals:?}"
        );

        // Once the real root-cause resolution reply arrives, it DOES emit
        let mut resolved_turns = unfinished_turns;
        resolved_turns.push(TurnEvent::Assistant {
            text: "已修复生命周期问题，根因是 MutexGuard 跨越了 await 边界，改为提前 drop 锁后全部测试通过。".to_string(),
        });
        let resolved_signals = extract_signals_from_turns(&resolved_turns);
        assert!(
            resolved_signals.iter().any(|s| s.signal_kind == "踩坑排障"),
            "final resolved reply should emit troubleshooting signal"
        );
    }

    #[test]
    fn test_v060_idle_gate_high_signal_directive_and_session_capping() {
        let tmp = TestTempDir::new("v060-collector");
        let data_dir = tmp.path.join("sevo-data");
        let ts_root = tmp.path.join("tspace");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        // 1. High-signal user directive expansion + short pure question filter
        assert!(is_high_signal_user_directive("以后统一使用 pnpm，严禁再跑 npm install"));
        assert!(is_high_signal_user_directive("默认优先走本地缓存，避免重复查询"));
        assert!(is_high_signal_user_directive("这个弹窗文案看不懂，操作太不方便了"));
        assert!(is_high_signal_user_directive("Always prefer early return instead of deep nesting"));
        assert!(is_high_signal_user_directive("Never use unwrap in production handlers; must not panic"));
        assert!(is_high_signal_user_directive("为什么禁止使用 npm？"));
        assert!(!is_high_signal_user_directive("这个接口怎么调用？"));
        assert!(!is_high_signal_user_directive("现在跑完测试了吗"));
        assert!(!is_high_signal_user_directive("这是什么原因呢"));
        assert!(!is_high_signal_user_directive("where is config?"));

        // 2. Troubleshooting machine: 2-error without anchored root cause is skipped;
        //    multiple clusters in one session are capped at <= 2 troubleshooting signals
        let routine_2_err_turns = vec![
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 1".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 2".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "改好了，重新编译已通过。".to_string(),
            },
        ];
        let routine_sigs = extract_signals_from_turns(&routine_2_err_turns);
        assert!(
            routine_sigs.is_empty(),
            "routine 2-try error without anchored root cause must not emit clue: {routine_sigs:?}"
        );

        let distinct_cases = [
            (
                "排查 redis 连接池耗尽超时",
                "src/cache/redis_pool.rs connection exhausted",
                "已修复 `src/cache/redis_pool.rs` 阻塞问题，根因是长事务未提前归还 Redis 连接，调整池上限后压测通过。",
            ),
            (
                "排查 tauri 发布签名失败",
                "src-tauri/tauri.conf.json missing signing key",
                "已修复 `src-tauri/tauri.conf.json` 发版签名失败，根因是 TAURI_SIGNING_PRIVATE_KEY 环境变量未注入构建流程。",
            ),
            (
                "排查 sqlite wal 锁冲突",
                "src-tauri/src/store.rs database is locked",
                "已修复 `src-tauri/src/store.rs` 并发锁冲突，根因是跨线程长连接未设置 busy_timeout，补充 WAL 参数后全部通过。",
            ),
            (
                "排查 vite 前端打包内存溢出",
                "vite.config.ts heap out of memory",
                "已修复 `vite.config.ts` 生产构建 OOM，根因是未拆分图标与 markdown chunk，配置 manualChunks 后构建通过。",
            ),
        ];
        let mut noisy_session_turns = Vec::new();
        for (user_msg, err_detail, reply_msg) in distinct_cases {
            noisy_session_turns.push(TurnEvent::User {
                text: user_msg.to_string(),
            });
            for err_i in 1..=3 {
                noisy_session_turns.push(TurnEvent::ToolError {
                    tool: "run_command".to_string(),
                    detail: format!("{err_detail} (attempt {err_i})"),
                });
            }
            noisy_session_turns.push(TurnEvent::ToolOk);
            noisy_session_turns.push(TurnEvent::Assistant {
                text: reply_msg.to_string(),
            });
        }
        let capped_sigs = extract_signals_from_turns(&noisy_session_turns);
        let trouble_count = capped_sigs
            .iter()
            .filter(|s| s.signal_kind == "踩坑排障")
            .count();
        assert_eq!(
            trouble_count, 2,
            "session troubleshooting signals must be capped at 2, got {trouble_count}"
        );

        // 3. 15-minute idle session gate skips active sessions without advancing source_cursors,
        //    then processes them completely once idle window has elapsed
        fs::create_dir_all(ts_root.join("sessions")).unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-idle-test")).unwrap();
        let repo_dir = tmp.path.join("demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::write(
            ts_root.join("sessions").join("chat-idle-test.json"),
            serde_json::json!({
                "name": "chat-idle-test",
                "external_id": "conv-idle-1",
                "cwd": repo_dir.to_string_lossy()
            })
            .to_string(),
        )
        .unwrap();
        let snap_path = ts_root
            .join("agent_threads")
            .join("chat-idle-test")
            .join("snapshot.json");
        fs::write(
            &snap_path,
            r#"{"seq":3,"thread_id":"conv-idle-1","items":[
                {"type":"userMessage","text":"以后统一禁止在 `src/store.rs` 里裸写文件路径拼接","status":"completed"},
                {"type":"agentMessage","text":"已收到，统一走 `resolve_safe_data_path`。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        let (file_mtime_ms, _) = file_mtime_and_size(&snap_path).unwrap();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };

        // Active session: 120s since last modification (< 900s) -> deferred, cursor NOT created
        let active_scan = scan_sessions_with_roots_and_options(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            file_mtime_ms + 120_000,
            DEFAULT_SESSION_IDLE_SECS,
        )
        .expect("active scan");
        assert_eq!(active_scan.total_added, 0);
        assert_eq!(store.count_source_cursors("tspace").unwrap(), 0);
        assert!(store.list_clues(Some("pending")).unwrap().is_empty());

        // Idle session: 950s since last modification (>= 900s) -> digested & cursor written
        let idle_scan = scan_sessions_with_roots_and_options(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            file_mtime_ms + 950_000,
            DEFAULT_SESSION_IDLE_SECS,
        )
        .expect("idle scan");
        assert_eq!(idle_scan.total_added, 1);
        assert_eq!(store.count_source_cursors("tspace").unwrap(), 1);
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 1);
    }

    #[test]
    fn test_topic_card_whole_file_ingestion_and_cold_start_window() {
        let tmp = TestTempDir::new("topic-card-whole");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_sys = std::time::SystemTime::now();
        let now_ms = Local::now().timestamp_millis();

        let claude_root = tmp.path.join("claude");
        let zcode_root = tmp.path.join("zcode");
        let claude_mem = claude_root.join("projects").join("demo-proj").join("memory");
        let zcode_mem = zcode_root
            .join("cli")
            .join("memories")
            .join("projects")
            .join("demo-proj-0123456789abcdef")
            .join("memory");
        fs::create_dir_all(&claude_mem).unwrap();
        fs::create_dir_all(&zcode_mem).unwrap();

        // MEMORY.md index in Claude project memory dir must be skipped
        fs::write(
            claude_mem.join("MEMORY.md"),
            "- [调试卡片](debug-card.md) — 索引\n",
        )
        .unwrap();

        // Recent topic card with 3 H2 sections -> must produce strictly 1 whole clue
        let claude_card = claude_mem.join("debug-card.md");
        fs::write(
            &claude_card,
            "---\ntitle: 构建缓存排障\ndescription: Cargo 编译缓存失效定位\n---\n\n## 背景\n\n增量构建频繁全量重编。\n\n## 根因\n\nCARGO_HOME 路径在不同终端不一致。\n\n## 命令\n\n`export CARGO_HOME=/Users/demo/.cargo`\n",
        )
        .unwrap();

        let zcode_card = zcode_mem.join("release-flow.md");
        fs::write(
            &zcode_card,
            "# 发版提速流程\n\n## 背景\n\n旧版 4 小时巡检过慢。\n\n## 根因\n\n冷启动缺少主动检查。\n\n## 命令\n\n`cargo test --lib`\n",
        )
        .unwrap();

        // 20-day-old topic card -> must be cold-skipped on initial regular scan (0 clues)
        let old_card = claude_mem.join("stale-card.md");
        fs::write(
            &old_card,
            "---\nname: stale-card\n---\n\n## 背景\n\n这是一张 20 天前的历史卡片。\n\n## 根因\n\n超过 14 天冷启动窗口。\n\n## 命令\n\n`echo stale`\n",
        )
        .unwrap();
        let twenty_days_ago = now_sys - std::time::Duration::from_secs(20 * 24 * 3600);
        fs::OpenOptions::new()
            .write(true)
            .open(&old_card)
            .unwrap()
            .set_modified(twenty_days_ago)
            .unwrap();

        let roots = CollectorRoots {
            claude_root: Some(claude_root),
            zcode_root: Some(zcode_root),
            ..Default::default()
        };

        // 1. Initial regular scan (sources = None): 1 claude card + 1 zcode card = 2 clues; stale 20d card skipped
        let scan1 = scan_sessions_with_roots(&store, &roots, None, now_ms).expect("scan1");
        assert_eq!(scan1.total_added, 2, "stats: {:?}", scan1.sources);
        let clues1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues1.len(), 2);
        let c_clue = clues1
            .iter()
            .find(|c| c.source == "claude_memory")
            .expect("claude_memory clue");
        assert!(c_clue.title.contains("构建缓存排障"));
        assert!(c_clue.snippet.contains("## 背景"));
        assert!(c_clue.snippet.contains("## 根因"));
        assert!(c_clue.snippet.contains("## 命令"));
        let z_clue = clues1
            .iter()
            .find(|c| c.source == "zcode_memory")
            .expect("zcode_memory clue");
        assert!(z_clue.title.contains("发版提速流程"));
        assert!(z_clue.snippet.contains("## 背景"));
        assert!(z_clue.snippet.contains("## 根因"));
        assert!(z_clue.snippet.contains("## 命令"));

        // Verify cold-skip cursor exists for stale-card.md
        let old_locator = normalize_dir_path(&fs::canonicalize(&old_card).unwrap().to_string_lossy());
        let old_cursor = store
            .get_source_cursor("claude_memory", &old_locator)
            .unwrap()
            .expect("cold-skip cursor for 20d old card");
        assert!(old_cursor.extra_json.contains("\"coldSkipped\":true"));

        // 2. Subsequent regular scan without edits -> 0 clues
        let scan2 =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 5_000).expect("scan2");
        assert_eq!(scan2.total_added, 0);

        // 3. Edit claude_card body -> generates exactly 1 updated clue
        fs::write(
            &claude_card,
            "---\ntitle: 构建缓存排障\ndescription: Cargo 编译缓存失效定位\n---\n\n## 背景\n\n增量构建频繁全量重编。\n\n## 根因\n\nCARGO_HOME 与 RUSTUP_HOME 未固定。\n\n## 命令\n\n`export CARGO_HOME=/Users/demo/.cargo RUSTUP_HOME=/Users/demo/.rustup`\n",
        )
        .unwrap();
        let scan3 =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 10_000).expect("scan3");
        assert_eq!(scan3.total_added, 1);
        let clues3 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues3.len(), 2);
        let updated = &clues3[0];
        assert_eq!(updated.source, "claude_memory");
        assert!(updated.title.contains("更新"));
        assert!(updated.snippet.contains("[内容哈希变更]"));
        assert!(updated.snippet.contains("[本次新增/变更条目]"));
        assert!(updated.snippet.contains("RUSTUP_HOME"));
        let dismissed3 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed3.len(), 1);
        assert_eq!(dismissed3[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // 4. Fresh store with only 20d old card: regular scan skips it (0 clues),
        //    explicit single-source scan (allow_zero_backfill = true, 30d window) backfills it (1 clue)
        let store_backfill = SevoStore::open(tmp.path.join("sevo-backfill")).expect("open backfill");
        let claude_only_root = tmp.path.join("claude-old-only");
        let claude_only_mem = claude_only_root
            .join("projects")
            .join("legacy-proj")
            .join("memory");
        fs::create_dir_all(&claude_only_mem).unwrap();
        let backfill_card = claude_only_mem.join("legacy-topic.md");
        fs::write(
            &backfill_card,
            "## 背景\n\n老项目经验卡片。\n\n## 根因\n\n20 天前写入。\n\n## 命令\n\n`pnpm build`\n",
        )
        .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&backfill_card)
            .unwrap()
            .set_modified(twenty_days_ago)
            .unwrap();
        let backfill_roots = CollectorRoots {
            claude_root: Some(claude_only_root),
            ..Default::default()
        };
        let regular_old =
            scan_sessions_with_roots(&store_backfill, &backfill_roots, None, now_ms)
                .expect("regular scan on 20d old card");
        assert_eq!(regular_old.total_added, 0);

        let manual_backfill = scan_sessions_with_roots(
            &store_backfill,
            &backfill_roots,
            Some(&["claude_memory".to_string()]),
            now_ms + 5_000,
        )
        .expect("single-source 30d backfill");
        assert_eq!(manual_backfill.total_added, 1);
        let backfilled_clues = store_backfill.list_clues(Some("pending")).unwrap();
        assert_eq!(backfilled_clues.len(), 1);
        assert!(backfilled_clues[0].title.contains("legacy-topic"));
    }

    #[test]
    fn test_task_delegation_and_spec_prompts_are_not_extracted_as_user_corrections() {
        assert!(!is_high_signal_user_directive(
            "任务：将 iOS 版本号抬至 0.7.1、对齐发版 SOP 文档，并为每次构建递增 build 号"
        ));

        let spec_prompt = "# 个人主页接入博客 RSS 自动同步规格说明\n\
            请在构建阶段拉取 RSS 源并生成静态 JSON 索引，注意不要破坏现有路由结构，严禁硬编码站点域名，确保首页和归档页保持兼容并补充对应的构建校验脚本与失败重试逻辑，同时在本地预览和 CI 发布流水线中输出摘要日志以便排查异常条目与格式变更。";
        assert!(spec_prompt.chars().count() > 120);
        assert!(!is_high_signal_user_directive(spec_prompt));

        assert!(!is_high_signal_user_directive(
            "【选择】接下来怎么推进？：一起改完合并发版"
        ));
        assert!(!is_high_signal_user_directive(
            "# Sevo v0.6.8 Part 2 Spec: 4-Knife Funnel Separation\n不要改动版本号"
        ));
        assert!(!is_high_signal_user_directive(
            "请按以下要求执行：\n## Verification Commands\ncargo test"
        ));

        assert!(is_high_signal_user_directive(
            "以后统一不要再用 Vercel 部署整点官网，全部走 1Panel"
        ));
        assert!(!is_high_signal_user_directive(
            "## 任务目标\n升级采集引擎并修准信号"
        ));
        assert!(!is_high_signal_user_directive(
            "# 返工修改意见\n请补齐单测"
        ));
        assert!(!is_high_signal_user_directive(
            "**任务目标**\n1. 改造 collector.rs"
        ));
        assert!(!is_high_signal_user_directive(
            "请修复第 3 轮独立复审指出的 P0 问题，仅改动 `src-tauri/src/collector.rs`"
        ));
    }

    #[test]
    fn test_v069_end_of_turn_root_cause_and_status_report_rejection() {
        // 1. Mid-turn progress reply + ToolOk followed by end-of-turn root cause -> picks LAST root cause
        let turns_with_mid_progress = vec![
            TurnEvent::User {
                text: "帮我排查这个锁边界报错".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "error[E0597]: `guard` in `src-tauri/src/lib.rs` does not live long enough"
                    .to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "error[E0716]: temporary value dropped while borrowed in `src-tauri/src/lib.rs`"
                    .to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已启动全量测试，等待执行完成。".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已修复 `src-tauri/src/lib.rs` 锁跨 await 报错，根因是 MutexGuard 跨越了异步挂起点，改为先 clone 数据并 drop 锁后再 await。".to_string(),
            },
        ];
        let sigs = extract_signals_from_turns(&turns_with_mid_progress);
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].signal_kind, "踩坑排障");
        assert!(sigs[0].snippet.contains("MutexGuard 跨越了异步挂起点"));
        assert!(!sigs[0].snippet.contains("等待执行完成"));

        // 2. >= 3 errors followed ONLY by pure test-pass/git-commit status report -> must NOT emit
        let pure_report_turns = vec![
            TurnEvent::User {
                text: "跑一下测试然后提交".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 1".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 2".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 3".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "cargo test 133 项测试全部通过，tsc --noEmit passed cleanly，已在 worktree 分支 feat/v069 提交 commit a1b2c3d。".to_string(),
            },
        ];
        let report_sigs = extract_signals_from_turns(&pure_report_turns);
        assert!(
            report_sigs.is_empty(),
            "pure test/commit status report must not emit troubleshooting clue: {report_sigs:?}"
        );

        // 3. User directive picks last non-unfinished assistant reply instead of initial ack
        let directive_turns = vec![
            TurnEvent::User {
                text: "以后统一不要在 `src-tauri/src/collector.rs` 里提前清空 error_cluster".to_string(),
            },
            TurnEvent::Assistant {
                text: "收到，我先查看 `collector.rs` 相关实现，正在运行检查。".to_string(),
            },
            TurnEvent::Assistant {
                text: "已改为按回合分段并在段末从后往前挑选真根因结论，不再在第一条过渡回复上提前清空。".to_string(),
            },
        ];
        let dir_sigs = extract_signals_from_turns(&directive_turns);
        assert_eq!(dir_sigs.len(), 1);
        assert_eq!(dir_sigs[0].signal_kind, "用户纠正");
        assert!(dir_sigs[0].summary.contains("按回合分段"));
        assert!(!dir_sigs[0].summary.contains("收到，我先查看"));
    }

    #[test]
    fn test_v069_tspace_delegated_worker_and_bot_work_session_filtering() {
        let tmp = TestTempDir::new("v069-delegation");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let ts_root = tmp.path.join("tspace");
        let repo_dir = tmp.path.join("demo-worker-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        // Delegated worker session without sessions/<name>.json, only delegations/<name>/closed.json
        let worker_session = "chat-worker-01";
        fs::create_dir_all(ts_root.join("delegations").join(worker_session)).unwrap();
        fs::write(
            ts_root
                .join("delegations")
                .join(worker_session)
                .join("closed.json"),
            json!({
                "principal": "owner",
                "parent_session": "chat-coordinator-01",
                "delegation": {
                    "version": 1,
                    "isolation": "worktree",
                    "kind": "implement",
                    "worktree": repo_str
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join(worker_session)).unwrap();
        fs::write(
            ts_root
                .join("agent_threads")
                .join(worker_session)
                .join("snapshot.json"),
            json!({
                "seq": 8,
                "thread_id": "worker-thread-1",
                "items": [
                    {
                        "type": "userMessage",
                        "text": "## 任务目标\n请修复第 3 轮独立复审指出的 P0 问题，严禁跨文件修改",
                        "status": "completed"
                    },
                    {
                        "type": "userMessage",
                        "text": "不对，不要修改无关文件，必须严格遵守范围约束",
                        "status": "completed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "cargo test failed: missing cursor_id in `src/export.rs`",
                        "error": true,
                        "status": "failed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "cargo test failed: pagination infinite loop in `src/export.rs`",
                        "error": true,
                        "status": "failed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "test result: ok. 18 passed",
                        "error": false,
                        "status": "completed"
                    },
                    {
                        "type": "agentMessage",
                        "text": "已修复 `src/export.rs` 分页死循环，根因是游标变量未按末条 ID 推进，改为递增 cursor_id 后测试通过。",
                        "status": "completed"
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        // Bot work_session in bots/bots.json
        let bot_work_sess = "chat-bot-cron-01";
        fs::create_dir_all(ts_root.join("bots")).unwrap();
        fs::write(
            ts_root.join("bots").join("bots.json"),
            json!({
                "version": 1,
                "bots": [
                    {
                        "id": "bot-worker",
                        "name": "值守助手",
                        "cwd": repo_dir.to_string_lossy(),
                        "work_session": bot_work_sess
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join(bot_work_sess)).unwrap();
        fs::write(
            ts_root
                .join("agent_threads")
                .join(bot_work_sess)
                .join("snapshot.json"),
            json!({
                "seq": 2,
                "thread_id": "bot-work-1",
                "items": [
                    {
                        "type": "userMessage",
                        "text": "定时唤醒：不要遗漏异常检查，统一输出巡检摘要",
                        "status": "completed"
                    },
                    {
                        "type": "agentMessage",
                        "text": "巡检完成，一切正常。",
                        "status": "completed"
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let now_ms = Local::now().timestamp_millis();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };
        let scan = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            now_ms + 5_000,
        )
        .expect("scan tspace");
        assert_eq!(scan.total_added, 1, "only worker troubleshooting signal should emit");

        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 1);
        assert_eq!(clues[0].signal_kind, "踩坑排障");
        assert_eq!(clues[0].project, "demo-worker-repo");
        assert_eq!(
            clues[0].project_path.as_deref(),
            Some(repo_str.as_str())
        );
    }

    #[test]
    fn test_v069_tspace_memory_delta_retire_skip_in_progress_and_bot_project() {
        let tmp = TestTempDir::new("v069-tspace-mem");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let ts_root = tmp.path.join("tspace");
        let bots_dir = ts_root.join("bots");
        fs::create_dir_all(&bots_dir).unwrap();
        let bots_json = bots_dir.join("bots.json");

        let write_bots = |pokemon_core: &str| {
            fs::write(
                &bots_json,
                json!({
                    "version": 1,
                    "bots": [
                        {
                            "id": "bot-pokemon",
                            "name": "宝可梦代肝",
                            "workspace_id": "__bot__",
                            "cwd": "",
                            "memory": format!(
                                "## 进行中\n第 4 轮代肝执行中\n\n\
                                 ## 当前进行中\n等待战斗结束\n\n\
                                 ## 最近的运行\n上一轮耗时 12s\n\n\
                                 ## 核心机制\n{pokemon_core}"
                            )
                        },
                        {
                            "id": "bot-generic",
                            "name": "助手",
                            "workspace_id": "__bot__",
                            "cwd": "",
                            "memory": "## 沟通偏好\n- 回答简洁直接\n"
                        }
                    ]
                })
                .to_string(),
            )
            .unwrap();
        };

        // 1. Initial scan: transient headings skipped; independent bot routed to "宝可梦代肝", generic bot stays "通用"
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-01）\n\
             - 体力低于 20% 自动回精灵中心补血（2026-12-01）\n",
        );
        let now_ms = Local::now().timestamp_millis();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };
        let scan1 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms,
        )
        .expect("scan1");
        assert_eq!(scan1.total_added, 2);

        let pending1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending1.len(), 2);
        assert!(pending1.iter().all(|c| {
            !c.title.contains("进行中") && !c.title.contains("最近的运行")
        }));
        let pokemon_clue1 = pending1
            .iter()
            .find(|c| c.title.contains("宝可梦代肝"))
            .expect("pokemon clue");
        assert_eq!(pokemon_clue1.project, "宝可梦代肝");
        let generic_clue = pending1
            .iter()
            .find(|c| c.title.contains("沟通偏好"))
            .expect("generic clue");
        assert_eq!(generic_clue.project, "通用");

        // 2. Update 核心机制: append a new line + refresh old date suffix -> retires old pending clue, focuses delta
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-05）\n\
             - 体力低于 20% 自动回精灵中心补血（2026-12-01）\n\
             - 修复 `src/pokemon/battle_loop.ts` 技能冷却判定失误（2026-12-05）\n",
        );
        let scan2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms + 5_000,
        )
        .expect("scan2");
        assert_eq!(scan2.total_added, 1);

        let pending2 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending2.len(), 2);
        let updated_pokemon = pending2
            .iter()
            .find(|c| c.title.contains("宝可梦代肝"))
            .expect("updated pokemon clue");
        assert!(updated_pokemon.summary.contains("battle_loop.ts"));
        assert!(!updated_pokemon.summary.contains("legacy_gym.rs"));
        assert!(updated_pokemon
            .anchors
            .iter()
            .any(|a| a.contains("battle_loop.ts")));
        assert!(!updated_pokemon
            .anchors
            .iter()
            .any(|a| a.contains("legacy_gym.rs")));
        assert!(updated_pokemon.snippet.contains("[本次新增/变更条目]"));
        assert!(updated_pokemon.snippet.contains("[所属章节完整上下文]"));

        let dismissed2 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed2.len(), 1);
        assert_eq!(dismissed2[0].id, pokemon_clue1.id);
        assert_eq!(dismissed2[0].triage_status, "dismissed");
        assert_eq!(dismissed2[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // 3. Pure deletion + timestamp-only edit -> 0 new clues added!
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-06）\n\
             - 修复 `src/pokemon/battle_loop.ts` 技能冷却判定失误（2026-12-06）\n",
        );
        let scan3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("scan3");
        assert_eq!(scan3.total_added, 0, "deletion/date-only edit must not emit clue");
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 2);
    }
}
