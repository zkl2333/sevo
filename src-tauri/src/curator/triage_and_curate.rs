use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use chrono::Local;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::collector::{is_task_delegation_or_spec_prompt, INTERNAL_RUN_MARKER};
use crate::models::{
    Clue, CurateProgressEvent, CurateResult, DismissalFeedbackItem, Proposal, RunStepItem,
    SplitNotePayload, SubmitChangeInput, TriageProgressEvent, TriageResult,
};
use crate::skill_hub;
use crate::store::{
    apply_text_patch, parse_local_datetime, truncate_chars, SevoStore,
    AUTO_ADMIT_EDIT_NOTE_MAX_CHARS, AUTO_ADMIT_NEW_NOTE_MAX_CHARS,
    AUTO_ADMIT_PINNED_NOTE_MAX_CHARS,
};
use super::*;
use super::engines::{resolve_fast_engine, resolve_quality_engine, save_editor_error_log};
use super::fallback::{invoke_with_fallback, FallbackChunkCallback, SlotRole};
use super::skills_and_projects::sanitize_generated_skill_slug;

pub(crate) fn normalize_whole_note_merge_fields(
    store: &SevoStore,
    kind: &str,
    note_id: &str,
    raw_before: &str,
    raw_after: &str,
) -> (String, String) {
    let mut before_text = raw_before.to_string();
    let mut after_text = raw_after.trim().to_string();
    let clean_nid = note_id.trim();
    if clean_nid.is_empty() {
        return (before_text, after_text);
    }
    let Ok(existing) = store.read_note(clean_nid) else {
        return (before_text, after_text);
    };

    if kind == "清理" {
        if after_text.is_empty() {
            before_text = existing.content;
            after_text.clear();
        } else if before_text.trim().is_empty() || !existing.content.contains(&before_text) {
            before_text = existing.content;
        }
    } else if kind == "修正"
        && (before_text.trim().is_empty()
            || !existing.content.contains(&before_text)
            || after_text.trim_start().starts_with("# "))
    {
        before_text = existing.content;
    }

    (before_text, after_text)
}

pub fn build_curator_json_schema() -> Value {
    json!({
        "type": "object",
        "required": ["actions"],
        "additionalProperties": false,
        "properties": {
            "actions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": [
                        "decision",
                        "source_clue_ids",
                        "reason",
                        "kind",
                        "project",
                        "title",
                        "scene",
                        "target_note_id",
                        "target_slug",
                        "before_text",
                        "after_text",
                        "trigger_hint"
                    ],
                    "additionalProperties": false,
                    "properties": {
                        "decision": {
                            "type": "string",
                            "enum": [
                                "propose",
                                "dismiss",
                                "re_route",
                                "split_scope",
                                "promote_skill",
                                "update",
                                "delete",
                                "keep"
                            ]
                        },
                        "source_clue_ids": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "reason": { "type": "string" },
                        "kind": {
                            "type": "string",
                            "enum": ["修正", "新增", "清理", "不适用"]
                        },
                        "project": { "type": "string" },
                        "title": { "type": "string" },
                        "scene": { "type": "string" },
                        "target_note_id": { "type": "string" },
                        "target_slug": { "type": "string" },
                        "before_text": { "type": "string" },
                        "after_text": { "type": "string" },
                        "trigger_hint": { "type": "string" },
                        "summary_points": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "pinned": {
                            "type": ["boolean", "null"]
                        },
                        "lifecycle": {
                            "type": ["string", "null"],
                            "enum": ["short_term", "long_term", "preference", null]
                        },
                        "target_project": { "type": "string" },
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
                }
            }
        }
    })
}

pub(super) fn collect_curator_context_notes(
    store: &SevoStore,
    batch: &[Clue],
) -> (
    Vec<(String, String, String, String, String)>, // existing_notes: (id, project, title, content, updated_at)
    Vec<(String, String, String, String, String)>, // other_note_catalog: (id, project, title, trigger_hint, updated_at)
    HashSet<String>,                               // valid_note_ids
) {
    const MAX_FULL_NOTES: usize = 14;
    const BACKFILL_TARGET_IF_UNDER_10: usize = 12;

    let mut target_projects: Vec<String> = Vec::new();
    for clue in batch {
        let p = clue.project.trim();
        if !p.is_empty() && !target_projects.iter().any(|x| x == p) {
            target_projects.push(p.to_string());
        }
    }
    if !target_projects.iter().any(|x| x == "通用") {
        target_projects.push("通用".to_string());
    }

    let mut valid_note_ids: HashSet<String> = HashSet::new();
    let mut seen_summary_ids: HashSet<String> = HashSet::new();
    let mut summaries_by_project: Vec<Vec<crate::models::NoteSummary>> = Vec::new();
    let mut all_summaries: Vec<crate::models::NoteSummary> = Vec::new();

    for proj in &target_projects {
        if let Ok(list) = store.search_notes(None, Some("personal"), Some(proj)) {
            let mut proj_list = Vec::new();
            for s in list {
                valid_note_ids.insert(s.id.clone());
                if seen_summary_ids.insert(s.id.clone()) {
                    all_summaries.push(s.clone());
                    proj_list.push(s);
                }
            }
            if !proj_list.is_empty() {
                summaries_by_project.push(proj_list);
            }
        }
    }

    let mut selected_ids: HashSet<String> = HashSet::new();
    let mut existing_notes: Vec<(String, String, String, String, String)> = Vec::new();

    fn try_add_full(
        store: &SevoStore,
        note_id: &str,
        max_full: usize,
        selected_ids: &mut HashSet<String>,
        valid_note_ids: &mut HashSet<String>,
        existing_notes: &mut Vec<(String, String, String, String, String)>,
    ) {
        let clean_id = note_id.trim();
        if clean_id.is_empty()
            || existing_notes.len() >= max_full
            || selected_ids.contains(clean_id)
        {
            return;
        }
        if let Ok(detail) = store.read_note(clean_id) {
            if detail.scope == "personal" {
                selected_ids.insert(detail.id.clone());
                valid_note_ids.insert(detail.id.clone());
                existing_notes.push((
                    detail.id,
                    detail.project,
                    detail.title,
                    detail.content,
                    detail.updated_at,
                ));
            }
        }
    }

    // a) Priority 1: notes explicitly linked by triage (`related_note_id`)
    for clue in batch {
        if !clue.related_note_id.trim().is_empty() {
            try_add_full(
                store,
                &clue.related_note_id,
                MAX_FULL_NOTES,
                &mut selected_ids,
                &mut valid_note_ids,
                &mut existing_notes,
            );
        }
    }

    // b) Priority 2: FTS5 dynamic recall per clue (track_hits = false so curator never inflates hit_count)
    for clue in batch {
        if existing_notes.len() >= MAX_FULL_NOTES {
            break;
        }
        let query = format!("{} {} {}", clue.title, clue.summary, clue.anchors.join(" "));
        if let Ok(recalled) = store.recall_memories(
            &query,
            Some(&clue.project),
            clue.project_path.as_deref(),
            Some("personal"),
            4,
            false,
        ) {
            for item in recalled.items {
                try_add_full(
                    store,
                    &item.id,
                    MAX_FULL_NOTES,
                    &mut selected_ids,
                    &mut valid_note_ids,
                    &mut existing_notes,
                );
            }
        }
    }

    // c) Priority 3: if < 10 full notes, round-robin backfill by recency up to 12..14
    if existing_notes.len() < 10 && !summaries_by_project.is_empty() {
        let max_len = summaries_by_project
            .iter()
            .map(|v| v.len())
            .max()
            .unwrap_or(0);
        'outer: for idx in 0..max_len {
            for proj_list in &summaries_by_project {
                if existing_notes.len() >= BACKFILL_TARGET_IF_UNDER_10 {
                    break 'outer;
                }
                if let Some(s) = proj_list.get(idx) {
                    try_add_full(
                        store,
                        &s.id,
                        BACKFILL_TARGET_IF_UNDER_10,
                        &mut selected_ids,
                        &mut valid_note_ids,
                        &mut existing_notes,
                    );
                }
            }
        }
    }

    let mut other_note_catalog: Vec<(String, String, String, String, String)> = Vec::new();
    for s in all_summaries {
        if !selected_ids.contains(&s.id) {
            other_note_catalog.push((s.id, s.project, s.title, s.trigger_hint, s.updated_at));
        }
    }

    (existing_notes, other_note_catalog, valid_note_ids)
}

const AGENT_DOC_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".worktrees",
];

pub(super) fn scan_repo_agent_docs(repo_root: &Path, max_files: usize) -> Vec<(String, String)> {
    if !repo_root.is_dir() || max_files == 0 {
        return Vec::new();
    }
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> = std::collections::VecDeque::new();
    queue.push_back((repo_root.to_path_buf(), 0));
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<(String, String)> = Vec::new();

    while let Some((dir, depth)) = queue.pop_front() {
        if out.len() >= max_files {
            break;
        }
        let canon_dir = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited_dirs.insert(canon_dir) {
            continue;
        }

        for doc_name in ["AGENTS.md", "CLAUDE.md"] {
            if out.len() >= max_files {
                break;
            }
            let doc_path = dir.join(doc_name);
            if doc_path.is_file() {
                if let Ok(bytes) = fs::read(&doc_path) {
                    if !bytes.is_empty() && bytes.len() <= 128 * 1024 {
                        let rel = doc_path
                            .strip_prefix(repo_root)
                            .unwrap_or(&doc_path)
                            .to_string_lossy()
                            .replace('\\', "/");
                        out.push((rel, String::from_utf8_lossy(&bytes).into_owned()));
                    }
                }
            }
        }

        if depth >= 3 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|entry| {
                let p = entry.path();
                if !p.is_dir() {
                    return None;
                }
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if AGENT_DOC_SKIP_DIRS.contains(&name.as_str()) || name.ends_with(".worktrees") {
                    return None;
                }
                Some(p)
            })
            .collect();
        subdirs.sort();
        for sub in subdirs {
            queue.push_back((sub, depth + 1));
        }
    }

    out
}

fn summarize_agent_doc_markdown(content: &str, max_chars: usize) -> (String, String) {
    let mut title = String::new();
    let mut bullets: Vec<String> = Vec::new();
    let mut in_fence = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.starts_with("<!--") {
            continue;
        }
        if title.is_empty() {
            if let Some(h1) = trimmed.strip_prefix("# ") {
                title = h1.trim().to_string();
                continue;
            }
            title = trimmed.trim_start_matches('#').trim().to_string();
            continue;
        }
        if trimmed.starts_with("## ") || trimmed.starts_with("### ") {
            let heading = trimmed.trim_start_matches('#').trim();
            if !heading.is_empty() {
                bullets.push(heading.to_string());
            }
        } else if let Some(b) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let clean = b.trim();
            if !clean.is_empty() {
                bullets.push(truncate_chars(clean, 80));
            }
        } else if bullets.len() < 4 {
            bullets.push(truncate_chars(trimmed, 80));
        }
        if bullets.len() >= 8 {
            break;
        }
    }

    let summary = truncate_chars(&bullets.join("；"), max_chars);
    (truncate_chars(&title, 60), summary)
}

pub(crate) fn collect_repo_agent_docs_digest(
    store: &SevoStore,
    projects: &[String],
    max_chars: usize,
) -> String {
    if max_chars == 0 || projects.is_empty() {
        return String::new();
    }
    let target_projects: Vec<String> = projects
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "通用")
        .collect();
    if target_projects.is_empty() {
        return String::new();
    }

    let Ok(mappings) = store.list_project_mappings() else {
        return String::new();
    };
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut total_files = 0usize;
    const MAX_FILES_TOTAL: usize = 14;

    for group in mappings {
        if !target_projects.iter().any(|p| p == &group.project) {
            continue;
        }
        for p in group.paths {
            if total_files >= MAX_FILES_TOTAL {
                break;
            }
            if !p.exists {
                continue;
            }
            let root = PathBuf::from(&p.dir_path);
            let canon = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if !seen_roots.insert(canon) {
                continue;
            }
            let docs = scan_repo_agent_docs(&root, MAX_FILES_TOTAL - total_files);
            for (rel_path, content) in docs {
                total_files += 1;
                let (title, summary) = summarize_agent_doc_markdown(&content, 200);
                let title_part = if title.is_empty() {
                    String::new()
                } else {
                    format!(" ({title})")
                };
                if summary.is_empty() {
                    lines.push(format!("- [{}] `{rel_path}`{title_part}", group.project));
                } else {
                    lines.push(format!(
                        "- [{}] `{rel_path}`{title_part}: {summary}",
                        group.project
                    ));
                }
                if total_files >= MAX_FILES_TOTAL {
                    break;
                }
            }
        }
    }

    if lines.is_empty() {
        String::new()
    } else {
        truncate_chars(&lines.join("\n"), max_chars)
    }
}

pub(crate) fn collect_managed_skills_digest(data_dir: &Path, max_chars: usize) -> String {
    let home = crate::agent_hub::user_home_dir();
    collect_managed_skills_digest_with_home(data_dir, &home, max_chars)
}

pub(crate) fn collect_managed_skills_digest_with_home(
    data_dir: &Path,
    home: &Path,
    max_chars: usize,
) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let entries = skill_hub::list_all_enabled_skill_entries(data_dir, home);
    if entries.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = entries
        .into_iter()
        .map(|entry| {
            let clean_desc = truncate_chars(entry.description.trim(), 120);
            let ro_tag = if entry.read_only {
                " [外部安装·只读，严禁生成 skill_upgrade 改写，若使用中踩坑请沉淀为 Sevo 笔记]"
            } else {
                ""
            };
            if clean_desc.is_empty() {
                format!("- `{}` · {}{ro_tag}", entry.slug, entry.name)
            } else {
                format!("- `{}` · {}: {}{ro_tag}", entry.slug, entry.name, clean_desc)
            }
        })
        .collect();
    truncate_chars(&lines.join("\n"), max_chars)
}

#[allow(dead_code)]
fn build_curator_prompt(
    clues: &[Clue],
    existing_notes: &[(String, String, String, String, String)], // (id, project, title, snippet, updated_at)
    other_note_catalog: &[(String, String, String, String, String)], // (id, project, title, trigger_hint, updated_at)
    dismissal_feedback: &[DismissalFeedbackItem],
) -> String {
    build_curator_prompt_with_rsi_feedback(
        clues,
        existing_notes,
        other_note_catalog,
        dismissal_feedback,
        &[],
    )
}

pub(super) fn build_curator_prompt_with_rsi_feedback(
    clues: &[Clue],
    existing_notes: &[(String, String, String, String, String)], // (id, project, title, snippet, updated_at)
    other_note_catalog: &[(String, String, String, String, String)], // (id, project, title, trigger_hint, updated_at)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
) -> String {
    build_curator_prompt_with_context(
        clues,
        existing_notes,
        other_note_catalog,
        dismissal_feedback,
        dismissed_rsi_pairs,
        "",
        "",
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_curator_prompt_with_context(
    clues: &[Clue],
    existing_notes: &[(String, String, String, String, String)], // (id, project, title, snippet, updated_at)
    other_note_catalog: &[(String, String, String, String, String)], // (id, project, title, trigger_hint, updated_at)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
    repo_docs_digest: &str,
    managed_skills_digest: &str,
) -> String {
    let empty_hints = HashMap::new();
    build_curator_prompt_with_causal_context(
        clues,
        existing_notes,
        other_note_catalog,
        dismissal_feedback,
        dismissed_rsi_pairs,
        repo_docs_digest,
        managed_skills_digest,
        &empty_hints,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_curator_prompt_with_causal_context(
    clues: &[Clue],
    existing_notes: &[(String, String, String, String, String)], // (id, project, title, snippet, updated_at)
    other_note_catalog: &[(String, String, String, String, String)], // (id, project, title, trigger_hint, updated_at)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
    repo_docs_digest: &str,
    managed_skills_digest: &str,
    clue_session_hints: &HashMap<String, String>,
) -> String {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut prompt = String::with_capacity(8192);
    prompt.push_str(&format!("<!-- {INTERNAL_RUN_MARKER} -->\n"));
    prompt.push_str(&format!(
        "当前时间: {now}\n你是 Sevo 知识库总编。请严格审阅下方待提炼的原始线索，仅输出符合 JSON Schema 的纯 JSON 对象，不要输出任何额外解释。\n\n"
    ));
    prompt.push_str("## 审编规则（整篇归并 + 投递/拆分/升格：propose | re_route | split_scope | promote_skill | dismiss）\n");
    prompt.push_str("1. **NOOP（`decision: \"dismiss\"`）**：已被现有笔记覆盖、或属于已随代码修毕的一次性局部业务 Bug、特定战局坐标/Tick/测试通过率快照（如 `24/26 通过`）、未验证完毕的猜测、过程态播报与空洞复述报错，必须果断 `decision: \"dismiss\"`！凡仅复述当前仓库函数签名、结构体字段、目录树或配置默认值（读代码即知且无隐蔽陷阱），以及可由编译器、类型检查或单测直接拦截且不涉跨会话外部环境陷阱的局部规则，也一律 `decision: \"dismiss\"`。**凡已被绑定仓库 `AGENTS.md / CLAUDE.md` 或本机已托管 `Skill` 明确涵盖的模块职责、流程或规范，一律判 `decision: \"dismiss\"`（修订已有笔记时同步删去已被仓库文档覆盖的重复段落），严禁把仓库自带文档重复抄入笔记库。**若目标旧笔记已涵盖该核心规则或机制结论，本次线索仅是同义复述、另一处常规命中或无关大局的边角细节补充（既未推翻旧结论，也未暴露会导致踩坑的关键漏步），必须果断判 `decision: \"dismiss\"` 静默归档，严禁为凑字数反复微调重写已有笔记！`dismiss` 时 `kind` 填 `\"不适用\"`，其余提案字段（含 `trigger_hint`）留空字符串 `\"\"`，并在 `reason` 中简述丢弃原因。\n");
    prompt.push_str("2. **严禁错归 `通用`**：凡涉及特定项目仓库、特定业务模块（如特定业务模块、专有页面组件或特定仓库内部约定等）的经验，必须归入对应项目名，严禁塞进 `\"通用\"`；`\"通用\"` 仅限跨任何同技术栈项目都成立的纯工具/语言/协作规范。\n");
    prompt.push_str("3. **ADD（`decision: \"propose\"`, `kind: \"新增\"`）**：仅在下方全文与目录中**完全没有**同主题笔记时新建；`target_note_id` 与 `before_text` 均传 `\"\"`，`after_text` 输出精炼高密度 Markdown（含 `# 标题`，≤550 字），`trigger_hint` 用一句简短的话（≤38 字）概括**动手前的前置动作条件**（严禁写「遇某某报错后查阅」）。若属模型事先意识不到的隐式环境底线，可精炼至 ≤200 字并设可选字段 `pinned: true`。\n");
    prompt.push_str("4. **UPDATE（`decision: \"propose\"`, `kind: \"修正\"`）— 整篇归并，禁止手抄子串**：命中已有同主题笔记时指定 `target_note_id`，**不要再摘抄局部片段填 `before_text`（`before_text` 统一传 `\"\"`）**，直接在 `after_text` 中输出将新知识融入原笔记、合并重复项、删去过时语句后的**整篇完整新版 Markdown（含 `# 标题`，总长 ≤650 字）**，并给出概括**整篇笔记**适用场景的 `trigger_hint`（≤38 字）。修订已有中文笔记时，未涉变更的段落尽量保持原表述，避免制造冗余改动对比；遇到复发坑点或规则修订时，保持整篇精炼高密度，优先点明根因边界而非叠加感叹号、重复警告或长篇叮嘱。若复发线索标记为 `exposed_unread`，重点把 `trigger_hint` 改写为动手前的前置条件，或将隐式环境陷阱精炼至 ≤200 字并设 `pinned: true`；若线索仅需调整置顶状态，可用可选字段 `pinned: true/false`。\n");
    prompt.push_str("5. **RE-ROUTE / SPLIT-SCOPE / PROMOTE-SKILL（按三级接触诊断定向修正）**：\n   - **`decision: \"re_route\"`**：原笔记误放在 `[通用]` 或错归他项目，在 `target_note_id` 填原笔记 ID、`target_project` 填目标项目名（可选在 `after_text` 优化正文）；\n   - **`decision: \"split_scope\"`**：`[通用]` 笔记混杂了某具体项目的专属规则或源码路径，在 `target_note_id` 填原笔记 ID、`after_text` 写净化后的纯通用正文，并在 `split_note: { project, title, trigger_hint, content }` 中填剥离出的项目专属笔记；\n   - **`decision: \"promote_skill\"`**：针对 `post_hit_recurrence`（已读或置顶仍复发）且属多步固定流程或可执行校验门禁的规则（纯文本叮嘱已触顶失灵），在 `skill_draft: { slug, title, trigger_hint, skill_markdown }` 中输出含 YAML frontmatter 与明确验证步骤的托管 Skill 草案！\n");
    prompt.push_str("6. **DELETE（`decision: \"propose\"`, `kind: \"清理\"`）**：当新事实证明某篇旧笔记已完全过时、错误或已被新机制彻底取代应当移除时，指定 `target_note_id`，`before_text` 传 `\"\"`，`after_text` 传 `\"\"`，生成整篇清理归档提案！\n");
    prompt.push_str("7. **写作规范**：结论先行、保留真实源码路径/字段名/日志索引；每条待处理线索 ID 必须恰好归入某一条动作的 `source_clue_ids` 中。\n");
    prompt.push_str("8. 对照下方「用户近期忽略记录」与「用户标记无关对照对」：若线索命中同类噪音则直接 `dismiss`；被用户标记无关的对照对严禁再强行关联。\n");
    prompt.push_str("9. **改动要点（`summary_points`）**：每条非 `dismiss` 动作均应附带 2~3 条简明中文 `summary_points`（每条 ≤40 字），直接点明新增、修订、迁移、拆分或升格的核心内容（`dismiss` 时传 `[]`）。\n");
    prompt.push_str("10. **时间先后演进原则**：严格遵循「新事实覆盖旧结论，旧线索不得回退新笔记」；当线索 `occurred_at` 早于已有目标笔记 `updated_at`（或同批中更新线索的 `occurred_at`）且内容已被后续更新取代时，必须判 `decision: \"dismiss\"`，严禁用旧历史内容覆盖/回退更新的笔记或为废弃方案新建重复笔记。\n");
    prompt.push_str("11. **经验生命周期分级（可选字段 `lifecycle`）**：新建或需显式重分类已有笔记时标注 `lifecycle`：\n   - `\"short_term\"`：特定版本/工具链的临时绕过方案、阶段性迁移过渡规则、限时临时补丁；\n   - `\"long_term\"`（默认）：架构边界约束、发布流程、跨模块排障根因、构建/签名环境约定；\n   - `\"preference\"`：用户明确纠正或拍板的长期个人工作偏好与审美/交互习惯（一旦设为长期偏好，默认受保护不因低点阅自动休眠）。\n");

    if !dismissal_feedback.is_empty() {
        prompt.push_str("\n## 用户近期忽略记录（同类内容请勿再提议案）\n");
        for item in dismissal_feedback {
            let summary_part = if item.summary.trim().is_empty() {
                String::new()
            } else {
                format!(" — {}", truncate_chars(item.summary.trim(), 60))
            };
            prompt.push_str(&format!(
                "- [{}·{}] {}{}\n",
                item.project,
                item.kind,
                item.title,
                summary_part
            ));
        }
    }

    if !dismissed_rsi_pairs.is_empty() {
        prompt.push_str("\n## 用户标记无关对照对（禁止再将对应线索强行归并到这些笔记）\n");
        for pair in dismissed_rsi_pairs {
            prompt.push_str(&format!("- `{pair}`\n"));
        }
    }

    if !repo_docs_digest.trim().is_empty() {
        prompt.push_str("\n## 绑定仓库 AGENTS.md / CLAUDE.md 摘要（已被仓库文档涵盖的内容必须判 dismiss，禁止重复入库）\n");
        prompt.push_str(repo_docs_digest.trim());
        prompt.push('\n');
    }

    if !managed_skills_digest.trim().is_empty() {
        prompt.push_str("\n## 本机已托管工作流 Skills 摘要（已被 Skill 涵盖的流程请勿重复新建笔记）\n");
        prompt.push_str(managed_skills_digest.trim());
        prompt.push('\n');
    }

    prompt.push_str("\n## 相关项目现有个人笔记全文 (Existing Notes)\n");
    if existing_notes.is_empty() {
        prompt.push_str("- （相关项目暂无已有个人笔记，可按需使用 kind=\"新增\" 创建新笔记）\n");
    } else {
        for (id, project, title, snippet, updated_at) in existing_notes {
            prompt.push_str(&format!(
                "### [{project}] {title} (note_id: `{id}`, updated_at: `{updated_at}`)\n```\n{}\n```\n",
                truncate_chars(snippet, 1200)
            ));
        }
    }

    if !other_note_catalog.is_empty() {
        prompt.push_str("\n## 同项目与通用其余已有笔记目录（防重复新建；命中同主题请用 kind=\"修正\" 关联对应 note_id）\n");
        for (id, project, title, trigger_hint, updated_at) in other_note_catalog {
            prompt.push_str(&format!(
                "- [{project}] {title} (note_id: `{id}`, updated_at: `{updated_at}`) — {}\n",
                truncate_chars(trigger_hint.trim(), 60)
            ));
        }
    }

    prompt.push_str("\n## 待提炼原始线索 (Pending Clues)\n");
    for clue in clues {
        let anchors_str = if clue.anchors.is_empty() {
            "无".to_string()
        } else {
            clue.anchors.join(", ")
        };
        let related_line = if !clue.related_note_id.trim().is_empty() {
            format!("  - 快模型初筛关联已有笔记: `{}`\n", clue.related_note_id.trim())
        } else {
            String::new()
        };
        let causal_line = clue_session_hints
            .get(&clue.id)
            .map(|h| format!("  - 会话接触诊断: {h}\n"))
            .unwrap_or_default();
        prompt.push_str(&format!(
            "- **clue_id**: `{}`\n  - 来源: `{}` | 信号: `{}` | 项目: `{}` | 发生时间: `{}`\n{}{}  - 标题: {}\n  - 摘要: {}\n  - 锚点: {}\n  - 摘录:\n```\n{}\n```\n",
            clue.id,
            clue.source,
            clue.signal_kind,
            clue.project,
            clue.effective_occurred_at(),
            related_line,
            causal_line,
            clue.title,
            clue.summary,
            anchors_str,
            truncate_chars(&clue.snippet, 800),
        ));
    }

    prompt
}

pub(super) fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|i| &rest[i + 1..])
            .unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            return after_lang[..end].trim();
        }
    }
    trimmed
}

pub(super) fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let clean = strip_code_fences(raw);
    let start = clean.find('{')?;
    let end = clean.rfind('}')?;
    if end >= start {
        Some(&clean[start..=end])
    } else {
        None
    }
}

pub(crate) fn parse_curator_output(raw: &str) -> Result<CuratorOutput, String> {
    let trimmed = strip_code_fences(raw);

    // 1. Direct parse
    if let Ok(parsed) = serde_json::from_str::<CuratorOutput>(trimmed) {
        if raw.contains("\"actions\"") {
            return Ok(parsed);
        }
    }

    // 2. Parse as generic JSON value and unwrap common CLI envelopes (agy/claude/codex)
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.get("actions").is_some() {
            if let Ok(parsed) = serde_json::from_value::<CuratorOutput>(val.clone()) {
                return Ok(parsed);
            }
        }
        for key in [
            "structured_output",
            "result",
            "response",
            "output",
            "text",
            "content",
            "message",
        ] {
            if let Some(inner) = val.get(key) {
                if inner.is_object() && inner.get("actions").is_some() {
                    if let Ok(parsed) = serde_json::from_value::<CuratorOutput>(inner.clone()) {
                        return Ok(parsed);
                    }
                }
                if let Some(inner_str) = inner.as_str() {
                    if let Ok(parsed) = parse_curator_output(inner_str) {
                        return Ok(parsed);
                    }
                }
            }
        }
    }

    // 3. Fallback: extract outermost {...} block from mixed stdout logs
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_curator_output(slice) {
                return Ok(parsed);
            }
        }
    }

    Err("未能从本机 CLI 输出中解析出合法的 JSON 审编结果".to_string())
}

static COMPRESS_TEMP_SEQ: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Deserialize)]
struct CompressedNotePayload {
    #[serde(default)]
    content: String,
}

fn parse_compressed_note_content(raw: &str) -> Option<String> {
    let trimmed = strip_code_fences(raw);
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(content_val) = val.get("content") {
            if let Some(s) = content_val.as_str() {
                let s_trim = s.trim();
                if s_trim.starts_with('{') || s_trim.starts_with("```") {
                    if let Some(nested) = parse_compressed_note_content(s_trim) {
                        return Some(nested);
                    }
                }
                if !s_trim.is_empty() {
                    return Some(s_trim.to_string());
                }
            } else if content_val.is_object() {
                if let Ok(parsed) = serde_json::from_value::<CompressedNotePayload>(content_val.clone()) {
                    let clean = parsed.content.trim();
                    if !clean.is_empty() {
                        return Some(clean.to_string());
                    }
                }
            }
        }
        for key in ["structured_output", "result", "response", "output", "text", "message"] {
            if let Some(inner) = val.get(key) {
                if let Some(inner_str) = inner.as_str() {
                    if let Some(parsed) = parse_compressed_note_content(inner_str) {
                        return Some(parsed);
                    }
                } else if inner.is_object() {
                    if let Ok(parsed) = serde_json::from_value::<CompressedNotePayload>(inner.clone()) {
                        let clean = parsed.content.trim();
                        if !clean.is_empty() {
                            return Some(clean.to_string());
                        }
                    }
                }
            }
        }
    }

    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Some(parsed) = parse_compressed_note_content(slice) {
                return Some(parsed);
            }
        }
    }

    None
}

pub(super) fn compress_overlong_note_markdown(
    store: &SevoStore,
    preferred_engine: Option<&str>,
    title: &str,
    draft_markdown: &str,
    target_max_chars: usize,
    hard_limit_chars: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> Option<String> {
    let draft_chars = draft_markdown.chars().count();
    if draft_chars <= hard_limit_chars || draft_chars > 12_000 {
        return None;
    }
    if cancel.map(|c| c.load(Ordering::SeqCst)).unwrap_or(false) {
        return None;
    }

    let data_dir = store.data_dir();
    let seq = COMPRESS_TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
    let temp_dir = data_dir
        .join("temp")
        .join(format!("compress-{}-{seq}", Local::now().timestamp_millis()));
    if fs::create_dir_all(&temp_dir).is_err() {
        return None;
    }
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };

    let schema = json!({
        "type": "object",
        "required": ["content"],
        "additionalProperties": false,
        "properties": {
            "content": { "type": "string" }
        }
    });
    let schema_pretty = serde_json::to_string_pretty(&schema).ok()?;
    let schema_compact = serde_json::to_string(&schema).ok()?;
    let schema_path = temp_dir.join("compress_schema.json");
    if fs::write(&schema_path, &schema_pretty).is_err() {
        return None;
    }

    let prompt = format!(
        "<!-- {INTERNAL_RUN_MARKER} -->\n\
你是 Sevo 知识库精炼编辑。下方是一篇超出字数上限的经验笔记草稿（当前 {draft_chars} 字，硬上限 {hard_limit_chars} 字）。\n\
请在不丢失技术精确度的前提下，将其压缩为高密度 Markdown 卡片，仅输出纯 JSON 对象 `{{\"content\": \"...\"}}`：\n\
1. 必须保留 `# 标题`（可微调但保持原意）、核心结论、适用触发条件、真实源码路径/字段名/命令参数。\n\
2. 删去冗余背景铺垫、重复举例、过程感叹与客套话，合并同类条目。\n\
3. 正文总字符数严格压至 **≤ {target_max_chars} 字**（绝不能超过 {hard_limit_chars} 字），至少保留 2 行有效内容。\n\n\
标题参考：{title}\n\
待压缩草稿：\n```markdown\n{draft_markdown}\n```\n"
    );

    let inv_out = invoke_with_fallback(
        data_dir,
        store,
        SlotRole::Quality,
        preferred_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        cancel.cloned(),
    )
    .ok()?;

    let extracted = parse_compressed_note_content(&inv_out.raw_stdout)?;
    let clean = extracted.trim();
    if !clean.starts_with("# ") {
        return None;
    }
    let non_empty_lines = clean.lines().filter(|line| !line.trim().is_empty()).count();
    if non_empty_lines < 2 {
        return None;
    }
    let normalized = format!("{clean}\n");
    let count = normalized.chars().count();
    if count < 80 || count > hard_limit_chars {
        return None;
    }
    Some(normalized)
}

pub(crate) fn build_drift_merge_prompt(
    note_title: &str,
    latest_note_content: &str,
    proposal: &Proposal,
) -> String {
    let summary_block = if proposal.summary_points.is_empty() {
        "（无额外摘要条目）".to_string()
    } else {
        proposal
            .summary_points
            .iter()
            .map(|p| format!("- {}", p.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let scene = if proposal.source_context.trim().is_empty() {
        "（未提供）"
    } else {
        proposal.source_context.trim()
    };
    let old_before = if proposal.before_text.trim().is_empty() {
        "（无旧片段，属纯追加）"
    } else {
        proposal.before_text.trim()
    };
    format!(
        "<!-- {INTERNAL_RUN_MARKER} -->\n\
你是 Sevo 知识库合并编辑。一条待确认修改提案所依据的旧原文已被后续更新改变，无法直接文本替换。\n\
请基于最新笔记全文语义融合该提案意图，仅输出纯 JSON 对象 `{{\"content\": \"...\"}}`。\n\n\
铁律：\n\
1. 以「当前最新笔记全文」为唯一基线，完整保留最新笔记里已经存在的所有有效条目与最新修改，严禁回退或误删。\n\
2. 将提案的新增要点与修正意图自然、去重地融合进合适位置。\n\
3. 若提案的所有要点在最新笔记中已完整覆盖，则保留最新笔记并做最小化去重整理。\n\
4. 输出纯 JSON `{{\"content\": \"...\"}}`，Markdown 必须以 `# ` 开头，至少 2 行有效内容，总字数控制在 40 到 12000 字（优先保持精炼，避免超过 850 字，除非最新笔记本身已超过）。\n\n\
笔记标题：{note_title}\n\
触发场景：{scene}\n\
改动要点：\n{summary_block}\n\n\
当前最新笔记全文：\n```markdown\n{latest_note_content}\n```\n\n\
提案最初针对的旧片段：\n```markdown\n{old_before}\n```\n\n\
提案原本想改写的新片段：\n```markdown\n{}\n```\n",
        proposal.after_text.trim()
    )
}

pub(crate) fn validate_merged_note_markdown(raw_content: &str) -> Result<String, String> {
    let clean = raw_content.trim();
    if !clean.starts_with("# ") {
        return Err("模型返回的融合结果缺少 `# ` 标题开头".to_string());
    }
    let non_empty_lines = clean.lines().filter(|line| !line.trim().is_empty()).count();
    if non_empty_lines < 2 {
        return Err("模型返回的融合结果有效内容不足 2 行".to_string());
    }
    let normalized = format!("{clean}\n");
    let count = normalized.chars().count();
    if !(40..=12_000).contains(&count) {
        return Err(format!(
            "模型返回的融合结果长度异常（{count} 字，需在 40 到 12000 字之间）"
        ));
    }
    Ok(normalized)
}

pub fn merge_drifted_proposal_with_latest_note(
    store: &SevoStore,
    preferred_engine: Option<&str>,
    note_title: &str,
    latest_note_content: &str,
    proposal: &Proposal,
) -> Result<String, String> {
    let data_dir = store.data_dir();
    let seq = COMPRESS_TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
    let temp_dir = data_dir
        .join("temp")
        .join(format!("drift-merge-{}-{seq}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建模型融合临时目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };

    let schema = json!({
        "type": "object",
        "required": ["content"],
        "additionalProperties": false,
        "properties": {
            "content": { "type": "string" }
        }
    });
    let schema_pretty = serde_json::to_string_pretty(&schema)
        .map_err(|e| format!("序列化融合 Schema 失败: {e}"))?;
    let schema_compact = serde_json::to_string(&schema)
        .map_err(|e| format!("序列化紧凑融合 Schema 失败: {e}"))?;
    let schema_path = temp_dir.join("drift_merge_schema.json");
    fs::write(&schema_path, &schema_pretty)
        .map_err(|e| format!("写入融合 Schema 文件失败: {e}"))?;

    let prompt = build_drift_merge_prompt(note_title, latest_note_content, proposal);
    let inv_out = invoke_with_fallback(
        data_dir,
        store,
        SlotRole::Quality,
        preferred_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )?;

    let extracted = parse_compressed_note_content(&inv_out.raw_stdout)
        .ok_or_else(|| "未能从模型输出中解析出合法的融合笔记内容".to_string())?;
    validate_merged_note_markdown(&extracted)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn auto_compress_note_drafts(
    store: &SevoStore,
    preferred_engine: Option<&str>,
    title: &str,
    kind: &str,
    note_id: &str,
    pinned: Option<bool>,
    before_text: &mut String,
    after_text: &mut String,
    split_note_opt: &mut Option<SplitNotePayload>,
    cancel: Option<&Arc<AtomicBool>>,
) -> Vec<String> {
    let mut notices = Vec::new();
    if kind == "清理" {
        return notices;
    }

    let existing_content = if note_id.trim().is_empty() {
        None
    } else {
        store.read_note(note_id.trim()).ok().map(|n| n.content)
    };

    if let Some(ref mut sp) = split_note_opt {
        let target = 580usize;
        let hard = AUTO_ADMIT_NEW_NOTE_MAX_CHARS;
        if let Some(ref orig) = existing_content {
            let updated = if before_text.is_empty() {
                if after_text.trim().is_empty() {
                    orig.clone()
                } else {
                    format!("{}\n\n{}\n", orig.trim_end_matches('\n'), after_text.trim_end())
                }
            } else {
                apply_text_patch(orig, before_text, after_text).unwrap_or_else(|_| after_text.clone())
            };
            let orig_chars = updated.chars().count();
            if orig_chars > hard {
                if let Some(compressed) = compress_overlong_note_markdown(
                    store,
                    preferred_engine,
                    title,
                    &updated,
                    target,
                    hard,
                    cancel,
                ) {
                    let new_chars = compressed.chars().count();
                    *before_text = orig.clone();
                    *after_text = compressed;
                    notices.push(format!(
                        "提案《{title}》原笔记正文超 {hard} 字（{orig_chars} 字），已自动精简至 {new_chars} 字"
                    ));
                }
            }
        }
        let sp_title = if sp.title.trim().is_empty() {
            title
        } else {
            sp.title.trim()
        };
        let sp_draft = if sp.content.trim_start().starts_with('#') {
            format!("{}\n", sp.content.trim_end())
        } else {
            format!("# {sp_title}\n\n{}\n", sp.content.trim_end())
        };
        let sp_orig_chars = sp_draft.chars().count();
        if sp_orig_chars > hard {
            if let Some(compressed) = compress_overlong_note_markdown(
                store,
                preferred_engine,
                sp_title,
                &sp_draft,
                target,
                hard,
                cancel,
            ) {
                let new_chars = compressed.chars().count();
                sp.content = compressed;
                notices.push(format!(
                    "提案《{title}》拆分衍生笔记超 {hard} 字（{sp_orig_chars} 字），已自动精简至 {new_chars} 字"
                ));
            }
        }
        return notices;
    }

    if kind == "新增" || existing_content.is_none() {
        let (target, hard) = if pinned == Some(true) {
            (340usize, AUTO_ADMIT_PINNED_NOTE_MAX_CHARS)
        } else {
            (580usize, AUTO_ADMIT_NEW_NOTE_MAX_CHARS)
        };
        let draft = if after_text.trim_start().starts_with('#') {
            format!("{}\n", after_text.trim_end())
        } else {
            format!("# {}\n\n{}\n", title.trim(), after_text.trim_end())
        };
        let orig_chars = draft.chars().count();
        if orig_chars > hard {
            if let Some(compressed) = compress_overlong_note_markdown(
                store,
                preferred_engine,
                title,
                &draft,
                target,
                hard,
                cancel,
            ) {
                let new_chars = compressed.chars().count();
                *after_text = compressed;
                notices.push(format!(
                    "提案《{title}》新增初稿超 {hard} 字（{orig_chars} 字），已自动精简至 {new_chars} 字"
                ));
            }
        }
        return notices;
    }

    if let Some(orig) = existing_content {
        let updated = if before_text.is_empty() {
            if after_text.trim().is_empty() {
                orig.clone()
            } else {
                format!("{}\n\n{}\n", orig.trim_end_matches('\n'), after_text.trim_end())
            }
        } else {
            apply_text_patch(&orig, before_text, after_text).unwrap_or_else(|_| after_text.clone())
        };
        let before_chars = orig.chars().count();
        let after_chars = updated.chars().count();
        let (target, hard, needs_compress) = if pinned == Some(true) {
            (
                340usize,
                AUTO_ADMIT_PINNED_NOTE_MAX_CHARS,
                after_chars > AUTO_ADMIT_PINNED_NOTE_MAX_CHARS,
            )
        } else {
            let hard = AUTO_ADMIT_EDIT_NOTE_MAX_CHARS;
            (
                680usize,
                hard,
                after_chars > hard && !(before_chars > hard && after_chars < before_chars),
            )
        };
        if needs_compress {
            if let Some(compressed) = compress_overlong_note_markdown(
                store,
                preferred_engine,
                title,
                &updated,
                target,
                hard,
                cancel,
            ) {
                let new_chars = compressed.chars().count();
                *before_text = orig;
                *after_text = compressed;
                notices.push(format!(
                    "提案《{title}》修订初稿超 {hard} 字（{after_chars} 字），已自动精简至 {new_chars} 字"
                ));
            }
        }
    }

    notices
}


pub const AUTO_NOTE_COOLDOWN_SECS: i64 = 6 * 3600;

pub fn clue_is_routed_to_managed_skill(data_dir: &Path, clue: &Clue) -> bool {
    let raw_slug = clue.related_skill_slug.trim();
    if raw_slug.is_empty() {
        return false;
    }
    let slug_lower = raw_slug.to_ascii_lowercase();
    data_dir
        .join("skills")
        .join(raw_slug)
        .join("SKILL.md")
        .is_file()
        || data_dir
            .join("skills")
            .join(slug_lower)
            .join("SKILL.md")
            .is_file()
}

pub fn clue_is_in_note_micro_edit_cooldown(
    clue: &Clue,
    note_updated_at_map: &HashMap<String, String>,
    now: chrono::DateTime<chrono::Local>,
    cooldown_secs: i64,
) -> bool {
    let note_id = clue.related_note_id.trim();
    if note_id.is_empty() {
        return false;
    }
    if clue.signal_kind == "用户纠正" && clue.triage_priority >= 5 {
        return false;
    }
    let Some(updated_at_raw) = note_updated_at_map.get(note_id) else {
        return false;
    };
    let Some(updated_dt) = parse_local_datetime(updated_at_raw) else {
        return false;
    };
    now.signed_duration_since(updated_dt).num_seconds() < cooldown_secs
}

fn score_curation_clue(c: &Clue) -> i64 {
    let mut score: i64 = 0;
    if !c.related_note_id.trim().is_empty() || !c.related_skill_slug.trim().is_empty() {
        score += 1000;
    }
    if c.source == "mcp" {
        score += 500;
    }
    if c.signal_kind == "用户纠正" {
        score += 300;
    }
    score += (c.triage_priority.clamp(0, 5) as i64) * 50;
    score
}

pub const KEPT_CLUES_TAIL_FLUSH_SECS: i64 = 1800;

/// 判断已初筛保留的待提炼线索是否应当触发提炼：
/// 1. 为空时不触发；
/// 2. 手动扫描（trigger == "manual"）时立即收尾；
/// 3. 达到 min_clues_to_curate 攒批阈值时触发；
/// 4. 尾数线索最新一条距今已满 30 分钟（1800s）时自动兜底收尾。
pub fn should_flush_kept_clues(
    kept_clues: &[Clue],
    min_clues_to_curate: u32,
    trigger: &str,
    now: chrono::DateTime<Local>,
) -> bool {
    if kept_clues.is_empty() {
        return false;
    }
    if trigger.trim() == "manual" {
        return true;
    }
    if kept_clues.len() >= min_clues_to_curate.max(1) as usize {
        return true;
    }
    let latest = kept_clues
        .iter()
        .filter_map(|c| parse_local_datetime(&c.created_at))
        .max();
    match latest {
        Some(ts) => now.signed_duration_since(ts).num_seconds() >= KEPT_CLUES_TAIL_FLUSH_SECS,
        None => false,
    }
}

/// 跨项目选高价值、同项目内严格正序演进：
/// 1. 跨项目按 `(score DESC, effective_occurred_at DESC, created_at DESC, id ASC)` 决定项目优先级顺序；
/// 2. 在选定项目内严格按 `(effective_occurred_at ASC, created_at ASC, id ASC)` 从旧到新出队（不足 `limit` 再按项目优先级依次正序补齐）。
pub fn select_priority_curation_batch(clues: &[Clue], limit: usize) -> Vec<String> {
    if limit == 0 || clues.is_empty() {
        return Vec::new();
    }

    let mut ranked: Vec<(i64, &Clue)> = clues
        .iter()
        .map(|c| (score_curation_clue(c), c))
        .collect();
    ranked.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| b.effective_occurred_at().cmp(a.effective_occurred_at()))
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut project_order: Vec<&str> = Vec::new();
    let mut seen_projects: HashSet<&str> = HashSet::new();
    for (_, c) in &ranked {
        let proj = c.project.trim();
        if seen_projects.insert(proj) {
            project_order.push(proj);
        }
    }

    let mut selected = Vec::with_capacity(limit.min(clues.len()));
    let mut seen_ids = HashSet::new();

    for proj in project_order {
        if selected.len() >= limit {
            break;
        }
        let mut proj_clues: Vec<&Clue> = clues
            .iter()
            .filter(|c| c.project.trim() == proj && !seen_ids.contains(&c.id))
            .collect();
        proj_clues.sort_by(|a, b| {
            a.effective_occurred_at()
                .cmp(b.effective_occurred_at())
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        for c in proj_clues {
            if selected.len() >= limit {
                break;
            }
            if seen_ids.insert(c.id.clone()) {
                selected.push(c.id.clone());
            }
        }
    }

    selected
}

pub fn curate_clues_with_cli(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    engine: Option<String>,
    run_id: Option<String>,
    progress: Option<CurateProgressSink>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<CurateResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("总编提炼提案")?;
    let run_id = run_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("curate-{}", Local::now().timestamp_millis()));

    let emit_phase = |engine_label: &str, phase: &str, message: &str, total_chars: usize| {
        if let Some(sink) = &progress {
            sink(CurateProgressEvent {
                run_id: run_id.clone(),
                phase: phase.to_string(),
                engine: engine_label.to_string(),
                message: message.to_string(),
                chunk: String::new(),
                total_chars,
            });
        }
    };

    let store = SevoStore::open(data_dir.clone())?;
    let pending_all = store.list_clues(Some("pending"))?;
    let batch: Vec<Clue> = match clue_ids {
        Some(ref ids) if !ids.is_empty() => {
            let mut by_id: HashMap<String, Clue> = pending_all
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect();
            ids.iter()
                .filter_map(|id| by_id.remove(id))
                .take(MAX_CLUES_PER_BATCH)
                .collect()
        }
        _ => {
            let note_pending: Vec<Clue> = pending_all
                .into_iter()
                .filter(|c| !clue_is_routed_to_managed_skill(&data_dir, c))
                .collect();
            let selected_ids = select_priority_curation_batch(&note_pending, MAX_CLUES_PER_BATCH);
            let mut by_id: HashMap<String, Clue> = note_pending
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect();
            selected_ids
                .into_iter()
                .filter_map(|id| by_id.remove(&id))
                .collect()
        }
    };

    if batch.is_empty() {
        return Err("当前没有待提炼的线索".to_string());
    }

    emit_phase("", "connecting", "正在探测本机提炼引擎…", 0);

    let chosen_engine = resolve_quality_engine(&store, engine.as_deref())?;

    let engine_label = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id.clone()
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    if cancel_requested(&cancel) {
        return Err("已手动取消本次提炼".to_string());
    }

    emit_phase(
        &engine_label,
        "connecting",
        &format!("已选择引擎 {engine_label}，正在整理上下文…"),
        0,
    );

    let dismissal_feedback = store.list_dismissal_feedback(12).unwrap_or_default();
    let dismissed_rsi_pairs = store.list_recent_dismissed_rsi_pairs(12);

    // Gather existing personal notes dynamically via FTS5 recall + related_note_id + catalog fallback
    let (existing_notes, other_note_catalog, valid_note_ids) =
        collect_curator_context_notes(&store, &batch);

    let mut target_projects: Vec<String> = Vec::new();
    for clue in &batch {
        let p = clue.project.trim();
        if !p.is_empty() && p != "通用" && !target_projects.iter().any(|x| x == p) {
            target_projects.push(p.to_string());
        }
    }
    let repo_docs_digest = collect_repo_agent_docs_digest(&store, &target_projects, 2400);
    let managed_skills_digest = collect_managed_skills_digest(&data_dir, 1000);

    let clue_contacts_map = store.load_all_clue_session_contacts();
    let mut clue_session_hints: HashMap<String, String> = HashMap::new();
    for clue in &batch {
        let mut merged = clue_contacts_map.get(&clue.id).cloned().unwrap_or_default();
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
        let rel = clue.related_note_id.trim();
        let mut parts: Vec<String> = Vec::new();
        if !rel.is_empty() {
            let in_pinned = merged.pinned_ids.iter().any(|id| id == rel);
            let in_read = merged.read_ids.iter().any(|id| id == rel);
            let in_exposed = !in_pinned && !in_read && merged.exposed_unread_ids.iter().any(|id| id == rel);
            if in_pinned || in_read {
                parts.push(format!(
                    "post_hit_recurrence（本场已置顶或点阅 `{rel}` 仍复发：若原笔记在 [通用] 混入项目细节请用 split_scope/re_route，若纯文本多次失灵且属可执行流程请用 promote_skill）"
                ));
            } else if in_exposed {
                parts.push(format!(
                    "exposed_unread（开局目录已展示 `{rel}` 但模型未点阅：请重点改写 trigger_hint 为动手前前置条件，或精炼至 ≤200 字并设 pinned=true）"
                ));
            } else {
                parts.push(format!(
                    "recall_miss（本场开局目录未展示 `{rel}`：请核查项目归属或用 re_route 调整）"
                ));
            }
        }
        if !merged.pinned_ids.is_empty() {
            parts.push(format!("本场已置顶: {}", merged.pinned_ids.join(", ")));
        }
        if !merged.read_ids.is_empty() {
            parts.push(format!("本场已点阅: {}", merged.read_ids.join(", ")));
        }
        if !merged.exposed_unread_ids.is_empty() {
            parts.push(format!("本场曝光未读: {}", merged.exposed_unread_ids.join(", ")));
        }
        if !parts.is_empty() {
            clue_session_hints.insert(clue.id.clone(), parts.join("；"));
        }
    }

    let prompt = build_curator_prompt_with_causal_context(
        &batch,
        &existing_notes,
        &other_note_catalog,
        &dismissal_feedback,
        &dismissed_rsi_pairs,
        &repo_docs_digest,
        &managed_skills_digest,
        &clue_session_hints,
    );
    let schema = build_curator_json_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("curator-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建总编临时工作目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };

    let schema_path = temp_dir.join("curator_schema.json");
    fs::write(&schema_path, &schema_pretty).map_err(|e| format!("写入 Schema 文件失败: {e}"))?;

    if cancel_requested(&cancel) {
        return Err("已手动取消本次提炼".to_string());
    }

    // 流式分块回调：将引擎原始输出增量推送到前端
    let total_chars = Arc::new(AtomicUsize::new(0));
    let on_chunk: Option<FallbackChunkCallback> = progress.as_ref().map(|sink| {
        let sink = sink.clone();
        let run_id = run_id.clone();
        let total_chars = total_chars.clone();
        Arc::new(move |active_engine_label: &str, chunk: &str| {
            let total = total_chars.fetch_add(chunk.chars().count(), Ordering::SeqCst)
                + chunk.chars().count();
            sink(CurateProgressEvent {
                run_id: run_id.clone(),
                phase: "streaming".to_string(),
                engine: active_engine_label.to_string(),
                message: "正在流式生成审编结果…".to_string(),
                chunk: chunk.to_string(),
                total_chars: total,
            });
        }) as FallbackChunkCallback
    });

    emit_phase(
        &engine_label,
        "streaming",
        &format!("正在等待 {engine_label} 输出…"),
        0,
    );

    let inv_out = invoke_with_fallback(
        &data_dir,
        &store,
        SlotRole::Quality,
        engine.as_deref(),
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        on_chunk,
        cancel.clone(),
    )?;
    let chosen_engine = inv_out.engine_used;
    let engine_used = inv_out.engine_display;
    let switched_from = inv_out.switched_from;
    let raw_stdout = inv_out.raw_stdout;
    let raw_stderr = inv_out.raw_stderr;

    emit_phase(
        &engine_used,
        "parsing",
        "引擎输出完成，正在校验并落盘提案…",
        total_chars.load(Ordering::SeqCst),
    );

    let parsed = match parse_curator_output(&raw_stdout) {
        Ok(p) => p,
        Err(err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!("ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
            );
            return Err(format!(
                "{err}（原始输出已保存至 logs/editor_last_error.txt，可切换引擎重试）"
            ));
        }
    };

    let batch_map: HashMap<&str, &Clue> = batch.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut processed_ids: HashSet<String> = HashSet::new();
    let mut created_proposal_ids: Vec<String> = Vec::new();
    let mut dismissed_count = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    let mut step_items: Vec<RunStepItem> = Vec::new();
    if let Some(ref from) = switched_from {
        warnings.push(format!("主用 {from} 受限，已自动切换至 {engine_used}"));
    }

    let mut context_hints: Vec<String> = Vec::new();
    context_hints.push(format!("带入 {} 条待提炼线索", batch.len()));
    let mut batch_projects: Vec<String> = Vec::new();
    for clue in &batch {
        let p = clue.project.trim();
        if !p.is_empty() && !batch_projects.iter().any(|x| x == p) {
            batch_projects.push(p.to_string());
        }
    }
    if !batch_projects.is_empty() {
        let proj_text = if batch_projects.len() <= 3 {
            batch_projects.join("、")
        } else {
            format!(
                "{} 等 {} 个项目",
                batch_projects[..3].join("、"),
                batch_projects.len()
            )
        };
        context_hints.push(format!("涉及项目：{proj_text}"));
    }
    if !existing_notes.is_empty() {
        let titles: Vec<&str> = existing_notes
            .iter()
            .take(3)
            .map(|(_, _, title, _, _)| title.trim())
            .filter(|t| !t.is_empty())
            .collect();
        if !titles.is_empty() {
            let note_text = if existing_notes.len() <= 3 {
                titles.join("、")
            } else {
                format!("{} 等 {} 篇", titles.join("、"), existing_notes.len())
            };
            context_hints.push(format!("参考既有笔记：{note_text}"));
        }
    }
    if !other_note_catalog.is_empty() {
        context_hints.push(format!("附带 {} 篇目录防重", other_note_catalog.len()));
    }
    if !managed_skills_digest.trim().is_empty() {
        let skill_count = managed_skills_digest.lines().count();
        context_hints.push(format!("对照 {skill_count} 个托管 Skills"));
    }
    if !repo_docs_digest.trim().is_empty() {
        context_hints.push("对照绑定仓库文档防重".to_string());
    }

    for action in parsed.actions {
        let valid_cids: Vec<String> = action
            .source_clue_ids
            .into_iter()
            .filter(|id| batch_map.contains_key(id.as_str()) && !processed_ids.contains(id))
            .collect();

        if valid_cids.is_empty() {
            continue;
        }

        let decision_norm = action.decision.trim().to_ascii_lowercase();
        match decision_norm.as_str() {
            "dismiss" | "keep" => {
                let dismiss_reason = if action.reason.trim().is_empty() {
                    "主力模型判定无需成稿".to_string()
                } else {
                    action.reason.trim().to_string()
                };
                for cid in valid_cids {
                    if store.dismiss_clue(&cid).is_ok() {
                        dismissed_count += 1;
                        if let Some(clue) = batch_map.get(cid.as_str()) {
                            let clue_title = if clue.title.trim().is_empty() {
                                clue.summary.trim().to_string()
                            } else {
                                clue.title.trim().to_string()
                            };
                            step_items.push(RunStepItem {
                                action: "归档".to_string(),
                                tone: "neutral".to_string(),
                                title: clue_title,
                                detail: dismiss_reason.clone(),
                                project: clue.project.clone(),
                            });
                        }
                        processed_ids.insert(cid);
                    }
                }
            }
            "promote_skill" => {
                let first_clue = batch_map.get(valid_cids[0].as_str()).copied();
                let project = if !action.project.trim().is_empty() {
                    action.project.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.project.clone())
                        .unwrap_or_else(|| "通用".to_string())
                };
                let Some(ref draft) = action.skill_draft else {
                    warnings.push("promote_skill 动作缺少 skill_draft，已跳过".to_string());
                    continue;
                };
                let slug = sanitize_generated_skill_slug(&draft.slug);
                let skill_md = draft.skill_markdown.trim();
                if slug.is_empty() || skill_md.is_empty() {
                    warnings.push("promote_skill 的 slug 或 skill_markdown 不合法，已跳过".to_string());
                    continue;
                }
                if skill_hub::is_external_read_only_skill(
                    &data_dir,
                    &crate::agent_hub::user_home_dir(),
                    &slug,
                ) {
                    warnings.push(format!(
                        "promote_skill 目标 `{slug}` 为外部安装只读 Skill，已跳过改写"
                    ));
                    continue;
                }
                let existing_skill = skill_hub::read_workflow_skill(&data_dir, &slug).ok();
                let (skill_kind, skill_before) = match existing_skill {
                    Some(existing) => ("修正", existing.content),
                    None => ("新增", String::new()),
                };
                let title = if !draft.title.trim().is_empty() {
                    draft.title.trim().to_string()
                } else if !action.title.trim().is_empty() {
                    action.title.trim().to_string()
                } else {
                    format!("升格工作流 Skill《{slug}》")
                };
                let scene = if !action.scene.trim().is_empty() {
                    action.scene.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.summary.clone())
                        .unwrap_or_else(|| "纯文本反复失灵，升格为可执行工作流 Skill".to_string())
                };
                let trigger_hint = if !draft.trigger_hint.trim().is_empty() {
                    draft.trigger_hint.trim().to_string()
                } else {
                    action.trigger_hint.trim().to_string()
                };
                match store.submit_skill_proposal(
                    &slug,
                    skill_kind,
                    &title,
                    &project,
                    &scene,
                    &skill_before,
                    skill_md,
                    &trigger_hint,
                    Some(&valid_cids),
                    (!action.summary_points.is_empty()).then_some(action.summary_points.as_slice()),
                ) {
                    Ok(prop) => {
                        let detail = if !prop.summary_points.is_empty() {
                            prop.summary_points.join("；")
                        } else {
                            scene.clone()
                        };
                        step_items.push(RunStepItem {
                            action: if skill_kind == "新增" {
                                "新建 Skill".to_string()
                            } else {
                                "升级 Skill".to_string()
                            },
                            tone: "info".to_string(),
                            title: prop.title.clone(),
                            detail,
                            project: prop.project.clone(),
                        });
                        created_proposal_ids.push(prop.id);
                        for cid in valid_cids {
                            processed_ids.insert(cid);
                        }
                    }
                    Err(err) => {
                        warnings.push(format!("升格 Skill《{title}》失败：{err}"));
                    }
                }
            }
            "propose" | "re_route" | "split_scope" | "update" | "delete" => {
                let first_clue = batch_map.get(valid_cids[0].as_str()).copied();
                let project = if !action.project.trim().is_empty() {
                    action.project.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.project.clone())
                        .unwrap_or_else(|| "通用".to_string())
                };
                let title = if !action.title.trim().is_empty() {
                    action.title.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "线索提炼建议".to_string())
                };
                let scene = if !action.scene.trim().is_empty() {
                    action.scene.trim().to_string()
                } else {
                    first_clue
                        .map(|c| c.summary.clone())
                        .unwrap_or_else(|| "由本机 CLI 总编从线索池提炼".to_string())
                };

                let mut note_id = action
                    .target_note_id
                    .trim()
                    .to_string();
                let mut kind = if decision_norm == "delete" {
                    "清理".to_string()
                } else if matches!(decision_norm.as_str(), "re_route" | "split_scope" | "update") {
                    "修正".to_string()
                } else {
                    match action.kind.trim() {
                        "修正" | "新增" | "清理" => action.kind.trim().to_string(),
                        _ => {
                            if note_id.is_empty() {
                                "新增".to_string()
                            } else {
                                "修正".to_string()
                            }
                        }
                    }
                };
                let mut before_text = action.before_text.clone();
                let mut after_text = action.after_text.trim().to_string();

                // Guard against hallucinated target_note_id or missing note_id on DELETE
                if !note_id.is_empty() && !valid_note_ids.contains(&note_id) {
                    if kind == "清理" || decision_norm == "split_scope" {
                        warnings.push(format!(
                            "提案《{title}》引用的目标笔记 `{note_id}` 不存在，已忽略"
                        ));
                        continue;
                    }
                    warnings.push(format!(
                        "提案《{title}》引用的目标笔记 `{note_id}` 不存在，已自动转为新增笔记草稿"
                    ));
                    note_id.clear();
                    kind = "新增".to_string();
                    before_text.clear();
                } else if note_id.is_empty() && (kind == "清理" || decision_norm == "split_scope") {
                    warnings.push(format!("提案《{title}》缺少 target_note_id，已忽略"));
                    continue;
                }

                let target_project_opt = {
                    let tp = action.target_project.trim();
                    if !tp.is_empty() {
                        Some(tp.to_string())
                    } else {
                        None
                    }
                };
                let mut split_note_opt = action.split_note.as_ref().and_then(|sp| {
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
                });
                if decision_norm == "split_scope" && split_note_opt.is_none() {
                    warnings.push(format!("提案《{title}》为 split_scope 但缺少有效 split_note，已忽略"));
                    continue;
                }

                if !note_id.is_empty() {
                    if after_text.is_empty() && (target_project_opt.is_some() || action.pinned.is_some()) && kind == "修正" {
                        if let Ok(existing) = store.read_note(&note_id) {
                            after_text = existing.content;
                        }
                    }
                    let (norm_before, norm_after) = normalize_whole_note_merge_fields(
                        &store,
                        &kind,
                        &note_id,
                        &before_text,
                        &after_text,
                    );
                    before_text = norm_before;
                    after_text = norm_after;
                }

                let chars_before_compress = after_text.chars().count();
                warnings.extend(auto_compress_note_drafts(
                    &store,
                    engine.as_deref(),
                    &title,
                    &kind,
                    &note_id,
                    action.pinned,
                    &mut before_text,
                    &mut after_text,
                    &mut split_note_opt,
                    cancel.as_ref(),
                ));
                let was_compressed =
                    chars_before_compress > after_text.chars().count().saturating_add(40);

                let (step_action, step_tone) = if kind == "清理" {
                    ("清理笔记", "warn")
                } else if kind == "新增" {
                    ("新建笔记", "good")
                } else if decision_norm == "split_scope" {
                    ("拆分笔记", "info")
                } else if decision_norm == "re_route" {
                    ("迁移项目", "info")
                } else if was_compressed {
                    ("精简压缩", "good")
                } else {
                    ("合并更新", "good")
                };

                let make_input = |force_draft: bool| SubmitChangeInput {
                    project: project.clone(),
                    kind: kind.clone(),
                    title: title.clone(),
                    scene: scene.clone(),
                    note_id: if note_id.is_empty() {
                        None
                    } else {
                        Some(note_id.clone())
                    },
                    target_slug: if action.target_slug.trim().is_empty() {
                        None
                    } else {
                        Some(action.target_slug.trim().to_string())
                    },
                    before_text: if before_text.trim().is_empty() {
                        None
                    } else {
                        Some(before_text.clone())
                    },
                    after_text: after_text.clone(),
                    trigger_hint: if action.trigger_hint.trim().is_empty() {
                        None
                    } else {
                        Some(action.trigger_hint.trim().to_string())
                    },
                    force_draft: Some(force_draft),
                    source_clue_ids: Some(valid_cids.clone()),
                    summary_points: if action.summary_points.is_empty() {
                        None
                    } else {
                        Some(action.summary_points.clone())
                    },
                    target_pinned: action.pinned,
                    target_project: target_project_opt.clone(),
                    split_note: split_note_opt.clone(),
                    lifecycle: crate::store::parse_optional_note_lifecycle(
                        action.lifecycle.as_deref(),
                    ),
                };

                match store.submit_change(make_input(false)) {
                    Ok(res) => {
                        for w in &res.self_check.warnings {
                            warnings.push(format!("提案《{title}》：{w}"));
                        }
                        let detail = if !res.proposal.summary_points.is_empty() {
                            res.proposal.summary_points.join("；")
                        } else {
                            scene.clone()
                        };
                        step_items.push(RunStepItem {
                            action: step_action.to_string(),
                            tone: step_tone.to_string(),
                            title: res.proposal.title.clone(),
                            detail,
                            project: res.proposal.project.clone(),
                        });
                        created_proposal_ids.push(res.proposal.id);
                        for cid in valid_cids {
                            processed_ids.insert(cid);
                        }
                    }
                    Err(first_err) => {
                        // Retry as draft if self-check failed so user can inspect in UI
                        match store.submit_change(make_input(true)) {
                            Ok(res) => {
                                warnings.push(format!(
                                    "提案《{title}》以草稿入库，需人工复核自检项：{first_err}"
                                ));
                                let detail = if !res.proposal.summary_points.is_empty() {
                                    res.proposal.summary_points.join("；")
                                } else {
                                    scene.clone()
                                };
                                step_items.push(RunStepItem {
                                    action: step_action.to_string(),
                                    tone: step_tone.to_string(),
                                    title: res.proposal.title.clone(),
                                    detail,
                                    project: res.proposal.project.clone(),
                                });
                                created_proposal_ids.push(res.proposal.id);
                                for cid in valid_cids {
                                    processed_ids.insert(cid);
                                }
                            }
                            Err(second_err) => {
                                warnings.push(format!("提案《{title}》入库失败：{second_err}"));
                            }
                        }
                    }
                }
            }
            other => {
                warnings.push(format!("忽略未知总编决策类型: {other}"));
            }
        }
    }

    Ok(CurateResult {
        processed_count: processed_ids.len(),
        created_proposal_count: created_proposal_ids.len(),
        dismissed_count,
        engine_used,
        switched_from,
        created_proposal_ids,
        warnings,
        context_hints,
        step_items,
    })
}

#[derive(Debug, Deserialize)]
pub(super) struct TriageOutput {
    pub(super) decisions: Vec<TriageDecision>,
}

#[derive(Debug, Deserialize)]
pub(super) struct TriageDecision {
    pub(super) clue_id: String,
    /// "keep" | "dismiss"
    pub(super) verdict: String,
    #[serde(default)]
    pub(super) priority: u8,
    #[serde(default)]
    pub(super) reason: String,
    #[serde(default)]
    pub(super) related_note_id: String,
    #[serde(default)]
    pub(super) related_skill_slug: String,
}

fn triage_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "decisions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "clue_id": { "type": "string" },
                        "verdict": { "type": "string", "enum": ["keep", "dismiss"] },
                        "priority": { "type": "integer", "minimum": 1, "maximum": 5 },
                        "reason": { "type": "string" },
                        "related_note_id": {
                            "type": "string",
                            "description": "若该排障/纠正线索与 existing_notes_index 中某篇已有笔记属于同一坑点的语义复发或补充，填入该精确 note_id；否则填 \"\""
                        },
                        "related_skill_slug": {
                            "type": "string",
                            "description": "若该排障/纠正线索确实暴露了 managed_skills_index 中某工作流 Skill 的漏步/踩坑，填入该精确 slug；否则填 \"\""
                        }
                    },
                    "required": [
                        "clue_id",
                        "verdict",
                        "priority",
                        "reason",
                        "related_note_id",
                        "related_skill_slug"
                    ],
                    "additionalProperties": false
                }
            }
        },
        "required": ["decisions"],
        "additionalProperties": false
    })
}

pub(super) fn parse_triage_output(raw: &str) -> Result<TriageOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("快模型返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<TriageOutput>(trimmed) {
        return Ok(parsed);
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(s) = val.get("result").and_then(|v| v.as_str()) {
            let inner = strip_code_fences(s);
            if let Ok(parsed) = serde_json::from_str::<TriageOutput>(inner) {
                return Ok(parsed);
            }
        }
        if let Some(obj) = val.get("structured_output") {
            if let Ok(parsed) = serde_json::from_value::<TriageOutput>(obj.clone()) {
                return Ok(parsed);
            }
        }
        if let Some(s) = val.get("content").and_then(|v| v.as_str()) {
            let inner = strip_code_fences(s);
            if let Ok(parsed) = serde_json::from_str::<TriageOutput>(inner) {
                return Ok(parsed);
            }
        }
    }
    let unfenced = strip_code_fences(trimmed);
    if let Ok(parsed) = serde_json::from_str::<TriageOutput>(unfenced) {
        return Ok(parsed);
    }
    // 逐个 `{` 使用流式 JSON 反序列化器扫描合法的 TriageOutput，免疫前后说明文字中的其他花括号（如代码片段 `{foo}`）
    for (idx, ch) in unfenced.char_indices() {
        if ch == '{' {
            let mut stream =
                serde_json::Deserializer::from_str(&unfenced[idx..]).into_iter::<TriageOutput>();
            if let Some(Ok(parsed)) = stream.next() {
                return Ok(parsed);
            }
        }
    }
    Err("未能从快模型返回内容中解析出有效的初筛 JSON".to_string())
}

/// 解析「高质量模型（主力/总编）」槽位：支持显式 engine_override，否则读取对称槽位 `quality_engine_id + quality_model`，再回退首个可用连接。

fn clue_is_task_delegation_or_spec(clue: &Clue) -> bool {
    if clue.signal_kind != "用户纠正" {
        return false;
    }
    let body = clue
        .snippet
        .strip_prefix("[用户纠正]\n")
        .unwrap_or(&clue.snippet);
    let user_part = body.split("\n\n[助手结论]").next().unwrap_or(body).trim();
    !user_part.is_empty() && is_task_delegation_or_spec_prompt(user_part)
}

pub(super) fn build_triage_prompt(payload: &Value) -> String {
    format!(
        "{INTERNAL_RUN_MARKER}\n\
你是一名极速、冷静的工程知识库「初筛分诊员」。\n\
请对下面这批原始会话线索逐条判断：哪些值得交给高质量总编深度核实并沉淀进知识库（`keep`），哪些属于噪音应直接静音归档（`dismiss`），并顺手识别是否存在真实的「已有笔记/工作流 Skill 踩坑复发」。\n\n\
## 判定标准\n\
1. 必须 `dismiss`（宁缺毋滥，积极去噪）：\n\
   - 未完结排查过程与中间播报（如「已定位原因，先跑一下单测」「正在运行类型检查/测试/构建/等待结果」「已推送 main」「探针已就绪」）；\n\
   - **已经随代码修复完结的一次性局部业务 Bug 或单次对局/用例现场数据**（如特定坐标、某局 tick 战报、`24/26 通过` 等，这类归宿应是 `git commit` 而非知识库）；\n\
   - **纯复述代码/类型事实与机械规则**：凡仅复述当前仓库函数签名、结构体字段、目录树或配置默认值（读代码即知且无隐蔽陷阱），或可由编译器、类型检查或单测直接拦截且不涉跨会话外部环境陷阱的局部规则，一律 `dismiss`；\n\
   - 当次任务派工单、功能需求规格书或单次发版抬号指令（如「任务：将版本号升至 x.y.z…」「某某功能规格说明」），这类属于一次性任务指令而非跨会话长期规则；\n\
   - 一次性迁移待办清单、偶发环境命令、缺乏跨会话长期复用价值的琐事；\n\
   - 与 `existing_notes_index` 中已有笔记结论完全一致且没有任何新信息（非踩坑复发）；\n\
   - 若历史线索的 `occurred_at` 明显早于相关已有笔记的 `updated_at`，且其所述旧方案/旧路径已被更新的笔记或仓库文档推翻取代，必须判 `dismiss`（已过时历史记录）；\n\
   - 已被绑定仓库 `AGENTS.md / CLAUDE.md`（见 `repo_agent_docs_digest`）或本机已托管 `Skill`（见 `managed_skills_index`）明确涵盖的模块职责、流程或规范（除非暴露了文档未覆盖的新增暗坑或流程漏步）；\n\
   - 明显命中 `user_dismissal_preferences` 中用户反复忽略过的同类噪音。\n\
2. 必须 `keep`（并打 1~5 分，5 分最高）：\n\
   - 代码本身无法自解释且跨会话仍易重犯的架构契约、环境陷阱、工具边界或稳定可复用解决方案（通常 3~5 分）；\n\
   - 用户明确提出的持久规则、偏好、审美/术语红线或避坑要求（通常 4~5 分）；\n\
   - `外部记忆`（如 `tspace_memory` 等）中包含 `existing_notes_index` 尚未覆盖的新增条目或规则（请仔细核对 `snippet_preview` 末尾是否新增了尚未入库的规则，切勿只看首行误杀）；\n\
   - 已有笔记虽已记录但本次再次踩中同一坑点或暴露了遗漏场景（保留 `keep` 以便总编升级原笔记）。\n\
3. 顺手识别复发关联（严格基于真实技术语义，宁空勿猜，绝不按「完成/更新/运行」等通用动词凑数；**单点声明式规则/边界归笔记（`related_note_id`），多步标准操作流程补步归现有工作流 Skill（`related_skill_slug`），二者互斥不要同时填写**）：\n\
   - `related_note_id`：仅当该排障/纠正线索确实与 `existing_notes_index` 中某篇笔记属于**同一技术机制或同一坑点的复发/补充**时，填入该精确 `note_id`；无关或跨项目不相关时必须填 `\"\"`。\n\
   - `related_skill_slug`：仅当该排障/纠正线索确实是在执行或讨论 `managed_skills_index` 中某个具体工作流 Skill 时发生的**漏步、命令过时或流程踩坑**时，填入该精确 `slug`；跨领域无关（如游戏策略代码 vs 社媒发布 CLI）时必须填 `\"\"`。\n\
4. 严禁编造 `clue_id`、`note_id` 或 `slug`；`reason` 用不超过 24 字的简明中文说明理由。\n\
5. 除结构化提交工具 `submit_result`（若当前环境提供）外，严禁调用任何文件读取、搜索或命令执行工具。\n\n\
## 待初筛数据\n\
```json\n{}\n```\n",
        serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string())
    )
}

pub fn triage_pending_clues(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    project_filter: Option<String>,
    max_batch: Option<usize>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<TriageResult, String> {
    triage_pending_clues_with_progress(data_dir, clue_ids, project_filter, max_batch, None, None, cancel)
}

/// 使用快模型（批量初筛）对未初筛待处理线索做批量去噪与优先级打分（支持实时进度推送）：
/// - 过程态废话、一次性琐事、已完全被现有笔记覆盖的线索自动归档（可随时一键恢复）；
/// - 真正有长期复用价值的踩坑/规范/纠偏保留并标记 1..5 优先级，供高质量模型精准提炼。
pub fn triage_pending_clues_with_progress(
    data_dir: PathBuf,
    clue_ids: Option<Vec<String>>,
    project_filter: Option<String>,
    max_batch: Option<usize>,
    run_id: Option<&str>,
    progress: Option<TriageProgressSink>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<TriageResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("快模型初筛线索")?;
    let run_id_owned = run_id.unwrap_or("").to_string();
    let emit = |phase: &str,
                engine: &str,
                message: String,
                processed: usize,
                total: usize,
                kept: usize,
                dismissed: usize,
                percent: u8| {
        if let Some(ref sink) = progress {
            sink(TriageProgressEvent {
                run_id: run_id_owned.clone(),
                phase: phase.to_string(),
                engine: engine.to_string(),
                message,
                processed,
                total,
                kept,
                dismissed,
                percent: percent.min(100),
            });
        }
    };

    let store = SevoStore::open(data_dir.clone())?;
    let batch_limit = max_batch.unwrap_or(MAX_TRIAGE_CLUES_PER_BATCH).clamp(1, 40);

    let pending_all = store.list_clues(Some("pending"))?;
    let proj_clean = project_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "全部");

    let mut pre_dismissed_count = 0usize;
    let mut pre_step_items: Vec<RunStepItem> = Vec::new();
    let batch: Vec<Clue> = match clue_ids {
        Some(ref ids) if !ids.is_empty() => {
            let id_set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
            pending_all
                .into_iter()
                .filter(|c| id_set.contains(c.id.as_str()))
                .take(batch_limit)
                .collect()
        }
        _ => {
            let mut candidates: Vec<Clue> = pending_all
                .into_iter()
                .filter(|c| c.triage_status.trim().is_empty())
                .filter(|c| proj_clean.map(|p| c.project == p).unwrap_or(true))
                .collect();
            candidates.sort_by(|a, b| {
                a.effective_occurred_at()
                    .cmp(b.effective_occurred_at())
                    .then_with(|| a.created_at.cmp(&b.created_at))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let mut filtered = Vec::new();
            for c in candidates {
                if clue_is_task_delegation_or_spec(&c) {
                    if store
                        .apply_clue_triage_with_relations(
                            &c.id,
                            false,
                            0,
                            "派生子会话派单或规格说明",
                            "",
                            "",
                        )
                        .unwrap_or(false)
                    {
                        pre_dismissed_count += 1;
                        let title = if c.title.trim().is_empty() {
                            c.summary.trim().to_string()
                        } else {
                            c.title.trim().to_string()
                        };
                        pre_step_items.push(RunStepItem {
                            action: "归档".to_string(),
                            tone: "neutral".to_string(),
                            title,
                            detail: "派生子会话派单或规格说明".to_string(),
                            project: c.project.clone(),
                        });
                    }
                    continue;
                }
                filtered.push(c);
                if filtered.len() >= batch_limit {
                    break;
                }
            }
            filtered
        }
    };

    if batch.is_empty() {
        if pre_dismissed_count > 0 {
            let _ = store.refresh_rsi_diagnostics();
            emit(
                "done",
                "rule-filter",
                format!("初筛完成：保留 0 条 · 规则过滤归档 {pre_dismissed_count} 条"),
                pre_dismissed_count,
                pre_dismissed_count,
                0,
                pre_dismissed_count,
                100,
            );
            return Ok(TriageResult {
                scanned_count: pre_dismissed_count,
                kept_count: 0,
                dismissed_count: pre_dismissed_count,
                engine_used: "rule-filter".to_string(),
                switched_from: None,
                warnings: Vec::new(),
                context_hints: vec![
                    format!("输入 {pre_dismissed_count} 条待初筛线索"),
                    "前置规则过滤直接归档".to_string(),
                ],
                step_items: pre_step_items,
            });
        }
        return Err("当前没有未初筛的待处理线索".to_string());
    }

    let chosen_engine = resolve_fast_engine(&store)?;
    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id.clone()
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };
    let batch_total = batch.len();
    emit(
        "preparing",
        &engine_used,
        format!("正在组装本批 {batch_total} 条线索与项目索引…"),
        0,
        batch_total,
        0,
        0,
        10,
    );

    // 收集相关项目的现有笔记标题 + 触发场景（仅轻量索引，不传全文，保证快模型极速省 Token）
    let mut projects_in_batch: Vec<String> = Vec::new();
    for c in &batch {
        if !projects_in_batch.iter().any(|p| p == &c.project) {
            projects_in_batch.push(c.project.clone());
        }
    }
    if !projects_in_batch.iter().any(|p| p == "通用") {
        projects_in_batch.push("通用".to_string());
    }

    let mut existing_index: Vec<Value> = Vec::new();
    let mut valid_note_ids: HashSet<String> = HashSet::new();
    for proj in &projects_in_batch {
        if let Ok(notes) = store.search_notes(None, Some("personal"), Some(proj)) {
            for n in notes.into_iter().take(25) {
                if valid_note_ids.insert(n.id.clone()) {
                    existing_index.push(json!({
                        "note_id": n.id,
                        "project": n.project,
                        "title": n.title,
                        "trigger_hint": n.trigger_hint,
                        "updated_at": n.updated_at,
                    }));
                }
            }
        }
    }

    let home = crate::agent_hub::user_home_dir();
    let managed_skills = skill_hub::list_editable_skill_summaries(&data_dir, &home);
    let mut canonical_skill_by_lower: HashMap<String, String> = HashMap::new();
    let skills_index: Vec<Value> = managed_skills
        .into_iter()
        .take(30)
        .map(|(slug, name, description)| {
            canonical_skill_by_lower.insert(slug.to_ascii_lowercase(), slug.clone());
            json!({
                "slug": slug,
                "name": name,
                "description": truncate_chars(&description, 160),
            })
        })
        .collect();

    let dismissal_feedback = store.list_dismissal_feedback(10).unwrap_or_default();
    let dismissed_rsi_pairs_vec = store.list_recent_dismissed_rsi_pairs(24);
    let dismissed_rsi_pairs_set = store.list_dismissed_rsi_pairs_pub();
    let feedback_json: Vec<Value> = dismissal_feedback
        .iter()
        .map(|f| {
            json!({
                "project": f.project,
                "kind": f.kind,
                "title": f.title,
            })
        })
        .collect();

    let clues_json: Vec<Value> = batch
        .iter()
        .map(|c| {
            json!({
                "clue_id": c.id,
                "project": c.project,
                "signal_kind": c.signal_kind,
                "occurred_at": c.effective_occurred_at(),
                "title": c.title,
                "summary": c.summary,
                "snippet_preview": truncate_chars(&c.snippet, 380),
                "anchors": c.anchors.iter().take(5).collect::<Vec<_>>(),
            })
        })
        .collect();

    let repo_docs_digest = collect_repo_agent_docs_digest(&store, &projects_in_batch, 1800);
    let current_time = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let payload = json!({
        "current_time": current_time,
        "clues": clues_json,
        "existing_notes_index": existing_index,
        "managed_skills_index": skills_index,
        "repo_agent_docs_digest": repo_docs_digest,
        "user_dismissal_preferences": feedback_json,
        "dismissed_recurrence_pairs": dismissed_rsi_pairs_vec,
    });

    let prompt = build_triage_prompt(&payload);

    let tmp_dir = std::env::temp_dir().join(format!(
        "sevo-triage-{}-{}",
        std::process::id(),
        Local::now().timestamp_millis()
    ));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建快模型初筛临时工作目录失败: {e}"))?;
    let _tmp_guard = TempDirGuard {
        path: tmp_dir.clone(),
    };

    let schema_val = triage_output_schema();
    let schema_compact = serde_json::to_string(&schema_val)
        .map_err(|e| format!("序列化初筛 Schema 失败: {e}"))?;
    let schema_path = tmp_dir.join("triage_schema.json");
    fs::write(&schema_path, &schema_compact)
        .map_err(|e| format!("写入初筛 Schema 失败: {e}"))?;

    emit(
        "calling_model",
        &engine_used,
        format!("已发送 {batch_total} 条线索至快模型，等待分级判定…"),
        0,
        batch_total,
        0,
        0,
        30,
    );

    let inv_out = match invoke_with_fallback(
        &data_dir,
        &store,
        SlotRole::Fast,
        None,
        &tmp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        cancel,
    ) {
        Ok(res) => res,
        Err(err) => {
            emit("error", &engine_used, err.clone(), 0, batch_total, 0, 0, 100);
            return Err(err);
        }
    };
    let chosen_engine = inv_out.engine_used;
    let engine_used = inv_out.engine_display;
    let switched_from = inv_out.switched_from;
    let raw_out = inv_out.raw_stdout;
    let raw_err = inv_out.raw_stderr;

    emit(
        "parsing",
        &engine_used,
        "已收到模型响应，正在解析分级结果…".to_string(),
        0,
        batch_total,
        0,
        0,
        75,
    );

    let parsed = match parse_triage_output(&raw_out) {
        Ok(p) => p,
        Err(parse_err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!(
                    "triage parse_err={parse_err}\n--- stdout ---\n{raw_out}\n--- stderr ---\n{raw_err}"
                ),
            );
            let msg = format!(
                "快模型初筛返回格式解析失败（已记录日志到 ~/.sevo/logs/editor_last_error.txt）：{parse_err}"
            );
            emit("error", &engine_used, msg.clone(), 0, batch_total, 0, 0, 100);
            return Err(msg);
        }
    };

    let batch_map: HashMap<&str, &Clue> = batch.iter().map(|c| (c.id.as_str(), c)).collect();
    let valid_ids: HashSet<&str> = batch_map.keys().copied().collect();
    let mut handled: HashSet<String> = HashSet::new();
    let mut kept_count = 0usize;
    let mut dismissed_count = 0usize;
    let mut warnings = Vec::new();
    let mut step_items = pre_step_items;
    if let Some(ref from) = switched_from {
        warnings.push(format!("主用 {from} 受限，已自动切换至 {engine_used}"));
    }

    let mut context_hints: Vec<String> = Vec::new();
    context_hints.push(format!(
        "输入 {} 条待初筛线索",
        batch.len() + pre_dismissed_count
    ));
    let mut batch_clue_projects: Vec<String> = Vec::new();
    for c in &batch {
        let p = c.project.trim();
        if !p.is_empty() && !batch_clue_projects.iter().any(|x| x == p) {
            batch_clue_projects.push(p.to_string());
        }
    }
    if !batch_clue_projects.is_empty() {
        let proj_text = if batch_clue_projects.len() <= 3 {
            batch_clue_projects.join("、")
        } else {
            format!(
                "{} 等 {} 个项目",
                batch_clue_projects[..3].join("、"),
                batch_clue_projects.len()
            )
        };
        context_hints.push(format!("覆盖项目：{proj_text}"));
    }
    if !existing_index.is_empty() {
        context_hints.push(format!("对照 {} 篇既有笔记索引", existing_index.len()));
    }
    if !skills_index.is_empty() {
        context_hints.push(format!("对照 {} 个托管 Skills", skills_index.len()));
    }

    for dec in parsed.decisions {
        let cid = dec.clue_id.trim();
        if !valid_ids.contains(cid) || !handled.insert(cid.to_string()) {
            continue;
        }
        let verdict = dec.verdict.trim().to_ascii_lowercase();
        let reason = if dec.reason.trim().is_empty() {
            if verdict == "keep" {
                "快模型初筛保留".to_string()
            } else {
                "快模型初筛判定低价值噪音".to_string()
            }
        } else {
            dec.reason.trim().to_string()
        };
        let rel_note_id = {
            let candidate = dec.related_note_id.trim();
            let dismissed_pair =
                dismissed_rsi_pairs_set.contains(&format!("{cid}:{}", candidate.to_ascii_lowercase()));
            if !candidate.is_empty() && valid_note_ids.contains(candidate) && !dismissed_pair {
                candidate.to_string()
            } else {
                String::new()
            }
        };
        let rel_skill_slug = {
            let candidate = dec.related_skill_slug.trim().to_ascii_lowercase();
            let dismissed_pair = dismissed_rsi_pairs_set.contains(&format!("{cid}:{candidate}"));
            if dismissed_pair {
                String::new()
            } else {
                canonical_skill_by_lower
                    .get(&candidate)
                    .cloned()
                    .unwrap_or_default()
            }
        };
        let final_note_id = if !rel_skill_slug.is_empty() {
            String::new()
        } else {
            rel_note_id
        };
        let clue_opt = batch_map.get(cid).copied();
        let clue_title = clue_opt
            .map(|c| {
                if c.title.trim().is_empty() {
                    c.summary.trim().to_string()
                } else {
                    c.title.trim().to_string()
                }
            })
            .unwrap_or_else(|| cid.to_string());
        let clue_project = clue_opt.map(|c| c.project.clone()).unwrap_or_default();
        match verdict.as_str() {
            "keep" => {
                let prio = if dec.priority == 0 { 3 } else { dec.priority.clamp(1, 5) };
                if store.apply_clue_triage_with_relations(
                    cid,
                    true,
                    prio,
                    &reason,
                    &final_note_id,
                    &rel_skill_slug,
                )? {
                    kept_count += 1;
                    step_items.push(RunStepItem {
                        action: "保留".to_string(),
                        tone: "good".to_string(),
                        title: clue_title,
                        detail: reason.clone(),
                        project: clue_project,
                    });
                }
            }
            "dismiss" => {
                if store.apply_clue_triage_with_relations(
                    cid,
                    false,
                    0,
                    &reason,
                    &final_note_id,
                    &rel_skill_slug,
                )? {
                    dismissed_count += 1;
                    step_items.push(RunStepItem {
                        action: "归档".to_string(),
                        tone: "neutral".to_string(),
                        title: clue_title,
                        detail: reason.clone(),
                        project: clue_project,
                    });
                }
            }
            other => {
                warnings.push(format!("忽略未知初筛判定 `{other}` (clue={cid})"));
            }
        }
        let processed = handled.len();
        let pct = 78 + ((processed * 20) / batch_total.max(1)).min(20) as u8;
        emit(
            "saving",
            &engine_used,
            format!("正在落盘分级结果 ({processed}/{batch_total})…"),
            processed,
            batch_total,
            kept_count,
            dismissed_count,
            pct,
        );
    }

    let missing_count = batch.len().saturating_sub(handled.len());
    if missing_count > 0 {
        warnings.push(format!(
            "有 {missing_count} 条线索未被快模型覆盖，已保持原待处理状态"
        ));
    }

    let total_scanned = batch.len() + pre_dismissed_count;
    let total_dismissed = dismissed_count + pre_dismissed_count;
    if kept_count > 0 || total_dismissed > 0 {
        let _ = store.refresh_rsi_diagnostics();
    }
    emit(
        "done",
        &engine_used,
        format!("初筛完成：保留 {kept_count} 条 · 去噪归档 {total_dismissed} 条"),
        batch_total,
        batch_total,
        kept_count,
        total_dismissed,
        100,
    );

    Ok(TriageResult {
        scanned_count: total_scanned,
        kept_count,
        dismissed_count: total_dismissed,
        engine_used,
        switched_from,
        warnings,
        context_hints,
        step_items,
    })
}

