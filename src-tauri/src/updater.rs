use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::curator;
use crate::p2p::P2pManager;

/// 常规后台巡检间隔：45 分钟
pub const CHECK_INTERVAL_MS: u64 = 45 * 60 * 1000;
/// 失败重试指数退避：5 分钟 -> 30 分钟 -> 120 分钟（跨重启持久化）
pub const BACKOFF_MINUTES: [u64; 3] = [5, 30, 120];
/// 稍后提醒静音时长：24 小时
pub const SNOOZE_DURATION_MS: i64 = 24 * 60 * 60 * 1000;
/// 窗口不可见或最小化连续闲置多久后触发全自动静默升级：10 分钟
pub const AUTO_INSTALL_IDLE_SECS: u64 = 10 * 60;
/// 窗口虽可见但连续失去焦点多久后触发全自动静默升级：15 分钟
pub const AUTO_INSTALL_UNFOCUSED_IDLE_SECS: u64 = 15 * 60;
/// 升级前数据库快照保留份数
pub const MAX_PRE_UPGRADE_BACKUPS: usize = 3;

const UPDATER_STATE_FILE: &str = "updater_state.json";
pub const RELAUNCH_HIDDEN_MARKER: &str = ".relaunch_hidden";
pub const EXIT_AFTER_UPGRADE_MARKER: &str = ".exit_after_upgrade";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterPrefs {
    #[serde(default = "default_true")]
    pub auto_download: bool,
    #[serde(default = "default_true")]
    pub auto_install: bool,
    #[serde(default)]
    pub checked_at: Option<i64>,
    #[serde(default)]
    pub attempted_at: Option<i64>,
    #[serde(default)]
    pub failures: u32,
    #[serde(default)]
    pub snoozed_version: String,
    #[serde(default)]
    pub snoozed_until: i64,
    #[serde(default)]
    pub pending_upgrade_version: String,
    #[serde(default)]
    pub skipped_versions: Vec<String>,
    #[serde(default)]
    pub last_backup_path: String,
}

fn default_true() -> bool {
    true
}

impl Default for UpdaterPrefs {
    fn default() -> Self {
        Self {
            auto_download: true,
            auto_install: true,
            checked_at: None,
            attempted_at: None,
            failures: 0,
            snoozed_version: String::new(),
            snoozed_until: 0,
            pending_upgrade_version: String::new(),
            skipped_versions: Vec::new(),
            last_backup_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStateSnapshot {
    pub current_version: String,
    pub supported: bool,
    pub is_dev_build: bool,
    /// idle | checking | current | available | downloading | ready | installing | error | unsupported
    pub phase: String,
    pub version: String,
    pub date: String,
    pub body: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub auto_download: bool,
    pub auto_install: bool,
    pub checked_at: Option<i64>,
    pub attempted_at: Option<i64>,
    pub failures: u32,
    pub snoozed_version: String,
    pub snoozed_until: i64,
    pub skipped_versions: Vec<String>,
    pub busy_blocked: bool,
    pub error_reason: String,
    pub error_message: String,
    pub error_detail: String,
    pub last_backup_path: String,
}

struct CachedUpdate {
    update: Update,
    downloaded_bytes: Option<Vec<u8>>,
}

struct UpdaterInner {
    prefs: UpdaterPrefs,
    phase: String,
    version: String,
    date: String,
    body: String,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    error_reason: String,
    error_message: String,
    error_detail: String,
    cached: Option<CachedUpdate>,
    window_hidden_since: Option<Instant>,
    window_unfocused_since: Option<Instant>,
}

pub struct UpdaterController {
    data_dir: PathBuf,
    current_version: String,
    is_dev_build: bool,
    inner: Mutex<UpdaterInner>,
    installing_guard: AtomicBool,
    rechecking_while_ready: AtomicBool,
    wake_notify: tokio::sync::Notify,
}

struct AtomicFlagReset<'a>(&'a AtomicBool);

impl Drop for AtomicFlagReset<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl UpdaterController {
    pub fn new(data_dir: PathBuf, current_version: String) -> Self {
        let is_dev_build = cfg!(debug_assertions);
        let mut prefs = load_prefs(&data_dir);
        let tripped = reconcile_startup_upgrade_health(&mut prefs, &current_version);
        if tripped {
            save_prefs(&data_dir, &prefs);
        }
        Self {
            data_dir,
            current_version,
            is_dev_build,
            inner: Mutex::new(UpdaterInner {
                prefs,
                phase: "idle".to_string(),
                version: String::new(),
                date: String::new(),
                body: String::new(),
                downloaded_bytes: 0,
                total_bytes: None,
                error_reason: String::new(),
                error_message: String::new(),
                error_detail: String::new(),
                cached: None,
                window_hidden_since: None,
                window_unfocused_since: None,
            }),
            installing_guard: AtomicBool::new(false),
            rechecking_while_ready: AtomicBool::new(false),
            wake_notify: tokio::sync::Notify::new(),
        }
    }

    pub fn mark_startup_healthy(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if !guard.prefs.pending_upgrade_version.is_empty()
                && guard.prefs.pending_upgrade_version == self.current_version
            {
                guard.prefs.pending_upgrade_version.clear();
                save_prefs(&self.data_dir, &guard.prefs);
            }
        }
    }

    pub fn set_window_visible(&self, visible: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            if visible {
                guard.window_hidden_since = None;
            } else {
                let now = Instant::now();
                guard.window_hidden_since.get_or_insert(now);
                guard.window_unfocused_since.get_or_insert(now);
            }
        }
    }

    pub fn set_window_focused(&self, focused: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            if focused {
                guard.window_unfocused_since = None;
                guard.window_hidden_since = None;
            } else {
                guard.window_unfocused_since.get_or_insert_with(Instant::now);
            }
        }
    }

    fn apply_window_activity(
        guard: &mut UpdaterInner,
        visible_not_minimized: bool,
        focused: bool,
        now: Instant,
    ) {
        if !visible_not_minimized {
            guard.window_hidden_since.get_or_insert(now);
        } else {
            guard.window_hidden_since = None;
        }
        if focused {
            guard.window_unfocused_since = None;
            guard.window_hidden_since = None;
        } else {
            guard.window_unfocused_since.get_or_insert(now);
        }
    }

    pub fn sync_window_activity(&self, visible_not_minimized: bool, focused: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            Self::apply_window_activity(&mut guard, visible_not_minimized, focused, Instant::now());
        }
    }

    pub fn snapshot(&self, automation_running: bool) -> UpdateStateSnapshot {
        let busy_blocked = automation_running || curator::is_curator_busy();
        let Ok(guard) = self.inner.lock() else {
            return UpdateStateSnapshot {
                current_version: self.current_version.clone(),
                supported: true,
                is_dev_build: self.is_dev_build,
                phase: "idle".to_string(),
                version: String::new(),
                date: String::new(),
                body: String::new(),
                downloaded_bytes: 0,
                total_bytes: None,
                auto_download: true,
                auto_install: true,
                checked_at: None,
                attempted_at: None,
                failures: 0,
                snoozed_version: String::new(),
                snoozed_until: 0,
                skipped_versions: Vec::new(),
                busy_blocked,
                error_reason: String::new(),
                error_message: String::new(),
                error_detail: String::new(),
                last_backup_path: String::new(),
            };
        };
        UpdateStateSnapshot {
            current_version: self.current_version.clone(),
            supported: true,
            is_dev_build: self.is_dev_build,
            phase: guard.phase.clone(),
            version: guard.version.clone(),
            date: guard.date.clone(),
            body: guard.body.clone(),
            downloaded_bytes: guard.downloaded_bytes,
            total_bytes: guard.total_bytes,
            auto_download: guard.prefs.auto_download,
            auto_install: guard.prefs.auto_install,
            checked_at: guard.prefs.checked_at,
            attempted_at: guard.prefs.attempted_at,
            failures: guard.prefs.failures,
            snoozed_version: guard.prefs.snoozed_version.clone(),
            snoozed_until: guard.prefs.snoozed_until,
            skipped_versions: guard.prefs.skipped_versions.clone(),
            busy_blocked,
            error_reason: guard.error_reason.clone(),
            error_message: guard.error_message.clone(),
            error_detail: guard.error_detail.clone(),
            last_backup_path: guard.prefs.last_backup_path.clone(),
        }
    }

    pub fn emit_state(&self, app: &AppHandle, automation_running: bool) {
        let snap = self.snapshot(automation_running);
        let _ = app.emit("sevo:update-state", &snap);
    }

    pub fn snooze(&self, app: &AppHandle, automation_running: bool) -> UpdateStateSnapshot {
        if let Ok(mut guard) = self.inner.lock() {
            if matches!(guard.phase.as_str(), "ready" | "available") && !guard.version.is_empty() {
                guard.prefs.snoozed_version = guard.version.clone();
                guard.prefs.snoozed_until = now_ms() + SNOOZE_DURATION_MS;
                save_prefs(&self.data_dir, &guard.prefs);
            }
        }
        self.emit_state(app, automation_running);
        self.snapshot(automation_running)
    }

    pub fn set_preferences(
        self: &Arc<Self>,
        app: &AppHandle,
        auto_download: Option<bool>,
        auto_install: Option<bool>,
        automation_running: bool,
    ) -> UpdateStateSnapshot {
        let mut should_start_download = false;
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(ad) = auto_download {
                guard.prefs.auto_download = ad;
                if ad && guard.phase == "available" {
                    should_start_download = true;
                }
            }
            if let Some(ai) = auto_install {
                guard.prefs.auto_install = ai;
            }
            save_prefs(&self.data_dir, &guard.prefs);
        }
        self.emit_state(app, automation_running);
        if should_start_download {
            let ctrl = Arc::clone(self);
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = ctrl.download_cached(&app_clone, automation_running).await;
            });
        }
        self.wake_notify.notify_one();
        self.snapshot(automation_running)
    }

    pub fn next_delay_ms(&self) -> u64 {
        let Ok(guard) = self.inner.lock() else {
            return CHECK_INTERVAL_MS;
        };
        if matches!(
            guard.phase.as_str(),
            "checking" | "downloading" | "installing" | "unsupported"
        ) {
            return CHECK_INTERVAL_MS;
        }
        next_check_delay_ms(
            guard.prefs.checked_at,
            guard.prefs.attempted_at,
            guard.prefs.failures,
            now_ms(),
        )
    }

    pub fn is_ready_to_install(&self) -> bool {
        self.inner
            .lock()
            .map(|g| {
                g.phase == "ready"
                    && g.cached
                        .as_ref()
                        .and_then(|c| c.downloaded_bytes.as_ref())
                        .is_some()
            })
            .unwrap_or(false)
    }

    pub fn should_check_on_cold_start(&self) -> bool {
        if self.is_dev_build || self.is_ready_to_install() {
            return false;
        }
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        guard.prefs.failures == 0
            && !matches!(
                guard.phase.as_str(),
                "checking" | "downloading" | "installing" | "unsupported"
            )
    }

    pub fn should_auto_install_now(
        &self,
        window_visible_not_minimized: bool,
        window_focused: bool,
        automation_running: bool,
    ) -> bool {
        let busy = automation_running || curator::is_curator_busy();
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        let now = Instant::now();
        Self::apply_window_activity(&mut guard, window_visible_not_minimized, window_focused, now);
        let hidden_secs = guard
            .window_hidden_since
            .map(|since| now.saturating_duration_since(since).as_secs())
            .unwrap_or(0);
        let unfocused_secs = guard
            .window_unfocused_since
            .map(|since| now.saturating_duration_since(since).as_secs())
            .unwrap_or(0);
        let skipped = is_version_skipped(&guard.prefs, &guard.version);
        should_auto_install_idle(
            &guard.phase,
            guard.prefs.auto_install,
            self.is_dev_build,
            window_visible_not_minimized,
            hidden_secs,
            window_focused,
            unfocused_secs,
            busy,
            skipped,
        )
    }

    pub async fn check_for_updates(
        self: &Arc<Self>,
        app: &AppHandle,
        manual: bool,
        automation_running: bool,
    ) -> Result<UpdateStateSnapshot, String> {
        let ready_recheck_version = {
            let mut guard = self.inner.lock().map_err(|_| "更新状态锁异常".to_string())?;
            if matches!(
                guard.phase.as_str(),
                "checking" | "downloading" | "installing"
            ) {
                drop(guard);
                return Ok(self.snapshot(automation_running));
            }
            if guard.phase == "ready" {
                if self
                    .rechecking_while_ready
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    drop(guard);
                    return Ok(self.snapshot(automation_running));
                }
                guard.prefs.attempted_at = Some(now_ms());
                save_prefs(&self.data_dir, &guard.prefs);
                Some(guard.version.clone())
            } else {
                guard.phase = "checking".to_string();
                guard.error_reason.clear();
                guard.error_message.clear();
                guard.error_detail.clear();
                guard.prefs.attempted_at = Some(now_ms());
                save_prefs(&self.data_dir, &guard.prefs);
                None
            }
        };

        if let Some(ready_version) = ready_recheck_version {
            let _recheck_guard = AtomicFlagReset(&self.rechecking_while_ready);
            let updater = match app.updater() {
                Ok(u) => u,
                Err(_) => {
                    self.record_ready_recheck_failure();
                    self.emit_state(app, automation_running);
                    return Ok(self.snapshot(automation_running));
                }
            };

            match updater.check().await {
                Ok(Some(new_update)) => {
                    let new_version = new_update.version.clone();
                    let new_date = new_update.date.map(|d| d.to_string()).unwrap_or_default();
                    let new_body = new_update.body.clone().unwrap_or_default();

                    let should_download = {
                        if let Ok(mut guard) = self.inner.lock() {
                            if guard.phase == "ready" {
                                guard.prefs.checked_at = Some(now_ms());
                                guard.prefs.failures = 0;
                                save_prefs(&self.data_dir, &guard.prefs);
                                if new_version == ready_version {
                                    false
                                } else {
                                    let skipped =
                                        !manual && is_version_skipped(&guard.prefs, &new_version);
                                    !skipped && (guard.prefs.auto_download || manual)
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    };

                    if should_download {
                        match new_update.download(|_, _| {}, || {}).await {
                            Ok(bytes) => {
                                if let Ok(mut guard) = self.inner.lock() {
                                    if guard.phase == "ready" {
                                        let byte_len = bytes.len() as u64;
                                        guard.version = new_version;
                                        guard.date = new_date;
                                        guard.body = new_body;
                                        guard.downloaded_bytes = byte_len;
                                        guard.total_bytes = Some(byte_len);
                                        guard.cached = Some(CachedUpdate {
                                            update: new_update,
                                            downloaded_bytes: Some(bytes),
                                        });
                                        guard.prefs.failures = 0;
                                        save_prefs(&self.data_dir, &guard.prefs);
                                    }
                                }
                            }
                            Err(_) => {
                                self.record_ready_recheck_failure();
                            }
                        }
                    }

                    self.emit_state(app, automation_running);
                    return Ok(self.snapshot(automation_running));
                }
                Ok(None) => {
                    if let Ok(mut guard) = self.inner.lock() {
                        if guard.phase == "ready" {
                            guard.prefs.checked_at = Some(now_ms());
                            guard.prefs.failures = 0;
                            save_prefs(&self.data_dir, &guard.prefs);
                        }
                    }
                    self.emit_state(app, automation_running);
                    return Ok(self.snapshot(automation_running));
                }
                Err(_) => {
                    self.record_ready_recheck_failure();
                    self.emit_state(app, automation_running);
                    return Ok(self.snapshot(automation_running));
                }
            }
        }

        self.emit_state(app, automation_running);

        let updater = match app.updater() {
            Ok(u) => u,
            Err(err) => {
                self.record_error(app, "network", &err.to_string(), automation_running);
                return Ok(self.snapshot(automation_running));
            }
        };

        match updater.check().await {
            Ok(Some(update)) => {
                let version = update.version.clone();
                let date = update.date.map(|d| d.to_string()).unwrap_or_default();
                let body = update.body.clone().unwrap_or_default();
                let mut auto_download_now = false;

                if let Ok(mut guard) = self.inner.lock() {
                    // 二次守卫：如果检查期间已有 ready 包，不覆盖
                    if guard.phase != "ready" {
                        guard.prefs.checked_at = Some(now_ms());
                        guard.prefs.failures = 0;
                        // 手动检查允许用户重新尝试此前熔断的版本；后台巡检尊重熔断表
                        let skipped = !manual && is_version_skipped(&guard.prefs, &version);
                        if skipped {
                            guard.phase = "available".to_string();
                        } else if guard.prefs.auto_download {
                            guard.phase = "available".to_string();
                            auto_download_now = true;
                        } else {
                            guard.phase = "available".to_string();
                        }
                        guard.version = version;
                        guard.date = date;
                        guard.body = body;
                        guard.downloaded_bytes = 0;
                        guard.total_bytes = None;
                        guard.cached = Some(CachedUpdate {
                            update,
                            downloaded_bytes: None,
                        });
                        save_prefs(&self.data_dir, &guard.prefs);
                    }
                }
                self.emit_state(app, automation_running);

                if auto_download_now {
                    let _ = self.download_cached(app, automation_running).await;
                }
                Ok(self.snapshot(automation_running))
            }
            Ok(None) => {
                if let Ok(mut guard) = self.inner.lock() {
                    if guard.phase != "ready" {
                        guard.prefs.checked_at = Some(now_ms());
                        guard.prefs.failures = 0;
                        guard.phase = "current".to_string();
                        guard.version.clear();
                        guard.date.clear();
                        guard.body.clear();
                        guard.cached = None;
                        save_prefs(&self.data_dir, &guard.prefs);
                    }
                }
                self.emit_state(app, automation_running);
                Ok(self.snapshot(automation_running))
            }
            Err(err) => {
                self.record_error(app, "network", &err.to_string(), automation_running);
                Ok(self.snapshot(automation_running))
            }
        }
    }

    pub async fn download_cached(
        self: &Arc<Self>,
        app: &AppHandle,
        automation_running: bool,
    ) -> Result<UpdateStateSnapshot, String> {
        let update_clone = {
            let mut guard = self.inner.lock().map_err(|_| "更新状态锁异常".to_string())?;
            if guard.phase == "ready" || guard.phase == "downloading" || guard.phase == "installing"
            {
                drop(guard);
                return Ok(self.snapshot(automation_running));
            }
            let Some(cached) = guard.cached.as_ref() else {
                drop(guard);
                return Err("当前没有可下载的更新包，请先检查更新".to_string());
            };
            let cloned = cached.update.clone();
            guard.phase = "downloading".to_string();
            guard.downloaded_bytes = 0;
            guard.total_bytes = None;
            guard.error_reason.clear();
            guard.error_message.clear();
            guard.error_detail.clear();
            cloned
        };
        self.emit_state(app, automation_running);

        let ctrl_progress = Arc::clone(self);
        let app_progress = app.clone();
        let last_emit = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
        let last_emit_cb = Arc::clone(&last_emit);

        let bytes_res = update_clone
            .download(
                move |chunk_len, content_len| {
                    let mut should_emit = false;
                    if let Ok(mut guard) = ctrl_progress.inner.lock() {
                        guard.downloaded_bytes =
                            guard.downloaded_bytes.saturating_add(chunk_len as u64);
                        if content_len.is_some() {
                            guard.total_bytes = content_len;
                        }
                    }
                    if let Ok(mut t) = last_emit_cb.lock() {
                        if t.elapsed() >= Duration::from_millis(180) {
                            *t = Instant::now();
                            should_emit = true;
                        }
                    }
                    if should_emit {
                        ctrl_progress.emit_state(&app_progress, automation_running);
                    }
                },
                || {},
            )
            .await;

        match bytes_res {
            Ok(bytes) => {
                if let Ok(mut guard) = self.inner.lock() {
                    let byte_len = bytes.len() as u64;
                    guard.downloaded_bytes = byte_len;
                    if guard.total_bytes.is_none() {
                        guard.total_bytes = Some(byte_len);
                    }
                    if let Some(cached) = guard.cached.as_mut() {
                        cached.downloaded_bytes = Some(bytes);
                    }
                    guard.phase = "ready".to_string();
                    guard.prefs.failures = 0;
                    save_prefs(&self.data_dir, &guard.prefs);
                }
                self.emit_state(app, automation_running);
                Ok(self.snapshot(automation_running))
            }
            Err(err) => {
                self.record_error(app, "download", &err.to_string(), automation_running);
                Ok(self.snapshot(automation_running))
            }
        }
    }

    /// 执行两阶段安装：
    /// - `mode`:
    ///   - `"manual"`: 用户主动点击「立即重启并更新」，安装后正常拉起主窗口
    ///   - `"silent_idle"`: 托盘闲置自动升级，写 `.relaunch_hidden`，重启后安静待在托盘
    ///   - `"on_quit"`: 退出即升，macOS 覆盖后直接退出；Windows 写 `.exit_after_upgrade` 让 NSIS 静默完成并立刻退出
    pub async fn install_ready(
        self: &Arc<Self>,
        app: &AppHandle,
        p2p: &Arc<P2pManager>,
        quitting_flag: &Arc<AtomicBool>,
        mode: &str,
        automation_running: bool,
    ) -> Result<(), String> {
        if self.is_dev_build {
            return Err("当前为本地开发构建（dev），跳过覆盖安装；正式安装包将自动静默升级".to_string());
        }
        if automation_running || curator::is_curator_busy() {
            return Err("后台整理任务正在运行中，请等待本轮结束后再更新".to_string());
        }
        if self
            .installing_guard
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("正在安装更新，请稍候".to_string());
        }

        let extracted = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => {
                    self.installing_guard.store(false, Ordering::SeqCst);
                    return Err("更新状态锁异常".to_string());
                }
            };
            let target_version = guard.version.clone();
            let pair = guard.cached.as_ref().and_then(|c| {
                c.downloaded_bytes
                    .as_ref()
                    .map(|b| (c.update.clone(), b.clone()))
            });
            match pair {
                Some((u, b)) => {
                    guard.phase = "installing".to_string();
                    (u, b, target_version)
                }
                None => {
                    self.installing_guard.store(false, Ordering::SeqCst);
                    return Err("更新包尚未下载就绪".to_string());
                }
            }
        };
        self.emit_state(app, false);

        let (update, bytes, target_version) = extracted;

        // 保险 1：升级前给 sevo.db 拍一份快照（最多保留 3 份）
        if let Ok(backup_path) = backup_database_before_upgrade(&self.data_dir, &self.current_version) {
            if let Ok(mut guard) = self.inner.lock() {
                guard.prefs.last_backup_path = backup_path.to_string_lossy().to_string();
                save_prefs(&self.data_dir, &guard.prefs);
            }
        }

        // 保险 2：登记待校验目标版本号，用于下次启动健康检查与熔断
        if let Ok(mut guard) = self.inner.lock() {
            guard.prefs.pending_upgrade_version = target_version.clone();
            save_prefs(&self.data_dir, &guard.prefs);
        }

        // 写入跨重启一次性行为标记
        match mode {
            "silent_idle" => {
                let _ = fs::write(self.data_dir.join(RELAUNCH_HIDDEN_MARKER), &target_version);
                let _ = fs::remove_file(self.data_dir.join(EXIT_AFTER_UPGRADE_MARKER));
            }
            "on_quit" => {
                let _ = fs::remove_file(self.data_dir.join(RELAUNCH_HIDDEN_MARKER));
                #[cfg(target_os = "windows")]
                {
                    let _ = fs::write(
                        self.data_dir.join(EXIT_AFTER_UPGRADE_MARKER),
                        &target_version,
                    );
                }
            }
            _ => {
                let _ = fs::remove_file(self.data_dir.join(RELAUNCH_HIDDEN_MARKER));
                let _ = fs::remove_file(self.data_dir.join(EXIT_AFTER_UPGRADE_MARKER));
            }
        }

        // 先平稳停止 P2P 释放端口与句柄
        quitting_flag.store(true, Ordering::SeqCst);
        p2p.stop_runtime().await;

        // Windows 额外防护：在调用 NSIS 覆盖安装前，尝试将同目录运行中的 sevo-mcp.exe 无感重命名让位
        #[cfg(target_os = "windows")]
        prepare_windows_mcp_binary_for_upgrade();

        let install_res = tauri::async_runtime::spawn_blocking(move || update.install(&bytes))
            .await
            .map_err(|e| format!("安装线程异常: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()));

        if let Err(err) = install_res {
            quitting_flag.store(false, Ordering::SeqCst);
            let _ = fs::remove_file(self.data_dir.join(RELAUNCH_HIDDEN_MARKER));
            let _ = fs::remove_file(self.data_dir.join(EXIT_AFTER_UPGRADE_MARKER));
            if let Ok(mut guard) = self.inner.lock() {
                guard.prefs.pending_upgrade_version.clear();
                // 静默自动升级失败时将问题版本加入熔断跳过表，避免无限循环
                if mode == "silent_idle"
                    && !target_version.is_empty()
                    && !guard.prefs.skipped_versions.contains(&target_version)
                {
                    guard.prefs.skipped_versions.push(target_version);
                }
                save_prefs(&self.data_dir, &guard.prefs);
            }
            self.installing_guard.store(false, Ordering::SeqCst);
            self.record_error(app, "install", &err, false);
            return Err(err);
        }

        // 安装成功：按模式决定退出或重启
        if mode == "on_quit" {
            app.exit(0);
        } else {
            // Windows 上 NSIS /S /R 已经拉起新版并退出；macOS / Linux 需主动 restart()
            #[cfg(not(target_os = "windows"))]
            {
                app.restart();
            }
            #[cfg(target_os = "windows")]
            {
                app.exit(0);
            }
        }
        Ok(())
    }

    pub fn wake_scheduler(&self) {
        self.wake_notify.notify_one();
    }

    pub async fn wait_for_wake_or(&self, dur: Duration) {
        tokio::select! {
            _ = self.wake_notify.notified() => {},
            _ = tokio::time::sleep(dur) => {},
        }
    }

    fn record_ready_recheck_failure(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.phase == "ready" {
                guard.prefs.attempted_at = Some(now_ms());
                guard.prefs.failures = guard.prefs.failures.saturating_add(1);
                save_prefs(&self.data_dir, &guard.prefs);
            }
        }
    }

    fn record_error(&self, app: &AppHandle, stage: &str, raw_err: &str, automation_running: bool) {
        let (reason, friendly) = classify_updater_error(raw_err, stage);
        if let Ok(mut guard) = self.inner.lock() {
            // 若已有下载就绪的包，除非是 install 阶段失败，否则保持 ready 不被临时网络错误覆盖，
            // 但仍需更新 attempted_at 与 failures 以触发指数退避。
            if guard.phase != "ready" || stage == "install" {
                guard.phase = "error".to_string();
                guard.error_reason = reason.to_string();
                guard.error_message = friendly;
                guard.error_detail = raw_err.to_string();
            }
            guard.prefs.attempted_at = Some(now_ms());
            guard.prefs.failures = guard.prefs.failures.saturating_add(1);
            save_prefs(&self.data_dir, &guard.prefs);
        }
        self.emit_state(app, automation_running);
    }
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn load_prefs(data_dir: &Path) -> UpdaterPrefs {
    let path = data_dir.join(UPDATER_STATE_FILE);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<UpdaterPrefs>(&s).ok())
        .unwrap_or_default()
}

pub fn save_prefs(data_dir: &Path, prefs: &UpdaterPrefs) {
    let _ = fs::create_dir_all(data_dir);
    let path = data_dir.join(UPDATER_STATE_FILE);
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = fs::write(path, json);
    }
}

/// 启动时对上一次升级进行健康核对：
/// 若 `pending_upgrade_version` 非空且与当前版本不一致，说明上次升级失败或被回退，
/// 将该版本写入熔断列表 `skipped_versions`，避免下次再次陷入自动升级死循环。
pub fn reconcile_startup_upgrade_health(prefs: &mut UpdaterPrefs, current_version: &str) -> bool {
    let pending = prefs.pending_upgrade_version.trim().to_string();
    if pending.is_empty() || pending == current_version.trim() {
        return false;
    }
    if !prefs.skipped_versions.iter().any(|v| v == &pending) {
        prefs.skipped_versions.push(pending);
    }
    prefs.pending_upgrade_version.clear();
    true
}

pub fn is_version_skipped(prefs: &UpdaterPrefs, version: &str) -> bool {
    let v = version.trim();
    !v.is_empty() && prefs.skipped_versions.iter().any(|item| item == v)
}

/// 计算距离下一次后台巡检的毫秒延迟（正常 45m，失败 5m / 30m / 120m）
pub fn next_check_delay_ms(
    checked_at: Option<i64>,
    attempted_at: Option<i64>,
    failures: u32,
    now_ms: i64,
) -> u64 {
    if failures > 0 {
        if let Some(last_attempt) = attempted_at {
            let idx = (failures.saturating_sub(1) as usize).min(BACKOFF_MINUTES.len() - 1);
            let target = last_attempt.saturating_add((BACKOFF_MINUTES[idx] * 60_000) as i64);
            return target.saturating_sub(now_ms).max(0) as u64;
        }
    }
    match checked_at {
        None => 0,
        Some(last_ok) => last_ok
            .saturating_add(CHECK_INTERVAL_MS as i64)
            .saturating_sub(now_ms)
            .max(0) as u64,
    }
}

/// 判断双层闲置自动升级的所有安全护栏条件：
/// 1. 窗口不可见或最小化连续满 10 分钟；
/// 2. 窗口虽可见但连续失去焦点满 15 分钟。
#[allow(clippy::too_many_arguments)]
pub fn should_auto_install_idle(
    phase: &str,
    auto_install: bool,
    is_dev_build: bool,
    window_visible: bool,
    hidden_since_secs: u64,
    window_focused: bool,
    unfocused_since_secs: u64,
    busy: bool,
    skipped: bool,
) -> bool {
    if phase != "ready" || !auto_install || is_dev_build || busy || skipped {
        return false;
    }
    let hidden_idle = !window_visible && hidden_since_secs >= AUTO_INSTALL_IDLE_SECS;
    let unfocused_idle =
        !window_focused && unfocused_since_secs >= AUTO_INSTALL_UNFOCUSED_IDLE_SECS;
    hidden_idle || unfocused_idle
}

/// 错误归类：区分位置权限（macOS 只读 DMG / App Translocation）、网络、下载验签、安装
pub fn classify_updater_error(raw: &str, stage: &str) -> (&'static str, String) {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("read-only")
        || lower.contains("permission denied")
        || lower.contains("apptranslocation")
        || lower.contains("failed to move the new app")
    {
        return (
            "location",
            "当前运行位置不可写入（例如直接从磁盘镜像打开），请先将 Sevo 拖入「应用程序」文件夹后再更新。".to_string(),
        );
    }
    if stage == "download"
        || lower.contains("signature")
        || lower.contains("minisign")
        || lower.contains("pubkey")
        || lower.contains("hash")
        || lower.contains("archive")
    {
        return (
            "download",
            "更新包下载中断或 Ed25519 签名校验未通过，未对当前程序做任何改动，稍后将自动重试。".to_string(),
        );
    }
    if stage == "install" {
        return (
            "install",
            "应用更新包时遇到系统拦截或文件占用，原程序与本地数据未受影响，可稍后重试。".to_string(),
        );
    }
    (
        "network",
        "暂时无法连接到更新服务器（GitHub Releases），请检查网络或代理后重试。".to_string(),
    )
}

/// 升级前备份 `~/.sevo/sevo.db` 到 `~/.sevo/backups/`，并轮转保留最近 N 份
pub fn backup_database_before_upgrade(
    data_dir: &Path,
    current_version: &str,
) -> Result<PathBuf, String> {
    let db_path = data_dir.join("sevo.db");
    if !db_path.exists() {
        return Err("未找到 sevo.db，跳过备份".to_string());
    }
    let backups_dir = data_dir.join("backups");
    fs::create_dir_all(&backups_dir).map_err(|e| format!("创建备份目录失败: {e}"))?;

    let safe_ver: String = current_version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
    let backup_path = backups_dir.join(format!("pre-upgrade-v{safe_ver}-{ts}.db"));
    fs::copy(&db_path, &backup_path).map_err(|e| format!("复制 sevo.db 备份失败: {e}"))?;

    // 轮转清理旧备份，最多保留 MAX_PRE_UPGRADE_BACKUPS 份
    if let Ok(entries) = fs::read_dir(&backups_dir) {
        let mut backups: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("pre-upgrade-") && n.ends_with(".db"))
                    .unwrap_or(false)
            })
            .collect();
        backups.sort();
        while backups.len() > MAX_PRE_UPGRADE_BACKUPS {
            if let Some(oldest) = backups.first().cloned() {
                let _ = fs::remove_file(oldest);
                backups.remove(0);
            }
        }
    }

    Ok(backup_path)
}

/// 升级前在 Windows 上将同目录运行中的 `sevo-mcp.exe` 无感重命名让位，
/// 避免 NSIS 覆盖安装时触发 "Error opening file for writing" 且不中断活跃 MCP 会话。
#[cfg(target_os = "windows")]
fn prepare_windows_mcp_binary_for_upgrade() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            prepare_windows_mcp_binary_for_upgrade_in_dir(dir);
        }
    }
}

/// 启动时静默回收上次 Windows 热升级让位残留的 `sevo-mcp.exe.old*` 文件（无需等待重启电脑）。
pub fn cleanup_stale_windows_mcp_backups() {
    #[cfg(target_os = "windows")]
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cleanup_stale_windows_mcp_backups_in_dir(dir);
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn cleanup_stale_windows_mcp_backups_in_dir(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.eq_ignore_ascii_case("sevo-mcp.exe.old")
            || name.to_ascii_lowercase().starts_with("sevo-mcp.exe.old.")
        {
            let _ = fs::remove_file(&p);
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn prepare_windows_mcp_binary_for_upgrade_in_dir(dir: &Path) {
    cleanup_stale_windows_mcp_backups_in_dir(dir);
    let mcp = dir.join("sevo-mcp.exe");
    let old = dir.join("sevo-mcp.exe.old");
    if mcp.is_file() {
        if fs::remove_file(&mcp).is_err() {
            let _ = fs::rename(&mcp, &old);
        }
    }
}

/// 启动时清理系统临时目录中超过 10 分钟的历史 `Sevo-*-updater-*` 安装包残留
pub fn cleanup_stale_updater_temp_dirs() {
    let _ = cleanup_stale_updater_temp_dirs_in(
        &std::env::temp_dir(),
        SystemTime::now(),
        Duration::from_secs(10 * 60),
    );
}

fn cleanup_stale_updater_temp_dirs_in(
    temp_dir: &Path,
    now: SystemTime,
    min_age: Duration,
) -> usize {
    let Ok(entries) = fs::read_dir(temp_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.starts_with("sevo-") && lower.contains("-updater-")) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age < min_age {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 消费并清理一次性跨重启标记文件
pub fn take_startup_marker(data_dir: &Path, marker_name: &str) -> bool {
    let path = data_dir.join(marker_name);
    if path.exists() {
        let _ = fs::remove_file(&path);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_check_delay_freshness_and_exponential_backoff() {
        let now = 1_000_000_000i64;
        // 首次从未检查 -> 立即检查
        assert_eq!(next_check_delay_ms(None, None, 0, now), 0);
        // 刚检查过 15 分钟 -> 还剩 30 分钟
        let fifteen_mins_ago = now - 15 * 60 * 1000;
        assert_eq!(
            next_check_delay_ms(Some(fifteen_mins_ago), None, 0, now),
            30 * 60 * 1000
        );
        // 45 分钟前（50 分钟前）检查过 -> 立即检查
        let fifty_mins_ago = now - 50 * 60 * 1000;
        assert_eq!(next_check_delay_ms(Some(fifty_mins_ago), None, 0, now), 0);
        // 失败退避：1次=5m, 2次=30m, 3次+=120m
        assert_eq!(next_check_delay_ms(Some(now), Some(now), 1, now), 5 * 60_000);
        assert_eq!(
            next_check_delay_ms(Some(now), Some(now), 2, now),
            30 * 60_000
        );
        assert_eq!(
            next_check_delay_ms(Some(now), Some(now), 5, now),
            120 * 60_000
        );
    }

    #[test]
    fn test_startup_health_circuit_breaker_and_idle_guard() {
        let mut prefs = UpdaterPrefs {
            pending_upgrade_version: "0.4.0".to_string(),
            ..UpdaterPrefs::default()
        };
        // 启动版本仍是 0.3.5 != 0.4.0 -> 熔断 0.4.0
        assert!(reconcile_startup_upgrade_health(&mut prefs, "0.3.5"));
        assert!(is_version_skipped(&prefs, "0.4.0"));
        assert!(prefs.pending_upgrade_version.is_empty());

        // 正常升到了 0.4.1 -> 不熔断
        prefs.pending_upgrade_version = "0.4.1".to_string();
        assert!(!reconcile_startup_upgrade_health(&mut prefs, "0.4.1"));
        assert!(!is_version_skipped(&prefs, "0.4.1"));
    }

    #[test]
    fn test_should_auto_install_idle_matrix() {
        // 1. 隐藏/最小化满 10 分钟 -> true
        assert!(should_auto_install_idle(
            "ready",
            true,
            false,
            false,
            AUTO_INSTALL_IDLE_SECS,
            false,
            AUTO_INSTALL_IDLE_SECS,
            false,
            false
        ));
        // 2. 隐藏/最小化不足 10 分钟且失焦不足 15 分钟 -> false
        assert!(!should_auto_install_idle(
            "ready",
            true,
            false,
            false,
            AUTO_INSTALL_IDLE_SECS - 1,
            false,
            AUTO_INSTALL_UNFOCUSED_IDLE_SECS - 1,
            false,
            false
        ));
        // 3. 窗口可见但失焦满 15 分钟 -> true
        assert!(should_auto_install_idle(
            "ready",
            true,
            false,
            true,
            0,
            false,
            AUTO_INSTALL_UNFOCUSED_IDLE_SECS,
            false,
            false
        ));
        // 4. 窗口可见但失焦不足 15 分钟 -> false
        assert!(!should_auto_install_idle(
            "ready",
            true,
            false,
            true,
            0,
            false,
            AUTO_INSTALL_UNFOCUSED_IDLE_SECS - 1,
            false,
            false
        ));
        // 5. 窗口可见且有焦点 -> false（即使传入极大计时也不触发）
        assert!(!should_auto_install_idle(
            "ready",
            true,
            false,
            true,
            AUTO_INSTALL_IDLE_SECS * 10,
            true,
            AUTO_INSTALL_UNFOCUSED_IDLE_SECS * 10,
            false,
            false
        ));
        // 6. busy / skipped / !auto_install / is_dev_build / 非 ready 均阻断 -> false
        // 分别验证隐藏满 10m 与失焦满 15m 两条通道都被基础护栏拦截
        for (vis, hid_s, foc, unfoc_s) in [
            (false, AUTO_INSTALL_IDLE_SECS, false, AUTO_INSTALL_IDLE_SECS),
            (true, 0, false, AUTO_INSTALL_UNFOCUSED_IDLE_SECS),
        ] {
            assert!(!should_auto_install_idle(
                "ready", true, false, vis, hid_s, foc, unfoc_s, true, false // busy
            ));
            assert!(!should_auto_install_idle(
                "ready", true, false, vis, hid_s, foc, unfoc_s, false, true // skipped
            ));
            assert!(!should_auto_install_idle(
                "ready", false, false, vis, hid_s, foc, unfoc_s, false, false // !auto_install
            ));
            assert!(!should_auto_install_idle(
                "ready", true, true, vis, hid_s, foc, unfoc_s, false, false // is_dev_build
            ));
            assert!(!should_auto_install_idle(
                "available", true, false, vis, hid_s, foc, unfoc_s, false, false // phase != ready
            ));
        }
    }

    #[test]
    fn test_sync_window_activity_transitions() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-updater-activity-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let ctrl = UpdaterController {
            data_dir: dir,
            current_version: "0.8.6".to_string(),
            is_dev_build: false,
            inner: Mutex::new(UpdaterInner {
                prefs: UpdaterPrefs::default(),
                phase: "ready".to_string(),
                version: "0.8.7".to_string(),
                date: String::new(),
                body: String::new(),
                downloaded_bytes: 0,
                total_bytes: None,
                error_reason: String::new(),
                error_message: String::new(),
                error_detail: String::new(),
                cached: None,
                window_hidden_since: None,
                window_unfocused_since: None,
            }),
            installing_guard: AtomicBool::new(false),
            rechecking_while_ready: AtomicBool::new(false),
            wake_notify: tokio::sync::Notify::new(),
        };

        let t0 = Instant::now();
        // 1. 最小化/隐藏启动双计时器
        {
            let mut guard = ctrl.inner.lock().unwrap();
            UpdaterController::apply_window_activity(&mut guard, false, false, t0);
            assert_eq!(guard.window_hidden_since, Some(t0));
            assert_eq!(guard.window_unfocused_since, Some(t0));
            // 后续轮询仍保持隐藏与失焦，不重置起始时间
            let t1 = t0 + Duration::from_secs(60);
            UpdaterController::apply_window_activity(&mut guard, false, false, t1);
            assert_eq!(guard.window_hidden_since, Some(t0));
            assert_eq!(guard.window_unfocused_since, Some(t0));
        }

        // 2. 窗口恢复可见但仍未聚焦：清零隐藏计时，保留失焦计时
        {
            let mut guard = ctrl.inner.lock().unwrap();
            let t2 = t0 + Duration::from_secs(120);
            UpdaterController::apply_window_activity(&mut guard, true, false, t2);
            assert_eq!(guard.window_hidden_since, None);
            assert_eq!(guard.window_unfocused_since, Some(t0));
        }

        // 3. 聚焦清零两个计时器
        ctrl.sync_window_activity(true, true);
        {
            let guard = ctrl.inner.lock().unwrap();
            assert_eq!(guard.window_hidden_since, None);
            assert_eq!(guard.window_unfocused_since, None);
        }

        // 4. 窗口可见但失焦：仅启动失焦计时，不启动隐藏计时
        ctrl.sync_window_activity(true, false);
        {
            let guard = ctrl.inner.lock().unwrap();
            assert_eq!(guard.window_hidden_since, None);
            assert!(guard.window_unfocused_since.is_some());
        }

        // 5. 事件钩子 set_window_focused(true) 清零双计时；set_window_visible(false) 同时置位双计时
        ctrl.set_window_focused(true);
        {
            let guard = ctrl.inner.lock().unwrap();
            assert_eq!(guard.window_hidden_since, None);
            assert_eq!(guard.window_unfocused_since, None);
        }
        ctrl.set_window_visible(false);
        {
            let guard = ctrl.inner.lock().unwrap();
            assert!(guard.window_hidden_since.is_some());
            assert!(guard.window_unfocused_since.is_some());
        }
        // 校验 should_auto_install_now 会在可见且聚焦时先校准清零并返回 false
        assert!(!ctrl.should_auto_install_now(true, true, false));
        {
            let guard = ctrl.inner.lock().unwrap();
            assert_eq!(guard.window_hidden_since, None);
            assert_eq!(guard.window_unfocused_since, None);
        }
    }

    #[test]
    fn test_next_delay_ms_in_ready_phase() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-updater-ready-delay-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let make_ctrl = |phase: &str,
                         checked_at: Option<i64>,
                         attempted_at: Option<i64>,
                         failures: u32| UpdaterController {
            data_dir: dir.clone(),
            current_version: "0.8.6".to_string(),
            is_dev_build: false,
            inner: Mutex::new(UpdaterInner {
                prefs: UpdaterPrefs {
                    checked_at,
                    attempted_at,
                    failures,
                    ..UpdaterPrefs::default()
                },
                phase: phase.to_string(),
                version: "0.8.7".to_string(),
                date: String::new(),
                body: String::new(),
                downloaded_bytes: 128,
                total_bytes: Some(128),
                error_reason: String::new(),
                error_message: String::new(),
                error_detail: String::new(),
                cached: None,
                window_hidden_since: None,
                window_unfocused_since: None,
            }),
            installing_guard: AtomicBool::new(false),
            rechecking_while_ready: AtomicBool::new(false),
            wake_notify: tokio::sync::Notify::new(),
        };

        let now = now_ms();
        // 1. ready 态刚检查过 15 分钟 -> 返回约 30 分钟（非硬编码 45m）
        let delay_15m = make_ctrl("ready", Some(now - 15 * 60_000), None, 0).next_delay_ms();
        assert!(
            delay_15m >= 29 * 60_000 && delay_15m <= 30 * 60_000 + 5_000,
            "expected ~30m remaining delay, got {delay_15m}ms"
        );
        assert!(delay_15m < CHECK_INTERVAL_MS);

        // 2. ready 态超过 45 分钟 -> 返回 0（允许周期复查换新包）
        let delay_50m = make_ctrl("ready", Some(now - 50 * 60_000), None, 0).next_delay_ms();
        assert_eq!(delay_50m, 0);

        // 3. ready 态复查失败 failures = 1 -> 返回 5 分钟退避（防每 60 秒刷请求）
        let delay_backoff = make_ctrl("ready", Some(now - 50 * 60_000), Some(now), 1).next_delay_ms();
        assert!(
            delay_backoff >= 4 * 60_000 && delay_backoff <= 5 * 60_000,
            "expected ~5m backoff delay, got {delay_backoff}ms"
        );

        // 4. record_ready_recheck_failure 保留 ready 态并写入退避状态
        let ctrl_fail = make_ctrl("ready", Some(now - 50 * 60_000), None, 0);
        assert_eq!(ctrl_fail.next_delay_ms(), 0);
        ctrl_fail.record_ready_recheck_failure();
        {
            let guard = ctrl_fail.inner.lock().unwrap();
            assert_eq!(guard.phase, "ready");
            assert_eq!(guard.prefs.failures, 1);
            assert!(guard.prefs.attempted_at.is_some());
        }
        let post_fail_delay = ctrl_fail.next_delay_ms();
        assert!(
            post_fail_delay >= 4 * 60_000 && post_fail_delay <= 5 * 60_000,
            "expected ~5m backoff after record_ready_recheck_failure, got {post_fail_delay}ms"
        );

        // 5. checking / downloading / installing / unsupported 仍返回 CHECK_INTERVAL_MS
        for blocked in ["checking", "downloading", "installing", "unsupported"] {
            assert_eq!(
                make_ctrl(blocked, Some(now - 50 * 60_000), None, 0).next_delay_ms(),
                CHECK_INTERVAL_MS,
                "phase {blocked} should defer for CHECK_INTERVAL_MS"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cleanup_stale_updater_temp_dirs_in() {
        fn set_dir_mtime(path: &Path, time: SystemTime) {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
                let file = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .open(path)
                    .unwrap();
                file.set_modified(time).unwrap();
            }
            #[cfg(not(windows))]
            {
                let file = fs::File::open(path).unwrap();
                file.set_modified(time).unwrap();
            }
        }

        let root = std::env::temp_dir().join(format!(
            "sevo-updater-temp-cleanup-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&root).unwrap();

        let now = SystemTime::now();
        let stale_time = now - Duration::from_secs(15 * 60);
        let fresh_time = now - Duration::from_secs(2 * 60);

        // 1. 超过 10 分钟的历史残留目录 -> 应被删除
        let stale_dir = root.join("Sevo-0.8.4-updater-uukySq");
        fs::create_dir_all(&stale_dir).unwrap();
        fs::write(stale_dir.join("Sevo_0.8.4_x64-setup.exe"), b"installer").unwrap();
        set_dir_mtime(&stale_dir, stale_time);

        // 2. 小于 10 分钟的新建目录 -> 保留不删
        let fresh_dir = root.join("Sevo-0.8.6-updater-fresh1");
        fs::create_dir_all(&fresh_dir).unwrap();
        fs::write(fresh_dir.join("Sevo_0.8.6_x64-setup.exe"), b"fresh").unwrap();
        set_dir_mtime(&fresh_dir, fresh_time);

        // 3. 不相关目录 -> 保留不删（即使时间也很久）
        let unrelated_1 = root.join("sevo-curator-123");
        let unrelated_2 = root.join("other-app-updater-abc");
        fs::create_dir_all(&unrelated_1).unwrap();
        fs::create_dir_all(&unrelated_2).unwrap();
        set_dir_mtime(&unrelated_1, stale_time);
        set_dir_mtime(&unrelated_2, stale_time);

        // 4. 普通文件（即使名称匹配且时间很久）-> 保留不删
        let regular_file = root.join("Sevo-0.8.4-updater-notadir.txt");
        fs::write(&regular_file, b"plain-file").unwrap();
        let f = fs::OpenOptions::new().write(true).open(&regular_file).unwrap();
        f.set_modified(stale_time).unwrap();
        drop(f);

        let removed = cleanup_stale_updater_temp_dirs_in(&root, now, Duration::from_secs(10 * 60));
        assert_eq!(removed, 1);
        assert!(!stale_dir.exists());
        assert!(fresh_dir.exists());
        assert!(unrelated_1.exists());
        assert!(unrelated_2.exists());
        assert!(regular_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_error_classification_and_db_backup_rotation() {
        assert_eq!(
            classify_updater_error("Permission denied on read-only volume", "install").0,
            "location"
        );
        assert_eq!(
            classify_updater_error("minisign signature invalid", "download").0,
            "download"
        );
        assert_eq!(
            classify_updater_error("dns error: failed to lookup host", "network").0,
            "network"
        );

        let dir = std::env::temp_dir().join(format!(
            "sevo-updater-backup-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sevo.db"), b"sqlite-dummy").unwrap();

        for i in 0..5 {
            let p = backup_database_before_upgrade(&dir, &format!("0.3.{i}")).unwrap();
            assert!(p.exists());
            std::thread::sleep(Duration::from_millis(5));
        }
        let count = fs::read_dir(dir.join("backups"))
            .unwrap()
            .filter_map(|e| e.ok())
            .count();
        assert_eq!(count, MAX_PRE_UPGRADE_BACKUPS);

        // Windows 升级前 sevo-mcp.exe 预清理与启动回收验证
        fs::write(dir.join("sevo-mcp.exe"), b"dummy-bin").unwrap();
        fs::write(dir.join("sevo-mcp.exe.old"), b"stale-old").unwrap();
        fs::write(dir.join("sevo-mcp.exe.old.1"), b"stale-old-1").unwrap();
        prepare_windows_mcp_binary_for_upgrade_in_dir(&dir);
        assert!(!dir.join("sevo-mcp.exe.old").exists());
        assert!(!dir.join("sevo-mcp.exe.old.1").exists());
        assert!(!dir.join("sevo-mcp.exe").exists());

        fs::write(dir.join("sevo-mcp.exe.old"), b"stale-old-again").unwrap();
        cleanup_stale_windows_mcp_backups_in_dir(&dir);
        assert!(!dir.join("sevo-mcp.exe.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_should_check_on_cold_start_guards() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-updater-cold-start-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let make_ctrl = |is_dev_build: bool, failures: u32, phase: &str| UpdaterController {
            data_dir: dir.clone(),
            current_version: "0.6.3".to_string(),
            is_dev_build,
            inner: Mutex::new(UpdaterInner {
                prefs: UpdaterPrefs {
                    checked_at: Some(now_ms()),
                    failures,
                    ..UpdaterPrefs::default()
                },
                phase: phase.to_string(),
                version: String::new(),
                date: String::new(),
                body: String::new(),
                downloaded_bytes: 0,
                total_bytes: None,
                error_reason: String::new(),
                error_message: String::new(),
                error_detail: String::new(),
                cached: None,
                window_hidden_since: None,
                window_unfocused_since: None,
            }),
            installing_guard: AtomicBool::new(false),
            rechecking_while_ready: AtomicBool::new(false),
            wake_notify: tokio::sync::Notify::new(),
        };

        // 1. Release build, idle, failures == 0 -> even if checked_at is recent, cold start MUST check
        assert!(make_ctrl(false, 0, "idle").should_check_on_cold_start());
        assert!(make_ctrl(false, 0, "current").should_check_on_cold_start());

        // 2. Dev build -> skipped
        assert!(!make_ctrl(true, 0, "idle").should_check_on_cold_start());

        // 3. Historical failures > 0 -> defer to exponential backoff
        assert!(!make_ctrl(false, 1, "error").should_check_on_cold_start());

        // 4. Active / unsupported phases -> skipped
        for blocked_phase in ["checking", "downloading", "installing", "unsupported"] {
            assert!(
                !make_ctrl(false, 0, blocked_phase).should_check_on_cold_start(),
                "phase {blocked_phase} must block cold-start check"
            );
        }
    }
}
