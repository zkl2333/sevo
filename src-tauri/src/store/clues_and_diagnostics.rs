use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use chrono::Local;
use rusqlite::{params, OptionalExtension};

use crate::collector::{self, CollectorRoots};
use crate::models::{
    Clue, DismissalFeedbackItem,
    DropClueInput, IngestState, NoteSummary, RsiDormantNoteItem, RsiFunnelMetrics, RsiHealthReport,
    RsiRecurringItem, RsiSkillIssueItem, RsiStaleAnchorItem, SanitizeCluesResult,
    SessionNoteContacts, SourceCursor,
};
use crate::rsi;
use super::*;
use super::fts_and_text::{is_absolute_disk_path, is_path_like_anchor, normalize_anchor_path, normalize_fingerprint};
use super::paths_and_git::{clue_project_needs_reclassify, is_current_os_username};

const MCP_CLAIM_WINDOW_MS: i64 = 30 * 60 * 1000;

#[derive(Debug, Default, Clone)]
pub struct SessionNoteEvidenceInput {
    pub exposed_via_mcp_ids: Vec<String>,
    pub read_via_mcp_ids: Vec<String>,
    pub read_file_paths: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileEvidenceStat {
    pub claimed_mcp_reads: u32,
    pub backfilled_reads: u32,
    pub claimed_mcp_exposures: u32,
    pub backfilled_exposures: u32,
}

impl SevoStore {
    pub(super) fn parse_clue_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Clue> {
        let anchors_json: String = row.get(8)?;
        let anchors: Vec<String> = serde_json::from_str(&anchors_json).unwrap_or_default();
        Ok(Clue {
            id: row.get(0)?,
            source: row.get(1)?,
            canonical_thread_id: row.get(2)?,
            project_path: row.get(3)?,
            project: row.get(4)?,
            signal_kind: row.get(5)?,
            title: row.get(6)?,
            summary: row.get(7)?,
            anchors,
            snippet: row.get(9)?,
            status: row.get(10)?,
            proposal_id: row.get(11)?,
            created_at: row.get(12)?,
            triage_status: row.get::<_, String>(13).unwrap_or_default(),
            triage_priority: row.get::<_, u8>(14).unwrap_or(0),
            triage_reason: row.get::<_, String>(15).unwrap_or_default(),
            related_note_id: row.get::<_, String>(16).unwrap_or_default(),
            related_skill_slug: row.get::<_, String>(17).unwrap_or_default(),
            occurred_at: row.get::<_, String>(18).unwrap_or_default(),
        })
    }

    fn normalize_overlap_anchor(raw: &str) -> Option<String> {
        let clean = normalize_anchor_path(raw)
            .replace('\\', "/")
            .trim()
            .to_ascii_lowercase();
        if clean.chars().count() < 4 {
            return None;
        }
        let leaf = clean.rsplit('/').next().unwrap_or(&clean);
        if matches!(
            leaf,
            "package.json"
                | "cargo.toml"
                | "cargo.lock"
                | "readme.md"
                | "tsconfig.json"
                | "index.ts"
                | "index.tsx"
                | "index.js"
                | "main.rs"
                | "lib.rs"
                | "mod.rs"
        ) {
            return None;
        }
        Some(clean)
    }

    fn anchors_overlap(a: &[String], b: &[String]) -> bool {
        let norm_a: Vec<String> = a
            .iter()
            .filter_map(|s| Self::normalize_overlap_anchor(s))
            .collect();
        let norm_b: Vec<String> = b
            .iter()
            .filter_map(|s| Self::normalize_overlap_anchor(s))
            .collect();
        for ca in &norm_a {
            let leaf_a = ca.rsplit('/').next().unwrap_or(ca.as_str());
            for cb in &norm_b {
                if ca == cb {
                    return true;
                }
                let leaf_b = cb.rsplit('/').next().unwrap_or(cb.as_str());
                if leaf_a.chars().count() >= 4
                    && leaf_a == leaf_b
                    && (ca.ends_with(&format!("/{leaf_a}"))
                        || cb.ends_with(&format!("/{leaf_b}"))
                        || ca == leaf_b
                        || cb == leaf_a)
                {
                    return true;
                }
            }
        }
        false
    }

    fn has_recent_overlapping_mcp_clue(
        &self,
        project: &str,
        title: &str,
        summary: &str,
        anchors: &[String],
        window_mins: i64,
    ) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                        title, summary, anchors_json, snippet, status, proposal_id, created_at,
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                        COALESCE(occurred_at, '')
                 FROM clues
                 WHERE source = 'mcp'
                   AND status != 'dismissed'
                   AND (project = ?1 OR project = '通用')
                 ORDER BY rowid DESC
                 LIMIT 30",
            )
            .map_err(|e| format!("查询近期 MCP 线索失败: {e}"))?;

        let rows = stmt
            .query_map(params![project], Self::parse_clue_row)
            .map_err(|e| format!("映射近期 MCP 线索失败: {e}"))?;

        let cutoff = Local::now() - chrono::Duration::minutes(window_mins);
        for row in rows {
            let mcp_clue = row.map_err(|e| format!("读取近期 MCP 线索失败: {e}"))?;
            let Some(created_dt) = parse_local_datetime(&mcp_clue.created_at) else {
                continue;
            };
            if created_dt < cutoff {
                continue;
            }
            if Self::anchors_overlap(anchors, &mcp_clue.anchors)
                || text_highly_similar(&mcp_clue.title, title)
                || text_highly_similar(&mcp_clue.summary, summary)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn find_duplicate_clue_in_project(
        &self,
        project: &str,
        title: &str,
        summary: &str,
    ) -> Result<Option<Clue>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                        title, summary, anchors_json, snippet, status, proposal_id, created_at,
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                        COALESCE(occurred_at, '')
                 FROM clues
                 WHERE project = ?1 AND status != 'dismissed'
                 ORDER BY rowid DESC
                 LIMIT 200",
            )
            .map_err(|e| format!("检查重复线索失败: {e}"))?;

        let rows = stmt
            .query_map(params![project], Self::parse_clue_row)
            .map_err(|e| format!("映射重复线索查询失败: {e}"))?;

        let norm_title = normalize_fingerprint(title);
        for row in rows {
            let clue = row.map_err(|e| format!("读取线索行失败: {e}"))?;
            if normalize_fingerprint(&clue.title) == norm_title
                || text_highly_similar(&clue.summary, summary)
            {
                return Ok(Some(clue));
            }
        }
        Ok(None)
    }

    fn find_duplicate_clue_in_thread(
        &self,
        canonical_thread_id: &str,
        signal_kind: &str,
        title: &str,
        summary: &str,
    ) -> Result<Option<Clue>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                        title, summary, anchors_json, snippet, status, proposal_id, created_at,
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                        COALESCE(occurred_at, '')
                 FROM clues
                 WHERE canonical_thread_id = ?1
                 ORDER BY rowid DESC
                 LIMIT 100",
            )
            .map_err(|e| format!("按会话 ID 检查重复线索失败: {e}"))?;

        let rows = stmt
            .query_map(params![canonical_thread_id], Self::parse_clue_row)
            .map_err(|e| format!("映射会话重复线索失败: {e}"))?;

        let norm_title = normalize_fingerprint(title);
        for row in rows {
            let clue = row.map_err(|e| format!("读取会话线索行失败: {e}"))?;
            if clue.signal_kind == signal_kind
                && (normalize_fingerprint(&clue.title) == norm_title
                    || text_highly_similar(&clue.title, title)
                    || text_highly_similar(&clue.summary, summary))
            {
                return Ok(Some(clue));
            }
        }
        Ok(None)
    }

    pub fn drop_clue(&self, input: DropClueInput) -> Result<Clue, String> {
        let title = input.title.trim();
        let summary = input.summary.trim();
        let snippet = input.snippet.as_deref().unwrap_or("").trim();
        let project_path = input
            .project_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_dir_path)
            .filter(|s| !s.is_empty());
        let signal_kind = match input.signal_kind.as_deref().map(str::trim) {
            Some("用户纠正") => "用户纠正",
            Some("踩坑排障") => "踩坑排障",
            _ => "主动上报",
        };

        if title.is_empty() {
            return Err("线索标题不能为空".to_string());
        }
        if summary.is_empty() {
            return Err("线索摘要不能为空".to_string());
        }

        // 1. 整理去重证据锚点并确保至少包含 1 项非空证据锚点
        let mut anchors_clean: Vec<String> = Vec::new();
        for a in &input.anchors {
            let trimmed = a.trim();
            if !trimmed.is_empty() && !anchors_clean.iter().any(|x| x == trimmed) {
                anchors_clean.push(trimmed.to_string());
            }
        }

        if anchors_clean.is_empty() {
            return Err("至少需要提供 1 项证据锚点（如文件路径、函数符号、日志索引或命令）".to_string());
        }

        let resolved_project = self.resolve_project_with_optional_path(
            Some(input.project.as_str()),
            project_path.as_deref(),
            &anchors_clean,
        );
        let project = if resolved_project.trim().is_empty() {
            "通用".to_string()
        } else {
            resolved_project
        };

        // 2. 确定性路径核验（防模型空口瞎编文件路径）
        let project_path_exists = project_path
            .as_deref()
            .map(|p| Path::new(p).exists())
            .unwrap_or(false);
        let mut verifiable_paths: Vec<String> = Vec::new();
        let mut verified_any = false;

        for anchor in &anchors_clean {
            if !is_path_like_anchor(anchor) {
                continue;
            }
            let clean_path = normalize_anchor_path(anchor);
            if is_absolute_disk_path(&clean_path) {
                verifiable_paths.push(clean_path.clone());
                if Path::new(&clean_path).exists() {
                    verified_any = true;
                }
            } else if project_path_exists {
                if let Some(ref base) = project_path {
                    verifiable_paths.push(clean_path.clone());
                    if Path::new(base).join(&clean_path).exists() {
                        verified_any = true;
                    }
                }
            }
        }

        if !verifiable_paths.is_empty() && !verified_any {
            return Err(format!(
                "锚点路径核验未通过：本地未找到 {}，请核实真实源码路径后再上报",
                verifiable_paths[0]
            ));
        }

        // 3. 指纹去重
        if let Some(existing) = self.find_duplicate_clue_in_project(&project, title, summary)? {
            return Ok(existing);
        }

        let seq = CLUE_SEQ.fetch_add(1, Ordering::SeqCst);
        let id = format!("clue-mcp-{}-{seq}", Local::now().timestamp_millis());
        let now = now_str();
        let anchors_json =
            serde_json::to_string(&anchors_clean).map_err(|e| format!("序列化锚点失败: {e}"))?;
        let snippet_trimmed = truncate_chars(snippet, 1200);
        let canonical_thread_id = input
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at
                 ) VALUES (?1, 'mcp', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', NULL, ?10, ?10)",
                params![
                    id,
                    canonical_thread_id,
                    project_path,
                    project,
                    signal_kind,
                    title,
                    summary,
                    anchors_json,
                    snippet_trimmed,
                    now
                ],
            )
            .map_err(|e| format!("写入线索失败: {e}"))?;

        let contacts = self.lookup_session_note_contacts(
            canonical_thread_id.as_deref(),
            project_path.as_deref(),
        );
        let _ = self.record_clue_session_contacts(&id, &contacts);

        self.get_clue(&id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_collected_clue(
        &self,
        source: &str,
        canonical_thread_id: Option<&str>,
        project_path: Option<&str>,
        project: &str,
        signal_kind: &str,
        title: &str,
        summary: &str,
        anchors: &[String],
        snippet: &str,
        occurred_at: Option<&str>,
    ) -> Result<Option<Clue>, String> {
        let clean_title = truncate_chars(title.trim(), 80);
        let clean_summary = truncate_chars(summary.trim(), 320);
        if clean_title.is_empty() || clean_summary.is_empty() {
            return Ok(None);
        }
        let clean_project = if project.trim().is_empty() {
            "通用"
        } else {
            project.trim()
        };
        let clean_snippet = truncate_chars(snippet.trim(), 1200);

        let clean_anchors = rsi::clean_clue_anchors(anchors);

        // 1. 跨源按 canonical_thread_id 去重
        if let Some(tid) = canonical_thread_id.map(str::trim).filter(|s| !s.is_empty()) {
            if self
                .find_duplicate_clue_in_thread(tid, signal_kind, &clean_title, &clean_summary)?
                .is_some()
            {
                return Ok(None);
            }
        }

        // 2. 同项目指纹去重
        if self
            .find_duplicate_clue_in_project(clean_project, &clean_title, &clean_summary)?
            .is_some()
        {
            return Ok(None);
        }

        // 3. 同项目近期 MCP 主动上报抑制（避免被动会话扫描重复制造回声线索）
        if source != "mcp"
            && matches!(signal_kind, "用户纠正" | "踩坑排障")
            && self.has_recent_overlapping_mcp_clue(
                clean_project,
                &clean_title,
                &clean_summary,
                &clean_anchors,
                60,
            )?
        {
            return Ok(None);
        }

        let seq = CLUE_SEQ.fetch_add(1, Ordering::SeqCst);
        let id = format!("clue-{source}-{}-{seq}", Local::now().timestamp_millis());
        let now = now_str();
        let effective_occurred = occurred_at
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&now);
        let anchors_json =
            serde_json::to_string(&clean_anchors).map_err(|e| format!("序列化线索锚点失败: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', NULL, ?11, ?12)",
                params![
                    id,
                    source,
                    canonical_thread_id,
                    project_path,
                    clean_project,
                    signal_kind,
                    clean_title,
                    clean_summary,
                    anchors_json,
                    clean_snippet,
                    now,
                    effective_occurred
                ],
            )
            .map_err(|e| format!("写入采集线索失败: {e}"))?;

        if clean_project != "通用" {
            if let Some(pp) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
                self.record_git_identity_for_path(clean_project, pp, false);
            }
        }

        Ok(Some(self.get_clue(&id)?))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_memory_clue(
        &self,
        source: &str,
        canonical_hash_id: &str,
        project_path: Option<&str>,
        project: &str,
        signal_kind: &str,
        title: &str,
        summary: &str,
        anchors: &[String],
        snippet: &str,
        occurred_at: Option<&str>,
    ) -> Result<Option<Clue>, String> {
        let clean_title = truncate_chars(title.trim(), 80);
        let clean_summary = truncate_chars(summary.trim(), 320);
        if clean_title.is_empty() || clean_summary.is_empty() {
            return Ok(None);
        }
        let clean_project = if project.trim().is_empty() {
            "通用"
        } else {
            project.trim()
        };
        let clean_snippet = truncate_chars(snippet.trim(), 1200);
        let clean_hash_id = canonical_hash_id.trim();
        if !clean_hash_id.is_empty() && self.has_clue_with_canonical_thread_id(clean_hash_id)? {
            return Ok(None);
        }

        let clean_anchors = rsi::clean_clue_anchors(anchors);

        let seq = CLUE_SEQ.fetch_add(1, Ordering::SeqCst);
        let id = format!("clue-{source}-{}-{seq}", Local::now().timestamp_millis());
        let now = now_str();
        let effective_occurred = occurred_at
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&now);
        let anchors_json =
            serde_json::to_string(&clean_anchors).map_err(|e| format!("序列化线索锚点失败: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', NULL, ?11, ?12)",
                params![
                    id,
                    source,
                    if clean_hash_id.is_empty() {
                        None
                    } else {
                        Some(clean_hash_id)
                    },
                    project_path,
                    clean_project,
                    signal_kind,
                    clean_title,
                    clean_summary,
                    anchors_json,
                    clean_snippet,
                    now,
                    effective_occurred
                ],
            )
            .map_err(|e| format!("写入记忆采集线索失败: {e}"))?;

        if clean_project != "通用" {
            if let Some(pp) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
                self.record_git_identity_for_path(clean_project, pp, false);
            }
        }

        Ok(Some(self.get_clue(&id)?))
    }

    pub fn retire_superseded_pending_memory_clues(
        &self,
        source: &str,
        prev_thread_id: &str,
        title: &str,
        updated_title: &str,
    ) -> Result<usize, String> {
        let clean_source = source.trim();
        let clean_prev_tid = prev_thread_id.trim();
        let clean_title = truncate_chars(title.trim(), 80);
        let clean_updated_title = truncate_chars(updated_title.trim(), 80);
        if clean_source.is_empty() {
            return Ok(0);
        }
        let affected = if !clean_prev_tid.is_empty() {
            self.conn
                .execute(
                    "UPDATE clues
                     SET status = 'dismissed',
                         triage_status = 'dismissed',
                         triage_priority = 0,
                         triage_reason = '已被同章节最新记忆更新覆盖'
                     WHERE source = ?1
                       AND status = 'pending'
                       AND canonical_thread_id = ?2",
                    params![clean_source, clean_prev_tid],
                )
                .map_err(|e| format!("覆盖旧记忆线索失败: {e}"))?
        } else if !clean_title.is_empty() || !clean_updated_title.is_empty() {
            self.conn
                .execute(
                    "UPDATE clues
                     SET status = 'dismissed',
                         triage_status = 'dismissed',
                         triage_priority = 0,
                         triage_reason = '已被同章节最新记忆更新覆盖'
                     WHERE source = ?1
                       AND status = 'pending'
                       AND (title = ?2 OR title = ?3)",
                    params![clean_source, clean_title, clean_updated_title],
                )
                .map_err(|e| format!("按标题覆盖旧记忆线索失败: {e}"))?
        } else {
            0
        };
        Ok(affected)
    }

    pub fn has_clue_with_canonical_thread_id(
        &self,
        canonical_thread_id: &str,
    ) -> Result<bool, String> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM clues WHERE canonical_thread_id = ?1",
                params![canonical_thread_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("查询线索哈希去重失败: {e}"))?;
        Ok(count > 0)
    }

    pub fn count_clues_by_source(&self) -> Result<HashMap<String, usize>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT source, COUNT(*) FROM clues GROUP BY source")
            .map_err(|e| format!("统计各源线索数量失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| format!("映射各源线索统计失败: {e}"))?;
        let mut map = HashMap::new();
        for row in rows {
            let (src, cnt) = row.map_err(|e| format!("读取各源线索统计失败: {e}"))?;
            map.insert(src, cnt.max(0) as usize);
        }
        Ok(map)
    }

    pub fn get_disabled_ingest_sources(&self) -> Result<HashSet<String>, String> {
        let raw = self.get_setting("ingest_disabled_sources", "[]")?;
        let parsed: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        Ok(parsed
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect())
    }

    pub fn set_ingest_source_enabled(
        &self,
        source_id: &str,
        enabled: bool,
    ) -> Result<HashSet<String>, String> {
        let normalized = source_id.trim().to_ascii_lowercase();
        if !collector::is_known_ingest_source(&normalized) {
            return Err(format!("未知的输入采集源: {source_id}"));
        }
        let mut disabled = self.get_disabled_ingest_sources()?;
        if enabled {
            disabled.remove(&normalized);
        } else {
            disabled.insert(normalized);
        }
        let mut sorted: Vec<String> = disabled.iter().cloned().collect();
        sorted.sort();
        let json_str = serde_json::to_string(&sorted)
            .map_err(|e| format!("序列化输入采集源开关失败: {e}"))?;
        self.set_setting("ingest_disabled_sources", &json_str)?;
        Ok(disabled)
    }

    pub fn get_last_ingest_scanned_at(&self) -> Result<String, String> {
        self.get_setting("last_ingest_scanned_at", "")
    }

    pub fn set_last_ingest_scanned_at(&self, ts: &str) -> Result<(), String> {
        self.set_setting("last_ingest_scanned_at", ts)
    }

    pub fn get_ingest_state(&self) -> Result<IngestState, String> {
        collector::build_ingest_state(self, &CollectorRoots::from_env())
    }

    pub fn toggle_ingest_source(
        &self,
        source_id: &str,
        enabled: bool,
    ) -> Result<IngestState, String> {
        collector::toggle_ingest_source_with_roots(
            self,
            &CollectorRoots::from_env(),
            source_id,
            enabled,
        )
    }

    pub fn get_clue(&self, clue_id: &str) -> Result<Clue, String> {
        self.conn
            .query_row(
                "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                        title, summary, anchors_json, snippet, status, proposal_id, created_at,
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                        COALESCE(occurred_at, '')
                 FROM clues WHERE id = ?1",
                params![clue_id],
                Self::parse_clue_row,
            )
            .optional()
            .map_err(|e| format!("查询线索失败: {e}"))?
            .ok_or_else(|| format!("未找到对应线索: {clue_id}"))
    }

    pub fn list_clues(&self, status: Option<&str>) -> Result<Vec<Clue>, String> {
        let status_filter = status
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");

        let mut list = Vec::new();
        if let Some(st) = status_filter {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                            title, summary, anchors_json, snippet, status, proposal_id, created_at,
                            triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                            COALESCE(occurred_at, '')
                     FROM clues
                     WHERE status = ?1
                     ORDER BY triage_priority DESC, rowid DESC",
                )
                .map_err(|e| format!("查询线索列表失败: {e}"))?;
            let rows = stmt
                .query_map(params![st], Self::parse_clue_row)
                .map_err(|e| format!("映射线索列表失败: {e}"))?;
            for r in rows {
                list.push(r.map_err(|e| format!("读取线索失败: {e}"))?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                            title, summary, anchors_json, snippet, status, proposal_id, created_at,
                            triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                            COALESCE(occurred_at, '')
                     FROM clues
                     ORDER BY CASE status WHEN 'pending' THEN 0 WHEN 'curated' THEN 1 ELSE 2 END, triage_priority DESC, rowid DESC",
                )
                .map_err(|e| format!("查询全部线索列表失败: {e}"))?;
            let rows = stmt
                .query_map([], Self::parse_clue_row)
                .map_err(|e| format!("映射全部线索列表失败: {e}"))?;
            for r in rows {
                list.push(r.map_err(|e| format!("读取线索失败: {e}"))?);
            }
        }
        Ok(list)
    }

    pub fn apply_clue_triage(
        &self,
        clue_id: &str,
        keep: bool,
        priority: u8,
        reason: &str,
    ) -> Result<bool, String> {
        self.apply_clue_triage_with_relations(clue_id, keep, priority, reason, "", "")
    }

    pub fn apply_clue_triage_with_relations(
        &self,
        clue_id: &str,
        keep: bool,
        priority: u8,
        reason: &str,
        related_note_id: &str,
        related_skill_slug: &str,
    ) -> Result<bool, String> {
        let clean_reason = truncate_chars(reason.trim(), 120);
        let clean_note_id = truncate_chars(related_note_id.trim(), 80);
        let clean_skill_slug = truncate_chars(related_skill_slug.trim(), 80);
        let affected = if keep {
            let prio = priority.clamp(1, 5) as i64;
            self.conn
                .execute(
                    "UPDATE clues
                     SET triage_status = 'keep',
                         triage_priority = ?1,
                         triage_reason = ?2,
                         related_note_id = ?3,
                         related_skill_slug = ?4
                     WHERE id = ?5 AND status = 'pending'",
                    params![prio, clean_reason, clean_note_id, clean_skill_slug, clue_id],
                )
                .map_err(|e| format!("标记线索初筛保留失败: {e}"))?
        } else {
            self.conn
                .execute(
                    "UPDATE clues
                     SET status = 'dismissed',
                         triage_status = 'dismissed',
                         triage_priority = 0,
                         triage_reason = ?1,
                         related_note_id = ?2,
                         related_skill_slug = ?3
                     WHERE id = ?4 AND status = 'pending'",
                    params![clean_reason, clean_note_id, clean_skill_slug, clue_id],
                )
                .map_err(|e| format!("标记线索初筛归档失败: {e}"))?
        };
        Ok(affected > 0)
    }

    pub fn restore_clue(&self, clue_id: &str) -> Result<Clue, String> {
        let affected = self
            .conn
            .execute(
                "UPDATE clues
                 SET status = 'pending', triage_status = 'keep', triage_priority = CASE WHEN triage_priority > 0 THEN triage_priority ELSE 4 END
                 WHERE id = ?1 AND status = 'dismissed'",
                params![clue_id],
            )
            .map_err(|e| format!("恢复已忽略线索失败: {e}"))?;
        if affected == 0 {
            return Err(format!("未找到可恢复的已忽略线索: {clue_id}"));
        }
        self.get_clue(clue_id)
    }

    pub fn get_clues_by_ids(&self, clue_ids: &[String]) -> Result<Vec<Clue>, String> {
        let mut out = Vec::new();
        for id in clue_ids {
            if let Ok(clue) = self.get_clue(id) {
                out.push(clue);
            }
        }
        Ok(out)
    }

    pub fn dismiss_clue(&self, clue_id: &str) -> Result<(), String> {
        let affected = self
            .conn
            .execute(
                "UPDATE clues SET status = 'dismissed' WHERE id = ?1",
                params![clue_id],
            )
            .map_err(|e| format!("忽略线索失败: {e}"))?;
        if affected == 0 {
            return Err(format!("未找到对应线索: {clue_id}"));
        }
        Ok(())
    }

    /// 用户在界面上手动忽略线索：除标记状态外，额外记录忽略偏好供总编反哺
    pub fn dismiss_clue_by_user(&self, clue_id: &str) -> Result<(), String> {
        let meta: Option<(String, String, String, String)> = self
            .conn
            .query_row(
                "SELECT project, signal_kind, title, summary FROM clues WHERE id = ?1",
                params![clue_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(|e| format!("查询线索失败: {e}"))?;
        self.dismiss_clue(clue_id)?;
        if let Some((project, signal_kind, title, summary)) = meta {
            let _ = self.record_dismissal_feedback(
                &project,
                &format!("线索·{signal_kind}"),
                &title,
                &summary,
            );
        }
        Ok(())
    }

    pub(super) fn record_dismissal_feedback(
        &self,
        project: &str,
        kind: &str,
        title: &str,
        summary: &str,
    ) -> Result<(), String> {
        let clean_project = project.trim();
        let clean_kind = kind.trim();
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Ok(());
        }
        let already_exists = self
            .conn
            .query_row(
                "SELECT 1 FROM dismissal_feedback WHERE project = ?1 AND kind = ?2 AND title = ?3 LIMIT 1",
                params![clean_project, clean_kind, clean_title],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| format!("查询忽略偏好失败: {e}"))?
            .is_some();
        if already_exists {
            return Ok(());
        }
        let short_summary: String = summary.trim().chars().take(160).collect();
        self.conn
            .execute(
                "INSERT INTO dismissal_feedback (project, kind, title, summary, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![clean_project, clean_kind, clean_title, short_summary, now_str()],
            )
            .map_err(|e| format!("记录忽略偏好失败: {e}"))?;
        Ok(())
    }

    fn dedup_clean_note_ids(ids: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for nid in ids {
            let t = nid.trim();
            if !t.is_empty() && seen.insert(t.to_string()) {
                out.push(t.to_string());
            }
        }
        out
    }

    pub fn record_clue_session_contacts(
        &self,
        clue_id: &str,
        contacts: &SessionNoteContacts,
    ) -> Result<(), String> {
        let clean_cid = clue_id.trim();
        if clean_cid.is_empty() {
            return Ok(());
        }
        let pinned_ids = Self::dedup_clean_note_ids(&contacts.pinned_ids);
        let read_ids = Self::dedup_clean_note_ids(&contacts.read_ids);
        let active_set: HashSet<&str> = pinned_ids
            .iter()
            .chain(read_ids.iter())
            .map(|s| s.as_str())
            .collect();
        let exposed_unread_ids: Vec<String> = Self::dedup_clean_note_ids(&contacts.exposed_unread_ids)
            .into_iter()
            .filter(|id| !active_set.contains(id.as_str()))
            .collect();

        if pinned_ids.is_empty() && read_ids.is_empty() && exposed_unread_ids.is_empty() {
            return Ok(());
        }
        let pinned_json = serde_json::to_string(&pinned_ids)
            .map_err(|e| format!("序列化会话置顶笔记账本失败: {e}"))?;
        let exposed_json = serde_json::to_string(&exposed_unread_ids)
            .map_err(|e| format!("序列化会话曝光未读笔记账本失败: {e}"))?;
        let read_json = serde_json::to_string(&read_ids)
            .map_err(|e| format!("序列化会话点阅笔记账本失败: {e}"))?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO clue_session_notes (
                    clue_id, note_ids_json, exposed_note_ids_json, read_note_ids_json
                 ) VALUES (?1, ?2, ?3, ?4)",
                params![clean_cid, pinned_json, exposed_json, read_json],
            )
            .map_err(|e| format!("写入线索三级因果账本失败: {e}"))?;
        Ok(())
    }

    pub fn record_clue_injected_notes(&self, clue_id: &str, note_ids: &[String]) -> Result<(), String> {
        let clean_ids = Self::dedup_clean_note_ids(note_ids);
        if clean_ids.is_empty() {
            return Ok(());
        }
        self.record_clue_session_contacts(
            clue_id,
            &SessionNoteContacts {
                pinned_ids: clean_ids,
                read_ids: Vec::new(),
                exposed_unread_ids: Vec::new(),
            },
        )
    }

    pub fn load_all_clue_session_contacts(&self) -> HashMap<String, SessionNoteContacts> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT clue_id, note_ids_json,
                    COALESCE(exposed_note_ids_json, '[]'),
                    COALESCE(read_note_ids_json, '[]')
             FROM clue_session_notes",
        ) else {
            return HashMap::new();
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        }) else {
            return HashMap::new();
        };
        let mut map = HashMap::new();
        for (cid, raw_pinned, raw_exposed, raw_read) in rows.flatten() {
            let pinned_ids = Self::dedup_clean_note_ids(
                &serde_json::from_str::<Vec<String>>(&raw_pinned).unwrap_or_default(),
            );
            let read_ids = Self::dedup_clean_note_ids(
                &serde_json::from_str::<Vec<String>>(&raw_read).unwrap_or_default(),
            );
            let active_set: HashSet<&str> = pinned_ids
                .iter()
                .chain(read_ids.iter())
                .map(|s| s.as_str())
                .collect();
            let exposed_unread_ids: Vec<String> = Self::dedup_clean_note_ids(
                &serde_json::from_str::<Vec<String>>(&raw_exposed).unwrap_or_default(),
            )
            .into_iter()
            .filter(|id| !active_set.contains(id.as_str()))
            .collect();
            if !pinned_ids.is_empty() || !read_ids.is_empty() || !exposed_unread_ids.is_empty() {
                map.insert(
                    cid,
                    SessionNoteContacts {
                        pinned_ids,
                        read_ids,
                        exposed_unread_ids,
                    },
                );
            }
        }
        map
    }

    pub fn list_dismissal_feedback(&self, limit: usize) -> Result<Vec<DismissalFeedbackItem>, String> {
        let capped = limit.clamp(1, 200) as i64;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, kind, title, summary, created_at
                 FROM dismissal_feedback ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| format!("准备忽略偏好查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![capped], |row| {
                Ok(DismissalFeedbackItem {
                    id: row.get(0)?,
                    project: row.get(1)?,
                    kind: row.get(2)?,
                    title: row.get(3)?,
                    summary: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(|e| format!("查询忽略偏好失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("读取忽略偏好失败: {e}"))?);
        }
        Ok(out)
    }

    /// 一次性幂等清理历史 `tspace-quota-*` 探针写入 `note_session_usage` 的脏记录，
    /// 并准确回扣 `notes.exposed_count`（绝不改动 `hit_count`）。
    pub fn purge_ephemeral_probe_usage(&self) -> Result<u32, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rowid, note_id, event_kind
                 FROM note_session_usage
                 WHERE LOWER(REPLACE(cwd, '\\', '/')) LIKE '%tspace-quota-%'",
            )
            .map_err(|e| format!("查询历史探针曝光记录失败: {e}"))?;
        let dirty_rows: Vec<(i64, String, String)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("读取历史探针曝光记录失败: {e}"))?
            .flatten()
            .collect();
        drop(stmt);

        if dirty_rows.is_empty() {
            return Ok(0);
        }

        let mut expose_deltas: HashMap<String, i64> = HashMap::new();
        for (_, note_id, event_kind) in &dirty_rows {
            if event_kind == "expose" {
                *expose_deltas.entry(note_id.clone()).or_insert(0) += 1;
            }
        }

        self.conn
            .execute_batch("SAVEPOINT purge_ephemeral_probe;")
            .map_err(|e| format!("开启探针自净事务失败: {e}"))?;

        let cleanup_res: Result<(), String> = (|| {
            for (note_id, delta) in &expose_deltas {
                self.conn
                    .execute(
                        "UPDATE notes SET exposed_count = MAX(0, exposed_count - ?2) WHERE id = ?1",
                        params![note_id, *delta],
                    )
                    .map_err(|e| format!("回扣探针虚刷曝光失败: {e}"))?;
            }
            for (rowid, _, _) in &dirty_rows {
                self.conn
                    .execute(
                        "DELETE FROM note_session_usage WHERE rowid = ?1",
                        params![*rowid],
                    )
                    .map_err(|e| format!("删除探针脏使用记录失败: {e}"))?;
            }
            Ok(())
        })();

        match cleanup_res {
            Ok(()) => {
                self.conn
                    .execute_batch("RELEASE SAVEPOINT purge_ephemeral_probe;")
                    .map_err(|e| format!("提交探针自净事务失败: {e}"))?;
                Ok(dirty_rows.len() as u32)
            }
            Err(err) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO SAVEPOINT purge_ephemeral_probe; RELEASE SAVEPOINT purge_ephemeral_probe;");
                Err(err)
            }
        }
    }

    fn trim_note_session_usage_if_needed(&self) -> Result<(), String> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM note_session_usage", [], |r| r.get(0))
            .unwrap_or(0);
        if total > NOTE_SESSION_USAGE_MAX_ROWS {
            let excess = total - NOTE_SESSION_USAGE_MAX_ROWS;
            self.conn
                .execute(
                    "DELETE FROM note_session_usage
                     WHERE rowid IN (
                         SELECT rowid FROM note_session_usage ORDER BY rowid ASC LIMIT ?1
                     )",
                    params![excess],
                )
                .map_err(|e| format!("清理历史会话使用记录失败: {e}"))?;
        }
        Ok(())
    }

    fn next_synthetic_session_id(prefix: &str) -> String {
        let seq = SESSION_USAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = Local::now().timestamp_nanos_opt().unwrap_or(0);
        format!("{prefix}-{}-{nanos}-{seq}", std::process::id())
    }

    /// 记录会话开场置顶常驻笔记（不累加 hit_count / exposed_count，仅用于会话关联上下文）
    pub fn record_session_note_pinned(
        &self,
        session_id: &str,
        cwd: &str,
        note_ids: &[String],
    ) -> Result<u32, String> {
        let clean_sid = session_id.trim();
        if clean_sid.is_empty() || note_ids.is_empty() || is_ephemeral_or_internal_cwd(cwd) {
            return Ok(0);
        }
        let clean_cwd = normalize_dir_path(cwd);
        let now = now_str();
        let mut inserted = 0u32;
        let mut seen = HashSet::new();
        for raw in note_ids {
            let id = raw.trim();
            if id.is_empty() || !seen.insert(id) {
                continue;
            }
            let affected = self
                .conn
                .execute(
                    "INSERT OR IGNORE INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'pinned', ?3, ?4)",
                    params![clean_sid, id, clean_cwd, now],
                )
                .map_err(|e| format!("记录置顶常驻会话关联失败: {e}"))?;
            inserted += affected as u32;
        }
        if inserted > 0 {
            self.trim_note_session_usage_if_needed()?;
        }
        Ok(inserted)
    }

    /// 按会话去重记录笔记在开局「按需查阅目录」中的曝光次数（仅未置顶笔记累计）
    pub fn record_session_note_exposures(
        &self,
        session_id: &str,
        cwd: &str,
        note_ids: &[String],
    ) -> Result<u32, String> {
        let clean_sid = session_id.trim();
        if clean_sid.is_empty() || note_ids.is_empty() || is_ephemeral_or_internal_cwd(cwd) {
            return Ok(0);
        }
        let clean_cwd = normalize_dir_path(cwd);
        let now = now_str();
        let mut updated = 0u32;
        let mut inserted_any = false;
        let mut seen = HashSet::new();
        for raw in note_ids {
            let id = raw.trim();
            if id.is_empty() || !seen.insert(id) {
                continue;
            }
            let can_track_exposure = self
                .conn
                .query_row(
                    "SELECT pinned, COALESCE(NULLIF(status, ''), 'active') FROM notes WHERE id = ?1",
                    params![id],
                    |r| {
                        let unpinned = r.get::<_, i64>(0)? == 0;
                        let status = super::normalize_note_status(&r.get::<_, String>(1)?);
                        Ok(unpinned && status != "dormant")
                    },
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if !can_track_exposure {
                continue;
            }
            let inserted = self
                .conn
                .execute(
                    "INSERT OR IGNORE INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'expose', ?3, ?4)",
                    params![clean_sid, id, clean_cwd, now],
                )
                .map_err(|e| format!("记录会话目录曝光失败: {e}"))?;
            if inserted == 1 {
                inserted_any = true;
                let affected = self
                    .conn
                    .execute(
                        "UPDATE notes
                         SET exposed_count = exposed_count + 1
                         WHERE id = ?1
                           AND pinned = 0
                           AND COALESCE(NULLIF(status, ''), 'active') = 'active'",
                        params![id],
                    )
                    .map_err(|e| format!("记录笔记曝光失败: {e}"))?;
                updated += affected as u32;
            }
        }
        if inserted_any {
            self.trim_note_session_usage_if_needed()?;
        }
        Ok(updated)
    }

    /// 按会话去重记录模型实际点阅全文（sevo_read）：同一会话多次读取只记 1 次 hit_count
    pub fn record_session_note_read(
        &self,
        session_id: &str,
        cwd: &str,
        note_id: &str,
    ) -> Result<bool, String> {
        let clean_sid = session_id.trim();
        let clean_id = note_id.trim();
        if clean_sid.is_empty() || clean_id.is_empty() || is_ephemeral_or_internal_cwd(cwd) {
            return Ok(false);
        }
        let existing_status = self
            .conn
            .query_row(
                "SELECT COALESCE(NULLIF(status, ''), 'active') FROM notes WHERE id = ?1",
                params![clean_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .unwrap_or(None);
        let Some(raw_status) = existing_status else {
            return Ok(false);
        };
        let is_dormant = super::normalize_note_status(&raw_status) == "dormant";
        let clean_cwd = normalize_dir_path(cwd);
        let now = now_str();
        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                 VALUES (?1, ?2, 'read', ?3, ?4)",
                params![clean_sid, clean_id, clean_cwd, now],
            )
            .map_err(|e| format!("记录会话点阅失败: {e}"))?;
        if inserted == 1 {
            let affected = if is_dormant {
                self.conn
                    .execute(
                        "UPDATE notes
                         SET hit_count = hit_count + 1,
                             last_hit_at = ?2,
                             status = 'active',
                             exposed_count = 0,
                             version = COALESCE(version, 1) + 1,
                             updated_at = ?2
                         WHERE id = ?1",
                        params![clean_id, now],
                    )
                    .map_err(|e| format!("唤醒并记录笔记命中失败: {e}"))?
            } else {
                self.conn
                    .execute(
                        "UPDATE notes SET hit_count = hit_count + 1, last_hit_at = ?2 WHERE id = ?1",
                        params![clean_id, now],
                    )
                    .map_err(|e| format!("记录笔记命中失败: {e}"))?
            };
            self.trim_note_session_usage_if_needed()?;
            return Ok(affected > 0);
        }
        if is_dormant {
            let _ = self.conn.execute(
                "UPDATE notes
                 SET status = 'active',
                     exposed_count = 0,
                     version = COALESCE(version, 1) + 1,
                     updated_at = ?2
                 WHERE id = ?1",
                params![clean_id, now],
            );
        }
        Ok(false)
    }

    fn find_claimable_mcp_usage_rowid(
        &self,
        note_id: &str,
        event_kind: &str,
        target_cwd_norm: &str,
        occurred_at_ms: Option<i64>,
    ) -> Option<i64> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rowid, cwd, created_at
                 FROM note_session_usage
                 WHERE session_id LIKE 'mcp-%'
                   AND note_id = ?1
                   AND event_kind = ?2
                 ORDER BY rowid DESC",
            )
            .ok()?;
        let rows = stmt
            .query_map(params![note_id, event_kind], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .ok()?;

        let now_ms = Local::now().timestamp_millis();
        let target_ms = occurred_at_ms.filter(|&m| m > 0).unwrap_or(now_ms);
        let mut best: Option<(i64, i64)> = None; // (time_diff_ms, rowid)

        for (rowid, row_cwd, created_at) in rows.flatten() {
            let row_cwd_norm = normalize_path_for_compare(&row_cwd);
            let cwd_matches = target_cwd_norm.is_empty()
                || row_cwd_norm.is_empty()
                || row_cwd_norm == target_cwd_norm;
            if !cwd_matches {
                continue;
            }
            let Some(dt) = parse_local_datetime(&created_at) else {
                continue;
            };
            let row_ms = dt.timestamp_millis();
            let diff = (row_ms - target_ms).abs();
            if diff > MCP_CLAIM_WINDOW_MS {
                continue;
            }
            let replace = match best {
                None => true,
                Some((best_diff, best_rowid)) => {
                    diff < best_diff || (diff == best_diff && rowid > best_rowid)
                }
            };
            if replace {
                best = Some((diff, rowid));
            }
        }
        best.map(|(_, rowid)| rowid)
    }

    fn resolve_note_id_from_file_path(
        raw_path: &str,
        data_dir_low: &str,
        abs_map: &HashMap<String, String>,
        rel_map: &HashMap<String, String>,
    ) -> Option<String> {
        let norm_low = normalize_dir_path(raw_path).to_ascii_lowercase();
        if norm_low.is_empty() || !norm_low.ends_with(".md") {
            return None;
        }
        if let Some(id) = abs_map.get(&norm_low) {
            return Some(id.clone());
        }
        if !data_dir_low.is_empty() {
            if let Some(rest) = norm_low.strip_prefix(&format!("{data_dir_low}/")) {
                if let Some(id) = rel_map.get(rest) {
                    return Some(id.clone());
                }
            }
        }
        if let Some(pos) = norm_low.rfind("/.sevo/") {
            let rel = &norm_low[pos + "/.sevo/".len()..];
            if let Some(id) = rel_map.get(rel) {
                return Some(id.clone());
            }
        }
        if let Some(rel) = norm_low
            .strip_prefix("~/.sevo/")
            .or_else(|| norm_low.strip_prefix(".sevo/"))
        {
            if let Some(id) = rel_map.get(rel) {
                return Some(id.clone());
            }
        }
        None
    }

    /// 离线回补与实时 `mcp-*` 记录原地认领（核心不变量：绝不重复增加 `hit_count` / `exposed_count`）。
    pub fn reconcile_session_note_evidence(
        &self,
        session_id: &str,
        cwd: &str,
        evidence: &SessionNoteEvidenceInput,
        occurred_at_ms: Option<i64>,
    ) -> Result<ReconcileEvidenceStat, String> {
        let clean_sid = session_id.trim();
        if clean_sid.is_empty() || is_ephemeral_or_internal_cwd(cwd) {
            return Ok(ReconcileEvidenceStat::default());
        }
        if evidence.exposed_via_mcp_ids.is_empty()
            && evidence.read_via_mcp_ids.is_empty()
            && evidence.read_file_paths.is_empty()
        {
            return Ok(ReconcileEvidenceStat::default());
        }

        let clean_cwd = normalize_dir_path(cwd);
        let cwd_norm = normalize_path_for_compare(&clean_cwd);
        let mut stat = ReconcileEvidenceStat::default();

        // A. read_via_mcp_ids：来自日志里已成功的 sevo_read 调用
        let mut seen_reads: HashSet<String> = HashSet::new();
        for raw in &evidence.read_via_mcp_ids {
            let note_id = raw.trim();
            if note_id.is_empty() || !seen_reads.insert(note_id.to_string()) {
                continue;
            }
            let exists = self
                .conn
                .query_row("SELECT 1 FROM notes WHERE id = ?1", params![note_id], |_| Ok(true))
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if !exists {
                continue;
            }
            let already_recorded = self
                .conn
                .query_row(
                    "SELECT 1 FROM note_session_usage
                     WHERE session_id = ?1 AND note_id = ?2 AND event_kind = 'read'",
                    params![clean_sid, note_id],
                    |_| Ok(true),
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if already_recorded {
                continue;
            }

            if let Some(rowid) =
                self.find_claimable_mcp_usage_rowid(note_id, "read", &cwd_norm, occurred_at_ms)
            {
                let updated = self
                    .conn
                    .execute(
                        "UPDATE note_session_usage
                         SET session_id = ?1,
                             cwd = CASE WHEN TRIM(?2) != '' THEN ?2 ELSE cwd END
                         WHERE rowid = ?3",
                        params![clean_sid, clean_cwd, rowid],
                    )
                    .map_err(|e| format!("原地认领 MCP 点阅记录失败: {e}"))?;
                if updated > 0 {
                    stat.claimed_mcp_reads += 1;
                }
            } else if self.record_session_note_read(clean_sid, &clean_cwd, note_id)? {
                stat.backfilled_reads += 1;
            }
        }

        // B. read_file_paths：来自日志里直接 Read/read_file/view_file 读取本地 .md 笔记
        if !evidence.read_file_paths.is_empty() {
            let data_dir_low =
                normalize_dir_path(&self.data_dir.to_string_lossy()).to_ascii_lowercase();
            let mut abs_map: HashMap<String, String> = HashMap::new();
            let mut rel_map: HashMap<String, String> = HashMap::new();
            if let Ok(mut stmt) = self.conn.prepare("SELECT id, file_path FROM notes") {
                if let Ok(rows) = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                }) {
                    for (nid, fp) in rows.flatten() {
                        let norm_fp = normalize_dir_path(&fp).to_ascii_lowercase();
                        if norm_fp.is_empty() {
                            continue;
                        }
                        if !data_dir_low.is_empty() {
                            if let Some(rel) = norm_fp.strip_prefix(&format!("{data_dir_low}/")) {
                                rel_map.entry(rel.to_string()).or_insert_with(|| nid.clone());
                            }
                        }
                        if let Some(pos) = norm_fp.rfind("/.sevo/") {
                            let rel = &norm_fp[pos + "/.sevo/".len()..];
                            rel_map.entry(rel.to_string()).or_insert_with(|| nid.clone());
                        }
                        abs_map.insert(norm_fp, nid);
                    }
                }
            }

            let mut seen_path_ids: HashSet<String> = HashSet::new();
            for raw_path in &evidence.read_file_paths {
                if let Some(note_id) = Self::resolve_note_id_from_file_path(
                    raw_path,
                    &data_dir_low,
                    &abs_map,
                    &rel_map,
                ) {
                    if !seen_path_ids.insert(note_id.clone()) {
                        continue;
                    }
                    if self.record_session_note_read(clean_sid, &clean_cwd, &note_id)? {
                        stat.backfilled_reads += 1;
                    }
                }
            }
        }

        // C. exposed_via_mcp_ids：来自日志里已成功的 sevo_bootstrap / sevo_recall 输出的非置顶笔记
        let mut seen_exposes: HashSet<String> = HashSet::new();
        for raw in &evidence.exposed_via_mcp_ids {
            let note_id = raw.trim();
            if note_id.is_empty() || !seen_exposes.insert(note_id.to_string()) {
                continue;
            }
            let is_unpinned = self
                .conn
                .query_row(
                    "SELECT pinned FROM notes WHERE id = ?1",
                    params![note_id],
                    |r| Ok(r.get::<_, i64>(0)? == 0),
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if !is_unpinned {
                continue;
            }
            let already_recorded = self
                .conn
                .query_row(
                    "SELECT 1 FROM note_session_usage
                     WHERE session_id = ?1 AND note_id = ?2 AND event_kind = 'expose'",
                    params![clean_sid, note_id],
                    |_| Ok(true),
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if already_recorded {
                continue;
            }

            if let Some(rowid) =
                self.find_claimable_mcp_usage_rowid(note_id, "expose", &cwd_norm, occurred_at_ms)
            {
                let updated = self
                    .conn
                    .execute(
                        "UPDATE note_session_usage
                         SET session_id = ?1,
                             cwd = CASE WHEN TRIM(?2) != '' THEN ?2 ELSE cwd END
                         WHERE rowid = ?3",
                        params![clean_sid, clean_cwd, rowid],
                    )
                    .map_err(|e| format!("原地认领 MCP 曝光记录失败: {e}"))?;
                if updated > 0 {
                    stat.claimed_mcp_exposures += 1;
                }
            } else {
                let added = self.record_session_note_exposures(
                    clean_sid,
                    &clean_cwd,
                    &[note_id.to_string()],
                )?;
                stat.backfilled_exposures += added;
            }
        }

        Ok(stat)
    }

    /// 查询某会话三级笔记接触状态（`pinned_ids` / `read_ids` / `exposed_unread_ids`）
    pub fn lookup_session_note_contacts(
        &self,
        session_hint: Option<&str>,
        cwd_hint: Option<&str>,
    ) -> SessionNoteContacts {
        let sid_opt = session_hint.map(str::trim).filter(|s| !s.is_empty());
        let cwd_norm_opt = cwd_hint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_path_for_compare)
            .filter(|s| !s.is_empty());

        #[derive(Default)]
        struct SessionContactAccum {
            pinned_ids: Vec<String>,
            pinned_seen: HashSet<String>,
            read_ids: Vec<String>,
            read_seen: HashSet<String>,
            raw_exposed: Vec<String>,
            exposed_seen: HashSet<String>,
            min_session_rowid: Option<i64>,
        }
        let mut accum = SessionContactAccum::default();

        let push_session_events =
            |acc: &mut SessionContactAccum, target_sid: &str, only_read: bool| {
                let Ok(mut stmt) = self.conn.prepare(
                    "SELECT rowid, note_id, event_kind FROM note_session_usage
                     WHERE session_id = ?1
                     ORDER BY rowid ASC",
                ) else {
                    return;
                };
                let Ok(rows) = stmt.query_map(params![target_sid], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                }) else {
                    return;
                };
                for (rowid, nid, kind) in rows.flatten() {
                    let t = nid.trim();
                    if t.is_empty() {
                        continue;
                    }
                    acc.min_session_rowid = Some(match acc.min_session_rowid {
                        Some(cur) => cur.min(rowid),
                        None => rowid,
                    });
                    match kind.as_str() {
                        "pinned" if !only_read => {
                            if acc.pinned_seen.insert(t.to_string()) {
                                acc.pinned_ids.push(t.to_string());
                            }
                        }
                        "read" => {
                            if acc.read_seen.insert(t.to_string()) {
                                acc.read_ids.push(t.to_string());
                            }
                        }
                        "expose" if !only_read => {
                            if acc.exposed_seen.insert(t.to_string()) {
                                acc.raw_exposed.push(t.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            };

        let find_latest_session_for_cwd = |target_cwd_norm: &str, extra_where: &str, min_rowid: i64| -> Option<String> {
            let sql = format!(
                "SELECT session_id, cwd FROM note_session_usage
                 WHERE TRIM(cwd) != '' AND rowid >= ?1 {extra_where}
                 ORDER BY rowid DESC"
            );
            let mut stmt = self.conn.prepare(&sql).ok()?;
            let rows = stmt
                .query_map(params![min_rowid], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .ok()?;
            for (sid, cwd_val) in rows.flatten() {
                if normalize_path_for_compare(&cwd_val) == target_cwd_norm {
                    return Some(sid);
                }
            }
            None
        };

        if let Some(sid) = sid_opt {
            push_session_events(&mut accum, sid, false);
            if let Some(ref cn) = cwd_norm_opt {
                if let Some(agent_cwd_sid) =
                    find_latest_session_for_cwd(cn, "AND session_id LIKE '%:%'", 0)
                {
                    if agent_cwd_sid != sid {
                        push_session_events(&mut accum, &agent_cwd_sid, false);
                    }
                }
                if accum.pinned_ids.is_empty() && accum.raw_exposed.is_empty() {
                    if let Some(start_sid) = find_latest_session_for_cwd(
                        cn,
                        "AND event_kind IN ('pinned', 'expose')",
                        0,
                    ) {
                        if start_sid != sid {
                            push_session_events(&mut accum, &start_sid, false);
                        }
                    }
                }
                if accum.read_ids.is_empty() && !sid.starts_with("mcp-") {
                    let min_id = accum.min_session_rowid.unwrap_or(0);
                    if let Some(mcp_read_sid) = find_latest_session_for_cwd(
                        cn,
                        "AND session_id LIKE 'mcp-%' AND event_kind = 'read'",
                        min_id,
                    ) {
                        push_session_events(&mut accum, &mcp_read_sid, true);
                    }
                }
            }
        } else if let Some(ref cn) = cwd_norm_opt {
            if let Some(latest_sid) = find_latest_session_for_cwd(cn, "", 0) {
                push_session_events(&mut accum, &latest_sid, false);
            }
            if accum.pinned_ids.is_empty() && accum.raw_exposed.is_empty() {
                if let Some(start_sid) = find_latest_session_for_cwd(
                    cn,
                    "AND event_kind IN ('pinned', 'expose')",
                    0,
                ) {
                    push_session_events(&mut accum, &start_sid, false);
                }
            }
            if accum.read_ids.is_empty() {
                let min_id = accum.min_session_rowid.unwrap_or(0);
                if let Some(mcp_read_sid) = find_latest_session_for_cwd(
                    cn,
                    "AND session_id LIKE 'mcp-%' AND event_kind = 'read'",
                    min_id,
                ) {
                    push_session_events(&mut accum, &mcp_read_sid, true);
                }
            }
        }

        let exposed_unread_ids = accum
            .raw_exposed
            .into_iter()
            .filter(|id| !accum.pinned_seen.contains(id) && !accum.read_seen.contains(id))
            .collect();

        SessionNoteContacts {
            pinned_ids: accum.pinned_ids,
            read_ids: accum.read_ids,
            exposed_unread_ids,
        }
    }

    /// 查询某会话活跃使用的笔记 ID（`pinned` + `read`），供兼容调用与 Hook 测试使用
    pub fn lookup_active_notes_for_session(
        &self,
        session_hint: Option<&str>,
        cwd_hint: Option<&str>,
    ) -> Vec<String> {
        let contacts = self.lookup_session_note_contacts(session_hint, cwd_hint);
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in contacts.pinned_ids.into_iter().chain(contacts.read_ids) {
            if seen.insert(id.clone()) {
                out.push(id);
            }
        }
        out
    }

    /// 记录笔记被 AI 实际点阅（sevo_read），每次调用生成唯一合成会话 ID（供单测及独立调用使用）
    pub fn record_note_hits(&self, note_ids: &[String]) -> Result<u32, String> {
        let sid = Self::next_synthetic_session_id("synthetic-hit");
        let mut updated = 0u32;
        for raw in note_ids {
            if self.record_session_note_read(&sid, "", raw)? {
                updated += 1;
            }
        }
        Ok(updated)
    }

    /// 记录笔记在真实开局「按需查阅目录」中的曝光次数（仅未置顶笔记累计，每次生成唯一合成会话 ID）
    pub fn record_note_exposures(&self, note_ids: &[String]) -> Result<u32, String> {
        let sid = Self::next_synthetic_session_id("synthetic-expose");
        self.record_session_note_exposures(&sid, "", note_ids)
    }


    /// 规范清洗存量待处理线索中的脏锚点（Markdown 链接/目录/正则噪音）与伪项目名（UUID/BotID/已删 Worktree/已同步仓库指纹）
    pub fn sanitize_existing_clues(&self) -> Result<SanitizeCluesResult, String> {
        let mappings = self.list_project_mapping_records().unwrap_or_default();
        let identities = self.list_project_identities().unwrap_or_default();
        let pending = self.list_clues(Some("pending"))?;
        let scanned_count = pending.len();
        let mut cleaned_anchors_count = 0usize;
        let mut reclassified_projects_count = 0usize;

        let mut updates: Vec<(String, String, String, bool, bool)> = Vec::new();
        for clue in pending {
            let cleaned_anchors = rsi::clean_clue_anchors(&clue.anchors);
            let anchors_changed = cleaned_anchors != clue.anchors;

            let raw_project_path = clue.project_path.as_deref().unwrap_or("");
            let remote_aligned = if !raw_project_path.trim().is_empty() {
                find_git_root(Path::new(raw_project_path))
                    .and_then(|root| match_git_remote_identity(&identities, &root))
                    .filter(|proj| !proj.eq_ignore_ascii_case(&clue.project))
            } else {
                None
            };
            let need_reclassify = clue_project_needs_reclassify(&clue) || remote_aligned.is_some();

            let mut next_project = clue.project.clone();
            if let Some(by_remote) = remote_aligned {
                next_project = by_remote;
            } else if need_reclassify {
                if let Some(repo) = rsi::extract_repo_from_worktree_path(raw_project_path) {
                    next_project = repo;
                } else if let Some(repo) = clue
                    .anchors
                    .iter()
                    .find_map(|raw| rsi::extract_repo_from_worktree_path(raw))
                {
                    next_project = repo;
                } else {
                    next_project = collector::classify_project_with_context(
                        &mappings,
                        &identities,
                        &clue.anchors,
                        if raw_project_path.trim().is_empty() {
                            None
                        } else {
                            Some(raw_project_path)
                        },
                    );
                }
                if rsi::is_ephemeral_or_bogus_project_name(&next_project)
                    || is_current_os_username(&next_project)
                {
                    next_project = "通用".to_string();
                }
            }

            let project_changed = next_project != clue.project;
            if anchors_changed || project_changed {
                let anchors_json = serde_json::to_string(&cleaned_anchors)
                    .map_err(|e| format!("序列化清洗后锚点失败: {e}"))?;
                updates.push((
                    clue.id,
                    next_project,
                    anchors_json,
                    anchors_changed,
                    project_changed,
                ));
            }
        }

        if !updates.is_empty() {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启线索清洗事务失败: {e}"))?;
            {
                let mut stmt = tx
                    .prepare("UPDATE clues SET project = ?1, anchors_json = ?2 WHERE id = ?3")
                    .map_err(|e| format!("准备线索清洗语句失败: {e}"))?;
                for (id, next_project, anchors_json, anchors_changed, project_changed) in updates {
                    stmt.execute(params![next_project, anchors_json, id])
                        .map_err(|e| format!("更新清洗后线索失败: {e}"))?;
                    if anchors_changed {
                        cleaned_anchors_count += 1;
                    }
                    if project_changed {
                        reclassified_projects_count += 1;
                    }
                }
            }
            tx.commit()
                .map_err(|e| format!("提交线索清洗事务失败: {e}"))?;
        }

        Ok(SanitizeCluesResult {
            scanned_count,
            cleaned_anchors_count,
            reclassified_projects_count,
        })
    }

    fn list_dismissed_rsi_pairs(&self) -> HashSet<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT pair_key FROM rsi_dismissed_pairs")
        else {
            return HashSet::new();
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return HashSet::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub fn list_dismissed_rsi_pairs_pub(&self) -> HashSet<String> {
        self.list_dismissed_rsi_pairs()
    }

    pub fn record_dismissed_rsi_pair(&self, pair_key: &str) -> Result<(), String> {
        let clean = pair_key.trim();
        if clean.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT OR REPLACE INTO rsi_dismissed_pairs (pair_key, created_at) VALUES (?1, ?2)",
                params![clean, now_str()],
            )
            .map_err(|e| format!("记录观察审计抑制对失败: {e}"))?;
        Ok(())
    }

    pub fn has_recurrence_diagnostic(&self, clue_id: &str, note_id: &str) -> bool {
        let cid = clue_id.trim();
        let nid = note_id.trim();
        if cid.is_empty() || nid.is_empty() {
            return false;
        }
        self.conn
            .query_row(
                "SELECT 1 FROM rsi_diagnostics
                 WHERE diag_kind = 'recurrence' AND related_clue_id = ?1 AND target_id = ?2
                 LIMIT 1",
                params![cid, nid],
                |_| Ok(()),
            )
            .optional()
            .unwrap_or(None)
            .is_some()
    }

    pub fn list_recent_dismissed_rsi_pairs(&self, limit: usize) -> Vec<String> {
        let capped = limit.clamp(1, 100) as i64;
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT pair_key FROM rsi_dismissed_pairs ORDER BY rowid DESC LIMIT ?1")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![capped], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub(super) fn clear_stale_anchor_dismissal(&self, note_id: &str) {
        let trimmed = note_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let pair_key = format!("stale_anchor:{}", trimmed.to_ascii_lowercase());
        let _ = self.conn.execute(
            "DELETE FROM rsi_dismissed_pairs WHERE pair_key = ?1",
            params![pair_key],
        );
    }

    pub fn has_auto_heal_fingerprint(&self, fp: &str) -> bool {
        let trimmed = fp.trim();
        if trimmed.is_empty() {
            return false;
        }
        let raw = self
            .get_setting("auto_self_heal_fingerprints_json", "[]")
            .unwrap_or_else(|_| "[]".to_string());
        let list: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        list.iter().any(|item| item == trimmed)
    }

    pub fn record_auto_heal_fingerprint(&self, fp: &str) {
        let trimmed = fp.trim();
        if trimmed.is_empty() {
            return;
        }
        let raw = self
            .get_setting("auto_self_heal_fingerprints_json", "[]")
            .unwrap_or_else(|_| "[]".to_string());
        let mut list: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        list.retain(|item| item != trimmed);
        list.push(trimmed.to_string());
        if list.len() > 800 {
            let excess = list.len() - 800;
            list.drain(0..excess);
        }
        if let Ok(json) = serde_json::to_string(&list) {
            let _ = self.set_setting("auto_self_heal_fingerprints_json", &json);
        }
    }

    pub fn clear_auto_heal_fingerprints_for_prefix(&self, prefix: &str) {
        let trimmed = prefix.trim();
        if trimmed.is_empty() {
            return;
        }
        let raw = self
            .get_setting("auto_self_heal_fingerprints_json", "[]")
            .unwrap_or_else(|_| "[]".to_string());
        let mut list: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        let before = list.len();
        list.retain(|item| !item.starts_with(trimmed));
        if list.len() != before {
            if let Ok(json) = serde_json::to_string(&list) {
                let _ = self.set_setting("auto_self_heal_fingerprints_json", &json);
            }
        }
    }

    pub(super) fn clear_note_auto_heal_fingerprints(&self, note_id: &str) {
        let trimmed = note_id.trim();
        if trimmed.is_empty() {
            return;
        }
        self.clear_auto_heal_fingerprints_for_prefix(&format!("stale:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("rec:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("dupsrc:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("compact:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("dupmerge:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("global_scope:{trimmed}:"));
        let needle = format!(":{trimmed}:");
        let raw = self
            .get_setting("auto_self_heal_fingerprints_json", "[]")
            .unwrap_or_else(|_| "[]".to_string());
        let mut list: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        let before = list.len();
        list.retain(|item| !(item.starts_with("dupmerge:") && item.contains(&needle)));
        if list.len() != before {
            if let Ok(json) = serde_json::to_string(&list) {
                let _ = self.set_setting("auto_self_heal_fingerprints_json", &json);
            }
        }
    }

    /// 持久化标记复发对照对为「判定无关」，不再在健康体检中重复提醒
    pub fn dismiss_rsi_recurrence(&self, clue_id: &str, target_id: &str) -> Result<(), String> {
        let clue_trimmed = clue_id.trim();
        let target_trimmed = target_id.trim();
        if clue_trimmed.is_empty() || target_trimmed.is_empty() {
            return Err("clue_id 与 target_id 均不能为空".to_string());
        }
        let target_lower = target_trimmed.to_ascii_lowercase();
        let pair_key = format!("{clue_trimmed}:{target_lower}");
        self.conn
            .execute(
                "INSERT OR REPLACE INTO rsi_dismissed_pairs (pair_key, created_at) VALUES (?1, ?2)",
                params![pair_key, now_str()],
            )
            .map_err(|e| format!("记录判定无关复发对失败: {e}"))?;

        self.conn
            .execute(
                "UPDATE clues SET related_note_id = '' WHERE id = ?1 AND related_note_id = ?2",
                params![clue_trimmed, target_trimmed],
            )
            .map_err(|e| format!("清理线索关联笔记失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE clues SET related_skill_slug = '' WHERE id = ?1 AND LOWER(related_skill_slug) = ?2",
                params![clue_trimmed, target_lower],
            )
            .map_err(|e| format!("清理线索关联 Skill 失败: {e}"))?;

        Ok(())
    }

    fn resolve_home_dir(&self) -> PathBuf {
        self.home_override
            .clone()
            .unwrap_or_else(crate::agent_hub::user_home_dir)
    }

    fn collect_pending_proposal_targets(&self) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
        let mut pending_note_ids: HashSet<String> = HashSet::new();
        let mut pending_skill_slugs: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT target_note_id, target_slug, COALESCE(target_type, 'note')
             FROM proposals
             WHERE status = 'pending'",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let (note_id, slug, target_type) = row;
                    if target_type == "skill" {
                        let clean = slug.trim().to_ascii_lowercase();
                        if !clean.is_empty() {
                            pending_skill_slugs.insert(clean);
                        }
                    } else {
                        let clean = note_id.trim();
                        if !clean.is_empty() {
                            pending_note_ids.insert(clean.to_string());
                        }
                    }
                }
            }
        }
        let mut pending_clue_ids: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT c.id
             FROM clues c
             JOIN proposals p ON p.id = c.proposal_id
             WHERE p.status = 'pending'",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                for cid in rows.flatten() {
                    let clean = cid.trim();
                    if !clean.is_empty() {
                        pending_clue_ids.insert(clean.to_string());
                    }
                }
            }
        }
        (pending_note_ids, pending_skill_slugs, pending_clue_ids)
    }

    pub fn list_recent_kept_non_pending_clues(
        &self,
        window_days: i64,
        limit: usize,
    ) -> Result<Vec<Clue>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let cutoff = (Local::now() - chrono::Duration::days(window_days.max(1)))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, canonical_thread_id, project_path, project, signal_kind,
                        title, summary, anchors_json, snippet, status, proposal_id, created_at,
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug,
                        COALESCE(occurred_at, '')
                 FROM clues
                 WHERE status IN ('curated', 'dismissed')
                   AND triage_status = 'keep'
                   AND COALESCE(NULLIF(TRIM(occurred_at), ''), created_at) >= ?1
                 ORDER BY COALESCE(NULLIF(TRIM(occurred_at), ''), created_at) DESC, rowid DESC
                 LIMIT ?2",
            )
            .map_err(|e| format!("查询近期已处理保留线索失败: {e}"))?;
        let rows = stmt
            .query_map(params![cutoff, limit as i64], Self::parse_clue_row)
            .map_err(|e| format!("映射近期已处理保留线索失败: {e}"))?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r.map_err(|e| format!("读取近期已处理保留线索失败: {e}"))?);
        }
        Ok(list)
    }

    pub fn get_proposal_target(&self, proposal_id: &str) -> Option<(String, String, String)> {
        let pid = proposal_id.trim();
        if pid.is_empty() {
            return None;
        }
        self.conn
            .query_row(
                "SELECT COALESCE(target_type, 'note'), COALESCE(target_note_id, ''), COALESCE(target_slug, '')
                 FROM proposals
                 WHERE id = ?1",
                params![pid],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .unwrap_or(None)
    }

    pub fn is_proposal_targeting_skill(&self, proposal_id: &str, slug: &str) -> bool {
        let target_slug = slug.trim();
        if target_slug.is_empty() {
            return false;
        }
        self.get_proposal_target(proposal_id)
            .map(|(target_type, _, p_slug)| {
                target_type == "skill" && p_slug.trim().eq_ignore_ascii_case(target_slug)
            })
            .unwrap_or(false)
    }

    fn load_auto_heal_fingerprint_set(&self) -> HashSet<String> {
        let raw = self
            .get_setting("auto_self_heal_fingerprints_json", "[]")
            .unwrap_or_else(|_| "[]".to_string());
        serde_json::from_str::<Vec<String>>(&raw)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    fn list_low_read_rescue_candidates_with_ctx(
        &self,
        pending_note_ids: &HashSet<String>,
        dismissed_pairs: &HashSet<String>,
        limit: usize,
    ) -> Result<Vec<RsiDormantNoteItem>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let auto_heal_fps = self.load_auto_heal_fingerprint_set();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, title, updated_at, exposed_count,
                        COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                        COALESCE(NULLIF(status, ''), 'active')
                 FROM notes
                 WHERE scope = 'personal'
                   AND pinned = 0
                   AND hit_count = 0
                   AND COALESCE(NULLIF(status, ''), 'active') = 'active'
                   AND COALESCE(NULLIF(lifecycle, ''), 'long_term') != 'preference'
                   AND exposed_count >= ?1
                 ORDER BY exposed_count DESC, updated_at ASC",
            )
            .map_err(|e| format!("查询待优化触发词候选失败: {e}"))?;
        let rows = stmt
            .query_map(params![LOW_READ_RESCUE_EXPOSURE_THRESHOLD], |row| {
                Ok(RsiDormantNoteItem {
                    note_id: row.get(0)?,
                    project: row.get(1)?,
                    title: row.get(2)?,
                    updated_at: row.get(3)?,
                    exposed_count: row.get(4)?,
                    lifecycle: super::normalize_note_lifecycle(&row.get::<_, String>(5).unwrap_or_default()),
                    status: super::normalize_note_status(&row.get::<_, String>(6).unwrap_or_default()),
                })
            })
            .map_err(|e| format!("映射待优化触发词候选失败: {e}"))?;
        let mut out = Vec::new();
        for item in rows.flatten() {
            let id_trimmed = item.note_id.trim();
            let id_lower = id_trimmed.to_ascii_lowercase();
            if pending_note_ids.contains(id_trimmed)
                || dismissed_pairs.contains(&format!("dormant:{id_lower}"))
                || dismissed_pairs.contains(&format!("low_read_rescue:{id_lower}"))
                || auto_heal_fps.contains(&format!("trigger_rescue:{id_trimmed}"))
            {
                continue;
            }
            out.push(item);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn list_low_read_rescue_candidates(
        &self,
        limit: usize,
    ) -> Result<Vec<RsiDormantNoteItem>, String> {
        let (pending_note_ids, _, _) = self.collect_pending_proposal_targets();
        let dismissed_pairs = self.list_dismissed_rsi_pairs();
        self.list_low_read_rescue_candidates_with_ctx(&pending_note_ids, &dismissed_pairs, limit)
    }

    fn list_pending_dormancy_candidates_with_ctx(
        &self,
        pending_note_ids: &HashSet<String>,
        dismissed_pairs: &HashSet<String>,
        limit: usize,
    ) -> Result<Vec<RsiDormantNoteItem>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, title, updated_at, exposed_count,
                        COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                        COALESCE(NULLIF(status, ''), 'active')
                 FROM notes
                 WHERE scope = 'personal'
                   AND pinned = 0
                   AND hit_count = 0
                   AND COALESCE(NULLIF(status, ''), 'active') = 'active'
                   AND COALESCE(NULLIF(lifecycle, ''), 'long_term') != 'preference'
                   AND exposed_count >= ?1
                 ORDER BY exposed_count DESC, updated_at ASC",
            )
            .map_err(|e| format!("查询待休眠笔记候选失败: {e}"))?;
        let rows = stmt
            .query_map(params![DORMANT_EXPOSURE_THRESHOLD], |row| {
                Ok(RsiDormantNoteItem {
                    note_id: row.get(0)?,
                    project: row.get(1)?,
                    title: row.get(2)?,
                    updated_at: row.get(3)?,
                    exposed_count: row.get(4)?,
                    lifecycle: super::normalize_note_lifecycle(&row.get::<_, String>(5).unwrap_or_default()),
                    status: super::normalize_note_status(&row.get::<_, String>(6).unwrap_or_default()),
                })
            })
            .map_err(|e| format!("映射待休眠笔记候选失败: {e}"))?;
        let mut out = Vec::new();
        for item in rows.flatten() {
            let id_trimmed = item.note_id.trim();
            let id_lower = id_trimmed.to_ascii_lowercase();
            if pending_note_ids.contains(id_trimmed)
                || dismissed_pairs.contains(&format!("dormant:{id_lower}"))
            {
                continue;
            }
            out.push(item);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn list_pending_dormancy_candidates(
        &self,
        limit: usize,
    ) -> Result<Vec<RsiDormantNoteItem>, String> {
        let (pending_note_ids, _, _) = self.collect_pending_proposal_targets();
        let dismissed_pairs = self.list_dismissed_rsi_pairs();
        self.list_pending_dormancy_candidates_with_ctx(&pending_note_ids, &dismissed_pairs, limit)
    }

    /// 显式刷新知识库健康与自进化持久化诊断表 `rsi_diagnostics`（仅检查确定性路径锚点、复发线索与 Skill 非漂移问题）
    pub fn refresh_rsi_diagnostics(&self) -> Result<RsiHealthReport, String> {
        let summaries = self.search_notes(None, Some("personal"), None)?;
        let note_meta: HashMap<String, &NoteSummary> = summaries
            .iter()
            .map(|n| (n.id.clone(), n))
            .collect();

        // 项目 → 已绑定且存在的本地目录
        let mut project_dirs: HashMap<String, Vec<String>> = HashMap::new();
        for group in self.list_project_mappings()? {
            let dirs: Vec<String> = group
                .paths
                .iter()
                .filter(|p| p.exists)
                .map(|p| p.dir_path.clone())
                .collect();
            if !dirs.is_empty() {
                project_dirs.insert(group.project, dirs);
            }
        }

        let dismissed_pairs = self.list_dismissed_rsi_pairs();

        // 统计每个项目关联的不同仓库指纹数，用于识别多仓归并项目
        let mut project_repo_identities: HashMap<String, HashSet<String>> = HashMap::new();
        for ident in self.list_project_identities().unwrap_or_default() {
            let proj = ident.project.trim();
            let repo_id = ident.repo_identity.trim();
            if !proj.is_empty() && !repo_id.is_empty() {
                project_repo_identities
                    .entry(proj.to_string())
                    .or_default()
                    .insert(repo_id.to_ascii_lowercase());
            }
        }

        struct DiagRow {
            diag_key: String,
            diag_kind: String,
            project: String,
            target_id: String,
            target_version: u32,
            related_clue_id: String,
            payload_json: String,
        }
        let mut rows_to_persist: Vec<DiagRow> = Vec::new();

        // 1. 仅检查确定性相对文件路径缺失（绝不把未经模型核实的反引号符号零命中塞入 UI 过时红字）
        let empty_identities: HashSet<String> = HashSet::new();
        let mut stale_count = 0usize;
        for summary in &summaries {
            if dismissed_pairs.contains(&format!("stale_anchor:{}", summary.id.to_ascii_lowercase()))
            {
                continue;
            }
            let Some(dirs) = project_dirs.get(&summary.project) else {
                continue;
            };
            let Ok(detail) = self.read_note(&summary.id) else {
                continue;
            };
            let repo_ids = project_repo_identities
                .get(&summary.project)
                .unwrap_or(&empty_identities);
            let multi_repo_project = is_note_multi_repo_scoped(
                &summary.project,
                dirs,
                repo_ids,
                &detail.title,
                &detail.content,
            );
            let missing =
                rsi::find_missing_anchors_scoped(&detail.content, dirs, multi_repo_project);
            if !missing.is_empty() {
                let item = RsiStaleAnchorItem {
                    note_id: summary.id.clone(),
                    project: summary.project.clone(),
                    title: summary.title.clone(),
                    missing_anchors: missing,
                };
                if let Ok(payload_json) = serde_json::to_string(&item) {
                    rows_to_persist.push(DiagRow {
                        diag_key: format!("stale_anchor:{}", summary.id),
                        diag_kind: "stale_anchor".to_string(),
                        project: summary.project.clone(),
                        target_id: summary.id.clone(),
                        target_version: detail.version,
                        related_clue_id: String::new(),
                        payload_json,
                    });
                    stale_count += 1;
                    if stale_count >= 60 {
                        break;
                    }
                }
            }
        }

        // 2. 同类踩坑复发检测 + 三级因果状态归因（仅对存量 pending 线索执行静默规范清洗，同时补扫近 14 天已处理 keep 线索）
        let clue_contacts_map = self.load_all_clue_session_contacts();
        let mut pending_clues = self.list_clues(Some("pending"))?;
        if !pending_clues.is_empty() {
            let has_dirty_clues = pending_clues.iter().any(|clue| {
                rsi::clean_clue_anchors(&clue.anchors) != clue.anchors
                    || clue_project_needs_reclassify(clue)
            });
            if has_dirty_clues {
                let _ = self.sanitize_existing_clues();
                pending_clues = self.list_clues(Some("pending"))?;
            }
        }
        let recent_kept_clues =
            self.list_recent_kept_non_pending_clues(RSI_FUNNEL_WINDOW_DAYS as i64, 200)?;

        let mut candidate_clues: Vec<Clue> = Vec::with_capacity(
            pending_clues.len().min(400) + recent_kept_clues.len(),
        );
        let mut seen_candidate_ids: HashSet<String> = HashSet::new();
        for clue in pending_clues.into_iter().take(400) {
            if seen_candidate_ids.insert(clue.id.clone()) {
                candidate_clues.push(clue);
            }
        }
        let mut proposal_targets: HashMap<String, (String, String, String)> = HashMap::new();
        for clue in recent_kept_clues {
            if let Some(pid) = clue.proposal_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
            {
                if !proposal_targets.contains_key(pid) {
                    if let Some(target) = self.get_proposal_target(pid) {
                        proposal_targets.insert(pid.to_string(), target);
                    }
                }
            }
            if seen_candidate_ids.insert(clue.id.clone()) {
                candidate_clues.push(clue);
            }
        }

        if !candidate_clues.is_empty() {
            let mut note_cache: HashMap<String, Vec<(String, String, String, String)>> =
                HashMap::new();
            let load_notes = |project: &str,
                              cache: &mut HashMap<String, Vec<(String, String, String, String)>>|
             -> Vec<(String, String, String, String)> {
                let mut out: Vec<(String, String, String, String)> = Vec::new();
                for scope_project in [project, "通用"] {
                    let entries = cache.entry(scope_project.to_string()).or_insert_with(|| {
                        summaries
                            .iter()
                            .filter(|n| n.project == scope_project)
                            .map(|n| {
                                let content = self
                                    .read_note(&n.id)
                                    .map(|d| d.content)
                                    .unwrap_or_else(|_| n.excerpt.clone());
                                (
                                    n.id.clone(),
                                    n.title.clone(),
                                    n.trigger_hint.clone(),
                                    content,
                                )
                            })
                            .collect()
                    });
                    out.extend(entries.iter().cloned());
                }
                out
            };

            let mut seen_pair: HashSet<(String, String)> = HashSet::new();
            let mut rec_count = 0usize;
            for clue in &candidate_clues {
                if matches!(
                    clue.signal_kind.as_str(),
                    "外部记忆" | "仓库规则" | "全局规则" | "记忆规则"
                ) || clue.title.starts_with("仓库规则(")
                    || clue.title.starts_with("仓库规则更新(")
                {
                    continue;
                }
                let raw_project_path = clue.project_path.as_deref().unwrap_or("");
                let effective_project = rsi::extract_repo_from_worktree_path(raw_project_path)
                    .or_else(|| {
                        clue.anchors
                            .iter()
                            .find_map(|a| rsi::extract_repo_from_worktree_path(a))
                    })
                    .unwrap_or_else(|| clue.project.clone());

                let mut merged_contacts = clue_contacts_map
                    .get(&clue.id)
                    .cloned()
                    .unwrap_or_default();
                let live_contacts = self.lookup_session_note_contacts(
                    clue.canonical_thread_id.as_deref(),
                    clue.project_path.as_deref(),
                );
                for id in live_contacts.pinned_ids {
                    if !merged_contacts.pinned_ids.iter().any(|x| x == &id) {
                        merged_contacts.pinned_ids.push(id);
                    }
                }
                for id in live_contacts.read_ids {
                    if !merged_contacts.read_ids.iter().any(|x| x == &id) {
                        merged_contacts.read_ids.push(id);
                    }
                }
                for id in live_contacts.exposed_unread_ids {
                    if !merged_contacts.exposed_unread_ids.iter().any(|x| x == &id) {
                        merged_contacts.exposed_unread_ids.push(id);
                    }
                }
                let active_contact_set: HashSet<&str> = merged_contacts
                    .pinned_ids
                    .iter()
                    .chain(merged_contacts.read_ids.iter())
                    .map(|s| s.as_str())
                    .collect();
                merged_contacts
                    .exposed_unread_ids
                    .retain(|id| !active_contact_set.contains(id.as_str()));
                let has_session_ledger = !merged_contacts.pinned_ids.is_empty()
                    || !merged_contacts.read_ids.is_empty()
                    || !merged_contacts.exposed_unread_ids.is_empty();

                let mut session_candidate_notes: Vec<(String, &'static str)> = Vec::new();
                let mut seen_cand_ids: HashSet<String> = HashSet::new();
                for id in &merged_contacts.pinned_ids {
                    if seen_cand_ids.insert(id.clone()) {
                        session_candidate_notes.push((id.clone(), "pinned"));
                    }
                }
                for id in &merged_contacts.read_ids {
                    if seen_cand_ids.insert(id.clone()) {
                        session_candidate_notes.push((id.clone(), "read"));
                    }
                }
                for id in &merged_contacts.exposed_unread_ids {
                    if seen_cand_ids.insert(id.clone()) {
                        session_candidate_notes.push((id.clone(), "exposed_unread"));
                    }
                }

                let matched_note = if !clue.triage_status.trim().is_empty() {
                    let rel_id = clue.related_note_id.trim();
                    if rel_id.is_empty() {
                        continue;
                    }
                    note_meta.get(rel_id).map(|m| {
                        let reason = if !clue.triage_reason.trim().is_empty() {
                            format!("快模型识别：{}", clue.triage_reason.trim())
                        } else {
                            "快模型识别为同一机制踩坑复发".to_string()
                        };
                        (m.id.clone(), m.title.clone(), reason, true)
                    })
                } else {
                    let notes = load_notes(&effective_project, &mut note_cache);
                    let deterministic = if notes.is_empty() {
                        None
                    } else {
                        rsi::detect_clue_note_recurrence(
                            &clue.title,
                            &clue.summary,
                            &clue.anchors,
                            &notes,
                        )
                    };
                    if deterministic.is_some() {
                        deterministic
                    } else if !session_candidate_notes.is_empty() {
                        let core_anchors = rsi::filter_display_clue_anchors(&clue.anchors);
                        let mut causal_match = None;
                        if !core_anchors.is_empty() {
                            'inj_outer: for (cand_id, cand_tier) in &session_candidate_notes {
                                if dismissed_pairs
                                    .contains(&format!("{}:{}", clue.id, cand_id.to_ascii_lowercase()))
                                {
                                    continue;
                                }
                                let Ok(detail) = self.read_note(cand_id) else {
                                    continue;
                                };
                                if detail.scope != "personal" {
                                    continue;
                                }
                                let note_anchors: Vec<String> = rsi::extract_code_anchors(&detail.content)
                                    .into_iter()
                                    .map(|a| a.to_ascii_lowercase())
                                    .collect();
                                let content_lower = detail.content.to_ascii_lowercase();
                                for anchor in &core_anchors {
                                    let a_lower = anchor.to_ascii_lowercase();
                                    let anchor_hit = note_anchors.iter().any(|na| {
                                        na == &a_lower
                                            || na.ends_with(&format!("/{a_lower}"))
                                            || a_lower.ends_with(&format!("/{na}"))
                                    }) || content_lower.contains(&a_lower);
                                    if anchor_hit {
                                        let tier_desc = if *cand_tier == "exposed_unread" {
                                            format!(
                                                "本场会话开局目录已展示该笔记但未点阅，仍发生同类纠偏/踩坑（共享核心锚点：{anchor}）"
                                            )
                                        } else {
                                            format!(
                                                "本场会话已注入该笔记但仍发生同类纠偏/踩坑（共享核心锚点：{anchor}）"
                                            )
                                        };
                                        causal_match = Some((
                                            detail.id,
                                            detail.title,
                                            tier_desc,
                                            true,
                                        ));
                                        break 'inj_outer;
                                    }
                                }
                            }
                        }
                        causal_match
                    } else {
                        None
                    }
                };

                if let Some((note_id, note_title, mut reason, high_confidence_match)) = matched_note {
                    let meta = note_meta.get(&note_id).copied();
                    if clue.status != "pending" {
                        let note_updated_at = meta.map(|m| m.updated_at.as_str()).unwrap_or("");
                        if !is_timestamp_strictly_later(clue.effective_occurred_at(), note_updated_at)
                        {
                            continue;
                        }
                        if let Some(pid) = clue
                            .proposal_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if let Some((target_type, target_note_id, _)) = proposal_targets.get(pid)
                            {
                                if target_type != "skill" && target_note_id.trim() == note_id {
                                    continue;
                                }
                            }
                        }
                    }
                    if dismissed_pairs
                        .contains(&format!("{}:{}", clue.id, note_id.to_ascii_lowercase()))
                    {
                        continue;
                    }
                    if !seen_pair.insert((clue.id.clone(), note_id.clone())) {
                        continue;
                    }
                    let note_hit_count = meta.map(|m| m.hit_count).unwrap_or(0);
                    let note_pinned = meta.map(|m| m.pinned).unwrap_or(false);
                    let target_version = meta.map(|m| m.version).unwrap_or(0);
                    let is_session_active = merged_contacts.pinned_ids.iter().any(|id| id == &note_id)
                        || merged_contacts.read_ids.iter().any(|id| id == &note_id);
                    let is_session_exposed_unread = !is_session_active
                        && merged_contacts.exposed_unread_ids.iter().any(|id| id == &note_id);
                    let fallback_pinned_recurred = !has_session_ledger
                        && meta
                            .map(|m| {
                                m.pinned
                                    && high_confidence_match
                                    && clue.effective_occurred_at() >= m.updated_at.as_str()
                            })
                            .unwrap_or(false);

                    let recurrence_kind = if is_session_active || fallback_pinned_recurred {
                        if is_session_active && !reason.contains("本场会话已注入该笔记") {
                            reason = format!("本场会话已注入该笔记但仍发生同类纠偏/踩坑（{reason}）");
                        }
                        "post_hit_recurrence".to_string()
                    } else if is_session_exposed_unread {
                        if !reason.contains("目录已展示") {
                            reason = format!("本场会话开局目录已展示该笔记但未点阅（{reason}）");
                        }
                        "exposed_unread".to_string()
                    } else {
                        "recall_miss".to_string()
                    };
                    let note_excerpt = self
                        .read_note(&note_id)
                        .ok()
                        .map(|d| build_pinned_digest(&d.content, 220))
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| meta.map(|m| m.excerpt.clone()))
                        .unwrap_or_default();

                    let item = RsiRecurringItem {
                        clue_id: clue.id.clone(),
                        clue_title: clue.title.clone(),
                        note_id: note_id.clone(),
                        project: effective_project.clone(),
                        note_title,
                        reason,
                        recurrence_kind,
                        note_hit_count,
                        note_pinned,
                        clue_summary: clue.summary.clone(),
                        clue_signal_kind: clue.signal_kind.clone(),
                        clue_priority: clue.triage_priority,
                        clue_created_at: clue.created_at.clone(),
                        clue_anchors: rsi::filter_display_clue_anchors(&clue.anchors),
                        note_trigger_hint: meta
                            .map(|m| m.trigger_hint.clone())
                            .unwrap_or_default(),
                        note_excerpt,
                    };
                    if let Ok(payload_json) = serde_json::to_string(&item) {
                        rows_to_persist.push(DiagRow {
                            diag_key: format!("recurrence:{}:{}", clue.id, note_id),
                            diag_kind: "recurrence".to_string(),
                            project: effective_project,
                            target_id: note_id,
                            target_version,
                            related_clue_id: clue.id.clone(),
                            payload_json,
                        });
                        rec_count += 1;
                        if rec_count >= 48 {
                            break;
                        }
                    }
                }
            }
        }

        // 3. 工作流 Skill 非 drift 诊断项（stale_anchor / post_use_correction / overlap）
        let all_repo_dirs: Vec<String> = project_dirs
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        let home_dir = self.resolve_home_dir();
        let skill_issues = crate::skill_hub::compute_skill_rsi_issues(
            &self.data_dir,
            &home_dir,
            self,
            &all_repo_dirs,
            &candidate_clues,
        );
        for item in skill_issues {
            if item.issue_kind == "drift" {
                continue;
            }
            let slug_lower = item.slug.trim().to_ascii_lowercase();
            if item.issue_kind == "post_use_correction"
                && !item.related_clue_id.trim().is_empty()
                && dismissed_pairs.contains(&format!(
                    "{}:{}",
                    item.related_clue_id.trim(),
                    slug_lower
                ))
            {
                continue;
            }
            if let Ok(payload_json) = serde_json::to_string(&item) {
                rows_to_persist.push(DiagRow {
                    diag_key: format!(
                        "skill_issue:{}:{}:{}:{}",
                        item.issue_kind,
                        slug_lower,
                        item.related_clue_id.trim(),
                        item.overlap_slug.trim().to_ascii_lowercase()
                    ),
                    diag_kind: "skill_issue".to_string(),
                    project: String::new(),
                    target_id: item.slug.clone(),
                    target_version: 0,
                    related_clue_id: item.related_clue_id.clone(),
                    payload_json,
                });
            }
        }

        // 4. 事务落盘到 rsi_diagnostics 并更新 rsi_last_checked_at
        let now = now_str();
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("开启刷新诊断事务失败: {e}"))?;
        tx.execute("DELETE FROM rsi_diagnostics", [])
            .map_err(|e| format!("清理旧诊断记录失败: {e}"))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO rsi_diagnostics
                     (diag_key, diag_kind, project, target_id, target_version, related_clue_id, payload_json, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(|e| format!("准备写入诊断记录失败: {e}"))?;
            for row in rows_to_persist {
                stmt.execute(params![
                    row.diag_key,
                    row.diag_kind,
                    row.project,
                    row.target_id,
                    row.target_version,
                    row.related_clue_id,
                    row.payload_json,
                    now
                ])
                .map_err(|e| format!("写入诊断记录失败: {e}"))?;
            }
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('rsi_last_checked_at', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![now],
        )
        .map_err(|e| format!("更新体检时间戳失败: {e}"))?;
        tx.commit()
            .map_err(|e| format!("提交刷新诊断事务失败: {e}"))?;

        let _ = self.refresh_proposal_observations();
        self.get_rsi_health_report()
    }

    /// 轻量读取知识库健康与自进化体检报告（O(1) SQLite 读取 + 实时动态失效过滤，绝不扫描仓库源码或遍历笔记正文）
    pub fn get_rsi_health_report(&self) -> Result<RsiHealthReport, String> {
        let last_checked_at = self.get_setting("rsi_last_checked_at", "")?;
        if last_checked_at.trim().is_empty() {
            return self.refresh_rsi_diagnostics();
        }

        let (total_notes, total_hits, global_note_count): (usize, u64, usize) = self
            .conn
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(hit_count), 0),
                        COALESCE(SUM(CASE WHEN project = '通用' THEN 1 ELSE 0 END), 0)
                 FROM notes
                 WHERE scope = 'personal'",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as usize,
                        row.get::<_, i64>(1)?.max(0) as u64,
                        row.get::<_, i64>(2)?.max(0) as usize,
                    ))
                },
            )
            .map_err(|e| format!("汇总个人笔记指标失败: {e}"))?;

        let dismissal_feedback_count: usize = self
            .conn
            .query_row("SELECT COUNT(*) FROM dismissal_feedback", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|v| v.max(0) as usize)
            .unwrap_or(0);

        let mut note_versions: HashMap<String, u32> = HashMap::new();
        if let Ok(mut stmt) = self
            .conn
            .prepare("SELECT id, version FROM notes WHERE scope = 'personal'")
        {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
            }) {
                for (id, ver) in rows.flatten() {
                    note_versions.insert(id, ver);
                }
            }
        }

        let mut active_diag_clues: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id FROM clues
             WHERE status = 'pending'
                OR (status IN ('curated', 'dismissed') AND triage_status = 'keep')",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                for cid in rows.flatten() {
                    active_diag_clues.insert(cid);
                }
            }
        }

        let dismissed_pairs = self.list_dismissed_rsi_pairs();
        let (pending_note_ids, pending_skill_slugs, pending_clue_ids) =
            self.collect_pending_proposal_targets();

        // 从持久化表读取诊断项并做实时动态过滤
        let mut stale_anchors: Vec<RsiStaleAnchorItem> = Vec::new();
        let mut recurring_pitfalls: Vec<RsiRecurringItem> = Vec::new();
        let mut skill_issues: Vec<RsiSkillIssueItem> = Vec::new();

        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT diag_kind, target_id, target_version, related_clue_id, payload_json
                     FROM rsi_diagnostics
                     ORDER BY rowid ASC",
                )
                .map_err(|e| format!("读取持久化健康诊断失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, u32>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(|e| format!("映射健康诊断记录失败: {e}"))?;

            for row in rows.flatten() {
                let (diag_kind, target_id, target_version, related_clue_id, payload_json) = row;
                let clue_trimmed = related_clue_id.trim();
                if !clue_trimmed.is_empty()
                    && (!active_diag_clues.contains(clue_trimmed)
                        || pending_clue_ids.contains(clue_trimmed))
                {
                    continue;
                }
                match diag_kind.as_str() {
                    "stale_anchor" => {
                        if stale_anchors.len() >= 30 {
                            continue;
                        }
                        if note_versions.get(&target_id) != Some(&target_version) {
                            continue;
                        }
                        if pending_note_ids.contains(&target_id) {
                            continue;
                        }
                        if dismissed_pairs
                            .contains(&format!("stale_anchor:{}", target_id.to_ascii_lowercase()))
                        {
                            continue;
                        }
                        if let Ok(item) = serde_json::from_str::<RsiStaleAnchorItem>(&payload_json) {
                            stale_anchors.push(item);
                        }
                    }
                    "recurrence" => {
                        if recurring_pitfalls.len() >= 24 {
                            continue;
                        }
                        if note_versions.get(&target_id) != Some(&target_version) {
                            continue;
                        }
                        if pending_note_ids.contains(&target_id) {
                            continue;
                        }
                        if dismissed_pairs
                            .contains(&format!("{clue_trimmed}:{}", target_id.to_ascii_lowercase()))
                        {
                            continue;
                        }
                        if let Ok(item) = serde_json::from_str::<RsiRecurringItem>(&payload_json) {
                            recurring_pitfalls.push(item);
                        }
                    }
                    "skill_issue" => {
                        let slug_lower = target_id.trim().to_ascii_lowercase();
                        if pending_skill_slugs.contains(&slug_lower) {
                            continue;
                        }
                        if !self
                            .data_dir
                            .join("skills")
                            .join(&target_id)
                            .join("SKILL.md")
                            .is_file()
                        {
                            continue;
                        }
                        if let Ok(item) = serde_json::from_str::<RsiSkillIssueItem>(&payload_json) {
                            if item.issue_kind == "drift" {
                                continue;
                            }
                            if item.issue_kind == "post_use_correction"
                                && !item.related_clue_id.trim().is_empty()
                                && dismissed_pairs.contains(&format!(
                                    "{}:{}",
                                    item.related_clue_id.trim(),
                                    slug_lower
                                ))
                            {
                                continue;
                            }
                            skill_issues.push(item);
                        }
                    }
                    _ => {}
                }
            }
        }

        recurring_pitfalls.sort_by(|a, b| {
            let sev = |kind: &str| match kind {
                "post_hit_recurrence" => 0u8,
                "exposed_unread" => 1u8,
                _ => 2u8,
            };
            sev(&a.recurrence_kind)
                .cmp(&sev(&b.recurrence_kind))
                .then_with(|| b.note_hit_count.cmp(&a.note_hit_count))
        });

        // 已休眠笔记直接由 SQLite 实时过滤查询（正常休眠态，可通过主动检索找回并唤醒）
        let mut dormant_notes: Vec<RsiDormantNoteItem> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, project, title, updated_at, exposed_count,
                            COALESCE(NULLIF(lifecycle, ''), 'long_term'),
                            COALESCE(NULLIF(status, ''), 'active')
                     FROM notes
                     WHERE scope = 'personal'
                       AND COALESCE(NULLIF(status, ''), 'active') = 'dormant'
                     ORDER BY updated_at DESC, exposed_count DESC",
                )
                .map_err(|e| format!("查询已休眠笔记失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(RsiDormantNoteItem {
                        note_id: row.get(0)?,
                        project: row.get(1)?,
                        title: row.get(2)?,
                        updated_at: row.get(3)?,
                        exposed_count: row.get(4)?,
                        lifecycle: super::normalize_note_lifecycle(&row.get::<_, String>(5).unwrap_or_default()),
                        status: super::normalize_note_status(&row.get::<_, String>(6).unwrap_or_default()),
                    })
                })
                .map_err(|e| format!("映射已休眠笔记失败: {e}"))?;
            for item in rows.flatten() {
                dormant_notes.push(item);
                if dormant_notes.len() >= 30 {
                    break;
                }
            }
        }
        let dormant_note_count: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*)
                 FROM notes
                 WHERE scope = 'personal'
                   AND COALESCE(NULLIF(status, ''), 'active') = 'dormant'",
                [],
                |row| row.get::<_, i64>(0).map(|v| v.max(0) as u32),
            )
            .unwrap_or(dormant_notes.len() as u32);
        let pending_dormant_count = self
            .list_pending_dormancy_candidates_with_ctx(&pending_note_ids, &dismissed_pairs, usize::MAX)
            .map(|list| list.len() as u32)
            .unwrap_or(0);

        // 合并轻量实时计算的托管 Skill 副本 drift 项
        let home_dir = self.resolve_home_dir();
        skill_issues.extend(crate::skill_hub::compute_skill_drift_issues(
            &self.data_dir,
            &home_dir,
        ));

        // 确定性实时漏斗统计（O(1) SQLite 聚合；活跃区曝光排除已休眠笔记）
        let (total_exposed, total_reads): (u32, u32) = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN COALESCE(NULLIF(status, ''), 'active') = 'active' THEN exposed_count ELSE 0 END), 0),
                        COALESCE(SUM(hit_count), 0)
                 FROM notes
                 WHERE scope = 'personal' AND pinned = 0",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as u32,
                        row.get::<_, i64>(1)?.max(0) as u32,
                    ))
                },
            )
            .unwrap_or((0, 0));

        let cutoff_14d = (Local::now() - chrono::Duration::days(RSI_FUNNEL_WINDOW_DAYS as i64))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let (recent_exposed, recent_reads): (u32, u32) = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN event_kind = 'expose' THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN event_kind = 'read' THEN 1 ELSE 0 END), 0)
                 FROM note_session_usage
                 WHERE created_at >= ?1",
                params![cutoff_14d],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as u32,
                        row.get::<_, i64>(1)?.max(0) as u32,
                    ))
                },
            )
            .unwrap_or((0, 0));

        let mut post_hit_recurrence_count = 0u32;
        let mut exposed_unread_recurrence_count = 0u32;
        let mut recall_miss_recurrence_count = 0u32;
        for item in &recurring_pitfalls {
            match item.recurrence_kind.as_str() {
                "post_hit_recurrence" => post_hit_recurrence_count += 1,
                "exposed_unread" => exposed_unread_recurrence_count += 1,
                _ => recall_miss_recurrence_count += 1,
            }
        }

        let low_read_rescue_count = self
            .list_low_read_rescue_candidates_with_ctx(&pending_note_ids, &dismissed_pairs, usize::MAX)
            .map(|list| list.len() as u32)
            .unwrap_or(0);

        let (observation_verified_count, observation_rolled_back_count, observation_pending_count): (
            u32,
            u32,
            u32,
        ) = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN observation_status = 'verified' THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN observation_status IN ('auto_rolled_back', 'rolled_back') THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN observation_status = 'observing' THEN 1 ELSE 0 END), 0)
                 FROM proposals",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as u32,
                        row.get::<_, i64>(1)?.max(0) as u32,
                        row.get::<_, i64>(2)?.max(0) as u32,
                    ))
                },
            )
            .unwrap_or((0, 0, 0));

        let weakest_stage = if post_hit_recurrence_count > 0 {
            "post_hit_recurrence"
        } else if exposed_unread_recurrence_count > 0 {
            "exposed_unread"
        } else if low_read_rescue_count > 0
            || (recent_exposed >= LOW_READ_RESCUE_EXPOSURE_THRESHOLD
                && recent_reads.saturating_mul(100) < recent_exposed.saturating_mul(10))
        {
            "low_read_rate"
        } else if !stale_anchors.is_empty() {
            "stale_anchors"
        } else {
            "healthy"
        }
        .to_string();

        let funnel = RsiFunnelMetrics {
            total_exposed,
            total_reads,
            recent_window_days: RSI_FUNNEL_WINDOW_DAYS,
            recent_exposed,
            recent_reads,
            post_hit_recurrence_count,
            exposed_unread_recurrence_count,
            recall_miss_recurrence_count,
            low_read_rescue_count,
            observation_verified_count,
            observation_rolled_back_count,
            observation_pending_count,
            pending_dormant_count,
            dormant_note_count,
            weakest_stage,
        };

        Ok(RsiHealthReport {
            checked_at: last_checked_at,
            total_notes,
            total_hits,
            global_note_count,
            dismissal_feedback_count,
            dirty_clue_count: 0,
            stale_anchors,
            recurring_pitfalls,
            dormant_notes,
            skill_issues,
            funnel,
        })
    }

    pub fn mark_clues_curated(&self, clue_ids: &[String], proposal_id: &str) -> Result<usize, String> {
        let mut updated = 0;
        for clue_id in clue_ids {
            let trimmed = clue_id.trim();
            if trimmed.is_empty() {
                continue;
            }
            let affected = self
                .conn
                .execute(
                    "UPDATE clues SET status = 'curated', proposal_id = ?1 WHERE id = ?2",
                    params![proposal_id, trimmed],
                )
                .map_err(|e| format!("更新线索提炼状态失败: {e}"))?;
            updated += affected;
        }
        Ok(updated)
    }

    pub fn clear_processed_clues(&self) -> Result<usize, String> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM clues WHERE status IN ('curated', 'dismissed')",
                [],
            )
            .map_err(|e| format!("清理已处理线索失败: {e}"))?;
        Ok(affected)
    }

    pub fn count_source_cursors(&self, source: &str) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM source_cursors WHERE source = ?1",
                params![source],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计源游标失败: {e}"))?;
        Ok(count as usize)
    }

    pub fn get_source_cursor(
        &self,
        source: &str,
        locator: &str,
    ) -> Result<Option<SourceCursor>, String> {
        self.conn
            .query_row(
                "SELECT source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at
                 FROM source_cursors WHERE source = ?1 AND locator = ?2",
                params![source, locator],
                |row| {
                    Ok(SourceCursor {
                        source: row.get(0)?,
                        locator: row.get(1)?,
                        mtime_ms: row.get(2)?,
                        byte_offset: row.get(3)?,
                        last_seq: row.get(4)?,
                        extra_json: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("读取源游标失败: {e}"))
    }

    pub fn upsert_source_cursor(&self, cursor: &SourceCursor) -> Result<(), String> {
        let updated_at = if cursor.updated_at.trim().is_empty() {
            now_str()
        } else {
            cursor.updated_at.clone()
        };
        self.conn
            .execute(
                "INSERT INTO source_cursors (source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(source, locator) DO UPDATE SET
                    mtime_ms = excluded.mtime_ms,
                    byte_offset = excluded.byte_offset,
                    last_seq = excluded.last_seq,
                    extra_json = excluded.extra_json,
                    updated_at = excluded.updated_at",
                params![
                    cursor.source,
                    cursor.locator,
                    cursor.mtime_ms,
                    cursor.byte_offset,
                    cursor.last_seq,
                    cursor.extra_json,
                    updated_at
                ],
            )
            .map_err(|e| format!("保存源游标失败: {e}"))?;
        Ok(())
    }

    // ==================== Project Mappings & Discovery ====================

}
