pub mod acp;
pub mod agent_catalog;
pub mod agent_hub;
pub mod collector;
pub mod curator;
pub mod models;
pub mod p2p;
pub mod rsi;
#[cfg(test)]
#[cfg(test)]
mod seed;
pub mod skill_hub;
pub mod skill_sync;
pub mod store;
pub mod updater;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, State};

use crate::models::{
    ApproveResult, AutomationRunLog, AutomationRuntimeState, AutomationSettings, BootstrapPack,
    Clue, CurateProgressEvent, CurateResult, CuratorEngineConfigInput, CuratorEngineInfo,
    CuratorEngineTestResult, CuratorModelOption, DiscoveredRepo, DropClueInput, EngineCooldownInfo,
    ImportFileInput, IngestState, NoteDetail, NoteRevision, NoteSummary, Overview, P2pState,
    PairingTicketInfo, ProjectOrganizePlan, ProjectRuleGroup, Proposal, PublishResult,
    RsiHealthReport, RunPipelineStep, RunStepItem, SanitizeCluesResult, ScanSessionsResult,
    SelfCheckResult, SelfHealResult, SkillSyncState, SyncPeerResult, TeamInboxItem, TeamState,
    TriageResult,
};
use crate::p2p::P2pManager;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use crate::store::normalize_dir_path;
use crate::store::{humanize_clue_source, resolve_data_dir, SevoStore};

pub(crate) fn compute_automation_backoff_secs(consecutive_failures: u32) -> u64 {
    match consecutive_failures {
        0 => 0,
        1 => 60,
        2 => 300,
        3 => 900,
        _ => 1800,
    }
}

#[derive(Debug)]
struct AutomationBackoffState {
    consecutive_failures: u32,
    backoff_until: Option<std::time::Instant>,
    seen_reset_epoch: u64,
}

impl AutomationBackoffState {
    fn new(initial_epoch: u64) -> Self {
        Self {
            consecutive_failures: 0,
            backoff_until: None,
            seen_reset_epoch: initial_epoch,
        }
    }

    fn sync_reset(&mut self, current_epoch: u64) {
        if current_epoch != self.seen_reset_epoch {
            self.seen_reset_epoch = current_epoch;
            self.consecutive_failures = 0;
            self.backoff_until = None;
        }
    }

    fn should_skip(&self, trigger: &str, now: std::time::Instant) -> bool {
        trigger != "manual"
            && self
                .backoff_until
                .map(|until| now < until)
                .unwrap_or(false)
    }

    fn remaining_secs(&self, now: std::time::Instant) -> u64 {
        self.backoff_until
            .and_then(|until| until.checked_duration_since(now))
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn record_outcome(
        &mut self,
        run_error: &str,
        manual_cancelled: bool,
        busy_yielded: bool,
        now: std::time::Instant,
    ) {
        if !run_error.is_empty() && !manual_cancelled && !busy_yielded {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            let secs = compute_automation_backoff_secs(self.consecutive_failures);
            self.backoff_until = Some(now + std::time::Duration::from_secs(secs));
        } else if run_error.is_empty() && !busy_yielded {
            self.consecutive_failures = 0;
            self.backoff_until = None;
        }
    }
}

fn should_run_static_hygiene_for_trigger(trigger: &str, mode: &str, scheduled_due: bool) -> bool {
    trigger == "manual" || trigger == "auto" || (mode != "manual" && scheduled_due)
}

struct AutomationController {
    runtime: Mutex<AutomationRuntimeState>,
    cancel_flag: Arc<AtomicBool>,
    pending_trigger: Mutex<Option<String>>,
    wake_notify: tokio::sync::Notify,
    backoff_reset_epoch: AtomicU64,
}

impl AutomationController {
    fn new(recent_runs: Vec<AutomationRunLog>) -> Self {
        let last_run_at = recent_runs
            .first()
            .map(|r| r.finished_at.clone())
            .unwrap_or_default();
        let last_error = recent_runs
            .first()
            .filter(|r| !r.ok)
            .map(|r| r.error.clone())
            .unwrap_or_default();
        Self {
            runtime: Mutex::new(AutomationRuntimeState {
                phase: "idle".to_string(),
                running: false,
                detail: String::new(),
                last_run_at,
                next_run_at: String::new(),
                last_error,
                untriaged_clue_count: 0,
                ready_to_curate_count: 0,
                pending_proposal_count: 0,
                recent_runs,
            }),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            pending_trigger: Mutex::new(None),
            wake_notify: tokio::sync::Notify::new(),
            backoff_reset_epoch: AtomicU64::new(0),
        }
    }

    fn reset_backoff(&self) {
        self.backoff_reset_epoch.fetch_add(1, Ordering::SeqCst);
    }

    fn request_run(&self, trigger: &str) -> bool {
        if trigger == "manual" {
            self.reset_backoff();
        }
        if let Ok(rt) = self.runtime.lock() {
            if rt.running {
                return false;
            }
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = self.pending_trigger.lock() {
            let preserve_manual = slot.as_deref() == Some("manual") && trigger != "manual";
            if !preserve_manual {
                *slot = Some(trigger.to_string());
            }
        }
        self.wake_notify.notify_one();
        true
    }

    fn request_stop(&self) -> bool {
        self.cancel_flag.store(true, Ordering::SeqCst);
        if let Ok(mut rt) = self.runtime.lock() {
            if rt.running {
                rt.detail = "正在停止本轮流水线…".to_string();
                return true;
            }
        }
        false
    }

    fn is_running(&self) -> bool {
        self.runtime.lock().map(|rt| rt.running).unwrap_or(false)
    }

    fn snapshot_with_store(&self, store: &SevoStore) -> AutomationRuntimeState {
        let mut state = self
            .runtime
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        if let Ok(pending_clues) = store.list_clues(Some("pending")) {
            state.untriaged_clue_count = pending_clues
                .iter()
                .filter(|c| c.triage_status.trim().is_empty())
                .count();
            state.ready_to_curate_count = pending_clues
                .iter()
                .filter(|c| c.triage_status == "keep")
                .count();
        }
        if let Ok(proposals) = store.list_proposals() {
            state.pending_proposal_count = proposals
                .into_iter()
                .filter(|p| p.status == "pending")
                .count();
        }
        if state.recent_runs.is_empty() {
            if let Ok(logs) = store.list_automation_run_logs() {
                state.recent_runs = logs;
            }
        }
        if !state.running {
            if let Some(label) = curator::current_curator_task_label() {
                state.running = true;
                state.phase = if label.contains("初筛") {
                    "triaging".to_string()
                } else {
                    "curating".to_string()
                };
                if state.detail.is_empty() {
                    state.detail = format!("正在{label}…");
                }
            }
        }
        state
    }

    fn begin_manual_task(
        &self,
        app: &tauri::AppHandle,
        store: &Arc<Mutex<SevoStore>>,
        phase: &str,
        detail: &str,
    ) -> bool {
        let claimed = if let Ok(mut rt) = self.runtime.lock() {
            if rt.running {
                false
            } else {
                rt.running = true;
                rt.phase = phase.to_string();
                rt.detail = detail.to_string();
                true
            }
        } else {
            false
        };
        if claimed {
            if let Ok(guard) = store.lock() {
                let snap = self.snapshot_with_store(&guard);
                let _ = app.emit("sevo:automation-status", &snap);
            }
        }
        claimed
    }

    fn finish_manual_task(
        &self,
        app: &tauri::AppHandle,
        store: &Arc<Mutex<SevoStore>>,
        claimed: bool,
    ) {
        if !claimed {
            return;
        }
        if curator::current_curator_task_label().is_none() {
            self.update_and_emit(app, store, |rt| {
                rt.running = false;
                rt.phase = "idle".to_string();
                rt.detail.clear();
            });
        }
    }

    fn update_and_emit(
        &self,
        app: &tauri::AppHandle,
        store: &Arc<Mutex<SevoStore>>,
        f: impl FnOnce(&mut AutomationRuntimeState),
    ) {
        if let Ok(mut rt) = self.runtime.lock() {
            f(&mut rt);
        }
        if let Ok(guard) = store.lock() {
            let snap = self.snapshot_with_store(&guard);
            let _ = app.emit("sevo:automation-status", &snap);
        }
    }
}

struct AppState {
    data_dir: PathBuf,
    store: Arc<Mutex<SevoStore>>,
    p2p: Arc<P2pManager>,
    automation: Arc<AutomationController>,
    updater: Arc<updater::UpdaterController>,
    quitting: Arc<AtomicBool>,
    curate_cancel: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

fn lock_store<'a>(state: &'a State<'a, AppState>) -> Result<std::sync::MutexGuard<'a, SevoStore>, String> {
    state
        .store
        .lock()
        .map_err(|_| "内部状态锁异常，请重试".to_string())
}

#[tauri::command]
async fn get_overview(state: State<'_, AppState>) -> Result<Overview, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.get_overview()
    })
    .await
    .map_err(|e| format!("后台读取概览失败: {e}"))?
}

#[tauri::command]
async fn list_proposals(state: State<'_, AppState>) -> Result<Vec<Proposal>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.list_proposals()
    })
    .await
    .map_err(|e| format!("后台读取提案列表失败: {e}"))?
}

#[tauri::command]
fn run_self_check(
    state: State<AppState>,
    proposal_id: String,
) -> Result<SelfCheckResult, String> {
    lock_store(&state)?.run_self_check(&proposal_id)
}

#[tauri::command]
async fn approve_proposal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    proposal_id: String,
) -> Result<ApproveResult, String> {
    let data_dir = state.data_dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        match store.approve_proposal(&proposal_id) {
            Ok(res) => Ok(res),
            Err(err) if err == crate::store::ERR_PATCH_TARGET_DRIFT => {
                let proposal = store.get_proposal(&proposal_id)?;
                if proposal.target_type != "skill"
                    && !proposal.target_note_id.trim().is_empty()
                    && !(proposal.kind == "清理" && proposal.after_text.trim().is_empty())
                {
                    let note = store.read_note(&proposal.target_note_id)?;
                    if note.scope == "personal" {
                        return match curator::merge_drifted_proposal_with_latest_note(
                            &store,
                            None,
                            &note.title,
                            &note.content,
                            &proposal,
                        ) {
                            Ok(merged) => store.rebase_and_approve_proposal(
                                &proposal_id,
                                &note.content,
                                &merged,
                            ),
                            Err(merge_err) => Err(format!(
                                "原笔记内容已变化，自动融合合并失败：{merge_err}。请检查模型连接后重试，或在知识库手动合入。"
                            )),
                        };
                    }
                }
                Err(err)
            }
            Err(err) => Err(err),
        }
    })
    .await
    .map_err(|e| format!("后台审批提案异常: {e}"))??;
    let _ = app.emit("sevo:refresh", "approve");
    Ok(res)
}

#[tauri::command]
async fn undo_proposal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    proposal_id: String,
) -> Result<Proposal, String> {
    let data_dir = state.data_dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.undo_proposal(&proposal_id)
    })
    .await
    .map_err(|e| format!("后台撤回提案异常: {e}"))??;
    let _ = app.emit("sevo:refresh", "undo");
    Ok(res)
}

#[tauri::command]
async fn search_notes(
    state: State<'_, AppState>,
    query: Option<String>,
    scope: Option<String>,
    project: Option<String>,
) -> Result<Vec<NoteSummary>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.search_notes(query.as_deref(), scope.as_deref(), project.as_deref())
    })
    .await
    .map_err(|e| format!("后台检索笔记失败: {e}"))?
}

#[tauri::command]
fn read_note(state: State<AppState>, note_id: String) -> Result<NoteDetail, String> {
    lock_store(&state)?.read_note(&note_id)
}

#[tauri::command]
fn toggle_note_pin(
    state: State<AppState>,
    note_id: String,
    pinned: bool,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.toggle_note_pin(&note_id, pinned)
}

#[tauri::command]
fn set_note_status(
    state: State<AppState>,
    note_id: String,
    status: String,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.set_note_status(&note_id, &status)
}

#[tauri::command]
fn set_note_lifecycle(
    state: State<AppState>,
    note_id: String,
    lifecycle: String,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.set_note_lifecycle(&note_id, &lifecycle)
}

#[tauri::command]
fn update_note_trigger(
    state: State<AppState>,
    note_id: String,
    trigger_hint: String,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.update_note_trigger(&note_id, &trigger_hint)
}

#[tauri::command]
fn bootstrap_project(
    state: State<AppState>,
    project: Option<String>,
    project_path: Option<String>,
) -> Result<BootstrapPack, String> {
    lock_store(&state)?.bootstrap_project(project.as_deref(), project_path.as_deref())
}

#[tauri::command]
async fn get_skill_sync_state(state: State<'_, AppState>) -> Result<SkillSyncState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.get_skill_sync_state()
    })
    .await
    .map_err(|e| format!("后台读取 Skill 同步状态失败: {e}"))?
}

#[tauri::command]
fn toggle_skill_sync(state: State<AppState>, enabled: bool) -> Result<SkillSyncState, String> {
    lock_store(&state)?.toggle_skill_sync(enabled)
}

#[tauri::command]
async fn sync_all_skills(state: State<'_, AppState>) -> Result<SkillSyncState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.sync_all_skills()
    })
    .await
    .map_err(|e| format!("后台同步项目索引异常: {e}"))?
}

#[tauri::command]
fn save_note(
    state: State<AppState>,
    note_id: String,
    title: String,
    content: String,
    summary: Option<String>,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.save_note(&note_id, &title, &content, summary.as_deref())
}

#[tauri::command]
fn create_note(
    state: State<AppState>,
    project: String,
    title: String,
    content: String,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.create_note(&project, &title, &content)
}

#[tauri::command]
fn list_revisions(state: State<AppState>, note_id: String) -> Result<Vec<NoteRevision>, String> {
    lock_store(&state)?.list_revisions(&note_id)
}

#[tauri::command]
fn rollback_note(
    state: State<AppState>,
    note_id: String,
    revision_id: i64,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.rollback_note(&note_id, revision_id)
}

#[tauri::command]
fn promote_to_team(
    state: State<AppState>,
    note_id: String,
    summary: Option<String>,
) -> Result<TeamInboxItem, String> {
    lock_store(&state)?.promote_to_team(&note_id, summary.as_deref())
}

#[tauri::command]
async fn get_team_state(state: State<'_, AppState>) -> Result<TeamState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.get_team_state()
    })
    .await
    .map_err(|e| format!("后台读取项目共享状态失败: {e}"))?
}

#[tauri::command]
fn upsert_project_space(
    state: State<AppState>,
    project: String,
    mode: String,
    local_role: String,
) -> Result<TeamState, String> {
    lock_store(&state)?.upsert_project_space(&project, &mode, &local_role)
}

#[tauri::command]
fn remove_project_space(state: State<AppState>, project: String) -> Result<TeamState, String> {
    lock_store(&state)?.remove_project_space(&project)
}

#[tauri::command]
fn dismiss_team_inbox_item(state: State<AppState>, inbox_id: String) -> Result<TeamState, String> {
    lock_store(&state)?.dismiss_team_inbox_item(&inbox_id)
}

#[tauri::command]
fn check_team_sync(state: State<AppState>) -> Result<TeamState, String> {
    lock_store(&state)?.check_team_sync()
}

#[tauri::command]
fn publish_team_release(
    state: State<AppState>,
    project: Option<String>,
    inbox_id: Option<String>,
) -> Result<PublishResult, String> {
    let store = lock_store(&state)?;
    if let Some(id) = inbox_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        store.publish_team_inbox_item(id)
    } else {
        store.publish_team_release(project.as_deref())
    }
}

#[tauri::command]
async fn list_projects(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.list_projects()
    })
    .await
    .map_err(|e| format!("后台读取项目列表失败: {e}"))?
}

#[tauri::command]
fn delete_note(state: State<AppState>, note_id: String) -> Result<(), String> {
    lock_store(&state)?.delete_note(&note_id)
}

#[tauri::command]
fn move_note_project(
    state: State<AppState>,
    note_id: String,
    project: String,
) -> Result<NoteDetail, String> {
    lock_store(&state)?.move_note_project(&note_id, &project)
}

#[tauri::command]
fn import_markdown_files(
    state: State<AppState>,
    project: String,
    files: Vec<ImportFileInput>,
) -> Result<Vec<NoteDetail>, String> {
    lock_store(&state)?.import_markdown_files(&project, files)
}

#[tauri::command]
fn reveal_in_explorer(state: State<AppState>, path: String) -> Result<(), String> {
    lock_store(&state)?.reveal_in_explorer(&path)
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let clean_url = skill_hub::validate_external_http_url(&url)?;

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&clean_url)
            .spawn()
            .map_err(|e| format!("打开外部链接失败: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &clean_url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开外部链接失败: {e}"))?;
        Ok(())
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&clean_url)
            .spawn()
            .map_err(|e| format!("打开外部链接失败: {e}"))?;
        Ok(())
    }
}

#[tauri::command]
fn dismiss_proposal(state: State<AppState>, proposal_id: String) -> Result<(), String> {
    lock_store(&state)?.dismiss_proposal(&proposal_id)
}

#[tauri::command]
fn clear_approved_proposals(state: State<AppState>) -> Result<usize, String> {
    lock_store(&state)?.clear_approved_proposals()
}

#[tauri::command]
async fn list_clues(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<Vec<Clue>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.list_clues(status.as_deref())
    })
    .await
    .map_err(|e| format!("后台读取线索列表失败: {e}"))?
}

#[tauri::command]
fn drop_clue(state: State<AppState>, input: DropClueInput) -> Result<Clue, String> {
    lock_store(&state)?.drop_clue(input)
}

#[tauri::command]
fn dismiss_clue(state: State<AppState>, clue_id: String) -> Result<(), String> {
    lock_store(&state)?.dismiss_clue_by_user(&clue_id)
}

#[tauri::command]
async fn get_rsi_health_report(state: State<'_, AppState>) -> Result<RsiHealthReport, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.get_rsi_health_report()
    })
    .await
    .map_err(|e| format!("后台体检任务异常: {e}"))?
}

#[tauri::command]
async fn refresh_rsi_health_report(state: State<'_, AppState>) -> Result<RsiHealthReport, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.refresh_rsi_diagnostics()
    })
    .await
    .map_err(|e| format!("后台刷新体检任务异常: {e}"))?
}

#[tauri::command]
fn dismiss_rsi_recurrence(
    clue_id: String,
    target_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    lock_store(&state)?.dismiss_rsi_recurrence(&clue_id, &target_id)
}

#[tauri::command]
fn get_automation_settings(state: State<AppState>) -> Result<AutomationSettings, String> {
    lock_store(&state)?.get_automation_settings()
}

#[tauri::command]
fn save_automation_settings(
    state: State<AppState>,
    settings: AutomationSettings,
) -> Result<AutomationSettings, String> {
    let saved = {
        let store = lock_store(&state)?;
        let prev = store.get_automation_settings().ok();
        store.save_automation_settings(&settings)?;
        let next = store.get_automation_settings()?;
        if let Some(prev_cfg) = prev {
            if prev_cfg.quality_slots != next.quality_slots {
                for slot in prev_cfg.quality_slots.iter().chain(next.quality_slots.iter()) {
                    let _ = curator::EngineCooldownStore::clear(&store, Some(&slot.engine_id));
                }
            }
            if prev_cfg.fast_slots != next.fast_slots {
                for slot in prev_cfg.fast_slots.iter().chain(next.fast_slots.iter()) {
                    let _ = curator::EngineCooldownStore::clear(&store, Some(&slot.engine_id));
                }
            }
        }
        next
    };
    state.automation.reset_backoff();
    state.automation.wake_notify.notify_one();
    Ok(saved)
}

#[tauri::command]
async fn get_automation_runtime(
    state: State<'_, AppState>,
) -> Result<AutomationRuntimeState, String> {
    let data_dir = state.data_dir.clone();
    let automation = state.automation.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        Ok(automation.snapshot_with_store(&store))
    })
    .await
    .map_err(|e| format!("后台读取流水线状态失败: {e}"))?
}

#[tauri::command]
fn run_automation_pipeline_now(state: State<AppState>) -> Result<bool, String> {
    Ok(state.automation.request_run("manual"))
}

#[tauri::command]
fn stop_automation_pipeline(
    app: tauri::AppHandle,
    state: State<AppState>,
) -> Result<bool, String> {
    let mut stopped = state.automation.request_stop();
    if let Ok(map) = state.curate_cancel.lock() {
        for flag in map.values() {
            flag.store(true, Ordering::SeqCst);
            stopped = true;
        }
    }
    if stopped {
        state.automation.update_and_emit(&app, &state.store, |rt| {
            if rt.running {
                rt.detail = "正在停止当前任务…".to_string();
            }
        });
    }
    Ok(stopped)
}

#[tauri::command]
fn cancel_curate(state: State<AppState>, run_id: String) -> Result<bool, String> {
    let map = state
        .curate_cancel
        .lock()
        .map_err(|_| "内部状态锁异常，请重试".to_string())?;
    if let Some(flag) = map.get(run_id.trim()) {
        flag.store(true, Ordering::SeqCst);
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
fn clear_processed_clues(state: State<AppState>) -> Result<usize, String> {
    lock_store(&state)?.clear_processed_clues()
}

#[tauri::command]
async fn sanitize_existing_clues(state: State<'_, AppState>) -> Result<SanitizeCluesResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.sanitize_existing_clues()
    })
    .await
    .map_err(|e| format!("后台清洗线索任务异常: {e}"))?
}

#[tauri::command]
async fn self_heal_rsi_note(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    kind: String,
    note_id: String,
    clue_id: Option<String>,
    engine: Option<String>,
) -> Result<SelfHealResult, String> {
    let data_dir = state.data_dir.clone();
    let detail = match kind.trim() {
        "stale_anchor" => "正在核查笔记代码…",
        "repo_or_skill_dup" => "正在核查文档与 Skill 重复…",
        "duplicate_merge" => "正在归并同项目重复笔记…",
        "bloat_compact" => "正在精简超长笔记…",
        "low_read_rescue" => "正在优化笔记触发词…",
        _ => "正在合并复发笔记…",
    };
    let claimed = state
        .automation
        .begin_manual_task(&app, &state.store, "curating", detail);
    let res = tauri::async_runtime::spawn_blocking(move || {
        curator::self_heal_rsi_note(
            data_dir,
            &kind,
            &note_id,
            clue_id.as_deref(),
            engine.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("后台自愈修订任务异常: {e}"));
    state
        .automation
        .finish_manual_task(&app, &state.store, claimed);
    res?
}

#[tauri::command]
async fn self_heal_rsi_skill(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    slug: String,
    issue_kind: String,
    clue_id: Option<String>,
    overlap_slug: Option<String>,
    engine: Option<String>,
) -> Result<SelfHealResult, String> {
    let data_dir = state.data_dir.clone();
    let claimed = state.automation.begin_manual_task(
        &app,
        &state.store,
        "curating",
        "正在升级工作流 Skill…",
    );
    let res = tauri::async_runtime::spawn_blocking(move || {
        curator::self_heal_rsi_skill(
            data_dir,
            &slug,
            &issue_kind,
            clue_id.as_deref(),
            overlap_slug.as_deref(),
            engine.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("后台 Skill 自愈修订任务异常: {e}"));
    state
        .automation
        .finish_manual_task(&app, &state.store, claimed);
    res?
}

#[tauri::command]
async fn synthesize_workflow_skill(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project: Option<String>,
    focus_hint: Option<String>,
    engine: Option<String>,
) -> Result<SelfHealResult, String> {
    let data_dir = state.data_dir.clone();
    let claimed = state.automation.begin_manual_task(
        &app,
        &state.store,
        "curating",
        "正在总结工作流 Skill…",
    );
    let res = tauri::async_runtime::spawn_blocking(move || {
        curator::synthesize_workflow_skill(
            data_dir,
            project.as_deref(),
            focus_hint.as_deref(),
            engine.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("后台提炼工作流 Skill 任务异常: {e}"));
    state
        .automation
        .finish_manual_task(&app, &state.store, claimed);
    res?
}

#[tauri::command]
async fn get_ingest_state(state: State<'_, AppState>) -> Result<IngestState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.get_ingest_state()
    })
    .await
    .map_err(|e| format!("后台读取采集源状态异常: {e}"))?
}

#[tauri::command]
fn toggle_ingest_source(
    state: State<AppState>,
    source_id: String,
    enabled: bool,
) -> Result<IngestState, String> {
    lock_store(&state)?.toggle_ingest_source(&source_id, enabled)
}

#[tauri::command]
async fn scan_sessions(
    state: State<'_, AppState>,
    sources: Option<Vec<String>>,
) -> Result<ScanSessionsResult, String> {
    let data_dir = state.data_dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        collector::scan_sessions(&data_dir, sources.as_deref())
    })
    .await
    .map_err(|e| format!("后台扫描会话任务异常: {e}"))??;

    // 事件串联：扫描到新线索且已开启自动模式时，立即唤醒流水线接力初筛/提炼
    if res.total_added > 0 {
        let mode = state
            .store
            .lock()
            .ok()
            .and_then(|g| g.get_automation_settings().ok())
            .map(|s| s.mode)
            .unwrap_or_default();
        if mode != "manual" {
            state.automation.request_run("scan_event");
        }
    }
    Ok(res)
}

#[tauri::command]
async fn list_curator_engines(state: State<'_, AppState>) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("探测本机总编引擎异常: {e}"))?
}

#[tauri::command]
async fn save_curator_engine(
    state: State<'_, AppState>,
    config: CuratorEngineConfigInput,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    let automation = state.automation.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        let eid = config.id.clone();
        store.save_curator_engine_override(&config)?;
        let _ = curator::EngineCooldownStore::clear(&store, Some(&eid));
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("保存提炼引擎配置异常: {e}"))??;
    automation.reset_backoff();
    Ok(res)
}

#[tauri::command]
async fn delete_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    let automation = state.automation.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.delete_curator_engine_override(&engine_id)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("删除或重置提炼引擎异常: {e}"))??;
    automation.reset_backoff();
    Ok(res)
}

#[tauri::command]
async fn set_default_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    let automation = state.automation.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.set_default_curator_engine(&engine_id)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("设置默认提炼引擎异常: {e}"))??;
    automation.reset_backoff();
    Ok(res)
}

#[tauri::command]
async fn discover_curator_engine_models(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<Vec<CuratorModelOption>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        curator::discover_curator_engine_models(data_dir, &engine_id)
    })
    .await
    .map_err(|e| format!("发现模型列表异常: {e}"))?
}

#[tauri::command]
async fn test_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<CuratorEngineTestResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || curator::test_curator_engine(data_dir, &engine_id))
        .await
        .map_err(|e| format!("测试模型连接异常: {e}"))?
}

#[tauri::command]
async fn test_model_slot(
    state: State<'_, AppState>,
    role: String,
) -> Result<CuratorEngineTestResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || curator::test_model_slot(data_dir, &role))
        .await
        .map_err(|e| format!("测试模型槽位异常: {e}"))?
}

#[tauri::command]
async fn list_engine_cooldowns(
    state: State<'_, AppState>,
) -> Result<Vec<EngineCooldownInfo>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        Ok(curator::EngineCooldownStore::list_active(&store))
    })
    .await
    .map_err(|e| format!("后台读取引擎冷却状态失败: {e}"))?
}

#[tauri::command]
fn clear_engine_cooldown(
    state: State<AppState>,
    engine_id: Option<String>,
) -> Result<Vec<EngineCooldownInfo>, String> {
    let store = lock_store(&state)?;
    curator::EngineCooldownStore::clear(&store, engine_id.as_deref())?;
    state.automation.reset_backoff();
    Ok(curator::EngineCooldownStore::list_active(&store))
}

#[tauri::command]
async fn list_project_mappings(state: State<'_, AppState>) -> Result<Vec<ProjectRuleGroup>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.list_project_mappings()
    })
    .await
    .map_err(|e| format!("后台读取项目映射异常: {e}"))?
}

#[tauri::command]
fn add_project_path(
    state: State<AppState>,
    project: String,
    dir_path: String,
) -> Result<ProjectRuleGroup, String> {
    lock_store(&state)?.add_project_path(&project, &dir_path)
}

#[tauri::command]
fn remove_project_path(state: State<AppState>, id: i64) -> Result<(), String> {
    lock_store(&state)?.remove_project_path(id)
}

#[tauri::command]
fn rename_project(
    state: State<AppState>,
    old_project: String,
    new_project: String,
) -> Result<(), String> {
    lock_store(&state)?.rename_project(&old_project, &new_project)
}

#[tauri::command]
async fn discover_git_repos(
    state: State<'_, AppState>,
    root_dir: Option<String>,
    max_depth: Option<usize>,
) -> Result<Vec<DiscoveredRepo>, String> {
    let data_dir = state.data_dir.clone();
    let depth = max_depth.unwrap_or(3);
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.discover_git_repos(root_dir.as_deref(), depth)
    })
    .await
    .map_err(|e| format!("后台扫描 Git 仓库任务异常: {e}"))?
}

#[tauri::command]
async fn pick_directory() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            use std::process::Command;

            const CREATE_NO_WINDOW: u32 = 0x08000000;
            let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.FolderBrowserDialog
$dlg.Description = '选择要绑定到项目的目录（Git 仓库或普通目录）'
$dlg.ShowNewFolderButton = $false
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Write($dlg.SelectedPath)
}
"#;
            let output = Command::new("powershell.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
                .output()
                .map_err(|e| format!("打开目录选择框失败: {e}"))?;

            if !output.status.success() {
                let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(if err.is_empty() {
                    "打开系统目录选择框失败".to_string()
                } else {
                    format!("打开系统目录选择框失败: {err}")
                });
            }
            let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if selected.is_empty() {
                Ok(None)
            } else {
                Ok(Some(normalize_dir_path(&selected)))
            }
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;

            let output = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    r#"POSIX path of (choose folder with prompt "选择要绑定的项目目录")"#,
                ])
                .output()
                .map_err(|e| format!("无法启动系统目录选择框: {e}"))?;

            if !output.status.success() {
                let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if err.contains("User canceled") || err.contains("-128") {
                    return Ok(None);
                }
                return Err(if err.is_empty() {
                    "打开系统目录选择框失败".to_string()
                } else {
                    format!("打开系统目录选择框失败: {err}")
                });
            }
            let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if selected.is_empty() {
                Ok(None)
            } else {
                Ok(Some(normalize_dir_path(&selected)))
            }
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            Ok(None)
        }
    })
    .await
    .map_err(|e| format!("目录选择任务异常: {e}"))?
}

#[tauri::command]
fn restore_clue(state: State<AppState>, clue_id: String) -> Result<Clue, String> {
    lock_store(&state)?.restore_clue(&clue_id)
}

#[tauri::command]
async fn triage_clues(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    clue_ids: Option<Vec<String>>,
    project: Option<String>,
    max_batch: Option<usize>,
    run_id: Option<String>,
) -> Result<TriageResult, String> {
    let data_dir = state.data_dir.clone();
    let started_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let triage_t0 = std::time::Instant::now();
    let run_key = run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Some(ref key) = run_key {
        if let Ok(mut map) = state.curate_cancel.lock() {
            map.insert(key.clone(), cancel_flag.clone());
        }
    }

    let app_handle = app.clone();
    let progress_sink: curator::TriageProgressSink = Arc::new(move |ev| {
        let _ = app_handle.emit("sevo:triage-progress", ev);
    });
    let run_key_for_task = run_key.clone();
    let cancel_for_task = cancel_flag.clone();

    let claimed = state.automation.begin_manual_task(
        &app,
        &state.store,
        "triaging",
        "正在执行快模型初筛线索…",
    );

    let res = tauri::async_runtime::spawn_blocking(move || {
        curator::triage_pending_clues_with_progress(
            data_dir,
            clue_ids,
            project,
            max_batch,
            run_key_for_task.as_deref(),
            Some(progress_sink),
            Some(cancel_for_task),
        )
    })
    .await
    .map_err(|e| format!("后台快模型初筛任务异常: {e}"));

    if let Some(ref key) = run_key {
        if let Ok(mut map) = state.curate_cancel.lock() {
            map.remove(key);
        }
    }
    state
        .automation
        .finish_manual_task(&app, &state.store, claimed);

    let final_res = res?;
    let triage_duration_ms = triage_t0.elapsed().as_millis() as u64;
    let finished_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let cancelled = cancel_flag.load(Ordering::SeqCst);
    let log_entry = match &final_res {
        Ok(r) if r.scanned_count > 0 => Some(AutomationRunLog {
            id: format!("run-{}", chrono::Local::now().timestamp_millis()),
            started_at,
            finished_at: finished_at.clone(),
            trigger: "manual_triage".to_string(),
            ok: true,
            summary: if r.switched_from.is_some() {
                format!(
                    "手动初筛 {} 条 · 留 {} / 归 {} · 主用受限已切备用",
                    r.scanned_count, r.kept_count, r.dismissed_count
                )
            } else {
                format!(
                    "手动初筛 {} 条 · 留 {} / 归 {}",
                    r.scanned_count, r.kept_count, r.dismissed_count
                )
            },
            scanned_added: 0,
            triaged_kept: r.kept_count,
            triaged_dismissed: r.dismissed_count,
            proposals_created: 0,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: r.engine_used.clone(),
            quality_engine_used: String::new(),
            error: String::new(),
            steps: vec![RunPipelineStep {
                stage: "triage".to_string(),
                title: "快模型初筛".to_string(),
                status: "ok".to_string(),
                duration_ms: triage_duration_ms,
                engine_used: r.engine_used.clone(),
                switched_from: r.switched_from.clone().unwrap_or_default(),
                summary: format!(
                    "处理 {} 条线索 · 保留 {} 条 · 归档 {} 条",
                    r.scanned_count, r.kept_count, r.dismissed_count
                ),
                context_hints: r.context_hints.clone(),
                items: r.step_items.clone(),
            }],
        }),
        Err(err) if !cancelled && !curator::is_busy_conflict_error(err) => Some(AutomationRunLog {
            id: format!("run-{}", chrono::Local::now().timestamp_millis()),
            started_at,
            finished_at: finished_at.clone(),
            trigger: "manual_triage".to_string(),
            ok: false,
            summary: format!("快模型初筛失败：{err}"),
            scanned_added: 0,
            triaged_kept: 0,
            triaged_dismissed: 0,
            proposals_created: 0,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: String::new(),
            quality_engine_used: String::new(),
            error: err.clone(),
            steps: vec![RunPipelineStep {
                stage: "triage".to_string(),
                title: "快模型初筛".to_string(),
                status: "error".to_string(),
                duration_ms: triage_duration_ms,
                engine_used: String::new(),
                switched_from: String::new(),
                summary: err.clone(),
                context_hints: Vec::new(),
                items: Vec::new(),
            }],
        }),
        _ => None,
    };
    if let Some(entry) = log_entry {
        let mut updated_logs = None;
        if let Ok(guard) = state.store.lock() {
            if let Ok(logs) = guard.append_automation_run_log(entry) {
                updated_logs = Some(logs);
            }
        }
        if let Some(logs) = updated_logs {
            state.automation.update_and_emit(&app, &state.store, |rt| {
                rt.recent_runs = logs;
                rt.last_run_at = finished_at;
            });
        }
    }

    final_res
}

#[tauri::command]
async fn curate_clues(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    clue_ids: Option<Vec<String>>,
    engine: Option<String>,
    run_id: Option<String>,
) -> Result<CurateResult, String> {
    let data_dir = state.data_dir.clone();
    let started_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let curate_t0 = std::time::Instant::now();
    let run_id = run_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("curate-{}", chrono::Local::now().timestamp_millis()));

    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut map = state
            .curate_cancel
            .lock()
            .map_err(|_| "内部状态锁异常，请重试".to_string())?;
        map.insert(run_id.clone(), cancel_flag.clone());
    }
    let cancel_registry = state.curate_cancel.clone();
    let run_id_for_task = run_id.clone();
    let app_for_sink = app.clone();
    let cancel_for_task = cancel_flag.clone();

    let claimed = state.automation.begin_manual_task(
        &app,
        &state.store,
        "curating",
        "正在执行总编提炼提案…",
    );

    let result = tauri::async_runtime::spawn_blocking(move || {
        let sink: curator::CurateProgressSink = Arc::new(move |event: CurateProgressEvent| {
            let _ = app_for_sink.emit("sevo:curate-progress", &event);
        });
        curator::curate_clues_with_cli(
            data_dir,
            clue_ids,
            engine,
            Some(run_id_for_task),
            Some(sink),
            Some(cancel_for_task),
        )
    })
    .await
    .map_err(|e| format!("后台总编提炼任务异常: {e}"));

    if let Ok(mut map) = cancel_registry.lock() {
        map.remove(&run_id);
    }
    state
        .automation
        .finish_manual_task(&app, &state.store, claimed);

    let result = result?;
    let curate_duration_ms = curate_t0.elapsed().as_millis() as u64;
    let finished_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let cancelled = cancel_flag.load(Ordering::SeqCst);
    let log_entry = match &result {
        Ok(r) if r.processed_count > 0 || r.created_proposal_count > 0 => Some(AutomationRunLog {
            id: format!("run-{}", chrono::Local::now().timestamp_millis()),
            started_at,
            finished_at: finished_at.clone(),
            trigger: "manual_curate".to_string(),
            ok: true,
            summary: {
                let base = if r.created_proposal_count > 0 {
                    format!(
                        "手动提炼 {} 条线索 · 生成 {} 条待审提案",
                        r.processed_count, r.created_proposal_count
                    )
                } else {
                    format!(
                        "手动提炼 {} 条线索 · 归档 {} 条无需成稿",
                        r.processed_count, r.dismissed_count
                    )
                };
                if r.switched_from.is_some() {
                    format!("{base} · 主用受限已切备用")
                } else {
                    base
                }
            },
            scanned_added: 0,
            triaged_kept: 0,
            triaged_dismissed: r.dismissed_count,
            proposals_created: r.created_proposal_count,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: String::new(),
            quality_engine_used: r.engine_used.clone(),
            error: String::new(),
            steps: vec![RunPipelineStep {
                stage: "curate".to_string(),
                title: "主力模型提炼与合并".to_string(),
                status: "ok".to_string(),
                duration_ms: curate_duration_ms,
                engine_used: r.engine_used.clone(),
                switched_from: r.switched_from.clone().unwrap_or_default(),
                summary: if r.created_proposal_count > 0 {
                    format!(
                        "处理 {} 条线索 · 生成 {} 条提案 · 归档 {} 条",
                        r.processed_count, r.created_proposal_count, r.dismissed_count
                    )
                } else {
                    format!(
                        "处理 {} 条线索 · 归档 {} 条无需成稿",
                        r.processed_count, r.dismissed_count
                    )
                },
                context_hints: r.context_hints.clone(),
                items: r.step_items.clone(),
            }],
        }),
        Err(err) if !cancelled && !curator::is_busy_conflict_error(err) => Some(AutomationRunLog {
            id: format!("run-{}", chrono::Local::now().timestamp_millis()),
            started_at,
            finished_at: finished_at.clone(),
            trigger: "manual_curate".to_string(),
            ok: false,
            summary: format!("高质量提炼失败：{err}"),
            scanned_added: 0,
            triaged_kept: 0,
            triaged_dismissed: 0,
            proposals_created: 0,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: String::new(),
            quality_engine_used: String::new(),
            error: err.clone(),
            steps: vec![RunPipelineStep {
                stage: "curate".to_string(),
                title: "主力模型提炼与合并".to_string(),
                status: "error".to_string(),
                duration_ms: curate_duration_ms,
                engine_used: String::new(),
                switched_from: String::new(),
                summary: err.clone(),
                context_hints: Vec::new(),
                items: Vec::new(),
            }],
        }),
        _ => None,
    };
    if let Some(entry) = log_entry {
        let mut updated_logs = None;
        if let Ok(guard) = state.store.lock() {
            if let Ok(logs) = guard.append_automation_run_log(entry) {
                updated_logs = Some(logs);
            }
        }
        if let Some(logs) = updated_logs {
            state.automation.update_and_emit(&app, &state.store, |rt| {
                rt.recent_runs = logs;
                rt.last_run_at = finished_at;
            });
        }
    }

    result
}

#[tauri::command]
async fn suggest_project_organization(
    state: State<'_, AppState>,
    root_dir: Option<String>,
    engine: Option<String>,
) -> Result<ProjectOrganizePlan, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        curator::suggest_project_organization(data_dir, root_dir, engine)
    })
    .await
    .map_err(|e| format!("后台 AI 项目整理任务异常: {e}"))?
}

#[tauri::command]
async fn get_p2p_state(state: State<'_, AppState>) -> Result<P2pState, String> {
    state.p2p.get_p2p_state().await
}

#[tauri::command]
async fn update_p2p_settings(
    state: State<'_, AppState>,
    enabled: bool,
    lan_only: bool,
    device_name: String,
) -> Result<P2pState, String> {
    state
        .p2p
        .update_p2p_settings(enabled, lan_only, device_name)
        .await
}

#[tauri::command]
async fn create_pairing_ticket(
    state: State<'_, AppState>,
    role: String,
    projects: Option<Vec<String>>,
    space_mode: Option<String>,
    invitee_role: Option<String>,
) -> Result<PairingTicketInfo, String> {
    state
        .p2p
        .create_pairing_ticket(role, projects, space_mode, invitee_role)
        .await
}

#[tauri::command]
async fn update_peer_shared_projects(
    state: State<'_, AppState>,
    endpoint_id: String,
    projects: Vec<String>,
) -> Result<P2pState, String> {
    state
        .p2p
        .update_peer_shared_projects(endpoint_id, projects)
        .await
}

#[tauri::command]
async fn accept_pairing_ticket(
    state: State<'_, AppState>,
    ticket: String,
) -> Result<SyncPeerResult, String> {
    state.p2p.accept_pairing_ticket(ticket).await
}

#[tauri::command]
async fn sync_peer(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<SyncPeerResult, String> {
    state.p2p.sync_peer(endpoint_id).await
}

#[tauri::command]
async fn sync_all_peers(state: State<'_, AppState>) -> Result<Vec<SyncPeerResult>, String> {
    state.p2p.sync_all_peers().await
}

#[tauri::command]
async fn remove_trusted_peer(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<P2pState, String> {
    state.p2p.remove_trusted_peer(endpoint_id).await
}

#[tauri::command]
fn get_update_state(state: State<'_, AppState>) -> updater::UpdateStateSnapshot {
    state.updater.snapshot(state.automation.is_running())
}

#[tauri::command]
async fn check_for_updates(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    manual: Option<bool>,
) -> Result<updater::UpdateStateSnapshot, String> {
    let updater = state.updater.clone();
    let running = state.automation.is_running();
    updater
        .check_for_updates(&app, manual.unwrap_or(true), running)
        .await
}

#[tauri::command]
async fn download_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<updater::UpdateStateSnapshot, String> {
    let updater = state.updater.clone();
    let running = state.automation.is_running();
    updater.download_cached(&app, running).await
}

#[tauri::command]
async fn install_update_now(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    stop_busy_tasks: Option<bool>,
) -> Result<updater::UpdateStateSnapshot, String> {
    if stop_busy_tasks.unwrap_or(false) {
        let _ = state.automation.request_stop();
        if let Ok(map) = state.curate_cancel.lock() {
            for flag in map.values() {
                flag.store(true, Ordering::SeqCst);
            }
        }
        // 给正在停止的任务最多 3 秒释放锁
        for _ in 0..15 {
            if !state.automation.is_running() && !curator::is_curator_busy() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }
    let updater = state.updater.clone();
    let p2p = state.p2p.clone();
    let quitting = state.quitting.clone();
    let running = state.automation.is_running();
    updater
        .install_ready(&app, &p2p, &quitting, "manual", running)
        .await?;
    Ok(updater.snapshot(state.automation.is_running()))
}

#[tauri::command]
fn snooze_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> updater::UpdateStateSnapshot {
    state.updater.snooze(&app, state.automation.is_running())
}

#[tauri::command]
fn set_update_preferences(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    auto_download: Option<bool>,
    auto_install: Option<bool>,
) -> updater::UpdateStateSnapshot {
    state.updater.set_preferences(
        &app,
        auto_download,
        auto_install,
        state.automation.is_running(),
    )
}

#[tauri::command]
async fn get_agent_hub_state(
    state: State<'_, AppState>,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::get_agent_hub_state(&data_dir))
        .await
        .map_err(|e| format!("后台读取 Agent 接入状态异常: {e}"))
}

#[tauri::command]
async fn toggle_agent_hooks(
    state: State<'_, AppState>,
    agent_id: String,
    enabled: bool,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        agent_hub::toggle_agent_hooks(&data_dir, &agent_id, enabled)
    })
    .await
    .map_err(|e| format!("后台切换 Agent Hook 异常: {e}"))?
}

#[tauri::command]
async fn toggle_agent_memory_takeover(
    state: State<'_, AppState>,
    agent_id: String,
    enabled: bool,
    disable_native_auto_memory: Option<bool>,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        agent_hub::toggle_agent_memory_takeover(
            &data_dir,
            &agent_id,
            enabled,
            disable_native_auto_memory,
        )
    })
    .await
    .map_err(|e| format!("后台切换记忆接管异常: {e}"))?
}

#[tauri::command]
async fn toggle_agent_sevo_mcp(
    state: State<'_, AppState>,
    agent_id: String,
    enabled: bool,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        agent_hub::toggle_agent_sevo_mcp(&data_dir, &agent_id, enabled)
    })
    .await
    .map_err(|e| format!("后台切换 Sevo MCP 异常: {e}"))?
}

#[tauri::command]
async fn import_existing_mcps(
    state: State<'_, AppState>,
) -> Result<agent_hub::ImportMcpsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::import_existing_mcps(&data_dir))
        .await
        .map_err(|e| format!("后台导入 MCP 配置异常: {e}"))?
}

#[tauri::command]
async fn save_mcp_server(
    state: State<'_, AppState>,
    input: agent_hub::McpServerConfigInput,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::save_mcp_server(&data_dir, input))
        .await
        .map_err(|e| format!("后台保存 MCP 服务异常: {e}"))?
}

#[tauri::command]
async fn delete_mcp_server(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::delete_mcp_server(&data_dir, &server_id))
        .await
        .map_err(|e| format!("后台删除 MCP 服务异常: {e}"))?
}

#[tauri::command]
async fn sync_mcps_to_agents(
    state: State<'_, AppState>,
    agent_ids: Option<Vec<String>>,
) -> Result<agent_hub::SyncMcpsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::sync_mcps_to_agents(&data_dir, agent_ids))
        .await
        .map_err(|e| format!("后台同步 MCP 到 Agent 异常: {e}"))?
}

#[tauri::command]
async fn save_custom_agent(
    state: State<'_, AppState>,
    input: agent_catalog::CustomAgentInput,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::save_custom_agent(&data_dir, input))
        .await
        .map_err(|e| format!("后台保存自定义 Agent 异常: {e}"))?
}

#[tauri::command]
async fn delete_custom_agent(
    state: State<'_, AppState>,
    agent_id: String,
) -> Result<agent_hub::AgentHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || agent_hub::delete_custom_agent(&data_dir, &agent_id))
        .await
        .map_err(|e| format!("后台删除自定义 Agent 异常: {e}"))?
}

#[tauri::command]
async fn get_skill_hub_state(
    state: State<'_, AppState>,
) -> Result<skill_hub::SkillHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::get_skill_hub_state(&data_dir, &store)
    })
    .await
    .map_err(|e| format!("后台盘点 Skills 中心异常: {e}"))?
}

#[tauri::command]
async fn read_workflow_skill(
    state: State<'_, AppState>,
    slug: String,
) -> Result<skill_hub::WorkflowSkillDetail, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || skill_hub::read_workflow_skill(&data_dir, &slug))
        .await
        .map_err(|e| format!("后台读取工作流 Skill 异常: {e}"))?
}

#[tauri::command]
async fn adopt_skill(
    state: State<'_, AppState>,
    input: skill_hub::AdoptSkillInput,
) -> Result<skill_hub::SkillHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::adopt_skill(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台收编工作流 Skill 异常: {e}"))?
}

#[tauri::command]
async fn save_workflow_skill(
    state: State<'_, AppState>,
    input: skill_hub::SaveWorkflowSkillInput,
) -> Result<skill_hub::SkillHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::save_workflow_skill(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台保存工作流 Skill 异常: {e}"))?
}

#[tauri::command]
async fn update_workflow_skill_distribution(
    state: State<'_, AppState>,
    input: skill_hub::UpdateSkillDistributionInput,
) -> Result<skill_hub::SkillHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::update_workflow_skill_distribution(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台更新工作流 Skill 分发设置异常: {e}"))?
}

#[tauri::command]
async fn update_external_workflow_skill(
    state: State<'_, AppState>,
    input: skill_hub::UpdateExternalSkillInput,
) -> Result<skill_hub::ExternalSkillUpdateResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        skill_hub::update_external_workflow_skill(&data_dir, input)
    })
    .await
    .map_err(|e| format!("后台更新外部 Skill 异常: {e}"))?
}

#[tauri::command]
async fn release_workflow_skill(
    state: State<'_, AppState>,
    slug: String,
    delete_canonical: Option<bool>,
) -> Result<skill_hub::SkillHubState, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::release_workflow_skill(
            &data_dir,
            &store,
            &slug,
            delete_canonical.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("后台解除托管 Skill 异常: {e}"))?
}

#[tauri::command]
async fn delete_workflow_skill(
    state: State<'_, AppState>,
    input: skill_hub::DeleteWorkflowSkillInput,
) -> Result<skill_hub::SkillDeleteResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::delete_workflow_skill(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台删除托管工作流 Skill 异常: {e}"))?
}

#[tauri::command]
async fn delete_unmanaged_skill_locations(
    state: State<'_, AppState>,
    input: skill_hub::DeleteUnmanagedSkillInput,
) -> Result<skill_hub::SkillDeleteResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::delete_unmanaged_skill_locations(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台删除未托管 Skill 目录异常: {e}"))?
}

#[tauri::command]
async fn batch_adopt_unmanaged_skills(
    state: State<'_, AppState>,
    input: skill_hub::BatchAdoptUnmanagedSkillsInput,
) -> Result<skill_hub::BatchAdoptUnmanagedSkillsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::batch_adopt_unmanaged_skills(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台批量接入未托管 Skill 异常: {e}"))?
}

#[tauri::command]
async fn batch_update_external_skills(
    state: State<'_, AppState>,
    input: skill_hub::BatchUpdateExternalSkillsInput,
) -> Result<skill_hub::BatchUpdateExternalSkillsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        skill_hub::batch_update_external_skills(&data_dir, input)
    })
    .await
    .map_err(|e| format!("后台批量更新外部 Skill 异常: {e}"))?
}

#[tauri::command]
async fn batch_delete_workflow_skills(
    state: State<'_, AppState>,
    input: skill_hub::BatchDeleteWorkflowSkillsInput,
) -> Result<skill_hub::BatchDeleteSkillsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::batch_delete_workflow_skills(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台批量删除托管工作流 Skill 异常: {e}"))?
}

#[tauri::command]
async fn batch_delete_unmanaged_skills(
    state: State<'_, AppState>,
    input: skill_hub::BatchDeleteUnmanagedSkillsInput,
) -> Result<skill_hub::BatchDeleteSkillsResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::batch_delete_unmanaged_skills(&data_dir, &store, input)
    })
    .await
    .map_err(|e| format!("后台批量删除未托管 Skill 异常: {e}"))?
}

#[tauri::command]
async fn sync_all_skills_multi_agent(
    state: State<'_, AppState>,
    project_index_target_agents: Option<Vec<String>>,
) -> Result<skill_hub::SkillSyncMultiResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir.clone())?;
        skill_hub::sync_all_skills_multi_agent(&data_dir, &store, project_index_target_agents)
    })
    .await
    .map_err(|e| format!("后台多端同步 Skills 异常: {e}"))?
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.updater.set_window_visible(true);
        state.updater.set_window_focused(true);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        let _ = window.emit("sevo:window-visibility", true);
    }
}

fn read_main_window_activity(app: &tauri::AppHandle) -> (bool, bool) {
    match app.get_webview_window("main") {
        Some(w) => {
            let visible_not_min =
                w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false);
            let focused = w.is_focused().unwrap_or(false);
            (visible_not_min, focused)
        }
        None => (false, false),
    }
}

fn should_install_on_quit(
    updater: &updater::UpdaterController,
    automation_running: bool,
) -> bool {
    let snap = updater.snapshot(automation_running);
    !snap.is_dev_build
        && snap.auto_install
        && updater.is_ready_to_install()
        && !snap.busy_blocked
}

fn spawn_install_on_quit_and_exit(
    app_exit: tauri::AppHandle,
    updater: Arc<updater::UpdaterController>,
    p2p: Arc<P2pManager>,
    quitting_flag: Arc<AtomicBool>,
) {
    tauri::async_runtime::spawn(async move {
        if updater
            .install_ready(&app_exit, &p2p, &quitting_flag, "on_quit", false)
            .await
            .is_ok()
        {
            return;
        }
        // install_ready 失败时会复位 quitting_flag，这里兜底重新置 true 防止退出被 ExitRequested 再次拦截
        quitting_flag.store(true, Ordering::SeqCst);
        p2p.stop_runtime().await;
        app_exit.exit(0);
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    updater::cleanup_stale_windows_mcp_backups();
    let data_dir = resolve_data_dir();
    let current_version = env!("CARGO_PKG_VERSION").to_string();

    // Windows 退出即升完成后 NSIS /S /R 会短暂拉起新版本：检测一次性标记后立即验活并静默退出
    if updater::take_startup_marker(&data_dir, updater::EXIT_AFTER_UPGRADE_MARKER) {
        let mut prefs = updater::load_prefs(&data_dir);
        if prefs.pending_upgrade_version == current_version {
            prefs.pending_upgrade_version.clear();
            updater::save_prefs(&data_dir, &prefs);
        }
        return;
    }

    let relaunch_hidden = updater::take_startup_marker(&data_dir, updater::RELAUNCH_HIDDEN_MARKER);
    let updater_ctrl = Arc::new(updater::UpdaterController::new(
        data_dir.clone(),
        current_version,
    ));
    let updater_bg = updater_ctrl.clone();
    let updater_tray = updater_ctrl.clone();
    let updater_window = updater_ctrl.clone();
    let updater_run = updater_ctrl.clone();

    let store = Arc::new(Mutex::new(
        SevoStore::open(data_dir.clone()).expect("初始化 Sevo 本地存储失败"),
    ));
    let initial_run_logs = store
        .lock()
        .ok()
        .and_then(|g| g.list_automation_run_logs().ok())
        .unwrap_or_default();
    let automation = Arc::new(AutomationController::new(initial_run_logs));
    let automation_bg = automation.clone();
    let automation_upd = automation.clone();
    let automation_tray = automation.clone();
    let automation_run = automation.clone();

    let p2p = Arc::new(P2pManager::new(store.clone()));
    let p2p_boot = p2p.clone();
    let p2p_tray = p2p.clone();
    let p2p_auto = p2p.clone();
    let p2p_upd = p2p.clone();
    let p2p_run = p2p.clone();
    let store_auto = store.clone();
    let data_dir_tray = data_dir.clone();
    let data_dir_auto = data_dir.clone();
    let quitting = Arc::new(AtomicBool::new(false));
    let quitting_window = quitting.clone();
    let quitting_tray = quitting.clone();
    let quitting_upd = quitting.clone();
    let quitting_run = quitting.clone();
    let minimized_window = Arc::new(AtomicBool::new(false));

    let builder = tauri::Builder::default();
    // 单实例锁：重复启动时聚焦已有窗口，避免多进程争抢 SQLite 与 P2P 端口
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        show_main_window(app);
    }));

    let app = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(AppState {
            data_dir,
            store,
            p2p,
            automation,
            updater: updater_ctrl,
            quitting,
            curate_cancel: Arc::new(Mutex::new(HashMap::new())),
        })
        .setup(move |app| {
            // 若由托盘闲置自动无感升级重启而来，保持窗口静默隐藏在托盘
            if relaunch_hidden {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                    let _ = window.emit("sevo:window-visibility", false);
                }
                updater_bg.set_window_visible(false);
            } else {
                updater_bg.set_window_visible(true);
            }

            let p2p_start = p2p_boot.clone();
            tauri::async_runtime::spawn(async move {
                let _ = p2p_start.start_if_enabled().await;
            });

            // 升级或冷启动时原地重刷已接入 Harness 的 Hook 配置，清理旧版盘中盲塞钩子
            let hook_refresh_dir = data_dir_auto.clone();
            tauri::async_runtime::spawn(async move {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    agent_hub::refresh_installed_agent_hooks(&hook_refresh_dir)
                })
                .await;
            });

            // 后台清理系统临时目录中超过 10 分钟的历史 Sevo-*-updater-* 安装包残留
            tauri::async_runtime::spawn(async move {
                let _ = tauri::async_runtime::spawn_blocking(
                    updater::cleanup_stale_updater_temp_dirs,
                )
                .await;
            });

            // 监听外部 Agent Hook（Stop / PreCompact / SessionEnd）写入的事件队列，5 秒内实时唤醒采集与清仓流
            let hook_watch_dir = data_dir_auto.clone();
            let hook_watch_auto = automation_bg.clone();
            let hook_watch_store = store_auto.clone();
            tauri::async_runtime::spawn(async move {
                let mut last_fp = agent_hub::hook_events_fingerprint(&hook_watch_dir);
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    let cur_fp = agent_hub::hook_events_fingerprint(&hook_watch_dir);
                    if cur_fp.is_some() && cur_fp != last_fp {
                        last_fp = cur_fp;
                        let mode = hook_watch_store
                            .lock()
                            .ok()
                            .and_then(|g| g.get_automation_settings().ok())
                            .map(|s| s.mode)
                            .unwrap_or_else(|| "manual".to_string());
                        if mode != "manual" {
                            let _ = hook_watch_auto.request_run("hook_event");
                        }
                    }
                }
            });

            // 后台无感升级调度器：15s 启动验活 + 冷启动静默必查 + 45m 巡检与 ready 态无损换新包 + 双层闲置全自动静默升级
            let upd_app = app.handle().clone();
            let upd_ctrl = updater_bg.clone();
            let upd_auto = automation_upd.clone();
            let upd_p2p = p2p_upd.clone();
            let upd_quit = quitting_upd.clone();
            tauri::async_runtime::spawn(async move {
                // 稳定运行 15 秒后确认本次升级健康，清除 pending_upgrade_version
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                upd_ctrl.mark_startup_healthy();

                // 启动约 30 秒后开始首次静默巡检（开发构建跳过后台自动巡检，仅响应手动检查）
                let is_dev = cfg!(debug_assertions);
                let mut first_round = true;
                loop {
                    let (visible_not_min, focused) = read_main_window_activity(&upd_app);
                    upd_ctrl.sync_window_activity(visible_not_min, focused);

                    if !is_dev {
                        if first_round {
                            first_round = false;
                            upd_ctrl
                                .wait_for_wake_or(std::time::Duration::from_millis(15_000))
                                .await;
                            let (visible_not_min, focused) = read_main_window_activity(&upd_app);
                            upd_ctrl.sync_window_activity(visible_not_min, focused);
                            if upd_ctrl.should_check_on_cold_start() {
                                let _ = upd_ctrl
                                    .check_for_updates(&upd_app, false, upd_auto.is_running())
                                    .await;
                            }
                        }
                        if upd_ctrl.next_delay_ms() == 0 {
                            let _ = upd_ctrl
                                .check_for_updates(&upd_app, false, upd_auto.is_running())
                                .await;
                        }

                        // 若更新包已下载验签就绪，检查是否满足隐藏/最小化 10 分钟或后台失焦 15 分钟全自动静默升级护栏
                        if upd_ctrl.is_ready_to_install() {
                            let (visible_not_min, focused) = read_main_window_activity(&upd_app);
                            if upd_ctrl.should_auto_install_now(
                                visible_not_min,
                                focused,
                                upd_auto.is_running(),
                            ) {
                                let _ = upd_ctrl
                                    .install_ready(
                                        &upd_app,
                                        &upd_p2p,
                                        &upd_quit,
                                        "silent_idle",
                                        upd_auto.is_running(),
                                    )
                                    .await;
                            }
                        }
                    }
                    // 每 60 秒唤醒一次评估闲置时长与下一次巡检窗口
                    upd_ctrl
                        .wait_for_wake_or(std::time::Duration::from_secs(60))
                        .await;
                }
            });

            // 事件串联 + 清仓流 + 可观测后台自动化调度器
            let auto_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut last_pipeline = std::time::Instant::now();
                let mut last_sync = std::time::Instant::now();
                let mut backoff = AutomationBackoffState::new(
                    automation_bg.backoff_reset_epoch.load(Ordering::SeqCst),
                );
                loop {
                    backoff.sync_reset(automation_bg.backoff_reset_epoch.load(Ordering::SeqCst));
                    let settings_opt = store_auto
                        .lock()
                        .ok()
                        .map(|guard| guard.get_automation_settings().unwrap_or_default());
                    let Some(settings) = settings_opt else {
                        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                        continue;
                    };

                    // 更新下次巡检时间提示
                    let next_run_hint = if settings.mode == "manual" {
                        String::new()
                    } else {
                        let interval_secs = settings.scan_interval_mins as u64 * 60;
                        let remain = interval_secs
                            .saturating_sub(last_pipeline.elapsed().as_secs())
                            .max(backoff.remaining_secs(std::time::Instant::now()));
                        (chrono::Local::now() + chrono::Duration::seconds(remain as i64))
                            .format("%H:%M")
                            .to_string()
                    };
                    if let Ok(mut rt) = automation_bg.runtime.lock() {
                        rt.next_run_at = next_run_hint;
                    }

                    tokio::select! {
                        _ = automation_bg.wake_notify.notified() => {},
                        _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {},
                    }

                    let settings = match store_auto.lock() {
                        Ok(guard) => guard.get_automation_settings().unwrap_or_default(),
                        Err(_) => continue,
                    };
                    backoff.sync_reset(automation_bg.backoff_reset_epoch.load(Ordering::SeqCst));

                    let explicit_trigger = automation_bg
                        .pending_trigger
                        .lock()
                        .ok()
                        .and_then(|mut g| g.take());

                    let scheduled_due = settings.mode != "manual"
                        && last_pipeline.elapsed()
                            >= std::time::Duration::from_secs(
                                settings.scan_interval_mins as u64 * 60,
                            );

                    let run_trigger = explicit_trigger.or_else(|| {
                        if scheduled_due {
                            Some("auto".to_string())
                        } else {
                            None
                        }
                    });

                    if let Some(trigger) = run_trigger {
                        let now_check = std::time::Instant::now();
                        if !backoff.should_skip(&trigger, now_check)
                            && !curator::is_curator_busy()
                            && !automation_bg.is_running()
                        {
                            let should_run_static_hygiene = should_run_static_hygiene_for_trigger(
                                &trigger,
                                &settings.mode,
                                scheduled_due,
                            );
                            if should_run_static_hygiene {
                                last_pipeline = std::time::Instant::now();
                            }
                            automation_bg.cancel_flag.store(false, Ordering::SeqCst);
                            let cancel_flag = automation_bg.cancel_flag.clone();
                            let started_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

                            let mut scanned_added = 0usize;
                            let mut triaged_kept = 0usize;
                            let mut triaged_dismissed = 0usize;
                            let mut proposals_created = 0usize;
                            let mut auto_applied_count = 0usize;
                            let mut gate_held_count = 0usize;
                            let mut auto_rolled_back_count = 0usize;
                            let mut fast_engine_used = String::new();
                            let mut quality_engine_used = String::new();
                            let mut fallback_switched = false;
                            let mut pause_note = String::new();
                            let mut run_error = String::new();
                            let mut busy_yielded = false;

                            let mut triage_step: Option<RunPipelineStep> = None;
                            let mut audit_step: Option<RunPipelineStep> = None;
                            let mut curate_step: Option<RunPipelineStep> = None;
                            let mut self_heal_step: Option<RunPipelineStep> = None;

                            let mut gate_duration_ms = 0u64;
                            let mut gate_requeued_count = 0usize;
                            let mut gate_items: Vec<RunStepItem> = Vec::new();

                            let push_unique_hint = |hints: &mut Vec<String>, hint: String| {
                                let trimmed = hint.trim();
                                if !trimmed.is_empty() && !hints.iter().any(|h| h == trimmed) {
                                    hints.push(trimmed.to_string());
                                }
                            };

                            let mut run_autonomous_gate = |store_ref: &Arc<Mutex<SevoStore>>,
                                                           app_ref: &tauri::AppHandle,
                                                           applied_acc: &mut usize,
                                                           held_acc: &mut usize| {
                                let t0 = std::time::Instant::now();
                                if let Ok(guard) = store_ref.lock() {
                                    if let Ok(report) = guard.process_autonomous_proposals_detailed() {
                                        gate_duration_ms += t0.elapsed().as_millis() as u64;
                                        *applied_acc += report.applied;
                                        *held_acc += report.held;
                                        gate_requeued_count += report.requeued;
                                        gate_items.extend(report.items);
                                        if report.applied > 0 || report.held > 0 || report.requeued > 0 {
                                            let _ = app_ref.emit("sevo:refresh", "auto");
                                        }
                                    }
                                }
                            };

                            // 阶段 1：扫描本机线索（scan_event 刚扫过则跳过重复扫描）
                            let scan_step: Option<RunPipelineStep> = if trigger != "scan_event" {
                                automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                    rt.running = true;
                                    rt.phase = "scanning".to_string();
                                    rt.detail = "正在扫描本机会话线索…".to_string();
                                    rt.last_error.clear();
                                });
                                let scan_t0 = std::time::Instant::now();
                                let scan_dir = data_dir_auto.clone();
                                match tauri::async_runtime::spawn_blocking(move || {
                                    collector::scan_sessions_with_options(
                                        &scan_dir,
                                        None,
                                        collector::DEFAULT_SESSION_IDLE_SECS,
                                    )
                                })
                                .await
                                {
                                    Ok(Ok(scan)) => {
                                        let elapsed_ms = scan_t0.elapsed().as_millis() as u64;
                                        scanned_added = scan.total_added;
                                        let total_sources = scan.sources.len();
                                        let total_files: usize =
                                            scan.sources.iter().map(|s| s.scanned_files).sum();
                                        let items: Vec<RunStepItem> = scan
                                            .sources
                                            .iter()
                                            .filter(|s| s.added_clues > 0)
                                            .map(|s| RunStepItem {
                                                action: "新采".to_string(),
                                                tone: "info".to_string(),
                                                title: humanize_clue_source(&s.source),
                                                detail: format!(
                                                    "新增 {} 条线索 · 扫描 {} 个文件",
                                                    s.added_clues, s.scanned_files
                                                ),
                                                project: String::new(),
                                            })
                                            .collect();
                                        let summary = if scanned_added > 0 {
                                            format!(
                                                "新采 {scanned_added} 条原始线索，来自 {} 个来源",
                                                items.len()
                                            )
                                        } else {
                                            "扫描完成，暂无新增线索".to_string()
                                        };
                                        if scanned_added > 0 {
                                            let _ = auto_app.emit("sevo:refresh", "auto");
                                        }
                                        Some(RunPipelineStep {
                                            stage: "scan".to_string(),
                                            title: "旁路采集".to_string(),
                                            status: "ok".to_string(),
                                            duration_ms: elapsed_ms,
                                            engine_used: String::new(),
                                            switched_from: String::new(),
                                            summary,
                                            context_hints: vec![format!(
                                                "扫描 {total_sources} 个来源 · {total_files} 个会话文件"
                                            )],
                                            items,
                                        })
                                    }
                                    Ok(Err(e)) => {
                                        let elapsed_ms = scan_t0.elapsed().as_millis() as u64;
                                        run_error = format!("采集失败：{e}");
                                        Some(RunPipelineStep {
                                            stage: "scan".to_string(),
                                            title: "旁路采集".to_string(),
                                            status: "error".to_string(),
                                            duration_ms: elapsed_ms,
                                            engine_used: String::new(),
                                            switched_from: String::new(),
                                            summary: run_error.clone(),
                                            context_hints: Vec::new(),
                                            items: Vec::new(),
                                        })
                                    }
                                    Err(e) => {
                                        let elapsed_ms = scan_t0.elapsed().as_millis() as u64;
                                        run_error = format!("采集任务异常：{e}");
                                        Some(RunPipelineStep {
                                            stage: "scan".to_string(),
                                            title: "旁路采集".to_string(),
                                            status: "error".to_string(),
                                            duration_ms: elapsed_ms,
                                            engine_used: String::new(),
                                            switched_from: String::new(),
                                            summary: run_error.clone(),
                                            context_hints: Vec::new(),
                                            items: Vec::new(),
                                        })
                                    }
                                }
                            } else {
                                automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                    rt.running = true;
                                    rt.phase = "triaging".to_string();
                                    rt.detail = "检测到新线索，正在唤醒快模型初筛…".to_string();
                                    rt.last_error.clear();
                                });
                                Some(RunPipelineStep {
                                    stage: "scan".to_string(),
                                    title: "旁路采集".to_string(),
                                    status: "skipped".to_string(),
                                    duration_ms: 0,
                                    engine_used: String::new(),
                                    switched_from: String::new(),
                                    summary: "由新线索事件直接唤醒，跳过重复扫描".to_string(),
                                    context_hints: Vec::new(),
                                    items: Vec::new(),
                                })
                            };

                            // 阶段 2：快模型分批清仓初筛（full_pipeline / autonomous / 手动立即整理）
                            let should_triage = run_error.is_empty()
                                && !cancel_flag.load(Ordering::SeqCst)
                                && (settings.mode == "full_pipeline"
                                    || settings.mode == "autonomous"
                                    || trigger == "manual");
                            if should_triage {
                                let max_batches = settings.max_triage_batches_per_run.clamp(1, 20);
                                let mut triage_duration_ms = 0u64;
                                let mut triage_batches = 0usize;
                                let mut triage_hints: Vec<String> = Vec::new();
                                let mut triage_items: Vec<RunStepItem> = Vec::new();
                                let mut triage_switched_from = String::new();
                                let mut triage_error = String::new();

                                for batch_idx in 1..=max_batches {
                                    if cancel_flag.load(Ordering::SeqCst) {
                                        pause_note = "已手动停止本轮流水线".to_string();
                                        break;
                                    }
                                    let remaining_untriaged = store_auto
                                        .lock()
                                        .ok()
                                        .and_then(|g| g.list_clues(Some("pending")).ok())
                                        .map(|list| {
                                            list.iter()
                                                .filter(|c| c.triage_status.trim().is_empty())
                                                .count()
                                        })
                                        .unwrap_or(0);
                                    if remaining_untriaged == 0 {
                                        break;
                                    }
                                    automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                        rt.running = true;
                                        rt.phase = "triaging".to_string();
                                        rt.detail = format!(
                                            "快模型初筛第 {batch_idx}/{max_batches} 批 · 剩余 {remaining_untriaged} 条"
                                        );
                                    });
                                    let batch_t0 = std::time::Instant::now();
                                    let triage_dir = data_dir_auto.clone();
                                    let flag_for_batch = cancel_flag.clone();
                                    match tauri::async_runtime::spawn_blocking(move || {
                                        curator::triage_pending_clues(
                                            triage_dir,
                                            None,
                                            None,
                                            None,
                                            Some(flag_for_batch),
                                        )
                                    })
                                    .await
                                    {
                                        Ok(Ok(res)) => {
                                            triage_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            triage_batches += 1;
                                            triaged_kept += res.kept_count;
                                            triaged_dismissed += res.dismissed_count;
                                            if !res.engine_used.is_empty() {
                                                fast_engine_used = res.engine_used;
                                            }
                                            if let Some(from) = res.switched_from {
                                                fallback_switched = true;
                                                if triage_switched_from.is_empty() {
                                                    triage_switched_from = from;
                                                }
                                            }
                                            for h in res.context_hints {
                                                push_unique_hint(&mut triage_hints, h);
                                            }
                                            triage_items.extend(res.step_items);
                                            let _ = auto_app.emit("sevo:refresh", "auto");
                                            if res.kept_count == 0 && res.dismissed_count == 0 {
                                                break;
                                            }
                                        }
                                        Ok(Err(e)) => {
                                            triage_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            if cancel_flag.load(Ordering::SeqCst) {
                                                pause_note = "已手动停止本轮流水线".to_string();
                                            } else if curator::is_busy_conflict_error(&e) {
                                                busy_yielded = true;
                                            } else {
                                                run_error = format!("快模型初筛失败：{e}");
                                                triage_error = run_error.clone();
                                            }
                                            break;
                                        }
                                        Err(e) => {
                                            triage_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            run_error = format!("快模型初筛任务异常：{e}");
                                            triage_error = run_error.clone();
                                            break;
                                        }
                                    }
                                    if batch_idx < max_batches && !cancel_flag.load(Ordering::SeqCst) {
                                        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                                    }
                                }

                                if triage_batches > 0 || !triage_error.is_empty() {
                                    if triage_batches > 1 {
                                        triage_hints.insert(0, format!("分 {triage_batches} 批处理"));
                                    }
                                    let total_triaged = triaged_kept + triaged_dismissed;
                                    triage_step = Some(RunPipelineStep {
                                        stage: "triage".to_string(),
                                        title: "快模型初筛".to_string(),
                                        status: if !triage_error.is_empty() {
                                            "error".to_string()
                                        } else {
                                            "ok".to_string()
                                        },
                                        duration_ms: triage_duration_ms,
                                        engine_used: fast_engine_used.clone(),
                                        switched_from: triage_switched_from,
                                        summary: if !triage_error.is_empty() {
                                            triage_error
                                        } else {
                                            format!(
                                                "处理 {total_triaged} 条线索 · 保留 {triaged_kept} 条 · 归档 {triaged_dismissed} 条"
                                            )
                                        },
                                        context_hints: triage_hints,
                                        items: triage_items,
                                    });
                                }
                            }

                            if settings.mode == "autonomous"
                                && !busy_yielded
                                && run_error.is_empty()
                                && !cancel_flag.load(Ordering::SeqCst)
                            {
                                run_autonomous_gate(
                                    &store_auto,
                                    &auto_app,
                                    &mut auto_applied_count,
                                    &mut gate_held_count,
                                );
                            }

                            // 阶段 2.5：近期自动变更实战复核（先于提炼阶段，杜绝在错误变更上叠补丁）
                            if !busy_yielded
                                && run_error.is_empty()
                                && !cancel_flag.load(Ordering::SeqCst)
                                && (settings.mode == "full_pipeline"
                                    || settings.mode == "autonomous"
                                    || trigger == "manual")
                            {
                                automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                    rt.running = true;
                                    rt.phase = "curating".to_string();
                                    rt.detail = "正在复核近期自动变更实战效果…".to_string();
                                });
                                let audit_t0 = std::time::Instant::now();
                                let audit_dir = data_dir_auto.clone();
                                let flag_for_audit = cancel_flag.clone();
                                if let Ok(Ok(audit_res)) =
                                    tauri::async_runtime::spawn_blocking(move || {
                                        curator::run_observation_audit_pass(
                                            audit_dir,
                                            4,
                                            Some(flag_for_audit),
                                        )
                                    })
                                    .await
                                {
                                    let audit_duration_ms = audit_t0.elapsed().as_millis() as u64;
                                    auto_rolled_back_count += audit_res.rolled_back_count;
                                    let audit_engine = audit_res.engine_used.clone();
                                    let audit_switched =
                                        audit_res.switched_from.clone().unwrap_or_default();
                                    if !audit_res.engine_used.is_empty()
                                        && quality_engine_used.is_empty()
                                    {
                                        quality_engine_used = audit_res.engine_used;
                                    }
                                    if audit_res.switched_from.is_some() {
                                        fallback_switched = true;
                                    }
                                    let audit_total = audit_res.verified_count
                                        + audit_res.rolled_back_count
                                        + audit_res.refined_count
                                        + audit_res.ignored_count;
                                    if audit_total > 0 || !audit_res.step_items.is_empty() {
                                        let mut audit_parts = Vec::new();
                                        if audit_res.verified_count > 0 {
                                            audit_parts.push(format!(
                                                "验证通过 {} 项",
                                                audit_res.verified_count
                                            ));
                                        }
                                        if audit_res.rolled_back_count > 0 {
                                            audit_parts.push(format!(
                                                "自动回退 {} 项",
                                                audit_res.rolled_back_count
                                            ));
                                        }
                                        if audit_res.refined_count > 0 {
                                            audit_parts.push(format!(
                                                "待修订 {} 项",
                                                audit_res.refined_count
                                            ));
                                        }
                                        if audit_res.ignored_count > 0 {
                                            audit_parts.push(format!(
                                                "判定无关 {} 项",
                                                audit_res.ignored_count
                                            ));
                                        }
                                        audit_step = Some(RunPipelineStep {
                                            stage: "audit".to_string(),
                                            title: "近期变更复核".to_string(),
                                            status: if audit_res.rolled_back_count > 0 {
                                                "warn".to_string()
                                            } else {
                                                "ok".to_string()
                                            },
                                            duration_ms: audit_duration_ms,
                                            engine_used: audit_engine,
                                            switched_from: audit_switched,
                                            summary: audit_parts.join(" · "),
                                            context_hints: audit_res.context_hints,
                                            items: audit_res.step_items,
                                        });
                                    }
                                    if audit_res.rolled_back_count > 0
                                        || audit_res.verified_count > 0
                                    {
                                        let _ = auto_app.emit("sevo:refresh", "auto");
                                    }
                                }
                            }

                            // 阶段 3：高质量模型提炼成提案（full_pipeline / autonomous 或手动模式下手动跑一轮）
                            let should_curate = !busy_yielded
                                && run_error.is_empty()
                                && !cancel_flag.load(Ordering::SeqCst)
                                && (settings.mode == "full_pipeline"
                                    || settings.mode == "autonomous"
                                    || (settings.mode == "manual" && trigger == "manual"));
                            if should_curate {
                                let max_curate_batches =
                                    settings.max_curate_batches_per_run.clamp(1, 10);
                                let mut curate_duration_ms = 0u64;
                                let mut curate_batches = 0usize;
                                let mut curate_processed = 0usize;
                                let mut curate_created = 0usize;
                                let mut curate_dismissed = 0usize;
                                let mut curate_hints: Vec<String> = Vec::new();
                                let mut curate_items: Vec<RunStepItem> = Vec::new();
                                let mut curate_engine_used = String::new();
                                let mut curate_switched_from = String::new();
                                let mut curate_error = String::new();
                                let mut curate_skip_status = String::new();
                                let mut curate_skip_summary = String::new();

                                for batch_idx in 1..=max_curate_batches {
                                    if cancel_flag.load(Ordering::SeqCst) {
                                        pause_note = "已手动停止本轮流水线".to_string();
                                        break;
                                    }
                                    let batch_check: Option<(usize, usize, usize, bool, Vec<String>)> =
                                        store_auto.lock().ok().and_then(|g| {
                                            let pending_props = g
                                                .list_proposals()
                                                .ok()?
                                                .into_iter()
                                                .filter(|p| p.status == "pending")
                                                .count();
                                            let note_updated_at_map: HashMap<String, String> = g
                                                .search_notes(None, Some("personal"), None)
                                                .unwrap_or_default()
                                                .into_iter()
                                                .map(|n| (n.id, n.updated_at))
                                                .collect();
                                            let now_local = chrono::Local::now();
                                            let mut cooldown_skipped = 0usize;
                                            let kept_clues: Vec<models::Clue> = g
                                                .list_clues(Some("pending"))
                                                .ok()?
                                                .into_iter()
                                                .filter(|c| {
                                                    if c.triage_status != "keep"
                                                        || curator::clue_is_routed_to_managed_skill(
                                                            &data_dir_auto,
                                                            c,
                                                        )
                                                    {
                                                        return false;
                                                    }
                                                    if curator::clue_is_in_note_micro_edit_cooldown(
                                                        c,
                                                        &note_updated_at_map,
                                                        now_local,
                                                        curator::AUTO_NOTE_COOLDOWN_SECS,
                                                    ) {
                                                        cooldown_skipped += 1;
                                                        return false;
                                                    }
                                                    true
                                                })
                                                .collect();
                                            let kept_total = kept_clues.len();
                                            let should_flush = curator::should_flush_kept_clues(
                                                &kept_clues,
                                                settings.min_clues_to_curate,
                                                &trigger,
                                                now_local,
                                            );
                                            let prioritized_ids =
                                                curator::select_priority_curation_batch(
                                                    &kept_clues,
                                                    8,
                                                );
                                            Some((
                                                pending_props,
                                                kept_total,
                                                cooldown_skipped,
                                                should_flush,
                                                prioritized_ids,
                                            ))
                                        });
                                    let Some((
                                        pending_props,
                                        kept_total,
                                        cooldown_skipped,
                                        should_flush,
                                        ids_for_batch,
                                    )) = batch_check
                                    else {
                                        break;
                                    };
                                    if pending_props >= settings.max_pending_proposals as usize {
                                        pause_note = format!(
                                            "待确认提案已达 {pending_props}/{} 上限，已暂停自动提炼",
                                            settings.max_pending_proposals
                                        );
                                        if curate_batches == 0 {
                                            curate_skip_status = "warn".to_string();
                                            curate_skip_summary = pause_note.clone();
                                        }
                                        break;
                                    }
                                    if kept_total == 0
                                        || !should_flush
                                        || ids_for_batch.is_empty()
                                    {
                                        if curate_batches == 0 && kept_total == 0 && cooldown_skipped > 0 {
                                            curate_skip_status = "skipped".to_string();
                                            curate_skip_summary = format!(
                                                "{cooldown_skipped} 条留存线索均处于冷却期，暂缓提炼"
                                            );
                                        }
                                        break;
                                    }
                                    automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                        rt.running = true;
                                        rt.phase = "curating".to_string();
                                        rt.detail = format!(
                                            "高质量提炼第 {batch_idx}/{max_curate_batches} 批 · 待提炼 {kept_total} 条"
                                        );
                                    });
                                    let batch_t0 = std::time::Instant::now();
                                    let curate_dir = data_dir_auto.clone();
                                    let flag_for_batch = cancel_flag.clone();
                                    match tauri::async_runtime::spawn_blocking(move || {
                                        curator::curate_clues_with_cli(
                                            curate_dir,
                                            Some(ids_for_batch),
                                            None,
                                            None,
                                            None,
                                            Some(flag_for_batch),
                                        )
                                    })
                                    .await
                                    {
                                        Ok(Ok(res)) => {
                                            curate_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            curate_batches += 1;
                                            curate_processed += res.processed_count;
                                            curate_created += res.created_proposal_count;
                                            curate_dismissed += res.dismissed_count;
                                            proposals_created += res.created_proposal_count;
                                            if !res.engine_used.is_empty() {
                                                quality_engine_used = res.engine_used.clone();
                                                curate_engine_used = res.engine_used;
                                            }
                                            if let Some(from) = res.switched_from {
                                                fallback_switched = true;
                                                if curate_switched_from.is_empty() {
                                                    curate_switched_from = from;
                                                }
                                            }
                                            for h in res.context_hints {
                                                push_unique_hint(&mut curate_hints, h);
                                            }
                                            curate_items.extend(res.step_items);
                                            if settings.mode == "autonomous" {
                                                run_autonomous_gate(
                                                    &store_auto,
                                                    &auto_app,
                                                    &mut auto_applied_count,
                                                    &mut gate_held_count,
                                                );
                                            }
                                            let _ = auto_app.emit("sevo:refresh", "auto");
                                            if res.processed_count == 0 {
                                                break;
                                            }
                                        }
                                        Ok(Err(e)) => {
                                            curate_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            if cancel_flag.load(Ordering::SeqCst) {
                                                pause_note = "已手动停止本轮流水线".to_string();
                                            } else if curator::is_busy_conflict_error(&e) {
                                                busy_yielded = true;
                                            } else {
                                                run_error = format!("高质量提炼失败：{e}");
                                                curate_error = run_error.clone();
                                            }
                                            break;
                                        }
                                        Err(e) => {
                                            curate_duration_ms += batch_t0.elapsed().as_millis() as u64;
                                            run_error = format!("高质量提炼任务异常：{e}");
                                            curate_error = run_error.clone();
                                            break;
                                        }
                                    }
                                    if batch_idx < max_curate_batches
                                        && !cancel_flag.load(Ordering::SeqCst)
                                    {
                                        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                                    }
                                }

                                if curate_batches > 0
                                    || !curate_error.is_empty()
                                    || !curate_skip_summary.is_empty()
                                {
                                    if curate_batches > 1 {
                                        curate_hints.insert(0, format!("分 {curate_batches} 批处理"));
                                    }
                                    let (status, summary) = if !curate_error.is_empty() {
                                        ("error".to_string(), curate_error)
                                    } else if curate_batches == 0 && !curate_skip_summary.is_empty() {
                                        (curate_skip_status, curate_skip_summary)
                                    } else if curate_created > 0 && curate_dismissed > 0 {
                                        (
                                            "ok".to_string(),
                                            format!(
                                                "提炼 {curate_processed} 条线索 · 产出 {curate_created} 项变更 · 归档 {curate_dismissed} 条"
                                            ),
                                        )
                                    } else if curate_created > 0 {
                                        (
                                            "ok".to_string(),
                                            format!(
                                                "提炼 {curate_processed} 条线索 · 产出 {curate_created} 项变更"
                                            ),
                                        )
                                    } else {
                                        (
                                            "ok".to_string(),
                                            format!(
                                                "审阅 {curate_processed} 条线索 · 归档 {curate_dismissed} 条无需成稿"
                                            ),
                                        )
                                    };
                                    curate_step = Some(RunPipelineStep {
                                        stage: "curate".to_string(),
                                        title: "主力模型提炼与合并".to_string(),
                                        status,
                                        duration_ms: curate_duration_ms,
                                        engine_used: curate_engine_used,
                                        switched_from: curate_switched_from,
                                        summary,
                                        context_hints: curate_hints,
                                        items: curate_items,
                                    });
                                }
                            }

                            let mut auto_healed_silent = 0usize;
                            if should_run_static_hygiene
                                && !busy_yielded
                                && (settings.mode == "full_pipeline"
                                    || settings.mode == "autonomous"
                                    || trigger == "manual")
                                && run_error.is_empty()
                                && !cancel_flag.load(Ordering::SeqCst)
                            {
                                let pending_props = store_auto
                                    .lock()
                                    .ok()
                                    .and_then(|g| g.list_proposals().ok())
                                    .map(|list| {
                                        list.into_iter().filter(|p| p.status == "pending").count()
                                    })
                                    .unwrap_or(settings.max_pending_proposals as usize);
                                if pending_props < settings.max_pending_proposals as usize {
                                    let (heal_max_items, heal_idle_secs, heal_detail) =
                                        if trigger == "manual" {
                                            (10usize, 0u64, "正在自动精简与核查知识库…")
                                        } else {
                                            (3usize, 15 * 60u64, "后台核查知识库健康与代码变动…")
                                        };
                                    automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                        rt.running = true;
                                        rt.phase = "curating".to_string();
                                        rt.detail = heal_detail.to_string();
                                    });
                                    let heal_t0 = std::time::Instant::now();
                                    let heal_dir = data_dir_auto.clone();
                                    let flag_for_heal = cancel_flag.clone();
                                    if let Ok(Ok(heal_res)) =
                                        tauri::async_runtime::spawn_blocking(move || {
                                            curator::run_autonomous_rsi_self_heal_pass(
                                                heal_dir,
                                                heal_max_items,
                                                heal_idle_secs,
                                                Some(flag_for_heal),
                                            )
                                        })
                                        .await
                                    {
                                        let heal_duration_ms = heal_t0.elapsed().as_millis() as u64;
                                        proposals_created += heal_res.proposals_created;
                                        auto_healed_silent += heal_res.silent_resolved_count;
                                        auto_rolled_back_count += heal_res.auto_rolled_back_count;
                                        let heal_engine = heal_res.engine_used.clone();
                                        let heal_switched =
                                            heal_res.switched_from.clone().unwrap_or_default();
                                        if !heal_res.engine_used.is_empty()
                                            && quality_engine_used.is_empty()
                                        {
                                            quality_engine_used = heal_res.engine_used;
                                        }
                                        if heal_res.switched_from.is_some() {
                                            fallback_switched = true;
                                        }
                                        let heal_total = heal_res.proposals_created
                                            + heal_res.silent_resolved_count
                                            + heal_res.auto_rolled_back_count
                                            + heal_res.verified_count;
                                        if heal_total > 0 || !heal_res.step_items.is_empty() {
                                            let mut heal_parts = Vec::new();
                                            if heal_res.proposals_created > 0 {
                                                heal_parts.push(format!(
                                                    "产出修订 {} 项",
                                                    heal_res.proposals_created
                                                ));
                                            }
                                            if heal_res.silent_resolved_count > 0 {
                                                heal_parts.push(format!(
                                                    "静默消警 {} 项",
                                                    heal_res.silent_resolved_count
                                                ));
                                            }
                                            if heal_res.auto_rolled_back_count > 0 {
                                                heal_parts.push(format!(
                                                    "自动回退 {} 项",
                                                    heal_res.auto_rolled_back_count
                                                ));
                                            }
                                            if heal_res.verified_count > 0 {
                                                heal_parts.push(format!(
                                                    "验证通过 {} 项",
                                                    heal_res.verified_count
                                                ));
                                            }
                                            self_heal_step = Some(RunPipelineStep {
                                                stage: "self_heal".to_string(),
                                                title: "知识库健康核查".to_string(),
                                                status: if heal_res.auto_rolled_back_count > 0 {
                                                    "warn".to_string()
                                                } else {
                                                    "ok".to_string()
                                                },
                                                duration_ms: heal_duration_ms,
                                                engine_used: heal_engine,
                                                switched_from: heal_switched,
                                                summary: heal_parts.join(" · "),
                                                context_hints: heal_res.context_hints,
                                                items: heal_res.step_items,
                                            });
                                        }
                                        if settings.mode == "autonomous" {
                                            run_autonomous_gate(
                                                &store_auto,
                                                &auto_app,
                                                &mut auto_applied_count,
                                                &mut gate_held_count,
                                            );
                                        }
                                        if heal_res.proposals_created > 0
                                            || heal_res.silent_resolved_count > 0
                                            || heal_res.auto_rolled_back_count > 0
                                            || heal_res.verified_count > 0
                                        {
                                            let _ = auto_app.emit("sevo:refresh", "auto");
                                        }
                                    }
                                }
                            }

                            let gate_step = if auto_applied_count + gate_held_count + gate_requeued_count > 0 {
                                let mut gate_parts = Vec::new();
                                if auto_applied_count > 0 {
                                    gate_parts.push(format!("自动生效 {auto_applied_count} 项"));
                                }
                                if gate_held_count > 0 {
                                    gate_parts.push(format!("安全挂起 {gate_held_count} 项"));
                                }
                                if gate_requeued_count > 0 {
                                    gate_parts.push(format!("漂移重排 {gate_requeued_count} 项"));
                                }
                                Some(RunPipelineStep {
                                    stage: "gate".to_string(),
                                    title: "门禁校验与生效".to_string(),
                                    status: if gate_held_count > 0 {
                                        "warn".to_string()
                                    } else {
                                        "ok".to_string()
                                    },
                                    duration_ms: gate_duration_ms,
                                    engine_used: String::new(),
                                    switched_from: String::new(),
                                    summary: gate_parts.join(" · "),
                                    context_hints: vec![format!(
                                        "本轮共评估 {} 条待审提案",
                                        auto_applied_count + gate_held_count + gate_requeued_count
                                    )],
                                    items: gate_items,
                                })
                            } else {
                                None
                            };

                            let mut pipeline_steps: Vec<RunPipelineStep> = Vec::new();
                            if let Some(s) = scan_step {
                                pipeline_steps.push(s);
                            }
                            if let Some(s) = triage_step {
                                pipeline_steps.push(s);
                            }
                            if let Some(s) = audit_step {
                                pipeline_steps.push(s);
                            }
                            if let Some(s) = curate_step {
                                pipeline_steps.push(s);
                            }
                            if let Some(s) = gate_step {
                                pipeline_steps.push(s);
                            }
                            if let Some(s) = self_heal_step {
                                pipeline_steps.push(s);
                            }

                            let finished_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                            let ok = run_error.is_empty();
                            let mut parts = Vec::new();
                            if scanned_added > 0 {
                                parts.push(format!("新采 {scanned_added} 条"));
                            }
                            if triaged_kept + triaged_dismissed > 0 {
                                parts.push(format!(
                                    "初筛 {} 条 · 留 {triaged_kept} / 归 {triaged_dismissed}",
                                    triaged_kept + triaged_dismissed
                                ));
                            }
                            if settings.mode == "autonomous" {
                                if auto_applied_count > 0 {
                                    parts.push(format!("自主生效 {auto_applied_count} 项"));
                                }
                                if gate_held_count > 0 {
                                    parts.push(format!("待确认 {gate_held_count} 条"));
                                }
                            } else if proposals_created > 0 {
                                parts.push(format!("生成 {proposals_created} 条待审提案"));
                            }
                            if auto_healed_silent > 0 {
                                parts.push(format!("核查消警 {auto_healed_silent} 项"));
                            }
                            if auto_rolled_back_count > 0 {
                                parts.push(format!("自动回退 {auto_rolled_back_count} 项"));
                            }
                            if fallback_switched {
                                parts.push("主用受限已切备用".to_string());
                            }
                            if !pause_note.is_empty() {
                                parts.push(pause_note.clone());
                            }
                            let summary = if !ok {
                                run_error.clone()
                            } else if parts.is_empty() {
                                "巡检完成，暂无新增或待消化线索".to_string()
                            } else {
                                parts.join(" · ")
                            };

                            let should_record = trigger == "manual"
                                || !ok
                                || scanned_added > 0
                                || triaged_kept > 0
                                || triaged_dismissed > 0
                                || proposals_created > 0
                                || auto_applied_count > 0
                                || gate_held_count > 0
                                || auto_healed_silent > 0
                                || auto_rolled_back_count > 0
                                || !pause_note.is_empty();

                            let mut updated_logs = None;
                            if should_record {
                                let log_entry = AutomationRunLog {
                                    id: format!("run-{}", chrono::Local::now().timestamp_millis()),
                                    started_at,
                                    finished_at: finished_at.clone(),
                                    trigger,
                                    ok,
                                    summary: summary.clone(),
                                    scanned_added,
                                    triaged_kept,
                                    triaged_dismissed,
                                    proposals_created,
                                    auto_applied_count,
                                    gate_held_count,
                                    fast_engine_used,
                                    quality_engine_used,
                                    error: run_error.clone(),
                                    steps: pipeline_steps,
                                };
                                if let Ok(guard) = store_auto.lock() {
                                    if let Ok(logs) = guard.append_automation_run_log(log_entry) {
                                        updated_logs = Some(logs);
                                    }
                                }
                            }

                            let manual_cancelled =
                                cancel_flag.load(Ordering::SeqCst) || pause_note.contains("手动停止");
                            backoff.record_outcome(
                                &run_error,
                                manual_cancelled,
                                busy_yielded,
                                std::time::Instant::now(),
                            );

                            let next_phase = if !pause_note.is_empty() { "paused" } else { "idle" };
                            let next_run_after = if settings.mode == "manual" {
                                String::new()
                            } else {
                                let base_secs = settings.scan_interval_mins as u64 * 60;
                                let wait_secs = base_secs
                                    .saturating_sub(last_pipeline.elapsed().as_secs())
                                    .max(backoff.remaining_secs(std::time::Instant::now()));
                                (chrono::Local::now() + chrono::Duration::seconds(wait_secs as i64))
                                    .format("%H:%M")
                                    .to_string()
                            };
                            automation_bg.update_and_emit(&auto_app, &store_auto, |rt| {
                                rt.running = false;
                                rt.phase = next_phase.to_string();
                                rt.detail = if !pause_note.is_empty() {
                                    pause_note.clone()
                                } else {
                                    String::new()
                                };
                                rt.last_run_at = finished_at;
                                rt.next_run_at = next_run_after;
                                rt.last_error = run_error;
                                if let Some(logs) = updated_logs {
                                    rt.recent_runs = logs;
                                }
                            });
                            let _ = auto_app.emit("sevo:refresh", "auto");
                        }
                    }

                    // 独立后台设备同步（不受消化流水线模式影响）
                    if settings.auto_sync_enabled
                        && last_sync.elapsed()
                            >= std::time::Duration::from_secs(
                                settings.auto_sync_interval_mins as u64 * 60,
                            )
                    {
                        last_sync = std::time::Instant::now();
                        if let Ok(results) = p2p_auto.sync_all_peers().await {
                            if results.iter().any(|r| {
                                r.ok && (r.pulled_notes > 0
                                    || r.pushed_notes > 0
                                    || r.delivered_inbox_items > 0)
                            }) {
                                let _ = auto_app.emit("sevo:refresh", "auto");
                            }
                        }
                    }
                }
            });

            let open_item = MenuItem::with_id(app, "tray_open", "打开 Sevo", true, None::<&str>)?;
            let scan_item =
                MenuItem::with_id(app, "tray_scan", "立即采集线索", true, None::<&str>)?;
            let sync_item =
                MenuItem::with_id(app, "tray_sync", "同步全部设备", true, None::<&str>)?;
            let update_item =
                MenuItem::with_id(app, "tray_update", "检查更新", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "tray_quit", "退出 Sevo", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let sep2 = PredefinedMenuItem::separator(app)?;

            let menu = Menu::with_items(
                app,
                &[
                    &open_item,
                    &sep1,
                    &scan_item,
                    &sync_item,
                    &update_item,
                    &sep2,
                    &quit_item,
                ],
            )?;

            let mut tray_builder = TrayIconBuilder::with_id("sevo-tray")
                .tooltip("Sevo · 本地知识工作台（后台运行中）")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .on_menu_event(move |app_handle, event| match event.id().as_ref() {
                    "tray_open" => {
                        show_main_window(app_handle);
                    }
                    "tray_scan" => {
                        let scan_dir = data_dir_tray.clone();
                        let app_emit = app_handle.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let _ = collector::scan_sessions(&scan_dir, None);
                            let _ = app_emit.emit("sevo:refresh", "tray_scan");
                        });
                    }
                    "tray_sync" => {
                        let p2p_bg = p2p_tray.clone();
                        let app_emit = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = p2p_bg.sync_all_peers().await;
                            let _ = app_emit.emit("sevo:refresh", "tray_sync");
                        });
                    }
                    "tray_update" => {
                        show_main_window(app_handle);
                        let _ = app_handle.emit("sevo:check-update", "tray");
                    }
                    "tray_quit" => {
                        quitting_tray.store(true, Ordering::SeqCst);
                        let p2p_stop = p2p_tray.clone();
                        let app_exit = app_handle.clone();
                        let upd_quit = updater_tray.clone();
                        let auto_quit = automation_tray.clone();
                        let quit_flag = quitting_tray.clone();
                        // 退出即升（Install on Quit）：若更新包已验签就绪且无后台任务，静默完成替换再退出
                        if should_install_on_quit(&upd_quit, auto_quit.is_running()) {
                            spawn_install_on_quit_and_exit(app_exit, upd_quit, p2p_stop, quit_flag);
                        } else {
                            tauri::async_runtime::spawn(async move {
                                p2p_stop.stop_runtime().await;
                                app_exit.exit(0);
                            });
                        }
                    }
                    _ => {}
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            #[cfg(target_os = "macos")]
            {
                tray_builder = tray_builder.icon_as_template(false);
            }

            let _tray = tray_builder.build(app)?;
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if !quitting_window.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                    let _ = window.emit("sevo:window-visibility", false);
                    updater_window.set_window_visible(false);
                }
            }
            tauri::WindowEvent::Resized(_) => {
                if let Ok(is_min) = window.is_minimized() {
                    let was_min = minimized_window.swap(is_min, Ordering::SeqCst);
                    if is_min != was_min {
                        let is_visible = window.is_visible().unwrap_or(true);
                        if is_visible {
                            let _ = window.emit("sevo:window-visibility", !is_min);
                        }
                        updater_window.set_window_visible(!is_min && is_visible);
                    }
                }
            }
            tauri::WindowEvent::Focused(focused) => {
                updater_window.set_window_focused(*focused);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_overview,
            list_proposals,
            run_self_check,
            approve_proposal,
            undo_proposal,
            search_notes,
            read_note,
            toggle_note_pin,
            set_note_status,
            set_note_lifecycle,
            update_note_trigger,
            bootstrap_project,
            get_skill_sync_state,
            toggle_skill_sync,
            sync_all_skills,
            save_note,
            create_note,
            list_revisions,
            rollback_note,
            promote_to_team,
            get_team_state,
            upsert_project_space,
            remove_project_space,
            dismiss_team_inbox_item,
            check_team_sync,
            publish_team_release,
            list_projects,
            delete_note,
            move_note_project,
            import_markdown_files,
            reveal_in_explorer,
            open_external_url,
            dismiss_proposal,
            clear_approved_proposals,
            list_clues,
            drop_clue,
            dismiss_clue,
            restore_clue,
            clear_processed_clues,
            get_ingest_state,
            toggle_ingest_source,
            scan_sessions,
            list_curator_engines,
            save_curator_engine,
            delete_curator_engine,
            set_default_curator_engine,
            discover_curator_engine_models,
            test_curator_engine,
            test_model_slot,
            list_engine_cooldowns,
            clear_engine_cooldown,
            triage_clues,
            curate_clues,
            cancel_curate,
            get_rsi_health_report,
            refresh_rsi_health_report,
            dismiss_rsi_recurrence,
            sanitize_existing_clues,
            self_heal_rsi_note,
            self_heal_rsi_skill,
            synthesize_workflow_skill,
            get_automation_settings,
            save_automation_settings,
            get_automation_runtime,
            run_automation_pipeline_now,
            stop_automation_pipeline,
            suggest_project_organization,
            list_project_mappings,
            add_project_path,
            remove_project_path,
            rename_project,
            discover_git_repos,
            pick_directory,
            get_p2p_state,
            update_p2p_settings,
            create_pairing_ticket,
            update_peer_shared_projects,
            accept_pairing_ticket,
            sync_peer,
            sync_all_peers,
            remove_trusted_peer,
            get_update_state,
            check_for_updates,
            download_update,
            install_update_now,
            snooze_update,
            set_update_preferences,
            get_agent_hub_state,
            toggle_agent_hooks,
            toggle_agent_memory_takeover,
            toggle_agent_sevo_mcp,
            import_existing_mcps,
            save_mcp_server,
            delete_mcp_server,
            sync_mcps_to_agents,
            save_custom_agent,
            delete_custom_agent,
            get_skill_hub_state,
            read_workflow_skill,
            adopt_skill,
            save_workflow_skill,
            update_workflow_skill_distribution,
            update_external_workflow_skill,
            release_workflow_skill,
            delete_workflow_skill,
            delete_unmanaged_skill_locations,
            batch_adopt_unmanaged_skills,
            batch_update_external_skills,
            batch_delete_workflow_skills,
            batch_delete_unmanaged_skills,
            sync_all_skills_multi_agent,
        ])
        .build(tauri::generate_context!())
        .expect("构建 Sevo 桌面应用失败");

    app.run(move |app_handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            show_main_window(app_handle);
        }
        tauri::RunEvent::ExitRequested { api, .. } => {
            if quitting_run.load(Ordering::SeqCst) {
                return;
            }
            if should_install_on_quit(&updater_run, automation_run.is_running()) {
                api.prevent_exit();
                quitting_run.store(true, Ordering::SeqCst);
                spawn_install_on_quit_and_exit(
                    app_handle.clone(),
                    updater_run.clone(),
                    p2p_run.clone(),
                    quitting_run.clone(),
                );
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_automation_backoff_secs_schedule() {
        assert_eq!(compute_automation_backoff_secs(0), 0);
        assert_eq!(compute_automation_backoff_secs(1), 60);
        assert_eq!(compute_automation_backoff_secs(2), 300);
        assert_eq!(compute_automation_backoff_secs(3), 900);
        assert_eq!(compute_automation_backoff_secs(4), 1800);
        assert_eq!(compute_automation_backoff_secs(99), 1800);
    }

    #[test]
    fn test_automation_backoff_state_cooldown_skip_and_reset() {
        let base = std::time::Instant::now();
        let mut st = AutomationBackoffState::new(0);
        assert!(!st.should_skip("auto", base));
        assert!(!st.should_skip("hook_event", base));

        // 1st failure -> 60s backoff
        st.record_outcome("提炼失败", false, false, base);
        assert_eq!(st.consecutive_failures, 1);
        assert!(st.should_skip("auto", base + std::time::Duration::from_secs(30)));
        assert!(st.should_skip("hook_event", base + std::time::Duration::from_secs(59)));
        assert!(!st.should_skip("manual", base + std::time::Duration::from_secs(1)));
        assert!(!st.should_skip("auto", base + std::time::Duration::from_secs(60)));

        // 2nd failure -> 300s, 3rd -> 900s, 4th -> 1800s
        st.record_outcome("err2", false, false, base + std::time::Duration::from_secs(60));
        assert_eq!(st.consecutive_failures, 2);
        assert_eq!(
            st.remaining_secs(base + std::time::Duration::from_secs(60)),
            300
        );
        st.record_outcome("err3", false, false, base + std::time::Duration::from_secs(360));
        assert_eq!(st.consecutive_failures, 3);
        assert_eq!(
            st.remaining_secs(base + std::time::Duration::from_secs(360)),
            900
        );
        st.record_outcome("err4", false, false, base + std::time::Duration::from_secs(1260));
        assert_eq!(st.consecutive_failures, 4);
        assert_eq!(
            st.remaining_secs(base + std::time::Duration::from_secs(1260)),
            1800
        );

        // Busy yield or manual cancellation must NOT escalate or trigger failure backoff
        let prev_until = st.backoff_until;
        st.record_outcome("busy", false, true, base + std::time::Duration::from_secs(1300));
        assert_eq!(st.consecutive_failures, 4);
        assert_eq!(st.backoff_until, prev_until);

        st.record_outcome("stopped", true, false, base + std::time::Duration::from_secs(1300));
        assert_eq!(st.consecutive_failures, 4);
        assert_eq!(st.backoff_until, prev_until);

        // Config/manual reset epoch clears cooldown immediately
        st.sync_reset(1);
        assert_eq!(st.consecutive_failures, 0);
        assert!(!st.should_skip("hook_event", base + std::time::Duration::from_secs(1300)));

        // Success clears failures too
        st.record_outcome("err1", false, false, base + std::time::Duration::from_secs(1400));
        assert_eq!(st.consecutive_failures, 1);
        st.record_outcome("", false, false, base + std::time::Duration::from_secs(1460));
        assert_eq!(st.consecutive_failures, 0);
        assert_eq!(st.backoff_until, None);
    }

    #[test]
    fn test_request_run_preserves_manual_and_static_hygiene_gating() {
        let ctrl = AutomationController::new(Vec::new());
        assert!(ctrl.request_run("hook_event"));
        assert_eq!(
            ctrl.pending_trigger.lock().unwrap().as_deref(),
            Some("hook_event")
        );
        // manual upgrades hook_event/scan_event
        assert!(ctrl.request_run("manual"));
        assert_eq!(
            ctrl.pending_trigger.lock().unwrap().as_deref(),
            Some("manual")
        );
        // hook_event & scan_event must NOT downgrade pending manual
        assert!(ctrl.request_run("hook_event"));
        assert_eq!(
            ctrl.pending_trigger.lock().unwrap().as_deref(),
            Some("manual")
        );
        assert!(ctrl.request_run("scan_event"));
        assert_eq!(
            ctrl.pending_trigger.lock().unwrap().as_deref(),
            Some("manual")
        );

        assert!(should_run_static_hygiene_for_trigger(
            "manual",
            "manual",
            false
        ));
        assert!(should_run_static_hygiene_for_trigger(
            "auto",
            "autonomous",
            true
        ));
        assert!(!should_run_static_hygiene_for_trigger(
            "hook_event",
            "autonomous",
            false
        ));
        assert!(!should_run_static_hygiene_for_trigger(
            "scan_event",
            "full_pipeline",
            false
        ));
        assert!(should_run_static_hygiene_for_trigger(
            "hook_event",
            "autonomous",
            true
        ));
        assert!(should_run_static_hygiene_for_trigger(
            "scan_event",
            "full_pipeline",
            true
        ));
        assert!(!should_run_static_hygiene_for_trigger(
            "hook_event",
            "manual",
            true
        ));
    }
}
