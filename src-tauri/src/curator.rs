use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acp;
use crate::collector::{is_task_delegation_or_spec_prompt, INTERNAL_RUN_MARKER};
use crate::models::{
    Clue, CurateProgressEvent, CurateResult, CuratorEngineConfigInput, CuratorEngineInfo,
    CuratorEngineTestResult, CuratorModelOption, DiscoveredRepo, DismissalFeedbackItem, Habit,
    ProjectOrganizePlan, ProjectOrganizeSuggestion, SelfHealResult, SubmitChangeInput,
    TriageProgressEvent, TriageResult,
};
use crate::rsi;
use crate::skill_hub;
use crate::store::{parse_local_datetime, truncate_chars, SevoStore};

/// 提炼进度推送回调（由 Tauri 层注入，用于向前端发送流式事件）
pub type CurateProgressSink = Arc<dyn Fn(CurateProgressEvent) + Send + Sync>;
/// 快模型初筛进度推送回调（由 Tauri 层注入，用于向前端发送实时进度条事件）
pub type TriageProgressSink = Arc<dyn Fn(TriageProgressEvent) + Send + Sync>;
/// 流式输出分块回调
pub type StreamChunkCallback = Arc<dyn Fn(&str) + Send + Sync>;

fn cancel_requested(cancel: &Option<Arc<AtomicBool>>) -> bool {
    cancel
        .as_ref()
        .map(|flag| flag.load(Ordering::SeqCst))
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const MAX_CLUES_PER_BATCH: usize = 8;
const MAX_TRIAGE_CLUES_PER_BATCH: usize = 25;
const PROBE_TIMEOUT_SECS: u64 = 5;
const ACP_HANDSHAKE_TIMEOUT_SECS: u64 = 12;
/// 仅在子进程或网络连接连续完全静默（0 字节输出且未断开退出）达到此阈值时触发死锁保护；正常流式输出无总时长上限。
const SILENT_DEADLOCK_WATCHDOG_SECS: u64 = 600;

static CURATING: AtomicBool = AtomicBool::new(false);
static ACTIVE_CURATOR_LABEL: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
static ORGANIZING_PROJECTS: AtomicBool = AtomicBool::new(false);

fn active_curator_label_slot() -> &'static Mutex<String> {
    ACTIVE_CURATOR_LABEL.get_or_init(|| Mutex::new(String::new()))
}

pub fn is_curator_busy() -> bool {
    CURATING.load(Ordering::SeqCst)
}

pub fn current_curator_task_label() -> Option<String> {
    if !is_curator_busy() {
        return None;
    }
    active_curator_label_slot()
        .lock()
        .ok()
        .map(|g| g.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn is_busy_conflict_error(err: &str) -> bool {
    err.contains("正在提炼线索中") || err.contains("当前正在执行")
}

struct OrganizeProjectsGuard;

impl OrganizeProjectsGuard {
    fn acquire() -> Result<Self, String> {
        if ORGANIZING_PROJECTS
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("AI 正在整理项目映射，请稍候".to_string());
        }
        Ok(Self)
    }
}

impl Drop for OrganizeProjectsGuard {
    fn drop(&mut self) {
        ORGANIZING_PROJECTS.store(false, Ordering::SeqCst);
    }
}

struct SingleFlightGuard;

impl SingleFlightGuard {
    #[cfg(test)]
    fn acquire() -> Result<Self, String> {
        Self::acquire_labeled("提炼任务")
    }

    fn acquire_labeled(label: &str) -> Result<Self, String> {
        if CURATING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let cur = active_curator_label_slot()
                .lock()
                .ok()
                .map(|g| g.trim().to_string())
                .filter(|s| !s.is_empty());
            return match cur {
                Some(active) => Err(format!("正在提炼线索中，当前正在执行{active}，请稍候")),
                None => Err("正在提炼线索中，请稍候".to_string()),
            };
        }
        if let Ok(mut slot) = active_curator_label_slot().lock() {
            *slot = label.trim().to_string();
        }
        Ok(Self)
    }
}

impl Drop for SingleFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = active_curator_label_slot().lock() {
            slot.clear();
        }
        CURATING.store(false, Ordering::SeqCst);
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CuratorOutput {
    #[serde(default)]
    pub actions: Vec<CuratorAction>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CuratorAction {
    pub decision: String,
    #[serde(default)]
    pub source_clue_ids: Vec<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub reason: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub scene: String,
    #[serde(default)]
    pub target_note_id: String,
    #[serde(default)]
    pub target_slug: String,
    #[serde(default)]
    pub before_text: String,
    #[serde(default)]
    pub after_text: String,
    #[serde(default)]
    pub trigger_hint: String,
    #[serde(default, alias = "summaryPoints")]
    pub summary_points: Vec<String>,
}

fn configure_no_window(cmd: &mut Command, extra_env: &BTreeMap<String, String>) {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    acp::apply_clean_subprocess_env(cmd, extra_env, &unix_common_bin_dirs());
    // Ensure internal curator/probe subprocesses are always recognizable by native hooks.
    cmd.env("SEVO_INTERNAL_RUN", "1")
        .env("SEVO_EDITOR_INTERNAL_RUN", "1");
}

fn run_command_with_timeout(
    mut cmd: Command,
    extra_env: &BTreeMap<String, String>,
    stdin_payload: Option<&[u8]>,
    idle_timeout: Duration,
    on_chunk: Option<StreamChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<(i32, String, String), String> {
    configure_no_window(&mut cmd, extra_env);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动本机 CLI 进程失败: {e}"))?;

    if let Some(payload) = stdin_payload {
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = payload.to_vec();
            thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
                let _ = stdin.flush();
            });
        }
    }

    let last_activity = Arc::new(std::sync::Mutex::new(Instant::now()));
    let act_stdout = last_activity.clone();
    let stdout_handle = child.stdout.take().map(|mut out| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                match out.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut t) = act_stdout.lock() {
                            *t = Instant::now();
                        }
                        if let Some(cb) = &on_chunk {
                            let delta = String::from_utf8_lossy(&tmp[..n]);
                            if !delta.trim().is_empty() {
                                cb(&delta);
                            }
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                }
            }
            String::from_utf8_lossy(&buf).to_string()
        })
    });

    let act_stderr = last_activity.clone();
    let stderr_handle = child.stderr.take().map(|mut err| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                match err.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut t) = act_stderr.lock() {
                            *t = Instant::now();
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                }
            }
            String::from_utf8_lossy(&buf).to_string()
        })
    });

    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {
                if cancel_requested(&cancel) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("已手动取消本次提炼".to_string());
                }
                let idle_exceeded = last_activity
                    .lock()
                    .map(|t| t.elapsed() >= idle_timeout)
                    .unwrap_or(false);
                if idle_exceeded {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "本机 CLI 连续 {} 秒无任何输出，已触发静默死锁保护",
                        idle_timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(120));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("等待本机 CLI 退出失败: {e}"));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    Ok((exit_code, stdout, stderr))
}

struct BuiltinEnginePreset {
    id: &'static str,
    label: &'static str,
    protocol: &'static str,
    command: &'static str,
    args: &'static [&'static str],
    extra_home_paths: &'static [&'static str],
    note: &'static str,
}

/// Built-in curation engine presets (ACP catalog aligned with hermeshai/hermesh + native CLI drivers).
const BUILTIN_ENGINE_PRESETS: &[BuiltinEnginePreset] = &[
    BuiltinEnginePreset {
        id: "antigravity",
        label: "Antigravity (agy)",
        protocol: "acp",
        command: "agy",
        args: &["acp", "--include-default-customizations=false"],
        extra_home_paths: &[".local/bin/agy"],
        note: "标准 ACP 协议（agy acp），只读沙盒执行",
    },
    BuiltinEnginePreset {
        id: "gemini",
        label: "Gemini CLI",
        protocol: "acp",
        command: "gemini",
        args: &["--acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（gemini --acp）",
    },
    BuiltinEnginePreset {
        id: "cursor",
        label: "Cursor Agent",
        protocol: "acp",
        command: "cursor-agent",
        args: &["acp"],
        extra_home_paths: &[".local/bin/cursor-agent"],
        note: "标准 ACP 协议（cursor-agent acp）",
    },
    BuiltinEnginePreset {
        id: "opencode",
        label: "OpenCode",
        protocol: "acp",
        command: "opencode",
        args: &["acp"],
        extra_home_paths: &[".opencode/bin/opencode"],
        note: "标准 ACP 协议（opencode acp）",
    },
    BuiltinEnginePreset {
        id: "kimi",
        label: "Kimi Code",
        protocol: "acp",
        command: "kimi",
        args: &["acp"],
        extra_home_paths: &[".local/bin/kimi", ".kimi-code/bin/kimi"],
        note: "标准 ACP 协议（kimi acp）",
    },
    BuiltinEnginePreset {
        id: "copilot",
        label: "GitHub Copilot CLI",
        protocol: "acp",
        command: "copilot",
        args: &["--acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（copilot --acp）",
    },
    BuiltinEnginePreset {
        id: "qwen",
        label: "Qwen Code",
        protocol: "acp",
        command: "qwen",
        args: &["--acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（qwen --acp）",
    },
    BuiltinEnginePreset {
        id: "kiro",
        label: "Kiro CLI",
        protocol: "acp",
        command: "kiro-cli",
        args: &["acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（kiro-cli acp）",
    },
    BuiltinEnginePreset {
        id: "deepseek",
        label: "DeepSeek (dsh)",
        protocol: "acp",
        command: "dsh",
        args: &["--profile", "acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（dsh --profile acp）",
    },
    BuiltinEnginePreset {
        id: "codebuddy",
        label: "CodeBuddy",
        protocol: "acp",
        command: "codebuddy",
        args: &["--acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（codebuddy --acp）",
    },
    BuiltinEnginePreset {
        id: "goose",
        label: "Goose",
        protocol: "acp",
        command: "goose",
        args: &["acp"],
        extra_home_paths: &[],
        note: "标准 ACP 协议（goose acp）",
    },
    BuiltinEnginePreset {
        id: "codex",
        label: "Codex CLI",
        protocol: "cli_codex",
        command: "codex",
        args: &[],
        extra_home_paths: &[".local/bin/codex"],
        note: "原生只读沙盒（codex exec --ephemeral），亦可切换为 ACP 适配器",
    },
    BuiltinEnginePreset {
        id: "claude",
        label: "Claude Code CLI",
        protocol: "cli_claude",
        command: "claude",
        args: &[],
        extra_home_paths: &[".local/bin/claude"],
        note: "原生非交互模式（claude -p），亦可切换为 ACP 适配器",
    },
];

#[cfg(not(target_os = "windows"))]
fn unix_common_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(h) = user_home_dir() {
        dirs.push(h.join(".local").join("bin"));
        dirs.push(h.join(".cargo").join("bin"));
        dirs.push(h.join(".local").join("node").join("bin"));
        dirs.push(h.join(".opencode").join("bin"));
        dirs.push(h.join(".kimi-code").join("bin"));
        dirs.push(h.join(".npm-global").join("bin"));
        dirs.push(h.join(".bun").join("bin"));
        dirs.push(h.join(".nvm").join("current").join("bin"));
        dirs.push(h.join(".canvas-dev").join("bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs
}

#[cfg(target_os = "windows")]
fn unix_common_bin_dirs() -> Vec<PathBuf> {
    Vec::new()
}

fn find_in_path(candidates: &[String]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in candidates {
            let full = dir.join(name);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn user_home_dir() -> Option<PathBuf> {
    let home = crate::agent_hub::user_home_dir();
    if home == Path::new(".") {
        None
    } else {
        Some(home)
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = user_home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn resolve_vendor_special_binary(command: &str) -> Option<PathBuf> {
    let lower = command.trim().to_ascii_lowercase();
    if lower == "agy" || lower == "agy.exe" {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local_app).join("agy").join("bin").join("agy.exe");
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(home) = user_home_dir() {
            let p = home
                .join("AppData")
                .join("Local")
                .join("agy")
                .join("bin")
                .join("agy.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if lower == "codex" || lower == "codex.exe" {
        if let Some(home) = user_home_dir() {
            let tools_dir = home.join(".canvas-dev").join("tools");
            if let Ok(entries) = fs::read_dir(&tools_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("node-") {
                        let vendor_exe = entry
                            .path()
                            .join("node_modules")
                            .join("@openai")
                            .join("codex-win32-x64")
                            .join("vendor")
                            .join("x86_64-pc-windows-msvc")
                            .join("bin")
                            .join("codex.exe");
                        if vendor_exe.is_file() {
                            return Some(vendor_exe);
                        }
                        let cmd_shim = entry.path().join("codex.cmd");
                        if cmd_shim.is_file() {
                            return Some(cmd_shim);
                        }
                    }
                }
            }
        }
    }
    None
}

fn resolve_engine_binary(command: &str, extra_home_paths: &[&str]) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Explicit path (absolute, relative with separator, or tilde path)
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.starts_with('~') {
        let p = expand_tilde(trimmed);
        return if p.is_file() { Some(p) } else { None };
    }

    if let Some(special) = resolve_vendor_special_binary(trimmed) {
        return Some(special);
    }

    let candidates: Vec<String> = if cfg!(windows) {
        let lower = trimmed.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            vec![trimmed.to_string()]
        } else {
            vec![
                format!("{trimmed}.exe"),
                format!("{trimmed}.cmd"),
                trimmed.to_string(),
            ]
        }
    } else {
        vec![trimmed.to_string()]
    };

    if let Some(found) = find_in_path(&candidates) {
        return Some(found);
    }

    if let Some(home) = user_home_dir() {
        for rel in extra_home_paths {
            let candidate = home.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
            if cfg!(windows) {
                let with_exe = home.join(format!("{rel}.exe"));
                if with_exe.is_file() {
                    return Some(with_exe);
                }
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        for dir in unix_common_bin_dirs() {
            for name in &candidates {
                let full = dir.join(name);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }

    None
}

fn probe_binary_version(path: &Path, extra_env: &BTreeMap<String, String>) -> Option<String> {
    let is_cmd_shim = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);

    let cmd = if cfg!(windows) && is_cmd_shim {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(path).arg("--version");
        c
    } else {
        let mut c = Command::new(path);
        c.arg("--version");
        c
    };

    let Ok((code, stdout, stderr)) = run_command_with_timeout(
        cmd,
        extra_env,
        None,
        Duration::from_secs(PROBE_TIMEOUT_SECS),
        None,
        None,
    ) else {
        return None;
    };
    if code != 0 {
        return None;
    }
    let out = if !stdout.trim().is_empty() {
        stdout.trim().lines().next().unwrap_or("").trim().to_string()
    } else {
        stderr.trim().lines().next().unwrap_or("").trim().to_string()
    };
    Some(out)
}

fn read_claude_settings_model(home: Option<&Path>) -> Option<String> {
    let path = home?.join(".claude").join("settings.json");
    let raw = fs::read_to_string(path).ok()?;
    let val = serde_json::from_str::<Value>(&raw).ok()?;
    val.get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_codex_config_model(home: Option<&Path>) -> Option<String> {
    let path = home?.join(".codex").join("config.toml");
    let raw = fs::read_to_string(path).ok()?;
    let doc = raw.parse::<toml_edit::DocumentMut>().ok()?;
    doc.get("model")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn default_cli_models_with_home(
    id: &str,
    protocol: &str,
    home: Option<&Path>,
) -> Vec<CuratorModelOption> {
    if protocol == "cli_claude" || (id == "claude" && protocol != "acp" && protocol != "openai_api" && protocol != "anthropic_api") {
        let mut options = vec![
            CuratorModelOption {
                id: "sonnet".to_string(),
                label: "Claude Sonnet".to_string(),
                description: String::new(),
            },
            CuratorModelOption {
                id: "opus".to_string(),
                label: "Claude Opus".to_string(),
                description: String::new(),
            },
            CuratorModelOption {
                id: "haiku".to_string(),
                label: "Claude Haiku".to_string(),
                description: String::new(),
            },
        ];
        if let Some(configured) = read_claude_settings_model(home) {
            if !options.iter().any(|m| m.id == configured) {
                options.insert(
                    0,
                    CuratorModelOption {
                        id: configured.clone(),
                        label: configured,
                        description: String::new(),
                    },
                );
            }
        }
        return options;
    }

    if protocol == "cli_codex" || (id == "codex" && protocol != "acp" && protocol != "openai_api" && protocol != "anthropic_api") {
        let presets = ["gpt-5.4", "gpt-5.3-codex", "gpt-5.4-mini"];
        let mut options: Vec<CuratorModelOption> = Vec::with_capacity(presets.len() + 1);
        if let Some(configured) = read_codex_config_model(home) {
            options.push(CuratorModelOption {
                id: configured.clone(),
                label: configured,
                description: String::new(),
            });
        }
        for model_id in presets {
            if !options.iter().any(|m| m.id == model_id) {
                options.push(CuratorModelOption {
                    id: model_id.to_string(),
                    label: model_id.to_string(),
                    description: String::new(),
                });
            }
        }
        return options;
    }

    Vec::new()
}

fn default_cli_models(id: &str, protocol: &str) -> Vec<CuratorModelOption> {
    let home = user_home_dir();
    default_cli_models_with_home(id, protocol, home.as_deref())
}

pub fn list_curator_engines(store: &SevoStore) -> Result<Vec<CuratorEngineInfo>, String> {
    let (overrides, saved_default_id) = store.get_curator_engine_overrides()?;
    let models_cache = store.get_curator_engine_models_cache()?;
    let override_map: HashMap<String, CuratorEngineConfigInput> = overrides
        .iter()
        .cloned()
        .map(|cfg| (cfg.id.clone(), cfg))
        .collect();

    let mut engines: Vec<CuratorEngineInfo> = Vec::with_capacity(BUILTIN_ENGINE_PRESETS.len() + overrides.len());
    let mut builtin_ids: HashSet<&str> = HashSet::new();

    for preset in BUILTIN_ENGINE_PRESETS {
        builtin_ids.insert(preset.id);
        let custom = override_map.get(preset.id);
        let label = custom
            .map(|c| c.label.clone())
            .unwrap_or_else(|| preset.label.to_string());
        let protocol = custom
            .map(|c| c.protocol.clone())
            .unwrap_or_else(|| preset.protocol.to_string());
        let command = custom
            .map(|c| c.command.clone())
            .unwrap_or_else(|| preset.command.to_string());
        let args = custom
            .map(|c| c.args.clone())
            .unwrap_or_else(|| preset.args.iter().map(|s| s.to_string()).collect());
        let env = custom.map(|c| c.env.clone()).unwrap_or_default();
        let model = custom.map(|c| c.model.clone()).unwrap_or_default();
        let cached_models = models_cache.get(preset.id).cloned().unwrap_or_default();
        let available_models = if cached_models.is_empty() {
            default_cli_models(preset.id, &protocol)
        } else {
            cached_models
        };
        let enabled = custom.map(|c| c.enabled).unwrap_or(true);
        let base_note = custom
            .filter(|c| !c.note.trim().is_empty())
            .map(|c| c.note.clone())
            .unwrap_or_else(|| preset.note.to_string());

        let resolved = resolve_engine_binary(&command, preset.extra_home_paths);
        let (binary_path, available, note) = match resolved {
            Some(path) => (path.to_string_lossy().to_string(), enabled, base_note),
            None => (
                String::new(),
                false,
                format!("本机未检测到 `{command}` · {base_note}"),
            ),
        };

        engines.push(CuratorEngineInfo {
            id: preset.id.to_string(),
            label,
            protocol,
            command,
            args,
            env,
            model,
            reasoning_effort: String::new(),
            base_url: custom.map(|c| c.base_url.clone()).unwrap_or_default(),
            api_key: custom.map(|c| c.api_key.clone()).unwrap_or_default(),
            available_models,
            binary_path,
            available,
            enabled,
            preferred: false,
            builtin: true,
            customized: custom.is_some(),
            note,
        });
    }

    // Append user-defined custom engines (ACP / CLI / OpenAI API / Anthropic API)
    for custom in overrides {
        if builtin_ids.contains(custom.id.as_str()) {
            continue;
        }
        let is_http_api =
            custom.protocol == "openai_api" || custom.protocol == "anthropic_api";
        let (binary_path, available, note) = if is_http_api {
            let base = custom.base_url.trim().trim_end_matches('/').to_string();
            let base_note = if custom.note.trim().is_empty() {
                if custom.protocol == "anthropic_api" {
                    "Anthropic 兼容 HTTP API 连接".to_string()
                } else {
                    "OpenAI 兼容 HTTP API 连接".to_string()
                }
            } else {
                custom.note.clone()
            };
            if base.is_empty() {
                (String::new(), false, format!("未配置 API Base URL · {base_note}"))
            } else {
                (base, custom.enabled, base_note)
            }
        } else {
            let resolved = resolve_engine_binary(&custom.command, &[]);
            let base_note = if custom.note.trim().is_empty() {
                format!("自定义引擎（{}）", custom.protocol.to_uppercase())
            } else {
                custom.note.clone()
            };
            match resolved {
                Some(path) => (path.to_string_lossy().to_string(), custom.enabled, base_note),
                None => (
                    String::new(),
                    false,
                    format!("本机未检测到 `{}` · {base_note}", custom.command),
                ),
            }
        };
        let cached_models = models_cache.get(&custom.id).cloned().unwrap_or_default();
        let available_models = if cached_models.is_empty() {
            default_cli_models(&custom.id, &custom.protocol)
        } else {
            cached_models
        };
        engines.push(CuratorEngineInfo {
            id: custom.id,
            label: custom.label,
            protocol: custom.protocol,
            command: custom.command,
            args: custom.args,
            env: custom.env,
            model: custom.model,
            reasoning_effort: String::new(),
            base_url: custom.base_url,
            api_key: custom.api_key,
            available_models,
            binary_path,
            available,
            enabled: custom.enabled,
            preferred: false,
            builtin: false,
            customized: true,
            note,
        });
    }

    // Resolve active preferred/default engine (aligned with AutomationSettings.quality_engine_id)
    let auto_quality_id = store
        .get_automation_settings()
        .map(|s| s.quality_engine_id)
        .unwrap_or_default();
    let effective_default_id = if !auto_quality_id.trim().is_empty() {
        auto_quality_id
    } else {
        saved_default_id
    };
    let mut assigned = false;
    if !effective_default_id.is_empty() {
        if let Some(found) = engines
            .iter_mut()
            .find(|e| e.id.eq_ignore_ascii_case(&effective_default_id) && e.available)
        {
            found.preferred = true;
            assigned = true;
        }
    }
    if !assigned {
        if let Some(first) = engines.iter_mut().find(|e| e.available) {
            first.preferred = true;
        }
    }

    Ok(engines)
}

fn build_http_endpoint(base_url: &str, suffix: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let suf = suffix.trim_start_matches('/');
    if base.ends_with(&format!("/{suf}")) {
        return base.to_string();
    }
    if suf.starts_with("v1/") && base.ends_with("/v1") {
        return format!("{}/{}", base, suf.trim_start_matches("v1/"));
    }
    format!("{base}/{suf}")
}

/// 将上游 API 返回的报错正文整理为可读摘要：优先提取 JSON error.message，若返回 HTML 网关页则剥离标签提取标题。
fn summarize_http_error_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "空响应".to_string();
    }
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            for candidate in [
                val.get("error").and_then(|e| e.get("message")).and_then(|v| v.as_str()),
                val.get("error").and_then(|v| v.as_str()),
                val.get("message").and_then(|v| v.as_str()),
                val.get("detail").and_then(|v| v.as_str()),
            ] {
                if let Some(msg) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
                    return truncate_chars(&msg.split_whitespace().collect::<Vec<_>>().join(" "), 220);
                }
            }
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("<html") || lower.contains("<!doctype") || lower.contains("<title>") {
        if let (Some(start), Some(end)) = (lower.find("<title>"), lower.find("</title>")) {
            let title_start = start + "<title>".len();
            if end > title_start && end <= trimmed.len() {
                let title = trimmed[title_start..end]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !title.is_empty() {
                    return format!("网关返回错误页（{title}）");
                }
            }
        }
        // 剥离 HTML 标签保留纯文本
        let mut plain = String::with_capacity(trimmed.len().min(256));
        let mut in_tag = false;
        for ch in trimmed.chars() {
            match ch {
                '<' => {
                    in_tag = true;
                    plain.push(' ');
                }
                '>' => in_tag = false,
                _ if !in_tag => plain.push(ch),
                _ => {}
            }
        }
        let cleaned = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cleaned.is_empty() {
            return format!("网关返回错误页（{}）", truncate_chars(&cleaned, 120));
        }
        return "上游网关返回 HTML 错误页".to_string();
    }
    truncate_chars(&trimmed.split_whitespace().collect::<Vec<_>>().join(" "), 240)
}

fn run_http_future<F, T>(fut: F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("初始化 HTTP 运行时失败: {e}"))?;
    rt.block_on(fut)
}

fn is_local_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = after_scheme
        .split(&['/', '?', '#'][..])
        .next()
        .unwrap_or("")
        .trim();
    let host_part = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = if let Some(inner) = host_part.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        host_part.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "0.0.0.0")
}

async fn fetch_http_models_list(
    engine: &CuratorEngineInfo,
    timeout: Duration,
) -> Result<Vec<CuratorModelOption>, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
    let base = engine.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("API Base URL 不能为空".to_string());
    }

    let is_anthropic = engine.protocol == "anthropic_api";
    let models_url = if is_anthropic {
        build_http_endpoint(base, "v1/models")
    } else {
        build_http_endpoint(base, "models")
    };

    let mut req = client.get(&models_url);
    if !engine.api_key.trim().is_empty() {
        if is_anthropic {
            req = req
                .header("x-api-key", engine.api_key.trim())
                .header("anthropic-version", "2023-06-01");
        } else {
            req = req.bearer_auth(engine.api_key.trim());
        }
    } else if is_anthropic {
        req = req.header("anthropic-version", "2023-06-01");
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let mut discovered: Vec<CuratorModelOption> = Vec::new();
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                    for item in arr {
                        let id = item
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        if id.is_empty() {
                            continue;
                        }
                        let label = item
                            .get("display_name")
                            .or_else(|| item.get("name"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(id);
                        discovered.push(CuratorModelOption {
                            id: id.to_string(),
                            label: label.to_string(),
                            description: String::new(),
                        });
                    }
                }
            }
            discovered.sort_by(|a, b| a.id.cmp(&b.id));
            discovered.dedup_by(|a, b| a.id == b.id);
            Ok(discovered)
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            Err(format!(
                "GET {models_url} 返回 HTTP {status}: {}",
                summarize_http_error_body(&body)
            ))
        }
        Err(err) => Err(format!("连接 {models_url} 失败: {err}")),
    }
}

async fn fetch_http_models_readonly(
    engine: &CuratorEngineInfo,
) -> Result<Vec<CuratorModelOption>, String> {
    let base = engine.base_url.trim();
    if base.is_empty() {
        return Ok(Vec::new());
    }
    if !is_local_base_url(base) && engine.api_key.trim().is_empty() {
        return Ok(Vec::new());
    }
    fetch_http_models_list(engine, Duration::from_secs(6)).await
}

async fn probe_http_api_engine(
    engine: &CuratorEngineInfo,
    model_override: Option<&str>,
) -> Result<(Vec<CuratorModelOption>, String), String> {
    let mut discovered: Vec<CuratorModelOption> = Vec::new();
    let mut models_ok = false;
    let mut last_err = String::new();

    match fetch_http_models_list(engine, Duration::from_secs(15)).await {
        Ok(models) => {
            models_ok = true;
            discovered = models;
        }
        Err(err) => {
            last_err = err;
        }
    }

    let chosen_model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let m = engine.model.trim();
            if m.is_empty() { None } else { Some(m) }
        });

    // 若针对槽位验活（指定了模型），或 /models 不可用时，发一次真实极简请求验活
    if let Some(m) = chosen_model {
        if !models_ok || model_override.is_some() {
            let _ = invoke_http_api_async(
                engine,
                Some(m),
                "请只回复 JSON：{\"ok\":true}",
                None,
                Duration::from_secs(20),
                None,
            )
            .await?;
            return Ok((discovered, format!("模型 `{m}` 实测连通正常")));
        }
    }

    if models_ok {
        let msg = if discovered.is_empty() {
            "API 连通正常（未返回模型列表，可手填模型 ID）".to_string()
        } else {
            format!("API 连通正常，已拉取 {} 个可用模型", discovered.len())
        };
        Ok((discovered, msg))
    } else {
        Err(last_err)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpStructuredMode {
    ToolCall,
    JsonObject,
    PlainText,
}

async fn invoke_http_api_async(
    engine: &CuratorEngineInfo,
    model_override: Option<&str>,
    prompt: &str,
    schema: Option<&Value>,
    idle_timeout: Duration,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<String, String> {
    let base = engine.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(format!("引擎 `{}` 未配置 API Base URL", engine.label));
    }
    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let m = engine.model.trim();
            if m.is_empty() { None } else { Some(m) }
        })
        .ok_or_else(|| {
            format!(
                "HTTP API 连接 `{}` 尚未指定模型，请在双模型配置中选择或填写模型 ID",
                engine.label
            )
        })?;

    // 不设总墙钟超时，采用 TCP Keepalive + 单次读空闲看门狗，流式/长思考期间有流量即持续存活
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .tcp_keepalive(Duration::from_secs(30))
        .read_timeout(idle_timeout)
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    let is_anthropic = engine.protocol == "anthropic_api";
    let effort = engine.reasoning_effort.trim().to_ascii_lowercase();
    let has_effort = matches!(effort.as_str(), "off" | "low" | "medium" | "high");
    let schema_cloned = schema.cloned();

    let send_once = |mode: HttpStructuredMode, use_reasoning: bool| {
        let client = client.clone();
        let base = base.to_string();
        let api_key = engine.api_key.trim().to_string();
        let model = model.to_string();
        let prompt = prompt.to_string();
        let effort = effort.clone();
        let schema_opt = schema_cloned.clone();
        async move {
            if is_anthropic {
                let url = build_http_endpoint(&base, "v1/messages");
                let mut body = json!({
                    "model": model,
                    "max_tokens": 4096,
                    "system": "你是严谨的工程知识整理助手。若提供了 submit_result 工具，请直接调用 submit_result 提交结果；否则仅输出合法纯 JSON 对象。",
                    "messages": [{ "role": "user", "content": prompt }],
                });
                let mut thinking_enabled = false;
                if use_reasoning {
                    match effort.as_str() {
                        "low" => {
                            body["max_tokens"] = json!(5120);
                            body["thinking"] = json!({ "type": "enabled", "budget_tokens": 1024 });
                            thinking_enabled = true;
                        }
                        "medium" => {
                            body["max_tokens"] = json!(8192);
                            body["thinking"] = json!({ "type": "enabled", "budget_tokens": 4096 });
                            thinking_enabled = true;
                        }
                        "high" => {
                            body["max_tokens"] = json!(12288);
                            body["thinking"] = json!({ "type": "enabled", "budget_tokens": 8192 });
                            thinking_enabled = true;
                        }
                        "off" => {
                            body["thinking"] = json!({ "type": "disabled" });
                        }
                        _ => {}
                    }
                }
                if !thinking_enabled {
                    body["temperature"] = json!(0.1);
                }
                if mode == HttpStructuredMode::ToolCall {
                    if let Some(ref sc) = schema_opt {
                        body["tools"] = json!([{
                            "name": "submit_result",
                            "description": "提交严格满足 input_schema 的结构化 JSON 结果",
                            "input_schema": sc
                        }]);
                        body["tool_choice"] = if thinking_enabled {
                            json!({ "type": "auto" })
                        } else {
                            json!({ "type": "tool", "name": "submit_result" })
                        };
                    }
                }
                let mut req = client
                    .post(&url)
                    .header("anthropic-version", "2023-06-01")
                    .json(&body);
                if !api_key.is_empty() {
                    req = req.header("x-api-key", api_key);
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| (0u16, format!("请求 Anthropic API 失败: {e}")))?;
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err((
                        status.as_u16(),
                        format!("Anthropic API 返回 HTTP {status}: {}", summarize_http_error_body(&text)),
                    ));
                }
                let parsed: Value = serde_json::from_str(&text)
                    .map_err(|e| (500u16, format!("解析 Anthropic 响应 JSON 失败: {e}")))?;
                if let Some(tool_input) = parsed
                    .get("content")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter().find(|item| {
                            item.get("type").and_then(Value::as_str) == Some("tool_use")
                                && item.get("name").and_then(Value::as_str) == Some("submit_result")
                        })
                    })
                    .and_then(|item| item.get("input"))
                    .filter(|inp| inp.is_object())
                {
                    if let Ok(serialized) = serde_json::to_string(tool_input) {
                        if !serialized.trim().is_empty() {
                            return Ok(serialized);
                        }
                    }
                }
                let content = parsed
                    .get("content")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| item.get("text").and_then(|t| t.as_str()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                if content.trim().is_empty() {
                    return Err((500u16, "Anthropic API 返回内容为空".to_string()));
                }
                Ok(content)
            } else {
                let url = build_http_endpoint(&base, "chat/completions");
                let mut body = json!({
                    "model": model,
                    "temperature": 0.1,
                    "messages": [
                        {
                            "role": "system",
                            "content": "你是严谨的工程知识整理助手。必须严格按要求仅输出合法纯 JSON 对象，不要输出额外说明。"
                        },
                        {
                            "role": "user",
                            "content": prompt
                        }
                    ]
                });
                match mode {
                    HttpStructuredMode::ToolCall => {
                        if let Some(ref sc) = schema_opt {
                            body["tools"] = json!([{
                                "type": "function",
                                "function": {
                                    "name": "submit_result",
                                    "description": "提交严格满足 parameters 的结构化 JSON 结果",
                                    "parameters": sc
                                }
                            }]);
                            body["tool_choice"] = if use_reasoning {
                                json!("auto")
                            } else {
                                json!({
                                    "type": "function",
                                    "function": { "name": "submit_result" }
                                })
                            };
                        }
                    }
                    HttpStructuredMode::JsonObject => {
                        body["response_format"] = json!({ "type": "json_object" });
                    }
                    HttpStructuredMode::PlainText => {}
                }
                if use_reasoning {
                    match effort.as_str() {
                        "low" | "medium" | "high" => {
                            body["reasoning_effort"] = json!(effort);
                        }
                        "off" => {
                            body["reasoning_effort"] = json!("none");
                        }
                        _ => {}
                    }
                }
                let mut req = client.post(&url).json(&body);
                if !api_key.is_empty() {
                    req = req.bearer_auth(api_key);
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| (0u16, format!("请求 OpenAI 兼容 API 失败: {e}")))?;
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err((
                        status.as_u16(),
                        format!(
                            "OpenAI 兼容 API 返回 HTTP {status}: {}",
                            summarize_http_error_body(&text)
                        ),
                    ));
                }
                let parsed: Value = serde_json::from_str(&text)
                    .map_err(|e| (500u16, format!("解析 OpenAI 兼容 API 响应 JSON 失败: {e}")))?;
                let message_obj = parsed
                    .get("choices")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|c| c.get("message"));

                if let Some(args_raw) = message_obj
                    .and_then(|m| m.get("tool_calls"))
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|tc| tc.get("function"))
                    .and_then(|f| f.get("arguments"))
                {
                    if let Some(s) = args_raw.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        return Ok(s.to_string());
                    }
                    if args_raw.is_object() {
                        if let Ok(s) = serde_json::to_string(args_raw) {
                            return Ok(s);
                        }
                    }
                }

                let content = message_obj
                    .and_then(|m| m.get("content"))
                    .and_then(|c| {
                        if let Some(s) = c.as_str() {
                            Some(s.to_string())
                        } else if let Some(parts) = c.as_array() {
                            Some(
                                parts
                                    .iter()
                                    .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            )
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                if content.trim().is_empty() {
                    return Err((500u16, "OpenAI 兼容 API 返回内容为空".to_string()));
                }
                Ok(content)
            }
        }
    };

    let run_with_cancel = |mode: HttpStructuredMode, use_reasoning: bool| {
        let cancel_clone = cancel.clone();
        async move {
            if let Some(flag) = cancel_clone {
                let mut fut = Box::pin(send_once(mode, use_reasoning));
                loop {
                    tokio::select! {
                        res = &mut fut => return res,
                        _ = tokio::time::sleep(Duration::from_millis(200)) => {
                            if flag.load(Ordering::SeqCst) {
                                return Err((499u16, "已手动取消本次任务".to_string()));
                            }
                        }
                    }
                }
            } else {
                send_once(mode, use_reasoning).await
            }
        }
    };

    let mut attempts: Vec<(HttpStructuredMode, bool)> = Vec::new();
    let mut push_attempt = |m: HttpStructuredMode, r: bool| {
        if !attempts.contains(&(m, r)) {
            attempts.push((m, r));
        }
    };

    if schema_cloned.is_some() {
        if has_effort {
            push_attempt(HttpStructuredMode::ToolCall, true);
        }
        push_attempt(HttpStructuredMode::ToolCall, false);
        if !is_anthropic {
            push_attempt(HttpStructuredMode::JsonObject, false);
        }
        push_attempt(HttpStructuredMode::PlainText, false);
    } else if !is_anthropic {
        if has_effort {
            push_attempt(HttpStructuredMode::JsonObject, true);
        }
        push_attempt(HttpStructuredMode::JsonObject, false);
        push_attempt(HttpStructuredMode::PlainText, false);
    } else {
        if has_effort {
            push_attempt(HttpStructuredMode::PlainText, true);
        }
        push_attempt(HttpStructuredMode::PlainText, false);
    }

    let mut last_err = String::new();
    for (idx, (mode, use_reasoning)) in attempts.iter().copied().enumerate() {
        match run_with_cancel(mode, use_reasoning).await {
            Ok(content) => return Ok(content),
            Err((code, msg)) => {
                let can_degrade =
                    idx + 1 < attempts.len() && matches!(code, 400 | 404 | 422 | 501);
                if !can_degrade {
                    return Err(msg);
                }
                last_err = msg;
            }
        }
    }
    Err(last_err)
}

pub fn discover_curator_engine_models(
    data_dir: PathBuf,
    engine_id: &str,
) -> Result<Vec<CuratorModelOption>, String> {
    let store = SevoStore::open(data_dir.clone())?;
    let engines = list_curator_engines(&store)?;
    let target = engines
        .into_iter()
        .find(|e| e.id.eq_ignore_ascii_case(engine_id.trim()))
        .ok_or_else(|| format!("未找到模型连接: {engine_id}"))?;

    if !target.enabled {
        return Ok(Vec::new());
    }

    if target.protocol == "acp" && !target.binary_path.trim().is_empty() {
        let bin_path = PathBuf::from(&target.binary_path);
        let temp_dir = data_dir
            .join("temp")
            .join(format!("acp-discover-{}", Local::now().timestamp_millis()));
        fs::create_dir_all(&temp_dir).map_err(|e| format!("创建探测目录失败: {e}"))?;
        let _guard = TempDirGuard {
            path: temp_dir.clone(),
        };
        let extra_dirs = unix_common_bin_dirs();
        let info = acp::probe_acp_handshake(
            &bin_path,
            &target.args,
            &target.env,
            &temp_dir,
            &extra_dirs,
            Duration::from_secs(8),
        )?;
        if !info.available_models.is_empty() {
            let _ = store.save_curator_engine_models_cache(&target.id, &info.available_models);
        }
        return Ok(info.available_models);
    }

    if (target.protocol == "openai_api" || target.protocol == "anthropic_api")
        && !target.base_url.trim().is_empty()
    {
        let models = run_http_future(fetch_http_models_readonly(&target))?;
        if !models.is_empty() {
            let _ = store.save_curator_engine_models_cache(&target.id, &models);
        }
        return Ok(models);
    }

    Ok(target.available_models)
}

pub fn test_curator_engine(
    data_dir: PathBuf,
    engine_id: &str,
) -> Result<CuratorEngineTestResult, String> {
    test_curator_engine_with_model(data_dir, engine_id, None)
}

pub fn test_model_slot(data_dir: PathBuf, role: &str) -> Result<CuratorEngineTestResult, String> {
    let store = SevoStore::open(data_dir.clone())?;
    let chosen = match role.trim() {
        "fast" => resolve_fast_engine(&store)?,
        _ => resolve_quality_engine(&store, None)?,
    };
    let model_override = if chosen.model.trim().is_empty() {
        None
    } else {
        Some(chosen.model.as_str())
    };
    test_curator_engine_with_model(data_dir, &chosen.id, model_override)
}

fn test_curator_engine_with_model(
    data_dir: PathBuf,
    engine_id: &str,
    model_override: Option<&str>,
) -> Result<CuratorEngineTestResult, String> {
    let store = SevoStore::open(data_dir.clone())?;
    let engines = list_curator_engines(&store)?;
    let target = engines
        .into_iter()
        .find(|e| e.id.eq_ignore_ascii_case(engine_id.trim()))
        .ok_or_else(|| format!("未找到模型连接: {engine_id}"))?;

    let start = Instant::now();
    if target.protocol == "openai_api" || target.protocol == "anthropic_api" {
        return match run_http_future(probe_http_api_engine(&target, model_override)) {
            Ok((models, msg)) => {
                if !models.is_empty() {
                    let _ = store.save_curator_engine_models_cache(&target.id, &models);
                }
                let latency_ms = start.elapsed().as_millis() as u64;
                let active_model = model_override
                    .map(str::to_string)
                    .unwrap_or_else(|| target.model.clone());
                Ok(CuratorEngineTestResult {
                    engine_id: target.id,
                    ok: true,
                    protocol: target.protocol,
                    binary_path: target.base_url,
                    agent_name: target.label,
                    agent_version: "HTTP API".to_string(),
                    current_model: active_model,
                    available_models: models,
                    latency_ms,
                    message: format!("{msg}（{latency_ms}ms）"),
                })
            }
            Err(err) => Ok(CuratorEngineTestResult {
                engine_id: target.id,
                ok: false,
                protocol: target.protocol,
                binary_path: target.base_url,
                agent_name: target.label,
                agent_version: String::new(),
                current_model: String::new(),
                available_models: Vec::new(),
                latency_ms: start.elapsed().as_millis() as u64,
                message: err,
            }),
        };
    }

    if target.binary_path.trim().is_empty() {
        return Ok(CuratorEngineTestResult {
            engine_id: target.id,
            ok: false,
            protocol: target.protocol,
            binary_path: String::new(),
            agent_name: String::new(),
            agent_version: String::new(),
            current_model: String::new(),
            available_models: Vec::new(),
            latency_ms: start.elapsed().as_millis() as u64,
            message: format!("未在本机 PATH 或常见路径中找到可执行文件 `{}`", target.command),
        });
    }

    let bin_path = PathBuf::from(&target.binary_path);
    if target.protocol == "acp" {
        let temp_dir = data_dir
            .join("temp")
            .join(format!("acp-probe-{}", Local::now().timestamp_millis()));
        fs::create_dir_all(&temp_dir).map_err(|e| format!("创建探测目录失败: {e}"))?;
        let _guard = TempDirGuard {
            path: temp_dir.clone(),
        };
        let extra_dirs = unix_common_bin_dirs();
        match acp::probe_acp_handshake(
            &bin_path,
            &target.args,
            &target.env,
            &temp_dir,
            &extra_dirs,
            Duration::from_secs(ACP_HANDSHAKE_TIMEOUT_SECS),
        ) {
            Ok(info) => {
                if !info.available_models.is_empty() {
                    let _ = store.save_curator_engine_models_cache(&target.id, &info.available_models);
                }
                let latency_ms = start.elapsed().as_millis() as u64;
                let name = if info.agent_name.is_empty() {
                    target.label.clone()
                } else {
                    info.agent_name.clone()
                };
                let ver_text = if info.agent_version.is_empty() {
                    String::new()
                } else {
                    format!(" v{}", info.agent_version)
                };
                let models_hint = if !info.available_models.is_empty() {
                    format!("，已探测 {} 个模型", info.available_models.len())
                } else {
                    String::new()
                };
                Ok(CuratorEngineTestResult {
                    engine_id: target.id,
                    ok: true,
                    protocol: target.protocol,
                    binary_path: target.binary_path,
                    agent_name: name.clone(),
                    agent_version: info.agent_version,
                    current_model: info.current_model,
                    available_models: info.available_models,
                    latency_ms,
                    message: format!(
                        "ACP v{} 握手成功（{name}{ver_text}{models_hint}，{latency_ms}ms）",
                        info.protocol_version
                    ),
                })
            }
            Err(err) => Ok(CuratorEngineTestResult {
                engine_id: target.id,
                ok: false,
                protocol: target.protocol,
                binary_path: target.binary_path,
                agent_name: String::new(),
                agent_version: String::new(),
                current_model: String::new(),
                available_models: Vec::new(),
                latency_ms: start.elapsed().as_millis() as u64,
                message: err,
            }),
        }
    } else {
        match probe_binary_version(&bin_path, &target.env) {
            Some(ver) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                Ok(CuratorEngineTestResult {
                    engine_id: target.id,
                    ok: true,
                    protocol: target.protocol,
                    binary_path: target.binary_path,
                    agent_name: target.label,
                    agent_version: ver.clone(),
                    current_model: String::new(),
                    available_models: Vec::new(),
                    latency_ms,
                    message: format!("CLI 探测通过（{ver}，{latency_ms}ms）"),
                })
            }
            None => Ok(CuratorEngineTestResult {
                engine_id: target.id,
                ok: false,
                protocol: target.protocol,
                binary_path: target.binary_path.clone(),
                agent_name: String::new(),
                agent_version: String::new(),
                current_model: String::new(),
                available_models: Vec::new(),
                latency_ms: start.elapsed().as_millis() as u64,
                message: format!("执行 `{} --version` 未通过或超时", target.binary_path),
            }),
        }
    }
}

pub(crate) fn normalize_whole_note_merge_fields(
    store: &SevoStore,
    kind: &str,
    note_id: &str,
    raw_before: &str,
    raw_after: &str,
) -> (String, String) {
    let mut before_text = raw_before.to_string();
    let mut after_text = raw_after.trim().to_string();
    let clean_nid = note_id.trim();
    if clean_nid.is_empty() {
        return (before_text, after_text);
    }
    let Ok(existing) = store.read_note(clean_nid) else {
        return (before_text, after_text);
    };

    if kind == "清理" {
        if after_text.is_empty() {
            before_text = existing.content;
            after_text.clear();
        } else if before_text.trim().is_empty() || !existing.content.contains(&before_text) {
            before_text = existing.content;
        }
    } else if kind == "修正"
        && (before_text.trim().is_empty()
            || !existing.content.contains(&before_text)
            || after_text.trim_start().starts_with("# "))
    {
        before_text = existing.content;
    }

    (before_text, after_text)
}

pub fn build_curator_json_schema() -> Value {
    json!({
        "type": "object",
        "required": ["actions"],
        "additionalProperties": false,
        "properties": {
            "actions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": [
                        "decision",
                        "source_clue_ids",
                        "reason",
                        "kind",
                        "project",
                        "title",
                        "scene",
                        "target_note_id",
                        "target_slug",
                        "before_text",
                        "after_text",
                        "trigger_hint"
                    ],
                    "additionalProperties": false,
                    "properties": {
                        "decision": {
                            "type": "string",
                            "enum": ["propose", "dismiss"]
                        },
                        "source_clue_ids": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "reason": { "type": "string" },
                        "kind": {
                            "type": "string",
                            "enum": ["修正", "新增", "清理", "不适用"]
                        },
                        "project": { "type": "string" },
                        "title": { "type": "string" },
                        "scene": { "type": "string" },
                        "target_note_id": { "type": "string" },
                        "target_slug": { "type": "string" },
                        "before_text": { "type": "string" },
                        "after_text": { "type": "string" },
                        "trigger_hint": { "type": "string" },
                        "summary_points": {
                            "type": "array",
                            "items": { "type": "string" }
                        }
                    }
                }
            }
        }
    })
}

fn collect_curator_context_notes(
    store: &SevoStore,
    batch: &[Clue],
) -> (
    Vec<(String, String, String, String)>, // existing_notes: (id, project, title, content)
    Vec<(String, String, String, String)>, // other_note_catalog: (id, project, title, trigger_hint)
    HashSet<String>,                       // valid_note_ids
) {
    const MAX_FULL_NOTES: usize = 14;
    const BACKFILL_TARGET_IF_UNDER_10: usize = 12;

    let mut target_projects: Vec<String> = Vec::new();
    for clue in batch {
        let p = clue.project.trim();
        if !p.is_empty() && !target_projects.iter().any(|x| x == p) {
            target_projects.push(p.to_string());
        }
    }
    if !target_projects.iter().any(|x| x == "通用") {
        target_projects.push("通用".to_string());
    }

    let mut valid_note_ids: HashSet<String> = HashSet::new();
    let mut seen_summary_ids: HashSet<String> = HashSet::new();
    let mut summaries_by_project: Vec<Vec<crate::models::NoteSummary>> = Vec::new();
    let mut all_summaries: Vec<crate::models::NoteSummary> = Vec::new();

    for proj in &target_projects {
        if let Ok(list) = store.search_notes(None, Some("personal"), Some(proj)) {
            let mut proj_list = Vec::new();
            for s in list {
                valid_note_ids.insert(s.id.clone());
                if seen_summary_ids.insert(s.id.clone()) {
                    all_summaries.push(s.clone());
                    proj_list.push(s);
                }
            }
            if !proj_list.is_empty() {
                summaries_by_project.push(proj_list);
            }
        }
    }

    let mut selected_ids: HashSet<String> = HashSet::new();
    let mut existing_notes: Vec<(String, String, String, String)> = Vec::new();

    fn try_add_full(
        store: &SevoStore,
        note_id: &str,
        max_full: usize,
        selected_ids: &mut HashSet<String>,
        valid_note_ids: &mut HashSet<String>,
        existing_notes: &mut Vec<(String, String, String, String)>,
    ) {
        let clean_id = note_id.trim();
        if clean_id.is_empty()
            || existing_notes.len() >= max_full
            || selected_ids.contains(clean_id)
        {
            return;
        }
        if let Ok(detail) = store.read_note(clean_id) {
            if detail.scope == "personal" {
                selected_ids.insert(detail.id.clone());
                valid_note_ids.insert(detail.id.clone());
                existing_notes.push((detail.id, detail.project, detail.title, detail.content));
            }
        }
    }

    // a) Priority 1: notes explicitly linked by triage (`related_note_id`)
    for clue in batch {
        if !clue.related_note_id.trim().is_empty() {
            try_add_full(
                store,
                &clue.related_note_id,
                MAX_FULL_NOTES,
                &mut selected_ids,
                &mut valid_note_ids,
                &mut existing_notes,
            );
        }
    }

    // b) Priority 2: FTS5 dynamic recall per clue (track_hits = false so curator never inflates hit_count)
    for clue in batch {
        if existing_notes.len() >= MAX_FULL_NOTES {
            break;
        }
        let query = format!("{} {} {}", clue.title, clue.summary, clue.anchors.join(" "));
        if let Ok(recalled) = store.recall_memories(
            &query,
            Some(&clue.project),
            clue.project_path.as_deref(),
            Some("personal"),
            4,
            false,
        ) {
            for item in recalled.items {
                try_add_full(
                    store,
                    &item.id,
                    MAX_FULL_NOTES,
                    &mut selected_ids,
                    &mut valid_note_ids,
                    &mut existing_notes,
                );
            }
        }
    }

    // c) Priority 3: if < 10 full notes, round-robin backfill by recency up to 12..14
    if existing_notes.len() < 10 && !summaries_by_project.is_empty() {
        let max_len = summaries_by_project
            .iter()
            .map(|v| v.len())
            .max()
            .unwrap_or(0);
        'outer: for idx in 0..max_len {
            for proj_list in &summaries_by_project {
                if existing_notes.len() >= BACKFILL_TARGET_IF_UNDER_10 {
                    break 'outer;
                }
                if let Some(s) = proj_list.get(idx) {
                    try_add_full(
                        store,
                        &s.id,
                        BACKFILL_TARGET_IF_UNDER_10,
                        &mut selected_ids,
                        &mut valid_note_ids,
                        &mut existing_notes,
                    );
                }
            }
        }
    }

    let mut other_note_catalog: Vec<(String, String, String, String)> = Vec::new();
    for s in all_summaries {
        if !selected_ids.contains(&s.id) {
            other_note_catalog.push((s.id, s.project, s.title, s.trigger_hint));
        }
    }

    (existing_notes, other_note_catalog, valid_note_ids)
}

const AGENT_DOC_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".worktrees",
];

fn scan_repo_agent_docs(repo_root: &Path, max_files: usize) -> Vec<(String, String)> {
    if !repo_root.is_dir() || max_files == 0 {
        return Vec::new();
    }
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> = std::collections::VecDeque::new();
    queue.push_back((repo_root.to_path_buf(), 0));
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<(String, String)> = Vec::new();

    while let Some((dir, depth)) = queue.pop_front() {
        if out.len() >= max_files {
            break;
        }
        let canon_dir = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited_dirs.insert(canon_dir) {
            continue;
        }

        for doc_name in ["AGENTS.md", "CLAUDE.md"] {
            if out.len() >= max_files {
                break;
            }
            let doc_path = dir.join(doc_name);
            if doc_path.is_file() {
                if let Ok(bytes) = fs::read(&doc_path) {
                    if !bytes.is_empty() && bytes.len() <= 128 * 1024 {
                        let rel = doc_path
                            .strip_prefix(repo_root)
                            .unwrap_or(&doc_path)
                            .to_string_lossy()
                            .replace('\\', "/");
                        out.push((rel, String::from_utf8_lossy(&bytes).into_owned()));
                    }
                }
            }
        }

        if depth >= 3 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|entry| {
                let p = entry.path();
                if !p.is_dir() {
                    return None;
                }
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if AGENT_DOC_SKIP_DIRS.contains(&name.as_str()) || name.ends_with(".worktrees") {
                    return None;
                }
                Some(p)
            })
            .collect();
        subdirs.sort();
        for sub in subdirs {
            queue.push_back((sub, depth + 1));
        }
    }

    out
}

fn summarize_agent_doc_markdown(content: &str, max_chars: usize) -> (String, String) {
    let mut title = String::new();
    let mut bullets: Vec<String> = Vec::new();
    let mut in_fence = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.starts_with("<!--") {
            continue;
        }
        if title.is_empty() {
            if let Some(h1) = trimmed.strip_prefix("# ") {
                title = h1.trim().to_string();
                continue;
            }
            title = trimmed.trim_start_matches('#').trim().to_string();
            continue;
        }
        if trimmed.starts_with("## ") || trimmed.starts_with("### ") {
            let heading = trimmed.trim_start_matches('#').trim();
            if !heading.is_empty() {
                bullets.push(heading.to_string());
            }
        } else if let Some(b) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let clean = b.trim();
            if !clean.is_empty() {
                bullets.push(truncate_chars(clean, 80));
            }
        } else if bullets.len() < 4 {
            bullets.push(truncate_chars(trimmed, 80));
        }
        if bullets.len() >= 8 {
            break;
        }
    }

    let summary = truncate_chars(&bullets.join("；"), max_chars);
    (truncate_chars(&title, 60), summary)
}

pub(crate) fn collect_repo_agent_docs_digest(
    store: &SevoStore,
    projects: &[String],
    max_chars: usize,
) -> String {
    if max_chars == 0 || projects.is_empty() {
        return String::new();
    }
    let target_projects: Vec<String> = projects
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "通用")
        .collect();
    if target_projects.is_empty() {
        return String::new();
    }

    let Ok(mappings) = store.list_project_mappings() else {
        return String::new();
    };
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut total_files = 0usize;
    const MAX_FILES_TOTAL: usize = 14;

    for group in mappings {
        if !target_projects.iter().any(|p| p == &group.project) {
            continue;
        }
        for p in group.paths {
            if total_files >= MAX_FILES_TOTAL {
                break;
            }
            if !p.exists {
                continue;
            }
            let root = PathBuf::from(&p.dir_path);
            let canon = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if !seen_roots.insert(canon) {
                continue;
            }
            let docs = scan_repo_agent_docs(&root, MAX_FILES_TOTAL - total_files);
            for (rel_path, content) in docs {
                total_files += 1;
                let (title, summary) = summarize_agent_doc_markdown(&content, 200);
                let title_part = if title.is_empty() {
                    String::new()
                } else {
                    format!(" ({title})")
                };
                if summary.is_empty() {
                    lines.push(format!("- [{}] `{rel_path}`{title_part}", group.project));
                } else {
                    lines.push(format!(
                        "- [{}] `{rel_path}`{title_part}: {summary}",
                        group.project
                    ));
                }
                if total_files >= MAX_FILES_TOTAL {
                    break;
                }
            }
        }
    }

    if lines.is_empty() {
        String::new()
    } else {
        truncate_chars(&lines.join("\n"), max_chars)
    }
}

pub(crate) fn collect_managed_skills_digest(data_dir: &Path, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let summaries = skill_hub::list_managed_skill_summaries(data_dir);
    if summaries.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = summaries
        .into_iter()
        .map(|(slug, name, desc)| {
            let clean_desc = truncate_chars(desc.trim(), 120);
            if clean_desc.is_empty() {
                format!("- `{slug}` · {name}")
            } else {
                format!("- `{slug}` · {name}: {clean_desc}")
            }
        })
        .collect();
    truncate_chars(&lines.join("\n"), max_chars)
}

#[allow(dead_code)]
fn build_curator_prompt(
    clues: &[Clue],
    habits: &[Habit],
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
    dismissal_feedback: &[DismissalFeedbackItem],
) -> String {
    build_curator_prompt_with_rsi_feedback(
        clues,
        habits,
        existing_notes,
        other_note_catalog,
        dismissal_feedback,
        &[],
    )
}

fn build_curator_prompt_with_rsi_feedback(
    clues: &[Clue],
    habits: &[Habit],
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
) -> String {
    build_curator_prompt_with_context(
        clues,
        habits,
        existing_notes,
        other_note_catalog,
        dismissal_feedback,
        dismissed_rsi_pairs,
        "",
        "",
    )
}

#[allow(clippy::too_many_arguments)]
fn build_curator_prompt_with_context(
    clues: &[Clue],
    habits: &[Habit],
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
    repo_docs_digest: &str,
    managed_skills_digest: &str,
) -> String {
    let mut prompt = String::with_capacity(8192);
    prompt.push_str(&format!("<!-- {INTERNAL_RUN_MARKER} -->\n"));
    prompt.push_str("你是 Sevo 知识库总编。请严格审阅下方待提炼的原始线索，仅输出符合 JSON Schema 的纯 JSON 对象，不要输出任何额外解释。\n\n");
    prompt.push_str("## 审编规则（四态整篇归并：ADD | UPDATE | DELETE | NOOP）\n");
    prompt.push_str("1. **NOOP（`decision: \"dismiss\"`）**：已被现有笔记覆盖、或属于已随代码修毕的一次性局部业务 Bug、特定战局坐标/Tick/测试通过率快照（如 `24/26 通过`）、未验证完毕的猜测、过程态播报与空洞复述报错，必须果断 `decision: \"dismiss\"`！凡仅复述当前仓库函数签名、结构体字段、目录树或配置默认值（读代码即知且无隐蔽陷阱），以及可由编译器、类型检查或单测直接拦截且不涉跨会话外部环境陷阱的局部规则，也一律 `decision: \"dismiss\"`。**凡已被绑定仓库 `AGENTS.md / CLAUDE.md` 或本机已托管 `Skill` 明确涵盖的模块职责、流程或规范，一律判 `decision: \"dismiss\"`（修订已有笔记时同步删去已被仓库文档覆盖的重复段落），严禁把仓库自带文档重复抄入笔记库。**若目标旧笔记已涵盖该核心规则或机制结论，本次线索仅是同义复述、另一处常规命中或无关大局的边角细节补充（既未推翻旧结论，也未暴露会导致踩坑的关键漏步），必须果断判 `decision: \"dismiss\"` 静默归档，严禁为凑字数反复微调重写已有笔记！`dismiss` 时 `kind` 填 `\"不适用\"`，其余提案字段（含 `trigger_hint`）留空字符串 `\"\"`，并在 `reason` 中简述丢弃原因。\n");
    prompt.push_str("2. **严禁错归 `通用`**：凡涉及特定项目仓库、特定业务模块（如 Screeps 房间/孵化/市场、特定 iOS 页面或专有组件等）的经验，必须归入对应项目名，严禁塞进 `\"通用\"`；`\"通用\"` 仅限跨任何同技术栈项目都成立的纯工具/语言/协作规范。\n");
    prompt.push_str("3. **ADD（`decision: \"propose\"`, `kind: \"新增\"`）**：仅在下方全文与目录中**完全没有**同主题笔记时新建；`target_note_id` 与 `before_text` 均传 `\"\"`，`after_text` 输出精炼高密度 Markdown（含 `# 标题`，≤450 字），`trigger_hint` 用一句简短的话（≤38 字）概括适用场景。\n");
    prompt.push_str("4. **UPDATE（`decision: \"propose\"`, `kind: \"修正\"`）— 整篇归并，禁止手抄子串**：命中已有同主题笔记时指定 `target_note_id`，**不要再摘抄局部片段填 `before_text`（`before_text` 统一传 `\"\"`）**，直接在 `after_text` 中输出将新知识融入原笔记、合并重复项、删去过时语句后的**整篇完整新版 Markdown（含 `# 标题`，总长 ≤550 字）**，并给出概括**整篇笔记**适用场景的 `trigger_hint`（≤38 字）。修订已有中文笔记时，未涉变更的段落尽量保持原表述，避免制造冗余改动对比；遇到复发坑点或规则修订时，保持整篇精炼高密度，优先点明根因边界而非叠加感叹号、重复警告或长篇叮嘱。\n");
    prompt.push_str("5. **DELETE（`decision: \"propose\"`, `kind: \"清理\"`）**：当新事实证明某篇旧笔记已完全过时、错误或已被新机制彻底取代应当移除时，指定 `target_note_id`，`before_text` 传 `\"\"`，`after_text` 传 `\"\"`，生成整篇清理归档提案！\n");
    prompt.push_str("6. **Note → Skill 升维提示**：若某篇规范包含明确可执行命令或多步核查清单且适合跨会话固定执行，可在 `scene` 中简要注明“可考虑进一步提炼为工作流 Skill”。\n");
    prompt.push_str("7. 严守用户整理习惯：结论先行、保留真实源码路径/字段名/日志索引；每条待处理线索 ID 必须恰好归入某一条 `propose` 或 `dismiss` 动作的 `source_clue_ids` 中。\n");
    prompt.push_str("8. 对照下方「用户近期忽略记录」与「用户标记无关对照对」：若线索命中同类噪音则直接 `dismiss`；被用户标记无关的对照对严禁再强行关联。\n");
    prompt.push_str("9. **改动要点（`summary_points`）**：每条 `propose` 动作均应附带 2~3 条简明中文 `summary_points`（每条 ≤40 字），直接点明新增、修订或删除的核心内容（`dismiss` 时传 `[]`）。\n\n");

    prompt.push_str("## 用户整理习惯 (Habits)\n");
    if habits.is_empty() {
        prompt.push_str("- （暂无自定义习惯，默认保持简洁、结论先行、附带源码或日志锚点）\n");
    } else {
        for h in habits {
            prompt.push_str(&format!("- {}\n", h.rule_text));
        }
    }

    if !dismissal_feedback.is_empty() {
        prompt.push_str("\n## 用户近期忽略记录（同类内容请勿再提议案）\n");
        for item in dismissal_feedback {
            let summary_part = if item.summary.trim().is_empty() {
                String::new()
            } else {
                format!(" — {}", truncate_chars(item.summary.trim(), 60))
            };
            prompt.push_str(&format!(
                "- [{}·{}] {}{}\n",
                item.project,
                item.kind,
                item.title,
                summary_part
            ));
        }
    }

    if !dismissed_rsi_pairs.is_empty() {
        prompt.push_str("\n## 用户标记无关对照对（禁止再将对应线索强行归并到这些笔记）\n");
        for pair in dismissed_rsi_pairs {
            prompt.push_str(&format!("- `{pair}`\n"));
        }
    }

    if !repo_docs_digest.trim().is_empty() {
        prompt.push_str("\n## 绑定仓库 AGENTS.md / CLAUDE.md 摘要（已被仓库文档涵盖的内容必须判 dismiss，禁止重复入库）\n");
        prompt.push_str(repo_docs_digest.trim());
        prompt.push('\n');
    }

    if !managed_skills_digest.trim().is_empty() {
        prompt.push_str("\n## 本机已托管工作流 Skills 摘要（已被 Skill 涵盖的流程请勿重复新建笔记）\n");
        prompt.push_str(managed_skills_digest.trim());
        prompt.push('\n');
    }

    prompt.push_str("\n## 相关项目现有个人笔记全文 (Existing Notes)\n");
    if existing_notes.is_empty() {
        prompt.push_str("- （相关项目暂无已有个人笔记，可按需使用 kind=\"新增\" 创建新笔记）\n");
    } else {
        for (id, project, title, snippet) in existing_notes {
            prompt.push_str(&format!(
                "### [{project}] {title} (note_id: `{id}`)\n```\n{}\n```\n",
                truncate_chars(snippet, 1200)
            ));
        }
    }

    if !other_note_catalog.is_empty() {
        prompt.push_str("\n## 同项目与通用其余已有笔记目录（防重复新建；命中同主题请用 kind=\"修正\" 关联对应 note_id）\n");
        for (id, project, title, trigger_hint) in other_note_catalog {
            prompt.push_str(&format!(
                "- [{project}] {title} (note_id: `{id}`) — {}\n",
                truncate_chars(trigger_hint.trim(), 60)
            ));
        }
    }

    prompt.push_str("\n## 待提炼原始线索 (Pending Clues)\n");
    for clue in clues {
        let anchors_str = if clue.anchors.is_empty() {
            "无".to_string()
        } else {
            clue.anchors.join(", ")
        };
        let related_line = if !clue.related_note_id.trim().is_empty() {
            format!("  - 快模型初筛关联已有笔记: `{}`\n", clue.related_note_id.trim())
        } else {
            String::new()
        };
        prompt.push_str(&format!(
            "- **clue_id**: `{}`\n  - 来源: `{}` | 信号: `{}` | 项目: `{}`\n{}  - 标题: {}\n  - 摘要: {}\n  - 锚点: {}\n  - 摘录:\n```\n{}\n```\n",
            clue.id,
            clue.source,
            clue.signal_kind,
            clue.project,
            related_line,
            clue.title,
            clue.summary,
            anchors_str,
            truncate_chars(&clue.snippet, 800),
        ));
    }

    prompt
}

fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|i| &rest[i + 1..])
            .unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            return after_lang[..end].trim();
        }
    }
    trimmed
}

fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let clean = strip_code_fences(raw);
    let start = clean.find('{')?;
    let end = clean.rfind('}')?;
    if end >= start {
        Some(&clean[start..=end])
    } else {
        None
    }
}

pub(crate) fn parse_curator_output(raw: &str) -> Result<CuratorOutput, String> {
    let trimmed = strip_code_fences(raw);

    // 1. Direct parse
    if let Ok(parsed) = serde_json::from_str::<CuratorOutput>(trimmed) {
        if raw.contains("\"actions\"") {
            return Ok(parsed);
        }
    }

    // 2. Parse as generic JSON value and unwrap common CLI envelopes (agy/claude/codex)
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.get("actions").is_some() {
            if let Ok(parsed) = serde_json::from_value::<CuratorOutput>(val.clone()) {
                return Ok(parsed);
            }
        }
        for key in [
            "structured_output",
            "result",
            "response",
            "output",
            "text",
            "content",
            "message",
        ] {
            if let Some(inner) = val.get(key) {
                if inner.is_object() && inner.get("actions").is_some() {
                    if let Ok(parsed) = serde_json::from_value::<CuratorOutput>(inner.clone()) {
                        return Ok(parsed);
                    }
                }
                if let Some(inner_str) = inner.as_str() {
                    if let Ok(parsed) = parse_curator_output(inner_str) {
                        return Ok(parsed);
                    }
                }
            }
        }
    }

    // 3. Fallback: extract outermost {...} block from mixed stdout logs
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_curator_output(slice) {
                return Ok(parsed);
            }
        }
    }

    Err("未能从本机 CLI 输出中解析出合法的 JSON 审编结果".to_string())
}

fn save_editor_error_log(data_dir: &Path, engine: &str, detail: &str) {
    let log_dir = data_dir.join("logs");
    if fs::create_dir_all(&log_dir).is_ok() {
        let log_path = log_dir.join("editor_last_error.txt");
        let content = format!(
            "[{}] engine={engine}\n{detail}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S")
        );
        let _ = fs::write(log_path, content);
    }
}

fn invoke_curator_cli(
    engine: &CuratorEngineInfo,
    workdir: &Path,
    schema_path: &Path,
    schema_compact: &str,
    prompt: &str,
    on_chunk: Option<StreamChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<(String, String), String> {
    let idle_timeout = Duration::from_secs(SILENT_DEADLOCK_WATCHDOG_SECS);
    let bin_path = Path::new(&engine.binary_path);

    match engine.protocol.as_str() {
        "openai_api" | "anthropic_api" => {
            let schema_val: Option<Value> = serde_json::from_str(schema_compact).ok();
            let api_prompt = format!(
                "{prompt}\n\n## 结构化结果提交要求\n若当前环境提供了 `submit_result` 工具，请直接调用 `submit_result` 提交严格满足 Schema 的结果；否则直接输出满足以下 JSON Schema 的纯 JSON 对象，不要包含额外解释或 Markdown 围栏：\n```json\n{schema_compact}\n```\n"
            );
            let content = run_http_future(invoke_http_api_async(
                engine,
                None,
                &api_prompt,
                schema_val.as_ref(),
                idle_timeout,
                cancel,
            ))?;
            if let Some(cb) = on_chunk {
                cb(&content);
            }
            Ok((content, String::new()))
        }
        "acp" => {
            let (mcp_bin, mcp_found) = crate::agent_hub::resolve_sevo_mcp_binary();
            let acp_out_path = workdir.join("acp_structured_output.json");
            let structured_sink = if mcp_found && mcp_bin.is_file() {
                Some(acp::AcpStructuredSink {
                    mcp_binary: &mcp_bin,
                    schema_path,
                    output_path: &acp_out_path,
                })
            } else {
                None
            };

            let acp_prompt = if structured_sink.is_some() {
                format!(
                    "{prompt}\n\n## 结构化结果提交协议（重要）\n请直接调用 MCP 工具 `submit_result`（服务名 `sevo_submit`）提交严格满足 Schema 的结果；若工具提示字段校验失败请修正后重调，提交成功后直接简短结束，严禁调用其他文件读写或命令执行工具。若无法调用该工具，再退回直接输出满足以下 JSON Schema 的单个纯 JSON 对象：\n```json\n{schema_compact}\n```\n"
                )
            } else {
                format!(
                    "{prompt}\n\n## 严格输出格式（JSON Schema）\n请直接输出严格满足以下 JSON Schema 的单个纯 JSON 对象，不要调用任何工具，也不要输出额外解释或 Markdown 围栏：\n```json\n{schema_compact}\n```\n"
                )
            };
            let extra_dirs = unix_common_bin_dirs();
            let selected_model = {
                let m = engine.model.trim();
                if m.is_empty() { None } else { Some(m) }
            };
            acp::run_acp_prompt(
                bin_path,
                &engine.args,
                &engine.env,
                workdir,
                &extra_dirs,
                selected_model,
                &acp_prompt,
                structured_sink,
                idle_timeout,
                on_chunk.as_deref(),
                cancel.as_deref(),
            )
        }
        "cli_agy" => {
            let mut cmd = Command::new(bin_path);
            cmd.current_dir(workdir)
                .arg("--print")
                .arg("--input-format")
                .arg("text")
                .arg("--output-format")
                .arg("json")
                .arg("--json-schema")
                .arg(schema_path)
                .arg("--disable-slash-commands")
                .arg("--sandbox")
                .arg("--print-timeout")
                .arg("0s");
            let has_model_arg = engine.args.iter().any(|a| a == "--model" || a == "-m");
            if !engine.model.trim().is_empty() && !has_model_arg {
                cmd.arg("--model").arg(engine.model.trim());
            }
            for arg in &engine.args {
                cmd.arg(arg);
            }

            let (code, stdout, stderr) = run_command_with_timeout(
                cmd,
                &engine.env,
                Some(prompt.as_bytes()),
                idle_timeout,
                on_chunk.clone(),
                cancel.clone(),
            )?;
            if code != 0 && stdout.trim().is_empty() {
                return Err(format!("agy 执行失败 (exit {code}): {}", truncate_chars(&stderr, 400)));
            }
            Ok((stdout, stderr))
        }
        "cli_codex" => {
            let out_path = workdir.join("curator_output.json");
            let is_cmd_shim = bin_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
                .unwrap_or(false);

            let mut cmd = if cfg!(windows) && is_cmd_shim {
                let mut c = Command::new("cmd.exe");
                c.arg("/C").arg(bin_path);
                c
            } else {
                Command::new(bin_path)
            };

            cmd.current_dir(workdir)
                .arg("exec")
                .arg("-C")
                .arg(workdir)
                .arg("-s")
                .arg("read-only")
                .arg("--ephemeral")
                .arg("--skip-git-repo-check")
                .arg("--color")
                .arg("never")
                .arg("--output-schema")
                .arg(schema_path)
                .arg("-o")
                .arg(&out_path);
            let has_model_arg = engine.args.iter().any(|a| a == "--model" || a == "-m");
            if !engine.model.trim().is_empty() && !has_model_arg {
                cmd.arg("-m").arg(engine.model.trim());
            }
            let has_effort_arg = engine
                .args
                .iter()
                .any(|a| a.contains("model_reasoning_effort"));
            if !has_effort_arg {
                match engine.reasoning_effort.trim().to_ascii_lowercase().as_str() {
                    "low" | "medium" | "high" => {
                        cmd.arg("-c").arg(format!(
                            "model_reasoning_effort=\"{}\"",
                            engine.reasoning_effort.trim().to_ascii_lowercase()
                        ));
                    }
                    _ => {}
                }
            }
            for arg in &engine.args {
                cmd.arg(arg);
            }
            cmd.arg("-");

            let (code, stdout, stderr) = run_command_with_timeout(
                cmd,
                &engine.env,
                Some(prompt.as_bytes()),
                idle_timeout,
                on_chunk.clone(),
                cancel.clone(),
            )?;

            if let Ok(file_out) = fs::read_to_string(&out_path) {
                if !file_out.trim().is_empty() {
                    return Ok((file_out, stderr));
                }
            }
            if code != 0 {
                return Err(format!(
                    "codex 执行失败 (exit {code}): {}",
                    truncate_chars(&stderr, 400)
                ));
            }
            Ok((stdout, stderr))
        }
        "cli_claude" => {
            let mut cmd = Command::new(bin_path);
            cmd.current_dir(workdir)
                .arg("-p")
                .arg("--output-format")
                .arg("json")
                .arg("--json-schema")
                .arg(schema_compact)
                .arg("--no-session-persistence")
                .arg("--tools")
                .arg("")
                .arg("--permission-mode")
                .arg("dontAsk")
                .arg("--disable-slash-commands");
            let has_model_arg = engine.args.iter().any(|a| a == "--model");
            if !engine.model.trim().is_empty() && !has_model_arg {
                cmd.arg("--model").arg(engine.model.trim());
            }
            let has_effort_arg = engine.args.iter().any(|a| a == "--effort");
            if !has_effort_arg {
                match engine.reasoning_effort.trim().to_ascii_lowercase().as_str() {
                    "low" | "medium" | "high" => {
                        cmd.arg("--effort")
                            .arg(engine.reasoning_effort.trim().to_ascii_lowercase());
                    }
                    _ => {}
                }
            }
            for arg in &engine.args {
                cmd.arg(arg);
            }

            let (code, stdout, stderr) = run_command_with_timeout(
                cmd,
                &engine.env,
                Some(prompt.as_bytes()),
                idle_timeout,
                on_chunk.clone(),
                cancel.clone(),
            )?;
            if code != 0 && stdout.trim().is_empty() {
                return Err(format!(
                    "claude 执行失败 (exit {code}): {}",
                    truncate_chars(&stderr, 400)
                ));
            }
            Ok((stdout, stderr))
        }
        other => Err(format!("不支持的提炼引擎协议: {other}")),
    }
}

pub const AUTO_NOTE_COOLDOWN_SECS: i64 = 6 * 3600;

pub fn clue_is_routed_to_managed_skill(data_dir: &Path, clue: &Clue) -> bool {
    let raw_slug = clue.related_skill_slug.trim();
    if raw_slug.is_empty() {
        return false;
    }
    let slug_lower = raw_slug.to_ascii_lowercase();
    data_dir
        .join("skills")
        .join(raw_slug)
        .join("SKILL.md")
        .is_file()
        || data_dir
            .join("skills")
            .join(slug_lower)
            .join("SKILL.md")
            .is_file()
}

pub fn clue_is_in_note_micro_edit_cooldown(
    clue: &Clue,
    note_updated_at_map: &HashMap<String, String>,
    now: chrono::DateTime<chrono::Local>,
    cooldown_secs: i64,
) -> bool {
    let note_id = clue.related_note_id.trim();
    if note_id.is_empty() {
        return false;
    }
    if clue.signal_kind == "用户纠正" && clue.triage_priority >= 5 {
        return false;
    }
    let Some(updated_at_raw) = note_updated_at_map.get(note_id) else {
        return false;
    };
    let Some(updated_dt) = parse_local_datetime(updated_at_raw) else {
        return false;
    };
    now.signed_duration_since(updated_dt).num_seconds() < cooldown_secs
}

fn score_curation_clue(c: &Clue) -> i64 {
    let mut score: i64 = 0;
    if !c.related_note_id.trim().is_empty() || !c.related_skill_slug.trim().is_empty() {
        score += 1000;
    }
    if c.source == "mcp" {
        score += 500;
    }
    if c.signal_kind == "用户纠正" {
        score += 300;
    }
    score += (c.triage_priority.clamp(0, 5) as i64) * 50;
    score
}

pub const KEPT_CLUES_TAIL_FLUSH_SECS: i64 = 1800;

/// 判断已初筛保留的待提炼线索是否应当触发提炼：
/// 1. 为空时不触发；
/// 2. 手动扫描（trigger == "manual"）时立即收尾；
/// 3. 达到 min_clues_to_curate 攒批阈值时触发；
/// 4. 尾数线索最新一条距今已满 30 分钟（1800s）时自动兜底收尾。
pub fn should_flush_kept_clues(
    kept_clues: &[Clue],
    min_clues_to_curate: u32,
    trigger: &str,
    now: chrono::DateTime<Local>,
) -> bool {
    if kept_clues.is_empty() {
        return false;
    }
    if trigger.trim() == "manual" {
        return true;
    }
    if kept_clues.len() >= min_clues_to_curate.max(1) as usize {
        return true;
    }
    let latest = kept_clues
        .iter()
        .filter_map(|c| parse_local_datetime(&c.created_at))
        .max();
    match latest {
        Some(ts) => now.signed_duration_since(ts).num_seconds() >= KEPT_CLUES_TAIL_FLUSH_SECS,
        None => false,
    }
}

/// 高价值与同项目聚批优先出队：
/// 按 `(score DESC, created_at DESC, id ASC)` 排序，优先挑选与榜首线索同项目的线索，不足 `limit` 再按全局得分序补齐。
pub fn select_priority_curation_batch(clues: &[Clue], limit: usize) -> Vec<String> {
    if limit == 0 || clues.is_empty() {
        return Vec::new();
    }

    let mut ranked: Vec<(i64, &Clue)> = clues
        .iter()
        .map(|c| (score_curation_clue(c), c))
        .collect();
    ranked.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let primary_project = ranked[0].1.project.trim();
    let mut selected = Vec::with_capacity(limit.min(ranked.len()));
    let mut seen_ids = HashSet::new();

    for (_, c) in &ranked {
        if selected.len() >= limit {
            break;
        }
        if c.project.trim() == primary_project && seen_ids.insert(c.id.clone()) {
            selected.push(c.id.clone());
        }
    }

    if selected.len() < limit {
        for (_, c) in &ranked {
            if selected.len() >= limit {
                break;
            }
            if c.project.trim() != primary_project && seen_ids.insert(c.id.clone()) {
                selected.push(c.id.clone());
            }
        }
    }

    selected
}

pub fn curate_clues_with_cli(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    engine: Option<String>,
    run_id: Option<String>,
    progress: Option<CurateProgressSink>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<CurateResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("总编提炼提案")?;
    let run_id = run_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("curate-{}", Local::now().timestamp_millis()));

    let emit_phase = |engine_label: &str, phase: &str, message: &str, total_chars: usize| {
        if let Some(sink) = &progress {
            sink(CurateProgressEvent {
                run_id: run_id.clone(),
                phase: phase.to_string(),
                engine: engine_label.to_string(),
                message: message.to_string(),
                chunk: String::new(),
                total_chars,
            });
        }
    };

    let store = SevoStore::open(data_dir.clone())?;
    let pending_all = store.list_clues(Some("pending"))?;
    let batch: Vec<Clue> = match clue_ids {
        Some(ref ids) if !ids.is_empty() => {
            let mut by_id: HashMap<String, Clue> = pending_all
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect();
            ids.iter()
                .filter_map(|id| by_id.remove(id))
                .take(MAX_CLUES_PER_BATCH)
                .collect()
        }
        _ => {
            let note_pending: Vec<Clue> = pending_all
                .into_iter()
                .filter(|c| !clue_is_routed_to_managed_skill(&data_dir, c))
                .collect();
            let selected_ids = select_priority_curation_batch(&note_pending, MAX_CLUES_PER_BATCH);
            let mut by_id: HashMap<String, Clue> = note_pending
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect();
            selected_ids
                .into_iter()
                .filter_map(|id| by_id.remove(&id))
                .collect()
        }
    };

    if batch.is_empty() {
        return Err("当前没有待提炼的线索".to_string());
    }

    emit_phase("", "connecting", "正在探测本机提炼引擎…", 0);

    let chosen_engine = resolve_quality_engine(&store, engine.as_deref())?;

    let engine_label = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id.clone()
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    if cancel_requested(&cancel) {
        return Err("已手动取消本次提炼".to_string());
    }

    emit_phase(
        &engine_label,
        "connecting",
        &format!("已选择引擎 {engine_label}，正在整理上下文…"),
        0,
    );

    let habits = store.list_habits()?;
    let dismissal_feedback = store.list_dismissal_feedback(12).unwrap_or_default();
    let dismissed_rsi_pairs = store.list_recent_dismissed_rsi_pairs(12);

    // Gather existing personal notes dynamically via FTS5 recall + related_note_id + catalog fallback
    let (existing_notes, other_note_catalog, valid_note_ids) =
        collect_curator_context_notes(&store, &batch);

    let mut target_projects: Vec<String> = Vec::new();
    for clue in &batch {
        let p = clue.project.trim();
        if !p.is_empty() && p != "通用" && !target_projects.iter().any(|x| x == p) {
            target_projects.push(p.to_string());
        }
    }
    let repo_docs_digest = collect_repo_agent_docs_digest(&store, &target_projects, 2400);
    let managed_skills_digest = collect_managed_skills_digest(&data_dir, 1000);

    let prompt = build_curator_prompt_with_context(
        &batch,
        &habits,
        &existing_notes,
        &other_note_catalog,
        &dismissal_feedback,
        &dismissed_rsi_pairs,
        &repo_docs_digest,
        &managed_skills_digest,
    );
    let schema = build_curator_json_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("curator-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建总编临时工作目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };

    let schema_path = temp_dir.join("curator_schema.json");
    fs::write(&schema_path, &schema_pretty).map_err(|e| format!("写入 Schema 文件失败: {e}"))?;

    if cancel_requested(&cancel) {
        return Err("已手动取消本次提炼".to_string());
    }

    // 流式分块回调：将引擎原始输出增量推送到前端
    let total_chars = Arc::new(AtomicUsize::new(0));
    let on_chunk: Option<StreamChunkCallback> = progress.as_ref().map(|sink| {
        let sink = sink.clone();
        let run_id = run_id.clone();
        let engine_label = engine_label.clone();
        let total_chars = total_chars.clone();
        Arc::new(move |chunk: &str| {
            let total = total_chars.fetch_add(chunk.chars().count(), Ordering::SeqCst)
                + chunk.chars().count();
            sink(CurateProgressEvent {
                run_id: run_id.clone(),
                phase: "streaming".to_string(),
                engine: engine_label.clone(),
                message: "正在流式生成审编结果…".to_string(),
                chunk: chunk.to_string(),
                total_chars: total,
            });
        }) as StreamChunkCallback
    });

    emit_phase(
        &engine_label,
        "streaming",
        &format!("正在等待 {engine_label} 输出…"),
        0,
    );

    let (raw_stdout, raw_stderr) = match invoke_curator_cli(
        &chosen_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        on_chunk,
        cancel.clone(),
    ) {
        Ok(out) => out,
        Err(err) => {
            if !err.contains("取消") {
                save_editor_error_log(&data_dir, &chosen_engine.id, &err);
            }
            return Err(err);
        }
    };

    emit_phase(
        &engine_label,
        "parsing",
        "引擎输出完成，正在校验并落盘提案…",
        total_chars.load(Ordering::SeqCst),
    );

    let parsed = match parse_curator_output(&raw_stdout) {
        Ok(p) => p,
        Err(err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!("ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
            );
            return Err(format!(
                "{err}（原始输出已保存至 logs/editor_last_error.txt，可切换引擎重试）"
            ));
        }
    };

    let batch_map: HashMap<&str, &Clue> = batch.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut processed_ids: HashSet<String> = HashSet::new();
    let mut created_proposal_ids: Vec<String> = Vec::new();
    let mut dismissed_count = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for action in parsed.actions {
        let valid_cids: Vec<String> = action
            .source_clue_ids
            .into_iter()
            .filter(|id| batch_map.contains_key(id.as_str()) && !processed_ids.contains(id))
            .collect();

        if valid_cids.is_empty() {
            continue;
        }

        match action.decision.trim().to_ascii_lowercase().as_str() {
            "dismiss" => {
                for cid in valid_cids {
                    if store.dismiss_clue(&cid).is_ok() {
                        dismissed_count += 1;
                        processed_ids.insert(cid);
                    }
                }
            }
            "propose" => {
                let first_clue = batch_map.get(valid_cids[0].as_str()).copied();
                let project = if !action.project.trim().is_empty() {
                    action.project.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.project.clone())
                        .unwrap_or_else(|| "通用".to_string())
                };
                let title = if !action.title.trim().is_empty() {
                    action.title.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "线索提炼建议".to_string())
                };
                let scene = if !action.scene.trim().is_empty() {
                    action.scene.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.summary.clone())
                        .unwrap_or_else(|| "由本机 CLI 总编从线索池提炼".to_string())
                };

                let mut note_id = action
                    .target_note_id
                    .trim()
                    .to_string();
                let mut kind = match action.kind.trim() {
                    "修正" | "新增" | "清理" => action.kind.trim().to_string(),
                    _ => {
                        if note_id.is_empty() {
                            "新增".to_string()
                        } else {
                            "修正".to_string()
                        }
                    }
                };
                let mut before_text = action.before_text.clone();
                let mut after_text = action.after_text.trim().to_string();

                // Guard against hallucinated target_note_id or missing note_id on DELETE
                if !note_id.is_empty() && !valid_note_ids.contains(&note_id) {
                    if kind == "清理" {
                        warnings.push(format!(
                            "提案《{title}》引用的待清理笔记 `{note_id}` 不存在，已忽略"
                        ));
                        continue;
                    }
                    warnings.push(format!(
                        "提案《{title}》引用的目标笔记 `{note_id}` 不存在，已自动转为新增笔记草稿"
                    ));
                    note_id.clear();
                    kind = "新增".to_string();
                    before_text.clear();
                } else if note_id.is_empty() && kind == "清理" {
                    warnings.push(format!("提案《{title}》为清理型但未指定 target_note_id，已忽略"));
                    continue;
                }

                if !note_id.is_empty() {
                    let (norm_before, norm_after) = normalize_whole_note_merge_fields(
                        &store,
                        &kind,
                        &note_id,
                        &before_text,
                        &after_text,
                    );
                    before_text = norm_before;
                    after_text = norm_after;
                }

                let make_input = |force_draft: bool| SubmitChangeInput {
                    project: project.clone(),
                    kind: kind.clone(),
                    title: title.clone(),
                    scene: scene.clone(),
                    note_id: if note_id.is_empty() {
                        None
                    } else {
                        Some(note_id.clone())
                    },
                    target_slug: if action.target_slug.trim().is_empty() {
                        None
                    } else {
                        Some(action.target_slug.trim().to_string())
                    },
                    before_text: if before_text.trim().is_empty() {
                        None
                    } else {
                        Some(before_text.clone())
                    },
                    after_text: after_text.clone(),
                    trigger_hint: if action.trigger_hint.trim().is_empty() {
                        None
                    } else {
                        Some(action.trigger_hint.trim().to_string())
                    },
                    force_draft: Some(force_draft),
                    source_clue_ids: Some(valid_cids.clone()),
                    summary_points: if action.summary_points.is_empty() {
                        None
                    } else {
                        Some(action.summary_points.clone())
                    },
                };

                match store.submit_change(make_input(false)) {
                    Ok(res) => {
                        for w in &res.self_check.warnings {
                            warnings.push(format!("提案《{title}》：{w}"));
                        }
                        created_proposal_ids.push(res.proposal.id);
                        for cid in valid_cids {
                            processed_ids.insert(cid);
                        }
                    }
                    Err(first_err) => {
                        // Retry as draft if self-check failed so user can inspect in UI
                        match store.submit_change(make_input(true)) {
                            Ok(res) => {
                                warnings.push(format!(
                                    "提案《{title}》以草稿入库，需人工复核自检项：{first_err}"
                                ));
                                created_proposal_ids.push(res.proposal.id);
                                for cid in valid_cids {
                                    processed_ids.insert(cid);
                                }
                            }
                            Err(second_err) => {
                                warnings.push(format!("提案《{title}》入库失败：{second_err}"));
                            }
                        }
                    }
                }
            }
            other => {
                warnings.push(format!("忽略未知总编决策类型: {other}"));
            }
        }
    }

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    Ok(CurateResult {
        processed_count: processed_ids.len(),
        created_proposal_count: created_proposal_ids.len(),
        dismissed_count,
        engine_used,
        created_proposal_ids,
        warnings,
    })
}

#[derive(Debug, Deserialize)]
struct RawSelfHealOutput {
    #[serde(default)]
    decision: String,
    #[serde(default)]
    title: String,
    #[serde(default, alias = "triggerHint")]
    trigger_hint: String,
    #[serde(default)]
    scene: String,
    #[serde(default, alias = "beforeText")]
    before_text: String,
    #[serde(default, alias = "afterText")]
    after_text: String,
    #[serde(default, alias = "summaryPoints")]
    summary_points: Vec<String>,
}

fn self_heal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["decision", "title", "trigger_hint", "scene", "before_text", "after_text"],
        "properties": {
            "decision": {
                "type": "string",
                "enum": ["update", "delete", "keep"]
            },
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "before_text": { "type": "string" },
            "after_text": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            }
        }
    })
}

fn is_valid_self_heal_output(parsed: &RawSelfHealOutput) -> bool {
    let decision = parsed.decision.trim().to_ascii_lowercase();
    match decision.as_str() {
        "delete" | "keep" => true,
        "" | "update" => !parsed.after_text.trim().is_empty(),
        _ => false,
    }
}

fn parse_self_heal_output(raw: &str) -> Result<RawSelfHealOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSelfHealOutput>(trimmed) {
        if is_valid_self_heal_output(&parsed) {
            return Ok(parsed);
        }
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_self_heal_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_self_heal_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的笔记自愈修订 JSON".to_string())
}

fn run_git_log_for_path(repo_dir: &Path, rel_path: &str) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["log", "-n", "5", "--stat", "--oneline", "--", rel_path]);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn run_git_log_for_symbol(repo_dir: &Path, symbol: &str) -> Option<String> {
    let clean = symbol.trim();
    if clean.is_empty() {
        return None;
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["log", "-n", "3", "--oneline", "-S", clean]);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn resolve_nearest_existing_parent(repo_dir: &Path, rel_path: &str) -> Option<PathBuf> {
    let normalized = rel_path.trim().replace('\\', "/");
    let mut candidates = Vec::new();
    if !normalized.is_empty() {
        candidates.push(PathBuf::from(&normalized));
        if !normalized.starts_with("src/") && repo_dir.join("src").is_dir() {
            candidates.push(PathBuf::from("src").join(&normalized));
        }
    }
    for candidate in candidates {
        let mut cur = candidate.parent();
        while let Some(parent) = cur {
            let full = if parent.as_os_str().is_empty() {
                repo_dir.to_path_buf()
            } else {
                repo_dir.join(parent)
            };
            if full.is_dir() {
                return Some(parent.to_path_buf());
            }
            cur = parent.parent();
        }
    }
    None
}

fn list_dir_entries_limited(dir: &Path, limit: usize) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" || name == "target" {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        names.push(if is_dir { format!("{name}/") } else { name });
    }
    names.sort();
    names.truncate(limit);
    names
}

fn is_path_like_backtick(seg: &str) -> bool {
    let lower = seg.trim().to_ascii_lowercase();
    if lower.contains('/') || lower.contains('\\') {
        return true;
    }
    const FILE_EXTS: &[&str] = &[
        ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".rs", ".py", ".go", ".md", ".json", ".toml",
        ".yaml", ".yml", ".css", ".scss", ".html", ".sql", ".sh", ".ps1", ".txt", ".lock",
    ];
    FILE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn extract_backtick_identifiers(markdown: &str, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut in_fence = false;

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut inside = false;
        for seg in line.split('`') {
            if inside {
                let s = seg.trim();
                if !s.is_empty() && !is_path_like_backtick(s) {
                    for token in s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                        if token.len() < 5 {
                            continue;
                        }
                        let Some(first) = token.chars().next() else {
                            continue;
                        };
                        if !(first.is_ascii_alphabetic() || first == '_') {
                            continue;
                        }
                        let lower = token.to_ascii_lowercase();
                        if matches!(
                            lower.as_str(),
                            "false" | "true" | "string" | "number" | "boolean" | "object" | "null"
                                | "undefined" | "pending" | "approved" | "personal" | "return"
                        ) {
                            continue;
                        }
                        if seen.insert(lower) {
                            out.push(token.to_string());
                            if out.len() >= limit {
                                return out;
                            }
                        }
                    }
                }
            }
            inside = !inside;
        }
    }
    out
}

fn find_existing_anchor_file(anchor: &str, existing_roots: &[&Path]) -> Option<(String, PathBuf)> {
    for root in existing_roots {
        let direct = root.join(anchor);
        if direct.is_file() {
            return Some((anchor.to_string(), direct));
        }
        if !anchor.starts_with("src/") {
            let under_src = root.join("src").join(anchor);
            if under_src.is_file() {
                return Some((format!("src/{anchor}"), under_src));
            }
        }
        if let Some(root_name) = root.file_name().and_then(|n| n.to_str()) {
            if let Some(stripped) = anchor
                .strip_prefix(root_name)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                let stripped_path = root.join(stripped);
                if stripped_path.is_file() {
                    return Some((stripped.to_string(), stripped_path));
                }
            }
        }
    }
    None
}

fn extract_relevant_code_snippet(content: &str, identifiers: &[String], max_chars: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    if !identifiers.is_empty() {
        if let Some(hit_idx) = lines
            .iter()
            .position(|line| identifiers.iter().any(|id| line.contains(id.as_str())))
        {
            let start = hit_idx.saturating_sub(3);
            let mut snippet = String::new();
            for (offset, line) in lines[start..].iter().enumerate() {
                let row = format!("{:>4}: {}\n", start + offset + 1, line);
                if snippet.chars().count() + row.chars().count() > max_chars {
                    break;
                }
                snippet.push_str(&row);
            }
            if !snippet.trim().is_empty() {
                return snippet.trim_end().to_string();
            }
        }
    }
    truncate_chars(content.trim(), max_chars)
}

fn search_identifiers_in_repos(
    existing_roots: &[&Path],
    identifiers: &[String],
    max_hits: usize,
) -> Vec<String> {
    if identifiers.is_empty() || max_hits == 0 {
        return Vec::new();
    }
    const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".next", ".turbo"];
    const MAX_FILE_BYTES: u64 = 256 * 1024;
    const MAX_FILES_SCANNED: usize = 2000;

    let mut hits = Vec::new();
    let mut files_scanned = 0usize;

    for root in existing_roots {
        let mut stack: Vec<(PathBuf, usize)> = vec![((*root).to_path_buf(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            if hits.len() >= max_hits || files_scanned >= MAX_FILES_SCANNED {
                break;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            children.sort();
            for path in children {
                if hits.len() >= max_hits || files_scanned >= MAX_FILES_SCANNED {
                    break;
                }
                if path.is_dir() {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if depth < 10 && !SKIP_DIRS.contains(&name) && !name.starts_with('.') {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if !path.is_file() {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
                    continue;
                }
                files_scanned += 1;
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let probe = &bytes[..bytes.len().min(512)];
                if probe.contains(&0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                for (idx, line) in text.lines().enumerate() {
                    if identifiers.iter().any(|id| line.contains(id.as_str())) {
                        let line_preview = truncate_chars(line.trim(), 140);
                        hits.push(format!("- `{}:{}`: `{}`", rel, idx + 1, line_preview));
                        if hits.len() >= max_hits {
                            break;
                        }
                    }
                }
            }
        }
        if hits.len() >= max_hits {
            break;
        }
    }
    hits
}

/// 为 `stale_anchor` 自愈自动采集本地仓库的 Git 重构历史、同目录现存文件与关联源码片段（总长 ≤3600 字符）
pub fn gather_stale_anchor_repo_evidence(
    note_content: &str,
    missing: &[String],
    repo_dirs: &[String],
) -> String {
    let existing_roots: Vec<&Path> = repo_dirs
        .iter()
        .map(|s| Path::new(s.trim()))
        .filter(|p| p.is_dir())
        .collect();
    if existing_roots.is_empty() {
        return String::new();
    }

    let mut sections: Vec<String> = Vec::new();

    let mut missing_paths: Vec<&str> = Vec::new();
    let mut missing_symbols: Vec<&str> = Vec::new();
    for item in missing {
        if let Some(sym) = item.strip_prefix("symbol:") {
            let clean = sym.trim();
            if !clean.is_empty() {
                missing_symbols.push(clean);
            }
        } else {
            missing_paths.push(item.as_str());
        }
    }

    // 1. 消失路径与消亡符号的 Git 提交历史（每类最多 3 项，每项最多 600 字符）
    let mut git_blocks = Vec::new();
    for path in missing_paths.iter().take(3) {
        let mut found_log: Option<String> = None;
        for root in &existing_roots {
            if let Some(log) = run_git_log_for_path(root, path) {
                found_log = Some(log);
                break;
            }
            if !path.starts_with("src/") {
                let with_src = format!("src/{path}");
                if let Some(log) = run_git_log_for_path(root, &with_src) {
                    found_log = Some(log);
                    break;
                }
            }
        }
        if let Some(log) = found_log {
            git_blocks.push(format!(
                "#### `{path}`\n```\n{}\n```",
                truncate_chars(&log, 600)
            ));
        }
    }
    for sym in missing_symbols.iter().take(3) {
        let mut found_log: Option<String> = None;
        for root in &existing_roots {
            if let Some(log) = run_git_log_for_symbol(root, sym) {
                found_log = Some(log);
                break;
            }
        }
        if let Some(log) = found_log {
            git_blocks.push(format!(
                "#### 符号 `{sym}` (git -S)\n```\n{}\n```",
                truncate_chars(&log, 600)
            ));
        }
    }
    if !git_blocks.is_empty() {
        sections.push(format!(
            "### 消失路径与符号的 Git 历史\n{}",
            git_blocks.join("\n")
        ));
    }

    // 2. 所在目录现存文件列表（每个缺失路径最近的现存父目录，最多 25 项）
    let mut dir_seen: HashSet<(PathBuf, PathBuf)> = HashSet::new();
    let mut dir_blocks = Vec::new();
    for path in missing_paths.iter().take(4) {
        for root in &existing_roots {
            if let Some(rel_parent) = resolve_nearest_existing_parent(root, path) {
                let key = ((*root).to_path_buf(), rel_parent.clone());
                if !dir_seen.insert(key) {
                    continue;
                }
                let full_dir = if rel_parent.as_os_str().is_empty() {
                    (*root).to_path_buf()
                } else {
                    root.join(&rel_parent)
                };
                let entries = list_dir_entries_limited(&full_dir, 25);
                if !entries.is_empty() {
                    let label = if rel_parent.as_os_str().is_empty() {
                        "(仓库根目录)".to_string()
                    } else {
                        format!("{}/", rel_parent.to_string_lossy().replace('\\', "/"))
                    };
                    dir_blocks.push(format!("- 目录 `{label}` 现存文件: {}", entries.join(", ")));
                }
                break;
            }
        }
    }
    if !dir_blocks.is_empty() {
        sections.push(format!(
            "### 缺失路径同目录现存文件\n{}",
            dir_blocks.join("\n")
        ));
    }

    // 3. 现存关联源码与核心符号检索
    let mut identifiers: Vec<String> = missing_symbols
        .iter()
        .take(3)
        .map(|s| (*s).to_string())
        .collect();
    for extra in extract_backtick_identifiers(note_content, 3) {
        if identifiers.len() >= 4 {
            break;
        }
        if !identifiers
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&extra))
        {
            identifiers.push(extra);
        }
    }
    let mut code_blocks = Vec::new();
    let all_anchors = rsi::extract_code_anchors(note_content);
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    for anchor in &all_anchors {
        if code_blocks.len() >= 2 {
            break;
        }
        if let Some((display_path, full_path)) = find_existing_anchor_file(anchor, &existing_roots) {
            if !seen_files.insert(full_path.clone()) {
                continue;
            }
            if let Ok(bytes) = fs::read(&full_path) {
                if bytes.len() <= 512 * 1024 && !bytes[..bytes.len().min(512)].contains(&0) {
                    let text = String::from_utf8_lossy(&bytes);
                    let snippet = extract_relevant_code_snippet(&text, &identifiers, 900);
                    if !snippet.is_empty() {
                        code_blocks.push(format!(
                            "#### 现存关联文件 `{display_path}`\n```\n{snippet}\n```"
                        ));
                    }
                }
            }
        }
    }
    if !code_blocks.is_empty() {
        sections.push(format!(
            "### 现存关联源码片段\n{}",
            code_blocks.join("\n")
        ));
    }

    let symbol_hits = search_identifiers_in_repos(&existing_roots, &identifiers, 5);
    if !symbol_hits.is_empty() {
        sections.push(format!(
            "### 关联符号当前源码命中（{}）\n{}",
            identifiers.join(", "),
            symbol_hits.join("\n")
        ));
    }

    if sections.is_empty() {
        String::new()
    } else {
        truncate_chars(&sections.join("\n\n"), 3600)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RepoOrSkillDupCandidate {
    pub note_id: String,
    pub note_version: u32,
    pub source_ref: String,
    pub matched_doc: String,
}

#[derive(Debug, Clone)]
pub(crate) struct DuplicateNotePairCandidate {
    pub primary_id: String,
    pub primary_version: u32,
    pub secondary_id: String,
    pub secondary_version: u32,
    #[allow(dead_code)]
    pub reason: String,
}

#[derive(Debug, Clone)]
pub(crate) struct BloatNoteCandidate {
    pub note_id: String,
    pub note_version: u32,
    pub char_count: usize,
}

fn is_cjk_content_char(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch)
}

fn is_cjk_stop_char(ch: char) -> bool {
    matches!(
        ch,
        '的' | '了' | '在' | '是' | '和' | '与' | '及' | '或' | '为' | '以' | '对' | '把'
            | '被' | '将' | '向' | '从' | '到' | '中' | '内' | '外' | '上' | '下' | '前'
            | '后' | '时' | '等' | '可' | '能' | '会' | '要' | '应' | '须' | '需' | '请'
            | '勿' | '禁' | '不' | '无' | '有' | '按' | '照' | '如' | '果' | '若' | '则'
            | '但' | '而' | '并' | '且' | '这' | '那' | '此' | '其' | '该' | '各' | '每'
    )
}

fn is_generic_hygiene_token(tok: &str) -> bool {
    matches!(
        tok,
        "the" | "and" | "for" | "with" | "from" | "this" | "that" | "into" | "when" | "where"
            | "must" | "only" | "should" | "never" | "always" | "using" | "used" | "use"
            | "true" | "false" | "null" | "none" | "json" | "toml" | "yaml" | "http" | "https"
            | "file" | "files" | "path" | "paths" | "code" | "note" | "notes" | "test" | "tests"
            | "src" | "app" | "mod" | "lib" | "pub" | "let" | "async" | "await" | "default"
            | "skill" | "skills" | "guide" | "readme" | "agents" | "claude" | "markdown"
            | "规范" | "约定" | "注意" | "事项" | "说明" | "文档" | "问题" | "方法" | "步骤"
            | "流程" | "配置" | "开发" | "代码" | "仓库" | "模块" | "文件" | "目录" | "项目"
            | "默认" | "自动" | "手动" | "禁止" | "必须" | "应该" | "建议" | "使用" | "进行"
            | "处理" | "检查" | "确保" | "避免" | "防止" | "查阅" | "相关" | "实现" | "规则"
            | "经验" | "红线" | "记录" | "总结" | "排查"
    )
}

fn extract_hygiene_tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_tok = |tok: String| {
        if !is_generic_hygiene_token(&tok) && seen.insert(tok.clone()) {
            out.push(tok);
        }
    };

    let mut ascii_buf = String::new();
    let flush_ascii = |buf: &mut String, push: &mut dyn FnMut(String)| {
        let trimmed = buf.trim_matches(|c: char| c == '.' || c == '-' || c == '_');
        if trimmed.len() >= 3 && trimmed.bytes().any(|b| b.is_ascii_alphabetic()) {
            let lower = trimmed.to_ascii_lowercase();
            push(lower.clone());
            for part in lower.split(['.', '-', '_']) {
                if part.len() >= 3 && part.bytes().any(|b| b.is_ascii_alphabetic()) {
                    push(part.to_string());
                }
            }
        }
        buf.clear();
    };
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut push_tok);
        }
    }
    flush_ascii(&mut ascii_buf, &mut push_tok);

    let mut cjk_run: Vec<char> = Vec::new();
    let flush_cjk = |run: &mut Vec<char>, push: &mut dyn FnMut(String)| {
        if run.len() >= 2 {
            for win in run.windows(2) {
                if is_cjk_stop_char(win[0]) || is_cjk_stop_char(win[1]) {
                    continue;
                }
                let gram: String = win.iter().collect();
                push(gram);
            }
        }
        run.clear();
    };
    for ch in text.chars() {
        if is_cjk_content_char(ch) {
            cjk_run.push(ch);
        } else {
            flush_cjk(&mut cjk_run, &mut push_tok);
        }
    }
    flush_cjk(&mut cjk_run, &mut push_tok);

    out
}

fn is_generic_english_topic_word(tok: &str) -> bool {
    matches!(
        tok,
        "react" | "tauri" | "sqlite" | "github" | "gitlab" | "claude" | "codex" | "macos"
            | "windows" | "linux" | "scripts" | "script" | "config" | "build" | "debug"
            | "error" | "index" | "table" | "store" | "async" | "tokio" | "serde" | "swift"
            | "cargo" | "apple" | "local" | "remote" | "server" | "client" | "worker" | "state"
            | "props" | "hooks" | "token" | "cache" | "model" | "agent" | "style" | "theme"
            | "panel" | "modal" | "input" | "click" | "check" | "merge" | "clean" | "patch"
            | "fetch" | "query" | "route" | "match" | "order" | "limit" | "count" | "title"
            | "value" | "items" | "lines" | "chars" | "python" | "golang" | "rust" | "node"
            | "nodejs" | "typescript" | "javascript" | "package" | "readme" | "workflow"
            | "docker" | "nginx" | "vercel" | "release" | "update" | "setup" | "start" | "finish"
            | "status" | "health" | "report" | "notes" | "files" | "rules" | "common"
    )
}

fn extract_proprietary_english_topic_terms(text: &str) -> HashSet<String> {
    let mut terms = HashSet::new();
    let mut buf = String::new();
    let flush = |b: &mut String, out: &mut HashSet<String>| {
        let trimmed = b.trim_matches(|c: char| c == '-' || c == '_' || c == '.');
        if trimmed.len() >= 5 && trimmed.bytes().any(|x| x.is_ascii_alphabetic()) {
            let lower = trimmed.to_ascii_lowercase();
            if !is_generic_english_topic_word(&lower) && !is_generic_hygiene_token(&lower) {
                out.insert(lower.clone());
            }
            for part in lower.split(['-', '_', '.']) {
                if part.len() >= 5
                    && part.bytes().any(|x| x.is_ascii_alphabetic())
                    && !is_generic_english_topic_word(part)
                    && !is_generic_hygiene_token(part)
                {
                    out.insert(part.to_string());
                }
            }
        }
        b.clear();
    };
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            buf.push(ch);
        } else {
            flush(&mut buf, &mut terms);
        }
    }
    flush(&mut buf, &mut terms);
    terms
}

fn title_char_bigrams(title: &str) -> HashSet<String> {
    let chars: Vec<char> = title
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || is_cjk_content_char(*c))
        .collect();
    let mut grams = HashSet::new();
    if chars.len() >= 2 {
        for w in chars.windows(2) {
            grams.insert(w.iter().collect());
        }
    }
    grams
}

fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.iter().filter(|x| b.contains(*x)).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn is_generic_skill_slug_word(tok: &str) -> bool {
    matches!(
        tok,
        "cli" | "open" | "skill" | "skills" | "tool" | "tools" | "guide"
    ) || is_generic_hygiene_token(tok)
        || is_generic_english_topic_word(tok)
}

fn extract_skill_slug_name_tokens(slug: &str, name: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let combined = format!("{slug} {name}");
    for part in combined
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
    {
        if part.len() >= 4
            && part.bytes().any(|b| b.is_ascii_alphabetic())
            && !is_generic_skill_slug_word(part)
        {
            tokens.insert(part.to_string());
        }
    }
    for tok in extract_hygiene_tokens(&combined) {
        if tok.chars().any(is_cjk_content_char) {
            tokens.insert(tok);
        }
    }
    tokens
}

fn extract_project_self_terms(project: &str) -> HashSet<String> {
    let mut terms = HashSet::new();
    let lower = project.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return terms;
    }
    terms.insert(lower.clone());
    for part in lower.split(['-', '_', '.', ' ', '/']) {
        let p = part.trim();
        if p.len() >= 3 {
            terms.insert(p.to_string());
        }
    }
    terms
}

fn load_pending_note_ids(store: &SevoStore) -> HashSet<String> {
    store
        .list_proposals()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.status == "pending" && !p.target_note_id.trim().is_empty())
        .map(|p| p.target_note_id.trim().to_string())
        .collect()
}

pub(crate) fn find_repo_doc_or_skill_duplicate_candidates(
    store: &SevoStore,
    project_dirs: &HashMap<String, Vec<String>>,
) -> Vec<RepoOrSkillDupCandidate> {
    let Ok(summaries) = store.search_notes(None, Some("personal"), None) else {
        return Vec::new();
    };
    let pending_note_ids = load_pending_note_ids(store);
    let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();

    let skill_summaries = skill_hub::list_managed_skill_summaries(store.data_dir());
    struct SkillEntry {
        slug: String,
        content: String,
        slug_name_tokens: HashSet<String>,
        distinctive_tokens: HashSet<String>,
        all_tokens: HashSet<String>,
    }
    let mut skills: Vec<SkillEntry> = Vec::new();
    for (slug, name, desc) in skill_summaries {
        let skill_md = store.data_dir().join("skills").join(&slug).join("SKILL.md");
        let Ok(content) = fs::read_to_string(&skill_md) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        let slug_name_tokens = extract_skill_slug_name_tokens(&slug, &name);
        let mut distinctive = slug_name_tokens.clone();
        let preview = truncate_chars(&content, 1600);
        for tok in extract_proprietary_english_topic_terms(&format!("{desc}\n{preview}")) {
            distinctive.insert(tok);
        }
        for tok in extract_hygiene_tokens(&format!("{slug} {name} {desc}")) {
            if tok.len() >= 4 || tok.chars().any(is_cjk_content_char) {
                distinctive.insert(tok);
            }
        }
        let all_tokens: HashSet<String> =
            extract_hygiene_tokens(&format!("{slug} {name} {desc}\n{content}"))
                .into_iter()
                .collect();
        skills.push(SkillEntry {
            slug,
            content,
            slug_name_tokens,
            distinctive_tokens: distinctive,
            all_tokens,
        });
    }

    struct RepoDocEntry {
        rel_path: String,
        content: String,
        tokens: HashSet<String>,
    }
    let mut project_docs_cache: HashMap<String, Vec<RepoDocEntry>> = HashMap::new();
    for (proj, dirs) in project_dirs {
        let mut docs = Vec::new();
        let mut seen_rel = HashSet::new();
        for d in dirs {
            for (rel_path, content) in scan_repo_agent_docs(Path::new(d), 14) {
                if seen_rel.insert(rel_path.clone()) {
                    let tokens: HashSet<String> =
                        extract_hygiene_tokens(&content).into_iter().collect();
                    docs.push(RepoDocEntry {
                        rel_path,
                        content,
                        tokens,
                    });
                }
            }
        }
        project_docs_cache.insert(proj.clone(), docs);
    }

    let mut candidates = Vec::new();
    for summary in summaries {
        if summary.scope != "personal" || summary.pinned || pending_note_ids.contains(&summary.id) {
            continue;
        }
        let Ok(note) = store.read_note(&summary.id) else {
            continue;
        };
        if note.pinned || note.scope != "personal" {
            continue;
        }
        let note_title_tokens = extract_hygiene_tokens(&note.title);
        let note_body_tokens = extract_hygiene_tokens(&note.content);
        let note_all_text = format!("{}\n{}", note.title, note.content);
        let note_all_prop = extract_proprietary_english_topic_terms(&note_all_text);
        let note_all_tokens: HashSet<String> =
            extract_hygiene_tokens(&note_all_text).into_iter().collect();

        let mut best_match: Option<(f64, String, String)> = None;
        for sk in &skills {
            let source_ref = format!("skill:{}", sk.slug);
            let fp = build_repo_or_skill_dup_fingerprint(&note.id, note.version, &source_ref);
            if store.has_auto_heal_fingerprint(&fp)
                || dismissed_pairs
                    .contains(&format!("{}:{}", note.id, source_ref.to_ascii_lowercase()))
            {
                continue;
            }
            let slug_or_name_hit = sk
                .slug_name_tokens
                .iter()
                .any(|t| note_all_prop.contains(t) || note_all_tokens.contains(t))
                || (sk.slug.len() >= 5 && note_all_text.to_ascii_lowercase().contains(&sk.slug));
            let distinctive_hits = sk
                .distinctive_tokens
                .iter()
                .filter(|t| note_all_prop.contains(*t) || note_all_tokens.contains(*t))
                .count();
            let body_overlap = if note_body_tokens.is_empty() {
                0.0
            } else {
                note_body_tokens
                    .iter()
                    .filter(|t| sk.all_tokens.contains(*t))
                    .count() as f64
                    / note_body_tokens.len() as f64
            };
            let matched = slug_or_name_hit && (distinctive_hits >= 2 || body_overlap >= 0.30);
            if matched {
                let score = distinctive_hits as f64 + body_overlap * 2.0 + 1.0;
                if best_match
                    .as_ref()
                    .map(|(best_s, _, _)| score > *best_s)
                    .unwrap_or(true)
                {
                    best_match = Some((score, source_ref, sk.content.clone()));
                }
            }
        }

        if let Some(docs) = project_docs_cache.get(&note.project) {
            if note_title_tokens.len() >= 2 && note_body_tokens.len() >= 6 {
                for doc in docs {
                    let source_ref = format!("repo:{}", doc.rel_path);
                    let fp =
                        build_repo_or_skill_dup_fingerprint(&note.id, note.version, &source_ref);
                    if store.has_auto_heal_fingerprint(&fp)
                        || dismissed_pairs
                            .contains(&format!("{}:{}", note.id, source_ref.to_ascii_lowercase()))
                    {
                        continue;
                    }
                    let title_hits = note_title_tokens
                        .iter()
                        .filter(|t| doc.tokens.contains(*t))
                        .count();
                    if title_hits < 2 {
                        continue;
                    }
                    let body_hits = note_body_tokens
                        .iter()
                        .filter(|t| doc.tokens.contains(*t))
                        .count();
                    let body_coverage = body_hits as f64 / note_body_tokens.len() as f64;
                    if body_coverage >= 0.55 {
                        let score = 2.0 + body_coverage * 3.0;
                        if best_match
                            .as_ref()
                            .map(|(best_s, _, _)| score > *best_s)
                            .unwrap_or(true)
                        {
                            best_match = Some((score, source_ref, doc.content.clone()));
                        }
                    }
                }
            }
        }

        if let Some((_, source_ref, matched_doc)) = best_match {
            candidates.push(RepoOrSkillDupCandidate {
                note_id: note.id,
                note_version: note.version,
                source_ref,
                matched_doc,
            });
        }
    }

    candidates
}

pub(crate) fn find_duplicate_note_pair_candidates(
    store: &SevoStore,
) -> Vec<DuplicateNotePairCandidate> {
    let Ok(summaries) = store.search_notes(None, Some("personal"), None) else {
        return Vec::new();
    };
    let pending_note_ids = load_pending_note_ids(store);
    let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();

    struct NoteInfo {
        id: String,
        project: String,
        title: String,
        pinned: bool,
        version: u32,
        hit_count: u32,
        updated_at: String,
        content_len: usize,
        title_bigrams: HashSet<String>,
        prop_terms: HashSet<String>,
        title_hint_tokens: HashSet<String>,
    }

    let mut by_project: HashMap<String, Vec<NoteInfo>> = HashMap::new();
    for s in summaries {
        if s.scope != "personal" || pending_note_ids.contains(&s.id) {
            continue;
        }
        let Ok(detail) = store.read_note(&s.id) else {
            continue;
        };
        let title_bigrams = title_char_bigrams(&detail.title);
        let project_self_terms = extract_project_self_terms(&detail.project);
        let prop_terms: HashSet<String> = extract_proprietary_english_topic_terms(&detail.title)
            .into_iter()
            .filter(|t| !project_self_terms.contains(t))
            .collect();
        let title_hint_tokens: HashSet<String> =
            extract_hygiene_tokens(&format!("{} {}", detail.title, detail.trigger_hint))
                .into_iter()
                .collect();
        by_project
            .entry(detail.project.clone())
            .or_default()
            .push(NoteInfo {
                id: detail.id,
                project: detail.project,
                title: detail.title,
                pinned: detail.pinned,
                version: detail.version,
                hit_count: detail.hit_count,
                updated_at: detail.updated_at,
                content_len: detail.content.chars().count(),
                title_bigrams,
                prop_terms,
                title_hint_tokens,
            });
    }

    let mut out = Vec::new();
    for (_proj, mut notes) in by_project {
        if notes.len() < 2 {
            continue;
        }
        notes.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.hit_count.cmp(&a.hit_count))
                .then_with(|| b.content_len.cmp(&a.content_len))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        for i in 0..notes.len() {
            for j in (i + 1)..notes.len() {
                let primary = &notes[i];
                let secondary = &notes[j];
                if secondary.pinned {
                    continue;
                }
                let fp = build_duplicate_merge_fingerprint(
                    &primary.id,
                    primary.version,
                    &secondary.id,
                    secondary.version,
                );
                if store.has_auto_heal_fingerprint(&fp)
                    || dismissed_pairs.contains(&format!(
                        "{}:{}",
                        primary.id.to_ascii_lowercase(),
                        secondary.id.to_ascii_lowercase()
                    ))
                {
                    continue;
                }

                let bigram_jacc =
                    if primary.title_bigrams.len() >= 3 && secondary.title_bigrams.len() >= 3 {
                        jaccard_similarity(&primary.title_bigrams, &secondary.title_bigrams)
                    } else {
                        0.0
                    };

                let shared_prop: Vec<&String> = primary
                    .prop_terms
                    .iter()
                    .filter(|t| secondary.prop_terms.contains(*t))
                    .collect();
                let title_hint_jacc =
                    jaccard_similarity(&primary.title_hint_tokens, &secondary.title_hint_tokens);
                let shared_th_tokens = primary
                    .title_hint_tokens
                    .iter()
                    .filter(|t| secondary.title_hint_tokens.contains(*t))
                    .count();

                let prop_match = !shared_prop.is_empty()
                    && (title_hint_jacc >= 0.30 || shared_th_tokens >= 2);
                if bigram_jacc >= 0.45 || prop_match {
                    let reason = if !shared_prop.is_empty() && prop_match {
                        format!(
                            "同项目[{}]共享专有主题词({})且标题/场景高度重合",
                            primary.project,
                            shared_prop
                                .iter()
                                .take(2)
                                .map(|s| s.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    } else {
                        format!(
                            "同项目[{}]标题相似度 {:.2}（{} vs {}）",
                            primary.project, bigram_jacc, primary.title, secondary.title
                        )
                    };
                    out.push(DuplicateNotePairCandidate {
                        primary_id: primary.id.clone(),
                        primary_version: primary.version,
                        secondary_id: secondary.id.clone(),
                        secondary_version: secondary.version,
                        reason,
                    });
                }
            }
        }
    }

    out
}

pub(crate) fn find_bloat_note_candidates(store: &SevoStore) -> Vec<BloatNoteCandidate> {
    let Ok(summaries) = store.search_notes(None, Some("personal"), None) else {
        return Vec::new();
    };
    let pending_note_ids = load_pending_note_ids(store);
    let mut out = Vec::new();

    for s in summaries {
        if s.scope != "personal" || pending_note_ids.contains(&s.id) {
            continue;
        }
        let Ok(detail) = store.read_note(&s.id) else {
            continue;
        };
        let char_count = detail.content.chars().count();
        if char_count <= 480 {
            continue;
        }
        let fp = build_bloat_compact_fingerprint(&detail.id, detail.version);
        if store.has_auto_heal_fingerprint(&fp) {
            continue;
        }
        out.push(BloatNoteCandidate {
            note_id: detail.id,
            note_version: detail.version,
            char_count,
        });
    }

    out.sort_by(|a, b| b.char_count.cmp(&a.char_count));
    out
}

/// RSI 体检闭环自愈：针对失效锚点、复发笔记、文档/Skill重复、同项目重复合并与超长脱水，调用本机总编引擎核实并生成提案
pub fn self_heal_rsi_note(
    data_dir: PathBuf,
    kind: &str,
    note_id: &str,
    clue_id: Option<&str>,
    preferred_engine: Option<&str>,
) -> Result<SelfHealResult, String> {
    let label = match kind.trim() {
        "stale_anchor" => "核查笔记代码",
        "repo_or_skill_dup" => "核查重复笔记",
        "duplicate_merge" => "归并重复笔记",
        "bloat_compact" => "精简超长笔记",
        _ => "合并复发笔记",
    };
    let _guard = SingleFlightGuard::acquire_labeled(label)?;
    let store = SevoStore::open(data_dir.clone())?;
    let note = store.read_note(note_id.trim())?;
    if note.scope != "personal" {
        return Err("共享只读副本不支持直接修订，请在原个人笔记中修订后推送".to_string());
    }

    let chosen_engine = resolve_quality_engine(&store, preferred_engine)?;
    let habits = store.list_habits().unwrap_or_default();

    // 收集该项目绑定的有效本地目录，便于引擎核对当前真实源码
    let mut repo_dirs: Vec<String> = Vec::new();
    if let Ok(groups) = store.list_project_mappings() {
        for g in groups {
            if g.project == note.project {
                for p in g.paths {
                    if p.exists {
                        repo_dirs.push(p.dir_path);
                    }
                }
            }
        }
    }

    let heal_kind = kind.trim();
    let mut context_block = String::new();
    let mut linked_clue_ids: Vec<String> = Vec::new();
    let mut stale_missing_anchors: Vec<String> = Vec::new();
    let mut dup_source_ref: Option<String> = None;
    let mut secondary_note_opt: Option<crate::models::NoteDetail> = None;

    match heal_kind {
        "stale_anchor" => {
            let mut project_repo_identities = std::collections::HashSet::new();
            if let Ok(identities) = store.list_project_identities_for_projects(&[note.project.clone()]) {
                for ident in identities {
                    let repo_id = ident.repo_identity.trim();
                    if !repo_id.is_empty() {
                        project_repo_identities.insert(repo_id.to_ascii_lowercase());
                    }
                }
            }
            let multi_repo_project = crate::store::is_note_multi_repo_scoped(
                &note.project,
                &repo_dirs,
                &project_repo_identities,
                &note.title,
                &note.content,
            );
            let mut missing =
                rsi::find_missing_anchors_scoped(&note.content, &repo_dirs, multi_repo_project);
            if !multi_repo_project {
                for sym in rsi::find_missing_code_symbols(&note.title, &note.content, &repo_dirs) {
                    if !missing.iter().any(|m| m.eq_ignore_ascii_case(&sym)) {
                        missing.push(sym);
                    }
                }
            }
            stale_missing_anchors = missing.clone();
            context_block.push_str("## 体检问题类型：引用路径或代码符号变动核查\n");
            if missing.is_empty() {
                context_block.push_str("请对照当前仓库真实代码核查笔记中的路径、符号与结论，判断应重写更新、整篇清理或保留解除提醒。\n");
            } else {
                context_block.push_str("以下源码路径或专有符号在绑定目录中未命中：\n");
                for m in &missing {
                    context_block.push_str(&format!("- `{m}`\n"));
                }
            }
            if !repo_dirs.is_empty() {
                let evidence = gather_stale_anchor_repo_evidence(&note.content, &missing, &repo_dirs);
                if !evidence.is_empty() {
                    context_block.push_str("\n## 本地仓库 Git 历史与源码核查证据\n");
                    context_block.push_str(&evidence);
                    context_block.push('\n');
                }
            }
        }
        "recurrence" => {
            context_block.push_str("## 体检问题类型：同类踩坑复发（请强化防错细节并优化 trigger_hint）\n");
            if let Some(cid) = clue_id.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(clues) = store.list_clues(Some("all")) {
                    if let Some(clue) = clues.into_iter().find(|c| c.id == cid) {
                        linked_clue_ids.push(clue.id.clone());
                        context_block.push_str(&format!(
                            "- 复发线索标题：{}\n- 复发线索摘要：{}\n- 关联锚点：{}\n",
                            clue.title,
                            clue.summary,
                            rsi::clean_clue_anchors(&clue.anchors).join(", ")
                        ));
                        if !clue.snippet.trim().is_empty() {
                            context_block.push_str(&format!(
                                "- 现场片段：\n```\n{}\n```\n",
                                truncate_chars(&clue.snippet, 800)
                            ));
                        }
                    }
                }
            }
        }
        "repo_or_skill_dup" => {
            let mut matched_doc_text = String::new();
            let requested_ref = clue_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            if let Some(ref sref) = requested_ref {
                if let Some(slug) = sref.strip_prefix("skill:") {
                    let skill_md = data_dir.join("skills").join(slug).join("SKILL.md");
                    if let Ok(raw) = fs::read_to_string(&skill_md) {
                        dup_source_ref = Some(sref.clone());
                        matched_doc_text = raw;
                    }
                } else if let Some(rel) = sref.strip_prefix("repo:") {
                    for d in &repo_dirs {
                        let candidate_path = Path::new(d).join(rel);
                        if candidate_path.is_file() {
                            if let Ok(raw) = fs::read_to_string(&candidate_path) {
                                dup_source_ref = Some(sref.clone());
                                matched_doc_text = raw;
                                break;
                            }
                        }
                    }
                }
            }
            if dup_source_ref.is_none() {
                let mut pdirs = HashMap::new();
                if !repo_dirs.is_empty() {
                    pdirs.insert(note.project.clone(), repo_dirs.clone());
                }
                if let Some(found) = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs)
                    .into_iter()
                    .find(|c| c.note_id == note.id)
                {
                    dup_source_ref = Some(found.source_ref);
                    matched_doc_text = found.matched_doc;
                }
            }
            if matched_doc_text.trim().is_empty() {
                return Err("未找到对应的仓库文档或托管 Skill 对照内容".to_string());
            }
            let ref_label = dup_source_ref.as_deref().unwrap_or("未知来源");
            context_block.push_str(&format!(
                "## 体检问题类型：与仓库文档/托管 Skill 内容重复核查（对照源：`{ref_label}`）\n"
            ));
            context_block.push_str(&format!(
                "### 对照原文（`{ref_label}`）\n```markdown\n{}\n```\n",
                truncate_chars(&matched_doc_text, 3200)
            ));
        }
        "duplicate_merge" => {
            let partner_id = if let Some(sid) = clue_id.map(str::trim).filter(|s| !s.is_empty()) {
                sid.to_string()
            } else {
                find_duplicate_note_pair_candidates(&store)
                    .into_iter()
                    .find(|c| c.primary_id == note.id)
                    .map(|c| c.secondary_id)
                    .ok_or_else(|| "未找到可归并的同项目重复笔记".to_string())?
            };
            let sec = store.read_note(&partner_id)?;
            if sec.scope != "personal" || sec.pinned {
                return Err("待归并的次要笔记不存在或受置顶保护".to_string());
            }
            context_block.push_str("## 体检问题类型：同项目近义重复笔记归并\n");
            context_block.push_str(&format!(
                "- 待归并次要笔记 ID：`{}`\n- 标题：{}\n- 当前 trigger_hint：{}\n- 命中次数：{}\n",
                sec.id, sec.title, sec.trigger_hint, sec.hit_count
            ));
            context_block.push_str(&format!(
                "\n### 待归并次要笔记正文\n```markdown\n{}\n```\n",
                truncate_chars(&sec.content, 2400)
            ));
            secondary_note_opt = Some(sec);
        }
        "bloat_compact" => {
            let char_count = note.content.chars().count();
            context_block.push_str(&format!(
                "## 体检问题类型：超长臃肿笔记脱水瘦身（当前 {char_count} 字，目标 ≤ 380 字）\n"
            ));
            let repo_docs_digest = collect_repo_agent_docs_digest(
                &store,
                std::slice::from_ref(&note.project),
                2000,
            );
            if !repo_docs_digest.is_empty() {
                context_block.push_str("\n### 该项目仓库 AGENTS.md / CLAUDE.md 摘要（重复段落请直接剔除）\n");
                context_block.push_str(&repo_docs_digest);
                context_block.push('\n');
            }
        }
        other => {
            return Err(format!(
                "不支持的自愈类型: {other}（仅支持 stale_anchor / recurrence / repo_or_skill_dup / duplicate_merge / bloat_compact）"
            ));
        }
    }

    let mut prompt = String::new();
    match heal_kind {
        "stale_anchor" => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库代码核查总编。请结合上方缺失路径/消亡符号、Git 重构历史与当前仓库真实源码，对这篇笔记做三态裁决并仅输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"update\" — 文件已搬家/拆分，或底层逻辑已重构但该避坑主题仍有价值：按当前真实路径与真实代码逻辑整篇重写 `after_text`（≤450字，严禁仅机械改文件名而保留与现存代码矛盾的旧结论！）；\n2. \"decision\": \"delete\" — 旧机制或关键符号已随重构彻底废弃/删除，整篇笔记已过时且继续保留会误导后续开发：设 `after_text` 为 `\"\"`，`title` 填简短清理标题（如 `清理过时笔记：《{}》`），`scene` 写明代码重构/废弃依据；\n3. \"decision\": \"keep\" — 缺失项仅系无碍大局的顺带提及或外部参考，核心结论与现存代码完全吻合无需修改：设 `after_text` 为 `\"\"`，`scene` 写明核查确认仍有效的理由。\n\n",
                note.title
            ));
        }
        "repo_or_skill_dup" => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库去重审编。请将「目标笔记」与上方「仓库 AGENTS.md / CLAUDE.md 或托管 Skill 原文」逐条对照，输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"delete\" — 笔记核心规则/流程已被对照源完全覆盖，或旧笔记含过时行号/旧路径已无独立保留价值：设 `after_text` 为 `\"\"`，`title` 填 `清理重复笔记：《{}》`，`scene` 写明已被哪份文档或 Skill 覆盖；\n2. \"decision\": \"update\" — 仍有少量对照源未收录的独立跨模块暗坑：删掉所有与对照源重复的段落，将纯增量避坑浓缩为 `≤260` 字卡片（含 `# 标题`）写入 `after_text`；\n3. \"decision\": \"keep\" — 实为完全不同的独立外部经验且无重复：设 `after_text` 为 `\"\"`，`scene` 写明保留理由。\n\n",
                note.title
            ));
        }
        "duplicate_merge" => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库同主题归并总编。请对照主笔记与待归并次要笔记全文，输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"update\" — 两篇确属同主题重复或可自然合一：在 `after_text` 中输出融合两篇精华后的主笔记精炼新版 Markdown（含 `# 标题`，≤400 字），系统将同步清理冗余次要笔记；\n2. \"decision\": \"delete\" — 次要笔记内容完全是主笔记的子集，主笔记无需改动即可直接清理次要笔记：设 `after_text` 为 `\"\"`，`scene` 写明次要笔记已被主笔记完全覆盖；\n3. \"decision\": \"keep\" — 两篇实为不同主题、各有独立上下文价值不应合并：设 `after_text` 为 `\"\"`，`scene` 写明差异理由。\n\n"
            ));
        }
        "bloat_compact" => {
            let pinned_rule = if note.pinned {
                "由于该笔记为**置顶笔记**，必须把最关键的硬红线放在正文前 180 字内防止开场摘要截断，且置顶笔记严禁输出 `decision: \"delete\"`；"
            } else {
                "若经核实全部内容已被仓库 `AGENTS.md` 完全覆盖且无独立增量，可输出 `decision: \"delete\"`；"
            };
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库精炼总编。请将这篇超长笔记脱水瘦身并输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"update\" — 剔除与仓库 `AGENTS.md` 重复的段落、读源码即知的目录/签名复述、一次性坐标/Tick/通过率案例以及已由仓内单测保障的冗长禁词枚举，将整篇压缩至 **≤380 字**高密度要点（含 `# 标题`，非空行数 ≥3，总字数 ≥120 字）。{pinned_rule}若原 `# 标题` 与正文当前技术栈明显不符（如正文已是 1Panel+R2 标题却写 Vercel），请同步修正 `# 标题`；\n2. \"decision\": \"delete\" — （仅限非置顶笔记）确认无任何独立有效信息可留存；\n3. \"decision\": \"keep\" — 所有内容确系不可压缩的必要硬规范。\n\n"
            ));
        }
        _ => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库自愈总编。请根据以下体检问题与现有笔记全文，设置 `\"decision\": \"update\"`，输出**整篇归并重写后的完整新版 Markdown JSON**（合并重复项、优先点明根因边界并保持精炼 ≤450 字，不叠加感叹号或长篇叮嘱），严禁返回 JSON 以外的解释文字。\n\n"
            ));
        }
    }
    prompt.push_str(&format!(
        "## 目标笔记\n- note_id: `{}`\n- project: `{}`\n- title: {}\n- 当前 trigger_hint: {}\n- 命中次数: {} · 置顶: {}\n",
        note.id, note.project, note.title, note.trigger_hint, note.hit_count, note.pinned
    ));
    if !repo_dirs.is_empty() {
        prompt.push_str(&format!("- 绑定本地目录: {}\n", repo_dirs.join(" , ")));
    }
    prompt.push_str(&format!(
        "\n### 现有笔记正文\n```markdown\n{}\n```\n\n",
        truncate_chars(&note.content, 3600)
    ));
    prompt.push_str(&context_block);
    if !habits.is_empty() {
        prompt.push_str("\n## 用户整理习惯\n");
        for h in &habits {
            prompt.push_str(&format!("- {}\n", h.rule_text));
        }
    }
    if matches!(
        heal_kind,
        "stale_anchor" | "repo_or_skill_dup" | "duplicate_merge" | "bloat_compact"
    ) {
        prompt.push_str(
            "\n## 输出要求\n返回严格 JSON：`{\"decision\":\"update|delete|keep\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"一句更易被 AI 召回的整篇适用场景（≤38字，delete/keep 时可留空）\",\"scene\":\"本次核查结论与依据（1句话）\",\"summary_points\":[\"2~3条简明中文改动要点（每条≤40字）\"],\"before_text\":\"\",\"after_text\":\"decision=update 时填整篇完整新版 Markdown（含 # 标题）；decision=delete 或 keep 时填 \\\"\\\"\"}`\n",
        );
    } else {
        prompt.push_str(
            "\n## 输出要求\n修订已有中文笔记时，未涉及本次问题的段落尽量逐字保留原文，避免制造整篇冗余 Diff。\n返回严格 JSON：`{\"decision\":\"update\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"一句更易被 AI 召回的整篇适用场景（≤38字）\",\"scene\":\"本次修订背景（1句话）\",\"summary_points\":[\"2~3条简明中文改动要点（每条≤40字）\"],\"before_text\":\"\",\"after_text\":\"融入修订后的整篇完整新版 Markdown（含 # 标题，≤450字）\"}`\n",
        );
    }

    let schema = self_heal_output_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("self-heal-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建自愈临时工作目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };
    let schema_path = temp_dir.join("self_heal_schema.json");
    fs::write(&schema_path, &schema_pretty).map_err(|e| format!("写入 Schema 文件失败: {e}"))?;

    let (raw_stdout, raw_stderr) = invoke_curator_cli(
        &chosen_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )
    .map_err(|err| {
        save_editor_error_log(&data_dir, &chosen_engine.id, &err);
        err
    })?;

    let parsed = parse_self_heal_output(&raw_stdout).map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SELF-HEAL ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id.clone()
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };
    let decision = parsed.decision.trim().to_ascii_lowercase();
    let record_fingerprint = || match heal_kind {
        "stale_anchor" => {
            let fp = build_stale_anchor_fingerprint(&note.id, &stale_missing_anchors);
            store.record_auto_heal_fingerprint(&fp);
        }
        "recurrence" => {
            if let Some(cid) = linked_clue_ids
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .or_else(|| clue_id.map(str::trim).filter(|s| !s.is_empty()))
            {
                let fp = build_recurrence_fingerprint(&note.id, cid);
                store.record_auto_heal_fingerprint(&fp);
            }
        }
        "repo_or_skill_dup" => {
            if let Some(ref sref) = dup_source_ref {
                let fp = build_repo_or_skill_dup_fingerprint(&note.id, note.version, sref);
                store.record_auto_heal_fingerprint(&fp);
            }
        }
        "duplicate_merge" => {
            if let Some(ref sec) = secondary_note_opt {
                let fp = build_duplicate_merge_fingerprint(
                    &note.id,
                    note.version,
                    &sec.id,
                    sec.version,
                );
                store.record_auto_heal_fingerprint(&fp);
            }
        }
        "bloat_compact" => {
            let fp = build_bloat_compact_fingerprint(&note.id, note.version);
            store.record_auto_heal_fingerprint(&fp);
        }
        _ => {}
    };

    if matches!(
        heal_kind,
        "stale_anchor" | "repo_or_skill_dup" | "duplicate_merge" | "bloat_compact"
    ) && decision == "keep"
    {
        if heal_kind == "stale_anchor" {
            store.dismiss_rsi_recurrence("stale_anchor", &note.id)?;
        }
        record_fingerprint();
        let summary = if parsed.scene.trim().is_empty() {
            "核查确认该笔记仍具有独立有效价值，已记录指纹跳过".to_string()
        } else {
            parsed.scene.trim().to_string()
        };
        return Ok(SelfHealResult {
            proposal_id: String::new(),
            title: note.title,
            project: note.project,
            engine_used,
            action: "still_valid".to_string(),
            summary,
        });
    }

    if heal_kind == "duplicate_merge" && decision == "delete" {
        let sec = secondary_note_opt
            .as_ref()
            .ok_or_else(|| "缺少待清理的次要笔记信息".to_string())?;
        let title = if parsed.title.trim().is_empty() {
            format!("清理重复笔记：《{}》", sec.title)
        } else {
            parsed.title.trim().to_string()
        };
        let scene = if parsed.scene.trim().is_empty() {
            format!("内容已完全被《{}》覆盖，自动归档冗余副本", note.title)
        } else {
            parsed.scene.trim().to_string()
        };
        let (before_text, after_text) =
            normalize_whole_note_merge_fields(&store, "清理", &sec.id, "", "");
        let make_sec_input = |force_draft: bool| SubmitChangeInput {
            project: sec.project.clone(),
            kind: "清理".to_string(),
            title: title.clone(),
            scene: scene.clone(),
            note_id: Some(sec.id.clone()),
            target_slug: None,
            before_text: if before_text.is_empty() {
                None
            } else {
                Some(before_text.clone())
            },
            after_text: after_text.clone(),
            trigger_hint: None,
            force_draft: Some(force_draft),
            source_clue_ids: None,
            summary_points: if parsed.summary_points.is_empty() {
                None
            } else {
                Some(parsed.summary_points.clone())
            },
        };
        let submit_res = match store.submit_change(make_sec_input(false)) {
            Ok(res) => res,
            Err(_) => store.submit_change(make_sec_input(true))?,
        };
        record_fingerprint();
        return Ok(SelfHealResult {
            proposal_id: submit_res.proposal.id,
            title: submit_res.proposal.title,
            project: sec.project.clone(),
            engine_used,
            action: "delete_proposed".to_string(),
            summary: scene,
        });
    }

    if matches!(
        heal_kind,
        "stale_anchor" | "repo_or_skill_dup" | "bloat_compact"
    ) && decision == "delete"
    {
        if note.pinned {
            return Err("置顶笔记受保护，不支持自动生成清理提案".to_string());
        }
        let title = if parsed.title.trim().is_empty() {
            format!("清理过时笔记：《{}》", note.title)
        } else {
            parsed.title.trim().to_string()
        };
        let scene = if parsed.scene.trim().is_empty() {
            "核查确认该笔记已过时或被仓库文档/Skill 完全覆盖，建议清理整篇笔记".to_string()
        } else {
            parsed.scene.trim().to_string()
        };
        let raw_before = parsed.before_text.trim();
        let (before_text, after_text) =
            normalize_whole_note_merge_fields(&store, "清理", &note.id, raw_before, "");

        let make_input = |force_draft: bool| SubmitChangeInput {
            project: note.project.clone(),
            kind: "清理".to_string(),
            title: title.clone(),
            scene: scene.clone(),
            note_id: Some(note.id.clone()),
            target_slug: None,
            before_text: if before_text.is_empty() {
                None
            } else {
                Some(before_text.clone())
            },
            after_text: after_text.clone(),
            trigger_hint: None,
            force_draft: Some(force_draft),
            source_clue_ids: if linked_clue_ids.is_empty() {
                None
            } else {
                Some(linked_clue_ids.clone())
            },
            summary_points: if parsed.summary_points.is_empty() {
                None
            } else {
                Some(parsed.summary_points.clone())
            },
        };

        let submit_res = match store.submit_change(make_input(false)) {
            Ok(res) => res,
            Err(_) => store.submit_change(make_input(true))?,
        };
        record_fingerprint();

        return Ok(SelfHealResult {
            proposal_id: submit_res.proposal.id,
            title: submit_res.proposal.title,
            project: note.project,
            engine_used,
            action: "delete_proposed".to_string(),
            summary: scene,
        });
    }

    let title = if parsed.title.trim().is_empty() {
        format!("修订《{}》", note.title)
    } else {
        parsed.title.trim().to_string()
    };
    let scene = if parsed.scene.trim().is_empty() {
        match heal_kind {
            "stale_anchor" => "RSI 源码锚点/符号失效自愈修订".to_string(),
            "repo_or_skill_dup" => "剔除与仓库文档或托管 Skill 重复段落".to_string(),
            "duplicate_merge" => "同项目重复笔记融合精炼".to_string(),
            "bloat_compact" => "超长笔记自动脱水瘦身".to_string(),
            _ => "RSI 同类踩坑复发强化修订".to_string(),
        }
    } else {
        parsed.scene.trim().to_string()
    };
    let raw_before = parsed.before_text.trim();
    let after_text = parsed.after_text.trim().to_string();
    if after_text.is_empty() {
        return Err("AI 引擎未生成有效修订内容，请重试".to_string());
    }
    let (before_text, after_text) = normalize_whole_note_merge_fields(
        &store,
        "修正",
        &note.id,
        raw_before,
        &after_text,
    );

    let make_input = |force_draft: bool| SubmitChangeInput {
        project: note.project.clone(),
        kind: "修正".to_string(),
        title: title.clone(),
        scene: scene.clone(),
        note_id: Some(note.id.clone()),
        target_slug: None,
        before_text: if before_text.is_empty() {
            None
        } else {
            Some(before_text.clone())
        },
        after_text: after_text.clone(),
        trigger_hint: if parsed.trigger_hint.trim().is_empty() {
            None
        } else {
            Some(parsed.trigger_hint.trim().to_string())
        },
        force_draft: Some(force_draft),
        source_clue_ids: if linked_clue_ids.is_empty() {
            None
        } else {
            Some(linked_clue_ids.clone())
        },
        summary_points: if parsed.summary_points.is_empty() {
            None
        } else {
            Some(parsed.summary_points.clone())
        },
    };

    let submit_res = match store.submit_change(make_input(false)) {
        Ok(res) => res,
        Err(_) => store.submit_change(make_input(true))?,
    };

    if heal_kind == "duplicate_merge" {
        if let Some(ref sec) = secondary_note_opt {
            let (sec_before, sec_after) =
                normalize_whole_note_merge_fields(&store, "清理", &sec.id, "", "");
            let sec_title = format!("清理重复笔记：《{}》", sec.title);
            let sec_scene = format!("已与《{}》融合精炼，自动归档冗余副本", note.title);
            let make_sec_clean = |force_draft: bool| SubmitChangeInput {
                project: sec.project.clone(),
                kind: "清理".to_string(),
                title: sec_title.clone(),
                scene: sec_scene.clone(),
                note_id: Some(sec.id.clone()),
                target_slug: None,
                before_text: if sec_before.is_empty() {
                    None
                } else {
                    Some(sec_before.clone())
                },
                after_text: sec_after.clone(),
                trigger_hint: None,
                force_draft: Some(force_draft),
                source_clue_ids: None,
                summary_points: Some(vec![format!("内容已合并入《{}》", note.title)]),
            };
            let _ = match store.submit_change(make_sec_clean(false)) {
                Ok(res) => Ok(res),
                Err(_) => store.submit_change(make_sec_clean(true)),
            };
        }
    }

    record_fingerprint();

    Ok(SelfHealResult {
        proposal_id: submit_res.proposal.id,
        title: submit_res.proposal.title,
        project: note.project,
        engine_used,
        action: "updated".to_string(),
        summary: scene,
    })
}

fn fnv1a_64_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn build_stale_anchor_fingerprint(note_id: &str, missing_anchors: &[String]) -> String {
    let mut anchors: Vec<String> = missing_anchors
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    anchors.sort();
    anchors.dedup();
    format!("stale:{}:{}", note_id.trim(), anchors.join("|"))
}

pub fn build_recurrence_fingerprint(note_id: &str, clue_id: &str) -> String {
    format!("rec:{}:{}", note_id.trim(), clue_id.trim())
}

pub fn build_repo_or_skill_dup_fingerprint(
    note_id: &str,
    version: u32,
    source_ref: &str,
) -> String {
    format!(
        "dupsrc:{}:v{}:{}",
        note_id.trim(),
        version,
        fnv1a_64_hex(source_ref.trim())
    )
}

pub fn build_duplicate_merge_fingerprint(
    primary_id: &str,
    primary_version: u32,
    secondary_id: &str,
    secondary_version: u32,
) -> String {
    format!(
        "dupmerge:{}:v{}:{}:v{}",
        primary_id.trim(),
        primary_version,
        secondary_id.trim(),
        secondary_version
    )
}

pub fn build_bloat_compact_fingerprint(note_id: &str, version: u32) -> String {
    format!("compact:{}:v{}", note_id.trim(), version)
}

pub fn build_skill_issue_fingerprint(
    slug: &str,
    issue_kind: &str,
    related_clue_id: &str,
    detail: &str,
) -> String {
    format!(
        "skill:{}:{}:{}:{}",
        slug.trim().to_ascii_lowercase(),
        issue_kind.trim(),
        related_clue_id.trim(),
        fnv1a_64_hex(detail.trim())
    )
}

fn run_git_stdout_raw(repo_dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_dir).args(args);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn run_git_stdout(repo_dir: &Path, args: &[&str]) -> Option<String> {
    let text = run_git_stdout_raw(repo_dir, args)?;
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 安全门禁：校验绑定仓库是否全部处于默认主分支、无进行中的合并/变基、工作区无未提交 tracked 改动，且最近提交已静默超过 `min_idle_secs`
pub fn is_repo_clean_and_settled_on_default_branch(
    repo_dirs: &[String],
    min_idle_secs: u64,
) -> bool {
    let existing_dirs: Vec<PathBuf> = repo_dirs
        .iter()
        .map(|d| PathBuf::from(d.trim()))
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .collect();
    if existing_dirs.is_empty() {
        return false;
    }

    let now_ts = chrono::Utc::now().timestamp();
    for dir in existing_dirs {
        let Some(raw_git_dir) = run_git_stdout(&dir, &["rev-parse", "--git-dir"]) else {
            return false;
        };
        let git_dir = if Path::new(&raw_git_dir).is_absolute() {
            PathBuf::from(&raw_git_dir)
        } else {
            dir.join(&raw_git_dir)
        };
        for state_marker in ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD"] {
            if git_dir.join(state_marker).exists() {
                return false;
            }
        }

        let Some(branch) = run_git_stdout(&dir, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        else {
            return false;
        };

        if let Some(origin_head) =
            run_git_stdout(&dir, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])
        {
            let default_branch = origin_head
                .split_once('/')
                .map(|(_, b)| b)
                .unwrap_or(origin_head.as_str());
            if branch != default_branch {
                return false;
            }
        } else if !matches!(branch.as_str(), "main" | "master" | "trunk") {
            return false;
        }

        let Some(status_out) =
            run_git_stdout_raw(&dir, &["status", "--porcelain", "--untracked-files=no"])
        else {
            return false;
        };
        if !status_out.is_empty() {
            return false;
        }

        let Some(commit_ts_raw) = run_git_stdout(&dir, &["log", "-1", "--format=%ct"]) else {
            return false;
        };
        let Ok(commit_ts) = commit_ts_raw.parse::<i64>() else {
            return false;
        };
        if now_ts.saturating_sub(commit_ts) < min_idle_secs as i64 {
            return false;
        }
    }

    true
}

#[derive(Debug, Clone, Default)]
pub struct AutoSelfHealPassResult {
    pub proposals_created: usize,
    pub silent_resolved_count: usize,
    pub engine_used: String,
}

enum AutoHealCandidate {
    Note {
        fp: String,
        kind: String,
        note_id: String,
        clue_id: Option<String>,
    },
    Skill {
        fp: String,
        slug: String,
        issue_kind: String,
        clue_id: Option<String>,
        overlap_slug: Option<String>,
    },
}

/// 后台全自动 RSI 健康巡检自愈：受限于待审上限、主分支稳定门禁及指纹去重，最多处理 `max_items` 项
pub fn run_autonomous_rsi_self_heal_pass(
    data_dir: PathBuf,
    max_items: usize,
    min_repo_idle_secs: u64,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<AutoSelfHealPassResult, String> {
    if max_items == 0 || cancel_requested(&cancel) {
        return Ok(AutoSelfHealPassResult::default());
    }

    let store = SevoStore::open(data_dir.clone())?;
    let settings = store.get_automation_settings()?;
    let has_quality_engine = resolve_quality_engine(&store, None).is_ok();
    if !has_quality_engine && settings.mode != "autonomous" {
        return Ok(AutoSelfHealPassResult::default());
    }
    let initial_pending = store
        .list_proposals()?
        .into_iter()
        .filter(|p| p.status == "pending")
        .count();
    if initial_pending >= settings.max_pending_proposals as usize {
        return Ok(AutoSelfHealPassResult::default());
    }

    let report = store.get_rsi_health_report()?;
    let mut project_dirs: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_repo_dirs: Vec<String> = Vec::new();
    for group in store.list_project_mappings()? {
        let dirs: Vec<String> = group
            .paths
            .iter()
            .filter(|p| p.exists)
            .map(|p| p.dir_path.clone())
            .collect();
        if !dirs.is_empty() {
            all_repo_dirs.extend(dirs.iter().cloned());
            project_dirs.insert(group.project, dirs);
        }
    }
    all_repo_dirs.sort();
    all_repo_dirs.dedup();

    let mut project_clean_cache: HashMap<String, bool> = HashMap::new();
    let mut all_repos_clean_cache: Option<bool> = None;
    let mut candidates: Vec<AutoHealCandidate> = Vec::new();
    let mut seen_note_ids: HashSet<String> = HashSet::new();

    if has_quality_engine {
        // Priority 1: 同类踩坑复发
        for item in &report.recurring_pitfalls {
            let note_key = item.note_id.trim();
            if note_key.is_empty() || seen_note_ids.contains(note_key) {
                continue;
            }
            let fp = build_recurrence_fingerprint(&item.note_id, &item.clue_id);
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            seen_note_ids.insert(note_key.to_string());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "recurrence".to_string(),
                note_id: item.note_id.clone(),
                clue_id: Some(item.clue_id.clone()),
            });
        }

        // Priority 2: 失效锚点（需对应项目仓库主分支干净且已静默足够时间）
        for item in &report.stale_anchors {
            let note_key = item.note_id.trim();
            if note_key.is_empty() || seen_note_ids.contains(note_key) {
                continue;
            }
            let fp = build_stale_anchor_fingerprint(&item.note_id, &item.missing_anchors);
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            let repo_ok = *project_clean_cache
                .entry(item.project.clone())
                .or_insert_with(|| {
                    project_dirs
                        .get(&item.project)
                        .map(|dirs| is_repo_clean_and_settled_on_default_branch(dirs, min_repo_idle_secs))
                        .unwrap_or(false)
                });
            if !repo_ok {
                continue;
            }
            seen_note_ids.insert(note_key.to_string());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "stale_anchor".to_string(),
                note_id: item.note_id.clone(),
                clue_id: None,
            });
        }

        // Priority 3: 工作流 Skill 体检（排除仅需同步的 drift；stale_anchor 需仓库干净稳定）
        for item in &report.skill_issues {
            if item.issue_kind == "drift" {
                continue;
            }
            let fp = build_skill_issue_fingerprint(
                &item.slug,
                &item.issue_kind,
                &item.related_clue_id,
                &item.detail,
            );
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            if item.issue_kind == "stale_anchor" {
                let clean = *all_repos_clean_cache.get_or_insert_with(|| {
                    !all_repo_dirs.is_empty()
                        && is_repo_clean_and_settled_on_default_branch(
                            &all_repo_dirs,
                            min_repo_idle_secs,
                        )
                });
                if !clean {
                    continue;
                }
            }
            candidates.push(AutoHealCandidate::Skill {
                fp,
                slug: item.slug.clone(),
                issue_kind: item.issue_kind.clone(),
                clue_id: (!item.related_clue_id.trim().is_empty())
                    .then(|| item.related_clue_id.clone()),
                overlap_slug: (!item.overlap_slug.trim().is_empty())
                    .then(|| item.overlap_slug.clone()),
            });
        }

        // Priority 4: 与仓库 AGENTS.md / CLAUDE.md 或本机已托管 Skill 重复的非置顶笔记
        for dup in find_repo_doc_or_skill_duplicate_candidates(&store, &project_dirs) {
            if seen_note_ids.contains(&dup.note_id) {
                continue;
            }
            let fp = build_repo_or_skill_dup_fingerprint(
                &dup.note_id,
                dup.note_version,
                &dup.source_ref,
            );
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            seen_note_ids.insert(dup.note_id.clone());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "repo_or_skill_dup".to_string(),
                note_id: dup.note_id,
                clue_id: Some(dup.source_ref),
            });
        }

        // Priority 5: 同项目近义重复笔记自动归并
        for pair in find_duplicate_note_pair_candidates(&store) {
            if seen_note_ids.contains(&pair.primary_id)
                || seen_note_ids.contains(&pair.secondary_id)
            {
                continue;
            }
            let fp = build_duplicate_merge_fingerprint(
                &pair.primary_id,
                pair.primary_version,
                &pair.secondary_id,
                pair.secondary_version,
            );
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            seen_note_ids.insert(pair.primary_id.clone());
            seen_note_ids.insert(pair.secondary_id.clone());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "duplicate_merge".to_string(),
                note_id: pair.primary_id,
                clue_id: Some(pair.secondary_id),
            });
        }

        // Priority 6: 超长臃肿笔记（> 480 字，含置顶与非置顶）自动脱水瘦身
        for bloat in find_bloat_note_candidates(&store) {
            if seen_note_ids.contains(&bloat.note_id) {
                continue;
            }
            let fp = build_bloat_compact_fingerprint(&bloat.note_id, bloat.note_version);
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            seen_note_ids.insert(bloat.note_id.clone());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "bloat_compact".to_string(),
                note_id: bloat.note_id,
                clue_id: None,
            });
        }
    }

    let mut out = AutoSelfHealPassResult::default();
    let mut processed = 0usize;

    for cand in candidates {
        if processed >= max_items || cancel_requested(&cancel) {
            break;
        }
        let current_pending = store
            .list_proposals()?
            .into_iter()
            .filter(|p| p.status == "pending")
            .count();
        if current_pending >= settings.max_pending_proposals as usize {
            break;
        }

        let (fp, res) = match cand {
            AutoHealCandidate::Note {
                fp,
                kind,
                note_id,
                clue_id,
            } => (
                fp,
                self_heal_rsi_note(
                    data_dir.clone(),
                    &kind,
                    &note_id,
                    clue_id.as_deref(),
                    None,
                ),
            ),
            AutoHealCandidate::Skill {
                fp,
                slug,
                issue_kind,
                clue_id,
                overlap_slug,
            } => (
                fp,
                self_heal_rsi_skill(
                    data_dir.clone(),
                    &slug,
                    &issue_kind,
                    clue_id.as_deref(),
                    overlap_slug.as_deref(),
                    None,
                ),
            ),
        };

        match res {
            Ok(heal_res) => {
                store.record_auto_heal_fingerprint(&fp);
                if !heal_res.engine_used.is_empty() {
                    out.engine_used = heal_res.engine_used;
                }
                if heal_res.action == "still_valid" {
                    out.silent_resolved_count += 1;
                } else if !heal_res.proposal_id.is_empty() {
                    out.proposals_created += 1;
                }
                processed += 1;
            }
            Err(err) => {
                eprintln!("[sevo-auto-heal] 跳过/中止后台自愈：{err}");
                break;
            }
        }
    }

    // Priority 4: 自主演进模式下，对满足曝光阈值且零命中的沉睡笔记生成清理提案（每次最多 2 篇）
    if settings.mode == "autonomous" && !cancel_requested(&cancel) {
        let mut dormant_created = 0usize;
        for item in &report.dormant_notes {
            if dormant_created >= 2 || cancel_requested(&cancel) {
                break;
            }
            let current_pending = store
                .list_proposals()?
                .into_iter()
                .filter(|p| p.status == "pending")
                .count();
            if current_pending >= settings.max_pending_proposals as usize {
                break;
            }
            let note_key = item.note_id.trim();
            if note_key.is_empty() || seen_note_ids.contains(note_key) {
                continue;
            }
            let fp = format!("dormant:{note_key}");
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            let Ok(note) = store.read_note(&item.note_id) else {
                continue;
            };
            if note.scope != "personal" || note.pinned {
                continue;
            }
            let title = format!("清理沉睡笔记：《{}》", item.title);
            let scene = format!(
                "累计曝光 {} 场仍保持 0 次命中，自动归档精简上下文",
                item.exposed_count
            );
            let summary_points = vec!["累计曝光满 25 场仍零命中，自动归档精简上下文".to_string()];
            let make_input = |force_draft: bool| SubmitChangeInput {
                project: note.project.clone(),
                kind: "清理".to_string(),
                title: title.clone(),
                scene: scene.clone(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some(note.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(force_draft),
                source_clue_ids: None,
                summary_points: Some(summary_points.clone()),
            };
            let submit_res = match store.submit_change(make_input(false)) {
                Ok(res) => Ok(res),
                Err(_) => store.submit_change(make_input(true)),
            };
            if submit_res.is_ok() {
                store.record_auto_heal_fingerprint(&fp);
                out.proposals_created += 1;
                dormant_created += 1;
            }
        }
    }

    Ok(out)
}

#[derive(Debug, Deserialize)]
struct RawSkillHealOutput {
    #[serde(default)]
    title: String,
    #[serde(default, alias = "triggerHint")]
    trigger_hint: String,
    #[serde(default)]
    scene: String,
    #[serde(default, alias = "skillMarkdown")]
    skill_markdown: String,
    #[serde(default, alias = "summaryPoints")]
    summary_points: Vec<String>,
}

fn skill_heal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "trigger_hint", "scene", "skill_markdown"],
        "properties": {
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "skill_markdown": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            }
        }
    })
}

fn parse_skill_heal_output(raw: &str) -> Result<RawSkillHealOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSkillHealOutput>(trimmed) {
        if !parsed.skill_markdown.trim().is_empty() {
            return Ok(parsed);
        }
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_skill_heal_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_skill_heal_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的 Skill 自愈修订 JSON".to_string())
}

#[derive(Debug, Deserialize)]
struct RawSynthesizeSkillOutput {
    #[serde(default)]
    eligible: bool,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default, alias = "triggerHint")]
    trigger_hint: String,
    #[serde(default)]
    scene: String,
    #[serde(default, alias = "skillMarkdown")]
    skill_markdown: String,
    #[serde(default, alias = "summaryPoints")]
    summary_points: Vec<String>,
}

fn synthesize_skill_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["eligible", "reason", "slug", "title", "trigger_hint", "scene", "skill_markdown"],
        "properties": {
            "eligible": { "type": "boolean" },
            "reason": { "type": "string" },
            "slug": { "type": "string" },
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "skill_markdown": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            }
        }
    })
}

fn parse_synthesize_skill_output(raw: &str) -> Result<RawSynthesizeSkillOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSynthesizeSkillOutput>(trimmed) {
        return Ok(parsed);
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_synthesize_skill_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_synthesize_skill_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的工作流 Skill 提炼 JSON".to_string())
}

fn sanitize_generated_skill_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if let Some(stripped) = trimmed.strip_prefix("sevo-") {
        stripped.trim_matches('-').to_string()
    } else {
        trimmed
    }
}

/// RSI 工作流 Skill 自愈闭环：针对锚点失效、流程踩坑复发或触发重叠，调用总编模型生成新版 SKILL.md 提案等待人工审批
pub fn self_heal_rsi_skill(
    data_dir: PathBuf,
    slug: &str,
    issue_kind: &str,
    clue_id: Option<&str>,
    overlap_slug: Option<&str>,
    preferred_engine: Option<&str>,
) -> Result<SelfHealResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("升级工作流 Skill")?;
    let store = SevoStore::open(data_dir.clone())?;
    let clean_slug = slug.trim().to_ascii_lowercase();
    let detail = skill_hub::read_workflow_skill(&data_dir, &clean_slug)?;
    let chosen_engine = resolve_quality_engine(&store, preferred_engine)?;
    let habits = store.list_habits().unwrap_or_default();

    let mut repo_dirs: Vec<String> = Vec::new();
    if let Ok(groups) = store.list_project_mappings() {
        for g in groups {
            for p in g.paths {
                if p.exists {
                    repo_dirs.push(p.dir_path);
                }
            }
        }
    }
    repo_dirs.sort();
    repo_dirs.dedup();

    let heal_kind = issue_kind.trim();
    let mut context_block = String::new();
    let mut linked_clue_ids: Vec<String> = Vec::new();

    match heal_kind {
        "stale_anchor" => {
            let missing = rsi::find_missing_anchors(&detail.content, &repo_dirs);
            context_block.push_str("## 体检问题类型：Skill 引用的源码/脚本锚点失效\n");
            if missing.is_empty() {
                context_block.push_str("请检查 SKILL.md 中引用的脚本、配置或源码路径，移除已失效路径并替换为当前仓库真实路径或通用说明。\n");
            } else {
                context_block.push_str("以下路径在已绑定本地仓库中不存在：\n");
                for m in &missing {
                    context_block.push_str(&format!("- `{m}`\n"));
                }
                context_block.push_str("请在修订后的 SKILL.md 中修正或移除过时路径引用，保证步骤仍然可直接执行。\n");
            }
        }
        "post_use_correction" => {
            context_block.push_str("## 体检问题类型：工作流踩坑复发（需将避坑防错检查补入 SOP）\n");
            if let Some(cid) = clue_id.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(clues) = store.list_clues(Some("all")) {
                    if let Some(clue) = clues.into_iter().find(|c| c.id == cid) {
                        linked_clue_ids.push(clue.id.clone());
                        context_block.push_str(&format!(
                            "- 关联纠正/报错线索：{}\n- 摘要：{}\n- 涉及锚点：{}\n",
                            clue.title,
                            clue.summary,
                            rsi::clean_clue_anchors(&clue.anchors).join(", ")
                        ));
                        if !clue.snippet.trim().is_empty() {
                            context_block.push_str(&format!(
                                "- 现场片段：\n```\n{}\n```\n",
                                truncate_chars(&clue.snippet, 1000)
                            ));
                        }
                    }
                }
            }
        }
        "overlap" => {
            context_block.push_str("## 体检问题类型：与另一工作流 Skill 触发描述高度重叠\n");
            if let Some(other_slug) = overlap_slug.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(other) = skill_hub::read_workflow_skill(&data_dir, other_slug) {
                    context_block.push_str(&format!(
                        "- 重叠兄弟 Skill: `{}` ({})\n- 兄弟 Skill 当前触发描述：{}\n- 兄弟 Skill 摘要：\n```markdown\n{}\n```\n",
                        other.slug,
                        other.name,
                        other.description,
                        truncate_chars(&other.content, 1000)
                    ));
                }
            }
            context_block.push_str("请收紧并明确当前 Skill 的 YAML frontmatter `description` 触发条件与「何时不用」边界，避免与兄弟 Skill 误触发。\n");
        }
        other => {
            return Err(format!(
                "不支持的 Skill 自愈类型: {other}（仅支持 stale_anchor / post_use_correction / overlap；镜像漂移请直接执行一键同步）"
            ));
        }
    }

    let mut prompt = String::new();
    prompt.push_str(&format!(
        "{INTERNAL_RUN_MARKER}\n你是 Sevo 工作流 Skill 自愈总编。请针对以下客观体检问题，对现有 `SKILL.md` 进行精准修订，输出完整、可直接落地的新版 `SKILL.md`（保留或完善 YAML frontmatter 的 `name` 与 `description`），严禁返回 JSON 以外的解释文字。\n\n## 撰写与 Diff 纪律\n1. **中文撰写规范**：除非用户习惯偏好另有明确要求，`SKILL.md` 的各级标题、适用场景、执行步骤、避坑红线以及 YAML frontmatter 的 `description` **必须统一使用简明清晰的中文撰写**（CLI 命令、参数标志、路径、环境变量与代码标识符保持反引号英文原样）；若原 `SKILL.md` 为英文，本次一并整理为结构清晰的精炼中文版（≤150 行）。\n2. **最小改动纪律**：若原 `SKILL.md` 已是中文，未涉及本次问题的原有章节必须**逐字保留原文**，严禁无故改写措辞制造整篇冗余 Diff！\n\n"
    ));
    prompt.push_str(&format!(
        "## 目标工作流 Skill\n- slug: `{}`\n- name: {}\n- 当前触发描述: {}\n",
        detail.slug, detail.name, detail.description
    ));
    prompt.push_str(&format!(
        "\n### 当前 SKILL.md 全文\n```markdown\n{}\n```\n\n",
        truncate_chars(&detail.content, 5000)
    ));
    prompt.push_str(&context_block);
    if !habits.is_empty() {
        prompt.push_str("\n## 用户习惯偏好\n");
        for h in &habits {
            prompt.push_str(&format!("- {}\n", h.rule_text));
        }
    }
    prompt.push_str(
        "\n## 输出要求\n返回严格 JSON：`{\"title\":\"简洁修订提案标题\",\"trigger_hint\":\"一句精准的中文 Skill 触发条件 description（含适用与不适用边界，≤120字）\",\"scene\":\"本次自愈修订原因（1句话）\",\"summary_points\":[\"2~4条简明中文改动要点，每条≤42字，直接点明新增/修改/删减的核心内容\"],\"skill_markdown\":\"修订后的完整 SKILL.md 正文（含 frontmatter、明确步骤清单与校验点）\"}`\n",
    );

    let schema = skill_heal_output_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("skill-heal-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建 Skill 自愈临时目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };
    let schema_path = temp_dir.join("skill_heal_schema.json");
    fs::write(&schema_path, &schema_pretty).map_err(|e| format!("写入 Schema 文件失败: {e}"))?;

    let (raw_stdout, raw_stderr) = invoke_curator_cli(
        &chosen_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )
    .map_err(|err| {
        save_editor_error_log(&data_dir, &chosen_engine.id, &err);
        err
    })?;

    let parsed = parse_skill_heal_output(&raw_stdout).map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SKILL-HEAL ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;

    let title = if parsed.title.trim().is_empty() {
        format!("修订工作流 Skill《{}》", detail.name)
    } else {
        parsed.title.trim().to_string()
    };
    let scene = if parsed.scene.trim().is_empty() {
        match heal_kind {
            "stale_anchor" => "RSI Skill 失效锚点自愈修订".to_string(),
            "overlap" => "RSI Skill 触发边界去重修订".to_string(),
            _ => "RSI Skill 流程踩坑复发强化修订".to_string(),
        }
    } else {
        parsed.scene.trim().to_string()
    };
    let trigger_hint = if parsed.trigger_hint.trim().is_empty() {
        detail.description.clone()
    } else {
        parsed.trigger_hint.trim().to_string()
    };
    let skill_markdown = parsed.skill_markdown.trim().to_string();
    if skill_markdown.is_empty() {
        return Err("AI 引擎未生成有效 SKILL.md 修订内容，请重试".to_string());
    }

    let proposal = store.submit_skill_proposal(
        &detail.slug,
        "修正",
        &title,
        "工作流Skill",
        &scene,
        &detail.content,
        &skill_markdown,
        &trigger_hint,
        if linked_clue_ids.is_empty() {
            None
        } else {
            Some(&linked_clue_ids)
        },
        if parsed.summary_points.is_empty() {
            None
        } else {
            Some(parsed.summary_points.as_slice())
        },
    )?;

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    Ok(SelfHealResult {
        proposal_id: proposal.id,
        title: proposal.title,
        project: proposal.project,
        engine_used,
        action: "updated".to_string(),
        summary: scene,
    })
}

/// 从近期项目经验与线索中提炼可复用多步骤工作流 Skill（带严格 ≥3 步 SOP 准入门槛，进入提案审批队列）
pub fn synthesize_workflow_skill(
    data_dir: PathBuf,
    project: Option<&str>,
    focus_hint: Option<&str>,
    preferred_engine: Option<&str>,
) -> Result<SelfHealResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("总结工作流 Skill")?;
    let store = SevoStore::open(data_dir.clone())?;
    let chosen_engine = resolve_quality_engine(&store, preferred_engine)?;
    let habits = store.list_habits().unwrap_or_default();

    let project_filter = project
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "全部" && *s != "all");
    let focus = focus_hint.map(str::trim).unwrap_or("");

    let existing_skills = skill_hub::get_skill_hub_state(&data_dir, &store)
        .map(|s| s.workflow_skills)
        .unwrap_or_default();

    // 收集相关笔记（最多 12 条）
    let mut notes = store.search_notes(None, project_filter, Some("personal"))?;
    notes.truncate(12);
    let mut note_blocks = Vec::new();
    for item in &notes {
        if let Ok(full) = store.read_note(&item.id) {
            note_blocks.push(format!(
                "### [{}] {}\n- trigger_hint: {}\n{}\n",
                full.project,
                full.title,
                full.trigger_hint,
                truncate_chars(&full.content, 700)
            ));
        }
    }

    // 收集近期线索（最多 18 条，优先未丢弃的）
    let mut clues = store.list_clues(Some("all")).unwrap_or_default();
    clues.retain(|c| c.status != "dismissed");
    if let Some(proj) = project_filter {
        clues.retain(|c| c.project == proj || c.project == "通用");
    }
    clues.truncate(18);
    let linked_clue_ids: Vec<String> = clues.iter().take(6).map(|c| c.id.clone()).collect();

    if note_blocks.is_empty() && clues.is_empty() && focus.is_empty() {
        return Err("当前范围内暂无足够的项目笔记或近期线索可供总结工作流 Skill".to_string());
    }

    let mut prompt = String::new();
    prompt.push_str(&format!(
        "{INTERNAL_RUN_MARKER}\n你是 Sevo 工作流 Skill 架构师。请审视以下已有笔记与近期会话线索，判断是否已经沉淀出**真正可复用、多步骤（≥3 个明确步骤）、含校验点与避坑检查的标准作业流程（SOP）**。\n\n"
    ));
    prompt.push_str("## 严守准入门槛（宁缺毋滥）\n");
    prompt.push_str("1. 如果素材只是零散知识点、单条命令、偏好事实或一次性排错，必须返回 `\"eligible\": false` 并在 `reason` 中说明原因，绝不要强行凑一个低质量 Skill。\n");
    prompt.push_str("2. 如果某主题已经存在功能相近的托管 Skill，必须复用其既有 `slug` 做增量升级修订，绝不要重复造轮子。\n");
    prompt.push_str("3. 新建 `slug` 必须为小写英文短横线风格（如 `release-desktop-app`），严禁以 `sevo-` 开头。\n");
    prompt.push_str("4. 生成的 `skill_markdown` 须包含 YAML frontmatter（`name`、`description`）、清晰分步流程（≥3 步）、防错红线与最终验证清单。\n");
    prompt.push_str("5. 除非用户习惯另有指定，生成的 `SKILL.md` 正文与 `description` 统一使用简明清晰的中文撰写（命令、标志与代码标识符保持英文原样），总行数精炼控制在 150 行以内。\n\n");

    if let Some(proj) = project_filter {
        prompt.push_str(&format!("## 指定聚焦项目\n- `{proj}`\n\n"));
    }
    if !focus.is_empty() {
        prompt.push_str(&format!("## 用户指定的流程主题/方向\n- {focus}\n\n"));
    }

    if !existing_skills.is_empty() {
        prompt.push_str("## 现有已托管工作流 Skills（避免重复，优先复用 slug 升级）\n");
        for sk in &existing_skills {
            prompt.push_str(&format!(
                "- `{}` ({}): {}\n",
                sk.slug, sk.name, sk.description
            ));
        }
        prompt.push('\n');
    }

    if !note_blocks.is_empty() {
        prompt.push_str("## 已有项目知识笔记\n");
        for nb in &note_blocks {
            prompt.push_str(nb);
            prompt.push('\n');
        }
    }

    if !clues.is_empty() {
        prompt.push_str("## 近期线索与实战避坑记录\n");
        for c in &clues {
            prompt.push_str(&format!(
                "- [{} | {}] {}：{}\n",
                c.project,
                c.signal_kind,
                c.title,
                truncate_chars(&c.summary, 240)
            ));
        }
        prompt.push('\n');
    }

    if !habits.is_empty() {
        prompt.push_str("## 用户习惯偏好\n");
        for h in &habits {
            prompt.push_str(&format!("- {}\n", h.rule_text));
        }
        prompt.push('\n');
    }

    prompt.push_str(
        "## 输出要求\n仅返回严格 JSON：`{\"eligible\":true/false,\"reason\":\"判断理由或不可提炼原因\",\"slug\":\"kebab-case-slug\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"精准中文触发描述 description（≤120字）\",\"scene\":\"本次总结沉淀背景（1句话）\",\"summary_points\":[\"2~4条简明中文要点，概括该 Skill 的核心流程与防错红线\"],\"skill_markdown\":\"完整 SKILL.md 内容（eligible=false 时留空）\"}`\n",
    );

    let schema = synthesize_skill_output_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("skill-synth-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建 Skill 提炼临时目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };
    let schema_path = temp_dir.join("skill_synth_schema.json");
    fs::write(&schema_path, &schema_pretty).map_err(|e| format!("写入 Schema 文件失败: {e}"))?;

    let (raw_stdout, raw_stderr) = invoke_curator_cli(
        &chosen_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )
    .map_err(|err| {
        save_editor_error_log(&data_dir, &chosen_engine.id, &err);
        err
    })?;

    let parsed = parse_synthesize_skill_output(&raw_stdout).map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SKILL-SYNTH ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;

    if !parsed.eligible {
        let reason = if parsed.reason.trim().is_empty() {
            "当前素材尚未形成可复用的多步骤工作流 SOP，暂不建议新建工作流 Skill（继续留在普通笔记中更合适）"
                .to_string()
        } else {
            format!("未达到工作流 Skill 准入门槛：{}", parsed.reason.trim())
        };
        return Err(reason);
    }

    let slug = sanitize_generated_skill_slug(&parsed.slug);
    if slug.is_empty() {
        return Err("AI 引擎生成的 Skill slug 不合法，请重试或补充主题说明".to_string());
    }
    let skill_markdown = parsed.skill_markdown.trim().to_string();
    if skill_markdown.is_empty() {
        return Err("AI 引擎未生成有效 SKILL.md 正文，请重试".to_string());
    }

    let existing_detail = skill_hub::read_workflow_skill(&data_dir, &slug).ok();
    let (kind, before_text) = match existing_detail {
        Some(existing) => ("修正", existing.content),
        None => ("新增", String::new()),
    };

    let title = if parsed.title.trim().is_empty() {
        if kind == "修正" {
            format!("升级工作流 Skill《{slug}》")
        } else {
            format!("新建工作流 Skill《{slug}》")
        }
    } else {
        parsed.title.trim().to_string()
    };
    let scene = if parsed.scene.trim().is_empty() {
        if let Some(proj) = project_filter {
            format!("从「{proj}」近期经验与避坑线索沉淀标准工作流 Skill")
        } else {
            "从近期高频经验与避坑线索沉淀标准工作流 Skill".to_string()
        }
    } else {
        parsed.scene.trim().to_string()
    };
    let trigger_hint = parsed.trigger_hint.trim().to_string();
    let target_project = project_filter.unwrap_or("工作流Skill");

    let proposal = store.submit_skill_proposal(
        &slug,
        kind,
        &title,
        target_project,
        &scene,
        &before_text,
        &skill_markdown,
        &trigger_hint,
        if linked_clue_ids.is_empty() {
            None
        } else {
            Some(&linked_clue_ids)
        },
        if parsed.summary_points.is_empty() {
            None
        } else {
            Some(parsed.summary_points.as_slice())
        },
    )?;

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    Ok(SelfHealResult {
        proposal_id: proposal.id,
        title: proposal.title,
        project: proposal.project,
        engine_used,
        action: if kind == "新增" {
            "created".to_string()
        } else {
            "updated".to_string()
        },
        summary: scene,
    })
}

#[derive(Debug, Deserialize)]
struct RawProjectOrganizeOutput {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    suggestions: Vec<RawProjectOrganizeSuggestion>,
}

#[derive(Debug, Deserialize)]
struct RawProjectOrganizeSuggestion {
    action: String,
    #[serde(default, alias = "targetProject")]
    target_project: String,
    #[serde(default, alias = "sourceProjects")]
    source_projects: Vec<String>,
    #[serde(default, alias = "dirPaths")]
    dir_paths: Vec<String>,
    #[serde(default)]
    reason: String,
}

fn project_organize_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "suggestions"],
        "properties": {
            "summary": { "type": "string" },
            "suggestions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["action", "target_project", "source_projects", "dir_paths", "reason"],
                    "properties": {
                        "action": { "type": "string", "enum": ["bind_repos", "rename_project"] },
                        "target_project": { "type": "string" },
                        "source_projects": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "dir_paths": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "reason": { "type": "string" }
                    }
                }
            }
        }
    })
}

fn parse_project_organize_output(raw: &str) -> Result<RawProjectOrganizeOutput, String> {
    let trimmed = strip_code_fences(raw);

    if let Ok(parsed) = serde_json::from_str::<RawProjectOrganizeOutput>(trimmed) {
        if raw.contains("\"suggestions\"") {
            return Ok(parsed);
        }
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.get("suggestions").is_some() {
            if let Ok(parsed) = serde_json::from_value::<RawProjectOrganizeOutput>(val.clone()) {
                return Ok(parsed);
            }
        }
        for key in [
            "structured_output",
            "result",
            "response",
            "output",
            "text",
            "content",
            "message",
        ] {
            if let Some(inner) = val.get(key) {
                if inner.is_object() && inner.get("suggestions").is_some() {
                    if let Ok(parsed) =
                        serde_json::from_value::<RawProjectOrganizeOutput>(inner.clone())
                    {
                        return Ok(parsed);
                    }
                }
                if let Some(inner_str) = inner.as_str() {
                    if let Ok(parsed) = parse_project_organize_output(inner_str) {
                        return Ok(parsed);
                    }
                }
            }
        }
    }

    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_project_organize_output(slice) {
                return Ok(parsed);
            }
        }
    }

    Err("未能从 AI 输出中解析出合法的项目整理建议 JSON".to_string())
}

fn sanitize_project_organize_suggestions(
    raw_items: Vec<RawProjectOrganizeSuggestion>,
    repos: &[DiscoveredRepo],
    existing_projects: &HashSet<String>,
) -> Vec<ProjectOrganizeSuggestion> {
    let mut repo_by_lower: HashMap<String, &DiscoveredRepo> = HashMap::new();
    for repo in repos {
        repo_by_lower.insert(repo.dir_path.trim().to_lowercase(), repo);
    }

    let mut result = Vec::new();

    for item in raw_items {
        let action = item.action.trim();
        let target_project = item.target_project.trim().to_string();
        if target_project.is_empty() {
            continue;
        }
        let reason = truncate_chars(item.reason.trim(), 60);

        match action {
            "bind_repos" => {
                let mut seen_paths = HashSet::new();
                let mut valid_paths = Vec::new();
                let mut any_needs_change = false;
                for raw_path in item.dir_paths {
                    let key = raw_path.trim().to_lowercase();
                    if let Some(repo) = repo_by_lower.get(&key) {
                        if seen_paths.insert(key) {
                            if repo.mapped_project.as_deref() != Some(target_project.as_str()) {
                                any_needs_change = true;
                            }
                            valid_paths.push(repo.dir_path.clone());
                        }
                    }
                }
                if !valid_paths.is_empty() && any_needs_change {
                    result.push(ProjectOrganizeSuggestion {
                        action: "bind_repos".to_string(),
                        target_project,
                        source_projects: Vec::new(),
                        dir_paths: valid_paths,
                        reason,
                    });
                }
            }
            "rename_project" => {
                let mut seen_src = HashSet::new();
                let mut valid_sources = Vec::new();
                for raw_src in item.source_projects {
                    let clean = raw_src.trim();
                    if clean.is_empty() || clean == target_project {
                        continue;
                    }
                    if existing_projects.contains(clean) && seen_src.insert(clean.to_string()) {
                        valid_sources.push(clean.to_string());
                    }
                }
                if !valid_sources.is_empty() {
                    result.push(ProjectOrganizeSuggestion {
                        action: "rename_project".to_string(),
                        target_project,
                        source_projects: valid_sources,
                        dir_paths: Vec::new(),
                        reason,
                    });
                }
            }
            _ => {}
        }
    }

    result
}

pub fn suggest_project_organization(
    data_dir: PathBuf,
    root_dir: Option<String>,
    engine: Option<String>,
) -> Result<ProjectOrganizePlan, String> {
    let _guard = OrganizeProjectsGuard::acquire()?;

    let store = SevoStore::open(data_dir.clone())?;
    let mappings = store.list_project_mappings()?;
    let all_projects = store.list_projects()?;
    let discovered_repos = store.discover_git_repos(root_dir.as_deref(), 3)?;

    let existing_project_set: HashSet<String> = mappings
        .iter()
        .map(|g| g.project.clone())
        .chain(all_projects.iter().cloned())
        .filter(|s| !s.trim().is_empty())
        .collect();

    if discovered_repos.is_empty() && existing_project_set.len() <= 1 {
        return Ok(ProjectOrganizePlan {
            engine_used: String::new(),
            summary: "当前项目与本地目录已较整洁，暂无需整理。".to_string(),
            scanned_repo_count: 0,
            suggestions: Vec::new(),
        });
    }

    let chosen_engine = resolve_quality_engine(&store, engine.as_deref())?;

    let mapped_names: HashSet<&str> = mappings.iter().map(|g| g.project.as_str()).collect();
    let unmapped_projects: Vec<&String> = all_projects
        .iter()
        .filter(|p| !p.trim().is_empty() && !mapped_names.contains(p.as_str()))
        .collect();

    let payload = json!({
        "mapped_projects": mappings.iter().take(60).map(|g| json!({
            "project": g.project,
            "paths": g.paths.iter().map(|p| &p.dir_path).collect::<Vec<_>>(),
            "noteCount": g.note_count,
            "clueCount": g.clue_count,
        })).collect::<Vec<_>>(),
        "unmapped_auto_projects": unmapped_projects.iter().take(60).collect::<Vec<_>>(),
        "discovered_git_repos": discovered_repos.iter().take(120).map(|r| json!({
            "repoName": r.repo_name,
            "dirPath": r.dir_path,
            "mappedProject": r.mapped_project,
        })).collect::<Vec<_>>(),
    });

    let prompt = format!(
        "{INTERNAL_RUN_MARKER}\n\
你正在协助用户整理本地知识库的项目与 Git 仓库目录映射。\n\
请分析以下已有项目和本机扫描到的 Git 仓库，给出高把握的归类与合并建议，输出严格符合 JSON Schema 的纯 JSON 对象。\n\n\
## 整理原则\n\
1. 同一个业务产品下的多端/多模块仓库（例如 foo、foo-web、foo-mobile、foo-api、foo-pack、foo-wxt，或同一产品目录下高度关联的仓库），使用 `bind_repos` 合并归入同一个简洁主项目名（优先沿用已有主项目名，其次取公共主前缀如 `foo`）。\n\
2. 未绑定但明显属于某个已有项目的仓库，也可用 `bind_repos` 归入该项目。\n\
3. 如果 `unmapped_auto_projects` 或 `mapped_projects` 中存在明显碎片化/重复的项目名（例如某个主项目的子仓库名、大小写重复或旧名），使用 `rename_project` 合并到主项目名。\n\
4. 保持克制：只提有明确把握的建议；彼此无关的独立仓库不要强行合并，单个独立 Git 仓库若默认按仓库名归类即可也无需多余绑定。\n\
5. 严格约束：`dir_paths` 必须原样取自 `discovered_git_repos[].dirPath`，禁止编造或改写路径；`source_projects` 必须原样取自已有项目名且不能等于 `target_project`。\n\
6. `summary` 用 1 句简明中文概括结果；每条 `reason` 不超过 25 字。若无需整理，`suggestions` 返回空数组 `[]`。\n\n\
## 当前项目与仓库数据\n\
```json\n{}\n```\n",
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
    );

    let tmp_dir = std::env::temp_dir().join(format!(
        "sevo-organize-{}-{}",
        std::process::id(),
        Local::now().timestamp_millis()
    ));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建项目整理临时工作目录失败: {e}"))?;
    let _tmp_guard = TempDirGuard {
        path: tmp_dir.clone(),
    };

    let schema_val = project_organize_output_schema();
    let schema_compact = serde_json::to_string(&schema_val)
        .map_err(|e| format!("序列化项目整理 Schema 失败: {e}"))?;
    let schema_path = tmp_dir.join("project_organize_schema.json");
    fs::write(&schema_path, &schema_compact)
        .map_err(|e| format!("写入项目整理 Schema 失败: {e}"))?;

    let (raw_out, raw_err) = match invoke_curator_cli(
        &chosen_engine,
        &tmp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    ) {
        Ok(res) => res,
        Err(err) => {
            save_editor_error_log(&data_dir, &chosen_engine.id, &err);
            return Err(err);
        }
    };

    let parsed = match parse_project_organize_output(&raw_out) {
        Ok(p) => p,
        Err(parse_err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!(
                    "project_organize parse_err={parse_err}\n--- stdout ---\n{raw_out}\n--- stderr ---\n{raw_err}"
                ),
            );
            return Err(format!(
                "AI 整理返回格式解析失败（已记录日志到 ~/.sevo/logs/editor_last_error.txt）：{parse_err}"
            ));
        }
    };

    let suggestions =
        sanitize_project_organize_suggestions(parsed.suggestions, &discovered_repos, &existing_project_set);

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    let summary = if !parsed.summary.trim().is_empty() {
        truncate_chars(parsed.summary.trim(), 120)
    } else if suggestions.is_empty() {
        "当前项目与仓库映射已较清晰，暂无需要合并的项目。".to_string()
    } else {
        format!("发现 {} 项可合并整理的项目建议", suggestions.len())
    };

    Ok(ProjectOrganizePlan {
        engine_used,
        summary,
        scanned_repo_count: discovered_repos.len(),
        suggestions,
    })
}

#[derive(Debug, Deserialize)]
struct TriageOutput {
    decisions: Vec<TriageDecision>,
}

#[derive(Debug, Deserialize)]
struct TriageDecision {
    clue_id: String,
    /// "keep" | "dismiss"
    verdict: String,
    #[serde(default)]
    priority: u8,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    related_note_id: String,
    #[serde(default)]
    related_skill_slug: String,
}

fn triage_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "decisions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "clue_id": { "type": "string" },
                        "verdict": { "type": "string", "enum": ["keep", "dismiss"] },
                        "priority": { "type": "integer", "minimum": 1, "maximum": 5 },
                        "reason": { "type": "string" },
                        "related_note_id": {
                            "type": "string",
                            "description": "若该排障/纠正线索与 existing_notes_index 中某篇已有笔记属于同一坑点的语义复发或补充，填入该精确 note_id；否则填 \"\""
                        },
                        "related_skill_slug": {
                            "type": "string",
                            "description": "若该排障/纠正线索确实暴露了 managed_skills_index 中某工作流 Skill 的漏步/踩坑，填入该精确 slug；否则填 \"\""
                        }
                    },
                    "required": [
                        "clue_id",
                        "verdict",
                        "priority",
                        "reason",
                        "related_note_id",
                        "related_skill_slug"
                    ],
                    "additionalProperties": false
                }
            }
        },
        "required": ["decisions"],
        "additionalProperties": false
    })
}

fn parse_triage_output(raw: &str) -> Result<TriageOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("快模型返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<TriageOutput>(trimmed) {
        return Ok(parsed);
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(s) = val.get("result").and_then(|v| v.as_str()) {
            let inner = strip_code_fences(s);
            if let Ok(parsed) = serde_json::from_str::<TriageOutput>(inner) {
                return Ok(parsed);
            }
        }
        if let Some(obj) = val.get("structured_output") {
            if let Ok(parsed) = serde_json::from_value::<TriageOutput>(obj.clone()) {
                return Ok(parsed);
            }
        }
        if let Some(s) = val.get("content").and_then(|v| v.as_str()) {
            let inner = strip_code_fences(s);
            if let Ok(parsed) = serde_json::from_str::<TriageOutput>(inner) {
                return Ok(parsed);
            }
        }
    }
    let unfenced = strip_code_fences(trimmed);
    if let Ok(parsed) = serde_json::from_str::<TriageOutput>(unfenced) {
        return Ok(parsed);
    }
    // 逐个 `{` 使用流式 JSON 反序列化器扫描合法的 TriageOutput，免疫前后说明文字中的其他花括号（如代码片段 `{foo}`）
    for (idx, ch) in unfenced.char_indices() {
        if ch == '{' {
            let mut stream =
                serde_json::Deserializer::from_str(&unfenced[idx..]).into_iter::<TriageOutput>();
            if let Some(Ok(parsed)) = stream.next() {
                return Ok(parsed);
            }
        }
    }
    Err("未能从快模型返回内容中解析出有效的初筛 JSON".to_string())
}

/// 解析「高质量模型（主力/总编）」槽位：支持显式 engine_override，否则读取对称槽位 `quality_engine_id + quality_model`，再回退首个可用连接。
pub fn resolve_quality_engine(
    store: &SevoStore,
    engine_override: Option<&str>,
) -> Result<CuratorEngineInfo, String> {
    let settings = store.get_automation_settings().unwrap_or_default();
    let engines = list_curator_engines(store)?;

    let explicit = engine_override.map(str::trim).filter(|s| !s.is_empty());
    let mut chosen = if let Some(req_id) = explicit {
        engines
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(req_id) && e.available)
            .cloned()
            .ok_or_else(|| format!("指定的模型连接 `{req_id}` 不可用，请检查配置与本机状态"))?
    } else if !settings.quality_engine_id.trim().is_empty() {
        engines
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(settings.quality_engine_id.trim()) && e.available)
            .cloned()
            .or_else(|| engines.iter().find(|e| e.preferred && e.available).cloned())
            .or_else(|| engines.iter().find(|e| e.available).cloned())
            .ok_or_else(|| {
                "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                    .to_string()
            })?
    } else {
        engines
            .iter()
            .find(|e| e.preferred && e.available)
            .cloned()
            .or_else(|| engines.iter().find(|e| e.available).cloned())
            .ok_or_else(|| {
                "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                    .to_string()
            })?
    };

    if explicit.is_none() && !settings.quality_model.trim().is_empty() {
        chosen.model = settings.quality_model.trim().to_string();
    }
    if explicit.is_none() && !settings.quality_reasoning_effort.trim().is_empty() {
        chosen.reasoning_effort = settings.quality_reasoning_effort.trim().to_string();
    }
    Ok(chosen)
}

/// 解析「快模型（批量初筛）」槽位：读取 `fast_engine_id + fast_model`；未指定连接时自动复用高质量模型连接。
pub fn resolve_fast_engine(store: &SevoStore) -> Result<CuratorEngineInfo, String> {
    let settings = store.get_automation_settings().unwrap_or_default();
    let engines = list_curator_engines(store)?;

    let mut chosen = if !settings.fast_engine_id.trim().is_empty() {
        engines
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(settings.fast_engine_id.trim()) && e.available)
            .cloned()
            .or_else(|| resolve_quality_engine(store, None).ok())
    } else {
        resolve_quality_engine(store, None).ok()
    }
    .ok_or_else(|| {
        "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
            .to_string()
    })?;

    if !settings.fast_model.trim().is_empty() {
        chosen.model = settings.fast_model.trim().to_string();
    } else if settings.fast_engine_id.trim().is_empty() && !settings.quality_model.trim().is_empty()
    {
        chosen.model = settings.quality_model.trim().to_string();
    }
    if !settings.fast_reasoning_effort.trim().is_empty() {
        chosen.reasoning_effort = settings.fast_reasoning_effort.trim().to_string();
    } else if settings.fast_engine_id.trim().is_empty() {
        chosen.reasoning_effort = settings.quality_reasoning_effort.trim().to_string();
    }
    Ok(chosen)
}

fn clue_is_task_delegation_or_spec(clue: &Clue) -> bool {
    if clue.signal_kind != "用户纠正" {
        return false;
    }
    let body = clue
        .snippet
        .strip_prefix("[用户纠正]\n")
        .unwrap_or(&clue.snippet);
    let user_part = body.split("\n\n[助手结论]").next().unwrap_or(body).trim();
    !user_part.is_empty() && is_task_delegation_or_spec_prompt(user_part)
}

fn build_triage_prompt(payload: &Value) -> String {
    format!(
        "{INTERNAL_RUN_MARKER}\n\
你是一名极速、冷静的工程知识库「初筛分诊员」。\n\
请对下面这批原始会话线索逐条判断：哪些值得交给高质量总编深度核实并沉淀进知识库（`keep`），哪些属于噪音应直接静音归档（`dismiss`），并顺手识别是否存在真实的「已有笔记/工作流 Skill 踩坑复发」。\n\n\
## 判定标准\n\
1. 必须 `dismiss`（宁缺毋滥，积极去噪）：\n\
   - 未完结排查过程与中间播报（如「已定位原因，先跑一下单测」「正在运行类型检查/测试/构建/等待结果」「已推送 main」「探针已就绪」）；\n\
   - **已经随代码修复完结的一次性局部业务 Bug 或单次对局/用例现场数据**（如特定坐标、某局 tick 战报、`24/26 通过` 等，这类归宿应是 `git commit` 而非知识库）；\n\
   - **纯复述代码/类型事实与机械规则**：凡仅复述当前仓库函数签名、结构体字段、目录树或配置默认值（读代码即知且无隐蔽陷阱），或可由编译器、类型检查或单测直接拦截且不涉跨会话外部环境陷阱的局部规则，一律 `dismiss`；\n\
   - 当次任务派工单、功能需求规格书或单次发版抬号指令（如「任务：将版本号升至 x.y.z…」「某某功能规格说明」），这类属于一次性任务指令而非跨会话长期规则；\n\
   - 一次性迁移待办清单、偶发环境命令、缺乏跨会话长期复用价值的琐事；\n\
   - 与 `existing_notes_index` 中已有笔记结论完全一致且没有任何新信息（非踩坑复发）；\n\
   - 已被绑定仓库 `AGENTS.md / CLAUDE.md`（见 `repo_agent_docs_digest`）或本机已托管 `Skill`（见 `managed_skills_index`）明确涵盖的模块职责、流程或规范（除非暴露了文档未覆盖的新增暗坑或流程漏步）；\n\
   - 明显命中 `user_dismissal_preferences` 中用户反复忽略过的同类噪音。\n\
2. 必须 `keep`（并打 1~5 分，5 分最高）：\n\
   - 代码本身无法自解释且跨会话仍易重犯的架构契约、环境陷阱、工具边界或稳定可复用解决方案（通常 3~5 分）；\n\
   - 用户明确提出的持久规则、偏好、审美/术语红线或避坑要求（通常 4~5 分）；\n\
   - `外部记忆`（如 `tspace_memory` 等）中包含 `existing_notes_index` 尚未覆盖的新增条目或规则（请仔细核对 `snippet_preview` 末尾是否新增了尚未入库的规则，切勿只看首行误杀）；\n\
   - 已有笔记虽已记录但本次再次踩中同一坑点或暴露了遗漏场景（保留 `keep` 以便总编升级原笔记）。\n\
3. 顺手识别复发关联（严格基于真实技术语义，宁空勿猜，绝不按「完成/更新/运行」等通用动词凑数；**单点声明式规则/边界归笔记（`related_note_id`），多步标准操作流程补步归现有工作流 Skill（`related_skill_slug`），二者互斥不要同时填写**）：\n\
   - `related_note_id`：仅当该排障/纠正线索确实与 `existing_notes_index` 中某篇笔记属于**同一技术机制或同一坑点的复发/补充**时，填入该精确 `note_id`；无关或跨项目不相关时必须填 `\"\"`。\n\
   - `related_skill_slug`：仅当该排障/纠正线索确实是在执行或讨论 `managed_skills_index` 中某个具体工作流 Skill 时发生的**漏步、命令过时或流程踩坑**时，填入该精确 `slug`；跨领域无关（如游戏策略代码 vs 社媒发布 CLI）时必须填 `\"\"`。\n\
4. 严禁编造 `clue_id`、`note_id` 或 `slug`；`reason` 用不超过 24 字的简明中文说明理由。\n\
5. 除结构化提交工具 `submit_result`（若当前环境提供）外，严禁调用任何文件读取、搜索或命令执行工具。\n\n\
## 待初筛数据\n\
```json\n{}\n```\n",
        serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string())
    )
}

pub fn triage_pending_clues(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    project_filter: Option<String>,
    max_batch: Option<usize>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<TriageResult, String> {
    triage_pending_clues_with_progress(data_dir, clue_ids, project_filter, max_batch, None, None, cancel)
}

/// 使用快模型（批量初筛）对未初筛待处理线索做批量去噪与优先级打分（支持实时进度推送）：
/// - 过程态废话、一次性琐事、已完全被现有笔记覆盖的线索自动归档（可随时一键恢复）；
/// - 真正有长期复用价值的踩坑/规范/纠偏保留并标记 1..5 优先级，供高质量模型精准提炼。
pub fn triage_pending_clues_with_progress(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    project_filter: Option<String>,
    max_batch: Option<usize>,
    run_id: Option<&str>,
    progress: Option<TriageProgressSink>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<TriageResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("快模型初筛线索")?;
    let run_id_owned = run_id.unwrap_or("").to_string();
    let emit = |phase: &str,
                engine: &str,
                message: String,
                processed: usize,
                total: usize,
                kept: usize,
                dismissed: usize,
                percent: u8| {
        if let Some(ref sink) = progress {
            sink(TriageProgressEvent {
                run_id: run_id_owned.clone(),
                phase: phase.to_string(),
                engine: engine.to_string(),
                message,
                processed,
                total,
                kept,
                dismissed,
                percent: percent.min(100),
            });
        }
    };

    let store = SevoStore::open(data_dir.clone())?;
    let batch_limit = max_batch.unwrap_or(MAX_TRIAGE_CLUES_PER_BATCH).clamp(1, 40);

    let pending_all = store.list_clues(Some("pending"))?;
    let proj_clean = project_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "全部");

    let mut pre_dismissed_count = 0usize;
    let batch: Vec<Clue> = match clue_ids {
        Some(ref ids) if !ids.is_empty() => {
            let id_set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
            pending_all
                .into_iter()
                .filter(|c| id_set.contains(c.id.as_str()))
                .take(batch_limit)
                .collect()
        }
        _ => {
            let mut filtered = Vec::new();
            for c in pending_all
                .into_iter()
                .filter(|c| c.triage_status.trim().is_empty())
                .filter(|c| proj_clean.map(|p| c.project == p).unwrap_or(true))
            {
                if clue_is_task_delegation_or_spec(&c) {
                    if store
                        .apply_clue_triage_with_relations(
                            &c.id,
                            false,
                            0,
                            "派生子会话派单或规格说明",
                            "",
                            "",
                        )
                        .unwrap_or(false)
                    {
                        pre_dismissed_count += 1;
                    }
                    continue;
                }
                filtered.push(c);
                if filtered.len() >= batch_limit {
                    break;
                }
            }
            filtered
        }
    };

    if batch.is_empty() {
        if pre_dismissed_count > 0 {
            emit(
                "done",
                "rule-filter",
                format!("初筛完成：保留 0 条 · 规则过滤归档 {pre_dismissed_count} 条"),
                pre_dismissed_count,
                pre_dismissed_count,
                0,
                pre_dismissed_count,
                100,
            );
            return Ok(TriageResult {
                scanned_count: pre_dismissed_count,
                kept_count: 0,
                dismissed_count: pre_dismissed_count,
                engine_used: "rule-filter".to_string(),
                warnings: Vec::new(),
            });
        }
        return Err("当前没有未初筛的待处理线索".to_string());
    }

    let chosen_engine = resolve_fast_engine(&store)?;
    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id.clone()
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };
    let batch_total = batch.len();
    emit(
        "preparing",
        &engine_used,
        format!("正在组装本批 {batch_total} 条线索与项目索引…"),
        0,
        batch_total,
        0,
        0,
        10,
    );

    // 收集相关项目的现有笔记标题 + 触发场景（仅轻量索引，不传全文，保证快模型极速省 Token）
    let mut projects_in_batch: Vec<String> = Vec::new();
    for c in &batch {
        if !projects_in_batch.iter().any(|p| p == &c.project) {
            projects_in_batch.push(c.project.clone());
        }
    }
    if !projects_in_batch.iter().any(|p| p == "通用") {
        projects_in_batch.push("通用".to_string());
    }

    let mut existing_index: Vec<Value> = Vec::new();
    let mut valid_note_ids: HashSet<String> = HashSet::new();
    for proj in &projects_in_batch {
        if let Ok(notes) = store.search_notes(None, Some("personal"), Some(proj)) {
            for n in notes.into_iter().take(25) {
                if valid_note_ids.insert(n.id.clone()) {
                    existing_index.push(json!({
                        "note_id": n.id,
                        "project": n.project,
                        "title": n.title,
                        "trigger_hint": n.trigger_hint,
                    }));
                }
            }
        }
    }

    let managed_skills = skill_hub::list_managed_skill_summaries(&data_dir);
    let mut canonical_skill_by_lower: HashMap<String, String> = HashMap::new();
    let skills_index: Vec<Value> = managed_skills
        .into_iter()
        .take(30)
        .map(|(slug, name, description)| {
            canonical_skill_by_lower.insert(slug.to_ascii_lowercase(), slug.clone());
            json!({
                "slug": slug,
                "name": name,
                "description": truncate_chars(&description, 160),
            })
        })
        .collect();

    let dismissal_feedback = store.list_dismissal_feedback(10).unwrap_or_default();
    let dismissed_rsi_pairs_vec = store.list_recent_dismissed_rsi_pairs(24);
    let dismissed_rsi_pairs_set = store.list_dismissed_rsi_pairs_pub();
    let feedback_json: Vec<Value> = dismissal_feedback
        .iter()
        .map(|f| {
            json!({
                "project": f.project,
                "kind": f.kind,
                "title": f.title,
            })
        })
        .collect();

    let clues_json: Vec<Value> = batch
        .iter()
        .map(|c| {
            json!({
                "clue_id": c.id,
                "project": c.project,
                "signal_kind": c.signal_kind,
                "title": c.title,
                "summary": c.summary,
                "snippet_preview": truncate_chars(&c.snippet, 380),
                "anchors": c.anchors.iter().take(5).collect::<Vec<_>>(),
            })
        })
        .collect();

    let repo_docs_digest = collect_repo_agent_docs_digest(&store, &projects_in_batch, 1800);
    let payload = json!({
        "clues": clues_json,
        "existing_notes_index": existing_index,
        "managed_skills_index": skills_index,
        "repo_agent_docs_digest": repo_docs_digest,
        "user_dismissal_preferences": feedback_json,
        "dismissed_recurrence_pairs": dismissed_rsi_pairs_vec,
    });

    let prompt = build_triage_prompt(&payload);

    let tmp_dir = std::env::temp_dir().join(format!(
        "sevo-triage-{}-{}",
        std::process::id(),
        Local::now().timestamp_millis()
    ));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建快模型初筛临时工作目录失败: {e}"))?;
    let _tmp_guard = TempDirGuard {
        path: tmp_dir.clone(),
    };

    let schema_val = triage_output_schema();
    let schema_compact = serde_json::to_string(&schema_val)
        .map_err(|e| format!("序列化初筛 Schema 失败: {e}"))?;
    let schema_path = tmp_dir.join("triage_schema.json");
    fs::write(&schema_path, &schema_compact)
        .map_err(|e| format!("写入初筛 Schema 失败: {e}"))?;

    emit(
        "calling_model",
        &engine_used,
        format!("已发送 {batch_total} 条线索至快模型，等待分级判定…"),
        0,
        batch_total,
        0,
        0,
        30,
    );

    let (raw_out, raw_err) = match invoke_curator_cli(
        &chosen_engine,
        &tmp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        cancel,
    ) {
        Ok(res) => res,
        Err(err) => {
            save_editor_error_log(&data_dir, &chosen_engine.id, &err);
            emit("error", &engine_used, err.clone(), 0, batch_total, 0, 0, 100);
            return Err(err);
        }
    };

    emit(
        "parsing",
        &engine_used,
        "已收到模型响应，正在解析分级结果…".to_string(),
        0,
        batch_total,
        0,
        0,
        75,
    );

    let parsed = match parse_triage_output(&raw_out) {
        Ok(p) => p,
        Err(parse_err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!(
                    "triage parse_err={parse_err}\n--- stdout ---\n{raw_out}\n--- stderr ---\n{raw_err}"
                ),
            );
            let msg = format!(
                "快模型初筛返回格式解析失败（已记录日志到 ~/.sevo/logs/editor_last_error.txt）：{parse_err}"
            );
            emit("error", &engine_used, msg.clone(), 0, batch_total, 0, 0, 100);
            return Err(msg);
        }
    };

    let valid_ids: HashSet<&str> = batch.iter().map(|c| c.id.as_str()).collect();
    let mut handled: HashSet<String> = HashSet::new();
    let mut kept_count = 0usize;
    let mut dismissed_count = 0usize;
    let mut warnings = Vec::new();

    for dec in parsed.decisions {
        let cid = dec.clue_id.trim();
        if !valid_ids.contains(cid) || !handled.insert(cid.to_string()) {
            continue;
        }
        let verdict = dec.verdict.trim().to_ascii_lowercase();
        let reason = if dec.reason.trim().is_empty() {
            if verdict == "keep" {
                "快模型初筛保留".to_string()
            } else {
                "快模型初筛判定低价值噪音".to_string()
            }
        } else {
            dec.reason.trim().to_string()
        };
        let rel_note_id = {
            let candidate = dec.related_note_id.trim();
            let dismissed_pair =
                dismissed_rsi_pairs_set.contains(&format!("{cid}:{}", candidate.to_ascii_lowercase()));
            if !candidate.is_empty() && valid_note_ids.contains(candidate) && !dismissed_pair {
                candidate.to_string()
            } else {
                String::new()
            }
        };
        let rel_skill_slug = {
            let candidate = dec.related_skill_slug.trim().to_ascii_lowercase();
            let dismissed_pair = dismissed_rsi_pairs_set.contains(&format!("{cid}:{candidate}"));
            if dismissed_pair {
                String::new()
            } else {
                canonical_skill_by_lower
                    .get(&candidate)
                    .cloned()
                    .unwrap_or_default()
            }
        };
        let final_note_id = if !rel_skill_slug.is_empty() {
            String::new()
        } else {
            rel_note_id
        };
        match verdict.as_str() {
            "keep" => {
                let prio = if dec.priority == 0 { 3 } else { dec.priority.clamp(1, 5) };
                if store.apply_clue_triage_with_relations(
                    cid,
                    true,
                    prio,
                    &reason,
                    &final_note_id,
                    &rel_skill_slug,
                )? {
                    kept_count += 1;
                }
            }
            "dismiss" => {
                if store.apply_clue_triage_with_relations(
                    cid,
                    false,
                    0,
                    &reason,
                    &final_note_id,
                    &rel_skill_slug,
                )? {
                    dismissed_count += 1;
                }
            }
            other => {
                warnings.push(format!("忽略未知初筛判定 `{other}` (clue={cid})"));
            }
        }
        let processed = handled.len();
        let pct = 78 + ((processed * 20) / batch_total.max(1)).min(20) as u8;
        emit(
            "saving",
            &engine_used,
            format!("正在落盘分级结果 ({processed}/{batch_total})…"),
            processed,
            batch_total,
            kept_count,
            dismissed_count,
            pct,
        );
    }

    let missing_count = batch.len().saturating_sub(handled.len());
    if missing_count > 0 {
        warnings.push(format!(
            "有 {missing_count} 条线索未被快模型覆盖，已保持原待处理状态"
        ));
    }

    let total_scanned = batch.len() + pre_dismissed_count;
    let total_dismissed = dismissed_count + pre_dismissed_count;
    emit(
        "done",
        &engine_used,
        format!("初筛完成：保留 {kept_count} 条 · 去噪归档 {total_dismissed} 条"),
        batch_total,
        batch_total,
        kept_count,
        total_dismissed,
        100,
    );

    Ok(TriageResult {
        scanned_count: total_scanned,
        kept_count,
        dismissed_count: total_dismissed,
        engine_used,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_curator_output_direct_envelope_and_fences() {
        // 1. Direct JSON
        let direct = r#"{"actions":[{"decision":"dismiss","source_clue_ids":["clue-1"],"reason":"琐事","kind":"","project":"","title":"","scene":"","target_note_id":"","target_slug":"","before_text":"","after_text":""}]}"#;
        let parsed = parse_curator_output(direct).expect("parse direct");
        assert_eq!(parsed.actions.len(), 1);
        assert_eq!(parsed.actions[0].decision, "dismiss");

        // 2. Wrapped CLI JSON envelope with markdown code fence inside result string
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"actions\":[{\"decision\":\"propose\",\"source_clue_ids\":[\"clue-2\"],\"reason\":\"\",\"kind\":\"新增\",\"project\":\"Sevo\",\"title\":\"测试提案\",\"scene\":\"排障沉淀\",\"target_note_id\":\"\",\"target_slug\":\"test-slug\",\"before_text\":\"\",\"after_text\":\"- 结论先行\",\"trigger_hint\":\"排查总编解析异常时阅读\"}]}\n```"
        })
        .to_string();
        let parsed2 = parse_curator_output(&wrapped).expect("parse wrapped");
        assert_eq!(parsed2.actions.len(), 1);
        assert_eq!(parsed2.actions[0].decision, "propose");
        assert_eq!(parsed2.actions[0].title, "测试提案");
        assert_eq!(parsed2.actions[0].trigger_hint, "排查总编解析异常时阅读");

        // 3. `dismiss` with `kind: "不适用"` (schema-compliant) also parses cleanly
        let dismiss_na = r#"{"actions":[{"decision":"dismiss","source_clue_ids":["clue-3"],"reason":"重复线索","kind":"不适用","project":"","title":"","scene":"","target_note_id":"","target_slug":"","before_text":"","after_text":"","trigger_hint":"","summary_points":[]}]}"#;
        let parsed3 = parse_curator_output(dismiss_na).expect("parse dismiss 不适用");
        assert_eq!(parsed3.actions.len(), 1);
        assert_eq!(parsed3.actions[0].decision, "dismiss");
        assert_eq!(parsed3.actions[0].kind, "不适用");
    }

    #[test]
    fn test_curator_schema_has_no_empty_enums_and_prompt_matches() {
        fn collect_enums(val: &Value, out: &mut Vec<String>) {
            match val {
                Value::Object(map) => {
                    if let Some(arr) = map.get("enum").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                out.push(s.to_string());
                            }
                        }
                    }
                    for v in map.values() {
                        collect_enums(v, out);
                    }
                }
                Value::Array(arr) => {
                    for v in arr {
                        collect_enums(v, out);
                    }
                }
                _ => {}
            }
        }

        let schema = build_curator_json_schema();
        let mut enum_vals = Vec::new();
        collect_enums(&schema, &mut enum_vals);
        assert!(
            enum_vals.iter().all(|s| !s.is_empty()),
            "schema enum must not contain empty strings: {enum_vals:?}"
        );
        assert!(enum_vals.iter().any(|s| s == "不适用"));

        let prompt = build_curator_prompt_with_rsi_feedback(&[], &[], &[], &[], &[], &[]);
        assert!(prompt.contains("`dismiss` 时 `kind` 填 `\"不适用\"`"));
    }

    #[test]
    fn test_single_flight_guard_blocks_concurrent_and_releases() {
        {
            let _g1 = SingleFlightGuard::acquire_labeled("核查笔记代码").expect("first acquire");
            assert_eq!(
                current_curator_task_label().as_deref(),
                Some("核查笔记代码")
            );
            let err = SingleFlightGuard::acquire()
                .err()
                .expect("second acquire must fail");
            assert!(err.contains("正在提炼线索中"));
            assert!(err.contains("核查笔记代码"));
            assert!(is_busy_conflict_error(&err));
        }
        // Released after drop
        assert_eq!(current_curator_task_label(), None);
        let _g2 = SingleFlightGuard::acquire().expect("re-acquire after drop");
        assert_eq!(current_curator_task_label().as_deref(), Some("提炼任务"));
    }

    #[test]
    fn test_list_curator_engines_presets_and_custom_override() {
        let dir = std::env::temp_dir().join(format!("sevo-curator-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = SevoStore::open(dir.clone()).expect("open test store");

        let engines = list_curator_engines(&store).expect("list presets");
        assert!(engines.len() >= 13);
        assert_eq!(engines[0].id, "antigravity");
        assert_eq!(engines[0].protocol, "acp");
        assert_eq!(
            engines[0].args,
            vec![
                "acp".to_string(),
                "--include-default-customizations=false".to_string()
            ]
        );
        assert!(engines.iter().any(|e| e.id == "gemini" && e.args == vec!["--acp"]));
        assert!(engines.iter().any(|e| e.id == "kimi" && e.args == vec!["acp"]));
        assert!(engines.iter().any(|e| e.id == "opencode" && e.args == vec!["acp"]));
        assert!(engines.iter().any(|e| e.id == "codex" && e.protocol == "cli_codex"));
        let preferred_count = engines.iter().filter(|e| e.preferred).count();
        assert!(preferred_count <= 1);

        // Save custom ACP engine with model and verify persistence + reset/delete
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "my-custom-acp".to_string(),
                label: "自研 ACP 助手".to_string(),
                protocol: "acp".to_string(),
                command: "my-acp-bin".to_string(),
                args: vec!["--acp".to_string(), "--strict".to_string()],
                env: BTreeMap::from([("ACP_MODE".to_string(), "readonly".to_string())]),
                model: "my-model-pro".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: "测试自定义 ACP".to_string(),
            })
            .expect("save custom engine");
        store
            .save_curator_engine_models_cache(
                "my-custom-acp",
                &[crate::models::CuratorModelOption {
                    id: "my-model-pro".to_string(),
                    label: "My Model Pro".to_string(),
                    description: String::new(),
                }],
            )
            .expect("cache models");
        let after_add = list_curator_engines(&store).expect("list after add");
        let added = after_add
            .iter()
            .find(|e| e.id == "my-custom-acp")
            .expect("custom engine present");
        assert!(!added.builtin);
        assert_eq!(added.args, vec!["--acp", "--strict"]);
        assert_eq!(added.env.get("ACP_MODE").map(String::as_str), Some("readonly"));
        assert_eq!(added.model, "my-model-pro");
        assert_eq!(added.available_models.len(), 1);

        store
            .delete_curator_engine_override("my-custom-acp")
            .expect("delete custom engine");
        let after_del = list_curator_engines(&store).expect("list after del");
        assert!(!after_del.iter().any(|e| e.id == "my-custom-acp"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cli_builtin_model_candidates_and_silent_discover_guards() {
        let dir = std::env::temp_dir().join(format!("sevo-cli-models-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data_dir = dir.join("data");
        let home_dir = dir.join("home");
        fs::create_dir_all(home_dir.join(".claude")).expect("create .claude");
        fs::create_dir_all(home_dir.join(".codex")).expect("create .codex");

        let store = SevoStore::open(data_dir.clone()).expect("open test store");
        let engines = list_curator_engines(&store).expect("list presets");

        let claude = engines.iter().find(|e| e.id == "claude").expect("claude preset");
        let claude_ids: Vec<&str> = claude.available_models.iter().map(|m| m.id.as_str()).collect();
        assert!(claude_ids.contains(&"sonnet"));
        assert!(claude_ids.contains(&"opus"));
        assert!(claude_ids.contains(&"haiku"));

        let codex = engines.iter().find(|e| e.id == "codex").expect("codex preset");
        let codex_ids: Vec<&str> = codex.available_models.iter().map(|m| m.id.as_str()).collect();
        assert!(codex_ids.contains(&"gpt-5.4"));
        assert!(codex_ids.contains(&"gpt-5.3-codex"));
        assert!(codex_ids.contains(&"gpt-5.4-mini"));

        // Verify reading custom configured models from ~/.claude/settings.json and ~/.codex/config.toml
        fs::write(
            home_dir.join(".claude").join("settings.json"),
            r#"{"model": "claude-sonnet-4-5"}"#,
        )
        .expect("write claude settings");
        fs::write(
            home_dir.join(".codex").join("config.toml"),
            "model = \"gpt-5.3-codex\"\n",
        )
        .expect("write codex config");

        let claude_with_home = default_cli_models_with_home("claude", "cli_claude", Some(&home_dir));
        assert_eq!(claude_with_home[0].id, "claude-sonnet-4-5");
        assert_eq!(claude_with_home.len(), 4);

        let codex_with_home = default_cli_models_with_home("codex", "cli_codex", Some(&home_dir));
        assert_eq!(codex_with_home[0].id, "gpt-5.3-codex");
        assert_eq!(codex_with_home.len(), 3);

        // Verify remote HTTP API with empty api_key returns empty Ok without making network calls
        assert!(is_local_base_url("http://127.0.0.1:11434/v1"));
        assert!(is_local_base_url("http://localhost:8080/v1"));
        assert!(!is_local_base_url("https://api.deepseek.com/v1"));

        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "remote-no-key".to_string(),
                label: "Remote No Key".to_string(),
                protocol: "openai_api".to_string(),
                command: "http".to_string(),
                args: vec![],
                env: BTreeMap::new(),
                model: String::new(),
                base_url: "https://api.deepseek.com/v1".to_string(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .expect("save remote no key");
        let discovered =
            discover_curator_engine_models(data_dir.clone(), "remote-no-key").expect("silent empty");
        assert!(discovered.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_and_sanitize_project_organize_output() {
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"summary\":\"识别到弹幕工具系列多仓库\",\"suggestions\":[{\"action\":\"bind_repos\",\"target_project\":\"danmaku-catcher\",\"source_projects\":[],\"dir_paths\":[\"/work/danmaku-catcher\",\"/work/danmaku-catcher-mobile\",\"/work/hallucinated-repo\"],\"reason\":\"同属弹幕工具多端仓库\"},{\"action\":\"rename_project\",\"target_project\":\"danmaku-catcher\",\"source_projects\":[\"danmaku-catcher-mobile\",\"danmaku-catcher\",\"non-existent\"],\"dir_paths\":[],\"reason\":\"归并子仓库碎片项目名\"}]}\n```"
        })
        .to_string();

        let parsed = parse_project_organize_output(&wrapped).expect("parse wrapped organize output");
        assert_eq!(parsed.suggestions.len(), 2);

        let repos = vec![
            DiscoveredRepo {
                dir_path: "/work/danmaku-catcher".to_string(),
                repo_name: "danmaku-catcher".to_string(),
                mapped_project: None,
                remote_identity: None,
                matched_by_remote: false,
            },
            DiscoveredRepo {
                dir_path: "/work/danmaku-catcher-mobile".to_string(),
                repo_name: "danmaku-catcher-mobile".to_string(),
                mapped_project: None,
                remote_identity: None,
                matched_by_remote: false,
            },
        ];
        let existing: HashSet<String> = ["danmaku-catcher", "danmaku-catcher-mobile"]
            .into_iter()
            .map(String::from)
            .collect();

        let sanitized = sanitize_project_organize_suggestions(parsed.suggestions, &repos, &existing);
        assert_eq!(sanitized.len(), 2);
        assert_eq!(sanitized[0].action, "bind_repos");
        assert_eq!(
            sanitized[0].dir_paths,
            vec![
                "/work/danmaku-catcher".to_string(),
                "/work/danmaku-catcher-mobile".to_string()
            ]
        );
        assert_eq!(sanitized[1].action, "rename_project");
        assert_eq!(
            sanitized[1].source_projects,
            vec!["danmaku-catcher-mobile".to_string()]
        );
    }

    #[test]
    fn test_parse_triage_output_and_fast_engine_resolution() {
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"decisions\":[{\"clue_id\":\"c1\",\"verdict\":\"keep\",\"priority\":5,\"reason\":\"明确用户纠正规范\"},{\"clue_id\":\"c2\",\"verdict\":\"dismiss\",\"priority\":1,\"reason\":\"过程态单测播报\"}]}\n```"
        })
        .to_string();
        let parsed = parse_triage_output(&wrapped).expect("parse triage output");
        assert_eq!(parsed.decisions.len(), 2);
        assert_eq!(parsed.decisions[0].verdict, "keep");
        assert_eq!(parsed.decisions[0].priority, 5);
        assert_eq!(parsed.decisions[1].verdict, "dismiss");

        // Verify noisy prose containing stray `{...}` before and after JSON still parses cleanly
        let noisy = "分析过程：涉及配置对象 `{foo: 1}`，初筛结果如下：\n{\"decisions\":[{\"clue_id\":\"c9\",\"verdict\":\"keep\",\"priority\":4,\"reason\":\"包含真实锚点\"}]}\n备注：已过滤 `{bar}` 噪音。";
        let parsed_noisy = parse_triage_output(noisy).expect("parse noisy triage output");
        assert_eq!(parsed_noisy.decisions.len(), 1);
        assert_eq!(parsed_noisy.decisions[0].clue_id, "c9");

        // Verify resolve_fast_engine supports same-engine lighter model override
        let dir = std::env::temp_dir().join(format!(
            "sevo-fast-engine-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let store = SevoStore::open(dir.clone()).expect("open test store");
        let existing_bin = std::env::current_exe()
            .expect("current exe")
            .to_string_lossy()
            .to_string();
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "primary-test".to_string(),
                label: "主力引擎".to_string(),
                protocol: "acp".to_string(),
                command: existing_bin,
                args: vec!["--acp".to_string()],
                env: BTreeMap::new(),
                model: "claude-opus".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .expect("save primary engine");
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "deepseek-api".to_string(),
                label: "DeepSeek API".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: Vec::new(),
                env: BTreeMap::new(),
                model: "deepseek-chat".to_string(),
                base_url: "https://api.deepseek.com/v1".to_string(),
                api_key: "sk-test".to_string(),
                enabled: true,
                note: "便宜快模型".to_string(),
            })
            .expect("save openai_api engine");

        let mut auto = store.get_automation_settings().unwrap();
        auto.quality_engine_id = "primary-test".to_string();
        auto.quality_model = "claude-sonnet-4-5".to_string();
        auto.fast_engine_id = "deepseek-api".to_string();
        auto.fast_model = "deepseek-chat".to_string();
        store.save_automation_settings(&auto).expect("save auto");

        let quality = resolve_quality_engine(&store, None).expect("resolve quality engine");
        assert_eq!(quality.id, "primary-test");
        assert_eq!(quality.model, "claude-sonnet-4-5");

        let fast = resolve_fast_engine(&store).expect("resolve fast engine");
        assert_eq!(fast.id, "deepseek-api");
        assert_eq!(fast.protocol, "openai_api");
        assert_eq!(fast.model, "deepseek-chat");
        assert_eq!(fast.base_url, "https://api.deepseek.com/v1");

        // Same-engine lighter model override still works cleanly
        auto.fast_engine_id = String::new();
        auto.fast_model = "gemini-flash-lite".to_string();
        store.save_automation_settings(&auto).expect("save same-engine fast");
        let fast2 = resolve_fast_engine(&store).expect("resolve same-engine fast");
        assert_eq!(fast2.id, "primary-test");
        assert_eq!(fast2.model, "gemini-flash-lite");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_curator_dynamic_context_selection_and_catalog_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-curator-ctx-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = SevoStore::open(dir.clone()).expect("open test store");

        // Create 16 notes in project "zhengdian" so legacy take(6) would have truncated older notes
        let modeldial_note = store
            .create_note(
                "zhengdian",
                "ModelDial 计费与鉴权契约",
                "# ModelDial 计费与鉴权契约\n\n- 严禁客户端直传计费总额，必须由后端校验 ModelDial token。\n",
            )
            .unwrap();
        let mobbin_note = store
            .create_note(
                "zhengdian",
                "Mobbin 视觉走查基线",
                "# Mobbin 视觉走查基线\n\n- 卡片圆角统一 16pt，参照 Mobbin iOS 基准规范。\n",
            )
            .unwrap();
        for i in 1..=14 {
            store
                .create_note(
                    "zhengdian",
                    &format!("日常常规笔记 {i:02}"),
                    &format!("# 日常常规笔记 {i:02}\n\n- 第 {i} 条占位内容用于模拟超过 6 篇的大库。\n"),
                )
                .unwrap();
        }
        let global_note = store
            .create_note(
                "通用",
                "Swift 并发安全基线",
                "# Swift 并发安全基线\n\n- 主线程 UI 更新统一标注 @MainActor。\n",
            )
            .unwrap();

        let clue = store
            .drop_clue(crate::models::DropClueInput {
                project: "zhengdian".to_string(),
                title: "ModelDial 请求缺少签名校验".to_string(),
                summary: "排查 ModelDial token 扣费异常".to_string(),
                snippet: Some("ModelDial token 必须走服务端验签".to_string()),
                anchors: vec!["ios/Sources/ModelDialClient.swift".to_string()],
                signal_kind: Some("troubleshooting".to_string()),
                project_path: None,
            })
            .unwrap();
        let mut clue_with_link = clue;
        clue_with_link.related_note_id = mobbin_note.id.clone();

        let (existing_notes, other_catalog, valid_ids) =
            collect_curator_context_notes(&store, &[clue_with_link.clone()]);

        // Both the older ModelDial note (recalled via FTS5) and Mobbin note (via related_note_id) must be in full context
        assert!(
            existing_notes.len() <= 14,
            "full notes capped at 14, got {}",
            existing_notes.len()
        );
        assert!(
            existing_notes.iter().any(|(id, _, _, _)| id == &modeldial_note.id),
            "FTS5 recall must pull older ModelDial note past legacy take(6)"
        );
        assert!(
            existing_notes.iter().any(|(id, _, _, _)| id == &mobbin_note.id),
            "related_note_id must pull Mobbin note into full context"
        );
        // All 17 personal notes across zhengdian + 通用 must be represented in valid_ids and split between full + catalog
        assert!(valid_ids.contains(&global_note.id));
        assert_eq!(existing_notes.len() + other_catalog.len(), 17);

        // Background curator recall must NOT inflate hit_count!
        assert_eq!(store.read_note(&modeldial_note.id).unwrap().hit_count, 0);
        assert_eq!(store.read_note(&mobbin_note.id).unwrap().hit_count, 0);

        let prompt = build_curator_prompt_with_rsi_feedback(
            &[clue_with_link],
            &[],
            &existing_notes,
            &other_catalog,
            &[],
            &["clue-old-1:note-old-1".to_string()],
        );
        assert!(prompt.contains("四态整篇归并"));
        assert!(prompt.contains("严禁错归 `通用`"));
        assert!(prompt.contains("整篇完整新版 Markdown"));
        assert!(prompt.contains("同项目与通用其余已有笔记目录"));
        assert!(prompt.contains("clue-old-1:note-old-1"));
        assert!(prompt.contains("函数签名、结构体字段、目录树或配置默认值"));
        assert!(prompt.contains("优先点明根因边界"));

        let triage_prompt = build_triage_prompt(&json!({"clues": []}));
        assert!(triage_prompt.contains("纯复述代码/类型事实与机械规则"));
        assert!(triage_prompt.contains("编译器、类型检查或单测直接拦截"));

        // Verify whole-note auto-fill for UPDATE (before_text = "") and DELETE (after_text = "")
        let target = store
            .create_note(
                "zhengdian",
                "缓存策略契约",
                "# 缓存策略契约\n\n- 旧规则：默认 TTL 60s\n",
            )
            .unwrap();
        let (update_before, update_after) = normalize_whole_note_merge_fields(
            &store,
            "修正",
            &target.id,
            "",
            "# 缓存策略契约\n\n- 新规则：默认 TTL 300s 并校验版本号\n",
        );
        assert_eq!(update_before, target.content);
        assert!(update_after.contains("300s"));

        let (delete_before, delete_after) =
            normalize_whole_note_merge_fields(&store, "清理", &target.id, "", "");
        assert_eq!(delete_before, target.content);
        assert_eq!(delete_after, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_select_priority_curation_batch_prioritizes_recurrence_mcp_and_same_project() {
        let make_clue = |id: &str,
                         project: &str,
                         source: &str,
                         signal_kind: &str,
                         priority: u8,
                         related_note_id: &str,
                         related_skill_slug: &str,
                         created_at: &str| Clue {
            id: id.to_string(),
            source: source.to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: project.to_string(),
            signal_kind: signal_kind.to_string(),
            title: id.to_string(),
            summary: String::new(),
            anchors: vec![],
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: created_at.to_string(),
            triage_status: "keep".to_string(),
            triage_priority: priority,
            triage_reason: String::new(),
            related_note_id: related_note_id.to_string(),
            related_skill_slug: related_skill_slug.to_string(),
        };

        let mut clues = Vec::new();
        // 10 low-priority clues in another project with newer timestamps
        for i in 0..10 {
            clues.push(make_clue(
                &format!("low-other-{i:02}"),
                "other-proj",
                "codex",
                "踩坑排障",
                1,
                "",
                "",
                "2026-12-05 12:30:00",
            ));
        }
        // High-scoring clue in other-proj (mcp + user correction = 500 + 300 + 200 = 1000)
        clues.push(make_clue(
            "mcp-other",
            "other-proj",
            "mcp",
            "用户纠正",
            4,
            "",
            "",
            "2026-12-05 11:00:00",
        ));
        // Skill recurrence clue in other-proj (1000 + 150 = 1150)
        clues.push(make_clue(
            "skill-rec-other",
            "other-proj",
            "claude",
            "踩坑排障",
            3,
            "",
            "release-gate",
            "2026-12-05 10:00:00",
        ));

        // Top-scoring recurrence clue in zhengdian (1000 + 300 + 200 = 1500)
        clues.push(make_clue(
            "rec-zhengdian",
            "zhengdian",
            "claude",
            "用户纠正",
            4,
            "personal-zhengdian-boot",
            "",
            "2026-12-05 09:00:00",
        ));
        // MCP clue in zhengdian (500 + 150 = 650)
        clues.push(make_clue(
            "mcp-zhengdian",
            "zhengdian",
            "mcp",
            "外部记忆",
            3,
            "",
            "",
            "2026-12-05 09:05:00",
        ));
        // Lower-priority clue in zhengdian (50), must still cluster into zhengdian batch before other-proj
        clues.push(make_clue(
            "low-zhengdian",
            "zhengdian",
            "codex",
            "踩坑排障",
            1,
            "",
            "",
            "2026-12-05 08:00:00",
        ));

        let batch = select_priority_curation_batch(&clues, 5);
        assert_eq!(
            batch,
            vec![
                "rec-zhengdian",
                "mcp-zhengdian",
                "low-zhengdian",
                "skill-rec-other",
                "mcp-other",
            ]
        );
        assert!(select_priority_curation_batch(&clues, 0).is_empty());
        assert!(select_priority_curation_batch(&[], 8).is_empty());
    }

    #[test]
    fn test_parse_self_heal_output_three_decisions() {
        let valid_update = r##"{"decision":"update","title":"更新路径","trigger_hint":"测试","scene":"重命名","before_text":"","after_text":"# 新版\n内容"}"##;
        assert_eq!(parse_self_heal_output(valid_update).unwrap().decision, "update");

        let empty_update = r#"{"decision":"update","title":"更新路径","trigger_hint":"测试","scene":"重命名","before_text":"","after_text":"   "}"#;
        assert!(parse_self_heal_output(empty_update).is_err());

        let valid_delete = r#"{"decision":"delete","title":"清理过时笔记：《旧方案》","trigger_hint":"","scene":"旧模块已废弃","before_text":"","after_text":""}"#;
        assert_eq!(parse_self_heal_output(valid_delete).unwrap().decision, "delete");

        let wrapped_keep = serde_json::json!({
            "result": r#"{"decision":"keep","title":"","trigger_hint":"","scene":"缺失路径仅系历史备注，核心规则仍吻合现存源码","before_text":"","after_text":""}"#
        })
        .to_string();
        let parsed_keep = parse_self_heal_output(&wrapped_keep).unwrap();
        assert_eq!(parsed_keep.decision, "keep");
        assert!(parsed_keep.after_text.is_empty());
    }

    #[test]
    fn test_gather_stale_anchor_repo_evidence_captures_git_history_dir_and_symbols() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-stale-evidence-{}-{}",
            std::process::id(),
            Local::now().timestamp_millis()
        ));
        let utils_dir = repo_dir.join("src").join("utils");
        fs::create_dir_all(&utils_dir).unwrap();

        let run_git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Sevo Test"]);
        run_git(&["config", "user.email", "sevo-test@example.com"]);

        fs::write(
            utils_dir.join("utilities.ts"),
            "export function groupByKey<T>(items: T[]) { return items; }\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src").join("index.ts"),
            "import { groupByKey } from './utils/utilities';\nexport const run = () => groupByKey([]);\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "feat: add initial utilities helper"]);

        run_git(&["rm", "src/utils/utilities.ts"]);
        fs::create_dir_all(&utils_dir).unwrap();
        fs::write(
            utils_dir.join("collections.ts"),
            "export function groupByKey<T>(items: T[], key: keyof T) {\n  return items;\n}\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src").join("index.ts"),
            "import { groupByKey } from './utils/collections';\nexport const run = () => groupByKey([], 'id' as never);\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "refactor: replace utilities.ts with collections.ts"]);

        let note_content = "# 集合分组工具约定\n\n- 工具函数 `groupByKey` 位于 `src/utils/utilities.ts`，入口文件 `src/index.ts` 直接调用它。\n";
        let evidence = gather_stale_anchor_repo_evidence(
            note_content,
            &["src/utils/utilities.ts".to_string()],
            &[repo_dir.to_string_lossy().to_string()],
        );

        assert!(!evidence.is_empty());
        assert!(
            evidence.chars().count() <= 3600,
            "evidence exceeded 3600 chars: {}",
            evidence.chars().count()
        );
        assert!(
            evidence.contains("utilities.ts") && evidence.contains("add initial utilities helper"),
            "missing git history for utilities.ts:\n{evidence}"
        );
        assert!(
            evidence.contains("collections.ts"),
            "missing existing dir file collections.ts:\n{evidence}"
        );
        assert!(
            evidence.contains("src/index.ts") && evidence.contains("groupByKey"),
            "missing existing anchor snippet or symbol hit:\n{evidence}"
        );

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_is_repo_clean_and_settled_on_default_branch() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-git-gate-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&repo_dir);
        fs::create_dir_all(&repo_dir).unwrap();

        let run_git_env = |args: &[&str], envs: &[(&str, &str)]| {
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(&repo_dir).args(args);
            for (k, v) in envs {
                cmd.env(k, v);
            }
            let output = cmd.output().expect("run git");
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_git_env(&["init", "-b", "main"], &[]);
        run_git_env(&["config", "user.name", "Sevo Test"], &[]);
        run_git_env(&["config", "user.email", "sevo-test@example.com"], &[]);

        fs::write(repo_dir.join("app.rs"), "fn main() {}\n").unwrap();
        run_git_env(&["add", "app.rs"], &[]);
        run_git_env(&["commit", "-m", "feat: fresh commit"], &[]);

        let dirs = vec![repo_dir.to_string_lossy().to_string()];

        // 1. main clean with fresh commit -> false when min_idle_secs = 900
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 900));

        // 2. feature branch feat/wip -> false
        run_git_env(&["checkout", "-b", "feat/wip"], &[]);
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 0));

        // 3. back to main with tracked modification -> false
        run_git_env(&["checkout", "main"], &[]);
        fs::write(repo_dir.join("app.rs"), "fn main() { println!(\"wip\"); }\n").unwrap();
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 0));

        // 4. main clean with commit backdated 20 minutes -> true when min_idle_secs = 900
        run_git_env(&["checkout", "--", "app.rs"], &[]);
        let old_ts = chrono::Utc::now().timestamp() - 1200;
        let old_git_date = format!("@{old_ts} +0000");
        run_git_env(
            &["commit", "--amend", "--no-edit", "--date", &old_git_date],
            &[
                ("GIT_AUTHOR_DATE", &old_git_date),
                ("GIT_COMMITTER_DATE", &old_git_date),
            ],
        );
        assert!(is_repo_clean_and_settled_on_default_branch(&dirs, 900));

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_skill_routed_clue_exclusion_and_note_cooldown_gate() {
        let data_dir = std::env::temp_dir().join(format!(
            "sevo-curator-gate-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&data_dir);
        let skill_dir = data_dir.join("skills").join("release-workflow");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: release-workflow\ndescription: \"Release desktop build\"\n---\n# Release\n",
        )
        .unwrap();

        let now = Local::now();
        let recent_ts = (now - chrono::Duration::hours(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_ts = (now - chrono::Duration::hours(8))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let mut note_updated_at_map = HashMap::new();
        note_updated_at_map.insert("note-recent".to_string(), recent_ts);
        note_updated_at_map.insert("note-old".to_string(), old_ts);

        let skill_clue = Clue {
            id: "clue-skill-1".to_string(),
            source: "tspace".to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: "sevo".to_string(),
            signal_kind: "踩坑排障".to_string(),
            title: "release-workflow 缺步".to_string(),
            summary: "需要补齐签名".to_string(),
            anchors: Vec::new(),
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            triage_status: "keep".to_string(),
            triage_priority: 4,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: "release-workflow".to_string(),
        };
        assert!(clue_is_routed_to_managed_skill(&data_dir, &skill_clue));

        let unconfigured_skill_clue = Clue {
            related_skill_slug: "non-existent-skill".to_string(),
            ..skill_clue.clone()
        };
        assert!(!clue_is_routed_to_managed_skill(
            &data_dir,
            &unconfigured_skill_clue
        ));

        let recent_p4_clue = Clue {
            id: "clue-note-p4".to_string(),
            signal_kind: "踩坑排障".to_string(),
            triage_priority: 4,
            related_note_id: "note-recent".to_string(),
            related_skill_slug: String::new(),
            ..skill_clue.clone()
        };
        assert!(clue_is_in_note_micro_edit_cooldown(
            &recent_p4_clue,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let recent_p5_correction = Clue {
            id: "clue-note-p5".to_string(),
            signal_kind: "用户纠正".to_string(),
            triage_priority: 5,
            related_note_id: "note-recent".to_string(),
            related_skill_slug: String::new(),
            ..skill_clue.clone()
        };
        assert!(!clue_is_in_note_micro_edit_cooldown(
            &recent_p5_correction,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let expired_p4_clue = Clue {
            id: "clue-note-old".to_string(),
            related_note_id: "note-old".to_string(),
            ..recent_p4_clue
        };
        assert!(!clue_is_in_note_micro_edit_cooldown(
            &expired_p4_clue,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn test_should_flush_kept_clues() {
        let now = Local::now();
        let recent_ts = (now - chrono::Duration::minutes(10))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_ts = (now - chrono::Duration::minutes(35))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();

        let mk_clue = |id: &str, created_at: &str| Clue {
            id: id.to_string(),
            source: "tspace".to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: "sevo".to_string(),
            signal_kind: "踩坑排障".to_string(),
            title: format!("clue-{id}"),
            summary: "summary".to_string(),
            anchors: Vec::new(),
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: created_at.to_string(),
            triage_status: "keep".to_string(),
            triage_priority: 4,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: String::new(),
        };

        // 1. Empty -> false even on manual
        assert!(!should_flush_kept_clues(&[], 3, "manual", now));

        // 2. Manual trigger with 1 tail clue -> immediately true
        let one_recent = vec![mk_clue("c1", &recent_ts)];
        assert!(should_flush_kept_clues(&one_recent, 3, "manual", now));

        // 3. Auto trigger with 1 recent clue (< 3 and < 30 min) -> false (wait for batch)
        assert!(!should_flush_kept_clues(&one_recent, 3, "auto", now));

        // 4. Auto trigger reaching min_clues_to_curate -> true
        let three_recent = vec![
            mk_clue("c1", &recent_ts),
            mk_clue("c2", &recent_ts),
            mk_clue("c3", &recent_ts),
        ];
        assert!(should_flush_kept_clues(&three_recent, 3, "auto", now));

        // 5. Auto trigger with 2 tail clues idle >= 30 min -> true (tail flush)
        let two_old = vec![mk_clue("c1", &old_ts), mk_clue("c2", &old_ts)];
        assert!(should_flush_kept_clues(&two_old, 3, "auto", now));

        // 6. Auto trigger with 1 old + 1 recent (< 30 min since latest) -> false
        let mixed = vec![mk_clue("c1", &old_ts), mk_clue("c2", &recent_ts)];
        assert!(!should_flush_kept_clues(&mixed, 3, "auto", now));
    }

    #[test]
    fn test_collect_repo_agent_docs_and_managed_skills_digest_and_prompts() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-docs-digest-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("repo-alpha");
        fs::create_dir_all(repo_dir.join("src-tauri")).unwrap();
        fs::create_dir_all(repo_dir.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(repo_dir.join(".worktrees/wt-1")).unwrap();
        fs::create_dir_all(repo_dir.join("a/b/c/d")).unwrap();

        fs::write(
            repo_dir.join("AGENTS.md"),
            "# Alpha 架构文档\n\n- 核心状态机由 `src/state.rs` 维护\n- 提交前运行 cargo test\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src-tauri/CLAUDE.md"),
            "# Rust 后端约定\n\n- 所有 SQLite 查询走 `store.rs` 连接锁\n",
        )
        .unwrap();
        // Should be skipped
        fs::write(repo_dir.join("node_modules/pkg/AGENTS.md"), "# 忽略依赖文档\n").unwrap();
        fs::write(repo_dir.join(".worktrees/wt-1/AGENTS.md"), "# 忽略工作树\n").unwrap();
        fs::write(repo_dir.join("a/b/c/d/AGENTS.md"), "# 忽略深层文档\n").unwrap();

        let store = SevoStore::open(data_dir.clone()).unwrap();
        store
            .add_project_path("alpha", &repo_dir.to_string_lossy())
            .unwrap();

        let skill_dir = data_dir.join("skills/edgedrop-share");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: edgedrop-share\ndescription: \"使用 EdgeDrop 与 go.vme 生成临时文件短链\"\n---\n\n# EdgeDrop\n",
        )
        .unwrap();

        let docs_digest = collect_repo_agent_docs_digest(&store, &["alpha".to_string()], 2400);
        assert!(docs_digest.contains("AGENTS.md"));
        assert!(docs_digest.contains("src-tauri/CLAUDE.md"));
        assert!(!docs_digest.contains("忽略依赖文档"));
        assert!(!docs_digest.contains("忽略工作树"));
        assert!(!docs_digest.contains("忽略深层文档"));

        let skills_digest = collect_managed_skills_digest(&data_dir, 1000);
        assert!(skills_digest.contains("edgedrop-share"));
        assert!(skills_digest.contains("go.vme"));

        let prompt = build_curator_prompt_with_context(
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            &docs_digest,
            &skills_digest,
        );
        assert!(prompt.contains("AGENTS.md / CLAUDE.md"));
        assert!(prompt.contains("已托管工作流 Skills"));
        assert!(prompt.contains("严禁把仓库自带文档重复抄入笔记库"));

        let triage = build_triage_prompt(&json!({"clues": [], "repo_agent_docs_digest": docs_digest}));
        assert!(triage.contains("repo_agent_docs_digest"));
        assert!(triage.contains("AGENTS.md / CLAUDE.md"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_gather_stale_anchor_repo_evidence_handles_missing_symbol_git_history() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-stale-sym-evidence-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&repo_dir);
        fs::create_dir_all(repo_dir.join("src")).unwrap();

        let run_git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
                .args(args)
                .output()
                .expect("run git");
            assert!(output.status.success());
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "Sevo Test"]);
        run_git(&["config", "user.email", "sevo-test@example.com"]);

        fs::write(
            repo_dir.join("src/share.ts"),
            "export const shareCardStyleKey = 'classic';\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "feat: add shareCardStyleKey"]);

        fs::write(
            repo_dir.join("src/share.ts"),
            "export const modernCardTheme = 'glass';\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "refactor: drop shareCardStyleKey"]);

        let evidence = gather_stale_anchor_repo_evidence(
            "# 分享样式\n\n- 读取 `shareCardStyleKey`。\n",
            &["symbol:shareCardStyleKey".to_string()],
            &[repo_dir.to_string_lossy().to_string()],
        );
        assert!(
            evidence.contains("shareCardStyleKey")
                && evidence.contains("drop shareCardStyleKey"),
            "missing git -S symbol history:\n{evidence}"
        );

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_v075_hygiene_probes_repo_skill_dup_duplicate_merge_and_bloat() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-probes-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("my-proj");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::write(
            repo_dir.join("AGENTS.md"),
            "# 支付回调架构\n\n- 回调幂等校验必须使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
        )
        .unwrap();

        let skill_dir = data_dir.join("skills/edgedrop-share");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: edgedrop-share\ndescription: \"EdgeDrop 传输与 go.vme 短链\"\n---\n\n# EdgeDrop\n\n1. 上传至 `go.vme` 并生成 `edgedrop` 短链。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        store
            .add_project_path("my-proj", &repo_dir.to_string_lossy())
            .unwrap();

        // 1. Repo AGENTS.md duplicate note (unpinned)
        let n_repo_dup = store
            .create_note(
                "my-proj",
                "支付回调幂等校验与订单状态流转",
                "# 支付回调幂等校验与订单状态流转\n\n- 回调幂等校验使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
            )
            .unwrap();
        // 2. Managed Skill duplicate note (unpinned)
        let n_skill_dup = store
            .create_note(
                "my-proj",
                "EdgeDrop 短链工具说明",
                "# EdgeDrop 短链工具说明\n\n- 通过 `edgedrop` 上传文件并生成 `go.vme` 临时短链。\n",
            )
            .unwrap();
        // 3. Pinned note matching AGENTS.md must NOT be flagged as repo_or_skill_dup
        let n_pinned_doc = store
            .create_note(
                "my-proj",
                "支付回调幂等校验硬规范",
                "# 支付回调幂等校验硬规范\n\n- 回调幂等校验必须使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_pinned_doc.id, true).unwrap();

        let mut pdirs = HashMap::new();
        pdirs.insert(
            "my-proj".to_string(),
            vec![repo_dir.to_string_lossy().to_string()],
        );
        let dups = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs);
        assert!(
            dups.iter()
                .any(|d| d.note_id == n_repo_dup.id && d.source_ref == "repo:AGENTS.md"),
            "expected repo:AGENTS.md dup: {dups:?}"
        );
        assert!(
            dups.iter()
                .any(|d| d.note_id == n_skill_dup.id && d.source_ref == "skill:edgedrop-share"),
            "expected skill:edgedrop-share dup: {dups:?}"
        );
        assert!(!dups.iter().any(|d| d.note_id == n_pinned_doc.id));

        // 4. Duplicate note pair in same project (proprietary English topic word `modeldial`)
        let n_md_primary = store
            .create_note(
                "my-proj",
                "ModelDial 评分权重与基准接口",
                "# ModelDial 评分权重与基准接口\n\n- 评分权重来自 `modeldial_weights`。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_md_primary.id, true).unwrap();
        store
            .update_note_trigger(&n_md_primary.id, "查询 ModelDial 评分权重与数据接口时查阅")
            .unwrap();
        let n_md_secondary = store
            .create_note(
                "my-proj",
                "ModelDial 评分接口入口",
                "# ModelDial 评分接口入口\n\n- 补充记录 ModelDial 数据接口路径。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_md_secondary.id, "查询 ModelDial 评分数据接口时查阅")
            .unwrap();

        let pairs = find_duplicate_note_pair_candidates(&store);
        assert!(
            pairs
                .iter()
                .any(|p| p.primary_id == n_md_primary.id && p.secondary_id == n_md_secondary.id),
            "expected duplicate pair for modeldial: {pairs:?}"
        );

        // 5. Bloat > 480 chars candidate (including pinned!)
        let bloated_text = format!(
            "# 臃肿置顶红线\n\n{}\n",
            "这是一段超长且可进一步脱水精炼的规则细节说明。".repeat(25)
        );
        assert!(bloated_text.chars().count() > 480);
        let n_bloat = store
            .create_note("my-proj", "臃肿置顶红线", &bloated_text)
            .unwrap();
        store.toggle_note_pin(&n_bloat.id, true).unwrap();

        let bloats = find_bloat_note_candidates(&store);
        assert!(
            bloats.iter().any(|b| b.note_id == n_bloat.id && b.char_count > 480),
            "expected bloated pinned note candidate: {bloats:?}"
        );
        assert!(!bloats.iter().any(|b| b.note_id == n_skill_dup.id));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_v075_calibrated_skill_dup_and_project_self_term_exclusion() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-calibrated-probes-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");

        // Unrelated skill `douyin-open-cli` sharing generic words like "session/task/cli/open"
        let dy_dir = data_dir.join("skills/douyin-open-cli");
        fs::create_dir_all(&dy_dir).unwrap();
        fs::write(
            dy_dir.join("SKILL.md"),
            "---\nname: douyin-open-cli\ndescription: \"通过 douyin-open-cli 执行抖音开放平台发布与会话任务校验\"\n---\n\n# 抖音 Open CLI\n\n1. 仅允许父任务调度子任务关闭会话状态。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();

        // 1. TSpace note must NOT falsely match `skill:douyin-open-cli`
        let n_tspace = store
            .create_note(
                "sevo",
                "TSpace 子任务只能由父会话关闭",
                "# TSpace 子任务只能由父会话关闭\n\n- 仅允许父会话调用管理接口关闭子任务，禁止子任务自闭环或跨任务越权关闭。\n",
            )
            .unwrap();
        let dups = find_repo_doc_or_skill_duplicate_candidates(&store, &HashMap::new());
        assert!(
            !dups.iter().any(|d| d.note_id == n_tspace.id),
            "unrelated note must NOT match douyin-open-cli: {dups:?}"
        );

        // 2. Two unrelated notes under `screeps-bot` sharing project name `screeps` must NOT pair as duplicates
        let n_grafana = store
            .create_note(
                "screeps-bot",
                "飞牛 NAS Screeps Grafana 3030",
                "# 飞牛 NAS Screeps Grafana 3030\n\n- Grafana 看板端口 3030。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_grafana.id, "排查 Screeps NAS Grafana 看板时查阅")
            .unwrap();
        let n_market = store
            .create_note(
                "screeps-bot",
                "Screeps 市场、疲劳与 Memory",
                "# Screeps 市场、疲劳与 Memory\n\n- Screeps 市场订单与 Creep 疲劳检查。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_market.id, "开发 Screeps 市场订单或 Memory 序列化时查阅")
            .unwrap();

        let pairs = find_duplicate_note_pair_candidates(&store);
        assert!(
            !pairs.iter().any(|p| {
                (p.primary_id == n_grafana.id && p.secondary_id == n_market.id)
                    || (p.primary_id == n_market.id && p.secondary_id == n_grafana.id)
            }),
            "project self-term `screeps` must NOT falsely pair unrelated notes: {pairs:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
