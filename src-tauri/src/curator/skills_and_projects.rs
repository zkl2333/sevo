use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use chrono::Local;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::collector::INTERNAL_RUN_MARKER;
use crate::models::{
    DiscoveredRepo,
    ProjectOrganizePlan, ProjectOrganizeSuggestion, SelfHealResult,
};
use crate::rsi;
use crate::skill_hub;
use crate::store::{truncate_chars, SevoStore};
use super::*;
use super::engines::save_editor_error_log;
use super::fallback::{invoke_with_fallback, resolve_slot_chain, SlotRole};
use super::triage_and_curate::{extract_json_object_slice, strip_code_fences};

#[derive(Debug, Deserialize)]
struct RawSkillHealOutput {
    #[serde(default)]
    title: String,
    #[serde(default, alias = "triggerHint")]
    trigger_hint: String,
    #[serde(default)]
    scene: String,
    #[serde(default, alias = "skillMarkdown")]
    skill_markdown: String,
    #[serde(default, alias = "summaryPoints")]
    summary_points: Vec<String>,
}

fn skill_heal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "trigger_hint", "scene", "skill_markdown"],
        "properties": {
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "skill_markdown": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            }
        }
    })
}

fn parse_skill_heal_output(raw: &str) -> Result<RawSkillHealOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSkillHealOutput>(trimmed) {
        if !parsed.skill_markdown.trim().is_empty() {
            return Ok(parsed);
        }
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_skill_heal_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_skill_heal_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的 Skill 自愈修订 JSON".to_string())
}

#[derive(Debug, Deserialize)]
struct RawSynthesizeSkillOutput {
    #[serde(default)]
    eligible: bool,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default, alias = "triggerHint")]
    trigger_hint: String,
    #[serde(default)]
    scene: String,
    #[serde(default, alias = "skillMarkdown")]
    skill_markdown: String,
    #[serde(default, alias = "summaryPoints")]
    summary_points: Vec<String>,
}

fn synthesize_skill_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["eligible", "reason", "slug", "title", "trigger_hint", "scene", "skill_markdown"],
        "properties": {
            "eligible": { "type": "boolean" },
            "reason": { "type": "string" },
            "slug": { "type": "string" },
            "title": { "type": "string" },
            "trigger_hint": { "type": "string" },
            "scene": { "type": "string" },
            "skill_markdown": { "type": "string" },
            "summary_points": {
                "type": "array",
                "items": { "type": "string" }
            }
        }
    })
}

fn parse_synthesize_skill_output(raw: &str) -> Result<RawSynthesizeSkillOutput, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 引擎返回为空".to_string());
    }
    if let Ok(parsed) = serde_json::from_str::<RawSynthesizeSkillOutput>(trimmed) {
        return Ok(parsed);
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["result", "text", "content", "output", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
                if let Ok(parsed) = parse_synthesize_skill_output(s) {
                    return Ok(parsed);
                }
            }
        }
    }
    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_synthesize_skill_output(slice) {
                return Ok(parsed);
            }
        }
    }
    Err("未能从 AI 输出中解析出合法的工作流 Skill 提炼 JSON".to_string())
}

pub(super) fn sanitize_generated_skill_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if let Some(stripped) = trimmed.strip_prefix("sevo-") {
        stripped.trim_matches('-').to_string()
    } else {
        trimmed
    }
}

/// RSI 工作流 Skill 自愈闭环：针对锚点失效、流程踩坑复发或触发重叠，调用总编模型生成新版 SKILL.md 提案等待人工审批
pub fn self_heal_rsi_skill(
    data_dir: PathBuf,
    slug: &str,
    issue_kind: &str,
    clue_id: Option<&str>,
    overlap_slug: Option<&str>,
    preferred_engine: Option<&str>,
) -> Result<SelfHealResult, String> {
    let clean_slug = slug.trim().to_ascii_lowercase();
    let home = crate::agent_hub::user_home_dir();
    if skill_hub::is_external_read_only_skill(&data_dir, &home, &clean_slug) {
        return Err(skill_hub::EXTERNAL_READONLY_GUARD_MSG.to_string());
    }
    let _guard = SingleFlightGuard::acquire_labeled("升级工作流 Skill")?;
    let store = SevoStore::open(data_dir.clone())?;
    let detail = skill_hub::read_workflow_skill(&data_dir, &clean_slug)?;
    if detail.read_only {
        return Err(skill_hub::EXTERNAL_READONLY_GUARD_MSG.to_string());
    }
    let _ = resolve_slot_chain(&store, SlotRole::Quality, preferred_engine)?;

    let mut repo_dirs: Vec<String> = Vec::new();
    if let Ok(groups) = store.list_project_mappings() {
        for g in groups {
            for p in g.paths {
                if p.exists {
                    repo_dirs.push(p.dir_path);
                }
            }
        }
    }
    repo_dirs.sort();
    repo_dirs.dedup();

    let heal_kind = issue_kind.trim();
    let mut context_block = String::new();
    let mut linked_clue_ids: Vec<String> = Vec::new();

    match heal_kind {
        "stale_anchor" => {
            let missing = rsi::find_missing_anchors(&detail.content, &repo_dirs);
            context_block.push_str("## 体检问题类型：Skill 引用的源码/脚本锚点失效\n");
            if missing.is_empty() {
                context_block.push_str("请检查 SKILL.md 中引用的脚本、配置或源码路径，移除已失效路径并替换为当前仓库真实路径或通用说明。\n");
            } else {
                context_block.push_str("以下路径在已绑定本地仓库中不存在：\n");
                for m in &missing {
                    context_block.push_str(&format!("- `{m}`\n"));
                }
                context_block.push_str("请在修订后的 SKILL.md 中修正或移除过时路径引用，保证步骤仍然可直接执行。\n");
            }
        }
        "post_use_correction" => {
            context_block.push_str("## 体检问题类型：工作流踩坑复发（需将避坑防错检查补入 SOP）\n");
            if let Some(cid) = clue_id.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(clues) = store.list_clues(Some("all")) {
                    if let Some(clue) = clues.into_iter().find(|c| c.id == cid) {
                        linked_clue_ids.push(clue.id.clone());
                        context_block.push_str(&format!(
                            "- 关联纠正/报错线索：{}\n- 摘要：{}\n- 涉及锚点：{}\n",
                            clue.title,
                            clue.summary,
                            rsi::clean_clue_anchors(&clue.anchors).join(", ")
                        ));
                        if !clue.snippet.trim().is_empty() {
                            context_block.push_str(&format!(
                                "- 现场片段：\n```\n{}\n```\n",
                                truncate_chars(&clue.snippet, 1000)
                            ));
                        }
                    }
                }
            }
        }
        "overlap" => {
            context_block.push_str("## 体检问题类型：与另一工作流 Skill 触发描述高度重叠\n");
            if let Some(other_slug) = overlap_slug.map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(other) = skill_hub::read_workflow_skill(&data_dir, other_slug) {
                    context_block.push_str(&format!(
                        "- 重叠兄弟 Skill: `{}` ({})\n- 兄弟 Skill 当前触发描述：{}\n- 兄弟 Skill 摘要：\n```markdown\n{}\n```\n",
                        other.slug,
                        other.name,
                        other.description,
                        truncate_chars(&other.content, 1000)
                    ));
                }
            }
            context_block.push_str("请收紧并明确当前 Skill 的 YAML frontmatter `description` 触发条件与「何时不用」边界，避免与兄弟 Skill 误触发。\n");
        }
        other => {
            return Err(format!(
                "不支持的 Skill 自愈类型: {other}（仅支持 stale_anchor / post_use_correction / overlap；镜像漂移请直接执行一键同步）"
            ));
        }
    }

    let mut prompt = String::new();
    prompt.push_str(&format!(
        "{INTERNAL_RUN_MARKER}\n你是 Sevo 工作流 Skill 自愈总编。请针对以下客观体检问题，对现有 `SKILL.md` 进行精准修订，输出完整、可直接落地的新版 `SKILL.md`（保留或完善 YAML frontmatter 的 `name` 与 `description`），严禁返回 JSON 以外的解释文字。\n\n## 撰写与 Diff 纪律\n1. **中文撰写规范**：默认情况下，`SKILL.md` 的各级标题、适用场景、执行步骤、避坑红线以及 YAML frontmatter 的 `description` **必须统一使用简明清晰的中文撰写**（CLI 命令、参数标志、路径、环境变量与代码标识符保持反引号英文原样）；若原 `SKILL.md` 为英文，本次一并整理为结构清晰的精炼中文版（≤150 行）。\n2. **最小改动纪律**：若原 `SKILL.md` 已是中文，未涉及本次问题的原有章节必须**逐字保留原文**，严禁无故改写措辞制造整篇冗余 Diff！\n\n"
    ));
    prompt.push_str(&format!(
        "## 目标工作流 Skill\n- slug: `{}`\n- name: {}\n- 当前触发描述: {}\n",
        detail.slug, detail.name, detail.description
    ));
    prompt.push_str(&format!(
        "\n### 当前 SKILL.md 全文\n```markdown\n{}\n```\n\n",
        truncate_chars(&detail.content, 5000)
    ));
    prompt.push_str(&context_block);
    prompt.push_str(
        "\n## 输出要求\n返回严格 JSON：`{\"title\":\"简洁修订提案标题\",\"trigger_hint\":\"一句精准的中文 Skill 触发条件 description（含适用与不适用边界，≤120字）\",\"scene\":\"本次自愈修订原因（1句话）\",\"summary_points\":[\"2~4条简明中文改动要点，每条≤42字，直接点明新增/修改/删减的核心内容\"],\"skill_markdown\":\"修订后的完整 SKILL.md 正文（含 frontmatter、明确步骤清单与校验点）\"}`\n",
    );

    let schema = skill_heal_output_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("skill-heal-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建 Skill 自愈临时目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };
    let schema_path = temp_dir.join("skill_heal_schema.json");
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

    let parsed = parse_skill_heal_output(&raw_stdout).map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SKILL-HEAL ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;

    let title = if parsed.title.trim().is_empty() {
        format!("修订工作流 Skill《{}》", detail.name)
    } else {
        parsed.title.trim().to_string()
    };
    let scene = if parsed.scene.trim().is_empty() {
        match heal_kind {
            "stale_anchor" => "RSI Skill 失效锚点自愈修订".to_string(),
            "overlap" => "RSI Skill 触发边界去重修订".to_string(),
            _ => "RSI Skill 流程踩坑复发强化修订".to_string(),
        }
    } else {
        parsed.scene.trim().to_string()
    };
    let trigger_hint = if parsed.trigger_hint.trim().is_empty() {
        detail.description.clone()
    } else {
        parsed.trigger_hint.trim().to_string()
    };
    let skill_markdown = parsed.skill_markdown.trim().to_string();
    if skill_markdown.is_empty() {
        return Err("AI 引擎未生成有效 SKILL.md 修订内容，请重试".to_string());
    }

    let proposal = store.submit_skill_proposal(
        &detail.slug,
        "修正",
        &title,
        "工作流Skill",
        &scene,
        &detail.content,
        &skill_markdown,
        &trigger_hint,
        if linked_clue_ids.is_empty() {
            None
        } else {
            Some(&linked_clue_ids)
        },
        if parsed.summary_points.is_empty() {
            None
        } else {
            Some(parsed.summary_points.as_slice())
        },
    )?;

    Ok(SelfHealResult {
        proposal_id: proposal.id,
        title: proposal.title,
        project: proposal.project,
        engine_used,
        switched_from,
        action: "updated".to_string(),
        summary: scene,
    })
}

/// 从近期项目经验与线索中提炼可复用多步骤工作流 Skill（带严格 ≥3 步 SOP 准入门槛，进入提案审批队列）
pub fn synthesize_workflow_skill(
    data_dir: PathBuf,
    project: Option<&str>,
    focus_hint: Option<&str>,
    preferred_engine: Option<&str>,
) -> Result<SelfHealResult, String> {
    let _guard = SingleFlightGuard::acquire_labeled("总结工作流 Skill")?;
    let store = SevoStore::open(data_dir.clone())?;
    let _ = resolve_slot_chain(&store, SlotRole::Quality, preferred_engine)?;

    let project_filter = project
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "全部" && *s != "all");
    let focus = focus_hint.map(str::trim).unwrap_or("");

    let existing_skills = skill_hub::get_skill_hub_state(&data_dir, &store)
        .map(|s| s.workflow_skills)
        .unwrap_or_default();

    // 收集相关笔记（最多 12 条）
    let mut notes = store.search_notes(None, project_filter, Some("personal"))?;
    notes.truncate(12);
    let mut note_blocks = Vec::new();
    for item in &notes {
        if let Ok(full) = store.read_note(&item.id) {
            note_blocks.push(format!(
                "### [{}] {}\n- trigger_hint: {}\n{}\n",
                full.project,
                full.title,
                full.trigger_hint,
                truncate_chars(&full.content, 700)
            ));
        }
    }

    // 收集近期线索（最多 18 条，优先未丢弃的）
    let mut clues = store.list_clues(Some("all")).unwrap_or_default();
    clues.retain(|c| c.status != "dismissed");
    if let Some(proj) = project_filter {
        clues.retain(|c| c.project == proj || c.project == "通用");
    }
    clues.truncate(18);
    let linked_clue_ids: Vec<String> = clues.iter().take(6).map(|c| c.id.clone()).collect();

    if note_blocks.is_empty() && clues.is_empty() && focus.is_empty() {
        return Err("当前范围内暂无足够的项目笔记或近期线索可供总结工作流 Skill".to_string());
    }

    let mut prompt = String::new();
    prompt.push_str(&format!(
        "{INTERNAL_RUN_MARKER}\n你是 Sevo 工作流 Skill 架构师。请审视以下已有笔记与近期会话线索，判断是否已经沉淀出**真正可复用、多步骤（≥3 个明确步骤）、含校验点与避坑检查的标准作业流程（SOP）**。\n\n"
    ));
    prompt.push_str("## 严守准入门槛（宁缺毋滥）\n");
    prompt.push_str("1. 如果素材只是零散知识点、单条命令、偏好事实或一次性排错，必须返回 `\"eligible\": false` 并在 `reason` 中说明原因，绝不要强行凑一个低质量 Skill。\n");
    prompt.push_str("2. 如果某主题已经存在功能相近的托管 Skill，必须复用其既有 `slug` 做增量升级修订，绝不要重复造轮子。\n");
    prompt.push_str("3. 新建 `slug` 必须为小写英文短横线风格（如 `release-desktop-app`），严禁以 `sevo-` 开头。\n");
    prompt.push_str("4. 生成的 `skill_markdown` 须包含 YAML frontmatter（`name`、`description`）、清晰分步流程（≥3 步）、防错红线与最终验证清单。\n");
    prompt.push_str("5. 生成的 `SKILL.md` 正文与 `description` 统一使用简明清晰的中文撰写（命令、标志与代码标识符保持英文原样），总行数精炼控制在 150 行以内。\n\n");

    if let Some(proj) = project_filter {
        prompt.push_str(&format!("## 指定聚焦项目\n- `{proj}`\n\n"));
    }
    if !focus.is_empty() {
        prompt.push_str(&format!("## 用户指定的流程主题/方向\n- {focus}\n\n"));
    }

    if !existing_skills.is_empty() {
        prompt.push_str("## 现有已托管工作流 Skills（避免重复，仅自有项可复用 slug 升级，外部只读项严禁改写）\n");
        for sk in &existing_skills {
            if sk.read_only {
                prompt.push_str(&format!(
                    "- `{}` ({}): {} [外部安装·只读，严禁改写]\n",
                    sk.slug, sk.name, sk.description
                ));
            } else {
                prompt.push_str(&format!(
                    "- `{}` ({}): {}\n",
                    sk.slug, sk.name, sk.description
                ));
            }
        }
        prompt.push('\n');
    }

    if !note_blocks.is_empty() {
        prompt.push_str("## 已有项目知识笔记\n");
        for nb in &note_blocks {
            prompt.push_str(nb);
            prompt.push('\n');
        }
    }

    if !clues.is_empty() {
        prompt.push_str("## 近期线索与实战避坑记录\n");
        for c in &clues {
            prompt.push_str(&format!(
                "- [{} | {}] {}：{}\n",
                c.project,
                c.signal_kind,
                c.title,
                truncate_chars(&c.summary, 240)
            ));
        }
        prompt.push('\n');
    }

    prompt.push_str(
        "## 输出要求\n仅返回严格 JSON：`{\"eligible\":true/false,\"reason\":\"判断理由或不可提炼原因\",\"slug\":\"kebab-case-slug\",\"title\":\"简洁提案标题\",\"trigger_hint\":\"精准中文触发描述 description（≤120字）\",\"scene\":\"本次总结沉淀背景（1句话）\",\"summary_points\":[\"2~4条简明中文要点，概括该 Skill 的核心流程与防错红线\"],\"skill_markdown\":\"完整 SKILL.md 内容（eligible=false 时留空）\"}`\n",
    );

    let schema = synthesize_skill_output_schema();
    let schema_pretty =
        serde_json::to_string_pretty(&schema).map_err(|e| format!("序列化 Schema 失败: {e}"))?;
    let schema_compact =
        serde_json::to_string(&schema).map_err(|e| format!("序列化紧凑 Schema 失败: {e}"))?;

    let temp_dir = data_dir
        .join("temp")
        .join(format!("skill-synth-{}", Local::now().timestamp_millis()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建 Skill 提炼临时目录失败: {e}"))?;
    let _temp_guard = TempDirGuard {
        path: temp_dir.clone(),
    };
    let schema_path = temp_dir.join("skill_synth_schema.json");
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

    let parsed = parse_synthesize_skill_output(&raw_stdout).map_err(|err| {
        save_editor_error_log(
            &data_dir,
            &chosen_engine.id,
            &format!("SKILL-SYNTH ERR: {err}\n--- STDOUT ---\n{raw_stdout}\n--- STDERR ---\n{raw_stderr}"),
        );
        format!("{err}（原始输出已保存至 logs/editor_last_error.txt）")
    })?;

    if !parsed.eligible {
        let reason = if parsed.reason.trim().is_empty() {
            "当前素材尚未形成可复用的多步骤工作流 SOP，暂不建议新建工作流 Skill（继续留在普通笔记中更合适）"
                .to_string()
        } else {
            format!("未达到工作流 Skill 准入门槛：{}", parsed.reason.trim())
        };
        return Err(reason);
    }

    let slug = sanitize_generated_skill_slug(&parsed.slug);
    if slug.is_empty() {
        return Err("AI 引擎生成的 Skill slug 不合法，请重试或补充主题说明".to_string());
    }
    if skill_hub::is_external_read_only_skill(&data_dir, &crate::agent_hub::user_home_dir(), &slug) {
        return Err(skill_hub::EXTERNAL_READONLY_GUARD_MSG.to_string());
    }
    let skill_markdown = parsed.skill_markdown.trim().to_string();
    if skill_markdown.is_empty() {
        return Err("AI 引擎未生成有效 SKILL.md 正文，请重试".to_string());
    }

    let existing_detail = skill_hub::read_workflow_skill(&data_dir, &slug).ok();
    let (kind, before_text) = match existing_detail {
        Some(existing) => ("修正", existing.content),
        None => ("新增", String::new()),
    };

    let title = if parsed.title.trim().is_empty() {
        if kind == "修正" {
            format!("升级工作流 Skill《{slug}》")
        } else {
            format!("新建工作流 Skill《{slug}》")
        }
    } else {
        parsed.title.trim().to_string()
    };
    let scene = if parsed.scene.trim().is_empty() {
        if let Some(proj) = project_filter {
            format!("从「{proj}」近期经验与避坑线索沉淀标准工作流 Skill")
        } else {
            "从近期高频经验与避坑线索沉淀标准工作流 Skill".to_string()
        }
    } else {
        parsed.scene.trim().to_string()
    };
    let trigger_hint = parsed.trigger_hint.trim().to_string();
    let target_project = project_filter.unwrap_or("工作流Skill");

    let proposal = store.submit_skill_proposal(
        &slug,
        kind,
        &title,
        target_project,
        &scene,
        &before_text,
        &skill_markdown,
        &trigger_hint,
        if linked_clue_ids.is_empty() {
            None
        } else {
            Some(&linked_clue_ids)
        },
        if parsed.summary_points.is_empty() {
            None
        } else {
            Some(parsed.summary_points.as_slice())
        },
    )?;

    Ok(SelfHealResult {
        proposal_id: proposal.id,
        title: proposal.title,
        project: proposal.project,
        engine_used,
        switched_from,
        action: if kind == "新增" {
            "created".to_string()
        } else {
            "updated".to_string()
        },
        summary: scene,
    })
}

#[derive(Debug, Deserialize)]
pub(super) struct RawProjectOrganizeOutput {
    #[serde(default)]
    pub(super) summary: String,
    #[serde(default)]
    pub(super) suggestions: Vec<RawProjectOrganizeSuggestion>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RawProjectOrganizeSuggestion {
    pub(super) action: String,
    #[serde(default, alias = "targetProject")]
    pub(super) target_project: String,
    #[serde(default, alias = "sourceProjects")]
    pub(super) source_projects: Vec<String>,
    #[serde(default, alias = "dirPaths")]
    pub(super) dir_paths: Vec<String>,
    #[serde(default)]
    pub(super) reason: String,
}

fn project_organize_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "suggestions"],
        "properties": {
            "summary": { "type": "string" },
            "suggestions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["action", "target_project", "source_projects", "dir_paths", "reason"],
                    "properties": {
                        "action": { "type": "string", "enum": ["bind_repos", "rename_project"] },
                        "target_project": { "type": "string" },
                        "source_projects": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "dir_paths": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "reason": { "type": "string" }
                    }
                }
            }
        }
    })
}

pub(super) fn parse_project_organize_output(raw: &str) -> Result<RawProjectOrganizeOutput, String> {
    let trimmed = strip_code_fences(raw);

    if let Ok(parsed) = serde_json::from_str::<RawProjectOrganizeOutput>(trimmed) {
        if raw.contains("\"suggestions\"") {
            return Ok(parsed);
        }
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.get("suggestions").is_some() {
            if let Ok(parsed) = serde_json::from_value::<RawProjectOrganizeOutput>(val.clone()) {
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
                if inner.is_object() && inner.get("suggestions").is_some() {
                    if let Ok(parsed) =
                        serde_json::from_value::<RawProjectOrganizeOutput>(inner.clone())
                    {
                        return Ok(parsed);
                    }
                }
                if let Some(inner_str) = inner.as_str() {
                    if let Ok(parsed) = parse_project_organize_output(inner_str) {
                        return Ok(parsed);
                    }
                }
            }
        }
    }

    if let Some(slice) = extract_json_object_slice(trimmed) {
        if slice != trimmed {
            if let Ok(parsed) = parse_project_organize_output(slice) {
                return Ok(parsed);
            }
        }
    }

    Err("未能从 AI 输出中解析出合法的项目整理建议 JSON".to_string())
}

pub(super) fn sanitize_project_organize_suggestions(
    raw_items: Vec<RawProjectOrganizeSuggestion>,
    repos: &[DiscoveredRepo],
    existing_projects: &HashSet<String>,
) -> Vec<ProjectOrganizeSuggestion> {
    let mut repo_by_lower: HashMap<String, &DiscoveredRepo> = HashMap::new();
    for repo in repos {
        repo_by_lower.insert(repo.dir_path.trim().to_lowercase(), repo);
    }

    let mut result = Vec::new();

    for item in raw_items {
        let action = item.action.trim();
        let target_project = item.target_project.trim().to_string();
        if target_project.is_empty() {
            continue;
        }
        let reason = truncate_chars(item.reason.trim(), 60);

        match action {
            "bind_repos" => {
                let mut seen_paths = HashSet::new();
                let mut valid_paths = Vec::new();
                let mut any_needs_change = false;
                for raw_path in item.dir_paths {
                    let key = raw_path.trim().to_lowercase();
                    if let Some(repo) = repo_by_lower.get(&key) {
                        if seen_paths.insert(key) {
                            if repo.mapped_project.as_deref() != Some(target_project.as_str()) {
                                any_needs_change = true;
                            }
                            valid_paths.push(repo.dir_path.clone());
                        }
                    }
                }
                if !valid_paths.is_empty() && any_needs_change {
                    result.push(ProjectOrganizeSuggestion {
                        action: "bind_repos".to_string(),
                        target_project,
                        source_projects: Vec::new(),
                        dir_paths: valid_paths,
                        reason,
                    });
                }
            }
            "rename_project" => {
                let mut seen_src = HashSet::new();
                let mut valid_sources = Vec::new();
                for raw_src in item.source_projects {
                    let clean = raw_src.trim();
                    if clean.is_empty() || clean == target_project {
                        continue;
                    }
                    if existing_projects.contains(clean) && seen_src.insert(clean.to_string()) {
                        valid_sources.push(clean.to_string());
                    }
                }
                if !valid_sources.is_empty() {
                    result.push(ProjectOrganizeSuggestion {
                        action: "rename_project".to_string(),
                        target_project,
                        source_projects: valid_sources,
                        dir_paths: Vec::new(),
                        reason,
                    });
                }
            }
            _ => {}
        }
    }

    result
}

pub fn suggest_project_organization(
    data_dir: PathBuf,
    root_dir: Option<String>,
    engine: Option<String>,
) -> Result<ProjectOrganizePlan, String> {
    let _guard = OrganizeProjectsGuard::acquire()?;

    let store = SevoStore::open(data_dir.clone())?;
    let mappings = store.list_project_mappings()?;
    let all_projects = store.list_projects()?;
    let discovered_repos = store.discover_git_repos(root_dir.as_deref(), 3)?;

    let existing_project_set: HashSet<String> = mappings
        .iter()
        .map(|g| g.project.clone())
        .chain(all_projects.iter().cloned())
        .filter(|s| !s.trim().is_empty())
        .collect();

    if discovered_repos.is_empty() && existing_project_set.len() <= 1 {
        return Ok(ProjectOrganizePlan {
            engine_used: String::new(),
            summary: "当前项目与本地目录已较整洁，暂无需整理。".to_string(),
            scanned_repo_count: 0,
            suggestions: Vec::new(),
        });
    }

    let _ = resolve_slot_chain(&store, SlotRole::Quality, engine.as_deref())?;

    let mapped_names: HashSet<&str> = mappings.iter().map(|g| g.project.as_str()).collect();
    let unmapped_projects: Vec<&String> = all_projects
        .iter()
        .filter(|p| !p.trim().is_empty() && !mapped_names.contains(p.as_str()))
        .collect();

    let payload = json!({
        "mapped_projects": mappings.iter().take(60).map(|g| json!({
            "project": g.project,
            "paths": g.paths.iter().map(|p| &p.dir_path).collect::<Vec<_>>(),
            "noteCount": g.note_count,
            "clueCount": g.clue_count,
        })).collect::<Vec<_>>(),
        "unmapped_auto_projects": unmapped_projects.iter().take(60).collect::<Vec<_>>(),
        "discovered_git_repos": discovered_repos.iter().take(120).map(|r| json!({
            "repoName": r.repo_name,
            "dirPath": r.dir_path,
            "mappedProject": r.mapped_project,
        })).collect::<Vec<_>>(),
    });

    let prompt = format!(
        "{INTERNAL_RUN_MARKER}\n\
你正在协助用户整理本地知识库的项目与 Git 仓库目录映射。\n\
请分析以下已有项目和本机扫描到的 Git 仓库，给出高把握的归类与合并建议，输出严格符合 JSON Schema 的纯 JSON 对象。\n\n\
## 整理原则\n\
1. 同一个业务产品下的多端/多模块仓库（例如 foo、foo-web、foo-mobile、foo-api、foo-pack、foo-wxt，或同一产品目录下高度关联的仓库），使用 `bind_repos` 合并归入同一个简洁主项目名（优先沿用已有主项目名，其次取公共主前缀如 `foo`）。\n\
2. 未绑定但明显属于某个已有项目的仓库，也可用 `bind_repos` 归入该项目。\n\
3. 如果 `unmapped_auto_projects` 或 `mapped_projects` 中存在明显碎片化/重复的项目名（例如某个主项目的子仓库名、大小写重复或旧名），使用 `rename_project` 合并到主项目名。\n\
4. 保持克制：只提有明确把握的建议；彼此无关的独立仓库不要强行合并，单个独立 Git 仓库若默认按仓库名归类即可也无需多余绑定。\n\
5. 严格约束：`dir_paths` 必须原样取自 `discovered_git_repos[].dirPath`，禁止编造或改写路径；`source_projects` 必须原样取自已有项目名且不能等于 `target_project`。\n\
6. `summary` 用 1 句简明中文概括结果；每条 `reason` 不超过 25 字。若无需整理，`suggestions` 返回空数组 `[]`。\n\n\
## 当前项目与仓库数据\n\
```json\n{}\n```\n",
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
    );

    let tmp_dir = std::env::temp_dir().join(format!(
        "sevo-organize-{}-{}",
        std::process::id(),
        Local::now().timestamp_millis()
    ));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建项目整理临时工作目录失败: {e}"))?;
    let _tmp_guard = TempDirGuard {
        path: tmp_dir.clone(),
    };

    let schema_val = project_organize_output_schema();
    let schema_compact = serde_json::to_string(&schema_val)
        .map_err(|e| format!("序列化项目整理 Schema 失败: {e}"))?;
    let schema_path = tmp_dir.join("project_organize_schema.json");
    fs::write(&schema_path, &schema_compact)
        .map_err(|e| format!("写入项目整理 Schema 失败: {e}"))?;

    let inv_out = invoke_with_fallback(
        &data_dir,
        &store,
        SlotRole::Quality,
        engine.as_deref(),
        &tmp_dir,
        &schema_path,
        &schema_compact,
        &prompt,
        None,
        None,
    )?;
    let chosen_engine = inv_out.engine_used;
    let engine_used = inv_out.engine_display;
    let raw_out = inv_out.raw_stdout;
    let raw_err = inv_out.raw_stderr;

    let parsed = match parse_project_organize_output(&raw_out) {
        Ok(p) => p,
        Err(parse_err) => {
            save_editor_error_log(
                &data_dir,
                &chosen_engine.id,
                &format!(
                    "project_organize parse_err={parse_err}\n--- stdout ---\n{raw_out}\n--- stderr ---\n{raw_err}"
                ),
            );
            return Err(format!(
                "AI 整理返回格式解析失败（已记录日志到 ~/.sevo/logs/editor_last_error.txt）：{parse_err}"
            ));
        }
    };

    let suggestions =
        sanitize_project_organize_suggestions(parsed.suggestions, &discovered_repos, &existing_project_set);

    let summary = if !parsed.summary.trim().is_empty() {
        truncate_chars(parsed.summary.trim(), 120)
    } else if suggestions.is_empty() {
        "当前项目与仓库映射已较清晰，暂无需要合并的项目。".to_string()
    } else {
        format!("发现 {} 项可合并整理的项目建议", suggestions.len())
    };

    Ok(ProjectOrganizePlan {
        engine_used,
        summary,
        scanned_repo_count: discovered_repos.len(),
        suggestions,
    })
}
