use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use toml_edit::{Array as TomlArray, DocumentMut, InlineTable, Item as TomlItem, Table as TomlTable};

use crate::agent_catalog::{
    delete_custom_agent_record, resolve_agent, resolve_all_agents, save_custom_agent_record,
    CustomAgentInput, HookAdapterKind, McpAdapterKind, MemoryRuleKind, ResolvedAgentSpec,
};
pub use crate::store::is_ephemeral_or_internal_cwd;
use crate::store::{
    normalize_dir_path, truncate_chars, SevoStore,
};

pub const HOOK_EVENTS_FILE: &str = "hook_events.jsonl";
const SESSION_START_MAX_CHARS: usize = 3400;
const SESSION_START_MAX_PINNED_SUMMARIES: usize = 5;
const SESSION_START_PINNED_DIGEST_CHARS: usize = 180;
const SESSION_START_MAX_EXPOSURES: usize = 30;
const MCP_REGISTRY_FILE: &str = "mcp_registry.json";
const AGENT_HUB_META_FILE: &str = "agent_hub_meta.json";

const TAKEOVER_START: &str = "<!-- SEVO_MANAGED:TAKEOVER:START -->";
const TAKEOVER_END: &str = "<!-- SEVO_MANAGED:TAKEOVER:END -->";
const SEVO_HOOK_TAG: &str = "sevo-mcp";
const ANTIGRAVITY_HOOK_KEY: &str = "sevo-memory";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerRecord {
    pub id: String,
    #[serde(default = "default_stdio")]
    pub transport: String, // "stdio" | "http"
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub target_agents: Vec<String>,
    #[serde(default)]
    pub builtin_sevo: bool,
    #[serde(default)]
    pub description: String,
}

fn default_stdio() -> String {
    "stdio".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfigInput {
    pub id: String,
    #[serde(default = "default_stdio")]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub target_agents: Vec<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentIntegrationStatus {
    pub id: String,
    pub label: String,
    pub tier: u8,
    pub is_custom: bool,
    pub installed: bool,
    pub supports_hooks: bool,
    pub supports_memory_takeover: bool,
    pub supports_mcp: bool,
    pub hook_installed: bool,
    pub memory_takeover_installed: bool,
    pub supports_native_auto_memory_toggle: bool,
    pub native_auto_memory_disabled: bool,
    pub sevo_mcp_connected: bool,
    pub existing_mcp_names: Vec<String>,
    pub skills_dir: String,
    pub canonical_skills_shared: bool,
    pub hook_config_path: String,
    pub memory_config_path: String,
    pub mcp_config_path: String,
    pub mcp_format: String, // "json" | "toml" | "none"
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHubState {
    pub sevo_mcp_binary: String,
    pub sevo_mcp_found: bool,
    pub recent_hook_event_count: usize,
    pub last_hook_event_at: String,
    pub agents: Vec<AgentIntegrationStatus>,
    pub mcp_servers: Vec<McpServerRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportMcpsResult {
    pub imported_count: usize,
    pub merged_count: usize,
    pub state: AgentHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMcpsResult {
    pub synced_agents: Vec<String>,
    pub written_entries: usize,
    pub removed_entries: usize,
    pub warnings: Vec<String>,
    pub state: AgentHubState,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentHubMeta {
    #[serde(default)]
    managed_mcp_keys: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookEventRecord {
    pub ts: String,
    pub agent: String,
    pub event: String,
    pub cwd: String,
    #[serde(default)]
    pub transcript_path: String,
}

fn backtrack_sandbox_home(raw_home: PathBuf) -> PathBuf {
    let norm = raw_home.to_string_lossy().replace('\\', "/");
    if !norm.contains("/.canvas-dev/data/agent-accounts/") {
        return raw_home;
    }
    for prefix in ["/Users/", "/home/"] {
        if let Some(rest) = norm.strip_prefix(prefix) {
            if let Some(user_seg) = rest.split('/').next().filter(|s| !s.is_empty()) {
                let candidate = PathBuf::from(format!("{prefix}{user_seg}"));
                if candidate.is_dir() {
                    return candidate;
                }
            }
        }
    }
    if let Some(idx) = norm.find("/.canvas-dev/data/agent-accounts/") {
        let candidate = PathBuf::from(&norm[..idx]);
        if candidate.is_dir() {
            return candidate;
        }
    }
    raw_home
}

pub fn user_home_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return backtrack_sandbox_home(PathBuf::from(p));
        }
        if let Some(p) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return backtrack_sandbox_home(PathBuf::from(p));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(p) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return backtrack_sandbox_home(PathBuf::from(p));
        }
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return backtrack_sandbox_home(PathBuf::from(p));
        }
    }
    PathBuf::from(".")
}

fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

pub fn resolve_sevo_mcp_binary() -> (PathBuf, bool) {
    let bin_name = if cfg!(target_os = "windows") {
        "sevo-mcp.exe"
    } else {
        "sevo-mcp"
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case(bin_name) {
                return (strip_windows_verbatim_prefix(exe), true);
            }
        }
        if let Some(dir) = exe.parent() {
            let mut candidates = vec![dir.join(bin_name), dir.join("resources").join(bin_name)];
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("Resources").join(bin_name));
            }
            for c in candidates {
                if c.is_file() {
                    let resolved = strip_windows_verbatim_prefix(fs::canonicalize(&c).unwrap_or(c));
                    return (resolved, true);
                }
            }
        }
    }

    let dev_candidates = [
        PathBuf::from("src-tauri").join("target").join("debug").join(bin_name),
        PathBuf::from("src-tauri").join("target").join("release").join(bin_name),
        PathBuf::from("target").join("debug").join(bin_name),
        PathBuf::from("target").join("release").join(bin_name),
    ];
    for c in dev_candidates {
        if c.is_file() {
            let resolved = strip_windows_verbatim_prefix(fs::canonicalize(&c).unwrap_or(c));
            return (resolved, true);
        }
    }

    (PathBuf::from(bin_name), false)
}

fn shell_quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(target_os = "windows") {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else if raw.contains([' ', '\'', '"', '$', '(', ')']) {
        format!("'{}'", raw.replace('\'', "'\\''"))
    } else {
        raw.to_string()
    }
}

fn build_hook_command(sevo_mcp_bin: &Path, data_dir: &Path, agent: &str, event: &str) -> String {
    format!(
        "{} --data-dir {} hook {} {}",
        shell_quote_path(sevo_mcp_bin),
        shell_quote_path(data_dir),
        agent,
        event
    )
}

#[derive(Debug, Clone)]
struct AccountSlotTargets {
    mcp_config: PathBuf,
    hook_config: PathBuf,
    memory_config: PathBuf,
}

fn collect_account_slot_targets(home: &Path, agent_id: &str) -> Vec<AccountSlotTargets> {
    let accounts_dir = home
        .join(".canvas-dev")
        .join("data")
        .join("agent-accounts")
        .join(agent_id);
    let Ok(entries) = fs::read_dir(&accounts_dir) else {
        return Vec::new();
    };
    let mut slot_dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    slot_dirs.sort();

    let mut out = Vec::new();
    for slot_dir in slot_dirs {
        match agent_id {
            "antigravity" => {
                let slot_home = slot_dir.join("home");
                if slot_home.join(".gemini").is_dir() {
                    out.push(AccountSlotTargets {
                        mcp_config: slot_home.join(".gemini/config/mcp_config.json"),
                        hook_config: slot_home.join(".gemini/config/hooks.json"),
                        memory_config: slot_home.join(".gemini/GEMINI.md"),
                    });
                }
            }
            "codex" => {
                let home_codex = slot_dir.join("home").join(".codex");
                if home_codex.is_dir() {
                    out.push(AccountSlotTargets {
                        mcp_config: home_codex.join("config.toml"),
                        hook_config: home_codex.join("hooks.json"),
                        memory_config: home_codex.join("AGENTS.md"),
                    });
                } else if slot_dir.join("config.toml").is_file() {
                    out.push(AccountSlotTargets {
                        mcp_config: slot_dir.join("config.toml"),
                        hook_config: slot_dir.join("hooks.json"),
                        memory_config: slot_dir.join("AGENTS.md"),
                    });
                } else if slot_dir.join(".codex").is_dir() {
                    let dot_codex = slot_dir.join(".codex");
                    out.push(AccountSlotTargets {
                        mcp_config: dot_codex.join("config.toml"),
                        hook_config: dot_codex.join("hooks.json"),
                        memory_config: dot_codex.join("AGENTS.md"),
                    });
                }
            }
            "claude" => {
                let home_claude = slot_dir.join("home").join(".claude");
                if home_claude.is_dir() {
                    let slot_home = slot_dir.join("home");
                    out.push(AccountSlotTargets {
                        mcp_config: slot_home.join(".claude.json"),
                        hook_config: home_claude.join("settings.json"),
                        memory_config: home_claude.join("CLAUDE.md"),
                    });
                } else if slot_dir.join(".claude").is_dir() {
                    out.push(AccountSlotTargets {
                        mcp_config: slot_dir.join(".claude.json"),
                        hook_config: slot_dir.join(".claude/settings.json"),
                        memory_config: slot_dir.join(".claude/CLAUDE.md"),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

// ============================================================================
// Native Hook Runner (`sevo-mcp hook <agent> <event>`)
// ============================================================================

pub fn is_internal_curator_cwd(cwd: &str) -> bool {
    is_ephemeral_or_internal_cwd(cwd)
}

fn is_internal_run_env_with<F>(get_env: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    matches!(get_env("SEVO_INTERNAL_RUN").as_deref().map(str::trim), Some("1"))
        || matches!(
            get_env("SEVO_EDITOR_INTERNAL_RUN").as_deref().map(str::trim),
            Some("1")
        )
}

pub fn run_hook_command(data_dir: &Path, agent: &str, event: &str, stdin_raw: &str) -> Value {
    run_hook_command_with_env(data_dir, agent, event, stdin_raw, |k| std::env::var(k).ok())
}

fn run_hook_command_with_env<F>(
    data_dir: &Path,
    agent: &str,
    event: &str,
    stdin_raw: &str,
    get_env: F,
) -> Value
where
    F: Fn(&str) -> Option<String>,
{
    if is_internal_run_env_with(get_env) {
        return json!({});
    }
    let payload: Value = serde_json::from_str(stdin_raw.trim()).unwrap_or_else(|_| json!({}));
    let cwd = extract_hook_cwd(&payload);
    if is_ephemeral_or_internal_cwd(&cwd) {
        return json!({});
    }
    let transcript_path = extract_hook_transcript(&payload);
    let agent_norm = agent.trim().to_ascii_lowercase();
    let event_norm = event.trim().to_ascii_lowercase();

    match event_norm.as_str() {
        "session-start" | "session_start" | "sessionstart" => {
            let session_key = extract_hook_session_key(&payload, &agent_norm, &cwd);
            let (context_md, _) =
                build_session_start_context_with_notes(data_dir, &cwd, Some(&session_key));
            if context_md.trim().is_empty() {
                return json!({});
            }
            format_session_start_output(&agent_norm, &context_md)
        }
        "prompt" | "user-prompt-submit" | "user_prompt_submit" | "userpromptsubmit" | "recall" => {
            json!({})
        }
        "stop" | "pre-compact" | "pre_compact" | "precompact" | "session-end" | "session_end"
        | "sessionend" | "after-agent" | "pre-compress" => {
            let _ = append_hook_event(
                data_dir,
                HookEventRecord {
                    ts: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                    agent: agent_norm,
                    event: event_norm,
                    cwd,
                    transcript_path,
                },
            );
            json!({})
        }
        _ => json!({}),
    }
}

fn extract_hook_cwd(payload: &Value) -> String {
    for key in ["cwd", "workingDirectory", "working_directory", "projectPath"] {
        if let Some(s) = payload.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
    }
    for arr_key in ["workspacePaths", "workspace_roots", "workspaceRoots"] {
        if let Some(first) = payload
            .get(arr_key)
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_str())
        {
            if !first.trim().is_empty() {
                return first.trim().to_string();
            }
        }
    }
    std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn extract_hook_transcript(payload: &Value) -> String {
    for key in ["transcriptPath", "transcript_path"] {
        if let Some(s) = payload.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
    }
    String::new()
}

fn extract_hook_session_key(payload: &Value, agent_norm: &str, cwd: &str) -> String {
    for key in ["conversationId", "session_id", "sessionId", "thread_id"] {
        if let Some(s) = payload.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    format!("{agent_norm}:{cwd}")
}

pub fn lookup_injected_notes_for_session(
    data_dir: &Path,
    session_hint: Option<&str>,
    cwd_hint: Option<&str>,
) -> Vec<String> {
    let Ok(store) = SevoStore::open(data_dir.to_path_buf()) else {
        return Vec::new();
    };
    store.lookup_active_notes_for_session(session_hint, cwd_hint)
}

#[allow(dead_code)]
fn build_session_start_context(data_dir: &Path, cwd: &str) -> String {
    build_session_start_context_with_notes(data_dir, cwd, None).0
}

fn build_session_start_context_with_notes(
    data_dir: &Path,
    cwd: &str,
    session_key: Option<&str>,
) -> (String, Vec<String>) {
    let Ok(store) = SevoStore::open(data_dir.to_path_buf()) else {
        return (String::new(), Vec::new());
    };
    let cwd_opt = if cwd.trim().is_empty() {
        None
    } else {
        Some(cwd.trim())
    };
    let Ok(pack) = store.bootstrap_project(None, cwd_opt) else {
        return (String::new(), Vec::new());
    };

    if pack.pinned_rules.is_empty() && pack.note_map.is_empty() {
        return (String::new(), Vec::new());
    }

    const FOOTER: &str = "\n> 记忆接管提示：请勿在本地零散新建重复的 MEMORY 文件；如遇持久偏好、用户纠正或非显然排障坑点，请通过 `sevo_drop_clue` 沉淀至 Sevo 统一管理。\n";
    let footer_chars = FOOTER.chars().count();
    let body_budget = SESSION_START_MAX_CHARS.saturating_sub(footer_chars);

    let mut out = String::with_capacity(SESSION_START_MAX_CHARS);
    let proj_label = if pack.resolved_project.trim().is_empty() {
        "通用".to_string()
    } else {
        pack.resolved_project.trim().to_string()
    };
    out.push_str(&format!(
        "## Sevo 本地记忆已自动注入（当前项目：{proj_label}）\n"
    ));
    let mut used_chars = out.chars().count();

    let mut injected_pinned_ids: Vec<String> = Vec::new();
    let mut injected_pinned_set: BTreeSet<String> = BTreeSet::new();

    if !pack.pinned_rules.is_empty() {
        let section_header = "\n### 置顶红线与重点\n";
        let mut header_written = false;
        for note in pack.pinned_rules.iter().take(SESSION_START_MAX_PINNED_SUMMARIES) {
            let scope_tag = if note.from_global { "[通用] " } else { "" };
            let snippet = truncate_chars(note.digest.trim(), SESSION_START_PINNED_DIGEST_CHARS);
            let line = format!(
                "- **{scope_tag}{}**（`{}`）：{}\n",
                note.title.trim(),
                note.note_id,
                snippet.replace('\n', " ")
            );
            let extra = if header_written {
                0
            } else {
                section_header.chars().count()
            };
            let line_chars = line.chars().count();
            if used_chars + extra + line_chars > body_budget {
                break;
            }
            if !header_written {
                out.push_str(section_header);
                used_chars += extra;
                header_written = true;
            }
            out.push_str(&line);
            used_chars += line_chars;
            if injected_pinned_set.insert(note.note_id.clone()) {
                injected_pinned_ids.push(note.note_id.clone());
            }
        }
    }

    // Build one-line on-demand catalog: overflow pinned rules (>5 or budget-trimmed) degrade here first, then note_map
    let mut catalog_entries: Vec<(String, bool, String)> = Vec::new();
    let mut catalog_seen: BTreeSet<String> = BTreeSet::new();
    for note in &pack.pinned_rules {
        if injected_pinned_set.contains(&note.note_id) || !catalog_seen.insert(note.note_id.clone()) {
            continue;
        }
        let scope_tag = if note.from_global { "[通用] " } else { "" };
        let hint = if note.trigger_hint.trim().is_empty() {
            "置顶重点规范".to_string()
        } else {
            truncate_chars(&note.trigger_hint, 80)
        };
        catalog_entries.push((
            note.note_id.clone(),
            false,
            format!(
                "- {scope_tag}**{}** (`{}`) — {}\n",
                note.title.trim(),
                note.note_id,
                hint.replace('\n', " ")
            ),
        ));
    }
    for item in &pack.note_map {
        if injected_pinned_set.contains(&item.note_id) || !catalog_seen.insert(item.note_id.clone()) {
            continue;
        }
        let scope_tag = if item.from_global { "[通用] " } else { "" };
        let hint = if item.trigger_hint.trim().is_empty() {
            format!("范围：{}", item.scope)
        } else {
            truncate_chars(&item.trigger_hint, 80)
        };
        catalog_entries.push((
            item.note_id.clone(),
            !item.pinned,
            format!(
                "- {scope_tag}**{}** (`{}`) — {}\n",
                item.title.trim(),
                item.note_id,
                hint.replace('\n', " ")
            ),
        ));
    }

    let mut shown_map_ids: Vec<String> = Vec::new();
    if !catalog_entries.is_empty() {
        let section_header =
            "\n### 按需查阅目录（命中适用场景时，动手前调用 `sevo_read` 读全文；目录外疑难调 `sevo_recall`）\n";
        let mut header_written = false;
        for (note_id, is_unpinned_map_item, line) in catalog_entries {
            let extra = if header_written {
                0
            } else {
                section_header.chars().count()
            };
            let line_chars = line.chars().count();
            if used_chars + extra + line_chars > body_budget {
                break;
            }
            if !header_written {
                out.push_str(section_header);
                used_chars += extra;
                header_written = true;
            }
            out.push_str(&line);
            used_chars += line_chars;
            if is_unpinned_map_item && shown_map_ids.len() < SESSION_START_MAX_EXPOSURES {
                shown_map_ids.push(note_id);
            }
        }
    }

    let fallback_sid = format!("session-start:{}", normalize_dir_path(cwd));
    let sid = session_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_sid);
    if !injected_pinned_ids.is_empty() {
        let _ = store.record_session_note_pinned(sid, cwd, &injected_pinned_ids);
    }
    if !shown_map_ids.is_empty() {
        let _ = store.record_session_note_exposures(sid, cwd, &shown_map_ids);
    }

    if used_chars + footer_chars <= SESSION_START_MAX_CHARS {
        out.push_str(FOOTER);
    }

    let final_md = if out.chars().count() > SESSION_START_MAX_CHARS {
        truncate_chars(&out, SESSION_START_MAX_CHARS)
    } else {
        out
    };
    (final_md, injected_pinned_ids)
}

fn format_session_start_output(agent: &str, context_md: &str) -> Value {
    match agent {
        "antigravity" => json!({
            "injectSteps": [
                {
                    "systemMessage": {
                        "systemMessage": context_md
                    }
                }
            ]
        }),
        "cursor" => json!({
            "additional_context": context_md
        }),
        _ => json!({
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": context_md
            }
        }),
    }
}

pub fn append_hook_event(data_dir: &Path, event: HookEventRecord) -> Result<(), String> {
    if is_ephemeral_or_internal_cwd(&event.cwd) {
        return Ok(());
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let path = data_dir.join(HOOK_EVENTS_FILE);
    let line = serde_json::to_string(&event).map_err(|e| format!("序列化 Hook 事件失败: {e}"))?;

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("写入 Hook 事件队列失败: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("追加 Hook 事件失败: {e}"))?;

    if let Ok(content) = fs::read_to_string(&path) {
        let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() > 240 {
            let kept = &lines[lines.len().saturating_sub(120)..];
            let _ = fs::write(&path, format!("{}\n", kept.join("\n")));
        }
    }
    Ok(())
}

pub fn hook_events_fingerprint(data_dir: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(data_dir.join(HOOK_EVENTS_FILE)).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

fn read_recent_hook_stats(data_dir: &Path) -> (usize, String) {
    let path = data_dir.join(HOOK_EVENTS_FILE);
    let Ok(raw) = fs::read_to_string(path) else {
        return (0, String::new());
    };
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let count = lines.len();
    let last_ts = lines
        .last()
        .and_then(|l| serde_json::from_str::<HookEventRecord>(l).ok())
        .map(|e| e.ts)
        .unwrap_or_default();
    (count, last_ts)
}

// ============================================================================
// Generic Adapter Helpers
// ============================================================================

fn read_json_object(path: &Path) -> Map<String, Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_json_object(path: &Path, obj: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(obj.clone()))
        .map_err(|e| format!("序列化 JSON 失败: {e}"))?;
    fs::write(path, format!("{text}\n"))
        .map_err(|e| format!("写入 {} 失败: {e}", path.display()))
}

fn entry_is_sevo_hook(entry: &Value) -> bool {
    if entry
        .get("_sevo_managed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(cmd) = entry.get("command").and_then(|v| v.as_str()) {
        if cmd.contains(SEVO_HOOK_TAG) && cmd.contains(" hook ") {
            return true;
        }
    }
    if let Some(arr) = entry.get("hooks").and_then(|v| v.as_array()) {
        if arr.iter().any(entry_is_sevo_hook) {
            return true;
        }
    }
    false
}

fn zcode_hook_item_is_sevo(entry: &Value) -> bool {
    if entry
        .get("_sevo_managed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(cmd) = entry.get("command").and_then(|v| v.as_str()) {
        if cmd.to_ascii_lowercase().contains(SEVO_HOOK_TAG) {
            return true;
        }
    }
    if let Some(arr) = entry.get("hooks").and_then(|v| v.as_array()) {
        if arr.iter().any(zcode_hook_item_is_sevo) {
            return true;
        }
    }
    false
}

fn strip_sevo_from_zcode_event_array(arr: &mut Vec<Value>) {
    arr.retain_mut(|group| {
        if let Some(inner_hooks) = group.get_mut("hooks").and_then(|v| v.as_array_mut()) {
            inner_hooks.retain(|item| !zcode_hook_item_is_sevo(item));
            !inner_hooks.is_empty()
        } else {
            !zcode_hook_item_is_sevo(group)
        }
    });
}

fn detect_hook_installed(spec: &ResolvedAgentSpec) -> bool {
    let Some(ref hook_path) = spec.hook_config else {
        return false;
    };
    match spec.hook_adapter {
        HookAdapterKind::None => false,
        HookAdapterKind::OpenCodePlugin => hook_path.is_file(),
        HookAdapterKind::DshCordisPlugin => {
            hook_path.is_file()
                && fs::read_to_string(hook_path)
                    .map(|s| s.contains("SEVO_MANAGED_DSH_PLUGIN"))
                    .unwrap_or(false)
        }
        HookAdapterKind::AntigravityNamed => {
            let root = read_json_object(hook_path);
            root.contains_key(ANTIGRAVITY_HOOK_KEY)
        }
        HookAdapterKind::ZCodeConfig => {
            if !hook_path.is_file() {
                return false;
            }
            let root = read_json_object(hook_path);
            let Some(hooks) = root.get("hooks").and_then(|v| v.as_object()) else {
                return false;
            };
            if hooks.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
                return false;
            }
            let Some(events) = hooks.get("events").and_then(|v| v.as_object()) else {
                return false;
            };
            ["SessionStart", "Stop"].iter().any(|ev_name| {
                events
                    .get(*ev_name)
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().any(zcode_hook_item_is_sevo))
                    .unwrap_or(false)
            })
        }
        HookAdapterKind::ClaudeSettings
        | HookAdapterKind::CodexHooks
        | HookAdapterKind::CursorHooks
        | HookAdapterKind::GeminiSettings => {
            let root = read_json_object(hook_path);
            let Some(hooks) = root.get("hooks").and_then(|v| v.as_object()) else {
                return false;
            };
            hooks.values().any(|ev| {
                ev.as_array()
                    .map(|arr| arr.iter().any(entry_is_sevo_hook))
                    .unwrap_or(false)
            })
        }
    }
}

fn detect_memory_takeover(spec: &ResolvedAgentSpec) -> bool {
    let Some(ref mem_path) = spec.memory_config else {
        return false;
    };
    fs::read_to_string(mem_path)
        .map(|s| s.contains(TAKEOVER_START) && s.contains(TAKEOVER_END))
        .unwrap_or(false)
}

fn detect_claude_auto_memory_disabled(spec: &ResolvedAgentSpec) -> bool {
    if !spec.supports_native_auto_memory_toggle {
        return false;
    }
    let Some(ref path) = spec.hook_config else {
        return false;
    };
    let settings = read_json_object(path);
    settings.get("autoMemoryEnabled").and_then(|v| v.as_bool()) == Some(false)
}

fn read_existing_mcps_for_agent(spec: &ResolvedAgentSpec) -> Vec<McpServerRecord> {
    let mut out = Vec::new();
    let Some(ref mcp_path) = spec.mcp_config else {
        return out;
    };
    match spec.mcp_adapter {
        McpAdapterKind::None => out,
        McpAdapterKind::CodexToml => {
            let Ok(raw) = fs::read_to_string(mcp_path) else {
                return out;
            };
            let Ok(doc) = raw.parse::<DocumentMut>() else {
                return out;
            };
            let Some(servers) = doc.get("mcp_servers").and_then(|i| i.as_table()) else {
                return out;
            };
            for (name, item) in servers.iter() {
                let Some(tbl) = item.as_table() else { continue };
                let url = tbl
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let command = tbl
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let args: Vec<String> = tbl
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut env = BTreeMap::new();
                if let Some(env_tbl) = tbl.get("env").and_then(|v| v.as_table_like()) {
                    for (k, v) in env_tbl.iter() {
                        if let Some(s) = v.as_str() {
                            env.insert(k.to_string(), s.to_string());
                        }
                    }
                }
                let mut headers = BTreeMap::new();
                if let Some(hdr_tbl) = tbl.get("http_headers").and_then(|v| v.as_table_like()) {
                    for (k, v) in hdr_tbl.iter() {
                        if let Some(s) = v.as_str() {
                            headers.insert(k.to_string(), s.to_string());
                        }
                    }
                }
                let transport = if !url.is_empty() && command.is_empty() {
                    "http".to_string()
                } else {
                    "stdio".to_string()
                };
                if command.is_empty() && url.is_empty() {
                    continue;
                }
                out.push(McpServerRecord {
                    id: name.to_string(),
                    transport,
                    command,
                    args,
                    url,
                    env,
                    headers,
                    enabled: true,
                    target_agents: vec![spec.id.clone()],
                    builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                    description: String::new(),
                });
            }
            out
        }
        McpAdapterKind::OpenCodeJson => {
            let root = read_json_object(mcp_path);
            let Some(mcp_map) = root.get("mcp").and_then(|v| v.as_object()) else {
                return out;
            };
            for (name, val) in mcp_map {
                let Some(obj) = val.as_object() else { continue };
                let kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("local");
                let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                if kind == "remote" {
                    let url = obj
                        .get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if url.is_empty() {
                        continue;
                    }
                    let headers = json_string_map(obj.get("headers"));
                    out.push(McpServerRecord {
                        id: name.clone(),
                        transport: "http".to_string(),
                        command: String::new(),
                        args: Vec::new(),
                        url,
                        env: BTreeMap::new(),
                        headers,
                        enabled,
                        target_agents: vec![spec.id.clone()],
                        builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                        description: String::new(),
                    });
                } else {
                    let cmd_arr: Vec<String> = obj
                        .get("command")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let Some((first, rest)) = cmd_arr.split_first() else {
                        continue;
                    };
                    let env = json_string_map(obj.get("environment"));
                    out.push(McpServerRecord {
                        id: name.clone(),
                        transport: "stdio".to_string(),
                        command: first.clone(),
                        args: rest.to_vec(),
                        url: String::new(),
                        env,
                        headers: BTreeMap::new(),
                        enabled,
                        target_agents: vec![spec.id.clone()],
                        builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                        description: String::new(),
                    });
                }
            }
            out
        }
        McpAdapterKind::StandardJson | McpAdapterKind::WindsurfJson | McpAdapterKind::ZCodeJson => {
            let root = read_json_object(mcp_path);
            let servers_opt = match spec.mcp_adapter {
                McpAdapterKind::ZCodeJson => root
                    .get("mcp")
                    .and_then(|v| v.get("servers"))
                    .and_then(|v| v.as_object()),
                _ => root.get("mcpServers").and_then(|v| v.as_object()),
            };
            let Some(servers) = servers_opt else {
                return out;
            };
            for (name, val) in servers {
                let Some(obj) = val.as_object() else { continue };
                let command = obj
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let url = obj
                    .get("url")
                    .or_else(|| obj.get("serverUrl"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let args: Vec<String> = obj
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let env = json_string_map(obj.get("env"));
                let headers = json_string_map(obj.get("headers"));
                let transport = if !url.is_empty() && command.is_empty() {
                    "http".to_string()
                } else {
                    "stdio".to_string()
                };
                if command.is_empty() && url.is_empty() {
                    continue;
                }
                out.push(McpServerRecord {
                    id: name.clone(),
                    transport,
                    command,
                    args,
                    url,
                    env,
                    headers,
                    enabled: true,
                    target_agents: vec![spec.id.clone()],
                    builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                    description: String::new(),
                });
            }
            out
        }
    }
}

fn json_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

// ============================================================================
// Registry & Metadata Persistence
// ============================================================================

fn load_meta(data_dir: &Path) -> AgentHubMeta {
    fs::read_to_string(data_dir.join(AGENT_HUB_META_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<AgentHubMeta>(&s).ok())
        .unwrap_or_default()
}

fn save_meta(data_dir: &Path, meta: &AgentHubMeta) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(meta).map_err(|e| format!("序列化元数据失败: {e}"))?;
    fs::write(data_dir.join(AGENT_HUB_META_FILE), format!("{text}\n"))
        .map_err(|e| format!("保存 Agent Hub 元数据失败: {e}"))
}

fn ensure_sevo_data_dir_arg(rec: &mut McpServerRecord, data_dir: &Path) {
    if !rec.builtin_sevo || rec.transport != "stdio" || rec.env.contains_key("SEVO_DATA_DIR") {
        return;
    }
    let data_dir_str = data_dir.to_string_lossy().to_string();
    let mut new_args = Vec::with_capacity(rec.args.len() + 2);
    let mut i = 0usize;
    while i < rec.args.len() {
        if rec.args[i] == "--data-dir" {
            i += 2;
            continue;
        }
        if rec.args[i].starts_with("--data-dir=") {
            i += 1;
            continue;
        }
        new_args.push(rec.args[i].clone());
        i += 1;
    }
    new_args.insert(0, data_dir_str);
    new_args.insert(0, "--data-dir".to_string());
    rec.args = new_args;
}

fn load_registry(data_dir: &Path, sevo_mcp_bin: &Path) -> Vec<McpServerRecord> {
    let mut list: Vec<McpServerRecord> = fs::read_to_string(data_dir.join(MCP_REGISTRY_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<McpServerRecord>>(&s).ok())
        .unwrap_or_default();

    let sevo_bin_str = sevo_mcp_bin.to_string_lossy().to_string();
    if let Some(existing) = list.iter_mut().find(|s| s.id.eq_ignore_ascii_case("sevo")) {
        existing.builtin_sevo = true;
        if existing.command.trim().is_empty() || existing.command == "sevo-mcp" {
            existing.command = sevo_bin_str;
        }
        ensure_sevo_data_dir_arg(existing, data_dir);
        if existing.description.trim().is_empty() {
            existing.description =
                "Sevo 本地知识工作台只读检索、线索沉淀与提案提交服务".to_string();
        }
    } else {
        let mut rec = McpServerRecord {
            id: "sevo".to_string(),
            transport: "stdio".to_string(),
            command: sevo_bin_str,
            args: Vec::new(),
            url: String::new(),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            enabled: true,
            target_agents: Vec::new(),
            builtin_sevo: true,
            description: "Sevo 本地知识工作台只读检索、线索沉淀与提案提交服务".to_string(),
        };
        ensure_sevo_data_dir_arg(&mut rec, data_dir);
        list.insert(0, rec);
    }

    list
}

fn save_registry(data_dir: &Path, list: &[McpServerRecord]) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let text =
        serde_json::to_string_pretty(list).map_err(|e| format!("序列化 MCP 注册表失败: {e}"))?;
    fs::write(data_dir.join(MCP_REGISTRY_FILE), format!("{text}\n"))
        .map_err(|e| format!("写入 MCP 注册表失败: {e}"))
}

// ============================================================================
// Public Hub Operations
// ============================================================================

pub fn get_agent_hub_state(data_dir: &Path) -> AgentHubState {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    get_agent_hub_state_with_home(data_dir, &home, &sevo_bin, found)
}

pub fn get_agent_hub_state_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
) -> AgentHubState {
    let (recent_hook_event_count, last_hook_event_at) = read_recent_hook_stats(data_dir);
    let mut mcp_servers = load_registry(data_dir, sevo_mcp_bin);
    let all_specs = resolve_all_agents(data_dir, home);
    let mut agents = Vec::with_capacity(all_specs.len());
    let mut detected_sevo_agents = BTreeSet::new();

    for spec in &all_specs {
        let installed = spec.is_installed();
        let existing_mcps = read_existing_mcps_for_agent(spec);
        let existing_mcp_names: Vec<String> = existing_mcps.iter().map(|m| m.id.clone()).collect();
        let sevo_mcp_connected = existing_mcp_names
            .iter()
            .any(|n| n.eq_ignore_ascii_case("sevo"));
        if sevo_mcp_connected {
            detected_sevo_agents.insert(spec.id.clone());
        }

        agents.push(AgentIntegrationStatus {
            id: spec.id.clone(),
            label: spec.label.clone(),
            tier: spec.tier,
            is_custom: spec.is_custom,
            installed,
            supports_hooks: spec.supports_hooks(),
            supports_memory_takeover: spec.supports_memory_takeover(),
            supports_mcp: spec.supports_mcp(),
            hook_installed: detect_hook_installed(spec),
            memory_takeover_installed: detect_memory_takeover(spec),
            supports_native_auto_memory_toggle: spec.supports_native_auto_memory_toggle,
            native_auto_memory_disabled: detect_claude_auto_memory_disabled(spec),
            sevo_mcp_connected,
            existing_mcp_names,
            skills_dir: spec.skills_dir.to_string_lossy().to_string(),
            canonical_skills_shared: spec.canonical_skills_shared,
            hook_config_path: spec
                .hook_config
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            memory_config_path: spec
                .memory_config
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            mcp_config_path: spec
                .mcp_config
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            mcp_format: spec.mcp_format.clone(),
            notes: spec.notes.clone(),
        });
    }

    if let Some(sevo_rec) = mcp_servers.iter_mut().find(|m| m.builtin_sevo) {
        if sevo_rec.target_agents.is_empty() && !detected_sevo_agents.is_empty() {
            sevo_rec.target_agents = detected_sevo_agents.into_iter().collect();
        }
    }

    AgentHubState {
        sevo_mcp_binary: sevo_mcp_bin.to_string_lossy().to_string(),
        sevo_mcp_found,
        recent_hook_event_count,
        last_hook_event_at,
        agents,
        mcp_servers,
    }
}

pub fn save_custom_agent(
    data_dir: &Path,
    input: CustomAgentInput,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    save_custom_agent_record(data_dir, input)?;
    Ok(get_agent_hub_state_with_home(data_dir, &home, &sevo_bin, found))
}

pub fn delete_custom_agent(data_dir: &Path, agent_id: &str) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    delete_custom_agent_record(data_dir, agent_id)?;
    Ok(get_agent_hub_state_with_home(data_dir, &home, &sevo_bin, found))
}

pub fn toggle_agent_hooks(
    data_dir: &Path,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    toggle_agent_hooks_with_home(data_dir, &home, &sevo_bin, found, agent_id, enabled)
}

#[allow(clippy::too_many_arguments)]
fn apply_hooks_to_path(
    hook_adapter: HookAdapterKind,
    hook_path: &Path,
    agent_id: &str,
    agent_label: &str,
    skills_dir: &Path,
    home: &Path,
    data_dir: &Path,
    sevo_mcp_bin: &Path,
    enabled: bool,
) -> Result<(), String> {
    match hook_adapter {
        HookAdapterKind::None => {
            return Err(format!("{agent_label} 暂未支持生命周期 Hook 适配"));
        }
        HookAdapterKind::ClaudeSettings => {
            let mut root = read_json_object(hook_path);
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            for val in hooks_obj.values_mut() {
                if let Some(arr) = val.as_array_mut() {
                    arr.retain(|item| !entry_is_sevo_hook(item));
                }
            }
            let specs = [
                ("SessionStart", "startup|resume|compact", "session-start", 5),
                ("PreCompact", "", "pre-compact", 5),
                ("Stop", "", "stop", 5),
                ("SessionEnd", "", "session-end", 5),
            ];
            if enabled {
                for (ev_name, matcher, sub_ev, timeout) in specs {
                    let arr_val = hooks_obj
                        .entry(ev_name.to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if !arr_val.is_array() {
                        *arr_val = Value::Array(Vec::new());
                    }
                    let arr = arr_val.as_array_mut().unwrap();
                    arr.push(json!({
                        "matcher": matcher,
                        "hooks": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, data_dir, agent_id, sub_ev),
                            "timeout": timeout
                        }]
                    }));
                }
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(hook_path, &root)?;
        }
        HookAdapterKind::CodexHooks => {
            let mut root = read_json_object(hook_path);
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            for val in hooks_obj.values_mut() {
                if let Some(arr) = val.as_array_mut() {
                    arr.retain(|item| !entry_is_sevo_hook(item));
                }
            }
            let specs = [
                ("SessionStart", "session-start", 5),
                ("Stop", "stop", 5),
                ("SessionEnd", "session-end", 5),
            ];
            if enabled {
                for (ev_name, sub_ev, timeout) in specs {
                    let arr_val = hooks_obj
                        .entry(ev_name.to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if !arr_val.is_array() {
                        *arr_val = Value::Array(Vec::new());
                    }
                    let arr = arr_val.as_array_mut().unwrap();
                    arr.push(json!({
                        "matcher": "",
                        "hooks": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, data_dir, agent_id, sub_ev),
                            "timeout": timeout
                        }]
                    }));
                }
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(hook_path, &root)?;
        }
        HookAdapterKind::GeminiSettings => {
            let mut root = read_json_object(hook_path);
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            let specs = [
                ("SessionStart", "session-start", 5000),
                ("PreCompress", "pre-compact", 5000),
                ("AfterAgent", "stop", 5000),
                ("SessionEnd", "session-end", 5000),
            ];
            for (ev_name, sub_ev, timeout_ms) in specs {
                let arr_val = hooks_obj
                    .entry(ev_name.to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if !arr_val.is_array() {
                    *arr_val = Value::Array(Vec::new());
                }
                let arr = arr_val.as_array_mut().unwrap();
                arr.retain(|item| !entry_is_sevo_hook(item));
                if enabled {
                    arr.push(json!({
                        "matcher": "",
                        "hooks": [{
                            "name": format!("sevo-{sub_ev}"),
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, data_dir, "gemini", sub_ev),
                            "timeout": timeout_ms
                        }]
                    }));
                }
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(hook_path, &root)?;
        }
        HookAdapterKind::AntigravityNamed => {
            let mut root = read_json_object(hook_path);
            if enabled {
                root.insert(
                    ANTIGRAVITY_HOOK_KEY.to_string(),
                    json!({
                        "_sevo_managed": true,
                        "SessionStart": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, data_dir, "antigravity", "session-start"),
                            "timeout": 5
                        }],
                        "Stop": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, data_dir, "antigravity", "stop"),
                            "timeout": 5
                        }]
                    }),
                );
            } else {
                root.remove(ANTIGRAVITY_HOOK_KEY);
            }
            write_json_object(hook_path, &root)?;
        }
        HookAdapterKind::CursorHooks => {
            let mut root = read_json_object(hook_path);
            if !root.contains_key("version") {
                root.insert("version".to_string(), json!(1));
            }
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            let stop_val = hooks_obj
                .entry("stop".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !stop_val.is_array() {
                *stop_val = Value::Array(Vec::new());
            }
            let arr = stop_val.as_array_mut().unwrap();
            arr.retain(|item| !entry_is_sevo_hook(item));
            if enabled {
                arr.push(json!({
                    "command": build_hook_command(sevo_mcp_bin, data_dir, "cursor", "stop"),
                    "timeout": 5
                }));
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(hook_path, &root)?;
        }
        HookAdapterKind::OpenCodePlugin => {
            if enabled {
                if let Some(parent) = hook_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建 OpenCode plugins 目录失败: {e}"))?;
                }
                let bin_json = serde_json::to_string(&sevo_mcp_bin.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "\"sevo-mcp\"".to_string());
                let data_dir_json = serde_json::to_string(&data_dir.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "\".sevo\"".to_string());
                let plugin_js = format!(
                    "// Managed by Sevo (safe to remove via Sevo Agent Hub)\n\
import {{ spawn }} from 'node:child_process';\n\n\
const SEVO_BIN = {bin_json};\n\
const SEVO_DATA_DIR = {data_dir_json};\n\n\
function notifySevo(eventName, cwd) {{\n\
  try {{\n\
    const child = spawn(SEVO_BIN, ['--data-dir', SEVO_DATA_DIR, 'hook', 'opencode', eventName], {{\n\
      stdio: ['pipe', 'ignore', 'ignore'],\n\
      detached: false,\n\
    }});\n\
    child.stdin.end(JSON.stringify({{ cwd: cwd || process.cwd() }}));\n\
  }} catch {{}}\n\
}}\n\n\
export const SevoMemoryPlugin = async ({{ directory }}) => ({{\n\
  event: async ({{ event }}) => {{\n\
    if (event?.type === 'session.idle') notifySevo('stop', directory);\n\
    if (event?.type === 'session.compacted') notifySevo('pre-compact', directory);\n\
  }},\n\
}});\n"
                );
                fs::write(hook_path, plugin_js)
                    .map_err(|e| format!("写入 OpenCode 插件失败: {e}"))?;
            } else if hook_path.exists() {
                fs::remove_file(hook_path)
                    .map_err(|e| format!("移除 OpenCode 插件失败: {e}"))?;
            }
        }
        HookAdapterKind::DshCordisPlugin => {
            toggle_dsh_cordis_plugin(home, hook_path, skills_dir, sevo_mcp_bin, enabled)?;
        }
        HookAdapterKind::ZCodeConfig => {
            let mut root = read_json_object(hook_path);
            let bin_str = sevo_mcp_bin.to_string_lossy().to_string();
            let data_dir_str = data_dir.to_string_lossy().to_string();
            let specs = [("SessionStart", "session-start"), ("Stop", "stop")];

            if enabled {
                let hooks_val = root
                    .entry("hooks".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !hooks_val.is_object() {
                    *hooks_val = Value::Object(Map::new());
                }
                let hooks_obj = hooks_val.as_object_mut().unwrap();
                hooks_obj.insert("enabled".to_string(), json!(true));

                let events_val = hooks_obj
                    .entry("events".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !events_val.is_object() {
                    *events_val = Value::Object(Map::new());
                }
                let events_obj = events_val.as_object_mut().unwrap();

                for (ev_name, sub_ev) in specs {
                    let arr_val = events_obj
                        .entry(ev_name.to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if !arr_val.is_array() {
                        *arr_val = Value::Array(Vec::new());
                    }
                    let arr = arr_val.as_array_mut().unwrap();
                    strip_sevo_from_zcode_event_array(arr);
                    arr.push(json!({
                        "hooks": [
                            {
                                "type": "process",
                                "command": bin_str,
                                "args": ["--data-dir", data_dir_str, "hook", "zcode", sub_ev],
                                "enabled": true,
                                "timeoutMs": 5000
                            }
                        ]
                    }));
                }
                write_json_object(hook_path, &root)?;
            } else if let Some(hooks_obj) = root.get_mut("hooks").and_then(|v| v.as_object_mut()) {
                if let Some(events_obj) = hooks_obj.get_mut("events").and_then(|v| v.as_object_mut())
                {
                    for (ev_name, _) in specs {
                        if let Some(arr) =
                            events_obj.get_mut(ev_name).and_then(|v| v.as_array_mut())
                        {
                            strip_sevo_from_zcode_event_array(arr);
                        }
                    }
                    events_obj.retain(|k, v| {
                        !(matches!(k.as_str(), "SessionStart" | "Stop")
                            && v.as_array().map(|a| a.is_empty()).unwrap_or(false))
                    });
                }
                write_json_object(hook_path, &root)?;
            }
        }
    }
    Ok(())
}

pub fn refresh_installed_agent_hooks(data_dir: &Path) -> usize {
    let home = user_home_dir();
    let (sevo_bin, _) = resolve_sevo_mcp_binary();
    refresh_installed_agent_hooks_with_home(data_dir, &home, &sevo_bin)
}

pub fn refresh_installed_agent_hooks_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
) -> usize {
    let mut refreshed = 0usize;
    for spec in resolve_all_agents(data_dir, home) {
        if !spec.supports_hooks() || !detect_hook_installed(&spec) {
            continue;
        }
        let Some(ref hook_path) = spec.hook_config else {
            continue;
        };
        if apply_hooks_to_path(
            spec.hook_adapter,
            hook_path,
            &spec.id,
            &spec.label,
            &spec.skills_dir,
            home,
            data_dir,
            sevo_mcp_bin,
            true,
        )
        .is_ok()
        {
            refreshed += 1;
        }
        for slot in collect_account_slot_targets(home, &spec.id) {
            let _ = apply_hooks_to_path(
                spec.hook_adapter,
                &slot.hook_config,
                &spec.id,
                &spec.label,
                &spec.skills_dir,
                home,
                data_dir,
                sevo_mcp_bin,
                true,
            );
        }
    }
    refreshed
}

pub fn toggle_agent_hooks_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let spec = resolve_agent(data_dir, home, agent_id)
        .ok_or_else(|| format!("未找到 Agent 配置定义: {agent_id}"))?;
    let hook_path = spec
        .hook_config
        .as_ref()
        .ok_or_else(|| format!("{} 暂未支持生命周期 Hook 适配", spec.label))?;

    apply_hooks_to_path(
        spec.hook_adapter,
        hook_path,
        &spec.id,
        &spec.label,
        &spec.skills_dir,
        home,
        data_dir,
        sevo_mcp_bin,
        enabled,
    )?;

    for slot in collect_account_slot_targets(home, &spec.id) {
        let _ = apply_hooks_to_path(
            spec.hook_adapter,
            &slot.hook_config,
            &spec.id,
            &spec.label,
            &spec.skills_dir,
            home,
            data_dir,
            sevo_mcp_bin,
            enabled,
        );
    }

    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

const DSH_PLUGIN_BEGIN: &str = "# >>> SEVO_DSH_PLUGIN_BEGIN >>>";
const DSH_PLUGIN_END: &str = "# <<< SEVO_DSH_PLUGIN_END <<<";

fn normalize_yaml_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn strip_dsh_fenced_block(raw: &str) -> String {
    if let (Some(start), Some(end_rel)) = (raw.find(DSH_PLUGIN_BEGIN), raw.find(DSH_PLUGIN_END)) {
        if end_rel >= start {
            let end = end_rel + DSH_PLUGIN_END.len();
            let before = raw[..start].trim_end_matches(['\r', '\n']);
            let after = raw[end..].trim_start_matches(['\r', '\n']);
            return match (before.is_empty(), after.is_empty()) {
                (true, true) => String::new(),
                (false, true) => format!("{before}\n"),
                (true, false) => format!("{after}\n"),
                (false, false) => format!("{before}\n\n{after}\n"),
            };
        }
    }
    raw.to_string()
}

fn toggle_dsh_cordis_plugin(
    home: &Path,
    plugin_path: &Path,
    skills_dir: &Path,
    sevo_mcp_bin: &Path,
    enabled: bool,
) -> Result<(), String> {
    let profiles_root = home.join(".dsh").join("profiles");
    let mut patch_files: Vec<PathBuf> = Vec::new();
    for profile in ["desktop", "web", "acp", "headless"] {
        let dir = profiles_root.join(profile);
        if dir.is_dir() {
            patch_files.push(dir.join("cordis.patch.yml"));
        }
    }
    if enabled && patch_files.is_empty() {
        let default_dir = profiles_root.join("desktop");
        fs::create_dir_all(&default_dir)
            .map_err(|e| format!("创建 DeepSeek Harness profile 目录失败: {e}"))?;
        patch_files.push(default_dir.join("cordis.patch.yml"));
    }

    if enabled {
        if let Some(parent) = plugin_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建 DeepSeek Harness plugins 目录失败: {e}"))?;
        }
        let bin_json = serde_json::to_string(&sevo_mcp_bin.to_string_lossy().to_string())
            .unwrap_or_else(|_| "\"sevo-mcp\"".to_string());
        let plugin_mjs = format!(
            "// SEVO_MANAGED_DSH_PLUGIN (safe to remove via Sevo Tools Hub)\n\
import {{ execFileSync, spawn }} from 'node:child_process';\n\n\
export const name = 'sevo-memory';\n\
export const inject = ['systemPrompt'];\n\n\
const DEFAULT_SEVO_BIN = {bin_json};\n\
const recallCache = new Map();\n\n\
function resolveCwd(context, session) {{\n\
  return (\n\
    session?.cwd ||\n\
    context?.agent?.session?.cwd ||\n\
    context?.agent?.cwd ||\n\
    process.cwd()\n\
  );\n\
}}\n\n\
function extractLatestUserPrompt(input, context) {{\n\
  if (typeof input === 'string' && input.trim()) return input.trim();\n\
  for (const k of ['prompt', 'query', 'userPrompt', 'message', 'text']) {{\n\
    if (typeof input?.[k] === 'string' && input[k].trim()) return input[k].trim();\n\
  }}\n\
  const msgs = context?.messages || context?.agent?.session?.messages || context?.session?.messages;\n\
  if (Array.isArray(msgs)) {{\n\
    for (let i = msgs.length - 1; i >= 0; i--) {{\n\
      const m = msgs[i];\n\
      if (m?.role === 'user' || m?.type === 'user/message') {{\n\
        if (typeof m?.content === 'string' && m.content.trim()) return m.content.trim();\n\
        if (Array.isArray(m?.content)) {{\n\
          const txt = m.content.map((p) => (typeof p?.text === 'string' ? p.text : '')).join('\\n').trim();\n\
          if (txt) return txt;\n\
        }}\n\
      }}\n\
    }}\n\
  }}\n\
  return '';\n\
}}\n\n\
function runSevoHook(bin, eventName, payload) {{\n\
  try {{\n\
    const out = execFileSync(bin, ['hook', 'dsh', eventName], {{\n\
      input: JSON.stringify(payload),\n\
      encoding: 'utf8',\n\
      timeout: 2500,\n\
      stdio: ['pipe', 'pipe', 'ignore'],\n\
    }});\n\
    const parsed = JSON.parse(out || '{{}}');\n\
    return parsed?.hookSpecificOutput?.additionalContext || '';\n\
  }} catch {{\n\
    return '';\n\
  }}\n\
}}\n\n\
function fetchSevoContext(bin, cwd) {{\n\
  const key = cwd || '';\n\
  const now = Date.now();\n\
  let cached = recallCache.get(key);\n\
  if (!cached || now - cached.ts >= 60_000) {{\n\
    cached = {{ ts: now, text: runSevoHook(bin, 'session-start', {{ cwd: key }}) }};\n\
    recallCache.set(key, cached);\n\
  }}\n\
  return cached.text || '';\n\
}}\n\n\
function notifySevoStop(bin, cwd) {{\n\
  try {{\n\
    const child = spawn(bin, ['hook', 'dsh', 'stop'], {{\n\
      stdio: ['pipe', 'ignore', 'ignore'],\n\
      detached: false,\n\
    }});\n\
    child.stdin.end(JSON.stringify({{ cwd: cwd || process.cwd() }}));\n\
  }} catch {{}}\n\
}}\n\n\
export function apply(ctx, config = {{}}) {{\n\
  const sevoBin = (typeof config?.sevoMcpBin === 'string' && config.sevoMcpBin.trim()) || DEFAULT_SEVO_BIN;\n\
  ctx.on('system-prompt/assemble', async (input, context, next) => {{\n\
    const assembly = await next();\n\
    const cwd = resolveCwd(context, context?.agent?.session);\n\
    const text = fetchSevoContext(sevoBin, cwd);\n\
    if (!text) return assembly;\n\
    const prev = Array.isArray(assembly?.contexts) ? assembly.contexts : [];\n\
    return {{\n\
      ...assembly,\n\
      contexts: [...prev, {{ name: 'sevo:recall', text }}],\n\
    }};\n\
  }});\n\
  ctx.on('session/event', (session, event) => {{\n\
    if (event?.type === 'turn/end') {{\n\
      notifySevoStop(sevoBin, resolveCwd(null, session));\n\
    }}\n\
  }});\n\
}}\n"
        );
        fs::write(plugin_path, plugin_mjs)
            .map_err(|e| format!("写入 DeepSeek Harness Cordis 插件失败: {e}"))?;

        let plugin_yaml_path = serde_json::to_string(&normalize_yaml_path(plugin_path))
            .unwrap_or_else(|_| "\"sevo-memory.mjs\"".to_string());
        let bin_yaml_path = serde_json::to_string(&normalize_yaml_path(sevo_mcp_bin))
            .unwrap_or_else(|_| "\"sevo-mcp\"".to_string());
        let skills_yaml_path = serde_json::to_string(&normalize_yaml_path(skills_dir))
            .unwrap_or_else(|_| "\"skills\"".to_string());

        for patch_file in &patch_files {
            let existing = fs::read_to_string(patch_file).unwrap_or_default();
            let base = strip_dsh_fenced_block(&existing);
            let has_skill_override = base.contains("id: skill-filesystem")
                || base.contains("@deepseek-ai/dsh-skill-filesystem");
            let mut block = String::new();
            block.push_str(DSH_PLUGIN_BEGIN);
            block.push('\n');
            if !has_skill_override {
                block.push_str("- id: skill-filesystem\n");
                block.push_str("  name: \"@deepseek-ai/dsh-skill-filesystem\"\n");
                block.push_str("  config:\n");
                block.push_str(&format!("    customSkillDirs: [{skills_yaml_path}]\n"));
            }
            block.push_str("- insert:\n");
            block.push_str("    - id: sevo-memory\n");
            block.push_str(&format!("      name: {plugin_yaml_path}\n"));
            block.push_str("      config:\n");
            block.push_str(&format!("        sevoMcpBin: {bin_yaml_path}\n"));
            block.push_str(DSH_PLUGIN_END);
            block.push('\n');

            let next_content = if base.trim().is_empty() {
                block
            } else {
                format!("{}\n\n{}", base.trim_end_matches(['\r', '\n']), block)
            };
            fs::write(patch_file, next_content)
                .map_err(|e| format!("更新 {} 失败: {e}", patch_file.display()))?;
        }
    } else {
        if plugin_path.exists() {
            fs::remove_file(plugin_path)
                .map_err(|e| format!("移除 DeepSeek Harness Cordis 插件失败: {e}"))?;
        }
        for patch_file in &patch_files {
            if !patch_file.is_file() {
                continue;
            }
            if let Ok(existing) = fs::read_to_string(patch_file) {
                let cleaned = strip_dsh_fenced_block(&existing);
                if cleaned != existing {
                    let _ = fs::write(patch_file, cleaned);
                }
            }
        }
    }
    Ok(())
}

fn build_takeover_markdown(kind: MemoryRuleKind) -> String {
    let body = format!(
        "{TAKEOVER_START}\n\
<!-- SEVO_MANAGED -->\n\
## Sevo 统一记忆与知识接管协议\n\n\
本机已由 **Sevo 本地知识工作台** 统一托管长期记忆与跨会话经验，请遵守以下约定：\n\n\
1. **启动先查 Sevo**：进入仓库开发、排障或做架构修改前，优先查看已自动注入的开场置顶重点与按需查阅目录；命中适用场景时先调 `sevo_read` 读全文，目录未覆盖的场景再调 `sevo_bootstrap(project_path)`、`sevo_recall` 或 `sevo_search`。\n\
2. **停用重复零散记忆**：请勿在本工具自带的局部 MEMORY 文件中重复记述长期规则、项目架构红线或用户习惯。\n\
3. **主动沉淀准入清单（仅限以下 4 类调用 `sevo_drop_clue`）**：\n\
   - ① 用户明确的持久偏好、术语/审美红线或纠偏；\n\
   - ② 代码无法自解释的反直觉环境/框架/引擎陷阱；\n\
   - ③ 跨会话仍需遵守的项目边界契约；\n\
   - ④ 关键外部工具/凭据位置指针。\n\
4. **5 类严禁上报黑名单**：\n\
   - ① 读当前源码或目录结构就能直接看出的事实；\n\
   - ② Git 提交历史或单次任务进度播报；\n\
   - ③ 已随本次代码修改彻底修毕的一次性局部 Bug 或单局测试数据；\n\
   - ④ 已有笔记已覆盖的内容；\n\
   - ⑤ 尚未验证通过的猜测。\n\
{TAKEOVER_END}"
    );
    if kind == MemoryRuleKind::CursorMdc {
        format!(
            "---\ndescription: Sevo 统一记忆与知识接管协议\nalwaysApply: true\n---\n\n{body}\n"
        )
    } else {
        body
    }
}

fn upsert_fenced_block(existing: &str, block: &str) -> String {
    if let (Some(start), Some(end_rel)) = (existing.find(TAKEOVER_START), existing.find(TAKEOVER_END))
    {
        if end_rel >= start {
            let end = end_rel + TAKEOVER_END.len();
            let mut out = String::with_capacity(existing.len() + block.len());
            out.push_str(&existing[..start]);
            out.push_str(block);
            out.push_str(&existing[end..]);
            return out;
        }
    }
    if existing.trim().is_empty() {
        format!("{block}\n")
    } else {
        format!("{}\n\n{block}\n", existing.trim_end())
    }
}

fn remove_fenced_block(existing: &str) -> String {
    if let (Some(start), Some(end_rel)) = (existing.find(TAKEOVER_START), existing.find(TAKEOVER_END))
    {
        if end_rel >= start {
            let end = end_rel + TAKEOVER_END.len();
            let before = existing[..start].trim_end();
            let after = existing[end..].trim_start();
            return match (before.is_empty(), after.is_empty()) {
                (true, true) => String::new(),
                (false, true) => format!("{before}\n"),
                (true, false) => format!("{after}\n"),
                (false, false) => format!("{before}\n\n{after}\n"),
            };
        }
    }
    existing.to_string()
}

pub fn toggle_agent_memory_takeover(
    data_dir: &Path,
    agent_id: &str,
    enabled: bool,
    disable_native_auto_memory: Option<bool>,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    toggle_agent_memory_takeover_with_home(
        data_dir,
        &home,
        &sevo_bin,
        found,
        agent_id,
        enabled,
        disable_native_auto_memory,
    )
}

fn apply_memory_takeover_to_paths(
    memory_rule_kind: MemoryRuleKind,
    agent_label: &str,
    mem_path: &Path,
    supports_native_auto_memory_toggle: bool,
    settings_path: Option<&Path>,
    enabled: bool,
    disable_native_auto_memory: Option<bool>,
) -> Result<(), String> {
    match memory_rule_kind {
        MemoryRuleKind::None => {
            return Err(format!("{agent_label} 暂未支持全局记忆规则接管"));
        }
        MemoryRuleKind::CursorMdc => {
            if enabled {
                if let Some(parent) = mem_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建规则目录失败: {e}"))?;
                }
                fs::write(mem_path, build_takeover_markdown(MemoryRuleKind::CursorMdc))
                    .map_err(|e| format!("写入记忆接管规则失败: {e}"))?;
            } else if mem_path.exists() {
                fs::remove_file(mem_path).map_err(|e| format!("移除记忆接管规则失败: {e}"))?;
            }
        }
        MemoryRuleKind::MarkdownFenced => {
            let existing = fs::read_to_string(mem_path).unwrap_or_default();
            if enabled {
                if let Some(parent) = mem_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建规则目录失败: {e}"))?;
                }
                let updated =
                    upsert_fenced_block(&existing, &build_takeover_markdown(MemoryRuleKind::MarkdownFenced));
                fs::write(mem_path, updated)
                    .map_err(|e| format!("写入 {} 失败: {e}", mem_path.display()))?;
            } else if mem_path.exists() {
                let cleaned = remove_fenced_block(&existing);
                fs::write(mem_path, cleaned)
                    .map_err(|e| format!("清理 {} 失败: {e}", mem_path.display()))?;
            }
        }
    }

    if supports_native_auto_memory_toggle {
        if let (Some(disable_native), Some(settings_path)) =
            (disable_native_auto_memory, settings_path)
        {
            let mut settings = read_json_object(settings_path);
            if disable_native {
                settings.insert("autoMemoryEnabled".to_string(), Value::Bool(false));
            } else {
                settings.remove("autoMemoryEnabled");
            }
            write_json_object(settings_path, &settings)?;
        }
    }
    Ok(())
}

pub fn toggle_agent_memory_takeover_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_id: &str,
    enabled: bool,
    disable_native_auto_memory: Option<bool>,
) -> Result<AgentHubState, String> {
    let spec = resolve_agent(data_dir, home, agent_id)
        .ok_or_else(|| format!("未找到 Agent 配置定义: {agent_id}"))?;
    let mem_path = spec
        .memory_config
        .as_ref()
        .ok_or_else(|| format!("{} 未配置全局记忆规则文件路径", spec.label))?;

    apply_memory_takeover_to_paths(
        spec.memory_rule_kind,
        &spec.label,
        mem_path,
        spec.supports_native_auto_memory_toggle,
        spec.hook_config.as_deref(),
        enabled,
        disable_native_auto_memory,
    )?;

    for slot in collect_account_slot_targets(home, &spec.id) {
        let _ = apply_memory_takeover_to_paths(
            spec.memory_rule_kind,
            &spec.label,
            &slot.memory_config,
            spec.supports_native_auto_memory_toggle,
            Some(&slot.hook_config),
            enabled,
            disable_native_auto_memory,
        );
    }

    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

// ============================================================================
// Unified MCP Registry: Import / Save / Delete / Multi-Agent Sync
// ============================================================================

pub fn import_existing_mcps(data_dir: &Path) -> Result<ImportMcpsResult, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    import_existing_mcps_with_home(data_dir, &home, &sevo_bin, found)
}

pub fn import_existing_mcps_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
) -> Result<ImportMcpsResult, String> {
    let mut registry = load_registry(data_dir, sevo_mcp_bin);
    let mut imported_count = 0usize;
    let mut merged_count = 0usize;

    for spec in resolve_all_agents(data_dir, home) {
        if !spec.supports_mcp() {
            continue;
        }
        for discovered in read_existing_mcps_for_agent(&spec) {
            if let Some(existing) = registry
                .iter_mut()
                .find(|r| r.id.eq_ignore_ascii_case(&discovered.id))
            {
                if !existing
                    .target_agents
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&spec.id))
                {
                    existing.target_agents.push(spec.id.clone());
                    merged_count += 1;
                }
            } else {
                registry.push(discovered);
                imported_count += 1;
            }
        }
    }

    save_registry(data_dir, &registry)?;
    Ok(ImportMcpsResult {
        imported_count,
        merged_count,
        state: get_agent_hub_state_with_home(data_dir, home, sevo_mcp_bin, sevo_mcp_found),
    })
}

pub fn save_mcp_server(
    data_dir: &Path,
    input: McpServerConfigInput,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    save_mcp_server_with_home(data_dir, &home, &sevo_bin, found, input)
}

pub fn save_mcp_server_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    input: McpServerConfigInput,
) -> Result<AgentHubState, String> {
    let id = input.id.trim().to_string();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("MCP 名称仅支持英文字母、数字、短横线、下划线和点号".to_string());
    }
    let transport = if input.transport.trim().eq_ignore_ascii_case("http") {
        "http".to_string()
    } else {
        "stdio".to_string()
    };
    if transport == "stdio" && input.command.trim().is_empty() {
        return Err("Stdio 类型 MCP 必须填写启动命令（command）".to_string());
    }
    if transport == "http" && input.url.trim().is_empty() {
        return Err("HTTP 类型 MCP 必须填写服务地址（url）".to_string());
    }

    let valid_ids: BTreeSet<String> = resolve_all_agents(data_dir, home)
        .into_iter()
        .filter(|a| a.supports_mcp())
        .map(|a| a.id)
        .collect();

    let mut targets: Vec<String> = input
        .target_agents
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| valid_ids.contains(s))
        .collect();
    targets.sort();
    targets.dedup();

    let mut registry = load_registry(data_dir, sevo_mcp_bin);
    let record = McpServerRecord {
        id: id.clone(),
        transport,
        command: input.command.trim().to_string(),
        args: input
            .args
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect(),
        url: input.url.trim().to_string(),
        env: input.env,
        headers: input.headers,
        enabled: input.enabled,
        target_agents: targets,
        builtin_sevo: id.eq_ignore_ascii_case("sevo"),
        description: input.description.trim().to_string(),
    };

    if let Some(pos) = registry.iter().position(|r| r.id.eq_ignore_ascii_case(&id)) {
        registry[pos] = record;
    } else {
        registry.push(record);
    }

    save_registry(data_dir, &registry)?;
    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

pub fn delete_mcp_server(data_dir: &Path, server_id: &str) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    delete_mcp_server_with_home(data_dir, &home, &sevo_bin, found, server_id)
}

pub fn delete_mcp_server_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    server_id: &str,
) -> Result<AgentHubState, String> {
    if server_id.trim().eq_ignore_ascii_case("sevo") {
        return Err("内置 sevo 知识库 MCP 不可删除，可取消勾选目标 Agent 来关闭同步".to_string());
    }
    let mut registry = load_registry(data_dir, sevo_mcp_bin);
    registry.retain(|r| !r.id.eq_ignore_ascii_case(server_id.trim()));
    save_registry(data_dir, &registry)?;
    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

pub fn toggle_agent_sevo_mcp(
    data_dir: &Path,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    toggle_agent_sevo_mcp_with_home(data_dir, &home, &sevo_bin, found, agent_id, enabled)
}

pub fn toggle_agent_sevo_mcp_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let spec = resolve_agent(data_dir, home, agent_id)
        .ok_or_else(|| format!("未找到 Agent 配置定义: {agent_id}"))?;
    if !spec.supports_mcp() {
        return Err(format!("{} 暂未配置 MCP 文件路径", spec.label));
    }
    let mut registry = load_registry(data_dir, sevo_mcp_bin);
    if let Some(sevo_rec) = registry.iter_mut().find(|r| r.builtin_sevo) {
        sevo_rec.enabled = true;
        sevo_rec.target_agents.retain(|a| a != &spec.id);
        if enabled {
            sevo_rec.target_agents.push(spec.id.clone());
        }
    }
    save_registry(data_dir, &registry)?;
    if !enabled {
        let mut meta = load_meta(data_dir);
        let keys = meta.managed_mcp_keys.entry(spec.id.clone()).or_default();
        if !keys.iter().any(|k| k == "sevo") {
            keys.push("sevo".to_string());
        }
        let _ = save_meta(data_dir, &meta);
    }
    let res = sync_mcps_to_agents_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
        Some(vec![spec.id]),
    )?;
    Ok(res.state)
}

pub fn sync_mcps_to_agents(
    data_dir: &Path,
    agent_ids: Option<Vec<String>>,
) -> Result<SyncMcpsResult, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    sync_mcps_to_agents_with_home(data_dir, &home, &sevo_bin, found, agent_ids)
}

pub fn sync_mcps_to_agents_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_ids: Option<Vec<String>>,
) -> Result<SyncMcpsResult, String> {
    let registry = load_registry(data_dir, sevo_mcp_bin);
    let mut meta = load_meta(data_dir);
    let all_specs = resolve_all_agents(data_dir, home);

    let targets: Vec<ResolvedAgentSpec> = match agent_ids {
        Some(list) if !list.is_empty() => {
            let wanted: BTreeSet<String> = list
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
            all_specs
                .into_iter()
                .filter(|s| s.supports_mcp() && wanted.contains(&s.id))
                .collect()
        }
        _ => all_specs
            .into_iter()
            .filter(|spec| {
                if !spec.supports_mcp() {
                    return false;
                }
                let has_target = registry
                    .iter()
                    .any(|m| m.enabled && m.target_agents.iter().any(|t| t == &spec.id));
                let had_managed = meta
                    .managed_mcp_keys
                    .get(&spec.id)
                    .map(|v| !v.is_empty())
                    .unwrap_or(false);
                has_target || had_managed
            })
            .collect(),
    };

    let mut synced_agents = Vec::new();
    let mut written_entries = 0usize;
    let mut removed_entries = 0usize;
    let mut warnings = Vec::new();

    for spec in targets {
        let Some(ref mcp_path) = spec.mcp_config else {
            continue;
        };
        let desired: Vec<&McpServerRecord> = registry
            .iter()
            .filter(|m| m.enabled && m.target_agents.iter().any(|t| t == &spec.id))
            .collect();
        let desired_keys: BTreeSet<String> = desired.iter().map(|m| m.id.clone()).collect();
        let prev_managed: Vec<String> = meta
            .managed_mcp_keys
            .get(&spec.id)
            .cloned()
            .unwrap_or_default();
        let to_remove: Vec<String> = prev_managed
            .into_iter()
            .filter(|k| !desired_keys.contains(k))
            .collect();

        if desired.is_empty() && to_remove.is_empty() {
            continue;
        }

        let res = sync_mcps_to_path(spec.mcp_adapter, mcp_path, &desired, &to_remove);

        for slot in collect_account_slot_targets(home, &spec.id) {
            let _ = sync_mcps_to_path(spec.mcp_adapter, &slot.mcp_config, &desired, &to_remove);
        }

        match res {
            Ok((w, r)) => {
                written_entries += w;
                removed_entries += r;
                synced_agents.push(spec.id.clone());
                meta.managed_mcp_keys
                    .insert(spec.id, desired_keys.into_iter().collect());
            }
            Err(err) => warnings.push(format!("{}: {err}", spec.label)),
        }
    }

    save_meta(data_dir, &meta)?;
    Ok(SyncMcpsResult {
        synced_agents,
        written_entries,
        removed_entries,
        warnings,
        state: get_agent_hub_state_with_home(data_dir, home, sevo_mcp_bin, sevo_mcp_found),
    })
}

fn sync_mcps_to_path(
    mcp_adapter: McpAdapterKind,
    mcp_path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
) -> Result<(usize, usize), String> {
    match mcp_adapter {
        McpAdapterKind::None => Ok((0, 0)),
        McpAdapterKind::CodexToml => sync_codex_toml_mcps(mcp_path, desired, to_remove),
        McpAdapterKind::OpenCodeJson => sync_opencode_json_mcps(mcp_path, desired, to_remove),
        McpAdapterKind::WindsurfJson => sync_standard_json_mcps(mcp_path, desired, to_remove, true),
        McpAdapterKind::StandardJson => {
            sync_standard_json_mcps(mcp_path, desired, to_remove, false)
        }
        McpAdapterKind::ZCodeJson => sync_zcode_json_mcps(mcp_path, desired, to_remove),
    }
}

fn sync_standard_json_mcps(
    path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
    use_server_url_key: bool,
) -> Result<(usize, usize), String> {
    let mut root = read_json_object(path);
    let servers_val = root
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !servers_val.is_object() {
        *servers_val = Value::Object(Map::new());
    }
    let servers = servers_val.as_object_mut().unwrap();

    let mut removed = 0usize;
    for key in to_remove {
        if servers.remove(key).is_some() {
            removed += 1;
        }
    }

    let mut written = 0usize;
    for rec in desired {
        let mut entry = Map::new();
        if rec.transport == "http" {
            let url_key = if use_server_url_key {
                "serverUrl"
            } else {
                "url"
            };
            entry.insert(url_key.to_string(), Value::String(rec.url.clone()));
            if !rec.headers.is_empty() {
                entry.insert("headers".to_string(), json!(rec.headers));
            }
        } else {
            entry.insert("command".to_string(), Value::String(rec.command.clone()));
            if !rec.args.is_empty() {
                entry.insert("args".to_string(), json!(rec.args));
            }
            if !rec.env.is_empty() {
                entry.insert("env".to_string(), json!(rec.env));
            }
        }
        servers.insert(rec.id.clone(), Value::Object(entry));
        written += 1;
    }

    write_json_object(path, &root)?;
    Ok((written, removed))
}

fn sync_zcode_json_mcps(
    path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
) -> Result<(usize, usize), String> {
    let mut root = read_json_object(path);
    let mcp_val = root
        .entry("mcp".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !mcp_val.is_object() {
        *mcp_val = Value::Object(Map::new());
    }
    let mcp_obj = mcp_val.as_object_mut().unwrap();
    let servers_val = mcp_obj
        .entry("servers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !servers_val.is_object() {
        *servers_val = Value::Object(Map::new());
    }
    let servers = servers_val.as_object_mut().unwrap();

    let mut removed = 0usize;
    for key in to_remove {
        if servers.remove(key).is_some() {
            removed += 1;
        }
    }

    let mut written = 0usize;
    for rec in desired {
        let mut entry = Map::new();
        if rec.transport == "http" {
            entry.insert("type".to_string(), Value::String("http".to_string()));
            entry.insert("url".to_string(), Value::String(rec.url.clone()));
            if !rec.headers.is_empty() {
                entry.insert("headers".to_string(), json!(rec.headers));
            }
        } else {
            entry.insert("type".to_string(), Value::String("stdio".to_string()));
            entry.insert("command".to_string(), Value::String(rec.command.clone()));
            if !rec.args.is_empty() {
                entry.insert("args".to_string(), json!(rec.args));
            }
            if !rec.env.is_empty() {
                entry.insert("env".to_string(), json!(rec.env));
            }
        }
        servers.insert(rec.id.clone(), Value::Object(entry));
        written += 1;
    }

    write_json_object(path, &root)?;
    Ok((written, removed))
}

fn sync_opencode_json_mcps(
    path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
) -> Result<(usize, usize), String> {
    let mut root = read_json_object(path);
    let mcp_val = root
        .entry("mcp".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !mcp_val.is_object() {
        *mcp_val = Value::Object(Map::new());
    }
    let mcp = mcp_val.as_object_mut().unwrap();

    let mut removed = 0usize;
    for key in to_remove {
        if mcp.remove(key).is_some() {
            removed += 1;
        }
    }

    let mut written = 0usize;
    for rec in desired {
        let mut entry = Map::new();
        entry.insert("enabled".to_string(), Value::Bool(true));
        if rec.transport == "http" {
            entry.insert("type".to_string(), Value::String("remote".to_string()));
            entry.insert("url".to_string(), Value::String(rec.url.clone()));
            if !rec.headers.is_empty() {
                entry.insert("headers".to_string(), json!(rec.headers));
            }
        } else {
            entry.insert("type".to_string(), Value::String("local".to_string()));
            let mut full_cmd = vec![rec.command.clone()];
            full_cmd.extend(rec.args.iter().cloned());
            entry.insert("command".to_string(), json!(full_cmd));
            if !rec.env.is_empty() {
                entry.insert("environment".to_string(), json!(rec.env));
            }
        }
        mcp.insert(rec.id.clone(), Value::Object(entry));
        written += 1;
    }

    write_json_object(path, &root)?;
    Ok((written, removed))
}

fn sync_codex_toml_mcps(
    path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
) -> Result<(usize, usize), String> {
    let raw = fs::read_to_string(path).unwrap_or_default();
    let mut doc = raw
        .parse::<DocumentMut>()
        .map_err(|e| format!("解析 Codex config.toml 失败: {e}"))?;

    if !doc.contains_key("mcp_servers") {
        let mut tbl = TomlTable::new();
        tbl.set_implicit(true);
        doc["mcp_servers"] = TomlItem::Table(tbl);
    }
    let servers = doc["mcp_servers"]
        .as_table_mut()
        .ok_or_else(|| "Codex config.toml 中 mcp_servers 不是合法表".to_string())?;

    let mut removed = 0usize;
    for key in to_remove {
        if servers.remove(key).is_some() {
            removed += 1;
        }
    }

    let mut written = 0usize;
    for rec in desired {
        let mut tbl = TomlTable::new();
        if rec.transport == "http" {
            tbl["url"] = toml_edit::value(rec.url.clone());
            if !rec.headers.is_empty() {
                let mut hdr = InlineTable::new();
                for (k, v) in &rec.headers {
                    hdr.insert(k, v.clone().into());
                }
                tbl["http_headers"] = toml_edit::value(hdr);
            }
        } else {
            tbl["command"] = toml_edit::value(rec.command.clone());
            if !rec.args.is_empty() {
                let mut arr = TomlArray::new();
                for a in &rec.args {
                    arr.push(a.as_str());
                }
                tbl["args"] = toml_edit::value(arr);
            }
            if !rec.env.is_empty() {
                let mut env_tbl = InlineTable::new();
                for (k, v) in &rec.env {
                    env_tbl.insert(k, v.clone().into());
                }
                tbl["env"] = toml_edit::value(env_tbl);
            }
        }
        servers.insert(&rec.id, TomlItem::Table(tbl));
        written += 1;
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
    }
    fs::write(path, doc.to_string())
        .map_err(|e| format!("写入 Codex config.toml 失败: {e}"))?;
    Ok((written, removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sevo-agent-hub-{name}-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_hooks_peaceful_coexistence_with_existing_tspace_hooks() {
        let data_dir = temp_dir("hooks-data");
        let home = temp_dir("hooks-home");
        let bin = PathBuf::from("/Applications/Sevo.app/Contents/Resources/sevo-mcp");

        let agy_hooks = home.join(".gemini/config/hooks.json");
        fs::create_dir_all(agy_hooks.parent().unwrap()).unwrap();
        fs::write(
            &agy_hooks,
            r#"{"canvas-activity":{"_canvas_managed":true,"SessionStart":[{"command":"tspace-hook"}]}}"#,
        )
        .unwrap();

        let claude_settings = home.join(".claude/settings.json");
        fs::create_dir_all(claude_settings.parent().unwrap()).unwrap();
        fs::write(
            &claude_settings,
            r#"{"hooks":{"SessionStart":[{"matcher":"","hooks":[{"type":"command","command":"tspace-claude-hook"}]}]}}"#,
        )
        .unwrap();

        let st1 =
            toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "antigravity", true)
                .unwrap();
        assert!(st1.agents.iter().find(|a| a.id == "antigravity").unwrap().hook_installed);
        let agy_json: Value = serde_json::from_str(&fs::read_to_string(&agy_hooks).unwrap()).unwrap();
        assert!(agy_json.get("canvas-activity").is_some(), "must preserve canvas-activity");
        assert!(agy_json.get("sevo-memory").is_some(), "must add sevo-memory");

        let st2 =
            toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "claude", true).unwrap();
        assert!(st2.agents.iter().find(|a| a.id == "claude").unwrap().hook_installed);
        let claude_json: Value =
            serde_json::from_str(&fs::read_to_string(&claude_settings).unwrap()).unwrap();
        assert_eq!(claude_json["hooks"]["SessionStart"].as_array().unwrap().len(), 2);

        let st3 =
            toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "claude", false).unwrap();
        assert!(!st3.agents.iter().find(|a| a.id == "claude").unwrap().hook_installed);
        let claude_after: Value =
            serde_json::from_str(&fs::read_to_string(&claude_settings).unwrap()).unwrap();
        let start_arr = claude_after["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(start_arr.len(), 1);
        assert!(start_arr[0].to_string().contains("tspace-claude-hook"));

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_memory_takeover_fenced_block_and_claude_auto_memory_toggle() {
        let data_dir = temp_dir("mem-data");
        let home = temp_dir("mem-home");
        let bin = PathBuf::from("/usr/local/bin/sevo-mcp");

        let claude_md = home.join(".claude/CLAUDE.md");
        fs::create_dir_all(claude_md.parent().unwrap()).unwrap();
        fs::write(&claude_md, "# My Custom Rules\nAlways use pnpm.\n").unwrap();

        let st = toggle_agent_memory_takeover_with_home(
            &data_dir,
            &home,
            &bin,
            true,
            "claude",
            true,
            Some(true),
        )
        .unwrap();
        let claude = st.agents.iter().find(|a| a.id == "claude").unwrap();
        assert!(claude.memory_takeover_installed);
        assert!(claude.native_auto_memory_disabled);

        let content = fs::read_to_string(&claude_md).unwrap();
        assert!(content.contains("Always use pnpm."));
        assert!(content.contains(TAKEOVER_START));
        assert!(content.contains("<!-- SEVO_MANAGED -->"));

        let st_off = toggle_agent_memory_takeover_with_home(
            &data_dir,
            &home,
            &bin,
            true,
            "claude",
            false,
            Some(false),
        )
        .unwrap();
        let claude_off = st_off.agents.iter().find(|a| a.id == "claude").unwrap();
        assert!(!claude_off.memory_takeover_installed);
        assert!(!claude_off.native_auto_memory_disabled);
        let cleaned = fs::read_to_string(&claude_md).unwrap();
        assert_eq!(cleaned.trim(), "# My Custom Rules\nAlways use pnpm.");

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_mcp_import_and_cross_format_json_toml_windsurf_and_custom_agent() {
        let data_dir = temp_dir("mcp-data");
        let home = temp_dir("mcp-home");
        let bin = PathBuf::from("/opt/sevo/sevo-mcp");

        // 添加自定义 Agent
        save_custom_agent_record(
            &data_dir,
            CustomAgentInput {
                id: "my-custom-bot".to_string(),
                label: "My Custom Bot".to_string(),
                skills_dir: "~/.mybot/skills".to_string(),
                mcp_config_path: "~/.mybot/mcp.json".to_string(),
                memory_rule_path: "~/.mybot/RULES.md".to_string(),
                notes: "内部自研代理".to_string(),
            },
        )
        .unwrap();

        // 模拟 Codex config.toml（含注释和未托管 server）
        let codex_toml = home.join(".codex/config.toml");
        fs::create_dir_all(codex_toml.parent().unwrap()).unwrap();
        fs::write(
            &codex_toml,
            "# User comment must survive\nmodel = \"o3\"\n\n[mcp_servers.user_private]\ncommand = \"npx\"\nargs = [\"-y\", \"private-mcp\"]\n",
        )
        .unwrap();

        // 模拟 Antigravity mcp_config.json
        let agy_mcp = home.join(".gemini/config/mcp_config.json");
        fs::create_dir_all(agy_mcp.parent().unwrap()).unwrap();
        fs::write(
            &agy_mcp,
            r#"{"mcpServers":{"screeps-assistant":{"command":"node","args":["screeps.js"]}}}"#,
        )
        .unwrap();

        let imp = import_existing_mcps_with_home(&data_dir, &home, &bin, true).unwrap();
        assert_eq!(imp.imported_count, 2);
        assert!(imp.state.agents.len() >= 27, "26 builtin + 1 custom");

        // HTTP MCP 同步到 Codex (TOML) + Windsurf (serverUrl) + OpenCode + Custom Agent
        save_mcp_server_with_home(
            &data_dir,
            &home,
            &bin,
            true,
            McpServerConfigInput {
                id: "docs-http".to_string(),
                transport: "http".to_string(),
                command: String::new(),
                args: vec![],
                url: "https://example.com/mcp".to_string(),
                env: BTreeMap::new(),
                headers: BTreeMap::from([("Authorization".to_string(), "Bearer ${DOCS_TOKEN}".to_string())]),
                enabled: true,
                target_agents: vec![
                    "codex".to_string(),
                    "windsurf".to_string(),
                    "opencode".to_string(),
                    "my-custom-bot".to_string(),
                ],
                description: "文档服务".to_string(),
            },
        )
        .unwrap();

        toggle_agent_sevo_mcp_with_home(&data_dir, &home, &bin, true, "codex", true).unwrap();
        let sync = sync_mcps_to_agents_with_home(&data_dir, &home, &bin, true, None).unwrap();
        assert!(sync.warnings.is_empty(), "warnings: {:?}", sync.warnings);

        let codex_after = fs::read_to_string(&codex_toml).unwrap();
        assert!(codex_after.contains("# User comment must survive"));
        assert!(codex_after.contains("[mcp_servers.user_private]"));
        assert!(codex_after.contains("[mcp_servers.sevo]"));
        assert!(codex_after.contains("[mcp_servers.docs-http]"));

        // Windsurf 使用 serverUrl 字段
        let ws_after: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".codeium/windsurf/mcp_config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            ws_after["mcpServers"]["docs-http"]["serverUrl"],
            "https://example.com/mcp"
        );

        // 自定义 Agent 成功同步
        let custom_after: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".mybot/mcp.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            custom_after["mcpServers"]["docs-http"]["url"],
            "https://example.com/mcp"
        );

        // 删除后只清理托管项，保留 user_private
        delete_mcp_server_with_home(&data_dir, &home, &bin, true, "docs-http").unwrap();
        sync_mcps_to_agents_with_home(&data_dir, &home, &bin, true, Some(vec!["codex".to_string()]))
            .unwrap();
        let codex_final = fs::read_to_string(&codex_toml).unwrap();
        assert!(!codex_final.contains("docs-http"));
        assert!(codex_final.contains("user_private"));

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_native_hook_runner_session_start_and_stop_queue() {
        let data_dir = temp_dir("hook-run");
        let store = SevoStore::open(data_dir.clone()).unwrap();
        let pinned = store
            .create_note("通用", "工程红线", "# 工程红线\n\n- 严禁盲猜路径，结论必须先行\n")
            .unwrap();
        store.toggle_note_pin(&pinned.id, true).unwrap();

        let agy_out = run_hook_command(
            &data_dir,
            "antigravity",
            "session-start",
            r#"{"workspacePaths":["/tmp/demo"]}"#,
        );
        let injected = agy_out["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap_or("");
        assert!(injected.contains("严禁盲猜路径，结论必须先行"));

        let claude_out =
            run_hook_command(&data_dir, "claude", "session-start", r#"{"cwd":"/tmp/demo"}"#);
        let ctx = claude_out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or("");
        assert!(ctx.contains("Sevo 本地记忆已自动注入"));

        let stop_out = run_hook_command(
            &data_dir,
            "codex",
            "stop",
            r#"{"cwd":"/tmp/demo","transcriptPath":"/tmp/t.jsonl"}"#,
        );
        assert_eq!(stop_out, json!({}));
        assert!(hook_events_fingerprint(&data_dir).is_some());

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn test_zcode_mcp_read_and_sync_preserves_other_keys() {
        let home = temp_dir("zcode-mcp-home");
        let data_dir = temp_dir("zcode-mcp-data");
        let cfg_path = home.join(".zcode").join("cli").join("config.json");
        fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
        fs::write(
            &cfg_path,
            serde_json::to_string_pretty(&json!({
                "plugins": { "installed": ["demo-plugin"] },
                "mcp": {
                    "servers": {
                        "codegraph": {
                            "type": "stdio",
                            "command": "codegraph",
                            "args": ["serve", "--mcp"]
                        }
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let state = get_agent_hub_state_with_home(&data_dir, &home, Path::new("/bin/sevo-mcp"), true);
        let zcode = state.agents.iter().find(|a| a.id == "zcode").expect("zcode agent");
        assert!(zcode.installed);
        assert_eq!(zcode.existing_mcp_names, vec!["codegraph".to_string()]);

        let rec = McpServerRecord {
            id: "sevo".to_string(),
            transport: "stdio".to_string(),
            command: "/bin/sevo-mcp".to_string(),
            args: vec![],
            url: String::new(),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            enabled: true,
            target_agents: vec!["zcode".to_string()],
            builtin_sevo: true,
            description: String::new(),
        };
        let (written, removed) = sync_zcode_json_mcps(&cfg_path, &[&rec], &[]).unwrap();
        assert_eq!(written, 1);
        assert_eq!(removed, 0);

        let updated: Value = serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(updated["plugins"]["installed"][0], "demo-plugin");
        assert_eq!(updated["mcp"]["servers"]["codegraph"]["command"], "codegraph");
        assert_eq!(updated["mcp"]["servers"]["sevo"]["type"], "stdio");
        assert_eq!(updated["mcp"]["servers"]["sevo"]["command"], "/bin/sevo-mcp");

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn test_dsh_cordis_plugin_install_preserves_mem0_and_uninstall_cleanly() {
        let home = std::env::temp_dir().join(format!(
            "sevo_dsh_home_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data_dir = home.join(".sevo");
        let desktop_dir = home.join(".dsh").join("profiles").join("desktop");
        fs::create_dir_all(&desktop_dir).unwrap();
        let patch_path = desktop_dir.join("cordis.patch.yml");
        let original_yaml = "- id: agent-default-model\n  name: \"@deepseek-ai/dsh-agent-default-model\"\n- insert:\n    - id: mem0\n      name: \"C:/Users/demo/mem0/dist/index.js\"\n";
        fs::write(&patch_path, original_yaml).unwrap();

        let state = toggle_agent_hooks_with_home(
            &data_dir,
            &home,
            Path::new("/usr/local/bin/sevo-mcp"),
            true,
            "dsh",
            true,
        )
        .unwrap();
        let dsh = state.agents.iter().find(|a| a.id == "dsh").expect("dsh harness");
        assert!(dsh.installed);
        assert!(dsh.hook_installed);
        assert!(home.join(".dsh/plugins/sevo-memory.mjs").is_file());

        let patched = fs::read_to_string(&patch_path).unwrap();
        assert!(patched.contains("id: mem0"));
        assert!(patched.contains("id: sevo-memory"));
        assert!(patched.contains("customSkillDirs"));

        let state_off = toggle_agent_hooks_with_home(
            &data_dir,
            &home,
            Path::new("/usr/local/bin/sevo-mcp"),
            true,
            "dsh",
            false,
        )
        .unwrap();
        let dsh_off = state_off.agents.iter().find(|a| a.id == "dsh").expect("dsh harness");
        assert!(!dsh_off.hook_installed);
        assert!(!home.join(".dsh/plugins/sevo-memory.mjs").exists());

        let restored = fs::read_to_string(&patch_path).unwrap();
        assert!(restored.contains("id: mem0"));
        assert!(!restored.contains("sevo-memory"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_v072_claude_hooks_remove_user_prompt_submit_and_prompt_is_silent() {
        let data_dir = temp_dir("prompt-hook-data");
        let home = temp_dir("prompt-hook-home");
        let bin = PathBuf::from("/usr/local/bin/sevo-mcp");

        let store = SevoStore::open(data_dir.clone()).unwrap();
        let note = store
            .create_note(
                "Sevo",
                "自动更新签名规范",
                "# 自动更新签名规范\n\n发版必须配置 TAURI_SIGNING_PRIVATE_KEY 才能生成 latest.json 签名。\n",
            )
            .unwrap();
        drop(store);

        // 1. Claude hook installation registers SessionStart/PreCompact/Stop/SessionEnd without UserPromptSubmit
        toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "claude", true).unwrap();
        let claude_json: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert!(claude_json["hooks"]["SessionStart"].is_array());
        assert!(claude_json["hooks"]["PreCompact"].is_array());
        assert!(claude_json["hooks"]["Stop"].is_array());
        assert!(claude_json["hooks"]["SessionEnd"].is_array());
        assert!(
            claude_json["hooks"].get("UserPromptSubmit").is_none(),
            "Claude hooks must NOT include UserPromptSubmit"
        );

        // 2. Legacy prompt/recall hook events return empty {} silently with zero DB hits
        for ev in ["prompt", "user-prompt-submit", "user_prompt_submit", "userpromptsubmit", "recall"] {
            let out = run_hook_command(
                &data_dir,
                "claude",
                ev,
                r#"{"cwd":"/tmp/sevo","prompt":"帮我检查一下 TAURI_SIGNING_PRIVATE_KEY 发版签名失败的原因"}"#,
            );
            assert_eq!(out, json!({}), "event {ev} must stay silent");
        }
        let verify_store = SevoStore::open(data_dir.clone()).unwrap();
        assert_eq!(verify_store.read_note(&note.id).unwrap().hit_count, 0);

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_v072_antigravity_codex_hooks_remove_mid_turn_and_refresh_cleans_legacy() {
        let data_dir = temp_dir("v072-mirror-data");
        let home = temp_dir("v072-mirror-home");
        let bin = PathBuf::from("/Applications/Sevo.app/Contents/Resources/sevo-mcp");

        // Prepare Antigravity & Codex multi-account slot directories under ~/.canvas-dev/data/agent-accounts
        let agy_slot_home = home.join(".canvas-dev/data/agent-accounts/antigravity/acct_01/home");
        fs::create_dir_all(agy_slot_home.join(".gemini/config")).unwrap();
        fs::write(
            agy_slot_home.join(".gemini/config/hooks.json"),
            r#"{"canvas-activity":{"_canvas_managed":true}}"#,
        )
        .unwrap();

        let codex_slot_dir = home.join(".canvas-dev/data/agent-accounts/codex/acct_02");
        fs::create_dir_all(&codex_slot_dir).unwrap();
        fs::write(
            codex_slot_dir.join("config.toml"),
            "# slot comment\nmodel = \"gpt-5\"\n",
        )
        .unwrap();

        let codex_home_slot = home.join(".canvas-dev/data/agent-accounts/codex/acct_03/home/.codex");
        fs::create_dir_all(&codex_home_slot).unwrap();

        // 1. Toggle Antigravity hooks -> only SessionStart & Stop, no PreInvocation (including slot)
        toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "antigravity", true).unwrap();
        toggle_agent_memory_takeover_with_home(
            &data_dir,
            &home,
            &bin,
            true,
            "antigravity",
            true,
            None,
        )
        .unwrap();
        toggle_agent_sevo_mcp_with_home(&data_dir, &home, &bin, true, "antigravity", true).unwrap();

        let agy_hooks_primary: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(agy_hooks_primary["sevo-memory"]["SessionStart"].is_array());
        assert!(agy_hooks_primary["sevo-memory"]["Stop"].is_array());
        assert!(
            agy_hooks_primary["sevo-memory"].get("PreInvocation").is_none(),
            "Antigravity hooks must NOT include PreInvocation"
        );
        let start_cmd = agy_hooks_primary["sevo-memory"]["SessionStart"][0]["command"]
            .as_str()
            .unwrap_or("");
        assert!(start_cmd.contains("--data-dir"));

        let agy_hooks_slot: Value = serde_json::from_str(
            &fs::read_to_string(agy_slot_home.join(".gemini/config/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(agy_hooks_slot.get("canvas-activity").is_some());
        assert!(agy_hooks_slot["sevo-memory"]["SessionStart"].is_array());
        assert!(agy_hooks_slot["sevo-memory"].get("PreInvocation").is_none());

        // 2. Toggle Codex hooks -> only SessionStart/Stop/SessionEnd, no UserPromptSubmit
        toggle_agent_hooks_with_home(&data_dir, &home, &bin, true, "codex", true).unwrap();
        let codex_hooks_primary: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".codex/hooks.json")).unwrap())
                .unwrap();
        assert!(codex_hooks_primary["hooks"]["SessionStart"].is_array());
        assert!(codex_hooks_primary["hooks"]["Stop"].is_array());
        assert!(codex_hooks_primary["hooks"]["SessionEnd"].is_array());
        assert!(codex_hooks_primary["hooks"].get("UserPromptSubmit").is_none());

        let codex_hooks_slot: Value = serde_json::from_str(
            &fs::read_to_string(codex_slot_dir.join("hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(codex_hooks_slot["hooks"].get("UserPromptSubmit").is_none());
        assert!(codex_home_slot.join("hooks.json").is_file());

        // 3. Seed legacy PreInvocation / UserPromptSubmit hooks into primary + slots, then call refresh_installed_agent_hooks_with_home
        let legacy_agy = json!({
            "canvas-activity": { "_canvas_managed": true },
            "sevo-memory": {
                "_sevo_managed": true,
                "SessionStart": [{ "type": "command", "command": "sevo-mcp hook antigravity session-start" }],
                "PreInvocation": [{ "type": "command", "command": "sevo-mcp hook antigravity prompt" }],
                "Stop": [{ "type": "command", "command": "sevo-mcp hook antigravity stop" }]
            }
        });
        fs::write(
            home.join(".gemini/config/hooks.json"),
            serde_json::to_string_pretty(&legacy_agy).unwrap(),
        )
        .unwrap();
        fs::write(
            agy_slot_home.join(".gemini/config/hooks.json"),
            serde_json::to_string_pretty(&legacy_agy).unwrap(),
        )
        .unwrap();
        let legacy_codex = json!({
            "hooks": {
                "SessionStart": [{ "matcher": "", "hooks": [{ "type": "command", "command": "sevo-mcp hook codex session-start" }] }],
                "UserPromptSubmit": [{ "matcher": "", "hooks": [{ "type": "command", "command": "sevo-mcp hook codex prompt" }] }],
                "Stop": [{ "matcher": "", "hooks": [{ "type": "command", "command": "sevo-mcp hook codex stop" }] }]
            }
        });
        fs::write(
            home.join(".codex/hooks.json"),
            serde_json::to_string_pretty(&legacy_codex).unwrap(),
        )
        .unwrap();
        fs::write(
            codex_slot_dir.join("hooks.json"),
            serde_json::to_string_pretty(&legacy_codex).unwrap(),
        )
        .unwrap();

        let refreshed_count = refresh_installed_agent_hooks_with_home(&data_dir, &home, &bin);
        assert!(refreshed_count >= 2, "expected at least antigravity + codex refreshed, got {refreshed_count}");

        let agy_after: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(agy_after["sevo-memory"].get("PreInvocation").is_none());
        let agy_slot_after: Value = serde_json::from_str(
            &fs::read_to_string(agy_slot_home.join(".gemini/config/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(agy_slot_after.get("canvas-activity").is_some());
        assert!(agy_slot_after["sevo-memory"].get("PreInvocation").is_none());

        let codex_after: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".codex/hooks.json")).unwrap())
                .unwrap();
        assert!(codex_after["hooks"].get("UserPromptSubmit").is_none());
        let codex_slot_after: Value = serde_json::from_str(
            &fs::read_to_string(codex_slot_dir.join("hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(codex_slot_after["hooks"].get("UserPromptSubmit").is_none());

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_v072_takeover_rules_session_start_budget_and_usage_ledger() {
        let data_dir = temp_dir("v072-hub-data");
        let repo_dir = temp_dir("v072-hub-repo");

        // 1. Takeover template highlights injected context + sevo_read, and preserves 4/5 rules
        let claude_md = build_takeover_markdown(MemoryRuleKind::MarkdownFenced);
        assert!(claude_md.contains(TAKEOVER_START));
        assert!(claude_md.contains(TAKEOVER_END));
        assert!(claude_md.contains("<!-- SEVO_MANAGED -->"));
        assert!(claude_md.contains("开场置顶重点与按需查阅目录"));
        assert!(claude_md.contains("4 类"));
        assert!(claude_md.contains("5 类严禁上报黑名单"));
        let cursor_mdc = build_takeover_markdown(MemoryRuleKind::CursorMdc);
        assert!(cursor_mdc.starts_with("---\n"));
        assert!(cursor_mdc.contains("5 类严禁上报黑名单"));

        // 2. SessionStart context caps at <= 3400 chars, max 5 pinned summaries,
        //    degrades 6th+ pinned rules, and exposes up to 30 unpinned catalog notes
        let store = SevoStore::open(data_dir.clone()).unwrap();
        store
            .add_project_path("sevo", &repo_dir.to_string_lossy())
            .unwrap();

        let mut pinned_ids = Vec::new();
        for i in 1..=7 {
            let long_body = format!(
                "# 置顶契约 {i:02}\n\n- 关键约定 {i:02}：{}。\n",
                "必须遵守项目边界与隔离规范".repeat(12)
            );
            let note = store
                .create_note("sevo", &format!("置顶契约 {i:02}"), &long_body)
                .unwrap();
            store
                .update_note_trigger(&note.id, &format!("触发场景 {i:02}"))
                .unwrap();
            store.toggle_note_pin(&note.id, true).unwrap();
            pinned_ids.push(note.id);
        }
        let mut unpinned_ids = Vec::new();
        for j in 1..=22 {
            let n = store
                .create_note(
                    "sevo",
                    &format!("目录条目 {j:02}"),
                    &format!("# 目录条目 {j:02}\n\n- 目录内容 {j:02}\n"),
                )
                .unwrap();
            store
                .update_note_trigger(&n.id, &format!("查阅场景 {j:02}"))
                .unwrap();
            unpinned_ids.push(n.id);
        }
        drop(store);

        let repo_cwd = repo_dir.to_string_lossy().to_string();
        assert_eq!(SESSION_START_MAX_CHARS, 3400);
        assert_eq!(SESSION_START_MAX_EXPOSURES, 30);
        let (ctx_md, injected_pinned) =
            build_session_start_context_with_notes(&data_dir, &repo_cwd, Some("sess-init-1"));
        assert!(
            ctx_md.chars().count() <= SESSION_START_MAX_CHARS,
            "SessionStart context exceeded 3400 chars: {}",
            ctx_md.chars().count()
        );
        assert!(
            injected_pinned.len() <= SESSION_START_MAX_PINNED_SUMMARIES,
            "pinned summaries must cap at 5, got {}",
            injected_pinned.len()
        );
        assert!(ctx_md.contains("按需查阅目录（命中适用场景时，动手前调用 `sevo_read` 读全文；目录外疑难调 `sevo_recall`）"));
        let degraded_count = pinned_ids
            .iter()
            .filter(|id| !injected_pinned.contains(id) && ctx_md.contains(id.as_str()))
            .count();
        assert!(
            degraded_count >= 1,
            "overflow pinned rules must degrade into catalog: ctx_md={ctx_md}"
        );

        let verify_store = SevoStore::open(data_dir.clone()).unwrap();
        assert_eq!(verify_store.read_note(&pinned_ids[0]).unwrap().exposed_count, 0);
        assert_eq!(
            verify_store.read_note(&pinned_ids[0]).unwrap().hit_count,
            0,
            "SessionStart pinned injection must NOT inflate hit_count"
        );
        // More than 12 unpinned notes were exposed (verifying limit lifted from 12 to 30)
        let exposed_total: usize = unpinned_ids
            .iter()
            .filter(|id| verify_store.read_note(id).unwrap().exposed_count == 1)
            .count();
        assert!(
            exposed_total > 12,
            "expected > 12 unpinned catalog notes exposed (limit=30), got {exposed_total}"
        );

        // Repeated SessionStart in the SAME session must NOT double-increment exposed_count
        let _ = build_session_start_context_with_notes(&data_dir, &repo_cwd, Some("sess-init-1"));
        assert_eq!(verify_store.read_note(&unpinned_ids[0]).unwrap().exposed_count, 1);

        // A NEW session increments exposed_count to 2, and leaves hit_count at 0
        let start_payload = serde_json::json!({
            "conversationId": "conv-causal-1",
            "cwd": repo_cwd.clone(),
        })
        .to_string();
        let start_out = run_hook_command(&data_dir, "claude", "session-start", &start_payload);
        assert!(!start_out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or("")
            .is_empty());
        assert_eq!(verify_store.read_note(&unpinned_ids[0]).unwrap().exposed_count, 2);
        assert_eq!(verify_store.read_note(&unpinned_ids[0]).unwrap().hit_count, 0);

        // Reading a note via sevo_read records `'read'` in note_session_usage and increments hit_count once per session
        assert!(verify_store
            .record_session_note_read("conv-causal-1", &repo_cwd, &unpinned_ids[0])
            .unwrap());
        assert!(!verify_store
            .record_session_note_read("conv-causal-1", &repo_cwd, &unpinned_ids[0])
            .unwrap());
        assert_eq!(verify_store.read_note(&unpinned_ids[0]).unwrap().hit_count, 1);

        // lookup_injected_notes_for_session returns pinned + read notes (not expose-only notes)
        let recorded =
            lookup_injected_notes_for_session(&data_dir, Some("conv-causal-1"), Some(&repo_cwd));
        assert!(recorded.contains(&unpinned_ids[0]));
        assert!(!recorded.contains(&unpinned_ids[1]));
        assert!(recorded.iter().any(|id| injected_pinned.contains(id)));

        let by_cwd = lookup_injected_notes_for_session(&data_dir, None, Some(&repo_cwd));
        assert!(by_cwd.contains(&unpinned_ids[0]));

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_internal_curator_hook_interception_preserves_real_repos_with_brain_transcripts() {
        let data_dir = temp_dir("hook-internal-guard");
        let repo_dir = temp_dir("real-repo-guard");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();

        let store = SevoStore::open(data_dir.clone()).unwrap();
        store
            .add_project_path("Demo", &repo_dir.to_string_lossy())
            .unwrap();
        let note = store
            .create_note("Demo", "普通笔记", "# 普通笔记\n\n- 正常使用\n")
            .unwrap();

        // 1. Internal curator temp cwd must silently return {} on both session-start and stop,
        //    without incrementing exposed_count or writing hook_events.jsonl.
        for internal_cwd in [
            "/Users/test/.sevo/temp/curator-123",
            r"C:\Users\test\.sevo\temp\curator-456",
            "/tmp/sevo-curator-abc",
            "/Users/test/.canvas-dev/data/delegation_artifacts/chat-1",
        ] {
            assert!(is_internal_curator_cwd(internal_cwd));
            let start_payload = json!({
                "conversationId": "internal-conv-1",
                "cwd": internal_cwd,
            })
            .to_string();
            let start_out =
                run_hook_command(&data_dir, "antigravity", "session-start", &start_payload);
            assert_eq!(start_out, json!({}));

            let stop_payload = json!({
                "cwd": internal_cwd,
                "transcriptPath": "/Users/test/.gemini/antigravity-cli/brain/sess/transcript.jsonl",
            })
            .to_string();
            let stop_out = run_hook_command(&data_dir, "antigravity", "stop", &stop_payload);
            assert_eq!(stop_out, json!({}));
        }
        assert_eq!(store.read_note(&note.id).unwrap().exposed_count, 0);
        assert!(hook_events_fingerprint(&data_dir).is_none());

        // Direct append_hook_event fallback must also ignore internal cwd
        append_hook_event(
            &data_dir,
            HookEventRecord {
                ts: "2026-12-06 12:00:00".to_string(),
                agent: "antigravity".to_string(),
                event: "stop".to_string(),
                cwd: "/Users/test/.sevo/temp/curator-999".to_string(),
                transcript_path: String::new(),
            },
        )
        .unwrap();
        assert!(hook_events_fingerprint(&data_dir).is_none());

        // 2. SEVO_INTERNAL_RUN=1 or SEVO_EDITOR_INTERNAL_RUN=1 must block even for a real repo cwd
        let real_payload = json!({
            "conversationId": "real-conv-env-blocked",
            "cwd": repo_dir.to_string_lossy(),
            "transcriptPath": "/Users/test/.gemini/antigravity-cli/brain/1234/transcript.jsonl",
        })
        .to_string();
        let blocked_env = run_hook_command_with_env(
            &data_dir,
            "antigravity",
            "session-start",
            &real_payload,
            |k| (k == "SEVO_INTERNAL_RUN").then(|| "1".to_string()),
        );
        assert_eq!(blocked_env, json!({}));
        let blocked_stop =
            run_hook_command_with_env(&data_dir, "antigravity", "stop", &real_payload, |k| {
                (k == "SEVO_EDITOR_INTERNAL_RUN").then(|| "1".to_string())
            });
        assert_eq!(blocked_stop, json!({}));
        assert_eq!(store.read_note(&note.id).unwrap().exposed_count, 0);
        assert!(hook_events_fingerprint(&data_dir).is_none());

        // 3. Real repo cwd with transcriptPath inside .gemini/antigravity-cli/brain/... MUST work!
        let real_start = run_hook_command(&data_dir, "antigravity", "session-start", &real_payload);
        let injected = real_start["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap_or("");
        assert!(injected.contains("普通笔记"));
        assert_eq!(store.read_note(&note.id).unwrap().exposed_count, 1);

        let real_stop = run_hook_command(&data_dir, "antigravity", "stop", &real_payload);
        assert_eq!(real_stop, json!({}));
        assert!(hook_events_fingerprint(&data_dir).is_some());

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_zcode_native_hook_install_idempotent_detect_uninstall_and_output_contract() {
        let home = temp_dir("zcode-hook-home");
        let data_dir = temp_dir("zcode-hook-data");
        let repo_dir = temp_dir("zcode-hook-repo");
        let cfg_path = home.join(".zcode").join("cli").join("config.json");
        fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
        fs::write(
            &cfg_path,
            serde_json::to_string_pretty(&json!({
                "plugins": { "installed": ["demo-plugin"] },
                "mcp": {
                    "servers": {
                        "codegraph": {
                            "type": "stdio",
                            "command": "codegraph",
                            "args": ["serve", "--mcp"]
                        }
                    }
                },
                "hooks": {
                    "enabled": false,
                    "events": {
                        "SessionStart": [
                            {
                                "hooks": [
                                    {
                                        "type": "command",
                                        "command": "echo user-session-start",
                                        "enabled": true
                                    }
                                ]
                            }
                        ],
                        "PostToolUse": [
                            {
                                "hooks": [
                                    {
                                        "type": "command",
                                        "command": "echo user-post-tool"
                                    }
                                ]
                            }
                        ]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let sevo_bin = Path::new("/opt/sevo/sevo-mcp");
        let before = get_agent_hub_state_with_home(&data_dir, &home, sevo_bin, true);
        let zcode_before = before
            .agents
            .iter()
            .find(|a| a.id == "zcode")
            .expect("zcode agent");
        assert!(zcode_before.supports_hooks);
        assert!(!zcode_before.hook_installed);
        assert!(!zcode_before.notes.contains('（') && !zcode_before.notes.contains('）'));

        // 1. Install hooks
        let after_install =
            toggle_agent_hooks_with_home(&data_dir, &home, sevo_bin, true, "zcode", true)
                .expect("install zcode hooks");
        let zcode_after = after_install
            .agents
            .iter()
            .find(|a| a.id == "zcode")
            .expect("zcode agent");
        assert!(zcode_after.hook_installed);

        // 2. Re-install must be idempotent
        let _ = toggle_agent_hooks_with_home(&data_dir, &home, sevo_bin, true, "zcode", true)
            .expect("idempotent reinstall");

        let cfg_val: Value =
            serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg_val["plugins"]["installed"][0], "demo-plugin");
        assert_eq!(cfg_val["mcp"]["servers"]["codegraph"]["command"], "codegraph");
        assert_eq!(cfg_val["hooks"]["enabled"], json!(true));
        let ss_arr = cfg_val["hooks"]["events"]["SessionStart"]
            .as_array()
            .expect("SessionStart array");
        // 1 user rule group + 1 Sevo rule group (no duplicate on reinstall)
        assert_eq!(ss_arr.len(), 2, "SessionStart={ss_arr:?}");
        assert_eq!(ss_arr[0]["hooks"][0]["command"], "echo user-session-start");
        let sevo_ss = &ss_arr[1]["hooks"][0];
        assert_eq!(sevo_ss["type"], "process");
        assert_eq!(sevo_ss["command"], "/opt/sevo/sevo-mcp");
        assert_eq!(
            sevo_ss["args"],
            json!([
                "--data-dir",
                data_dir.to_string_lossy(),
                "hook",
                "zcode",
                "session-start"
            ])
        );
        assert_eq!(sevo_ss["enabled"], json!(true));
        assert_eq!(sevo_ss["timeoutMs"], json!(5000));

        let stop_arr = cfg_val["hooks"]["events"]["Stop"]
            .as_array()
            .expect("Stop array");
        assert_eq!(stop_arr.len(), 1);
        assert_eq!(stop_arr[0]["hooks"][0]["type"], "process");
        assert_eq!(stop_arr[0]["hooks"][0]["args"][4], "stop");
        // Never register mid-session injection hooks
        assert!(cfg_val["hooks"]["events"].get("UserPromptSubmit").is_none());
        assert!(cfg_val["hooks"]["events"].get("PreToolUse").is_none());
        // Preserve unrelated user events
        assert_eq!(
            cfg_val["hooks"]["events"]["PostToolUse"][0]["hooks"][0]["command"],
            "echo user-post-tool"
        );

        // 3. Uninstall removes ONLY Sevo items and preserves user hooks, mcp, plugins
        let after_uninstall =
            toggle_agent_hooks_with_home(&data_dir, &home, sevo_bin, true, "zcode", false)
                .expect("uninstall zcode hooks");
        let zcode_uninstalled = after_uninstall
            .agents
            .iter()
            .find(|a| a.id == "zcode")
            .expect("zcode agent");
        assert!(!zcode_uninstalled.hook_installed);
        let cfg_after: Value =
            serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg_after["plugins"]["installed"][0], "demo-plugin");
        assert_eq!(cfg_after["mcp"]["servers"]["codegraph"]["command"], "codegraph");
        assert_eq!(
            cfg_after["hooks"]["events"]["SessionStart"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            cfg_after["hooks"]["events"]["SessionStart"][0]["hooks"][0]["command"],
            "echo user-session-start"
        );
        assert!(cfg_after["hooks"]["events"].get("Stop").is_none());
        assert_eq!(
            cfg_after["hooks"]["events"]["PostToolUse"][0]["hooks"][0]["command"],
            "echo user-post-tool"
        );

        // 4. Stdout contract strictly matches ZCode Zod whitelist
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        store
            .add_project_path("zcode-proj", &repo_dir.to_string_lossy())
            .expect("bind repo");
        let note = store
            .create_note("zcode-proj", "ZCode 约定", "# ZCode 约定\n\n保持清晰接口。\n")
            .expect("create note");
        let _ = note;

        let start_payload = json!({
            "session_id": "zcode-sess-1",
            "cwd": repo_dir.to_string_lossy(),
            "hook_event_name": "SessionStart"
        })
        .to_string();
        let start_out = run_hook_command(&data_dir, "zcode", "session-start", &start_payload);
        let top_keys: Vec<&String> = start_out.as_object().unwrap().keys().collect();
        assert_eq!(top_keys, vec!["hookSpecificOutput"]);
        let inner = start_out["hookSpecificOutput"].as_object().unwrap();
        assert_eq!(inner.len(), 2);
        assert_eq!(inner["hookEventName"], "SessionStart");
        assert!(inner["additionalContext"]
            .as_str()
            .unwrap()
            .contains("ZCode 约定"));

        let stop_out = run_hook_command(&data_dir, "zcode", "stop", &start_payload);
        assert_eq!(stop_out, json!({}));

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_ephemeral_probe_cwd_blocked_at_hook_and_store_layers() {
        let data_dir = temp_dir("probe-guard-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        let note = store
            .create_note("通用", "全局底线", "# 全局底线\n\n不要混入探针噪音。\n")
            .expect("create note");

        let probe_cwds = [
            r"C:/Users/zkl23/AppData/Local/Temp/tspace-quota-rx2les2x",
            r"C:\Users\zkl23\AppData\Local\Temp\tspace-quota-ABC999",
            "/tmp/tspace-quota-abc",
            r"C:\Users\demo\.zcode\workspace\sess-1",
            "/Users/demo/.zcode/workspace",
            "/Users/demo/.zcode/tmp/scratch",
        ];

        for cwd in probe_cwds {
            assert!(is_ephemeral_or_internal_cwd(cwd), "expected ephemeral: {cwd}");
            assert!(is_internal_curator_cwd(cwd), "delegate must match: {cwd}");

            let payload = json!({
                "session_id": "probe-sess",
                "cwd": cwd
            })
            .to_string();
            assert_eq!(
                run_hook_command(&data_dir, "zcode", "session-start", &payload),
                json!({})
            );
            assert_eq!(
                run_hook_command(&data_dir, "zcode", "stop", &payload),
                json!({})
            );
            assert_eq!(
                store
                    .record_session_note_pinned("probe-sess", cwd, &[note.id.clone()])
                    .unwrap(),
                0
            );
            assert_eq!(
                store
                    .record_session_note_exposures("probe-sess", cwd, &[note.id.clone()])
                    .unwrap(),
                0
            );
            assert!(!store
                .record_session_note_read("probe-sess", cwd, &note.id)
                .unwrap());
        }

        let after = store.read_note(&note.id).unwrap();
        assert_eq!(after.exposed_count, 0);
        assert_eq!(after.hit_count, 0);
        assert!(hook_events_fingerprint(&data_dir).is_none());

        let _ = fs::remove_dir_all(&data_dir);
    }
}
