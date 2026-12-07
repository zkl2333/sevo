use std::collections::HashMap;
use std::fs::{self};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use serde_json::{json, Value};

use crate::models::{
    ProjectMappingRecord, ScanSourceStat,
    SourceCursor,
};
use crate::store::{
    normalize_dir_path, truncate_chars, SevoStore,
};
use super::*;
use super::memory_diff::{
    first_h1_heading, has_sevo_managed_marker, is_blacklisted_dir_name, parse_codex_memory_md,
    process_memory_items, resolve_rule_file_safely, should_skip_file_fast_path,
    should_skip_same_file_sha, CrossSourceDedup, MemoryCursorExtra, MemoryItemCandidate,
};
use super::sessions_ide::is_zcode_ephemeral_workspace;
use super::signal_extract::{
    extract_anchors_from_texts, file_mtime_and_size, first_meaningful_line, open_sqlite_readonly,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_markdown_topic_card_file(
    store: &SevoStore,
    source: &str,
    path: &Path,
    display_label: &str,
    project: &str,
    project_path: Option<&str>,
    signal_kind: &'static str,
    title_prefix: &str,
    updated_title_prefix: &str,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    if let Some(parent) = path.parent() {
        if has_sevo_managed_marker(parent) {
            return;
        }
    }
    let Some(canonical) = resolve_rule_file_safely(path) else {
        return;
    };
    let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) else {
        return;
    };
    let locator = normalize_dir_path(&canonical.to_string_lossy());
    let prev_cursor = store.get_source_cursor(source, &locator).ok().flatten();
    let prev_extra: MemoryCursorExtra = prev_cursor
        .as_ref()
        .and_then(|c| serde_json::from_str(&c.extra_json).ok())
        .unwrap_or_default();

    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;
    let should_backfill_cold =
        allow_zero_backfill && prev_extra.cold_skipped && mtime_ms >= cutoff_ms;

    if !should_backfill_cold
        && should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms)
    {
        return;
    }

    if prev_cursor.is_none() && mtime_ms < cutoff_ms {
        let cold_extra = MemoryCursorExtra {
            schema_version: 1,
            cold_skipped: true,
            ..Default::default()
        };
        let _ = store.upsert_source_cursor(&SourceCursor {
            source: source.to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: 0,
            extra_json: serde_json::to_string(&cold_extra)
                .unwrap_or_else(|_| r#"{"coldSkipped":true}"#.to_string()),
            updated_at: String::new(),
        });
        return;
    }

    if *remaining_budget == 0 {
        return;
    }

    let Ok(raw) = fs::read_to_string(&canonical) else {
        return;
    };
    if is_pointer_only_markdown(&raw) || contains_managed_or_internal_marker(&raw) {
        return;
    }

    let file_sha256 = sha256_hex(raw.as_bytes());
    if !should_backfill_cold
        && should_skip_same_file_sha(store, prev_cursor.as_ref(), &file_sha256, mtime_ms, size, 0)
    {
        return;
    }

    stat.scanned_files += 1;
    let (meta, body_str) = strip_yaml_frontmatter(&raw);
    let norm_body = normalize_section_text(body_str);
    let card_body = if norm_body.chars().count() > 3200 {
        truncate_chars(&norm_body, 3199)
    } else {
        norm_body
    };

    let mut summary_ctx_parts = Vec::new();
    if let Some(ref desc) = meta.description {
        summary_ctx_parts.push(desc.clone());
    }
    if let Some(ref globs) = meta.globs {
        summary_ctx_parts.push(format!("范围: {globs}"));
    }
    let file_ctx = if summary_ctx_parts.is_empty() {
        None
    } else {
        Some(summary_ctx_parts.join(" · "))
    };

    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("记忆卡");
    let card_title = meta
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| meta.title.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map(String::from)
        .or_else(|| first_h1_heading(&card_body))
        .unwrap_or_else(|| file_stem.to_string());

    let mut anchors = vec![display_label.to_string()];
    for tok in extract_anchors_from_texts(&[&card_title, &card_body]) {
        if anchors.len() >= 8 {
            break;
        }
        if !anchors.iter().any(|a| a == &tok) {
            anchors.push(tok);
        }
    }

    let short_title = truncate_chars(&card_title, 42);
    let canonical_id = format!("topic_card:{}", display_label.to_ascii_lowercase());
    let section_dedup_key = format!("{locator}::{canonical_id}");
    let base_anchors = vec![display_label.to_string()];
    let candidate = MemoryItemCandidate {
        canonical_id,
        section_dedup_key,
        heading_path: card_title.clone(),
        project_path: project_path.map(String::from),
        project: project.to_string(),
        signal_kind,
        title: format!("{title_prefix}：{short_title}"),
        updated_title: format!("{updated_title_prefix}：{short_title}"),
        summary_context: file_ctx,
        base_anchors,
        anchors,
        body: card_body,
        snippet_header: format!("[来源] {display_label} / {card_title}"),
    };

    stat.added_clues += process_memory_items(
        store,
        source,
        &locator,
        mtime_ms,
        size,
        0,
        &file_sha256,
        prev_cursor.as_ref(),
        vec![candidate],
        now_ms,
        remaining_budget,
        dedup,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_markdown_memory_file(
    store: &SevoStore,
    source: &str,
    path: &Path,
    display_label: &str,
    project: &str,
    project_path: Option<&str>,
    signal_kind: &'static str,
    title_prefix: &str,
    updated_title_prefix: &str,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    if let Some(parent) = path.parent() {
        if has_sevo_managed_marker(parent) {
            return;
        }
    }
    let Some(canonical) = resolve_rule_file_safely(path) else {
        return;
    };
    let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) else {
        return;
    };
    let locator = normalize_dir_path(&canonical.to_string_lossy());
    let prev_cursor = store.get_source_cursor(source, &locator).ok().flatten();

    if should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms) {
        return;
    }

    let Ok(raw) = fs::read_to_string(&canonical) else {
        return;
    };
    if is_pointer_only_markdown(&raw) || contains_managed_or_internal_marker(&raw) {
        return;
    }

    let file_sha256 = sha256_hex(raw.as_bytes());
    if should_skip_same_file_sha(store, prev_cursor.as_ref(), &file_sha256, mtime_ms, size, 0) {
        return;
    }

    stat.scanned_files += 1;
    let (meta, sections) = split_markdown_sections(&raw);
    let mut summary_ctx_parts = Vec::new();
    if let Some(ref desc) = meta.description {
        summary_ctx_parts.push(desc.clone());
    }
    if let Some(ref globs) = meta.globs {
        summary_ctx_parts.push(format!("范围: {globs}"));
    }
    let file_ctx = if summary_ctx_parts.is_empty() {
        None
    } else {
        Some(summary_ctx_parts.join(" · "))
    };

    let candidates: Vec<MemoryItemCandidate> = sections
        .into_iter()
        .map(|sec| {
            let mut anchors = vec![display_label.to_string()];
            for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                if anchors.len() >= 8 {
                    break;
                }
                if !anchors.iter().any(|a| a == &tok) {
                    anchors.push(tok);
                }
            }
            let short_heading = truncate_chars(&sec.heading, 42);
            let section_dedup_key = format!("{locator}::{}", sec.canonical_id);
            MemoryItemCandidate {
                canonical_id: sec.canonical_id,
                section_dedup_key,
                heading_path: sec.heading.clone(),
                project_path: project_path.map(String::from),
                project: project.to_string(),
                signal_kind,
                title: format!("{title_prefix}：{short_heading}"),
                updated_title: format!("{updated_title_prefix}：{short_heading}"),
                summary_context: file_ctx.clone(),
                base_anchors: vec![display_label.to_string()],
                anchors,
                body: sec.body,
                snippet_header: format!("[来源] {display_label} / {}", sec.heading),
            }
        })
        .collect();

    stat.added_clues += process_memory_items(
        store,
        source,
        &locator,
        mtime_ms,
        size,
        0,
        &file_sha256,
        prev_cursor.as_ref(),
        candidates,
        now_ms,
        remaining_budget,
        dedup,
    );
}

fn collect_md_files_under(dir: &Path, max_depth: usize, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() || has_sevo_managed_marker(dir) {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            if max_depth > 0 && !is_blacklisted_dir_name(name) && !has_sevo_managed_marker(&path) {
                collect_md_files_under(&path, max_depth - 1, out);
            }
        } else {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".md") && !lower.contains(".bak") {
                out.push(path);
            }
        }
    }
}

// ==================== 5. Codex Long-Term Memory ====================

pub(super) fn scan_codex_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "codex_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Codex 长期记忆目录".to_string());
        return stat;
    };

    let memory_md = root.join("memories").join("MEMORY.md");
    let agents_md = root.join("AGENTS.md");
    if !memory_md.is_file() && !agents_md.is_file() {
        stat.skipped_reason = Some("未找到 MEMORY.md 或全局 AGENTS.md".to_string());
        return stat;
    }

    // 1. Scan memories/MEMORY.md (aggregated per # Task Group)
    if let Some(canonical) = resolve_rule_file_safely(&memory_md) {
        if let Some((mtime_ms, size)) = file_mtime_and_size(&canonical) {
            let locator = normalize_dir_path(&canonical.to_string_lossy());
            let prev_cursor = store.get_source_cursor("codex_memory", &locator).ok().flatten();
            if !should_skip_file_fast_path(prev_cursor.as_ref(), mtime_ms, size, now_ms) {
                if let Ok(raw) = fs::read_to_string(&canonical) {
                    if !is_pointer_only_markdown(&raw) && !contains_managed_or_internal_marker(&raw) {
                        let file_sha256 = sha256_hex(raw.as_bytes());
                        if !should_skip_same_file_sha(
                            store,
                            prev_cursor.as_ref(),
                            &file_sha256,
                            mtime_ms,
                            size,
                            0,
                        ) {
                            stat.scanned_files += 1;
                            let groups = parse_codex_memory_md(&raw);
                            let candidates: Vec<MemoryItemCandidate> = if !groups.is_empty() {
                                groups
                                    .into_iter()
                                    .map(|g| {
                                        let mut anchors = vec!["~/.codex/memories/MEMORY.md".to_string()];
                                        for tok in extract_anchors_from_texts(&[&g.topic, &g.body]) {
                                            if anchors.len() >= 8 {
                                                break;
                                            }
                                            if !anchors.iter().any(|a| a == &tok) {
                                                anchors.push(tok);
                                            }
                                        }
                                        let project = classify_project_for_store(
                                            store,
                                            mappings,
                                            &anchors,
                                            g.group_cwd.as_deref(),
                                        );
                                        let short_topic = truncate_chars(&g.topic, 42);
                                        let section_dedup_key = format!("{locator}::{}", g.canonical_id);
                                        MemoryItemCandidate {
                                            canonical_id: g.canonical_id,
                                            section_dedup_key,
                                            heading_path: g.heading_path.clone(),
                                            project_path: g.group_cwd.clone(),
                                            project,
                                            signal_kind: "外部记忆",
                                            title: format!("Codex 记忆：{short_topic}"),
                                            updated_title: format!("Codex 记忆更新：{short_topic}"),
                                            summary_context: g.group_cwd.clone(),
                                            base_anchors: vec!["~/.codex/memories/MEMORY.md".to_string()],
                                            anchors,
                                            body: g.body,
                                            snippet_header: format!(
                                                "[来源] Codex MEMORY.md / {}",
                                                g.heading_path
                                            ),
                                        }
                                    })
                                    .collect()
                            } else {
                                let (_, sections) = split_markdown_sections(&raw);
                                sections
                                    .into_iter()
                                    .map(|sec| {
                                        let mut anchors = vec!["~/.codex/memories/MEMORY.md".to_string()];
                                        for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                                            if anchors.len() >= 8 {
                                                break;
                                            }
                                            if !anchors.iter().any(|a| a == &tok) {
                                                anchors.push(tok);
                                            }
                                        }
                                        let short_h = truncate_chars(&sec.heading, 42);
                                        let section_dedup_key = format!("{locator}::{}", sec.canonical_id);
                                        MemoryItemCandidate {
                                            canonical_id: sec.canonical_id,
                                            section_dedup_key,
                                            heading_path: sec.heading.clone(),
                                            project_path: None,
                                            project: "通用".to_string(),
                                            signal_kind: "外部记忆",
                                            title: format!("Codex 记忆：{short_h}"),
                                            updated_title: format!("Codex 记忆更新：{short_h}"),
                                            summary_context: None,
                                            base_anchors: vec!["~/.codex/memories/MEMORY.md".to_string()],
                                            anchors,
                                            body: sec.body,
                                            snippet_header: format!(
                                                "[来源] Codex MEMORY.md / {}",
                                                sec.heading
                                            ),
                                        }
                                    })
                                    .collect()
                            };

                            stat.added_clues += process_memory_items(
                                store,
                                "codex_memory",
                                &locator,
                                mtime_ms,
                                size,
                                0,
                                &file_sha256,
                                prev_cursor.as_ref(),
                                candidates,
                                now_ms,
                                remaining_budget,
                                dedup,
                            );
                        }
                    }
                }
            }
        }
    }

    // 2. Scan global ~/.codex/AGENTS.md
    if agents_md.is_file() {
        scan_markdown_memory_file(
            store,
            "codex_memory",
            &agents_md,
            "~/.codex/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    stat
}

// ==================== 6. TSpace Bot Memory ====================

fn read_tspace_bot_latest_rev(bots_dir: &Path, bot_id: &str) -> i64 {
    let history_path = bots_dir.join(bot_id).join("memory-history.jsonl");
    let Ok(raw) = fs::read_to_string(&history_path) else {
        return 0;
    };
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(rev) = val.get("rev").and_then(|v| v.as_i64()) {
                return rev;
            }
        }
        break;
    }
    0
}

fn extract_tspace_memory_pages(pages_val: &Value) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    match pages_val {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for slug in keys {
                let Some(val) = map.get(slug) else {
                    continue;
                };
                if let Some(s) = val.as_str() {
                    if !s.trim().is_empty() {
                        out.push((slug.clone(), slug.clone(), s.to_string()));
                    }
                } else if let Some(obj) = val.as_object() {
                    let content = obj
                        .get("content")
                        .or_else(|| obj.get("text"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !content.trim().is_empty() {
                        let title = obj
                            .get("title")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(slug)
                            .to_string();
                        out.push((slug.clone(), title, content.to_string()));
                    }
                }
            }
        }
        Value::Array(arr) => {
            for (idx, val) in arr.iter().enumerate() {
                if let Some(obj) = val.as_object() {
                    let content = obj
                        .get("content")
                        .or_else(|| obj.get("text"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if content.trim().is_empty() {
                        continue;
                    }
                    let slug = obj
                        .get("slug")
                        .or_else(|| obj.get("id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                        .unwrap_or_else(|| format!("page-{}", idx + 1));
                    let title = obj
                        .get("title")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&slug)
                        .to_string();
                    out.push((slug, title, content.to_string()));
                }
            }
        }
        _ => {}
    }
    out
}

fn is_transient_tspace_memory_heading(heading: &str) -> bool {
    matches!(heading.trim(), "进行中" | "当前进行中" | "最近的运行")
}

fn resolve_tspace_bot_project(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    existing_projects: &[String],
    anchors: &[String],
    bot_cwd: Option<&str>,
    bot_display_name: Option<&str>,
) -> String {
    let classified = classify_project_for_store(store, mappings, anchors, bot_cwd);
    if bot_cwd.is_some() || classified != "通用" {
        return classified;
    }
    let Some(name) = bot_display_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return classified;
    };
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "助手" | "bot" | "assistant" | "通用") {
        return classified;
    }
    if let Some(existing) = existing_projects
        .iter()
        .find(|p| p.eq_ignore_ascii_case(name))
    {
        return existing.clone();
    }
    if let Some(mapped) = mappings
        .iter()
        .find(|m| m.project.eq_ignore_ascii_case(name))
    {
        return mapped.project.clone();
    }
    name.to_string()
}

pub(super) fn scan_tspace_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "tspace_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 TSpace 本地目录".to_string());
        return stat;
    };
    let bots_dir = root.join("bots");
    let bots_json_path = bots_dir.join("bots.json");
    if !bots_json_path.is_file() {
        stat.skipped_reason = Some("未找到 TSpace bots/bots.json".to_string());
        return stat;
    }

    let Some((bots_mtime, bots_size)) = file_mtime_and_size(&bots_json_path) else {
        return stat;
    };
    let Ok(raw_json) = fs::read_to_string(&bots_json_path) else {
        return stat;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw_json) else {
        stat.skipped_reason = Some("解析 TSpace bots.json 失败".to_string());
        return stat;
    };
    let bots = parsed
        .get("bots")
        .and_then(|v| v.as_array())
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();
    let existing_projects = store.list_projects().unwrap_or_default();

    for bot in bots {
        let Some(bot_id) = bot
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let raw_bot_name = bot
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let bot_name = raw_bot_name.unwrap_or(bot_id);
        let bot_cwd = bot
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);

        let memory_str = bot
            .get("memory")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pages = bot
            .get("memory_pages")
            .map(extract_tspace_memory_pages)
            .unwrap_or_default();

        if memory_str.trim().is_empty() && pages.is_empty() {
            continue;
        }

        let locator = format!("tspace:bot:{bot_id}");
        let latest_rev = read_tspace_bot_latest_rev(&bots_dir, bot_id);
        let prev_cursor = store.get_source_cursor("tspace_memory", &locator).ok().flatten();

        let slice_repr = serde_json::to_string(&json!({
            "memory": memory_str,
            "memory_pages": pages,
        }))
        .unwrap_or_default();
        let slice_sha = sha256_hex(slice_repr.as_bytes());

        if let Some(ref cur) = prev_cursor {
            let prev_extra: MemoryCursorExtra =
                serde_json::from_str(&cur.extra_json).unwrap_or_default();
            let recently_touched = (now_ms - bots_mtime).abs() <= 2_000;
            if !prev_extra.partial
                && !recently_touched
                && bots_mtime <= cur.mtime_ms
                && latest_rev <= cur.last_seq
            {
                continue;
            }
            if should_skip_same_file_sha(
                store,
                Some(cur),
                &slice_sha,
                bots_mtime,
                bots_size,
                latest_rev,
            ) {
                continue;
            }
        }

        stat.scanned_files += 1;
        let mut candidates = Vec::new();

        if !memory_str.trim().is_empty() && !contains_managed_or_internal_marker(memory_str) {
            let (_, sections) = split_markdown_sections(memory_str);
            for sec in sections {
                if is_transient_tspace_memory_heading(&sec.heading) {
                    continue;
                }
                let base_anchors = vec![format!("tspace:bot:{bot_id}"), "bots.json".to_string()];
                let mut anchors = base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let project = resolve_tspace_bot_project(
                    store,
                    mappings,
                    &existing_projects,
                    &anchors,
                    bot_cwd.as_deref(),
                    raw_bot_name,
                );
                let heading_display = format!("{bot_name} · {}", sec.heading);
                let short_h = truncate_chars(&heading_display, 42);
                let canonical_id = format!("memory::{}", sec.canonical_id);
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: heading_display.clone(),
                    project_path: bot_cwd.clone(),
                    project,
                    signal_kind: "外部记忆",
                    title: format!("TSpace 记忆：{short_h}"),
                    updated_title: format!("TSpace 记忆更新：{short_h}"),
                    summary_context: bot_cwd.clone(),
                    base_anchors,
                    anchors,
                    body: sec.body,
                    snippet_header: format!("[来源] TSpace 助手({bot_name}) / {}", sec.heading),
                });
            }
        }

        for (slug, page_title, page_content) in pages {
            if contains_managed_or_internal_marker(&page_content) {
                continue;
            }
            let (_, sections) = split_markdown_sections(&page_content);
            for sec in sections {
                if is_transient_tspace_memory_heading(&sec.heading) {
                    continue;
                }
                let base_anchors = vec![format!("tspace:bot:{bot_id}"), format!("page:{slug}")];
                let mut anchors = base_anchors.clone();
                for tok in extract_anchors_from_texts(&[&page_title, &sec.heading, &sec.body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let project = resolve_tspace_bot_project(
                    store,
                    mappings,
                    &existing_projects,
                    &anchors,
                    bot_cwd.as_deref(),
                    raw_bot_name,
                );
                let heading_display = format!("{bot_name} · {page_title} / {}", sec.heading);
                let short_h = truncate_chars(&heading_display, 42);
                let canonical_id = format!("page::{slug}::{}", sec.canonical_id);
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: heading_display.clone(),
                    project_path: bot_cwd.clone(),
                    project,
                    signal_kind: "外部记忆",
                    title: format!("TSpace 记忆：{short_h}"),
                    updated_title: format!("TSpace 记忆更新：{short_h}"),
                    summary_context: bot_cwd.clone(),
                    base_anchors,
                    anchors,
                    body: sec.body,
                    snippet_header: format!(
                        "[来源] TSpace 助手({bot_name}) 主题页 {page_title} / {}",
                        sec.heading
                    ),
                });
            }
        }

        stat.added_clues += process_memory_items(
            store,
            "tspace_memory",
            &locator,
            bots_mtime,
            bots_size,
            latest_rev,
            &slice_sha,
            prev_cursor.as_ref(),
            candidates,
            now_ms,
            remaining_budget,
            dedup,
        );
    }

    stat
}

// ==================== 7. Claude Code Memory & Rules ====================

fn resolve_claude_project_slug(
    mappings: &[ProjectMappingRecord],
    proj_slug: &str,
) -> String {
    let lower_slug = proj_slug.trim().to_ascii_lowercase();
    if lower_slug.is_empty() {
        return "通用".to_string();
    }
    for m in mappings {
        let norm = normalize_dir_path(&m.dir_path).to_ascii_lowercase();
        let encoded = norm
            .replace(":/", "--")
            .replace('/', "-")
            .replace('\\', "-");
        if encoded == lower_slug || lower_slug.ends_with(&format!("-{}", m.project.to_ascii_lowercase())) {
            return m.project.clone();
        }
    }
    "通用".to_string()
}

pub(super) fn scan_claude_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "claude_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Claude Code 本地目录".to_string());
        return stat;
    };

    let claude_md = root.join("CLAUDE.md");
    let rules_dir = root.join("rules");
    let projects_dir = root.join("projects");
    if !claude_md.is_file() && !rules_dir.is_dir() && !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 CLAUDE.md、rules 或 projects 目录".to_string());
        return stat;
    }

    if claude_md.is_file() {
        scan_markdown_memory_file(
            store,
            "claude_memory",
            &claude_md,
            "~/.claude/CLAUDE.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if rules_dir.is_dir() {
        let mut rule_files = Vec::new();
        collect_md_files_under(&rules_dir, 2, &mut rule_files);
        for file in rule_files {
            let rel = file
                .strip_prefix(root)
                .map(|p| format!("~/.claude/{}", p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|_| file.to_string_lossy().to_string());
            scan_markdown_memory_file(
                store,
                "claude_memory",
                &file,
                &rel,
                "通用",
                None,
                "外部记忆",
                "外部规则",
                "外部规则更新",
                now_ms,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    if projects_dir.is_dir() {
        let window_ms = if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
        let cutoff_ms = now_ms - window_ms;

        let mut topic_cards: Vec<(i64, PathBuf, String, String)> = Vec::new();
        let proj_entries: Vec<PathBuf> = fs::read_dir(&projects_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        for proj_dir in proj_entries {
            if !proj_dir.is_dir() || has_sevo_managed_marker(&proj_dir) {
                continue;
            }
            let mem_dir = proj_dir.join("memory");
            if !mem_dir.is_dir() {
                continue;
            }
            let proj_slug = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let project = resolve_claude_project_slug(mappings, proj_slug);
            let mut mem_files = Vec::new();
            collect_md_files_under(&mem_dir, 2, &mut mem_files);
            for file in mem_files {
                let fname = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
                // MEMORY.md in Claude project memory dir is purely a link index of sibling topic cards
                if fname.eq_ignore_ascii_case("MEMORY.md") {
                    continue;
                }
                let Some(canonical) = resolve_rule_file_safely(&file) else {
                    continue;
                };
                let Some((mtime_ms, _)) = file_mtime_and_size(&canonical) else {
                    continue;
                };
                let rel = file
                    .strip_prefix(root)
                    .map(|p| format!("~/.claude/{}", p.to_string_lossy().replace('\\', "/")))
                    .unwrap_or_else(|_| file.to_string_lossy().to_string());
                topic_cards.push((mtime_ms, file, rel, project.clone()));
            }
        }
        topic_cards.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));

        for (mtime_ms, file, rel, project) in topic_cards {
            if mtime_ms >= cutoff_ms && *remaining_budget == 0 {
                break;
            }
            scan_markdown_topic_card_file(
                store,
                "claude_memory",
                &file,
                &rel,
                &project,
                None,
                "外部记忆",
                "Claude 记忆",
                "Claude 记忆更新",
                now_ms,
                allow_zero_backfill,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    stat
}

// ==================== 8. Gemini / Antigravity Global Rules ====================

pub(super) fn scan_gemini_memory(
    store: &SevoStore,
    _mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "gemini_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Gemini 本地目录".to_string());
        return stat;
    };

    let gemini_md = root.join("GEMINI.md");
    let config_rules_dir = root.join("config").join("rules");
    if !gemini_md.is_file() && !config_rules_dir.is_dir() {
        stat.skipped_reason = Some("未找到 GEMINI.md 或 config/rules 目录".to_string());
        return stat;
    }

    if gemini_md.is_file() {
        scan_markdown_memory_file(
            store,
            "gemini_memory",
            &gemini_md,
            "~/.gemini/GEMINI.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if config_rules_dir.is_dir() {
        let mut rule_files = Vec::new();
        collect_md_files_under(&config_rules_dir, 2, &mut rule_files);
        for file in rule_files {
            let rel = file
                .strip_prefix(root)
                .map(|p| format!("~/.gemini/{}", p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|_| file.to_string_lossy().to_string());
            scan_markdown_memory_file(
                store,
                "gemini_memory",
                &file,
                &rel,
                "通用",
                None,
                "外部记忆",
                "外部规则",
                "外部规则更新",
                now_ms,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    stat
}

// ==================== 9. OpenCode / Pi Global Rules ====================

pub(super) fn scan_opencode_memory(
    store: &SevoStore,
    _mappings: &[ProjectMappingRecord],
    opencode_root: Option<&Path>,
    pi_root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "opencode_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };

    let oc_agents = opencode_root.map(|r| r.join("AGENTS.md")).filter(|p| p.is_file());
    let pi_agents = pi_root
        .map(|r| r.join("agent").join("AGENTS.md"))
        .filter(|p| p.is_file());

    if oc_agents.is_none() && pi_agents.is_none() {
        stat.skipped_reason = Some("未找到 OpenCode 或 Pi 全局 AGENTS.md".to_string());
        return stat;
    }

    if let Some(path) = oc_agents {
        scan_markdown_memory_file(
            store,
            "opencode_memory",
            &path,
            "~/.config/opencode/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if let Some(path) = pi_agents {
        scan_markdown_memory_file(
            store,
            "opencode_memory",
            &path,
            "~/.pi/agent/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    stat
}

// ==================== 9.5 ZCode Long-Term Memory & Global Rules ====================

fn extract_zcode_origin_session_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start_matches('\u{feff}');
    if !trimmed.starts_with("---") {
        return None;
    }
    for line in trimmed.lines().skip(1).take(30) {
        let lt = line.trim();
        if lt == "---" {
            break;
        }
        if let Some(rest) = lt.strip_prefix("originSessionId:") {
            let sid = rest.trim().trim_matches(|c| c == '"' || c == '\'');
            if !sid.is_empty() {
                return Some(sid.to_string());
            }
        }
    }
    None
}

fn strip_zcode_memory_dir_hash(dir_name: &str) -> Option<&str> {
    // Strip trailing -<16 hex chars>, e.g. "demo-app-14501dd5ef6eebf6" -> "demo-app"
    let (prefix, suffix) = dir_name.rsplit_once('-')?;
    if suffix.len() == 16 && suffix.chars().all(|c| c.is_ascii_hexdigit()) {
        // Skip ephemeral numeric-timestamp workspace directories like "1792740058065-c5be72eb-..."
        let first_seg = prefix.split('-').next().unwrap_or("");
        if first_seg.len() >= 10 && first_seg.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if !prefix.is_empty() {
            return Some(prefix);
        }
    }
    None
}

fn load_zcode_session_dir_map(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let db_path = root.join("cli").join("db").join("db.sqlite");
    if !db_path.is_file() {
        return map;
    }
    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, COALESCE(owner_project_path, directory, path, '') FROM session WHERE time_deleted IS NULL",
    ) else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        for (sid, dir) in rows.flatten() {
            if !dir.trim().is_empty() && !is_zcode_ephemeral_workspace(&dir) {
                map.insert(sid, dir);
            }
        }
    }
    map
}

pub(super) fn scan_zcode_memory(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "zcode_memory".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 ZCode 本地目录".to_string());
        return stat;
    };

    let agents_md = root.join("AGENTS.md");
    let projects_dir = root.join("cli").join("memories").join("projects");
    if !agents_md.is_file() && !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 ZCode AGENTS.md 或 cli/memories/projects 目录".to_string());
        return stat;
    }

    if agents_md.is_file() {
        scan_markdown_memory_file(
            store,
            "zcode_memory",
            &agents_md,
            "~/.zcode/AGENTS.md",
            "通用",
            None,
            "外部记忆",
            "外部规则",
            "外部规则更新",
            now_ms,
            remaining_budget,
            dedup,
            &mut stat,
        );
    }

    if projects_dir.is_dir() {
        let window_ms = if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
        let cutoff_ms = now_ms - window_ms;

        let session_dir_map = load_zcode_session_dir_map(root);
        let identities = store.list_project_identities().unwrap_or_default();
        let mut topic_cards: Vec<(i64, PathBuf, String, String)> = Vec::new();
        let proj_entries: Vec<PathBuf> = fs::read_dir(&projects_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();

        for proj_dir in proj_entries {
            if !proj_dir.is_dir() || has_sevo_managed_marker(&proj_dir) {
                continue;
            }
            let mem_dir = proj_dir.join("memory");
            if !mem_dir.is_dir() {
                continue;
            }
            let dir_name = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let slug_fallback = strip_zcode_memory_dir_hash(dir_name)
                .map(|slug| resolve_claude_project_slug(mappings, slug))
                .unwrap_or_else(|| "通用".to_string());

            let mut mem_files = Vec::new();
            collect_md_files_under(&mem_dir, 2, &mut mem_files);
            for file in mem_files {
                let fname = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
                // MEMORY.md in ZCode project memory dir is purely a link index of sibling topic cards
                if fname.eq_ignore_ascii_case("MEMORY.md") {
                    continue;
                }
                let Some(canonical) = resolve_rule_file_safely(&file) else {
                    continue;
                };
                let Some((mtime_ms, _)) = file_mtime_and_size(&canonical) else {
                    continue;
                };
                let rel = file
                    .strip_prefix(root)
                    .map(|p| format!("~/.zcode/{}", p.to_string_lossy().replace('\\', "/")))
                    .unwrap_or_else(|_| file.to_string_lossy().to_string());
                topic_cards.push((mtime_ms, file, rel, slug_fallback.clone()));
            }
        }
        topic_cards.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));

        for (mtime_ms, file, rel, slug_fallback) in topic_cards {
            if mtime_ms >= cutoff_ms && *remaining_budget == 0 {
                break;
            }

            let mut resolved_project = slug_fallback;
            let mut resolved_path: Option<String> = None;
            if mtime_ms >= cutoff_ms {
                if let Ok(raw_head) = fs::read_to_string(&file) {
                    if let Some(sid) = extract_zcode_origin_session_id(&raw_head) {
                        if let Some(sess_dir) = session_dir_map.get(&sid) {
                            resolved_project = classify_project_with_context(
                                mappings,
                                &identities,
                                &[],
                                Some(sess_dir.as_str()),
                            );
                            resolved_path = Some(sess_dir.clone());
                        }
                    }
                }
            }

            scan_markdown_topic_card_file(
                store,
                "zcode_memory",
                &file,
                &rel,
                &resolved_project,
                resolved_path.as_deref(),
                "外部记忆",
                "ZCode 记忆",
                "ZCode 记忆更新",
                now_ms,
                allow_zero_backfill,
                remaining_budget,
                dedup,
                &mut stat,
            );
        }
    }

    stat
}

// ==================== 10. Cursor Personal Memories ====================

pub(super) fn scan_cursor_item_table_memories(
    store: &SevoStore,
    cursor_root: &Path,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
    stat: &mut ScanSourceStat,
) {
    let db_path = cursor_root.join("globalStorage").join("state.vscdb");
    if !db_path.is_file() {
        return;
    }
    let wal_path = cursor_root.join("globalStorage").join("state.vscdb-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return;
    };

    // Strict key whitelist on ItemTable only (NEVER scan cursorDiskKV or secret://*)
    let Ok(mut stmt) = conn.prepare(
        "SELECT key, value FROM ItemTable
         WHERE key IN ('aicontext.personalContext', 'cursor/pendingMemories')",
    ) else {
        return;
    };

    let rows: Vec<(String, String)> = match stmt.query_map([], |row| {
        let key: String = row.get(0)?;
        let val = match row.get_ref(1)? {
            ValueRef::Text(b) => String::from_utf8_lossy(b).to_string(),
            ValueRef::Blob(b) => String::from_utf8_lossy(b).to_string(),
            _ => String::new(),
        };
        Ok((key, val))
    }) {
        Ok(iter) => iter.flatten().collect(),
        Err(_) => return,
    };

    for (key, raw_val) in rows {
        let trimmed = raw_val.trim();
        if trimmed.is_empty() {
            continue;
        }
        if key == "aicontext.personalContext" {
            let locator = "cursor:global:aicontext.personalContext";
            let prev_cursor = store
                .get_source_cursor("cursor_and_repo_rules", locator)
                .ok()
                .flatten();
            let slice_sha = sha256_hex(trimmed.as_bytes());
            if should_skip_same_file_sha(
                store,
                prev_cursor.as_ref(),
                &slice_sha,
                combined_mtime,
                trimmed.len() as i64,
                0,
            ) {
                continue;
            }
            if contains_managed_or_internal_marker(trimmed) {
                continue;
            }
            stat.scanned_files += 1;
            let (_, sections) = split_markdown_sections(trimmed);
            let candidates: Vec<MemoryItemCandidate> = sections
                .into_iter()
                .map(|sec| {
                    let mut anchors = vec!["cursor:aicontext.personalContext".to_string()];
                    for tok in extract_anchors_from_texts(&[&sec.heading, &sec.body]) {
                        if anchors.len() >= 8 {
                            break;
                        }
                        if !anchors.iter().any(|a| a == &tok) {
                            anchors.push(tok);
                        }
                    }
                    let short_h = truncate_chars(&sec.heading, 42);
                    let canonical_id = format!("personal::{}", sec.canonical_id);
                    let section_dedup_key = format!("{locator}::{canonical_id}");
                    MemoryItemCandidate {
                        canonical_id,
                        section_dedup_key,
                        heading_path: format!("Cursor 个人规则 / {}", sec.heading),
                        project_path: None,
                        project: "通用".to_string(),
                        signal_kind: "外部记忆",
                        title: format!("Cursor 个人规则：{short_h}"),
                        updated_title: format!("Cursor 个人规则更新：{short_h}"),
                        summary_context: Some("Cursor 全局个人规则".to_string()),
                        base_anchors: vec!["cursor:aicontext.personalContext".to_string()],
                        anchors,
                        body: sec.body,
                        snippet_header: "[来源] Cursor state.vscdb / aicontext.personalContext"
                            .to_string(),
                    }
                })
                .collect();

            stat.added_clues += process_memory_items(
                store,
                "cursor_and_repo_rules",
                locator,
                combined_mtime,
                trimmed.len() as i64,
                0,
                &slice_sha,
                prev_cursor.as_ref(),
                candidates,
                now_ms,
                remaining_budget,
                dedup,
            );
        } else if key == "cursor/pendingMemories" {
            let locator = "cursor:global:pendingMemories";
            let prev_cursor = store
                .get_source_cursor("cursor_and_repo_rules", locator)
                .ok()
                .flatten();
            let slice_sha = sha256_hex(trimmed.as_bytes());
            if should_skip_same_file_sha(
                store,
                prev_cursor.as_ref(),
                &slice_sha,
                combined_mtime,
                trimmed.len() as i64,
                0,
            ) {
                continue;
            }
            let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if arr.is_empty() {
                continue;
            }
            stat.scanned_files += 1;
            let mut candidates = Vec::new();
            for item in arr {
                let mem_title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let mem_body = item
                    .get("memory")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if mem_body.is_empty() && mem_title.is_empty() {
                    continue;
                }
                if contains_managed_or_internal_marker(mem_body)
                    || contains_managed_or_internal_marker(mem_title)
                {
                    continue;
                }
                let combined_body = if mem_title.is_empty() {
                    mem_body.to_string()
                } else if mem_body.is_empty() {
                    mem_title.to_string()
                } else {
                    format!("{mem_title}\n\n{mem_body}")
                };
                let canonical_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("pending-{}", &sha256_hex(combined_body.as_bytes())[..12]));
                let display_title = if !mem_title.is_empty() {
                    mem_title.to_string()
                } else {
                    first_meaningful_line(mem_body)
                };
                let short_t = truncate_chars(&display_title, 42);
                let mut anchors = vec!["cursor:pendingMemories".to_string()];
                for tok in extract_anchors_from_texts(&[mem_title, mem_body]) {
                    if anchors.len() >= 8 {
                        break;
                    }
                    if !anchors.iter().any(|a| a == &tok) {
                        anchors.push(tok);
                    }
                }
                let section_dedup_key = format!("{locator}::{canonical_id}");
                candidates.push(MemoryItemCandidate {
                    canonical_id,
                    section_dedup_key,
                    heading_path: format!("Cursor 候选记忆 / {display_title}"),
                    project_path: None,
                    project: "通用".to_string(),
                    signal_kind: "外部记忆",
                    title: format!("Cursor 候选记忆：{short_t}"),
                    updated_title: format!("Cursor 候选记忆更新：{short_t}"),
                    summary_context: Some("Cursor 待确认候选记忆".to_string()),
                    base_anchors: vec!["cursor:pendingMemories".to_string()],
                    anchors,
                    body: combined_body,
                    snippet_header: "[来源] Cursor state.vscdb / cursor/pendingMemories（候选）"
                        .to_string(),
                });
            }

            stat.added_clues += process_memory_items(
                store,
                "cursor_and_repo_rules",
                locator,
                combined_mtime,
                trimmed.len() as i64,
                0,
                &slice_sha,
                prev_cursor.as_ref(),
                candidates,
                now_ms,
                remaining_budget,
                dedup,
            );
        }
    }
}

pub(super) fn scan_cursor_and_repo_rules(
    store: &SevoStore,
    cursor_root: Option<&Path>,
    now_ms: i64,
    remaining_budget: &mut usize,
    dedup: &mut CrossSourceDedup,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "cursor_and_repo_rules".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };

    let has_cursor = cursor_root
        .map(|r| r.join("globalStorage").join("state.vscdb").is_file())
        .unwrap_or(false);

    if !has_cursor {
        stat.skipped_reason = Some("未检测到 Cursor 本地数据库".to_string());
        return stat;
    }

    // 仅扫描 Cursor ItemTable 中的全局个人偏好与候选记忆，不再采集项目内受 Git 管理的静态规则文件
    if let Some(root) = cursor_root.filter(|p| p.exists()) {
        scan_cursor_item_table_memories(store, root, now_ms, remaining_budget, dedup, &mut stat);
    }

    stat
}

