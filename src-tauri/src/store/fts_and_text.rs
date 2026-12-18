use std::collections::HashSet;
use std::fs;
use std::path::Path;

use chrono::Local;
use rusqlite::params;

use crate::models::{
    ProposalSourceClue, RecallMemoryItem, RecallResult,
};
use crate::rsi;
use super::*;

pub(super) fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '-' || ch == '_' || ch.is_whitespace() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else if !ch.is_control() && ch != '/' && ch != '\\' && ch != ':' {
            out.push(ch);
            prev_dash = false;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("note-{}", Local::now().timestamp())
    } else {
        trimmed
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

/// Build space-separated tokens so SQLite FTS5 `unicode61` matches both ASCII identifiers
/// and 2+ character Chinese queries cleanly.
pub(super) fn build_search_tokens(text: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(buf.to_ascii_lowercase());
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<String>| {
        if chars.is_empty() {
            return;
        }
        for &c in chars.iter() {
            out.push(c.to_string());
        }
        for pair in chars.windows(2) {
            out.push(format!("{}{}", pair[0], pair[1]));
        }
        chars.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut tokens);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
            flush_cjk(&mut cjk_chars, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    flush_cjk(&mut cjk_chars, &mut tokens);

    tokens.join(" ")
}

pub(super) fn build_fts_query(raw: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let safe = buf.replace('"', "");
            if !safe.is_empty() {
                out.push(format!("\"{}\"*", safe.to_ascii_lowercase()));
            }
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<String>| {
        if chars.len() == 1 {
            out.push(format!("\"{}\"", chars[0]));
        } else if chars.len() >= 2 {
            for pair in chars.windows(2) {
                out.push(format!("\"{}{}\"", pair[0], pair[1]));
            }
        }
        chars.clear();
    };

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut parts);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut parts);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut parts);
            flush_cjk(&mut cjk_chars, &mut parts);
        }
    }
    flush_ascii(&mut ascii_buf, &mut parts);
    flush_cjk(&mut cjk_chars, &mut parts);

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

#[derive(Debug, Clone)]
struct RecallToken {
    raw: String,
    is_ascii: bool,
}

fn is_recall_ascii_stopword(s: &str) -> bool {
    matches!(
        s,
        "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "from"
            | "have"
            | "into"
            | "your"
            | "can"
            | "please"
            | "help"
            | "how"
            | "what"
            | "why"
            | "when"
            | "where"
            | "are"
            | "was"
            | "were"
            | "been"
            | "will"
            | "would"
            | "should"
            | "could"
            | "just"
            | "make"
            | "use"
            | "not"
            | "but"
            | "all"
            | "any"
            | "out"
            | "now"
            | "get"
            | "set"
            | "try"
            | "add"
            | "fix"
            | "ok"
            | "yes"
            | "no"
            | "hi"
            | "hello"
            | "thanks"
            | "thank"
    )
}

fn is_recall_cjk_stopword(s: &str) -> bool {
    matches!(
        s,
        "帮我"
            | "一下"
            | "怎么"
            | "什么"
            | "可以"
            | "这个"
            | "那个"
            | "需要"
            | "请问"
            | "现在"
            | "已经"
            | "一个"
            | "一些"
            | "问题"
            | "看看"
            | "这里"
            | "那里"
            | "没有"
            | "不是"
            | "还是"
            | "然后"
            | "因为"
            | "所以"
            | "如果"
            | "但是"
            | "或者"
            | "以及"
            | "相关"
            | "处理"
            | "修改"
            | "检查"
            | "好的"
            | "谢谢"
            | "继续"
            | "我们"
            | "你们"
            | "他们"
            | "自己"
            | "直接"
            | "先看"
            | "顺便"
            | "有点"
            | "比较"
    )
}

fn extract_recall_tokens(raw: &str) -> Vec<RecallToken> {
    let mut ascii_tokens: Vec<RecallToken> = Vec::new();
    let mut cjk_tokens: Vec<RecallToken> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<RecallToken>, seen: &mut HashSet<String>| {
        if !buf.is_empty() {
            let low = buf.replace('"', "").to_ascii_lowercase();
            let trimmed = low.trim_matches(|c| c == '.' || c == '-' || c == '_');
            let is_tiny_num = trimmed.len() <= 2 && trimmed.chars().all(|c| c.is_ascii_digit());
            if trimmed.len() >= 2
                && !is_tiny_num
                && !is_recall_ascii_stopword(trimmed)
                && seen.insert(trimmed.to_string())
            {
                out.push(RecallToken {
                    raw: trimmed.to_string(),
                    is_ascii: true,
                });
            }
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<RecallToken>, seen: &mut HashSet<String>| {
        if chars.len() >= 2 {
            for pair in chars.windows(2) {
                let bigram: String = pair.iter().collect();
                if !is_recall_cjk_stopword(&bigram) && seen.insert(bigram.clone()) {
                    out.push(RecallToken {
                        raw: bigram,
                        is_ascii: false,
                    });
                }
            }
        }
        chars.clear();
    };

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
            flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);
        }
    }
    flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
    flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);

    // Prioritize high-signal ASCII identifiers/symbols first, then CJK bigrams, capped at 24
    let mut combined = Vec::with_capacity(24);
    for t in ascii_tokens.into_iter().take(12) {
        combined.push(t);
    }
    for t in cjk_tokens {
        if combined.len() >= 24 {
            break;
        }
        combined.push(t);
    }
    combined
}

fn build_fts_recall_query(tokens: &[RecallToken]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let exprs: Vec<String> = tokens
        .iter()
        .map(|t| {
            if t.is_ascii {
                format!("\"{}\"*", t.raw)
            } else {
                format!("\"{}\"", t.raw)
            }
        })
        .collect();
    Some(exprs.join(" OR "))
}

pub(super) fn make_excerpt(content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("```") {
            continue;
        }
        let clean = trimmed.trim_start_matches('-').trim_start_matches('*').trim();
        if !clean.is_empty() {
            let mut chars = clean.chars();
            let snippet: String = chars.by_ref().take(68).collect();
            return if chars.next().is_some() {
                format!("{snippet}…")
            } else {
                snippet
            };
        }
    }
    "暂无摘要".to_string()
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn humanize_clue_source(source: &str) -> String {
    match source.trim().to_ascii_lowercase().as_str() {
        "claude" => "Claude Code 会话".to_string(),
        "claude_memory" => "Claude 项目记忆".to_string(),
        "antigravity" => "Antigravity 会话".to_string(),
        "codex" => "Codex CLI 会话".to_string(),
        "cursor" => "Cursor 会话".to_string(),
        "opencode" => "OpenCode 会话".to_string(),
        "zcode" => "ZCode 会话".to_string(),
        "zcode_memory" => "ZCode 项目记忆".to_string(),
        "dsh" => "DeepSeek Harness".to_string(),
        "tspace" => "TSpace 会话".to_string(),
        "tspace_memory" => "TSpace 记忆".to_string(),
        "mcp" => "Harness 主动上报".to_string(),
        other if !other.is_empty() => format!("{other} 采集"),
        _ => "本机采集".to_string(),
    }
}

pub(super) fn clean_summary_points(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let mut s = item.trim();
        while let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("• "))
            .or_else(|| s.strip_prefix("* "))
        {
            s = rest.trim();
        }
        if s.is_empty() {
            continue;
        }
        let owned = s.to_string();
        if !out.contains(&owned) {
            out.push(owned);
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

fn extract_markdown_headings(raw: &str) -> Vec<(usize, String)> {
    let mut headings = Vec::new();
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = normalized.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut in_fence = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((3, h));
            }
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((2, h));
            }
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((1, h));
            }
        }
    }
    headings
}

fn extract_markdown_bullets(raw: &str) -> Vec<String> {
    let mut bullets = Vec::new();
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = normalized.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut in_fence = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            if !rest.starts_with("---") {
                bullets.push(rest.trim().to_string());
            }
        }
    }
    bullets
}

pub(super) fn derive_fallback_summary_points(
    kind: &str,
    title: &str,
    source_context: &str,
    before_text: &str,
    after_text: &str,
    trigger_hint: &str,
) -> Vec<String> {
    let mut points: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, item: String| {
        let trimmed = item.trim();
        if trimmed.is_empty() || list.len() >= 4 {
            return;
        }
        if !list.iter().any(|existing| existing == trimmed) {
            list.push(trimmed.to_string());
        }
    };

    let ctx = source_context.trim();
    if !ctx.is_empty() && ctx != title.trim() {
        push_unique(&mut points, truncate_chars(ctx, 68));
    }

    if kind == "清理" && after_text.trim().is_empty() {
        push_unique(
            &mut points,
            "整篇移除已过时条目并同步清理检索索引，删除前自动留存历史快照".to_string(),
        );
        return points;
    }

    let before_headings: HashSet<String> = extract_markdown_headings(before_text)
        .into_iter()
        .map(|(_, h)| h)
        .collect();
    let after_headings = extract_markdown_headings(after_text);

    let mut new_headings: Vec<String> = Vec::new();
    if before_text.trim().is_empty() {
        let h2_headings: Vec<String> = after_headings
            .iter()
            .filter(|(lvl, _)| *lvl == 2)
            .map(|(_, h)| h.clone())
            .collect();
        let chosen = if !h2_headings.is_empty() {
            h2_headings
        } else {
            after_headings.into_iter().map(|(_, h)| h).collect()
        };
        for h in chosen {
            if !new_headings.contains(&h) {
                new_headings.push(h);
            }
        }
    } else {
        for (_, h) in after_headings {
            if !before_headings.contains(&h) && !new_headings.contains(&h) {
                new_headings.push(h);
            }
        }
    }

    if !new_headings.is_empty() {
        let shown: Vec<String> = new_headings.iter().take(3).cloned().collect();
        let suffix = if new_headings.len() > 3 { " 等" } else { "" };
        push_unique(&mut points, format!("新增章节：{}{}", shown.join("、"), suffix));
    }

    if points.len() < 3 {
        let before_bullets: HashSet<String> = extract_markdown_bullets(before_text)
            .into_iter()
            .collect();
        let mut added_bullets = 0usize;
        for b in extract_markdown_bullets(after_text) {
            if before_bullets.contains(&b) {
                continue;
            }
            let cleaned = b.replace("**", "");
            let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            if compact.is_empty() {
                continue;
            }
            let prev_len = points.len();
            push_unique(&mut points, truncate_chars(&compact, 56));
            if points.len() > prev_len {
                added_bullets += 1;
            }
            if points.len() >= 3 || added_bullets >= 2 {
                break;
            }
        }
    }

    if points.len() < 2 && !trigger_hint.trim().is_empty() {
        push_unique(
            &mut points,
            format!("明确触发场景：{}", truncate_chars(trigger_hint.trim(), 52)),
        );
    }

    points
}

pub(super) fn compute_proposal_origin_label(
    proposal_id: &str,
    target_type: &str,
    source_context: &str,
    source_clues: &[ProposalSourceClue],
) -> String {
    if !source_clues.is_empty() {
        let mut labels: Vec<String> = Vec::new();
        for clue in source_clues {
            let lbl = clue.source_label.trim();
            if !lbl.is_empty() && !labels.iter().any(|existing| existing == lbl) {
                labels.push(lbl.to_string());
            }
        }
        if !labels.is_empty() {
            if labels.len() <= 2 {
                return labels.join(" · ");
            }
            return format!("{} · {} 等", labels[0], labels[1]);
        }
    }
    if proposal_id.starts_with("prop-sync-") {
        "我的设备同步".to_string()
    } else if target_type == "skill" {
        "Skill 健康核查".to_string()
    } else if source_context.contains("核查")
        || source_context.contains("RSI")
        || source_context.contains("复发")
    {
        "知识体检核查".to_string()
    } else {
        "Harness 提交".to_string()
    }
}

fn truncate_within_max(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let head: String = text.chars().take(max_chars - 1).collect();
    format!("{head}…")
}

pub(super) fn clean_inline_trigger_text(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_first_key_point(content: &str) -> String {
    let mut in_code_fence = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("---")
            || trimmed.starts_with("***")
        {
            continue;
        }
        let mut s = trimmed.trim_start_matches('>').trim();
        // Strip leading bullet or numbered list prefix
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim();
        } else {
            let digits_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_end > 0 {
                let after = &s[digits_end..];
                if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix("、")) {
                    s = rest.trim();
                }
            }
        }
        let cleaned = clean_inline_trigger_text(&s.replace("**", ""));
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    String::new()
}

pub(super) fn extract_leading_markdown_h1(markdown: &str) -> Option<String> {
    let first_line = markdown
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let rest = first_line.strip_prefix("# ")?;
    let clean = rest.trim().trim_matches('`').trim();
    let char_len = clean.chars().count();
    if (2..=90).contains(&char_len) {
        Some(clean.to_string())
    } else {
        None
    }
}

/// Generate a compact (<= 60 chars) trigger hint from title + first key point when `trigger_hint` is empty.
pub fn derive_default_trigger_hint(title: &str, content: &str) -> String {
    let clean_title = clean_inline_trigger_text(title);
    let first_point = extract_first_key_point(content);

    let candidate = match (clean_title.is_empty(), first_point.is_empty()) {
        (true, true) => "查阅相关模块历史经验与注意事项时阅读".to_string(),
        (true, false) => format!("涉及「{first_point}」相关场景时阅读"),
        (false, true) => format!("涉及「{clean_title}」相关开发或排查时阅读"),
        (false, false) => {
            if first_point == clean_title {
                format!("涉及「{clean_title}」相关开发或排查时阅读")
            } else {
                format!("涉及「{clean_title}」时阅读：{first_point}")
            }
        }
    };

    truncate_within_max(&candidate, 60)
}

pub(crate) fn effective_trigger_hint(raw_hint: &str, title: &str, content: &str) -> String {
    let cleaned = clean_inline_trigger_text(raw_hint);
    if !cleaned.is_empty() {
        cleaned
    } else {
        derive_default_trigger_hint(title, content)
    }
}

pub(crate) fn build_pinned_digest(content: &str, max_chars: usize) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut skipped_leading_h1 = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if !skipped_leading_h1 && trimmed.is_empty() && lines.is_empty() {
            continue;
        }
        if !skipped_leading_h1 && trimmed.starts_with("# ") && lines.is_empty() {
            skipped_leading_h1 = true;
            continue;
        }
        if trimmed.is_empty() && lines.is_empty() {
            continue;
        }
        lines.push(line.trim_end());
    }
    let body = lines.join("\n").trim().to_string();
    let source = if body.is_empty() {
        content.trim()
    } else {
        body.as_str()
    };
    truncate_within_max(source, max_chars)
}

pub(super) fn normalize_anchor_path(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '`' || c == '"' || c == '\'' || c == '(' || c == ')');
    let without_hash = trimmed.split('#').next().unwrap_or(trimmed);
    let mut s = without_hash;
    loop {
        if let Some((prefix, suffix)) = s.rsplit_once(':') {
            if prefix.len() > 1
                && !suffix.is_empty()
                && suffix.chars().all(|c| c.is_ascii_digit() || c == '-')
            {
                s = prefix;
                continue;
            }
        }
        break;
    }
    s.trim().to_string()
}

pub(super) fn is_path_like_anchor(anchor: &str) -> bool {
    let clean = normalize_anchor_path(anchor);
    if clean.is_empty() || clean.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("file://")
        || lower.starts_with("http/")
    {
        return false;
    }
    if clean.contains('*') || clean.contains('?') {
        return false;
    }
    if clean.contains('/') || clean.contains('\\') {
        return true;
    }
    const CODE_EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".py", ".go", ".java",
        ".json", ".toml", ".md", ".yaml", ".yml", ".sql", ".css", ".scss", ".html", ".sh", ".ps1",
    ];
    CODE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

pub(super) fn is_absolute_disk_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if s.starts_with("\\\\") || s.starts_with('/') {
        return true;
    }
    Path::new(s).is_absolute()
}

pub(super) fn normalize_fingerprint(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn text_highly_similar(a: &str, b: &str) -> bool {
    let na = normalize_fingerprint(a);
    let nb = normalize_fingerprint(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    let (shorter, longer) = if na.chars().count() <= nb.chars().count() {
        (&na, &nb)
    } else {
        (&nb, &na)
    };
    let short_len = shorter.chars().count();
    let long_len = longer.chars().count();
    if short_len >= 12 && longer.contains(shorter.as_str()) {
        return true;
    }
    // Bigram Jaccard similarity for Chinese & English strings
    if short_len < 4 || long_len < 4 {
        return false;
    }
    let bigrams = |s: &str| -> std::collections::HashSet<(char, char)> {
        let chars: Vec<char> = s.chars().collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let sa = bigrams(&na);
    let sb = bigrams(&nb);
    let inter = sa.intersection(&sb).count();
    let union = sa.union(&sb).count();
    union > 0 && (inter * 100 >= union * 75)
}

pub(crate) const ERR_PATCH_TARGET_DRIFT: &str = "原笔记内容已变化，未找到待替换片段";

fn collapse_triple_newlines(text: &str) -> String {
    let mut collapsed = text.replace("\r\n", "\n");
    while collapsed.contains("\n\n\n") {
        collapsed = collapsed.replace("\n\n\n", "\n\n");
    }
    collapsed
}

pub(crate) fn apply_text_patch(content: &str, before_text: &str, after_text: &str) -> Result<String, String> {
    // 1. 精确原样匹配
    if content.contains(before_text) {
        let replaced = if after_text.trim().is_empty() {
            let removed = content.replacen(before_text, "", 1);
            collapse_triple_newlines(&removed)
        } else {
            content.replacen(before_text, after_text, 1)
        };
        return Ok(replaced);
    }

    // 2. 换行符归一化匹配（\r\n -> \n）
    let norm_content = content.replace("\r\n", "\n");
    let norm_before = before_text.replace("\r\n", "\n");
    let norm_after = after_text.replace("\r\n", "\n");
    if norm_content.contains(&norm_before) {
        let replaced = if norm_after.trim().is_empty() {
            let removed = norm_content.replacen(&norm_before, "", 1);
            collapse_triple_newlines(&removed)
        } else {
            norm_content.replacen(&norm_before, &norm_after, 1)
        };
        return Ok(replaced);
    }

    // 3. 行尾空白归一化唯一连续行匹配
    let before_body = norm_before.strip_suffix('\n').unwrap_or(&norm_before);
    let before_lines: Vec<&str> = before_body.split('\n').collect();
    if !before_lines.iter().any(|l| !l.trim().is_empty()) {
        return Err(ERR_PATCH_TARGET_DRIFT.to_string());
    }

    let had_trailing_nl = norm_content.ends_with('\n');
    let content_body = norm_content.strip_suffix('\n').unwrap_or(&norm_content);
    let content_lines: Vec<&str> = if content_body.is_empty() && !had_trailing_nl {
        Vec::new()
    } else {
        content_body.split('\n').collect()
    };

    if content_lines.len() < before_lines.len() {
        return Err(ERR_PATCH_TARGET_DRIFT.to_string());
    }

    let mut match_indices = Vec::new();
    for start in 0..=(content_lines.len() - before_lines.len()) {
        let matched = before_lines
            .iter()
            .enumerate()
            .all(|(offset, b_line)| content_lines[start + offset].trim_end() == b_line.trim_end());
        if matched {
            match_indices.push(start);
            if match_indices.len() > 1 {
                break;
            }
        }
    }

    if match_indices.len() != 1 {
        return Err(ERR_PATCH_TARGET_DRIFT.to_string());
    }

    let match_start = match_indices[0];
    let match_end = match_start + before_lines.len();
    let mut new_lines: Vec<&str> = Vec::with_capacity(content_lines.len());
    new_lines.extend_from_slice(&content_lines[..match_start]);

    if norm_after.trim().is_empty() {
        new_lines.extend_from_slice(&content_lines[match_end..]);
        if new_lines.is_empty() {
            return Ok(String::new());
        }
        let mut joined = new_lines.join("\n");
        if had_trailing_nl {
            joined.push('\n');
        }
        return Ok(collapse_triple_newlines(&joined));
    }

    let after_body = norm_after.strip_suffix('\n').unwrap_or(&norm_after);
    new_lines.extend(after_body.split('\n'));
    new_lines.extend_from_slice(&content_lines[match_end..]);

    let mut joined = new_lines.join("\n");
    if had_trailing_nl {
        joined.push('\n');
    }
    Ok(joined)
}

pub(crate) fn can_apply_text_patch(content: &str, before_text: &str) -> bool {
    if before_text.is_empty() {
        return true;
    }
    apply_text_patch(content, before_text, "").is_ok()
}

#[derive(Debug, Clone)]
pub(crate) struct HygieneNoteCandidate {
    pub note_id: String,
    pub title: String,
    pub version: u32,
    pub pinned: bool,
    pub hit_count: u32,
    pub updated_at: String,
    pub char_count: usize,
    pub score: f64,
    pub matched_tokens: usize,
    pub title_hits: usize,
    pub matched_ascii: usize,
}


impl SevoStore {
    pub(super) fn collect_probe_dirs(&self, resolved_project: &str, project_path: Option<&str>) -> Vec<String> {
        let mut probe_dirs: Vec<String> = Vec::new();
        if let Some(pp) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
            let p = Path::new(pp);
            if p.is_dir() {
                probe_dirs.push(pp.to_string());
                if let Some(git_root) = find_git_root(p) {
                    let gr = normalize_dir_path(&git_root.to_string_lossy());
                    if !gr.is_empty() && !probe_dirs.iter().any(|d| d == &gr) {
                        probe_dirs.push(gr);
                    }
                }
            } else if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
                probe_dirs.push(parent.to_string_lossy().to_string());
            }
        }
        if !resolved_project.is_empty() {
            if let Ok(mappings) = self.list_project_mapping_records() {
                for m in mappings {
                    if m.project == resolved_project && Path::new(&m.dir_path).is_dir() {
                        if !probe_dirs.iter().any(|d| d == &m.dir_path) {
                            probe_dirs.push(m.dir_path);
                        }
                    }
                }
            }
        }
        probe_dirs
    }

    pub fn resolve_project_for_cwd(&self, project_path: Option<&str>) -> String {
        let all_projects = self.list_projects().unwrap_or_default();
        let (resolved_project, _) =
            self.resolve_project_for_bootstrap(None, project_path, &all_projects);
        resolved_project
    }

    pub fn recall_memories(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
    ) -> Result<RecallResult, String> {
        self.recall_memories_with_isolation(
            query,
            project,
            project_path,
            scope,
            limit,
            track_hits,
            false,
        )
    }

    /// 供自动 Hook 调用的严格项目隔离召回：当解析出明确业务项目（非空且非「通用」）时，
    /// 仅允许召回当前项目与「通用」笔记，防止跨项目笔记串台并虚增 hit_count。
    pub fn recall_memories_isolated(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
    ) -> Result<RecallResult, String> {
        self.recall_memories_with_isolation(
            query,
            project,
            project_path,
            scope,
            limit,
            track_hits,
            true,
        )
    }

    fn recall_memories_with_isolation(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
        isolate_project: bool,
    ) -> Result<RecallResult, String> {
        let q_trimmed = query.trim();
        let all_projects = self.list_projects().unwrap_or_default();
        let (resolved_project, _) =
            self.resolve_project_for_bootstrap(project, project_path, &all_projects);
        let limit = limit.clamp(1, 20);

        let tokens = extract_recall_tokens(q_trimmed);
        let Some(fts_expr) = build_fts_recall_query(&tokens) else {
            return Ok(RecallResult {
                query: q_trimmed.to_string(),
                resolved_project,
                items: Vec::new(),
            });
        };

        let has_project_scope = isolate_project
            || project.map(str::trim).filter(|s| !s.is_empty()).is_some()
            || project_path.map(str::trim).filter(|s| !s.is_empty()).is_some();
        let filter_project =
            has_project_scope && !resolved_project.is_empty() && resolved_project != "通用";
        let detected_tech_tags = if filter_project {
            let probe_dirs = self.collect_probe_dirs(&resolved_project, project_path);
            rsi::detect_repo_tech_tags(&probe_dirs)
        } else {
            Vec::new()
        };
        let total_notes: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
            .unwrap_or(0);

        let scope_filter = scope.filter(|s| !s.is_empty() && *s != "all");
        let fetch_limit = (limit * 8).clamp(24, 60) as i64;

        let mut sql = String::from(
            "SELECT n.id, n.scope, n.project, n.title, n.content, n.file_path, n.updated_at, n.trigger_hint, n.pinned,
                    bm25(notes_fts, 0.0, 0.0, 1.5, 6.0, 4.0, 1.0) AS rank,
                    COALESCE(NULLIF(n.lifecycle, ''), 'long_term'),
                    COALESCE(NULLIF(n.status, ''), 'active')
             FROM notes_fts f
             JOIN notes n ON n.id = f.note_id
             WHERE notes_fts MATCH ?1",
        );
        let mut param_values: Vec<String> = vec![fts_expr];
        let mut idx = 2;
        if let Some(s) = scope_filter {
            sql.push_str(&format!(" AND n.scope = ?{idx}"));
            param_values.push(s.to_string());
            idx += 1;
        }
        if filter_project {
            sql.push_str(&format!(
                " AND (LOWER(n.project) = LOWER(?{idx}) OR n.project = '通用')"
            ));
            param_values.push(resolved_project.clone());
            idx += 1;
        }
        sql.push_str(&format!(
            " ORDER BY rank ASC, n.pinned DESC, n.updated_at DESC LIMIT ?{idx}"
        ));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("准备动态召回查询失败: {e}"))?;

        let mut params_refs: Vec<&dyn rusqlite::ToSql> = param_values
            .iter()
            .map(|v| v as &dyn rusqlite::ToSql)
            .collect();
        params_refs.push(&fetch_limit);

        let rows = stmt
            .query_map(params_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)? != 0,
                    row.get::<_, f64>(9).unwrap_or(0.0),
                    super::normalize_note_lifecycle(&row.get::<_, String>(10).unwrap_or_default()),
                    super::normalize_note_status(&row.get::<_, String>(11).unwrap_or_default()),
                ))
            })
            .map_err(|e| format!("执行动态召回查询失败: {e}"))?;

        let mut scored: Vec<RecallMemoryItem> = Vec::new();
        for row in rows {
            let (
                id,
                item_scope,
                item_project,
                title,
                db_content,
                file_path,
                updated_at,
                raw_hint,
                pinned,
                bm25_raw,
                lifecycle,
                status,
            ) = row.map_err(|e| format!("读取动态召回结果失败: {e}"))?;
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);

            if filter_project
                && item_project == "通用"
                && !rsi::note_matches_tech_tags(&title, &trigger_hint, &content, &detected_tech_tags)
            {
                continue;
            }

            let title_hay = format!("{} {}", title, trigger_hint).to_ascii_lowercase();
            let full_hay = format!(
                "{} {} {}",
                title_hay,
                item_project.to_ascii_lowercase(),
                content.to_ascii_lowercase()
            );

            let mut matched_tokens = 0usize;
            let mut title_hits = 0usize;
            let mut matched_ascii = 0usize;
            for tok in &tokens {
                if full_hay.contains(&tok.raw) {
                    matched_tokens += 1;
                    if tok.is_ascii {
                        matched_ascii += 1;
                    }
                    if title_hay.contains(&tok.raw) {
                        title_hits += 1;
                    }
                }
            }
            if matched_tokens == 0 {
                continue;
            }

            let bm25_pos = (-bm25_raw).max(0.0);
            if title_hits == 0 && matched_ascii == 0 && !(matched_tokens >= 3 && bm25_pos >= 5.0) {
                continue;
            }

            let effective_bm25_pos = if total_notes <= 2 && bm25_pos < 0.05 {
                // SQLite FTS5 IDF degenerates to 1e-6 when corpus size N <= 2
                (title_hits as f64) * 3.0 + (matched_ascii as f64) * 2.5 + (matched_tokens as f64)
            } else {
                bm25_pos
            };
            let bm25_norm = effective_bm25_pos / (effective_bm25_pos + 5.0);
            let denom = (tokens.len().min(6) as f64).max(1.0);
            let coverage = ((matched_tokens as f64) / denom).min(1.0);
            let score = (0.75 * bm25_norm + 0.25 * coverage).clamp(0.0, 1.0);
            if score < 0.28 {
                continue;
            }

            scored.push(RecallMemoryItem {
                id,
                kind: "note".to_string(),
                title,
                project: item_project,
                scope: item_scope,
                trigger_hint,
                digest: build_pinned_digest(&content, 280),
                score: (score * 1000.0).round() / 1000.0,
                pinned,
                updated_at,
                lifecycle,
                status,
            });
        }

        let effective_sort_score = |item: &RecallMemoryItem| -> f64 {
            if item.status == "dormant" {
                (item.score - 0.04).max(0.0)
            } else {
                item.score
            }
        };
        scored.sort_by(|a, b| {
            effective_sort_score(b)
                .partial_cmp(&effective_sort_score(a))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| (a.status == "dormant").cmp(&(b.status == "dormant")))
                .then_with(|| b.pinned.cmp(&a.pinned))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        scored.truncate(limit);

        if track_hits && !scored.is_empty() {
            let now = now_str();
            for item in &scored {
                let _ = self.conn.execute(
                    "UPDATE notes SET hit_count = hit_count + 1, last_hit_at = ?2 WHERE id = ?1",
                    params![item.id, now],
                );
            }
        }

        Ok(RecallResult {
            query: q_trimmed.to_string(),
            resolved_project,
            items: scored,
        })
    }

    /// 基于现有 SQLite FTS5 (`notes_fts`) 多列加权 BM25 为知识库自清粗筛最相近的非置顶个人笔记候选
    pub(crate) fn recall_similar_personal_notes_for_hygiene(
        &self,
        project: Option<&str>,
        query_text: &str,
        exclude_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<HygieneNoteCandidate>, String> {
        let project_filter = project.map(str::trim).filter(|s| !s.is_empty());
        let mut tokens = extract_recall_tokens(query_text.trim());
        if let Some(proj) = project_filter {
            if proj != "通用" {
                let mut self_terms: HashSet<String> = HashSet::new();
                let proj_lower = proj.to_ascii_lowercase();
                self_terms.insert(proj_lower.clone());
                for part in proj_lower.split(['-', '_', '.', ' ', '/']) {
                    let clean = part.trim();
                    if clean.len() >= 3 {
                        self_terms.insert(clean.to_string());
                    }
                }
                tokens.retain(|t| !self_terms.contains(&t.raw));
            }
        }
        let query_token_count = tokens.len();
        let Some(fts_expr) = build_fts_recall_query(&tokens) else {
            return Ok(Vec::new());
        };
        let scoped_fts_expr = format!("{{title_tokens hint_tokens body_tokens}} : ({fts_expr})");

        let limit = limit.clamp(1, 20);
        let fetch_limit = (limit * 4).clamp(16, 48) as i64;
        let total_notes: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE scope = 'personal' AND pinned = 0",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let mut sql = String::from(
            "SELECT n.id, n.project, n.title, n.content, n.file_path, n.version, n.pinned, n.hit_count, n.updated_at, n.trigger_hint,
                    bm25(notes_fts, 0.0, 0.0, 1.5, 6.0, 3.5, 1.0) AS rank
             FROM notes_fts f
             JOIN notes n ON n.id = f.note_id
             WHERE notes_fts MATCH ?1
               AND n.scope = 'personal'
               AND n.pinned = 0",
        );
        let mut param_values: Vec<String> = vec![scoped_fts_expr];
        let mut idx = 2;
        if let Some(proj) = project_filter {
            sql.push_str(&format!(" AND LOWER(n.project) = LOWER(?{idx})"));
            param_values.push(proj.to_string());
            idx += 1;
        }
        if let Some(excl) = exclude_id.map(str::trim).filter(|s| !s.is_empty()) {
            sql.push_str(&format!(" AND n.id != ?{idx}"));
            param_values.push(excl.to_string());
            idx += 1;
        }
        sql.push_str(&format!(
            " ORDER BY rank ASC, n.updated_at DESC LIMIT ?{idx}"
        ));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("准备去重候选检索失败: {e}"))?;
        let mut params_refs: Vec<&dyn rusqlite::ToSql> = param_values
            .iter()
            .map(|v| v as &dyn rusqlite::ToSql)
            .collect();
        params_refs.push(&fetch_limit);

        let rows = stmt
            .query_map(params_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, u32>(5)?,
                    row.get::<_, i64>(6)? != 0,
                    row.get::<_, u32>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, f64>(10).unwrap_or(0.0),
                ))
            })
            .map_err(|e| format!("执行去重候选检索失败: {e}"))?;

        let mut out: Vec<HygieneNoteCandidate> = Vec::new();
        for row in rows {
            let (id, _item_project, title, db_content, file_path, version, pinned, hit_count, updated_at, raw_hint, bm25_raw) =
                row.map_err(|e| format!("读取去重候选失败: {e}"))?;
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);
            let title_hay = format!("{} {}", title, trigger_hint).to_ascii_lowercase();
            let full_hay = format!("{} {}", title_hay, content.to_ascii_lowercase());

            let mut matched_tokens = 0usize;
            let mut title_hits = 0usize;
            let mut matched_ascii = 0usize;
            for tok in &tokens {
                if full_hay.contains(&tok.raw) {
                    matched_tokens += 1;
                    if tok.is_ascii {
                        matched_ascii += 1;
                    }
                    if title_hay.contains(&tok.raw) {
                        title_hits += 1;
                    }
                }
            }
            if matched_tokens == 0 {
                continue;
            }

            let bm25_pos = (-bm25_raw).max(0.0);
            let effective_bm25_pos = if total_notes <= 4 && bm25_pos < 0.1 {
                (title_hits as f64) * 3.0 + (matched_ascii as f64) * 2.5 + (matched_tokens as f64)
            } else {
                bm25_pos
            };
            let bm25_norm = effective_bm25_pos / (effective_bm25_pos + 5.0);
            let denom = (query_token_count.min(8) as f64).max(1.0);
            let coverage = ((matched_tokens as f64) / denom).min(1.0);
            let score = (0.70 * bm25_norm + 0.30 * coverage).clamp(0.0, 1.0);

            out.push(HygieneNoteCandidate {
                note_id: id,
                title,
                version,
                pinned,
                hit_count,
                updated_at,
                char_count: content.chars().count(),
                score,
                matched_tokens,
                title_hits,
                matched_ascii,
            });
        }

        out.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.matched_tokens.cmp(&a.matched_tokens))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        out.truncate(limit);
        Ok(out)
    }

}


pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_hex_32(hex_str: &str) -> Result<[u8; 32], String> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 64 {
        return Err("节点私钥十六进制长度无效".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = (bytes[i * 2] as char)
            .to_digit(16)
            .ok_or_else(|| "节点私钥包含无效十六进制字符".to_string())?;
        let lo = (bytes[i * 2 + 1] as char)
            .to_digit(16)
            .ok_or_else(|| "节点私钥包含无效十六进制字符".to_string())?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

/// Deterministic SHA-256 content digest over LF-normalized text.
pub fn content_hash(content: &str) -> String {
    let normalized = content.replace("\r\n", "\n");
    sha256_hex(&normalized)
}

pub(super) fn sha256_hex(input: &str) -> String {
    const K: [u32; 64] = [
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
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let data = input.as_bytes();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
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
                .wrapping_add(K[i])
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

    let mut digest = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    encode_hex(&digest)
}

