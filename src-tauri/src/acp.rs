use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::models::CuratorModelOption;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const MAX_STDERR_BYTES: usize = 8192;

#[derive(Debug, Clone)]
pub struct AcpProbeInfo {
    pub protocol_version: u64,
    pub agent_name: String,
    pub agent_version: String,
    pub auth_methods: Vec<String>,
    pub current_model: String,
    pub available_models: Vec<CuratorModelOption>,
}

#[derive(Debug, Clone, Copy)]
pub struct AcpStructuredSink<'a> {
    pub mcp_binary: &'a Path,
    pub schema_path: &'a Path,
    pub output_path: &'a Path,
}

const ACP_CONTROL_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// 构建不受外部终端/IDE/Agent 沙盒污染的纯净子进程环境（通用白名单 + 用户显式配置覆盖）。
pub fn apply_clean_subprocess_env(
    cmd: &mut Command,
    extra_env: &BTreeMap<String, String>,
    extra_path_dirs: &[std::path::PathBuf],
) {
    let prev_path = std::env::var_os("PATH");
    #[cfg(not(target_os = "windows"))]
    let passthrough_keys: &[&str] = &[
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "SSH_AUTH_SOCK",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ];
    #[cfg(target_os = "windows")]
    let passthrough_keys: &[&str] = &[
        "SystemRoot",
        "SYSTEMROOT",
        "WINDIR",
        "windir",
        "COMSPEC",
        "ComSpec",
        "PATHEXT",
        "OS",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "TEMP",
        "TMP",
        "USERNAME",
        "USERDOMAIN",
        "COMPUTERNAME",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ];

    let real_home = crate::agent_hub::user_home_dir();
    let has_real_home = real_home != std::path::Path::new(".") && real_home.is_dir();

    let mut saved: Vec<(&str, std::ffi::OsString)> = Vec::with_capacity(passthrough_keys.len());
    for &key in passthrough_keys {
        if let Some(val) = std::env::var_os(key) {
            if !val.is_empty() {
                if has_real_home
                    && matches!(
                        key,
                        "XDG_CONFIG_HOME" | "XDG_DATA_HOME" | "XDG_STATE_HOME" | "XDG_CACHE_HOME"
                    )
                    && val
                        .to_string_lossy()
                        .replace('\\', "/")
                        .contains("/.canvas-dev/data/agent-accounts/")
                {
                    continue;
                }
                saved.push((key, val));
            }
        }
    }

    cmd.env_clear();
    for (k, v) in saved {
        cmd.env(k, v);
    }

    #[cfg(not(target_os = "windows"))]
    {
        if has_real_home {
            let current_home_differs = std::env::var_os("HOME")
                .map(|raw| std::path::PathBuf::from(raw) != real_home)
                .unwrap_or(true);
            if current_home_differs {
                cmd.env("HOME", &real_home);
            }
        }
        if std::env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("NO_COLOR", "1");

        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        let mut push_unique = |p: std::path::PathBuf| {
            if !p.as_os_str().is_empty() && !dirs.iter().any(|d| d == &p) {
                dirs.push(p);
            }
        };
        if has_real_home {
            for rel in [".local/bin", ".cargo/bin"] {
                let candidate = real_home.join(rel);
                if candidate.is_dir() {
                    push_unique(candidate);
                }
            }
        }
        for extra in extra_path_dirs {
            if extra.is_dir() {
                push_unique(extra.clone());
            }
        }
        for sys in [
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/usr/local/sbin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ] {
            let sp = std::path::PathBuf::from(sys);
            if sp.is_dir() {
                push_unique(sp);
            }
        }
        if let Some(raw_path) = prev_path {
            for p in std::env::split_paths(&raw_path) {
                if p.is_dir() {
                    push_unique(p);
                }
            }
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = extra_path_dirs;
        if has_real_home {
            let current_profile_differs = std::env::var_os("USERPROFILE")
                .map(|raw| std::path::PathBuf::from(raw) != real_home)
                .unwrap_or(true);
            if current_profile_differs {
                cmd.env("USERPROFILE", &real_home);
            }
        }
        cmd.env("NO_COLOR", "1");
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        let mut push_unique = |p: std::path::PathBuf| {
            if !p.as_os_str().is_empty() && !dirs.iter().any(|d| d == &p) {
                dirs.push(p);
            }
        };
        if has_real_home {
            for rel in [".local/bin", ".cargo/bin"] {
                let candidate = real_home.join(rel);
                if candidate.is_dir() {
                    push_unique(candidate);
                }
            }
        }
        if let Some(raw_path) = prev_path {
            for p in std::env::split_paths(&raw_path) {
                push_unique(p);
            }
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
    }

    for (k, v) in extra_env {
        let key = k.trim();
        if !key.is_empty() {
            cmd.env(key, v);
        }
    }
}

struct ChildKillGuard {
    child: Child,
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn build_acp_command(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
) -> Command {
    let is_cmd_shim = binary
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);

    let mut cmd = if cfg!(windows) && is_cmd_shim {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(binary);
        c
    } else {
        Command::new(binary)
    };

    cmd.current_dir(workdir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    apply_clean_subprocess_env(&mut cmd, extra_env, extra_path_dirs);
    cmd
}

struct AgyBrainCleanupGuard {
    home_dir: std::path::PathBuf,
    binary_is_agy: bool,
    session_id: Option<String>,
}

impl Drop for AgyBrainCleanupGuard {
    fn drop(&mut self) {
        if self.binary_is_agy {
            if let Some(ref sid) = self.session_id {
                cleanup_agy_brain_session_dir(&self.home_dir, sid);
            }
        }
    }
}

fn is_agy_binary(binary: &Path) -> bool {
    let raw = binary.to_string_lossy();
    let file_name = raw.rsplit(['/', '\\']).next().unwrap_or("");
    Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("agy"))
        .unwrap_or(false)
}

fn is_valid_agy_session_uuid(session_id: &str) -> bool {
    let sid = session_id.trim();
    if sid.len() != 36 {
        return false;
    }
    sid.bytes().enumerate().all(|(idx, b)| {
        if matches!(idx, 8 | 13 | 18 | 23) {
            b == b'-'
        } else {
            b.is_ascii_hexdigit()
        }
    })
}

fn cleanup_agy_brain_session_dir(home_dir: &Path, session_id: &str) {
    let sid = session_id.trim();
    if !is_valid_agy_session_uuid(sid) {
        return;
    }
    if home_dir == Path::new(".") || !home_dir.is_dir() {
        return;
    }
    let brain_dir = home_dir
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(sid);
    if brain_dir.exists() {
        let _ = std::fs::remove_dir_all(&brain_dir);
    }
}

struct AcpSessionClient {
    guard: ChildKillGuard,
    stdin: std::process::ChildStdin,
    rx: mpsc::Receiver<Option<String>>,
    stderr_buf: Arc<Mutex<String>>,
    next_id: i64,
}

impl AcpSessionClient {
    fn spawn(
        binary: &Path,
        args: &[String],
        extra_env: &BTreeMap<String, String>,
        workdir: &Path,
        extra_path_dirs: &[std::path::PathBuf],
    ) -> Result<Self, String> {
        let mut cmd = build_acp_command(binary, args, extra_env, workdir, extra_path_dirs);
        // Mark ACP child processes as internal Sevo runs so native hooks stay silent.
        cmd.env("SEVO_INTERNAL_RUN", "1")
            .env("SEVO_EDITOR_INTERNAL_RUN", "1");
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 ACP 进程失败 ({}): {e}", binary.display()))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法获取 ACP 进程标准输入管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法获取 ACP 进程标准输出管道".to_string())?;
        let stderr = child.stderr.take();

        let stderr_buf = Arc::new(Mutex::new(String::new()));
        if let Some(mut err_pipe) = stderr {
            let err_store = stderr_buf.clone();
            thread::spawn(move || {
                let mut tmp = [0u8; 2048];
                loop {
                    match err_pipe.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let chunk = String::from_utf8_lossy(&tmp[..n]);
                            if let Ok(mut guard) = err_store.lock() {
                                if guard.len() < MAX_STDERR_BYTES {
                                    let remain = MAX_STDERR_BYTES - guard.len();
                                    guard.push_str(&chunk.chars().take(remain).collect::<String>());
                                }
                            }
                        }
                    }
                }
            });
        }

        let (tx, rx) = mpsc::channel::<Option<String>>();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line_res in reader.lines() {
                match line_res {
                    Ok(line) => {
                        if tx.send(Some(line)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(None);
        });

        Ok(Self {
            guard: ChildKillGuard { child },
            stdin,
            rx,
            stderr_buf,
            next_id: 1,
        })
    }

    fn stderr_snapshot(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    fn send_json(&mut self, value: &Value) -> Result<(), String> {
        let mut encoded = serde_json::to_string(value)
            .map_err(|e| format!("编码 ACP JSON-RPC 请求失败: {e}"))?;
        encoded.push('\n');
        self.stdin
            .write_all(encoded.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("写入 ACP 标准输入失败: {e}"))
    }

    fn handle_server_request(&mut self, id: &Value, method: &str, params: Option<&Value>) {
        let reply = if method == "session/request_permission" {
            let is_submit_sink = params
                .and_then(|p| p.get("toolCall"))
                .map(|tc| {
                    let title = tc
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let name = tc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    title.contains("submit_result")
                        || title.contains("sevo_submit")
                        || name.contains("submit_result")
                        || name.contains("sevo_submit")
                })
                .unwrap_or(false);

            let allow_option_id = if is_submit_sink {
                params
                    .and_then(|p| p.get("options"))
                    .and_then(Value::as_array)
                    .and_then(|opts| {
                        opts.iter()
                            .find(|o| {
                                o.get("kind")
                                    .and_then(Value::as_str)
                                    .map(|k| k.eq_ignore_ascii_case("allow_once"))
                                    .unwrap_or(false)
                            })
                            .or_else(|| {
                                opts.iter().find(|o| {
                                    let kind = o
                                        .get("kind")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_ascii_lowercase();
                                    let oid = o
                                        .get("optionId")
                                        .or_else(|| o.get("id"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_ascii_lowercase();
                                    kind.starts_with("allow")
                                        || oid.contains("allow")
                                        || oid.contains("approve")
                                })
                            })
                            .and_then(|o| {
                                o.get("optionId")
                                    .or_else(|| o.get("id"))
                                    .and_then(Value::as_str)
                            })
                            .map(str::to_string)
                    })
            } else {
                None
            };

            if let Some(opt_id) = allow_option_id {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "outcome": {
                            "outcome": "selected",
                            "optionId": opt_id
                        }
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "outcome": {
                            "outcome": "cancelled"
                        }
                    }
                })
            }
        } else {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Sevo curator runs in strict read-only mode (rejected {method})")
                }
            })
        };
        let _ = self.send_json(&reply);
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        idle_timeout: Duration,
        mut collected_text: Option<&mut String>,
        on_chunk: Option<&(dyn Fn(&str) + Send + Sync)>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;

        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;

        let mut last_activity = Instant::now();

        loop {
            if let Some(flag) = cancel {
                if flag.load(Ordering::SeqCst) {
                    return Err("已手动取消本次提炼".to_string());
                }
            }
            let elapsed_idle = last_activity.elapsed();
            if elapsed_idle >= idle_timeout {
                let err_tail = self.stderr_snapshot();
                let secs = idle_timeout.as_secs();
                return Err(if err_tail.is_empty() {
                    format!("ACP 调用 {method} 连续 {secs} 秒无响应，已触发静默死锁保护")
                } else {
                    format!("ACP 调用 {method} 连续 {secs} 秒无响应（stderr: {err_tail}）")
                });
            }
            // 切片等待，保证取消标记在 300ms 内被响应，且每次收到任何协议流都会重置空闲计时
            let wait = idle_timeout
                .saturating_sub(elapsed_idle)
                .min(Duration::from_millis(300));
            let msg = match self.rx.recv_timeout(wait) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!("ACP 进程消息通道意外断开（调用 {method}）"));
                }
            };

            let Some(line) = msg else {
                let status_note = match self.guard.child.try_wait() {
                    Ok(Some(st)) => format!("exit {}", st.code().unwrap_or(-1)),
                    _ => "进程已退出".to_string(),
                };
                let err_tail = self.stderr_snapshot();
                return Err(if err_tail.is_empty() {
                    format!("ACP 进程在 {method} 返回前提前退出 ({status_note})")
                } else {
                    format!("ACP 进程在 {method} 返回前提前退出 ({status_note}): {err_tail}")
                });
            };

            // 收到任何标准输出行即刷新活跃时间戳，流式推理/工具调用期间无总时长上限
            last_activity = Instant::now();

            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.starts_with('{') {
                continue;
            }

            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };

            // 1. Response to our outgoing request
            let has_result_or_error = val.get("result").is_some() || val.get("error").is_some();
            if has_result_or_error && val.get("id").and_then(Value::as_i64) == Some(id) {
                if let Some(err_obj) = val.get("error").filter(|v| !v.is_null()) {
                    let msg = err_obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("未知 ACP 错误");
                    let code = err_obj.get("code").and_then(Value::as_i64).unwrap_or(-1);
                    return Err(format!("ACP {method} 返回错误 ({code}): {msg}"));
                }
                return Ok(val.get("result").cloned().unwrap_or(Value::Null));
            }

            // 2. Server-to-client request (allow structured submit_result sink, reject arbitrary write/exec tools)
            if let (Some(req_id), Some(req_method)) =
                (val.get("id").filter(|v| !v.is_null()), val.get("method").and_then(Value::as_str))
            {
                self.handle_server_request(req_id, req_method, val.get("params"));
                continue;
            }

            // 3. Streaming notification (`session/update`)
            if val.get("method").and_then(Value::as_str) == Some("session/update") {
                if let Some(buf) = collected_text.as_deref_mut() {
                    let before_len = buf.len();
                    extract_session_update_text(val.get("params"), buf);
                    if let Some(cb) = on_chunk {
                        if buf.len() > before_len {
                            cb(&buf[before_len..]);
                        } else if let Some(progress_delta) =
                            extract_session_progress_preview(val.get("params"))
                        {
                            cb(&progress_delta);
                        }
                    }
                }
            }
        }
    }
}

fn extract_content_text(content: &Value, out: &mut String) {
    if let Some(text) = content.as_str() {
        out.push_str(text);
        return;
    }
    if let Some(obj) = content.as_object() {
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("text");
        if kind == "text" {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        return;
    }
    if let Some(arr) = content.as_array() {
        for item in arr {
            extract_content_text(item, out);
        }
    }
}

fn extract_session_update_text(params: Option<&Value>, out: &mut String) {
    let Some(update) = params.and_then(|p| p.get("update")) else {
        return;
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            if let Some(content) = update.get("content") {
                extract_content_text(content, out);
            } else if let Some(chunk) = update.get("chunk").and_then(Value::as_str) {
                out.push_str(chunk);
            }
        }
        "agent_message" => {
            if out.is_empty() {
                if let Some(content) = update.get("content") {
                    extract_content_text(content, out);
                }
            }
        }
        _ => {}
    }
}

/// 提取思考分块或工具调用状态文本供前端进度横幅实时展示（不混入最终正文缓冲区）。
fn extract_session_progress_preview(params: Option<&Value>) -> Option<String> {
    let update = params?.get("update")?;
    let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("");
    match kind {
        "agent_thought_chunk" => {
            let mut tmp = String::new();
            if let Some(content) = update.get("content") {
                extract_content_text(content, &mut tmp);
            } else if let Some(chunk) = update.get("chunk").and_then(Value::as_str) {
                tmp.push_str(chunk);
            }
            if tmp.is_empty() { None } else { Some(tmp) }
        }
        "tool_call" => {
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("submit_result");
            Some(format!("\n[调用工具 {title} 提交结构化结果…]\n"))
        }
        _ => None,
    }
}

fn push_unique_model(
    out: &mut Vec<CuratorModelOption>,
    id: &str,
    label: &str,
    description: &str,
) {
    let clean_id = id.trim();
    if clean_id.is_empty() {
        return;
    }
    if out.iter().any(|m| m.id == clean_id) {
        return;
    }
    let clean_label = label.trim();
    out.push(CuratorModelOption {
        id: clean_id.to_string(),
        label: if clean_label.is_empty() {
            clean_id.to_string()
        } else {
            clean_label.to_string()
        },
        description: description.trim().to_string(),
    });
}

fn collect_config_option_choices(items: &[Value], out: &mut Vec<CuratorModelOption>) {
    for item in items {
        if let Some(sub_options) = item.get("options").and_then(Value::as_array) {
            collect_config_option_choices(sub_options, out);
            continue;
        }
        let value = item
            .get("value")
            .and_then(Value::as_str)
            .or_else(|| item.get("id").and_then(Value::as_str))
            .unwrap_or("");
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| item.get("label").and_then(Value::as_str))
            .unwrap_or(value);
        let desc = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        push_unique_model(out, value, name, desc);
    }
}

/// Extract `(current_model, available_models, config_option_id)` from ACP `session/new` response.
/// Supports both modern `configOptions` (category/id == "model") and `models` (`availableModels`).
pub(crate) fn extract_models_from_session_new(
    session_res: &Value,
) -> (String, Vec<CuratorModelOption>, Option<String>) {
    let mut current = String::new();
    let mut options: Vec<CuratorModelOption> = Vec::new();
    let mut config_id: Option<String> = None;

    if let Some(cfg_list) = session_res.get("configOptions").and_then(Value::as_array) {
        if let Some(model_cfg) = cfg_list.iter().find(|item| {
            let cat = item
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("");
            let id = item.get("id").and_then(Value::as_str).unwrap_or("");
            cat.eq_ignore_ascii_case("model") || id.eq_ignore_ascii_case("model")
        }) {
            config_id = model_cfg
                .get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(cur) = model_cfg.get("currentValue").and_then(Value::as_str) {
                current = cur.trim().to_string();
            }
            if let Some(raw_opts) = model_cfg.get("options").and_then(Value::as_array) {
                collect_config_option_choices(raw_opts, &mut options);
            }
        }
    }

    if options.is_empty() {
        if let Some(models_obj) = session_res.get("models").and_then(Value::as_object) {
            if current.is_empty() {
                if let Some(cur) = models_obj
                    .get("currentModelId")
                    .or_else(|| models_obj.get("current"))
                    .and_then(Value::as_str)
                {
                    current = cur.trim().to_string();
                }
            }
            if let Some(avail) = models_obj
                .get("availableModels")
                .or_else(|| models_obj.get("available"))
                .and_then(Value::as_array)
            {
                for item in avail {
                    let id = item
                        .get("modelId")
                        .or_else(|| item.get("id"))
                        .or_else(|| item.get("value"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let name = item
                        .get("name")
                        .or_else(|| item.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or(id);
                    let desc = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    push_unique_model(&mut options, id, name, desc);
                }
            }
        }
    }

    if !current.is_empty() && !options.iter().any(|m| m.id == current) {
        push_unique_model(&mut options, &current, &current, "");
    }

    (current, options, config_id)
}

pub fn probe_acp_handshake(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    timeout: Duration,
) -> Result<AcpProbeInfo, String> {
    let mut _brain_cleanup = AgyBrainCleanupGuard {
        home_dir: crate::agent_hub::user_home_dir(),
        binary_is_agy: is_agy_binary(binary),
        session_id: None,
    };
    let mut client = AcpSessionClient::spawn(binary, args, extra_env, workdir, extra_path_dirs)?;
    let init_res = client.call(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {
                "name": "sevo",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        timeout,
        None,
        None,
        None,
    )?;

    let protocol_version = init_res
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let agent_info = init_res.get("agentInfo");
    let agent_name = agent_info
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let agent_version = agent_info
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let auth_methods = init_res
        .get("authMethods")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    // Best-effort `session/new` to discover available models without failing handshake if auth is needed
    let mut current_model = String::new();
    let mut available_models = Vec::new();
    let cwd_str = workdir.to_string_lossy().to_string();
    if let Ok(session_res) = client.call(
        "session/new",
        json!({
            "cwd": cwd_str,
            "mcpServers": []
        }),
        timeout,
        None,
        None,
        None,
    ) {
        if let Some(sid) = session_res
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            _brain_cleanup.session_id = Some(sid.to_string());
        }
        let (cur, opts, _) = extract_models_from_session_new(&session_res);
        current_model = cur;
        available_models = opts;
    }

    Ok(AcpProbeInfo {
        protocol_version,
        agent_name,
        agent_version,
        auth_methods,
        current_model,
        available_models,
    })
}

pub fn run_acp_prompt(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    model: Option<&str>,
    prompt: &str,
    structured_sink: Option<AcpStructuredSink<'_>>,
    idle_timeout: Duration,
    on_chunk: Option<&(dyn Fn(&str) + Send + Sync)>,
    cancel: Option<&AtomicBool>,
) -> Result<(String, String), String> {
    let cleanup_home = crate::agent_hub::user_home_dir();
    run_acp_prompt_with_cleanup_home(
        binary,
        args,
        extra_env,
        workdir,
        extra_path_dirs,
        model,
        prompt,
        structured_sink,
        idle_timeout,
        on_chunk,
        cancel,
        &cleanup_home,
    )
}

fn run_acp_prompt_with_cleanup_home(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    model: Option<&str>,
    prompt: &str,
    structured_sink: Option<AcpStructuredSink<'_>>,
    idle_timeout: Duration,
    on_chunk: Option<&(dyn Fn(&str) + Send + Sync)>,
    cancel: Option<&AtomicBool>,
    cleanup_home: &Path,
) -> Result<(String, String), String> {
    let ctrl_timeout = ACP_CONTROL_IDLE_TIMEOUT.min(idle_timeout.max(Duration::from_secs(5)));
    // Declared before `client` so Drop runs AFTER `client` kills/waits for the ACP subprocess.
    let mut brain_cleanup = AgyBrainCleanupGuard {
        home_dir: cleanup_home.to_path_buf(),
        binary_is_agy: is_agy_binary(binary),
        session_id: None,
    };
    let mut client = AcpSessionClient::spawn(binary, args, extra_env, workdir, extra_path_dirs)?;

    let _init_res = client.call(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {
                "name": "sevo",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        ctrl_timeout,
        None,
        None,
        cancel,
    )?;

    let cwd_str = workdir.to_string_lossy().to_string();
    let mcp_servers = match structured_sink {
        Some(ref sink) if sink.mcp_binary.is_file() => json!([{
            "name": "sevo_submit",
            "command": sink.mcp_binary.to_string_lossy(),
            "args": [
                "submit-sink",
                sink.schema_path.to_string_lossy(),
                sink.output_path.to_string_lossy()
            ],
            "env": [
                {"name": "SEVO_INTERNAL_RUN", "value": "1"}
            ]
        }]),
        _ => json!([]),
    };

    let session_res = client.call(
        "session/new",
        json!({
            "cwd": cwd_str,
            "mcpServers": mcp_servers
        }),
        ctrl_timeout,
        None,
        None,
        cancel,
    )?;
    let session_id = session_res
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ACP session/new 未返回有效的 sessionId".to_string())?
        .to_string();
    brain_cleanup.session_id = Some(session_id.clone());

    if let Some(target_model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        let (current_model, _, config_id) = extract_models_from_session_new(&session_res);
        if current_model != target_model {
            if let Some(cfg_id) = config_id {
                client
                    .call(
                        "session/set_config_option",
                        json!({
                            "sessionId": session_id,
                            "configId": cfg_id,
                            "value": target_model
                        }),
                        ctrl_timeout,
                        None,
                        None,
                        cancel,
                    )
                    .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?;
            } else if session_res.get("models").is_some() {
                client
                    .call(
                        "session/set_model",
                        json!({
                            "sessionId": session_id,
                            "modelId": target_model
                        }),
                        ctrl_timeout,
                        None,
                        None,
                        cancel,
                    )
                    .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?;
            } else {
                let first_try = client.call(
                    "session/set_config_option",
                    json!({
                        "sessionId": session_id,
                        "configId": "model",
                        "value": target_model
                    }),
                    ctrl_timeout,
                    None,
                    None,
                    cancel,
                );
                if first_try.is_err() {
                    client
                        .call(
                            "session/set_model",
                            json!({
                                "sessionId": session_id,
                                "modelId": target_model
                            }),
                            ctrl_timeout,
                            None,
                            None,
                            cancel,
                        )
                        .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?;
                }
            }
        }
    }

    let mut collected = String::new();
    let prompt_res = client.call(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [
                {
                    "type": "text",
                    "text": prompt
                }
            ]
        }),
        idle_timeout,
        Some(&mut collected),
        on_chunk,
        cancel,
    )?;

    // 优先采用 MCP 工具 submit_result 经过 Schema 验真落盘的结构化 JSON
    if let Some(ref sink) = structured_sink {
        if let Ok(tool_json) = std::fs::read_to_string(sink.output_path) {
            let trimmed = tool_json.trim();
            if !trimmed.is_empty() {
                return Ok((trimmed.to_string(), client.stderr_snapshot()));
            }
        }
    }

    // Fallback: some implementations also place text directly inside the prompt result
    if collected.trim().is_empty() {
        for key in ["text", "output", "result", "content"] {
            if let Some(val) = prompt_res.get(key) {
                extract_content_text(val, &mut collected);
                if !collected.trim().is_empty() {
                    break;
                }
            }
        }
    }

    let stderr = client.stderr_snapshot();
    Ok((collected, stderr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_session_update_text_handles_chunk_and_array() {
        let mut out = String::new();
        let p1 = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "{\"actions\":" }
            }
        });
        let p2 = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": [{ "type": "text", "text": "[]}" }]
            }
        });
        let p_thought = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": "thinking..." }
            }
        });
        extract_session_update_text(Some(&p1), &mut out);
        extract_session_update_text(Some(&p_thought), &mut out);
        extract_session_update_text(Some(&p2), &mut out);
        assert_eq!(out, r#"{"actions":[]}"#);
    }

    #[cfg(unix)]
    #[test]
    fn test_acp_stdio_handshake_prompt_and_permission_cancel_roundtrip() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "sevo-acp-mock-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let script_path = dir.join("fake-acp.py");
        let script = r#"#!/usr/bin/env python3
import json, sys

selected_model = "fake-default"
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "fake-acp-agent", "version": "1.2.3"},
                "agentCapabilities": {}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "sessionId": "sess-001",
                "configOptions": [{
                    "type": "select",
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "currentValue": selected_model,
                    "options": [
                        {"value": "fake-default", "name": "Fake Default"},
                        {"value": "fake-pro", "name": "Fake Pro"}
                    ]
                }]
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/set_config_option":
        selected_model = msg["params"]["value"]
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"ok": True}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        assert selected_model == "fake-pro", f"expected fake-pro, got {selected_model}"
        # Test permission rejection guardrail
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "session/request_permission",
            "params": {"sessionId": "sess-001"}
        }) + "\n")
        sys.stdout.flush()
        perm_reply = json.loads(sys.stdin.readline())
        assert perm_reply["id"] == 99
        assert perm_reply["result"]["outcome"]["outcome"] == "cancelled"

        # Stream response chunks
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-001",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "{\"actions\":[]}"}
                }
            }
        }) + "\n")
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"#;
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let env = BTreeMap::new();
        let probe = probe_acp_handshake(
            &script_path,
            &[],
            &env,
            &dir,
            &[],
            Duration::from_secs(5),
        )
        .expect("probe fake acp");
        assert_eq!(probe.agent_name, "fake-acp-agent");
        assert_eq!(probe.agent_version, "1.2.3");
        assert_eq!(probe.current_model, "fake-default");
        assert_eq!(probe.available_models.len(), 2);
        assert_eq!(probe.available_models[1].id, "fake-pro");

        let (text, _stderr) = run_acp_prompt(
            &script_path,
            &[],
            &env,
            &dir,
            &[],
            Some("fake-pro"),
            "hello curator",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect("run prompt on fake acp");
        assert_eq!(text, r#"{"actions":[]}"#);

        // Verify clean env whitelist strips arbitrary inherited vars while preserving explicit extra_env,
        // and auto-approves `sevo_submit` permission while rejecting arbitrary tools!
        std::env::set_var("SEVO_UNEXPECTED_HOST_POLLUTION_TEST", "polluted_1");
        let sink_out = dir.join("sink_result.json");
        let sink_schema = dir.join("sink_schema.json");
        std::fs::write(&sink_schema, r#"{"type":"object"}"#).unwrap();
        let script2_path = dir.join("fake-acp-sink.py");
        let script2 = format!(
            r#"#!/usr/bin/env python3
import json, os, sys

assert "SEVO_UNEXPECTED_HOST_POLLUTION_TEST" not in os.environ, "host pollution leaked!"
assert os.environ.get("EXPLICIT_USER_KEY") == "kept_ok", "explicit extra_env missing!"
assert os.environ.get("SEVO_INTERNAL_RUN") == "1", "SEVO_INTERNAL_RUN missing!"
assert os.environ.get("SEVO_EDITOR_INTERNAL_RUN") == "1", "SEVO_EDITOR_INTERNAL_RUN missing!"

for line in sys.stdin:
    line = line.strip()
    if not line: continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"protocolVersion":1,"agentInfo":{{"name":"fake2","version":"1.0"}},"agentCapabilities":{{}}}}}}) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        mcps = msg["params"].get("mcpServers", [])
        assert len(mcps) == 1 and mcps[0]["name"] == "sevo_submit"
        assert {{"name": "SEVO_INTERNAL_RUN", "value": "1"}} in mcps[0].get("env", [])
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"sessionId":"sess-002"}}}}) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        # 1. Request permission for sevo_submit -> must be auto-selected 'approve_once'
        sys.stdout.write(json.dumps({{
            "jsonrpc":"2.0","id":101,"method":"session/request_permission",
            "params":{{
                "sessionId":"sess-002",
                "options":[
                    {{"optionId":"approve_once","kind":"allow_once"}},
                    {{"optionId":"reject","kind":"reject_once"}}
                ],
                "toolCall":{{"title":"mcp__sevo_submit__submit_result"}}
            }}
        }}) + "\n")
        sys.stdout.flush()
        r1 = json.loads(sys.stdin.readline())
        assert r1["result"]["outcome"] == {{"outcome":"selected","optionId":"approve_once"}}, f"unexpected r1: {{r1}}"

        # 2. Request permission for bash -> must STILL be cancelled!
        sys.stdout.write(json.dumps({{
            "jsonrpc":"2.0","id":102,"method":"session/request_permission",
            "params":{{
                "sessionId":"sess-002",
                "options":[{{"optionId":"approve_once","kind":"allow_once"}}],
                "toolCall":{{"title":"bash"}}
            }}
        }}) + "\n")
        sys.stdout.flush()
        r2 = json.loads(sys.stdin.readline())
        assert r2["result"]["outcome"]["outcome"] == "cancelled"

        with open({out_repr}, "w") as wf:
            wf.write('{{"decisions":[{{"clue_id":"c1","verdict":"keep","priority":5,"reason":"ok"}}]}}')
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"stopReason":"end_turn"}}}}) + "\n")
        sys.stdout.flush()
"#,
            out_repr = serde_json::to_string(&sink_out.to_string_lossy().to_string()).unwrap()
        );
        std::fs::write(&script2_path, script2).unwrap();
        std::fs::set_permissions(&script2_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut custom_env = BTreeMap::new();
        custom_env.insert("EXPLICIT_USER_KEY".to_string(), "kept_ok".to_string());
        let (sink_text, _) = run_acp_prompt(
            &script2_path,
            &[],
            &custom_env,
            &dir,
            &[],
            None,
            "submit via tool",
            Some(AcpStructuredSink {
                mcp_binary: &script_path, // existing executable file so `is_file()` passes
                schema_path: &sink_schema,
                output_path: &sink_out,
            }),
            Duration::from_secs(5),
            None,
            None,
        )
        .expect("run acp prompt with structured sink");
        std::env::remove_var("SEVO_UNEXPECTED_HOST_POLLUTION_TEST");
        assert!(sink_text.contains(r#""clue_id":"c1""#));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_agy_brain_session_cleanup_runs_on_success_and_error() {
        use std::os::unix::fs::PermissionsExt;

        assert!(is_agy_binary(Path::new("/usr/local/bin/agy")));
        assert!(is_agy_binary(Path::new(r"C:\tools\agy.cmd")));
        assert!(!is_agy_binary(Path::new("/usr/local/bin/cursor-agent")));

        let valid_uuid = "12345678-1234-4abc-8def-0123456789ab";
        let valid_uuid_err = "abcdef01-2345-4678-9abc-def012345678";
        assert!(is_valid_agy_session_uuid(valid_uuid));
        assert!(!is_valid_agy_session_uuid("sess-002"));
        assert!(!is_valid_agy_session_uuid("../12345678-1234-4abc-8def-0123456789ab"));

        let dir = std::env::temp_dir().join(format!(
            "sevo-agy-brain-cleanup-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let fake_home = dir.join("home");
        let brain_ok = fake_home
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join(valid_uuid);
        let brain_err = fake_home
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join(valid_uuid_err);
        let brain_other = fake_home
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join("real-user-session-id");
        std::fs::create_dir_all(&brain_ok).unwrap();
        std::fs::create_dir_all(&brain_err).unwrap();
        std::fs::create_dir_all(&brain_other).unwrap();
        std::fs::write(brain_ok.join("empty.txt"), "").unwrap();
        std::fs::write(brain_err.join("empty.txt"), "").unwrap();

        let agy_bin = dir.join("agy");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys

for line in sys.stdin:
    line = line.strip()
    if not line: continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"protocolVersion":1,"agentInfo":{{"name":"agy","version":"1.0"}},"agentCapabilities":{{}}}}}}) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"sessionId":"{valid_uuid}"}}}}) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        prompt_text = msg["params"]["prompt"][0]["text"]
        if "FAIL" in prompt_text:
            sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"error":{{"code":-32000,"message":"simulated failure"}}}}) + "\n")
        else:
            sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"stopReason":"end_turn","text":"{{}}"}}}}) + "\n")
        sys.stdout.flush()
"#
        );
        std::fs::write(&agy_bin, &script).unwrap();
        std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let env = BTreeMap::new();
        let res_ok = run_acp_prompt_with_cleanup_home(
            &agy_bin,
            &[],
            &env,
            &dir,
            &[],
            None,
            "SUCCESS",
            None,
            Duration::from_secs(5),
            None,
            None,
            &fake_home,
        );
        assert!(res_ok.is_ok(), "expected ok: {res_ok:?}");
        assert!(!brain_ok.exists(), "brain_ok must be cleaned up");
        assert!(brain_other.exists(), "unrelated brain dir must stay intact");

        let script_err = script.replace(valid_uuid, valid_uuid_err);
        std::fs::write(&agy_bin, script_err).unwrap();
        let res_err = run_acp_prompt_with_cleanup_home(
            &agy_bin,
            &[],
            &env,
            &dir,
            &[],
            None,
            "FAIL",
            None,
            Duration::from_secs(5),
            None,
            None,
            &fake_home,
        );
        assert!(res_err.is_err(), "expected err");
        assert!(!brain_err.exists(), "brain_err must be cleaned up on error too");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
