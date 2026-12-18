use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;

use chrono::Local;
use rusqlite::{params, OptionalExtension};

use crate::models::{
    P2pStoredConfig, PersonalSyncApplyReport, PersonalSyncNote,
    PersonalSyncSnapshot, PersonalSyncTombstone, ProjectSpaceView,
    PublishResult,
    SkillSyncState,
    TeamInboxItem, TeamState, TeamSyncApplyReport, TeamSyncNote, TrustedPeer,
};
use crate::rsi;
use crate::skill_sync::{
    inspect_synced_skills, sync_skills_to_dir, SkillNoteEntry, SkillProjectInput,
};
use super::*;
use super::fts_and_text::{clean_inline_trigger_text, sha256_hex};

impl SevoStore {
    fn normalize_space_mode(mode: &str) -> Result<&'static str, String> {
        match mode.trim() {
            "review" => Ok("review"),
            "peer" => Ok("peer"),
            other => Err(format!("不支持的项目共享模式: {other}（仅支持 review / peer）")),
        }
    }

    fn normalize_space_role(role: &str) -> Result<&'static str, String> {
        match role.trim() {
            "maintainer" => Ok("maintainer"),
            "member" => Ok("member"),
            other => Err(format!("不支持的项目成员角色: {other}（仅支持 maintainer / member）")),
        }
    }

    pub fn upsert_project_space(
        &self,
        project: &str,
        mode: &str,
        local_role: &str,
    ) -> Result<TeamState, String> {
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Err("项目名称不能为空".to_string());
        }
        let clean_mode = Self::normalize_space_mode(mode)?;
        let clean_role = if clean_mode == "peer" {
            "maintainer"
        } else {
            Self::normalize_space_role(local_role)?
        };
        let now = now_str();
        self.conn
            .execute(
                "INSERT INTO project_spaces (project, mode, local_role, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(project) DO UPDATE SET
                    mode = excluded.mode,
                    local_role = excluded.local_role,
                    updated_at = excluded.updated_at",
                params![clean_project, clean_mode, clean_role, now],
            )
            .map_err(|e| format!("保存项目协作配置失败: {e}"))?;
        self.get_team_state()
    }

    pub fn ensure_project_space_if_missing(
        &self,
        project: &str,
        mode: &str,
        local_role: &str,
    ) -> Result<(), String> {
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Ok(());
        }
        let exists: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM project_spaces WHERE project = ?1",
                params![clean_project],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| format!("检查项目协作配置失败: {e}"))?
            .is_some();
        if !exists {
            let _ = self.upsert_project_space(clean_project, mode, local_role)?;
        }
        Ok(())
    }

    pub fn remove_project_space(&self, project: &str) -> Result<TeamState, String> {
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Err("项目名称不能为空".to_string());
        }
        self.conn
            .execute(
                "DELETE FROM project_spaces WHERE project = ?1",
                params![clean_project],
            )
            .map_err(|e| format!("移除项目协作配置失败: {e}"))?;

        // Strip this project from any collaborator peer grants
        let peers = self.list_trusted_peers()?;
        for peer in peers {
            if peer.role == "team" && peer.shared_projects.iter().any(|p| p == clean_project) {
                let next: Vec<String> = peer
                    .shared_projects
                    .into_iter()
                    .filter(|p| p != clean_project)
                    .collect();
                let _ = self.update_peer_shared_projects(&peer.endpoint_id, &next);
            }
        }
        self.get_team_state()
    }

    pub fn get_project_space_record(&self, project: &str) -> Result<Option<(String, String)>, String> {
        self.conn
            .query_row(
                "SELECT mode, local_role FROM project_spaces WHERE project = ?1",
                params![project.trim()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| format!("查询项目协作配置失败: {e}"))
    }

    pub fn list_maintainer_and_peer_projects(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let mut stmt = self
            .conn
            .prepare("SELECT project, mode, local_role FROM project_spaces ORDER BY project ASC")
            .map_err(|e| format!("查询项目协作角色失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("映射项目协作角色失败: {e}"))?;

        let mut maintainer_projects = Vec::new();
        let mut peer_mode_projects = Vec::new();
        for item in rows {
            let (project, mode, local_role) =
                item.map_err(|e| format!("读取项目协作角色失败: {e}"))?;
            if mode == "peer" {
                peer_mode_projects.push(project.clone());
                maintainer_projects.push(project);
            } else if local_role == "maintainer" {
                maintainer_projects.push(project);
            }
        }
        Ok((maintainer_projects, peer_mode_projects))
    }

    pub fn list_project_spaces(&self) -> Result<Vec<ProjectSpaceView>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT project, mode, local_role, updated_at
                 FROM project_spaces
                 ORDER BY updated_at DESC, project ASC",
            )
            .map_err(|e| format!("查询项目协作空间列表失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("映射项目协作空间失败: {e}"))?;

        let mut base_rows = Vec::new();
        for item in rows {
            base_rows.push(item.map_err(|e| format!("读取项目协作空间失败: {e}"))?);
        }

        let peers = self.list_trusted_peers()?;
        let mut spaces = Vec::with_capacity(base_rows.len());
        for (project, mode, local_role, updated_at) in base_rows {
            let shared_note_count: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM notes WHERE scope = 'team' AND project = ?1",
                    params![project],
                    |row| row.get(0),
                )
                .map_err(|e| format!("统计项目共享笔记失败: {e}"))?;
            let queued_inbox_count: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM team_inbox WHERE status = 'queued' AND project = ?1",
                    params![project],
                    |row| row.get(0),
                )
                .map_err(|e| format!("统计项目待审投稿失败: {e}"))?;
            let member_peer_ids: Vec<String> = peers
                .iter()
                .filter(|p| p.role == "team" && p.shared_projects.iter().any(|sp| sp == &project))
                .map(|p| p.endpoint_id.clone())
                .collect();

            spaces.push(ProjectSpaceView {
                project,
                mode,
                local_role,
                shared_note_count: shared_note_count as usize,
                queued_inbox_count: queued_inbox_count as usize,
                member_peer_ids,
                updated_at,
            });
        }
        Ok(spaces)
    }

    pub fn promote_to_team(
        &self,
        note_id: &str,
        summary: Option<&str>,
    ) -> Result<TeamInboxItem, String> {
        let note = self.read_note(note_id)?;
        let clean_summary = summary
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("分享《{}》到项目共享", note.title));

        self.ensure_project_space_if_missing(&note.project, "review", "maintainer")?;
        let is_peer_mode = self
            .get_project_space_record(&note.project)?
            .map(|(mode, _)| mode == "peer")
            .unwrap_or(false);

        let id = format!(
            "inbox-{}-{}",
            Local::now().timestamp_millis(),
            PROPOSAL_SEQ.fetch_add(1, Ordering::SeqCst)
        );
        let now = now_str();

        // Replace existing queued item for same note to avoid duplicate noise
        self.conn
            .execute(
                "DELETE FROM team_inbox WHERE note_id = ?1 AND status = 'queued'",
                params![note.id],
            )
            .map_err(|e| format!("清理重复待发布项失败: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO team_inbox (id, note_id, project, slug, title, content, summary, author, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '我（本机）', 'queued', ?8)",
                params![
                    id,
                    note.id,
                    note.project,
                    note.slug,
                    note.title,
                    note.content,
                    clean_summary,
                    now
                ],
            )
            .map_err(|e| format!("加入项目协作待发布队列失败: {e}"))?;

        let mut item = self
            .conn
            .query_row(
                "SELECT id, note_id, project, slug, title, content, summary, author, status, created_at
                 FROM team_inbox WHERE id = ?1",
                params![id],
                |row| {
                    Ok(TeamInboxItem {
                        id: row.get(0)?,
                        note_id: row.get(1)?,
                        project: row.get(2)?,
                        slug: row.get(3)?,
                        title: row.get(4)?,
                        content: row.get(5)?,
                        summary: row.get(6)?,
                        author: row.get(7)?,
                        status: row.get(8)?,
                        created_at: row.get(9)?,
                        existing_title: None,
                        existing_content: None,
                        existing_version: None,
                    })
                },
            )
            .map_err(|e| format!("读取待发布项失败: {e}"))?;

        if is_peer_mode {
            let _ = self.publish_team_release(Some(&note.project))?;
            item.status = "published".to_string();
        }

        Ok(item)
    }

    pub fn dismiss_team_inbox_item(&self, inbox_id: &str) -> Result<TeamState, String> {
        let clean = inbox_id.trim();
        if clean.is_empty() {
            return Err("投稿 ID 不能为空".to_string());
        }
        self.conn
            .execute("DELETE FROM team_inbox WHERE id = ?1", params![clean])
            .map_err(|e| format!("移除待审投稿失败: {e}"))?;
        self.get_team_state()
    }

    pub fn get_team_state(&self) -> Result<TeamState, String> {
        let last_synced_at = self.current_last_synced_at()?;
        let team_note_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE scope = 'team'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计共享笔记失败: {e}"))?;

        let spaces = self.list_project_spaces()?;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, note_id, project, slug, title, content, summary, author, status, created_at
                 FROM team_inbox
                 WHERE status = 'queued'
                 ORDER BY rowid DESC
                 LIMIT 50",
            )
            .map_err(|e| format!("查询项目协作投稿收件箱失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(TeamInboxItem {
                    id: row.get(0)?,
                    note_id: row.get(1)?,
                    project: row.get(2)?,
                    slug: row.get(3)?,
                    title: row.get(4)?,
                    content: row.get(5)?,
                    summary: row.get(6)?,
                    author: row.get(7)?,
                    status: row.get(8)?,
                    created_at: row.get(9)?,
                    existing_title: None,
                    existing_content: None,
                    existing_version: None,
                })
            })
            .map_err(|e| format!("映射投稿收件箱失败: {e}"))?;

        let mut inbox = Vec::new();
        for row in rows {
            let mut item = row.map_err(|e| format!("读取收件箱条目失败: {e}"))?;
            let team_note_id = format!("team-{}-{}", project_folder(&item.project), item.slug);
            let existing: Option<(String, String, u32)> = self
                .conn
                .query_row(
                    "SELECT title, content, version FROM notes WHERE id = ?1",
                    params![team_note_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .unwrap_or(None);
            if let Some((et, ec, ev)) = existing {
                item.existing_title = Some(et);
                item.existing_content = Some(ec);
                item.existing_version = Some(ev);
            }
            inbox.push(item);
        }

        Ok(TeamState {
            last_synced_at,
            team_note_count: team_note_count as usize,
            spaces,
            inbox,
        })
    }

    pub fn check_team_sync(&self) -> Result<TeamState, String> {
        self.set_setting("last_synced_at", &now_hhmm())?;
        self.maybe_auto_sync_skills();
        self.get_team_state()
    }

    pub fn publish_team_inbox_item(&self, inbox_id: &str) -> Result<PublishResult, String> {
        let clean = inbox_id.trim();
        if clean.is_empty() {
            return Err("投稿 ID 不能为空".to_string());
        }
        let row: Option<(String, String, String, String, String, String, String)> = self
            .conn
            .query_row(
                "SELECT id, note_id, project, slug, title, content, summary
                 FROM team_inbox WHERE status = 'queued' AND id = ?1",
                params![clean],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("查询待审投稿失败: {e}"))?;

        let Some(item) = row else {
            return Err("未找到该待审投稿或已处理".to_string());
        };
        if let Some((mode, local_role)) = self.get_project_space_record(&item.2)? {
            if mode == "review" && local_role != "maintainer" {
                return Err(format!(
                    "当前你在项目「{}」为协作者角色，投稿将在同步时自动递交给项目维护者",
                    item.2
                ));
            }
        }
        self.publish_queued_team_items(vec![item])
    }

    pub fn publish_team_release(&self, project_filter: Option<&str>) -> Result<PublishResult, String> {
        let clean_filter = project_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut queued = Vec::new();
        if let Some(proj) = clean_filter {
            if let Some((mode, local_role)) = self.get_project_space_record(proj)? {
                if mode == "review" && local_role != "maintainer" {
                    return Err(format!("当前你在项目「{proj}」为协作者角色，投稿将在同步时自动递交给项目维护者"));
                }
            }
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, note_id, project, slug, title, content, summary
                     FROM team_inbox WHERE status = 'queued' AND project = ?1 ORDER BY rowid ASC",
                )
                .map_err(|e| format!("查询待发布提案失败: {e}"))?;
            let rows = stmt
                .query_map(params![proj], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                })
                .map_err(|e| format!("读取待发布提案失败: {e}"))?;
            for row in rows {
                queued.push(row.map_err(|e| format!("解析待发布提案失败: {e}"))?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, note_id, project, slug, title, content, summary
                     FROM team_inbox WHERE status = 'queued' ORDER BY rowid ASC",
                )
                .map_err(|e| format!("查询待发布提案失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                })
                .map_err(|e| format!("读取待发布提案失败: {e}"))?;
            for row in rows {
                let item = row.map_err(|e| format!("解析待发布提案失败: {e}"))?;
                let can_publish = self
                    .get_project_space_record(&item.2)?
                    .map(|(mode, role)| mode == "peer" || role == "maintainer")
                    .unwrap_or(true);
                if can_publish {
                    queued.push(item);
                }
            }
        }

        self.publish_queued_team_items(queued)
    }

    fn publish_queued_team_items(
        &self,
        queued: Vec<(String, String, String, String, String, String, String)>,
    ) -> Result<PublishResult, String> {

        if queued.is_empty() {
            return Err("当前没有可合并发布的待审投稿".to_string());
        }

        let current_ver: u32 = self
            .get_setting("team_version", "0")?
            .parse()
            .unwrap_or(0);
        let next_ver = current_ver + 1;
        let now = now_str();
        let released_count = queued.len();

        for (inbox_id, src_note_id, project, slug, title, content, summary) in queued {
            self.ensure_project_space_if_missing(&project, "review", "maintainer")?;
            let team_note_id = format!("team-{}-{slug}", project_folder(&project));
            let disk_path = self.note_disk_path("team", &project, &slug);
            self.write_note_file(&disk_path, &content)?;
            let path_str = disk_path.to_string_lossy().to_string();
            let src_trigger_hint: String = self
                .conn
                .query_row(
                    "SELECT trigger_hint FROM notes WHERE id = ?1",
                    params![src_note_id],
                    |row| row.get(0),
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or_default();

            let existing_ver: Option<u32> = self
                .conn
                .query_row(
                    "SELECT version FROM notes WHERE id = ?1",
                    params![team_note_id],
                    |row| row.get(0),
                )
                .optional()
                .unwrap_or(None);
            let note_ver = existing_ver.map(|v| v + 1).unwrap_or(1).max(next_ver);

            self.conn
                .execute(
                    "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned)
                     VALUES (?1, 'team', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)
                     ON CONFLICT(id) DO UPDATE SET
                        title = excluded.title,
                        content = excluded.content,
                        file_path = excluded.file_path,
                        version = excluded.version,
                        updated_at = excluded.updated_at,
                        trigger_hint = CASE WHEN excluded.trigger_hint != '' THEN excluded.trigger_hint ELSE notes.trigger_hint END",
                    params![
                        team_note_id,
                        project,
                        slug,
                        title,
                        content,
                        path_str,
                        note_ver,
                        now,
                        src_trigger_hint
                    ],
                )
                .map_err(|e| format!("写入项目共享笔记失败: {e}"))?;

            self.upsert_fts(&team_note_id, "team", &project, &title, &content)?;

            self.conn
                .execute(
                    "INSERT INTO revisions (note_id, version, content, summary, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![team_note_id, note_ver, content, summary, now],
                )
                .map_err(|e| format!("记录共享发布快照失败: {e}"))?;

            self.conn
                .execute("DELETE FROM team_inbox WHERE id = ?1", params![inbox_id])
                .map_err(|e| format!("清理已发布收件箱条目失败: {e}"))?;
        }

        self.set_setting("team_version", &next_ver.to_string())?;
        self.set_setting("last_synced_at", &now_hhmm())?;
        self.maybe_auto_sync_skills();
        let team_state = self.get_team_state()?;
        Ok(PublishResult {
            released_count,
            team_state,
        })
    }


    pub fn collect_skill_project_inputs(&self) -> Result<Vec<SkillProjectInput>, String> {
        let mappings = self.list_project_mapping_records().unwrap_or_default();
        let mut bound_names_by_project: HashMap<String, Vec<String>> = HashMap::new();
        let mut bound_dirs_by_project: HashMap<String, Vec<String>> = HashMap::new();
        for m in mappings {
            let norm = normalize_dir_path(&m.dir_path);
            let leaf = norm
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&norm)
                .to_string();
            let list = bound_names_by_project.entry(m.project.clone()).or_default();
            if !list.iter().any(|x| x == &leaf) {
                list.push(leaf);
            }
            if Path::new(&m.dir_path).is_dir() {
                bound_dirs_by_project
                    .entry(m.project)
                    .or_default()
                    .push(m.dir_path);
            }
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, scope, project, title, content, file_path, trigger_hint, pinned
                 FROM notes
                 WHERE TRIM(project) != ''
                 ORDER BY project ASC, CASE WHEN scope = 'personal' THEN 0 ELSE 1 END, pinned DESC, updated_at DESC, rowid ASC",
            )
            .map_err(|e| format!("查询待同步技能笔记失败: {e}"))?;

        let rows = stmt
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
            .map_err(|e| format!("映射待同步技能笔记失败: {e}"))?;

        let mut by_project: BTreeMap<String, Vec<SkillNoteEntry>> = BTreeMap::new();
        let mut global_pool: Vec<(SkillNoteEntry, String)> = Vec::new();
        for row in rows {
            let (note_id, scope, project, title, db_content, file_path, raw_hint, pinned) =
                row.map_err(|e| format!("读取待同步技能笔记失败: {e}"))?;
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);
            let digest = if pinned {
                build_pinned_digest(&content, 280)
            } else {
                String::new()
            };
            let entry = SkillNoteEntry {
                note_id,
                scope,
                title,
                trigger_hint,
                digest,
                file_path,
                pinned,
                from_global: false,
            };
            let clean_project = project.trim().to_string();
            if clean_project == "通用" {
                global_pool.push((entry.clone(), content));
            }
            by_project.entry(clean_project).or_default().push(entry);
        }

        let inputs = by_project
            .into_iter()
            .map(|(project, mut notes)| {
                let bound_repo_names = bound_names_by_project
                    .remove(&project)
                    .unwrap_or_default();
                if project != "通用" && !global_pool.is_empty() {
                    let dirs = bound_dirs_by_project
                        .remove(&project)
                        .unwrap_or_default();
                    let tags = rsi::detect_repo_tech_tags(&dirs);
                    let mut injected = 0usize;
                    let existing_ids: HashSet<String> =
                        notes.iter().map(|n| n.note_id.clone()).collect();
                    let mut existing_titles: HashSet<String> = notes
                        .iter()
                        .map(|n| n.title.trim().to_ascii_lowercase())
                        .collect();
                    for (gentry, gcontent) in &global_pool {
                        if injected >= 6 {
                            break;
                        }
                        let title_key = gentry.title.trim().to_ascii_lowercase();
                        if existing_ids.contains(&gentry.note_id)
                            || existing_titles.contains(&title_key)
                        {
                            continue;
                        }
                        if rsi::note_matches_tech_tags(
                            &gentry.title,
                            &gentry.trigger_hint,
                            gcontent,
                            &tags,
                        ) {
                            let mut cloned = gentry.clone();
                            cloned.from_global = true;
                            existing_titles.insert(title_key);
                            notes.push(cloned);
                            injected += 1;
                        }
                    }
                }
                SkillProjectInput {
                    project,
                    bound_repo_names,
                    notes,
                }
            })
            .collect();

        Ok(inputs)
    }

    pub fn get_skill_sync_state(&self) -> Result<SkillSyncState, String> {
        let enabled = self.get_setting("skill_sync_enabled", "true")? == "true";
        let skills_dir = self.resolve_skills_dir();
        let last_synced_at = self.get_setting("skill_last_synced_at", "")?;
        let items = inspect_synced_skills(&skills_dir);
        let synced_count = items.len();
        Ok(SkillSyncState {
            enabled,
            skills_dir: skills_dir.to_string_lossy().to_string(),
            synced_count,
            last_synced_at,
            items,
        })
    }

    pub fn toggle_skill_sync(&self, enabled: bool) -> Result<SkillSyncState, String> {
        self.set_setting("skill_sync_enabled", if enabled { "true" } else { "false" })?;
        if enabled {
            self.sync_all_skills()
        } else {
            self.get_skill_sync_state()
        }
    }

    pub fn sync_all_skills(&self) -> Result<SkillSyncState, String> {
        let enabled = self.get_setting("skill_sync_enabled", "true")? == "true";
        let skills_dir = self.resolve_skills_dir();
        let inputs = self.collect_skill_project_inputs()?;
        let now = now_str();
        let items = sync_skills_to_dir(&skills_dir, &inputs, &now, false)?;
        self.set_setting("skill_last_synced_at", &now)?;
        let synced_count = items.len();
        Ok(SkillSyncState {
            enabled,
            skills_dir: skills_dir.to_string_lossy().to_string(),
            synced_count,
            last_synced_at: now,
            items,
        })
    }

    pub(super) fn maybe_auto_sync_skills(&self) {
        if self.get_setting("skill_sync_enabled", "true").ok().as_deref() == Some("true") {
            let _ = self.sync_all_skills();
        }
    }

    pub fn get_p2p_config(&self) -> Result<P2pStoredConfig, String> {
        let mut secret_key_hex = self.get_setting("p2p_secret_key_hex", "")?;
        if decode_hex_32(&secret_key_hex).is_err() {
            let secret = iroh::SecretKey::generate();
            secret_key_hex = encode_hex(&secret.to_bytes());
            self.set_setting("p2p_secret_key_hex", &secret_key_hex)?;
        }
        let raw_name = self.get_setting("p2p_device_name", "")?;
        let device_name = if raw_name.trim().is_empty() {
            let fallback = default_device_name();
            self.set_setting("p2p_device_name", &fallback)?;
            fallback
        } else {
            raw_name.trim().to_string()
        };
        let enabled = self.get_setting("p2p_enabled", "true")? == "true";
        let lan_only = self.get_setting("p2p_lan_only", "false")? == "true";

        Ok(P2pStoredConfig {
            secret_key_hex,
            device_name,
            enabled,
            lan_only,
        })
    }

    pub fn update_p2p_config(
        &self,
        enabled: bool,
        lan_only: bool,
        device_name: &str,
    ) -> Result<P2pStoredConfig, String> {
        let clean_name = device_name.trim();
        let final_name = if clean_name.is_empty() {
            default_device_name()
        } else {
            clean_name.to_string()
        };
        self.set_setting("p2p_enabled", if enabled { "true" } else { "false" })?;
        self.set_setting("p2p_lan_only", if lan_only { "true" } else { "false" })?;
        self.set_setting("p2p_device_name", &final_name)?;
        self.get_p2p_config()
    }

    pub fn list_trusted_peers(&self) -> Result<Vec<TrustedPeer>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT endpoint_id, device_name, role, shared_projects_json, addr_hints_json, last_synced_at, last_sync_status, created_at
                 FROM trusted_peers
                 ORDER BY CASE role WHEN 'personal' THEN 0 ELSE 1 END, created_at DESC",
            )
            .map_err(|e| format!("查询互信设备列表失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let projects_json: String = row.get(3)?;
                let shared_projects =
                    serde_json::from_str::<Vec<String>>(&projects_json).unwrap_or_default();
                let hints_json: String = row.get(4)?;
                let addr_hints = serde_json::from_str::<Vec<String>>(&hints_json).unwrap_or_default();
                Ok(TrustedPeer {
                    endpoint_id: row.get(0)?,
                    device_name: row.get(1)?,
                    role: row.get(2)?,
                    shared_projects,
                    addr_hints,
                    last_synced_at: row.get(5)?,
                    last_sync_status: row.get(6)?,
                    created_at: row.get(7)?,
                })
            })
            .map_err(|e| format!("映射互信设备失败: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| format!("读取互信设备行失败: {e}"))?);
        }
        Ok(list)
    }

    pub fn get_trusted_peer(&self, endpoint_id: &str) -> Result<Option<TrustedPeer>, String> {
        self.conn
            .query_row(
                "SELECT endpoint_id, device_name, role, shared_projects_json, addr_hints_json, last_synced_at, last_sync_status, created_at
                 FROM trusted_peers WHERE endpoint_id = ?1",
                params![endpoint_id.trim()],
                |row| {
                    let projects_json: String = row.get(3)?;
                    let shared_projects =
                        serde_json::from_str::<Vec<String>>(&projects_json).unwrap_or_default();
                    let hints_json: String = row.get(4)?;
                    let addr_hints =
                        serde_json::from_str::<Vec<String>>(&hints_json).unwrap_or_default();
                    Ok(TrustedPeer {
                        endpoint_id: row.get(0)?,
                        device_name: row.get(1)?,
                        role: row.get(2)?,
                        shared_projects,
                        addr_hints,
                        last_synced_at: row.get(5)?,
                        last_sync_status: row.get(6)?,
                        created_at: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("查询互信设备失败: {e}"))
    }

    pub fn upsert_trusted_peer(
        &self,
        endpoint_id: &str,
        device_name: &str,
        role: &str,
        shared_projects: &[String],
        addr_hints: &[String],
        last_sync_status: &str,
    ) -> Result<TrustedPeer, String> {
        let clean_id = endpoint_id.trim();
        if clean_id.is_empty() {
            return Err("设备 EndpointId 不能为空".to_string());
        }
        let clean_role = role.trim();
        if clean_role != "personal" && clean_role != "team" {
            return Err(format!("不支持的设备角色: {clean_role}"));
        }
        let clean_name = if device_name.trim().is_empty() {
            "Sevo 设备".to_string()
        } else {
            device_name.trim().to_string()
        };

        // When re-pairing an existing collaborator for an additional project, union their authorized projects
        let existing_projects = self
            .get_trusted_peer(clean_id)?
            .map(|p| p.shared_projects)
            .unwrap_or_default();
        let merged_projects = if clean_role == "personal" {
            Vec::new()
        } else {
            let mut combined = existing_projects;
            combined.extend(shared_projects.iter().cloned());
            dedup_non_empty_strings(&combined)
        };
        let projects_json = serde_json::to_string(&merged_projects)
            .map_err(|e| format!("序列化共享项目列表失败: {e}"))?;

        let dedup_hints = dedup_non_empty_strings(addr_hints);
        let hints_json = serde_json::to_string(&dedup_hints)
            .map_err(|e| format!("序列化节点地址提示失败: {e}"))?;
        let now = now_str();
        let status = if last_sync_status.trim().is_empty() {
            "已配对"
        } else {
            last_sync_status.trim()
        };

        self.conn
            .execute(
                "INSERT INTO trusted_peers (endpoint_id, device_name, role, shared_projects_json, addr_hints_json, last_synced_at, last_sync_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, '从未', ?6, ?7)
                 ON CONFLICT(endpoint_id) DO UPDATE SET
                    device_name = excluded.device_name,
                    role = excluded.role,
                    shared_projects_json = excluded.shared_projects_json,
                    addr_hints_json = CASE
                        WHEN excluded.addr_hints_json != '[]' THEN excluded.addr_hints_json
                        ELSE trusted_peers.addr_hints_json
                    END,
                    last_sync_status = excluded.last_sync_status",
                params![
                    clean_id,
                    clean_name,
                    clean_role,
                    projects_json,
                    hints_json,
                    status,
                    now
                ],
            )
            .map_err(|e| format!("保存互信设备失败: {e}"))?;

        self.get_trusted_peer(clean_id)?
            .ok_or_else(|| "读取刚保存的互信设备失败".to_string())
    }

    pub fn update_peer_shared_projects(
        &self,
        endpoint_id: &str,
        shared_projects: &[String],
    ) -> Result<TrustedPeer, String> {
        let clean_id = endpoint_id.trim();
        let peer = self
            .get_trusted_peer(clean_id)?
            .ok_or_else(|| format!("未找到已配对设备: {clean_id}"))?;
        let clean_projects = if peer.role == "personal" {
            Vec::new()
        } else {
            dedup_non_empty_strings(shared_projects)
        };
        let projects_json = serde_json::to_string(&clean_projects)
            .map_err(|e| format!("序列化共享项目列表失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE trusted_peers SET shared_projects_json = ?1 WHERE endpoint_id = ?2",
                params![projects_json, clean_id],
            )
            .map_err(|e| format!("更新设备共享项目范围失败: {e}"))?;
        self.get_trusted_peer(clean_id)?
            .ok_or_else(|| "读取更新后的互信设备失败".to_string())
    }

    pub fn update_peer_sync_status(
        &self,
        endpoint_id: &str,
        status: &str,
        synced_now: bool,
        new_addr_hints: Option<&[String]>,
    ) -> Result<(), String> {
        let clean_id = endpoint_id.trim();
        let Some(existing) = self.get_trusted_peer(clean_id)? else {
            return Ok(());
        };
        let last_synced = if synced_now {
            now_str()
        } else {
            existing.last_synced_at
        };
        let merged_hints = match new_addr_hints {
            Some(hints) if !hints.is_empty() => {
                let mut combined = dedup_non_empty_strings(hints);
                for old in &existing.addr_hints {
                    if !combined.contains(old) && combined.len() < 16 {
                        combined.push(old.clone());
                    }
                }
                combined
            }
            _ => existing.addr_hints,
        };
        let hints_json = serde_json::to_string(&merged_hints)
            .map_err(|e| format!("序列化节点地址提示失败: {e}"))?;

        self.conn
            .execute(
                "UPDATE trusted_peers
                 SET last_synced_at = ?1, last_sync_status = ?2, addr_hints_json = ?3
                 WHERE endpoint_id = ?4",
                params![last_synced, status.trim(), hints_json, clean_id],
            )
            .map_err(|e| format!("更新设备同步状态失败: {e}"))?;
        if synced_now {
            let _ = self.set_setting("last_synced_at", &now_hhmm());
        }
        Ok(())
    }

    pub fn remove_trusted_peer(&self, endpoint_id: &str) -> Result<bool, String> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM trusted_peers WHERE endpoint_id = ?1",
                params![endpoint_id.trim()],
            )
            .map_err(|e| format!("移除互信设备失败: {e}"))?;
        Ok(affected > 0)
    }

    fn allocate_sync_note_id(&self, scope: &str, project: &str, slug: &str) -> Result<String, String> {
        let base_id = format!("{scope}-{}-{slug}", project_folder(project));
        let owner: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT scope, project, slug FROM notes WHERE id = ?1",
                params![base_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("检查笔记 ID 冲突失败: {e}"))?;

        match owner {
            None => Ok(base_id),
            Some((s, p, sl)) if s == scope && p == project && sl == slug => Ok(base_id),
            Some(_) => {
                let suffix = &sha256_hex(&format!("{scope}:{project}:{slug}"))[..8];
                Ok(format!("{base_id}-{suffix}"))
            }
        }
    }

    fn load_revision_hashes_for_note(&self, note_id: &str, current_hash: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT content FROM revisions WHERE note_id = ?1 ORDER BY version ASC, id ASC")
            .map_err(|e| format!("查询笔记历史修订失败: {e}"))?;
        let rows = stmt
            .query_map(params![note_id], |row| row.get::<_, String>(0))
            .map_err(|e| format!("映射笔记历史修订失败: {e}"))?;

        let mut seen = HashSet::new();
        let mut hashes = Vec::new();
        for item in rows {
            let content = item.map_err(|e| format!("读取笔记历史修订失败: {e}"))?;
            let h = content_hash(&content);
            if seen.insert(h.clone()) {
                hashes.push(h);
            }
        }
        if seen.insert(current_hash.to_string()) {
            hashes.push(current_hash.to_string());
        }
        Ok(hashes)
    }

    /// Export all local personal notes (with revision hash chains).
    /// Deliberately excludes `project_mappings`, `clues`, and `team` notes.
    pub fn export_personal_sync_snapshot(&self) -> Result<PersonalSyncSnapshot, String> {
        let cfg = self.get_p2p_config()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, slug, title, content, file_path, trigger_hint, pinned, version, updated_at,
                        COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                        COALESCE(NULLIF(status, ''), 'active')
                 FROM notes
                 WHERE scope = 'personal'
                 ORDER BY project ASC, slug ASC",
            )
            .map_err(|e| format!("导出个人笔记失败: {e}"))?;

        let raw_notes = stmt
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
                    row.get::<_, u32>(8)?,
                    row.get::<_, String>(9)?,
                    crate::store::normalize_note_lifecycle(&row.get::<_, String>(10)?),
                    crate::store::normalize_note_status(&row.get::<_, String>(11)?),
                ))
            })
            .map_err(|e| format!("映射个人同步笔记失败: {e}"))?;

        let mut notes = Vec::new();
        for row in raw_notes {
            let (id, project, slug, title, db_content, file_path, trigger_hint, pinned, version, updated_at, lifecycle, status) =
                row.map_err(|e| format!("读取个人同步笔记失败: {e}"))?;
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let c_hash = content_hash(&content);
            let revision_hashes = self.load_revision_hashes_for_note(&id, &c_hash)?;
            notes.push(PersonalSyncNote {
                project,
                slug,
                title,
                content,
                content_hash: c_hash,
                trigger_hint,
                pinned,
                version,
                updated_at,
                revision_hashes,
                lifecycle,
                status,
            });
        }

        let project_identities = self.list_project_identities().unwrap_or_default();

        let mut tomb_stmt = self
            .conn
            .prepare(
                "SELECT project, slug, deleted_at, content_hash
                 FROM deleted_personal_notes
                 ORDER BY deleted_at DESC
                 LIMIT 500",
            )
            .map_err(|e| format!("导出个人笔记删除墓碑失败: {e}"))?;
        let deleted_notes = tomb_stmt
            .query_map([], |row| {
                Ok(PersonalSyncTombstone {
                    project: row.get(0)?,
                    slug: row.get(1)?,
                    deleted_at: row.get(2)?,
                    content_hash: row.get(3)?,
                })
            })
            .map_err(|e| format!("映射个人笔记删除墓碑失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("读取个人笔记删除墓碑失败: {e}"))?;

        Ok(PersonalSyncSnapshot {
            device_name: cfg.device_name,
            notes,
            project_identities,
            deleted_notes,
        })
    }

    /// Apply a remote personal snapshot from a trusted `personal` device.
    /// - Never touches `project_mappings` (files always land under local `~/.sevo/personal/<project>/<slug>.md`).
    /// - Linear fast-forward updates local note + revision history.
    /// - Concurrent divergence keeps local file untouched and creates a pending merge proposal (deduplicated).
    /// - Triggers `sync_all_skills` when any note changes.
    pub fn apply_personal_sync_snapshot(
        &self,
        peer_name: &str,
        snapshot: &PersonalSyncSnapshot,
    ) -> Result<PersonalSyncApplyReport, String> {
        let mut report = PersonalSyncApplyReport::default();
        let mut notes_changed = false;
        let peer_label = if peer_name.trim().is_empty() {
            if snapshot.device_name.trim().is_empty() {
                "个人设备"
            } else {
                snapshot.device_name.trim()
            }
        } else {
            peer_name.trim()
        };
        let now = now_str();

        // 0. Merge cross-machine Git remote project identities (manual beats auto; LWW within same tier)
        if !snapshot.project_identities.is_empty() {
            let _ = self.apply_synced_project_identities(&snapshot.project_identities, None)?;
        }

        // 1. Load existing local personal notes keyed by (project, slug)
        struct LocalPersonalRow {
            id: String,
            title: String,
            content: String,
            content_hash: String,
            file_path: String,
            trigger_hint: String,
            pinned: bool,
            version: u32,
            updated_at: String,
            lifecycle: String,
            status: String,
            revision_hashes: HashSet<String>,
        }

        let mut local_map: HashMap<(String, String), LocalPersonalRow> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, project, slug, title, content, file_path, trigger_hint, pinned, version, updated_at,
                            COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                            COALESCE(NULLIF(status, ''), 'active')
                     FROM notes
                     WHERE scope = 'personal'",
                )
                .map_err(|e| format!("查询本机个人笔记失败: {e}"))?;
            let rows = stmt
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
                        row.get::<_, u32>(8)?,
                        row.get::<_, String>(9)?,
                        crate::store::normalize_note_lifecycle(&row.get::<_, String>(10)?),
                        crate::store::normalize_note_status(&row.get::<_, String>(11)?),
                    ))
                })
                .map_err(|e| format!("映射本机个人笔记失败: {e}"))?;

            for row in rows {
                let (id, project, slug, title, db_content, file_path, trigger_hint, pinned, version, updated_at, lifecycle, status) =
                    row.map_err(|e| format!("读取本机个人笔记失败: {e}"))?;
                let content = fs::read_to_string(&file_path).unwrap_or(db_content);
                let c_hash = content_hash(&content);
                let rev_hashes: HashSet<String> = self
                    .load_revision_hashes_for_note(&id, &c_hash)?
                    .into_iter()
                    .collect();
                local_map.insert(
                    (project, slug),
                    LocalPersonalRow {
                        id,
                        title,
                        content,
                        content_hash: c_hash,
                        file_path,
                        trigger_hint,
                        pinned,
                        version,
                        updated_at,
                        lifecycle,
                        status,
                        revision_hashes: rev_hashes,
                    },
                );
            }
        }

        // 2.5 Reconcile remote deletion tombstones
        for tomb in &snapshot.deleted_notes {
            let t_project = tomb.project.trim();
            let t_slug = tomb.slug.trim();
            let t_deleted_at = tomb.deleted_at.trim();
            if t_project.is_empty() || t_slug.is_empty() || t_deleted_at.is_empty() {
                continue;
            }
            let t_hash = tomb.content_hash.trim();
            self.record_personal_note_tombstone(t_project, t_slug, t_hash, t_deleted_at)?;

            let key = (t_project.to_string(), t_slug.to_string());
            let should_delete_local = local_map.get(&key).map(|local| {
                local.updated_at.as_str() <= t_deleted_at
                    || (!t_hash.is_empty() && local.content_hash == t_hash)
            });
            match should_delete_local {
                Some(true) => {
                    if let Some(local) = local_map.remove(&key) {
                        self.backup_deleted_personal_note(t_slug, &local.title, &local.content);
                        match fs::remove_file(Path::new(&local.file_path)) {
                            Ok(()) => {}
                            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                            Err(err) => return Err(format!("删除对端已删除笔记文件失败: {err}")),
                        }
                        self.conn
                            .execute("DELETE FROM notes_fts WHERE note_id = ?1", params![local.id])
                            .map_err(|e| format!("清理同步删除笔记全文索引失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM revisions WHERE note_id = ?1", params![local.id])
                            .map_err(|e| format!("清理同步删除笔记版本历史失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM team_inbox WHERE note_id = ?1", params![local.id])
                            .map_err(|e| format!("清理同步删除笔记待发布队列失败: {e}"))?;
                        self.conn
                            .execute(
                                "UPDATE clues SET related_note_id = '' WHERE related_note_id = ?1",
                                params![local.id],
                            )
                            .map_err(|e| format!("清理同步删除笔记线索引用失败: {e}"))?;
                        self.conn
                            .execute(
                                "DELETE FROM proposals WHERE target_note_id = ?1 AND status = 'pending'",
                                params![local.id],
                            )
                            .map_err(|e| format!("清理同步删除笔记待审提案失败: {e}"))?;
                        self.conn
                            .execute("DELETE FROM notes WHERE id = ?1", params![local.id])
                            .map_err(|e| format!("删除同步已删笔记记录失败: {e}"))?;
                        report.deleted_notes += 1;
                        notes_changed = true;
                    }
                }
                Some(false) => {
                    // 本地记录严格晚于墓碑且内容不同，保留本地版本并清理该墓碑
                    self.clear_personal_note_tombstone(t_project, t_slug)?;
                }
                None => {}
            }
        }

        // Load all local tombstones to block resurrection from un-upgraded peers
        let mut local_tombstones: HashMap<(String, String), (String, String)> = HashMap::new();
        {
            let mut tstmt = self
                .conn
                .prepare("SELECT project, slug, deleted_at, content_hash FROM deleted_personal_notes")
                .map_err(|e| format!("查询本机个人笔记删除墓碑失败: {e}"))?;
            let trows = tstmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| format!("映射本机个人笔记删除墓碑失败: {e}"))?;
            for trow in trows {
                let (p, s, deleted_at, c_hash) =
                    trow.map_err(|e| format!("读取本机个人笔记删除墓碑失败: {e}"))?;
                local_tombstones.insert((p, s), (deleted_at, c_hash));
            }
        }

        // 3. Reconcile each remote personal note
        for remote in &snapshot.notes {
            let project = remote.project.trim();
            let slug = remote.slug.trim();
            if project.is_empty() || slug.is_empty() {
                continue;
            }
            let remote_title = if remote.title.trim().is_empty() {
                slug
            } else {
                remote.title.trim()
            };
            let remote_hash = content_hash(&remote.content);
            let mut remote_rev_set: HashSet<String> =
                remote.revision_hashes.iter().cloned().collect();
            remote_rev_set.insert(remote_hash.clone());
            let clean_remote_hint = clean_inline_trigger_text(&remote.trigger_hint);

            let key = (project.to_string(), slug.to_string());
            match local_map.get(&key) {
                None => {
                    let remote_updated_at = remote.updated_at.trim();
                    if let Some((tomb_deleted_at, tomb_hash)) = local_tombstones.get(&key) {
                        if remote_updated_at <= tomb_deleted_at.as_str()
                            || (!tomb_hash.is_empty() && remote_hash == *tomb_hash)
                        {
                            continue;
                        }
                        self.clear_personal_note_tombstone(project, slug)?;
                        local_tombstones.remove(&key);
                    }
                    // Remote-only note -> create locally under ~/.sevo/personal/<project_folder>/<slug>.md
                    let note_id = self.allocate_sync_note_id("personal", project, slug)?;
                    let disk_path = self.note_disk_path("personal", project, slug);
                    self.write_note_file(&disk_path, &remote.content)?;
                    let path_str = disk_path.to_string_lossy().to_string();
                    let version = remote.version.max(1);
                    let updated_at = if remote.updated_at.trim().is_empty() {
                        now.as_str()
                    } else {
                        remote.updated_at.trim()
                    };
                    let pinned_int: i64 = if remote.pinned { 1 } else { 0 };
                    let remote_lifecycle = crate::store::normalize_note_lifecycle(&remote.lifecycle);
                    let remote_status = crate::store::normalize_note_status(&remote.status);

                    self.conn
                        .execute(
                            "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, lifecycle, status)
                             VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                            params![
                                note_id,
                                project,
                                slug,
                                remote_title,
                                remote.content,
                                path_str,
                                version,
                                updated_at,
                                clean_remote_hint,
                                pinned_int,
                                remote_lifecycle,
                                remote_status
                            ],
                        )
                        .map_err(|e| format!("写入同步笔记失败: {e}"))?;

                    self.upsert_fts(&note_id, "personal", project, remote_title, &remote.content)?;

                    self.conn
                        .execute(
                            "INSERT INTO revisions (note_id, version, content, summary, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![
                                note_id,
                                version,
                                remote.content,
                                format!("同步自设备「{peer_label}」"),
                                now
                            ],
                        )
                        .map_err(|e| format!("记录同步版本快照失败: {e}"))?;

                    report.added_notes += 1;
                    notes_changed = true;
                }
                Some(local) => {
                    let remote_lifecycle = crate::store::normalize_note_lifecycle(&remote.lifecycle);
                    let remote_status = crate::store::normalize_note_status(&remote.status);
                    if local.content_hash == remote_hash {
                        // Content identical -> idempotent skip (only propagate pin/trigger/lifecycle/status if remote is newer or fills empty hint)
                        let mut meta_changed = false;
                        let mut new_hint = local.trigger_hint.clone();
                        let mut new_pinned = local.pinned;
                        let mut new_title = local.title.clone();
                        let mut new_lifecycle = local.lifecycle.clone();
                        let mut new_status = local.status.clone();

                        let remote_newer = remote.updated_at.as_str() > local.updated_at.as_str()
                            || remote.version > local.version;

                        if !clean_remote_hint.is_empty()
                            && clean_remote_hint != local.trigger_hint
                            && (local.trigger_hint.is_empty() || remote_newer)
                        {
                            new_hint = clean_remote_hint.clone();
                            meta_changed = true;
                        }
                        if remote.pinned != local.pinned && (remote_newer || (remote.pinned && !local.pinned)) {
                            new_pinned = remote.pinned;
                            meta_changed = true;
                        }
                        if remote_title != local.title && remote_newer {
                            new_title = remote_title.to_string();
                            meta_changed = true;
                        }
                        if remote_lifecycle != local.lifecycle && remote_newer {
                            new_lifecycle = remote_lifecycle.clone();
                            meta_changed = true;
                        }
                        if remote_status != local.status && remote_newer {
                            new_status = remote_status.clone();
                            meta_changed = true;
                        }

                        if meta_changed {
                            let next_version = local.version.max(remote.version).max(1);
                            let remote_ts = remote.updated_at.trim();
                            let next_updated_at = if remote_ts > local.updated_at.as_str() {
                                remote_ts
                            } else {
                                local.updated_at.as_str()
                            };
                            self.conn
                                .execute(
                                    "UPDATE notes
                                     SET title = ?1,
                                         trigger_hint = ?2,
                                         pinned = ?3,
                                         lifecycle = ?4,
                                         status = ?5,
                                         version = ?6,
                                         updated_at = ?7,
                                         exposed_count = CASE
                                             WHEN ?5 = 'active' AND COALESCE(NULLIF(status, ''), 'active') != 'active' THEN 0
                                             ELSE exposed_count
                                         END
                                     WHERE id = ?8",
                                    params![
                                        new_title,
                                        new_hint,
                                        if new_pinned { 1i64 } else { 0i64 },
                                        new_lifecycle,
                                        new_status,
                                        next_version,
                                        next_updated_at,
                                        local.id
                                    ],
                                )
                                .map_err(|e| format!("同步笔记元信息失败: {e}"))?;
                            self.upsert_fts(
                                &local.id,
                                "personal",
                                project,
                                &new_title,
                                &local.content,
                            )?;
                            notes_changed = true;
                        }
                        continue;
                    }

                    let remote_contains_local = remote_rev_set.contains(&local.content_hash);
                    let local_contains_remote = local.revision_hashes.contains(&remote_hash);

                    if remote_contains_local && !local_contains_remote {
                        // Linear fast-forward: remote evolved on top of local version
                        let next_version = local.version.max(remote.version).max(local.version + 1);
                        let merged_hint = if !clean_remote_hint.is_empty() {
                            clean_remote_hint.clone()
                        } else {
                            local.trigger_hint.clone()
                        };
                        self.write_note_file(Path::new(&local.file_path), &remote.content)?;
                        self.conn
                            .execute(
                                "UPDATE notes
                                 SET title = ?1, content = ?2, trigger_hint = ?3, pinned = ?4, version = ?5, updated_at = ?6,
                                     lifecycle = ?7, status = ?8,
                                     exposed_count = CASE
                                         WHEN ?8 = 'active' AND COALESCE(NULLIF(status, ''), 'active') != 'active' THEN 0
                                         ELSE exposed_count
                                     END
                                 WHERE id = ?9",
                                params![
                                    remote_title,
                                    remote.content,
                                    merged_hint,
                                    if remote.pinned { 1i64 } else { 0i64 },
                                    next_version,
                                    now,
                                    remote_lifecycle,
                                    remote_status,
                                    local.id
                                ],
                            )
                            .map_err(|e| format!("快进更新个人笔记失败: {e}"))?;
                        self.upsert_fts(
                            &local.id,
                            "personal",
                            project,
                            remote_title,
                            &remote.content,
                        )?;
                        self.conn
                            .execute(
                                "INSERT INTO revisions (note_id, version, content, summary, created_at)
                                 VALUES (?1, ?2, ?3, ?4, ?5)",
                                params![
                                    local.id,
                                    next_version,
                                    remote.content,
                                    format!("同步自设备「{peer_label}」"),
                                    now
                                ],
                            )
                            .map_err(|e| format!("记录同步快进快照失败: {e}"))?;

                        let _ = self.reconcile_drifted_pending_proposals_for_note(
                            &local.id,
                            &remote.content,
                            None,
                            false,
                        );

                        report.updated_notes += 1;
                        notes_changed = true;
                    } else if local_contains_remote && !remote_contains_local {
                        // Local is linearly ahead of remote; keep local intact so remote fast-forwards from our snapshot
                        continue;
                    } else {
                        // Concurrent divergence: never overwrite local file; create deduplicated pending merge proposal
                        let already_exists = self.has_pending_sync_proposal(&local.id, &remote_hash)?;
                        if !already_exists {
                            let proposal_id = format!(
                                "prop-sync-{}-{}",
                                Local::now().timestamp_millis(),
                                PROPOSAL_SEQ.fetch_add(1, Ordering::SeqCst)
                            );
                            let proposal_title = format!("同步冲突合并：{}", local.title);
                            let source_context = format!(
                                "来自个人设备「{peer_label}」的并发修改：两端均编辑了《{}》（{project}/{slug}），未覆盖本机文件，请在待处理中核对并决定是否采纳对端版本。",
                                local.title
                            );
                            self.conn
                                .execute(
                                    "INSERT INTO proposals (
                                        id, kind, title, project, target_note_id, target_slug,
                                        source_context, before_text, after_text, compact_after_text,
                                        trigger_hint, status, needs_rewrite, revision_count, created_at
                                     ) VALUES (?1, '修正', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', 0, 0, ?11)",
                                    params![
                                        proposal_id,
                                        proposal_title,
                                        project,
                                        local.id,
                                        slug,
                                        source_context,
                                        local.content,
                                        remote.content,
                                        remote.content,
                                        clean_remote_hint,
                                        now
                                    ],
                                )
                                .map_err(|e| format!("创建并发同步冲突提案失败: {e}"))?;
                            report.conflict_proposals += 1;
                        }
                    }
                }
            }
        }

        if notes_changed {
            self.maybe_auto_sync_skills();
        }
        let _ = self.set_setting("last_synced_at", &now_hhmm());

        Ok(report)
    }

    fn has_pending_sync_proposal(&self, target_note_id: &str, remote_content_hash: &str) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT after_text FROM proposals
                 WHERE status = 'pending' AND target_note_id = ?1",
            )
            .map_err(|e| format!("检查重复冲突提案失败: {e}"))?;
        let rows = stmt
            .query_map(params![target_note_id], |row| row.get::<_, String>(0))
            .map_err(|e| format!("映射待处理冲突提案失败: {e}"))?;
        for item in rows {
            let after_text = item.map_err(|e| format!("读取冲突提案正文失败: {e}"))?;
            if content_hash(&after_text) == remote_content_hash {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Strict project-scoped team boundary: ONLY reads `scope == 'team'` published notes
    /// within `allowed_projects` (or all shared notes when `None`, used for personal self-sync).
    pub fn export_team_notes_for_projects(
        &self,
        allowed_projects: Option<&[String]>,
    ) -> Result<Vec<TeamSyncNote>, String> {
        let allowed_set: Option<HashSet<&str>> =
            allowed_projects.map(|list| list.iter().map(String::as_str).collect());
        if let Some(ref set) = allowed_set {
            if set.is_empty() {
                return Ok(Vec::new());
            }
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, slug, title, content, file_path, trigger_hint, version, updated_at,
                        COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                        COALESCE(NULLIF(status, ''), 'active')
                 FROM notes
                 WHERE scope = 'team'
                 ORDER BY project ASC, slug ASC",
            )
            .map_err(|e| format!("导出项目共享笔记失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, u32>(7)?,
                    row.get::<_, String>(8)?,
                    crate::store::normalize_note_lifecycle(&row.get::<_, String>(9)?),
                    crate::store::normalize_note_status(&row.get::<_, String>(10)?),
                ))
            })
            .map_err(|e| format!("映射项目共享笔记失败: {e}"))?;

        let mut list = Vec::new();
        for row in rows {
            let (id, project, slug, title, db_content, file_path, trigger_hint, version, updated_at, lifecycle, status) =
                row.map_err(|e| format!("读取项目共享笔记失败: {e}"))?;
            if let Some(ref set) = allowed_set {
                if !set.contains(project.as_str()) {
                    continue;
                }
            }
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let c_hash = content_hash(&content);
            let revision_hashes = self.load_revision_hashes_for_note(&id, &c_hash)?;
            list.push(TeamSyncNote {
                project,
                slug,
                title,
                content,
                content_hash: c_hash,
                trigger_hint,
                version,
                updated_at,
                revision_hashes,
                lifecycle,
                status,
            });
        }
        Ok(list)
    }

    /// Strict project-scoped team boundary: writes received notes ONLY to `scope = 'team'`
    /// and ONLY when `remote.project` is in `allowed_projects` (if `Some`).
    /// For projects in `peer_mode_projects`, concurrent divergent edits generate a pending
    /// merge proposal instead of overwriting local shared content.
    pub fn apply_team_notes_for_projects(
        &self,
        notes: &[TeamSyncNote],
        allowed_projects: Option<&[String]>,
        peer_mode_projects: &[String],
        peer_name: &str,
    ) -> Result<TeamSyncApplyReport, String> {
        let mut report = TeamSyncApplyReport::default();
        let mut changed = false;
        let now = now_str();
        let peer_label = if peer_name.trim().is_empty() {
            "协作节点"
        } else {
            peer_name.trim()
        };
        let allowed_set: Option<HashSet<&str>> =
            allowed_projects.map(|list| list.iter().map(String::as_str).collect());
        let peer_mode_set: HashSet<&str> = peer_mode_projects.iter().map(String::as_str).collect();

        for remote in notes {
            let project = remote.project.trim();
            let slug = remote.slug.trim();
            if project.is_empty() || slug.is_empty() {
                continue;
            }
            if let Some(ref set) = allowed_set {
                if !set.contains(project) {
                    continue;
                }
            }
            let title = if remote.title.trim().is_empty() {
                slug
            } else {
                remote.title.trim()
            };
            let remote_hash = content_hash(&remote.content);
            let clean_hint = clean_inline_trigger_text(&remote.trigger_hint);
            let remote_lifecycle = crate::store::normalize_note_lifecycle(&remote.lifecycle);
            let remote_status = crate::store::normalize_note_status(&remote.status);

            let existing: Option<(String, String, String, String, String, u32, String, String, String)> = self
                .conn
                .query_row(
                    "SELECT id, title, content, file_path, trigger_hint, version, updated_at,
                            COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                            COALESCE(NULLIF(status, ''), 'active')
                     FROM notes
                     WHERE scope = 'team' AND project = ?1 AND slug = ?2",
                    params![project, slug],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                            crate::store::normalize_note_lifecycle(&row.get::<_, String>(7)?),
                            crate::store::normalize_note_status(&row.get::<_, String>(8)?),
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("查询本机共享笔记失败: {e}"))?;

            match existing {
                None => {
                    let team_note_id = self.allocate_sync_note_id("team", project, slug)?;
                    let disk_path = self.note_disk_path("team", project, slug);
                    self.write_note_file(&disk_path, &remote.content)?;
                    let path_str = disk_path.to_string_lossy().to_string();
                    let ver = remote.version.max(1);
                    let updated_at = if remote.updated_at.trim().is_empty() {
                        now.as_str()
                    } else {
                        remote.updated_at.trim()
                    };

                    self.conn
                        .execute(
                            "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, lifecycle, status)
                             VALUES (?1, 'team', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11)",
                            params![
                                team_note_id,
                                project,
                                slug,
                                title,
                                remote.content,
                                path_str,
                                ver,
                                updated_at,
                                clean_hint,
                                remote_lifecycle,
                                remote_status
                            ],
                        )
                        .map_err(|e| format!("落盘项目共享笔记失败: {e}"))?;

                    self.upsert_fts(&team_note_id, "team", project, title, &remote.content)?;
                    self.conn
                        .execute(
                            "INSERT INTO revisions (note_id, version, content, summary, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![
                                team_note_id,
                                ver,
                                remote.content,
                                format!("同步项目共享自「{peer_label}」"),
                                now
                            ],
                        )
                        .map_err(|e| format!("记录共享笔记快照失败: {e}"))?;

                    report.added_notes += 1;
                    changed = true;
                }
                Some((id, local_title, db_content, file_path, local_hint, local_ver, local_updated_at, local_lifecycle, local_status)) => {
                    let local_content = fs::read_to_string(&file_path).unwrap_or(db_content);
                    let local_hash = content_hash(&local_content);
                    if local_hash == remote_hash
                        && local_title == title
                        && local_lifecycle == remote_lifecycle
                        && local_status == remote_status
                        && (clean_hint.is_empty() || local_hint == clean_hint)
                    {
                        continue;
                    }

                    // In peer (mutual-trust) project spaces, detect concurrent divergence via revision hashes
                    let is_peer_project = peer_mode_set.contains(project)
                        || self
                            .get_project_space_record(project)
                            .ok()
                            .flatten()
                            .map(|(m, _)| m == "peer")
                            .unwrap_or(false);
                    if is_peer_project && local_hash != remote_hash {
                        let local_rev_hashes = self.load_revision_hashes_for_note(&id, &local_hash)?;
                        let remote_contains_local =
                            remote.revision_hashes.iter().any(|h| h == &local_hash);
                        let local_contains_remote =
                            local_rev_hashes.iter().any(|h| h == &remote_hash);

                        if local_contains_remote && !remote_contains_local {
                            continue;
                        }
                        if !remote_contains_local && !local_contains_remote {
                            let already_exists =
                                self.has_pending_sync_proposal(&id, &remote_hash)?;
                            if !already_exists {
                                let proposal_id = format!(
                                    "prop-sync-{}-{}",
                                    Local::now().timestamp_millis(),
                                    PROPOSAL_SEQ.fetch_add(1, Ordering::SeqCst)
                                );
                                let proposal_title = format!("项目共享冲突合并：{local_title}");
                                let source_context = format!(
                                    "来自项目「{project}」协作伙伴「{peer_label}」的并发修改：两端均更新了《{local_title}》，未直接覆盖，请在待处理中核对决定。"
                                );
                                self.conn
                                    .execute(
                                        "INSERT INTO proposals (
                                            id, kind, title, project, target_note_id, target_slug,
                                            source_context, before_text, after_text, compact_after_text,
                                            trigger_hint, status, needs_rewrite, revision_count, created_at
                                         ) VALUES (?1, '修正', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', 0, 0, ?11)",
                                        params![
                                            proposal_id,
                                            proposal_title,
                                            project,
                                            id,
                                            slug,
                                            source_context,
                                            local_content,
                                            remote.content,
                                            remote.content,
                                            clean_hint,
                                            now
                                        ],
                                    )
                                    .map_err(|e| format!("创建项目共享冲突提案失败: {e}"))?;
                                report.conflict_proposals += 1;
                            }
                            continue;
                        }
                    } else {
                        let should_update = remote.version > local_ver
                            || (remote.version == local_ver && remote.updated_at >= local_updated_at);
                        if !should_update {
                            continue;
                        }
                    }

                    let next_ver = remote.version.max(local_ver);
                    let merged_hint = if !clean_hint.is_empty() {
                        clean_hint
                    } else {
                        local_hint
                    };
                    let updated_at = if remote.updated_at.trim().is_empty() {
                        now.as_str()
                    } else {
                        remote.updated_at.trim()
                    };

                    self.write_note_file(Path::new(&file_path), &remote.content)?;
                    self.conn
                        .execute(
                            "UPDATE notes
                             SET title = ?1, content = ?2, trigger_hint = ?3, version = ?4, updated_at = ?5,
                                 lifecycle = ?6, status = ?7
                             WHERE id = ?8",
                            params![
                                title,
                                remote.content,
                                merged_hint,
                                next_ver,
                                updated_at,
                                remote_lifecycle,
                                remote_status,
                                id
                            ],
                        )
                        .map_err(|e| format!("更新项目共享笔记失败: {e}"))?;
                    self.upsert_fts(&id, "team", project, title, &remote.content)?;
                    self.conn
                        .execute(
                            "INSERT INTO revisions (note_id, version, content, summary, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![
                                id,
                                next_ver,
                                remote.content,
                                format!("同步项目更新自「{peer_label}」"),
                                now
                            ],
                        )
                        .map_err(|e| format!("记录共享更新快照失败: {e}"))?;

                    report.updated_notes += 1;
                    changed = true;
                }
            }
        }

        if changed {
            self.maybe_auto_sync_skills();
        }
        let _ = self.set_setting("last_synced_at", &now_hhmm());
        Ok(report)
    }

    pub fn list_queued_team_inbox_for_projects(
        &self,
        allowed_projects: &[String],
    ) -> Result<Vec<TeamInboxItem>, String> {
        let allowed_set: HashSet<&str> = allowed_projects.iter().map(String::as_str).collect();
        if allowed_set.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, note_id, project, slug, title, content, summary, author, status, created_at
                 FROM team_inbox
                 WHERE status = 'queued'
                 ORDER BY rowid ASC",
            )
            .map_err(|e| format!("查询待投递项目分享稿失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(TeamInboxItem {
                    id: row.get(0)?,
                    note_id: row.get(1)?,
                    project: row.get(2)?,
                    slug: row.get(3)?,
                    title: row.get(4)?,
                    content: row.get(5)?,
                    summary: row.get(6)?,
                    author: row.get(7)?,
                    status: row.get(8)?,
                    created_at: row.get(9)?,
                    existing_title: None,
                    existing_content: None,
                    existing_version: None,
                })
            })
            .map_err(|e| format!("映射待投递项目分享稿失败: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            let entry = item.map_err(|e| format!("读取待投递项目分享稿失败: {e}"))?;
            if allowed_set.contains(entry.project.as_str()) {
                list.push(entry);
            }
        }
        Ok(list)
    }

    /// Receive remote project contributions into maintainer's `team_inbox` with strict project whitelist
    /// and idempotent deduplication.
    pub fn receive_team_inbox_items_for_projects(
        &self,
        items: &[TeamInboxItem],
        allowed_projects: &[String],
        sender_device_name: &str,
    ) -> Result<Vec<String>, String> {
        let allowed_set: HashSet<&str> = allowed_projects.iter().map(String::as_str).collect();
        if allowed_set.is_empty() {
            return Ok(Vec::new());
        }
        let mut accepted_ids = Vec::new();
        let now = now_str();
        let sender_label = if sender_device_name.trim().is_empty() {
            "项目协作者"
        } else {
            sender_device_name.trim()
        };

        for item in items {
            let item_id = item.id.trim();
            let project = item.project.trim();
            let slug = item.slug.trim();
            let title = item.title.trim();
            if item_id.is_empty() || project.is_empty() || slug.is_empty() || title.is_empty() {
                continue;
            }
            if !allowed_set.contains(project) {
                continue;
            }

            let exists_by_id: bool = self
                .conn
                .query_row(
                    "SELECT 1 FROM team_inbox WHERE id = ?1",
                    params![item_id],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|e| format!("查重项目投稿 ID 失败: {e}"))?
                .is_some();

            if exists_by_id {
                accepted_ids.push(item_id.to_string());
                continue;
            }

            let exists_same_queued: bool = self
                .conn
                .query_row(
                    "SELECT 1 FROM team_inbox
                     WHERE status = 'queued' AND project = ?1 AND slug = ?2 AND content = ?3",
                    params![project, slug, item.content],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|e| format!("查重项目投稿内容失败: {e}"))?
                .is_some();

            if exists_same_queued {
                accepted_ids.push(item_id.to_string());
                continue;
            }

            let author = if item.author.trim().is_empty() || item.author.trim() == "我（本机）" {
                sender_label.to_string()
            } else {
                item.author.trim().to_string()
            };
            let summary = if item.summary.trim().is_empty() {
                format!("来自「{sender_label}」的项目分享：《{title}》")
            } else {
                item.summary.trim().to_string()
            };
            let created_at = if item.created_at.trim().is_empty() {
                now.as_str()
            } else {
                item.created_at.trim()
            };

            self.conn
                .execute(
                    "INSERT INTO team_inbox (id, note_id, project, slug, title, content, summary, author, status, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9)",
                    params![
                        item_id,
                        item.note_id,
                        project,
                        slug,
                        title,
                        item.content,
                        summary,
                        author,
                        created_at
                    ],
                )
                .map_err(|e| format!("写入远端项目投稿失败: {e}"))?;

            accepted_ids.push(item_id.to_string());
        }

        Ok(accepted_ids)
    }

    pub fn mark_team_inbox_items_delivered(&self, item_ids: &[String]) -> Result<usize, String> {
        let mut updated = 0usize;
        for id in item_ids {
            let affected = self
                .conn
                .execute(
                    "UPDATE team_inbox SET status = 'delivered' WHERE id = ?1 AND status = 'queued'",
                    params![id.trim()],
                )
                .map_err(|e| format!("更新分享稿投递状态失败: {e}"))?;
            updated += affected;
        }
        Ok(updated)
    }

}

pub(super) fn default_device_name() -> String {
    for var in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .output()
        {
            if out.status.success() {
                let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    #[cfg(unix)]
    {
        if let Ok(out) = Command::new("hostname").arg("-s").output() {
            if out.status.success() {
                let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    "Sevo Desktop".to_string()
}

pub(super) fn dedup_non_empty_strings(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}
