use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use chrono::Local;
use rusqlite::{params, OptionalExtension};

use crate::models::{
    ApproveResult, NoteDetail, PrepareChangeNote, PrepareChangeResult, Proposal,
    ProposalPreApplyMeta, ProposalSourceClue, RejectedProposalHint, ResubmitRejectedResult,
    SelfCheckItem, SelfCheckResult, SplitNotePayload, SubmitChangeInput, SubmitChangeResult,
};
use crate::rsi;
use super::*;
use super::fts_and_text::{apply_text_patch, clean_inline_trigger_text, clean_summary_points, compute_proposal_origin_label, derive_fallback_summary_points, extract_leading_markdown_h1, slugify};

impl SevoStore {
    fn parse_split_payload(raw_json: &str) -> Option<SplitNotePayload> {
        let trimmed = raw_json.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parsed = serde_json::from_str::<SplitNotePayload>(trimmed).ok()?;
        if parsed.project.trim().is_empty() || parsed.content.trim().is_empty() {
            return None;
        }
        Some(parsed)
    }

    fn get_proposal_split_payload(&self, proposal_id: &str) -> Option<SplitNotePayload> {
        let raw: String = self
            .conn
            .query_row(
                "SELECT COALESCE(split_payload_json, '') FROM proposals WHERE id = ?1",
                params![proposal_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default();
        Self::parse_split_payload(&raw)
    }

    fn resolve_proposal_file_path(
        &self,
        db_file_path: String,
        target_note_id: &str,
        target_slug: &str,
        project: &str,
        title: &str,
    ) -> String {
        if !db_file_path.is_empty() {
            return db_file_path;
        }
        let slug_hint = if !target_slug.trim().is_empty() {
            slugify(target_slug)
        } else if let Some(rest) = target_note_id
            .trim()
            .strip_prefix(&format!("personal-{}-", project_folder(project)))
        {
            rest.to_string()
        } else if !target_note_id.trim().is_empty() {
            return String::new();
        } else {
            slugify(title)
        };
        self.note_disk_path("personal", project, &slug_hint)
            .to_string_lossy()
            .to_string()
    }

    pub fn list_proposals(&self) -> Result<Vec<Proposal>, String> {
        let source_clues_map = self.load_proposal_source_clues_map()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.id, p.kind, p.title, p.project, p.target_note_id,
                        COALESCE(n.file_path, ''), p.target_slug, p.source_context, p.before_text,
                        p.after_text, p.trigger_hint, p.status, p.reject_reason, p.revision_count,
                        p.created_at, COALESCE(p.target_type, 'note'), COALESCE(p.summary_json, '[]'),
                        COALESCE(p.auto_applied, 0), COALESCE(p.applied_at, ''),
                        COALESCE(p.gate_hold_reason, ''), COALESCE(p.undone_at, ''),
                        p.target_pinned, COALESCE(p.target_project, ''), COALESCE(p.split_payload_json, '')
                 FROM proposals p
                 LEFT JOIN notes n ON n.id = p.target_note_id
                 WHERE p.status != 'dismissed'
                 ORDER BY
                    CASE p.status WHEN 'pending' THEN 0 ELSE 1 END ASC,
                    CASE WHEN p.status = 'pending' THEN p.rowid ELSE 0 END ASC,
                    COALESCE(NULLIF(p.applied_at, ''), p.created_at) DESC,
                    p.rowid DESC",
            )
            .map_err(|e| format!("查询待处理建议失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let kind: String = row.get(1)?;
                let title: String = row.get(2)?;
                let project: String = row.get(3)?;
                let target_note_id: String = row.get(4)?;
                let db_file_path: String = row.get(5)?;
                let target_slug: String = row.get(6)?;
                let source_context: String = row.get(7)?;
                let before_text: String = row.get(8)?;
                let after_text: String = row.get(9)?;
                let trigger_hint: String = row.get(10)?;
                let target_type: String = row.get(15)?;
                let summary_json: String = row.get(16)?;
                let auto_applied: i64 = row.get(17)?;
                let applied_at: String = row.get(18)?;
                let gate_hold_reason: String = row.get(19)?;
                let undone_at: String = row.get(20)?;
                let target_pinned: Option<bool> = row.get::<_, Option<i64>>(21)?.map(|v| v != 0);
                let target_project: String = row.get(22)?;
                let split_payload_json: String = row.get(23)?;
                let split_spec = Self::parse_split_payload(&split_payload_json);
                let split_target_project = split_spec
                    .as_ref()
                    .map(|s| s.project.trim().to_string())
                    .unwrap_or_default();
                let split_target_title = split_spec
                    .as_ref()
                    .map(|s| s.title.trim().to_string())
                    .unwrap_or_default();
                let target_file_path = if target_type == "skill" {
                    self.data_dir
                        .join("skills")
                        .join(&target_slug)
                        .join("SKILL.md")
                        .to_string_lossy()
                        .to_string()
                } else {
                    self.resolve_proposal_file_path(
                        db_file_path,
                        &target_note_id,
                        &target_slug,
                        &project,
                        &title,
                    )
                };
                let stored_points: Vec<String> = serde_json::from_str(&summary_json).unwrap_or_default();
                let mut summary_points = clean_summary_points(&stored_points);
                if summary_points.is_empty() {
                    summary_points = derive_fallback_summary_points(
                        &kind,
                        &title,
                        &source_context,
                        &before_text,
                        &after_text,
                        &trigger_hint,
                    );
                }
                let source_clues = source_clues_map.get(&id).cloned().unwrap_or_default();
                let origin_label =
                    compute_proposal_origin_label(&id, &target_type, &source_context, &source_clues);
                Ok(Proposal {
                    id,
                    kind,
                    target_type: target_type.clone(),
                    target_skill_slug: if target_type == "skill" {
                        target_slug.clone()
                    } else {
                        String::new()
                    },
                    title,
                    project,
                    target_note_id,
                    target_file_path,
                    source_context,
                    before_text,
                    after_text,
                    trigger_hint,
                    status: row.get(11)?,
                    reject_reason: row.get(12)?,
                    revision_count: row.get::<_, u32>(13)?,
                    created_at: row.get(14)?,
                    auto_applied: auto_applied != 0,
                    applied_at,
                    gate_hold_reason,
                    undone_at,
                    summary_points,
                    origin_label,
                    source_clues,
                    target_pinned,
                    target_project,
                    split_target_project,
                    split_target_title,
                })
            })
            .map_err(|e| format!("映射建议列表失败: {e}"))?;

        let mut list = Vec::new();
        let mut non_pending_count = 0usize;
        for item in rows {
            let prop = item.map_err(|e| format!("读取建议行失败: {e}"))?;
            if prop.status == "pending" {
                list.push(prop);
            } else if non_pending_count < 60 {
                non_pending_count += 1;
                list.push(prop);
            }
        }
        Ok(list)
    }

    fn load_proposal_source_clues_map(
        &self,
    ) -> Result<HashMap<String, Vec<ProposalSourceClue>>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT proposal_id, id, source, signal_kind, project, project_path,
                        title, summary, anchors_json, created_at
                 FROM clues
                 WHERE COALESCE(proposal_id, '') != ''
                 ORDER BY rowid ASC",
            )
            .map_err(|e| format!("查询提案来源线索失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let proposal_id: String = row.get(0)?;
                let source: String = row.get(2)?;
                let anchors_json: String = row.get(8)?;
                let raw_anchors: Vec<String> = serde_json::from_str(&anchors_json).unwrap_or_default();
                let anchors = rsi::filter_display_clue_anchors(&raw_anchors);
                Ok((
                    proposal_id,
                    ProposalSourceClue {
                        id: row.get(1)?,
                        source_label: humanize_clue_source(&source),
                        source,
                        signal_kind: row.get(3)?,
                        project: row.get(4)?,
                        project_path: row.get(5)?,
                        title: row.get(6)?,
                        summary: row.get(7)?,
                        anchors,
                        created_at: row.get(9)?,
                    },
                ))
            })
            .map_err(|e| format!("映射提案来源线索失败: {e}"))?;

        let mut map: HashMap<String, Vec<ProposalSourceClue>> = HashMap::new();
        for item in rows {
            let (proposal_id, clue) = item.map_err(|e| format!("读取提案来源线索失败: {e}"))?;
            map.entry(proposal_id).or_default().push(clue);
        }
        Ok(map)
    }

    fn load_source_clues_for_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<ProposalSourceClue>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, signal_kind, project, project_path,
                        title, summary, anchors_json, created_at
                 FROM clues
                 WHERE proposal_id = ?1
                 ORDER BY rowid ASC",
            )
            .map_err(|e| format!("查询单条提案来源线索失败: {e}"))?;

        let rows = stmt
            .query_map(params![proposal_id], |row| {
                let source: String = row.get(1)?;
                let anchors_json: String = row.get(7)?;
                let raw_anchors: Vec<String> = serde_json::from_str(&anchors_json).unwrap_or_default();
                let anchors = rsi::filter_display_clue_anchors(&raw_anchors);
                Ok(ProposalSourceClue {
                    id: row.get(0)?,
                    source_label: humanize_clue_source(&source),
                    source,
                    signal_kind: row.get(2)?,
                    project: row.get(3)?,
                    project_path: row.get(4)?,
                    title: row.get(5)?,
                    summary: row.get(6)?,
                    anchors,
                    created_at: row.get(8)?,
                })
            })
            .map_err(|e| format!("映射单条提案来源线索失败: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| format!("读取单条提案来源线索失败: {e}"))?);
        }
        Ok(list)
    }

    fn get_proposal_raw(&self, proposal_id: &str) -> Result<(Proposal, String, String), String> {
        let source_clues = self.load_source_clues_for_proposal(proposal_id)?;
        self.conn
            .query_row(
                "SELECT p.id, p.kind, p.title, p.project, p.target_note_id,
                        COALESCE(n.file_path, ''), p.target_slug, p.source_context, p.before_text,
                        p.after_text, p.trigger_hint, p.status, p.reject_reason, p.revision_count,
                        p.created_at, p.compact_after_text, COALESCE(p.target_type, 'note'),
                        COALESCE(p.summary_json, '[]'), COALESCE(p.auto_applied, 0),
                        COALESCE(p.applied_at, ''), COALESCE(p.gate_hold_reason, ''),
                        COALESCE(p.undone_at, ''), p.target_pinned, COALESCE(p.target_project, ''),
                        COALESCE(p.split_payload_json, '')
                 FROM proposals p
                 LEFT JOIN notes n ON n.id = p.target_note_id
                 WHERE p.id = ?1",
                params![proposal_id],
                |row| {
                    let id: String = row.get(0)?;
                    let kind: String = row.get(1)?;
                    let title: String = row.get(2)?;
                    let project: String = row.get(3)?;
                    let target_note_id: String = row.get(4)?;
                    let db_file_path: String = row.get(5)?;
                    let target_slug: String = row.get(6)?;
                    let source_context: String = row.get(7)?;
                    let before_text: String = row.get(8)?;
                    let after_text: String = row.get(9)?;
                    let trigger_hint: String = row.get(10)?;
                    let target_type: String = row.get(16)?;
                    let summary_json: String = row.get(17)?;
                    let auto_applied: i64 = row.get(18)?;
                    let applied_at: String = row.get(19)?;
                    let gate_hold_reason: String = row.get(20)?;
                    let undone_at: String = row.get(21)?;
                    let target_pinned: Option<bool> =
                        row.get::<_, Option<i64>>(22)?.map(|v| v != 0);
                    let target_project: String = row.get(23)?;
                    let split_payload_json: String = row.get(24)?;
                    let split_spec = Self::parse_split_payload(&split_payload_json);
                    let split_target_project = split_spec
                        .as_ref()
                        .map(|s| s.project.trim().to_string())
                        .unwrap_or_default();
                    let split_target_title = split_spec
                        .as_ref()
                        .map(|s| s.title.trim().to_string())
                        .unwrap_or_default();
                    let target_file_path = if target_type == "skill" {
                        self.data_dir
                            .join("skills")
                            .join(&target_slug)
                            .join("SKILL.md")
                            .to_string_lossy()
                            .to_string()
                    } else {
                        self.resolve_proposal_file_path(
                            db_file_path,
                            &target_note_id,
                            &target_slug,
                            &project,
                            &title,
                        )
                    };
                    let stored_points: Vec<String> =
                        serde_json::from_str(&summary_json).unwrap_or_default();
                    let mut summary_points = clean_summary_points(&stored_points);
                    if summary_points.is_empty() {
                        summary_points = derive_fallback_summary_points(
                            &kind,
                            &title,
                            &source_context,
                            &before_text,
                            &after_text,
                            &trigger_hint,
                        );
                    }
                    let origin_label = compute_proposal_origin_label(
                        &id,
                        &target_type,
                        &source_context,
                        &source_clues,
                    );
                    Ok((
                        Proposal {
                            id,
                            kind,
                            target_type: target_type.clone(),
                            target_skill_slug: if target_type == "skill" {
                                target_slug.clone()
                            } else {
                                String::new()
                            },
                            title,
                            project,
                            target_note_id,
                            target_file_path,
                            source_context,
                            before_text,
                            after_text,
                            trigger_hint,
                            status: row.get(11)?,
                            reject_reason: row.get(12)?,
                            revision_count: row.get::<_, u32>(13)?,
                            created_at: row.get(14)?,
                            auto_applied: auto_applied != 0,
                            applied_at,
                            gate_hold_reason,
                            undone_at,
                            summary_points,
                            origin_label,
                            source_clues: source_clues.clone(),
                            target_pinned,
                            target_project,
                            split_target_project,
                            split_target_title,
                        },
                        row.get::<_, String>(15)?,
                        target_slug,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("查询建议失败: {e}"))?
            .ok_or_else(|| format!("未找到对应建议: {proposal_id}"))
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_self_check(
        &self,
        proposal_id: &str,
        project: &str,
        kind: &str,
        target_note_id: &str,
        before_text: &str,
        after_text: &str,
    ) -> Result<SelfCheckResult, String> {
        let target_note = if target_note_id.trim().is_empty() {
            None
        } else {
            Some(self.read_note(target_note_id)?)
        };

        let checked_text = after_text.to_string();

        let is_delete_cleanup = kind == "清理" && after_text.trim().is_empty();

        // 1. 篇幅检查（整篇清理删除直接通过；修正/新增适配整篇归并字数上限）
        let char_count = checked_text.chars().count();
        let line_count = if checked_text.is_empty() {
            0
        } else {
            checked_text.lines().count()
        };
        let (max_chars, max_lines) = if kind == "修正" && target_note.is_some() {
            (600usize, 24usize)
        } else {
            (480usize, 18usize)
        };
        let length_ok = is_delete_cleanup || (char_count <= max_chars && line_count <= max_lines);
        let length_item = SelfCheckItem {
            key: "length".to_string(),
            label: "篇幅检查".to_string(),
            passed: length_ok,
            detail: if is_delete_cleanup {
                "整篇清理移除过时笔记（无需新增正文）".to_string()
            } else if length_ok {
                format!("共 {char_count} 字 / {line_count} 行，符合简洁标准")
            } else {
                format!("共 {char_count} 字 / {line_count} 行，超出 {max_chars} 字精简上限")
            },
        };

        // 2. 回归检查（核对原文件可命中）
        let mut reg_issues: Vec<String> = Vec::new();
        if let Some(note) = &target_note {
            if note.scope != "personal" {
                reg_issues.push("共享只读副本为只读文件，不能直接修改".to_string());
            }
            if !before_text.is_empty() && !note.content.contains(before_text) {
                reg_issues.push("目标笔记中未找到待替换原文".to_string());
            }
        } else {
            if kind == "清理" {
                reg_issues.push("清理型建议必须关联已有笔记".to_string());
            }
            if after_text.trim().is_empty() {
                reg_issues.push("新增笔记正文不能为空".to_string());
            }
        }

        let regression_ok = reg_issues.is_empty();
        let regression_item = SelfCheckItem {
            key: "regression".to_string(),
            label: "回归检查".to_string(),
            passed: regression_ok,
            detail: if regression_ok {
                if is_delete_cleanup {
                    "已关联个人笔记，确认执行整篇清理移除".to_string()
                } else if target_note.is_some() {
                    "命中原文片段，且通过基础规范校验".to_string()
                } else {
                    "新增笔记校验通过".to_string()
                }
            } else {
                reg_issues.join("；")
            },
        };

        let items = vec![length_item, regression_item];
        let all_passed = items.iter().all(|item| item.passed);

        let mut warnings: Vec<String> = Vec::new();
        let clean_project = project.trim();
        let effective_project = if !clean_project.is_empty() {
            clean_project
        } else {
            target_note
                .as_ref()
                .map(|n| n.project.as_str())
                .unwrap_or("")
        };
        if !effective_project.is_empty()
            && effective_project != "通用"
            && !after_text.trim().is_empty()
        {
            if let Ok(mappings) = self.list_project_mappings() {
                let project_dirs: Vec<String> = mappings
                    .into_iter()
                    .filter(|g| g.project == effective_project)
                    .flat_map(|g| g.paths.into_iter())
                    .filter(|p| p.exists)
                    .map(|p| p.dir_path)
                    .collect();
                if !project_dirs.is_empty() {
                    let missing = crate::rsi::find_missing_anchors(after_text, &project_dirs);
                    if !missing.is_empty() {
                        warnings.push(format!(
                            "以下源码路径锚点在项目本地目录中未找到，请审阅核实是否漏掉子目录前缀或存在伪路径：{}",
                            missing.join("、")
                        ));
                    }
                }
            }
        }

        Ok(SelfCheckResult {
            proposal_id: proposal_id.to_string(),
            all_passed,
            items,
            checked_at: now_str(),
            warnings,
        })
    }

    pub fn run_self_check(&self, proposal_id: &str) -> Result<SelfCheckResult, String> {
        let (proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        if proposal.target_type == "skill" {
            let char_count = proposal.after_text.chars().count();
            let line_count = proposal.after_text.lines().count();
            let size_ok = !proposal.after_text.trim().is_empty() && char_count <= 8000 && line_count <= 260;
            let has_structure = proposal.after_text.contains("## ")
                || proposal.after_text.contains("1.")
                || proposal.after_text.contains("- ");
            let items = vec![
                SelfCheckItem {
                    key: "skill_size".to_string(),
                    label: "Skill 篇幅检查".to_string(),
                    passed: size_ok,
                    detail: if size_ok {
                        format!("共 {char_count} 字 / {line_count} 行，适合作为可执行工作流 SKILL.md")
                    } else {
                        format!("共 {char_count} 字 / {line_count} 行，内容为空或过于冗长")
                    },
                },
                SelfCheckItem {
                    key: "skill_structure".to_string(),
                    label: "SOP 结构检查".to_string(),
                    passed: has_structure,
                    detail: if has_structure {
                        "包含清晰章节或分步执行清单".to_string()
                    } else {
                        "缺少清晰步骤或章节结构，建议整理为可复用 SOP".to_string()
                    },
                },
            ];
            let all_passed = items.iter().all(|i| i.passed);
            return Ok(SelfCheckResult {
                proposal_id: proposal.id,
                all_passed,
                items,
                checked_at: now_str(),
                warnings: Vec::new(),
            });
        }
        self.evaluate_self_check(
            &proposal.id,
            &proposal.project,
            &proposal.kind,
            &proposal.target_note_id,
            &proposal.before_text,
            &proposal.after_text,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn submit_skill_proposal(
        &self,
        slug: &str,
        kind: &str,
        title: &str,
        project: &str,
        scene: &str,
        before_text: &str,
        after_text: &str,
        trigger_hint: &str,
        source_clue_ids: Option<&[String]>,
        summary_points: Option<&[String]>,
    ) -> Result<Proposal, String> {
        let clean_slug = slug.trim().to_ascii_lowercase();
        if clean_slug.is_empty() || clean_slug.starts_with("sevo-") {
            return Err("工作流 Skill slug 不合法（不能为空且不能以 sevo- 开头）".to_string());
        }
        if after_text.trim().is_empty() {
            return Err("工作流 Skill 提案正文不能为空".to_string());
        }

        let existing_pending: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT id, revision_count
                 FROM proposals
                 WHERE status = 'pending'
                   AND target_type = 'skill'
                   AND LOWER(target_slug) = ?1
                   AND id NOT LIKE 'prop-sync-%'
                 ORDER BY rowid DESC
                 LIMIT 1",
                params![clean_slug],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("查询同目标待审 Skill 提案失败: {e}"))?;

        let now = now_str();
        let final_kind = if kind.trim().is_empty() { "新增" } else { kind.trim() };
        let final_project = if project.trim().is_empty() { "通用" } else { project.trim() };
        let clean_trigger = clean_inline_trigger_text(trigger_hint);
        let cleaned_summary = summary_points.map(clean_summary_points).unwrap_or_default();
        let summary_json = serde_json::to_string(&cleaned_summary)
            .map_err(|e| format!("序列化提案改动要点失败: {e}"))?;

        let proposal_id = if let Some((existing_id, existing_rev)) = existing_pending {
            self.conn
                .execute(
                    "UPDATE proposals
                     SET kind = ?2,
                         title = ?3,
                         project = ?4,
                         source_context = ?5,
                         before_text = ?6,
                         after_text = ?7,
                         compact_after_text = '',
                         trigger_hint = ?8,
                         summary_json = ?9,
                         status = 'pending',
                         reject_reason = NULL,
                         needs_rewrite = 0,
                         gate_hold_reason = '',
                         revision_count = ?10,
                         created_at = ?11
                     WHERE id = ?1",
                    params![
                        existing_id,
                        final_kind,
                        title.trim(),
                        final_project,
                        scene.trim(),
                        before_text,
                        after_text,
                        clean_trigger,
                        summary_json,
                        existing_rev + 1,
                        now
                    ],
                )
                .map_err(|e| format!("更新同目标工作流 Skill 提案失败: {e}"))?;
            existing_id
        } else {
            let seq = PROPOSAL_SEQ.fetch_add(1, Ordering::SeqCst);
            let new_id = format!("prop-skill-{}-{seq}", Local::now().timestamp_millis());
            self.conn
                .execute(
                    "INSERT INTO proposals (
                        id, kind, target_type, title, project, target_note_id, target_slug,
                        source_context, before_text, after_text, compact_after_text, trigger_hint,
                        summary_json, status, reject_reason, needs_rewrite, revision_count, created_at
                     ) VALUES (?1, ?2, 'skill', ?3, ?4, '', ?5, ?6, ?7, ?8, '', ?9, ?10, 'pending', NULL, 0, 0, ?11)",
                    params![
                        new_id,
                        final_kind,
                        title.trim(),
                        final_project,
                        clean_slug,
                        scene.trim(),
                        before_text,
                        after_text,
                        clean_trigger,
                        summary_json,
                        now
                    ],
                )
                .map_err(|e| format!("写入工作流 Skill 提案失败: {e}"))?;
            new_id
        };

        if let Some(cids) = source_clue_ids {
            if !cids.is_empty() {
                let _ = self.mark_clues_curated(cids, &proposal_id);
            }
        }
        let (proposal, _, _) = self.get_proposal_raw(&proposal_id)?;
        Ok(proposal)
    }

    fn resolve_skill_hub_home(&self) -> PathBuf {
        if let Some(ref h) = self.home_override {
            return h.clone();
        }
        #[cfg(test)]
        {
            return self.data_dir.join(".test-home");
        }
        #[cfg(not(test))]
        {
            crate::agent_hub::user_home_dir()
        }
    }

    pub fn approve_proposal(&self, proposal_id: &str) -> Result<ApproveResult, String> {
        self.approve_proposal_internal(proposal_id, false)
    }

    pub fn approve_proposal_internal(
        &self,
        proposal_id: &str,
        auto_applied: bool,
    ) -> Result<ApproveResult, String> {
        let (proposal, _, target_slug) = self.get_proposal_raw(proposal_id)?;
        let auto_flag: i64 = if auto_applied { 1 } else { 0 };
        if proposal.target_type == "skill" {
            let slug = if !proposal.target_skill_slug.trim().is_empty() {
                proposal.target_skill_slug.clone()
            } else {
                target_slug.clone()
            };
            let saved_path = if proposal.status == "approved" {
                self.data_dir.join("skills").join(&slug).join("SKILL.md")
            } else {
                let skill_md = self.data_dir.join("skills").join(&slug).join("SKILL.md");
                let pre_apply_text = if skill_md.is_file() {
                    fs::read_to_string(&skill_md).unwrap_or_default()
                } else {
                    String::new()
                };
                let home = self.resolve_skill_hub_home();
                let p = crate::skill_hub::apply_approved_skill_proposal_with_home(
                    &self.data_dir,
                    &home,
                    self,
                    &slug,
                    &proposal.title,
                    &proposal.trigger_hint,
                    &proposal.after_text,
                )?;
                let now = now_str();
                self.conn
                    .execute(
                        "UPDATE proposals
                         SET status = 'approved',
                             needs_rewrite = 0,
                             auto_applied = ?1,
                             applied_at = ?2,
                             gate_hold_reason = '',
                             undone_at = '',
                             pre_apply_text = ?3
                         WHERE id = ?4",
                        params![auto_flag, now, pre_apply_text, proposal.id],
                    )
                    .map_err(|e| format!("更新 Skill 提案状态失败: {e}"))?;
                let _ = self.conn.execute(
                    "DELETE FROM proposals
                     WHERE status = 'pending'
                       AND target_type = 'skill'
                       AND LOWER(target_slug) = LOWER(?1)
                       AND id != ?2
                       AND id NOT LIKE 'prop-sync-%'",
                    params![slug, proposal.id],
                );
                self.clear_auto_heal_fingerprints_for_prefix(&format!(
                    "skill:{}:",
                    slug.trim().to_ascii_lowercase()
                ));
                p
            };
            let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
            let now = now_str();
            let synthetic_note = NoteDetail {
                id: format!("skill-{slug}"),
                scope: "personal".to_string(),
                project: updated_proposal.project.clone(),
                slug: slug.to_string(),
                title: updated_proposal.title.clone(),
                file_path: saved_path.to_string_lossy().to_string(),
                content: fs::read_to_string(&saved_path)
                    .unwrap_or_else(|_| updated_proposal.after_text.clone()),
                trigger_hint: updated_proposal.trigger_hint.clone(),
                pinned: false,
                version: 1,
                updated_at: now,
                hit_count: 0,
                exposed_count: 0,
                last_hit_at: String::new(),
            };
            return Ok(ApproveResult {
                proposal: updated_proposal,
                updated_note: synthetic_note,
            });
        }

        if proposal.status == "approved" {
            if proposal.kind == "清理" && proposal.after_text.trim().is_empty() {
                let placeholder = NoteDetail {
                    id: proposal.target_note_id.clone(),
                    scope: "personal".to_string(),
                    project: proposal.project.clone(),
                    slug: target_slug,
                    title: proposal.title.clone(),
                    content: format!("已清理移除过时笔记《{}》", proposal.title),
                    trigger_hint: proposal.trigger_hint.clone(),
                    pinned: false,
                    version: 1,
                    updated_at: proposal.created_at.clone(),
                    file_path: proposal.target_file_path.clone(),
                    hit_count: 0,
                    exposed_count: 0,
                    last_hit_at: String::new(),
                };
                return Ok(ApproveResult {
                    proposal,
                    updated_note: placeholder,
                });
            }
            let note = self.read_note(&proposal.target_note_id)?;
            return Ok(ApproveResult {
                proposal,
                updated_note: note,
            });
        }

        if proposal.target_note_id.trim().is_empty() {
            if proposal.kind == "清理" {
                return Err("清理型建议必须关联已有笔记".to_string());
            }
            if proposal.after_text.trim().is_empty() {
                return Err("新增笔记正文不能为空".to_string());
            }
            let preferred_slug = if target_slug.trim().is_empty() {
                slugify(&proposal.title)
            } else {
                slugify(&target_slug)
            };
            let final_content = if proposal.after_text.trim_start().starts_with('#') {
                format!("{}\n", proposal.after_text.trim_end())
            } else {
                format!(
                    "# {}\n\n{}\n",
                    proposal.title.trim(),
                    proposal.after_text.trim_end()
                )
            };
            let summary_prefix = if auto_applied { "自主生效" } else { "采纳建议" };
            let target_proj = if !proposal.target_project.trim().is_empty() {
                proposal.target_project.trim()
            } else {
                proposal.project.as_str()
            };
            let created_note = self.create_note_internal(
                target_proj,
                &proposal.title,
                &final_content,
                Some(&preferred_slug),
                &format!("{summary_prefix}：{}", proposal.title),
                Some(&proposal.trigger_hint),
            )?;
            if proposal.target_pinned == Some(true) {
                self.conn
                    .execute(
                        "UPDATE notes SET pinned = 1 WHERE id = ?1",
                        params![created_note.id],
                    )
                    .map_err(|e| format!("设置新增笔记置顶失败: {e}"))?;
            }
            let created_note = self.read_note(&created_note.id)?;
            let now = now_str();
            self.conn
                .execute(
                    "UPDATE proposals
                     SET status = 'approved',
                         target_note_id = ?1,
                         needs_rewrite = 0,
                         auto_applied = ?2,
                         applied_at = ?3,
                         gate_hold_reason = '',
                         undone_at = '',
                         pre_apply_text = '',
                         pre_apply_meta_json = ''
                     WHERE id = ?4",
                    params![created_note.id, auto_flag, now, proposal.id],
                )
                .map_err(|e| format!("更新建议状态失败: {e}"))?;

            self.maybe_auto_sync_skills();

            let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
            return Ok(ApproveResult {
                proposal: updated_proposal,
                updated_note: created_note,
            });
        }

        let note = self.read_note(&proposal.target_note_id)?;
        if note.scope != "personal" {
            return Err("共享只读副本为只读文件，请先在个人笔记修改后推送".to_string());
        }
        let pre_apply_text = note.content.clone();

        if proposal.kind == "清理" && proposal.after_text.trim().is_empty() {
            let next_version = note.version + 1;
            let now = now_str();
            // 1. 记录整篇清理前的版本备份历史
            self.conn
                .execute(
                    "INSERT INTO revisions (note_id, version, content, summary, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        note.id,
                        next_version,
                        note.content,
                        format!("清理移除过时笔记：{}", proposal.title),
                        now
                    ],
                )
                .map_err(|e| format!("记录清理前版本备份失败: {e}"))?;

            // 2. 删除个人笔记磁盘 Markdown 文件、notes_fts 索引、team_inbox 队列与 notes 记录
            match fs::remove_file(Path::new(&note.file_path)) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(format!("删除过期笔记磁盘文件失败: {err}")),
            }
            self.conn
                .execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id])
                .map_err(|e| format!("清理全文索引失败: {e}"))?;
            self.conn
                .execute("DELETE FROM team_inbox WHERE note_id = ?1", params![note.id])
                .map_err(|e| format!("清理协作待发布队列失败: {e}"))?;
            self.conn
                .execute("DELETE FROM notes WHERE id = ?1", params![note.id])
                .map_err(|e| format!("删除笔记记录失败: {e}"))?;

            self.conn
                .execute(
                    "UPDATE proposals
                     SET status = 'approved',
                         needs_rewrite = 0,
                         auto_applied = ?1,
                         applied_at = ?2,
                         gate_hold_reason = '',
                         undone_at = '',
                         pre_apply_text = ?3
                     WHERE id = ?4",
                    params![auto_flag, now, pre_apply_text, proposal.id],
                )
                .map_err(|e| format!("更新建议状态失败: {e}"))?;

            let tomb_slug = if note.slug.trim().is_empty() {
                slugify(&note.title)
            } else {
                note.slug.clone()
            };
            self.record_personal_note_tombstone(
                &note.project,
                &tomb_slug,
                &content_hash(&note.content),
                &now,
            )?;
            self.clear_stale_anchor_dismissal(&note.id);
            let _ = self.conn.execute(
                "DELETE FROM proposals
                 WHERE status = 'pending'
                   AND target_note_id = ?1
                   AND id != ?2
                   AND id NOT LIKE 'prop-sync-%'",
                params![note.id, proposal.id],
            );
            self.clear_note_auto_heal_fingerprints(&note.id);

            self.maybe_auto_sync_skills();

            let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
            let placeholder_note = NoteDetail {
                id: note.id,
                scope: "personal".to_string(),
                project: note.project,
                slug: note.slug,
                title: note.title.clone(),
                content: format!("已清理移除过时笔记《{}》", note.title),
                trigger_hint: note.trigger_hint,
                pinned: false,
                file_path: note.file_path,
                version: next_version,
                updated_at: now,
                hit_count: note.hit_count,
                exposed_count: note.exposed_count,
                last_hit_at: note.last_hit_at,
            };
            return Ok(ApproveResult {
                proposal: updated_proposal,
                updated_note: placeholder_note,
            });
        }

        let has_meta_mutation = proposal.target_pinned.is_some()
            || (!proposal.target_project.trim().is_empty()
                && proposal.target_project.trim() != note.project);
        let updated_content = if proposal.before_text.is_empty() {
            if proposal.after_text.trim().is_empty() {
                if has_meta_mutation {
                    note.content.clone()
                } else {
                    return Err("待替换原文与新内容不能同时为空".to_string());
                }
            } else {
                let base = note.content.trim_end_matches('\n');
                format!("{base}\n\n{}\n", proposal.after_text.trim_end())
            }
        } else {
            apply_text_patch(&note.content, &proposal.before_text, &proposal.after_text)?
        };
        let is_whole_note_rewrite = !proposal.before_text.trim().is_empty()
            && proposal.before_text.trim() == note.content.trim();
        let effective_title = if is_whole_note_rewrite {
            extract_leading_markdown_h1(&updated_content).unwrap_or_else(|| note.title.clone())
        } else {
            note.title.clone()
        };
        let next_version = note.version + 1;
        let now = now_str();
        let clean_proposal_hint = clean_inline_trigger_text(&proposal.trigger_hint);

        let raw_db_hint: String = self
            .conn
            .query_row(
                "SELECT trigger_hint FROM notes WHERE id = ?1",
                params![note.id],
                |row| row.get(0),
            )
            .unwrap_or_default();
        let mut pre_apply_meta = ProposalPreApplyMeta {
            prev_pinned: note.pinned,
            prev_project: note.project.clone(),
            prev_trigger_hint: raw_db_hint.clone(),
            prev_title: note.title.clone(),
            created_split_note_id: String::new(),
            merged_split_note_id: String::new(),
            merged_split_prev_content: String::new(),
        };

        let trimmed_raw_hint = clean_inline_trigger_text(&raw_db_hint);
        let existing_is_empty_or_default = trimmed_raw_hint.is_empty()
            || trimmed_raw_hint == "查阅该项目相关实现时"
            || trimmed_raw_hint == "查阅相关模块历史经验与注意事项时阅读"
            || trimmed_raw_hint == derive_default_trigger_hint(&note.title, &note.content);

        let should_update_trigger = !clean_proposal_hint.is_empty()
            && (proposal.kind != "修正"
                || existing_is_empty_or_default
                || !proposal.before_text.trim().is_empty()
                || has_meta_mutation);

        self.write_note_file(Path::new(&note.file_path), &updated_content)?;

        let next_pinned_int: i64 = match proposal.target_pinned {
            Some(true) => 1,
            Some(false) => 0,
            None => {
                if note.pinned {
                    1
                } else {
                    0
                }
            }
        };

        if should_update_trigger {
            self.conn
                .execute(
                    "UPDATE notes SET title = ?1, content = ?2, version = ?3, updated_at = ?4, trigger_hint = ?5, pinned = ?6, exposed_count = 0 WHERE id = ?7",
                    params![
                        effective_title,
                        updated_content,
                        next_version,
                        now,
                        clean_proposal_hint,
                        next_pinned_int,
                        note.id
                    ],
                )
                .map_err(|e| format!("更新笔记失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "UPDATE notes SET title = ?1, content = ?2, version = ?3, updated_at = ?4, pinned = ?5, exposed_count = 0 WHERE id = ?6",
                    params![
                        effective_title,
                        updated_content,
                        next_version,
                        now,
                        next_pinned_int,
                        note.id
                    ],
                )
                .map_err(|e| format!("更新笔记失败: {e}"))?;
        }

        self.upsert_fts(
            &note.id,
            &note.scope,
            &note.project,
            &effective_title,
            &updated_content,
        )?;

        let summary_prefix = if auto_applied { "自主生效" } else { "采纳建议" };
        self.conn
            .execute(
                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    note.id,
                    next_version,
                    updated_content,
                    format!("{summary_prefix}：{}", proposal.title),
                    now
                ],
            )
            .map_err(|e| format!("记录历史快照失败: {e}"))?;

        let mut final_note_id = note.id.clone();
        let target_proj_clean = proposal.target_project.trim();
        if !target_proj_clean.is_empty() && target_proj_clean != note.project {
            let moved_note = self.move_note_project(&note.id, target_proj_clean)?;
            final_note_id = moved_note.id;
        }

        if let Some(split_spec) = self.get_proposal_split_payload(&proposal.id) {
            let sp_proj = split_spec.project.trim();
            let sp_title = if split_spec.title.trim().is_empty() {
                format!("{}（{}）", note.title.trim(), sp_proj)
            } else {
                split_spec.title.trim().to_string()
            };
            let sp_hint = clean_inline_trigger_text(&split_spec.trigger_hint);
            let sp_content_raw = split_spec.content.trim();
            let existing_split_id: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM notes
                     WHERE scope = 'personal'
                       AND project = ?1
                       AND LOWER(TRIM(title)) = LOWER(TRIM(?2))
                       AND id != ?3
                     LIMIT 1",
                    params![sp_proj, sp_title, final_note_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("检查拆分目标同标题笔记失败: {e}"))?;

            if let Some(existing_id) = existing_split_id {
                let existing_split = self.read_note(&existing_id)?;
                pre_apply_meta.merged_split_note_id = existing_split.id.clone();
                pre_apply_meta.merged_split_prev_content = existing_split.content.clone();
                let append_body = if sp_content_raw.trim_start().starts_with("# ") {
                    sp_content_raw
                        .lines()
                        .skip(1)
                        .collect::<Vec<_>>()
                        .join("\n")
                        .trim()
                        .to_string()
                } else {
                    sp_content_raw.to_string()
                };
                let merged_content = if append_body.is_empty() {
                    existing_split.content.clone()
                } else {
                    format!(
                        "{}\n\n{}\n",
                        existing_split.content.trim_end_matches('\n'),
                        append_body
                    )
                };
                self.save_note(
                    &existing_split.id,
                    &existing_split.title,
                    &merged_content,
                    Some(&format!("从《{}》拆分合并", note.title)),
                )?;
                if !sp_hint.is_empty() && existing_split.trigger_hint.trim().is_empty() {
                    let _ = self.update_note_trigger(&existing_split.id, &sp_hint);
                }
            } else {
                let final_split_content = if sp_content_raw.trim_start().starts_with('#') {
                    format!("{}\n", sp_content_raw.trim_end())
                } else {
                    format!("# {sp_title}\n\n{}\n", sp_content_raw.trim_end())
                };
                let created_split = self.create_note_internal(
                    sp_proj,
                    &sp_title,
                    &final_split_content,
                    None,
                    &format!("从《{}》拆分剥离", note.title),
                    (!sp_hint.is_empty()).then_some(sp_hint.as_str()),
                )?;
                pre_apply_meta.created_split_note_id = created_split.id;
            }
        }

        let pre_apply_meta_json = serde_json::to_string(&pre_apply_meta)
            .map_err(|e| format!("序列化提案前序元数据快照失败: {e}"))?;

        self.conn
            .execute(
                "UPDATE proposals
                 SET status = 'approved',
                     target_note_id = ?1,
                     needs_rewrite = 0,
                     auto_applied = ?2,
                     applied_at = ?3,
                     gate_hold_reason = '',
                     undone_at = '',
                     pre_apply_text = ?4,
                     pre_apply_meta_json = ?5
                 WHERE id = ?6",
                params![
                    final_note_id,
                    auto_flag,
                    now,
                    pre_apply_text,
                    pre_apply_meta_json,
                    proposal.id
                ],
            )
            .map_err(|e| format!("更新建议状态失败: {e}"))?;

        let final_note = self.read_note(&final_note_id)?;
        self.clear_personal_note_tombstone(&final_note.project, &final_note.slug)?;
        self.clear_stale_anchor_dismissal(&final_note_id);
        let sibling_pending: Vec<(String, String)> = self
            .conn
            .prepare(
                "SELECT id, before_text
                 FROM proposals
                 WHERE status = 'pending'
                   AND target_note_id = ?1
                   AND id != ?2
                   AND id NOT LIKE 'prop-sync-%'",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![final_note_id, proposal.id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()
            })
            .unwrap_or_default();
        for (other_id, other_before_text) in sibling_pending {
            if other_before_text.is_empty() || !updated_content.contains(&other_before_text) {
                let _ = self
                    .conn
                    .execute("DELETE FROM proposals WHERE id = ?1", params![other_id]);
            }
        }
        self.clear_note_auto_heal_fingerprints(&final_note_id);

        self.maybe_auto_sync_skills();

        let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        let updated_note = self.read_note(&final_note_id)?;
        Ok(ApproveResult {
            proposal: updated_proposal,
            updated_note,
        })
    }

    fn has_valid_skill_frontmatter(raw: &str) -> bool {
        let normalized = raw.replace("\r\n", "\n");
        let trimmed = normalized.trim_start();
        let Some(rest) = trimmed.strip_prefix("---\n") else {
            return false;
        };
        let end_idx = rest
            .find("\n---\n")
            .or_else(|| rest.ends_with("\n---").then(|| rest.len() - 4));
        let Some(end_idx) = end_idx else {
            return false;
        };
        let fm = &rest[..end_idx];
        let lines: Vec<&str> = fm.lines().collect();
        let mut has_name = false;
        let mut has_desc = false;
        let mut i = 0usize;
        while i < lines.len() {
            let line = lines[i].trim();
            if let Some(val) = line.strip_prefix("name:") {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    has_name = true;
                }
            } else if let Some(val) = line.strip_prefix("description:") {
                let v = val.trim();
                if matches!(v, ">-" | ">" | "|" | "|-") {
                    let mut j = i + 1;
                    let mut block_has_text = false;
                    while j < lines.len()
                        && (lines[j].starts_with(' ') || lines[j].starts_with('\t'))
                    {
                        if !lines[j].trim().is_empty() {
                            block_has_text = true;
                        }
                        j += 1;
                    }
                    if block_has_text {
                        has_desc = true;
                    }
                    i = j.saturating_sub(1);
                } else {
                    let cleaned = v.trim_matches('"').trim_matches('\'').trim();
                    if !cleaned.is_empty() {
                        has_desc = true;
                    }
                }
            }
            i += 1;
        }
        has_name && has_desc
    }

    pub fn evaluate_autonomous_admission(&self, proposal: &Proposal) -> Result<(), String> {
        if proposal.id.starts_with("prop-sync-")
            || proposal.title.contains("冲突")
            || proposal.source_context.contains("并发")
        {
            return Err("多设备并发修改冲突，需手动确认保留版本".to_string());
        }

        if proposal.kind == "清理" {
            if proposal.target_type != "note" || proposal.target_note_id.trim().is_empty() {
                return Err("清理提案缺少目标笔记标识".to_string());
            }
            let Ok(note) = self.read_note(&proposal.target_note_id) else {
                return Err("目标个人笔记不存在或为只读副本".to_string());
            };
            if note.scope != "personal" {
                return Err("目标个人笔记不存在或为只读副本".to_string());
            }
            if note.pinned {
                return Err("置顶笔记受保护，不自动清理".to_string());
            }
            return Ok(());
        }

        if proposal.target_type == "skill" {
            if !Self::has_valid_skill_frontmatter(&proposal.after_text) {
                return Err("Skill 缺少合法的头部元数据".to_string());
            }
            let slug = proposal.target_skill_slug.trim().to_ascii_lowercase();
            if !slug.is_empty() {
                let skill_md = self.data_dir.join("skills").join(&slug).join("SKILL.md");
                if skill_md.is_file() {
                    if let Ok(existing) = fs::read_to_string(&skill_md) {
                        if !existing.trim().is_empty() {
                            let before_lines = existing.lines().count();
                            let after_lines = proposal.after_text.lines().count();
                            if before_lines >= 20 && after_lines * 100 < before_lines * 75 {
                                return Err("Skill 篇幅缩减超过安全阈值，已挂起防误删".to_string());
                            }
                        }
                    }
                }
            }
            return Ok(());
        }

        let split_spec = self.get_proposal_split_payload(&proposal.id);

        if proposal.after_text.trim().is_empty()
            && proposal.target_pinned.is_none()
            && proposal.target_project.trim().is_empty()
        {
            return Err("提案生成正文为空".to_string());
        }

        if proposal.target_note_id.trim().is_empty() {
            if proposal.after_text.trim().is_empty() {
                return Err("提案生成正文为空".to_string());
            }
            let final_content = if proposal.after_text.trim_start().starts_with('#') {
                format!("{}\n", proposal.after_text.trim_end())
            } else {
                format!(
                    "# {}\n\n{}\n",
                    proposal.title.trim(),
                    proposal.after_text.trim_end()
                )
            };
            let char_count = final_content.chars().count();
            if char_count > 550 {
                return Err("新增笔记超出 550 字精炼上限".to_string());
            }
            let non_empty_lines = final_content
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();
            if non_empty_lines < 2 {
                return Err("提案生成正文为空".to_string());
            }
            if proposal.target_pinned == Some(true) {
                let eff_proj = if !proposal.target_project.trim().is_empty() {
                    proposal.target_project.trim()
                } else {
                    proposal.project.trim()
                };
                let pinned_count: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM notes WHERE scope = 'personal' AND project = ?1 AND pinned = 1",
                        params![eff_proj],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if pinned_count >= 5 {
                    return Err("当前项目置顶条目已满，需确认后再置顶".to_string());
                }
                if char_count > 420 {
                    return Err("置顶笔记需精炼在 420 字以内".to_string());
                }
            }
            return Ok(());
        }

        let Ok(note) = self.read_note(&proposal.target_note_id) else {
            return Err("目标个人笔记不存在或为只读副本".to_string());
        };
        if note.scope != "personal" {
            return Err("目标个人笔记不存在或为只读副本".to_string());
        }

        let has_meta_mutation = proposal.target_pinned.is_some()
            || (!proposal.target_project.trim().is_empty()
                && proposal.target_project.trim() != note.project);
        let updated_content = if proposal.before_text.is_empty() {
            if proposal.after_text.trim().is_empty() && has_meta_mutation {
                note.content.clone()
            } else {
                let base = note.content.trim_end_matches('\n');
                format!("{base}\n\n{}\n", proposal.after_text.trim_end())
            }
        } else {
            apply_text_patch(&note.content, &proposal.before_text, &proposal.after_text)
                .map_err(|_| "目标笔记原文已变动，补丁未能自动对齐".to_string())?
        };
        let before_chars = note.content.chars().count();
        let after_chars = updated_content.chars().count();
        if let Some(ref sp) = split_spec {
            let split_chars = sp.content.trim().chars().count();
            if updated_content.trim().is_empty() || split_chars == 0 {
                return Err("拆分后原笔记与衍生笔记均不能为空".to_string());
            }
            if after_chars > 550 || split_chars > 550 {
                return Err("拆分后原笔记或衍生笔记超出 550 字精炼上限，需确认后生效".to_string());
            }
            if before_chars >= 200 && (after_chars + split_chars) * 100 < before_chars * 55 {
                return Err("笔记正文缩减超过安全阈值，已挂起防误删".to_string());
            }
        } else {
            let is_structured_refinement = after_chars >= 120
                && updated_content.trim_start().starts_with("# ")
                && updated_content
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
                    >= 3;
            if before_chars >= 200 && after_chars * 100 < before_chars * 55 && !is_structured_refinement
            {
                return Err("笔记正文缩减超过安全阈值，已挂起防误删".to_string());
            }
        }
        if proposal.target_pinned == Some(true) {
            let eff_proj = if !proposal.target_project.trim().is_empty() {
                proposal.target_project.trim()
            } else {
                note.project.as_str()
            };
            let pinned_count: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM notes
                     WHERE scope = 'personal' AND project = ?1 AND pinned = 1 AND id != ?2",
                    params![eff_proj, note.id],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if pinned_count >= 5 {
                return Err("当前项目置顶条目已满，需确认后再置顶".to_string());
            }
            if after_chars > 420 {
                return Err("置顶笔记需精炼在 420 字以内".to_string());
            }
        }
        if after_chars > 650 && !(before_chars > 650 && after_chars < before_chars) {
            return Err("修订后笔记超出 650 字精炼上限".to_string());
        }
        if after_chars > 12_000 {
            return Err("笔记正文超出长度上限".to_string());
        }
        Ok(())
    }

    pub fn process_autonomous_proposals(&self) -> Result<(usize, usize), String> {
        let candidates: Vec<Proposal> = self
            .list_proposals()?
            .into_iter()
            .filter(|p| p.status == "pending" && p.gate_hold_reason.trim().is_empty())
            .collect();

        let mut auto_applied_count = 0usize;
        let mut gate_held_count = 0usize;

        for proposal in candidates {
            let current_status: Option<(String, String)> = self
                .conn
                .query_row(
                    "SELECT status, COALESCE(gate_hold_reason, '') FROM proposals WHERE id = ?1",
                    params![proposal.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("检查待审提案状态失败: {e}"))?;
            let Some((status, hold_reason)) = current_status else {
                continue;
            };
            if status != "pending" || !hold_reason.trim().is_empty() {
                continue;
            }

            match self.evaluate_autonomous_admission(&proposal) {
                Ok(()) => {
                    self.approve_proposal_internal(&proposal.id, true)?;
                    auto_applied_count += 1;
                }
                Err(reason) => {
                    self.conn
                        .execute(
                            "UPDATE proposals SET gate_hold_reason = ?1 WHERE id = ?2",
                            params![reason, proposal.id],
                        )
                        .map_err(|e| format!("写入安全闸门拦截原因失败: {e}"))?;
                    gate_held_count += 1;
                }
            }
        }

        Ok((auto_applied_count, gate_held_count))
    }

    pub fn undo_proposal(&self, proposal_id: &str) -> Result<Proposal, String> {
        let (proposal, _, target_slug) = self.get_proposal_raw(proposal_id)?;
        if proposal.status != "approved" || !proposal.undone_at.trim().is_empty() {
            return Err("仅支持撤回已生效且尚未撤回的提案".to_string());
        }

        let (stored_pre_apply, stored_pre_meta_json): (String, String) = self
            .conn
            .query_row(
                "SELECT COALESCE(pre_apply_text, ''), COALESCE(pre_apply_meta_json, '') FROM proposals WHERE id = ?1",
                params![proposal_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("查询提案前序快照失败: {e}"))?
            .unwrap_or_default();
        let pre_apply_meta: Option<ProposalPreApplyMeta> = if stored_pre_meta_json.trim().is_empty() {
            None
        } else {
            serde_json::from_str(&stored_pre_meta_json).ok()
        };
        let snapshot_text = if stored_pre_apply.is_empty() && proposal.kind != "新增" {
            proposal.before_text.clone()
        } else {
            stored_pre_apply
        };

        let now = now_str();

        if proposal.target_type == "skill" {
            let slug = if !proposal.target_skill_slug.trim().is_empty() {
                proposal.target_skill_slug.trim().to_ascii_lowercase()
            } else {
                target_slug.trim().to_ascii_lowercase()
            };
            if slug.is_empty() {
                return Err("Skill 提案缺少目标标识，无法撤回".to_string());
            }
            let skill_dir = self.data_dir.join("skills").join(&slug);
            let skill_md = skill_dir.join("SKILL.md");
            if skill_md.is_file() {
                let rev_dir = self.data_dir.join("backups").join("skill-revisions");
                let _ = fs::create_dir_all(&rev_dir);
                let ts = Local::now().format("%Y%m%d-%H%M%S");
                let _ = fs::copy(&skill_md, rev_dir.join(format!("{slug}-undo-{ts}.md")));
            }
            let home = self.resolve_skill_hub_home();
            if !snapshot_text.trim().is_empty() {
                fs::create_dir_all(&skill_dir)
                    .map_err(|e| format!("恢复 Skill 真源目录失败: {e}"))?;
                fs::write(&skill_md, &snapshot_text)
                    .map_err(|e| format!("恢复 Skill 原文失败: {e}"))?;
                let _ = crate::skill_hub::sync_all_skills_multi_agent_with_home(
                    &self.data_dir,
                    &home,
                    self,
                    None,
                );
                self.maybe_auto_sync_skills();
            } else {
                let _ = crate::skill_hub::release_workflow_skill_with_home(
                    &self.data_dir,
                    &home,
                    self,
                    &slug,
                    true,
                );
                if skill_dir.is_dir() {
                    let _ = fs::remove_dir_all(&skill_dir);
                }
                let _ = crate::skill_hub::sync_all_skills_multi_agent_with_home(
                    &self.data_dir,
                    &home,
                    self,
                    None,
                );
                self.maybe_auto_sync_skills();
            }

            let _ = self.record_dismissal_feedback(
                "工作流Skill",
                &format!("撤回·{}", proposal.kind),
                &proposal.title,
                &proposal.source_context,
            );
            let linked_clue_ids: Vec<String> = self
                .conn
                .prepare("SELECT id FROM clues WHERE proposal_id = ?1")
                .and_then(|mut stmt| {
                    stmt.query_map(params![proposal.id], |row| row.get::<_, String>(0))?
                        .collect::<Result<Vec<_>, _>>()
                })
                .unwrap_or_default();
            for cid in linked_clue_ids {
                let _ = self.conn.execute(
                    "UPDATE clues
                     SET status = 'dismissed',
                         triage_status = 'dismissed',
                         triage_reason = '对应 Skill 变更已被撤回'
                     WHERE id = ?1",
                    params![cid],
                );
                let pair_key = format!("{cid}:{slug}");
                let _ = self.conn.execute(
                    "INSERT OR REPLACE INTO rsi_dismissed_pairs (pair_key, created_at) VALUES (?1, ?2)",
                    params![pair_key, now],
                );
            }
        } else if proposal.kind == "新增" {
            if !proposal.target_note_id.trim().is_empty() {
                if let Ok(note) = self.read_note(&proposal.target_note_id) {
                    if note.scope == "personal" {
                        self.backup_deleted_personal_note(&note.slug, &note.title, &note.content);
                        match fs::remove_file(Path::new(&note.file_path)) {
                            Ok(()) => {}
                            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                            Err(err) => return Err(format!("删除新增笔记磁盘文件失败: {err}")),
                        }
                        self.conn
                            .execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id])
                            .map_err(|e| format!("清理全文索引失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM revisions WHERE note_id = ?1", params![note.id])
                            .map_err(|e| format!("清理版本历史失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM team_inbox WHERE note_id = ?1", params![note.id])
                            .map_err(|e| format!("清理协作待发布队列失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM notes WHERE id = ?1", params![note.id])
                            .map_err(|e| format!("删除新增笔记记录失败: {e}"))?;
                        let tomb_slug = if note.slug.trim().is_empty() {
                            slugify(&note.title)
                        } else {
                            note.slug.clone()
                        };
                        self.record_personal_note_tombstone(
                            &note.project,
                            &tomb_slug,
                            &content_hash(&note.content),
                            &now,
                        )?;
                        self.maybe_auto_sync_skills();
                    }
                }
            }
            let _ = self.record_dismissal_feedback(
                &proposal.project,
                &format!("撤回·{}", proposal.kind),
                &proposal.title,
                &proposal.source_context,
            );
        } else if proposal.kind == "清理" {
            if snapshot_text.trim().is_empty() {
                return Err("缺少清理前原文快照，无法自动恢复该笔记".to_string());
            }
            let project = if proposal.project.trim().is_empty() {
                "通用"
            } else {
                proposal.project.trim()
            };
            let note_id = proposal.target_note_id.trim();
            if note_id.is_empty() {
                return Err("清理提案缺少目标笔记标识，无法恢复".to_string());
            }
            let slug = if !target_slug.trim().is_empty() {
                slugify(&target_slug)
            } else if let Some(rest) =
                note_id.strip_prefix(&format!("personal-{}-", project_folder(project)))
            {
                rest.to_string()
            } else {
                slugify(&proposal.title)
            };
            let disk_path = self.note_disk_path("personal", project, &slug);
            self.write_note_file(&disk_path, &snapshot_text)?;
            let restored_title = extract_leading_markdown_h1(&snapshot_text).unwrap_or_else(|| {
                let cleaned = proposal
                    .title
                    .trim()
                    .trim_start_matches("清理过时笔记：《")
                    .trim_start_matches("清理沉睡笔记：《")
                    .trim_end_matches('》')
                    .trim();
                if cleaned.is_empty() {
                    slug.clone()
                } else {
                    cleaned.to_string()
                }
            });
            let restored_hint = if !proposal.trigger_hint.trim().is_empty() {
                clean_inline_trigger_text(&proposal.trigger_hint)
            } else {
                derive_default_trigger_hint(&restored_title, &snapshot_text)
            };
            let max_rev: u32 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM revisions WHERE note_id = ?1",
                    params![note_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            let next_version = max_rev + 1;
            let path_str = disk_path.to_string_lossy().to_string();
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO notes (
                        id, scope, project, slug, title, content, file_path,
                        version, updated_at, trigger_hint, pinned, hit_count, exposed_count, last_hit_at
                     ) VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, 0, '')",
                    params![
                        note_id,
                        project,
                        slug,
                        restored_title,
                        snapshot_text,
                        path_str,
                        next_version,
                        now,
                        restored_hint
                    ],
                )
                .map_err(|e| format!("恢复已清理笔记记录失败: {e}"))?;
            self.upsert_fts(note_id, "personal", project, &restored_title, &snapshot_text)?;
            self.conn
                .execute(
                    "INSERT INTO revisions (note_id, version, content, summary, created_at)
                     VALUES (?1, ?2, ?3, '撤回清理并恢复笔记', ?4)",
                    params![note_id, next_version, snapshot_text, now],
                )
                .map_err(|e| format!("记录恢复快照失败: {e}"))?;
            self.clear_personal_note_tombstone(project, &slug)?;
            let note_lower = note_id.to_ascii_lowercase();
            for prefix in ["dormant", "stale_anchor"] {
                let pair_key = format!("{prefix}:{note_lower}");
                let _ = self.conn.execute(
                    "INSERT OR REPLACE INTO rsi_dismissed_pairs (pair_key, created_at) VALUES (?1, ?2)",
                    params![pair_key, now],
                );
            }
            self.maybe_auto_sync_skills();
        } else {
            if snapshot_text.trim().is_empty() {
                return Err("缺少修订前原文快照，无法自动撤回".to_string());
            }
            if proposal.target_note_id.trim().is_empty() {
                return Err("提案缺少目标笔记标识，无法撤回".to_string());
            }
            if let Ok(note) = self.read_note(&proposal.target_note_id) {
                if note.scope != "personal" {
                    return Err("共享只读副本不支持直接撤回修改".to_string());
                }
                let next_version = note.version + 1;
                let restored_title = pre_apply_meta
                    .as_ref()
                    .map(|m| m.prev_title.trim())
                    .filter(|t| !t.is_empty())
                    .map(|t| t.to_string())
                    .or_else(|| extract_leading_markdown_h1(&snapshot_text))
                    .unwrap_or_else(|| note.title.clone());
                self.write_note_file(Path::new(&note.file_path), &snapshot_text)?;
                if let Some(ref meta) = pre_apply_meta {
                    let prev_pinned_int: i64 = if meta.prev_pinned { 1 } else { 0 };
                    self.conn
                        .execute(
                            "UPDATE notes
                             SET title = ?1, content = ?2, version = ?3, updated_at = ?4, pinned = ?5, trigger_hint = ?6
                             WHERE id = ?7",
                            params![
                                restored_title,
                                snapshot_text,
                                next_version,
                                now,
                                prev_pinned_int,
                                meta.prev_trigger_hint,
                                note.id
                            ],
                        )
                        .map_err(|e| format!("恢复笔记上一版本失败: {e}"))?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE notes
                             SET title = ?1, content = ?2, version = ?3, updated_at = ?4
                             WHERE id = ?5",
                            params![restored_title, snapshot_text, next_version, now, note.id],
                        )
                        .map_err(|e| format!("恢复笔记上一版本失败: {e}"))?;
                }
                self.upsert_fts(
                    &note.id,
                    &note.scope,
                    &note.project,
                    &restored_title,
                    &snapshot_text,
                )?;
                self.conn
                    .execute(
                        "INSERT INTO revisions (note_id, version, content, summary, created_at)
                         VALUES (?1, ?2, ?3, '撤回演进修订并恢复上一版本', ?4)",
                        params![note.id, next_version, snapshot_text, now],
                    )
                    .map_err(|e| format!("记录撤回快照失败: {e}"))?;
                if let Some(ref meta) = pre_apply_meta {
                    let prev_proj = meta.prev_project.trim();
                    if !prev_proj.is_empty() && prev_proj != note.project {
                        self.move_note_project(&note.id, prev_proj)?;
                    }
                }
            } else {
                let project = pre_apply_meta
                    .as_ref()
                    .map(|m| m.prev_project.trim())
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| {
                        if proposal.project.trim().is_empty() {
                            "通用"
                        } else {
                            proposal.project.trim()
                        }
                    });
                let slug = if !target_slug.trim().is_empty() {
                    slugify(&target_slug)
                } else if let Some(rest) = proposal
                    .target_note_id
                    .trim()
                    .strip_prefix(&format!("personal-{}-", project_folder(project)))
                {
                    rest.to_string()
                } else {
                    slugify(&proposal.title)
                };
                let disk_path = self.note_disk_path("personal", project, &slug);
                self.write_note_file(&disk_path, &snapshot_text)?;
                let restored_title = pre_apply_meta
                    .as_ref()
                    .map(|m| m.prev_title.trim())
                    .filter(|t| !t.is_empty())
                    .map(|t| t.to_string())
                    .or_else(|| extract_leading_markdown_h1(&snapshot_text))
                    .unwrap_or_else(|| proposal.title.clone());
                let restored_hint = if let Some(ref meta) = pre_apply_meta {
                    meta.prev_trigger_hint.clone()
                } else if !proposal.trigger_hint.trim().is_empty() {
                    clean_inline_trigger_text(&proposal.trigger_hint)
                } else {
                    derive_default_trigger_hint(&restored_title, &snapshot_text)
                };
                let restored_pinned: i64 = pre_apply_meta
                    .as_ref()
                    .map(|m| if m.prev_pinned { 1 } else { 0 })
                    .unwrap_or(0);
                let max_rev: u32 = self
                    .conn
                    .query_row(
                        "SELECT COALESCE(MAX(version), 0) FROM revisions WHERE note_id = ?1",
                        params![proposal.target_note_id],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                let next_version = max_rev + 1;
                let path_str = disk_path.to_string_lossy().to_string();
                self.conn
                    .execute(
                        "INSERT OR REPLACE INTO notes (
                            id, scope, project, slug, title, content, file_path,
                            version, updated_at, trigger_hint, pinned, hit_count, exposed_count, last_hit_at
                         ) VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0, '')",
                        params![
                            proposal.target_note_id,
                            project,
                            slug,
                            restored_title,
                            snapshot_text,
                            path_str,
                            next_version,
                            now,
                            restored_hint,
                            restored_pinned
                        ],
                    )
                    .map_err(|e| format!("重建笔记记录失败: {e}"))?;
                self.upsert_fts(
                    &proposal.target_note_id,
                    "personal",
                    project,
                    &restored_title,
                    &snapshot_text,
                )?;
                self.conn
                    .execute(
                        "INSERT INTO revisions (note_id, version, content, summary, created_at)
                         VALUES (?1, ?2, ?3, '撤回演进修订并恢复上一版本', ?4)",
                        params![proposal.target_note_id, next_version, snapshot_text, now],
                    )
                    .map_err(|e| format!("记录撤回快照失败: {e}"))?;
                self.clear_personal_note_tombstone(project, &slug)?;
            }
            if let Some(ref meta) = pre_apply_meta {
                let split_created_id = meta.created_split_note_id.trim();
                if !split_created_id.is_empty() {
                    if let Ok(split_note) = self.read_note(split_created_id) {
                        if split_note.scope == "personal" {
                            match fs::remove_file(Path::new(&split_note.file_path)) {
                                Ok(()) => {}
                                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                                Err(err) => {
                                    return Err(format!("删除拆分衍生笔记磁盘文件失败: {err}"))
                                }
                            }
                            self.conn
                                .execute(
                                    "DELETE FROM notes_fts WHERE note_id = ?1",
                                    params![split_note.id],
                                )
                                .map_err(|e| format!("清理衍生笔记全文索引失败: {e}"))?;
                            self.conn
                                .execute(
                                    "DELETE FROM revisions WHERE note_id = ?1",
                                    params![split_note.id],
                                )
                                .map_err(|e| format!("清理衍生笔记版本历史失败: {e}"))?;
                            self.conn
                                .execute(
                                    "DELETE FROM team_inbox WHERE note_id = ?1",
                                    params![split_note.id],
                                )
                                .map_err(|e| format!("清理衍生笔记协作队列失败: {e}"))?;
                            self.conn
                                .execute(
                                    "DELETE FROM notes WHERE id = ?1",
                                    params![split_note.id],
                                )
                                .map_err(|e| format!("删除拆分衍生笔记记录失败: {e}"))?;
                        }
                    }
                }
                let merged_id = meta.merged_split_note_id.trim();
                if !merged_id.is_empty() && !meta.merged_split_prev_content.is_empty() {
                    if let Ok(merged_note) = self.read_note(merged_id) {
                        if merged_note.scope == "personal" {
                            let _ = self.save_note(
                                &merged_note.id,
                                &merged_note.title,
                                &meta.merged_split_prev_content,
                                Some("撤回拆分合并并恢复原笔记"),
                            );
                        }
                    }
                }
            }
            let _ = self.record_dismissal_feedback(
                &proposal.project,
                &format!("撤回·{}", proposal.kind),
                &proposal.title,
                &proposal.source_context,
            );
            self.maybe_auto_sync_skills();
        }

        self.conn
            .execute(
                "UPDATE proposals SET status = 'undone', undone_at = ?1 WHERE id = ?2",
                params![now, proposal.id],
            )
            .map_err(|e| format!("更新提案撤回状态失败: {e}"))?;

        let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        Ok(updated_proposal)
    }


    pub fn prepare_change(
        &self,
        project: &str,
        query: Option<&str>,
    ) -> Result<PrepareChangeResult, String> {
        self.prepare_change_with_path(Some(project), None, query)
    }

    pub fn prepare_change_with_path(
        &self,
        project: Option<&str>,
        project_path: Option<&str>,
        query: Option<&str>,
    ) -> Result<PrepareChangeResult, String> {
        let resolved_project = self.resolve_project_with_optional_path(project, project_path, &[]);
        let clean_project = resolved_project.trim();

        let mut seen_ids = std::collections::HashSet::new();
        let mut candidate_summaries = Vec::new();

        if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
            let matched = self.search_notes(
                Some(q),
                Some("personal"),
                if clean_project.is_empty() {
                    None
                } else {
                    Some(clean_project)
                },
            )?;
            for item in matched {
                if seen_ids.insert(item.id.clone()) {
                    candidate_summaries.push(item);
                }
            }
        }

        // Always supplement with existing personal notes of the project so AI can avoid duplicates
        let project_notes = self.search_notes(
            None,
            Some("personal"),
            if clean_project.is_empty() {
                None
            } else {
                Some(clean_project)
            },
        )?;
        for item in project_notes {
            if candidate_summaries.len() >= 8 {
                break;
            }
            if seen_ids.insert(item.id.clone()) {
                candidate_summaries.push(item);
            }
        }

        let mut existing_notes = Vec::with_capacity(candidate_summaries.len());
        for summary in candidate_summaries {
            let detail = self.read_note(&summary.id)?;
            let mut chars = detail.content.chars();
            let snippet: String = chars.by_ref().take(1500).collect();
            let content_snippet = if chars.next().is_some() {
                format!("{snippet}\n...(已截断，完整内容请调用 sevo_read)")
            } else {
                snippet
            };
            existing_notes.push(PrepareChangeNote {
                id: detail.id,
                title: detail.title,
                project: detail.project,
                slug: detail.slug,
                file_path: detail.file_path,
                excerpt: summary.excerpt,
                content_snippet,
                version: detail.version,
                updated_at: detail.updated_at,
            });
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, kind, title, project, target_note_id, COALESCE(reject_reason, ''), after_text, revision_count
                 FROM proposals
                 WHERE status = 'pending'
                   AND needs_rewrite = 1
                   AND reject_reason IS NOT NULL
                   AND TRIM(reject_reason) != ''
                 ORDER BY CASE WHEN project = ?1 THEN 0 ELSE 1 END, rowid DESC",
            )
            .map_err(|e| format!("查询被打回提案失败: {e}"))?;

        let rows = stmt
            .query_map(params![clean_project], |row| {
                Ok(RejectedProposalHint {
                    proposal_id: row.get(0)?,
                    kind: row.get(1)?,
                    title: row.get(2)?,
                    project: row.get(3)?,
                    target_note_id: row.get(4)?,
                    reject_reason: row.get(5)?,
                    after_text: row.get(6)?,
                    revision_count: row.get::<_, u32>(7)?,
                })
            })
            .map_err(|e| format!("映射被打回提案失败: {e}"))?;

        let mut rejected_proposals = Vec::new();
        for row in rows {
            rejected_proposals.push(row.map_err(|e| format!("读取被打回提案失败: {e}"))?);
        }

        Ok(PrepareChangeResult {
            project: clean_project.to_string(),
            existing_notes,
            rejected_proposals,
        })
    }

    pub fn submit_change(&self, input: SubmitChangeInput) -> Result<SubmitChangeResult, String> {
        let project = input.project.trim();
        let kind = input.kind.trim();
        let title = input.title.trim();
        let scene = input.scene.trim();
        let note_id = input.note_id.as_deref().unwrap_or("").trim();
        let target_slug = input.target_slug.as_deref().unwrap_or("").trim();
        let before_text = input.before_text.as_deref().unwrap_or("");
        let after_text = &input.after_text;
        let force_draft = input.force_draft.unwrap_or(false);

        if project.is_empty() {
            return Err("project 不能为空".to_string());
        }
        if !["修正", "新增", "清理"].contains(&kind) {
            return Err("kind 必须是「修正」「新增」「清理」之一".to_string());
        }
        if title.is_empty() {
            return Err("title 不能为空".to_string());
        }
        if scene.is_empty() {
            return Err("scene 不能为空，请说明触发此次沉淀的现场原因".to_string());
        }
        if note_id.is_empty() && kind != "新增" {
            return Err("未指定 note_id 时，仅支持提交「新增」型建议；修改或清理已有笔记请传入 note_id".to_string());
        }

        let existing_pending: Option<(String, i64)> = if !note_id.is_empty() {
            self.conn
                .query_row(
                    "SELECT id, revision_count
                     FROM proposals
                     WHERE status = 'pending'
                       AND COALESCE(target_type, 'note') != 'skill'
                       AND target_note_id = ?1
                       AND id NOT LIKE 'prop-sync-%'
                     ORDER BY rowid DESC
                     LIMIT 1",
                    params![note_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("查询同目标待审提案失败: {e}"))?
        } else {
            None
        };

        let proposal_id = if let Some((ref existing_id, _)) = existing_pending {
            existing_id.clone()
        } else {
            let seq = PROPOSAL_SEQ.fetch_add(1, Ordering::SeqCst);
            format!("prop-mcp-{}-{seq}", Local::now().timestamp_millis())
        };

        let self_check = self.evaluate_self_check(
            &proposal_id,
            project,
            kind,
            note_id,
            before_text,
            after_text,
        )?;

        if !self_check.all_passed && !force_draft {
            let failed_reasons: Vec<String> = self_check
                .items
                .iter()
                .filter(|item| !item.passed)
                .map(|item| format!("【{}】{}", item.label, item.detail))
                .collect();
            return Err(format!(
                "自检未通过，已拦截入库（请修正后重新提交，或仅在确需暂存草稿时传入 force_draft: true）：\n{}",
                failed_reasons.join("\n")
            ));
        }

        let now = now_str();
        let clean_slug = if note_id.is_empty() {
            if target_slug.is_empty() {
                slugify(title)
            } else {
                slugify(target_slug)
            }
        } else {
            String::new()
        };
        let clean_trigger_hint = input
            .trigger_hint
            .as_deref()
            .map(clean_inline_trigger_text)
            .unwrap_or_default();
        let cleaned_summary = input
            .summary_points
            .as_deref()
            .map(clean_summary_points)
            .unwrap_or_default();
        let summary_json = serde_json::to_string(&cleaned_summary)
            .map_err(|e| format!("序列化提案改动要点失败: {e}"))?;

        let target_pinned_db: Option<i64> = input.target_pinned.map(|b| if b { 1 } else { 0 });
        let target_project_clean = input
            .target_project
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let split_payload_json = if let Some(ref sp) = input.split_note {
            let sp_proj = sp.project.trim().to_string();
            let sp_content = sp.content.trim().to_string();
            if sp_proj.is_empty() || sp_content.is_empty() {
                return Err("拆分笔记的目标项目与正文均不能为空".to_string());
            }
            let normalized = SplitNotePayload {
                project: sp_proj,
                title: sp.title.trim().to_string(),
                trigger_hint: clean_inline_trigger_text(&sp.trigger_hint),
                content: sp_content,
            };
            serde_json::to_string(&normalized)
                .map_err(|e| format!("序列化拆分笔记载荷失败: {e}"))?
        } else {
            String::new()
        };

        if let Some((_, existing_rev)) = existing_pending {
            self.conn
                .execute(
                    "UPDATE proposals
                     SET kind = ?2,
                         title = ?3,
                         project = ?4,
                         source_context = ?5,
                         before_text = ?6,
                         after_text = ?7,
                         compact_after_text = '',
                         trigger_hint = ?8,
                         summary_json = ?9,
                         status = 'pending',
                         reject_reason = NULL,
                         needs_rewrite = 0,
                         gate_hold_reason = '',
                         revision_count = ?10,
                         created_at = ?11,
                         target_pinned = ?12,
                         target_project = ?13,
                         split_payload_json = ?14
                     WHERE id = ?1",
                    params![
                        proposal_id,
                        kind,
                        title,
                        project,
                        scene,
                        before_text,
                        after_text,
                        clean_trigger_hint,
                        summary_json,
                        existing_rev + 1,
                        now,
                        target_pinned_db,
                        target_project_clean,
                        split_payload_json
                    ],
                )
                .map_err(|e| format!("更新同目标待审建议失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "INSERT INTO proposals (
                        id, kind, title, project, target_note_id, target_slug,
                        source_context, before_text, after_text, compact_after_text, trigger_hint,
                        summary_json, status, reject_reason, needs_rewrite, revision_count, created_at,
                        target_pinned, target_project, split_payload_json
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '', ?10, ?11, 'pending', NULL, 0, 0, ?12, ?13, ?14, ?15)",
                    params![
                        proposal_id,
                        kind,
                        title,
                        project,
                        note_id,
                        clean_slug,
                        scene,
                        before_text,
                        after_text,
                        clean_trigger_hint,
                        summary_json,
                        now,
                        target_pinned_db,
                        target_project_clean,
                        split_payload_json
                    ],
                )
                .map_err(|e| format!("写入待处理建议失败: {e}"))?;
        }

        if let Some(ref clue_ids) = input.source_clue_ids {
            if !clue_ids.is_empty() {
                self.mark_clues_curated(clue_ids, &proposal_id)?;
            }
        }

        let forced_draft = !self_check.all_passed && force_draft;
        let (proposal, _, _) = self.get_proposal_raw(&proposal_id)?;
        Ok(SubmitChangeResult {
            proposal,
            self_check,
            forced_draft,
        })
    }

    pub fn resubmit_rejected(
        &self,
        proposal_id: &str,
        after_text: &str,
        title: Option<&str>,
    ) -> Result<ResubmitRejectedResult, String> {
        let (proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        if proposal.status == "approved" {
            return Err("该建议已采纳落盘，无法重新提交".to_string());
        }

        let next_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(&proposal.title)
            .to_string();

        let self_check = self.evaluate_self_check(
            &proposal.id,
            &proposal.project,
            &proposal.kind,
            &proposal.target_note_id,
            &proposal.before_text,
            after_text,
        )?;

        if !self_check.all_passed {
            let failed_reasons: Vec<String> = self_check
                .items
                .iter()
                .filter(|item| !item.passed)
                .map(|item| format!("【{}】{}", item.label, item.detail))
                .collect();
            return Err(format!(
                "重写内容自检未通过，请按提示修改后重新调用 sevo_resubmit_rejected：\n{}",
                failed_reasons.join("\n")
            ));
        }

        let next_rev = proposal.revision_count + 1;
        self.conn
            .execute(
                "UPDATE proposals
                 SET title = ?1, after_text = ?2, needs_rewrite = 0, gate_hold_reason = '', revision_count = ?3, status = 'pending'
                 WHERE id = ?4",
                params![next_title, after_text, next_rev, proposal.id],
            )
            .map_err(|e| format!("更新重写建议失败: {e}"))?;

        let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        Ok(ResubmitRejectedResult {
            proposal: updated_proposal,
            self_check,
        })
    }


    pub fn dismiss_proposal(&self, proposal_id: &str) -> Result<(), String> {
        let (proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        let affected = self
            .conn
            .execute("DELETE FROM proposals WHERE id = ?1", params![proposal_id])
            .map_err(|e| format!("忽略待处理建议失败: {e}"))?;
        if affected == 0 {
            return Err(format!("未找到对应建议: {proposal_id}"));
        }
        // 记录用户忽略偏好，供总编后续提炼时避让同类噪音
        let _ = self.record_dismissal_feedback(
            &proposal.project,
            &format!("提案·{}", proposal.kind),
            &proposal.title,
            &proposal.source_context,
        );
        Ok(())
    }

    pub fn clear_approved_proposals(&self) -> Result<usize, String> {
        let affected = self
            .conn
            .execute("DELETE FROM proposals WHERE status IN ('approved', 'undone')", [])
            .map_err(|e| format!("清理已采纳建议失败: {e}"))?;
        Ok(affected)
    }

    // ==================== 线索池与增量游标 ====================

}
