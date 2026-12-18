use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use chrono::Local;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::collector::INTERNAL_RUN_MARKER;
use crate::models::{
    RunStepItem, SelfHealResult, SplitNotePayload, SubmitChangeInput,
};
use crate::rsi;
use crate::skill_hub;
use crate::store::{
    truncate_chars, SevoStore, AUTO_ADMIT_PINNED_NOTE_MAX_CHARS,
    SELF_HEAL_BLOAT_THRESHOLD_CHARS,
};
use super::*;
use super::engines::{resolve_quality_engine, save_editor_error_log};
use super::fallback::{invoke_with_fallback, resolve_slot_chain, SlotRole};
use super::skills_and_projects::sanitize_generated_skill_slug;
use super::triage_and_curate::{
    auto_compress_note_drafts, collect_repo_agent_docs_digest, extract_json_object_slice,
    normalize_whole_note_merge_fields, scan_repo_agent_docs,
};

#[derive(Debug, Deserialize)]
pub(super) struct RawSelfHealOutput {
    #[serde(default)]
    pub(super) decision: String,
    #[serde(default)]
    pub(super) title: String,
    #[serde(default, alias = "triggerHint")]
    pub(super) trigger_hint: String,
    #[serde(default)]
    pub(super) scene: String,
    #[serde(default, alias = "beforeText")]
    pub(super) before_text: String,
    #[serde(default, alias = "afterText")]
    pub(super) after_text: String,
    #[serde(default, alias = "summaryPoints")]
    pub(super) summary_points: Vec<String>,
    #[serde(default)]
    pub(super) pinned: Option<bool>,
    #[serde(default, alias = "targetProject")]
    pub(super) target_project: String,
    #[serde(default, alias = "splitNote")]
    pub(super) split_note: Option<RawSplitNoteOutput>,
    #[serde(default, alias = "skillDraft")]
    pub(super) skill_draft: Option<RawSkillDraftOutput>,
}

fn self_heal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["decision", "title", "trigger_hint", "scene", "before_text", "after_text"],
        "properties": {
            "decision": {
                "type": "string",
                "enum": ["update", "re_route", "split_scope", "promote_skill", "delete", "keep"]
            },
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "before_text": { "type": "string" },
            "after_text": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            },
            "pinned": {
                "type": ["boolean", "null"]
            },
            "target_project": {
                "type": "string"
            },
            "split_note": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["project", "title", "trigger_hint", "content"],
                "properties": {
                    "project": { "type": "string" },
                    "title": { "type": "string" },
                    "trigger_hint": { "type": "string" },
                    "content": { "type": "string" }
                }
            },
            "skill_draft": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["slug", "title", "trigger_hint", "skill_markdown"],
                "properties": {
                    "slug": { "type": "string" },
                    "title": { "type": "string" },
                    "trigger_hint": { "type": "string" },
                    "skill_markdown": { "type": "string" }
                }
            }
        }
    })
}

fn is_valid_self_heal_output(parsed: &RawSelfHealOutput, allow_trigger_only_update: bool) -> bool {
    let decision = parsed.decision.trim().to_ascii_lowercase();
    match decision.as_str() {
        "delete" | "keep" => true,
        "" | "update" => {
            !parsed.after_text.trim().is_empty()
                || parsed.pinned.is_some()
                || !parsed.target_project.trim().is_empty()
                || (allow_trigger_only_update && !parsed.trigger_hint.trim().is_empty())
        }
        "re_route" => !parsed.target_project.trim().is_empty(),
        "split_scope" => {
            !parsed.after_text.trim().is_empty()
                && parsed
                    .split_note
                    .as_ref()
                    .is_some_and(|s| !s.project.trim().is_empty() && !s.content.trim().is_empty())
        }
        "promote_skill" => parsed
            .skill_draft
            .as_ref()
            .is_some_and(|d| !d.slug.trim().is_empty() && !d.skill_markdown.trim().is_empty()),
        _ => false,
    }
}

pub(super) fn parse_self_heal_output_with_options(
    raw: &str,
    allow_trigger_only_update: bool,
) -> Result<RawSelfHealOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSelfHealOutput>(trimmed) {
        if is_valid_self_heal_output(&parsed, allow_trigger_only_update) {
            return Ok(parsed);
        }
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) =
                    parse_self_heal_output_with_options(s, allow_trigger_only_update)
                {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) =
                parse_self_heal_output_with_options(slice, allow_trigger_only_update)
            {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的笔记自愈修订 JSON".to_string())
}

#[cfg(test)]
pub(super) fn parse_self_heal_output(raw: &str) -> Result<RawSelfHealOutput, String> {
    parse_self_heal_output_with_options(raw, false)
}

fn run_git_log_for_path(repo_dir: &Path, rel_path: &str) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["log", "-n", "5", "--stat", "--oneline", "--", rel_path]);
    apply_no_window(&mut cmd);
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
    apply_no_window(&mut cmd);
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

#[derive(Debug, Clone)]
pub(crate) struct GlobalScopeContaminationCandidate {
    pub note_id: String,
    pub note_version: u32,
    pub matched_projects: Vec<String>,
    pub reason: String,
}

fn contains_project_term_boundary(haystack_lower: &str, term_lower: &str) -> bool {
    if term_lower.is_empty() {
        return false;
    }
    if term_lower.is_ascii() {
        let bytes = haystack_lower.as_bytes();
        let tlen = term_lower.len();
        let mut start = 0;
        while let Some(pos) = haystack_lower[start..].find(term_lower) {
            let abs = start + pos;
            let before_ok = abs == 0
                || !(bytes[abs - 1].is_ascii_alphanumeric() || bytes[abs - 1] == b'_');
            let after_idx = abs + tlen;
            let after_ok = after_idx >= bytes.len()
                || !(bytes[after_idx].is_ascii_alphanumeric() || bytes[after_idx] == b'_');
            if before_ok && after_ok {
                return true;
            }
            start = abs + 1;
        }
        false
    } else {
        haystack_lower.contains(term_lower)
    }
}

pub(crate) fn find_contaminated_global_note_candidates(
    store: &SevoStore,
) -> Vec<GlobalScopeContaminationCandidate> {
    let mut project_terms: HashMap<String, Vec<String>> = HashMap::new();
    let mut project_bound_dirs: HashMap<String, Vec<PathBuf>> = HashMap::new();

    let mut add_term = |proj: &str, term: &str| {
        let clean_proj = proj.trim();
        let clean_term = term.trim();
        if clean_proj.is_empty()
            || clean_proj == "通用"
            || clean_term.chars().count() < 3
            || rsi::is_ephemeral_or_bogus_project_name(clean_term)
        {
            return;
        }
        let list = project_terms.entry(clean_proj.to_string()).or_default();
        if !list.iter().any(|x| x.eq_ignore_ascii_case(clean_term)) {
            list.push(clean_term.to_string());
        }
    };

    if let Ok(projects) = store.list_projects() {
        for proj in projects {
            if proj.trim() != "通用" {
                add_term(&proj, &proj);
            }
        }
    }

    if let Ok(groups) = store.list_project_mappings() {
        for g in groups {
            if g.project.trim() == "通用" || g.project.trim().is_empty() {
                continue;
            }
            add_term(&g.project, &g.project);
            for p in g.paths {
                let dir_path = PathBuf::from(p.dir_path.trim());
                if let Some(leaf) = dir_path.file_name().and_then(|n| n.to_str()) {
                    add_term(&g.project, leaf);
                }
                if p.exists && dir_path.is_dir() {
                    project_bound_dirs
                        .entry(g.project.clone())
                        .or_default()
                        .push(dir_path);
                }
            }
        }
    }

    if project_terms.is_empty() && project_bound_dirs.is_empty() {
        return Vec::new();
    }

    let Ok(global_notes) = store.search_notes(None, Some("personal"), Some("通用")) else {
        return Vec::new();
    };
    let pending_note_ids = load_pending_note_ids(store);
    let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();
    let mut out = Vec::new();

    for summary in global_notes {
        if summary.scope != "personal"
            || summary.project != "通用"
            || pending_note_ids.contains(&summary.id)
        {
            continue;
        }
        let Ok(detail) = store.read_note(&summary.id) else {
            continue;
        };
        let fp = build_global_scope_fingerprint(&detail.id, detail.version);
        if store.has_auto_heal_fingerprint(&fp)
            || dismissed_pairs.contains(&format!("global_scope:{}", detail.id.to_ascii_lowercase()))
        {
            continue;
        }

        let combined_lower = format!("{}\n{}", detail.title, detail.content).to_ascii_lowercase();
        let mut matched_projects: Vec<String> = Vec::new();
        let mut reasons: Vec<String> = Vec::new();

        for (proj, terms) in &project_terms {
            for term in terms {
                let term_lower = term.to_ascii_lowercase();
                if contains_project_term_boundary(&combined_lower, &term_lower) {
                    if !matched_projects.iter().any(|p| p == proj) {
                        matched_projects.push(proj.clone());
                    }
                    reasons.push(format!("显式提及项目/仓库名 `{term}`（归属 `{proj}`）"));
                    break;
                }
            }
        }

        for anchor in rsi::extract_code_anchors(&detail.content) {
            if !(anchor.contains('/') || anchor.contains('\\')) {
                continue;
            }
            let mut hit_projects: Vec<String> = Vec::new();
            for (proj, dirs) in &project_bound_dirs {
                let dir_refs: Vec<&Path> = dirs.iter().map(|d| d.as_path()).collect();
                if find_existing_anchor_file(&anchor, &dir_refs).is_some() {
                    hit_projects.push(proj.clone());
                }
            }
            if hit_projects.len() == 1 {
                let exclusive_proj = &hit_projects[0];
                if !matched_projects.iter().any(|p| p == exclusive_proj) {
                    matched_projects.push(exclusive_proj.clone());
                }
                reasons.push(format!(
                    "包含仅存在于项目 `{exclusive_proj}` 目录下的相对源码路径 `{anchor}`"
                ));
            }
        }

        if !matched_projects.is_empty() {
            matched_projects.sort();
            out.push(GlobalScopeContaminationCandidate {
                note_id: detail.id,
                note_version: detail.version,
                matched_projects,
                reason: reasons.join("；"),
            });
        }
    }

    out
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

fn extract_markdown_headings(markdown: &str) -> String {
    markdown
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                let text = trimmed.trim_start_matches('#').trim();
                (!text.is_empty()).then(|| text.to_string())
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn find_repo_doc_or_skill_duplicate_candidates(
    store: &SevoStore,
    project_dirs: &HashMap<String, Vec<String>>,
) -> Vec<RepoOrSkillDupCandidate> {
    let pending_note_ids = load_pending_note_ids(store);
    let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();
    let mut best_per_note: HashMap<String, (f64, RepoOrSkillDupCandidate)> = HashMap::new();

    let mut consider_candidate =
        |cand: crate::store::HygieneNoteCandidate,
         source_ref: &str,
         matched_doc: &str,
         bonus: f64| {
            if cand.pinned || pending_note_ids.contains(&cand.note_id) {
                return;
            }
            let fp = build_repo_or_skill_dup_fingerprint(&cand.note_id, source_ref, matched_doc);
            if store.has_auto_heal_fingerprint(&fp)
                || dismissed_pairs
                    .contains(&format!("{}:{}", cand.note_id, source_ref.to_ascii_lowercase()))
            {
                return;
            }
            let rank_score = cand.score + bonus;
            let cand_out = RepoOrSkillDupCandidate {
                note_id: cand.note_id.clone(),
                source_ref: source_ref.to_string(),
                matched_doc: matched_doc.to_string(),
            };
            let replace = best_per_note
                .get(&cand.note_id)
                .map(|(best_s, _)| rank_score > *best_s)
                .unwrap_or(true);
            if replace {
                best_per_note.insert(cand.note_id, (rank_score, cand_out));
            }
        };

    // 1. 托管 Skills（含外部安装只读项，外部项从 external_source_path 读取）召回全库非置顶个人笔记候选
    let home = crate::agent_hub::user_home_dir();
    for entry in skill_hub::list_all_enabled_skill_entries(store.data_dir(), &home) {
        let skill_md = entry.source_dir.join("SKILL.md");
        let Ok(content) = fs::read_to_string(&skill_md) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        let query = format!("{} {} {}", entry.slug, entry.name, entry.description);
        let Ok(hits) = store.recall_similar_personal_notes_for_hygiene(None, &query, None, 8) else {
            continue;
        };
        let source_ref = format!("skill:{}", entry.slug);
        for cand in hits {
            if cand.matched_tokens >= 2
                && (cand.matched_ascii >= 1 || (cand.title_hits >= 2 && cand.score >= 0.55))
            {
                consider_candidate(cand, &source_ref, &content, 0.05);
            }
        }
    }

    // 2. 项目仓库 AGENTS.md / CLAUDE.md 召回同项目非置顶个人笔记候选
    for (proj, dirs) in project_dirs {
        let mut seen_rel = HashSet::new();
        for d in dirs {
            for (rel_path, content) in scan_repo_agent_docs(Path::new(d), 14) {
                if !seen_rel.insert(rel_path.clone()) || content.trim().is_empty() {
                    continue;
                }
                let headings = extract_markdown_headings(&content);
                let excerpt = truncate_chars(&content, 300);
                let query = if headings.is_empty() {
                    excerpt
                } else {
                    format!("{headings} {excerpt}")
                };
                let Ok(hits) =
                    store.recall_similar_personal_notes_for_hygiene(Some(proj), &query, None, 8)
                else {
                    continue;
                };
                let source_ref = format!("repo:{rel_path}");
                for cand in hits {
                    if cand.matched_tokens >= 2
                        && (cand.title_hits >= 1 || cand.matched_ascii >= 1)
                        && cand.score >= 0.45
                    {
                        consider_candidate(cand, &source_ref, &content, 0.0);
                    }
                }
            }
        }
    }

    best_per_note.into_values().map(|(_, v)| v).collect()
}

pub(crate) fn find_duplicate_note_pair_candidates(
    store: &SevoStore,
) -> Vec<DuplicateNotePairCandidate> {
    let Ok(summaries) = store.search_notes(None, Some("personal"), None) else {
        return Vec::new();
    };
    let pending_note_ids = load_pending_note_ids(store);
    let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();

    struct NoteMeta {
        id: String,
        project: String,
        title: String,
        trigger_hint: String,
        pinned: bool,
        version: u32,
        hit_count: u32,
        updated_at: String,
        char_count: usize,
    }

    let mut metas: Vec<NoteMeta> = Vec::new();
    for s in summaries {
        if s.scope != "personal" || pending_note_ids.contains(&s.id) {
            continue;
        }
        let Ok(detail) = store.read_note(&s.id) else {
            continue;
        };
        metas.push(NoteMeta {
            id: detail.id,
            project: detail.project,
            title: detail.title,
            trigger_hint: detail.trigger_hint,
            pinned: detail.pinned,
            version: detail.version,
            hit_count: detail.hit_count,
            updated_at: detail.updated_at,
            char_count: detail.content.chars().count(),
        });
    }

    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();

    for meta in &metas {
        let query = format!("{} {}", meta.title, meta.trigger_hint);
        let Ok(cands) = store.recall_similar_personal_notes_for_hygiene(
            Some(&meta.project),
            &query,
            Some(&meta.id),
            5,
        ) else {
            continue;
        };
        for cand in cands {
            if cand.pinned || pending_note_ids.contains(&cand.note_id) {
                continue;
            }
            if !(cand.matched_tokens >= 2
                && (cand.title_hits >= 2 || (cand.matched_ascii >= 1 && cand.title_hits >= 1))
                && cand.score >= 0.55)
            {
                continue;
            }

            // 确定性主次排序：pinned DESC, hit_count DESC, char_count DESC, updated_at DESC, id ASC
            let meta_is_primary = if meta.pinned != cand.pinned {
                meta.pinned
            } else {
                (
                    meta.hit_count,
                    meta.char_count,
                    meta.updated_at.as_str(),
                    cand.note_id.as_str(),
                ) >= (
                    cand.hit_count,
                    cand.char_count,
                    cand.updated_at.as_str(),
                    meta.id.as_str(),
                )
            };

            let (primary_id, primary_version, secondary_id, secondary_version, secondary_title, primary_title) =
                if meta_is_primary {
                    (
                        meta.id.clone(),
                        meta.version,
                        cand.note_id.clone(),
                        cand.version,
                        cand.title.clone(),
                        meta.title.clone(),
                    )
                } else {
                    (
                        cand.note_id.clone(),
                        cand.version,
                        meta.id.clone(),
                        meta.version,
                        meta.title.clone(),
                        cand.title.clone(),
                    )
                };

            if !seen_pairs.insert((primary_id.clone(), secondary_id.clone())) {
                continue;
            }

            let fp = build_duplicate_merge_fingerprint(
                &primary_id,
                primary_version,
                &secondary_id,
                secondary_version,
            );
            if store.has_auto_heal_fingerprint(&fp)
                || dismissed_pairs.contains(&format!(
                    "{}:{}",
                    primary_id.to_ascii_lowercase(),
                    secondary_id.to_ascii_lowercase()
                ))
            {
                continue;
            }

            let reason = format!(
                "同项目[{}] BM25 相似度 {:.2}（{} vs {}）",
                meta.project, cand.score, primary_title, secondary_title
            );
            out.push(DuplicateNotePairCandidate {
                primary_id,
                primary_version,
                secondary_id,
                secondary_version,
                reason,
            });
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
        let bloat_threshold = if detail.pinned {
            AUTO_ADMIT_PINNED_NOTE_MAX_CHARS
        } else {
            SELF_HEAL_BLOAT_THRESHOLD_CHARS
        };
        if char_count <= bloat_threshold {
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
        "global_scope_audit" => "审计通用笔记边界",
        "low_read_rescue" => "优化笔记触发词",
        _ => "合并复发笔记",
    };
    let _guard = SingleFlightGuard::acquire_labeled(label)?;
    let store = SevoStore::open(data_dir.clone())?;
    let note = store.read_note(note_id.trim())?;
    if note.scope != "personal" {
        return Err("共享只读副本不支持直接修订，请在原个人笔记中修订后推送".to_string());
    }

    let _ = resolve_slot_chain(&store, SlotRole::Quality, preferred_engine)?;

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
    let mut dup_matched_doc = String::new();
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
            context_block.push_str("## 体检问题类型：同类踩坑复发（按本场三级接触状态对症自愈）\n");
            let contacts_map = store.load_all_clue_session_contacts();
            if let Some(cid) = clue_id.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(clue) = store.get_clue(cid) {
                    linked_clue_ids.push(clue.id.clone());
                    let mut merged = contacts_map.get(&clue.id).cloned().unwrap_or_default();
                    let live = store.lookup_session_note_contacts(
                        clue.canonical_thread_id.as_deref(),
                        clue.project_path.as_deref(),
                    );
                    for id in live.pinned_ids {
                        if !merged.pinned_ids.iter().any(|x| x == &id) {
                            merged.pinned_ids.push(id);
                        }
                    }
                    for id in live.read_ids {
                        if !merged.read_ids.iter().any(|x| x == &id) {
                            merged.read_ids.push(id);
                        }
                    }
                    for id in live.exposed_unread_ids {
                        if !merged.exposed_unread_ids.iter().any(|x| x == &id) {
                            merged.exposed_unread_ids.push(id);
                        }
                    }
                    let has_session_ledger = !merged.pinned_ids.is_empty()
                        || !merged.read_ids.is_empty()
                        || !merged.exposed_unread_ids.is_empty();
                    let in_pinned = merged.pinned_ids.iter().any(|id| id == &note.id);
                    let in_read = merged.read_ids.iter().any(|id| id == &note.id);
                    let in_exposed_unread =
                        !in_pinned && !in_read && merged.exposed_unread_ids.iter().any(|id| id == &note.id);
                    let tier = if in_pinned
                        || in_read
                        || (!has_session_ledger
                            && note.pinned
                            && clue.created_at.as_str() >= note.updated_at.as_str())
                    {
                        "post_hit_recurrence"
                    } else if in_exposed_unread {
                        "exposed_unread"
                    } else {
                        "recall_miss"
                    };
                    let tier_diagnosis = match tier {
                        "post_hit_recurrence" => "post_hit_recurrence（本场会话已置顶或通过 sevo_read 点阅全文，但仍发生同类踩坑/纠偏：请核实是否因在 [通用] 混入项目细节需 split_scope/re_route，或纯文本叮嘱触顶需 promote_skill 升格为可执行校验 Skill，否则精炼深化根因边界）",
                        "exposed_unread" => "exposed_unread（本场开局按需查阅目录已展示该笔记，但模型未调用 sevo_read 点阅：请重点改写 trigger_hint 为「动手前的前置动作条件」，严禁写「遇某某报错后查阅」；若属于模型事先意识不到的隐式环境陷阱，请精炼至 200 字内并设 pinned: true）",
                        _ => "recall_miss（本场开局目录未覆盖该笔记或项目归属错位：若归属错位请设 target_project 执行 re_route，否则优化标题/trigger_hint 与正文）",
                    };
                    context_block.push_str(&format!(
                        "- 本场接触诊断：{tier_diagnosis}\n- 复发线索标题：{}\n- 复发线索摘要：{}\n- 关联锚点：{}\n",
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
        "global_scope_audit" => {
            let candidate_info = find_contaminated_global_note_candidates(&store)
                .into_iter()
                .find(|c| c.note_id == note.id);
            let known_projects: Vec<String> = store
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| p != "通用")
                .collect();
            if let Some(ref info) = candidate_info {
                if let Ok(groups) = store.list_project_mappings() {
                    for g in groups {
                        if info.matched_projects.iter().any(|mp| mp == &g.project) {
                            for p in g.paths {
                                if p.exists && !repo_dirs.contains(&p.dir_path) {
                                    repo_dirs.push(p.dir_path);
                                }
                            }
                        }
                    }
                }
                context_block.push_str("## 体检问题类型：[通用] 作用域污染审计\n");
                context_block.push_str(&format!(
                    "- 命中特征：{}\n- 疑似关联项目：{}\n",
                    info.reason,
                    info.matched_projects.join(", ")
                ));
            } else {
                context_block.push_str("## 体检问题类型：[通用] 作用域污染审计\n- 请核查该 [通用] 笔记是否混入了特定项目的专属路径或业务约束。\n");
            }
            if !known_projects.is_empty() {
                context_block.push_str(&format!(
                    "- 库内已有具体项目名：{}\n",
                    known_projects.join(", ")
                ));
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
            dup_matched_doc = matched_doc_text.clone();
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
        "low_read_rescue" => {
            let known_projects: Vec<String> = store
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| p != &note.project)
                .collect();
            context_block.push_str(&format!(
                "## 体检问题类型：高曝光零点阅触发词救治\n- 该非置顶笔记已在开场按需查阅目录曝光 {} 场，但至今 0 次被 `sevo_read` 点阅。\n- 当前 `trigger_hint`：{}\n",
                note.exposed_count,
                if note.trigger_hint.trim().is_empty() {
                    "未设置"
                } else {
                    note.trigger_hint.trim()
                }
            ));
            if !known_projects.is_empty() {
                context_block.push_str(&format!(
                    "- 库内其他项目名：{}\n",
                    known_projects.join(", ")
                ));
            }
        }
        other => {
            return Err(format!(
                "不支持的自愈类型: {other}（仅支持 stale_anchor / recurrence / repo_or_skill_dup / duplicate_merge / bloat_compact / global_scope_audit / low_read_rescue）"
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
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库去重审编。请将「目标笔记」与上方「仓库 AGENTS.md / CLAUDE.md 或托管 Skill 原文」逐条对照，输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"delete\" — 笔记核心规则/流程已被对照源完全覆盖，或旧笔记含过时行号/旧路径已无独立保留价值：设 `after_text` 为 `\"\"`，`title` 填 `清理重复笔记：《{}》`，`scene` 写明已被哪份文档或 Skill 覆盖；\n2. \"decision\": \"update\" — 仅当笔记中确实存在与对照源实质重复的规则/流程段落需要剔除，同时保留对照源未收录的独立跨模块暗坑时使用：删掉所有与对照源重复的段落，将纯增量避坑浓缩为 `≤260` 字卡片（含 `# 标题`）写入 `after_text`；若无实质重复段落，严禁仅作字句润色或同义改写；\n3. \"decision\": \"keep\" — 对照源仅作模块目录指引或通用概述、并未收录笔记中的具体暗坑，或笔记当前已是无实质重复的纯增量要点、实为完全不同的独立外部经验且无需改动：设 `after_text` 为 `\"\"`，`scene` 写明保留理由。\n\n",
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
        "global_scope_audit" => {
            prompt.push_str(
                &format!("{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库作用域边界审编。请核查这篇位于 `[通用]` 下的个人笔记，结合命中特征与现存项目清单做四态裁决并输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"keep\" — 确属跨项目通用规范，仅顺带拿某项目举例且无特定项目硬绑定：设 `after_text` 为 `\"\"`，`scene` 写明跨项目通用理由；\n2. \"decision\": \"re_route\" — 整篇实为某个具体项目专属经验（误放在 `通用`）：设 `target_project` 为精确项目名，`after_text` 可填去除多余通用修饰后的整篇 Markdown（或留空保持正文）；\n3. \"decision\": \"split_scope\" — 通用原则中混杂了某项目专属句子或源码路径：在 `after_text` 输出净化后的纯通用笔记 Markdown（含 `# 标题`），并在 `split_note: {{ project, title, trigger_hint, content }}` 中输出剥离出的该项目专属笔记；\n4. \"decision\": \"delete\" — （仅限非置顶笔记）过时或已被项目文档覆盖。\n\n"),
            );
        }
        "low_read_rescue" => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库召回与触发词总编。该非置顶笔记已在开场按需查阅目录累计曝光 {} 场但 0 次被 `sevo_read` 点阅，请结合当前 `trigger_hint` 与正文全文做四态裁决，并仅输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"update\" — 笔记仍有跨会话价值，请将 `trigger_hint` 重写为「动手前的前置动作条件」（≤38 字，严禁写「遇某某报错后查阅」），`after_text` 可保留或顺手精炼正文；若属于模型事先无法意识到的隐式环境底线，请精炼正文至 **≤200 字**并设 `pinned: true`；\n2. \"decision\": \"re_route\" — 笔记放错项目（或误放 `通用`）导致持续无效曝光：设 `target_project` 为精确项目名，并同步优化 `trigger_hint`；\n3. \"decision\": \"delete\" — 确属一次性记录、已过时或无独立保留价值的内容：设 `after_text` 为 `\"\"`，`title` 填 `清理沉睡笔记：《{}》`，`scene` 写明清理依据；\n4. \"decision\": \"keep\" — 确系低频但关键的冷门经验且当前 `trigger_hint` 已足够准确无需改动：设 `after_text` 为 `\"\"`，`scene` 写明保留理由。\n\n",
                note.exposed_count, note.title
            ));
        }
        _ => {
            prompt.push_str(&format!(
                "{INTERNAL_RUN_MARKER}\n你是 Sevo 知识库自愈总编。请根据上方三级接触诊断与现有笔记全文选择最精准的修正策略，并仅输出严格 JSON（严禁返回 JSON 以外的解释文字）：\n1. \"decision\": \"update\" — 修订整篇 Markdown（`after_text` ≤450 字）或优化 `trigger_hint`（若为 `exposed_unread`，必须改写为动手前的前置动作条件，严禁写「遇某某报错后查阅」；若属模型事先不可能意识到的隐式环境陷阱，精炼至 ≤200 字并设 `pinned: true`）；\n2. \"decision\": \"re_route\" — 笔记实际专属某项目却误放 `通用` 或错归他项目：设 `target_project` 为目标项目名；\n3. \"decision\": \"split_scope\" — `[通用]` 笔记混杂特定项目条款：在 `after_text` 写净化后的通用笔记，在 `split_note` 填剥离出的项目专属笔记；\n4. \"decision\": \"promote_skill\" — 仅限 `post_hit_recurrence` 且属多步固定流程或可执行校验门禁（纯文本叮嘱反复失灵）：在 `skill_draft: {{ slug, title, trigger_hint, skill_markdown }}` 中输出含 YAML frontmatter 与可执行验证步骤的托管 Skill 草案；\n5. \"decision\": \"delete\" / \"keep\" — 确认完全过时（非置顶）或无需改动时使用。\n\n"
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
    if matches!(
        heal_kind,
        "stale_anchor" | "repo_or_skill_dup" | "duplicate_merge" | "bloat_compact"
    ) {
        prompt.push_str(
            "\n## 输出要求\n返回严格 JSON：`{\"decision\":\"update|delete|keep\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"一句更易被 AI 召回的整篇适用场景（≤38字，delete/keep 时可留空）\",\"scene\":\"本次核查结论与依据（1句话）\",\"summary_points\":[\"2~3条简明中文改动要点（每条≤40字）\"],\"before_text\":\"\",\"after_text\":\"decision=update 时填整篇完整新版 Markdown（含 # 标题）；decision=delete 或 keep 时填 \\\"\\\"\"}`\n",
        );
    } else {
        prompt.push_str(
            "\n## 输出要求\n修订已有中文笔记时，未涉及本次问题的段落尽量逐字保留原文，避免制造整篇冗余 Diff。\n返回严格 JSON：`{\"decision\":\"update|re_route|split_scope|promote_skill|delete|keep\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"一句更易被 AI 召回的整篇前置适用场景（≤38字）\",\"scene\":\"本次处置依据（1句话）\",\"summary_points\":[\"2~3条简明中文改动要点（每条≤40字）\"],\"before_text\":\"\",\"after_text\":\"整篇新版 Markdown（re_route 可留空；delete/keep 填 \\\"\\\"）\",\"pinned\":null,\"target_project\":\"\",\"split_note\":null,\"skill_draft\":null}`\n",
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

    let inv_out = invoke_with_fallback(
        &data_dir,
        &store,
        SlotRole::Quality,
        preferred_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )?;
    let chosen_engine = inv_out.engine_used;
    let engine_used = inv_out.engine_display;
    let switched_from = inv_out.switched_from;
    let raw_stdout = inv_out.raw_stdout;
    let raw_stderr = inv_out.raw_stderr;

    let parsed = parse_self_heal_output_with_options(&raw_stdout, heal_kind == "low_read_rescue")
        .map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SELF-HEAL ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;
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
                let fp = build_repo_or_skill_dup_fingerprint(&note.id, sref, &dup_matched_doc);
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
        "global_scope_audit" => {
            let fp = build_global_scope_fingerprint(&note.id, note.version);
            store.record_auto_heal_fingerprint(&fp);
        }
        "low_read_rescue" => {
            let fp = build_low_read_rescue_fingerprint(&note.id);
            store.record_auto_heal_fingerprint(&fp);
        }
        _ => {}
    };

    if matches!(
        heal_kind,
        "stale_anchor"
            | "repo_or_skill_dup"
            | "duplicate_merge"
            | "bloat_compact"
            | "recurrence"
            | "global_scope_audit"
            | "low_read_rescue"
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
            switched_from,
            action: "still_valid".to_string(),
            summary,
        });
    }

    if decision == "promote_skill" {
        let draft = parsed
            .skill_draft
            .as_ref()
            .ok_or_else(|| "promote_skill 缺少 skill_draft 载荷".to_string())?;
        let slug = sanitize_generated_skill_slug(&draft.slug);
        if slug.is_empty() {
            return Err("promote_skill 生成的 Skill slug 不合法".to_string());
        }
        if skill_hub::is_external_read_only_skill(
            &data_dir,
            &crate::agent_hub::user_home_dir(),
            &slug,
        ) {
            return Err(skill_hub::EXTERNAL_READONLY_GUARD_MSG.to_string());
        }
        let skill_md_text = draft.skill_markdown.trim();
        if skill_md_text.is_empty() {
            return Err("promote_skill 生成的 skill_markdown 不能为空".to_string());
        }
        let existing_skill = skill_hub::read_workflow_skill(&data_dir, &slug).ok();
        let (skill_kind, skill_before) = match existing_skill {
            Some(existing) => ("修正", existing.content),
            None => ("新增", String::new()),
        };
        let skill_title = if !draft.title.trim().is_empty() {
            draft.title.trim().to_string()
        } else if !parsed.title.trim().is_empty() {
            parsed.title.trim().to_string()
        } else {
            format!("升格工作流 Skill《{slug}》")
        };
        let skill_trigger = if !draft.trigger_hint.trim().is_empty() {
            draft.trigger_hint.trim().to_string()
        } else {
            parsed.trigger_hint.trim().to_string()
        };
        let scene = if parsed.scene.trim().is_empty() {
            format!("纯文本笔记《{}》反复踩坑失灵，升格为可执行工作流 Skill", note.title)
        } else {
            parsed.scene.trim().to_string()
        };
        let proposal = store.submit_skill_proposal(
            &slug,
            skill_kind,
            &skill_title,
            &note.project,
            &scene,
            &skill_before,
            skill_md_text,
            &skill_trigger,
            (!linked_clue_ids.is_empty()).then_some(linked_clue_ids.as_slice()),
            (!parsed.summary_points.is_empty()).then_some(parsed.summary_points.as_slice()),
        )?;
        record_fingerprint();
        return Ok(SelfHealResult {
            proposal_id: proposal.id,
            title: proposal.title,
            project: proposal.project,
            engine_used,
            switched_from,
            action: "promote_skill".to_string(),
            summary: scene,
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
            ..Default::default()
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
            switched_from,
            action: "delete_proposed".to_string(),
            summary: scene,
        });
    }

    if matches!(
        heal_kind,
        "stale_anchor"
            | "repo_or_skill_dup"
            | "bloat_compact"
            | "recurrence"
            | "global_scope_audit"
            | "low_read_rescue"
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
            ..Default::default()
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
            switched_from,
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
            "global_scope_audit" => "调整通用笔记作用域边界".to_string(),
            "low_read_rescue" => "高曝光零点阅笔记触发词救治".to_string(),
            _ => "RSI 同类踩坑复发强化修订".to_string(),
        }
    } else {
        parsed.scene.trim().to_string()
    };

    let target_project_clean = parsed.target_project.trim();
    let target_project_opt = if !target_project_clean.is_empty() && target_project_clean != note.project {
        Some(target_project_clean.to_string())
    } else {
        None
    };
    if decision == "re_route" && target_project_opt.is_none() {
        return Err("re_route 必须指定不同于原项目的 target_project".to_string());
    }

    let mut split_note_opt = if decision == "split_scope" {
        let sp = parsed
            .split_note
            .as_ref()
            .ok_or_else(|| "split_scope 缺少 split_note 载荷".to_string())?;
        if sp.project.trim().is_empty() || sp.content.trim().is_empty() {
            return Err("split_scope 的 split_note.project 与 content 均不能为空".to_string());
        }
        Some(SplitNotePayload {
            project: sp.project.trim().to_string(),
            title: sp.title.trim().to_string(),
            trigger_hint: sp.trigger_hint.trim().to_string(),
            content: sp.content.trim().to_string(),
        })
    } else {
        parsed.split_note.as_ref().and_then(|sp| {
            if !sp.project.trim().is_empty() && !sp.content.trim().is_empty() {
                Some(SplitNotePayload {
                    project: sp.project.trim().to_string(),
                    title: sp.title.trim().to_string(),
                    trigger_hint: sp.trigger_hint.trim().to_string(),
                    content: sp.content.trim().to_string(),
                })
            } else {
                None
            }
        })
    };

    let raw_before = parsed.before_text.trim();
    let raw_after = parsed.after_text.trim();
    let after_text = if raw_after.is_empty()
        && (target_project_opt.is_some()
            || parsed.pinned.is_some()
            || (heal_kind == "low_read_rescue" && !parsed.trigger_hint.trim().is_empty()))
    {
        note.content.clone()
    } else {
        raw_after.to_string()
    };
    if after_text.is_empty() {
        return Err("AI 引擎未生成有效修订内容，请重试".to_string());
    }
    let (mut before_text, mut after_text) = normalize_whole_note_merge_fields(
        &store,
        "修正",
        &note.id,
        raw_before,
        &after_text,
    );

    let effective_pinned = if heal_kind == "bloat_compact" && note.pinned {
        Some(true)
    } else {
        parsed.pinned
    };
    let _ = auto_compress_note_drafts(
        &store,
        preferred_engine,
        &title,
        "修正",
        &note.id,
        effective_pinned,
        &mut before_text,
        &mut after_text,
        &mut split_note_opt,
        None,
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
        target_pinned: parsed.pinned,
        target_project: target_project_opt.clone(),
        split_note: split_note_opt.clone(),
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
                ..Default::default()
            };
            let _ = match store.submit_change(make_sec_clean(false)) {
                Ok(res) => Ok(res),
                Err(_) => store.submit_change(make_sec_clean(true)),
            };
        }
    }

    record_fingerprint();

    let result_action = match decision.as_str() {
        "re_route" => "re_routed",
        "split_scope" => "split_scope",
        _ => "updated",
    };

    Ok(SelfHealResult {
        proposal_id: submit_res.proposal.id,
        title: submit_res.proposal.title,
        project: note.project,
        engine_used,
        switched_from,
        action: result_action.to_string(),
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
    source_ref: &str,
    matched_doc: &str,
) -> String {
    format!(
        "dupsrc:{}:{}:{}",
        note_id.trim(),
        fnv1a_64_hex(source_ref.trim()),
        fnv1a_64_hex(matched_doc.trim())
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

pub fn build_global_scope_fingerprint(note_id: &str, version: u32) -> String {
    format!("global_scope:{}:v{}", note_id.trim(), version)
}

pub fn build_low_read_rescue_fingerprint(note_id: &str) -> String {
    format!("trigger_rescue:{}", note_id.trim())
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
    apply_no_window(&mut cmd);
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
    pub auto_rolled_back_count: usize,
    pub verified_count: usize,
    pub engine_used: String,
    pub switched_from: Option<String>,
    pub context_hints: Vec<String>,
    pub step_items: Vec<RunStepItem>,
}

#[derive(Debug, Clone, Default)]
pub struct ObservationAuditPassResult {
    pub verified_count: usize,
    pub rolled_back_count: usize,
    pub refined_count: usize,
    pub ignored_count: usize,
    pub engine_used: String,
    pub switched_from: Option<String>,
    pub context_hints: Vec<String>,
    pub step_items: Vec<RunStepItem>,
}

#[derive(Debug, Deserialize)]
struct RawObservationAuditOutput {
    #[serde(default)]
    verdict: String,
    #[serde(default, alias = "clueDisposition")]
    clue_disposition: String,
    #[serde(default)]
    reason: String,
}

fn observation_audit_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["verdict", "clue_disposition", "reason"],
        "properties": {
            "verdict": {
                "type": "string",
                "enum": ["rollback", "refine", "unrelated"]
            },
            "clue_disposition": {
                "type": "string",
                "enum": ["re_curate", "resolved_by_rollback"]
            },
            "reason": { "type": "string" }
        }
    })
}

fn is_valid_observation_audit_output(parsed: &RawObservationAuditOutput) -> bool {
    matches!(
        parsed.verdict.trim().to_ascii_lowercase().as_str(),
        "rollback" | "refine" | "unrelated"
    )
}

fn parse_observation_audit_output(raw: &str) -> Result<RawObservationAuditOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawObservationAuditOutput>(trimmed) {
        if is_valid_observation_audit_output(&parsed) {
            return Ok(parsed);
        }
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_observation_audit_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_observation_audit_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的观察期复核裁决 JSON".to_string())
}

fn build_observation_audit_prompt(cand: &crate::models::ObservationRegressionCandidate) -> String {
    let prop = &cand.proposal;
    let clue = &cand.suspect_clue;
    let target_desc = if prop.target_type == "skill" {
        format!("工作流 Skill `{}`", prop.target_skill_slug)
    } else {
        format!("笔记 `{}`（项目 `{}`）", prop.target_note_id, prop.project)
    };
    let mut meta_notes = Vec::new();
    if let Some(pinned) = prop.target_pinned {
        meta_notes.push(format!("target_pinned={pinned}"));
    }
    if !prop.target_project.trim().is_empty() {
        meta_notes.push(format!("target_project={}", prop.target_project.trim()));
    }
    if !prop.split_target_project.trim().is_empty() {
        meta_notes.push(format!(
            "split_target_project={} ({})",
            prop.split_target_project.trim(),
            prop.split_target_title.trim()
        ));
    }
    let meta_line = if meta_notes.is_empty() {
        "无".to_string()
    } else {
        meta_notes.join(" · ")
    };

    let mut prompt = format!(
        "{INTERNAL_RUN_MARKER}\n你是 Sevo 自主进化观察期复核裁决员。某项自动生效变更处于改后观察期内，后续编程会话出现了新的负反馈候选线索。请严格判断该新问题是否由本次自动变更直接引入，并仅输出严格 JSON。\n\n\
        ## 裁决准则\n\
        1. `verdict = \"rollback\"`：若正是该次自动变更引入了死板规则、副作用、错误结论或作用域污染，直接导致了新线索中的踩坑或用户纠偏，请果断回退。\n\
           - `clue_disposition = \"resolved_by_rollback\"`：仅回退本次自动变更即可彻底消除问题，无需再针对该线索重新提炼提案。\n\
           - `clue_disposition = \"re_curate\"`：回退本次错误变更后，新线索中还包含需要基于原干净基线重新提炼的新边界或正确规范。\n\
        2. `verdict = \"refine\"`：若本次自动变更本身方向正确值得保留，新线索只是需要在此基础上进一步补充边界或升格为 Skill（`clue_disposition` 填 `\"re_curate\"`）。\n\
        3. `verdict = \"unrelated\"`：若该变更只是碰巧作为置顶笔记同场出现，与新线索毫无因果关系（`clue_disposition` 填 `\"re_curate\"`）。\n\
        4. `reason` 字段请用简明平实的中文一句话说明原因（不超过 50 字），严禁输出任何全角括号。\n\n\
        ## 待复核自动变更\n\
        - 提案 ID：`{}`\n\
        - 类型：`{}` · 目标：{target_desc}\n\
        - 标题：{}\n\
        - 生效时间：{}\n\
        - 附加元数据变化：{meta_line}\n\
        - 原触发依据：{}\n\
        ### 变更前原文（节选）\n```markdown\n{}\n```\n\
        ### 变更后内容（节选）\n```markdown\n{}\n```\n\n\
        ## 改后负反馈候选线索\n\
        - 线索 ID：`{}`\n\
        - 接触层级：`{}`\n\
        - 信号类型：`{}` · 所属项目：`{}`\n\
        - 标题：{}\n\
        - 摘要：{}\n\
        - 锚点：{}\n",
        prop.id,
        prop.kind,
        prop.title,
        prop.applied_at,
        prop.source_context,
        truncate_chars(&prop.before_text, 1200),
        truncate_chars(&prop.after_text, 1400),
        clue.id,
        cand.contact_tier,
        clue.signal_kind,
        clue.project,
        clue.title,
        clue.summary,
        rsi::clean_clue_anchors(&clue.anchors).join(", "),
    );
    if !clue.snippet.trim().is_empty() {
        prompt.push_str(&format!(
            "- 现场片段：\n```\n{}\n```\n",
            truncate_chars(&clue.snippet, 800)
        ));
    }
    prompt.push_str(
        "\n## 输出要求\n返回严格 JSON：`{\"verdict\":\"rollback|refine|unrelated\",\"clue_disposition\":\"re_curate|resolved_by_rollback\",\"reason\":\"不超过50字的简明中文原因，不含全角括号\"}`\n",
    );
    prompt
}

fn run_observation_audit_pass_with_store(
    data_dir: &Path,
    store: &SevoStore,
    max_audits: usize,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<ObservationAuditPassResult, String> {
    let mut out = ObservationAuditPassResult::default();
    let (refresh_summary, candidates) = store.refresh_proposal_observations()?;
    out.verified_count = refresh_summary.verified_count;
    out.step_items.extend(refresh_summary.verified_items);
    if refresh_summary.active_observing_count > 0 || refresh_summary.verified_count > 0 {
        out.context_hints.push(format!(
            "观察中 {} 项 · 达标通过 {} 项",
            refresh_summary.active_observing_count, refresh_summary.verified_count
        ));
    }

    if candidates.is_empty() || max_audits == 0 || cancel_requested(&cancel) {
        return Ok(out);
    }

    out.context_hints
        .push(format!("复核 {} 条改后负反馈候选", candidates.len()));

    if resolve_slot_chain(store, SlotRole::Quality, None).is_ok() {
        let _guard = SingleFlightGuard::acquire_labeled("复核近期自动变更")?;
        let schema = observation_audit_schema();
        let schema_pretty = serde_json::to_string_pretty(&schema)
            .map_err(|e| format!("序列化观察复核 Schema 失败: {e}"))?;
        let schema_compact = serde_json::to_string(&schema)
            .map_err(|e| format!("序列化观察复核紧凑 Schema 失败: {e}"))?;

        let temp_dir = data_dir
            .join("temp")
            .join(format!("obs-audit-{}", Local::now().timestamp_millis()));
        fs::create_dir_all(&temp_dir).map_err(|e| format!("创建观察复核临时目录失败: {e}"))?;
        let _temp_guard = TempDirGuard {
            path: temp_dir.clone(),
        };
        let schema_path = temp_dir.join("observation_audit_schema.json");
        fs::write(&schema_path, &schema_pretty)
            .map_err(|e| format!("写入观察复核 Schema 文件失败: {e}"))?;

        let mut rolled_back_proposals: HashSet<String> = HashSet::new();
        let mut audited = 0usize;

        for cand in candidates {
            if audited >= max_audits || cancel_requested(&cancel) {
                break;
            }
            if rolled_back_proposals.contains(&cand.proposal.id) {
                continue;
            }

            let prompt = build_observation_audit_prompt(&cand);
            let inv_out = match invoke_with_fallback(
                data_dir,
                store,
                SlotRole::Quality,
                None,
                &temp_dir,
                &schema_path,
                &schema_compact,
                &prompt,
                None,
                cancel.clone(),
            ) {
                Ok(res) => res,
                Err(err) => {
                    if audited == 0 {
                        return Err(err);
                    }
                    break;
                }
            };
            let chosen_engine = inv_out.engine_used;
            out.engine_used = inv_out.engine_display;
            if inv_out.switched_from.is_some() {
                out.switched_from = inv_out.switched_from;
            }
            let raw_stdout = inv_out.raw_stdout;
            let raw_stderr = inv_out.raw_stderr;

            let parsed = match parse_observation_audit_output(&raw_stdout) {
                Ok(p) => p,
                Err(err) => {
                    save_editor_error_log(
                        data_dir,
                        &chosen_engine.id,
                        &format!(
                            "OBS-AUDIT ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"
                        ),
                    );
                    if audited == 0 {
                        return Err(err);
                    }
                    break;
                }
            };
            audited += 1;

            let verdict = parsed.verdict.trim().to_ascii_lowercase();
            let reason_clean = parsed.reason.trim().to_string();
            match verdict.as_str() {
                "rollback" => {
                    let disposition = if parsed
                        .clue_disposition
                        .trim()
                        .eq_ignore_ascii_case("resolved_by_rollback")
                    {
                        "resolved_by_rollback"
                    } else {
                        "re_curate"
                    };
                    let reason = if reason_clean.is_empty() {
                        "自动变更引发改后负反馈，已自动回退"
                    } else {
                        reason_clean.as_str()
                    };
                    if store
                        .auto_rollback_proposal(
                            &cand.proposal.id,
                            reason,
                            Some((&cand.suspect_clue.id, disposition)),
                        )
                        .is_ok()
                    {
                        rolled_back_proposals.insert(cand.proposal.id.clone());
                        out.rolled_back_count += 1;
                        out.step_items.push(RunStepItem {
                            action: "自动回退".to_string(),
                            tone: "warn".to_string(),
                            title: cand.proposal.title.clone(),
                            detail: reason.to_string(),
                            project: cand.proposal.project.clone(),
                        });
                    }
                }
                "refine" => {
                    let pair_key = format!("obs_refine:{}:{}", cand.proposal.id, cand.suspect_clue.id);
                    let _ = store.record_dismissed_rsi_pair(&pair_key);
                    out.refined_count += 1;
                    out.step_items.push(RunStepItem {
                        action: "待修订".to_string(),
                        tone: "info".to_string(),
                        title: cand.proposal.title.clone(),
                        detail: if reason_clean.is_empty() {
                            "变更方向正确，后续将在基础上继续补充边界".to_string()
                        } else {
                            reason_clean
                        },
                        project: cand.proposal.project.clone(),
                    });
                }
                _ => {
                    let pair_key = format!("obs_ignore:{}:{}", cand.proposal.id, cand.suspect_clue.id);
                    let _ = store.record_dismissed_rsi_pair(&pair_key);
                    out.ignored_count += 1;
                    out.step_items.push(RunStepItem {
                        action: "无关".to_string(),
                        tone: "neutral".to_string(),
                        title: cand.proposal.title.clone(),
                        detail: if reason_clean.is_empty() {
                            "复核判定与近期变更无因果关系".to_string()
                        } else {
                            reason_clean
                        },
                        project: cand.proposal.project.clone(),
                    });
                }
            }
        }
    } else {
        // 无可用高质量模型时的确定性熔断兜底（仅限显式目标复发条件 A + post_hit_recurrence 在 >=2 个不同会话中命中）
        let mut by_proposal: HashMap<String, (HashSet<String>, Option<String>, String, String)> =
            HashMap::new();
        for cand in &candidates {
            if cand.contact_tier != "post_hit_recurrence" || cand.proposal.target_type != "note" {
                continue;
            }
            let target_note = cand.proposal.target_note_id.trim();
            if target_note.is_empty() {
                continue;
            }
            let cond_a_explicit = cand.suspect_clue.related_note_id.trim() == target_note
                || store.has_recurrence_diagnostic(&cand.suspect_clue.id, target_note);
            if !cond_a_explicit {
                continue;
            }
            let session_key = cand
                .suspect_clue
                .canonical_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&cand.suspect_clue.id)
                .to_string();
            let entry = by_proposal
                .entry(cand.proposal.id.clone())
                .or_insert_with(|| {
                    (
                        HashSet::new(),
                        None,
                        cand.proposal.title.clone(),
                        cand.proposal.project.clone(),
                    )
                });
            entry.0.insert(session_key);
            entry.1 = Some(cand.suspect_clue.id.clone());
        }

        for (proposal_id, (sessions, latest_clue_id, prop_title, prop_project)) in by_proposal {
            if out.rolled_back_count >= max_audits || cancel_requested(&cancel) {
                break;
            }
            if sessions.len() >= 2 {
                if let Some(ref cid) = latest_clue_id {
                    let reason = "生效后连续多场会话触发同类踩坑，已自动回退";
                    if store
                        .auto_rollback_proposal(
                            &proposal_id,
                            reason,
                            Some((cid.as_str(), "re_curate")),
                        )
                        .is_ok()
                    {
                        out.rolled_back_count += 1;
                        out.step_items.push(RunStepItem {
                            action: "自动回退".to_string(),
                            tone: "warn".to_string(),
                            title: prop_title,
                            detail: reason.to_string(),
                            project: prop_project,
                        });
                    }
                }
            }
        }
    }

    if out.rolled_back_count > 0 {
        let _ = store.refresh_rsi_diagnostics();
    } else if out.refined_count > 0 || out.ignored_count > 0 {
        if let Ok((after_refresh, _)) = store.refresh_proposal_observations() {
            out.verified_count += after_refresh.verified_count;
            out.step_items.extend(after_refresh.verified_items);
        }
    }

    Ok(out)
}

pub fn run_observation_audit_pass(
    data_dir: PathBuf,
    max_audits: usize,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<ObservationAuditPassResult, String> {
    let store = SevoStore::open(data_dir.clone())?;
    run_observation_audit_pass_with_store(&data_dir, &store, max_audits, cancel)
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

    let mut obs_rolled_back = 0usize;
    let mut obs_verified = 0usize;
    let mut obs_engine_used = String::new();
    let mut obs_switched_from = None;
    let mut obs_step_items: Vec<RunStepItem> = Vec::new();
    if let Ok(audit_res) =
        run_observation_audit_pass_with_store(&data_dir, &store, max_items.max(4), cancel.clone())
    {
        obs_rolled_back = audit_res.rolled_back_count;
        obs_verified = audit_res.verified_count;
        obs_engine_used = audit_res.engine_used;
        obs_switched_from = audit_res.switched_from;
        obs_step_items = audit_res.step_items;
    }

    let has_quality_engine = resolve_quality_engine(&store, None).is_ok();
    if !has_quality_engine && settings.mode != "autonomous" {
        return Ok(AutoSelfHealPassResult {
            auto_rolled_back_count: obs_rolled_back,
            verified_count: obs_verified,
            engine_used: obs_engine_used,
            switched_from: obs_switched_from,
            step_items: obs_step_items,
            ..Default::default()
        });
    }
    let initial_pending = store
        .list_proposals()?
        .into_iter()
        .filter(|p| p.status == "pending")
        .count();
    if initial_pending >= settings.max_pending_proposals as usize {
        return Ok(AutoSelfHealPassResult {
            auto_rolled_back_count: obs_rolled_back,
            verified_count: obs_verified,
            engine_used: obs_engine_used,
            switched_from: obs_switched_from,
            step_items: obs_step_items,
            ..Default::default()
        });
    }

    let report = store.refresh_rsi_diagnostics()?;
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

        // Priority 2b: 仅在主分支干净时，用 git log -S 核实消亡的代码符号作为候选（绝不误报未证实符号）
        if let Ok(all_personal) = store.search_notes(None, Some("personal"), None) {
            let pending_note_ids = load_pending_note_ids(&store);
            let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();
            let mut project_corpus_cache: HashMap<String, Option<rsi::RepoSourceCorpus>> =
                HashMap::new();
            let mut project_identities_cache: HashMap<String, HashSet<String>> = HashMap::new();
            for summary in all_personal {
                if summary.scope != "personal"
                    || summary.pinned
                    || seen_note_ids.contains(&summary.id)
                    || pending_note_ids.contains(&summary.id)
                    || dismissed_pairs
                        .contains(&format!("stale_anchor:{}", summary.id.to_ascii_lowercase()))
                {
                    continue;
                }
                let Some(dirs) = project_dirs.get(&summary.project) else {
                    continue;
                };
                if dirs.is_empty() {
                    continue;
                }
                let repo_ok = *project_clean_cache
                    .entry(summary.project.clone())
                    .or_insert_with(|| {
                        is_repo_clean_and_settled_on_default_branch(dirs, min_repo_idle_secs)
                    });
                if !repo_ok {
                    continue;
                }
                let corpus_opt = project_corpus_cache
                    .entry(summary.project.clone())
                    .or_insert_with(|| Some(rsi::RepoSourceCorpus::from_repo_dirs(dirs)));
                let Some(corpus) = corpus_opt.as_ref() else {
                    continue;
                };
                let Ok(detail) = store.read_note(&summary.id) else {
                    continue;
                };
                let repo_identities = project_identities_cache
                    .entry(summary.project.clone())
                    .or_insert_with(|| {
                        store
                            .list_project_identities_for_projects(std::slice::from_ref(
                                &summary.project,
                            ))
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|id| {
                                let clean = id.repo_identity.trim();
                                (!clean.is_empty()).then(|| clean.to_ascii_lowercase())
                            })
                            .collect()
                    });
                if crate::store::is_note_multi_repo_scoped(
                    &detail.project,
                    dirs,
                    repo_identities,
                    &detail.title,
                    &detail.content,
                ) {
                    continue;
                }
                let missing_syms = rsi::find_missing_code_symbols_with_corpus(
                    &detail.title,
                    &detail.content,
                    corpus,
                );
                let git_verified_syms: Vec<String> = missing_syms
                    .into_iter()
                    .filter(|sym| {
                        let raw_sym = sym.strip_prefix("symbol:").unwrap_or(sym);
                        dirs.iter()
                            .any(|d| run_git_log_for_symbol(Path::new(d), raw_sym).is_some())
                    })
                    .collect();
                if git_verified_syms.is_empty() {
                    continue;
                }
                let fp = build_stale_anchor_fingerprint(&detail.id, &git_verified_syms);
                if store.has_auto_heal_fingerprint(&fp) {
                    continue;
                }
                seen_note_ids.insert(detail.id.clone());
                candidates.push(AutoHealCandidate::Note {
                    fp,
                    kind: "stale_anchor".to_string(),
                    note_id: detail.id,
                    clue_id: None,
                });
            }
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

        // Priority 3b: [通用] 作用域污染探针（含置顶与非置顶）
        for gcand in find_contaminated_global_note_candidates(&store) {
            if seen_note_ids.contains(&gcand.note_id) {
                continue;
            }
            let fp = build_global_scope_fingerprint(&gcand.note_id, gcand.note_version);
            if store.has_auto_heal_fingerprint(&fp) {
                continue;
            }
            seen_note_ids.insert(gcand.note_id.clone());
            candidates.push(AutoHealCandidate::Note {
                fp,
                kind: "global_scope_audit".to_string(),
                note_id: gcand.note_id,
                clue_id: None,
            });
        }

        // Priority 4: 与仓库 AGENTS.md / CLAUDE.md 或本机已托管 Skill 重复的非置顶笔记
        for dup in find_repo_doc_or_skill_duplicate_candidates(&store, &project_dirs) {
            if seen_note_ids.contains(&dup.note_id) {
                continue;
            }
            let fp = build_repo_or_skill_dup_fingerprint(
                &dup.note_id,
                &dup.source_ref,
                &dup.matched_doc,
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

        // Priority 6: 超长臃肿笔记（置顶 > 420 字 / 非置顶 > 750 字）自动脱水瘦身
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

        // Priority 7: 高曝光零点阅笔记触发词救治（单轮最多 2 篇；每篇仅自动救治一次，满 25 场未救治者优先救治而非直接删除）
        if let Ok(rescue_cands) = store.list_low_read_rescue_candidates(8) {
            let mut rescue_queued = 0usize;
            for item in rescue_cands {
                if rescue_queued >= 2 {
                    break;
                }
                let note_key = item.note_id.trim();
                if note_key.is_empty() || seen_note_ids.contains(note_key) {
                    continue;
                }
                let fp = build_low_read_rescue_fingerprint(&item.note_id);
                if store.has_auto_heal_fingerprint(&fp) {
                    continue;
                }
                seen_note_ids.insert(note_key.to_string());
                candidates.push(AutoHealCandidate::Note {
                    fp,
                    kind: "low_read_rescue".to_string(),
                    note_id: item.note_id,
                    clue_id: None,
                });
                rescue_queued += 1;
            }
        }
    }

    let mut self_heal_hints: Vec<String> = Vec::new();
    let mut diag_parts: Vec<String> = Vec::new();
    if !report.recurring_pitfalls.is_empty() {
        diag_parts.push(format!("{} 项复发", report.recurring_pitfalls.len()));
    }
    if !report.stale_anchors.is_empty() {
        diag_parts.push(format!("{} 项失效锚点", report.stale_anchors.len()));
    }
    if report.funnel.low_read_rescue_count > 0 {
        diag_parts.push(format!("{} 项待优化触发词", report.funnel.low_read_rescue_count));
    }
    if !report.dormant_notes.is_empty() {
        diag_parts.push(format!("{} 项沉睡笔记", report.dormant_notes.len()));
    }
    if !report.skill_issues.is_empty() {
        diag_parts.push(format!("{} 项 Skill 问题", report.skill_issues.len()));
    }
    if !diag_parts.is_empty() {
        self_heal_hints.push(format!("健康诊断：{}", diag_parts.join(" · ")));
    }
    if !candidates.is_empty() {
        self_heal_hints.push(format!("命中 {} 项可自愈候选", candidates.len()));
    }

    let mut out = AutoSelfHealPassResult {
        auto_rolled_back_count: obs_rolled_back,
        verified_count: obs_verified,
        engine_used: obs_engine_used,
        switched_from: obs_switched_from,
        context_hints: self_heal_hints,
        step_items: obs_step_items,
        ..Default::default()
    };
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

        let (fp, cand_kind, res) = match cand {
            AutoHealCandidate::Note {
                fp,
                kind,
                note_id,
                clue_id,
            } => {
                let res = self_heal_rsi_note(
                    data_dir.clone(),
                    &kind,
                    &note_id,
                    clue_id.as_deref(),
                    None,
                );
                (fp, kind, res)
            }
            AutoHealCandidate::Skill {
                fp,
                slug,
                issue_kind,
                clue_id,
                overlap_slug,
            } => {
                let res = self_heal_rsi_skill(
                    data_dir.clone(),
                    &slug,
                    &issue_kind,
                    clue_id.as_deref(),
                    overlap_slug.as_deref(),
                    None,
                );
                (fp, format!("skill:{issue_kind}"), res)
            }
        };

        match res {
            Ok(heal_res) => {
                store.record_auto_heal_fingerprint(&fp);
                if !heal_res.engine_used.is_empty() {
                    out.engine_used = heal_res.engine_used;
                }
                if heal_res.switched_from.is_some() {
                    out.switched_from = heal_res.switched_from;
                }
                if heal_res.action == "still_valid" {
                    out.silent_resolved_count += 1;
                    out.step_items.push(RunStepItem {
                        action: "静默消警".to_string(),
                        tone: "good".to_string(),
                        title: heal_res.title,
                        detail: if heal_res.summary.trim().is_empty() {
                            "经核查内容依然有效，已静默消除告警".to_string()
                        } else {
                            heal_res.summary
                        },
                        project: heal_res.project,
                    });
                } else if !heal_res.proposal_id.is_empty() {
                    out.proposals_created += 1;
                    let (act, tone) = if cand_kind == "bloat_compact" {
                        ("精简压缩", "good")
                    } else if cand_kind == "low_read_rescue" {
                        if heal_res.action == "delete_proposed" {
                            ("清理笔记", "warn")
                        } else if heal_res.action == "re_routed" {
                            ("迁移项目", "info")
                        } else {
                            ("优化触发词", "good")
                        }
                    } else if cand_kind == "duplicate_merge" {
                        ("合并更新", "good")
                    } else if cand_kind.starts_with("skill:") || heal_res.action == "promote_skill" {
                        ("升级 Skill", "info")
                    } else if heal_res.action == "delete_proposed" {
                        ("清理笔记", "warn")
                    } else if heal_res.action == "re_routed" {
                        ("迁移项目", "info")
                    } else if heal_res.action == "split_scope" {
                        ("拆分笔记", "info")
                    } else {
                        ("合并更新", "good")
                    };
                    out.step_items.push(RunStepItem {
                        action: act.to_string(),
                        tone: tone.to_string(),
                        title: heal_res.title,
                        detail: heal_res.summary,
                        project: heal_res.project,
                    });
                }
                processed += 1;
            }
            Err(err) => {
                eprintln!("[sevo-auto-heal] 跳过/中止后台自愈：{err}");
                break;
            }
        }
    }

    // Priority 8: 自主演进模式下，对满足曝光阈值且零命中的沉睡笔记生成清理提案（每次最多 2 篇；若有高质量模型则先确保给过一次触发词救治机会）
    if settings.mode == "autonomous" && !cancel_requested(&cancel) {
        let dismissed_pairs = store.list_dismissed_rsi_pairs_pub();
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
            let rescue_fp = build_low_read_rescue_fingerprint(note_key);
            if has_quality_engine
                && !store.has_auto_heal_fingerprint(&rescue_fp)
                && !dismissed_pairs
                    .contains(&format!("low_read_rescue:{}", note_key.to_ascii_lowercase()))
            {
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
                ..Default::default()
            };
            let submit_res = match store.submit_change(make_input(false)) {
                Ok(res) => Ok(res),
                Err(_) => store.submit_change(make_input(true)),
            };
            if submit_res.is_ok() {
                store.record_auto_heal_fingerprint(&fp);
                out.proposals_created += 1;
                dormant_created += 1;
                out.step_items.push(RunStepItem {
                    action: "清理笔记".to_string(),
                    tone: "warn".to_string(),
                    title: item.title.clone(),
                    detail: scene,
                    project: note.project.clone(),
                });
            }
        }
    }

    if out.proposals_created > 0 || out.silent_resolved_count > 0 {
        let _ = store.refresh_rsi_diagnostics();
    }

    Ok(out)
}
