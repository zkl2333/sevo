use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use crate::models::{
    CurateProgressEvent,
    TriageProgressEvent,
};

/// 提炼进度推送回调（由 Tauri 层注入，用于向前端发送流式事件）
pub type CurateProgressSink = Arc<dyn Fn(CurateProgressEvent) + Send + Sync>;
/// 快模型初筛进度推送回调（由 Tauri 层注入，用于向前端发送实时进度条事件）
pub type TriageProgressSink = Arc<dyn Fn(TriageProgressEvent) + Send + Sync>;
/// 流式输出分块回调
pub type StreamChunkCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub(super) fn cancel_requested(cancel: &Option<Arc<AtomicBool>>) -> bool {
    cancel
        .as_ref()
        .map(|flag| flag.load(Ordering::SeqCst))
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub(super) const MAX_CLUES_PER_BATCH: usize = 8;
pub(super) const MAX_TRIAGE_CLUES_PER_BATCH: usize = 25;
pub(super) const PROBE_TIMEOUT_SECS: u64 = 5;
pub(super) const ACP_HANDSHAKE_TIMEOUT_SECS: u64 = 12;
/// 仅在子进程或网络连接连续完全静默（0 字节输出且未断开退出）达到此阈值时触发死锁保护；正常流式输出无总时长上限。
pub(super) const QUALITY_IDLE_TIMEOUT_SECS: u64 = 600;
/// 快模型批量初筛静默死锁超时（秒）：正常 5–30 秒即完成，遇挂死 CLI 120 秒即熔断切换备用。
pub(super) const FAST_IDLE_TIMEOUT_SECS: u64 = 120;

static CURATING: AtomicBool = AtomicBool::new(false);
static ACTIVE_CURATOR_LABEL: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
static ORGANIZING_PROJECTS: AtomicBool = AtomicBool::new(false);

fn active_curator_label_slot() -> &'static Mutex<String> {
    ACTIVE_CURATOR_LABEL.get_or_init(|| Mutex::new(String::new()))
}

pub fn is_curator_busy() -> bool {
    CURATING.load(Ordering::SeqCst)
}

pub fn current_curator_task_label() -> Option<String> {
    if !is_curator_busy() {
        return None;
    }
    active_curator_label_slot()
        .lock()
        .ok()
        .map(|g| g.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn is_busy_conflict_error(err: &str) -> bool {
    err.contains("正在提炼线索中") || err.contains("当前正在执行")
}

pub(super) struct OrganizeProjectsGuard;

impl OrganizeProjectsGuard {
    pub(super) fn acquire() -> Result<Self, String> {
        if ORGANIZING_PROJECTS
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("AI 正在整理项目映射，请稍候".to_string());
        }
        Ok(Self)
    }
}

impl Drop for OrganizeProjectsGuard {
    fn drop(&mut self) {
        ORGANIZING_PROJECTS.store(false, Ordering::SeqCst);
    }
}

pub(super) struct SingleFlightGuard;

impl SingleFlightGuard {
    #[cfg(test)]
    pub(super) fn acquire() -> Result<Self, String> {
        Self::acquire_labeled("提炼任务")
    }

    pub(super) fn acquire_labeled(label: &str) -> Result<Self, String> {
        if CURATING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let cur = active_curator_label_slot()
                .lock()
                .ok()
                .map(|g| g.trim().to_string())
                .filter(|s| !s.is_empty());
            return match cur {
                Some(active) => Err(format!("正在提炼线索中，当前正在执行{active}，请稍候")),
                None => Err("正在提炼线索中，请稍候".to_string()),
            };
        }
        if let Ok(mut slot) = active_curator_label_slot().lock() {
            *slot = label.trim().to_string();
        }
        Ok(Self)
    }
}

impl Drop for SingleFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = active_curator_label_slot().lock() {
            slot.clear();
        }
        CURATING.store(false, Ordering::SeqCst);
    }
}

pub(super) struct TempDirGuard {
    pub(super) path: PathBuf,
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawSplitNoteOutput {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, alias = "triggerHint")]
    pub trigger_hint: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawSkillDraftOutput {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, alias = "triggerHint")]
    pub trigger_hint: String,
    #[serde(default, alias = "skillMarkdown")]
    pub skill_markdown: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CuratorOutput {
    #[serde(default)]
    pub actions: Vec<CuratorAction>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CuratorAction {
    pub decision: String,
    #[serde(default)]
    pub source_clue_ids: Vec<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub reason: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub scene: String,
    #[serde(default)]
    pub target_note_id: String,
    #[serde(default)]
    pub target_slug: String,
    #[serde(default)]
    pub before_text: String,
    #[serde(default)]
    pub after_text: String,
    #[serde(default)]
    pub trigger_hint: String,
    #[serde(default, alias = "summaryPoints")]
    pub summary_points: Vec<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub lifecycle: Option<String>,
    #[serde(default, alias = "targetProject")]
    pub target_project: String,
    #[serde(default, alias = "splitNote")]
    pub split_note: Option<RawSplitNoteOutput>,
    #[serde(default, alias = "skillDraft")]
    pub skill_draft: Option<RawSkillDraftOutput>,
}


pub(super) fn apply_no_window(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

mod engines;
mod fallback;
mod triage_and_curate;
mod self_heal;
mod skills_and_projects;
#[cfg(test)]
mod tests;

pub use engines::{
    discover_curator_engine_models, list_curator_engines, resolve_fast_engine,
    resolve_quality_engine, test_curator_engine, test_model_slot,
};
pub use fallback::{
    classify_engine_failure, parse_retry_after_secs, resolve_slot_chain,
    CooldownScope, EngineCooldownStore, EngineFailureClassification, EngineFailureKind,
    FallbackInvocationOutput, SlotRole,
};
pub use triage_and_curate::{
    build_curator_json_schema, clue_is_in_note_micro_edit_cooldown, clue_is_routed_to_managed_skill,
    curate_clues_with_cli, merge_drifted_proposal_with_latest_note,
    select_priority_curation_batch, should_flush_kept_clues, triage_pending_clues,
    triage_pending_clues_with_progress, AUTO_NOTE_COOLDOWN_SECS, KEPT_CLUES_TAIL_FLUSH_SECS,
};
#[cfg(test)]
pub(crate) use triage_and_curate::collect_managed_skills_digest_with_home;
pub use self_heal::{
    build_bloat_compact_fingerprint, build_duplicate_merge_fingerprint,
    build_global_scope_fingerprint, build_low_read_rescue_fingerprint,
    build_recurrence_fingerprint, build_repo_or_skill_dup_fingerprint,
    build_skill_issue_fingerprint, build_stale_anchor_fingerprint,
    gather_stale_anchor_repo_evidence, is_repo_clean_and_settled_on_default_branch,
    run_autonomous_rsi_self_heal_pass, run_observation_audit_pass, self_heal_rsi_note,
    AutoSelfHealPassResult, ObservationAuditPassResult,
};
pub use skills_and_projects::{
    self_heal_rsi_skill, suggest_project_organization, synthesize_workflow_skill,
};
