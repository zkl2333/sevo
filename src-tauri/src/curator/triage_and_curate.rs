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
    Clue, CurateProgressEvent, CurateResult, DismissalFeedbackItem, SubmitChangeInput,
    TriageProgressEvent, TriageResult,
};
use crate::skill_hub;
use crate::store::{parse_local_datetime, truncate_chars, SevoStore};
use super::*;
use super::engines::{invoke_curator_cli, resolve_fast_engine, resolve_quality_engine, save_editor_error_log};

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
                            "enum": ["propose", "dismiss"]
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
    Vec<(String, String, String, String)>, // existing_notes: (id, project, title, content)
    Vec<(String, String, String, String)>, // other_note_catalog: (id, project, title, trigger_hint)
    HashSet<String>,                       // valid_note_ids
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
    let mut existing_notes: Vec<(String, String, String, String)> = Vec::new();

    fn try_add_full(
        store: &SevoStore,
        note_id: &str,
        max_full: usize,
        selected_ids: &mut HashSet<String>,
        valid_note_ids: &mut HashSet<String>,
        existing_notes: &mut Vec<(String, String, String, String)>,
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
                existing_notes.push((detail.id, detail.project, detail.title, detail.content));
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

    let mut other_note_catalog: Vec<(String, String, String, String)> = Vec::new();
    for s in all_summaries {
        if !selected_ids.contains(&s.id) {
            other_note_catalog.push((s.id, s.project, s.title, s.trigger_hint));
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
    if max_chars == 0 {
        return String::new();
    }
    let summaries = skill_hub::list_managed_skill_summaries(data_dir);
    if summaries.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = summaries
        .into_iter()
        .map(|(slug, name, desc)| {
            let clean_desc = truncate_chars(desc.trim(), 120);
            if clean_desc.is_empty() {
                format!("- `{slug}` · {name}")
            } else {
                format!("- `{slug}` · {name}: {clean_desc}")
            }
        })
        .collect();
    truncate_chars(&lines.join("\n"), max_chars)
}

#[allow(dead_code)]
fn build_curator_prompt(
    clues: &[Clue],
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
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
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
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
    existing_notes: &[(String, String, String, String)], // (id, project, title, snippet)
    other_note_catalog: &[(String, String, String, String)], // (id, project, title, trigger_hint)
    dismissal_feedback: &[DismissalFeedbackItem],
    dismissed_rsi_pairs: &[String],
    repo_docs_digest: &str,
    managed_skills_digest: &str,
) -> String {
    let mut prompt = String::with_capacity(8192);
    prompt.push_str(&format!("<!-- {INTERNAL_RUN_MARKER} -->\n"));
    prompt.push_str("你是 Sevo 知识库总编。请严格审阅下方待提炼的原始线索，仅输出符合 JSON Schema 的纯 JSON 对象，不要输出任何额外解释。\n\n");
    prompt.push_str("## 审编规则（四态整篇归并：ADD | UPDATE | DELETE | NOOP）\n");
    prompt.push_str("1. **NOOP（`decision: \"dismiss\"`）**：已被现有笔记覆盖、或属于已随代码修毕的一次性局部业务 Bug、特定战局坐标/Tick/测试通过率快照（如 `24/26 通过`）、未验证完毕的猜测、过程态播报与空洞复述报错，必须果断 `decision: \"dismiss\"`！凡仅复述当前仓库函数签名、结构体字段、目录树或配置默认值（读代码即知且无隐蔽陷阱），以及可由编译器、类型检查或单测直接拦截且不涉跨会话外部环境陷阱的局部规则，也一律 `decision: \"dismiss\"`。**凡已被绑定仓库 `AGENTS.md / CLAUDE.md` 或本机已托管 `Skill` 明确涵盖的模块职责、流程或规范，一律判 `decision: \"dismiss\"`（修订已有笔记时同步删去已被仓库文档覆盖的重复段落），严禁把仓库自带文档重复抄入笔记库。**若目标旧笔记已涵盖该核心规则或机制结论，本次线索仅是同义复述、另一处常规命中或无关大局的边角细节补充（既未推翻旧结论，也未暴露会导致踩坑的关键漏步），必须果断判 `decision: \"dismiss\"` 静默归档，严禁为凑字数反复微调重写已有笔记！`dismiss` 时 `kind` 填 `\"不适用\"`，其余提案字段（含 `trigger_hint`）留空字符串 `\"\"`，并在 `reason` 中简述丢弃原因。\n");
    prompt.push_str("2. **严禁错归 `通用`**：凡涉及特定项目仓库、特定业务模块（如特定业务模块、专有页面组件或特定仓库内部约定等）的经验，必须归入对应项目名，严禁塞进 `\"通用\"`；`\"通用\"` 仅限跨任何同技术栈项目都成立的纯工具/语言/协作规范。\n");
    prompt.push_str("3. **ADD（`decision: \"propose\"`, `kind: \"新增\"`）**：仅在下方全文与目录中**完全没有**同主题笔记时新建；`target_note_id` 与 `before_text` 均传 `\"\"`，`after_text` 输出精炼高密度 Markdown（含 `# 标题`，≤450 字），`trigger_hint` 用一句简短的话（≤38 字）概括适用场景。\n");
    prompt.push_str("4. **UPDATE（`decision: \"propose\"`, `kind: \"修正\"`）— 整篇归并，禁止手抄子串**：命中已有同主题笔记时指定 `target_note_id`，**不要再摘抄局部片段填 `before_text`（`before_text` 统一传 `\"\"`）**，直接在 `after_text` 中输出将新知识融入原笔记、合并重复项、删去过时语句后的**整篇完整新版 Markdown（含 `# 标题`，总长 ≤550 字）**，并给出概括**整篇笔记**适用场景的 `trigger_hint`（≤38 字）。修订已有中文笔记时，未涉变更的段落尽量保持原表述，避免制造冗余改动对比；遇到复发坑点或规则修订时，保持整篇精炼高密度，优先点明根因边界而非叠加感叹号、重复警告或长篇叮嘱。\n");
    prompt.push_str("5. **DELETE（`decision: \"propose\"`, `kind: \"清理\"`）**：当新事实证明某篇旧笔记已完全过时、错误或已被新机制彻底取代应当移除时，指定 `target_note_id`，`before_text` 传 `\"\"`，`after_text` 传 `\"\"`，生成整篇清理归档提案！\n");
    prompt.push_str("6. **Note → Skill 升维提示**：若某篇规范包含明确可执行命令或多步核查清单且适合跨会话固定执行，可在 `scene` 中简要注明“可考虑进一步提炼为工作流 Skill”。\n");
    prompt.push_str("7. **写作规范**：结论先行、保留真实源码路径/字段名/日志索引；每条待处理线索 ID 必须恰好归入某一条 `propose` 或 `dismiss` 动作的 `source_clue_ids` 中。\n");
    prompt.push_str("8. 对照下方「用户近期忽略记录」与「用户标记无关对照对」：若线索命中同类噪音则直接 `dismiss`；被用户标记无关的对照对严禁再强行关联。\n");
    prompt.push_str("9. **改动要点（`summary_points`）**：每条 `propose` 动作均应附带 2~3 条简明中文 `summary_points`（每条 ≤40 字），直接点明新增、修订或删除的核心内容（`dismiss` 时传 `[]`）。\n");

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
        for (id, project, title, snippet) in existing_notes {
            prompt.push_str(&format!(
                "### [{project}] {title} (note_id: `{id}`)\n```\n{}\n```\n",
                truncate_chars(snippet, 1200)
            ));
        }
    }

    if !other_note_catalog.is_empty() {
        prompt.push_str("\n## 同项目与通用其余已有笔记目录（防重复新建；命中同主题请用 kind=\"修正\" 关联对应 note_id）\n");
        for (id, project, title, trigger_hint) in other_note_catalog {
            prompt.push_str(&format!(
                "- [{project}] {title} (note_id: `{id}`) — {}\n",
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
        prompt.push_str(&format!(
            "- **clue_id**: `{}`\n  - 来源: `{}` | 信号: `{}` | 项目: `{}`\n{}  - 标题: {}\n  - 摘要: {}\n  - 锚点: {}\n  - 摘录:\n```\n{}\n```\n",
            clue.id,
            clue.source,
            clue.signal_kind,
            clue.project,
            related_line,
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

/// 高价值与同项目聚批优先出队：
/// 按 `(score DESC, created_at DESC, id ASC)` 排序，优先挑选与榜首线索同项目的线索，不足 `limit` 再按全局得分序补齐。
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
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let primary_project = ranked[0].1.project.trim();
    let mut selected = Vec::with_capacity(limit.min(ranked.len()));
    let mut seen_ids = HashSet::new();

    for (_, c) in &ranked {
        if selected.len() >= limit {
            break;
        }
        if c.project.trim() == primary_project && seen_ids.insert(c.id.clone()) {
            selected.push(c.id.clone());
        }
    }

    if selected.len() < limit {
        for (_, c) in &ranked {
            if selected.len() >= limit {
                break;
            }
            if c.project.trim() != primary_project && seen_ids.insert(c.id.clone()) {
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

    let prompt = build_curator_prompt_with_context(
        &batch,
        &existing_notes,
        &other_note_catalog,
        &dismissal_feedback,
        &dismissed_rsi_pairs,
        &repo_docs_digest,
        &managed_skills_digest,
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
    let on_chunk: Option<StreamChunkCallback> = progress.as_ref().map(|sink| {
        let sink = sink.clone();
        let run_id = run_id.clone();
        let engine_label = engine_label.clone();
        let total_chars = total_chars.clone();
        Arc::new(move |chunk: &str| {
            let total = total_chars.fetch_add(chunk.chars().count(), Ordering::SeqCst)
                + chunk.chars().count();
            sink(CurateProgressEvent {
                run_id: run_id.clone(),
                phase: "streaming".to_string(),
                engine: engine_label.clone(),
                message: "正在流式生成审编结果…".to_string(),
                chunk: chunk.to_string(),
                total_chars: total,
            });
        }) as StreamChunkCallback
    });

    emit_phase(
        &engine_label,
        "streaming",
        &format!("正在等待 {engine_label} 输出…"),
        0,
    );

    let (raw_stdout, raw_stderr) = match invoke_curator_cli(
        &chosen_engine,
        &temp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        on_chunk,
        cancel.clone(),
    ) {
        Ok(out) => out,
        Err(err) => {
            if !err.contains("取消") {
                save_editor_error_log(&data_dir, &chosen_engine.id, &err);
            }
            return Err(err);
        }
    };

    emit_phase(
        &engine_label,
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

    for action in parsed.actions {
        let valid_cids: Vec<String> = action
            .source_clue_ids
            .into_iter()
            .filter(|id| batch_map.contains_key(id.as_str()) && !processed_ids.contains(id))
            .collect();

        if valid_cids.is_empty() {
            continue;
        }

        match action.decision.trim().to_ascii_lowercase().as_str() {
            "dismiss" => {
                for cid in valid_cids {
                    if store.dismiss_clue(&cid).is_ok() {
                        dismissed_count += 1;
                        processed_ids.insert(cid);
                    }
                }
            }
            "propose" => {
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
                let mut kind = match action.kind.trim() {
                    "修正" | "新增" | "清理" => action.kind.trim().to_string(),
                    _ => {
                        if note_id.is_empty() {
                            "新增".to_string()
                        } else {
                            "修正".to_string()
                        }
                    }
                };
                let mut before_text = action.before_text.clone();
                let mut after_text = action.after_text.trim().to_string();

                // Guard against hallucinated target_note_id or missing note_id on DELETE
                if !note_id.is_empty() && !valid_note_ids.contains(&note_id) {
                    if kind == "清理" {
                        warnings.push(format!(
                            "提案《{title}》引用的待清理笔记 `{note_id}` 不存在，已忽略"
                        ));
                        continue;
                    }
                    warnings.push(format!(
                        "提案《{title}》引用的目标笔记 `{note_id}` 不存在，已自动转为新增笔记草稿"
                    ));
                    note_id.clear();
                    kind = "新增".to_string();
                    before_text.clear();
                } else if note_id.is_empty() && kind == "清理" {
                    warnings.push(format!("提案《{title}》为清理型但未指定 target_note_id，已忽略"));
                    continue;
                }

                if !note_id.is_empty() {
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
                };

                match store.submit_change(make_input(false)) {
                    Ok(res) => {
                        for w in &res.self_check.warnings {
                            warnings.push(format!("提案《{title}》：{w}"));
                        }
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

    let engine_used = if chosen_engine.model.trim().is_empty() {
        chosen_engine.id
    } else {
        format!("{} ({})", chosen_engine.id, chosen_engine.model.trim())
    };

    Ok(CurateResult {
        processed_count: processed_ids.len(),
        created_proposal_count: created_proposal_ids.len(),
        dismissed_count,
        engine_used,
        created_proposal_ids,
        warnings,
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
            let mut filtered = Vec::new();
            for c in pending_all
                .into_iter()
                .filter(|c| c.triage_status.trim().is_empty())
                .filter(|c| proj_clean.map(|p| c.project == p).unwrap_or(true))
            {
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
                warnings: Vec::new(),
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
                    }));
                }
            }
        }
    }

    let managed_skills = skill_hub::list_managed_skill_summaries(&data_dir);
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
                "title": c.title,
                "summary": c.summary,
                "snippet_preview": truncate_chars(&c.snippet, 380),
                "anchors": c.anchors.iter().take(5).collect::<Vec<_>>(),
            })
        })
        .collect();

    let repo_docs_digest = collect_repo_agent_docs_digest(&store, &projects_in_batch, 1800);
    let payload = json!({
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

    let (raw_out, raw_err) = match invoke_curator_cli(
        &chosen_engine,
        &tmp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        cancel,
    ) {
        Ok(res) => res,
        Err(err) => {
            save_editor_error_log(&data_dir, &chosen_engine.id, &err);
            emit("error", &engine_used, err.clone(), 0, batch_total, 0, 0, 100);
            return Err(err);
        }
    };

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

    let valid_ids: HashSet<&str> = batch.iter().map(|c| c.id.as_str()).collect();
    let mut handled: HashSet<String> = HashSet::new();
    let mut kept_count = 0usize;
    let mut dismissed_count = 0usize;
    let mut warnings = Vec::new();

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
        warnings,
    })
}

