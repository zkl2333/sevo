use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AutomationRunLog, AutomationSettings, CuratorEngineConfigInput, CuratorModelOption,
    ModelSlotTarget, Overview, RunPipelineStep, RunStepItem,
};
#[cfg(test)]
use crate::seed::{seed_notes, seed_proposals};
use crate::skill_sync::inspect_synced_skills;

static PROPOSAL_SEQ: AtomicU64 = AtomicU64::new(1);
static CLUE_SEQ: AtomicU64 = AtomicU64::new(1);
static SESSION_USAGE_SEQ: AtomicU64 = AtomicU64::new(1);
static INITIALIZED_DB_PATHS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static OVERVIEW_OBS_REFRESH_AT: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();

pub fn normalize_note_lifecycle(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "short_term" => "short_term".to_string(),
        "preference" => "preference".to_string(),
        _ => "long_term".to_string(),
    }
}

pub fn parse_optional_note_lifecycle(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(normalize_note_lifecycle(trimmed))
    }
}

pub fn normalize_note_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dormant" => "dormant".to_string(),
        _ => "active".to_string(),
    }
}

const OVERVIEW_OBS_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

fn initialized_db_paths() -> &'static Mutex<HashSet<PathBuf>> {
    INITIALIZED_DB_PATHS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn canonical_db_key(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir)
        .unwrap_or_else(|_| data_dir.to_path_buf())
        .join("sevo.db")
}

pub(super) fn mark_observation_refreshed(data_dir: &Path) {
    let key = canonical_db_key(data_dir);
    let map = OVERVIEW_OBS_REFRESH_AT.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(key, Instant::now());
    }
}

fn should_refresh_observations_in_overview(data_dir: &Path) -> bool {
    let key = canonical_db_key(data_dir);
    let map = OVERVIEW_OBS_REFRESH_AT.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock() {
        if let Some(last) = guard.get(&key) {
            return last.elapsed() >= OVERVIEW_OBS_REFRESH_INTERVAL;
        }
    }
    true
}

pub const LOW_READ_RESCUE_EXPOSURE_THRESHOLD: u32 = 12;
pub const DORMANT_EXPOSURE_THRESHOLD: u32 = 25;
pub const NOTE_SESSION_USAGE_MAX_ROWS: i64 = 50_000;
pub const RSI_FUNNEL_WINDOW_DAYS: u32 = 14;

pub fn resolve_mcp_binary_path() -> String {
    let bin_name = if cfg!(windows) {
        "sevo-mcp.exe"
    } else {
        "sevo-mcp"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.exists() {
                return sibling.to_string_lossy().to_string();
            }
            let resources_sibling = dir.join("resources").join(bin_name);
            if resources_sibling.exists() {
                return resources_sibling.to_string_lossy().to_string();
            }
            if let Some(parent) = dir.parent() {
                let release_sibling = parent.join("release").join(bin_name);
                if release_sibling.exists() {
                    return release_sibling.to_string_lossy().to_string();
                }
            }
            return sibling.to_string_lossy().to_string();
        }
    }
    bin_name.to_string()
}

pub(crate) fn extract_real_user_home_candidate(home: &Path) -> Option<PathBuf> {
    let raw = home.to_string_lossy();
    let norm = raw.replace('\\', "/");
    let trimmed = norm.trim_end_matches('/');

    // macOS: /Users/<username>/<subpath...>
    if let Some(rest) = trimmed.strip_prefix("/Users/") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        if let (Some(user), Some(_sub)) = (parts.next(), parts.next()) {
            return Some(PathBuf::from("/Users").join(user));
        }
    }

    // Linux: /home/<username>/<subpath...>
    if let Some(rest) = trimmed.strip_prefix("/home/") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        if let (Some(user), Some(_sub)) = (parts.next(), parts.next()) {
            return Some(PathBuf::from("/home").join(user));
        }
    }

    // Windows: C:\Users\<username>\<subpath...> or C:/Users/<username>/<subpath...>
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 10 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        let after_drive = &trimmed[3..];
        if after_drive.len() >= 6 && after_drive[..6].eq_ignore_ascii_case("users/") {
            let rest = &after_drive[6..];
            let mut parts = rest.split('/').filter(|s| !s.is_empty());
            if let (Some(user), Some(_sub)) = (parts.next(), parts.next()) {
                let drive = &trimmed[..2];
                return Some(PathBuf::from(format!("{drive}/Users/{user}")));
            }
        }
    }

    None
}

pub(crate) fn resolve_data_dir_from_home_with<F>(home: &Path, db_exists: F) -> PathBuf
where
    F: Fn(&Path) -> bool,
{
    let direct = home.join(".sevo");
    if db_exists(&direct.join("sevo.db")) {
        return direct;
    }
    if let Some(real_home) = extract_real_user_home_candidate(home) {
        let real_sevo = real_home.join(".sevo");
        if db_exists(&real_sevo.join("sevo.db")) {
            return real_sevo;
        }
    }
    direct
}

pub fn resolve_data_dir() -> PathBuf {
    if let Ok(val) = std::env::var("SEVO_DATA_DIR") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let home_opt = if cfg!(target_os = "windows") {
        std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"))
    } else {
        std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
    };

    if let Ok(home) = home_opt {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return resolve_data_dir_from_home_with(Path::new(trimmed), |db| db.is_file());
        }
    }

    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".sevo")
}

fn now_str() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn format_ms_as_local_datetime(ms: i64) -> String {
    if ms <= 0 {
        return now_str();
    }
    match chrono::DateTime::from_timestamp_millis(ms) {
        Some(dt) => dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string(),
        None => now_str(),
    }
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("检查 {table} 表结构失败: {e}"))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("读取 {table} 字段失败: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("解析 {table} 字段失败: {e}"))?;
    if !cols.iter().any(|c| c == column) {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )
        .map_err(|e| format!("迁移 {table}.{column} 失败: {e}"))?;
    }
    Ok(())
}

pub fn parse_local_datetime(ts: &str) -> Option<chrono::DateTime<Local>> {
    use chrono::TimeZone;
    let naive = chrono::NaiveDateTime::parse_from_str(ts.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    Local.from_local_datetime(&naive).earliest()
}

pub fn is_timestamp_strictly_later(later: &str, earlier: &str) -> bool {
    let l = later.trim();
    let e = earlier.trim();
    if l.is_empty() || e.is_empty() {
        return false;
    }
    match (parse_local_datetime(l), parse_local_datetime(e)) {
        (Some(ld), Some(ed)) => ld > ed,
        _ => l > e,
    }
}

fn now_hhmm() -> String {
    Local::now().format("%H:%M").to_string()
}

fn project_folder(project: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in project.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == ' ' || ch == '_' || ch == '-' {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else if !ch.is_control()
            && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            out.push(ch);
            prev_dash = false;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '.');
    if trimmed.is_empty() {
        "general".to_string()
    } else {
        trimmed.to_string()
    }
}


mod paths_and_git;
mod fts_and_text;
mod notes;
mod proposals;
mod clues_and_diagnostics;
mod sync_and_spaces;
#[cfg(test)]
mod tests;

pub use paths_and_git::*;
pub use fts_and_text::*;
pub use clues_and_diagnostics::{ReconcileEvidenceStat, SessionNoteEvidenceInput};
pub(crate) use fts_and_text::ERR_PATCH_TARGET_DRIFT;
pub use proposals::AutonomousGateReport;
pub(crate) use proposals::{
    AUTO_ADMIT_EDIT_NOTE_MAX_CHARS, AUTO_ADMIT_NEW_NOTE_MAX_CHARS,
    AUTO_ADMIT_PINNED_NOTE_MAX_CHARS, SELF_HEAL_BLOAT_THRESHOLD_CHARS,
};
pub use crate::models::{
    ObservationRefreshSummary, ObservationRegressionCandidate, SessionNoteContacts,
    OBSERVATION_TARGET_SESSIONS,
};
use fts_and_text::build_search_tokens;
use sync_and_spaces::default_device_name;

pub struct SevoStore {
    pub(super) data_dir: PathBuf,
    pub(super) conn: Connection,
    pub(super) skills_dir_override: Option<PathBuf>,
    pub(super) home_override: Option<PathBuf>,
}

impl SevoStore {
    pub fn open(data_dir: PathBuf) -> Result<Self, String> {
        Self::open_internal(data_dir, None, None)
    }

    pub fn open_with_skills_dir(data_dir: PathBuf, skills_dir: PathBuf) -> Result<Self, String> {
        Self::open_internal(data_dir, Some(skills_dir), None)
    }

    #[cfg(test)]
    pub fn open_with_home(data_dir: PathBuf, home_dir: PathBuf) -> Result<Self, String> {
        let skills_dir = home_dir.join(".agents").join("skills");
        Self::open_internal(data_dir, Some(skills_dir), Some(home_dir))
    }

    fn open_internal(
        data_dir: PathBuf,
        skills_dir_override: Option<PathBuf>,
        home_override: Option<PathBuf>,
    ) -> Result<Self, String> {
        fs::create_dir_all(&data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
        fs::create_dir_all(data_dir.join("personal"))
            .map_err(|e| format!("创建个人笔记目录失败: {e}"))?;
        fs::create_dir_all(data_dir.join("team"))
            .map_err(|e| format!("创建协作笔记目录失败: {e}"))?;

        let db_path = data_dir.join("sevo.db");
        let cache_key = canonical_db_key(&data_dir);
        let db_already_existed = db_path.exists();
        if !db_already_existed {
            if let Ok(mut set) = initialized_db_paths().lock() {
                set.remove(&cache_key);
            }
        }
        let needs_init = !db_already_existed
            || initialized_db_paths()
                .lock()
                .map(|set| !set.contains(&cache_key))
                .unwrap_or(true);

        let conn = Connection::open(&db_path).map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")
            .map_err(|e| format!("配置 SQLite 超时失败: {e}"))?;

        let store = Self {
            data_dir,
            conn,
            skills_dir_override,
            home_override,
        };
        if needs_init {
            store
                .conn
                .execute_batch("PRAGMA journal_mode = WAL;")
                .map_err(|e| format!("配置 SQLite 并发模式失败: {e}"))?;
            store.init_schema()?;
            store.init_default_settings()?;
            if let Ok(mut set) = initialized_db_paths().lock() {
                set.insert(cache_key);
            }
        }
        let _ = store.purge_ephemeral_probe_usage();
        Ok(store)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn resolve_skills_dir(&self) -> PathBuf {
        if let Some(ref override_dir) = self.skills_dir_override {
            return override_dir.clone();
        }
        #[cfg(not(test))]
        if let Ok(val) = std::env::var("SEVO_SKILLS_DIR") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Ok(setting) = self.get_setting("skills_dir", "") {
            let trimmed = setting.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        #[cfg(test)]
        {
            self.data_dir.join("generated_skills")
        }
        #[cfg(not(test))]
        {
            crate::skill_sync::default_user_skills_dir()
        }
    }

    fn note_disk_path(&self, scope: &str, project: &str, slug: &str) -> PathBuf {
        self.data_dir
            .join(scope)
            .join(project_folder(project))
            .join(format!("{slug}.md"))
    }

    fn write_note_file(&self, path: &Path, content: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建笔记子目录失败: {e}"))?;
        }
        fs::write(path, content).map_err(|e| format!("写入 Markdown 文件失败: {e}"))
    }

    fn init_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "
                PRAGMA journal_mode = WAL;
                CREATE TABLE IF NOT EXISTS notes (
                    id TEXT PRIMARY KEY,
                    scope TEXT NOT NULL,
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    content TEXT NOT NULL,
                    file_path TEXT NOT NULL,
                    version INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL,
                    trigger_hint TEXT NOT NULL DEFAULT '',
                    pinned INTEGER NOT NULL DEFAULT 0,
                    hit_count INTEGER NOT NULL DEFAULT 0,
                    exposed_count INTEGER NOT NULL DEFAULT 0,
                    last_hit_at TEXT NOT NULL DEFAULT '',
                    lifecycle TEXT NOT NULL DEFAULT 'long_term',
                    status TEXT NOT NULL DEFAULT 'active',
                    UNIQUE(scope, project, slug)
                );

                CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
                    note_id UNINDEXED,
                    scope UNINDEXED,
                    project,
                    title_tokens,
                    hint_tokens,
                    body_tokens,
                    tokenize='unicode61'
                );

                CREATE TABLE IF NOT EXISTS revisions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    note_id TEXT NOT NULL,
                    version INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS proposals (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    project TEXT NOT NULL,
                    target_note_id TEXT NOT NULL,
                    target_slug TEXT NOT NULL DEFAULT '',
                    source_context TEXT NOT NULL,
                    before_text TEXT NOT NULL,
                    after_text TEXT NOT NULL,
                    compact_after_text TEXT NOT NULL,
                    trigger_hint TEXT NOT NULL DEFAULT '',
                    summary_json TEXT NOT NULL DEFAULT '[]',
                    status TEXT NOT NULL DEFAULT 'pending',
                    reject_reason TEXT,
                    needs_rewrite INTEGER NOT NULL DEFAULT 0,
                    revision_count INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    auto_applied INTEGER NOT NULL DEFAULT 0,
                    applied_at TEXT NOT NULL DEFAULT '',
                    gate_hold_reason TEXT NOT NULL DEFAULT '',
                    undone_at TEXT NOT NULL DEFAULT '',
                    pre_apply_text TEXT NOT NULL DEFAULT '',
                    target_pinned INTEGER,
                    target_project TEXT NOT NULL DEFAULT '',
                    split_payload_json TEXT NOT NULL DEFAULT '',
                    pre_apply_meta_json TEXT NOT NULL DEFAULT '',
                    applied_note_version INTEGER NOT NULL DEFAULT 0,
                    observation_status TEXT NOT NULL DEFAULT '',
                    observed_sessions INTEGER NOT NULL DEFAULT 0,
                    rollback_reason TEXT NOT NULL DEFAULT '',
                    lifecycle TEXT NOT NULL DEFAULT ''
                );

                DROP TABLE IF EXISTS habits;

                CREATE TABLE IF NOT EXISTS team_inbox (
                    id TEXT PRIMARY KEY,
                    note_id TEXT NOT NULL,
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    content TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    author TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'queued',
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS source_cursors (
                    source TEXT NOT NULL,
                    locator TEXT NOT NULL,
                    mtime_ms INTEGER NOT NULL DEFAULT 0,
                    byte_offset INTEGER NOT NULL DEFAULT 0,
                    last_seq INTEGER NOT NULL DEFAULT 0,
                    extra_json TEXT NOT NULL DEFAULT '{}',
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY(source, locator)
                );

                CREATE TABLE IF NOT EXISTS clues (
                    id TEXT PRIMARY KEY,
                    source TEXT NOT NULL,
                    canonical_thread_id TEXT,
                    project_path TEXT,
                    project TEXT NOT NULL,
                    signal_kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    anchors_json TEXT NOT NULL DEFAULT '[]',
                    snippet TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL DEFAULT 'pending',
                    proposal_id TEXT,
                    created_at TEXT NOT NULL,
                    occurred_at TEXT NOT NULL DEFAULT '',
                    triage_status TEXT NOT NULL DEFAULT '',
                    triage_priority INTEGER NOT NULL DEFAULT 0,
                    triage_reason TEXT NOT NULL DEFAULT '',
                    related_note_id TEXT NOT NULL DEFAULT '',
                    related_skill_slug TEXT NOT NULL DEFAULT ''
                );

                CREATE TABLE IF NOT EXISTS project_mappings (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    project TEXT NOT NULL,
                    dir_path TEXT NOT NULL UNIQUE,
                    is_git INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS project_identities (
                    repo_identity TEXT PRIMARY KEY,
                    project TEXT NOT NULL,
                    manual INTEGER NOT NULL DEFAULT 0,
                    updated_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS trusted_peers (
                    endpoint_id TEXT PRIMARY KEY,
                    device_name TEXT NOT NULL,
                    role TEXT NOT NULL,
                    shared_projects_json TEXT NOT NULL DEFAULT '[]',
                    addr_hints_json TEXT NOT NULL DEFAULT '[]',
                    last_synced_at TEXT NOT NULL DEFAULT '从未',
                    last_sync_status TEXT NOT NULL DEFAULT '已配对',
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS project_spaces (
                    project TEXT PRIMARY KEY,
                    mode TEXT NOT NULL DEFAULT 'review',
                    local_role TEXT NOT NULL DEFAULT 'maintainer',
                    updated_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS dismissal_feedback (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    project TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS rsi_dismissed_pairs (
                    pair_key TEXT PRIMARY KEY,
                    created_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS clue_session_notes (
                    clue_id TEXT PRIMARY KEY,
                    note_ids_json TEXT NOT NULL DEFAULT '[]',
                    exposed_note_ids_json TEXT NOT NULL DEFAULT '[]',
                    read_note_ids_json TEXT NOT NULL DEFAULT '[]'
                );

                CREATE TABLE IF NOT EXISTS deleted_personal_notes (
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    deleted_at TEXT NOT NULL,
                    content_hash TEXT NOT NULL DEFAULT '',
                    PRIMARY KEY (project, slug)
                );

                CREATE TABLE IF NOT EXISTS note_session_usage (
                    session_id TEXT NOT NULL,
                    note_id TEXT NOT NULL,
                    event_kind TEXT NOT NULL,
                    cwd TEXT NOT NULL DEFAULT '',
                    created_at TEXT NOT NULL,
                    PRIMARY KEY (session_id, note_id, event_kind)
                );

                CREATE TABLE IF NOT EXISTS rsi_diagnostics (
                    diag_key TEXT PRIMARY KEY,
                    diag_kind TEXT NOT NULL,
                    project TEXT NOT NULL DEFAULT '',
                    target_id TEXT NOT NULL,
                    target_version INTEGER NOT NULL DEFAULT 0,
                    related_clue_id TEXT NOT NULL DEFAULT '',
                    payload_json TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_clues_status ON clues(status);
                CREATE INDEX IF NOT EXISTS idx_dismissal_feedback_created ON dismissal_feedback(created_at);
                CREATE INDEX IF NOT EXISTS idx_clues_thread ON clues(canonical_thread_id);
                CREATE INDEX IF NOT EXISTS idx_project_mappings_project ON project_mappings(project);
                CREATE INDEX IF NOT EXISTS idx_project_identities_project ON project_identities(project);
                CREATE INDEX IF NOT EXISTS idx_note_session_usage_cwd ON note_session_usage(cwd, created_at);
                CREATE INDEX IF NOT EXISTS idx_note_session_usage_created ON note_session_usage(created_at);
                CREATE INDEX IF NOT EXISTS idx_rsi_diagnostics_kind ON rsi_diagnostics(diag_kind);
                ",
            )
            .map_err(|e| format!("初始化表结构失败: {e}"))?;
        self.ensure_note_columns()?;
        self.ensure_proposal_columns()?;
        self.ensure_clue_columns()?;
        ensure_column(&self.conn, "clues", "occurred_at", "TEXT NOT NULL DEFAULT ''")?;
        self.ensure_clue_session_notes_columns()?;
        self.ensure_trusted_peer_columns()?;
        self.ensure_notes_fts_columns()?;
        self.backfill_project_identities_from_mappings();
        Ok(())
    }

    fn ensure_notes_fts_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(notes_fts)")
            .map_err(|e| format!("检查 notes_fts 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 notes_fts 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 notes_fts 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "title_tokens") {
            self.conn
                .execute_batch(
                    "DROP TABLE IF EXISTS notes_fts;
                     CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
                         note_id UNINDEXED,
                         scope UNINDEXED,
                         project,
                         title_tokens,
                         hint_tokens,
                         body_tokens,
                         tokenize='unicode61'
                     );",
                )
                .map_err(|e| format!("升级 notes_fts 多列全文索引结构失败: {e}"))?;
            self.rebuild_all_notes_fts()?;
        }
        Ok(())
    }

    fn ensure_clue_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(clues)")
            .map_err(|e| format!("检查 clues 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 clues 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 clues 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "triage_status") {
            self.conn
                .execute(
                    "ALTER TABLE clues ADD COLUMN triage_status TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 clues.triage_status 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "triage_priority") {
            self.conn
                .execute(
                    "ALTER TABLE clues ADD COLUMN triage_priority INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 clues.triage_priority 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "triage_reason") {
            self.conn
                .execute(
                    "ALTER TABLE clues ADD COLUMN triage_reason TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 clues.triage_reason 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "related_note_id") {
            self.conn
                .execute(
                    "ALTER TABLE clues ADD COLUMN related_note_id TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 clues.related_note_id 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "related_skill_slug") {
            self.conn
                .execute(
                    "ALTER TABLE clues ADD COLUMN related_skill_slug TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 clues.related_skill_slug 失败: {e}"))?;
        }
        Ok(())
    }

    fn backfill_project_identities_from_mappings(&self) {
        if let Ok(records) = self.list_project_mapping_records() {
            for rec in records {
                if Path::new(&rec.dir_path).exists() {
                    self.record_git_identity_for_path(&rec.project, &rec.dir_path, true);
                }
            }
        }
    }

    fn ensure_note_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(notes)")
            .map_err(|e| format!("检查 notes 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 notes 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 notes 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "trigger_hint") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN trigger_hint TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 notes.trigger_hint 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "pinned") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 notes.pinned 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "hit_count") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN hit_count INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 notes.hit_count 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "last_hit_at") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN last_hit_at TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 notes.last_hit_at 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "exposed_count") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN exposed_count INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 notes.exposed_count 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "lifecycle") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN lifecycle TEXT NOT NULL DEFAULT 'long_term'",
                    [],
                )
                .map_err(|e| format!("迁移 notes.lifecycle 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "status") {
            self.conn
                .execute(
                    "ALTER TABLE notes ADD COLUMN status TEXT NOT NULL DEFAULT 'active'",
                    [],
                )
                .map_err(|e| format!("迁移 notes.status 失败: {e}"))?;
        }
        Ok(())
    }

    fn ensure_proposal_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(proposals)")
            .map_err(|e| format!("检查 proposals 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 proposals 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 proposals 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "target_slug") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN target_slug TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.target_slug 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "needs_rewrite") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN needs_rewrite INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.needs_rewrite 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "trigger_hint") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN trigger_hint TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.trigger_hint 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "target_type") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN target_type TEXT NOT NULL DEFAULT 'note'",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.target_type 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "summary_json") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN summary_json TEXT NOT NULL DEFAULT '[]'",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.summary_json 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "auto_applied") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN auto_applied INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.auto_applied 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "applied_at") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN applied_at TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.applied_at 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "gate_hold_reason") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN gate_hold_reason TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.gate_hold_reason 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "undone_at") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN undone_at TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.undone_at 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "pre_apply_text") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN pre_apply_text TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.pre_apply_text 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "target_pinned") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN target_pinned INTEGER",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.target_pinned 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "target_project") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN target_project TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.target_project 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "split_payload_json") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN split_payload_json TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.split_payload_json 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "pre_apply_meta_json") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN pre_apply_meta_json TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.pre_apply_meta_json 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "applied_note_version") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN applied_note_version INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.applied_note_version 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "observation_status") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN observation_status TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.observation_status 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "observed_sessions") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN observed_sessions INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.observed_sessions 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "rollback_reason") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN rollback_reason TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.rollback_reason 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "lifecycle") {
            self.conn
                .execute(
                    "ALTER TABLE proposals ADD COLUMN lifecycle TEXT NOT NULL DEFAULT ''",
                    [],
                )
                .map_err(|e| format!("迁移 proposals.lifecycle 失败: {e}"))?;
        }
        Ok(())
    }

    fn ensure_clue_session_notes_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(clue_session_notes)")
            .map_err(|e| format!("检查 clue_session_notes 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 clue_session_notes 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 clue_session_notes 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "exposed_note_ids_json") {
            self.conn
                .execute(
                    "ALTER TABLE clue_session_notes ADD COLUMN exposed_note_ids_json TEXT NOT NULL DEFAULT '[]'",
                    [],
                )
                .map_err(|e| format!("迁移 clue_session_notes.exposed_note_ids_json 失败: {e}"))?;
        }
        if !cols.iter().any(|c| c == "read_note_ids_json") {
            self.conn
                .execute(
                    "ALTER TABLE clue_session_notes ADD COLUMN read_note_ids_json TEXT NOT NULL DEFAULT '[]'",
                    [],
                )
                .map_err(|e| format!("迁移 clue_session_notes.read_note_ids_json 失败: {e}"))?;
        }
        Ok(())
    }

    fn ensure_trusted_peer_columns(&self) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(trusted_peers)")
            .map_err(|e| format!("检查 trusted_peers 表结构失败: {e}"))?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取 trusted_peers 字段失败: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 trusted_peers 字段失败: {e}"))?;

        if !cols.iter().any(|c| c == "shared_projects_json") {
            self.conn
                .execute(
                    "ALTER TABLE trusted_peers ADD COLUMN shared_projects_json TEXT NOT NULL DEFAULT '[]'",
                    [],
                )
                .map_err(|e| format!("迁移 trusted_peers.shared_projects_json 失败: {e}"))?;
        }
        Ok(())
    }

    fn upsert_fts(&self, id: &str, scope: &str, project: &str, title: &str, content: &str) -> Result<(), String> {
        let raw_hint: String = self
            .conn
            .query_row(
                "SELECT trigger_hint FROM notes WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .unwrap_or(None)
            .unwrap_or_default();
        self.conn
            .execute("DELETE FROM notes_fts WHERE note_id = ?1", params![id])
            .map_err(|e| format!("清理旧全文索引失败: {e}"))?;

        let project_tokens = build_search_tokens(project);
        let title_tokens = build_search_tokens(title);
        let hint_text = effective_trigger_hint(&raw_hint, title, content);
        let hint_tokens = build_search_tokens(&hint_text);
        let body_tokens = build_search_tokens(content);
        self.conn
            .execute(
                "INSERT INTO notes_fts (note_id, scope, project, title_tokens, hint_tokens, body_tokens)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, scope, project_tokens, title_tokens, hint_tokens, body_tokens],
            )
            .map_err(|e| format!("更新全文索引失败: {e}"))?;
        Ok(())
    }

    pub fn rebuild_all_notes_fts(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM notes_fts", [])
            .map_err(|e| format!("清空全文索引失败: {e}"))?;
        let mut stmt = self
            .conn
            .prepare("SELECT id, scope, project, title, content FROM notes")
            .map_err(|e| format!("查询待重建索引笔记失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| format!("读取待重建索引笔记失败: {e}"))?;
        let notes: Vec<(String, String, String, String, String)> = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("收集待重建索引笔记失败: {e}"))?;
        for (id, scope, project, title, content) in notes {
            self.upsert_fts(&id, &scope, &project, &title, &content)?;
        }
        Ok(())
    }

    fn init_default_settings(&self) -> Result<(), String> {
        let hhmm = now_hhmm();
        let device_name = default_device_name();
        for (k, v) in [
            ("host_mode", "false"),
            ("team_version", "0"),
            ("last_synced_at", hhmm.as_str()),
            ("host_address", "http://192.168.31.88:7340/sevo"),
            ("skill_sync_enabled", "true"),
            ("skill_last_synced_at", ""),
            ("p2p_enabled", "true"),
            ("p2p_lan_only", "false"),
            ("p2p_device_name", device_name.as_str()),
        ] {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
                    params![k, v],
                )
                .map_err(|e| format!("初始化设置失败: {e}"))?;
        }

        let existing_key = self.get_setting("p2p_secret_key_hex", "")?;
        if decode_hex_32(&existing_key).is_err() {
            let secret = iroh::SecretKey::generate();
            let hex = encode_hex(&secret.to_bytes());
            self.set_setting("p2p_secret_key_hex", &hex)?;
        }

        Ok(())
    }

    #[cfg(test)]
    pub fn seed_demo_data(&self) -> Result<(), String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .map_err(|e| format!("查询笔记数量失败: {e}"))?;

        if count > 0 {
            return Ok(());
        }

        let now = now_str();
        for note in seed_notes() {
            let disk_path = self.note_disk_path(note.scope, note.project, note.slug);
            self.write_note_file(&disk_path, note.content)?;
            let path_str = disk_path.to_string_lossy().to_string();

            self.conn
                .execute(
                    "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        note.id,
                        note.scope,
                        note.project,
                        note.slug,
                        note.title,
                        note.content,
                        path_str,
                        note.version,
                        now
                    ],
                )
                .map_err(|e| format!("初始化笔记失败: {e}"))?;

            self.upsert_fts(note.id, note.scope, note.project, note.title, note.content)?;

            self.conn
                .execute(
                    "INSERT INTO revisions (note_id, version, content, summary, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![note.id, note.version, note.content, "初始版本", now],
                )
                .map_err(|e| format!("初始化版本记录失败: {e}"))?;
        }

        for p in seed_proposals() {
            self.conn
                .execute(
                    "INSERT INTO proposals (id, kind, title, project, target_note_id, source_context, before_text, after_text, compact_after_text, status, revision_count, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', 0, ?10)",
                    params![
                        p.id,
                        p.kind,
                        p.title,
                        p.project,
                        p.target_note_id,
                        p.source_context,
                        p.before_text,
                        p.after_text,
                        p.compact_after_text,
                        now
                    ],
                )
                .map_err(|e| format!("初始化待处理建议失败: {e}"))?;
        }

        self.set_setting("team_version", "14")?;
        Ok(())
    }

    fn current_last_synced_at(&self) -> Result<String, String> {
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'last_synced_at'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("读取同步时间失败: {e}"))?;
        match existing {
            Some(val) if !val.trim().is_empty() => Ok(val),
            _ => {
                let hhmm = now_hhmm();
                self.set_setting("last_synced_at", &hhmm)?;
                Ok(hhmm)
            }
        }
    }

    pub(crate) fn get_setting(&self, key: &str, default_val: &str) -> Result<String, String> {
        let val: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("读取设置失败: {e}"))?;
        Ok(val.unwrap_or_else(|| default_val.to_string()))
    }

    pub(crate) fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|e| format!("保存设置失败: {e}"))?;
        Ok(())
    }

    pub fn get_overview(&self) -> Result<Overview, String> {
        if should_refresh_observations_in_overview(&self.data_dir) {
            let _ = self.refresh_proposal_observations();
        }
        let pending_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM proposals WHERE status = 'pending'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计待处理失败: {e}"))?;
        let clue_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM clues WHERE status = 'pending'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计待提炼线索失败: {e}"))?;
        let personal_note_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE scope = 'personal'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计个人笔记失败: {e}"))?;
        let team_note_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE scope = 'team'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计协作笔记失败: {e}"))?;
        let last_synced_at = self.current_last_synced_at()?;
        let shared_project_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM project_spaces", [], |row| row.get(0))
            .map_err(|e| format!("统计协作项目数失败: {e}"))?;
        let synced_skill_count = inspect_synced_skills(&self.resolve_skills_dir()).len();
        let source_cursor_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM source_cursors", [], |row| row.get(0))
            .map_err(|e| format!("统计跟踪会话数失败: {e}"))?;
        let total_clue_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clues", [], |row| row.get(0))
            .map_err(|e| format!("统计总线索数失败: {e}"))?;
        let dismissed_clue_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM clues WHERE status = 'dismissed'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计已过滤杂音数失败: {e}"))?;
        let active_hit_note_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE hit_count > 0",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计已命中笔记数失败: {e}"))?;
        let total_hit_count: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(hit_count), 0) FROM notes",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计累计命中次数失败: {e}"))?;
        let workflow_skill_count = self.count_managed_workflow_skills();
        let approved_proposal_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM proposals WHERE status = 'approved'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计已完成更新数失败: {e}"))?;
        let maintenance_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM proposals WHERE status = 'approved' AND kind IN ('清理', '修正')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("统计维护更新次数失败: {e}"))?;
        let mut project_hit_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut project_note_counts: BTreeMap<String, usize> = BTreeMap::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT project, COUNT(*), COALESCE(SUM(hit_count), 0) FROM notes GROUP BY project",
                )
                .map_err(|e| format!("查询各项目统计失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let project: String = row.get(0)?;
                    let cnt: i64 = row.get(1)?;
                    let hits: i64 = row.get(2)?;
                    Ok((project, cnt.max(0) as usize, hits.max(0) as u64))
                })
                .map_err(|e| format!("读取各项目统计失败: {e}"))?;
            for row in rows.flatten() {
                if !row.0.trim().is_empty() {
                    project_note_counts.insert(row.0.clone(), row.1);
                    project_hit_counts.insert(row.0, row.2);
                }
            }
        }

        Ok(Overview {
            pending_count: pending_count as usize,
            clue_count: clue_count as usize,
            personal_note_count: personal_note_count as usize,
            team_note_count: team_note_count as usize,
            last_synced_at,
            shared_project_count: shared_project_count as usize,
            data_dir: self.data_dir.to_string_lossy().to_string(),
            mcp_binary_path: resolve_mcp_binary_path(),
            synced_skill_count,
            source_cursor_count: source_cursor_count.max(0) as usize,
            total_clue_count: total_clue_count.max(0) as usize,
            dismissed_clue_count: dismissed_clue_count.max(0) as usize,
            active_hit_note_count: active_hit_note_count.max(0) as usize,
            total_hit_count: total_hit_count.max(0) as u64,
            workflow_skill_count,
            approved_proposal_count: approved_proposal_count.max(0) as usize,
            maintenance_count: maintenance_count.max(0) as usize,
            project_hit_counts,
            project_note_counts,
        })
    }

    fn count_managed_workflow_skills(&self) -> usize {
        let skills_root = self.data_dir.join("skills");
        if !skills_root.is_dir() {
            return 0;
        }
        let Ok(entries) = fs::read_dir(&skills_root) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.') {
                    return false;
                }
                let path = entry.path();
                path.is_dir() && path.join("SKILL.md").is_file()
            })
            .count()
    }


    fn normalize_reasoning_effort(raw: &str) -> String {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => "off".to_string(),
            "low" => "low".to_string(),
            "medium" => "medium".to_string(),
            "high" => "high".to_string(),
            _ => String::new(),
        }
    }

    fn sanitize_slot_chain(slots: &[ModelSlotTarget]) -> Vec<ModelSlotTarget> {
        let mut out: Vec<ModelSlotTarget> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for slot in slots {
            let engine_id = slot.engine_id.trim().to_string();
            if engine_id.is_empty() {
                continue;
            }
            let model = slot.model.trim().to_string();
            let reasoning_effort = Self::normalize_reasoning_effort(&slot.reasoning_effort);
            let key = (engine_id.to_ascii_lowercase(), model.to_ascii_lowercase());
            if seen.insert(key) {
                out.push(ModelSlotTarget {
                    engine_id,
                    model,
                    reasoning_effort,
                });
                if out.len() >= 3 {
                    break;
                }
            }
        }
        out
    }

    pub fn get_automation_settings(&self) -> Result<AutomationSettings, String> {
        let raw = self.get_setting("automation_settings", "")?;
        if raw.trim().is_empty() {
            return Ok(AutomationSettings::default());
        }
        let val: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => return Ok(AutomationSettings::default()),
        };
        let mut settings: AutomationSettings =
            serde_json::from_value(val.clone()).unwrap_or_else(|_| AutomationSettings::default());

        // 一次性平滑读取迁移：将旧版标量字段迁入 quality_slots / fast_slots
        if val.get("qualitySlots").is_none() {
            let q_id = val
                .get("qualityEngineId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if !q_id.is_empty() {
                let q_model = val
                    .get("qualityModel")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let q_effort = val
                    .get("qualityReasoningEffort")
                    .and_then(|v| v.as_str())
                    .map(Self::normalize_reasoning_effort)
                    .unwrap_or_default();
                settings.quality_slots = vec![ModelSlotTarget {
                    engine_id: q_id.to_string(),
                    model: q_model,
                    reasoning_effort: q_effort,
                }];
            }
        }

        if val.get("fastSlots").is_none() {
            let f_id = val
                .get("fastEngineId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            let f_model = val
                .get("fastModel")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let f_effort = val
                .get("fastReasoningEffort")
                .and_then(|v| v.as_str())
                .map(Self::normalize_reasoning_effort)
                .unwrap_or_default();
            if !f_id.is_empty() {
                settings.fast_slots = vec![ModelSlotTarget {
                    engine_id: f_id.to_string(),
                    model: f_model,
                    reasoning_effort: f_effort,
                }];
            } else if (!f_model.is_empty() || !f_effort.is_empty())
                && !settings.quality_slots.is_empty()
            {
                let base_id = settings.quality_slots[0].engine_id.clone();
                settings.fast_slots = vec![ModelSlotTarget {
                    engine_id: base_id,
                    model: f_model,
                    reasoning_effort: f_effort,
                }];
            }
        }

        settings.quality_slots = Self::sanitize_slot_chain(&settings.quality_slots);
        settings.fast_slots = Self::sanitize_slot_chain(&settings.fast_slots);

        if settings.mode == "triage_only" {
            settings.mode = "autonomous".to_string();
        } else if !matches!(
            settings.mode.as_str(),
            "manual" | "full_pipeline" | "autonomous"
        ) {
            settings.mode = "autonomous".to_string();
        }
        Ok(settings)
    }

    pub fn save_automation_settings(&self, settings: &AutomationSettings) -> Result<(), String> {
        let mode = match settings.mode.trim() {
            "triage_only" | "autonomous" => "autonomous",
            "full_pipeline" => "full_pipeline",
            _ => "manual",
        }
        .to_string();
        let quality_slots = Self::sanitize_slot_chain(&settings.quality_slots);
        let fast_slots = Self::sanitize_slot_chain(&settings.fast_slots);
        let primary_quality_id = quality_slots
            .first()
            .map(|s| s.engine_id.clone())
            .unwrap_or_default();
        let clamped = AutomationSettings {
            mode,
            scan_interval_mins: settings.scan_interval_mins.clamp(5, 24 * 60),
            auto_sync_enabled: settings.auto_sync_enabled,
            auto_sync_interval_mins: settings.auto_sync_interval_mins.clamp(5, 24 * 60),
            quality_slots,
            fast_slots,
            max_triage_batches_per_run: settings.max_triage_batches_per_run.clamp(1, 20),
            min_clues_to_curate: settings.min_clues_to_curate.clamp(1, 20),
            max_curate_batches_per_run: settings.max_curate_batches_per_run.clamp(1, 10),
            max_pending_proposals: settings.max_pending_proposals.clamp(1, 50),
        };
        let raw = serde_json::to_string(&clamped)
            .map_err(|e| format!("序列化后台自动化设置失败: {e}"))?;
        self.set_setting("automation_settings", &raw)?;
        if !primary_quality_id.is_empty() {
            let _ = self.set_setting("curator_default_engine", &primary_quality_id);
        }
        Ok(())
    }

    pub fn list_automation_run_logs(&self) -> Result<Vec<AutomationRunLog>, String> {
        let raw = self.get_setting("automation_run_logs_json", "[]")?;
        Ok(serde_json::from_str::<Vec<AutomationRunLog>>(&raw).unwrap_or_default())
    }

    pub fn append_automation_run_log(&self, entry: AutomationRunLog) -> Result<Vec<AutomationRunLog>, String> {
        let mut logs = self.list_automation_run_logs().unwrap_or_default();
        // 后台自动巡检连续报相同错误且无任何新产出时，原地折叠计数刷新最新时间，防止重复报错刷满记录页
        if !entry.ok
            && entry.trigger != "manual"
            && entry.scanned_added == 0
            && entry.triaged_kept == 0
            && entry.triaged_dismissed == 0
            && entry.proposals_created == 0
            && entry.auto_applied_count == 0
            && entry.gate_held_count == 0
        {
            if let Some(latest) = logs.first_mut() {
                let base_prev = latest
                    .error
                    .split(" · 连续 ")
                    .next()
                    .unwrap_or(&latest.error)
                    .trim();
                let base_curr = entry.error.trim();
                if !latest.ok && !base_curr.is_empty() && base_prev == base_curr {
                    let prev_repeats = latest
                        .error
                        .split(" · 连续 ")
                        .nth(1)
                        .and_then(|s| s.split(" 次").next())
                        .and_then(|n| n.parse::<usize>().ok())
                        .unwrap_or(1);
                    let next_repeats = prev_repeats + 1;
                    let merged_err = format!("{base_curr} · 连续 {next_repeats} 次");
                    latest.finished_at = entry.finished_at;
                    latest.error = merged_err.clone();
                    latest.summary = merged_err;
                    if !entry.steps.is_empty() {
                        latest.steps = entry.steps;
                    }
                    compact_automation_run_logs(&mut logs);
                    let raw = serde_json::to_string(&logs)
                        .map_err(|e| format!("序列化自动化运行日志失败: {e}"))?;
                    self.set_setting("automation_run_logs_json", &raw)?;
                    return Ok(logs);
                }
            }
        }
        logs.insert(0, entry);
        compact_automation_run_logs(&mut logs);
        let raw = serde_json::to_string(&logs)
            .map_err(|e| format!("序列化自动化运行日志失败: {e}"))?;
        self.set_setting("automation_run_logs_json", &raw)?;
        Ok(logs)
    }


    pub fn get_curator_engine_overrides(
        &self,
    ) -> Result<(Vec<CuratorEngineConfigInput>, String), String> {
        let raw = self.get_setting("curator_engines_json", "[]")?;
        let overrides: Vec<CuratorEngineConfigInput> =
            serde_json::from_str(&raw).unwrap_or_default();
        let default_id = self.get_setting("curator_default_engine", "")?;
        Ok((overrides, default_id.trim().to_string()))
    }

    pub fn save_curator_engine_override(
        &self,
        input: &CuratorEngineConfigInput,
    ) -> Result<(), String> {
        let id = input.id.trim().to_string();
        if id.is_empty() {
            return Err("引擎 ID 不能为空".to_string());
        }
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err("引擎名称不能为空".to_string());
        }
        let protocol = match input.protocol.trim() {
            "acp" | "cli_codex" | "cli_claude" | "cli_agy" | "openai_api" | "anthropic_api" => {
                input.protocol.trim().to_string()
            }
            other => return Err(format!("不支持的协议类型: {other}")),
        };
        let base_url = input.base_url.trim().trim_end_matches('/').to_string();
        let api_key = input.api_key.trim().to_string();
        let is_http_api = protocol == "openai_api" || protocol == "anthropic_api";
        let command = if is_http_api {
            if base_url.is_empty() {
                return Err(
                    "API Base URL 不能为空（例如 https://api.deepseek.com/v1、https://api.anthropic.com 或 http://127.0.0.1:11434/v1）"
                        .to_string(),
                );
            }
            if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
                return Err("API Base URL 必须以 http:// 或 https:// 开头".to_string());
            }
            "http".to_string()
        } else {
            let cmd = input.command.trim().to_string();
            if cmd.is_empty() {
                return Err("启动命令不能为空".to_string());
            }
            cmd
        };

        let clean = CuratorEngineConfigInput {
            id: id.clone(),
            label,
            protocol,
            command,
            args: input
                .args
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect(),
            env: input
                .env
                .iter()
                .filter_map(|(k, v)| {
                    let key = k.trim();
                    if key.is_empty() {
                        None
                    } else {
                        Some((key.to_string(), v.clone()))
                    }
                })
                .collect(),
            model: input.model.trim().to_string(),
            base_url,
            api_key,
            enabled: input.enabled,
            note: input.note.trim().to_string(),
        };

        let (mut list, _) = self.get_curator_engine_overrides()?;
        if let Some(existing) = list.iter_mut().find(|item| item.id == id) {
            *existing = clean;
        } else {
            list.push(clean);
        }
        let encoded =
            serde_json::to_string(&list).map_err(|e| format!("序列化引擎配置失败: {e}"))?;
        self.set_setting("curator_engines_json", &encoded)
    }

    pub fn delete_curator_engine_override(&self, engine_id: &str) -> Result<(), String> {
        let target = engine_id.trim();
        if target.is_empty() {
            return Err("引擎 ID 不能为空".to_string());
        }
        let (mut list, default_id) = self.get_curator_engine_overrides()?;
        list.retain(|item| item.id != target);
        let encoded =
            serde_json::to_string(&list).map_err(|e| format!("序列化引擎配置失败: {e}"))?;
        self.set_setting("curator_engines_json", &encoded)?;
        if default_id == target {
            let _ = self.set_setting("curator_default_engine", "");
        }
        Ok(())
    }

    pub fn set_default_curator_engine(&self, engine_id: &str) -> Result<(), String> {
        let clean = engine_id.trim();
        self.set_setting("curator_default_engine", clean)?;
        if let Ok(mut auto) = self.get_automation_settings() {
            if clean.is_empty() {
                if !auto.quality_slots.is_empty() {
                    auto.quality_slots.remove(0);
                }
            } else if auto.quality_slots.is_empty() {
                auto.quality_slots.push(ModelSlotTarget {
                    engine_id: clean.to_string(),
                    model: String::new(),
                    reasoning_effort: String::new(),
                });
            } else if !auto.quality_slots[0].engine_id.eq_ignore_ascii_case(clean) {
                auto.quality_slots[0] = ModelSlotTarget {
                    engine_id: clean.to_string(),
                    model: String::new(),
                    reasoning_effort: String::new(),
                };
            }
            let _ = self.save_automation_settings(&auto);
        }
        Ok(())
    }

    pub fn get_curator_engine_models_cache(
        &self,
    ) -> Result<HashMap<String, Vec<CuratorModelOption>>, String> {
        let raw = self.get_setting("curator_engine_models_cache_json", "{}")?;
        Ok(serde_json::from_str(&raw).unwrap_or_default())
    }

    pub fn save_curator_engine_models_cache(
        &self,
        engine_id: &str,
        models: &[CuratorModelOption],
    ) -> Result<(), String> {
        let key = engine_id.trim();
        if key.is_empty() {
            return Ok(());
        }
        let mut cache = self.get_curator_engine_models_cache()?;
        cache.insert(key.to_string(), models.to_vec());
        let encoded =
            serde_json::to_string(&cache).map_err(|e| format!("序列化引擎模型缓存失败: {e}"))?;
        self.set_setting("curator_engine_models_cache_json", &encoded)
    }
}

const RUN_LOG_MAX_ENTRIES: usize = 100;
const RUN_LOG_STEPS_RETAIN_COUNT: usize = 30;
const RUN_STEP_MAX_CONTEXT_HINTS: usize = 6;
const RUN_STEP_CONTEXT_HINT_MAX_CHARS: usize = 100;
const RUN_STEP_MAX_ITEMS: usize = 20;
const RUN_STEP_ITEM_TITLE_MAX_CHARS: usize = 80;
const RUN_STEP_ITEM_DETAIL_MAX_CHARS: usize = 160;
const RUN_STEP_ITEM_PROJECT_MAX_CHARS: usize = 40;

fn clamp_utf8_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        return head;
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars - 1).collect();
    format!("{prefix}…")
}

pub fn compact_run_pipeline_step(mut step: RunPipelineStep) -> RunPipelineStep {
    step.stage = clamp_utf8_chars(&step.stage, 32);
    step.title = clamp_utf8_chars(&step.title, 40);
    step.status = clamp_utf8_chars(&step.status, 16);
    step.engine_used = clamp_utf8_chars(&step.engine_used, 100);
    step.switched_from = clamp_utf8_chars(&step.switched_from, 100);
    step.summary = clamp_utf8_chars(&step.summary, 240);

    step.context_hints = step
        .context_hints
        .into_iter()
        .map(|h| clamp_utf8_chars(&h, RUN_STEP_CONTEXT_HINT_MAX_CHARS))
        .filter(|h| !h.is_empty())
        .take(RUN_STEP_MAX_CONTEXT_HINTS)
        .collect();

    let total_items = step.items.len();
    let mut compacted: Vec<RunStepItem> = step
        .items
        .into_iter()
        .take(RUN_STEP_MAX_ITEMS)
        .map(|mut item| {
            item.action = clamp_utf8_chars(&item.action, 24);
            item.tone = clamp_utf8_chars(&item.tone, 16);
            item.title = clamp_utf8_chars(&item.title, RUN_STEP_ITEM_TITLE_MAX_CHARS);
            item.detail = clamp_utf8_chars(&item.detail, RUN_STEP_ITEM_DETAIL_MAX_CHARS);
            item.project = clamp_utf8_chars(&item.project, RUN_STEP_ITEM_PROJECT_MAX_CHARS);
            item
        })
        .collect();

    if total_items > RUN_STEP_MAX_ITEMS {
        let extra = total_items - RUN_STEP_MAX_ITEMS;
        compacted.push(RunStepItem {
            action: "汇总".to_string(),
            tone: "neutral".to_string(),
            title: format!("另有 {extra} 项已折叠"),
            detail: String::new(),
            project: String::new(),
        });
    }
    step.items = compacted;
    step
}

pub fn compact_automation_run_logs(logs: &mut Vec<AutomationRunLog>) {
    logs.truncate(RUN_LOG_MAX_ENTRIES);
    for (idx, log) in logs.iter_mut().enumerate() {
        if idx < RUN_LOG_STEPS_RETAIN_COUNT {
            let steps = std::mem::take(&mut log.steps);
            log.steps = steps.into_iter().map(compact_run_pipeline_step).collect();
        } else {
            log.steps.clear();
        }
    }
}
