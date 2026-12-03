use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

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

    #[cfg(not(target_os = "windows"))]
    {
        let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        for extra in extra_path_dirs {
            if extra.is_dir() && !dirs.iter().any(|d| d == extra) {
                dirs.push(extra.clone());
            }
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = extra_path_dirs;
    }

    for (k, v) in extra_env {
        let key = k.trim();
        if !key.is_empty() {
            cmd.env(key, v);
        }
    }
    cmd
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

    fn handle_server_request(&mut self, id: &Value, method: &str) {
        let reply = if method == "session/request_permission" {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "outcome": {
                        "outcome": "cancelled"
                    }
                }
            })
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
        deadline: Instant,
        mut collected_text: Option<&mut String>,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;

        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;

        loop {
            let now = Instant::now();
            if now >= deadline {
                let err_tail = self.stderr_snapshot();
                return Err(if err_tail.is_empty() {
                    format!("ACP 调用 {method} 超时")
                } else {
                    format!("ACP 调用 {method} 超时（stderr: {err_tail}）")
                });
            }
            let wait = deadline.saturating_duration_since(now);
            let msg = self.rx.recv_timeout(wait).map_err(|_| {
                let err_tail = self.stderr_snapshot();
                if err_tail.is_empty() {
                    format!("ACP 调用 {method} 超时")
                } else {
                    format!("ACP 调用 {method} 超时（stderr: {err_tail}）")
                }
            })?;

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

            // 2. Server-to-client request (permission or tool callback) -> reject in read-only mode
            if let (Some(req_id), Some(req_method)) =
                (val.get("id").filter(|v| !v.is_null()), val.get("method").and_then(Value::as_str))
            {
                self.handle_server_request(req_id, req_method);
                continue;
            }

            // 3. Streaming notification (`session/update`)
            if val.get("method").and_then(Value::as_str) == Some("session/update") {
                if let Some(buf) = collected_text.as_deref_mut() {
                    extract_session_update_text(val.get("params"), buf);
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

pub fn probe_acp_handshake(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    timeout: Duration,
) -> Result<AcpProbeInfo, String> {
    let deadline = Instant::now() + timeout;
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
        deadline,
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

    Ok(AcpProbeInfo {
        protocol_version,
        agent_name,
        agent_version,
        auth_methods,
    })
}

pub fn run_acp_prompt(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    prompt: &str,
    timeout: Duration,
) -> Result<(String, String), String> {
    let deadline = Instant::now() + timeout;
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
        deadline,
        None,
    )?;

    let cwd_str = workdir.to_string_lossy().to_string();
    let session_res = client.call(
        "session/new",
        json!({
            "cwd": cwd_str,
            "mcpServers": []
        }),
        deadline,
        None,
    )?;
    let session_id = session_res
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ACP session/new 未返回有效的 sessionId".to_string())?
        .to_string();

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
        deadline,
        Some(&mut collected),
    )?;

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
            "result": {"sessionId": "sess-001"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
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

        let (text, _stderr) = run_acp_prompt(
            &script_path,
            &[],
            &env,
            &dir,
            &[],
            "hello curator",
            Duration::from_secs(5),
        )
        .expect("run prompt on fake acp");
        assert_eq!(text, r#"{"actions":[]}"#);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
