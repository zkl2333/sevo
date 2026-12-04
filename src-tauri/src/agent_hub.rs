use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use toml_edit::{Array as TomlArray, DocumentMut, InlineTable, Item as TomlItem, Table as TomlTable};

use crate::store::{truncate_chars, SevoStore};

pub const HOOK_EVENTS_FILE: &str = "hook_events.jsonl";
const MCP_REGISTRY_FILE: &str = "mcp_registry.json";
const AGENT_HUB_META_FILE: &str = "agent_hub_meta.json";

const TAKEOVER_START: &str = "<!-- SEVO_MANAGED:TAKEOVER:START -->";
const TAKEOVER_END: &str = "<!-- SEVO_MANAGED:TAKEOVER:END -->";
const SEVO_HOOK_TAG: &str = "sevo-mcp";
const ANTIGRAVITY_HOOK_KEY: &str = "sevo-memory";

pub const SUPPORTED_AGENTS: &[&str] = &["claude", "codex", "antigravity", "cursor", "opencode"];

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
    pub installed: bool,
    pub hook_installed: bool,
    pub memory_takeover_installed: bool,
    pub supports_native_auto_memory_toggle: bool,
    pub native_auto_memory_disabled: bool,
    pub sevo_mcp_connected: bool,
    pub existing_mcp_names: Vec<String>,
    pub hook_config_path: String,
    pub memory_config_path: String,
    pub mcp_config_path: String,
    pub mcp_format: String, // "json" | "toml"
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
    /// 每个 Agent 上一次由 Sevo 写入的 MCP Server key，用于卸载/取消勾选时精准清理而不误删用户自有 MCP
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

pub fn user_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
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
                return (exe, true);
            }
        }
        if let Some(dir) = exe.parent() {
            let candidates = [
                dir.join(bin_name),
                dir.join("../Resources").join(bin_name),
                dir.join("resources").join(bin_name),
            ];
            for c in candidates {
                if c.is_file() {
                    let resolved = fs::canonicalize(&c).unwrap_or(c);
                    return (resolved, true);
                }
            }
        }
    }

    // 开发环境回退检查常见路径
    let dev_candidates = [
        PathBuf::from("src-tauri/target/debug").join(bin_name),
        PathBuf::from("src-tauri/target/release").join(bin_name),
        PathBuf::from("target/debug").join(bin_name),
        PathBuf::from("target/release").join(bin_name),
    ];
    for c in dev_candidates {
        if c.is_file() {
            let resolved = fs::canonicalize(&c).unwrap_or(c);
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

fn build_hook_command(sevo_mcp_bin: &Path, agent: &str, event: &str) -> String {
    format!("{} hook {} {}", shell_quote_path(sevo_mcp_bin), agent, event)
}

// ============================================================================
// Native Hook Runner (`sevo-mcp hook <agent> <event>`)
// ============================================================================

/// 执行原生生命周期 Hook（由 `sevo-mcp hook <agent> <event>` 直接调用）。
/// 无论发生任何异常都绝不阻塞宿主 Agent，始终返回协议兼容 JSON。
pub fn run_hook_command(data_dir: &Path, agent: &str, event: &str, stdin_raw: &str) -> Value {
    let payload: Value = serde_json::from_str(stdin_raw.trim()).unwrap_or_else(|_| json!({}));
    let cwd = extract_hook_cwd(&payload);
    let transcript_path = extract_hook_transcript(&payload);
    let agent_norm = agent.trim().to_ascii_lowercase();
    let event_norm = event.trim().to_ascii_lowercase();

    match event_norm.as_str() {
        "session-start" | "session_start" | "sessionstart" => {
            let context_md = build_session_start_context(data_dir, &cwd);
            if context_md.trim().is_empty() {
                return json!({});
            }
            format_session_start_output(&agent_norm, &context_md)
        }
        "stop" | "pre-compact" | "pre_compact" | "precompact" | "session-end" | "session_end"
        | "sessionend" => {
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

fn build_session_start_context(data_dir: &Path, cwd: &str) -> String {
    let Ok(store) = SevoStore::open(data_dir.to_path_buf()) else {
        return String::new();
    };
    let cwd_opt = if cwd.trim().is_empty() {
        None
    } else {
        Some(cwd.trim())
    };
    let Ok(pack) = store.bootstrap_project(None, cwd_opt) else {
        return String::new();
    };

    if pack.pinned_rules.is_empty() && pack.note_map.is_empty() && pack.habits.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(2048);
    let proj_label = if pack.resolved_project.trim().is_empty() {
        "通用".to_string()
    } else {
        pack.resolved_project.trim().to_string()
    };
    out.push_str(&format!(
        "## Sevo 本地记忆已自动注入（当前项目：{proj_label}）\n"
    ));

    if !pack.pinned_rules.is_empty() {
        out.push_str("\n### 置顶红线与重点\n");
        for note in pack.pinned_rules.iter().take(6) {
            let scope_tag = if note.from_global { "[通用] " } else { "" };
            let snippet = truncate_chars(note.digest.trim(), 220);
            out.push_str(&format!(
                "- **{scope_tag}{}**（`{}`）：{}\n",
                note.title.trim(),
                note.note_id,
                snippet.replace('\n', " ")
            ));
        }
    }

    if !pack.note_map.is_empty() {
        out.push_str("\n### 按需查阅目录（命中场景时调用 `sevo_read` 读全文）\n");
        for item in pack.note_map.iter().take(12) {
            let scope_tag = if item.from_global { "[通用] " } else { "" };
            let hint = if item.trigger_hint.trim().is_empty() {
                format!("范围：{}", item.scope)
            } else {
                truncate_chars(&item.trigger_hint, 90)
            };
            out.push_str(&format!(
                "- {scope_tag}**{}** (`{}`) — {}\n",
                item.title.trim(),
                item.note_id,
                hint.replace('\n', " ")
            ));
        }
    }

    if !pack.habits.is_empty() {
        out.push_str("\n### 用户协作习惯\n");
        for h in pack.habits.iter().take(6) {
            out.push_str(&format!("- {}\n", truncate_chars(h.trim(), 120)));
        }
    }

    out.push_str(
        "\n> 记忆接管提示：请勿在本地零散新建重复的 MEMORY 文件；如遇持久偏好、用户纠正或非显然排障坑点，请通过 `sevo_drop_clue` 沉淀至 Sevo 统一管理。\n",
    );

    truncate_chars(&out, 3200)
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
        // Claude Code / Codex CLI / Gemini CLI 均支持 hookSpecificOutput.additionalContext
        _ => json!({
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": context_md
            }
        }),
    }
}

pub fn append_hook_event(data_dir: &Path, event: HookEventRecord) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let path = data_dir.join(HOOK_EVENTS_FILE);
    let line = serde_json::to_string(&event).map_err(|e| format!("序列化 Hook 事件失败: {e}"))?;

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("写入 Hook 事件队列失败: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("追加 Hook 事件失败: {e}"))?;

    // 超过 240 行时裁剪保留最近 120 行，防止文件无限增长
    if let Ok(content) = fs::read_to_string(&path) {
        let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() > 240 {
            let kept = &lines[lines.len().saturating_sub(120)..];
            let _ = fs::write(&path, format!("{}\n", kept.join("\n")));
        }
    }
    Ok(())
}

/// 快速检测 hook_events.jsonl 是否有新事件（基于 mtime + size 指纹，零解析开销）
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
// Agent Paths & Adapters (Parameterized by `home` for isolated unit testing!)
// ============================================================================

struct AgentPaths {
    id: &'static str,
    label: &'static str,
    root_dir: PathBuf,
    hook_config: PathBuf,
    memory_config: PathBuf,
    mcp_config: PathBuf,
    mcp_format: &'static str,
    notes: &'static str,
}

fn agent_paths(home: &Path, agent_id: &str) -> Option<AgentPaths> {
    match agent_id {
        "claude" => Some(AgentPaths {
            id: "claude",
            label: "Claude Code",
            root_dir: home.join(".claude"),
            hook_config: home.join(".claude").join("settings.json"),
            memory_config: home.join(".claude").join("CLAUDE.md"),
            mcp_config: home.join(".claude.json"),
            mcp_format: "json",
            notes: "支持 SessionStart/PreCompact/Stop/SessionEnd 钩子，以及关闭原生 Auto Memory",
        }),
        "codex" => Some(AgentPaths {
            id: "codex",
            label: "Codex CLI",
            root_dir: home.join(".codex"),
            hook_config: home.join(".codex").join("hooks.json"),
            memory_config: home.join(".codex").join("AGENTS.md"),
            mcp_config: home.join(".codex").join("config.toml"),
            mcp_format: "toml",
            notes: "MCP 通过 toml_edit 无损写入 config.toml，完整保留原有注释与配置",
        }),
        "antigravity" => Some(AgentPaths {
            id: "antigravity",
            label: "Antigravity / Gemini",
            root_dir: home.join(".gemini"),
            hook_config: home.join(".gemini").join("config").join("hooks.json"),
            memory_config: home.join(".gemini").join("GEMINI.md"),
            mcp_config: home.join(".gemini").join("config").join("mcp_config.json"),
            mcp_format: "json",
            notes: "钩子写入独立命名块 sevo-memory，与 TSpace canvas-activity 天然隔离",
        }),
        "cursor" => Some(AgentPaths {
            id: "cursor",
            label: "Cursor",
            root_dir: home.join(".cursor"),
            hook_config: home.join(".cursor").join("hooks.json"),
            memory_config: home.join(".cursor").join("rules").join("sevo-memory.mdc"),
            mcp_config: home.join(".cursor").join("mcp.json"),
            mcp_format: "json",
            notes: "支持 stop 钩子与标准 ~/.cursor/mcp.json，不改动 Cursor 私有数据库",
        }),
        "opencode" => Some(AgentPaths {
            id: "opencode",
            label: "OpenCode",
            root_dir: home.join(".config").join("opencode"),
            hook_config: home
                .join(".config")
                .join("opencode")
                .join("plugins")
                .join("sevo-memory.js"),
            memory_config: home.join(".config").join("opencode").join("AGENTS.md"),
            mcp_config: home.join(".config").join("opencode").join("opencode.json"),
            mcp_format: "json",
            notes: "通过独立插件文件 sevo-memory.js 与 opencode.json mcp 区块接入",
        }),
        _ => None,
    }
}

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

fn detect_hook_installed(paths: &AgentPaths) -> bool {
    match paths.id {
        "opencode" => paths.hook_config.is_file(),
        "antigravity" => {
            let root = read_json_object(&paths.hook_config);
            root.contains_key(ANTIGRAVITY_HOOK_KEY)
        }
        "claude" | "codex" | "cursor" => {
            let root = read_json_object(&paths.hook_config);
            let Some(hooks) = root.get("hooks").and_then(|v| v.as_object()) else {
                return false;
            };
            hooks.values().any(|ev| {
                ev.as_array()
                    .map(|arr| arr.iter().any(entry_is_sevo_hook))
                    .unwrap_or(false)
            })
        }
        _ => false,
    }
}

fn detect_memory_takeover(paths: &AgentPaths) -> bool {
    fs::read_to_string(&paths.memory_config)
        .map(|s| s.contains(TAKEOVER_START) && s.contains(TAKEOVER_END))
        .unwrap_or(false)
}

fn detect_claude_auto_memory_disabled(home: &Path) -> bool {
    let settings = read_json_object(&home.join(".claude").join("settings.json"));
    settings
        .get("autoMemoryEnabled")
        .and_then(|v| v.as_bool())
        == Some(false)
}

fn read_existing_mcps_for_agent(paths: &AgentPaths) -> Vec<McpServerRecord> {
    let mut out = Vec::new();
    match paths.id {
        "codex" => {
            let Ok(raw) = fs::read_to_string(&paths.mcp_config) else {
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
                    target_agents: vec![paths.id.to_string()],
                    builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                    description: String::new(),
                });
            }
        }
        "opencode" => {
            let root = read_json_object(&paths.mcp_config);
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
                        target_agents: vec![paths.id.to_string()],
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
                        target_agents: vec![paths.id.to_string()],
                        builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                        description: String::new(),
                    });
                }
            }
        }
        // Claude Code (~/.claude.json), Antigravity (mcp_config.json), Cursor (~/.cursor/mcp.json)
        _ => {
            let root = read_json_object(&paths.mcp_config);
            let Some(servers) = root.get("mcpServers").and_then(|v| v.as_object()) else {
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
                    target_agents: vec![paths.id.to_string()],
                    builtin_sevo: name.eq_ignore_ascii_case("sevo"),
                    description: String::new(),
                });
            }
        }
    }
    out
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
        if existing.description.trim().is_empty() {
            existing.description =
                "Sevo 本地知识工作台只读检索、线索沉淀与提案提交服务".to_string();
        }
    } else {
        list.insert(
            0,
            McpServerRecord {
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
            },
        );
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
    let mut agents = Vec::new();

    // 同步检测 `sevo` 实际连接到的 Agent，补充到内置记录的 target_agents（仅展示与默认同步）
    let mut detected_sevo_agents = BTreeSet::new();

    for agent_id in SUPPORTED_AGENTS {
        let Some(paths) = agent_paths(home, agent_id) else {
            continue;
        };
        let installed = paths.root_dir.exists()
            || paths.mcp_config.exists()
            || paths.hook_config.exists()
            || paths.memory_config.exists();
        let existing_mcps = read_existing_mcps_for_agent(&paths);
        let existing_mcp_names: Vec<String> = existing_mcps.iter().map(|m| m.id.clone()).collect();
        let sevo_mcp_connected = existing_mcp_names
            .iter()
            .any(|n| n.eq_ignore_ascii_case("sevo"));
        if sevo_mcp_connected {
            detected_sevo_agents.insert(agent_id.to_string());
        }

        agents.push(AgentIntegrationStatus {
            id: paths.id.to_string(),
            label: paths.label.to_string(),
            installed,
            hook_installed: detect_hook_installed(&paths),
            memory_takeover_installed: detect_memory_takeover(&paths),
            supports_native_auto_memory_toggle: paths.id == "claude",
            native_auto_memory_disabled: paths.id == "claude"
                && detect_claude_auto_memory_disabled(home),
            sevo_mcp_connected,
            existing_mcp_names,
            hook_config_path: paths.hook_config.to_string_lossy().to_string(),
            memory_config_path: paths.memory_config.to_string_lossy().to_string(),
            mcp_config_path: paths.mcp_config.to_string_lossy().to_string(),
            mcp_format: paths.mcp_format.to_string(),
            notes: paths.notes.to_string(),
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

pub fn toggle_agent_hooks(
    data_dir: &Path,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let home = user_home_dir();
    let (sevo_bin, found) = resolve_sevo_mcp_binary();
    toggle_agent_hooks_with_home(data_dir, &home, &sevo_bin, found, agent_id, enabled)
}

pub fn toggle_agent_hooks_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_id: &str,
    enabled: bool,
) -> Result<AgentHubState, String> {
    let paths = agent_paths(home, agent_id)
        .ok_or_else(|| format!("不支持的 Agent 类型: {agent_id}"))?;

    match paths.id {
        "claude" => {
            let mut root = read_json_object(&paths.hook_config);
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            let specs = [
                ("SessionStart", "startup|resume|compact", "session-start", 5),
                ("PreCompact", "", "pre-compact", 5),
                ("Stop", "", "stop", 5),
                ("SessionEnd", "", "session-end", 5),
            ];
            for (ev_name, matcher, sub_ev, timeout) in specs {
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
                        "matcher": matcher,
                        "hooks": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, "claude", sub_ev),
                            "timeout": timeout
                        }]
                    }));
                }
            }
            // 移除变成空数组且只因卸载清空的事件键
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(&paths.hook_config, &root)?;
        }
        "codex" => {
            let mut root = read_json_object(&paths.hook_config);
            let hooks_val = root
                .entry("hooks".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !hooks_val.is_object() {
                *hooks_val = Value::Object(Map::new());
            }
            let hooks_obj = hooks_val.as_object_mut().unwrap();
            let specs = [
                ("SessionStart", "session-start", 5),
                ("Stop", "stop", 5),
                ("SessionEnd", "session-end", 5),
            ];
            for (ev_name, sub_ev, timeout) in specs {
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
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, "codex", sub_ev),
                            "timeout": timeout
                        }]
                    }));
                }
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(&paths.hook_config, &root)?;
        }
        "antigravity" => {
            let mut root = read_json_object(&paths.hook_config);
            if enabled {
                root.insert(
                    ANTIGRAVITY_HOOK_KEY.to_string(),
                    json!({
                        "_sevo_managed": true,
                        "SessionStart": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, "antigravity", "session-start"),
                            "timeout": 5
                        }],
                        "Stop": [{
                            "type": "command",
                            "command": build_hook_command(sevo_mcp_bin, "antigravity", "stop"),
                            "timeout": 5
                        }]
                    }),
                );
            } else {
                root.remove(ANTIGRAVITY_HOOK_KEY);
            }
            write_json_object(&paths.hook_config, &root)?;
        }
        "cursor" => {
            let mut root = read_json_object(&paths.hook_config);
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
                    "command": build_hook_command(sevo_mcp_bin, "cursor", "stop"),
                    "timeout": 5
                }));
            }
            hooks_obj.retain(|_, v| !v.as_array().map(|a| a.is_empty()).unwrap_or(false));
            write_json_object(&paths.hook_config, &root)?;
        }
        "opencode" => {
            if enabled {
                if let Some(parent) = paths.hook_config.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建 OpenCode plugins 目录失败: {e}"))?;
                }
                let bin_json = serde_json::to_string(&sevo_mcp_bin.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "\"sevo-mcp\"".to_string());
                let plugin_js = format!(
                    "// Managed by Sevo (safe to remove via Sevo Agent Hub)\n\
import {{ spawn }} from 'node:child_process';\n\n\
const SEVO_BIN = {bin_json};\n\n\
function notifySevo(eventName, cwd) {{\n\
  try {{\n\
    const child = spawn(SEVO_BIN, ['hook', 'opencode', eventName], {{\n\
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
                fs::write(&paths.hook_config, plugin_js)
                    .map_err(|e| format!("写入 OpenCode 插件失败: {e}"))?;
            } else if paths.hook_config.exists() {
                fs::remove_file(&paths.hook_config)
                    .map_err(|e| format!("移除 OpenCode 插件失败: {e}"))?;
            }
        }
        _ => {}
    }

    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

fn build_takeover_markdown(agent_id: &str) -> String {
    let body = format!(
        "{TAKEOVER_START}\n\
<!-- SEVO_MANAGED -->\n\
## Sevo 统一记忆与知识接管协议\n\n\
本机已由 **Sevo 本地知识工作台** 统一托管长期记忆与跨会话经验，请遵守以下约定：\n\n\
1. **启动先查 Sevo**：进入仓库开发、排障或做架构修改前，优先参考已自动注入的 Sevo 上下文，或调用 `sevo_bootstrap(project_path)` 与 `sevo_search`；命中适用场景时再调 `sevo_read` 读全文。\n\
2. **停用重复零散记忆**：请勿在本工具自带的局部 MEMORY 文件中重复记述长期规则、项目架构红线或用户习惯。\n\
3. **统一沉淀线索**：遇到用户明确纠正的持久规范、非显然的排障根因或稳定可复用方案时，调用 `sevo_drop_clue` 提交给 Sevo 总编统一去重提炼与人工审核。\n\
{TAKEOVER_END}"
    );
    if agent_id == "cursor" {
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

pub fn toggle_agent_memory_takeover_with_home(
    data_dir: &Path,
    home: &Path,
    sevo_mcp_bin: &Path,
    sevo_mcp_found: bool,
    agent_id: &str,
    enabled: bool,
    disable_native_auto_memory: Option<bool>,
) -> Result<AgentHubState, String> {
    let paths = agent_paths(home, agent_id)
        .ok_or_else(|| format!("不支持的 Agent 类型: {agent_id}"))?;

    if paths.id == "cursor" {
        if enabled {
            if let Some(parent) = paths.memory_config.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 Cursor rules 目录失败: {e}"))?;
            }
            fs::write(&paths.memory_config, build_takeover_markdown("cursor"))
                .map_err(|e| format!("写入 Cursor 记忆接管规则失败: {e}"))?;
        } else if paths.memory_config.exists() {
            fs::remove_file(&paths.memory_config)
                .map_err(|e| format!("移除 Cursor 记忆接管规则失败: {e}"))?;
        }
    } else {
        let existing = fs::read_to_string(&paths.memory_config).unwrap_or_default();
        if enabled {
            if let Some(parent) = paths.memory_config.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建规则目录失败: {e}"))?;
            }
            let updated = upsert_fenced_block(&existing, &build_takeover_markdown(paths.id));
            fs::write(&paths.memory_config, updated)
                .map_err(|e| format!("写入 {} 失败: {e}", paths.memory_config.display()))?;
        } else if paths.memory_config.exists() {
            let cleaned = remove_fenced_block(&existing);
            fs::write(&paths.memory_config, cleaned)
                .map_err(|e| format!("清理 {} 失败: {e}", paths.memory_config.display()))?;
        }
    }

    // Claude Code 额外支持官方 settings.json 的 autoMemoryEnabled 开关
    if paths.id == "claude" {
        if let Some(disable_native) = disable_native_auto_memory {
            let mut settings = read_json_object(&paths.hook_config);
            if disable_native {
                settings.insert("autoMemoryEnabled".to_string(), Value::Bool(false));
            } else {
                settings.remove("autoMemoryEnabled");
            }
            write_json_object(&paths.hook_config, &settings)?;
        }
    }

    Ok(get_agent_hub_state_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
    ))
}

// ============================================================================
// Unified MCP Registry: Import / Save / Delete / Multi-Agent Sync (JSON + TOML)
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

    for agent_id in SUPPORTED_AGENTS {
        let Some(paths) = agent_paths(home, agent_id) else {
            continue;
        };
        for discovered in read_existing_mcps_for_agent(&paths) {
            if let Some(existing) = registry
                .iter_mut()
                .find(|r| r.id.eq_ignore_ascii_case(&discovered.id))
            {
                if !existing
                    .target_agents
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(agent_id))
                {
                    existing.target_agents.push(agent_id.to_string());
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

    let mut targets: Vec<String> = input
        .target_agents
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| SUPPORTED_AGENTS.contains(&s.as_str()))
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

/// 快捷切换某个 Agent 是否接入内置 `sevo` MCP 并立即落盘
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
    if !SUPPORTED_AGENTS.contains(&agent_id) {
        return Err(format!("不支持的 Agent 类型: {agent_id}"));
    }
    let mut registry = load_registry(data_dir, sevo_mcp_bin);
    if let Some(sevo_rec) = registry.iter_mut().find(|r| r.builtin_sevo) {
        sevo_rec.enabled = true;
        sevo_rec.target_agents.retain(|a| a != agent_id);
        if enabled {
            sevo_rec.target_agents.push(agent_id.to_string());
        }
    }
    save_registry(data_dir, &registry)?;
    let res = sync_mcps_to_agents_with_home(
        data_dir,
        home,
        sevo_mcp_bin,
        sevo_mcp_found,
        Some(vec![agent_id.to_string()]),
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

    let targets: Vec<String> = match agent_ids {
        Some(list) if !list.is_empty() => list
            .into_iter()
            .filter(|a| SUPPORTED_AGENTS.contains(&a.as_str()))
            .collect(),
        _ => SUPPORTED_AGENTS
            .iter()
            .filter_map(|id| {
                let paths = agent_paths(home, id)?;
                let has_target = registry
                    .iter()
                    .any(|m| m.enabled && m.target_agents.iter().any(|t| t == id));
                let had_managed = meta
                    .managed_mcp_keys
                    .get(*id)
                    .map(|v| !v.is_empty())
                    .unwrap_or(false);
                if has_target || had_managed || paths.root_dir.exists() {
                    Some((*id).to_string())
                } else {
                    None
                }
            })
            .collect(),
    };

    let mut synced_agents = Vec::new();
    let mut written_entries = 0usize;
    let mut removed_entries = 0usize;
    let mut warnings = Vec::new();

    for agent_id in targets {
        let Some(paths) = agent_paths(home, &agent_id) else {
            continue;
        };
        let desired: Vec<&McpServerRecord> = registry
            .iter()
            .filter(|m| m.enabled && m.target_agents.iter().any(|t| t == &agent_id))
            .collect();
        let desired_keys: BTreeSet<String> = desired.iter().map(|m| m.id.clone()).collect();
        let prev_managed: Vec<String> = meta
            .managed_mcp_keys
            .get(&agent_id)
            .cloned()
            .unwrap_or_default();
        let to_remove: Vec<String> = prev_managed
            .into_iter()
            .filter(|k| !desired_keys.contains(k))
            .collect();

        if desired.is_empty() && to_remove.is_empty() {
            continue;
        }

        let res = match paths.id {
            "codex" => sync_codex_toml_mcps(&paths.mcp_config, &desired, &to_remove),
            "opencode" => sync_opencode_json_mcps(&paths.mcp_config, &desired, &to_remove),
            _ => sync_standard_json_mcps(&paths.mcp_config, &desired, &to_remove),
        };

        match res {
            Ok((w, r)) => {
                written_entries += w;
                removed_entries += r;
                synced_agents.push(agent_id.clone());
                meta.managed_mcp_keys
                    .insert(agent_id, desired_keys.into_iter().collect());
            }
            Err(err) => warnings.push(format!("{}: {err}", paths.label)),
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

fn sync_standard_json_mcps(
    path: &Path,
    desired: &[&McpServerRecord],
    to_remove: &[String],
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
            entry.insert("url".to_string(), Value::String(rec.url.clone()));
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

        // 模拟本机已有的 Antigravity canvas-activity 钩子与 Claude TSpace 钩子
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

        // 开启 Antigravity & Claude 钩子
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

        // 卸载后应精准移除 Sevo 钩子且保留原有 TSpace 钩子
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

        // 卸载后完整还原用户手写规则并恢复 autoMemoryEnabled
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
    fn test_mcp_import_and_cross_format_json_toml_sync_preserves_comments() {
        let data_dir = temp_dir("mcp-data");
        let home = temp_dir("mcp-home");
        let bin = PathBuf::from("/opt/sevo/sevo-mcp");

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

        // 1. 导入现有 MCP
        let imp = import_existing_mcps_with_home(&data_dir, &home, &bin, true).unwrap();
        assert_eq!(imp.imported_count, 2);

        // 2. 新增一个 HTTP MCP 并同步到 Codex (TOML) + Claude (JSON) + OpenCode (JSON)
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
                    "claude".to_string(),
                    "opencode".to_string(),
                ],
                description: "文档服务".to_string(),
            },
        )
        .unwrap();

        // 同时给 Codex 开启内置 sevo MCP
        toggle_agent_sevo_mcp_with_home(&data_dir, &home, &bin, true, "codex", true).unwrap();
        let sync = sync_mcps_to_agents_with_home(&data_dir, &home, &bin, true, None).unwrap();
        assert!(sync.warnings.is_empty(), "warnings: {:?}", sync.warnings);

        let codex_after = fs::read_to_string(&codex_toml).unwrap();
        assert!(codex_after.contains("# User comment must survive"));
        assert!(codex_after.contains("[mcp_servers.user_private]"));
        assert!(codex_after.contains("[mcp_servers.sevo]"));
        assert!(codex_after.contains("[mcp_servers.docs-http]"));
        assert!(codex_after.contains("https://example.com/mcp"));

        let opencode_after: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(opencode_after["mcp"]["docs-http"]["type"], "remote");

        // 3. 删除 docs-http 并同步：只删托管的 docs-http，绝不删 user_private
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
        store
            .add_habit("禁止使用 npm，统一使用 pnpm")
            .unwrap();

        // Antigravity SessionStart -> injectSteps[].systemMessage.systemMessage
        let agy_out = run_hook_command(
            &data_dir,
            "antigravity",
            "session-start",
            r#"{"workspacePaths":["/tmp/demo"]}"#,
        );
        let injected = agy_out["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap_or("");
        assert!(injected.contains("禁止使用 npm，统一使用 pnpm"));

        // Claude SessionStart -> hookSpecificOutput.additionalContext
        let claude_out = run_hook_command(&data_dir, "claude", "session-start", r#"{"cwd":"/tmp/demo"}"#);
        let ctx = claude_out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or("");
        assert!(ctx.contains("Sevo 本地记忆已自动注入"));

        // Stop -> appends hook_events.jsonl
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
}
