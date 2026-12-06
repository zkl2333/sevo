use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use serde_json::{json, Value};

use crate::acp;
use crate::models::{
    CuratorEngineConfigInput, CuratorEngineInfo,
    CuratorEngineTestResult, CuratorModelOption,
};
use crate::store::{truncate_chars, SevoStore};
use super::*;

fn configure_no_window(cmd: &mut Command, extra_env: &BTreeMap<String, String>) {
    apply_no_window(cmd);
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

pub(super) fn default_cli_models_with_home(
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

    // Resolve active preferred/default engine (aligned with AutomationSettings.quality_slots[0])
    let auto_quality_id = store
        .get_automation_settings()
        .ok()
        .and_then(|s| s.quality_slots.into_iter().next())
        .map(|slot| slot.engine_id)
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

pub(super) fn is_local_base_url(base_url: &str) -> bool {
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

#[derive(Default)]
struct SseToolCallAccum {
    name: String,
    arguments: String,
}

#[derive(Default)]
struct OpenAiSseAccumulator {
    byte_buf: Vec<u8>,
    pending_data: String,
    tool_calls: BTreeMap<usize, SseToolCallAccum>,
    content: String,
    saw_done: bool,
}

fn trim_leading_ws_and_bom(mut bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes = &bytes[3..];
    }
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn extract_openai_text_value(val: &Value, join_array_with_newline: bool) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(parts) = val.as_array() {
        let collected: Vec<&str> = parts
            .iter()
            .filter_map(|p| {
                p.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| p.get("thinking").and_then(Value::as_str))
                    .or_else(|| p.as_str())
            })
            .collect();
        return if join_array_with_newline {
            collected.join("\n")
        } else {
            collected.concat()
        };
    }
    String::new()
}

fn parse_openai_sse_error(err_val: &Value) -> (u16, String) {
    let status_u16 = err_val
        .get("status")
        .or_else(|| err_val.get("code"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .filter(|&c| (400..600).contains(&c))
        .map(|c| c as u16)
        .unwrap_or(502);

    let msg = err_val
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| err_val.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let code_str = err_val
        .get("code")
        .and_then(|v| {
            v.as_str()
                .map(|s| s.trim().to_string())
                .or_else(|| v.as_u64().map(|n| n.to_string()))
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .filter(|s| !s.is_empty());

    let type_str = err_val
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = msg {
        parts.push(m);
    }
    if let Some(c) = code_str {
        if !parts.iter().any(|p| p.contains(&c)) {
            parts.push(format!("code={c}"));
        }
    }
    if let Some(t) = type_str {
        if !parts.iter().any(|p| p.contains(&t)) {
            parts.push(format!("type={t}"));
        }
    }
    let detail = if parts.is_empty() {
        serde_json::to_string(err_val).unwrap_or_else(|_| "未知错误".to_string())
    } else {
        parts.join(" | ")
    };
    (
        status_u16,
        format!(
            "OpenAI 兼容 API 流式响应返回错误: {}",
            truncate_chars(&detail, 300)
        ),
    )
}

fn parse_openai_non_streaming_json(text: &str) -> Result<String, (u16, String)> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|e| (500u16, format!("解析 OpenAI 兼容 API 响应 JSON 失败: {e}")))?;

    if let Some(err_val) = parsed.get("error").filter(|v| !v.is_null()) {
        return Err(parse_openai_sse_error(err_val));
    }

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
        .map(|c| extract_openai_text_value(c, true))
        .unwrap_or_default();
    if content.trim().is_empty() {
        return Err((500u16, "OpenAI 兼容 API 返回内容为空".to_string()));
    }
    Ok(content)
}

impl OpenAiSseAccumulator {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        on_chunk: Option<&StreamChunkCallback>,
    ) -> Result<bool, (u16, String)> {
        self.byte_buf.extend_from_slice(chunk);
        while let Some(pos) = self.byte_buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.byte_buf.drain(..=pos).collect();
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            self.process_line(&line, on_chunk)?;
            if self.saw_done {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn finish(
        &mut self,
        on_chunk: Option<&StreamChunkCallback>,
    ) -> Result<String, (u16, String)> {
        if !self.byte_buf.is_empty() && !self.saw_done {
            let mut tail = std::mem::take(&mut self.byte_buf);
            if tail.last() == Some(&b'\r') {
                tail.pop();
            }
            let line = String::from_utf8_lossy(&tail);
            self.process_line(&line, on_chunk)?;
        }
        if !self.pending_data.is_empty() && !self.saw_done {
            let payload = std::mem::take(&mut self.pending_data);
            if let Ok(val) = serde_json::from_str::<Value>(payload.trim()) {
                self.process_event_json(&val, on_chunk)?;
            }
        }

        if let Some(submit_args) = self
            .tool_calls
            .values()
            .find(|tc| tc.name.trim() == "submit_result" && !tc.arguments.trim().is_empty())
            .or_else(|| {
                self.tool_calls
                    .values()
                    .find(|tc| !tc.arguments.trim().is_empty())
            })
            .map(|tc| tc.arguments.trim().to_string())
        {
            return Ok(submit_args);
        }

        if self.content.trim().is_empty() {
            return Err((500u16, "OpenAI 兼容 API 返回内容为空".to_string()));
        }
        Ok(std::mem::take(&mut self.content))
    }

    fn process_line(
        &mut self,
        line: &str,
        on_chunk: Option<&StreamChunkCallback>,
    ) -> Result<(), (u16, String)> {
        let trimmed_end = line.trim_end_matches('\r');
        if trimmed_end.trim().is_empty() {
            if !self.pending_data.is_empty() {
                let payload = std::mem::take(&mut self.pending_data);
                if let Ok(val) = serde_json::from_str::<Value>(payload.trim()) {
                    self.process_event_json(&val, on_chunk)?;
                }
            }
            return Ok(());
        }
        if trimmed_end.starts_with(':') {
            return Ok(());
        }
        if let Some(raw_data) = trimmed_end.strip_prefix("data:") {
            let data = raw_data.strip_prefix(' ').unwrap_or(raw_data).trim();
            if data.is_empty() {
                return Ok(());
            }
            if data == "[DONE]" {
                if !self.pending_data.is_empty() {
                    let payload = std::mem::take(&mut self.pending_data);
                    if let Ok(val) = serde_json::from_str::<Value>(payload.trim()) {
                        self.process_event_json(&val, on_chunk)?;
                    }
                }
                self.saw_done = true;
                return Ok(());
            }
            if self.pending_data.is_empty() {
                if let Ok(val) = serde_json::from_str::<Value>(data) {
                    self.process_event_json(&val, on_chunk)?;
                } else {
                    self.pending_data.push_str(data);
                }
            } else {
                self.pending_data.push('\n');
                self.pending_data.push_str(data);
                if let Ok(val) = serde_json::from_str::<Value>(self.pending_data.trim()) {
                    self.pending_data.clear();
                    self.process_event_json(&val, on_chunk)?;
                }
            }
            return Ok(());
        }
        // Fallback: some proxies send a single-line JSON error without `data:` prefix
        let trimmed = trimmed_end.trim();
        if self.pending_data.is_empty() && trimmed.starts_with('{') {
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                self.process_event_json(&val, on_chunk)?;
            }
        }
        Ok(())
    }

    fn process_event_json(
        &mut self,
        evt: &Value,
        on_chunk: Option<&StreamChunkCallback>,
    ) -> Result<(), (u16, String)> {
        if let Some(err_val) = evt.get("error").filter(|v| !v.is_null()) {
            return Err(parse_openai_sse_error(err_val));
        }

        let Some(delta) = evt
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("delta"))
        else {
            return Ok(());
        };

        // 消费思考链分片：不混入最终 JSON 结果，但刷新读活跃并可选推送心跳
        let reasoning_val = delta
            .get("reasoning_content")
            .filter(|v| !v.is_null())
            .or_else(|| delta.get("reasoning").filter(|v| !v.is_null()));
        if let Some(r_val) = reasoning_val {
            let r_text = extract_openai_text_value(r_val, false);
            if !r_text.is_empty() {
                if let Some(cb) = on_chunk {
                    cb(&r_text);
                }
            }
        }

        if let Some(tc_arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in tc_arr {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let entry = self.tool_calls.entry(idx).or_default();
                if let Some(func) = tc.get("function") {
                    if let Some(name_part) = func.get("name").and_then(Value::as_str) {
                        entry.name.push_str(name_part);
                    }
                    if let Some(args_val) = func.get("arguments").filter(|v| !v.is_null()) {
                        let args_part = if let Some(s) = args_val.as_str() {
                            s.to_string()
                        } else if args_val.is_object() {
                            serde_json::to_string(args_val).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        if !args_part.is_empty() {
                            entry.arguments.push_str(&args_part);
                            if let Some(cb) = on_chunk {
                                cb(&args_part);
                            }
                        }
                    }
                }
            }
        }

        if let Some(c_val) = delta.get("content").filter(|v| !v.is_null()) {
            let c_text = extract_openai_text_value(c_val, false);
            if !c_text.is_empty() {
                self.content.push_str(&c_text);
                if let Some(cb) = on_chunk {
                    cb(&c_text);
                }
            }
        }

        Ok(())
    }
}

async fn read_openai_response(
    mut resp: reqwest::Response,
    on_chunk: Option<StreamChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<String, (u16, String)> {
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut is_sse = content_type.contains("text/event-stream");
    let mut decided_mode = is_sse;
    let mut sse_acc = OpenAiSseAccumulator::default();
    let mut raw_bytes: Vec<u8> = Vec::new();

    loop {
        if cancel_requested(&cancel) {
            return Err((499u16, "已手动取消本次任务".to_string()));
        }
        let chunk_opt = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                (
                    0u16,
                    format!("读取 OpenAI 兼容 API 流式响应超时（idle timeout）: {e}"),
                )
            } else {
                (0u16, format!("请求 OpenAI 兼容 API 失败: {e}"))
            }
        })?;
        let Some(chunk) = chunk_opt else {
            break;
        };
        if cancel_requested(&cancel) {
            return Err((499u16, "已手动取消本次任务".to_string()));
        }
        if chunk.is_empty() {
            continue;
        }
        if !decided_mode {
            raw_bytes.extend_from_slice(&chunk);
            let trimmed = trim_leading_ws_and_bom(&raw_bytes);
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
                decided_mode = true;
                is_sse = false;
            } else {
                decided_mode = true;
                is_sse = true;
                let buffered = std::mem::take(&mut raw_bytes);
                if sse_acc.push_bytes(&buffered, on_chunk.as_ref())? {
                    break;
                }
            }
        } else if is_sse {
            if sse_acc.push_bytes(&chunk, on_chunk.as_ref())? {
                break;
            }
        } else {
            raw_bytes.extend_from_slice(&chunk);
        }
    }

    if is_sse {
        sse_acc.finish(on_chunk.as_ref())
    } else {
        let text = String::from_utf8_lossy(&raw_bytes);
        let content = parse_openai_non_streaming_json(&text)?;
        if let Some(cb) = &on_chunk {
            cb(&content);
        }
        Ok(content)
    }
}

async fn invoke_http_api_async(
    engine: &CuratorEngineInfo,
    model_override: Option<&str>,
    prompt: &str,
    schema: Option<&Value>,
    idle_timeout: Duration,
    on_chunk: Option<StreamChunkCallback>,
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
    let stream_enabled = Arc::new(AtomicBool::new(true));

    let send_once = |mode: HttpStructuredMode, use_reasoning: bool| {
        let client = client.clone();
        let base = base.to_string();
        let api_key = engine.api_key.trim().to_string();
        let model = model.to_string();
        let prompt = prompt.to_string();
        let effort = effort.clone();
        let schema_opt = schema_cloned.clone();
        let stream_enabled = stream_enabled.clone();
        let on_chunk = on_chunk.clone();
        let cancel = cancel.clone();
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
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" [Retry-After: {s}]"))
                    .unwrap_or_default();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err((
                        status.as_u16(),
                        format!(
                            "Anthropic API 返回 HTTP {status}: {}{retry_after}",
                            summarize_http_error_body(&text)
                        ),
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
                if let Some(cb) = &on_chunk {
                    cb(&content);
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
                let mut retried_without_stream = false;
                let resp = loop {
                    let use_stream = stream_enabled.load(Ordering::SeqCst);
                    body["stream"] = json!(use_stream);
                    let mut req = client.post(&url).json(&body);
                    if !api_key.is_empty() {
                        req = req.bearer_auth(&api_key);
                    }
                    let resp = req
                        .send()
                        .await
                        .map_err(|e| (0u16, format!("请求 OpenAI 兼容 API 失败: {e}")))?;
                    let status = resp.status();
                    if status.is_success() {
                        break resp;
                    }
                    let retry_after = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" [Retry-After: {s}]"))
                        .unwrap_or_default();
                    let text = resp.text().await.unwrap_or_default();
                    if use_stream
                        && !retried_without_stream
                        && matches!(status.as_u16(), 400 | 422)
                        && text.to_ascii_lowercase().contains("stream")
                    {
                        stream_enabled.store(false, Ordering::SeqCst);
                        retried_without_stream = true;
                        continue;
                    }
                    return Err((
                        status.as_u16(),
                        format!(
                            "OpenAI 兼容 API 返回 HTTP {status}: {}{retry_after}",
                            summarize_http_error_body(&text)
                        ),
                    ));
                };
                read_openai_response(resp, on_chunk, cancel).await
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
    let slot_role = match role.trim() {
        "fast" => SlotRole::Fast,
        _ => SlotRole::Quality,
    };
    let chosen = resolve_slot_chain(&store, slot_role, None)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                .to_string()
        })?;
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
                let _ = EngineCooldownStore::clear(&store, Some(&target.id));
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
                let _ = EngineCooldownStore::clear(&store, Some(&target.id));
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
                let _ = EngineCooldownStore::clear(&store, Some(&target.id));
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


pub(super) fn save_editor_error_log(data_dir: &Path, engine: &str, detail: &str) {
    let log_dir = data_dir.join("logs");
    if fs::create_dir_all(&log_dir).is_ok() {
        let log_path = log_dir.join("editor_last_error.txt");
        let redacted_detail = acp::redact_sensitive_text(detail);
        let content = format!(
            "[{}] engine={engine}\n{redacted_detail}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S")
        );
        let _ = fs::write(log_path, content);
    }
}

pub(super) fn invoke_curator_cli(
    engine: &CuratorEngineInfo,
    workdir: &Path,
    schema_path: &Path,
    schema_compact: &str,
    prompt: &str,
    idle_timeout: Duration,
    on_chunk: Option<StreamChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<(String, String), String> {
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
                on_chunk,
                cancel,
            ))?;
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
            let selected_effort = {
                let e = engine.reasoning_effort.trim();
                if e.is_empty() { None } else { Some(e) }
            };
            acp::run_acp_prompt(
                bin_path,
                &engine.args,
                &engine.env,
                workdir,
                &extra_dirs,
                selected_model,
                selected_effort,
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
            let has_model_arg = engine
                .args
                .iter()
                .any(|a| a == "--model" || a == "-m" || a.starts_with("--model="));
            if !engine.model.trim().is_empty() && !has_model_arg {
                cmd.arg("--model").arg(engine.model.trim());
            }
            let has_effort_arg = engine
                .args
                .iter()
                .any(|a| a == "--effort" || a.starts_with("--effort="));
            if !has_effort_arg {
                match engine.reasoning_effort.trim().to_ascii_lowercase().as_str() {
                    "low" | "medium" | "high" | "xhigh" | "max" => {
                        cmd.arg("--effort")
                            .arg(engine.reasoning_effort.trim().to_ascii_lowercase());
                    }
                    "off" | "none" => {
                        cmd.arg("--effort").arg("low");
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
                let safe_err = acp::redact_sensitive_text(&stderr);
                return Err(format!(
                    "agy 执行失败 (exit {code}): {}",
                    truncate_chars(&safe_err, 400)
                ));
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
                let safe_err = acp::redact_sensitive_text(&stderr);
                return Err(format!(
                    "codex 执行失败 (exit {code}): {}",
                    truncate_chars(&safe_err, 400)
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
            let has_model_arg = engine
                .args
                .iter()
                .any(|a| a == "--model" || a.starts_with("--model="));
            if !engine.model.trim().is_empty() && !has_model_arg {
                cmd.arg("--model").arg(engine.model.trim());
            }
            let has_effort_arg = engine
                .args
                .iter()
                .any(|a| a == "--effort" || a.starts_with("--effort="));
            if !has_effort_arg {
                match engine.reasoning_effort.trim().to_ascii_lowercase().as_str() {
                    "low" | "medium" | "high" | "xhigh" | "max" => {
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
                let safe_err = acp::redact_sensitive_text(&stderr);
                return Err(format!(
                    "claude 执行失败 (exit {code}): {}",
                    truncate_chars(&safe_err, 400)
                ));
            }
            Ok((stdout, stderr))
        }
        other => Err(format!("不支持的提炼引擎协议: {other}")),
    }
}


pub fn resolve_quality_engine(
    store: &SevoStore,
    engine_override: Option<&str>,
) -> Result<CuratorEngineInfo, String> {
    let chain = resolve_slot_chain(store, SlotRole::Quality, engine_override)?;
    let now = chrono::Utc::now().timestamp();
    let cooldowns = EngineCooldownStore::load_entries_at(store, now);
    let (ordered, _) = super::fallback::order_candidates_for_dispatch(&chain, &cooldowns, now);
    ordered
        .into_iter()
        .next()
        .or_else(|| chain.into_iter().next())
        .ok_or_else(|| {
            "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                .to_string()
        })
}

/// 解析「快模型（批量初筛）」槽位：按 `fast_slots`（为空时跟随 `quality_slots`）返回当前首项可用连接。
pub fn resolve_fast_engine(store: &SevoStore) -> Result<CuratorEngineInfo, String> {
    let chain = resolve_slot_chain(store, SlotRole::Fast, None)?;
    let now = chrono::Utc::now().timestamp();
    let cooldowns = EngineCooldownStore::load_entries_at(store, now);
    let (ordered, _) = super::fallback::order_candidates_for_dispatch(&chain, &cooldowns, now);
    ordered
        .into_iter()
        .next()
        .or_else(|| chain.into_iter().next())
        .ok_or_else(|| {
            "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                .to_string()
        })
}

