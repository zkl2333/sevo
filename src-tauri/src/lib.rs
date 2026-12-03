pub mod acp;
pub mod collector;
pub mod curator;
pub mod models;
pub mod p2p;
pub mod rsi;
#[cfg(test)]
#[cfg(test)]
mod seed;
pub mod skill_sync;
pub mod store;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, State};

use crate::models::{
    ApproveResult, AutomationSettings, BootstrapPack, Clue, CurateProgressEvent, CurateResult,
    CuratorEngineConfigInput, CuratorEngineInfo, CuratorEngineTestResult, DiscoveredRepo,
    DropClueInput, Habit, ImportFileInput, IngestState, NoteDetail, NoteRevision, NoteSummary,
    Overview, P2pState, PairingTicketInfo, ProjectOrganizePlan, ProjectRuleGroup, Proposal,
    PublishResult, RsiHealthReport, SanitizeCluesResult, ScanSessionsResult, SelfCheckResult,
    SelfHealResult, SkillSyncState, SyncPeerResult, TeamInboxItem, TeamState,
};
use crate::p2p::P2pManager;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use crate::store::normalize_dir_path;
use crate::store::{resolve_data_dir, SevoStore};

struct AppState {
    data_dir: PathBuf,
    store: Arc<Mutex<SevoStore>>,
    p2p: Arc<P2pManager>,
    curate_cancel: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

fn lock_store<'a>(state: &'a State<'a, AppState>) -> Result<std::sync::MutexGuard<'a, SevoStore>, String> {
    state
        .store
        .lock()
        .map_err(|_| "内部状态锁异常，请重试".to_string())
}

#[tauri::command]
fn get_overview(state: State<AppState>) -> Result<Overview, String> {
    lock_store(&state)?.get_overview()
}

#[tauri::command]
fn list_proposals(state: State<AppState>) -> Result<Vec<Proposal>, String> {
    lock_store(&state)?.list_proposals()
}

#[tauri::command]
fn run_self_check(
    state: State<AppState>,
    proposal_id: String,
) -> Result<SelfCheckResult, String> {
    lock_store(&state)?.run_self_check(&proposal_id)
}

#[tauri::command]
fn approve_proposal(state: State<AppState>, proposal_id: String) -> Result<ApproveResult, String> {
    lock_store(&state)?.approve_proposal(&proposal_id)
}

#[tauri::command]
fn list_habits(state: State<AppState>) -> Result<Vec<Habit>, String> {
    lock_store(&state)?.list_habits()
}

#[tauri::command]
fn add_habit(state: State<AppState>, rule_text: String) -> Result<Habit, String> {
    lock_store(&state)?.add_habit(&rule_text)
}

#[tauri::command]
fn delete_habit(state: State<AppState>, id: i64) -> Result<(), String> {
    lock_store(&state)?.delete_habit(id)
}

#[tauri::command]
fn search_notes(
    state: State<AppState>,
    query: Option<String>,
    scope: Option<String>,
    project: Option<String>,
) -> Result<Vec<NoteSummary>, String> {
    lock_store(&state)?.search_notes(query.as_deref(), scope.as_deref(), project.as_deref())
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
fn get_skill_sync_state(state: State<AppState>) -> Result<SkillSyncState, String> {
    lock_store(&state)?.get_skill_sync_state()
}

#[tauri::command]
fn toggle_skill_sync(state: State<AppState>, enabled: bool) -> Result<SkillSyncState, String> {
    lock_store(&state)?.toggle_skill_sync(enabled)
}

#[tauri::command]
fn sync_all_skills(state: State<AppState>) -> Result<SkillSyncState, String> {
    lock_store(&state)?.sync_all_skills()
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
fn get_team_state(state: State<AppState>) -> Result<TeamState, String> {
    lock_store(&state)?.get_team_state()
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
fn list_projects(state: State<AppState>) -> Result<Vec<String>, String> {
    lock_store(&state)?.list_projects()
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
fn dismiss_proposal(state: State<AppState>, proposal_id: String) -> Result<(), String> {
    lock_store(&state)?.dismiss_proposal(&proposal_id)
}

#[tauri::command]
fn clear_approved_proposals(state: State<AppState>) -> Result<usize, String> {
    lock_store(&state)?.clear_approved_proposals()
}

#[tauri::command]
fn update_habit(state: State<AppState>, id: i64, rule_text: String) -> Result<Habit, String> {
    lock_store(&state)?.update_habit(id, &rule_text)
}

#[tauri::command]
fn list_clues(state: State<AppState>, status: Option<String>) -> Result<Vec<Clue>, String> {
    lock_store(&state)?.list_clues(status.as_deref())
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
fn get_rsi_health_report(state: State<AppState>) -> Result<RsiHealthReport, String> {
    lock_store(&state)?.get_rsi_health_report()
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
    let store = lock_store(&state)?;
    store.save_automation_settings(&settings)?;
    store.get_automation_settings()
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
fn sanitize_existing_clues(state: State<AppState>) -> Result<SanitizeCluesResult, String> {
    lock_store(&state)?.sanitize_existing_clues()
}

#[tauri::command]
async fn self_heal_rsi_note(
    state: State<'_, AppState>,
    kind: String,
    note_id: String,
    clue_id: Option<String>,
    engine: Option<String>,
) -> Result<SelfHealResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        curator::self_heal_rsi_note(
            data_dir,
            &kind,
            &note_id,
            clue_id.as_deref(),
            engine.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("后台自愈修订任务异常: {e}"))?
}

#[tauri::command]
fn get_ingest_state(state: State<AppState>) -> Result<IngestState, String> {
    lock_store(&state)?.get_ingest_state()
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
    tauri::async_runtime::spawn_blocking(move || {
        collector::scan_sessions(&data_dir, sources.as_deref())
    })
    .await
    .map_err(|e| format!("后台扫描会话任务异常: {e}"))?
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
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.save_curator_engine_override(&config)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("保存提炼引擎配置异常: {e}"))?
}

#[tauri::command]
async fn delete_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.delete_curator_engine_override(&engine_id)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("删除或重置提炼引擎异常: {e}"))?
}

#[tauri::command]
async fn set_default_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = SevoStore::open(data_dir)?;
        store.set_default_curator_engine(&engine_id)?;
        curator::list_curator_engines(&store)
    })
    .await
    .map_err(|e| format!("设置默认提炼引擎异常: {e}"))?
}

#[tauri::command]
async fn test_curator_engine(
    state: State<'_, AppState>,
    engine_id: String,
) -> Result<CuratorEngineTestResult, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || curator::test_curator_engine(data_dir, &engine_id))
        .await
        .map_err(|e| format!("测试提炼引擎连通性异常: {e}"))?
}

#[tauri::command]
fn list_project_mappings(state: State<AppState>) -> Result<Vec<ProjectRuleGroup>, String> {
    lock_store(&state)?.list_project_mappings()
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
async fn curate_clues(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    clue_ids: Option<Vec<String>>,
    engine: Option<String>,
    run_id: Option<String>,
) -> Result<CurateResult, String> {
    let data_dir = state.data_dir.clone();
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

    let result = tauri::async_runtime::spawn_blocking(move || {
        let sink: curator::CurateProgressSink = Arc::new(move |event: CurateProgressEvent| {
            let _ = app.emit("sevo:curate-progress", &event);
        });
        curator::curate_clues_with_cli(
            data_dir,
            clue_ids,
            engine,
            Some(run_id_for_task),
            Some(sink),
            Some(cancel_flag),
        )
    })
    .await
    .map_err(|e| format!("后台总编提炼任务异常: {e}"))?;

    if let Ok(mut map) = cancel_registry.lock() {
        map.remove(&run_id);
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

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = resolve_data_dir();
    let store = Arc::new(Mutex::new(
        SevoStore::open(data_dir.clone()).expect("初始化 Sevo 本地存储失败"),
    ));
    let p2p = Arc::new(P2pManager::new(store.clone()));
    let p2p_boot = p2p.clone();
    let p2p_tray = p2p.clone();
    let p2p_auto = p2p.clone();
    let store_auto = store.clone();
    let data_dir_tray = data_dir.clone();
    let data_dir_auto = data_dir.clone();
    let quitting = Arc::new(AtomicBool::new(false));
    let quitting_window = quitting.clone();
    let quitting_tray = quitting.clone();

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
            curate_cancel: Arc::new(Mutex::new(HashMap::new())),
        })
        .setup(move |app| {
            let p2p_start = p2p_boot.clone();
            tauri::async_runtime::spawn(async move {
                let _ = p2p_start.start_if_enabled().await;
            });

            // 后台自动化引擎：按用户设置的周期自动采集线索与同步可信设备
            let auto_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut last_scan = std::time::Instant::now();
                let mut last_sync = std::time::Instant::now();
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    let settings = match store_auto.lock() {
                        Ok(guard) => guard.get_automation_settings().unwrap_or_default(),
                        Err(_) => continue,
                    };
                    let mut did_work = false;

                    if settings.auto_scan_enabled
                        && last_scan.elapsed()
                            >= std::time::Duration::from_secs(
                                settings.auto_scan_interval_mins as u64 * 60,
                            )
                    {
                        last_scan = std::time::Instant::now();
                        let scan_dir = data_dir_auto.clone();
                        let scan_res = tauri::async_runtime::spawn_blocking(move || {
                            collector::scan_sessions(&scan_dir, None)
                        })
                        .await;
                        if let Ok(Ok(scan)) = scan_res {
                            if scan.total_added > 0 {
                                did_work = true;
                            }
                        }
                    }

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
                                    || r.synced_habits > 0
                                    || r.delivered_inbox_items > 0)
                            }) {
                                did_work = true;
                            }
                        }
                    }

                    if did_work {
                        let _ = auto_app.emit("sevo:refresh", "auto");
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
                        tauri::async_runtime::spawn(async move {
                            p2p_stop.stop_runtime().await;
                            app_exit.exit(0);
                        });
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
        .on_window_event(move |window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if !quitting_window.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_overview,
            list_proposals,
            run_self_check,
            approve_proposal,
            list_habits,
            add_habit,
            delete_habit,
            search_notes,
            read_note,
            toggle_note_pin,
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
            dismiss_proposal,
            clear_approved_proposals,
            update_habit,
            list_clues,
            drop_clue,
            dismiss_clue,
            clear_processed_clues,
            get_ingest_state,
            toggle_ingest_source,
            scan_sessions,
            list_curator_engines,
            save_curator_engine,
            delete_curator_engine,
            set_default_curator_engine,
            test_curator_engine,
            curate_clues,
            cancel_curate,
            get_rsi_health_report,
            sanitize_existing_clues,
            self_heal_rsi_note,
            get_automation_settings,
            save_automation_settings,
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
        ])
        .build(tauri::generate_context!())
        .expect("构建 Sevo 桌面应用失败");

    app.run(|_app_handle, _event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = _event {
            show_main_window(_app_handle);
        }
    });
}
