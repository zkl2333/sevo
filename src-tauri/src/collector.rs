use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use rusqlite::{params, types::ValueRef, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::models::{ProjectMappingRecord, ScanSessionsResult, ScanSourceStat, SourceCursor};
use crate::store::{
    extract_existing_anchor_paths, resolve_project_for_paths, truncate_chars, SevoStore,
};

pub const INTERNAL_RUN_MARKER: &str = "SEVO_EDITOR_INTERNAL_RUN";
const INTERNAL_DIGEST_MARKER: &str = "[SEVO_INTERNAL_DIGEST]";
const COLD_START_WINDOW_MS: i64 = 48 * 3600 * 1000;
const MAX_CLUES_PER_SCAN: usize = 30;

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

#[derive(Debug, Clone)]
pub struct CollectorRoots {
    pub tspace_root: Option<PathBuf>,
    pub antigravity_root: Option<PathBuf>,
    pub codex_root: Option<PathBuf>,
    pub cursor_root: Option<PathBuf>,
}

impl CollectorRoots {
    pub fn from_env() -> Self {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok()
            .map(PathBuf::from);
        let appdata = std::env::var("APPDATA")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("AppData").join("Roaming")));

        Self {
            tspace_root: home
                .as_ref()
                .map(|h| h.join(".canvas-dev-local").join("data-local")),
            antigravity_root: home
                .as_ref()
                .map(|h| h.join(".gemini").join("antigravity-cli")),
            codex_root: home.as_ref().map(|h| h.join(".codex")),
            cursor_root: appdata.map(|a| a.join("Cursor").join("User")),
        }
    }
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
    let store = SevoStore::open(data_dir.to_path_buf())?;
    let roots = CollectorRoots::from_env();
    let now_ms = Local::now().timestamp_millis();
    scan_sessions_with_roots(&store, &roots, sources, now_ms)
}

pub fn scan_sessions_with_roots(
    store: &SevoStore,
    roots: &CollectorRoots,
    sources: Option<&[String]>,
    now_ms: i64,
) -> Result<ScanSessionsResult, String> {
    let selected: HashSet<String> = match sources {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => ["antigravity", "codex", "cursor", "tspace"]
            .into_iter()
            .map(String::from)
            .collect(),
    };

    // Order: native richer sources first (antigravity, codex, cursor), then tspace so cross-source dedup prefers native details
    let mappings = store.list_project_mapping_records().unwrap_or_default();
    let ordered_sources = ["antigravity", "codex", "cursor", "tspace"];
    let mut stats = Vec::new();
    let mut remaining_budget = MAX_CLUES_PER_SCAN;
    let mut total_added = 0usize;

    for src in ordered_sources {
        if !selected.contains(src) {
            continue;
        }
        let stat = match src {
            "antigravity" => scan_antigravity(
                store,
                &mappings,
                roots.antigravity_root.as_deref(),
                now_ms,
                &mut remaining_budget,
            ),
            "codex" => scan_codex(
                store,
                &mappings,
                roots.codex_root.as_deref(),
                now_ms,
                &mut remaining_budget,
            ),
            "cursor" => scan_cursor(
                store,
                &mappings,
                roots.cursor_root.as_deref(),
                now_ms,
                &mut remaining_budget,
            ),
            "tspace" => scan_tspace(
                store,
                &mappings,
                roots.tspace_root.as_deref(),
                now_ms,
                &mut remaining_budget,
            ),
            _ => continue,
        };
        total_added += stat.added_clues;
        stats.push(stat);
    }

    let pending_clue_count = store
        .list_clues(Some("pending"))
        .map(|v| v.len())
        .unwrap_or(0);

    Ok(ScanSessionsResult {
        total_added,
        pending_clue_count,
        sources: stats,
        scanned_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    })
}

// ==================== Public Helpers ====================

pub fn classify_project_with_mappings(
    mappings: &[ProjectMappingRecord],
    anchor_paths: &[String],
    project_path: Option<&str>,
) -> String {
    let mut candidates = extract_existing_anchor_paths(anchor_paths, project_path);
    if let Some(raw) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(raw.to_string());
    }
    resolve_project_for_paths(mappings, &candidates)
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
    let stripped = if let Some(rest) = trimmed.strip_prefix("file:///") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("file://") {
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

    if let Some(idx) = text.find("[TSpace 委派约定]") {
        text.truncate(idx);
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

fn is_user_correction(cleaned_user_text: &str) -> bool {
    let char_len = cleaned_user_text.chars().count();
    // Avoid misclassifying long structured delegation/spec prompts as user corrections
    if char_len > 900
        && (cleaned_user_text.contains("## 验收标准")
            || cleaned_user_text.contains("## 任务：")
            || cleaned_user_text.contains("## 核心架构目标"))
    {
        return false;
    }
    let head: String = cleaned_user_text.chars().take(360).collect();
    if char_len > 1500 {
        let short_head: String = cleaned_user_text.chars().take(160).collect();
        return CORRECTION_KEYWORDS.iter().any(|kw| short_head.contains(kw));
    }
    CORRECTION_KEYWORDS.iter().any(|kw| head.contains(kw))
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
        let clean = raw
            .trim()
            .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '。' | '，' | '；'));
        if clean.len() >= 3 && clean.len() <= 160 && seen.insert(clean.to_string()) {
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

        // 2. Whitespace-delimited path tokens
        for word in text.split_whitespace() {
            if looks_like_anchor_token(word)
                && (word.contains('/')
                    || word.contains('\\')
                    || word.contains(".rs")
                    || word.contains(".ts")
                    || word.contains(".py")
                    || word.contains(".vue")
                    || word.contains(".json"))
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
        "exit code ",
        "exit status ",
    ] {
        if let Some(idx) = text.find(marker) {
            let rest = text[idx + marker.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(code) = digits.parse::<i32>() {
                if code != 0 {
                    return true;
                }
            }
        }
    }
    false
}

fn extract_signals_from_turns(turns: &[TurnEvent]) -> Vec<ExtractedSignal> {
    let mut signals = Vec::new();
    let mut error_cluster: Vec<(String, String)> = Vec::new();
    let mut saw_recovery = false;

    for (idx, ev) in turns.iter().enumerate() {
        match ev {
            TurnEvent::User { text } => {
                // Reset error cluster on new user turn
                error_cluster.clear();
                saw_recovery = false;

                let Some(cleaned_user) = clean_user_message(text) else {
                    continue;
                };
                if !is_user_correction(&cleaned_user) {
                    continue;
                }

                // Look ahead for the next assistant conclusion before the next user message
                let mut next_assistant = String::new();
                for follow in turns.iter().skip(idx + 1) {
                    match follow {
                        TurnEvent::User { .. } => break,
                        TurnEvent::Assistant { text } => {
                            let t = text.trim();
                            if !t.is_empty() {
                                if !next_assistant.is_empty() {
                                    next_assistant.push('\n');
                                }
                                next_assistant.push_str(t);
                                if next_assistant.chars().count() >= 500 {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }

                // Look behind for immediate previous assistant context
                let mut prev_assistant = String::new();
                for prev in turns[..idx].iter().rev() {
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
                let mut snippet = format!("[用户纠正]\n{}", truncate_chars(&cleaned_user, 450));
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
            TurnEvent::ToolError { tool, detail } => {
                let short_err = truncate_chars(&first_meaningful_line(detail), 140);
                error_cluster.push((tool.clone(), short_err));
            }
            TurnEvent::ToolOk => {
                if !error_cluster.is_empty() {
                    saw_recovery = true;
                }
            }
            TurnEvent::Assistant { text } => {
                let clean_reply = text.trim();
                if error_cluster.len() >= 2 && clean_reply.chars().count() >= 18 {
                    // Emit troubleshooting signal if recovered or assistant gives a resolution summary
                    let reply_looks_resolved = saw_recovery
                        || [
                            "修复", "解决", "通过", "原因", "改成", "改为", "成功", "恢复", "已处理",
                            "根因", "定位", "fixed", "resolved", "passed",
                        ]
                        .iter()
                        .any(|kw| clean_reply.to_ascii_lowercase().contains(kw));

                    if reply_looks_resolved {
                        let err_lines: Vec<String> = error_cluster
                            .iter()
                            .take(4)
                            .map(|(tool, err)| format!("{tool}: {err}"))
                            .collect();
                        let joined_errors = err_lines.join("\n");
                        let reply_head = first_meaningful_line(clean_reply);
                        let title = format!("排障修复：{}", truncate_chars(&reply_head, 36));
                        let summary = format!(
                            "连续 {} 次工具报错后修通：{}",
                            error_cluster.len(),
                            truncate_chars(&reply_head, 160)
                        );
                        let anchors = extract_anchors_from_texts(&[&joined_errors, clean_reply]);
                        let snippet = format!(
                            "[连续报错({}次)]\n{}\n\n[最终修复]\n{}",
                            error_cluster.len(),
                            truncate_chars(&joined_errors, 450),
                            truncate_chars(clean_reply, 600)
                        );

                        signals.push(ExtractedSignal {
                            signal_kind: "踩坑排障",
                            title,
                            summary,
                            anchors,
                            snippet,
                        });
                        error_cluster.clear();
                        saw_recovery = false;
                    }
                }
            }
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
    let mut added = 0usize;
    for sig in signals {
        if *remaining_budget == 0 {
            break;
        }
        let project = classify_project_with_mappings(mappings, &sig.anchors, project_path);
        let anchors = if sig.anchors.is_empty() {
            vec![format!("source:{source}")]
        } else {
            sig.anchors
        };
        if let Ok(Some(_)) = store.insert_collected_clue(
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
            added += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
        }
    }
    added
}

// ==================== 1. TSpace Collector ====================

fn scan_tspace(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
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
            });

        if !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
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
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates = Vec::new();
    collect_codex_rollout_files(&sessions_dir, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, rollout_path) in candidates {
        let locator = rollout_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("codex", &locator).ok().flatten();

        if let Some(ref cur) = prev_cursor {
            if mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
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

    if let Some(ref gc) = global_cursor {
        if combined_mtime > 0 && combined_mtime <= gc.mtime_ms {
            return stat;
        }
    }

    let conn = match open_sqlite_readonly(&db_path) {
        Ok(c) => c,
        Err(err) => {
            stat.skipped_reason = Some(err);
            return stat;
        }
    };

    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;
    let watermark = if is_cold_start {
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
                    if status.eq_ignore_ascii_case("error")
                        || status.eq_ignore_ascii_case("failed")
                        || has_nonzero_exit_code(result_str)
                    {
                        turns.push(TurnEvent::ToolError {
                            tool: tool_name,
                            detail: result_str.to_string(),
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

    let _ = store.upsert_source_cursor(&SourceCursor {
        source: "cursor".to_string(),
        locator: "__global__".to_string(),
        mtime_ms: combined_mtime,
        byte_offset: 0,
        last_seq: max_updated_in_db.max(watermark),
        extra_json: "{}".to_string(),
        updated_at: String::new(),
    });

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
        assert!(is_user_correction(&cleaned));

        // TSpace mode header alone containing "不要用" with benign user text must NOT trigger correction
        let benign = "<tspace-mode v=\"1\">不要用 Markdown 表格</tspace-mode>请帮我看看今天有几个需求";
        let cleaned_benign = clean_user_message(benign).expect("benign user text");
        assert!(!is_user_correction(&cleaned_benign));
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
            // Old composer > 48h ago must be skipped on cold start
            conn.execute(
                "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    "comp-old-999",
                    "ws-hash-01",
                    now_ms - 100 * 3600 * 1000,
                    now_ms - 96 * 3600 * 1000,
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
}
