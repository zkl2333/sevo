use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self};
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::models::SourceCursor;
use crate::store::{
    truncate_chars, SevoStore,
};
use super::*;
use super::signal_extract::{extract_anchors_from_texts, first_meaningful_line};

// ==================== 5-10. Long-Term Memory & Repo Rules Hash-Diff Engine ====================

const SHA256_K: [u32; 64] = [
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

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let base = i * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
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
                .wrapping_add(SHA256_K[i])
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

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryCursorItem {
    heading_path: String,
    content_hash: String,
    updated_at_ms: i64,
    #[serde(default)]
    body_snapshot: String,
    #[serde(default)]
    last_clue_thread_id: String,
    #[serde(default)]
    section_dedup_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryCursorExtra {
    #[serde(default)]
    pub(super) schema_version: u32,
    #[serde(default)]
    pub(super) file_sha256: String,
    #[serde(default)]
    pub(super) partial: bool,
    #[serde(default)]
    pub(super) last_rev: i64,
    #[serde(default)]
    pub(super) cold_skipped: bool,
    #[serde(default)]
    pub(super) items: BTreeMap<String, MemoryCursorItem>,
}

pub(super) struct CrossSourceDedup {
    seen: HashSet<String>,
    order: Vec<String>,
    dirty: bool,
}

impl CrossSourceDedup {
    pub(super) fn load(store: &SevoStore) -> Self {
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        if let Ok(Some(cur)) = store.get_source_cursor(MEMORY_DEDUP_SOURCE, MEMORY_DEDUP_LOCATOR) {
            if let Ok(val) = serde_json::from_str::<Value>(&cur.extra_json) {
                if let Some(arr) = val.get("seenHashes").and_then(|v| v.as_array()) {
                    for item in arr {
                        if let Some(h) = item.as_str() {
                            if seen.insert(h.to_string()) {
                                order.push(h.to_string());
                            }
                        }
                    }
                }
            }
        }
        Self {
            seen,
            order,
            dirty: false,
        }
    }

    fn contains(&self, hash: &str) -> bool {
        self.seen.contains(hash)
    }

    fn insert(&mut self, hash: String) {
        if self.seen.insert(hash.clone()) {
            self.order.push(hash);
            if self.order.len() > MAX_DEDUP_HASHES {
                let drop_count = self.order.len() - MAX_DEDUP_HASHES;
                for old in self.order.drain(0..drop_count) {
                    self.seen.remove(&old);
                }
            }
            self.dirty = true;
        }
    }

    pub(super) fn save(&mut self, store: &SevoStore) {
        if !self.dirty {
            return;
        }
        let _ = store.upsert_source_cursor(&SourceCursor {
            source: MEMORY_DEDUP_SOURCE.to_string(),
            locator: MEMORY_DEDUP_LOCATOR.to_string(),
            mtime_ms: Local::now().timestamp_millis(),
            byte_offset: 0,
            last_seq: self.order.len() as i64,
            extra_json: json!({
                "schemaVersion": 1,
                "seenHashes": self.order,
            })
            .to_string(),
            updated_at: String::new(),
        });
        self.dirty = false;
    }
}

#[derive(Debug, Clone, Default)]
pub struct FrontmatterMeta {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub globs: Option<String>,
    pub always_apply: Option<bool>,
    pub mem_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MarkdownSection {
    pub canonical_id: String,
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub(super) struct MemoryItemCandidate {
    pub(super) canonical_id: String,
    pub(super) section_dedup_key: String,
    pub(super) heading_path: String,
    pub(super) project_path: Option<String>,
    pub(super) project: String,
    pub(super) signal_kind: &'static str,
    pub(super) title: String,
    pub(super) updated_title: String,
    pub(super) summary_context: Option<String>,
    pub(super) base_anchors: Vec<String>,
    pub(super) anchors: Vec<String>,
    pub(super) body: String,
    pub(super) snippet_header: String,
}

pub fn contains_managed_or_internal_marker(text: &str) -> bool {
    is_internal_run_text(text) || text.contains(SEVO_MANAGED_COMMENT)
}

pub(super) fn has_sevo_managed_marker(dir: &Path) -> bool {
    if dir.join(".sevo-managed.json").symlink_metadata().is_ok() {
        return true;
    }
    let parts: Vec<String> = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    for pair in parts.windows(2) {
        if (pair[0] == "skills" || pair[0] == "skill") && pair[1].starts_with("sevo-") {
            return true;
        }
    }
    false
}

pub(super) fn is_blacklisted_dir_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".next"
            | ".nuxt"
            | ".turbo"
            | ".cache"
            | "vendor"
            | ".idea"
            | ".vscode"
            | "coverage"
            | ".gradle"
            | "pods"
            | "skills"
            | "skill"
            | "sessions"
            | "session-env"
            | "backups"
            | "plugins"
            | "brain"
            | "code_tracker"
            | "rollout_summaries"
            | "contexts"
            | "homes"
            | "runs"
    ) {
        return true;
    }
    lower.contains(".bak")
        || lower.starts_with("agent.bak-")
        || lower.starts_with("zcode-import-backup-")
        || lower.starts_with("sevo-")
}

pub(super) fn resolve_rule_file_safely(path: &Path) -> Option<PathBuf> {
    let sym_meta = fs::symlink_metadata(path).ok()?;
    if sym_meta.file_type().is_symlink() {
        // Check target reachability without panicking/failing on dangling symlinks
        let target_meta = fs::metadata(path).ok()?;
        if !target_meta.is_file() {
            return None;
        }
        return fs::canonicalize(path).ok();
    }
    if !sym_meta.is_file() {
        return None;
    }
    Some(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub fn is_pointer_only_markdown(content: &str) -> bool {
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return true;
    }
    let non_empty: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if non_empty.len() != 1 {
        return false;
    }
    let line = non_empty[0];
    let lower = line.to_ascii_lowercase();
    if !(lower.ends_with(".md") || lower.ends_with(".mdc")) {
        return false;
    }
    if line.starts_with('@') {
        return true;
    }
    if !line.chars().any(char::is_whitespace) {
        return true;
    }
    let bytes = line.as_bytes();
    let is_win_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    let is_unc = line.starts_with(r"\\");
    let is_unix_abs =
        line.starts_with('/') || line.starts_with("./") || line.starts_with("../");
    is_win_abs || is_unc || is_unix_abs
}

pub fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

pub fn normalize_section_text(text: &str) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut consecutive_blank = 0usize;
    for raw_line in lf.lines() {
        let trimmed_end = raw_line.trim_end();
        if trimmed_end.is_empty() {
            consecutive_blank += 1;
            if consecutive_blank <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            consecutive_blank = 0;
            lines.push(trimmed_end);
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n").trim().to_string()
}

pub fn compute_cross_source_hash(heading: &str, body: &str) -> String {
    let clean_heading = strip_html_comments(heading);
    let clean_heading = clean_heading
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let clean_body = strip_html_comments(body)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let canonical = format!("{clean_heading}\n{clean_body}");
    sha256_hex(canonical.as_bytes())
}

pub(super) fn stable_heading_slug(heading: &str) -> String {
    let clean = strip_html_comments(heading);
    let trimmed = clean.trim().trim_start_matches('#').trim();
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let cleaned = out.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("sec-{}", &sha256_hex(trimmed.as_bytes())[..10])
    } else {
        cleaned
    }
}

pub fn strip_yaml_frontmatter(raw: &str) -> (FrontmatterMeta, &str) {
    let text = raw.trim_start_matches('\u{feff}');
    let rest = if let Some(r) = text.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = text.strip_prefix("---\n") {
        r
    } else {
        return (FrontmatterMeta::default(), text);
    };

    let mut meta = FrontmatterMeta::default();
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let stripped = line.trim_end_matches(&['\r', '\n'][..]);
        offset += line.len();
        if stripped.trim() == "---" {
            return (meta, &rest[offset..]);
        }
        if let Some((k, v)) = stripped.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "name" => meta.name = Some(val),
                "title" => meta.title = Some(val),
                "description" => meta.description = Some(val),
                "globs" => meta.globs = Some(val),
                "alwaysapply" => {
                    meta.always_apply = match val.to_ascii_lowercase().as_str() {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => None,
                    };
                }
                "type" => meta.mem_type = Some(val),
                _ => {}
            }
        }
    }

    // Unclosed frontmatter: treat original text as body
    (FrontmatterMeta::default(), text)
}

fn detect_code_fence_line(line: &str) -> Option<(char, usize, bool)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    let is_closing_eligible = rest.trim().is_empty();
    Some((first, count, is_closing_eligible))
}

fn update_fence_state(line: &str, active_fence: &mut Option<(char, usize)>) -> bool {
    if let Some((ch, count, closing_ok)) = detect_code_fence_line(line) {
        match *active_fence {
            None => {
                *active_fence = Some((ch, count));
                return true;
            }
            Some((open_ch, open_count)) => {
                if ch == open_ch && count >= open_count && closing_ok {
                    *active_fence = None;
                    return true;
                }
            }
        }
    }
    false
}

fn parse_atx_heading(line: &str) -> Option<(usize, String)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &trimmed[level..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let title = after
        .trim()
        .trim_end_matches('#')
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    Some((level, title))
}

fn finalize_markdown_section(
    sections: &mut Vec<MarkdownSection>,
    used_ids: &mut HashMap<String, usize>,
    heading: String,
    lines: &[&str],
) {
    let raw_body = lines.join("\n");
    let norm_body = normalize_section_text(&raw_body);
    let visible = strip_html_comments(&norm_body);
    if visible.trim().chars().count() < 4 {
        return;
    }
    let base_id = stable_heading_slug(&heading);
    let count = used_ids.entry(base_id.clone()).or_insert(0);
    *count += 1;
    let canonical_id = if *count == 1 {
        base_id
    } else {
        format!("{base_id}-{count}")
    };
    sections.push(MarkdownSection {
        canonical_id,
        heading,
        body: norm_body,
    });
}

pub fn split_markdown_sections(raw: &str) -> (FrontmatterMeta, Vec<MarkdownSection>) {
    let (meta, body_str) = strip_yaml_frontmatter(raw);
    let normalized = body_str.replace("\r\n", "\n").replace('\r', "\n");

    // First fence-aware pass: count H1 and H2 outside code fences
    let mut active_fence: Option<(char, usize)> = None;
    let mut h1_count = 0usize;
    let mut h2_count = 0usize;
    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            continue;
        }
        if active_fence.is_none() {
            if let Some((lvl, _)) = parse_atx_heading(line) {
                if lvl == 1 {
                    h1_count += 1;
                } else if lvl == 2 {
                    h2_count += 1;
                }
            }
        }
    }

    let mut sections = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();

    if h2_count == 0 && h1_count == 0 {
        let heading = meta
            .name
            .clone()
            .or_else(|| meta.description.clone().map(|d| truncate_chars(&d, 40)))
            .unwrap_or_else(|| "概览".to_string());
        let all_lines: Vec<&str> = normalized.lines().collect();
        finalize_markdown_section(&mut sections, &mut used_ids, heading, &all_lines);
        if let Some(first) = sections.first_mut() {
            first.canonical_id = "root".to_string();
        }
        return (meta, sections);
    }

    let split_level = if h2_count > 0 { 2 } else { 1 };
    let mut current_h1: Option<String> = None;
    let mut current_heading: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();
    active_fence = None;

    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            current_lines.push(line);
            continue;
        }
        if active_fence.is_none() {
            if let Some((lvl, title)) = parse_atx_heading(line) {
                if split_level == 2 && lvl == 1 {
                    if let Some(prev_h) = current_heading.take() {
                        finalize_markdown_section(&mut sections, &mut used_ids, prev_h, &current_lines);
                        current_lines.clear();
                    } else if !current_lines.is_empty() {
                        finalize_markdown_section(
                            &mut sections,
                            &mut used_ids,
                            "概览".to_string(),
                            &current_lines,
                        );
                        current_lines.clear();
                    }
                    current_h1 = Some(title.clone());
                    current_heading = Some(title);
                    continue;
                }
                if lvl == split_level {
                    if let Some(prev_h) = current_heading.take() {
                        finalize_markdown_section(&mut sections, &mut used_ids, prev_h, &current_lines);
                        current_lines.clear();
                    } else if !current_lines.is_empty() {
                        let intro_heading = current_h1
                            .clone()
                            .or_else(|| meta.name.clone())
                            .unwrap_or_else(|| "概览".to_string());
                        finalize_markdown_section(
                            &mut sections,
                            &mut used_ids,
                            intro_heading,
                            &current_lines,
                        );
                        current_lines.clear();
                    }
                    let heading = if split_level == 2 && h1_count > 1 {
                        if let Some(ref h1) = current_h1 {
                            format!("{h1} / {title}")
                        } else {
                            title
                        }
                    } else {
                        title
                    };
                    current_heading = Some(heading);
                    continue;
                }
            }
        }
        current_lines.push(line);
    }

    if let Some(last_h) = current_heading.take() {
        finalize_markdown_section(&mut sections, &mut used_ids, last_h, &current_lines);
    } else if !current_lines.is_empty() {
        let fallback_h = current_h1
            .or_else(|| meta.name.clone())
            .unwrap_or_else(|| "概览".to_string());
        finalize_markdown_section(&mut sections, &mut used_ids, fallback_h, &current_lines);
    }

    (meta, sections)
}

#[derive(Debug, Clone)]
pub(super) struct CodexTaskGroupEntry {
    pub(super) canonical_id: String,
    pub(super) group_cwd: Option<String>,
    pub(super) topic: String,
    pub(super) heading_path: String,
    pub(super) body: String,
}

fn looks_like_filesystem_path(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("(none)") {
        return false;
    }
    let bytes = t.as_bytes();
    let is_win = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    is_win || t.starts_with('/') || t.starts_with("~/") || t.contains('\\')
}

pub(super) fn parse_codex_memory_md(raw: &str) -> Vec<CodexTaskGroupEntry> {
    let normalized = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut groups_raw: Vec<(String, Vec<&str>)> = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for line in normalized.lines() {
        if update_fence_state(line, &mut active_fence) {
            if let Some((_, lines)) = groups_raw.last_mut() {
                lines.push(line);
            }
            continue;
        }
        if active_fence.is_none() {
            if let Some((1, title)) = parse_atx_heading(line) {
                let lower = title.to_ascii_lowercase();
                if lower.starts_with("task group:") {
                    let rest = title["task group:".len()..].trim().to_string();
                    groups_raw.push((rest, Vec::new()));
                    continue;
                }
            }
        }
        if let Some((_, lines)) = groups_raw.last_mut() {
            lines.push(line);
        }
    }

    let mut results = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();

    for (header_rest, lines) in groups_raw {
        let (group_cwd, topic) = if let Some((left, right)) = header_rest.split_once(" / ") {
            if looks_like_filesystem_path(left) {
                (Some(left.trim().to_string()), right.trim().to_string())
            } else {
                (None, header_rest.clone())
            }
        } else if looks_like_filesystem_path(&header_rest) {
            (Some(header_rest.clone()), header_rest.clone())
        } else {
            (None, header_rest.clone())
        };

        let mut prefs: Vec<&str> = Vec::new();
        let mut knowledge: Vec<&str> = Vec::new();
        let mut failures: Vec<&str> = Vec::new();
        let mut overview: Vec<&str> = Vec::new();

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum SubSection {
            Overview,
            Preferences,
            Knowledge,
            Failures,
            Skip,
        }

        let mut cur_sub = SubSection::Overview;
        let mut inner_fence: Option<(char, usize)> = None;

        for line in lines {
            if update_fence_state(line, &mut inner_fence) {
                match cur_sub {
                    SubSection::Preferences => prefs.push(line),
                    SubSection::Knowledge => knowledge.push(line),
                    SubSection::Failures => failures.push(line),
                    SubSection::Overview => overview.push(line),
                    SubSection::Skip => {}
                }
                continue;
            }
            if inner_fence.is_none() {
                if let Some((lvl, title)) = parse_atx_heading(line) {
                    let lower = title.to_ascii_lowercase();
                    if lvl == 2 {
                        cur_sub = if lower == "user preferences" {
                            SubSection::Preferences
                        } else if lower == "reusable knowledge" {
                            SubSection::Knowledge
                        } else if lower == "failures and how to do differently"
                            || lower.starts_with("failures")
                        {
                            SubSection::Failures
                        } else {
                            SubSection::Skip
                        };
                        continue;
                    } else if lvl == 3
                        && (lower == "rollout_summary_files" || lower == "keywords")
                    {
                        cur_sub = SubSection::Skip;
                        continue;
                    }
                }
            }
            match cur_sub {
                SubSection::Preferences => prefs.push(line),
                SubSection::Knowledge => knowledge.push(line),
                SubSection::Failures => failures.push(line),
                SubSection::Overview => overview.push(line),
                SubSection::Skip => {}
            }
        }

        let mut blocks = Vec::new();
        let prefs_norm = normalize_section_text(&prefs.join("\n"));
        if !prefs_norm.is_empty() {
            blocks.push(format!("### User preferences\n{prefs_norm}"));
        }
        let know_norm = normalize_section_text(&knowledge.join("\n"));
        if !know_norm.is_empty() {
            blocks.push(format!("### Reusable knowledge\n{know_norm}"));
        }
        let fail_norm = normalize_section_text(&failures.join("\n"));
        if !fail_norm.is_empty() {
            blocks.push(format!("### Failures and how to do differently\n{fail_norm}"));
        }
        if blocks.is_empty() {
            let ov_norm = normalize_section_text(&overview.join("\n"));
            if ov_norm.chars().count() >= 10 {
                blocks.push(ov_norm);
            }
        }
        if blocks.is_empty() {
            continue;
        }

        let base_id = format!("task-group::{}", stable_heading_slug(&header_rest));
        let cnt = used_ids.entry(base_id.clone()).or_insert(0);
        *cnt += 1;
        let canonical_id = if *cnt == 1 {
            base_id
        } else {
            format!("{base_id}-{cnt}")
        };
        let topic_clean = if topic.trim().is_empty() {
            header_rest.clone()
        } else {
            topic
        };
        results.push(CodexTaskGroupEntry {
            canonical_id,
            group_cwd,
            topic: topic_clean.clone(),
            heading_path: format!("Task Group: {topic_clean}"),
            body: blocks.join("\n\n"),
        });
    }

    results
}

pub(super) fn normalize_memory_line_for_diff(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let before = s;
        if let Some(open) = s.rfind('（') {
            if s.ends_with('）') {
                let inner_start = open + '（'.len_utf8();
                let inner_end = s.len() - '）'.len_utf8();
                if inner_start < inner_end {
                    let inner = &s[inner_start..inner_end];
                    if inner.starts_with("20")
                        && inner.len() >= 6
                        && inner.as_bytes()[4] == b'-'
                    {
                        s = s[..open].trim_end();
                    }
                }
            }
        }
        if let Some(open) = s.rfind('(') {
            if s.ends_with(')') {
                let inner_start = open + 1;
                let inner_end = s.len() - 1;
                if inner_start < inner_end {
                    let inner = &s[inner_start..inner_end];
                    if inner.starts_with("20")
                        && inner.len() >= 6
                        && inner.as_bytes()[4] == b'-'
                    {
                        s = s[..open].trim_end();
                    }
                }
            }
        }
        if s == before {
            break;
        }
    }
    s.trim().to_string()
}

pub(super) fn extract_memory_delta_lines(prev_snapshot: &str, curr_norm_body: &str) -> Vec<String> {
    let prev_norm_set: HashSet<String> = strip_html_comments(prev_snapshot)
        .lines()
        .map(normalize_memory_line_for_diff)
        .filter(|l| !l.is_empty())
        .collect();

    strip_html_comments(curr_norm_body)
        .lines()
        .filter_map(|raw_line| {
            let norm_line = normalize_memory_line_for_diff(raw_line);
            if norm_line.is_empty()
                || norm_line
                    .trim_matches(|c: char| matches!(c, '-' | '*' | '#' | '>' | ' ' | '\t'))
                    .is_empty()
            {
                return None;
            }
            if prev_norm_set.contains(&norm_line) {
                None
            } else {
                Some(raw_line.trim().to_string())
            }
        })
        .collect()
}

pub(super) fn process_memory_items(
    store: &SevoStore,
    source: &str,
    locator: &str,
    mtime_ms: i64,
    byte_offset: i64,
    last_seq: i64,
    file_sha256: &str,
    prev_cursor: Option<&SourceCursor>,
    items: Vec<MemoryItemCandidate>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> usize {
    let prev_extra: MemoryCursorExtra = prev_cursor
        .and_then(|c| serde_json::from_str(&c.extra_json).ok())
        .unwrap_or_default();

    let mut next_items: BTreeMap<String, MemoryCursorItem> = BTreeMap::new();
    let mut partial = false;
    let mut added = 0usize;

    for item in items {
        if contains_managed_or_internal_marker(&item.body)
            || contains_managed_or_internal_marker(&item.heading_path)
        {
            continue;
        }
        let norm_body = normalize_section_text(&item.body);
        if strip_html_comments(&norm_body).trim().chars().count() < 4 {
            continue;
        }
        let content_hash = sha256_hex(norm_body.as_bytes());
        let body_snapshot = truncate_chars(&norm_body, 16_000);
        let prev_item = prev_extra.items.get(&item.canonical_id);

        if let Some(prev) = prev_item {
            if prev.content_hash == content_hash {
                next_items.insert(item.canonical_id, prev.clone());
                continue;
            }
        }

        let delta_lines_opt = prev_item.and_then(|prev| {
            if prev.body_snapshot.trim().is_empty() {
                None
            } else {
                Some(extract_memory_delta_lines(&prev.body_snapshot, &norm_body))
            }
        });

        if let (Some(prev), Some(delta_lines)) = (prev_item, delta_lines_opt.as_ref()) {
            if delta_lines.is_empty() {
                next_items.insert(
                    item.canonical_id,
                    MemoryCursorItem {
                        heading_path: item.heading_path,
                        content_hash,
                        updated_at_ms: now_ms,
                        body_snapshot,
                        last_clue_thread_id: prev.last_clue_thread_id.clone(),
                        section_dedup_key: item.section_dedup_key,
                    },
                );
                continue;
            }
        }

        let cross_hash = compute_cross_source_hash(&item.heading_path, &norm_body);
        let canonical_hash_id = format!("memhash:{cross_hash}");
        let already_seen = dedup.contains(&cross_hash)
            || store
                .has_clue_with_canonical_thread_id(&canonical_hash_id)
                .unwrap_or(false);

        if already_seen {
            next_items.insert(
                item.canonical_id,
                MemoryCursorItem {
                    heading_path: item.heading_path,
                    content_hash,
                    updated_at_ms: now_ms,
                    body_snapshot,
                    last_clue_thread_id: canonical_hash_id,
                    section_dedup_key: item.section_dedup_key,
                },
            );
            continue;
        }

        if *remaining_budget == 0 {
            partial = true;
            if let Some(prev) = prev_item {
                next_items.insert(item.canonical_id, prev.clone());
            }
            continue;
        }

        if let Some(prev) = prev_item {
            let _ = store.retire_superseded_pending_memory_clues(
                source,
                &prev.last_clue_thread_id,
                &item.title,
                &item.updated_title,
            );
        }

        let is_modified = prev_item.is_some();
        let title = if is_modified {
            item.updated_title
        } else {
            item.title
        };
        let change_label = if is_modified {
            "章节内容更新"
        } else {
            "新增记忆章节"
        };

        let (preview_line, final_anchors, delta_block) = match delta_lines_opt {
            Some(ref delta_lines) if !delta_lines.is_empty() => {
                let delta_text = delta_lines.join("\n");
                let first = first_meaningful_line(&delta_lines[0]);
                let preview = if first.chars().count() >= 4 {
                    first
                } else {
                    first_meaningful_line(&delta_text)
                };
                let mut d_anchors = item.base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&delta_text]) {
                    if d_anchors.len() >= 8 {
                        break;
                    }
                    if !d_anchors.iter().any(|a| a == &tok) {
                        d_anchors.push(tok);
                    }
                }
                (preview, d_anchors, Some(delta_text))
            }
            _ => (
                first_meaningful_line(&strip_html_comments(&norm_body)),
                item.anchors,
                None,
            ),
        };

        let summary = match item.summary_context {
            Some(ctx) if !ctx.trim().is_empty() => format!(
                "{change_label}（{}）：{}",
                truncate_chars(ctx.trim(), 80),
                truncate_chars(&preview_line, 180)
            ),
            _ => format!("{change_label}：{}", truncate_chars(&preview_line, 220)),
        };

        let mut snippet = String::new();
        if !item.snippet_header.trim().is_empty() {
            snippet.push_str(item.snippet_header.trim());
            snippet.push('\n');
        }
        if let Some(prev) = prev_item {
            let prev_short = &prev.content_hash[..prev.content_hash.len().min(8)];
            let next_short = &content_hash[..content_hash.len().min(8)];
            snippet.push_str(&format!("[内容哈希变更] {prev_short} -> {next_short}\n"));
        }
        if let Some(ref delta_text) = delta_block {
            snippet.push_str(&format!(
                "\n[本次新增/变更条目]\n{delta_text}\n\n[所属章节完整上下文]\n{norm_body}"
            ));
        } else {
            snippet.push('\n');
            snippet.push_str(&norm_body);
        }

        let anchors = if final_anchors.is_empty() {
            vec![format!("source:{source}")]
        } else {
            final_anchors
        };

        let occurred_at = crate::store::format_ms_as_local_datetime(mtime_ms);
        if let Ok(Some(_)) = store.insert_memory_clue(
            source,
            &canonical_hash_id,
            item.project_path.as_deref(),
            &item.project,
            item.signal_kind,
            &title,
            &summary,
            &anchors,
            &snippet,
            Some(&occurred_at),
        ) {
            added += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
            dedup.insert(cross_hash);
        }

        next_items.insert(
            item.canonical_id,
            MemoryCursorItem {
                heading_path: item.heading_path,
                content_hash,
                updated_at_ms: now_ms,
                body_snapshot,
                last_clue_thread_id: canonical_hash_id,
                section_dedup_key: item.section_dedup_key,
            },
        );
    }

    let extra = MemoryCursorExtra {
        schema_version: 1,
        file_sha256: file_sha256.to_string(),
        partial,
        last_rev: last_seq,
        cold_skipped: false,
        items: next_items,
    };
    let _ = store.upsert_source_cursor(&SourceCursor {
        source: source.to_string(),
        locator: locator.to_string(),
        mtime_ms,
        byte_offset,
        last_seq,
        extra_json: serde_json::to_string(&extra).unwrap_or_else(|_| "{}".to_string()),
        updated_at: String::new(),
    });

    added
}

pub(super) fn should_skip_file_fast_path(
    prev_cursor: Option<&SourceCursor>,
    mtime_ms: i64,
    size: i64,
    now_ms: i64,
) -> bool {
    let Some(cur) = prev_cursor else {
        return false;
    };
    let prev_extra: MemoryCursorExtra =
        serde_json::from_str(&cur.extra_json).unwrap_or_default();
    if prev_extra.partial {
        return false;
    }
    // Within 2s of file mtime, verify file_sha256 to handle coarse filesystem timestamp granularity
    let recently_touched = (now_ms - mtime_ms).abs() <= 2_000;
    !recently_touched && mtime_ms <= cur.mtime_ms && size == cur.byte_offset
}

pub(super) fn should_skip_same_file_sha(
    store: &SevoStore,
    prev_cursor: Option<&SourceCursor>,
    file_sha256: &str,
    mtime_ms: i64,
    size: i64,
    last_seq: i64,
) -> bool {
    let Some(cur) = prev_cursor else {
        return false;
    };
    let prev_extra: MemoryCursorExtra =
        serde_json::from_str(&cur.extra_json).unwrap_or_default();
    if !prev_extra.partial && !prev_extra.file_sha256.is_empty() && prev_extra.file_sha256 == file_sha256 {
        if mtime_ms != cur.mtime_ms || size != cur.byte_offset || last_seq != cur.last_seq {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: cur.source.clone(),
                locator: cur.locator.clone(),
                mtime_ms,
                byte_offset: size,
                last_seq,
                extra_json: cur.extra_json.clone(),
                updated_at: String::new(),
            });
        }
        return true;
    }
    false
}

pub(super) fn first_h1_heading(markdown_body: &str) -> Option<String> {
    let mut active_fence: Option<(char, usize)> = None;
    for line in markdown_body.lines() {
        if update_fence_state(line, &mut active_fence) {
            continue;
        }
        if active_fence.is_none() {
            if let Some((1, title)) = parse_atx_heading(line) {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

