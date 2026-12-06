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

#[cfg(unix)]
use std::os::unix::process::CommandExt as UnixCommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const MAX_STDERR_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone)]
pub struct AcpProbeInfo {
    pub protocol_version: u64,
    pub agent_name: String,
    pub agent_version: String,
    pub auth_methods: Vec<String>,
    pub current_model: String,
    pub available_models: Vec<CuratorModelOption>,
    pub thought_config_id: Option<String>,
    pub current_thought: String,
    pub thought_options: Vec<CuratorModelOption>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AcpSessionOptions {
    pub model_config_id: Option<String>,
    pub current_model: String,
    pub models: Vec<CuratorModelOption>,
    pub thought_config_id: Option<String>,
    pub current_thought: String,
    pub thought_options: Vec<CuratorModelOption>,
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
    own_process_group: bool,
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        let pid = self.child.id();
        #[cfg(unix)]
        {
            let can_kill_pg = self.own_process_group && pid > 0 && pid != std::process::id();
            let already_exited = matches!(self.child.try_wait(), Ok(Some(_)));
            if !already_exited {
                if can_kill_pg {
                    let pg_target = format!("-{pid}");
                    let _ = Command::new("/bin/kill")
                        .args(["-TERM", &pg_target])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    for _ in 0..5 {
                        if matches!(self.child.try_wait(), Ok(Some(_))) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                }
                if !matches!(self.child.try_wait(), Ok(Some(_))) {
                    let _ = self.child.kill();
                }
            }
            let _ = self.child.wait();
            if can_kill_pg {
                let pg_target = format!("-{pid}");
                let _ = Command::new("/bin/kill")
                    .args(["-KILL", &pg_target])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        #[cfg(windows)]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if pid > 0 {
                let _ = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn push_stderr_tail_bytes(buf: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) {
    if chunk.is_empty() || max_bytes == 0 {
        return;
    }
    if chunk.len() >= max_bytes {
        buf.clear();
        buf.extend_from_slice(&chunk[chunk.len() - max_bytes..]);
        return;
    }
    let total = buf.len() + chunk.len();
    if total > max_bytes {
        buf.drain(..(total - max_bytes));
    }
    buf.extend_from_slice(chunk);
}

fn decode_utf8_tail_lossy(buf: &[u8]) -> String {
    if buf.is_empty() {
        return String::new();
    }
    // Skip at most 3 leading UTF-8 continuation bytes (10xxxxxx) left by byte-level ring truncation.
    let mut start = 0usize;
    while start < buf.len() && start < 3 && (buf[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    String::from_utf8_lossy(&buf[start..]).trim().to_string()
}

fn truncate_str_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn summarize_json_value(val: &Value, max_chars: usize) -> String {
    if val.is_null() {
        return String::new();
    }
    let raw = if let Some(s) = val.as_str() {
        s.trim().to_string()
    } else {
        serde_json::to_string(val).unwrap_or_default()
    };
    truncate_str_chars(raw.trim(), max_chars)
}

fn is_ascii_boundary(b: u8) -> bool {
    !b.is_ascii_alphanumeric() && b != b'_'
}

fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel_idx) = input[cursor..].find("://") {
        let scheme_end = cursor + rel_idx + 3;
        out.push_str(&input[cursor..scheme_end]);
        let rest = &input[scheme_end..];
        let auth_end_rel = rest
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>' | ')' | ']' | '}' | ',' | ';')
            })
            .unwrap_or(rest.len());
        let authority = &rest[..auth_end_rel];
        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            if let Some(colon_pos) = userinfo.find(':') {
                let user = &userinfo[..colon_pos];
                if user.is_empty() {
                    out.push_str(":[REDACTED]");
                } else {
                    out.push_str("[REDACTED]:[REDACTED]");
                }
                out.push_str(&authority[at_pos..]);
            } else {
                out.push_str(authority);
            }
        } else {
            out.push_str(authority);
        }
        cursor = scheme_end + auth_end_rel;
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_bearer_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last_copied = 0usize;
    while i + 7 <= bytes.len() {
        if (i == 0 || is_ascii_boundary(bytes[i - 1]))
            && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
            && (bytes[i + 6] == b' ' || bytes[i + 6] == b'\t')
        {
            let mut j = i + 6;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            let val_start = j;
            while j < bytes.len()
                && !bytes[j].is_ascii_whitespace()
                && !matches!(
                    bytes[j],
                    b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'\\' | b'|'
                )
            {
                j += 1;
            }
            let token = &input[val_start..j];
            if token.len() >= 4 && !input[val_start..].starts_with("[REDACTED]") {
                out.push_str(&input[last_copied..val_start]);
                out.push_str("[REDACTED]");
                last_copied = j;
                i = j;
                continue;
            }
        }
        i += 1;
        while i < bytes.len() && !input.is_char_boundary(i) {
            i += 1;
        }
    }
    out.push_str(&input[last_copied..]);
    out
}

fn redact_kv_secrets(input: &str) -> String {
    const KEYS: &[&str] = &[
        "client_secret",
        "access_token",
        "refresh_token",
        "secret_key",
        "auth_token",
        "authorization",
        "id_token",
        "api_key",
        "api-key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token",
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last_copied = 0usize;
    while i < bytes.len() {
        let at_boundary = i == 0 || is_ascii_boundary(bytes[i - 1]);
        let mut matched_end = None;
        if at_boundary {
            for &key in KEYS {
                let klen = key.len();
                if i + klen <= bytes.len() && bytes[i..i + klen].eq_ignore_ascii_case(key.as_bytes())
                {
                    let after = i + klen;
                    if after < bytes.len()
                        && (is_ascii_boundary(bytes[after]) || bytes[after] == b'"' || bytes[after] == b'\'')
                    {
                        matched_end = Some(after);
                        break;
                    }
                }
            }
        }
        if let Some(mut pos) = matched_end {
            if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                pos += 1;
            }
            while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && (bytes[pos] == b'=' || bytes[pos] == b':') {
                pos += 1;
                while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
                    pos += 1;
                }
                let quote = if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                    let q = bytes[pos];
                    pos += 1;
                    Some(q)
                } else {
                    None
                };
                let val_start = pos;
                if quote.is_none() && input[val_start..].starts_with("[REDACTED]") {
                    i = val_start + "[REDACTED]".len();
                    continue;
                }
                if quote.is_none()
                    && input[val_start..]
                        .get(..7)
                        .is_some_and(|p| p.eq_ignore_ascii_case("bearer "))
                {
                    i = val_start;
                    continue;
                }
                let mut val_end = pos;
                if let Some(q) = quote {
                    while val_end < bytes.len()
                        && bytes[val_end] != q
                        && bytes[val_end] != b'\n'
                        && bytes[val_end] != b'\r'
                    {
                        val_end += 1;
                    }
                } else {
                    while val_end < bytes.len()
                        && !bytes[val_end].is_ascii_whitespace()
                        && !matches!(
                            bytes[val_end],
                            b'"' | b'\'' | b',' | b'&' | b';' | b'}' | b')' | b'|'
                        )
                    {
                        val_end += 1;
                    }
                }
                let raw_val = input[val_start..val_end].trim();
                let skip = raw_val.len() < 4
                    || raw_val == "[REDACTED]"
                    || raw_val.starts_with("[REDACTED]")
                    || raw_val.eq_ignore_ascii_case("null")
                    || raw_val.eq_ignore_ascii_case("true")
                    || raw_val.eq_ignore_ascii_case("false")
                    || raw_val.eq_ignore_ascii_case("none");
                if !skip && input.is_char_boundary(val_start) && input.is_char_boundary(val_end) {
                    out.push_str(&input[last_copied..val_start]);
                    out.push_str("[REDACTED]");
                    last_copied = val_end;
                    i = val_end;
                    continue;
                }
            }
        }
        i += 1;
        while i < bytes.len() && !input.is_char_boundary(i) {
            i += 1;
        }
    }
    out.push_str(&input[last_copied..]);
    out
}

fn redact_prefixed_keys(input: &str) -> String {
    const PREFIXES: &[&str] = &[
        "github_pat_",
        "sk-proj-",
        "sk-ant-",
        "sk-",
        "AIza",
        "ghp_",
        "gho_",
        "xoxb-",
        "xoxp-",
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last_copied = 0usize;
    while i < bytes.len() {
        let at_boundary = i == 0 || is_ascii_boundary(bytes[i - 1]);
        let mut matched_prefix: Option<&str> = None;
        if at_boundary {
            for &prefix in PREFIXES {
                let plen = prefix.len();
                if i + plen <= bytes.len() && &bytes[i..i + plen] == prefix.as_bytes() {
                    matched_prefix = Some(prefix);
                    break;
                }
            }
        }
        if let Some(prefix) = matched_prefix {
            let body_start = i + prefix.len();
            let mut body_end = body_start;
            while body_end < bytes.len()
                && (bytes[body_end].is_ascii_alphanumeric()
                    || bytes[body_end] == b'_'
                    || bytes[body_end] == b'-')
            {
                body_end += 1;
            }
            if body_end - body_start >= 8 {
                out.push_str(&input[last_copied..body_start]);
                out.push_str("[REDACTED]");
                last_copied = body_end;
                i = body_end;
                continue;
            }
        }
        i += 1;
        while i < bytes.len() && !input.is_char_boundary(i) {
            i += 1;
        }
    }
    out.push_str(&input[last_copied..]);
    out
}

/// 脱敏常见密钥、Token、Authorization 头与 URL 凭据，防止泄露至报错信息或日志文件。
pub(crate) fn redact_sensitive_text(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let step1 = redact_url_credentials(input);
    let step2 = redact_bearer_tokens(&step1);
    let step3 = redact_kv_secrets(&step2);
    redact_prefixed_keys(&step3)
}

fn build_acp_command(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
) -> (Command, bool) {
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

    #[cfg(unix)]
    let own_process_group = {
        cmd.process_group(0);
        true
    };
    #[cfg(not(unix))]
    let own_process_group = false;

    apply_clean_subprocess_env(&mut cmd, extra_env, extra_path_dirs);
    (cmd, own_process_group)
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
    stdin: Option<std::process::ChildStdin>,
    rx: mpsc::Receiver<Option<String>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    latest_config_options: Option<Value>,
    next_id: i64,
    guard: ChildKillGuard,
}

impl AcpSessionClient {
    fn spawn(
        binary: &Path,
        args: &[String],
        extra_env: &BTreeMap<String, String>,
        workdir: &Path,
        extra_path_dirs: &[std::path::PathBuf],
    ) -> Result<Self, String> {
        let (mut cmd, own_process_group) =
            build_acp_command(binary, args, extra_env, workdir, extra_path_dirs);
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

        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        if let Some(mut err_pipe) = stderr {
            let err_store = stderr_buf.clone();
            thread::spawn(move || {
                let mut tmp = [0u8; 2048];
                loop {
                    match err_pipe.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = err_store.lock() {
                                push_stderr_tail_bytes(&mut guard, &tmp[..n], MAX_STDERR_BYTES);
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
            stdin: Some(stdin),
            rx,
            stderr_buf,
            latest_config_options: None,
            next_id: 1,
            guard: ChildKillGuard {
                child,
                own_process_group,
            },
        })
    }

    fn stderr_snapshot(&self) -> String {
        let raw = self
            .stderr_buf
            .lock()
            .map(|buf| decode_utf8_tail_lossy(&buf))
            .unwrap_or_default();
        redact_sensitive_text(&raw)
    }

    fn stderr_snapshot_tail(&self, max_chars: usize) -> String {
        let snap = self.stderr_snapshot();
        if snap.is_empty() {
            return snap;
        }
        let char_count = snap.chars().count();
        if char_count <= max_chars {
            snap
        } else {
            let skip = char_count - max_chars;
            let tail: String = snap.chars().skip(skip).collect();
            format!("…{tail}")
        }
    }

    fn append_stderr_diag(&self, line: &str) {
        if let Ok(mut guard) = self.stderr_buf.lock() {
            push_stderr_tail_bytes(&mut guard, line.as_bytes(), MAX_STDERR_BYTES);
        }
    }

    fn take_latest_config_options(&mut self) -> Option<Value> {
        self.latest_config_options.take()
    }

    fn send_json(&mut self, value: &Value) -> Result<(), String> {
        let mut encoded = serde_json::to_string(value)
            .map_err(|e| format!("编码 ACP JSON-RPC 请求失败: {e}"))?;
        encoded.push('\n');
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "ACP 标准输入管道已关闭".to_string())?;
        stdin
            .write_all(encoded.as_bytes())
            .and_then(|_| stdin.flush())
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

            let options = params
                .and_then(|p| p.get("options"))
                .and_then(Value::as_array);

            let selected_option_id = if is_submit_sink {
                options.and_then(|opts| {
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
                // 拒绝非白名单工具时优先选择 reject_once / reject 选项，无可用拒绝项再退回 cancelled
                options.and_then(|opts| {
                    opts.iter()
                        .find(|o| {
                            o.get("kind")
                                .and_then(Value::as_str)
                                .map(|k| k.eq_ignore_ascii_case("reject_once"))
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
                                kind.starts_with("reject") || oid.contains("reject")
                            })
                        })
                        .and_then(|o| {
                            o.get("optionId")
                                .or_else(|| o.get("id"))
                                .and_then(Value::as_str)
                        })
                        .map(str::to_string)
                })
            };

            if let Some(opt_id) = selected_option_id {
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
                let err_tail = self.stderr_snapshot_tail(1200);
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
                let err_tail = self.stderr_snapshot_tail(1200);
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
                    let data_summary = err_obj
                        .get("data")
                        .filter(|d| !d.is_null())
                        .map(|d| summarize_json_value(d, 800))
                        .filter(|s| !s.is_empty());
                    let stderr_tail = self.stderr_snapshot_tail(1200);
                    let mut full = format!("ACP {method} 返回错误 ({code}): {msg}");
                    if let Some(data) = data_summary {
                        full.push_str(&format!(" | data: {data}"));
                    }
                    if !stderr_tail.is_empty() {
                        full.push_str(&format!(" | stderr: {stderr_tail}"));
                    }
                    return Err(redact_sensitive_text(&full));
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
                if let Some(cfg_opts) = extract_config_options_update(val.get("params")) {
                    self.latest_config_options = Some(cfg_opts);
                }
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

fn extract_config_options_update(params: Option<&Value>) -> Option<Value> {
    let update = params?.get("update")?;
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    if kind.eq_ignore_ascii_case("config_option_update") {
        let cfg = update.get("configOptions").filter(|v| v.is_array())?;
        return Some(cfg.clone());
    }
    None
}

fn is_streamed_error_banner(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return false;
    }
    let first_line = trimmed.lines().next().unwrap_or("").trim();
    if !first_line.starts_with('⚠') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const ERROR_MARKERS: &[&str] = &[
        "quota",
        "rate limit",
        "rate_limit",
        "resets in",
        "429",
        "exhausted",
        "error",
        "failed",
        "unavailable",
        "exceeded",
        "unauthorized",
        "permission",
        "denied",
        "capacity",
        "overloaded",
        "try again",
        "配额",
        "限流",
        "错误",
        "耗尽",
    ];
    ERROR_MARKERS.iter().any(|kw| lower.contains(kw))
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

fn is_select_config_item(item: &Value) -> bool {
    let ty = item.get("type").and_then(Value::as_str).unwrap_or("").trim();
    if ty.is_empty() {
        item.get("options").and_then(Value::as_array).is_some()
    } else {
        ty.eq_ignore_ascii_case("select")
    }
}

fn is_thought_config_item(item: &Value) -> bool {
    let cat = item
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let id = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
    cat.eq_ignore_ascii_case("thought_level")
        || id.eq_ignore_ascii_case("thought_level")
        || id.eq_ignore_ascii_case("reasoning_effort")
        || id.eq_ignore_ascii_case("thinking")
}

/// 从 ACP `session/new` 或 `configOptions` 中结构化解析思考档位与模型选项（先思考后模型，防混淆）。
pub(crate) fn parse_session_config_options(session_res: &Value) -> AcpSessionOptions {
    let mut opts = AcpSessionOptions::default();
    let mut matched_thought_idx: Option<usize> = None;

    if let Some(cfg_list) = session_res.get("configOptions").and_then(Value::as_array) {
        // 1. 先匹配思考档位：`category == "thought_level"` 优先，其次 `id == thought_level | reasoning_effort | thinking`
        let thought_match = cfg_list
            .iter()
            .enumerate()
            .find(|(_, item)| {
                is_select_config_item(item)
                    && item
                        .get("category")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("thought_level")
            })
            .or_else(|| {
                cfg_list
                    .iter()
                    .enumerate()
                    .find(|(_, item)| is_select_config_item(item) && is_thought_config_item(item))
            });

        if let Some((idx, thought_cfg)) = thought_match {
            matched_thought_idx = Some(idx);
            opts.thought_config_id = thought_cfg
                .get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(cur) = thought_cfg.get("currentValue").and_then(Value::as_str) {
                opts.current_thought = cur.trim().to_string();
            }
            if let Some(raw_opts) = thought_cfg.get("options").and_then(Value::as_array) {
                collect_config_option_choices(raw_opts, &mut opts.thought_options);
            }
        }

        // 2. 再匹配模型（排除已识别为思考档位的项）：`id == "model"` 优先
        let is_model_candidate = |idx: usize, item: &Value| -> bool {
            if Some(idx) == matched_thought_idx || is_thought_config_item(item) {
                return false;
            }
            if !is_select_config_item(item) {
                return false;
            }
            let cat = item
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let id = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
            cat.eq_ignore_ascii_case("model")
                || (cat.is_empty() && id.eq_ignore_ascii_case("model"))
        };

        let model_cfg = cfg_list
            .iter()
            .enumerate()
            .find(|(idx, item)| {
                is_model_candidate(*idx, item)
                    && item
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("model")
            })
            .or_else(|| {
                cfg_list
                    .iter()
                    .enumerate()
                    .find(|(idx, item)| is_model_candidate(*idx, item))
            })
            .map(|(_, item)| item);

        if let Some(model_cfg) = model_cfg {
            opts.model_config_id = model_cfg
                .get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(cur) = model_cfg.get("currentValue").and_then(Value::as_str) {
                opts.current_model = cur.trim().to_string();
            }
            if let Some(raw_opts) = model_cfg.get("options").and_then(Value::as_array) {
                collect_config_option_choices(raw_opts, &mut opts.models);
            }
        }
    }

    if opts.models.is_empty() {
        if let Some(models_obj) = session_res.get("models").and_then(Value::as_object) {
            if opts.current_model.is_empty() {
                if let Some(cur) = models_obj
                    .get("currentModelId")
                    .or_else(|| models_obj.get("current"))
                    .and_then(Value::as_str)
                {
                    opts.current_model = cur.trim().to_string();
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
                    push_unique_model(&mut opts.models, id, name, desc);
                }
            }
        }
    }

    if !opts.current_model.is_empty() && !opts.models.iter().any(|m| m.id == opts.current_model) {
        let cur = opts.current_model.clone();
        push_unique_model(&mut opts.models, &cur, &cur, "");
    }

    opts
}

fn apply_config_options_update(opts: &mut AcpSessionOptions, config_options_val: &Value) {
    if !config_options_val.is_array() {
        return;
    }
    let synthetic = json!({ "configOptions": config_options_val });
    let updated = parse_session_config_options(&synthetic);
    opts.thought_config_id = updated.thought_config_id;
    opts.current_thought = updated.current_thought;
    opts.thought_options = updated.thought_options;
    if updated.model_config_id.is_some() || !updated.models.is_empty() {
        opts.model_config_id = updated.model_config_id;
        if !updated.current_model.is_empty() {
            opts.current_model = updated.current_model;
        }
        opts.models = updated.models;
    }
}

fn thought_rank(val: &str) -> Option<i32> {
    match val.trim().to_ascii_lowercase().as_str() {
        "off" | "none" | "disabled" => Some(0),
        "minimal" => Some(1),
        "low" => Some(2),
        "medium" | "med" | "normal" | "default" | "balanced" => Some(3),
        "high" => Some(4),
        "xhigh" | "max" => Some(5),
        _ => None,
    }
}

/// 确定性思考档位对齐：精确匹配 -> 同义词映射 -> 就近降档/逼近。
pub(crate) fn match_thought_option(
    requested: &str,
    available_options: &[CuratorModelOption],
) -> Option<String> {
    let req = requested.trim().to_ascii_lowercase();
    if req.is_empty() || available_options.is_empty() {
        return None;
    }

    // 1. 精确大小写无关匹配
    if let Some(exact) = available_options
        .iter()
        .find(|o| o.id.trim().eq_ignore_ascii_case(&req))
    {
        return Some(exact.id.trim().to_string());
    }

    // 2. 同义映射
    let synonyms: &[&str] = match req.as_str() {
        "off" => &["none", "disabled"],
        "none" => &["off", "disabled"],
        "disabled" => &["off", "none"],
        "low" => &["minimal"],
        "minimal" => &["low"],
        "medium" => &["med", "normal", "default", "balanced"],
        "high" => &["max", "xhigh"],
        "xhigh" => &["max", "high"],
        "max" => &["xhigh", "high"],
        _ => &[],
    };
    for syn in synonyms {
        if let Some(found) = available_options
            .iter()
            .find(|o| o.id.trim().eq_ignore_ascii_case(syn))
        {
            return Some(found.id.trim().to_string());
        }
    }

    // 3. 就近降档/逼近（距离相同时优先较低档位，避免无意升档消耗额度）
    let req_rank = thought_rank(&req)?;
    let mut best: Option<(i32, i32, String)> = None;
    for opt in available_options {
        let oid = opt.id.trim();
        if let Some(rank) = thought_rank(oid) {
            let dist = (rank - req_rank).abs();
            let replace = match &best {
                None => true,
                Some((best_dist, best_rank, _)) => {
                    dist < *best_dist || (dist == *best_dist && rank < *best_rank)
                }
            };
            if replace {
                best = Some((dist, rank, oid.to_string()));
            }
        }
    }
    best.map(|(_, _, id)| id)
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
    let supports_session_close = init_res
        .pointer("/agentCapabilities/sessionCapabilities/close")
        .map(|v| !v.is_null() && v.as_bool() != Some(false))
        .unwrap_or(false);

    // Best-effort `session/new` to discover available models & thought levels without failing handshake if auth is needed
    let mut session_opts = AcpSessionOptions::default();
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
        let sid_opt = session_res
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref sid) = sid_opt {
            _brain_cleanup.session_id = Some(sid.clone());
        }
        session_opts = parse_session_config_options(&session_res);
        if let Some(updated_cfg) = client.take_latest_config_options() {
            apply_config_options_update(&mut session_opts, &updated_cfg);
        }
        if supports_session_close {
            if let Some(sid) = sid_opt {
                let _ = client.call(
                    "session/close",
                    json!({ "sessionId": sid }),
                    timeout.min(Duration::from_secs(3)),
                    None,
                    None,
                    None,
                );
            }
        }
    }

    Ok(AcpProbeInfo {
        protocol_version,
        agent_name,
        agent_version,
        auth_methods,
        current_model: session_opts.current_model,
        available_models: session_opts.models,
        thought_config_id: session_opts.thought_config_id,
        current_thought: session_opts.current_thought,
        thought_options: session_opts.thought_options,
    })
}

pub fn run_acp_prompt(
    binary: &Path,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    workdir: &Path,
    extra_path_dirs: &[std::path::PathBuf],
    model: Option<&str>,
    reasoning_effort: Option<&str>,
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
        reasoning_effort,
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
    reasoning_effort: Option<&str>,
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

    let mut session_opts = parse_session_config_options(&session_res);
    if let Some(updated_cfg) = client.take_latest_config_options() {
        apply_config_options_update(&mut session_opts, &updated_cfg);
    }

    if let Some(target_model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        if session_opts.current_model != target_model {
            let set_res = if let Some(ref cfg_id) = session_opts.model_config_id {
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
                    .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?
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
                    .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?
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
                match first_try {
                    Ok(res) => res,
                    Err(_) => client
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
                        .map_err(|e| format!("切换 ACP 模型 `{target_model}` 失败: {e}"))?,
                }
            };
            if let Some(updated_cfg) = set_res.get("configOptions").filter(|v| v.is_array()) {
                apply_config_options_update(&mut session_opts, updated_cfg);
            } else if let Some(updated_cfg) = client.take_latest_config_options() {
                apply_config_options_update(&mut session_opts, &updated_cfg);
            }
        }
    }

    // 切完模型并刷新 configOptions 后，再按需下发思考档位（best-effort，不阻断主流程）
    if let Some(requested_effort) = reasoning_effort.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(ref thought_cfg_id) = session_opts.thought_config_id {
            if let Some(target_thought) =
                match_thought_option(requested_effort, &session_opts.thought_options)
            {
                if !session_opts
                    .current_thought
                    .eq_ignore_ascii_case(&target_thought)
                {
                    if let Err(err) = client.call(
                        "session/set_config_option",
                        json!({
                            "sessionId": session_id,
                            "configId": thought_cfg_id,
                            "value": target_thought
                        }),
                        ctrl_timeout,
                        None,
                        None,
                        cancel,
                    ) {
                        client.append_stderr_diag(&format!(
                            "\n[sevo-acp] 切换思考档位 `{thought_cfg_id}={target_thought}` 失败（已忽略并继续）: {err}\n"
                        ));
                    }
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

    let stop_reason = prompt_res
        .get("stopReason")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let stop_lower = stop_reason.to_ascii_lowercase();
    let has_prompt_error = prompt_res
        .get("error")
        .map(|v| {
            !v.is_null()
                && v.as_str()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(true)
        })
        .unwrap_or(false);

    if stop_lower == "cancelled" || stop_lower == "canceled" {
        let stderr = client.stderr_snapshot_tail(1200);
        let summary = summarize_json_value(&prompt_res, 800);
        let mut msg = format!("ACP session/prompt 被服务端中止 (stopReason=cancelled, prompt_res={summary})");
        if !stderr.is_empty() {
            msg.push_str(&format!(" | stderr: {stderr}"));
        }
        return Err(redact_sensitive_text(&msg));
    }
    if stop_lower == "refusal" {
        let stderr = client.stderr_snapshot_tail(1200);
        let summary = summarize_json_value(&prompt_res, 800);
        let mut msg = format!("ACP session/prompt 拒绝响应 (stopReason=refusal, prompt_res={summary})");
        if !stderr.is_empty() {
            msg.push_str(&format!(" | stderr: {stderr}"));
        }
        return Err(redact_sensitive_text(&msg));
    }
    if has_prompt_error
        || (!stop_lower.is_empty() && !matches!(stop_lower.as_str(), "end_turn" | "completed"))
    {
        let stderr = client.stderr_snapshot_tail(1200);
        let summary = summarize_json_value(&prompt_res, 800);
        let stop_disp = if stop_reason.is_empty() {
            "<none>"
        } else {
            stop_reason
        };
        let mut msg = format!(
            "ACP session/prompt 异常结束 (stopReason={stop_disp}, prompt_res={summary})"
        );
        if !stderr.is_empty() {
            msg.push_str(&format!(" | stderr: {stderr}"));
        }
        return Err(redact_sensitive_text(&msg));
    }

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
    let trimmed_collected = collected.trim();
    if is_streamed_error_banner(trimmed_collected) {
        let mut msg = format!("ACP 流式返回错误横幅: {trimmed_collected}");
        if !stderr.is_empty() {
            msg.push_str(&format!(" | stderr: {stderr}"));
        }
        return Err(redact_sensitive_text(&msg));
    }

    if trimmed_collected.is_empty() {
        let stop_disp = if stop_reason.is_empty() {
            "<none>"
        } else {
            stop_reason
        };
        let prompt_res_json = summarize_json_value(&prompt_res, 1200);
        let mut msg = format!(
            "ACP_SILENT_EMPTY: session/prompt 未返回文本或结构化结果 (stopReason={stop_disp}, prompt_res={prompt_res_json})"
        );
        if !stderr.is_empty() {
            let tail = client.stderr_snapshot_tail(1200);
            msg.push_str(&format!(" | stderr: {tail}"));
        }
        return Err(redact_sensitive_text(&msg));
    }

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
            None,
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

    #[test]
    fn test_parse_session_config_options_thought_before_model_and_nested_groups() {
        // 1. Kimi-style `id="thinking", category="thought_level"` + Qoder-style confused `id="reasoning_effort", category="model"`
        let qoder_confused = json!({
            "sessionId": "s-qoder",
            "configOptions": [
                {
                    "type": "boolean",
                    "id": "auto_save",
                    "currentValue": true
                },
                {
                    "type": "select",
                    "id": "reasoning_effort",
                    "name": "Reasoning Effort",
                    "category": "model",
                    "currentValue": "high",
                    "options": [
                        {"value": "low", "name": "Low"},
                        {"value": "medium", "name": "Medium"},
                        {"value": "high", "name": "High"}
                    ]
                },
                {
                    "type": "select",
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "currentValue": "qwen-coder",
                    "options": [
                        {
                            "name": "Qwen",
                            "options": [
                                {"value": "qwen-coder", "name": "Qwen Coder"},
                                {"value": "qwen-max", "name": "Qwen Max"}
                            ]
                        }
                    ]
                }
            ]
        });
        let opts = parse_session_config_options(&qoder_confused);
        assert_eq!(opts.thought_config_id.as_deref(), Some("reasoning_effort"));
        assert_eq!(opts.current_thought, "high");
        assert_eq!(
            opts.thought_options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["low", "medium", "high"]
        );
        assert_eq!(opts.model_config_id.as_deref(), Some("model"));
        assert_eq!(opts.current_model, "qwen-coder");
        assert_eq!(
            opts.models.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["qwen-coder", "qwen-max"]
        );

        // 2. Real Kimi format: id="thinking", category="thought_level"
        let kimi_style = json!({
            "sessionId": "s-kimi",
            "configOptions": [
                {
                    "type": "select",
                    "id": "thinking",
                    "name": "Thinking",
                    "category": "thought_level",
                    "currentValue": "max",
                    "options": [
                        {"value": "low", "name": "Low"},
                        {"value": "high", "name": "High"},
                        {"value": "max", "name": "Max"}
                    ]
                }
            ]
        });
        let kimi_opts = parse_session_config_options(&kimi_style);
        assert_eq!(kimi_opts.thought_config_id.as_deref(), Some("thinking"));
        assert_eq!(kimi_opts.current_thought, "max");
        assert_eq!(
            kimi_opts.thought_options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["low", "high", "max"]
        );
        assert!(kimi_opts.model_config_id.is_none());
    }

    #[test]
    fn test_match_thought_option_exact_synonyms_and_nearest() {
        let make_opts = |vals: &[&str]| -> Vec<CuratorModelOption> {
            vals.iter()
                .map(|v| CuratorModelOption {
                    id: (*v).to_string(),
                    label: (*v).to_string(),
                    description: String::new(),
                })
                .collect()
        };

        let kimi_opts = make_opts(&["low", "high", "max"]);
        assert_eq!(match_thought_option("LOW", &kimi_opts).as_deref(), Some("low"));
        assert_eq!(match_thought_option("medium", &kimi_opts).as_deref(), Some("low"));
        assert_eq!(match_thought_option("off", &kimi_opts).as_deref(), Some("low"));
        assert_eq!(match_thought_option("none", &kimi_opts).as_deref(), Some("low"));
        assert_eq!(match_thought_option("high", &kimi_opts).as_deref(), Some("high"));

        let syn_opts = make_opts(&["none", "minimal", "max"]);
        assert_eq!(match_thought_option("off", &syn_opts).as_deref(), Some("none"));
        assert_eq!(match_thought_option("low", &syn_opts).as_deref(), Some("minimal"));
        assert_eq!(match_thought_option("high", &syn_opts).as_deref(), Some("max"));

        let disabled_opts = make_opts(&["disabled", "balanced"]);
        assert_eq!(match_thought_option("off", &disabled_opts).as_deref(), Some("disabled"));
        assert_eq!(match_thought_option("medium", &disabled_opts).as_deref(), Some("balanced"));
    }

    #[test]
    fn test_redact_sensitive_text_and_utf8_tail_ring() {
        let raw = "Authorization: Bearer sk-abc1234567890 | sk-proj-secretKey987654 | api_key=my_secret_val_123 | {\"token\": \"tok_abcdef12\"} | https://alice:s3cr3tPass@api.example.com/v1 | disk-12345678 | max_tokens=4096 | 中文安全文本";
        let redacted = redact_sensitive_text(raw);
        assert!(!redacted.contains("sk-abc1234567890"));
        assert!(!redacted.contains("secretKey987654"));
        assert!(!redacted.contains("my_secret_val_123"));
        assert!(!redacted.contains("tok_abcdef12"));
        assert!(!redacted.contains("s3cr3tPass"));
        assert!(redacted.contains("Bearer [REDACTED]"));
        assert!(redacted.contains("sk-proj-[REDACTED]"));
        assert!(redacted.contains("api_key=[REDACTED]"));
        assert!(redacted.contains("\"token\": \"[REDACTED]\""));
        assert!(redacted.contains("https://[REDACTED]:[REDACTED]@api.example.com/v1"));
        assert!(redacted.contains("disk-12345678"));
        assert!(redacted.contains("max_tokens=4096"));
        assert!(redacted.contains("中文安全文本"));

        // Verify tail ring keeps latest bytes and safely aligns UTF-8 continuation bytes
        let mut ring = Vec::new();
        push_stderr_tail_bytes(&mut ring, "前缀启动日志".as_bytes(), 10);
        push_stderr_tail_bytes(&mut ring, "真实尾部".as_bytes(), 10);
        // Force cut inside a 3-byte Chinese char at front
        let mut partial = vec![0x80, 0x81];
        partial.extend_from_slice("尾部".as_bytes());
        let decoded = decode_utf8_tail_lossy(&partial);
        assert_eq!(decoded, "尾部");
        assert!(decode_utf8_tail_lossy(&ring).ends_with("尾部"));
    }

    #[cfg(unix)]
    #[test]
    fn test_acp_hardening_thought_refresh_errors_banner_reject_once_and_tail_redaction() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "sevo-acp-hardening-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let script_path = dir.join("fake-acp-hardened.py");
        let script = r#"#!/usr/bin/env python3
import json, os, sys

mode = os.environ.get("ACP_TEST_MODE", "ok_thought_refresh")
selected_model = "model-a"
selected_thought = "max"
closed_sessions = []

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
                "agentInfo": {"name": "hardened-mock", "version": "2.0"},
                "agentCapabilities": {
                    "sessionCapabilities": {
                        "close": {}
                    }
                }
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        # Qoder-confused order: reasoning_effort tagged category=model BEFORE actual model!
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "sessionId": "sess-h1",
                "configOptions": [
                    {
                        "type": "select",
                        "id": "reasoning_effort",
                        "category": "model",
                        "currentValue": selected_thought,
                        "options": [
                            {"value": "high", "name": "High"},
                            {"value": "max", "name": "Max"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "model",
                        "category": "model",
                        "currentValue": selected_model,
                        "options": [
                            {"value": "model-a", "name": "Model A"},
                            {"value": "model-b", "name": "Model B"}
                        ]
                    }
                ]
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/close":
        closed_sessions.append(msg["params"]["sessionId"])
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {}}) + "\n")
        sys.stdout.flush()
    elif method == "session/set_config_option":
        cfg_id = msg["params"]["configId"]
        val = msg["params"]["value"]
        if cfg_id == "model":
            selected_model = val
            # Model B introduces `thinking` with [low, high, max] via config_option_update!
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-h1",
                    "update": {
                        "sessionUpdate": "config_option_update",
                        "configOptions": [
                            {
                                "type": "select",
                                "id": "thinking",
                                "category": "thought_level",
                                "currentValue": "max",
                                "options": [
                                    {"value": "low", "name": "Low"},
                                    {"value": "high", "name": "High"},
                                    {"value": "max", "name": "Max"}
                                ]
                            },
                            {
                                "type": "select",
                                "id": "model",
                                "category": "model",
                                "currentValue": selected_model,
                                "options": [
                                    {"value": "model-a", "name": "Model A"},
                                    {"value": "model-b", "name": "Model B"}
                                ]
                            }
                        ]
                    }
                }
            }) + "\n")
            sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {}}) + "\n")
            sys.stdout.flush()
        else:
            assert cfg_id == "thinking", f"expected refreshed thought_config_id 'thinking', got {cfg_id}"
            selected_thought = val
            if mode == "thought_set_err":
                sys.stdout.write(json.dumps({
                    "jsonrpc": "2.0",
                    "id": mid,
                    "error": {"code": -32602, "message": "unsupported effort"}
                }) + "\n")
            else:
                sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {}}) + "\n")
            sys.stdout.flush()
    elif method == "session/prompt":
        if mode == "ok_thought_refresh":
            assert selected_model == "model-b", f"expected model-b, got {selected_model}"
            assert selected_thought == "low", f"expected low, got {selected_thought}"
            # Verify non-whitelisted tool prefers reject_once over cancelled
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": 77,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "sess-h1",
                    "options": [
                        {"optionId": "allow_once", "kind": "allow_once"},
                        {"optionId": "reject_once_id", "kind": "reject_once"}
                    ],
                    "toolCall": {"title": "write_file"}
                }
            }) + "\n")
            sys.stdout.flush()
            perm_reply = json.loads(sys.stdin.readline())
            assert perm_reply["result"]["outcome"] == {
                "outcome": "selected",
                "optionId": "reject_once_id"
            }, f"unexpected perm_reply: {perm_reply}"
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn", "text": "{\"ok\":true}"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "thought_set_err":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn", "text": "{\"ok\":true}"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "stop_refusal":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "refusal", "message": "safety policy"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "stop_max_tokens":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "max_tokens"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "stop_cancelled":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "cancelled"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "silent_empty":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn", "usage": {"inputTokens": 0}}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "streamed_banner":
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-h1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "⚠ You have exhausted your quota on this model. Resets in 2h 10m."}
                    }
                }
            }) + "\n")
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn"}
            }) + "\n")
            sys.stdout.flush()
        elif mode == "rpc_err_tail":
            # Write >36KB to stderr so early startup padding is evicted and tail with secrets survives & gets redacted
            sys.stderr.write("START_PADDING_" + ("A" * 35000) + "\n")
            sys.stderr.write("TAIL_DIAGNOSTIC Authorization: Bearer sk-secret99999999 api_key=real_key_1234\n")
            sys.stderr.flush()
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "error": {
                    "code": 429,
                    "message": "Too Many Requests",
                    "data": {"reason": "quota_exhausted", "retryAfter": "60s"}
                }
            }) + "\n")
            sys.stdout.flush()
"#;
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let env = BTreeMap::new();
        // 1. Handshake probe checks thought fields & best-effort session/close
        let probe = probe_acp_handshake(&script_path, &[], &env, &dir, &[], Duration::from_secs(5))
            .expect("probe hardened acp");
        assert_eq!(probe.current_model, "model-a");
        assert_eq!(probe.thought_config_id.as_deref(), Some("reasoning_effort"));
        assert_eq!(probe.current_thought, "max");

        // 2. Model switch refreshes configOptions via config_option_update, switches thinking=low, rejects bash with reject_once
        let (ok_text, _) = run_acp_prompt(
            &script_path,
            &[],
            &env,
            &dir,
            &[],
            Some("model-b"),
            Some("medium"), // refreshes to [low, high, max], nearest to medium is low!
            "run",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect("thought refresh + reject_once");
        assert_eq!(ok_text, r#"{"ok":true}"#);

        // 3. Best-effort thought switch failure does not abort prompt, records diag to stderr
        let mut env_mode = BTreeMap::new();
        env_mode.insert("ACP_TEST_MODE".to_string(), "thought_set_err".to_string());
        let (ok_text2, err_diag) = run_acp_prompt(
            &script_path,
            &[],
            &env_mode,
            &dir,
            &[],
            Some("model-b"),
            Some("low"),
            "run",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect("thought set error is best-effort");
        assert_eq!(ok_text2, r#"{"ok":true}"#);
        assert!(err_diag.contains("切换思考档位"));

        // 4. stopReason checks
        for (mode_val, expected_needle) in [
            ("stop_refusal", "stopReason=refusal"),
            ("stop_max_tokens", "stopReason=max_tokens"),
            ("stop_cancelled", "stopReason=cancelled"),
        ] {
            env_mode.insert("ACP_TEST_MODE".to_string(), mode_val.to_string());
            let err = run_acp_prompt(
                &script_path,
                &[],
                &env_mode,
                &dir,
                &[],
                None,
                None,
                "run",
                None,
                Duration::from_secs(5),
                None,
                None,
            )
            .expect_err(mode_val);
            assert!(err.contains(expected_needle), "{mode_val}: {err}");
        }

        // 5. Silent empty (kimi 429 behavior) -> ACP_SILENT_EMPTY + prompt_res
        env_mode.insert("ACP_TEST_MODE".to_string(), "silent_empty".to_string());
        let err_silent = run_acp_prompt(
            &script_path,
            &[],
            &env_mode,
            &dir,
            &[],
            None,
            None,
            "run",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect_err("silent empty must fail");
        assert!(err_silent.contains("ACP_SILENT_EMPTY"), "{err_silent}");
        assert!(err_silent.contains("stopReason=end_turn"), "{err_silent}");
        assert!(err_silent.contains("inputTokens"), "{err_silent}");

        // 6. Streamed ⚠ quota banner -> explicit error
        env_mode.insert("ACP_TEST_MODE".to_string(), "streamed_banner".to_string());
        let err_banner = run_acp_prompt(
            &script_path,
            &[],
            &env_mode,
            &dir,
            &[],
            None,
            None,
            "run",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect_err("streamed banner must fail");
        assert!(err_banner.contains("exhausted your quota"), "{err_banner}");

        // 7. JSON-RPC error.data + 32KB tail stderr + credential redaction
        env_mode.insert("ACP_TEST_MODE".to_string(), "rpc_err_tail".to_string());
        let err_rpc = run_acp_prompt(
            &script_path,
            &[],
            &env_mode,
            &dir,
            &[],
            None,
            None,
            "run",
            None,
            Duration::from_secs(5),
            None,
            None,
        )
        .expect_err("rpc error must fail");
        assert!(err_rpc.contains("quota_exhausted"), "{err_rpc}");
        assert!(err_rpc.contains("TAIL_DIAGNOSTIC"), "{err_rpc}");
        assert!(!err_rpc.contains("START_PADDING_"), "early stderr should be evicted: {err_rpc}");
        assert!(!err_rpc.contains("sk-secret99999999"), "token leaked: {err_rpc}");
        assert!(!err_rpc.contains("real_key_1234"), "api_key leaked: {err_rpc}");
        assert!(err_rpc.contains("Bearer [REDACTED]"), "{err_rpc}");
        assert!(err_rpc.contains("api_key=[REDACTED]"), "{err_rpc}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
