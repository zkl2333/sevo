use std::collections::HashSet;
use std::fs::{self};
use std::path::Path;
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OpenFlags};

use crate::models::{ProjectMappingRecord, SourceCursor};
use crate::store::{
    format_ms_as_local_datetime, truncate_chars, SevoStore,
};
use super::*;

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


#[derive(Debug, Clone)]
pub(super) enum TurnEvent {
    User { text: String },
    Assistant { text: String },
    ToolError { tool: String, detail: String },
    ToolOk,
}

#[derive(Debug, Clone)]
pub(super) struct ExtractedSignal {
    pub(super) signal_kind: &'static str,
    pub(super) title: String,
    pub(super) summary: String,
    pub(super) anchors: Vec<String>,
    pub(super) snippet: String,
}


pub(super) fn file_mtime_and_size(path: &Path) -> Option<(i64, i64)> {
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

pub(super) fn decode_file_uri(uri: &str) -> Option<String> {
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

pub(super) fn open_sqlite_readonly(path: &Path) -> Result<Connection, String> {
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

pub(super) fn is_session_still_active(now_ms: i64, session_mtime_ms: i64, idle_min_secs: u64) -> bool {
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

pub(super) fn is_high_signal_user_directive(cleaned_user_text: &str) -> bool {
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

pub(super) fn first_meaningful_line(text: &str) -> String {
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

pub(super) fn extract_anchors_from_texts(texts: &[&str]) -> Vec<String> {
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

pub(super) fn has_nonzero_exit_code(text: &str) -> bool {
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

pub(super) fn is_unfinished_progress_reply(clean_reply: &str) -> bool {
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

pub(super) fn is_pure_status_or_commit_report(clean_reply: &str) -> bool {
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

pub(super) fn has_code_identifier_token(text: &str) -> bool {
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

pub(super) fn has_substantive_root_cause_with_anchor(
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

pub(super) fn extract_signals_from_turns(turns: &[TurnEvent]) -> Vec<ExtractedSignal> {
    extract_signals_from_turns_with_options(turns, true)
}

pub(super) fn extract_signals_from_turns_with_options(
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

/// 预处理单个文件型会话候选：
/// 1. 在消耗预算前先对首次遇到且超过时间窗（`< cutoff_ms`）的历史文件写入 `cold_skipped: true` 游标并跳过；
/// 2. 跳过未变更或仍处于活跃静默期内的会话；
/// 3. 返回需要进入本轮正序扫描的 `(prev_cursor, prev_extra, should_backfill_cold)`。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_file_session_candidate(
    store: &SevoStore,
    source: &str,
    locator: &str,
    mtime_ms: i64,
    size: i64,
    now_ms: i64,
    cutoff_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
) -> Option<(Option<SourceCursor>, serde_json::Value, bool)> {
    let prev_cursor = store.get_source_cursor(source, locator).ok().flatten();
    let prev_extra: serde_json::Value = prev_cursor
        .as_ref()
        .and_then(|c| serde_json::from_str(&c.extra_json).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let was_cold_skipped = prev_extra
        .get("cold_skipped")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let should_backfill_cold = allow_zero_backfill && was_cold_skipped && mtime_ms >= cutoff_ms;

    if let Some(ref cur) = prev_cursor {
        if !should_backfill_cold && mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
            return None;
        }
        if was_cold_skipped && !should_backfill_cold && mtime_ms < cutoff_ms {
            return None;
        }
    } else if mtime_ms < cutoff_ms {
        let _ = store.upsert_source_cursor(&SourceCursor {
            source: source.to_string(),
            locator: locator.to_string(),
            mtime_ms,
            byte_offset: size,
            last_seq: 0,
            extra_json: serde_json::json!({ "cold_skipped": true }).to_string(),
            updated_at: String::new(),
        });
        return None;
    }

    if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
        return None;
    }

    Some((prev_cursor, prev_extra, should_backfill_cold))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn persist_signals(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    source: &str,
    canonical_thread_id: Option<&str>,
    project_path: Option<&str>,
    signals: Vec<ExtractedSignal>,
    occurred_at_ms: i64,
    remaining_budget: &mut usize,
) -> usize {
    if is_ignored_internal_project_path(project_path) {
        return 0;
    }
    let session_contacts = store.lookup_session_note_contacts(canonical_thread_id, project_path);
    let occurred_at = format_ms_as_local_datetime(occurred_at_ms);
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
            Some(&occurred_at),
        ) {
            let _ = store.record_clue_session_contacts(&clue.id, &session_contacts);
            added += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
        }
    }
    added
}

