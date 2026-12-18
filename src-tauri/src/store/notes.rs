use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::Local;
use rusqlite::{params, OptionalExtension};

use crate::models::{
    BootstrapIndexItem, BootstrapPack,
    BootstrapPinnedItem, ImportFileInput, NoteDetail, NoteRevision, NoteSummary,
};
use crate::rsi;
use super::*;
use super::fts_and_text::{build_fts_query, clean_inline_trigger_text, make_excerpt, slugify};
use super::paths_and_git::{dir_name_from_path, extract_worktree_main_repo_and_name};

impl SevoStore {
    pub fn search_notes(
        &self,
        query: Option<&str>,
        scope: Option<&str>,
        project: Option<&str>,
    ) -> Result<Vec<NoteSummary>, String> {
        let q_trimmed = query.unwrap_or("").trim();
        let scope_filter = scope.filter(|s| !s.is_empty() && *s != "all");
        let project_filter = project.filter(|p| !p.is_empty() && *p != "全部");

        let mut results = Vec::new();

        if let Some(fts_expr) = build_fts_query(q_trimmed) {
            let mut sql = String::from(
                "SELECT n.id, n.scope, n.project, n.slug, n.title, n.content, n.file_path, n.version, n.updated_at, n.trigger_hint, n.pinned, n.hit_count, n.last_hit_at, n.exposed_count,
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
            if let Some(p) = project_filter {
                sql.push_str(&format!(" AND n.project = ?{idx}"));
                param_values.push(p.to_string());
            }
            sql.push_str(
                " ORDER BY n.pinned DESC, bm25(notes_fts, 0.0, 0.0, 1.5, 6.0, 4.0, 1.0), CASE WHEN COALESCE(NULLIF(n.status, ''), 'active') = 'dormant' THEN 1 ELSE 0 END ASC, n.updated_at DESC",
            );

            let mut stmt = self
                .conn
                .prepare(&sql)
                .map_err(|e| format!("准备全文搜索失败: {e}"))?;
            let params_refs: Vec<&dyn rusqlite::ToSql> =
                param_values.iter().map(|v| v as &dyn rusqlite::ToSql).collect();

            let rows = stmt
                .query_map(params_refs.as_slice(), |row| {
                    let title: String = row.get(4)?;
                    let content: String = row.get(5)?;
                    let raw_hint: String = row.get(9)?;
                    let pinned: i64 = row.get(10)?;
                    let lifecycle: String = row.get(14).unwrap_or_default();
                    let status: String = row.get(15).unwrap_or_default();
                    Ok(NoteSummary {
                        id: row.get(0)?,
                        scope: row.get(1)?,
                        project: row.get(2)?,
                        slug: row.get(3)?,
                        excerpt: make_excerpt(&content),
                        trigger_hint: effective_trigger_hint(&raw_hint, &title, &content),
                        pinned: pinned != 0,
                        title,
                        file_path: row.get(6)?,
                        version: row.get(7)?,
                        updated_at: row.get(8)?,
                        hit_count: row.get::<_, u32>(11).unwrap_or(0),
                        exposed_count: row.get::<_, u32>(13).unwrap_or(0),
                        last_hit_at: row.get(12).unwrap_or_default(),
                        lifecycle: super::normalize_note_lifecycle(&lifecycle),
                        status: super::normalize_note_status(&status),
                    })
                })
                .map_err(|e| format!("执行全文搜索失败: {e}"))?;

            for row in rows {
                results.push(row.map_err(|e| format!("读取搜索结果失败: {e}"))?);
            }
            return Ok(results);
        }

        let mut sql = String::from(
            "SELECT id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, hit_count, last_hit_at, exposed_count,
                    COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                    COALESCE(NULLIF(status, ''), 'active')
             FROM notes WHERE 1=1",
        );
        let mut param_values: Vec<String> = Vec::new();
        let mut idx = 1;

        if let Some(s) = scope_filter {
            sql.push_str(&format!(" AND scope = ?{idx}"));
            param_values.push(s.to_string());
            idx += 1;
        }
        if let Some(p) = project_filter {
            sql.push_str(&format!(" AND project = ?{idx}"));
            param_values.push(p.to_string());
        }
        sql.push_str(
            " ORDER BY pinned DESC, CASE WHEN COALESCE(NULLIF(status, ''), 'active') = 'dormant' THEN 1 ELSE 0 END ASC, updated_at DESC, rowid ASC",
        );

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("准备笔记列表查询失败: {e}"))?;
        let params_refs: Vec<&dyn rusqlite::ToSql> =
            param_values.iter().map(|v| v as &dyn rusqlite::ToSql).collect();

        let rows = stmt
            .query_map(params_refs.as_slice(), |row| {
                let title: String = row.get(4)?;
                let content: String = row.get(5)?;
                let raw_hint: String = row.get(9)?;
                let pinned: i64 = row.get(10)?;
                let lifecycle: String = row.get(14).unwrap_or_default();
                let status: String = row.get(15).unwrap_or_default();
                Ok(NoteSummary {
                    id: row.get(0)?,
                    scope: row.get(1)?,
                    project: row.get(2)?,
                    slug: row.get(3)?,
                    excerpt: make_excerpt(&content),
                    trigger_hint: effective_trigger_hint(&raw_hint, &title, &content),
                    pinned: pinned != 0,
                    title,
                    file_path: row.get(6)?,
                    version: row.get(7)?,
                    updated_at: row.get(8)?,
                    hit_count: row.get::<_, u32>(11).unwrap_or(0),
                    exposed_count: row.get::<_, u32>(13).unwrap_or(0),
                    last_hit_at: row.get(12).unwrap_or_default(),
                    lifecycle: super::normalize_note_lifecycle(&lifecycle),
                    status: super::normalize_note_status(&status),
                })
            })
            .map_err(|e| format!("查询笔记列表失败: {e}"))?;

        for row in rows {
            results.push(row.map_err(|e| format!("读取笔记失败: {e}"))?);
        }
        Ok(results)
    }

    pub fn read_note(&self, note_id: &str) -> Result<NoteDetail, String> {
        let (mut detail, raw_hint): (NoteDetail, String) = self
            .conn
            .query_row(
                "SELECT id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, hit_count, last_hit_at, exposed_count,
                        COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                        COALESCE(NULLIF(status, ''), 'active')
                 FROM notes WHERE id = ?1",
                params![note_id],
                |row| {
                    let raw_hint: String = row.get(9)?;
                    let pinned: i64 = row.get(10)?;
                    let lifecycle: String = row.get(14).unwrap_or_default();
                    let status: String = row.get(15).unwrap_or_default();
                    Ok((
                        NoteDetail {
                            id: row.get(0)?,
                            scope: row.get(1)?,
                            project: row.get(2)?,
                            slug: row.get(3)?,
                            title: row.get(4)?,
                            content: row.get(5)?,
                            trigger_hint: String::new(),
                            pinned: pinned != 0,
                            file_path: row.get(6)?,
                            version: row.get(7)?,
                            updated_at: row.get(8)?,
                            hit_count: row.get::<_, u32>(11).unwrap_or(0),
                            exposed_count: row.get::<_, u32>(13).unwrap_or(0),
                            last_hit_at: row.get(12).unwrap_or_default(),
                            lifecycle: super::normalize_note_lifecycle(&lifecycle),
                            status: super::normalize_note_status(&status),
                        },
                        raw_hint,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("读取笔记失败: {e}"))?
            .ok_or_else(|| format!("未找到笔记: {note_id}"))?;

        if let Ok(disk_content) = fs::read_to_string(&detail.file_path) {
            detail.content = disk_content;
        }
        detail.trigger_hint = effective_trigger_hint(&raw_hint, &detail.title, &detail.content);
        Ok(detail)
    }

    pub fn toggle_note_pin(&self, note_id: &str, pinned: bool) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        let pinned_int: i64 = if pinned { 1 } else { 0 };
        let next_version = existing.version.max(1) + 1;
        let now = now_str();
        self.conn
            .execute(
                "UPDATE notes SET pinned = ?1, version = ?2, updated_at = ?3 WHERE id = ?4",
                params![pinned_int, next_version, now, existing.id],
            )
            .map_err(|e| format!("更新笔记置顶状态失败: {e}"))?;
        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn set_note_status(&self, note_id: &str, status: &str) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        let next_status = super::normalize_note_status(status);
        let next_version = existing.version.max(1) + 1;
        let now = now_str();
        if next_status == "active" {
            self.conn
                .execute(
                    "UPDATE notes SET status = 'active', exposed_count = 0, version = ?2, updated_at = ?3 WHERE id = ?1",
                    params![existing.id, next_version, now],
                )
                .map_err(|e| format!("恢复笔记活跃状态失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "UPDATE notes SET status = 'dormant', version = ?2, updated_at = ?3 WHERE id = ?1",
                    params![existing.id, next_version, now],
                )
                .map_err(|e| format!("设置笔记休眠状态失败: {e}"))?;
        }
        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn set_note_lifecycle(&self, note_id: &str, lifecycle: &str) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        let next_lifecycle = super::normalize_note_lifecycle(lifecycle);
        let next_version = existing.version.max(1) + 1;
        let now = now_str();
        self.conn
            .execute(
                "UPDATE notes SET lifecycle = ?1, version = ?2, updated_at = ?3 WHERE id = ?4",
                params![next_lifecycle, next_version, now, existing.id],
            )
            .map_err(|e| format!("更新笔记生命周期分级失败: {e}"))?;
        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn update_note_trigger(&self, note_id: &str, trigger_hint: &str) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        let clean_hint = clean_inline_trigger_text(trigger_hint);
        let next_version = existing.version.max(1) + 1;
        let now = now_str();
        self.conn
            .execute(
                "UPDATE notes SET trigger_hint = ?1, exposed_count = 0, version = ?2, updated_at = ?3 WHERE id = ?4",
                params![clean_hint, next_version, now, existing.id],
            )
            .map_err(|e| format!("更新笔记适用场景失败: {e}"))?;
        self.upsert_fts(
            &existing.id,
            &existing.scope,
            &existing.project,
            &existing.title,
            &existing.content,
        )?;
        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn save_note(
        &self,
        note_id: &str,
        title: &str,
        content: &str,
        summary: Option<&str>,
    ) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        if existing.scope != "personal" {
            return Err("共享只读副本为只读文件，请先在个人笔记修改后推送".to_string());
        }
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err("笔记标题不能为空".to_string());
        }
        let next_version = existing.version + 1;
        let now = now_str();

        self.write_note_file(Path::new(&existing.file_path), content)?;

        self.conn
            .execute(
                "UPDATE notes SET title = ?1, content = ?2, version = ?3, updated_at = ?4, exposed_count = 0 WHERE id = ?5",
                params![clean_title, content, next_version, now, existing.id],
            )
            .map_err(|e| format!("保存笔记失败: {e}"))?;

        self.upsert_fts(
            &existing.id,
            &existing.scope,
            &existing.project,
            clean_title,
            content,
        )?;

        self.conn
            .execute(
                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    existing.id,
                    next_version,
                    content,
                    summary.unwrap_or("手动编辑保存"),
                    now
                ],
            )
            .map_err(|e| format!("写入版本历史失败: {e}"))?;

        self.clear_personal_note_tombstone(&existing.project, &existing.slug)?;
        self.clear_stale_anchor_dismissal(&existing.id);
        self.clear_note_auto_heal_fingerprints(&existing.id);
        let _ = self.reconcile_drifted_pending_proposals_for_note(
            &existing.id,
            content,
            None,
            false,
        );

        self.maybe_auto_sync_skills();
        self.read_note(note_id)
    }

    pub fn create_note(
        &self,
        project: &str,
        title: &str,
        content: &str,
    ) -> Result<NoteDetail, String> {
        let note = self.create_note_internal(project, title, content, None, "新建笔记", None)?;
        self.maybe_auto_sync_skills();
        Ok(note)
    }

    pub(super) fn create_note_internal(
        &self,
        project: &str,
        title: &str,
        content: &str,
        preferred_slug: Option<&str>,
        revision_summary: &str,
        trigger_hint: Option<&str>,
    ) -> Result<NoteDetail, String> {
        let clean_title = title.trim();
        let clean_project = if project.trim().is_empty() {
            "通用"
        } else {
            project.trim()
        };
        if clean_title.is_empty() {
            return Err("请输入笔记标题".to_string());
        }

        let base_slug = match preferred_slug.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => slugify(s),
            None => slugify(clean_title),
        };
        let mut slug = base_slug.clone();
        let mut suffix = 2;
        loop {
            let db_conflict = self
                .conn
                .query_row(
                    "SELECT 1 FROM notes WHERE (scope = 'personal' AND project = ?1 AND slug = ?2) OR id = ?3",
                    params![
                        clean_project,
                        slug,
                        format!("personal-{}-{slug}", project_folder(clean_project))
                    ],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|e| format!("校验文件名失败: {e}"))?
                .is_some();
            let disk_conflict = self.note_disk_path("personal", clean_project, &slug).exists();
            if !db_conflict && !disk_conflict {
                break;
            }
            slug = format!("{base_slug}-{suffix}");
            suffix += 1;
        }

        let id = format!("personal-{}-{slug}", project_folder(clean_project));
        let disk_path = self.note_disk_path("personal", clean_project, &slug);
        let final_content = if content.trim().is_empty() {
            format!("# {clean_title}\n\n- 待补充排查要点\n")
        } else {
            content.to_string()
        };
        let clean_trigger = trigger_hint
            .map(clean_inline_trigger_text)
            .unwrap_or_default();
        let now = now_str();

        self.write_note_file(&disk_path, &final_content)?;
        let path_str = disk_path.to_string_lossy().to_string();

        self.conn
            .execute(
                "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned)
                 VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, 0)",
                params![
                    id,
                    clean_project,
                    slug,
                    clean_title,
                    final_content,
                    path_str,
                    now,
                    clean_trigger
                ],
            )
            .map_err(|e| format!("新建笔记失败: {e}"))?;

        self.upsert_fts(&id, "personal", clean_project, clean_title, &final_content)?;

        self.conn
            .execute(
                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                 VALUES (?1, 1, ?2, ?3, ?4)",
                params![id, final_content, revision_summary, now],
            )
            .map_err(|e| format!("记录初始版本失败: {e}"))?;

        self.clear_personal_note_tombstone(clean_project, &slug)?;

        self.read_note(&id)
    }


    pub fn list_revisions(&self, note_id: &str) -> Result<Vec<NoteRevision>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, note_id, version, content, summary, created_at
                 FROM revisions WHERE note_id = ?1 ORDER BY version DESC, id DESC",
            )
            .map_err(|e| format!("查询历史版本失败: {e}"))?;

        let rows = stmt
            .query_map(params![note_id], |row| {
                Ok(NoteRevision {
                    id: row.get(0)?,
                    note_id: row.get(1)?,
                    version: row.get(2)?,
                    content: row.get(3)?,
                    summary: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(|e| format!("映射历史版本失败: {e}"))?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row.map_err(|e| format!("读取历史版本失败: {e}"))?);
        }
        Ok(list)
    }

    pub fn rollback_note(&self, note_id: &str, revision_id: i64) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        if existing.scope != "personal" {
            return Err("共享只读副本不支持直接回滚".to_string());
        }

        let (rev_version, rev_content): (u32, String) = self
            .conn
            .query_row(
                "SELECT version, content FROM revisions WHERE id = ?1 AND note_id = ?2",
                params![revision_id, note_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("查询目标版本失败: {e}"))?
            .ok_or_else(|| "未找到指定的历史版本".to_string())?;

        let next_version = existing.version + 1;
        let now = now_str();
        self.write_note_file(Path::new(&existing.file_path), &rev_content)?;

        self.conn
            .execute(
                "UPDATE notes SET content = ?1, version = ?2, updated_at = ?3 WHERE id = ?4",
                params![rev_content, next_version, now, note_id],
            )
            .map_err(|e| format!("回滚笔记失败: {e}"))?;

        self.upsert_fts(
            &existing.id,
            &existing.scope,
            &existing.project,
            &existing.title,
            &rev_content,
        )?;

        self.conn
            .execute(
                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    existing.id,
                    next_version,
                    rev_content,
                    format!("回滚至 v{rev_version}"),
                    now
                ],
            )
            .map_err(|e| format!("记录回滚快照失败: {e}"))?;

        self.maybe_auto_sync_skills();
        self.read_note(note_id)
    }


    pub fn list_projects(&self) -> Result<Vec<String>, String> {
        let mut note_counts: HashMap<String, usize> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT project, COUNT(*)
                     FROM notes
                     WHERE TRIM(project) != ''
                     GROUP BY project",
                )
                .map_err(|e| format!("查询笔记项目列表失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, usize>(1)?))
                })
                .map_err(|e| format!("映射笔记项目列表失败: {e}"))?;
            for item in rows {
                let (proj, cnt) = item.map_err(|e| format!("读取笔记项目名称失败: {e}"))?;
                let trimmed = proj.trim();
                if !trimmed.is_empty() {
                    *note_counts.entry(trimmed.to_string()).or_insert(0) += cnt;
                }
            }
        }

        let mut all_projects: HashSet<String> = note_counts.keys().cloned().collect();
        let mut mapped_projects: HashSet<String> = HashSet::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT DISTINCT project FROM project_mappings WHERE TRIM(project) != ''",
                )
                .map_err(|e| format!("查询映射项目列表失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("映射项目规则名称失败: {e}"))?;
            for item in rows {
                let proj = item.map_err(|e| format!("读取映射项目名称失败: {e}"))?;
                let trimmed = proj.trim();
                if !trimmed.is_empty() {
                    mapped_projects.insert(trimmed.to_string());
                    all_projects.insert(trimmed.to_string());
                }
            }
        }
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT DISTINCT project FROM project_identities WHERE TRIM(project) != ''",
                )
                .map_err(|e| format!("查询仓库指纹项目列表失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("映射仓库指纹项目名称失败: {e}"))?;
            for item in rows {
                let proj = item.map_err(|e| format!("读取仓库指纹项目名称失败: {e}"))?;
                let trimmed = proj.trim();
                if !trimmed.is_empty() {
                    mapped_projects.insert(trimmed.to_string());
                    all_projects.insert(trimmed.to_string());
                }
            }
        }
        {
            let mut stmt = self
                .conn
                .prepare("SELECT DISTINCT project FROM clues WHERE TRIM(project) != ''")
                .map_err(|e| format!("查询线索项目列表失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("映射线索项目名称失败: {e}"))?;
            for item in rows {
                let proj = item.map_err(|e| format!("读取线索项目名称失败: {e}"))?;
                let trimmed = proj.trim();
                if !trimmed.is_empty() {
                    all_projects.insert(trimmed.to_string());
                }
            }
        }

        let mut list: Vec<String> = all_projects.into_iter().collect();
        list.sort_by(|a, b| {
            let ca = note_counts.get(a).copied().unwrap_or(0);
            let cb = note_counts.get(b).copied().unwrap_or(0);
            let ma = mapped_projects.contains(a);
            let mb = mapped_projects.contains(b);
            cb.cmp(&ca).then_with(|| mb.cmp(&ma)).then_with(|| a.cmp(b))
        });
        Ok(list)
    }

    pub fn record_personal_note_tombstone(
        &self,
        project: &str,
        slug: &str,
        content_hash: &str,
        deleted_at: &str,
    ) -> Result<(), String> {
        let clean_project = project.trim();
        let clean_slug = slug.trim();
        if clean_project.is_empty() || clean_slug.is_empty() {
            return Ok(());
        }
        let clean_hash = content_hash.trim();
        let ts = if deleted_at.trim().is_empty() {
            now_str()
        } else {
            deleted_at.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO deleted_personal_notes (project, slug, deleted_at, content_hash)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(project, slug) DO UPDATE SET
                     deleted_at = excluded.deleted_at,
                     content_hash = CASE
                         WHEN excluded.deleted_at > deleted_personal_notes.deleted_at THEN excluded.content_hash
                         WHEN excluded.content_hash != '' THEN excluded.content_hash
                         ELSE deleted_personal_notes.content_hash
                     END
                 WHERE excluded.deleted_at >= deleted_personal_notes.deleted_at",
                params![clean_project, clean_slug, ts, clean_hash],
            )
            .map_err(|e| format!("记录个人笔记删除墓碑失败: {e}"))?;
        Ok(())
    }

    pub fn clear_personal_note_tombstone(&self, project: &str, slug: &str) -> Result<(), String> {
        let clean_project = project.trim();
        let clean_slug = slug.trim();
        if clean_project.is_empty() || clean_slug.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "DELETE FROM deleted_personal_notes WHERE project = ?1 AND slug = ?2",
                params![clean_project, clean_slug],
            )
            .map_err(|e| format!("清理个人笔记删除墓碑失败: {e}"))?;
        Ok(())
    }

    pub(super) fn backup_deleted_personal_note(&self, slug: &str, title: &str, content: &str) {
        let backup_slug = if slug.trim().is_empty() {
            slugify(title)
        } else {
            slug.trim().to_string()
        };
        let backup_dir = self.data_dir.join("backups").join("deleted-notes");
        if fs::create_dir_all(&backup_dir).is_ok() {
            let backup_path = backup_dir.join(format!(
                "{}-{}.md",
                backup_slug,
                Local::now().format("%Y%m%d-%H%M%S")
            ));
            let _ = fs::write(&backup_path, content);
        }
    }

    pub fn delete_note(&self, note_id: &str) -> Result<(), String> {
        let note = self.read_note(note_id)?;
        if note.scope != "personal" {
            let active_space: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM project_spaces WHERE project = ?1",
                    params![note.project],
                    |row| row.get(0),
                )
                .map_err(|e| format!("检查项目协作状态失败: {e}"))?;
            if active_space > 0 {
                return Err("该项目仍在共享中，请先在「分发与同步 → 项目共享」退出共享，再删除本地副本".to_string());
            }
        } else {
            self.backup_deleted_personal_note(&note.slug, &note.title, &note.content);
        }

        let disk_path = Path::new(&note.file_path);
        match fs::remove_file(disk_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("删除本地 Markdown 文件失败: {err}")),
        }

        self.conn
            .execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id])
            .map_err(|e| format!("清理全文索引失败: {e}"))?;
        self.conn
            .execute("DELETE FROM revisions WHERE note_id = ?1", params![note.id])
            .map_err(|e| format!("清理版本历史失败: {e}"))?;
        self.conn
            .execute(
                "DELETE FROM team_inbox WHERE note_id = ?1",
                params![note.id],
            )
            .map_err(|e| format!("清理协作待发布队列失败: {e}"))?;
        self.conn
            .execute("DELETE FROM notes WHERE id = ?1", params![note.id])
            .map_err(|e| format!("删除笔记记录失败: {e}"))?;

        if note.scope == "personal" {
            let tomb_slug = if note.slug.trim().is_empty() {
                slugify(&note.title)
            } else {
                note.slug.clone()
            };
            self.record_personal_note_tombstone(
                &note.project,
                &tomb_slug,
                &content_hash(&note.content),
                &now_str(),
            )?;
        }

        self.maybe_auto_sync_skills();
        Ok(())
    }

    pub fn move_note_project(&self, note_id: &str, project: &str) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        if existing.scope != "personal" {
            return Err("共享只读副本为只读笔记，不能调整项目分类".to_string());
        }
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Err("目标分类不能为空".to_string());
        }
        if clean_project == existing.project {
            return Ok(existing);
        }

        let base_slug = if existing.slug.trim().is_empty() {
            slugify(&existing.title)
        } else {
            existing.slug.clone()
        };
        let old_disk_path = PathBuf::from(&existing.file_path);
        let mut target_slug = base_slug.clone();
        let mut suffix = 2;
        let mut target_disk_path = self.note_disk_path("personal", clean_project, &target_slug);

        loop {
            let slug_conflict = self
                .conn
                .query_row(
                    "SELECT 1 FROM notes WHERE scope = 'personal' AND project = ?1 AND slug = ?2 AND id != ?3",
                    params![clean_project, target_slug, existing.id],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|e| format!("校验目标分类重名失败: {e}"))?
                .is_some();

            let file_conflict = target_disk_path.exists() && target_disk_path != old_disk_path;
            if !slug_conflict && !file_conflict {
                break;
            }
            target_slug = format!("{base_slug}-{suffix}");
            target_disk_path = self.note_disk_path("personal", clean_project, &target_slug);
            suffix += 1;
        }

        if target_disk_path != old_disk_path {
            if let Some(parent) = target_disk_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目标分类目录失败: {e}"))?;
            }
            if old_disk_path.exists() {
                if fs::rename(&old_disk_path, &target_disk_path).is_err() {
                    self.write_note_file(&target_disk_path, &existing.content)?;
                    let _ = fs::remove_file(&old_disk_path);
                }
            } else {
                self.write_note_file(&target_disk_path, &existing.content)?;
            }
        }

        let next_version = existing.version + 1;
        let now = now_str();
        let path_str = target_disk_path.to_string_lossy().to_string();

        self.conn
            .execute(
                "UPDATE notes
                 SET project = ?1, slug = ?2, file_path = ?3, version = ?4, updated_at = ?5
                 WHERE id = ?6",
                params![
                    clean_project,
                    target_slug,
                    path_str,
                    next_version,
                    now,
                    existing.id
                ],
            )
            .map_err(|e| format!("更新笔记分类失败: {e}"))?;

        self.upsert_fts(
            &existing.id,
            &existing.scope,
            clean_project,
            &existing.title,
            &existing.content,
        )?;

        self.conn
            .execute(
                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    existing.id,
                    next_version,
                    existing.content,
                    format!("调整分类至「{clean_project}」"),
                    now
                ],
            )
            .map_err(|e| format!("记录分类调整快照失败: {e}"))?;

        let old_slug = if existing.slug.trim().is_empty() {
            base_slug
        } else {
            existing.slug.clone()
        };
        if (existing.project.as_str(), old_slug.as_str()) != (clean_project, target_slug.as_str()) {
            self.record_personal_note_tombstone(
                &existing.project,
                &old_slug,
                &content_hash(&existing.content),
                &now,
            )?;
            self.clear_personal_note_tombstone(clean_project, &target_slug)?;
        }

        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn import_markdown_files(
        &self,
        project: &str,
        files: Vec<ImportFileInput>,
    ) -> Result<Vec<NoteDetail>, String> {
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Err("导入目标分类不能为空".to_string());
        }
        if files.is_empty() {
            return Err("请至少选择一个 Markdown 文件".to_string());
        }

        let mut created = Vec::new();
        for file in files {
            let normalized = file
                .content
                .strip_prefix('\u{feff}')
                .unwrap_or(&file.content);
            if normalized.trim().is_empty() {
                continue;
            }

            let file_stem = strip_markdown_ext(&file.filename);
            let title = extract_import_title(normalized, &file_stem);
            let preferred_slug = if file_stem.is_empty() {
                None
            } else {
                Some(file_stem.as_str())
            };

            let note = self.create_note_internal(
                clean_project,
                &title,
                normalized,
                preferred_slug,
                "本地导入 Markdown",
                None,
            )?;
            created.push(note);
        }

        if created.is_empty() {
            return Err("所选文件内容均为空，未导入任何笔记".to_string());
        }

        self.maybe_auto_sync_skills();
        Ok(created)
    }

    pub fn resolve_safe_data_path(&self, path: &str) -> Result<PathBuf, String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("目标路径不能为空".to_string());
        }

        let candidate = Path::new(trimmed);
        let full_path = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.data_dir.join(candidate)
        };

        if !full_path.exists() {
            return Err(format!("目标路径不存在: {trimmed}"));
        }

        let canonical_base = fs::canonicalize(&self.data_dir)
            .map_err(|e| format!("解析 Sevo 数据目录失败: {e}"))?;
        let canonical_target = fs::canonicalize(&full_path)
            .map_err(|e| format!("解析目标路径失败: {e}"))?;

        let skills_dir = self.resolve_skills_dir();
        let in_skills_dir = skills_dir
            .exists()
            .then(|| fs::canonicalize(&skills_dir).ok())
            .flatten()
            .is_some_and(|canonical_skills| canonical_target.starts_with(&canonical_skills));

        let in_external_skill = crate::skill_hub::is_allowed_skill_reveal_path(
            &self.data_dir,
            &self.resolve_skill_hub_home(),
            &canonical_target,
        );

        if !canonical_target.starts_with(&canonical_base) && !in_skills_dir && !in_external_skill {
            return Err("安全校验未通过：仅允许访问 Sevo 数据目录或全局 Skills 目录内的文件或目录".to_string());
        }

        Ok(canonical_target)
    }

    pub fn reveal_in_explorer(&self, path: &str) -> Result<(), String> {
        let canonical_target = self.resolve_safe_data_path(path)?;

        #[cfg(target_os = "windows")]
        {
            let display_path = strip_windows_verbatim_prefix(&canonical_target);
            let mut cmd = Command::new("explorer");
            if canonical_target.is_dir() {
                cmd.arg(&display_path);
            } else {
                cmd.arg("/select,").arg(&display_path);
            }
            cmd.spawn()
                .map_err(|e| format!("打开系统资源管理器失败: {e}"))?;
            Ok(())
        }

        #[cfg(target_os = "macos")]
        {
            let mut cmd = Command::new("open");
            if !canonical_target.is_dir() {
                cmd.arg("-R");
            }
            cmd.arg(&canonical_target);
            cmd.spawn().map_err(|e| format!("打开访达失败: {e}"))?;
            Ok(())
        }

        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            let target = if canonical_target.is_dir() {
                canonical_target.as_path()
            } else {
                canonical_target.parent().unwrap_or(self.data_dir.as_path())
            };
            Command::new("xdg-open")
                .arg(target)
                .spawn()
                .map_err(|e| format!("打开文件管理器失败: {e}"))?;
            Ok(())
        }
    }


    // ==================== Bootstrap Pack & Skill Sync ====================

    pub(super) fn resolve_project_for_bootstrap(
        &self,
        explicit_project: Option<&str>,
        project_path: Option<&str>,
        all_projects: &[String],
    ) -> (String, String) {
        let explicit_clean = explicit_project
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let norm_path = project_path
            .map(normalize_dir_path)
            .filter(|s| !s.is_empty());

        let align_case = |candidate: String| -> String {
            if all_projects.iter().any(|p| p == &candidate) {
                return candidate;
            }
            if let Some(found) = all_projects
                .iter()
                .find(|p| p.eq_ignore_ascii_case(&candidate))
            {
                return found.clone();
            }
            candidate
        };

        let mappings = self.list_project_mapping_records().unwrap_or_default();
        let identities = self.list_project_identities().unwrap_or_default();

        if let Some(pp) = norm_path {
            // 1. Direct longest-prefix match against explicit project_mappings
            if let Some(mapped) = match_longest_mapping(&mappings, &pp) {
                return (
                    align_case(canonicalize_project_alias(&mapped, &mappings, &identities)),
                    "mapped_path".to_string(),
                );
            }

            // 2. Git auto-discovery upward (including worktree -> main repo) + synced Git remote identity
            if let Some(git_root) = find_git_root(Path::new(&pp)) {
                let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                if let Some(mapped) = match_longest_mapping(&mappings, &git_root_str) {
                    return (
                        align_case(canonicalize_project_alias(&mapped, &mappings, &identities)),
                        "mapped_path".to_string(),
                    );
                }
                if let Some(by_remote) = match_git_remote_identity(&identities, &git_root) {
                    return (
                        align_case(canonicalize_project_alias(&by_remote, &mappings, &identities)),
                        "git_remote".to_string(),
                    );
                }
                if let Some(exp) = explicit_clean {
                    return (
                        align_case(canonicalize_project_alias(&exp, &mappings, &identities)),
                        "explicit_project".to_string(),
                    );
                }
                if let Some(repo_name) = git_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return (
                        align_case(canonicalize_project_alias(repo_name, &mappings, &identities)),
                        "git_root".to_string(),
                    );
                }
            }

            // 2.5. 已删除 worktree 路径恢复（形如 `<repo>.worktrees/<branch>`）
            if let Some((inferred_main_repo, repo_name)) =
                extract_worktree_main_repo_and_name(&pp)
            {
                if let Some(mapped) = match_longest_mapping(&mappings, &inferred_main_repo) {
                    return (
                        align_case(canonicalize_project_alias(&mapped, &mappings, &identities)),
                        "mapped_path".to_string(),
                    );
                }
                let main_path = Path::new(&inferred_main_repo);
                if main_path.exists() {
                    if let Some(git_root) = find_git_root(main_path) {
                        let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                        if let Some(mapped) = match_longest_mapping(&mappings, &git_root_str) {
                            return (
                                align_case(canonicalize_project_alias(&mapped, &mappings, &identities)),
                                "mapped_path".to_string(),
                            );
                        }
                        if let Some(by_remote) = match_git_remote_identity(&identities, &git_root) {
                            return (
                                align_case(canonicalize_project_alias(&by_remote, &mappings, &identities)),
                                "git_remote".to_string(),
                            );
                        }
                    }
                }
                if let Some(exp) = explicit_clean {
                    return (
                        align_case(canonicalize_project_alias(&exp, &mappings, &identities)),
                        "explicit_project".to_string(),
                    );
                }
                return (
                    align_case(canonicalize_project_alias(&repo_name, &mappings, &identities)),
                    "worktree_repo".to_string(),
                );
            }

            // 3. Explicit project or non-Git leaf directory fallback
            if let Some(exp) = explicit_clean {
                return (
                    align_case(canonicalize_project_alias(&exp, &mappings, &identities)),
                    "explicit_project".to_string(),
                );
            }
            if let Some(dir_name) = dir_name_from_path(&pp) {
                return (
                    align_case(canonicalize_project_alias(&dir_name, &mappings, &identities)),
                    "dir_name".to_string(),
                );
            }
            return (String::new(), "overview".to_string());
        }

        if let Some(exp) = explicit_clean {
            return (
                align_case(canonicalize_project_alias(&exp, &mappings, &identities)),
                "explicit_project".to_string(),
            );
        }

        (String::new(), "overview".to_string())
    }

    pub fn bootstrap_project(
        &self,
        project: Option<&str>,
        project_path: Option<&str>,
    ) -> Result<BootstrapPack, String> {
        let all_projects = self.list_projects()?;

        let (resolved_project, mut matched_by) =
            self.resolve_project_for_bootstrap(project, project_path, &all_projects);
        if !resolved_project.is_empty() && resolved_project != "通用" {
            if let Some(pp) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
                self.record_git_identity_for_path(&resolved_project, pp, false);
            }
        }

        let mut pinned_rules: Vec<BootstrapPinnedItem> = Vec::new();
        let mut note_map: Vec<BootstrapIndexItem> = Vec::new();
        let mut seen_note_ids: HashSet<String> = HashSet::new();

        // 收集当前仓库目录用于探测技术栈与对外隔离失效笔记（兼顾显式传入的 project_path 与已绑定的项目目录）
        let probe_dirs = self.collect_probe_dirs(&resolved_project, project_path);
        let detected_tech_tags = rsi::detect_repo_tech_tags(&probe_dirs);
        let project_repo_ids: HashSet<String> =
            if !resolved_project.is_empty() && resolved_project != "通用" {
                self.list_project_identities()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|ident| {
                        ident.project.trim() == resolved_project
                            && !ident.repo_identity.trim().is_empty()
                    })
                    .map(|ident| ident.repo_identity.trim().to_ascii_lowercase())
                    .collect()
            } else {
                HashSet::new()
            };
        let mut repo_corpus_cache: Option<rsi::RepoSourceCorpus> = None;

        if !resolved_project.is_empty() {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, scope, title, content, file_path, updated_at, trigger_hint, pinned
                     FROM notes
                     WHERE project = ?1
                       AND COALESCE(NULLIF(status, ''), 'active') = 'active'
                     ORDER BY pinned DESC,
                              CASE WHEN exposed_count >= 15 AND hit_count = 0 THEN 1 ELSE 0 END ASC,
                              hit_count DESC,
                              updated_at DESC,
                              rowid ASC",
                )
                .map_err(|e| format!("查询项目引导地图失败: {e}"))?;

            let rows = stmt
                .query_map(params![resolved_project], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)? != 0,
                    ))
                })
                .map_err(|e| format!("映射项目引导地图失败: {e}"))?;

            for row in rows {
                let (note_id, scope, title, db_content, file_path, updated_at, raw_hint, pinned) =
                    row.map_err(|e| format!("读取项目引导条目失败: {e}"))?;
                let content = fs::read_to_string(&file_path).unwrap_or(db_content);
                if !pinned && !probe_dirs.is_empty() {
                    let note_multi_repo = is_note_multi_repo_scoped(
                        &resolved_project,
                        &probe_dirs,
                        &project_repo_ids,
                        &title,
                        &content,
                    );
                    if !note_multi_repo {
                        let missing_paths =
                            rsi::find_missing_anchors_scoped(&content, &probe_dirs, false);
                        if !missing_paths.is_empty() {
                            continue;
                        }
                        let corpus = repo_corpus_cache.get_or_insert_with(|| {
                            rsi::RepoSourceCorpus::from_repo_dirs(&probe_dirs)
                        });
                        let missing_syms =
                            rsi::find_missing_code_symbols_with_corpus(&title, &content, corpus);
                        if !missing_syms.is_empty() {
                            continue;
                        }
                    }
                }
                seen_note_ids.insert(note_id.clone());
                let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);

                if pinned {
                    pinned_rules.push(BootstrapPinnedItem {
                        note_id: note_id.clone(),
                        title: title.clone(),
                        trigger_hint: trigger_hint.clone(),
                        digest: build_pinned_digest(&content, 280),
                        file_path: file_path.clone(),
                        from_global: false,
                    });
                }

                note_map.push(BootstrapIndexItem {
                    note_id,
                    scope,
                    title,
                    trigger_hint,
                    file_path,
                    pinned,
                    updated_at,
                    from_global: false,
                });
            }
        }

        // 自动按技术栈注入匹配的「通用」跨项目经验（避免业务仓库里通用规则 0 召回，且按标题去重优先个人版）
        let mut global_injected_count = 0usize;
        if resolved_project != "通用" {
            let mut seen_global_titles: HashSet<String> = note_map
                .iter()
                .map(|n| n.title.trim().to_ascii_lowercase())
                .collect();
            let mut gstmt = self
                .conn
                .prepare(
                    "SELECT id, scope, title, content, file_path, updated_at, trigger_hint, pinned
                     FROM notes
                     WHERE project = '通用'
                       AND COALESCE(NULLIF(status, ''), 'active') = 'active'
                     ORDER BY CASE WHEN scope = 'personal' THEN 0 ELSE 1 END,
                              pinned DESC,
                              CASE WHEN exposed_count >= 15 AND hit_count = 0 THEN 1 ELSE 0 END ASC,
                              hit_count DESC,
                              updated_at DESC,
                              rowid ASC",
                )
                .map_err(|e| format!("查询通用跨项目经验失败: {e}"))?;

            let grows = gstmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)? != 0,
                    ))
                })
                .map_err(|e| format!("映射通用跨项目经验失败: {e}"))?;

            for row in grows {
                if global_injected_count >= 8 {
                    break;
                }
                let (note_id, scope, title, db_content, file_path, updated_at, raw_hint, pinned) =
                    row.map_err(|e| format!("读取通用跨项目经验失败: {e}"))?;
                let title_key = title.trim().to_ascii_lowercase();
                if seen_note_ids.contains(&note_id) || seen_global_titles.contains(&title_key) {
                    continue;
                }
                let content = fs::read_to_string(&file_path).unwrap_or(db_content);
                let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);
                if !rsi::note_matches_tech_tags(&title, &trigger_hint, &content, &detected_tech_tags)
                {
                    continue;
                }
                seen_note_ids.insert(note_id.clone());
                seen_global_titles.insert(title_key);
                global_injected_count += 1;

                if pinned {
                    pinned_rules.push(BootstrapPinnedItem {
                        note_id: note_id.clone(),
                        title: title.clone(),
                        trigger_hint: trigger_hint.clone(),
                        digest: build_pinned_digest(&content, 280),
                        file_path: file_path.clone(),
                        from_global: true,
                    });
                }

                note_map.push(BootstrapIndexItem {
                    note_id,
                    scope,
                    title,
                    trigger_hint,
                    file_path,
                    pinned,
                    updated_at,
                    from_global: true,
                });
            }
        }

        if resolved_project.is_empty() {
            matched_by = "overview".to_string();
        }

        Ok(BootstrapPack {
            resolved_project,
            matched_by,
            pinned_rules,
            note_map,
            all_projects,
            detected_tech_tags,
            global_injected_count,
        })
    }

}

fn strip_markdown_ext(filename: &str) -> String {
    let base = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .trim();
    let lower = base.to_ascii_lowercase();
    let stripped = if lower.ends_with(".markdown") {
        &base[..base.len() - ".markdown".len()]
    } else if lower.ends_with(".md") {
        &base[..base.len() - ".md".len()]
    } else if lower.ends_with(".txt") {
        &base[..base.len() - ".txt".len()]
    } else {
        base
    };
    stripped.trim().to_string()
}

fn extract_import_title(content: &str, file_stem: &str) -> String {
    if let Some(first_line) = content.lines().next() {
        if let Some(heading) = first_line.strip_prefix("# ") {
            let trimmed = heading.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if !file_stem.is_empty() {
        file_stem.to_string()
    } else {
        "未命名导入笔记".to_string()
    }
}

#[cfg(target_os = "windows")]
fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

