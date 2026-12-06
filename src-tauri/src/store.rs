use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};

use crate::collector::{self, CollectorRoots};
use crate::models::{
    ApproveResult, AutomationRunLog, AutomationSettings, BootstrapIndexItem, BootstrapPack,
    BootstrapPinnedItem, Clue, CuratorEngineConfigInput, CuratorModelOption, DiscoveredRepo, DismissalFeedbackItem,
    DropClueInput, Habit, ImportFileInput, IngestState, NoteDetail, NoteRevision, NoteSummary,
    Overview, P2pStoredConfig, PersonalSyncApplyReport, PersonalSyncHabit, PersonalSyncNote,
    PersonalSyncSnapshot, PersonalSyncTombstone, PrepareChangeNote, PrepareChangeResult,
    ProjectBoundPath,
    ProjectMappingRecord, ProjectRuleGroup, ProjectSpaceView, Proposal, ProposalSourceClue,
    PublishResult, RecallMemoryItem, RecallResult,
    RejectedProposalHint, ResubmitRejectedResult, RsiDormantNoteItem, RsiHealthReport,
    RsiRecurringItem, RsiStaleAnchorItem, SanitizeCluesResult, SelfCheckItem, SelfCheckResult,
    SkillSyncState, SourceCursor, SubmitChangeInput, SubmitChangeResult, SyncProjectIdentity,
    TeamInboxItem, TeamState, TeamSyncApplyReport, TeamSyncNote, TrustedPeer,
};
use crate::rsi;
#[cfg(test)]
#[cfg(test)]
use crate::seed::{seed_habits, seed_notes, seed_proposals};
use crate::skill_sync::{
    inspect_synced_skills, sync_skills_to_dir, SkillNoteEntry, SkillProjectInput,
};

static PROPOSAL_SEQ: AtomicU64 = AtomicU64::new(1);
static CLUE_SEQ: AtomicU64 = AtomicU64::new(1);
static SESSION_USAGE_SEQ: AtomicU64 = AtomicU64::new(1);

pub const DORMANT_EXPOSURE_THRESHOLD: u32 = 25;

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

pub fn parse_local_datetime(ts: &str) -> Option<chrono::DateTime<Local>> {
    use chrono::TimeZone;
    let naive = chrono::NaiveDateTime::parse_from_str(ts.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    Local.from_local_datetime(&naive).earliest()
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

const GENERIC_TOP_DIRS: &[&str] = &[
    "work",
    "workspace",
    "workspaces",
    "users",
    "desktop",
    "temp",
    "tmp",
    "documents",
    "home",
    "downloads",
    "code",
    "projects",
    "repos",
];

const DISCOVER_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    "vendor",
    ".idea",
    ".vscode",
    "coverage",
    ".gradle",
    "pods",
    "appdata",
];

/// Normalize a directory or file path into a clean forward-slash form:
/// - strips surrounding quotes/whitespace and `\\?\` / `//?/` verbatim prefixes
/// - converts `\` to `/` and collapses duplicate slashes (preserving UNC `//`)
/// - normalizes Windows drive letter to uppercase (`e:/foo` -> `E:/foo`)
/// - trims trailing slashes except root `/` or drive root `E:/`
pub fn normalize_dir_path(path: &str) -> String {
    let mut s = path
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .to_string();
    if s.is_empty() {
        return String::new();
    }

    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        s = format!("//{rest}");
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("//?/UNC/") {
        s = format!("//{rest}");
    } else if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }

    let replaced = s.replace('\\', "/");
    let is_unc = replaced.starts_with("//");
    let mut collapsed = String::with_capacity(replaced.len());
    let mut prev_slash = false;
    for (idx, ch) in replaced.chars().enumerate() {
        if ch == '/' {
            if is_unc && idx < 2 {
                collapsed.push('/');
            } else if !prev_slash {
                collapsed.push('/');
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }

    // Normalize leading Windows drive letter to uppercase (e.g. `e:/work` -> `E:/work`, `e:` -> `E:/`)
    let mut bytes = collapsed.into_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        bytes[0] = bytes[0].to_ascii_uppercase();
    }
    let mut out = String::from_utf8(bytes).unwrap_or_default();

    // Trim trailing slash unless it's `/` or `X:/`
    while out.ends_with('/') {
        let is_root = out == "/";
        let is_drive_root =
            out.len() == 3 && out.as_bytes()[0].is_ascii_alphabetic() && out.as_bytes()[1] == b':';
        if is_root || is_drive_root {
            break;
        }
        out.pop();
    }
    if out.len() == 2 && out.as_bytes()[0].is_ascii_alphabetic() && out.as_bytes()[1] == b':' {
        out.push('/');
    }
    out
}

/// Normalize path for case-insensitive comparison on Windows (or Windows drive paths).
pub fn normalize_path_for_compare(path: &str) -> String {
    let norm = normalize_dir_path(path);
    let is_windows_drive =
        norm.len() >= 2 && norm.as_bytes()[0].is_ascii_alphabetic() && norm.as_bytes()[1] == b':';
    if cfg!(windows) || is_windows_drive {
        norm.to_ascii_lowercase()
    } else {
        norm
    }
}

/// Path-boundary-aware prefix check on already compare-normalized paths.
/// `/foo/bar` matches `/foo/bar` and `/foo/bar/baz`, NEVER `/foo/bar2`.
pub fn path_matches_prefix(candidate_cmp: &str, prefix_cmp: &str) -> bool {
    if candidate_cmp.is_empty() || prefix_cmp.is_empty() {
        return false;
    }
    if candidate_cmp == prefix_cmp {
        return true;
    }
    if prefix_cmp.ends_with('/') {
        candidate_cmp.starts_with(prefix_cmp)
    } else {
        candidate_cmp.starts_with(prefix_cmp)
            && candidate_cmp.as_bytes().get(prefix_cmp.len()) == Some(&b'/')
    }
}

/// Lexically resolve `.` and `..` components without requiring the path to exist.
fn lexical_clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

pub fn is_git_repo_dir(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// When `.git` is a regular file (Git Worktree), read `gitdir: <path>`.
/// If it points to `.../<main-repo>/.git/worktrees/<wt-name>`, resolve `<main-repo>`.
pub fn resolve_git_worktree_main_repo(git_file: &Path) -> Option<PathBuf> {
    if !git_file.is_file() {
        return None;
    }
    let content = fs::read_to_string(git_file).ok()?;
    let first_line = content
        .lines()
        .next()?
        .trim_start_matches('\u{feff}')
        .trim();
    let lower = first_line.to_ascii_lowercase();
    if !lower.starts_with("gitdir:") {
        return None;
    }
    let raw_target = first_line["gitdir:".len()..].trim();
    if raw_target.is_empty() {
        return None;
    }
    let target_path = PathBuf::from(raw_target);
    let resolved = if target_path.is_absolute() {
        lexical_clean_path(&target_path)
    } else if let Some(base) = git_file.parent() {
        lexical_clean_path(&base.join(target_path))
    } else {
        lexical_clean_path(&target_path)
    };

    // Walk up the gitdir components looking for `.../<main-repo>/.git/worktrees/<wt-name>`
    let mut cur = Some(resolved.as_path());
    while let Some(p) = cur {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase());
        if name.as_deref() == Some("worktrees") {
            if let Some(dot_git_dir) = p.parent() {
                let dot_git_name = dot_git_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.to_ascii_lowercase());
                if dot_git_name.as_deref() == Some(".git") {
                    if let Some(main_repo) = dot_git_dir.parent() {
                        if !main_repo.as_os_str().is_empty() {
                            return Some(main_repo.to_path_buf());
                        }
                    }
                }
            }
        }
        cur = p.parent();
    }
    None
}

/// Walk upward from `path` to find the nearest `.git` directory or worktree `.git` file.
/// For worktrees, returns the main repository root directory.
pub fn find_git_root(path: &Path) -> Option<PathBuf> {
    let start = if path.is_file() {
        path.parent()?.to_path_buf()
    } else if path.is_dir() {
        path.to_path_buf()
    } else {
        // Non-existent path: walk up until an existing ancestor or inspect parent if it looks like a file
        let mut p = path.to_path_buf();
        if path.extension().is_some() {
            if let Some(parent) = path.parent() {
                p = parent.to_path_buf();
            }
        }
        p
    };

    let mut cur = Some(start.as_path());
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dir.to_path_buf());
        }
        if dot_git.is_file() {
            if let Some(main_repo) = resolve_git_worktree_main_repo(&dot_git) {
                return Some(main_repo);
            }
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// Normalize a Git remote URL into a canonical cross-machine fingerprint such as `github.com/org/repo`.
/// Supports SSH SCP (`git@github.com:org/repo.git`), `ssh://`, `https://`, `http://`, and `git://`.
/// Rejects pure local filesystem paths (`file://`, `/path`, `C:\path`, `./path`).
pub fn normalize_git_remote_url(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '\'' | '"'));
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with("~/")
    {
        return None;
    }
    let lower_init = trimmed.to_ascii_lowercase();
    if lower_init.starts_with("file://") {
        return None;
    }
    // Reject Windows drive-letter local paths like `C:\repo` or `E:/repo`
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && matches!(trimmed.as_bytes().get(2), Some(b'\\') | Some(b'/'))
    {
        return None;
    }

    let (host_raw, path_raw) = if let Some(pos) = trimmed.find("://") {
        let scheme = &lower_init[..pos];
        if !matches!(scheme, "https" | "http" | "ssh" | "git") {
            return None;
        }
        let rest = &trimmed[pos + 3..];
        let slash = rest.find('/')?;
        let authority = &rest[..slash];
        let path = &rest[slash + 1..];
        // Strip optional `user:pass@` from authority
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        // Strip optional `:port` (skip IPv6 bracketed hosts)
        let host = if let Some(bracket_end) = host_port.find(']') {
            &host_port[..=bracket_end]
        } else if let Some(colon) = host_port.rfind(':') {
            let port = &host_port[colon + 1..];
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                &host_port[..colon]
            } else {
                host_port
            }
        } else {
            host_port
        };
        (host, path)
    } else if let Some(colon) = trimmed.find(':') {
        // SCP-style SSH URL: `[user@]host:org/repo.git`
        let before = &trimmed[..colon];
        let after = &trimmed[colon + 1..];
        if before.is_empty() || before.contains('/') || before.contains('\\') || after.is_empty() {
            return None;
        }
        let host = before.rsplit('@').next().unwrap_or(before);
        (host, after)
    } else {
        return None;
    };

    let host = host_raw.trim().to_ascii_lowercase();
    if host.is_empty() || host.chars().any(char::is_whitespace) || host.contains('/') {
        return None;
    }

    let mut path = path_raw.trim().replace('\\', "/").to_ascii_lowercase();
    // Strip query / fragment if any
    if let Some(q) = path.find('?') {
        path.truncate(q);
    }
    if let Some(h) = path.find('#') {
        path.truncate(h);
    }
    let clean_segs: Vec<&str> = path
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if clean_segs.is_empty() || clean_segs.contains(&"..") {
        return None;
    }
    let mut norm_path = clean_segs.join("/");
    if let Some(stripped) = norm_path.strip_suffix(".git") {
        norm_path = stripped.trim_end_matches('/').to_string();
    }
    if norm_path.is_empty() || norm_path.chars().any(char::is_whitespace) {
        return None;
    }

    Some(format!("{host}/{norm_path}"))
}

/// Read the canonical Git remote identity (preferring `origin`, falling back to the first remote)
/// directly from `.git/config` without spawning any subprocess. Supports Git worktrees.
pub fn read_git_remote_identity(git_root: &Path) -> Option<String> {
    let dot_git = git_root.join(".git");
    let config_path = if dot_git.is_dir() {
        dot_git.join("config")
    } else if dot_git.is_file() {
        let main_repo = resolve_git_worktree_main_repo(&dot_git)?;
        main_repo.join(".git").join("config")
    } else {
        return None;
    };

    let raw = fs::read_to_string(&config_path).ok()?;
    let mut current_remote: Option<String> = None;
    let mut fallback: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            let lower = inner.to_ascii_lowercase();
            if lower.starts_with("remote ") {
                if let (Some(q1), Some(q2)) = (inner.find('"'), inner.rfind('"')) {
                    if q2 > q1 {
                        current_remote = Some(inner[q1 + 1..q2].trim().to_string());
                        continue;
                    }
                }
            }
            current_remote = None;
            continue;
        }
        if let Some(ref remote_name) = current_remote {
            if let Some(eq) = trimmed.find('=') {
                let key = trimmed[..eq].trim();
                if key.eq_ignore_ascii_case("url") {
                    let val = trimmed[eq + 1..].trim();
                    if let Some(identity) = normalize_git_remote_url(val) {
                        if remote_name.eq_ignore_ascii_case("origin") {
                            return Some(identity);
                        }
                        if fallback.is_none() {
                            fallback = Some(identity);
                        }
                    }
                }
            }
        }
    }

    fallback
}

/// Match a Git repository root against synced/stored `project_identities` by its normalized remote URL.
pub fn match_git_remote_identity(
    identities: &[SyncProjectIdentity],
    git_root: &Path,
) -> Option<String> {
    if identities.is_empty() {
        return None;
    }
    let remote_id = read_git_remote_identity(git_root)?;
    identities
        .iter()
        .find(|item| item.repo_identity.eq_ignore_ascii_case(&remote_id))
        .map(|item| item.project.clone())
}

/// Match `path` against explicit `project_mappings` using longest path-boundary prefix match.
/// Falls back to canonicalized paths when direct lexical matching misses (e.g. macOS `/var` -> `/private/var` symlinks).
pub fn match_longest_mapping(mappings: &[ProjectMappingRecord], path: &str) -> Option<String> {
    let cand_cmp = normalize_path_for_compare(path);
    if cand_cmp.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &str)> = None;
    for m in mappings {
        let prefix_cmp = normalize_path_for_compare(&m.dir_path);
        if prefix_cmp.is_empty() {
            continue;
        }
        if path_matches_prefix(&cand_cmp, &prefix_cmp) {
            let len = prefix_cmp.len();
            if best.map(|(best_len, _)| len > best_len).unwrap_or(true) {
                best = Some((len, m.project.as_str()));
            }
        }
    }
    if best.is_some() {
        return best.map(|(_, proj)| proj.to_string());
    }

    // Fallback: resolve symlinks (e.g. macOS `/var/folders` vs `/private/var/folders`) when direct lexical match fails.
    let cand_canon_cmp = fs::canonicalize(path)
        .ok()
        .map(|p| normalize_path_for_compare(&p.to_string_lossy()))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| cand_cmp.clone());

    for m in mappings {
        let prefix_canon_cmp = fs::canonicalize(&m.dir_path)
            .ok()
            .map(|p| normalize_path_for_compare(&p.to_string_lossy()))
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| normalize_path_for_compare(&m.dir_path));
        if prefix_canon_cmp.is_empty() {
            continue;
        }
        if path_matches_prefix(&cand_canon_cmp, &prefix_canon_cmp) {
            let len = prefix_canon_cmp.len();
            if best.map(|(best_len, _)| len > best_len).unwrap_or(true) {
                best = Some((len, m.project.as_str()));
            }
        }
    }
    best.map(|(_, proj)| proj.to_string())
}

fn is_user_home_root(path_norm: &str) -> bool {
    let trimmed = path_norm.trim().trim_end_matches('/');
    let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    // macOS `/Users/<name>` or Linux `/home/<name>`
    if segs.len() == 2 && (segs[0].eq_ignore_ascii_case("users") || segs[0].eq_ignore_ascii_case("home")) {
        return true;
    }
    // Windows `C:/Users/<name>`
    if segs.len() == 3 && segs[0].ends_with(':') && segs[1].eq_ignore_ascii_case("users") {
        return true;
    }
    false
}

fn is_current_os_username(name: &str) -> bool {
    let clean = name.trim();
    if clean.is_empty() {
        return false;
    }
    for key in ["USER", "USERNAME"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && clean.eq_ignore_ascii_case(trimmed) {
                return true;
            }
        }
    }
    false
}

fn is_system_non_project_path(path_norm: &str) -> bool {
    let lower = path_norm.trim().trim_end_matches('/').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    const SYS_PREFIXES: &[&str] = &[
        "/opt/homebrew",
        "/etc",
        "/usr",
        "/sbin",
        "/bin",
        "/dev",
        "/system",
        "/library",
        "/applications",
        "/private/etc",
    ];
    for prefix in SYS_PREFIXES {
        if lower == *prefix || lower.starts_with(&format!("{prefix}/")) {
            return true;
        }
    }
    if lower == "/opt" {
        return true;
    }
    const TOOL_SEGMENTS: &[&str] = &[
        "/.gemini/",
        "/.canvas-dev/",
        "/.sevo/",
        "/.codex/",
        "/.claude/",
        "/.nvm/",
        "/.local/",
        "/.sdkman/",
        "/library/android/",
        "/library/group",
        "/library/javavirtualmachines/",
    ];
    TOOL_SEGMENTS.iter().any(|seg| lower.contains(seg))
}

fn clue_project_needs_reclassify(clue: &Clue) -> bool {
    if rsi::is_ephemeral_or_bogus_project_name(&clue.project)
        || is_current_os_username(&clue.project)
    {
        return true;
    }
    let raw_project_path = clue.project_path.as_deref().unwrap_or("");
    if let Some(wt_repo) = rsi::extract_repo_from_worktree_path(raw_project_path) {
        if !clue.project.eq_ignore_ascii_case(&wt_repo) {
            return true;
        }
    }
    if is_user_home_root(&normalize_dir_path(raw_project_path)) && clue.project != "通用" {
        return true;
    }
    false
}

fn dir_name_from_path(raw: &str) -> Option<String> {
    let norm = normalize_dir_path(raw);
    if norm.is_empty() || is_system_non_project_path(&norm) {
        return None;
    }
    // 优先从 `<repo>.worktrees/<branch>` 恢复主仓库名（即使 worktree 目录已删除）
    if let Some(repo) = rsi::extract_repo_from_worktree_path(&norm) {
        return Some(repo);
    }
    let p = Path::new(&norm);
    let dir_str = if p.is_file() {
        p.parent()
            .map(|parent| normalize_dir_path(&parent.to_string_lossy()))
            .unwrap_or_default()
    } else {
        norm
    };
    if is_user_home_root(&dir_str) || is_system_non_project_path(&dir_str) {
        return None;
    }
    let trimmed = dir_str.trim_end_matches('/');
    let last_seg = trimmed.rsplit('/').next().map(str::trim).unwrap_or("");
    if last_seg.is_empty() || last_seg.ends_with(':') {
        return None;
    }
    let clean_seg = if let Some(stem) = last_seg.strip_suffix(".code-workspace") {
        stem.trim()
    } else {
        last_seg
    };
    if clean_seg.is_empty() {
        return None;
    }
    let lower = clean_seg.to_ascii_lowercase();
    if GENERIC_TOP_DIRS.contains(&lower.as_str())
        || rsi::is_ephemeral_or_bogus_project_name(clean_seg)
        || is_current_os_username(clean_seg)
    {
        return None;
    }
    Some(clean_seg.to_string())
}

/// Extract existing local file/directory paths from anchor strings (resolving relative anchors against `base_dir`).
pub fn extract_existing_anchor_paths(anchors: &[String], base_dir: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let base_path = base_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists());

    for anchor in anchors {
        if !is_path_like_anchor(anchor) {
            continue;
        }
        let clean = normalize_anchor_path(anchor);
        if clean.is_empty() {
            continue;
        }
        let resolved = if is_absolute_disk_path(&clean) {
            let p = PathBuf::from(&clean);
            if p.exists() {
                Some(p)
            } else {
                None
            }
        } else if let Some(ref base) = base_path {
            let joined = base.join(&clean);
            if joined.exists() {
                Some(joined)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(p) = resolved {
            let norm = normalize_dir_path(&p.to_string_lossy());
            let cmp = normalize_path_for_compare(&norm);
            if !norm.is_empty() && seen.insert(cmp) {
                out.push(norm);
            }
        }
    }
    out
}

const GENERIC_ALIAS_REPO_NAMES: &[&str] = &[
    "docs", "common", "driver", "engine", "core", "cli", "web", "app", "server", "client",
    "scripts", "test", "tools",
];

fn extract_worktree_main_repo_and_name(raw: &str) -> Option<(String, String)> {
    let norm = normalize_dir_path(raw);
    if norm.is_empty() {
        return None;
    }
    let mut offset = 0usize;
    for seg in norm.split('/') {
        let seg_len = seg.len();
        let trimmed = seg.trim();
        if let Some(repo) = trimmed.strip_suffix(".worktrees") {
            let clean_repo = repo.trim();
            if !clean_repo.is_empty() && !rsi::is_ephemeral_or_bogus_project_name(clean_repo) {
                let prefix = &norm[..offset];
                let inferred_main_repo = if prefix.is_empty() {
                    clean_repo.to_string()
                } else {
                    format!("{prefix}{clean_repo}")
                };
                return Some((inferred_main_repo, clean_repo.to_string()));
            }
        }
        offset += seg_len + 1;
    }
    None
}

/// 将路径目录名、已删除 worktree 仓库名或远程仓库末级名归一到已配置的逻辑项目名。
pub fn canonicalize_project_alias(
    raw_project: &str,
    mappings: &[ProjectMappingRecord],
    identities: &[SyncProjectIdentity],
) -> String {
    let trimmed = raw_project.trim();
    if trimmed.is_empty() || trimmed == "通用" {
        return trimmed.to_string();
    }

    // 1. 已有目标项目名精确匹配或大小写不敏感匹配
    for m in mappings {
        let p = m.project.trim();
        if p == trimmed {
            return p.to_string();
        }
    }
    for id in identities {
        let p = id.project.trim();
        if p == trimmed {
            return p.to_string();
        }
    }
    for m in mappings {
        let p = m.project.trim();
        if !p.is_empty() && p.eq_ignore_ascii_case(trimmed) {
            return p.to_string();
        }
    }
    for id in identities {
        let p = id.project.trim();
        if !p.is_empty() && p.eq_ignore_ascii_case(trimmed) {
            return p.to_string();
        }
    }

    // 2. 绑定目录末级名唯一指向某个 project（如 /Users/zkl2333/workspace/zhengdian -> 整点）
    let mut mapping_targets: HashSet<String> = HashSet::new();
    for m in mappings {
        let proj = m.project.trim();
        if proj.is_empty() {
            continue;
        }
        let norm_dir = normalize_dir_path(&m.dir_path);
        let leaf = Path::new(&norm_dir)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim();
        if !leaf.is_empty() && leaf.eq_ignore_ascii_case(trimmed) {
            mapping_targets.insert(proj.to_string());
        }
    }
    if mapping_targets.len() == 1 {
        if let Some(only) = mapping_targets.into_iter().next() {
            return only;
        }
    }

    // 3. 远程仓库标识末级名唯一指向某个 project（长度 >= 4 且排除泛化词）
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.chars().count() >= 4 && !GENERIC_ALIAS_REPO_NAMES.contains(&lower.as_str()) {
        let mut identity_targets: HashSet<String> = HashSet::new();
        for id in identities {
            let proj = id.project.trim();
            if proj.is_empty() {
                continue;
            }
            let repo_leaf = id
                .repo_identity
                .trim()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim();
            if !repo_leaf.is_empty() && repo_leaf.eq_ignore_ascii_case(trimmed) {
                identity_targets.insert(proj.to_string());
            }
        }
        if identity_targets.len() == 1 {
            if let Some(only) = identity_targets.into_iter().next() {
                return only;
            }
        }
    }

    trimmed.to_string()
}

/// Three-tier universal project resolver with cross-machine Git remote identity support.
/// Candidate paths should be ordered with real existing anchor file paths first, and session `cwd` last.
/// 1. Explicit local `project_mappings` longest path-boundary prefix match
/// 2. Git auto-discovery upward (`.git` dir or worktree `.git` file -> main repo -> check mappings -> check synced Git remote identity -> repo dir name)
/// 2.5. Deleted `<repo>.worktrees/<branch>` path recovery
/// 3. Non-Git fallback (inspect from `cwd` backward for non-generic leaf directory name, else `"通用"`)
pub fn resolve_project_for_paths_with_identities(
    mappings: &[ProjectMappingRecord],
    identities: &[SyncProjectIdentity],
    candidate_paths: &[String],
) -> String {
    let clean_candidates: Vec<String> = candidate_paths
        .iter()
        .map(|p| normalize_dir_path(p))
        .filter(|p| !p.is_empty() && !is_system_non_project_path(p))
        .collect();

    if clean_candidates.is_empty() {
        return "通用".to_string();
    }

    let raw_resolved = (|| -> String {
        // Tier 1: Longest-prefix match against explicit project_mappings (anchors first, then cwd)
        for cand in &clean_candidates {
            if let Some(mapped) = match_longest_mapping(mappings, cand) {
                return mapped;
            }
        }

        // Tier 2: Git auto-discovery + Worktree main-repo resolution + Git remote identity lookup
        for cand in &clean_candidates {
            if let Some(git_root) = find_git_root(Path::new(cand)) {
                let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                if is_system_non_project_path(&git_root_str) {
                    continue;
                }
                if let Some(mapped) = match_longest_mapping(mappings, &git_root_str) {
                    return mapped;
                }
                if let Some(by_remote) = match_git_remote_identity(identities, &git_root) {
                    return by_remote;
                }
                if let Some(repo_name) = git_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !rsi::is_ephemeral_or_bogus_project_name(s))
                {
                    return repo_name.to_string();
                }
            }
        }

        // Tier 2.5: 已删除 worktree 路径恢复（形如 `<repo>.worktrees/<branch>`）
        for cand in &clean_candidates {
            if let Some((inferred_main_repo, repo_name)) =
                extract_worktree_main_repo_and_name(cand)
            {
                if let Some(mapped) = match_longest_mapping(mappings, &inferred_main_repo) {
                    return mapped;
                }
                let main_path = Path::new(&inferred_main_repo);
                if main_path.exists() {
                    if let Some(git_root) = find_git_root(main_path) {
                        let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                        if !is_system_non_project_path(&git_root_str) {
                            if let Some(mapped) = match_longest_mapping(mappings, &git_root_str) {
                                return mapped;
                            }
                            if let Some(by_remote) =
                                match_git_remote_identity(identities, &git_root)
                            {
                                return by_remote;
                            }
                        }
                    }
                }
                return repo_name;
            }
        }

        // Tier 3: Non-Git fallback (prefer cwd / directory candidate at the tail)
        for cand in clean_candidates.iter().rev() {
            if let Some(name) = dir_name_from_path(cand) {
                return name;
            }
        }

        "通用".to_string()
    })();

    canonicalize_project_alias(&raw_resolved, mappings, identities)
}

pub fn resolve_project_for_paths(
    mappings: &[ProjectMappingRecord],
    candidate_paths: &[String],
) -> String {
    resolve_project_for_paths_with_identities(mappings, &[], candidate_paths)
}

fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '-' || ch == '_' || ch.is_whitespace() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else if !ch.is_control() && ch != '/' && ch != '\\' && ch != ':' {
            out.push(ch);
            prev_dash = false;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("note-{}", Local::now().timestamp())
    } else {
        trimmed
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

/// Build space-separated tokens so SQLite FTS5 `unicode61` matches both ASCII identifiers
/// and 2+ character Chinese queries cleanly.
fn build_search_tokens(text: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(buf.to_ascii_lowercase());
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<String>| {
        if chars.is_empty() {
            return;
        }
        for &c in chars.iter() {
            out.push(c.to_string());
        }
        for pair in chars.windows(2) {
            out.push(format!("{}{}", pair[0], pair[1]));
        }
        chars.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut tokens);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
            flush_cjk(&mut cjk_chars, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    flush_cjk(&mut cjk_chars, &mut tokens);

    tokens.join(" ")
}

fn build_fts_query(raw: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let safe = buf.replace('"', "");
            if !safe.is_empty() {
                out.push(format!("\"{}\"*", safe.to_ascii_lowercase()));
            }
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<String>| {
        if chars.len() == 1 {
            out.push(format!("\"{}\"", chars[0]));
        } else if chars.len() >= 2 {
            for pair in chars.windows(2) {
                out.push(format!("\"{}{}\"", pair[0], pair[1]));
            }
        }
        chars.clear();
    };

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut parts);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut parts);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut parts);
            flush_cjk(&mut cjk_chars, &mut parts);
        }
    }
    flush_ascii(&mut ascii_buf, &mut parts);
    flush_cjk(&mut cjk_chars, &mut parts);

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

#[derive(Debug, Clone)]
struct RecallToken {
    raw: String,
    is_ascii: bool,
}

fn is_recall_ascii_stopword(s: &str) -> bool {
    matches!(
        s,
        "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "from"
            | "have"
            | "into"
            | "your"
            | "can"
            | "please"
            | "help"
            | "how"
            | "what"
            | "why"
            | "when"
            | "where"
            | "are"
            | "was"
            | "were"
            | "been"
            | "will"
            | "would"
            | "should"
            | "could"
            | "just"
            | "make"
            | "use"
            | "not"
            | "but"
            | "all"
            | "any"
            | "out"
            | "now"
            | "get"
            | "set"
            | "try"
            | "add"
            | "fix"
            | "ok"
            | "yes"
            | "no"
            | "hi"
            | "hello"
            | "thanks"
            | "thank"
    )
}

fn is_recall_cjk_stopword(s: &str) -> bool {
    matches!(
        s,
        "帮我"
            | "一下"
            | "怎么"
            | "什么"
            | "可以"
            | "这个"
            | "那个"
            | "需要"
            | "请问"
            | "现在"
            | "已经"
            | "一个"
            | "一些"
            | "问题"
            | "看看"
            | "这里"
            | "那里"
            | "没有"
            | "不是"
            | "还是"
            | "然后"
            | "因为"
            | "所以"
            | "如果"
            | "但是"
            | "或者"
            | "以及"
            | "相关"
            | "处理"
            | "修改"
            | "检查"
            | "好的"
            | "谢谢"
            | "继续"
            | "我们"
            | "你们"
            | "他们"
            | "自己"
            | "直接"
            | "先看"
            | "顺便"
            | "有点"
            | "比较"
    )
}

fn extract_recall_tokens(raw: &str) -> Vec<RecallToken> {
    let mut ascii_tokens: Vec<RecallToken> = Vec::new();
    let mut cjk_tokens: Vec<RecallToken> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<RecallToken>, seen: &mut HashSet<String>| {
        if !buf.is_empty() {
            let low = buf.replace('"', "").to_ascii_lowercase();
            let trimmed = low.trim_matches(|c| c == '.' || c == '-' || c == '_');
            let is_tiny_num = trimmed.len() <= 2 && trimmed.chars().all(|c| c.is_ascii_digit());
            if trimmed.len() >= 2
                && !is_tiny_num
                && !is_recall_ascii_stopword(trimmed)
                && seen.insert(trimmed.to_string())
            {
                out.push(RecallToken {
                    raw: trimmed.to_string(),
                    is_ascii: true,
                });
            }
            buf.clear();
        }
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut Vec<RecallToken>, seen: &mut HashSet<String>| {
        if chars.len() >= 2 {
            for pair in chars.windows(2) {
                let bigram: String = pair.iter().collect();
                if !is_recall_cjk_stopword(&bigram) && seen.insert(bigram.clone()) {
                    out.push(RecallToken {
                        raw: bigram,
                        is_ascii: false,
                    });
                }
            }
        }
        chars.clear();
    };

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
            cjk_chars.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
            flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);
        }
    }
    flush_ascii(&mut ascii_buf, &mut ascii_tokens, &mut seen);
    flush_cjk(&mut cjk_chars, &mut cjk_tokens, &mut seen);

    // Prioritize high-signal ASCII identifiers/symbols first, then CJK bigrams, capped at 24
    let mut combined = Vec::with_capacity(24);
    for t in ascii_tokens.into_iter().take(12) {
        combined.push(t);
    }
    for t in cjk_tokens {
        if combined.len() >= 24 {
            break;
        }
        combined.push(t);
    }
    combined
}

fn build_fts_recall_query(tokens: &[RecallToken]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let exprs: Vec<String> = tokens
        .iter()
        .map(|t| {
            if t.is_ascii {
                format!("\"{}\"*", t.raw)
            } else {
                format!("\"{}\"", t.raw)
            }
        })
        .collect();
    Some(exprs.join(" OR "))
}

fn make_excerpt(content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("```") {
            continue;
        }
        let clean = trimmed.trim_start_matches('-').trim_start_matches('*').trim();
        if !clean.is_empty() {
            let mut chars = clean.chars();
            let snippet: String = chars.by_ref().take(68).collect();
            return if chars.next().is_some() {
                format!("{snippet}…")
            } else {
                snippet
            };
        }
    }
    "暂无摘要".to_string()
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn normalize_memory_title_for_grouping(title: &str) -> String {
    let mut s = title.trim();
    const PREFIXES: &[&str] = &[
        "TSpace 记忆更新：",
        "TSpace 记忆更新:",
        "TSpace 记忆：",
        "TSpace 记忆:",
        "Claude 记忆更新：",
        "Claude 记忆更新:",
        "Claude 记忆：",
        "Claude 记忆:",
        "Codex 记忆更新：",
        "Codex 记忆更新:",
        "Codex 记忆：",
        "Codex 记忆:",
        "Gemini 记忆更新：",
        "Gemini 记忆更新:",
        "Gemini 记忆：",
        "Gemini 记忆:",
        "OpenCode 记忆更新：",
        "OpenCode 记忆更新:",
        "OpenCode 记忆：",
        "OpenCode 记忆:",
        "ZCode 记忆更新：",
        "ZCode 记忆更新:",
        "ZCode 记忆：",
        "ZCode 记忆:",
        "外部规则更新：",
        "外部规则更新:",
        "外部规则：",
        "外部规则:",
    ];
    for prefix in PREFIXES {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
            break;
        }
    }
    s.to_lowercase()
}

pub fn humanize_clue_source(source: &str) -> String {
    match source.trim().to_ascii_lowercase().as_str() {
        "claude" => "Claude Code 会话".to_string(),
        "claude_memory" => "Claude 项目记忆".to_string(),
        "antigravity" => "Antigravity 会话".to_string(),
        "codex" => "Codex CLI 会话".to_string(),
        "cursor" => "Cursor 会话".to_string(),
        "opencode" => "OpenCode 会话".to_string(),
        "zcode" => "ZCode 会话".to_string(),
        "zcode_memory" => "ZCode 项目记忆".to_string(),
        "dsh" => "DeepSeek Harness".to_string(),
        "tspace" => "TSpace 会话".to_string(),
        "tspace_memory" => "TSpace 记忆".to_string(),
        "mcp" => "Harness 主动上报".to_string(),
        other if !other.is_empty() => format!("{other} 采集"),
        _ => "本机采集".to_string(),
    }
}

fn clean_summary_points(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let mut s = item.trim();
        while let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("• "))
            .or_else(|| s.strip_prefix("* "))
        {
            s = rest.trim();
        }
        if s.is_empty() {
            continue;
        }
        let owned = s.to_string();
        if !out.contains(&owned) {
            out.push(owned);
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

fn extract_markdown_headings(raw: &str) -> Vec<(usize, String)> {
    let mut headings = Vec::new();
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = normalized.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut in_fence = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((3, h));
            }
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((2, h));
            }
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            let h = rest.trim().to_string();
            if !h.is_empty() {
                headings.push((1, h));
            }
        }
    }
    headings
}

fn extract_markdown_bullets(raw: &str) -> Vec<String> {
    let mut bullets = Vec::new();
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = normalized.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut in_fence = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            if !rest.starts_with("---") {
                bullets.push(rest.trim().to_string());
            }
        }
    }
    bullets
}

fn derive_fallback_summary_points(
    kind: &str,
    title: &str,
    source_context: &str,
    before_text: &str,
    after_text: &str,
    trigger_hint: &str,
) -> Vec<String> {
    let mut points: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, item: String| {
        let trimmed = item.trim();
        if trimmed.is_empty() || list.len() >= 4 {
            return;
        }
        if !list.iter().any(|existing| existing == trimmed) {
            list.push(trimmed.to_string());
        }
    };

    let ctx = source_context.trim();
    if !ctx.is_empty() && ctx != title.trim() {
        push_unique(&mut points, truncate_chars(ctx, 68));
    }

    if kind == "清理" && after_text.trim().is_empty() {
        push_unique(
            &mut points,
            "整篇移除已过时条目并同步清理检索索引，删除前自动留存历史快照".to_string(),
        );
        return points;
    }

    let before_headings: HashSet<String> = extract_markdown_headings(before_text)
        .into_iter()
        .map(|(_, h)| h)
        .collect();
    let after_headings = extract_markdown_headings(after_text);

    let mut new_headings: Vec<String> = Vec::new();
    if before_text.trim().is_empty() {
        let h2_headings: Vec<String> = after_headings
            .iter()
            .filter(|(lvl, _)| *lvl == 2)
            .map(|(_, h)| h.clone())
            .collect();
        let chosen = if !h2_headings.is_empty() {
            h2_headings
        } else {
            after_headings.into_iter().map(|(_, h)| h).collect()
        };
        for h in chosen {
            if !new_headings.contains(&h) {
                new_headings.push(h);
            }
        }
    } else {
        for (_, h) in after_headings {
            if !before_headings.contains(&h) && !new_headings.contains(&h) {
                new_headings.push(h);
            }
        }
    }

    if !new_headings.is_empty() {
        let shown: Vec<String> = new_headings.iter().take(3).cloned().collect();
        let suffix = if new_headings.len() > 3 { " 等" } else { "" };
        push_unique(&mut points, format!("新增章节：{}{}", shown.join("、"), suffix));
    }

    if points.len() < 3 {
        let before_bullets: HashSet<String> = extract_markdown_bullets(before_text)
            .into_iter()
            .collect();
        let mut added_bullets = 0usize;
        for b in extract_markdown_bullets(after_text) {
            if before_bullets.contains(&b) {
                continue;
            }
            let cleaned = b.replace("**", "");
            let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            if compact.is_empty() {
                continue;
            }
            let prev_len = points.len();
            push_unique(&mut points, truncate_chars(&compact, 56));
            if points.len() > prev_len {
                added_bullets += 1;
            }
            if points.len() >= 3 || added_bullets >= 2 {
                break;
            }
        }
    }

    if points.len() < 2 && !trigger_hint.trim().is_empty() {
        push_unique(
            &mut points,
            format!("明确触发场景：{}", truncate_chars(trigger_hint.trim(), 52)),
        );
    }

    points
}

fn compute_proposal_origin_label(
    proposal_id: &str,
    target_type: &str,
    source_context: &str,
    source_clues: &[ProposalSourceClue],
) -> String {
    if !source_clues.is_empty() {
        let mut labels: Vec<String> = Vec::new();
        for clue in source_clues {
            let lbl = clue.source_label.trim();
            if !lbl.is_empty() && !labels.iter().any(|existing| existing == lbl) {
                labels.push(lbl.to_string());
            }
        }
        if !labels.is_empty() {
            if labels.len() <= 2 {
                return labels.join(" · ");
            }
            return format!("{} · {} 等", labels[0], labels[1]);
        }
    }
    if proposal_id.starts_with("prop-sync-") {
        "我的设备同步".to_string()
    } else if target_type == "skill" {
        "Skill 健康核查".to_string()
    } else if source_context.contains("核查")
        || source_context.contains("RSI")
        || source_context.contains("复发")
    {
        "知识体检核查".to_string()
    } else {
        "Harness 提交".to_string()
    }
}

fn truncate_within_max(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let head: String = text.chars().take(max_chars - 1).collect();
    format!("{head}…")
}

fn clean_inline_trigger_text(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_first_key_point(content: &str) -> String {
    let mut in_code_fence = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("---")
            || trimmed.starts_with("***")
        {
            continue;
        }
        let mut s = trimmed.trim_start_matches('>').trim();
        // Strip leading bullet or numbered list prefix
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim();
        } else {
            let digits_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_end > 0 {
                let after = &s[digits_end..];
                if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix("、")) {
                    s = rest.trim();
                }
            }
        }
        let cleaned = clean_inline_trigger_text(&s.replace("**", ""));
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    String::new()
}

fn extract_leading_markdown_h1(markdown: &str) -> Option<String> {
    let first_line = markdown
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let rest = first_line.strip_prefix("# ")?;
    let clean = rest.trim().trim_matches('`').trim();
    let char_len = clean.chars().count();
    if (2..=90).contains(&char_len) {
        Some(clean.to_string())
    } else {
        None
    }
}

/// Generate a compact (<= 60 chars) trigger hint from title + first key point when `trigger_hint` is empty.
pub fn derive_default_trigger_hint(title: &str, content: &str) -> String {
    let clean_title = clean_inline_trigger_text(title);
    let first_point = extract_first_key_point(content);

    let candidate = match (clean_title.is_empty(), first_point.is_empty()) {
        (true, true) => "查阅相关模块历史经验与注意事项时阅读".to_string(),
        (true, false) => format!("涉及「{first_point}」相关场景时阅读"),
        (false, true) => format!("涉及「{clean_title}」相关开发或排查时阅读"),
        (false, false) => {
            if first_point == clean_title {
                format!("涉及「{clean_title}」相关开发或排查时阅读")
            } else {
                format!("涉及「{clean_title}」时阅读：{first_point}")
            }
        }
    };

    truncate_within_max(&candidate, 60)
}

pub(crate) fn effective_trigger_hint(raw_hint: &str, title: &str, content: &str) -> String {
    let cleaned = clean_inline_trigger_text(raw_hint);
    if !cleaned.is_empty() {
        cleaned
    } else {
        derive_default_trigger_hint(title, content)
    }
}

pub(crate) fn build_pinned_digest(content: &str, max_chars: usize) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut skipped_leading_h1 = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if !skipped_leading_h1 && trimmed.is_empty() && lines.is_empty() {
            continue;
        }
        if !skipped_leading_h1 && trimmed.starts_with("# ") && lines.is_empty() {
            skipped_leading_h1 = true;
            continue;
        }
        if trimmed.is_empty() && lines.is_empty() {
            continue;
        }
        lines.push(line.trim_end());
    }
    let body = lines.join("\n").trim().to_string();
    let source = if body.is_empty() {
        content.trim()
    } else {
        body.as_str()
    };
    truncate_within_max(source, max_chars)
}

fn normalize_anchor_path(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '`' || c == '"' || c == '\'' || c == '(' || c == ')');
    let without_hash = trimmed.split('#').next().unwrap_or(trimmed);
    let mut s = without_hash;
    loop {
        if let Some((prefix, suffix)) = s.rsplit_once(':') {
            if prefix.len() > 1
                && !suffix.is_empty()
                && suffix.chars().all(|c| c.is_ascii_digit() || c == '-')
            {
                s = prefix;
                continue;
            }
        }
        break;
    }
    s.trim().to_string()
}

fn is_path_like_anchor(anchor: &str) -> bool {
    let clean = normalize_anchor_path(anchor);
    if clean.is_empty() || clean.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("file://")
        || lower.starts_with("http/")
    {
        return false;
    }
    if clean.contains('*') || clean.contains('?') {
        return false;
    }
    if clean.contains('/') || clean.contains('\\') {
        return true;
    }
    const CODE_EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".py", ".go", ".java",
        ".json", ".toml", ".md", ".yaml", ".yml", ".sql", ".css", ".scss", ".html", ".sh", ".ps1",
    ];
    CODE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn is_absolute_disk_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if s.starts_with("\\\\") || s.starts_with('/') {
        return true;
    }
    Path::new(s).is_absolute()
}

fn normalize_fingerprint(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn text_highly_similar(a: &str, b: &str) -> bool {
    let na = normalize_fingerprint(a);
    let nb = normalize_fingerprint(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    let (shorter, longer) = if na.chars().count() <= nb.chars().count() {
        (&na, &nb)
    } else {
        (&nb, &na)
    };
    let short_len = shorter.chars().count();
    let long_len = longer.chars().count();
    if short_len >= 12 && longer.contains(shorter.as_str()) {
        return true;
    }
    // Bigram Jaccard similarity for Chinese & English strings
    if short_len < 4 || long_len < 4 {
        return false;
    }
    let bigrams = |s: &str| -> std::collections::HashSet<(char, char)> {
        let chars: Vec<char> = s.chars().collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let sa = bigrams(&na);
    let sb = bigrams(&nb);
    let inter = sa.intersection(&sb).count();
    let union = sa.union(&sb).count();
    union > 0 && (inter * 100 >= union * 75)
}

fn apply_text_patch(content: &str, before_text: &str, after_text: &str) -> Result<String, String> {
    if !content.contains(before_text) {
        return Err("原笔记内容已变化，未找到待替换片段".to_string());
    }
    let replaced = if after_text.trim().is_empty() {
        let removed = content.replacen(before_text, "", 1);
        // Collapse triple newlines left behind after line deletion
        let mut collapsed = removed.replace("\r\n", "\n");
        while collapsed.contains("\n\n\n") {
            collapsed = collapsed.replace("\n\n\n", "\n\n");
        }
        collapsed
    } else {
        content.replacen(before_text, after_text, 1)
    };
    Ok(replaced)
}

pub struct SevoStore {
    data_dir: PathBuf,
    conn: Connection,
    skills_dir_override: Option<PathBuf>,
    home_override: Option<PathBuf>,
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
        let conn = Connection::open(&db_path).map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA journal_mode = WAL;",
        )
        .map_err(|e| format!("配置 SQLite 并发模式失败: {e}"))?;

        let store = Self {
            data_dir,
            conn,
            skills_dir_override,
            home_override,
        };
        store.init_schema()?;
        store.init_default_settings()?;
        store.run_startup_data_migrations()?;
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
                    pre_apply_text TEXT NOT NULL DEFAULT ''
                );

                CREATE TABLE IF NOT EXISTS habits (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    rule_text TEXT NOT NULL UNIQUE,
                    source_reason TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );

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
                    note_ids_json TEXT NOT NULL DEFAULT '[]'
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

                CREATE INDEX IF NOT EXISTS idx_clues_status ON clues(status);
                CREATE INDEX IF NOT EXISTS idx_dismissal_feedback_created ON dismissal_feedback(created_at);
                CREATE INDEX IF NOT EXISTS idx_clues_thread ON clues(canonical_thread_id);
                CREATE INDEX IF NOT EXISTS idx_project_mappings_project ON project_mappings(project);
                CREATE INDEX IF NOT EXISTS idx_project_identities_project ON project_identities(project);
                CREATE INDEX IF NOT EXISTS idx_note_session_usage_cwd ON note_session_usage(cwd, created_at);
                CREATE INDEX IF NOT EXISTS idx_note_session_usage_created ON note_session_usage(created_at);
                ",
            )
            .map_err(|e| format!("初始化表结构失败: {e}"))?;
        self.ensure_note_columns()?;
        self.ensure_proposal_columns()?;
        self.ensure_clue_columns()?;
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

    fn run_startup_data_migrations(&self) -> Result<(), String> {
        if self.get_setting("migration_v063_retire_fragments_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启启动数据迁移事务失败: {e}"))?;

            // 1. 归档旧版静态仓库规则遗留：关联线索非空且全部为「仓库规则」的待审提案
            tx.execute(
                "UPDATE proposals
                 SET status = 'dismissed',
                     reject_reason = '版本升级自动归档：仓库静态规则不再重复抄录'
                 WHERE status = 'pending'
                   AND EXISTS (SELECT 1 FROM clues c WHERE c.proposal_id = proposals.id)
                   AND NOT EXISTS (
                       SELECT 1 FROM clues c
                       WHERE c.proposal_id = proposals.id AND c.signal_kind != '仓库规则'
                   )",
                [],
            )
            .map_err(|e| format!("迁移归档仓库规则提案失败: {e}"))?;

            tx.execute(
                "UPDATE clues
                 SET status = 'dismissed',
                     triage_status = 'dismissed',
                     triage_reason = '版本升级自动归档：仓库静态规则不再重复抄录'
                 WHERE status = 'pending' AND signal_kind = '仓库规则'",
                [],
            )
            .map_err(|e| format!("迁移归档仓库规则线索失败: {e}"))?;

            // 2. 归档旧版被切碎的项目记忆卡碎片并重置卡片游标
            tx.execute(
                "UPDATE clues
                 SET status = 'dismissed',
                     triage_status = 'dismissed',
                     triage_reason = '版本升级自动归档：旧版切碎的主题记忆卡已改为整卡采集'
                 WHERE status = 'pending'
                   AND source IN ('zcode_memory', 'claude_memory')
                   AND (anchors_json LIKE '%/memory/%' OR anchors_json LIKE '%\\memory\\%')",
                [],
            )
            .map_err(|e| format!("迁移归档切碎记忆卡线索失败: {e}"))?;

            tx.execute(
                "DELETE FROM source_cursors
                 WHERE source IN ('zcode_memory', 'claude_memory')
                   AND (locator LIKE '%/memory/%' OR locator LIKE '%\\memory\\%')",
                [],
            )
            .map_err(|e| format!("迁移重置记忆卡游标失败: {e}"))?;

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v063_retire_fragments_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交启动数据迁移事务失败: {e}"))?;
        }

        if self.get_setting("migration_v065_retire_stale_duplicate_proposals_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启 v0.6.5 提案去重迁移事务失败: {e}"))?;

            // 1. 清理历史遗留的 dismissed 状态提案记录
            tx.execute("DELETE FROM proposals WHERE status = 'dismissed'", [])
                .map_err(|e| format!("清理历史 dismissed 提案失败: {e}"))?;

            // 2. 清理目标笔记已在提案生成后更新、且待替换原文已失效的旧版待审「修正」提案
            let mut stale_ids: Vec<String> = Vec::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT p.id, p.before_text, p.created_at, n.content, n.updated_at
                         FROM proposals p
                         JOIN notes n ON n.id = p.target_note_id
                         WHERE p.status = 'pending'
                           AND p.kind = '修正'
                           AND p.id NOT LIKE 'prop-sync-%'",
                    )
                    .map_err(|e| format!("查询失效待审修正提案失败: {e}"))?;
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
                    .map_err(|e| format!("读取失效待审修正提案失败: {e}"))?;
                for row in rows {
                    let (pid, before_text, p_created_at, n_content, n_updated_at) =
                        row.map_err(|e| format!("解析失效待审修正提案行失败: {e}"))?;
                    if !before_text.is_empty()
                        && !n_content.contains(&before_text)
                        && n_updated_at.as_str() > p_created_at.as_str()
                    {
                        stale_ids.push(pid);
                    }
                }
            }
            for pid in stale_ids {
                tx.execute("DELETE FROM proposals WHERE id = ?1", params![pid])
                    .map_err(|e| format!("清理已过时待审修正提案失败: {e}"))?;
            }

            // 3. 对同目标笔记保留最新一条待审非同步提案，清理较旧重复草稿
            tx.execute(
                "DELETE FROM proposals
                 WHERE status = 'pending'
                   AND COALESCE(target_type, 'note') != 'skill'
                   AND TRIM(target_note_id) != ''
                   AND id NOT LIKE 'prop-sync-%'
                   AND rowid NOT IN (
                       SELECT MAX(rowid)
                       FROM proposals
                       WHERE status = 'pending'
                         AND COALESCE(target_type, 'note') != 'skill'
                         AND TRIM(target_note_id) != ''
                         AND id NOT LIKE 'prop-sync-%'
                       GROUP BY target_note_id
                   )",
                [],
            )
            .map_err(|e| format!("去重同目标待审提案失败: {e}"))?;

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v065_retire_stale_duplicate_proposals_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入 v0.6.5 迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交 v0.6.5 提案去重迁移事务失败: {e}"))?;
        }

        if self.get_setting("migration_v066_sync_note_h1_titles_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启 v0.6.6 笔记标题对齐迁移事务失败: {e}"))?;

            let mut updates: Vec<(String, String, String, String, String)> = Vec::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT id, scope, project, title, content
                         FROM notes
                         WHERE scope = 'personal'",
                    )
                    .map_err(|e| format!("查询待对齐标题的个人笔记失败: {e}"))?;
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
                    .map_err(|e| format!("读取待对齐标题的个人笔记失败: {e}"))?;
                for row in rows {
                    let (id, scope, project, title, content) =
                        row.map_err(|e| format!("解析个人笔记标题对齐行失败: {e}"))?;
                    if let Some(h1) = extract_leading_markdown_h1(&content) {
                        if h1 != title {
                            updates.push((id, scope, project, h1, content));
                        }
                    }
                }
            }

            for (id, scope, project, h1, content) in updates {
                tx.execute(
                    "UPDATE notes SET title = ?1 WHERE id = ?2",
                    params![h1, id],
                )
                .map_err(|e| format!("同步个人笔记 H1 标题失败: {e}"))?;
                self.upsert_fts(&id, &scope, &project, &h1, &content)?;
            }

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v066_sync_note_h1_titles_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入 v0.6.6 标题对齐迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交 v0.6.6 笔记标题对齐迁移事务失败: {e}"))?;
        }

        if self.get_setting("migration_v068_clean_busy_conflict_run_logs_v1", "")? != "1" {
            let logs = self.list_automation_run_logs()?;
            let cleaned: Vec<AutomationRunLog> = logs
                .iter()
                .filter(|log| {
                    !( !log.ok
                        && (log.error.contains("正在提炼线索中")
                            || log.summary.contains("正在提炼线索中")) )
                })
                .cloned()
                .collect();
            if cleaned.len() != logs.len() {
                let raw = serde_json::to_string(&cleaned)
                    .map_err(|e| format!("序列化清理后的运行日志失败: {e}"))?;
                self.set_setting("automation_run_logs_json", &raw)?;
            }
            self.set_setting("migration_v068_clean_busy_conflict_run_logs_v1", "1")?;
        }

        if self.get_setting("migration_v068_retire_retriggered_skill_proposals_v1", "")? != "1" {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, target_slug
                     FROM proposals
                     WHERE status = 'pending'
                       AND COALESCE(target_type, 'note') = 'skill'
                       AND TRIM(target_slug) != ''",
                )
                .map_err(|e| format!("查询待处理 Skill 提案失败: {e}"))?;
            let pending_skill_props: Vec<(String, String)> = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| format!("映射待处理 Skill 提案失败: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("读取待处理 Skill 提案失败: {e}"))?;

            for (pid, slug) in pending_skill_props {
                let last_approved_at: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT MAX(created_at)
                         FROM proposals
                         WHERE status = 'approved'
                           AND COALESCE(target_type, 'note') = 'skill'
                           AND LOWER(target_slug) = LOWER(?1)",
                        params![slug.trim()],
                        |row| row.get(0),
                    )
                    .map_err(|e| format!("查询已采纳 Skill 提案时间失败: {e}"))?;

                let Some(last_approved_at) = last_approved_at.filter(|s| !s.trim().is_empty()) else {
                    continue;
                };

                let mut cstmt = self
                    .conn
                    .prepare("SELECT created_at FROM clues WHERE proposal_id = ?1")
                    .map_err(|e| format!("查询提案关联线索失败: {e}"))?;
                let linked_created_ats: Vec<String> = cstmt
                    .query_map(params![pid], |row| row.get(0))
                    .map_err(|e| format!("映射提案关联线索失败: {e}"))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("读取提案关联线索失败: {e}"))?;

                if !linked_created_ats.is_empty()
                    && linked_created_ats
                        .iter()
                        .all(|c| c.as_str() < last_approved_at.as_str())
                {
                    self.conn
                        .execute("DELETE FROM proposals WHERE id = ?1", params![pid])
                        .map_err(|e| format!("清理重复触发的 Skill 提案失败: {e}"))?;
                }
            }

            self.set_setting("migration_v068_retire_retriggered_skill_proposals_v1", "1")?;
        }

        if self.get_setting("migration_v069_clean_superseded_memory_clues_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启 v0.6.9 记忆线索去重迁移事务失败: {e}"))?;

            let pending_memory_rows: Vec<(String, String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT id, source, title
                         FROM clues
                         WHERE status = 'pending'
                           AND source IN ('tspace_memory', 'claude_memory', 'codex_memory', 'gemini_memory', 'opencode_memory')
                         ORDER BY created_at DESC, rowid DESC",
                    )
                    .map_err(|e| format!("查询待处理外部记忆线索失败: {e}"))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|e| format!("映射待处理外部记忆线索失败: {e}"))?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("读取待处理外部记忆线索失败: {e}"))?
            };

            let mut seen_groups: HashSet<(String, String)> = HashSet::new();
            for (clue_id, source, title) in pending_memory_rows {
                let norm_heading = normalize_memory_title_for_grouping(&title);
                if norm_heading.is_empty() {
                    continue;
                }
                let group_key = (source, norm_heading);
                if !seen_groups.insert(group_key) {
                    tx.execute(
                        "UPDATE clues
                         SET status = 'dismissed',
                             triage_status = 'dismissed',
                             triage_priority = 0,
                             triage_reason = '已被同章节最新记忆更新覆盖'
                         WHERE id = ?1 AND status = 'pending'",
                        params![clue_id],
                    )
                    .map_err(|e| format!("归档同章节重复记忆线索失败: {e}"))?;
                }
            }

            tx.execute(
                "UPDATE clues
                 SET project = '宝可梦代肝',
                     related_note_id = CASE
                         WHEN related_note_id LIKE 'personal-通用-%' THEN ''
                         ELSE related_note_id
                     END
                 WHERE source = 'tspace_memory'
                   AND status = 'pending'
                   AND project = '通用'
                   AND title LIKE '%宝可梦代肝 ·%'",
                [],
            )
            .map_err(|e| format!("修正独立 Bot 记忆线索项目归属失败: {e}"))?;

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v069_clean_superseded_memory_clues_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入 v0.6.9 记忆线索迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交 v0.6.9 记忆线索迁移事务失败: {e}"))?;
        }

        if self.get_setting("migration_v070_enable_autonomous_mode_v1", "")? != "1" {
            let raw = self.get_setting("automation_settings", "")?;
            if !raw.trim().is_empty() {
                let mut settings = self.get_automation_settings()?;
                if settings.mode == "full_pipeline" {
                    settings.mode = "autonomous".to_string();
                    self.save_automation_settings(&settings)?;
                }
            }
            self.set_setting("migration_v070_enable_autonomous_mode_v1", "1")?;
        }

        if self.get_setting("migration_v072_progressive_recall_clean_slate_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启 v0.7.2 渐进召回清理迁移事务失败: {e}"))?;

            tx.execute(
                "UPDATE notes SET hit_count = 0, exposed_count = 0, last_hit_at = ''",
                [],
            )
            .map_err(|e| format!("重置历史笔记命中与曝光计数失败: {e}"))?;

            tx.execute("DELETE FROM note_session_usage", [])
                .map_err(|e| format!("清理历史会话使用记录失败: {e}"))?;

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v072_progressive_recall_clean_slate_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入 v0.7.2 迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交 v0.7.2 清理迁移事务失败: {e}"))?;

            for legacy_file in ["hook_prompt_dedup.json", "session_injected_notes.json"] {
                let path = self.data_dir.join(legacy_file);
                if path.exists() {
                    let _ = fs::remove_file(&path);
                }
            }

            self.rebuild_all_notes_fts()?;
        }

        if self.get_setting("migration_v073_clean_internal_curator_loop_v1", "")? != "1" {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启 v0.7.3 内部总编回环清理迁移事务失败: {e}"))?;

            tx.execute(
                "DELETE FROM note_session_usage
                 WHERE LOWER(REPLACE(cwd, '\\', '/')) LIKE '%/.sevo/temp%'
                    OR LOWER(REPLACE(cwd, '\\', '/')) LIKE '%/sevo-curator-%'
                    OR LOWER(REPLACE(cwd, '\\', '/')) LIKE '%delegation_artifacts%'",
                [],
            )
            .map_err(|e| format!("清理内部总编临时目录产生的会话计数记录失败: {e}"))?;

            tx.execute(
                "UPDATE notes SET
                   exposed_count = CASE WHEN pinned = 0 THEN (
                     SELECT COUNT(DISTINCT u.session_id) FROM note_session_usage u
                     WHERE u.note_id = notes.id AND u.event_kind = 'expose'
                   ) ELSE 0 END,
                   hit_count = (
                     SELECT COUNT(DISTINCT u.session_id) FROM note_session_usage u
                     WHERE u.note_id = notes.id AND u.event_kind = 'read'
                   )",
                [],
            )
            .map_err(|e| format!("基于真实会话记录重算笔记曝光与点阅计数失败: {e}"))?;

            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('migration_v073_clean_internal_curator_loop_v1', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .map_err(|e| format!("写入 v0.7.3 迁移标记失败: {e}"))?;

            tx.commit()
                .map_err(|e| format!("提交 v0.7.3 清理迁移事务失败: {e}"))?;

            let (mut overrides, _) = self.get_curator_engine_overrides()?;
            let mut engine_updated = false;
            for item in &mut overrides {
                if item.id == "antigravity"
                    && item.args.len() == 1
                    && item.args[0] == "acp"
                {
                    item.args = vec![
                        "acp".to_string(),
                        "--include-default-customizations=false".to_string(),
                    ];
                    engine_updated = true;
                }
            }
            if engine_updated {
                let encoded = serde_json::to_string(&overrides)
                    .map_err(|e| format!("序列化更新后的引擎配置失败: {e}"))?;
                self.set_setting("curator_engines_json", &encoded)?;
            }

            let logs = self.list_automation_run_logs()?;
            let cleaned: Vec<AutomationRunLog> = logs
                .iter()
                .filter(|log| {
                    !(!log.ok
                        && (log
                            .summary
                            .contains("未能从本机 CLI 输出中解析出合法的 JSON 审编结果")
                            || log
                                .summary
                                .contains("ACP 调用 session/new 连续 60 秒无响应")
                            || log
                                .error
                                .contains("未能从本机 CLI 输出中解析出合法的 JSON 审编结果")
                            || log
                                .error
                                .contains("ACP 调用 session/new 连续 60 秒无响应")))
                })
                .cloned()
                .collect();
            if cleaned.len() != logs.len() {
                let raw = serde_json::to_string(&cleaned)
                    .map_err(|e| format!("序列化清理后的运行日志失败: {e}"))?;
                self.set_setting("automation_run_logs_json", &raw)?;
            }

            let mcp_cache_dir = self
                .resolve_skill_hub_home()
                .join(".gemini")
                .join("antigravity-cli")
                .join("mcp")
                .join("sevo_submit");
            if mcp_cache_dir.exists() {
                let _ = fs::remove_dir_all(&mcp_cache_dir);
            }
        }

        if self.get_setting("migration_v074_retire_triage_only_mode_v1", "")? != "1" {
            let raw = self.get_setting("automation_settings", "")?;
            if !raw.trim().is_empty() {
                if let Ok(mut parsed) = serde_json::from_str::<AutomationSettings>(&raw) {
                    if parsed.mode.trim() == "triage_only" {
                        parsed.mode = "autonomous".to_string();
                        self.save_automation_settings(&parsed)?;
                    }
                }
            }
            self.set_setting("migration_v074_retire_triage_only_mode_v1", "1")?;
        }
        Ok(())
    }

    #[cfg(test)]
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

        for (rule, reason) in seed_habits() {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO habits (rule_text, source_reason, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![rule, reason, now],
                )
                .map_err(|e| format!("初始化整理习惯失败: {e}"))?;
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

    fn get_setting(&self, key: &str, default_val: &str) -> Result<String, String> {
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

    fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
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
        let habit_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM habits", [], |row| row.get(0))
            .map_err(|e| format!("统计整理习惯失败: {e}"))?;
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
            habit_count: habit_count as usize,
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
                        COALESCE(p.gate_hold_reason, ''), COALESCE(p.undone_at, '')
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
                        COALESCE(p.undone_at, '')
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
        let habits = self.list_habits()?;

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

        // 2. 回归检查（核对原文件可命中 + 已记住的整理习惯）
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

        if !is_delete_cleanup {
            let has_source_habit = habits
                .iter()
                .any(|h| h.rule_text.contains("源码") || h.rule_text.contains("出处"));
            if has_source_habit
                && !checked_text.trim().is_empty()
                && !["src/", "scripts/", ".ts", ".rs", ".py"]
                    .iter()
                    .any(|marker| checked_text.contains(marker))
            {
                reg_issues.push("当前习惯要求标明源码或脚本出处".to_string());
            }
            let has_concise_habit = habits
                .iter()
                .any(|h| h.rule_text.contains("精简") || h.rule_text.contains("铺垫"));
            let concise_limit = if kind == "修正" && target_note.is_some() {
                550
            } else {
                360
            };
            if has_concise_habit && char_count > concise_limit {
                reg_issues.push(format!("当前习惯要求正文不超过 {concise_limit} 字"));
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
                    format!("命中原文片段，且通过 {} 条整理习惯校验", habits.len())
                } else {
                    format!("新增笔记校验通过，且符合 {} 条整理习惯", habits.len())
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
            let created_note = self.create_note_internal(
                &proposal.project,
                &proposal.title,
                &final_content,
                Some(&preferred_slug),
                &format!("{summary_prefix}：{}", proposal.title),
                Some(&proposal.trigger_hint),
            )?;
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
                         pre_apply_text = ''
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

        let updated_content = if proposal.before_text.is_empty() {
            if proposal.after_text.trim().is_empty() {
                return Err("待替换原文与新内容不能同时为空".to_string());
            }
            let base = note.content.trim_end_matches('\n');
            format!("{base}\n\n{}\n", proposal.after_text.trim_end())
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
        let trimmed_raw_hint = clean_inline_trigger_text(&raw_db_hint);
        let existing_is_empty_or_default = trimmed_raw_hint.is_empty()
            || trimmed_raw_hint == "查阅该项目相关实现时"
            || trimmed_raw_hint == "查阅相关模块历史经验与注意事项时阅读"
            || trimmed_raw_hint == derive_default_trigger_hint(&note.title, &note.content);

        let should_update_trigger = !clean_proposal_hint.is_empty()
            && (proposal.kind != "修正"
                || existing_is_empty_or_default
                || !proposal.before_text.trim().is_empty());

        self.write_note_file(Path::new(&note.file_path), &updated_content)?;

        if should_update_trigger {
            self.conn
                .execute(
                    "UPDATE notes SET title = ?1, content = ?2, version = ?3, updated_at = ?4, trigger_hint = ?5, exposed_count = 0 WHERE id = ?6",
                    params![effective_title, updated_content, next_version, now, clean_proposal_hint, note.id],
                )
                .map_err(|e| format!("更新笔记失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "UPDATE notes SET title = ?1, content = ?2, version = ?3, updated_at = ?4, exposed_count = 0 WHERE id = ?5",
                    params![effective_title, updated_content, next_version, now, note.id],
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

        self.clear_personal_note_tombstone(&note.project, &note.slug)?;
        self.clear_stale_anchor_dismissal(&note.id);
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
                stmt.query_map(params![note.id, proposal.id], |row| {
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
        self.clear_note_auto_heal_fingerprints(&note.id);

        self.maybe_auto_sync_skills();

        let (updated_proposal, _, _) = self.get_proposal_raw(proposal_id)?;
        let updated_note = self.read_note(&note.id)?;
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

        if proposal.after_text.trim().is_empty() {
            return Err("提案生成正文为空".to_string());
        }

        if proposal.target_note_id.trim().is_empty() {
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
            return Ok(());
        }

        let Ok(note) = self.read_note(&proposal.target_note_id) else {
            return Err("目标个人笔记不存在或为只读副本".to_string());
        };
        if note.scope != "personal" {
            return Err("目标个人笔记不存在或为只读副本".to_string());
        }

        let updated_content = if proposal.before_text.is_empty() {
            let base = note.content.trim_end_matches('\n');
            format!("{base}\n\n{}\n", proposal.after_text.trim_end())
        } else {
            apply_text_patch(&note.content, &proposal.before_text, &proposal.after_text)
                .map_err(|_| "目标笔记原文已变动，补丁未能自动对齐".to_string())?
        };
        let before_chars = note.content.chars().count();
        let after_chars = updated_content.chars().count();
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

        let stored_pre_apply: String = self
            .conn
            .query_row(
                "SELECT COALESCE(pre_apply_text, '') FROM proposals WHERE id = ?1",
                params![proposal_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("查询提案前序快照失败: {e}"))?
            .unwrap_or_default();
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
                let restored_title = extract_leading_markdown_h1(&snapshot_text)
                    .unwrap_or_else(|| note.title.clone());
                self.write_note_file(Path::new(&note.file_path), &snapshot_text)?;
                self.conn
                    .execute(
                        "UPDATE notes
                         SET title = ?1, content = ?2, version = ?3, updated_at = ?4
                         WHERE id = ?5",
                        params![restored_title, snapshot_text, next_version, now, note.id],
                    )
                    .map_err(|e| format!("恢复笔记上一版本失败: {e}"))?;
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
            } else {
                let project = if proposal.project.trim().is_empty() {
                    "通用"
                } else {
                    proposal.project.trim()
                };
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
                let restored_title = extract_leading_markdown_h1(&snapshot_text)
                    .unwrap_or_else(|| proposal.title.clone());
                let restored_hint = if !proposal.trigger_hint.trim().is_empty() {
                    clean_inline_trigger_text(&proposal.trigger_hint)
                } else {
                    derive_default_trigger_hint(&restored_title, &snapshot_text)
                };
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
                         ) VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, 0, '')",
                        params![
                            proposal.target_note_id,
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

    pub fn list_habits(&self) -> Result<Vec<Habit>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, rule_text, source_reason, created_at FROM habits ORDER BY id DESC")
            .map_err(|e| format!("查询整理习惯失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(Habit {
                    id: row.get(0)?,
                    rule_text: row.get(1)?,
                    source_reason: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })
            .map_err(|e| format!("映射习惯列表失败: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| format!("读取习惯行失败: {e}"))?);
        }
        Ok(list)
    }

    pub fn add_habit(&self, rule_text: &str) -> Result<Habit, String> {
        let trimmed = rule_text.trim();
        if trimmed.is_empty() {
            return Err("习惯内容不能为空".to_string());
        }
        let now = now_str();
        self.conn
            .execute(
                "INSERT OR IGNORE INTO habits (rule_text, source_reason, created_at)
                 VALUES (?1, '手动添加', ?2)",
                params![trimmed, now],
            )
            .map_err(|e| format!("添加整理习惯失败: {e}"))?;

        self.conn
            .query_row(
                "SELECT id, rule_text, source_reason, created_at FROM habits WHERE rule_text = ?1",
                params![trimmed],
                |row| {
                    Ok(Habit {
                        id: row.get(0)?,
                        rule_text: row.get(1)?,
                        source_reason: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .map_err(|e| format!("读取新增习惯失败: {e}"))
    }

    pub fn delete_habit(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM habits WHERE id = ?1", params![id])
            .map_err(|e| format!("删除整理习惯失败: {e}"))?;
        Ok(())
    }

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
                "SELECT n.id, n.scope, n.project, n.slug, n.title, n.content, n.file_path, n.version, n.updated_at, n.trigger_hint, n.pinned, n.hit_count, n.last_hit_at, n.exposed_count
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
                " ORDER BY n.pinned DESC, bm25(notes_fts, 0.0, 0.0, 1.5, 6.0, 4.0, 1.0), n.updated_at DESC",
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
                    })
                })
                .map_err(|e| format!("执行全文搜索失败: {e}"))?;

            for row in rows {
                results.push(row.map_err(|e| format!("读取搜索结果失败: {e}"))?);
            }
            return Ok(results);
        }

        let mut sql = String::from(
            "SELECT id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, hit_count, last_hit_at, exposed_count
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
        sql.push_str(" ORDER BY pinned DESC, updated_at DESC, rowid ASC");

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
                "SELECT id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned, hit_count, last_hit_at, exposed_count
                 FROM notes WHERE id = ?1",
                params![note_id],
                |row| {
                    let raw_hint: String = row.get(9)?;
                    let pinned: i64 = row.get(10)?;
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
        self.conn
            .execute(
                "UPDATE notes SET pinned = ?1 WHERE id = ?2",
                params![pinned_int, existing.id],
            )
            .map_err(|e| format!("更新笔记置顶状态失败: {e}"))?;
        self.maybe_auto_sync_skills();
        self.read_note(&existing.id)
    }

    pub fn update_note_trigger(&self, note_id: &str, trigger_hint: &str) -> Result<NoteDetail, String> {
        let existing = self.read_note(note_id)?;
        let clean_hint = clean_inline_trigger_text(trigger_hint);
        self.conn
            .execute(
                "UPDATE notes SET trigger_hint = ?1, exposed_count = 0 WHERE id = ?2",
                params![clean_hint, existing.id],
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

    fn create_note_internal(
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
        let habits = self.list_habits()?;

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
            habits,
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
                         created_at = ?11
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
                        now
                    ],
                )
                .map_err(|e| format!("更新同目标待审建议失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "INSERT INTO proposals (
                        id, kind, title, project, target_note_id, target_slug,
                        source_context, before_text, after_text, compact_after_text, trigger_hint,
                        summary_json, status, reject_reason, needs_rewrite, revision_count, created_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '', ?10, ?11, 'pending', NULL, 0, 0, ?12)",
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
                        now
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

    fn backup_deleted_personal_note(&self, slug: &str, title: &str, content: &str) {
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

        if !canonical_target.starts_with(&canonical_base) && !in_skills_dir {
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

    pub fn update_habit(&self, id: i64, rule_text: &str) -> Result<Habit, String> {
        let trimmed = rule_text.trim();
        if trimmed.is_empty() {
            return Err("习惯内容不能为空".to_string());
        }

        let duplicate = self
            .conn
            .query_row(
                "SELECT 1 FROM habits WHERE rule_text = ?1 AND id != ?2",
                params![trimmed, id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| format!("校验重复整理习惯失败: {e}"))?
            .is_some();
        if duplicate {
            return Err("已存在相同的整理习惯".to_string());
        }

        let affected = self
            .conn
            .execute(
                "UPDATE habits SET rule_text = ?1 WHERE id = ?2",
                params![trimmed, id],
            )
            .map_err(|e| format!("更新整理习惯失败: {e}"))?;
        if affected == 0 {
            return Err(format!("未找到对应整理习惯: {id}"));
        }

        self.conn
            .query_row(
                "SELECT id, rule_text, source_reason, created_at FROM habits WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Habit {
                        id: row.get(0)?,
                        rule_text: row.get(1)?,
                        source_reason: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .map_err(|e| format!("读取更新后的整理习惯失败: {e}"))
    }

    // ==================== 线索池与增量游标 ====================

    fn parse_clue_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Clue> {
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
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at
                 ) VALUES (?1, 'mcp', NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', NULL, ?9)",
                params![
                    id,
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

        let injected_note_ids = crate::agent_hub::lookup_injected_notes_for_session(
            &self.data_dir,
            None,
            project_path.as_deref(),
        );
        if !injected_note_ids.is_empty() {
            let _ = self.record_clue_injected_notes(&id, &injected_note_ids);
        }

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
        let anchors_json =
            serde_json::to_string(&clean_anchors).map_err(|e| format!("序列化线索锚点失败: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', NULL, ?11)",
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
                    now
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
        let anchors_json =
            serde_json::to_string(&clean_anchors).map_err(|e| format!("序列化线索锚点失败: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO clues (
                    id, source, canonical_thread_id, project_path, project, signal_kind,
                    title, summary, anchors_json, snippet, status, proposal_id, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', NULL, ?11)",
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
                    now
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
                        triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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
                            triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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
                            triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug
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

    fn record_dismissal_feedback(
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

    pub fn record_clue_injected_notes(&self, clue_id: &str, note_ids: &[String]) -> Result<(), String> {
        let clean_cid = clue_id.trim();
        if clean_cid.is_empty() || note_ids.is_empty() {
            return Ok(());
        }
        let mut clean_ids: Vec<String> = Vec::new();
        for nid in note_ids {
            let t = nid.trim();
            if !t.is_empty() && !clean_ids.iter().any(|x| x == t) {
                clean_ids.push(t.to_string());
            }
        }
        if clean_ids.is_empty() {
            return Ok(());
        }
        let json_str = serde_json::to_string(&clean_ids)
            .map_err(|e| format!("序列化会话注入笔记账本失败: {e}"))?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO clue_session_notes (clue_id, note_ids_json) VALUES (?1, ?2)",
                params![clean_cid, json_str],
            )
            .map_err(|e| format!("写入线索因果账本失败: {e}"))?;
        Ok(())
    }

    fn load_all_clue_injected_notes(&self) -> HashMap<String, Vec<String>> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT clue_id, note_ids_json FROM clue_session_notes")
        else {
            return HashMap::new();
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            return HashMap::new();
        };
        let mut map = HashMap::new();
        for (cid, raw) in rows.flatten() {
            if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                if !ids.is_empty() {
                    map.insert(cid, ids);
                }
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

    fn trim_note_session_usage_if_needed(&self) -> Result<(), String> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM note_session_usage", [], |r| r.get(0))
            .unwrap_or(0);
        if total > 6000 {
            let excess = total - 6000;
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
        if clean_sid.is_empty() || note_ids.is_empty() {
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
        if clean_sid.is_empty() || note_ids.is_empty() {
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
            let is_unpinned = self
                .conn
                .query_row(
                    "SELECT pinned FROM notes WHERE id = ?1",
                    params![id],
                    |r| Ok(r.get::<_, i64>(0)? == 0),
                )
                .optional()
                .unwrap_or(None)
                .unwrap_or(false);
            if !is_unpinned {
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
                        "UPDATE notes SET exposed_count = exposed_count + 1 WHERE id = ?1 AND pinned = 0",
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
        if clean_sid.is_empty() || clean_id.is_empty() {
            return Ok(false);
        }
        let exists = self
            .conn
            .query_row("SELECT 1 FROM notes WHERE id = ?1", params![clean_id], |_| Ok(true))
            .optional()
            .unwrap_or(None)
            .unwrap_or(false);
        if !exists {
            return Ok(false);
        }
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
            let affected = self
                .conn
                .execute(
                    "UPDATE notes SET hit_count = hit_count + 1, last_hit_at = ?2 WHERE id = ?1",
                    params![clean_id, now],
                )
                .map_err(|e| format!("记录笔记命中失败: {e}"))?;
            self.trim_note_session_usage_if_needed()?;
            return Ok(affected > 0);
        }
        Ok(false)
    }

    /// 查询某会话活跃使用的笔记 ID（event_kind IN ('pinned', 'read')），供线索采集关联上下文
    pub fn lookup_active_notes_for_session(
        &self,
        session_hint: Option<&str>,
        cwd_hint: Option<&str>,
    ) -> Vec<String> {
        let sid_opt = session_hint.map(str::trim).filter(|s| !s.is_empty());
        let cwd_norm_opt = cwd_hint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_path_for_compare)
            .filter(|s| !s.is_empty());

        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        let push_for_session = |target_sid: &str, out: &mut Vec<String>, seen: &mut HashSet<String>| {
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT note_id FROM note_session_usage
                 WHERE session_id = ?1 AND event_kind IN ('pinned', 'read')
                 ORDER BY rowid ASC",
            ) {
                if let Ok(rows) = stmt.query_map(params![target_sid], |row| row.get::<_, String>(0)) {
                    for row in rows.flatten() {
                        let t = row.trim();
                        if !t.is_empty() && seen.insert(t.to_string()) {
                            out.push(t.to_string());
                        }
                    }
                }
            }
        };

        let find_latest_session_for_cwd = |target_cwd_norm: &str, require_colon: bool| -> Option<String> {
            let sql = if require_colon {
                "SELECT session_id, cwd FROM note_session_usage
                 WHERE session_id LIKE '%:%' AND event_kind IN ('pinned', 'read') AND TRIM(cwd) != ''
                 ORDER BY rowid DESC"
            } else {
                "SELECT session_id, cwd FROM note_session_usage
                 WHERE event_kind IN ('pinned', 'read') AND TRIM(cwd) != ''
                 ORDER BY rowid DESC"
            };
            let mut stmt = self.conn.prepare(sql).ok()?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .ok()?;
            for row in rows.flatten() {
                if normalize_path_for_compare(&row.1) == target_cwd_norm {
                    return Some(row.0);
                }
            }
            None
        };

        if let Some(sid) = sid_opt {
            push_for_session(sid, &mut out, &mut seen);
            if let Some(ref cn) = cwd_norm_opt {
                if let Some(agent_cwd_sid) = find_latest_session_for_cwd(cn, true) {
                    push_for_session(&agent_cwd_sid, &mut out, &mut seen);
                }
            }
        }

        if out.is_empty() {
            if let Some(ref cn) = cwd_norm_opt {
                if let Some(latest_sid) = find_latest_session_for_cwd(cn, false) {
                    push_for_session(&latest_sid, &mut out, &mut seen);
                }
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

    pub fn get_automation_settings(&self) -> Result<AutomationSettings, String> {
        let raw = self.get_setting("automation_settings", "")?;
        if raw.trim().is_empty() {
            return Ok(AutomationSettings::default());
        }
        let mut settings: AutomationSettings =
            serde_json::from_str(&raw).unwrap_or_else(|_| AutomationSettings::default());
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
        let quality_engine_id = settings.quality_engine_id.trim().to_string();
        let normalize_effort = |raw: &str| -> String {
            match raw.trim().to_ascii_lowercase().as_str() {
                "off" | "none" => "off".to_string(),
                "low" => "low".to_string(),
                "medium" => "medium".to_string(),
                "high" => "high".to_string(),
                _ => String::new(),
            }
        };
        let clamped = AutomationSettings {
            mode,
            scan_interval_mins: settings.scan_interval_mins.clamp(5, 24 * 60),
            auto_sync_enabled: settings.auto_sync_enabled,
            auto_sync_interval_mins: settings.auto_sync_interval_mins.clamp(5, 24 * 60),
            quality_engine_id: quality_engine_id.clone(),
            quality_model: settings.quality_model.trim().to_string(),
            quality_reasoning_effort: normalize_effort(&settings.quality_reasoning_effort),
            fast_engine_id: settings.fast_engine_id.trim().to_string(),
            fast_model: settings.fast_model.trim().to_string(),
            fast_reasoning_effort: normalize_effort(&settings.fast_reasoning_effort),
            max_triage_batches_per_run: settings.max_triage_batches_per_run.clamp(1, 20),
            min_clues_to_curate: settings.min_clues_to_curate.clamp(1, 20),
            max_curate_batches_per_run: settings.max_curate_batches_per_run.clamp(1, 10),
            max_pending_proposals: settings.max_pending_proposals.clamp(1, 50),
        };
        let raw = serde_json::to_string(&clamped)
            .map_err(|e| format!("序列化后台自动化设置失败: {e}"))?;
        self.set_setting("automation_settings", &raw)?;
        if !quality_engine_id.is_empty() {
            let _ = self.set_setting("curator_default_engine", &quality_engine_id);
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
                    let raw = serde_json::to_string(&logs)
                        .map_err(|e| format!("序列化自动化运行日志失败: {e}"))?;
                    self.set_setting("automation_run_logs_json", &raw)?;
                    return Ok(logs);
                }
            }
        }
        logs.insert(0, entry);
        logs.truncate(100);
        let raw = serde_json::to_string(&logs)
            .map_err(|e| format!("序列化自动化运行日志失败: {e}"))?;
        self.set_setting("automation_run_logs_json", &raw)?;
        Ok(logs)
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

    fn clear_stale_anchor_dismissal(&self, note_id: &str) {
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
        if list.len() > 200 {
            let excess = list.len() - 200;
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

    fn clear_note_auto_heal_fingerprints(&self, note_id: &str) {
        let trimmed = note_id.trim();
        if trimmed.is_empty() {
            return;
        }
        self.clear_auto_heal_fingerprints_for_prefix(&format!("stale:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("rec:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("dupsrc:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("compact:{trimmed}:"));
        self.clear_auto_heal_fingerprints_for_prefix(&format!("dupmerge:{trimmed}:"));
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

    /// 汇总知识库健康与自进化体检报告（锚点失效 / 同类踩坑复发与命中后质检 / 沉睡条目 / 脏线索统计）
    pub fn get_rsi_health_report(&self) -> Result<RsiHealthReport, String> {
        let summaries = self.search_notes(None, Some("personal"), None)?;
        let total_hits: u64 = summaries.iter().map(|n| n.hit_count as u64).sum();
        let global_note_count = summaries.iter().filter(|n| n.project == "通用").count();
        let dismissal_feedback_count: usize = self
            .conn
            .query_row("SELECT COUNT(*) FROM dismissal_feedback", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|v| v.max(0) as usize)
            .unwrap_or(0);

        // 索引笔记元信息（命中数、最近命中时间、置顶、更新时间），用于区分「召回失败」与「命中后仍复发」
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

        // 1. 引用路径变动与专有符号消亡体检（仅检查已绑定目录的项目，支持持久忽略与多仓/远端防误报）
        let mut stale_anchors: Vec<RsiStaleAnchorItem> = Vec::new();
        let mut project_corpus_cache: HashMap<String, rsi::RepoSourceCorpus> = HashMap::new();
        let empty_identities: HashSet<String> = HashSet::new();
        for summary in &summaries {
            if pending_note_ids.contains(&summary.id) {
                continue;
            }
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
            let mut missing =
                rsi::find_missing_anchors_scoped(&detail.content, dirs, multi_repo_project);
            if !multi_repo_project {
                let corpus = project_corpus_cache
                    .entry(summary.project.clone())
                    .or_insert_with(|| rsi::RepoSourceCorpus::from_repo_dirs(dirs));
                for sym in rsi::find_missing_code_symbols_with_corpus(
                    &detail.title,
                    &detail.content,
                    corpus,
                ) {
                    if !missing.iter().any(|m| m.eq_ignore_ascii_case(&sym)) {
                        missing.push(sym);
                    }
                }
            }
            if !missing.is_empty() {
                stale_anchors.push(RsiStaleAnchorItem {
                    note_id: summary.id.clone(),
                    project: summary.project.clone(),
                    title: summary.title.clone(),
                    missing_anchors: missing,
                });
            }
            if stale_anchors.len() >= 30 {
                break;
            }
        }

        // 2. 同类踩坑复发检测 + 命中后仍复发反向质检（先静默规范清洗存量待处理线索）
        let clue_injected_map = self.load_all_clue_injected_notes();
        let mut recurring_pitfalls: Vec<RsiRecurringItem> = Vec::new();
        let dirty_clue_count: usize = 0;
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
            for clue in pending_clues.iter().take(400) {
                if pending_clue_ids.contains(&clue.id) {
                    continue;
                }
                // 静态外部记忆/仓库规则快照不算「踩坑复发」，仅检测排障与用户纠正类线索
                if matches!(
                    clue.signal_kind.as_str(),
                    "外部记忆" | "仓库规则" | "全局规则" | "记忆规则"
                ) || clue.title.starts_with("仓库规则(")
                    || clue.title.starts_with("仓库规则更新(")
                {
                    continue;
                }
                // 即使线索尚未清洗，若路径属于 `<repo>.worktrees/...` 也先按真实主仓匹配
                let raw_project_path = clue.project_path.as_deref().unwrap_or("");
                let effective_project = rsi::extract_repo_from_worktree_path(raw_project_path)
                    .or_else(|| {
                        clue.anchors
                            .iter()
                            .find_map(|a| rsi::extract_repo_from_worktree_path(a))
                    })
                    .unwrap_or_else(|| clue.project.clone());

                // 汇总该线索所属会话曾实际注入过的笔记 ID 账本（优先持久化账本 + 实时会话账本兜底）
                let mut session_injected_ids: Vec<String> = clue_injected_map
                    .get(&clue.id)
                    .cloned()
                    .unwrap_or_default();
                for live_id in crate::agent_hub::lookup_injected_notes_for_session(
                    &self.data_dir,
                    clue.canonical_thread_id.as_deref(),
                    clue.project_path.as_deref(),
                ) {
                    if !session_injected_ids.iter().any(|x| x == &live_id) {
                        session_injected_ids.push(live_id);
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
                    } else if !session_injected_ids.is_empty() {
                        // 因果账本兜底：若本场会话已注入某篇笔记且新线索共享核心锚点，直接作为因果复发匹配
                        let core_anchors = rsi::filter_display_clue_anchors(&clue.anchors);
                        let mut causal_match = None;
                        if !core_anchors.is_empty() {
                            'inj_outer: for inj_id in &session_injected_ids {
                                if dismissed_pairs
                                    .contains(&format!("{}:{}", clue.id, inj_id.to_ascii_lowercase()))
                                {
                                    continue;
                                }
                                let Ok(detail) = self.read_note(inj_id) else {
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
                                        causal_match = Some((
                                            detail.id,
                                            detail.title,
                                            format!(
                                                "本场会话已注入该笔记但仍发生同类纠偏/踩坑（共享核心锚点：{anchor}）"
                                            ),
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
                    if pending_note_ids.contains(&note_id) {
                        continue;
                    }
                    if dismissed_pairs
                        .contains(&format!("{}:{}", clue.id, note_id.to_ascii_lowercase()))
                    {
                        continue;
                    }
                    if !seen_pair.insert((clue.id.clone(), note_id.clone())) {
                        continue;
                    }
                    let meta = note_meta.get(&note_id).copied();
                    let note_hit_count = meta.map(|m| m.hit_count).unwrap_or(0);
                    let note_pinned = meta.map(|m| m.pinned).unwrap_or(false);
                    let causal_injected = session_injected_ids.iter().any(|id| id == &note_id);
                    if causal_injected && !reason.contains("本场会话已注入该笔记") {
                        reason = format!("本场会话已注入该笔记但仍发生同类纠偏/踩坑（{reason}）");
                    }
                    let post_hit = causal_injected
                        || meta
                            .map(|m| {
                                let hit_then_recurred = m.hit_count > 0
                                    && !m.last_hit_at.is_empty()
                                    && clue.created_at.as_str() >= m.last_hit_at.as_str();
                                let pinned_anchor_recurred = m.pinned
                                    && high_confidence_match
                                    && clue.created_at.as_str() >= m.updated_at.as_str();
                                hit_then_recurred || pinned_anchor_recurred
                            })
                            .unwrap_or(false);
                    let note_excerpt = self
                        .read_note(&note_id)
                        .ok()
                        .map(|d| build_pinned_digest(&d.content, 220))
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| meta.map(|m| m.excerpt.clone()))
                        .unwrap_or_default();

                    recurring_pitfalls.push(RsiRecurringItem {
                        clue_id: clue.id.clone(),
                        clue_title: clue.title.clone(),
                        note_id,
                        project: effective_project,
                        note_title,
                        reason,
                        recurrence_kind: if post_hit {
                            "post_hit_recurrence".to_string()
                        } else {
                            "recall_miss".to_string()
                        },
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
                    });
                }
                if recurring_pitfalls.len() >= 24 {
                    break;
                }
            }

            // 命中/置顶后仍复发（疑似内容过时或误导）排在最前
            recurring_pitfalls.sort_by(|a, b| {
                let a_sev = if a.recurrence_kind == "post_hit_recurrence" { 0 } else { 1 };
                let b_sev = if b.recurrence_kind == "post_hit_recurrence" { 0 } else { 1 };
                a_sev.cmp(&b_sev).then_with(|| b.note_hit_count.cmp(&a.note_hit_count))
            });
        }

        // 3. 沉睡条目（同项目会话目录曝光 >= DORMANT_EXPOSURE_THRESHOLD 场仍从未被 AI 命中）
        let mut dormant_notes: Vec<RsiDormantNoteItem> = summaries
            .iter()
            .filter(|n| {
                n.scope == "personal"
                    && !n.pinned
                    && n.hit_count == 0
                    && n.exposed_count >= DORMANT_EXPOSURE_THRESHOLD
                    && !pending_note_ids.contains(&n.id)
                    && !dismissed_pairs.contains(&format!("dormant:{}", n.id.to_ascii_lowercase()))
            })
            .map(|n| RsiDormantNoteItem {
                note_id: n.id.clone(),
                project: n.project.clone(),
                title: n.title.clone(),
                updated_at: n.updated_at.clone(),
                exposed_count: n.exposed_count,
            })
            .collect();
        dormant_notes.sort_by(|a, b| {
            b.exposed_count
                .cmp(&a.exposed_count)
                .then_with(|| a.updated_at.cmp(&b.updated_at))
        });
        dormant_notes.truncate(30);

        // 4. 工作流 Skill 客观健康体检（锚点失效 / 踩坑复发 / 镜像漂移 / 触发重叠，不依赖虚幻命中率）
        let all_repo_dirs: Vec<String> = project_dirs
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        let pending_recent_clues = self.list_clues(Some("pending")).unwrap_or_default();
        let mut skill_issues = crate::skill_hub::compute_skill_rsi_issues(
            &self.data_dir,
            &crate::agent_hub::user_home_dir(),
            self,
            &all_repo_dirs,
            &pending_recent_clues,
        );
        skill_issues.retain(|item| {
            let slug_lower = item.slug.trim().to_ascii_lowercase();
            if item.issue_kind != "drift" && pending_skill_slugs.contains(&slug_lower) {
                return false;
            }
            !(item.issue_kind == "post_use_correction"
                && !item.related_clue_id.trim().is_empty()
                && dismissed_pairs.contains(&format!(
                    "{}:{}",
                    item.related_clue_id.trim(),
                    slug_lower
                )))
        });

        Ok(RsiHealthReport {
            checked_at: now_str(),
            total_notes: summaries.len(),
            total_hits,
            global_note_count,
            dismissal_feedback_count,
            dirty_clue_count,
            stale_anchors,
            recurring_pitfalls,
            dormant_notes,
            skill_issues,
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

    pub fn list_project_mapping_records(&self) -> Result<Vec<ProjectMappingRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, dir_path, is_git, created_at
                 FROM project_mappings
                 ORDER BY project ASC, id ASC",
            )
            .map_err(|e| format!("查询项目路径映射失败: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(ProjectMappingRecord {
                    id: row.get(0)?,
                    project: row.get(1)?,
                    dir_path: row.get(2)?,
                    is_git: row.get::<_, i64>(3)? != 0,
                    created_at: row.get(4)?,
                })
            })
            .map_err(|e| format!("映射项目路径记录失败: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| format!("读取项目路径记录失败: {e}"))?);
        }
        Ok(list)
    }

    fn count_by_project(&self, table: &str) -> Result<HashMap<String, usize>, String> {
        let sql = format!(
            "SELECT project, COUNT(*) FROM {table} WHERE TRIM(project) != '' GROUP BY project"
        );
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("统计 {table} 项目计数失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, usize>(1)?))
            })
            .map_err(|e| format!("映射 {table} 项目计数失败: {e}"))?;
        let mut map = HashMap::new();
        for item in rows {
            let (proj, cnt) = item.map_err(|e| format!("读取 {table} 项目计数失败: {e}"))?;
            map.insert(proj, cnt);
        }
        Ok(map)
    }

    // ==================== Cross-Machine Git Remote Identities ====================

    pub fn list_project_identities(&self) -> Result<Vec<SyncProjectIdentity>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT repo_identity, project, manual, updated_at
                 FROM project_identities
                 ORDER BY project ASC, repo_identity ASC",
            )
            .map_err(|e| format!("查询跨设备项目仓库指纹失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SyncProjectIdentity {
                    repo_identity: row.get(0)?,
                    project: row.get(1)?,
                    manual: row.get::<_, i64>(2)? != 0,
                    updated_at: row.get(3)?,
                })
            })
            .map_err(|e| format!("映射项目仓库指纹失败: {e}"))?;
        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| format!("读取项目仓库指纹失败: {e}"))?);
        }
        Ok(list)
    }

    pub fn list_project_identities_for_projects(
        &self,
        allowed_projects: &[String],
    ) -> Result<Vec<SyncProjectIdentity>, String> {
        if allowed_projects.is_empty() {
            return Ok(Vec::new());
        }
        let all = self.list_project_identities()?;
        Ok(all
            .into_iter()
            .filter(|id| allowed_projects.iter().any(|p| p == &id.project))
            .collect())
    }

    // end helper marker
}

fn split_repo_identity_owner_and_name(repo_id: &str) -> Option<(&str, &str)> {
    let clean = repo_id.trim().trim_end_matches('/');
    let (owner, repo) = clean.rsplit_once('/')?;
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some((owner, repo))
}

fn contains_ascii_repo_token(haystack_lower: &str, token_lower: &str) -> bool {
    if token_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let tlen = token_lower.len();
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(token_lower) {
        let abs = start + pos;
        let before_ok = abs == 0
            || !(bytes[abs - 1].is_ascii_alphanumeric()
                || bytes[abs - 1] == b'_'
                || bytes[abs - 1] == b'-');
        let after_idx = abs + tlen;
        let after_ok = after_idx >= bytes.len()
            || !(bytes[after_idx].is_ascii_alphanumeric()
                || bytes[after_idx] == b'_'
                || bytes[after_idx] == b'-');
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// 判定单篇笔记是否应按「多仓未克隆全的子仓上下文」豁免无前缀路径与符号检测：
/// 若绑定本地目录名已等于 `project` 本身，则历史外部参考仓记录不再误伤主仓笔记，
/// 仅当笔记显式提及同 owner/同前缀子仓名或 `xxscreeps` 时才视作跨子仓笔记。
pub(crate) fn is_note_multi_repo_scoped(
    project: &str,
    dirs: &[String],
    repo_identities: &HashSet<String>,
    note_title: &str,
    note_content: &str,
) -> bool {
    if repo_identities.len() <= 1 || repo_identities.len() <= dirs.len() {
        return false;
    }
    let proj_clean = project.trim();
    if proj_clean.is_empty() {
        return true;
    }
    let proj_lower = proj_clean.to_ascii_lowercase();
    let has_primary_dir = dirs.iter().any(|d| {
        Path::new(d.trim())
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| name.eq_ignore_ascii_case(proj_clean))
            .unwrap_or(false)
    });
    if !has_primary_dir {
        return true;
    }

    let mut primary_owners: HashSet<String> = HashSet::new();
    for rid in repo_identities {
        if let Some((owner, repo)) = split_repo_identity_owner_and_name(rid) {
            if repo.eq_ignore_ascii_case(&proj_lower) {
                primary_owners.insert(owner.to_ascii_lowercase());
            }
        }
    }
    let proj_prefix = proj_lower
        .split(['-', '_'])
        .next()
        .filter(|p| p.len() >= 4)
        .map(|p| p.to_string());

    let mut sub_repo_names: Vec<String> = vec!["xxscreeps".to_string()];
    for rid in repo_identities {
        if let Some((owner, repo)) = split_repo_identity_owner_and_name(rid) {
            let repo_lower = repo.to_ascii_lowercase();
            if repo_lower == proj_lower {
                continue;
            }
            let same_owner = primary_owners.contains(&owner.to_ascii_lowercase());
            let same_prefix = proj_prefix
                .as_ref()
                .map(|pref| {
                    repo_lower.starts_with(&format!("{pref}-"))
                        || repo_lower.starts_with(&format!("{pref}_"))
                })
                .unwrap_or(false);
            if (same_owner || same_prefix) && !sub_repo_names.iter().any(|s| s == &repo_lower) {
                sub_repo_names.push(repo_lower);
            }
        }
    }

    let combined_lower = format!("{note_title}\n{note_content}").to_ascii_lowercase();
    sub_repo_names
        .iter()
        .any(|sub| contains_ascii_repo_token(&combined_lower, sub))
}

impl SevoStore {

    /// Upsert a Git remote identity with deterministic precedence:
    /// - Explicit (`manual = true`) always overrides auto-inferred (`manual = false`).
    /// - Equal `manual` priority resolves via Last-Write-Wins on `updated_at`.
    pub fn upsert_project_identity(
        &self,
        repo_identity: &str,
        project: &str,
        manual: bool,
        updated_at: Option<&str>,
    ) -> Result<bool, String> {
        let norm_id = repo_identity.trim().to_ascii_lowercase();
        let clean_project = project.trim();
        if norm_id.is_empty()
            || clean_project.is_empty()
            || clean_project == "通用"
            || rsi::is_ephemeral_or_bogus_project_name(clean_project)
        {
            return Ok(false);
        }
        let ts = updated_at
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(now_str);

        let existing: Option<(String, bool, String)> = self
            .conn
            .query_row(
                "SELECT project, manual, updated_at FROM project_identities WHERE repo_identity = ?1",
                params![norm_id],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? != 0, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("查询已有仓库指纹失败: {e}"))?;

        match existing {
            None => {
                self.conn
                    .execute(
                        "INSERT INTO project_identities (repo_identity, project, manual, updated_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![norm_id, clean_project, if manual { 1i64 } else { 0i64 }, ts],
                    )
                    .map_err(|e| format!("写入项目仓库指纹失败: {e}"))?;
                Ok(true)
            }
            Some((old_proj, old_manual, old_ts)) => {
                let incoming_wins = match (manual, old_manual) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => ts >= old_ts,
                };
                if !incoming_wins {
                    return Ok(false);
                }
                if old_proj == clean_project && old_manual == manual && old_ts >= ts {
                    return Ok(false);
                }
                self.conn
                    .execute(
                        "UPDATE project_identities
                         SET project = ?1, manual = ?2, updated_at = ?3
                         WHERE repo_identity = ?4",
                        params![clean_project, if manual { 1i64 } else { 0i64 }, ts, norm_id],
                    )
                    .map_err(|e| format!("更新项目仓库指纹失败: {e}"))?;
                Ok(true)
            }
        }
    }

    pub fn record_git_identity_for_path(&self, project: &str, path: &str, manual: bool) {
        let clean_project = project.trim();
        if clean_project.is_empty()
            || clean_project == "通用"
            || rsi::is_ephemeral_or_bogus_project_name(clean_project)
        {
            return;
        }
        let norm = normalize_dir_path(path);
        if norm.is_empty() || is_system_non_project_path(&norm) {
            return;
        }
        let Some(git_root) = find_git_root(Path::new(&norm)) else {
            return;
        };
        let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
        if is_system_non_project_path(&git_root_str) {
            return;
        }
        let Some(identity) = read_git_remote_identity(&git_root) else {
            return;
        };
        let _ = self.upsert_project_identity(&identity, clean_project, manual, None);
    }

    pub fn apply_synced_project_identities(
        &self,
        items: &[SyncProjectIdentity],
        allowed_projects: Option<&[String]>,
    ) -> Result<usize, String> {
        let mut applied = 0usize;
        for item in items {
            let proj = item.project.trim();
            if let Some(allowed) = allowed_projects {
                if !allowed.iter().any(|p| p == proj) {
                    continue;
                }
            }
            if self.upsert_project_identity(
                &item.repo_identity,
                proj,
                item.manual,
                Some(&item.updated_at),
            )? {
                applied += 1;
            }
        }
        Ok(applied)
    }

    fn build_project_rule_group(&self, project: &str) -> Result<ProjectRuleGroup, String> {
        let records = self.list_project_mapping_records()?;
        let identities: Vec<String> = self
            .list_project_identities()?
            .into_iter()
            .filter(|id| id.project == project)
            .map(|id| id.repo_identity)
            .collect();
        let note_counts = self.count_by_project("notes")?;
        let clue_counts = self.count_by_project("clues")?;
        let mut paths = Vec::new();
        for rec in records {
            if rec.project == project {
                let p = Path::new(&rec.dir_path);
                let exists = p.exists();
                let is_git = if exists {
                    is_git_repo_dir(p)
                } else {
                    rec.is_git
                };
                paths.push(ProjectBoundPath {
                    id: rec.id,
                    dir_path: rec.dir_path,
                    is_git,
                    exists,
                    created_at: rec.created_at,
                });
            }
        }
        Ok(ProjectRuleGroup {
            project: project.to_string(),
            paths,
            identities,
            note_count: note_counts.get(project).copied().unwrap_or(0),
            clue_count: clue_counts.get(project).copied().unwrap_or(0),
        })
    }

    pub fn list_project_mappings(&self) -> Result<Vec<ProjectRuleGroup>, String> {
        let records = self.list_project_mapping_records()?;
        let identity_records = self.list_project_identities()?;
        let note_counts = self.count_by_project("notes")?;
        let clue_counts = self.count_by_project("clues")?;

        let mut grouped: BTreeMap<String, Vec<ProjectBoundPath>> = BTreeMap::new();
        let mut identities_by_project: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for rec in records {
            let p = Path::new(&rec.dir_path);
            let exists = p.exists();
            let is_git = if exists {
                is_git_repo_dir(p)
            } else {
                rec.is_git
            };
            grouped
                .entry(rec.project)
                .or_default()
                .push(ProjectBoundPath {
                    id: rec.id,
                    dir_path: rec.dir_path,
                    is_git,
                    exists,
                    created_at: rec.created_at,
                });
        }
        for id in identity_records {
            grouped.entry(id.project.clone()).or_default();
            identities_by_project
                .entry(id.project)
                .or_default()
                .push(id.repo_identity);
        }

        let mut groups: Vec<ProjectRuleGroup> = grouped
            .into_iter()
            .map(|(project, paths)| {
                let identities = identities_by_project.remove(&project).unwrap_or_default();
                ProjectRuleGroup {
                    note_count: note_counts.get(&project).copied().unwrap_or(0),
                    clue_count: clue_counts.get(&project).copied().unwrap_or(0),
                    project,
                    paths,
                    identities,
                }
            })
            .collect();

        groups.sort_by(|a, b| {
            b.note_count
                .cmp(&a.note_count)
                .then_with(|| b.paths.len().cmp(&a.paths.len()))
                .then_with(|| b.identities.len().cmp(&a.identities.len()))
                .then_with(|| a.project.cmp(&b.project))
        });

        Ok(groups)
    }

    pub fn add_project_path(
        &self,
        project: &str,
        dir_path: &str,
    ) -> Result<ProjectRuleGroup, String> {
        let clean_project = project.trim();
        if clean_project.is_empty() {
            return Err("项目名称不能为空".to_string());
        }
        let norm_path = normalize_dir_path(dir_path);
        if norm_path.is_empty() {
            return Err("绑定目录路径不能为空".to_string());
        }

        let cmp_target = normalize_path_for_compare(&norm_path);
        let is_git = if is_git_repo_dir(Path::new(&norm_path)) {
            1
        } else {
            0
        };
        let now = now_str();

        // Case-insensitive duplicate check on Windows so `e:/foo` and `E:/foo` stay unified
        let existing_records = self.list_project_mapping_records()?;
        if let Some(existing) = existing_records
            .iter()
            .find(|r| normalize_path_for_compare(&r.dir_path) == cmp_target)
        {
            self.conn
                .execute(
                    "UPDATE project_mappings
                     SET project = ?1, dir_path = ?2, is_git = ?3
                     WHERE id = ?4",
                    params![clean_project, norm_path, is_git, existing.id],
                )
                .map_err(|e| format!("更新项目路径绑定失败: {e}"))?;
        } else {
            self.conn
                .execute(
                    "INSERT INTO project_mappings (project, dir_path, is_git, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![clean_project, norm_path, is_git, now],
                )
                .map_err(|e| format!("保存项目路径绑定失败: {e}"))?;
        }

        // Record canonical Git remote fingerprint so other devices recognize this project even under a different folder name
        self.record_git_identity_for_path(clean_project, &norm_path, true);

        self.maybe_auto_sync_skills();
        self.build_project_rule_group(clean_project)
    }

    pub fn remove_project_path(&self, id: i64) -> Result<(), String> {
        let affected = self
            .conn
            .execute("DELETE FROM project_mappings WHERE id = ?1", params![id])
            .map_err(|e| format!("删除项目路径绑定失败: {e}"))?;
        if affected == 0 {
            return Err(format!("未找到对应项目路径绑定: {id}"));
        }
        self.maybe_auto_sync_skills();
        Ok(())
    }

    pub fn rename_project(&self, old_project: &str, new_project: &str) -> Result<(), String> {
        let old_clean = old_project.trim();
        let new_clean = new_project.trim();
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err("原项目名称和新项目名称均不能为空".to_string());
        }
        if old_clean == new_clean {
            return Ok(());
        }

        let now = now_str();
        // 1. Update project_mappings & project_identities
        self.conn
            .execute(
                "UPDATE project_mappings SET project = ?1 WHERE project = ?2",
                params![new_clean, old_clean],
            )
            .map_err(|e| format!("更新项目路径映射名称失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE project_identities SET project = ?1, manual = 1, updated_at = ?2 WHERE project = ?3",
                params![new_clean, now, old_clean],
            )
            .map_err(|e| format!("更新项目仓库指纹名称失败: {e}"))?;

        // 2. Move all notes (personal & team) on disk, update DB & rebuild FTS
        let notes_to_move: Vec<(String, String, String, String, String, String)> = {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, scope, slug, title, content, file_path
                     FROM notes
                     WHERE project = ?1",
                )
                .map_err(|e| format!("查询待重命名笔记失败: {e}"))?;
            let rows = stmt
                .query_map(params![old_clean], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })
                .map_err(|e| format!("映射待重命名笔记失败: {e}"))?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item.map_err(|e| format!("读取待重命名笔记失败: {e}"))?);
            }
            out
        };

        let mut old_dirs_to_cleanup: Vec<PathBuf> = Vec::new();
        for (note_id, scope, slug, title, content, old_file_path) in notes_to_move {
            let base_slug = if slug.trim().is_empty() {
                slugify(&title)
            } else {
                slug.clone()
            };
            let old_slug = if slug.trim().is_empty() {
                base_slug.clone()
            } else {
                slug
            };
            let old_disk_path = PathBuf::from(&old_file_path);
            if let Some(parent) = old_disk_path.parent() {
                old_dirs_to_cleanup.push(parent.to_path_buf());
            }

            let mut target_slug = base_slug.clone();
            let mut suffix = 2;
            let mut target_disk_path = self.note_disk_path(&scope, new_clean, &target_slug);

            loop {
                let slug_conflict = self
                    .conn
                    .query_row(
                        "SELECT 1 FROM notes WHERE scope = ?1 AND project = ?2 AND slug = ?3 AND id != ?4",
                        params![scope, new_clean, target_slug, note_id],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|e| format!("校验重命名后笔记重名失败: {e}"))?
                    .is_some();

                let file_conflict = target_disk_path.exists() && target_disk_path != old_disk_path;
                if !slug_conflict && !file_conflict {
                    break;
                }
                target_slug = format!("{base_slug}-{suffix}");
                target_disk_path = self.note_disk_path(&scope, new_clean, &target_slug);
                suffix += 1;
            }

            if target_disk_path != old_disk_path {
                if let Some(parent) = target_disk_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建重命名目标目录失败: {e}"))?;
                }
                if old_disk_path.exists() {
                    if fs::rename(&old_disk_path, &target_disk_path).is_err() {
                        self.write_note_file(&target_disk_path, &content)?;
                        let _ = fs::remove_file(&old_disk_path);
                    }
                } else {
                    self.write_note_file(&target_disk_path, &content)?;
                }
            }

            let new_path_str = target_disk_path.to_string_lossy().to_string();
            self.conn
                .execute(
                    "UPDATE notes SET project = ?1, slug = ?2, file_path = ?3 WHERE id = ?4",
                    params![new_clean, target_slug, new_path_str, note_id],
                )
                .map_err(|e| format!("更新笔记项目名失败: {e}"))?;

            self.upsert_fts(&note_id, &scope, new_clean, &title, &content)?;
            if scope == "personal" {
                self.record_personal_note_tombstone(
                    old_clean,
                    &old_slug,
                    &content_hash(&content),
                    &now,
                )?;
                self.clear_personal_note_tombstone(new_clean, &target_slug)?;
            }
        }

        // Best-effort remove now-empty old project folders
        for dir in old_dirs_to_cleanup {
            let _ = fs::remove_dir(&dir);
        }

        // 3. Update proposals, clues, and team_inbox
        self.conn
            .execute(
                "UPDATE proposals SET project = ?1 WHERE project = ?2",
                params![new_clean, old_clean],
            )
            .map_err(|e| format!("更新提案项目名失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE clues SET project = ?1 WHERE project = ?2",
                params![new_clean, old_clean],
            )
            .map_err(|e| format!("更新线索项目名失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE team_inbox SET project = ?1 WHERE project = ?2",
                params![new_clean, old_clean],
            )
            .map_err(|e| format!("更新项目共享发布队列项目名失败: {e}"))?;

        // 4. Keep project_spaces and trusted_peers.shared_projects_json in sync
        if let Some((mode, role)) = self.get_project_space_record(old_clean)? {
            let _ = self.conn.execute(
                "DELETE FROM project_spaces WHERE project = ?1",
                params![old_clean],
            );
            let _ = self.ensure_project_space_if_missing(new_clean, &mode, &role);
        }
        let peers = self.list_trusted_peers()?;
        for peer in peers {
            if peer.shared_projects.iter().any(|p| p == old_clean) {
                let renamed: Vec<String> = dedup_non_empty_strings(
                    &peer
                        .shared_projects
                        .iter()
                        .map(|p| {
                            if p == old_clean {
                                new_clean.to_string()
                            } else {
                                p.clone()
                            }
                        })
                        .collect::<Vec<_>>(),
                );
                let _ = self.update_peer_shared_projects(&peer.endpoint_id, &renamed);
            }
        }

        self.maybe_auto_sync_skills();
        Ok(())
    }

    pub fn resolve_project_with_optional_path(
        &self,
        explicit_project: Option<&str>,
        project_path: Option<&str>,
        anchors: &[String],
    ) -> String {
        let explicit_clean = explicit_project
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

        let mut candidates = extract_existing_anchor_paths(anchors, project_path);
        if let Some(pp) = project_path.map(normalize_dir_path).filter(|s| !s.is_empty()) {
            let cmp = normalize_path_for_compare(&pp);
            if !candidates
                .iter()
                .any(|c| normalize_path_for_compare(c) == cmp)
            {
                candidates.push(pp);
            }
        }

        let mappings = self.list_project_mapping_records().unwrap_or_default();
        let identities = self.list_project_identities().unwrap_or_default();

        if candidates.is_empty() {
            return explicit_clean
                .map(|p| canonicalize_project_alias(&p, &mappings, &identities))
                .unwrap_or_default();
        }

        // If any candidate (or its resolved Git main repo) explicitly matches a user-configured mapping,
        // or a synced cross-machine Git remote identity, always align to that canonical project name.
        for cand in &candidates {
            if let Some(mapped) = match_longest_mapping(&mappings, cand) {
                return canonicalize_project_alias(&mapped, &mappings, &identities);
            }
        }
        for cand in &candidates {
            if let Some(git_root) = find_git_root(Path::new(cand)) {
                let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                if let Some(mapped) = match_longest_mapping(&mappings, &git_root_str) {
                    return canonicalize_project_alias(&mapped, &mappings, &identities);
                }
                if let Some(by_remote) = match_git_remote_identity(&identities, &git_root) {
                    return canonicalize_project_alias(&by_remote, &mappings, &identities);
                }
            }
        }
        for cand in &candidates {
            if let Some((inferred_main_repo, _)) = extract_worktree_main_repo_and_name(cand) {
                if let Some(mapped) = match_longest_mapping(&mappings, &inferred_main_repo) {
                    return canonicalize_project_alias(&mapped, &mappings, &identities);
                }
                let main_path = Path::new(&inferred_main_repo);
                if main_path.exists() {
                    if let Some(git_root) = find_git_root(main_path) {
                        let git_root_str = normalize_dir_path(&git_root.to_string_lossy());
                        if let Some(mapped) = match_longest_mapping(&mappings, &git_root_str) {
                            return canonicalize_project_alias(&mapped, &mappings, &identities);
                        }
                        if let Some(by_remote) = match_git_remote_identity(&identities, &git_root) {
                            return canonicalize_project_alias(&by_remote, &mappings, &identities);
                        }
                    }
                }
            }
        }

        // Otherwise respect explicit project (canonicalized against aliases); fall back to full 3-tier resolution when empty.
        if let Some(proj) = explicit_clean {
            return canonicalize_project_alias(&proj, &mappings, &identities);
        }
        resolve_project_for_paths_with_identities(&mappings, &identities, &candidates)
    }

    fn infer_default_scan_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        fn push_root(roots: &mut Vec<PathBuf>, seen: &mut HashSet<String>, p: PathBuf) {
            if p.is_dir() {
                let norm = normalize_dir_path(&p.to_string_lossy());
                let cmp = normalize_path_for_compare(&norm);
                if !cmp.is_empty() && seen.insert(cmp) {
                    roots.push(p);
                }
            }
        }

        // 1. Parent directories of already-mapped paths
        if let Ok(records) = self.list_project_mapping_records() {
            for rec in records {
                let p = PathBuf::from(&rec.dir_path);
                if let Some(parent) = p.parent() {
                    if parent.parent().is_some() {
                        push_root(&mut roots, &mut seen, parent.to_path_buf());
                    }
                }
            }
        }

        // 2. Parent directories inferred from collected clues
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT DISTINCT project_path FROM clues
             WHERE project_path IS NOT NULL AND TRIM(project_path) != ''
             LIMIT 30",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                for row in rows.flatten() {
                    let p = PathBuf::from(normalize_dir_path(&row));
                    if is_git_repo_dir(&p) {
                        if let Some(parent) = p.parent() {
                            if parent.parent().is_some() {
                                push_root(&mut roots, &mut seen, parent.to_path_buf());
                            }
                        }
                    } else if p.is_dir() {
                        push_root(&mut roots, &mut seen, p);
                    }
                }
            }
        }

        // 3. Common developer workspace roots under home directory (fallback if nothing inferred yet)
        if roots.is_empty() {
            if let Ok(cwd) = std::env::current_dir() {
                if let Some(parent) = cwd.parent() {
                    push_root(&mut roots, &mut seen, parent.to_path_buf());
                } else {
                    push_root(&mut roots, &mut seen, cwd);
                }
            }
            if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
                let home_path = PathBuf::from(home);
                for sub in ["workspace", "workspaces", "projects", "code", "dev", "repos"] {
                    push_root(&mut roots, &mut seen, home_path.join(sub));
                }
            }
        }

        roots
    }

    pub fn discover_git_repos(
        &self,
        root_dir: Option<&str>,
        max_depth: usize,
    ) -> Result<Vec<DiscoveredRepo>, String> {
        let depth_limit = if max_depth == 0 { 3 } else { max_depth.min(6) };
        let mappings = self.list_project_mapping_records().unwrap_or_default();
        let identities = self.list_project_identities().unwrap_or_default();

        let scan_roots: Vec<PathBuf> = match root_dir.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let norm = normalize_dir_path(raw);
                let p = PathBuf::from(&norm);
                if !p.exists() {
                    return Err(format!("扫描目录不存在: {norm}"));
                }
                if !p.is_dir() {
                    return Err(format!("目标路径不是目录: {norm}"));
                }
                vec![p]
            }
            None => self.infer_default_scan_roots(),
        };

        let mut results: Vec<DiscoveredRepo> = Vec::new();
        let mut seen_repos: HashSet<String> = HashSet::new();
        const MAX_DISCOVERED: usize = 200;

        fn walk_dir(
            dir: &Path,
            depth: usize,
            max_depth: usize,
            mappings: &[ProjectMappingRecord],
            identities: &[SyncProjectIdentity],
            results: &mut Vec<DiscoveredRepo>,
            seen_repos: &mut HashSet<String>,
        ) {
            if results.len() >= MAX_DISCOVERED {
                return;
            }
            if is_git_repo_dir(dir) {
                let norm = normalize_dir_path(&dir.to_string_lossy());
                let cmp = normalize_path_for_compare(&norm);
                let canon_cmp = fs::canonicalize(dir)
                    .ok()
                    .map(|p| normalize_path_for_compare(&p.to_string_lossy()))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| cmp.clone());
                if !canon_cmp.is_empty() && seen_repos.insert(canon_cmp) {
                    let repo_name = dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&norm)
                        .to_string();
                    let remote_identity = read_git_remote_identity(dir);
                    let direct_mapped = match_longest_mapping(mappings, &norm);
                    let (mapped_project, matched_by_remote) = if direct_mapped.is_some() {
                        (direct_mapped, false)
                    } else if let Some(ref rid) = remote_identity {
                        if let Some(found) = identities
                            .iter()
                            .find(|id| id.repo_identity.eq_ignore_ascii_case(rid))
                        {
                            (Some(found.project.clone()), true)
                        } else {
                            (None, false)
                        }
                    } else {
                        (None, false)
                    };
                    results.push(DiscoveredRepo {
                        dir_path: norm,
                        repo_name,
                        mapped_project,
                        remote_identity,
                        matched_by_remote,
                    });
                }
                // Stop descending once a git repo root is found
                return;
            }
            if depth >= max_depth {
                return;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                if results.len() >= MAX_DISCOVERED {
                    break;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_ascii_lowercase();
                if lower.starts_with('.') || DISCOVER_SKIP_DIRS.contains(&lower.as_str()) {
                    continue;
                }
                walk_dir(
                    &entry.path(),
                    depth + 1,
                    max_depth,
                    mappings,
                    identities,
                    results,
                    seen_repos,
                );
            }
        }

        for root in scan_roots {
            walk_dir(
                &root,
                0,
                depth_limit,
                &mappings,
                &identities,
                &mut results,
                &mut seen_repos,
            );
        }

        results.sort_by(|a, b| {
            a.repo_name
                .to_ascii_lowercase()
                .cmp(&b.repo_name.to_ascii_lowercase())
                .then_with(|| a.dir_path.cmp(&b.dir_path))
        });

        Ok(results)
    }

    // ==================== Bootstrap Pack & Skill Sync ====================

    fn resolve_project_for_bootstrap(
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
        let habits: Vec<String> = self
            .list_habits()?
            .into_iter()
            .map(|h| h.rule_text)
            .collect();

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
            habits,
            all_projects,
            detected_tech_tags,
            global_injected_count,
        })
    }

    fn collect_probe_dirs(&self, resolved_project: &str, project_path: Option<&str>) -> Vec<String> {
        let mut probe_dirs: Vec<String> = Vec::new();
        if let Some(pp) = project_path.map(str::trim).filter(|s| !s.is_empty()) {
            let p = Path::new(pp);
            if p.is_dir() {
                probe_dirs.push(pp.to_string());
                if let Some(git_root) = find_git_root(p) {
                    let gr = normalize_dir_path(&git_root.to_string_lossy());
                    if !gr.is_empty() && !probe_dirs.iter().any(|d| d == &gr) {
                        probe_dirs.push(gr);
                    }
                }
            } else if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
                probe_dirs.push(parent.to_string_lossy().to_string());
            }
        }
        if !resolved_project.is_empty() {
            if let Ok(mappings) = self.list_project_mapping_records() {
                for m in mappings {
                    if m.project == resolved_project && Path::new(&m.dir_path).is_dir() {
                        if !probe_dirs.iter().any(|d| d == &m.dir_path) {
                            probe_dirs.push(m.dir_path);
                        }
                    }
                }
            }
        }
        probe_dirs
    }

    pub fn resolve_project_for_cwd(&self, project_path: Option<&str>) -> String {
        let all_projects = self.list_projects().unwrap_or_default();
        let (resolved_project, _) =
            self.resolve_project_for_bootstrap(None, project_path, &all_projects);
        resolved_project
    }

    pub fn recall_memories(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
    ) -> Result<RecallResult, String> {
        self.recall_memories_with_isolation(
            query,
            project,
            project_path,
            scope,
            limit,
            track_hits,
            false,
        )
    }

    /// 供自动 Hook 调用的严格项目隔离召回：当解析出明确业务项目（非空且非「通用」）时，
    /// 仅允许召回当前项目与「通用」笔记，防止跨项目笔记串台并虚增 hit_count。
    pub fn recall_memories_isolated(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
    ) -> Result<RecallResult, String> {
        self.recall_memories_with_isolation(
            query,
            project,
            project_path,
            scope,
            limit,
            track_hits,
            true,
        )
    }

    fn recall_memories_with_isolation(
        &self,
        query: &str,
        project: Option<&str>,
        project_path: Option<&str>,
        scope: Option<&str>,
        limit: usize,
        track_hits: bool,
        isolate_project: bool,
    ) -> Result<RecallResult, String> {
        let q_trimmed = query.trim();
        let all_projects = self.list_projects().unwrap_or_default();
        let (resolved_project, _) =
            self.resolve_project_for_bootstrap(project, project_path, &all_projects);
        let limit = limit.clamp(1, 20);

        let tokens = extract_recall_tokens(q_trimmed);
        let Some(fts_expr) = build_fts_recall_query(&tokens) else {
            return Ok(RecallResult {
                query: q_trimmed.to_string(),
                resolved_project,
                items: Vec::new(),
                matched_habits: Vec::new(),
            });
        };

        let has_project_scope = isolate_project
            || project.map(str::trim).filter(|s| !s.is_empty()).is_some()
            || project_path.map(str::trim).filter(|s| !s.is_empty()).is_some();
        let filter_project =
            has_project_scope && !resolved_project.is_empty() && resolved_project != "通用";
        let detected_tech_tags = if filter_project {
            let probe_dirs = self.collect_probe_dirs(&resolved_project, project_path);
            rsi::detect_repo_tech_tags(&probe_dirs)
        } else {
            Vec::new()
        };
        let total_notes: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
            .unwrap_or(0);

        let scope_filter = scope.filter(|s| !s.is_empty() && *s != "all");
        let fetch_limit = (limit * 8).clamp(24, 60) as i64;

        let mut sql = String::from(
            "SELECT n.id, n.scope, n.project, n.title, n.content, n.file_path, n.updated_at, n.trigger_hint, n.pinned,
                    bm25(notes_fts, 0.0, 0.0, 1.5, 6.0, 4.0, 1.0) AS rank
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
        if filter_project {
            sql.push_str(&format!(
                " AND (LOWER(n.project) = LOWER(?{idx}) OR n.project = '通用')"
            ));
            param_values.push(resolved_project.clone());
            idx += 1;
        }
        sql.push_str(&format!(
            " ORDER BY rank ASC, n.pinned DESC, n.updated_at DESC LIMIT ?{idx}"
        ));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("准备动态召回查询失败: {e}"))?;

        let mut params_refs: Vec<&dyn rusqlite::ToSql> = param_values
            .iter()
            .map(|v| v as &dyn rusqlite::ToSql)
            .collect();
        params_refs.push(&fetch_limit);

        let rows = stmt
            .query_map(params_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)? != 0,
                    row.get::<_, f64>(9).unwrap_or(0.0),
                ))
            })
            .map_err(|e| format!("执行动态召回查询失败: {e}"))?;

        let mut scored: Vec<RecallMemoryItem> = Vec::new();
        for row in rows {
            let (id, item_scope, item_project, title, db_content, file_path, updated_at, raw_hint, pinned, bm25_raw) =
                row.map_err(|e| format!("读取动态召回结果失败: {e}"))?;
            let content = fs::read_to_string(&file_path).unwrap_or(db_content);
            let trigger_hint = effective_trigger_hint(&raw_hint, &title, &content);

            if filter_project
                && item_project == "通用"
                && !rsi::note_matches_tech_tags(&title, &trigger_hint, &content, &detected_tech_tags)
            {
                continue;
            }

            let title_hay = format!("{} {}", title, trigger_hint).to_ascii_lowercase();
            let full_hay = format!(
                "{} {} {}",
                title_hay,
                item_project.to_ascii_lowercase(),
                content.to_ascii_lowercase()
            );

            let mut matched_tokens = 0usize;
            let mut title_hits = 0usize;
            let mut matched_ascii = 0usize;
            for tok in &tokens {
                if full_hay.contains(&tok.raw) {
                    matched_tokens += 1;
                    if tok.is_ascii {
                        matched_ascii += 1;
                    }
                    if title_hay.contains(&tok.raw) {
                        title_hits += 1;
                    }
                }
            }
            if matched_tokens == 0 {
                continue;
            }

            let bm25_pos = (-bm25_raw).max(0.0);
            if title_hits == 0 && matched_ascii == 0 && !(matched_tokens >= 3 && bm25_pos >= 5.0) {
                continue;
            }

            let effective_bm25_pos = if total_notes <= 2 && bm25_pos < 0.05 {
                // SQLite FTS5 IDF degenerates to 1e-6 when corpus size N <= 2
                (title_hits as f64) * 3.0 + (matched_ascii as f64) * 2.5 + (matched_tokens as f64)
            } else {
                bm25_pos
            };
            let bm25_norm = effective_bm25_pos / (effective_bm25_pos + 5.0);
            let denom = (tokens.len().min(6) as f64).max(1.0);
            let coverage = ((matched_tokens as f64) / denom).min(1.0);
            let score = (0.75 * bm25_norm + 0.25 * coverage).clamp(0.0, 1.0);
            if score < 0.28 {
                continue;
            }

            scored.push(RecallMemoryItem {
                id,
                kind: "note".to_string(),
                title,
                project: item_project,
                scope: item_scope,
                trigger_hint,
                digest: build_pinned_digest(&content, 280),
                score: (score * 1000.0).round() / 1000.0,
                pinned,
                updated_at,
            });
        }

        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.pinned.cmp(&a.pinned))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        scored.truncate(limit);

        if track_hits && !scored.is_empty() {
            let now = now_str();
            for item in &scored {
                let _ = self.conn.execute(
                    "UPDATE notes SET hit_count = hit_count + 1, last_hit_at = ?2 WHERE id = ?1",
                    params![item.id, now],
                );
            }
        }

        // Match user habits that overlap with salient query tokens
        let mut matched_habits = Vec::new();
        if let Ok(habits) = self.list_habits() {
            for h in habits {
                let hay = h.rule_text.to_ascii_lowercase();
                let mut ascii_hits = 0usize;
                let mut cjk_hits = 0usize;
                for tok in &tokens {
                    if hay.contains(&tok.raw) {
                        if tok.is_ascii {
                            ascii_hits += 1;
                        } else {
                            cjk_hits += 1;
                        }
                    }
                }
                if ascii_hits >= 1 || cjk_hits >= 2 || (tokens.len() == 1 && cjk_hits >= 1) {
                    matched_habits.push(h.rule_text);
                    if matched_habits.len() >= 3 {
                        break;
                    }
                }
            }
        }

        Ok(RecallResult {
            query: q_trimmed.to_string(),
            resolved_project,
            items: scored,
            matched_habits,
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
        let items = sync_skills_to_dir(&skills_dir, &inputs, &now)?;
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

    fn maybe_auto_sync_skills(&self) {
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

    /// Export all local personal notes (with revision hash chains) and personal habits.
    /// Deliberately excludes `project_mappings`, `clues`, and `team` notes.
    pub fn export_personal_sync_snapshot(&self) -> Result<PersonalSyncSnapshot, String> {
        let cfg = self.get_p2p_config()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project, slug, title, content, file_path, trigger_hint, pinned, version, updated_at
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
                ))
            })
            .map_err(|e| format!("映射个人同步笔记失败: {e}"))?;

        let mut notes = Vec::new();
        for row in raw_notes {
            let (id, project, slug, title, db_content, file_path, trigger_hint, pinned, version, updated_at) =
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
            });
        }

        let habits = self
            .list_habits()?
            .into_iter()
            .map(|h| PersonalSyncHabit {
                rule_text: h.rule_text,
                source_reason: h.source_reason,
                created_at: h.created_at,
            })
            .collect();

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
            habits,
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

        // 1. Merge personal habits (idempotent by UNIQUE rule_text)
        for habit in &snapshot.habits {
            let rule = habit.rule_text.trim();
            if rule.is_empty() {
                continue;
            }
            let reason = if habit.source_reason.trim().is_empty() {
                format!("同步自设备「{peer_label}」")
            } else {
                habit.source_reason.trim().to_string()
            };
            let created = if habit.created_at.trim().is_empty() {
                now.as_str()
            } else {
                habit.created_at.trim()
            };
            let inserted = self
                .conn
                .execute(
                    "INSERT OR IGNORE INTO habits (rule_text, source_reason, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![rule, reason, created],
                )
                .map_err(|e| format!("合并整理习惯失败: {e}"))?;
            if inserted > 0 {
                report.added_habits += 1;
            }
        }

        // 2. Load existing local personal notes keyed by (project, slug)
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
            revision_hashes: HashSet<String>,
        }

        let mut local_map: HashMap<(String, String), LocalPersonalRow> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, project, slug, title, content, file_path, trigger_hint, pinned, version, updated_at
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
                    ))
                })
                .map_err(|e| format!("映射本机个人笔记失败: {e}"))?;

            for row in rows {
                let (id, project, slug, title, db_content, file_path, trigger_hint, pinned, version, updated_at) =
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

                    self.conn
                        .execute(
                            "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned)
                             VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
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
                                pinned_int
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
                    if local.content_hash == remote_hash {
                        // Content identical -> idempotent skip (only propagate pin/trigger if remote is newer or fills empty hint)
                        let mut meta_changed = false;
                        let mut new_hint = local.trigger_hint.clone();
                        let mut new_pinned = local.pinned;
                        let mut new_title = local.title.clone();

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

                        if meta_changed {
                            self.conn
                                .execute(
                                    "UPDATE notes SET title = ?1, trigger_hint = ?2, pinned = ?3 WHERE id = ?4",
                                    params![
                                        new_title,
                                        new_hint,
                                        if new_pinned { 1i64 } else { 0i64 },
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
                                 SET title = ?1, content = ?2, trigger_hint = ?3, pinned = ?4, version = ?5, updated_at = ?6
                                 WHERE id = ?7",
                                params![
                                    remote_title,
                                    remote.content,
                                    merged_hint,
                                    if remote.pinned { 1i64 } else { 0i64 },
                                    next_version,
                                    now,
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
                "SELECT id, project, slug, title, content, file_path, trigger_hint, version, updated_at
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
                ))
            })
            .map_err(|e| format!("映射项目共享笔记失败: {e}"))?;

        let mut list = Vec::new();
        for row in rows {
            let (id, project, slug, title, db_content, file_path, trigger_hint, version, updated_at) =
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

            let existing: Option<(String, String, String, String, String, u32, String)> = self
                .conn
                .query_row(
                    "SELECT id, title, content, file_path, trigger_hint, version, updated_at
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
                            "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at, trigger_hint, pinned)
                             VALUES (?1, 'team', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
                            params![
                                team_note_id,
                                project,
                                slug,
                                title,
                                remote.content,
                                path_str,
                                ver,
                                updated_at,
                                clean_hint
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
                Some((id, local_title, db_content, file_path, local_hint, local_ver, local_updated_at)) => {
                    let local_content = fs::read_to_string(&file_path).unwrap_or(db_content);
                    let local_hash = content_hash(&local_content);
                    if local_hash == remote_hash
                        && local_title == title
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
                             SET title = ?1, content = ?2, trigger_hint = ?3, version = ?4, updated_at = ?5
                             WHERE id = ?6",
                            params![title, remote.content, merged_hint, next_ver, updated_at, id],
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
            auto.quality_engine_id = clean.to_string();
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

fn default_device_name() -> String {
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

fn dedup_non_empty_strings(items: &[String]) -> Vec<String> {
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

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_hex_32(hex_str: &str) -> Result<[u8; 32], String> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 64 {
        return Err("节点私钥十六进制长度无效".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = (bytes[i * 2] as char)
            .to_digit(16)
            .ok_or_else(|| "节点私钥包含无效十六进制字符".to_string())?;
        let lo = (bytes[i * 2 + 1] as char)
            .to_digit(16)
            .ok_or_else(|| "节点私钥包含无效十六进制字符".to_string())?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

/// Deterministic SHA-256 content digest over LF-normalized text.
pub fn content_hash(content: &str) -> String {
    let normalized = content.replace("\r\n", "\n");
    sha256_hex(&normalized)
}

fn sha256_hex(input: &str) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let data = input.as_bytes();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut digest = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    encode_hex(&digest)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "sevo-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self { path: dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn test_init_creates_clean_empty_store() {
        let tmp = TempDirGuard::new("init-clean");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        assert!(tmp.path.join("sevo.db").exists());
        assert!(tmp.path.join("personal").is_dir());
        assert!(tmp.path.join("team").is_dir());

        let overview = store.get_overview().expect("overview");
        assert_eq!(overview.pending_count, 0);
        assert_eq!(overview.personal_note_count, 0);
        assert_eq!(overview.team_note_count, 0);
        assert_eq!(overview.habit_count, 0);
        assert_eq!(overview.last_synced_at.len(), 5);
        assert_eq!(overview.last_synced_at.as_bytes()[2], b':');
        assert_eq!(store.get_setting("team_version", "0").unwrap(), "0");
        assert!(store.list_proposals().unwrap().is_empty());
        assert!(store.list_habits().unwrap().is_empty());
        assert!(store.search_notes(None, None, None).unwrap().is_empty());
        assert!(store.get_team_state().unwrap().inbox.is_empty());
    }

    #[test]
    fn test_seed_demo_data_writes_markdown_files_and_db() {
        let tmp = TempDirGuard::new("init");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        assert!(tmp.path.join("sevo.db").exists());
        assert!(tmp
            .path
            .join("personal/桌面客户端/client-identity.md")
            .exists());
        assert!(tmp
            .path
            .join("personal/云端控制台/elk-domains.md")
            .exists());
        assert!(tmp
            .path
            .join("team/桌面客户端/ws-error-codes.md")
            .exists());

        let overview = store.get_overview().expect("overview");
        assert_eq!(overview.pending_count, 3);
        assert_eq!(overview.personal_note_count, 4);
        assert_eq!(overview.team_note_count, 2);
        assert_eq!(overview.last_synced_at.len(), 5);
        assert_eq!(overview.last_synced_at.as_bytes()[2], b':');
        assert_eq!(store.get_setting("team_version", "0").unwrap(), "14");
    }

    #[test]
    fn test_fts5_search_chinese_and_english() {
        let tmp = TempDirGuard::new("fts5");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let zh_hits = store
            .search_notes(Some("上报"), Some("personal"), None)
            .expect("search zh");
        assert!(!zh_hits.is_empty());
        assert_eq!(zh_hits[0].id, "personal-desktop-client-client-identity");

        let en_hits = store
            .search_notes(Some("ws_heartbeat_timeout"), None, None)
            .expect("search en");
        assert_eq!(en_hits.len(), 1);
        assert_eq!(en_hits[0].id, "personal-desktop-client-reconnect-guide");

        let team_hits = store
            .search_notes(Some("抢占"), Some("team"), Some("桌面客户端"))
            .expect("search team");
        assert_eq!(team_hits.len(), 1);
        assert_eq!(team_hits[0].id, "team-desktop-client-ws-error-codes");
    }

    #[test]
    fn test_self_check_clean_passes() {
        let tmp = TempDirGuard::new("selfcheck");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let clean = store
            .run_self_check("prop-client-identity")
            .expect("clean self check");
        assert!(clean.all_passed, "expected clean check to pass: {:?}", clean.items);
        assert_eq!(clean.items.len(), 2);

        // 端隔离硬编码检查已移除：跨平台标记不再被自检拦截
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "移动端 App".to_string(),
                kind: "新增".to_string(),
                title: "移动端同步排查".to_string(),
                scene: "排查移动端同步失败".to_string(),
                note_id: None,
                target_slug: Some("mobile-sync-check".to_string()),
                before_text: None,
                after_text: "- 先检查 HKEY_LOCAL_MACHINE 注册表与 DesktopClient.exe 进程".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("platform markers no longer blocked");
        assert_eq!(submitted.proposal.status, "pending");
    }

    #[test]
    fn test_approve_proposal_updates_disk_revision_and_fts() {
        let tmp = TempDirGuard::new("approve");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let res = store
            .approve_proposal("prop-client-identity")
            .expect("approve");
        assert_eq!(res.proposal.status, "approved");
        assert_eq!(res.updated_note.version, 2);

        let disk_text = fs::read_to_string(&res.updated_note.file_path).expect("read disk");
        assert!(disk_text.contains("pc_client_id"));
        assert!(!disk_text.contains("统一使用 `client_id`"));

        let revs = store
            .list_revisions("personal-desktop-client-client-identity")
            .expect("revisions");
        assert_eq!(revs.len(), 2);
        assert_eq!(revs[0].version, 2);

        let hits = store
            .search_notes(Some("pc_client_id"), Some("personal"), None)
            .expect("fts after approve");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "personal-desktop-client-client-identity");
    }

    #[test]
    fn test_create_save_and_rollback_note() {
        let tmp = TempDirGuard::new("rollback");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let created = store
            .create_note("云端控制台", "打印队列卡顿排查", "# 打印队列卡顿排查\n\n- 初始版本内容\n")
            .expect("create");
        assert_eq!(created.version, 1);
        assert!(Path::new(&created.file_path).exists());

        let saved = store
            .save_note(
                &created.id,
                "打印队列卡顿排查",
                "# 打印队列卡顿排查\n\n- 第二版补充内容\n",
                Some("补充队列积压阈值"),
            )
            .expect("save");
        assert_eq!(saved.version, 2);

        let revs = store.list_revisions(&created.id).expect("revs");
        assert_eq!(revs.len(), 2);
        let v1_id = revs.last().unwrap().id;

        let rolled = store.rollback_note(&created.id, v1_id).expect("rollback");
        assert_eq!(rolled.version, 3);
        assert!(rolled.content.contains("初始版本内容"));
        let disk_text = fs::read_to_string(&rolled.file_path).unwrap();
        assert!(disk_text.contains("初始版本内容"));
    }

    #[test]
    fn test_project_spaces_review_peer_modes_and_scoped_publish() {
        let tmp = TempDirGuard::new("team");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // Configure two independent project spaces: one in review mode, one in peer mode
        let state = store
            .upsert_project_space("桌面客户端", "review", "maintainer")
            .expect("create review space");
        assert_eq!(state.spaces.len(), 1);
        assert_eq!(state.spaces[0].project, "桌面客户端");
        assert_eq!(state.spaces[0].mode, "review");
        assert_eq!(state.spaces[0].local_role, "maintainer");
        assert_eq!(state.team_note_count, 2);

        store
            .set_setting("last_synced_at", "08:00")
            .expect("seed old sync time");
        let synced = store.check_team_sync().expect("check sync");
        assert_eq!(synced.last_synced_at, now_hhmm());

        // Review mode: promote queues into inbox, scoped publish releases only that project
        let item = store
            .promote_to_team(
                "personal-desktop-client-reconnect-guide",
                Some("共享断线重连排查要点"),
            )
            .expect("promote");
        assert_eq!(item.status, "queued");

        store
            .set_setting("last_synced_at", "08:05")
            .expect("seed stale sync time before publish");
        let published = store
            .publish_team_release(Some("桌面客户端"))
            .expect("publish scoped project");
        assert_eq!(published.released_count, 1);
        assert_eq!(published.team_state.team_note_count, 3);
        assert!(published.team_state.inbox.is_empty());
        assert_eq!(published.team_state.last_synced_at, now_hhmm());
        assert!(tmp
            .path
            .join("team/桌面客户端/reconnect-guide.md")
            .exists());

        let team_notes = store
            .search_notes(Some("ws_heartbeat_timeout"), Some("team"), None)
            .expect("search published team note");
        assert_eq!(team_notes.len(), 1);

        // Peer (mutual-trust) mode: promote publishes immediately without waiting in review inbox
        store
            .upsert_project_space("副业小队", "peer", "maintainer")
            .expect("create peer space");
        let peer_src = store
            .create_note("副业小队", "部署清单", "# 部署清单\n\n- 蓝绿切换前先检查健康探针\n")
            .expect("create peer note");
        let promoted = store
            .promote_to_team(&peer_src.id, Some("平等互信直接发布"))
            .expect("peer promote");
        assert_eq!(promoted.status, "published");
        assert!(store.get_team_state().unwrap().inbox.is_empty());
        assert_eq!(
            store
                .search_notes(Some("健康探针"), Some("team"), Some("副业小队"))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_rsi_hit_telemetry_dismissal_feedback_and_health_report() {
        let tmp = TempDirGuard::new("rsi-telemetry");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 1. 命中遥测：存在的笔记累加命中，不存在的 ID 忽略
        let updated = store
            .record_note_hits(&[
                "personal-desktop-client-client-identity".to_string(),
                "note-not-exist".to_string(),
            ])
            .expect("record hits");
        assert_eq!(updated, 1);
        let detail = store
            .read_note("personal-desktop-client-client-identity")
            .expect("read note");
        assert_eq!(detail.hit_count, 1);
        assert!(!detail.last_hit_at.is_empty());

        // 2. 自动化设置：持久化 + 边界夹取
        store
            .save_automation_settings(&AutomationSettings {
                mode: "full_pipeline".to_string(),
                scan_interval_mins: 1,
                auto_sync_enabled: true,
                auto_sync_interval_mins: 999_999,
                ..AutomationSettings::default()
            })
            .expect("save automation settings");
        let loaded = store.get_automation_settings().expect("load settings");
        assert_eq!(loaded.mode, "full_pipeline");
        assert_eq!(loaded.scan_interval_mins, 5);
        assert!(loaded.auto_sync_enabled);
        assert_eq!(loaded.auto_sync_interval_mins, 24 * 60);

        // 3. 忽略反馈：忽略提案时自动沉淀偏好
        store
            .dismiss_proposal("prop-client-identity")
            .expect("dismiss proposal");
        let feedback = store.list_dismissal_feedback(10).expect("list feedback");
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0].kind, "提案·修正");
        assert_eq!(feedback[0].title, "桌面客户端与移动端上报标识分开写");

        // 4. 体检报告：基于目录曝光阈值的沉睡条目判定（替代 14 天自然日历）
        // ① 即使 updated_at 是 30+ 天前，只要 exposed_count < 25（冷门未活跃项目）绝不误报进 dormant_notes
        store
            .toggle_note_pin("personal-desktop-client-client-identity", true)
            .expect("pin note for exposure guard test");
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2020-01-01 00:00:00' WHERE id = 'personal-desktop-client-reconnect-guide'",
                [],
            )
            .expect("backdate note");
        for _ in 0..3 {
            store
                .record_note_exposures(&[
                    "personal-desktop-client-reconnect-guide".to_string(),
                    "personal-desktop-client-client-identity".to_string(),
                ])
                .expect("record partial exposures");
        }
        let unpinned_partial = store
            .read_note("personal-desktop-client-reconnect-guide")
            .expect("read partial exposed note");
        assert_eq!(unpinned_partial.exposed_count, 3);
        let pinned_after_exposure = store
            .read_note("personal-desktop-client-client-identity")
            .expect("read pinned note");
        assert_eq!(
            pinned_after_exposure.exposed_count, 0,
            "pinned notes must never accumulate exposed_count"
        );

        let report = store.get_rsi_health_report().expect("rsi report");
        assert_eq!(report.total_hits, 1);
        assert_eq!(report.dismissal_feedback_count, 1);
        assert!(
            !report
                .dormant_notes
                .iter()
                .any(|n| n.note_id == "personal-desktop-client-reconnect-guide"),
            "old note with <25 exposures must NOT be flagged dormant: {:?}",
            report.dormant_notes
        );

        // ② 当目录曝光累计达到 >= 25 次且 hit_count == 0 时精准进入 dormant_notes
        for _ in 3..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("accumulate exposures to threshold");
        }
        let report_dormant = store.get_rsi_health_report().expect("rsi dormant report");
        let dormant_item = report_dormant
            .dormant_notes
            .iter()
            .find(|n| n.note_id == "personal-desktop-client-reconnect-guide")
            .expect("0-hit note with >=25 exposures should enter dormant_notes");
        assert_eq!(dormant_item.exposed_count, DORMANT_EXPOSURE_THRESHOLD);

        // 被命中过的笔记即使曝光 >= 25 且时间很老也不应列为沉睡
        store
            .toggle_note_pin("personal-desktop-client-client-identity", false)
            .expect("unpin for hit exclusion test");
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-client-identity".to_string()])
                .expect("expose hit note");
        }
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2020-01-01 00:00:00' WHERE id = 'personal-desktop-client-client-identity'",
                [],
            )
            .expect("backdate hit note");
        let report2 = store.get_rsi_health_report().expect("rsi report 2");
        assert!(!report2
            .dormant_notes
            .iter()
            .any(|n| n.note_id == "personal-desktop-client-client-identity"));

        // ③ 修改 trigger_hint 后 exposed_count 归零并移出 dormant_notes
        let after_trigger = store
            .update_note_trigger(
                "personal-desktop-client-reconnect-guide",
                "排查 ws_heartbeat_timeout 与重连策略时查阅",
            )
            .expect("update trigger resets exposure");
        assert_eq!(after_trigger.exposed_count, 0);
        let report_after_trigger = store.get_rsi_health_report().expect("rsi report after trigger");
        assert!(!report_after_trigger
            .dormant_notes
            .iter()
            .any(|n| n.note_id == "personal-desktop-client-reconnect-guide"));

        // save_note 同样重置 exposed_count 为 0
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("re-expose note");
        }
        assert_eq!(
            store
                .read_note("personal-desktop-client-reconnect-guide")
                .unwrap()
                .exposed_count,
            DORMANT_EXPOSURE_THRESHOLD
        );
        let after_save = store
            .save_note(
                "personal-desktop-client-reconnect-guide",
                &after_trigger.title,
                &format!("{}\n- 补充：检查代理心跳保持\n", after_trigger.content.trim_end()),
                Some("测试保存重置曝光"),
            )
            .expect("save_note resets exposure");
        assert_eq!(after_save.exposed_count, 0);

        // approve_proposal（修正）同样重置 exposed_count 为 0
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("expose before approve_proposal");
        }
        let fix_sub = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "修正".to_string(),
                title: "补充重连代理心跳检查细节".to_string(),
                scene: "重连异常排查".to_string(),
                note_id: Some("personal-desktop-client-reconnect-guide".to_string()),
                target_slug: None,
                before_text: Some("- 补充：检查代理心跳保持".to_string()),
                after_text: "- 补充：检查代理心跳保持与超时重试上限".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit fix proposal");
        let approved_fix = store
            .approve_proposal(&fix_sub.proposal.id)
            .expect("approve fix proposal");
        assert_eq!(approved_fix.updated_note.exposed_count, 0);
    }

    #[test]
    fn test_submit_new_note_proposal_self_check_and_approve_creates_file_and_fts() {
        let tmp = TempDirGuard::new("mcp-new-note");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "新增".to_string(),
                title: "本地端口占用排查指南".to_string(),
                scene: "用户启动客户端提示 7340 端口冲突".to_string(),
                note_id: None,
                target_slug: Some("port-conflict-guide".to_string()),
                before_text: None,
                after_text: "- 使用 `netstat -ano | findstr 7340` 定位占用进程\n- 确认无代理残留后重启 PC 客户端".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit clean new note proposal");

        assert!(submitted.self_check.all_passed);
        assert_eq!(submitted.proposal.kind, "新增");
        assert_eq!(submitted.proposal.status, "pending");
        assert!(submitted.proposal.target_note_id.is_empty());

        let check = store
            .run_self_check(&submitted.proposal.id)
            .expect("run self check on new note proposal");
        assert!(check.all_passed);

        let approved = store
            .approve_proposal(&submitted.proposal.id)
            .expect("approve new note proposal");
        assert_eq!(approved.proposal.status, "approved");
        assert_eq!(
            approved.updated_note.id,
            "personal-桌面客户端-port-conflict-guide"
        );
        assert_eq!(
            approved.proposal.target_note_id,
            approved.updated_note.id
        );

        let expected_path = tmp
            .path
            .join("personal/桌面客户端/port-conflict-guide.md");
        assert!(expected_path.exists());
        let disk_text = fs::read_to_string(&expected_path).expect("read created md");
        assert!(disk_text.contains("netstat -ano"));

        let hits = store
            .search_notes(Some("端口占用"), Some("personal"), Some("桌面客户端"))
            .expect("fts search newly approved note");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "personal-桌面客户端-port-conflict-guide");
    }

    #[test]
    fn test_submit_change_allows_config_examples() {
        let tmp = TempDirGuard::new("mcp-block");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        let before_count = store.list_proposals().unwrap().len();

        // Config examples (Bearer / secret= / 11-digit order no.) are no longer falsely blocked
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "云端控制台".to_string(),
                kind: "新增".to_string(),
                title: "接口鉴权与单号排查示例".to_string(),
                scene: "记录测试单号与鉴权头示例".to_string(),
                note_id: None,
                target_slug: Some("auth-order-example".to_string()),
                before_text: None,
                after_text: "- 请求头 `Authorization: Bearer demo_token`，配置 `secret=demo`，测试单号 `13800138000`".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("config example should not be blocked by redaction rules");
        assert!(submitted.self_check.all_passed);
        assert_eq!(submitted.self_check.items.len(), 2);
        assert_eq!(store.list_proposals().unwrap().len(), before_count + 1);
    }

    #[test]
    fn test_prepare_change_and_resubmit_rejected_with_concurrent_connections() {
        let tmp = TempDirGuard::new("mcp-concurrent");
        let store_desktop = SevoStore::open(tmp.path.clone()).expect("open desktop store");
        store_desktop.seed_demo_data().expect("seed demo data");
        let store_mcp = SevoStore::open(tmp.path.clone()).expect("open mcp store");

        let mode: String = store_mcp
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("query journal mode");
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        let timeout: i64 = store_mcp
            .conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("query busy_timeout");
        assert_eq!(timeout, 5000);

        // Seed a habit and mark proposal as needs_rewrite to verify MCP prepare_change & resubmit_rejected flow
        store_desktop
            .add_habit("涉及字段或脚本改动时，必须标明源码或脚本文件路径")
            .expect("add habit");
        store_desktop
            .conn
            .execute(
                "UPDATE proposals SET reject_reason = '缺源码出处', needs_rewrite = 1, revision_count = 1 WHERE id = 'prop-client-identity'",
                [],
            )
            .expect("mark needs_rewrite");

        // MCP prepare_change sees both habits, existing notes, and the rejected proposal
        let prep = store_mcp
            .prepare_change("桌面客户端", Some("上报"))
            .expect("prepare change");
        assert!(!prep.habits.is_empty());
        assert!(!prep.existing_notes.is_empty());
        assert!(prep
            .rejected_proposals
            .iter()
            .any(|r| r.proposal_id == "prop-client-identity" && r.reject_reason == "缺源码出处"));

        // Resubmit missing source ref must fail self-check
        let err_missing_src = store_mcp
            .resubmit_rejected(
                "prop-client-identity",
                "- PC 端：`pc_client_id`\n- 移动端：`mobile_device_id`（移动端独立通道）",
                None,
            )
            .expect_err("missing source reference should fail");
        assert!(err_missing_src.contains("源码或脚本出处"));

        // Resubmit with source ref succeeds and clears needs_rewrite
        let resubmitted = store_mcp
            .resubmit_rejected(
                "prop-client-identity",
                "- PC 端：`pc_client_id`（`src/main/telemetry.ts`）\n- 移动端：`mobile_device_id`（移动端独立通道）",
                None,
            )
            .expect("resubmit valid rewrite");
        assert!(resubmitted.self_check.all_passed);
        assert_eq!(resubmitted.proposal.revision_count, 2);

        let prep_after = store_mcp
            .prepare_change("桌面客户端", None)
            .expect("prepare change after resubmit");
        assert!(!prep_after
            .rejected_proposals
            .iter()
            .any(|r| r.proposal_id == "prop-client-identity"));
    }

    #[test]
    fn test_list_projects_sorted_by_count_desc_then_name_asc() {
        let tmp = TempDirGuard::new("list-projects");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        assert!(store.list_projects().unwrap().is_empty());

        store.create_note("B项目", "B1", "# B1\n\n内容").unwrap();
        store.create_note("A项目", "A1", "# A1\n\n内容").unwrap();
        store.create_note("C项目", "C1", "# C1\n\n内容").unwrap();
        store.create_note("C项目", "C2", "# C2\n\n内容").unwrap();
        store.create_note("C项目", "C3", "# C3\n\n内容").unwrap();
        store.create_note("B项目", "B2", "# B2\n\n内容").unwrap();

        let projects = store.list_projects().expect("list projects");
        assert_eq!(projects, vec!["C项目", "B项目", "A项目"]);

        // 再加一篇 A项目，与 B项目同为 2 篇，应按名称升序 A项目 在 B项目 之前
        store.create_note("A项目", "A2", "# A2\n\n内容").unwrap();
        let projects = store.list_projects().expect("list projects tie break");
        assert_eq!(projects, vec!["C项目", "A项目", "B项目"]);
    }

    #[test]
    fn test_delete_note_cleans_disk_db_fts_revisions_inbox_and_blocks_team() {
        let tmp = TempDirGuard::new("delete-note");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 1. 协作中的只读副本禁止删除；退出项目协作后可删本地副本
        store
            .upsert_project_space("桌面客户端", "review", "maintainer")
            .expect("upsert space");
        let team_err = store
            .delete_note("team-desktop-client-ws-error-codes")
            .expect_err("team note in active space must not be deleted");
        assert!(team_err.contains("退出共享"));
        assert!(store.read_note("team-desktop-client-ws-error-codes").is_ok());

        // 2. 退出项目协作后，本地副本可删除（源不受影响）
        store.remove_project_space("桌面客户端").expect("remove space");
        store
            .delete_note("team-desktop-client-ws-error-codes")
            .expect("team note deletable after exiting space");
        assert!(!tmp
            .path
            .join("team/桌面客户端/ws-error-codes.md")
            .exists());

        // 2. 删除个人笔记：先推送到 team_inbox，确认同步清理磁盘、notes、revisions、FTS、team_inbox
        let personal_id = "personal-desktop-client-reconnect-guide";
        let note = store.read_note(personal_id).expect("read personal note");
        assert!(Path::new(&note.file_path).exists());
        store
            .promote_to_team(personal_id, Some("待删测试队列"))
            .expect("promote");
        assert_eq!(store.get_team_state().unwrap().inbox.len(), 1);

        store.delete_note(personal_id).expect("delete personal note");

        assert!(!Path::new(&note.file_path).exists());
        assert!(store.read_note(personal_id).is_err());
        assert!(store.list_revisions(personal_id).unwrap().is_empty());
        assert!(store.get_team_state().unwrap().inbox.is_empty());
        assert!(store
            .search_notes(Some("ws_heartbeat_timeout"), Some("personal"), None)
            .unwrap()
            .is_empty());
        let backup_dir = tmp.path.join("backups").join("deleted-notes");
        let backup_entries: Vec<_> = fs::read_dir(&backup_dir)
            .expect("read deleted-notes backup dir")
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            backup_entries.iter().any(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("reconnect-guide-")
                    && name.ends_with(".md")
                    && fs::read_to_string(e.path()).unwrap_or_default() == note.content
            }),
            "delete_note must archive personal note markdown into backups/deleted-notes"
        );

        // 3. 磁盘文件预先缺失时删除个人笔记不应报错
        let created = store
            .create_note("云端控制台", "缺文件删除测试", "# 缺文件删除测试\n\n正文")
            .expect("create");
        fs::remove_file(&created.file_path).expect("remove disk file manually");
        store
            .delete_note(&created.id)
            .expect("delete note when disk file already missing");
        assert!(store.read_note(&created.id).is_err());
    }

    #[test]
    fn test_move_note_project_moves_file_handles_collision_and_records_revision() {
        let tmp = TempDirGuard::new("move-project");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 禁止移动共享只读副本
        let team_err = store
            .move_note_project("team-desktop-client-ws-error-codes", "云端控制台")
            .expect_err("team note cannot be moved");
        assert!(team_err.contains("共享只读副本"));

        // 禁止空分类
        let empty_err = store
            .move_note_project("personal-cloud-console-elk-domains", "   ")
            .expect_err("empty project must fail");
        assert!(empty_err.contains("不能为空"));

        // 预先在目标目录制造同名文件/slug 冲突
        let blocker = store
            .create_note_internal(
                "桌面客户端",
                "已有同名日志入口",
                "# 已有同名日志入口\n\n占坑内容\n",
                Some("elk-domains"),
                "新建笔记",
                None,
            )
            .expect("create blocker");
        assert_eq!(blocker.slug, "elk-domains");

        let before = store
            .read_note("personal-cloud-console-elk-domains")
            .expect("read source");
        let old_path = PathBuf::from(&before.file_path);
        assert!(old_path.exists());

        let moved = store
            .move_note_project("personal-cloud-console-elk-domains", "桌面客户端")
            .expect("move project");

        assert_eq!(moved.id, before.id);
        assert_eq!(moved.project, "桌面客户端");
        assert_eq!(moved.slug, "elk-domains-2");
        assert_eq!(moved.version, before.version + 1);
        assert!(!old_path.exists());
        assert!(Path::new(&moved.file_path).exists());
        assert!(moved.file_path.contains("桌面客户端"));
        // 确认占坑文件未被覆盖
        let blocker_disk = fs::read_to_string(&blocker.file_path).unwrap();
        assert!(blocker_disk.contains("占坑内容"));

        // 校验版本快照摘要
        let revs = store.list_revisions(&moved.id).expect("revisions");
        assert_eq!(revs[0].version, moved.version);
        assert_eq!(revs[0].summary, "调整分类至「桌面客户端」");

        // 校验 FTS 新分类命中、旧分类不命中
        let new_hits = store
            .search_notes(Some("legacy"), Some("personal"), Some("桌面客户端"))
            .expect("fts new project");
        assert!(new_hits.iter().any(|n| n.id == moved.id));
        let old_hits = store
            .search_notes(Some("legacy"), Some("personal"), Some("云端控制台"))
            .expect("fts old project");
        assert!(old_hits.iter().all(|n| n.id != moved.id));
    }

    #[test]
    fn test_import_markdown_files_extracts_titles_skips_empty_and_indexes_fts() {
        let tmp = TempDirGuard::new("import-md");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // 空分类校验
        assert!(store
            .import_markdown_files(
                "  ",
                vec![ImportFileInput {
                    filename: "a.md".to_string(),
                    content: "# A\n\nbody".to_string(),
                }],
            )
            .is_err());

        // 空文件列表校验
        assert!(store.import_markdown_files("云端控制台", vec![]).is_err());

        // 全空内容校验
        assert!(store
            .import_markdown_files(
                "云端控制台",
                vec![ImportFileInput {
                    filename: "empty.md".to_string(),
                    content: "   \n\t  ".to_string(),
                }],
            )
            .is_err());

        let imported = store
            .import_markdown_files(
                "工单服务",
                vec![
                    ImportFileInput {
                        filename: "ignored-empty.md".to_string(),
                        content: "   ".to_string(),
                    },
                    ImportFileInput {
                        filename: "dir/ws_reconnect.md".to_string(),
                        content: "# WebSocket 断线排查清单  \n\n- 检查 `heartbeat_ack` 延迟\n".to_string(),
                    },
                    ImportFileInput {
                        filename: "订单导出超时.markdown".to_string(),
                        content: "## 二级标题不算一级标题\n\n直接记录导出超时的排查命令。\n".to_string(),
                    },
                    ImportFileInput {
                        filename: "打印机队列备注.TXT".to_string(),
                        content: "重启 spooler 服务即可恢复。".to_string(),
                    },
                ],
            )
            .expect("import markdown files");

        assert_eq!(imported.len(), 3);
        assert_eq!(imported[0].title, "WebSocket 断线排查清单");
        assert_eq!(imported[0].project, "工单服务");
        assert!(Path::new(&imported[0].file_path).exists());

        assert_eq!(imported[1].title, "订单导出超时");
        assert_eq!(imported[2].title, "打印机队列备注");

        let revs = store.list_revisions(&imported[0].id).expect("revisions");
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0].summary, "本地导入 Markdown");

        let hits = store
            .search_notes(Some("heartbeat_ack"), Some("personal"), Some("工单服务"))
            .expect("fts imported note");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, imported[0].id);
    }

    #[test]
    fn test_resolve_safe_data_path_enforces_data_dir_boundary() {
        let tmp = TempDirGuard::new("safe-path");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        let created = store
            .create_note("云端控制台", "边界测试", "# 边界测试\n\n内容")
            .expect("create");

        assert!(store.resolve_safe_data_path(&created.file_path).is_ok());
        assert!(store
            .resolve_safe_data_path(&tmp.path.to_string_lossy())
            .is_ok());

        // 越界目录（父级临时目录）必须拒绝
        let outside = std::env::temp_dir();
        let err = store
            .resolve_safe_data_path(&outside.to_string_lossy())
            .expect_err("outside path must be rejected");
        assert!(err.contains("安全校验"));

        // 相对路径穿越必须拒绝
        let traversal = store
            .resolve_safe_data_path("..")
            .expect_err("parent traversal must be rejected");
        assert!(traversal.contains("安全校验"));

        // 不存在路径必须报错
        assert!(store.resolve_safe_data_path("personal/nonexistent.md").is_err());
    }

    #[test]
    fn test_dismiss_and_clear_approved_proposals() {
        let tmp = TempDirGuard::new("proposal-cleanup");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let habits_before = store.list_habits().unwrap().len();
        let note_before = store
            .read_note("personal-cloud-console-elk-domains")
            .unwrap()
            .content;

        // 1. 忽略不存在的建议返回错误
        let missing_err = store
            .dismiss_proposal("prop-not-exist")
            .expect_err("missing proposal must fail");
        assert!(missing_err.contains("未找到"));

        // 2. 忽略待处理建议：删除提案，不写习惯，不改笔记
        store
            .dismiss_proposal("prop-remove-old-domain")
            .expect("dismiss proposal");
        assert_eq!(store.list_habits().unwrap().len(), habits_before);
        assert_eq!(
            store
                .read_note("personal-cloud-console-elk-domains")
                .unwrap()
                .content,
            note_before
        );
        assert!(store
            .list_proposals()
            .unwrap()
            .iter()
            .all(|p| p.id != "prop-remove-old-domain"));

        // 3. 采纳 1 条建议后清理已采纳记录，应删除 1 条并保留其余 pending
        store
            .approve_proposal("prop-client-identity")
            .expect("approve one");
        let cleared = store
            .clear_approved_proposals()
            .expect("clear approved proposals");
        assert_eq!(cleared, 1);

        let remaining = store.list_proposals().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "prop-gray-script");
        assert_eq!(remaining[0].status, "pending");

        // 再次清理返回 0
        assert_eq!(store.clear_approved_proposals().unwrap(), 0);
    }

    #[test]
    fn test_update_habit_in_place_and_validates_input() {
        let tmp = TempDirGuard::new("update-habit");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let h1 = store.add_habit("结论先行，给出具体字段名").expect("add h1");
        let h2 = store.add_habit("跨端问题分开说明").expect("add h2");

        // 空白校验
        assert!(store.update_habit(h1.id, "   ").is_err());

        // 重复校验
        let dup_err = store
            .update_habit(h1.id, "跨端问题分开说明")
            .expect_err("duplicate habit rule must fail");
        assert!(dup_err.contains("已存在"));

        // 不存在 ID 校验
        let missing_err = store
            .update_habit(999999, "新规则")
            .expect_err("missing habit id must fail");
        assert!(missing_err.contains("未找到"));

        // 正常原地修改
        let updated = store
            .update_habit(h1.id, "  结论先行，直接附带字段名与文件路径  ")
            .expect("update h1");
        assert_eq!(updated.id, h1.id);
        assert_eq!(updated.rule_text, "结论先行，直接附带字段名与文件路径");
        assert_eq!(updated.source_reason, h1.source_reason);
        assert_eq!(updated.created_at, h1.created_at);

        let all = store.list_habits().unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|h| h.id == h2.id));
        assert!(all
            .iter()
            .any(|h| h.id == h1.id && h.rule_text == "结论先行，直接附带字段名与文件路径"));
    }

    #[test]
    fn test_drop_clue_anchor_verification_dedup_and_curate_link() {
        let tmp = TempDirGuard::new("clues-lifecycle");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // Create a real source file inside a fake repo dir
        let repo_dir = tmp.path.join("fake-repo");
        fs::create_dir_all(repo_dir.join("src")).unwrap();
        let real_file = repo_dir.join("src").join("telemetry.ts");
        fs::write(&real_file, "export const PC_KEY = 'pc_client_id';\n").unwrap();

        // 1. Fabricated absolute path must be rejected
        let fake_abs = repo_dir.join("src").join("hallucinated.ts");
        let err_abs = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: None,
                signal_kind: Some("主动上报".to_string()),
                title: "瞎编路径测试".to_string(),
                summary: "测试拦截不存在的绝对路径".to_string(),
                anchors: vec![fake_abs.to_string_lossy().to_string()],
                snippet: None,
            })
            .expect_err("fabricated absolute path must fail");
        assert!(err_abs.contains("锚点路径核验未通过：本地未找到"));

        // 2. Fabricated relative path with existing project_path must be rejected
        let err_rel = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: None,
                title: "相对瞎编路径测试".to_string(),
                summary: "测试拦截不存在的相对路径".to_string(),
                anchors: vec!["src/not_exists.ts".to_string()],
                snippet: None,
            })
            .expect_err("fabricated relative path must fail");
        assert!(err_rel.contains("锚点路径核验未通过：本地未找到 src/not_exists.ts"));

        // 3. Valid relative path with :line suffix succeeds (including config examples like Bearer / 11-digit number)
        let clue1 = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("用户纠正".to_string()),
                title: "PC 上报字段使用 pc_client_id".to_string(),
                summary: "核对 telemetry.ts 确认 PC 端上报字段是 pc_client_id，示例单号 13912345678".to_string(),
                anchors: vec!["src/telemetry.ts:1".to_string(), "gateway-client-*".to_string()],
                snippet: Some("Authorization: Bearer demo_tok; export const PC_KEY = 'pc_client_id';".to_string()),
            })
            .expect("valid relative anchor should pass");
        assert_eq!(clue1.status, "pending");
        assert_eq!(clue1.source, "mcp");
        assert!(clue1.summary.contains("13912345678"));
        assert!(clue1.snippet.contains("Bearer demo_tok"));
        assert_eq!(store.get_overview().unwrap().clue_count, 1);

        // 4. Fingerprint dedup returns existing clue without duplicate row
        let dup = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("用户纠正".to_string()),
                title: "PC 上报字段使用 pc_client_id".to_string(),
                summary: "重复摘要".to_string(),
                anchors: vec!["src/telemetry.ts".to_string()],
                snippet: None,
            })
            .expect("dedup should return existing");
        assert_eq!(dup.id, clue1.id);
        assert_eq!(store.list_clues(None).unwrap().len(), 1);

        // 5. Submit proposal with source_clue_ids marks clue curated and links proposal_id
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "新增".to_string(),
                title: "PC 上报标识说明".to_string(),
                scene: "根据用户纠正线索整理".to_string(),
                note_id: None,
                target_slug: Some("pc-identity".to_string()),
                before_text: None,
                after_text: "- PC 端上报字段为 `pc_client_id`（来源：`src/telemetry.ts`）".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: Some(vec![clue1.id.clone()]),
                summary_points: None,
            })
            .expect("submit linked proposal");

        let updated_clue = store.get_clue(&clue1.id).unwrap();
        assert_eq!(updated_clue.status, "curated");
        assert_eq!(updated_clue.proposal_id.as_deref(), Some(submitted.proposal.id.as_str()));
        assert_eq!(store.get_overview().unwrap().clue_count, 0);

        // 6. Add a second clue (non-path anchor), dismiss it, then clear processed clues
        let clue2 = store
            .drop_clue(DropClueInput {
                project: "云端控制台".to_string(),
                project_path: None,
                signal_kind: None,
                title: "排查命令记录".to_string(),
                summary: "日志索引排查命令锚点".to_string(),
                anchors: vec!["gateway-client-*".to_string()],
                snippet: None,
            })
            .expect("non-path anchor should pass");
        store.dismiss_clue(&clue2.id).expect("dismiss clue2");
        assert_eq!(store.get_clue(&clue2.id).unwrap().status, "dismissed");

        let cleared = store.clear_processed_clues().expect("clear processed");
        assert_eq!(cleared, 2);
        assert!(store.list_clues(None).unwrap().is_empty());
    }

    #[test]
    fn test_project_mappings_multi_git_merge_discovery_and_list_projects() {
        let tmp = TempDirGuard::new("multi-git-merge");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let ws = tmp.path.join("workspace");
        let repo_web = ws.join("acme-web");
        let repo_api = ws.join("acme-api");
        let repo_other = ws.join("standalone-cli");
        let nested_ignored = ws.join("node_modules").join("fake-repo");
        fs::create_dir_all(repo_web.join(".git")).unwrap();
        fs::create_dir_all(repo_web.join("src")).unwrap();
        fs::write(repo_web.join("src").join("index.ts"), "export {}").unwrap();
        fs::create_dir_all(repo_api.join(".git")).unwrap();
        fs::create_dir_all(repo_api.join("cmd")).unwrap();
        fs::write(repo_api.join("cmd").join("main.go"), "package main").unwrap();
        fs::create_dir_all(repo_other.join(".git")).unwrap();
        fs::create_dir_all(nested_ignored.join(".git")).unwrap();

        // Bind two separate Git repos into one logical project
        let g1 = store
            .add_project_path("Acme 平台", &repo_web.to_string_lossy())
            .expect("bind repo_web");
        assert_eq!(g1.project, "Acme 平台");
        assert_eq!(g1.paths.len(), 1);
        assert!(g1.paths[0].is_git);
        assert!(g1.paths[0].exists);

        let g2 = store
            .add_project_path("Acme 平台", &repo_api.to_string_lossy())
            .expect("bind repo_api");
        assert_eq!(g2.paths.len(), 2);

        // Even with 0 notes, list_projects must include mapped project
        let projects = store.list_projects().expect("list projects");
        assert!(projects.contains(&"Acme 平台".to_string()));

        // Both repos and nested files resolve to the same merged logical project
        let mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[repo_web.join("src").join("index.ts").to_string_lossy().to_string()]
            ),
            "Acme 平台"
        );
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[repo_api.join("cmd").join("main.go").to_string_lossy().to_string()]
            ),
            "Acme 平台"
        );
        // Unmapped repo falls back to its Git repo directory name
        assert_eq!(
            resolve_project_for_paths(&mappings, &[repo_other.to_string_lossy().to_string()]),
            "standalone-cli"
        );

        // discover_git_repos skips node_modules and marks mappedProject
        let discovered = store
            .discover_git_repos(Some(&ws.to_string_lossy()), 3)
            .expect("discover repos");
        let names: Vec<&str> = discovered.iter().map(|r| r.repo_name.as_str()).collect();
        assert_eq!(names, vec!["acme-api", "acme-web", "standalone-cli"]);
        assert_eq!(
            discovered
                .iter()
                .find(|r| r.repo_name == "acme-web")
                .unwrap()
                .mapped_project
                .as_deref(),
            Some("Acme 平台")
        );
        assert_eq!(
            discovered
                .iter()
                .find(|r| r.repo_name == "standalone-cli")
                .unwrap()
                .mapped_project,
            None
        );

        // Remove one binding and verify it falls back to git repo name
        let web_id = g2
            .paths
            .iter()
            .find(|p| p.dir_path.ends_with("acme-web"))
            .unwrap()
            .id;
        store.remove_project_path(web_id).expect("remove web path");
        let after_mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(&after_mappings, &[repo_web.to_string_lossy().to_string()]),
            "acme-web"
        );
        assert_eq!(
            resolve_project_for_paths(&after_mappings, &[repo_api.to_string_lossy().to_string()]),
            "Acme 平台"
        );
    }

    #[test]
    fn test_non_git_mapping_and_longest_prefix_boundary_resolution() {
        let tmp = TempDirGuard::new("non-git-lpm");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let docs_root = tmp.path.join("docs");
        let docs_sub = docs_root.join("ops-handbook");
        let docs_sibling = tmp.path.join("docs2");
        fs::create_dir_all(&docs_sub).unwrap();
        fs::create_dir_all(&docs_sibling).unwrap();
        fs::write(docs_sub.join("deploy.md"), "# deploy").unwrap();
        fs::write(docs_root.join("overview.md"), "# overview").unwrap();
        fs::write(docs_sibling.join("other.md"), "# other").unwrap();

        let grp_root = store
            .add_project_path("文档总库", &docs_root.to_string_lossy())
            .expect("bind docs_root");
        assert!(!grp_root.paths[0].is_git);

        store
            .add_project_path("运维手册", &docs_sub.to_string_lossy())
            .expect("bind docs_sub");

        let mappings = store.list_project_mapping_records().unwrap();

        // Longest-prefix match: nested path picks the more specific child mapping
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[docs_sub.join("deploy.md").to_string_lossy().to_string()]
            ),
            "运维手册"
        );
        // Parent path picks parent mapping
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[docs_root.join("overview.md").to_string_lossy().to_string()]
            ),
            "文档总库"
        );
        // Boundary check: `/docs` must NEVER match `/docs2`
        assert_eq!(
            resolve_project_for_paths(&mappings, &[docs_sibling.to_string_lossy().to_string()]),
            "docs2"
        );

        // Windows case-insensitive path matching & slash normalization
        assert!(path_matches_prefix(
            &normalize_path_for_compare(r"e:\foo\bar\baz.txt"),
            &normalize_path_for_compare(r"E:/Foo/Bar/")
        ));
        assert!(!path_matches_prefix(
            &normalize_path_for_compare(r"E:/Foo/Bar2/baz.txt"),
            &normalize_path_for_compare(r"E:/Foo/Bar")
        ));
    }

    #[test]
    fn test_git_auto_discovery_and_worktree_main_repo_resolution() {
        let tmp = TempDirGuard::new("git-worktree");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // Main repo with .git/worktrees/wt-feature-a
        let main_repo = tmp.path.join("core-engine");
        let wt_git_meta = main_repo.join(".git").join("worktrees").join("wt-feature-a");
        fs::create_dir_all(&wt_git_meta).unwrap();
        let nested_src = main_repo.join("crates").join("parser").join("src");
        fs::create_dir_all(&nested_src).unwrap();
        let nested_file = nested_src.join("lib.rs");
        fs::write(&nested_file, "pub fn parse() {}").unwrap();

        // Separate worktree directory with `.git` file pointing to main repo's worktrees dir
        let wt_dir = tmp.path.join("wt-temp-branch-999");
        fs::create_dir_all(wt_dir.join("src")).unwrap();
        let wt_file = wt_dir.join("src").join("app.rs");
        fs::write(&wt_file, "fn main() {}").unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", normalize_dir_path(&wt_git_meta.to_string_lossy())),
        )
        .unwrap();

        // 1. Without explicit mapping: nested file finds main repo, worktree resolves back to main repo!
        assert_eq!(
            resolve_project_for_paths(&[], &[nested_file.to_string_lossy().to_string()]),
            "core-engine"
        );
        assert_eq!(
            resolve_project_for_paths(&[], &[wt_file.to_string_lossy().to_string()]),
            "core-engine"
        );
        assert_eq!(
            resolve_project_for_paths(&[], &[wt_dir.to_string_lossy().to_string()]),
            "core-engine"
        );

        // 2. When main repo is explicitly mapped, worktree also inherits the mapped project name!
        store
            .add_project_path("核心引擎组", &main_repo.to_string_lossy())
            .expect("bind main repo");
        let mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(&mappings, &[wt_file.to_string_lossy().to_string()]),
            "核心引擎组"
        );

        // 3. Relative gitdir inside worktree `.git` file also works
        let wt_rel = tmp.path.join("wt-relative");
        fs::create_dir_all(&wt_rel).unwrap();
        fs::write(
            wt_rel.join(".git"),
            "gitdir: ../core-engine/.git/worktrees/wt-feature-a\n",
        )
        .unwrap();
        assert_eq!(
            resolve_project_for_paths(&mappings, &[wt_rel.to_string_lossy().to_string()]),
            "核心引擎组"
        );
    }

    #[test]
    fn test_rename_project_syncs_mappings_notes_disk_fts_proposals_clues_and_inbox() {
        let tmp = TempDirGuard::new("rename-project");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let repo_dir = tmp.path.join("alpha-repo");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();

        // Seed mapping, note, team_inbox, proposal, clue under old project name
        store
            .add_project_path("旧项目甲", &repo_dir.to_string_lossy())
            .expect("add mapping");
        let note = store
            .create_note(
                "旧项目甲",
                "连接池排查",
                "# 连接池排查\n\n核对 `max_idle_conns` 与超时阈值。\n",
            )
            .expect("create note");
        let old_disk_path = PathBuf::from(&note.file_path);
        assert!(old_disk_path.exists());

        store
            .promote_to_team(&note.id, Some("同步给团队"))
            .expect("promote");
        let prop = store
            .submit_change(SubmitChangeInput {
                project: "旧项目甲".to_string(),
                kind: "新增".to_string(),
                title: "重命名联动提案".to_string(),
                scene: "测试重命名".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: "- 验证 rename_project 同步更新提案项目名".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit proposal");
        let clue = store
            .drop_clue(DropClueInput {
                project: "旧项目甲".to_string(),
                project_path: None,
                signal_kind: None,
                title: "重命名联动线索".to_string(),
                summary: "验证线索项目名同步更新".to_string(),
                anchors: vec!["max_idle_conns".to_string()],
                snippet: None,
            })
            .expect("drop clue");

        // Execute rename_project
        store
            .rename_project("旧项目甲", "新项目乙")
            .expect("rename project");

        // 1. Mappings updated
        let groups = store.list_project_mappings().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].project, "新项目乙");
        assert_eq!(groups[0].note_count, 1);
        assert_eq!(groups[0].clue_count, 1);

        // 2. Note moved on disk & FTS rebuilt
        let moved_note = store.read_note(&note.id).expect("read moved note");
        assert_eq!(moved_note.project, "新项目乙");
        assert!(!old_disk_path.exists());
        assert!(Path::new(&moved_note.file_path).exists());
        assert!(moved_note.file_path.contains("新项目乙"));

        let fts_new = store
            .search_notes(Some("max_idle_conns"), Some("personal"), Some("新项目乙"))
            .unwrap();
        assert_eq!(fts_new.len(), 1);
        let fts_old = store
            .search_notes(Some("max_idle_conns"), Some("personal"), Some("旧项目甲"))
            .unwrap();
        assert!(fts_old.is_empty());

        // 3. Proposal, clue, and team_inbox updated
        let proposals = store.list_proposals().unwrap();
        assert_eq!(
            proposals
                .iter()
                .find(|p| p.id == prop.proposal.id)
                .unwrap()
                .project,
            "新项目乙"
        );
        assert_eq!(store.get_clue(&clue.id).unwrap().project, "新项目乙");
        assert_eq!(store.get_team_state().unwrap().inbox[0].project, "新项目乙");
    }

    #[test]
    fn test_legacy_db_column_migration_and_default_trigger_hint_fallback() {
        let tmp = TempDirGuard::new("legacy-migration");
        fs::create_dir_all(tmp.path.join("personal/legacy-proj")).unwrap();
        let legacy_md = tmp.path.join("personal/legacy-proj/old-note.md");
        let legacy_content = "# 老版本排障笔记\n\n- 修改 WebSocket 重连超时参数前必须确认 `heartbeat_interval` 与网关一致\n";
        fs::write(&legacy_md, legacy_content).unwrap();

        // Manually build an old-schema sevo.db WITHOUT trigger_hint/pinned on notes and WITHOUT trigger_hint on proposals
        {
            let conn = Connection::open(tmp.path.join("sevo.db")).expect("open raw legacy db");
            conn.execute_batch(
                "
                CREATE TABLE notes (
                    id TEXT PRIMARY KEY,
                    scope TEXT NOT NULL,
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    content TEXT NOT NULL,
                    file_path TEXT NOT NULL,
                    version INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL,
                    UNIQUE(scope, project, slug)
                );
                CREATE TABLE proposals (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    project TEXT NOT NULL,
                    target_note_id TEXT NOT NULL,
                    source_context TEXT NOT NULL,
                    before_text TEXT NOT NULL,
                    after_text TEXT NOT NULL,
                    compact_after_text TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'pending',
                    reject_reason TEXT,
                    revision_count INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                ",
            )
            .expect("create legacy tables");

            conn.execute(
                "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at)
                 VALUES ('personal-legacy-old', 'personal', 'legacy-proj', 'old-note', '老版本排障笔记', ?1, ?2, 1, '2026-01-01 10:00:00')",
                params![legacy_content, legacy_md.to_string_lossy().to_string()],
            )
            .expect("insert legacy note");

            conn.execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, source_context, before_text, after_text, compact_after_text, status, revision_count, created_at)
                 VALUES ('prop-legacy-1', '修正', '老提案', 'legacy-proj', 'personal-legacy-old', '老背景', '旧片段', '新片段', '', 'pending', 0, '2026-01-01 10:00:00')",
                [],
            )
            .expect("insert legacy proposal");
        }

        // Opening via SevoStore must smoothly migrate columns without data loss
        let store = SevoStore::open(tmp.path.clone()).expect("open and migrate legacy db");
        let note = store
            .read_note("personal-legacy-old")
            .expect("read migrated note");
        assert!(!note.pinned);
        assert!(!note.trigger_hint.is_empty());
        assert!(note.trigger_hint.chars().count() <= 60);
        assert!(note.trigger_hint.contains("老版本排障笔记"));

        let proposals = store.list_proposals().expect("list migrated proposals");
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].id, "prop-legacy-1");
        assert_eq!(proposals[0].trigger_hint, "");

        // Verify derive_default_trigger_hint strictly caps length at <= 60 chars even for very long content
        let long_hint = derive_default_trigger_hint(
            "超长标题测试场景验证跨端重连与断网重试策略以及日志字段核对",
            "# 超长标题\n\n- 这是一段非常非常非常非常非常非常非常非常非常非常非常非常非常非常长的首条排查要点说明，用来验证截断不超过六十个字符",
        );
        assert!(!long_hint.is_empty());
        assert!(long_hint.chars().count() <= 60);
    }

    #[test]
    fn test_pin_sorting_trigger_update_and_proposal_trigger_propagation() {
        let tmp = TempDirGuard::new("pin-and-trigger");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let n1 = store
            .create_note(
                "核心后端",
                "第一篇普通笔记",
                "# 第一篇普通笔记\n\n- 涉及 `ws_token` 校验逻辑\n",
            )
            .expect("create n1");
        // Make n2 have a strictly newer updated_at than n1
        let n2 = store
            .create_note(
                "核心后端",
                "第二篇较新笔记",
                "# 第二篇较新笔记\n\n- 涉及 `ws_token` 刷新逻辑\n",
            )
            .expect("create n2");
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-12-01 08:00:00' WHERE id = ?1",
                params![n1.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-12-02 12:00:00' WHERE id = ?1",
                params![n2.id],
            )
            .unwrap();

        // Before pinning: n2 (newer) comes before n1
        let before = store
            .search_notes(None, None, Some("核心后端"))
            .expect("list before pin");
        assert_eq!(before[0].id, n2.id);
        assert_eq!(before[1].id, n1.id);

        // Pin n1 -> n1 must jump ahead of newer n2 in both list and FTS search!
        let pinned_n1 = store.toggle_note_pin(&n1.id, true).expect("pin n1");
        assert!(pinned_n1.pinned);

        let after_list = store
            .search_notes(None, None, Some("核心后端"))
            .expect("list after pin");
        assert_eq!(after_list[0].id, n1.id);
        assert!(after_list[0].pinned);
        assert_eq!(after_list[1].id, n2.id);

        let after_fts = store
            .search_notes(Some("ws_token"), None, Some("核心后端"))
            .expect("fts after pin");
        assert_eq!(after_fts.len(), 2);
        assert_eq!(after_fts[0].id, n1.id);

        // Update custom trigger_hint and verify persistence + FTS match
        let updated_trigger = store
            .update_note_trigger(&n1.id, "修改鉴权中间件或排查 401 拒绝访问时必读")
            .expect("update trigger");
        assert_eq!(
            updated_trigger.trigger_hint,
            "修改鉴权中间件或排查 401 拒绝访问时必读"
        );
        let trigger_fts = store
            .search_notes(Some("鉴权中间件"), None, Some("核心后端"))
            .expect("fts matches trigger_hint");
        assert!(trigger_fts.iter().any(|n| n.id == n1.id));

        // Proposal trigger_hint propagates into target note on approve_proposal (both new & update)
        let sub_new = store
            .submit_change(SubmitChangeInput {
                project: "核心后端".to_string(),
                kind: "新增".to_string(),
                title: "数据库死锁避坑".to_string(),
                scene: "线上事务并发死锁".to_string(),
                note_id: None,
                target_slug: Some("db-deadlock".to_string()),
                before_text: None,
                after_text: "- 批量更新必须先按主键升序排序再加锁".to_string(),
                trigger_hint: Some("编写批量更新 SQL 或排查事务死锁时阅读".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit new proposal with trigger");
        assert_eq!(
            sub_new.proposal.trigger_hint,
            "编写批量更新 SQL 或排查事务死锁时阅读"
        );
        let approved_new = store
            .approve_proposal(&sub_new.proposal.id)
            .expect("approve new");
        assert_eq!(
            approved_new.updated_note.trigger_hint,
            "编写批量更新 SQL 或排查事务死锁时阅读"
        );

        let sub_edit = store
            .submit_change(SubmitChangeInput {
                project: "核心后端".to_string(),
                kind: "修正".to_string(),
                title: "补充死锁超时配置".to_string(),
                scene: "补充锁等待超时说明".to_string(),
                note_id: Some(approved_new.updated_note.id.clone()),
                target_slug: None,
                before_text: Some("- 批量更新必须先按主键升序排序再加锁".to_string()),
                after_text: "- 批量更新必须先按主键升序排序再加锁，并设置 `lock_wait_timeout <= 5s`"
                    .to_string(),
                trigger_hint: Some("修改批量 SQL 或调整锁等待超时阈值时必读".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit edit proposal with new trigger");
        let approved_edit = store
            .approve_proposal(&sub_edit.proposal.id)
            .expect("approve edit");
        assert_eq!(
            approved_edit.updated_note.trigger_hint,
            "修改批量 SQL 或调整锁等待超时阈值时必读"
        );
    }

    #[test]
    fn test_bootstrap_project_resolves_mapped_subpath_git_root_and_overview() {
        let tmp = TempDirGuard::new("bootstrap-project");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let mapped_repo = tmp.path.join("suite-backend");
        let mapped_sub = mapped_repo.join("src").join("handlers");
        let git_only_repo = tmp.path.join("solo-worker");
        let git_only_sub = git_only_repo.join("cmd");
        fs::create_dir_all(mapped_repo.join(".git")).unwrap();
        fs::create_dir_all(&mapped_sub).unwrap();
        fs::create_dir_all(git_only_repo.join(".git")).unwrap();
        fs::create_dir_all(&git_only_sub).unwrap();

        store
            .add_project_path("统一交易平台", &mapped_repo.to_string_lossy())
            .expect("bind mapped_repo");
        store.add_habit("结论先行，给出真实文件路径").expect("habit");

        let pinned_note = store
            .create_note(
                "统一交易平台",
                "回调幂等键规范",
                "# 回调幂等键规范\n\n- 严禁使用自增 ID 作为外部回调幂等键，必须使用 `biz_order_no + channel`\n",
            )
            .expect("create pinned");
        store
            .update_note_trigger(&pinned_note.id, "开发支付或订单回调接口时查阅")
            .expect("set trigger");
        store
            .toggle_note_pin(&pinned_note.id, true)
            .expect("pin note");
        store
            .create_note(
                "统一交易平台",
                "慢查询排查",
                "# 慢查询排查\n\n- 检查 `idx_created_at` 索引命中情况\n",
            )
            .expect("create normal");

        store
            .create_note(
                "solo-worker",
                "队列消费重试",
                "# 队列消费重试\n\n- 死信队列最大重试 3 次\n",
            )
            .expect("create git-only note");

        // 1. Subdirectory of mapped repo resolves via mapped_path
        let pack_mapped = store
            .bootstrap_project(None, Some(&mapped_sub.to_string_lossy()))
            .expect("bootstrap mapped");
        assert_eq!(pack_mapped.resolved_project, "统一交易平台");
        assert_eq!(pack_mapped.matched_by, "mapped_path");
        assert_eq!(pack_mapped.pinned_rules.len(), 1);
        assert_eq!(pack_mapped.pinned_rules[0].note_id, pinned_note.id);
        assert!(pack_mapped.pinned_rules[0].digest.contains("biz_order_no"));
        assert!(pack_mapped.pinned_rules[0].digest.chars().count() <= 280);
        assert_eq!(pack_mapped.note_map.len(), 2);
        assert!(pack_mapped.note_map[0].pinned);
        assert_eq!(pack_mapped.habits, vec!["结论先行，给出真实文件路径"]);
        assert!(pack_mapped.all_projects.contains(&"统一交易平台".to_string()));
        assert!(pack_mapped.all_projects.contains(&"solo-worker".to_string()));

        // 2. Unmapped git repo subdirectory resolves via git_root
        let pack_git = store
            .bootstrap_project(None, Some(&git_only_sub.to_string_lossy()))
            .expect("bootstrap git");
        assert_eq!(pack_git.resolved_project, "solo-worker");
        assert_eq!(pack_git.matched_by, "git_root");
        assert_eq!(pack_git.pinned_rules.len(), 0);
        assert_eq!(pack_git.note_map.len(), 1);
        assert_eq!(pack_git.note_map[0].title, "队列消费重试");

        // 3. Empty args return overview with allProjects list
        let pack_overview = store
            .bootstrap_project(None, None)
            .expect("bootstrap overview");
        assert_eq!(pack_overview.resolved_project, "");
        assert_eq!(pack_overview.matched_by, "overview");
        assert!(pack_overview.note_map.is_empty());
        assert_eq!(pack_overview.all_projects.len(), 2);
    }

    #[test]
    fn test_skill_sync_generates_cleans_managed_dirs_and_never_touches_third_party_skills() {
        let tmp = TempDirGuard::new("skill-sync");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        let skills_dir = store.resolve_skills_dir();
        assert_eq!(skills_dir, data_dir.join("generated_skills"));

        // Seed unmanaged third-party skill directories (including one starting with `sevo-` WITHOUT marker!)
        let third_party_commit = skills_dir.join("commit");
        let third_party_triage = skills_dir.join("ticket-triage");
        let unmanaged_sevo_prefix = skills_dir.join("sevo-custom-manual");
        fs::create_dir_all(&third_party_commit).unwrap();
        fs::create_dir_all(&third_party_triage).unwrap();
        fs::create_dir_all(&unmanaged_sevo_prefix).unwrap();
        fs::write(third_party_commit.join("SKILL.md"), "# Third-party commit").unwrap();
        fs::write(third_party_triage.join("SKILL.md"), "# Third-party triage").unwrap();
        fs::write(
            unmanaged_sevo_prefix.join("SKILL.md"),
            "# User manual sevo-custom skill",
        )
        .unwrap();

        // Bind a repo and create notes -> auto-sync generates SKILL.md + .sevo-managed.json
        let repo_a = tmp.path.join("alpha-api");
        fs::create_dir_all(repo_a.join(".git")).unwrap();
        store
            .add_project_path("AlphaProj", &repo_a.to_string_lossy())
            .expect("bind repo");
        let n1 = store
            .create_note(
                "AlphaProj",
                "连接池参数上限",
                "# 连接池参数上限\n\n- 连接池最大连接数不得超过 32\n",
            )
            .expect("create n1");
        store
            .update_note_trigger(&n1.id, "修改数据库连接池参数时查阅")
            .expect("set trigger");
        store.toggle_note_pin(&n1.id, true).expect("pin n1");

        let state = store.get_skill_sync_state().expect("get state");
        assert!(state.enabled);
        assert_eq!(state.synced_count, 1);
        assert_eq!(state.items[0].project, "AlphaProj");
        assert_eq!(state.items[0].skill_name, "sevo-alphaproj");
        assert_eq!(state.items[0].note_count, 1);
        assert_eq!(state.items[0].pinned_count, 1);

        let skill_md_path = PathBuf::from(&state.items[0].skill_file_path);
        assert!(skill_md_path.is_file());
        let skill_md = fs::read_to_string(&skill_md_path).expect("read generated SKILL.md");
        assert!(skill_md.starts_with("---\nname: sevo-alphaproj\n"));
        assert!(skill_md.contains("关联目录：alpha-api"));
        assert!(skill_md.contains("## 一、置顶重点"));
        assert!(skill_md.contains("连接池最大连接数不得超过 32"));
        assert!(skill_md.contains("## 二、按需查阅目录"));
        assert!(skill_md.contains("修改数据库连接池参数时查阅"));
        assert!(skill_md.contains(&n1.id));
        assert!(skill_md.contains(&n1.file_path));

        let marker_path = skill_md_path
            .parent()
            .unwrap()
            .join(crate::skill_sync::MANAGED_MARKER_FILE);
        assert!(marker_path.is_file());
        let marker_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&marker_path).unwrap()).unwrap();
        assert_eq!(marker_json["managedBy"], "sevo");
        assert_eq!(marker_json["project"], "AlphaProj");

        // Rename project -> old sevo-alphaproj cleaned up, new sevo-betaproj created
        store
            .rename_project("AlphaProj", "BetaProj")
            .expect("rename project");
        assert!(!skills_dir.join("sevo-alphaproj").exists());
        assert!(skills_dir.join("sevo-betaproj").join("SKILL.md").is_file());

        // Delete the only note -> sevo-betaproj becomes empty and gets cleaned up
        store.delete_note(&n1.id).expect("delete last note");
        assert!(!skills_dir.join("sevo-betaproj").exists());
        assert_eq!(store.get_skill_sync_state().unwrap().synced_count, 0);

        // Verify ALL unmanaged third-party skill directories are 100% untouched!
        assert_eq!(
            fs::read_to_string(third_party_commit.join("SKILL.md")).unwrap(),
            "# Third-party commit"
        );
        assert_eq!(
            fs::read_to_string(third_party_triage.join("SKILL.md")).unwrap(),
            "# Third-party triage"
        );
        assert_eq!(
            fs::read_to_string(unmanaged_sevo_prefix.join("SKILL.md")).unwrap(),
            "# User manual sevo-custom skill"
        );

        // Verify toggle_skill_sync(false) disables auto-sync and toggle_skill_sync(true) re-syncs
        let disabled = store.toggle_skill_sync(false).expect("disable sync");
        assert!(!disabled.enabled);
        store
            .create_note("GammaProj", "测试开关", "# 测试开关\n\n- 禁用时不自动生成\n")
            .expect("create while disabled");
        assert!(!skills_dir.join("sevo-gammaproj").exists());

        let reenabled = store.toggle_skill_sync(true).expect("enable sync");
        assert!(reenabled.enabled);
        assert_eq!(reenabled.synced_count, 1);
        assert!(skills_dir.join("sevo-gammaproj").join("SKILL.md").is_file());
    }

    #[test]
    fn test_team_inbox_single_item_publish_and_existing_diff_hydration() {
        let tmp = TempDirGuard::new("team-review-single");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .upsert_project_space("Alpha", "review", "maintainer")
            .expect("create review space");

        let n1 = store
            .create_note("Alpha", "部署规范", "# 部署规范\n\n- 使用 Node 24\n")
            .expect("create n1");
        let n2 = store
            .create_note("Alpha", "排障手册", "# 排障手册\n\n- 先看日志\n")
            .expect("create n2");

        let i1 = store
            .promote_to_team(&n1.id, Some("新增部署规范"))
            .expect("promote n1");
        let i2 = store
            .promote_to_team(&n2.id, Some("新增排障手册"))
            .expect("promote n2");

        let state_before = store.get_team_state().expect("get state before");
        assert_eq!(state_before.inbox.len(), 2);
        assert!(state_before.inbox.iter().all(|x| x.existing_content.is_none()));

        // Publish ONLY i1 -> i2 must remain queued
        let res1 = store
            .publish_team_inbox_item(&i1.id)
            .expect("publish single item");
        assert_eq!(res1.released_count, 1);
        assert_eq!(res1.team_state.inbox.len(), 1);
        assert_eq!(res1.team_state.inbox[0].id, i2.id);

        // Update n1 and promote again -> get_team_state should hydrate existing_content & version
        store
            .save_note(
                &n1.id,
                "部署规范",
                "# 部署规范\n\n- 使用 Node 24\n- 禁用全局安装\n",
                Some("补充禁用全局安装"),
            )
            .expect("save updated n1");
        let i1_v2 = store
            .promote_to_team(&n1.id, Some("更新部署规范"))
            .expect("promote updated n1");

        let state_after = store.get_team_state().expect("get state after");
        let hydrated = state_after
            .inbox
            .iter()
            .find(|x| x.id == i1_v2.id)
            .expect("find v2 inbox item");
        assert_eq!(hydrated.existing_title.as_deref(), Some("部署规范"));
        assert!(hydrated
            .existing_content
            .as_deref()
            .unwrap_or("")
            .contains("使用 Node 24"));
        assert!(hydrated.existing_version.unwrap_or(0) >= 1);
    }

    #[test]
    fn test_rsi_v2_sanitize_global_injection_and_post_hit_recurrence() {
        let tmp = TempDirGuard::new("rsi-v2-closed-loop");
        let repo_dir = tmp.path.join("my-rust-app");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir repo");
        fs::write(repo_dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").expect("write Cargo.toml");
        fs::write(repo_dir.join("src/config.rs"), "pub const FOO: u32 = 1;\n").expect("write config.rs");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("my-rust-app", &repo_dir.to_string_lossy())
            .expect("bind repo");

        // 1. Create a Rust-specific global note, a Python-specific global note, and a universal workflow note
        let g_rust = store
            .create_note("通用", "Rust 锁粒度规范", "# Rust 锁粒度\n\n- 避免在 Mutex 锁内 await\n")
            .expect("create rust global");
        store
            .update_note_trigger(&g_rust.id, "编写 Rust 异步代码时查阅")
            .expect("trigger rust");
        store.toggle_note_pin(&g_rust.id, true).expect("pin rust global");

        let g_py = store
            .create_note("通用", "Python 虚拟环境规范", "# Python venv\n\n- 使用 uv 管理环境\n")
            .expect("create py global");
        store
            .update_note_trigger(&g_py.id, "配置 Python 项目依赖时查阅")
            .expect("trigger py");

        let g_any = store
            .create_note("通用", "Context7 最新文档查询规则", "# Context7\n\n- 先查最新文档再写配置\n")
            .expect("create any global");
        store
            .update_note_trigger(&g_any.id, "查询第三方库文档或迁移版本时查阅")
            .expect("trigger any");

        // Create a project note with a clean anchor and an exclusive symbol anchor
        let p_note = store
            .create_note(
                "my-rust-app",
                "配置加载规范",
                "# 配置加载规范\n\n- 核心配置在 `src/config.rs`，重载间隔使用 `CONFIG_RELOAD_INTERVAL`\n",
            )
            .expect("create proj note");

        // 2. Verify bootstrap_project injects Rust + universal global notes, and skips Python-only note!
        let pack = store
            .bootstrap_project(Some("my-rust-app"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap");
        assert!(pack.detected_tech_tags.contains(&"rust".to_string()));
        assert_eq!(pack.global_injected_count, 2);
        assert!(pack.pinned_rules.iter().any(|r| r.note_id == g_rust.id && r.from_global));
        assert!(pack.note_map.iter().any(|n| n.note_id == g_any.id && n.from_global));
        assert!(!pack.note_map.iter().any(|n| n.note_id == g_py.id));

        // 3. Insert dirty pending clues (dirty markdown link + deleted worktree + UUID project name)
        let _ = store.conn.execute(
            "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
             VALUES (?1, 'tspace', 'th-1', ?2, 'fix-bad-wt', '用户纠正', '配置还是写死了', '之前修改过 src/config.rs', ?3, '', 'pending', NULL, '2099-01-01 00:00:00')",
            params![
                "clue-dirty-1",
                "/tmp/my-rust-app.worktrees/fix-bad-wt",
                r#"["config.rs](file:///tmp/my-rust-app.worktrees/fix-bad-wt/src/config.rs#L1-L5)","CONFIG_RELOAD_INTERVAL","src/","Game\\?\\.shard|typeof"]"#,
            ],
        );
        let _ = store.conn.execute(
            "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
             VALUES (?1, 'tspace', 'th-2', '/tmp/acd0a035-117c-435e-9978-2c4d93d23b86', 'acd0a035-117c-435e-9978-2c4d93d23b86', '排障排错', '临时目录测试', '测试 UUID', '[\"source:tspace\"]', '', 'pending', NULL, '2026-12-03 10:00:00')",
            params!["clue-uuid-2"],
        );

        // Before hit: get_rsi_health_report silently sanitizes dirty clues (dirty_clue_count == 0)
        // and detects recurrence via symbol anchor as recall_miss
        let r1 = store.get_rsi_health_report().expect("rsi report 1");
        assert_eq!(r1.dirty_clue_count, 0);
        let rec1 = r1
            .recurring_pitfalls
            .iter()
            .find(|x| x.clue_id == "clue-dirty-1" && x.note_id == p_note.id)
            .expect("must detect recurrence via symbol anchor even with dirty markdown anchor & worktree");
        assert_eq!(rec1.recurrence_kind, "recall_miss");

        // Record a hit on p_note -> clue created_at (2099) >= last_hit_at -> must flip to post_hit_recurrence!
        store.record_note_hits(&[p_note.id.clone()]).expect("record hit");
        let r2 = store.get_rsi_health_report().expect("rsi report 2");
        assert_eq!(r2.dirty_clue_count, 0);
        let rec2 = r2
            .recurring_pitfalls
            .iter()
            .find(|x| x.clue_id == "clue-dirty-1" && x.note_id == p_note.id)
            .expect("must detect post-hit recurrence");
        assert_eq!(rec2.recurrence_kind, "post_hit_recurrence");
        assert_eq!(rec2.note_hit_count, 1);

        // Verify silent sanitization already normalized clues in SQLite
        let clues_after = store.list_clues(Some("pending")).expect("list clues after");
        let c1 = clues_after.iter().find(|c| c.id == "clue-dirty-1").unwrap();
        assert_eq!(c1.project, "my-rust-app");
        assert_eq!(
            c1.anchors,
            vec![
                "src/config.rs".to_string(),
                "CONFIG_RELOAD_INTERVAL".to_string()
            ]
        );
        let c2 = clues_after.iter().find(|c| c.id == "clue-uuid-2").unwrap();
        assert_eq!(c2.project, "通用");
        assert!(c2.anchors.is_empty());

        // Subsequent sanitize_existing_clues should report 0 changes
        let san = store.sanitize_existing_clues().expect("sanitize");
        assert_eq!(san.cleaned_anchors_count, 0);
        assert_eq!(san.reclassified_projects_count, 0);
    }

    #[test]
    fn test_rsi_stale_anchor_dismiss_and_note_update_restore() {
        let tmp = TempDirGuard::new("rsi-stale-anchor-dismiss");
        let repo_dir = tmp.path.join("screeps-bot");
        fs::create_dir_all(repo_dir.join("src/utils/pathing")).expect("mkdir repo");
        fs::write(
            repo_dir.join("src/utils/pathing/cost-matrix.ts"),
            "export const costMatrix = 1;\n",
        )
        .expect("write cost-matrix");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("screeps-bot", &repo_dir.to_string_lossy())
            .expect("bind local repo");

        // Record 2 distinct repo identities for screeps-bot with only 1 bound local dir -> multi_repo_project = true for sibling sub-repo note
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO project_identities (repo_identity, project, manual, updated_at)
                 VALUES (?1, 'screeps-bot', 1, '2026-12-05 10:00:00'), (?2, 'screeps-bot', 1, '2026-12-05 10:00:00')",
                params!["github.com/user/screeps-bot", "github.com/user/screeps-engine"],
            )
            .expect("insert project identities");

        let note_missing = store
            .create_note(
                "screeps-bot",
                "寻路工具迁移记录",
                "# 寻路工具迁移记录\n\n- 保留 `src/utils/pathing/cost-matrix.ts`，清理旧 `src/utils/utilities.ts`。\n",
            )
            .expect("create missing note");
        let _note_engine = store
            .create_note(
                "screeps-bot",
                "官方引擎 screeps-engine tick 调度",
                "# 官方引擎 screeps-engine tick 调度\n\n- 参考 `screeps-engine` 仓 `controllers/tick.js`。\n",
            )
            .expect("create engine note");
        let _note_remote = store
            .create_note(
                "screeps-bot",
                "飞牛 NAS 看板部署",
                "# 飞牛 NAS 看板部署\n\n- 通过 `ssh fnos` 更新 `dashboards-src/build_dashboards.py`。\n",
            )
            .expect("create remote note");

        let report1 = store.get_rsi_health_report().expect("report 1");
        assert_eq!(report1.stale_anchors.len(), 1);
        assert_eq!(report1.stale_anchors[0].note_id, note_missing.id);
        assert_eq!(
            report1.stale_anchors[0].missing_anchors,
            vec!["src/utils/utilities.ts".to_string()]
        );

        // Dismiss stale_anchor for note_missing -> must suppress alert
        store
            .dismiss_rsi_recurrence("stale_anchor", &note_missing.id)
            .expect("dismiss stale_anchor");
        let report2 = store.get_rsi_health_report().expect("report 2");
        assert!(
            report2.stale_anchors.is_empty(),
            "dismissed stale_anchor must not reappear: {:?}",
            report2.stale_anchors
        );

        // Updating note content via save_note clears stale_anchor dismissal and restores detection
        store
            .save_note(
                &note_missing.id,
                "寻路工具迁移记录",
                "# 寻路工具迁移记录\n\n- 现已改用 `src/utils/new-missing.ts`。\n",
                Some("更新引用路径"),
            )
            .expect("save note");
        let report3 = store.get_rsi_health_report().expect("report 3");
        assert_eq!(report3.stale_anchors.len(), 1);
        assert_eq!(
            report3.stale_anchors[0].missing_anchors,
            vec!["src/utils/new-missing.ts".to_string()]
        );

        // Dismiss again, then approve a revision proposal -> must also clear dismissal and restore detection
        store
            .dismiss_rsi_recurrence("stale_anchor", &note_missing.id)
            .expect("dismiss stale_anchor again");
        assert!(store.get_rsi_health_report().expect("report 4").stale_anchors.is_empty());

        let submit = store
            .submit_change(SubmitChangeInput {
                project: "screeps-bot".to_string(),
                kind: "修正".to_string(),
                title: "更新寻路路径".to_string(),
                scene: "测试批准提案恢复检测".to_string(),
                note_id: Some(note_missing.id.clone()),
                target_slug: None,
                before_text: Some("src/utils/new-missing.ts".to_string()),
                after_text: "src/utils/another-missing.ts".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit proposal");
        store
            .approve_proposal(&submit.proposal.id)
            .expect("approve proposal");
        let report5 = store.get_rsi_health_report().expect("report 5");
        assert_eq!(report5.stale_anchors.len(), 1);
        assert_eq!(
            report5.stale_anchors[0].missing_anchors,
            vec!["src/utils/another-missing.ts".to_string()]
        );
    }

    #[test]
    fn test_rsi_recurrence_respects_triage_and_dismiss_pair() {
        let tmp = TempDirGuard::new("rsi-triage-dismiss");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let note = store
            .create_note(
                "sevo-app",
                "主入口生命周期规范",
                "# 主入口生命周期规范\n\n- 修改 `src/main.ts` 需保留初始化顺序\n- 若涉及 `ROUTE_GARRISON_WAVE` 须校验波次上限\n",
            )
            .expect("create note");
        store
            .update_note_trigger(&note.id, "调整应用启动或主入口初始化时查阅")
            .expect("update trigger");

        // Create a managed skill so post_use_correction filtering is also verified
        let skill_dir = tmp.path.join("skills").join("pool-guard");
        fs::create_dir_all(&skill_dir).expect("mkdir skill");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: pool-guard\ndescription: \"连接池边界检查\"\n---\n# Pool Guard\n",
        )
        .expect("write skill");

        // 1. Triaged clue with empty related_note_id sharing src/main.ts (and even symbol anchor) must NEVER fall back
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES (?1, 'tspace', 'th-t1', '', 'sevo-app', '踩坑排障', '修改主入口构建脚本', '只是同文件改动', '[\"src/main.ts\",\"ROUTE_GARRISON_WAVE\"]', '', 'pending', NULL, '2026-12-04 10:00:00', 'keep', 3, '无关旧笔记', '', '')",
                params!["clue-triaged-no-rel"],
            )
            .expect("insert clue-triaged-no-rel");

        // 2. Untriaged clue sharing only file path src/main.ts must NOT false-positive either
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES (?1, 'tspace', 'th-t2', '', 'sevo-app', '踩坑排障', '仅共享入口文件', '修改 src/main.ts 样式', '[\"src/main.ts\"]', '', 'pending', NULL, '2026-12-04 10:05:00')",
                params!["clue-untriaged-path"],
            )
            .expect("insert clue-untriaged-path");

        // 3. Triaged clue with explicit related_note_id and related_skill_slug
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES (?1, 'tspace', 'th-t3', '', 'sevo-app', '用户纠正', '启动初始化顺序被破坏', '新逻辑在挂载前读取了配置，导致初始化竞态', '[\"src/main.ts\",\"ROUTE_GARRISON_WAVE\",\"src/boot.ts\"]', '', 'pending', NULL, '2026-12-04 10:10:00', 'keep', 4, '同一启动顺序竞态机制', ?2, 'pool-guard')",
                params!["clue-triaged-hit", note.id],
            )
            .expect("insert clue-triaged-hit");

        let report1 = store.get_rsi_health_report().expect("report 1");
        assert!(
            !report1
                .recurring_pitfalls
                .iter()
                .any(|r| r.clue_id == "clue-triaged-no-rel" || r.clue_id == "clue-untriaged-path"),
            "triaged empty-related and path-only clues must not trigger recurrence: {:?}",
            report1.recurring_pitfalls
        );
        let hit = report1
            .recurring_pitfalls
            .iter()
            .find(|r| r.clue_id == "clue-triaged-hit" && r.note_id == note.id)
            .expect("must include triaged related_note_id recurrence");
        assert_eq!(hit.reason, "快模型识别：同一启动顺序竞态机制");
        assert_eq!(hit.clue_summary, "新逻辑在挂载前读取了配置，导致初始化竞态");
        assert_eq!(hit.clue_signal_kind, "用户纠正");
        assert_eq!(hit.clue_priority, 4);
        assert_eq!(hit.clue_created_at, "2026-12-04 10:10:00");
        assert_eq!(
            hit.clue_anchors,
            vec!["ROUTE_GARRISON_WAVE".to_string(), "src/boot.ts".to_string()]
        );
        assert_eq!(hit.note_trigger_hint, "调整应用启动或主入口初始化时查阅");
        assert!(hit.note_excerpt.contains("ROUTE_GARRISON_WAVE"));

        assert!(
            report1
                .skill_issues
                .iter()
                .any(|s| s.slug == "pool-guard"
                    && s.issue_kind == "post_use_correction"
                    && s.related_clue_id == "clue-triaged-hit"),
            "skill post_use_correction should appear before dismiss"
        );

        // Dismiss note recurrence pair & skill recurrence pair
        store
            .dismiss_rsi_recurrence("clue-triaged-hit", &note.id)
            .expect("dismiss note recurrence");
        store
            .dismiss_rsi_recurrence("clue-triaged-hit", "pool-guard")
            .expect("dismiss skill recurrence");

        let clue_after = store.get_clue("clue-triaged-hit").expect("get clue after");
        assert_eq!(clue_after.related_note_id, "");
        assert_eq!(clue_after.related_skill_slug, "");

        let report2 = store.get_rsi_health_report().expect("report 2");
        assert!(
            !report2
                .recurring_pitfalls
                .iter()
                .any(|r| r.clue_id == "clue-triaged-hit" && r.note_id == note.id),
            "dismissed note recurrence must not reappear"
        );
        assert!(
            !report2
                .skill_issues
                .iter()
                .any(|s| s.slug == "pool-guard"
                    && s.issue_kind == "post_use_correction"
                    && s.related_clue_id == "clue-triaged-hit"),
            "dismissed skill post_use_correction must not reappear"
        );
    }

    #[test]
    fn test_normalize_git_remote_url_and_worktree_config() {
        assert_eq!(
            normalize_git_remote_url("git@github.com:zkl2333/sevo.git"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("https://github.com/ZKL2333/Sevo.git/"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("https://x-access-token:ghp_secret@github.com/zkl2333/sevo"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("ssh://git@gitlab.corp.com:2222/team/sub/KnowHub.git"),
            Some("gitlab.corp.com/team/sub/knowhub".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("git://github.com/org/repo.git"),
            Some("github.com/org/repo".to_string())
        );
        // Pure local paths must be rejected
        assert_eq!(normalize_git_remote_url("/Users/zkl2333/workspace/sevo"), None);
        assert_eq!(normalize_git_remote_url("E:\\workspace\\work\\knowhub"), None);
        assert_eq!(normalize_git_remote_url("file:///Users/zkl2333/workspace/sevo"), None);

        // Regular .git/config prefers origin over upstream, and worktree resolves main repo config
        let tmp = std::env::temp_dir().join(format!(
            "sevo-git-remote-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let main_repo = tmp.join("sevo");
        let wt_repo = tmp.join("sevo.worktrees").join("feat-x");
        fs::create_dir_all(main_repo.join(".git/worktrees/feat-x")).unwrap();
        fs::create_dir_all(&wt_repo).unwrap();
        fs::write(
            main_repo.join(".git/config"),
            "[remote \"upstream\"]\n\turl = https://github.com/other/sevo.git\n[remote \"origin\"]\n\turl = git@github.com:zkl2333/sevo.git\n",
        )
        .unwrap();
        fs::write(
            wt_repo.join(".git"),
            format!(
                "gitdir: {}\n",
                normalize_dir_path(&main_repo.join(".git/worktrees/feat-x").to_string_lossy())
            ),
        )
        .unwrap();

        assert_eq!(
            read_git_remote_identity(&main_repo),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            read_git_remote_identity(&wt_repo),
            Some("github.com/zkl2333/sevo".to_string())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_cross_machine_git_remote_identity_sync_and_resolution() {
        let base = std::env::temp_dir().join(format!(
            "sevo-cross-machine-id-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mac_data = base.join("mac-data");
        let win_data = base.join("win-data");
        let mac_sevo = base.join("mac-ws/sevo");
        let mac_danmaku = base.join("mac-ws/danmaku-web");
        let win_knowhub = base.join("win-ws/knowhub");
        let win_danmaku = base.join("win-ws/dmbushou-fe");

        for (dir, remote) in [
            (&mac_sevo, "git@github.com:zkl2333/sevo.git"),
            (&mac_danmaku, "https://gitlab.example.com/live/danmaku-web.git"),
            (&win_knowhub, "https://github.com/ZKL2333/Sevo.git"),
            (&win_danmaku, "git@gitlab.example.com:live/danmaku-web.git"),
        ] {
            fs::create_dir_all(dir.join(".git")).unwrap();
            fs::write(
                dir.join(".git/config"),
                format!("[remote \"origin\"]\n\turl = {remote}\n"),
            )
            .unwrap();
        }

        let mac_store = SevoStore::open(mac_data).expect("open mac store");
        let win_store = SevoStore::open(win_data).expect("open win store");

        // Mac binds both repos (one matching folder name `sevo`, one custom Chinese name `弹幕捕手`)
        mac_store
            .add_project_path("sevo", &mac_sevo.to_string_lossy())
            .expect("bind mac sevo");
        mac_store
            .add_project_path("弹幕捕手", &mac_danmaku.to_string_lossy())
            .expect("bind mac danmaku");
        mac_store
            .create_note("sevo", "Sevo 跨端规范", "# Sevo 跨端规范\n\n统一使用 E2EE 文案。")
            .expect("create mac note");

        // Suppose Windows previously auto-inferred `knowhub` (manual = false) and collected a pending clue under `knowhub`
        win_store
            .insert_collected_clue(
                "codex",
                Some("th-win-1"),
                Some(&win_knowhub.to_string_lossy()),
                "knowhub",
                "踩坑排障",
                "Windows 端构建排查",
                "之前在 knowhub 目录下采集的线索",
                &["src/App.tsx".to_string()],
                "",
            )
            .expect("insert win clue");
        let win_ids_before = win_store.list_project_identities().unwrap();
        assert_eq!(win_ids_before.len(), 1);
        assert_eq!(win_ids_before[0].project, "knowhub");
        assert!(!win_ids_before[0].manual);

        // Personal sync from Mac -> Windows: local paths must NOT leak, but Git remote identities MUST sync & override auto `knowhub`!
        let snapshot = mac_store.export_personal_sync_snapshot().expect("export mac snapshot");
        assert_eq!(snapshot.project_identities.len(), 2);
        win_store
            .apply_personal_sync_snapshot("MacBook Pro", &snapshot)
            .expect("apply snapshot on win");
        assert!(
            win_store.list_project_mapping_records().unwrap().is_empty(),
            "local project_mappings must never sync across machines"
        );

        // 1. Bootstrap on Windows using `win-ws/knowhub` -> resolves to `sevo` via `git_remote`!
        let pack = win_store
            .bootstrap_project(None, Some(&win_knowhub.to_string_lossy()))
            .expect("win bootstrap");
        assert_eq!(pack.resolved_project, "sevo");
        assert_eq!(pack.matched_by, "git_remote");
        assert!(pack.note_map.iter().any(|n| n.title == "Sevo 跨端规范"));

        // 2. MCP context & collector classification on Windows resolve renamed folders to canonical projects!
        assert_eq!(
            win_store.resolve_project_with_optional_path(
                None,
                Some(&win_knowhub.to_string_lossy()),
                &[]
            ),
            "sevo"
        );
        let win_identities = win_store.list_project_identities().unwrap();
        assert_eq!(
            collector::classify_project_with_context(
                &[],
                &win_identities,
                &[],
                Some(&win_danmaku.to_string_lossy())
            ),
            "弹幕捕手"
        );

        // 3. discover_git_repos on Windows marks `knowhub` & `dmbushou-fe` as auto-matched via remote identity!
        let discovered = win_store
            .discover_git_repos(Some(&base.join("win-ws").to_string_lossy()), 2)
            .expect("discover win repos");
        let disc_knowhub = discovered.iter().find(|r| r.repo_name == "knowhub").unwrap();
        assert_eq!(disc_knowhub.mapped_project.as_deref(), Some("sevo"));
        assert!(disc_knowhub.matched_by_remote);
        assert_eq!(
            disc_knowhub.remote_identity.as_deref(),
            Some("github.com/zkl2333/sevo")
        );

        // 4. sanitize_existing_clues rescues earlier `knowhub` pending clue into `sevo`!
        let san = win_store.sanitize_existing_clues().expect("sanitize win clues");
        assert_eq!(san.reclassified_projects_count, 1);
        let win_clues = win_store.list_clues(Some("pending")).unwrap();
        assert_eq!(win_clues[0].project, "sevo");

        // 5. Project-sharing scoping: exporting/applying identities for ["sevo"] must NEVER leak "弹幕捕手"!
        let scoped_export = mac_store
            .list_project_identities_for_projects(&["sevo".to_string()])
            .unwrap();
        assert_eq!(scoped_export.len(), 1);
        assert_eq!(scoped_export[0].project, "sevo");

        let peer_store = SevoStore::open(base.join("peer-data")).expect("open peer store");
        let applied = peer_store
            .apply_synced_project_identities(&snapshot.project_identities, Some(&["sevo".to_string()]))
            .unwrap();
        assert_eq!(applied, 1);
        let peer_ids = peer_store.list_project_identities().unwrap();
        assert_eq!(peer_ids.len(), 1);
        assert_eq!(peer_ids[0].project, "sevo");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_clue_triage_priority_restore_and_dual_model_automation_settings() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-triage-store-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let store = SevoStore::open(dir.clone()).expect("open test store");

        let c1 = store
            .insert_collected_clue(
                "codex",
                Some("th-1"),
                None,
                "sevo",
                "踩坑排障",
                "正在运行单元测试",
                "中间过程态播报",
                &[],
                "",
            )
            .unwrap()
            .unwrap();
        let c2 = store
            .insert_collected_clue(
                "tspace",
                Some("th-2"),
                None,
                "sevo",
                "用户纠正",
                "统一使用加密直连文案",
                "面向用户界面禁止出现 P2P",
                &[],
                "",
            )
            .unwrap()
            .unwrap();
        let c3 = store
            .insert_collected_clue(
                "codex",
                Some("th-3"),
                None,
                "sevo",
                "踩坑排障",
                "SQLite WAL 锁超时排查",
                "需要设置 busy_timeout",
                &[],
                "",
            )
            .unwrap()
            .unwrap();

        assert!(store.apply_clue_triage(&c1.id, false, 0, "过程态播报").unwrap());
        assert!(store.apply_clue_triage(&c2.id, true, 5, "持久文案规范").unwrap());
        assert!(store.apply_clue_triage(&c3.id, true, 3, "数据库锁经验").unwrap());

        let pending = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending.len(), 2);
        // Priority 5 must sort ahead of priority 3
        assert_eq!(pending[0].id, c2.id);
        assert_eq!(pending[0].triage_status, "keep");
        assert_eq!(pending[0].triage_priority, 5);
        assert_eq!(pending[0].triage_reason, "持久文案规范");
        assert_eq!(pending[1].id, c3.id);

        // Dismissed clue can be restored in one click
        let restored = store.restore_clue(&c1.id).expect("restore dismissed clue");
        assert_eq!(restored.status, "pending");
        assert_eq!(restored.triage_status, "keep");
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 3);

        // Dual-model automation settings roundtrip & clamping
        let mut settings = store.get_automation_settings().unwrap();
        settings.mode = "full_pipeline".to_string();
        settings.quality_engine_id = "codex".to_string();
        settings.quality_model = "gpt-5.4".to_string();
        settings.fast_engine_id = "antigravity".to_string();
        settings.fast_model = "gemini-2.5-flash".to_string();
        settings.max_triage_batches_per_run = 6;
        settings.min_clues_to_curate = 4;
        settings.max_curate_batches_per_run = 3;
        settings.max_pending_proposals = 12;
        store.save_automation_settings(&settings).unwrap();

        let reloaded = store.get_automation_settings().unwrap();
        assert_eq!(reloaded.mode, "full_pipeline");
        assert_eq!(reloaded.quality_engine_id, "codex");
        assert_eq!(reloaded.quality_model, "gpt-5.4");
        assert_eq!(reloaded.fast_engine_id, "antigravity");
        assert_eq!(reloaded.fast_model, "gemini-2.5-flash");
        assert_eq!(reloaded.max_triage_batches_per_run, 6);
        assert_eq!(reloaded.min_clues_to_curate, 4);
        assert_eq!(reloaded.max_curate_batches_per_run, 3);
        assert_eq!(reloaded.max_pending_proposals, 12);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_natural_language_recall_memories_ranking_and_noise_floor() {
        let tmp = TempDirGuard::new("recall-engine");
        let store = SevoStore::open(tmp.path.join("sevo-data")).unwrap();

        let n_pay = store
            .create_note(
                "支付中心",
                "回调幂等锁红线",
                "# 回调幂等锁红线\n\n处理支付回调必须先按 trade_no 加分布式锁，严禁覆盖 PAID 终态。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_pay.id, true).unwrap();
        store
            .create_note(
                "前端工具",
                "样式构建说明",
                "# 样式构建说明\n\n使用 Tailwind CSS v4 构建组件样式。\n",
            )
            .unwrap();
        store
            .add_habit("禁止使用 npm install，统一改用 pnpm install")
            .unwrap();

        // 1. Natural language conversational query with filler words still hits high-signal note
        let res = store
            .recall_memories(
                "帮我看一下支付中心回调里 trade_no 幂等锁为什么报错了",
                Some("支付中心"),
                None,
                None,
                5,
                true,
            )
            .unwrap();
        assert!(!res.items.is_empty());
        assert_eq!(res.items[0].id, n_pay.id);
        assert!(res.items[0].score >= 0.5);

        // Hit counter incremented
        let after_read = store.read_note(&n_pay.id).unwrap();
        assert_eq!(after_read.hit_count, 1);

        // 2. Habit matching works on natural language query
        let res_habit = store
            .recall_memories("请帮我把脚本里的 npm 依赖命令统一一下", None, None, None, 5, false)
            .unwrap();
        assert!(res_habit
            .matched_habits
            .iter()
            .any(|h| h.contains("pnpm install")));

        // 3. Unrelated short chatter returns empty (noise floor)
        let res_noise = store
            .recall_memories("好的谢谢继续", None, None, None, 5, false)
            .unwrap();
        assert!(res_noise.items.is_empty());

        // 4. Consecutive identical background error logs fold into a single entry with repeat count
        let mk_err_log = |id: &str, trigger: &str, finished_at: &str| AutomationRunLog {
            id: id.to_string(),
            started_at: "2026-12-04 20:00:00".to_string(),
            finished_at: finished_at.to_string(),
            trigger: trigger.to_string(),
            ok: false,
            summary: "快模型初筛失败：连接超时".to_string(),
            scanned_added: 0,
            triaged_kept: 0,
            triaged_dismissed: 0,
            proposals_created: 0,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: String::new(),
            quality_engine_used: String::new(),
            error: "快模型初筛失败：连接超时".to_string(),
        };
        store.append_automation_run_log(mk_err_log("r1", "auto", "2026-12-04 20:00:05")).unwrap();
        store.append_automation_run_log(mk_err_log("r2", "auto", "2026-12-04 20:15:05")).unwrap();
        let folded = store
            .append_automation_run_log(mk_err_log("r3", "auto", "2026-12-04 20:30:05"))
            .unwrap();
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].finished_at, "2026-12-04 20:30:05");
        assert!(folded[0].error.contains("连续 3 次"));

        // Manual run always appends a distinct entry
        let after_manual = store
            .append_automation_run_log(mk_err_log("r4", "manual", "2026-12-04 20:31:00"))
            .unwrap();
        assert_eq!(after_manual.len(), 2);
    }

    #[test]
    fn test_trigger_hint_protection_anchor_warnings_and_sandbox_home_backtrack() {
        let tmp = TempDirGuard::new("v050-store");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. trigger_hint protection when appending (before_text empty) vs rewriting (before_text non-empty)
        let note = store
            .create_note(
                "ModelDial",
                "模型调用与计费规范",
                "# 模型调用与计费规范\n\n- 请求头必须携带 X-Dial-Key\n",
            )
            .unwrap();
        store
            .update_note_trigger(&note.id, "开发或排查 ModelDial 模型调用与计费问题时查阅")
            .unwrap();

        let append_prop = store
            .submit_change(SubmitChangeInput {
                project: "ModelDial".to_string(),
                kind: "修正".to_string(),
                title: "补充单行日志字段".to_string(),
                scene: "局部追加".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "- 计费回调记录 trace_id".to_string(),
                trigger_hint: Some("排查计费回调 trace_id 时".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap();
        let approved_append = store.approve_proposal(&append_prop.proposal.id).unwrap();
        assert_eq!(
            approved_append.updated_note.trigger_hint,
            "开发或排查 ModelDial 模型调用与计费问题时查阅",
            "local append must NOT narrow existing custom trigger_hint"
        );

        let rewrite_prop = store
            .submit_change(SubmitChangeInput {
                project: "ModelDial".to_string(),
                kind: "修正".to_string(),
                title: "重构模型调用与计费规范".to_string(),
                scene: "整段重构".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 请求头必须携带 X-Dial-Key".to_string()),
                after_text: "- 请求头携带 X-Dial-Key 并校验配额".to_string(),
                trigger_hint: Some("开发 ModelDial 模型调用、配额与计费回调时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap();
        let approved_rewrite = store.approve_proposal(&rewrite_prop.proposal.id).unwrap();
        assert_eq!(
            approved_rewrite.updated_note.trigger_hint,
            "开发 ModelDial 模型调用、配额与计费回调时查阅"
        );

        // 2. evaluate_self_check warns on missing source path anchor without failing all_passed
        let repo_dir = tmp.path.join("zhengdian-repo");
        fs::create_dir_all(repo_dir.join("ios/Sources")).unwrap();
        fs::write(repo_dir.join("ios/Sources/Foo.swift"), "struct Foo {}").unwrap();
        store
            .add_project_path("zhengdian", &repo_dir.to_string_lossy())
            .unwrap();

        let bad_anchor_sub = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "新增".to_string(),
                title: "iOS 视图生命周期规范".to_string(),
                scene: "验证锚点前缀提示".to_string(),
                note_id: None,
                target_slug: Some("ios-lifecycle".to_string()),
                before_text: None,
                after_text: "- 页面状态重置位于 `Sources/Foo.swift`，请勿直接修改".to_string(),
                trigger_hint: Some("修改 zhengdian iOS 视图状态时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap();
        assert!(bad_anchor_sub.self_check.all_passed);
        assert!(
            !bad_anchor_sub.self_check.warnings.is_empty()
                && bad_anchor_sub.self_check.warnings[0].contains("Sources/Foo.swift"),
            "expected warning for missing anchor prefix, got: {:?}",
            bad_anchor_sub.self_check.warnings
        );

        // Correct prefixed path produces zero warnings
        let good_anchor_sub = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "新增".to_string(),
                title: "iOS 视图规范完整路径".to_string(),
                scene: "验证完整路径无告警".to_string(),
                note_id: None,
                target_slug: Some("ios-lifecycle-ok".to_string()),
                before_text: None,
                after_text: "- 页面状态重置位于 `ios/Sources/Foo.swift`，请勿直接修改".to_string(),
                trigger_hint: Some("修改 zhengdian iOS 视图状态时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap();
        assert!(good_anchor_sub.self_check.warnings.is_empty());

        // 3. Isolated sandbox HOME backtracks to real user ~/.sevo when sandbox db is absent
        let agy_sandbox_home =
            Path::new("/Users/alice/.canvas-dev/data/agent-accounts/antigravity/acct_1/home");
        assert_eq!(
            extract_real_user_home_candidate(agy_sandbox_home),
            Some(PathBuf::from("/Users/alice"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new("/home/bob/.sandbox/home")),
            Some(PathBuf::from("/home/bob"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new(r"C:\Users\carol\.canvas-dev\home")),
            Some(PathBuf::from("C:/Users/carol"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new("/Users/alice")),
            None
        );

        let resolved_backtrack = resolve_data_dir_from_home_with(agy_sandbox_home, |db| {
            db == Path::new("/Users/alice/.sevo/sevo.db")
        });
        assert_eq!(resolved_backtrack, PathBuf::from("/Users/alice/.sevo"));

        // If sandbox itself has sevo.db, use sandbox directly
        let resolved_direct = resolve_data_dir_from_home_with(agy_sandbox_home, |db| {
            db == agy_sandbox_home.join(".sevo/sevo.db")
                || db == Path::new("/Users/alice/.sevo/sevo.db")
        });
        assert_eq!(resolved_direct, agy_sandbox_home.join(".sevo"));
    }

    #[test]
    fn test_v060_whole_note_delete_proposal_dismiss_feedback_and_causal_recurrence() {
        let tmp = TempDirGuard::new("v060-store");
        let data_dir = tmp.path.join("sevo-data");
        let repo_dir = tmp.path.join("sevo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        store
            .add_project_path("sevo", &repo_dir.to_string_lossy())
            .unwrap();

        // 1. Whole-note DELETE proposal (`kind == "清理"`, empty `after_text`) passes self-check,
        //    records revision backup, deletes disk file + notes + FTS, and returns placeholder
        let obsolete = store
            .create_note(
                "sevo",
                "已废弃旧同步方案",
                "# 已废弃旧同步方案\n\n- 旧方案已由 v0.6.0 新机制取代\n",
            )
            .unwrap();
        let obsolete_path = PathBuf::from(&obsolete.file_path);
        assert!(obsolete_path.is_file());

        let del_sub = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理已废弃旧同步方案".to_string(),
                scene: "新机制已完全替代旧同步方案".to_string(),
                note_id: Some(obsolete.id.clone()),
                target_slug: None,
                before_text: Some(obsolete.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("delete cleanup proposal should pass self-check");
        assert!(del_sub.self_check.all_passed);

        let approved_del = store
            .approve_proposal(&del_sub.proposal.id)
            .expect("approve delete cleanup");
        assert_eq!(approved_del.proposal.status, "approved");
        assert!(!obsolete_path.exists(), "disk markdown must be deleted");
        assert!(store.read_note(&obsolete.id).is_err(), "notes row must be deleted");
        assert!(store
            .search_notes(Some("已废弃旧同步方案"), Some("personal"), Some("sevo"))
            .unwrap()
            .is_empty());
        // Revision backup preserved
        let rev_count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM revisions WHERE note_id = ?1",
                params![obsolete.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(rev_count >= 2, "backup revision must be recorded before deletion");
        // Idempotent re-approve succeeds cleanly with placeholder
        let re_approved = store.approve_proposal(&del_sub.proposal.id).unwrap();
        assert!(re_approved.updated_note.content.contains("已清理移除过时笔记"));

        // 2. dismiss_proposal persists into dismissal_feedback without duplicating identical entries
        let noisy_prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "单次测试日志噪音".to_string(),
                scene: "临时单次调试日志".to_string(),
                note_id: None,
                target_slug: Some("temp-noise-note".to_string()),
                before_text: None,
                after_text: "- 临时调试日志输出".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap();
        store.dismiss_proposal(&noisy_prop.proposal.id).unwrap();
        let feedback = store.list_dismissal_feedback(10).unwrap();
        assert!(feedback
            .iter()
            .any(|f| f.title == "单次测试日志噪音" && f.kind == "提案·新增"));

        // 3. Causal ledger marks clue sharing core anchor with session-injected note as post_hit_recurrence
        let live_note = store
            .create_note(
                "sevo",
                "构建脚本路径规范",
                "# 构建脚本路径规范\n\n- 严禁遗漏 `src-tauri/src/build_checks.rs` 的特性校验。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&live_note.id, "修改 Rust 构建配置时查阅")
            .unwrap();
        // Also ensure pinned/hit_count alone isn't required when session ledger recorded injection
        assert_eq!(store.read_note(&live_note.id).unwrap().hit_count, 0);

        let clue = store
            .insert_collected_clue(
                "claude",
                Some("conv-causal-99"),
                Some(&repo_dir.to_string_lossy()),
                "sevo",
                "用户纠正",
                "用户纠正：不要漏掉 src-tauri/src/build_checks.rs 特性检查",
                "本场虽然提醒过构建规范但仍踩坑",
                &["src-tauri/src/build_checks.rs".to_string()],
                "用户：不要漏掉 src-tauri/src/build_checks.rs",
            )
            .unwrap()
            .unwrap();
        store
            .record_clue_injected_notes(&clue.id, &[live_note.id.clone()])
            .unwrap();

        let report = store.get_rsi_health_report().expect("rsi health report");
        let rec = report
            .recurring_pitfalls
            .iter()
            .find(|r| r.clue_id == clue.id && r.note_id == live_note.id)
            .expect("causal recurrence must be detected");
        assert_eq!(rec.recurrence_kind, "post_hit_recurrence");
        assert!(rec.reason.contains("本场会话已注入该笔记"));
    }

    #[test]
    fn test_personal_sync_tombstones_block_resurrection_and_propagate_deletion() {
        let tmp_a = TempDirGuard::new("tombstone-node-a");
        let tmp_b = TempDirGuard::new("tombstone-node-b");
        let store_a = SevoStore::open(tmp_a.path.clone()).expect("open node a");
        let store_b = SevoStore::open(tmp_b.path.clone()).expect("open node b");

        let note_keep = store_a
            .create_note(
                "zhengdian",
                "架构约定",
                "# 架构约定\n\n- 模块边界保持清晰。\n",
            )
            .expect("create note_keep");
        let note_del = store_a
            .create_note(
                "zhengdian",
                "旧同步方案",
                "# 旧同步方案\n\n- 待删除旧笔记。\n",
            )
            .expect("create note_del");

        // Initial sync A -> B
        let snap_init = store_a.export_personal_sync_snapshot().expect("export init");
        let rep_init = store_b
            .apply_personal_sync_snapshot("NodeA", &snap_init)
            .expect("apply init on B");
        assert_eq!(rep_init.added_notes, 2);

        // 1. Node A deletes `note_del` and renames `zhengdian` -> `整点`
        store_a.delete_note(&note_del.id).expect("delete note_del on A");
        store_a
            .rename_project("zhengdian", "整点")
            .expect("rename project on A");

        // Ensure old un-upgraded snapshot from Node B (deleted_notes: vec![]) cannot resurrect old notes on Node A
        let mut legacy_snap_b = store_b.export_personal_sync_snapshot().expect("export B");
        legacy_snap_b.deleted_notes.clear();
        let rep_legacy = store_a
            .apply_personal_sync_snapshot("LegacyNodeB", &legacy_snap_b)
            .expect("apply legacy B on A");
        assert_eq!(rep_legacy.added_notes, 0, "legacy snapshot must not resurrect deleted/renamed notes");
        assert!(
            store_a
                .search_notes(None, Some("personal"), Some("zhengdian"))
                .unwrap()
                .is_empty(),
            "zhengdian notes must remain absent on A"
        );

        // 2. Export Node A snapshot with tombstones and apply to Node B -> B backs up and deletes stale notes
        let snap_a_tomb = store_a.export_personal_sync_snapshot().expect("export A tombstones");
        assert!(
            snap_a_tomb
                .deleted_notes
                .iter()
                .any(|t| t.project == "zhengdian" && t.slug == note_del.slug),
            "deleted note tombstone must be exported"
        );
        assert!(
            snap_a_tomb
                .deleted_notes
                .iter()
                .any(|t| t.project == "zhengdian" && t.slug == note_keep.slug),
            "renamed note old key tombstone must be exported"
        );

        let rep_b = store_b
            .apply_personal_sync_snapshot("NodeA", &snap_a_tomb)
            .expect("apply tombstones on B");
        assert_eq!(rep_b.deleted_notes, 2, "B must delete both stale zhengdian notes");
        assert_eq!(rep_b.added_notes, 1, "B must receive renamed note under 整点");
        assert!(
            store_b
                .search_notes(None, Some("personal"), Some("zhengdian"))
                .unwrap()
                .is_empty(),
            "B must have no lingering zhengdian notes"
        );
        let b_整点 = store_b
            .search_notes(None, Some("personal"), Some("整点"))
            .unwrap();
        assert_eq!(b_整点.len(), 1);
        assert_eq!(b_整点[0].title, "架构约定");

        let backup_dir_b = tmp_b.path.join("backups").join("deleted-notes");
        assert!(
            fs::read_dir(&backup_dir_b)
                .map(|rd| rd.filter_map(|e| e.ok()).count() >= 2)
                .unwrap_or(false),
            "Node B must archive deleted notes into backups/deleted-notes"
        );

        // 3. Re-creating or saving a note clears tombstone, and strictly newer remote edit overrides older tombstone
        store_a
            .record_personal_note_tombstone("整点", "reborn-note", "old-hash", "2020-01-01 00:00:00")
            .expect("record old tombstone");
        let newer_remote_snap = PersonalSyncSnapshot {
            device_name: "NodeB".to_string(),
            notes: vec![PersonalSyncNote {
                project: "整点".to_string(),
                slug: "reborn-note".to_string(),
                title: "重生笔记".to_string(),
                content: "# 重生笔记\n\n- 删后远程有更新。\n".to_string(),
                content_hash: content_hash("# 重生笔记\n\n- 删后远程有更新。\n"),
                trigger_hint: "测试".to_string(),
                pinned: false,
                version: 2,
                updated_at: "2099-01-01 00:00:00".to_string(),
                revision_hashes: vec![],
            }],
            habits: vec![],
            project_identities: vec![],
            deleted_notes: vec![],
        };
        let rep_reborn = store_a
            .apply_personal_sync_snapshot("NodeB", &newer_remote_snap)
            .expect("apply newer remote note");
        assert_eq!(rep_reborn.added_notes, 1);

        // 4. Local note newer than incoming remote tombstone with different content is preserved
        let stale_remote_tomb_snap = PersonalSyncSnapshot {
            device_name: "NodeB".to_string(),
            notes: vec![],
            habits: vec![],
            project_identities: vec![],
            deleted_notes: vec![PersonalSyncTombstone {
                project: "整点".to_string(),
                slug: "reborn-note".to_string(),
                deleted_at: "2020-01-01 00:00:00".to_string(),
                content_hash: "different-old-hash".to_string(),
            }],
        };
        let rep_keep_local = store_a
            .apply_personal_sync_snapshot("NodeB", &stale_remote_tomb_snap)
            .expect("apply stale remote tombstone");
        assert_eq!(rep_keep_local.deleted_notes, 0);
        assert!(
            !store_a
                .search_notes(Some("重生笔记"), Some("personal"), Some("整点"))
                .unwrap()
                .is_empty(),
            "newer local note must survive older remote tombstone"
        );
    }

    #[test]
    fn test_deleted_worktree_recovery_and_canonicalize_project_alias() {
        let tmp = TempDirGuard::new("wt-alias-canon");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let main_repo = tmp.path.join("zhengdian");
        fs::create_dir_all(&main_repo).unwrap();

        // 1. Path mapping `/tmp/.../zhengdian -> 整点` resolves deleted worktree & explicit alias
        store
            .add_project_path("整点", &main_repo.to_string_lossy())
            .expect("bind zhengdian to 整点");
        let deleted_wt = tmp
            .path
            .join("zhengdian.worktrees")
            .join("feat-tf")
            .to_string_lossy()
            .to_string();
        assert!(!Path::new(&deleted_wt).exists());

        let mappings = store.list_project_mapping_records().unwrap();
        let identities = store.list_project_identities().unwrap();
        assert_eq!(
            resolve_project_for_paths_with_identities(&mappings, &identities, &[deleted_wt.clone()]),
            "整点"
        );
        assert_eq!(
            store.resolve_project_with_optional_path(None, Some(&deleted_wt), &[]),
            "整点"
        );
        assert_eq!(
            store.resolve_project_with_optional_path(Some("zhengdian"), None, &[]),
            "整点"
        );
        assert_eq!(store.resolve_project_for_cwd(Some(&deleted_wt)), "整点");
        assert_eq!(
            store
                .bootstrap_project(Some("zhengdian"), None)
                .unwrap()
                .resolved_project,
            "整点"
        );
        assert_eq!(
            store
                .bootstrap_project(None, Some(&deleted_wt))
                .unwrap()
                .resolved_project,
            "整点"
        );

        // 2. Synced Git remote identity `github.com/zkl2333/zhengdian -> 整点` canonicalizes without local path mapping
        let remote_only_identities = vec![SyncProjectIdentity {
            repo_identity: "github.com/zkl2333/zhengdian".to_string(),
            project: "整点".to_string(),
            manual: true,
            updated_at: "2026-12-05 12:00:00".to_string(),
        }];
        assert_eq!(
            canonicalize_project_alias("zhengdian", &[], &remote_only_identities),
            "整点"
        );
        assert_eq!(
            canonicalize_project_alias("ZHENGDIAN", &[], &remote_only_identities),
            "整点"
        );
        assert_eq!(
            resolve_project_for_paths_with_identities(
                &[],
                &remote_only_identities,
                &["/nonexistent/ws/zhengdian.worktrees/fix-1".to_string()]
            ),
            "整点"
        );

        // 3. Generic names & short (<4 chars) names must NOT be falsely merged via remote leaf
        let generic_identities = vec![
            SyncProjectIdentity {
                repo_identity: "github.com/org/core".to_string(),
                project: "核心引擎".to_string(),
                manual: true,
                updated_at: "2026-12-05 12:00:00".to_string(),
            },
            SyncProjectIdentity {
                repo_identity: "github.com/org/api".to_string(),
                project: "网关".to_string(),
                manual: true,
                updated_at: "2026-12-05 12:00:00".to_string(),
            },
        ];
        assert_eq!(
            canonicalize_project_alias("core", &[], &generic_identities),
            "core"
        );
        assert_eq!(
            canonicalize_project_alias("api", &[], &generic_identities),
            "api"
        );
        assert_eq!(
            canonicalize_project_alias("通用", &mappings, &remote_only_identities),
            "通用"
        );
        assert_eq!(
            canonicalize_project_alias("", &mappings, &remote_only_identities),
            ""
        );
    }

    #[test]
    fn test_startup_migration_v063_retires_fragments_idempotently() {
        let tmp = TempDirGuard::new("migration-v063");
        let data_dir = tmp.path.clone();

        // 1. Initialize store, then reset migration flag & seed legacy pre-v0.6.3 state
        let store = SevoStore::open(data_dir.clone()).expect("open initial store");
        store
            .conn
            .execute(
                "DELETE FROM settings WHERE key = 'migration_v063_retire_fragments_v1'",
                [],
            )
            .unwrap();

        // (1) Legacy 仓库规则 pending clue + pending proposal linked only to 仓库规则 clues
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES ('prop-repo-1', 'create', '旧仓库规则提案', 'sevo', '', 'repo-rule', 'ctx', '', 'after', 'after', '', 'pending', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-repo-linked', 'cursor_and_repo_rules', 'repo:1', 'sevo', '仓库规则', '仓库规则提案源线索', 'summary', '[\"AGENTS.md\"]', 'snippet', 'converted', 'prop-repo-1', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-repo-pending', 'cursor_and_repo_rules', 'repo:2', 'sevo', '仓库规则', '待审仓库规则线索', 'summary', '[\"CLAUDE.md\"]', 'snippet', 'pending', NULL, '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();

        // (2) Legacy fragmented zcode_memory /memory/foo.md clue + cursor (and Windows backslash variant)
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-zcode-frag', 'zcode_memory', 'memhash:oldfrag1', 'sevo', '外部记忆', 'ZCode 记忆：背景', 'summary', '[\"~/.zcode/cli/memories/projects/sevo/memory/foo.md\"]', 'snippet', 'pending', NULL, '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO source_cursors (source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at)
                 VALUES ('zcode_memory', '/Users/demo/.zcode/cli/memories/projects/sevo/memory/foo.md', 1000, 128, 0, '{}', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        // Global AGENTS.md cursor (not under /memory/) must be preserved
        store
            .conn
            .execute(
                "INSERT INTO source_cursors (source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at)
                 VALUES ('zcode_memory', '/Users/demo/.zcode/AGENTS.md', 1000, 64, 0, '{}', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();

        // (3) Normal tspace/mcp session clue & pending proposal must remain untouched
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES ('prop-sess-1', 'create', '正常会话提案', 'sevo', '', 'normal-fix', 'ctx', '', 'after', 'after', '', 'pending', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-tspace-ok', 'tspace', 'tspace:1', 'sevo', '踩坑排障', '正常排障线索', 'summary', '[\"src/store.rs\"]', 'snippet', 'pending', NULL, '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-mcp-linked', 'mcp', 'mcp:1', 'sevo', '用户纠正', '正常 MCP 线索', 'summary', '[\"src/lib.rs\"]', 'snippet', 'converted', 'prop-sess-1', '2026-12-01 00:00:00')",
                [],
            )
            .unwrap();
        drop(store);

        // 2. Reopen store -> triggers startup migration automatically
        let migrated = SevoStore::open(data_dir.clone()).expect("reopen triggers migration");
        assert_eq!(
            migrated
                .get_setting("migration_v063_retire_fragments_v1", "")
                .unwrap(),
            "1"
        );

        let proposals = migrated.list_proposals().unwrap();
        assert!(
            !proposals.iter().any(|p| p.id == "prop-repo-1"),
            "dismissed proposal must be hidden from list_proposals()"
        );
        let (repo_prop, _, _) = migrated.get_proposal_raw("prop-repo-1").unwrap();
        assert_eq!(repo_prop.status, "dismissed");
        assert_eq!(
            repo_prop.reject_reason.as_deref(),
            Some("版本升级自动归档：仓库静态规则不再重复抄录")
        );
        let sess_prop = proposals.iter().find(|p| p.id == "prop-sess-1").unwrap();
        assert_eq!(sess_prop.status, "pending");

        let all_clues = migrated.list_clues(Some("all")).unwrap();
        let repo_pending = all_clues.iter().find(|c| c.id == "clue-repo-pending").unwrap();
        assert_eq!(repo_pending.status, "dismissed");
        assert_eq!(repo_pending.triage_status, "dismissed");
        assert_eq!(
            repo_pending.triage_reason,
            "版本升级自动归档：仓库静态规则不再重复抄录"
        );

        let frag_clue = all_clues.iter().find(|c| c.id == "clue-zcode-frag").unwrap();
        assert_eq!(frag_clue.status, "dismissed");
        assert_eq!(frag_clue.triage_status, "dismissed");
        assert_eq!(
            frag_clue.triage_reason,
            "版本升级自动归档：旧版切碎的主题记忆卡已改为整卡采集"
        );

        let normal_clue = all_clues.iter().find(|c| c.id == "clue-tspace-ok").unwrap();
        assert_eq!(normal_clue.status, "pending");

        assert!(migrated
            .get_source_cursor(
                "zcode_memory",
                "/Users/demo/.zcode/cli/memories/projects/sevo/memory/foo.md"
            )
            .unwrap()
            .is_none());
        assert!(migrated
            .get_source_cursor("zcode_memory", "/Users/demo/.zcode/AGENTS.md")
            .unwrap()
            .is_some());

        // 3. Insert a new whole-card zcode_memory clue after migration and reopen -> idempotent, must NOT dismiss new clue
        migrated
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-zcode-whole', 'zcode_memory', 'memhash:whole1', 'sevo', '外部记忆', 'ZCode 记忆：foo', 'summary', '[\"~/.zcode/cli/memories/projects/sevo/memory/foo.md\"]', 'whole card body', 'pending', NULL, '2026-12-05 00:00:00')",
                [],
            )
            .unwrap();
        drop(migrated);

        let reopened_again = SevoStore::open(data_dir).expect("second reopen is idempotent");
        let after_clues = reopened_again.list_clues(Some("pending")).unwrap();
        let whole_clue = after_clues
            .iter()
            .find(|c| c.id == "clue-zcode-whole")
            .expect("new whole-card clue must survive second open");
        assert_eq!(whole_clue.status, "pending");
    }

    #[test]
    fn test_submit_change_supersedes_existing_pending_proposal_for_same_note() {
        let tmp = TempDirGuard::new("submit-supersede-same-note");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let note = store
            .create_note(
                "sevo",
                "共享状态规范",
                "# 共享状态规范\n\n- 旧片段：使用 `src/old.rs` 处理状态。\n",
            )
            .expect("create note");

        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES
                 ('clue-sup-1', 'mcp', 'th-1', 'sevo', '踩坑排障', '线索1', 'summary1', '[\"src/old.rs\"]', '', 'pending', NULL, '2026-12-01 00:00:00'),
                 ('clue-sup-2', 'mcp', 'th-2', 'sevo', '用户纠正', '线索2', 'summary2', '[\"src/new.rs\"]', '', 'pending', NULL, '2026-12-02 00:00:00')",
                [],
            )
            .unwrap();

        let first = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "第一版修订".to_string(),
                scene: "首次发现路径变化".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 旧片段：使用 `src/old.rs` 处理状态。".to_string()),
                after_text: "- 新片段：使用 `src/mid.rs` 处理状态。".to_string(),
                trigger_hint: Some("排查状态同步时查阅".to_string()),
                force_draft: None,
                source_clue_ids: Some(vec!["clue-sup-1".to_string()]),
                summary_points: None,
            })
            .expect("first submit_change");
        assert_eq!(first.proposal.revision_count, 0);

        let second = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "第二版清理".to_string(),
                scene: "确认整篇机制已废弃".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: String::new(),
                trigger_hint: None,
                force_draft: None,
                source_clue_ids: Some(vec!["clue-sup-2".to_string()]),
                summary_points: None,
            })
            .expect("second submit_change supersedes in-place");

        assert_eq!(second.proposal.id, first.proposal.id);
        assert_eq!(second.self_check.proposal_id, first.proposal.id);
        assert_eq!(second.proposal.revision_count, 1);
        assert_eq!(second.proposal.kind, "清理");
        assert_eq!(second.proposal.title, "第二版清理");

        let pending: Vec<Proposal> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .collect();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, first.proposal.id);

        assert_eq!(
            store.get_clue("clue-sup-1").unwrap().proposal_id.as_deref(),
            Some(first.proposal.id.as_str())
        );
        assert_eq!(
            store.get_clue("clue-sup-2").unwrap().proposal_id.as_deref(),
            Some(first.proposal.id.as_str())
        );
    }

    #[test]
    fn test_approve_proposal_retires_stale_sibling_drafts_and_startup_migration_v065() {
        let tmp = TempDirGuard::new("approve-retire-and-v065");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        let note1 = store
            .create_note(
                "sevo",
                "笔记一",
                "# 笔记一\n\n第一段旧内容 alpha。\n第二段保留内容 beta。\n",
            )
            .expect("create note1");

        // Simulate legacy DB with two pending 修正 proposals targeting note1
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES
                 ('prop-legacy-a', '修正', '提案A', 'sevo', ?1, '', 'ctxA', '第一段旧内容 alpha。', '第一段新内容 alpha2。', '', '', 'pending', '2026-12-01 00:00:00'),
                 ('prop-legacy-b', '修正', '提案B', 'sevo', ?1, '', 'ctxB', '第一段旧内容 alpha。', '第一段新内容 alpha3。', '', '', 'pending', '2026-12-01 00:01:00')",
                params![note1.id],
            )
            .unwrap();

        store
            .approve_proposal("prop-legacy-a")
            .expect("approve prop-legacy-a");

        // Sibling prop-legacy-b relied on old before_text that no longer matches -> auto-deleted
        let remaining_after_approve: Vec<Proposal> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .collect();
        assert!(remaining_after_approve.is_empty());

        // Now test startup migration v0.6.5 retiring stale pending 修正 whose target note already advanced
        let note2 = store
            .create_note("sevo", "笔记二", "# 笔记二\n\n最新正文 v2。\n")
            .expect("create note2");
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-12-05 12:00:00' WHERE id = ?1",
                params![note2.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES
                 ('prop-stale-v065', '修正', '过时修正', 'sevo', ?1, '', 'ctx', '已被替换的旧内容 v1', '新内容', '', '', 'pending', '2026-12-01 00:00:00'),
                 ('prop-dismissed-v065', '新增', '历史忽略', 'sevo', '', 'old-dismissed', 'ctx', '', 'body', '', '', 'dismissed', '2026-12-01 00:00:00')",
                params![note2.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "DELETE FROM settings WHERE key = 'migration_v065_retire_stale_duplicate_proposals_v1'",
                [],
            )
            .unwrap();
        drop(store);

        let reopened = SevoStore::open(data_dir).expect("reopen triggers v065 migration");
        assert_eq!(
            reopened
                .get_setting("migration_v065_retire_stale_duplicate_proposals_v1", "")
                .unwrap(),
            "1"
        );
        assert!(reopened.get_proposal_raw("prop-stale-v065").is_err());
        assert!(reopened.get_proposal_raw("prop-dismissed-v065").is_err());
    }

    #[test]
    fn test_rsi_health_report_hides_items_with_pending_proposals() {
        let tmp = TempDirGuard::new("rsi-hide-pending");
        let repo_dir = tmp.path.join("demo-repo");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir repo");
        fs::write(repo_dir.join("src/existing.rs"), "pub fn ok() {}\n").expect("write existing");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-repo", &repo_dir.to_string_lossy())
            .expect("bind repo");

        let note = store
            .create_note(
                "demo-repo",
                "锚点失效笔记",
                "# 锚点失效笔记\n\n- 请参考 `src/missing_module.rs` 与 `src/existing.rs`。\n",
            )
            .expect("create note");

        let report_before = store.get_rsi_health_report().expect("report before");
        assert!(
            report_before
                .stale_anchors
                .iter()
                .any(|item| item.note_id == note.id),
            "stale anchor should appear before pending proposal exists"
        );

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "demo-repo".to_string(),
                kind: "修正".to_string(),
                title: "更新失效路径".to_string(),
                scene: "修复引用路径".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 请参考 `src/missing_module.rs` 与 `src/existing.rs`。".to_string()),
                after_text: "- 请参考 `src/existing.rs`。".to_string(),
                trigger_hint: None,
                force_draft: None,
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit pending proposal");

        let report_while_pending = store.get_rsi_health_report().expect("report while pending");
        assert!(
            !report_while_pending
                .stale_anchors
                .iter()
                .any(|item| item.note_id == note.id),
            "stale anchor must be hidden while pending proposal targets the note"
        );

        store
            .dismiss_proposal(&submitted.proposal.id)
            .expect("dismiss pending proposal");
        let report_after_dismiss = store.get_rsi_health_report().expect("report after dismiss");
        assert!(report_after_dismiss
            .stale_anchors
            .iter()
            .any(|item| item.note_id == note.id),
            "stale anchor must reappear after pending proposal is dismissed"
        );
    }

    #[test]
    fn test_whole_note_rewrite_approve_and_migration_v066_sync_h1_title() {
        let tmp = TempDirGuard::new("v066-sync-h1-title");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        let note = store
            .create_note(
                "zhengdian",
                "整点 Vercel 旧部署说明",
                "# 整点 Vercel 旧部署说明\n\n- 旧配置在 `web/vercel.json`。\n",
            )
            .expect("create note");

        let rewrite_after = "# 整点公开站 1Panel 部署与 R2 下载\n\n- 改为 OpenResty 与 1Panel 部署。\n";
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "修正".to_string(),
                title: "整点公开站 1Panel 部署与 R2 下载".to_string(),
                scene: "整篇迁移为 1Panel 与 R2 部署文档".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some(note.content.clone()),
                after_text: rewrite_after.to_string(),
                trigger_hint: Some("部署整点公开站时查阅".to_string()),
                force_draft: None,
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit whole-note rewrite");

        let approved = store
            .approve_proposal(&submitted.proposal.id)
            .expect("approve whole-note rewrite");
        assert_eq!(approved.updated_note.title, "整点公开站 1Panel 部署与 R2 下载");

        let hits = store
            .search_notes(Some("1Panel 部署"), Some("personal"), Some("zhengdian"))
            .expect("search updated title in fts");
        assert!(
            hits.iter().any(|h| h.id == note.id && h.title == "整点公开站 1Panel 部署与 R2 下载"),
            "FTS and note title should reflect new H1 heading after whole-note rewrite"
        );

        let legacy = store
            .create_note(
                "zhengdian",
                "遗留旧标题",
                "# 对齐后的新标题\n\n- 正文内容。\n",
            )
            .expect("create legacy note");
        store
            .conn
            .execute(
                "UPDATE notes SET title = '遗留旧标题' WHERE id = ?1",
                params![legacy.id],
            )
            .expect("simulate lagging DB title");
        store
            .conn
            .execute(
                "DELETE FROM settings WHERE key = 'migration_v066_sync_note_h1_titles_v1'",
                [],
            )
            .expect("reset v066 migration flag");
        drop(store);

        let reopened = SevoStore::open(data_dir).expect("reopen triggers v066 migration");
        assert_eq!(
            reopened
                .get_setting("migration_v066_sync_note_h1_titles_v1", "")
                .unwrap(),
            "1"
        );
        let migrated = reopened.read_note(&legacy.id).expect("read migrated note");
        assert_eq!(migrated.title, "对齐后的新标题");
        let fts_hits = reopened
            .search_notes(Some("对齐后的新标题"), Some("personal"), Some("zhengdian"))
            .expect("search migrated title in fts");
        assert!(
            fts_hits
                .iter()
                .any(|h| h.id == legacy.id && h.title == "对齐后的新标题"),
            "FTS must be updated by migration_v066_sync_note_h1_titles_v1"
        );
    }

    #[test]
    fn test_proposal_summary_points_and_source_clue_provenance_hydration() {
        let tmp = TempDirGuard::new("v067-proposal-provenance");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let repo_dir = tmp.path.join("sevo-repo");
        fs::create_dir_all(repo_dir.join("src")).expect("create repo src");
        fs::write(repo_dir.join("src/store.rs"), "// store\n").expect("write store.rs");

        let clue = store
            .drop_clue(DropClueInput {
                project: "sevo".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("踩坑排障".to_string()),
                title: "两阶段子路径构建导致 expiresAt 丢失".to_string(),
                summary: "构建后未回传 expiresAt 导致前端校验失败".to_string(),
                anchors: vec!["src/store.rs".to_string()],
                snippet: Some("expiresAt missing after subpath build".to_string()),
            })
            .expect("drop clue");

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "两阶段子路径构建规范".to_string(),
                scene: "修复构建后 expiresAt 未回传问题".to_string(),
                note_id: None,
                target_slug: Some("subpath-build-guide".to_string()),
                before_text: None,
                after_text: "# 两阶段子路径构建规范\n\n- 第一步构建子路径产物\n- 第二步校验 expiresAt 回传字段\n".to_string(),
                trigger_hint: Some("执行子路径构建或排查 expiresAt 校验失败时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: Some(vec![clue.id.clone()]),
                summary_points: Some(vec![
                    "新增两阶段子路径构建步骤".to_string(),
                    "补充 expiresAt 回传校验".to_string(),
                ]),
            })
            .expect("submit explicit summary proposal");

        let fallback_submitted = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "防错核查补充".to_string(),
                scene: "补充发布前防错清单".to_string(),
                note_id: None,
                target_slug: Some("error-proof-checklist".to_string()),
                before_text: None,
                after_text: "# 防错核查补充\n\n## 防错清单\n- 确认产物签名与版本号一致\n".to_string(),
                trigger_hint: Some("执行发布前核查时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit fallback summary proposal");

        let proposals = store.list_proposals().expect("list proposals");
        let hydrated = proposals
            .iter()
            .find(|p| p.id == submitted.proposal.id)
            .expect("hydrated proposal");
        assert_eq!(
            hydrated.summary_points,
            vec![
                "新增两阶段子路径构建步骤".to_string(),
                "补充 expiresAt 回传校验".to_string()
            ]
        );
        assert_eq!(hydrated.origin_label, "Harness 主动上报");
        assert_eq!(hydrated.source_clues.len(), 1);
        assert_eq!(hydrated.source_clues[0].id, clue.id);
        assert_eq!(hydrated.source_clues[0].title, clue.title);
        assert_eq!(hydrated.source_clues[0].source_label, "Harness 主动上报");

        let fallback_hydrated = proposals
            .iter()
            .find(|p| p.id == fallback_submitted.proposal.id)
            .expect("fallback hydrated proposal");
        assert!(
            !fallback_hydrated.summary_points.is_empty(),
            "fallback summary_points should be populated"
        );
        assert!(
            fallback_hydrated
                .summary_points
                .iter()
                .any(|s| s.contains("防错清单")),
            "fallback summary_points should mention new section: {:?}",
            fallback_hydrated.summary_points
        );
    }

    #[test]
    fn test_migration_v068_cleans_busy_conflict_false_error_logs() {
        let tmp = TempDirGuard::new("migration-v068-clean-busy-logs");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let seeded_logs = vec![
            AutomationRunLog {
                id: "run-busy-err".to_string(),
                started_at: "2026-12-05 19:57:20".to_string(),
                finished_at: "2026-12-05 19:57:22".to_string(),
                trigger: "manual_curate".to_string(),
                ok: false,
                summary: "高质量提炼失败：正在提炼线索中，请稍候".to_string(),
                scanned_added: 0,
                triaged_kept: 0,
                triaged_dismissed: 0,
                proposals_created: 0,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: String::new(),
                quality_engine_used: String::new(),
                error: "正在提炼线索中，请稍候".to_string(),
            },
            AutomationRunLog {
                id: "run-real-err".to_string(),
                started_at: "2026-12-05 19:50:00".to_string(),
                finished_at: "2026-12-05 19:50:05".to_string(),
                trigger: "auto".to_string(),
                ok: false,
                summary: "高质量提炼失败：模型调用超时".to_string(),
                scanned_added: 0,
                triaged_kept: 0,
                triaged_dismissed: 0,
                proposals_created: 0,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: String::new(),
                quality_engine_used: String::new(),
                error: "模型调用超时".to_string(),
            },
            AutomationRunLog {
                id: "run-ok".to_string(),
                started_at: "2026-12-05 19:40:00".to_string(),
                finished_at: "2026-12-05 19:40:10".to_string(),
                trigger: "auto".to_string(),
                ok: true,
                summary: "初筛 3 条".to_string(),
                scanned_added: 1,
                triaged_kept: 2,
                triaged_dismissed: 1,
                proposals_created: 1,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: "fast".to_string(),
                quality_engine_used: "quality".to_string(),
                error: String::new(),
            },
        ];
        let raw = serde_json::to_string(&seeded_logs).expect("serialize logs");
        store
            .set_setting("automation_run_logs_json", &raw)
            .expect("write seeded logs");
        store
            .set_setting("migration_v068_clean_busy_conflict_run_logs_v1", "")
            .expect("reset migration flag");

        store
            .run_startup_data_migrations()
            .expect("run migration v068");

        let after = store
            .list_automation_run_logs()
            .expect("list logs after migration");
        assert_eq!(after.len(), 2);
        assert!(after.iter().all(|l| l.id != "run-busy-err"));
        assert!(after.iter().any(|l| l.id == "run-real-err"));
        assert!(after.iter().any(|l| l.id == "run-ok"));
        assert_eq!(
            store
                .get_setting("migration_v068_clean_busy_conflict_run_logs_v1", "")
                .expect("read migration flag"),
            "1"
        );
    }

    #[test]
    fn test_passive_collected_clue_yields_to_recent_mcp_clue_and_migration_v068_retires_retriggered_skill() {
        let tmp = TempDirGuard::new("mcp-suppress-and-v068-retire");
        let repo_dir = tmp.path.join("sevo");
        fs::create_dir_all(repo_dir.join("scripts")).expect("create scripts dir");
        fs::write(repo_dir.join("scripts/deploy_web.sh"), "#!/bin/sh\necho ok\n")
            .expect("write deploy_web.sh");

        let store = SevoStore::open(tmp.path.join("data")).expect("open store");
        let repo_str = repo_dir.to_string_lossy().to_string();

        // 1. Active MCP drop_clue followed by passive tspace clue sharing anchor yields Ok(None)
        let mcp_clue = store
            .drop_clue(DropClueInput {
                project: "sevo".to_string(),
                project_path: Some(repo_str.clone()),
                signal_kind: Some("踩坑排障".to_string()),
                title: "官网构建脚本需要显式注入环境变量".to_string(),
                summary: "未注入 DEPLOY_ENV 会导致静态资源校验失败".to_string(),
                anchors: vec!["scripts/deploy_web.sh".to_string()],
                snippet: Some("DEPLOY_ENV=prod ./scripts/deploy_web.sh".to_string()),
            })
            .expect("drop mcp clue");
        assert_eq!(mcp_clue.source, "mcp");

        let passive_echo = store
            .insert_collected_clue(
                "tspace",
                Some("sess-echo-1"),
                Some(&repo_str),
                "sevo",
                "踩坑排障",
                "排查发布脚本报错问题",
                "会话中执行部署脚本遇到校验异常并修正参数",
                &[repo_dir.join("scripts/deploy_web.sh").to_string_lossy().to_string()],
                "echo script fixed",
            )
            .expect("insert passive clue");
        assert!(
            passive_echo.is_none(),
            "passive clue overlapping recent same-project MCP anchor must yield Ok(None), got {:?}",
            passive_echo
        );

        // Generic basename like package.json must NOT suppress unrelated passive clue
        let unrelated = store
            .insert_collected_clue(
                "tspace",
                Some("sess-unrelated-1"),
                Some(&repo_str),
                "sevo",
                "用户纠正",
                "以后统一禁止在前端直接调用原生 alert",
                "弹窗一律使用项目封装的确认组件，不要用 window.alert",
                &["package.json".to_string(), "src/components/Modal.tsx".to_string()],
                "use Modal component",
            )
            .expect("insert unrelated passive clue");
        assert!(
            unrelated.is_some(),
            "unrelated passive clue must not be suppressed"
        );

        // 2. migration_v068_retire_retriggered_skill_proposals_v1 deletes pending skill proposal
        //    whose linked clues all predate an already-approved skill proposal for the same slug.
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, target_type, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, summary_json, status, created_at)
                 VALUES ('prop-skill-approved', '修正', 'skill', 'Release Workflow', '通用', '', 'release-workflow', '', '', '# approved', '', 'release', '[]', 'approved', '2026-12-05 12:00:00')",
                [],
            )
            .expect("insert approved skill proposal");
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, target_type, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, summary_json, status, created_at)
                 VALUES ('prop-skill-retriggered', '修正', 'skill', 'Release Workflow Retriggered', '通用', '', 'release-workflow', '', '', '# stale', '', 'release', '[]', 'pending', '2026-12-05 13:00:00')",
                [],
            )
            .expect("insert retriggered pending skill proposal");
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, related_skill_slug)
                 VALUES ('clue-old-skill', 'tspace', 'Sevo', '用户纠正', 'old skill clue', 'old summary', '[]', '', 'curated', 'prop-skill-retriggered', '2026-12-05 10:00:00', 'release-workflow')",
                [],
            )
            .expect("insert old linked clue");

        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, target_type, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, summary_json, status, created_at)
                 VALUES ('prop-skill-fresh', '修正', 'skill', 'Release Workflow Fresh', '通用', '', 'release-workflow', '', '', '# fresh', '', 'release', '[]', 'pending', '2026-12-05 14:00:00')",
                [],
            )
            .expect("insert fresh pending skill proposal");
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, related_skill_slug)
                 VALUES ('clue-new-skill', 'tspace', 'Sevo', '用户纠正', 'new skill clue', 'new summary', '[]', '', 'curated', 'prop-skill-fresh', '2026-12-05 12:30:00', 'release-workflow')",
                [],
            )
            .expect("insert new linked clue");

        store
            .set_setting("migration_v068_retire_retriggered_skill_proposals_v1", "")
            .expect("reset v068 retire flag");
        store
            .run_startup_data_migrations()
            .expect("run startup migrations");

        let remaining_ids: Vec<String> = store
            .list_proposals()
            .expect("list proposals")
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert!(
            !remaining_ids.iter().any(|id| id == "prop-skill-retriggered"),
            "retriggered pending skill proposal must be deleted: {:?}",
            remaining_ids
        );
        assert!(
            remaining_ids.iter().any(|id| id == "prop-skill-fresh"),
            "fresh pending skill proposal must be preserved: {:?}",
            remaining_ids
        );
        assert!(
            remaining_ids.iter().any(|id| id == "prop-skill-approved"),
            "approved skill proposal must be preserved: {:?}",
            remaining_ids
        );
        assert_eq!(
            store
                .get_setting("migration_v068_retire_retriggered_skill_proposals_v1", "")
                .expect("read retire flag"),
            "1"
        );
    }

    #[test]
    fn test_migration_v069_cleans_superseded_memory_clues_idempotently() {
        let tmp = TempDirGuard::new("v069-mem-migration");
        let store = SevoStore::open(tmp.path.join("data")).expect("open store");

        // 1. Seed duplicate pending clues across title / updated_title for the same section
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-mem-old', 'tspace_memory', 'memhash:old1', '博客管家', '外部记忆', 'TSpace 记忆：博客管家 · 发布规范', '旧摘要', '[]', '旧正文', 'pending', NULL, '2026-12-05 09:00:00')",
                [],
            )
            .expect("insert old memory clue");
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES ('clue-mem-new', 'tspace_memory', 'memhash:new2', '博客管家', '外部记忆', 'TSpace 记忆更新：博客管家 · 发布规范', '新摘要', '[]', '新正文', 'pending', NULL, '2026-12-05 11:00:00')",
                [],
            )
            .expect("insert new memory clue");

        // 2. Seed misrouted 宝可梦代肝 pending clue with project='通用' and related_note_id='personal-通用-old'
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, related_note_id)
                 VALUES ('clue-pokemon-misrouted', 'tspace_memory', 'memhash:poke1', '通用', '外部记忆', 'TSpace 记忆：宝可梦代肝 · 对战策略', '策略摘要', '[]', '正文', 'pending', NULL, '2026-12-05 10:00:00', 'personal-通用-old')",
                [],
            )
            .expect("insert misrouted pokemon clue");

        // Reset flag and run startup migrations twice to verify idempotency
        store
            .set_setting("migration_v069_clean_superseded_memory_clues_v1", "")
            .expect("reset v069 flag");
        store
            .run_startup_data_migrations()
            .expect("run v069 migration pass 1");
        store
            .run_startup_data_migrations()
            .expect("run v069 migration pass 2");

        let old_clue = store.get_clue("clue-mem-old").expect("get old clue");
        assert_eq!(old_clue.status, "dismissed");
        assert_eq!(old_clue.triage_status, "dismissed");
        assert_eq!(old_clue.triage_reason, "已被同章节最新记忆更新覆盖");

        let new_clue = store.get_clue("clue-mem-new").expect("get new clue");
        assert_eq!(new_clue.status, "pending");

        let poke_clue = store
            .get_clue("clue-pokemon-misrouted")
            .expect("get pokemon clue");
        assert_eq!(poke_clue.status, "pending");
        assert_eq!(poke_clue.project, "宝可梦代肝");
        assert_eq!(poke_clue.related_note_id, "");

        assert_eq!(
            store
                .get_setting("migration_v069_clean_superseded_memory_clues_v1", "")
                .expect("read v069 flag"),
            "1"
        );
    }

    #[test]
    fn test_migration_v070_enable_autonomous_mode_v1() {
        // 1. Fresh store defaults to "autonomous"
        let tmp_fresh = TempDirGuard::new("v070-fresh-default");
        let fresh_store = SevoStore::open(tmp_fresh.path.join("data")).expect("open fresh store");
        assert_eq!(
            fresh_store
                .get_automation_settings()
                .expect("fresh settings")
                .mode,
            "autonomous"
        );

        // 2. Existing "full_pipeline" upgrades to "autonomous" while "manual" remains unchanged
        let tmp_upgrade = TempDirGuard::new("v070-upgrade-full");
        let up_store = SevoStore::open(tmp_upgrade.path.join("data")).expect("open upgrade store");
        up_store
            .save_automation_settings(&AutomationSettings {
                mode: "full_pipeline".to_string(),
                ..AutomationSettings::default()
            })
            .expect("save full_pipeline");
        up_store
            .set_setting("migration_v070_enable_autonomous_mode_v1", "")
            .expect("reset v070 flag");
        up_store
            .run_startup_data_migrations()
            .expect("run v070 migration");
        assert_eq!(
            up_store
                .get_automation_settings()
                .expect("reloaded settings")
                .mode,
            "autonomous"
        );
        assert_eq!(
            up_store
                .get_setting("migration_v070_enable_autonomous_mode_v1", "")
                .expect("flag"),
            "1"
        );

        let tmp_keep = TempDirGuard::new("v070-keep-manual");
        let keep_store =
            SevoStore::open(tmp_keep.path.join("data")).expect("open keep store");
        keep_store
            .save_automation_settings(&AutomationSettings {
                mode: "manual".to_string(),
                ..AutomationSettings::default()
            })
            .expect("save preserved mode");
        keep_store
            .set_setting("migration_v070_enable_autonomous_mode_v1", "")
            .expect("reset v070 flag");
        keep_store
            .run_startup_data_migrations()
            .expect("run v070 migration");
        assert_eq!(
            keep_store
                .get_automation_settings()
                .expect("reloaded preserved")
                .mode,
            "manual"
        );
    }

    #[test]
    fn test_migration_v074_retires_triage_only_mode_and_normalizes_settings() {
        let tmp = TempDirGuard::new("v074-retire-triage-only");
        let store = SevoStore::open(tmp.path.join("data")).expect("open store");

        // 1. Legacy raw JSON with "triage_only" reads as "autonomous" and migration rewrites it
        let legacy_json = serde_json::json!({
            "mode": "triage_only",
            "scanIntervalMins": 15
        })
        .to_string();
        store
            .set_setting("automation_settings", &legacy_json)
            .expect("write legacy raw json");
        assert_eq!(
            store.get_automation_settings().expect("normalized read").mode,
            "autonomous"
        );

        store
            .set_setting("migration_v074_retire_triage_only_mode_v1", "")
            .expect("reset v074 flag");
        store
            .run_startup_data_migrations()
            .expect("run v074 migration");
        assert_eq!(
            store
                .get_setting("migration_v074_retire_triage_only_mode_v1", "")
                .expect("v074 flag"),
            "1"
        );
        let stored_raw = store
            .get_setting("automation_settings", "")
            .expect("read persisted json");
        let stored_val: serde_json::Value =
            serde_json::from_str(&stored_raw).expect("parse persisted json");
        assert_eq!(stored_val["mode"], "autonomous");

        // 2. save_automation_settings normalizes "triage_only" to "autonomous"
        store
            .save_automation_settings(&AutomationSettings {
                mode: "triage_only".to_string(),
                ..AutomationSettings::default()
            })
            .expect("save triage_only");
        assert_eq!(
            store.get_automation_settings().expect("read after save").mode,
            "autonomous"
        );
    }

    #[test]
    fn test_autonomous_gate_admission_and_batch_processing() {
        let tmp = TempDirGuard::new("v070-autonomous-gate");
        let home = tmp.path.join("home");
        let store =
            SevoStore::open_with_home(tmp.path.join("data"), home).expect("open store with home");

        // Prepare existing notes
        let long_body = format!(
            "# 正常修订目标\n\n{}\n",
            "这是一段包含完整排障根因与参数约束的稳定经验正文，确保总字数超过二百字以便测试正文缩水安全阈值拦截。".repeat(4)
        );
        let note_ok = store
            .create_note("sevo", "正常修订目标", &long_body)
            .expect("create note_ok");
        let note_shrink = store
            .create_note("sevo", "高风险缩水目标", &long_body.replace("正常修订目标", "高风险缩水目标"))
            .expect("create note_shrink");
        let note_clean = store
            .create_note("sevo", "可自动清理沉睡笔记", "# 可自动清理沉睡笔记\n\n- 旧脚本说明\n")
            .expect("create note_clean");
        let note_pinned = store
            .create_note("sevo", "置顶受保护笔记", "# 置顶受保护笔记\n\n- 核心规范\n")
            .expect("create note_pinned");
        store
            .toggle_note_pin(&note_pinned.id, true)
            .expect("pin note");

        // Prepare existing managed Skill (>= 20 lines) for shrink test
        let long_skill_lines: Vec<String> = (1..=22)
            .map(|i| format!("{i}. 执行第 {i} 步校验并检查退出码"))
            .collect();
        let long_skill_md = format!(
            "---\nname: deploy-check\ndescription: \"构建与发布前的标准核查流程\"\n---\n\n# 发布核查\n\n{}\n",
            long_skill_lines.join("\n")
        );
        let init_skill = store
            .submit_skill_proposal(
                "deploy-check",
                "新增",
                "初始化发布核查 Skill",
                "工作流Skill",
                "沉淀标准发布检查",
                "",
                &long_skill_md,
                "构建与发布前的标准核查流程",
                None,
                None,
            )
            .expect("submit init skill");
        store
            .approve_proposal(&init_skill.id)
            .expect("approve init skill");

        // 1. Safe proposals: new note, valid patch, non-pinned cleanup, compliant skill
        let prop_new = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "合规新增经验".to_string(),
                scene: "会话中总结可复用构建规范".to_string(),
                note_id: None,
                target_slug: Some("compliant-new-note".to_string()),
                before_text: None,
                after_text: "# 合规新增经验\n\n- 统一使用 `pnpm build` 验证类型与产物。\n"
                    .to_string(),
                trigger_hint: Some("构建前端产物前核查".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit prop_new")
            .proposal;

        let updated_ok_text = format!("{long_body}\n- 追加一条安全验证规范\n");
        let prop_edit_ok = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "合规修订目标".to_string(),
                scene: "补充一条安全验证规范".to_string(),
                note_id: Some(note_ok.id.clone()),
                target_slug: None,
                before_text: Some(long_body.clone()),
                after_text: updated_ok_text,
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit prop_edit_ok")
            .proposal;

        let prop_clean_ok = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理沉睡笔记：《可自动清理沉睡笔记》".to_string(),
                scene: "曝光满 25 场仍零命中".to_string(),
                note_id: Some(note_clean.id.clone()),
                target_slug: None,
                before_text: Some(note_clean.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit prop_clean_ok")
            .proposal;

        let prop_skill_ok = store
            .submit_skill_proposal(
                "release-guide",
                "新增",
                "工作流 · 发布指南",
                "工作流Skill",
                "沉淀标准发布步骤",
                "",
                "---\nname: release-guide\ndescription: \"发版前运行校验并生成更新日志\"\n---\n\n# 发布步骤\n\n1. 更新版本号\n2. 运行全量测试\n",
                "发版前运行校验并生成更新日志",
                None,
                None,
            )
            .expect("submit prop_skill_ok");

        // 2. High-risk proposals: shrink note > 45%, shrink skill > 25%, bad skill frontmatter, pinned cleanup, sync conflict
        let prop_shrink_note = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "大幅缩水修订".to_string(),
                scene: "模拟正文被意外截断".to_string(),
                note_id: Some(note_shrink.id.clone()),
                target_slug: None,
                before_text: Some(note_shrink.content.clone()),
                after_text: "# 高风险缩水目标\n\n仅剩一句极短内容。\n".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit prop_shrink_note")
            .proposal;

        let prop_shrink_skill = store
            .submit_skill_proposal(
                "deploy-check",
                "修正",
                "精简发布核查 Skill",
                "工作流Skill",
                "模拟 Skill 篇幅大幅缩水",
                &long_skill_md,
                "---\nname: deploy-check\ndescription: \"构建与发布前的标准核查流程\"\n---\n\n# 发布核查\n\n1. 仅剩一行\n",
                "构建与发布前的标准核查流程",
                None,
                None,
            )
            .expect("submit prop_shrink_skill");

        let prop_bad_skill_fm = store
            .submit_skill_proposal(
                "broken-skill",
                "新增",
                "缺少元数据的 Skill",
                "工作流Skill",
                "缺少合法 Frontmatter",
                "",
                "# Broken Skill\n\n1. No frontmatter here\n",
                "",
                None,
                None,
            )
            .expect("submit prop_bad_skill_fm");

        let prop_pinned_clean = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理置顶笔记".to_string(),
                scene: "尝试清理置顶笔记".to_string(),
                note_id: Some(note_pinned.id.clone()),
                target_slug: None,
                before_text: Some(note_pinned.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit prop_pinned_clean")
            .proposal;

        store
            .conn
            .execute(
                "INSERT INTO proposals (
                    id, kind, title, project, target_note_id, target_slug,
                    source_context, before_text, after_text, compact_after_text,
                    trigger_hint, status, needs_rewrite, revision_count, created_at
                 ) VALUES (
                    'prop-sync-conflict-1', '修正', '同步冲突合并：正常修订目标', 'sevo', ?1, 'normal',
                    '来自设备的并发修改', ?2, ?2, ?2, '', 'pending', 0, 0, '2026-12-05 12:00:00'
                 )",
                params![note_ok.id, long_body],
            )
            .expect("insert prop-sync");

        let (applied, held) = store
            .process_autonomous_proposals()
            .expect("process autonomous proposals");
        assert_eq!(applied, 4, "4 safe proposals must be auto-applied");
        assert_eq!(held, 5, "5 high-risk proposals must be held by gate");

        let list = store.list_proposals().expect("list proposals");
        let find = |id: &str| list.iter().find(|p| p.id == id).cloned().expect("proposal found");

        for safe_id in [
            prop_new.id.as_str(),
            prop_edit_ok.id.as_str(),
            prop_clean_ok.id.as_str(),
            prop_skill_ok.id.as_str(),
        ] {
            let p = find(safe_id);
            assert_eq!(p.status, "approved");
            assert!(p.auto_applied, "safe proposal {safe_id} must mark auto_applied");
            assert!(!p.applied_at.is_empty());
            assert!(p.gate_hold_reason.is_empty());
        }

        let h_shrink_note = find(&prop_shrink_note.id);
        assert_eq!(h_shrink_note.status, "pending");
        assert!(h_shrink_note.gate_hold_reason.contains("笔记正文缩减超过安全阈值"));

        let h_shrink_skill = find(&prop_shrink_skill.id);
        assert_eq!(h_shrink_skill.status, "pending");
        assert!(h_shrink_skill.gate_hold_reason.contains("Skill 篇幅缩减超过安全阈值"));

        let h_bad_fm = find(&prop_bad_skill_fm.id);
        assert_eq!(h_bad_fm.status, "pending");
        assert!(h_bad_fm.gate_hold_reason.contains("Skill 缺少合法的头部元数据"));

        let h_pinned = find(&prop_pinned_clean.id);
        assert_eq!(h_pinned.status, "pending");
        assert!(h_pinned.gate_hold_reason.contains("置顶笔记受保护"));

        let h_sync = find("prop-sync-conflict-1");
        assert_eq!(h_sync.status, "pending");
        assert!(h_sync.gate_hold_reason.contains("并发修改冲突"));
    }

    #[test]
    fn test_undo_proposal_all_four_categories_atomic_rollback() {
        let tmp = TempDirGuard::new("v070-undo-all");
        let home = tmp.path.join("home");
        let store =
            SevoStore::open_with_home(tmp.path.join("data"), home).expect("open store with home");

        // 1. Undo 新增 note
        let prop_new = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "新建待撤回笔记".to_string(),
                scene: "测试新增撤回".to_string(),
                note_id: None,
                target_slug: Some("undo-new-note".to_string()),
                before_text: None,
                after_text: "# 新建待撤回笔记\n\n- 这是一条待撤回的新建笔记。\n".to_string(),
                trigger_hint: Some("排查新建撤回场景".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit new note")
            .proposal;
        let approved_new = store
            .approve_proposal_internal(&prop_new.id, true)
            .expect("approve new note");
        let new_note_path = PathBuf::from(&approved_new.updated_note.file_path);
        assert!(new_note_path.is_file());

        let undone_new = store.undo_proposal(&prop_new.id).expect("undo new note");
        assert_eq!(undone_new.status, "undone");
        assert!(!undone_new.undone_at.is_empty());
        assert!(!new_note_path.exists(), "new note markdown must be deleted on undo");
        assert!(store.read_note(&approved_new.updated_note.id).is_err());

        // 2. Undo 修正 note -> exact pre_apply_text & revision history
        let orig_content = "# 原有修订笔记\n\n- 原始条目 A\n- 原始条目 B\n";
        let edit_note = store
            .create_note("sevo", "原有修订笔记", orig_content)
            .expect("create edit_note");
        let new_content = "# 原有修订笔记\n\n- 原始条目 A\n- 修订后条目 C\n";
        let prop_edit = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "修改条目 B".to_string(),
                scene: "测试修正撤回".to_string(),
                note_id: Some(edit_note.id.clone()),
                target_slug: None,
                before_text: Some(orig_content.to_string()),
                after_text: new_content.to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit edit")
            .proposal;
        store
            .approve_proposal_internal(&prop_edit.id, true)
            .expect("approve edit");
        assert_eq!(
            fs::read_to_string(&edit_note.file_path).expect("read edited disk"),
            new_content
        );

        let undone_edit = store.undo_proposal(&prop_edit.id).expect("undo edit");
        assert_eq!(undone_edit.status, "undone");
        let restored_edit = store.read_note(&edit_note.id).expect("read restored edit note");
        assert_eq!(restored_edit.content, orig_content);
        assert_eq!(
            fs::read_to_string(&edit_note.file_path).expect("read restored disk"),
            orig_content
        );
        let revs = store.list_revisions(&edit_note.id).expect("list revisions");
        assert!(revs
            .iter()
            .any(|r| r.summary == "撤回演进修订并恢复上一版本"));

        // 3. Undo 清理 note -> resurrect disk file, remove tombstone, write dormant:<id> guard
        let clean_content = "# 沉睡待恢复笔记\n\n- 保留的历史构建技巧\n";
        let clean_note = store
            .create_note("sevo", "沉睡待恢复笔记", clean_content)
            .expect("create clean_note");
        let prop_clean = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理沉睡笔记：《沉睡待恢复笔记》".to_string(),
                scene: "测试清理撤回".to_string(),
                note_id: Some(clean_note.id.clone()),
                target_slug: None,
                before_text: Some(clean_content.to_string()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit clean")
            .proposal;
        store
            .approve_proposal_internal(&prop_clean.id, true)
            .expect("approve clean");
        assert!(!Path::new(&clean_note.file_path).exists());
        assert!(store.read_note(&clean_note.id).is_err());

        let undone_clean = store.undo_proposal(&prop_clean.id).expect("undo clean");
        assert_eq!(undone_clean.status, "undone");
        assert!(Path::new(&clean_note.file_path).is_file());
        let resurrected = store.read_note(&clean_note.id).expect("read resurrected note");
        assert_eq!(resurrected.content, clean_content);

        // Even if exposed_count >= 25, dormant:<id> prevents immediate re-cleanup
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 30 WHERE id = ?1",
                params![clean_note.id],
            )
            .expect("bump exposed_count");
        let health = store.get_rsi_health_report().expect("health report");
        assert!(
            !health.dormant_notes.iter().any(|d| d.note_id == clean_note.id),
            "undone cleanup note must be excluded from dormant_notes via dormant:<id> guard"
        );

        // 4. Undo Skill upgrade -> restores SKILL.md exact previous content
        let skill_v1 = "---\nname: build-release\ndescription: \"构建并发布客户端安装包\"\n---\n\n# 构建步骤\n\n1. 执行类型检查\n2. 执行打包\n";
        let skill_v2 = "---\nname: build-release\ndescription: \"构建并发布客户端安装包\"\n---\n\n# 构建步骤\n\n1. 执行类型检查\n2. 执行打包\n3. 校验签名产物\n";
        let p_skill_v1 = store
            .submit_skill_proposal(
                "build-release",
                "新增",
                "新建构建发布 Skill",
                "工作流Skill",
                "初始化 Skill",
                "",
                skill_v1,
                "构建并发布客户端安装包",
                None,
                None,
            )
            .expect("submit skill v1");
        store
            .approve_proposal_internal(&p_skill_v1.id, false)
            .expect("approve skill v1");

        let clue_skill = store
            .insert_collected_clue(
                "tspace",
                Some("sess-skill-undo"),
                None,
                "sevo",
                "用户纠正",
                "构建发布流程补充签名核查",
                "需要核查签名产物",
                &[],
                "check signature",
            )
            .expect("insert clue")
            .expect("clue created");

        let p_skill_v2 = store
            .submit_skill_proposal(
                "build-release",
                "修正",
                "升级构建发布 Skill",
                "工作流Skill",
                "补充签名核查步骤",
                skill_v1,
                skill_v2,
                "构建并发布客户端安装包",
                Some(&[clue_skill.id.clone()]),
                None,
            )
            .expect("submit skill v2");
        let approved_skill_v2 = store
            .approve_proposal_internal(&p_skill_v2.id, true)
            .expect("approve skill v2");
        let skill_md_path = PathBuf::from(&approved_skill_v2.updated_note.file_path);
        assert!(fs::read_to_string(&skill_md_path)
            .expect("read v2 skill")
            .contains("校验签名产物"));

        let undone_skill = store.undo_proposal(&p_skill_v2.id).expect("undo skill v2");
        assert_eq!(undone_skill.status, "undone");
        let restored_skill = fs::read_to_string(&skill_md_path).expect("read restored v1 skill");
        assert_eq!(restored_skill, skill_v1);
        assert_eq!(
            store.get_clue(&clue_skill.id).expect("get linked clue").status,
            "dismissed"
        );
        let feedback = store.list_dismissal_feedback(20).expect("list dismissal feedback");
        assert!(feedback.iter().any(|f| f.kind.starts_with("撤回·")));
    }

    #[test]
    fn test_overview_extended_metrics_v071() {
        let tmp = TempDirGuard::new("overview-v071");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // 1. 插入 2 条 source_cursors
        store
            .conn
            .execute(
                "INSERT INTO source_cursors (source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at)
                 VALUES ('codex', 'sess-1', 100, 50, 1, '{}', '2026-12-06 00:00:00'),
                        ('claude', 'sess-2', 200, 80, 2, '{}', '2026-12-06 00:01:00')",
                [],
            )
            .expect("insert cursors");

        // 2. 插入 3 条线索（1 pending, 1 dismissed, 1 curated）
        let c_pending = store
            .drop_clue(DropClueInput {
                project: "alpha".to_string(),
                project_path: None,
                signal_kind: Some("踩坑排障".to_string()),
                title: "c1".to_string(),
                summary: "s1".to_string(),
                anchors: vec!["src/a1.rs".to_string()],
                snippet: None,
            })
            .unwrap();
        let c_dismiss = store
            .drop_clue(DropClueInput {
                project: "alpha".to_string(),
                project_path: None,
                signal_kind: Some("踩坑排障".to_string()),
                title: "c2".to_string(),
                summary: "s2".to_string(),
                anchors: vec!["src/a2.rs".to_string()],
                snippet: None,
            })
            .unwrap();
        let c_curated = store
            .drop_clue(DropClueInput {
                project: "beta".to_string(),
                project_path: None,
                signal_kind: Some("用户纠正".to_string()),
                title: "c3".to_string(),
                summary: "s3".to_string(),
                anchors: vec!["src/b1.rs".to_string()],
                snippet: None,
            })
            .unwrap();
        store.dismiss_clue(&c_dismiss.id).unwrap();
        store
            .conn
            .execute(
                "UPDATE clues SET status = 'curated' WHERE id = ?1",
                params![c_curated.id],
            )
            .unwrap();

        // 3. 导入两篇笔记并为 alpha 笔记增加命中次数
        let n_alpha = store
            .import_markdown_files(
                "alpha",
                vec![ImportFileInput {
                    filename: "a1.md".to_string(),
                    content: "# A1\n\n- 规则 1\n".to_string(),
                }],
            )
            .unwrap();
        let n_beta = store
            .import_markdown_files(
                "beta",
                vec![ImportFileInput {
                    filename: "b1.md".to_string(),
                    content: "# B1\n\n- 规则 2\n".to_string(),
                }],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET hit_count = 7 WHERE id = ?1",
                params![n_alpha[0].id],
            )
            .unwrap();

        // 4. 创建 1 个工作流 Skill
        let skill_dir = tmp.path.join("skills").join("wf-deploy");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("SKILL.md"), "---\nname: wf-deploy\n---\n# Deploy\n").unwrap();

        // 5. 生成并批准 1 条新增、1 条修正提案
        let p_add = store
            .submit_change(SubmitChangeInput {
                project: "alpha".to_string(),
                kind: "新增".to_string(),
                title: "新增 alpha 笔记".to_string(),
                scene: "新增场景".to_string(),
                note_id: None,
                target_slug: Some("a2".to_string()),
                before_text: None,
                after_text: "# A2\n\n- 新规则\n".to_string(),
                trigger_hint: Some("构建时".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![c_pending.id.clone()]),
                summary_points: None,
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&p_add.id, true).unwrap();

        let p_fix = store
            .submit_change(SubmitChangeInput {
                project: "beta".to_string(),
                kind: "修正".to_string(),
                title: "修正 beta 笔记".to_string(),
                scene: "修正场景".to_string(),
                note_id: Some(n_beta[0].id.clone()),
                target_slug: None,
                before_text: Some("# B1\n\n- 规则 2\n".to_string()),
                after_text: "# B1\n\n- 规则 2 更新\n".to_string(),
                trigger_hint: Some("排查时".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&p_fix.id, true).unwrap();

        let ov = store.get_overview().expect("get overview");
        assert_eq!(ov.source_cursor_count, 2);
        assert_eq!(ov.total_clue_count, 3);
        assert_eq!(ov.dismissed_clue_count, 1);
        assert_eq!(ov.active_hit_note_count, 1);
        assert_eq!(ov.total_hit_count, 7);
        assert_eq!(ov.workflow_skill_count, 1);
        assert_eq!(ov.approved_proposal_count, 2);
        assert_eq!(ov.maintenance_count, 1);
        assert_eq!(ov.project_hit_counts.get("alpha").copied(), Some(7));
        assert_eq!(ov.project_hit_counts.get("beta").copied(), Some(0));
    }

    #[test]
    fn test_v072_fts5_weighted_bm25_tech_tag_hard_filter_and_noise_gate() {
        let tmp = TempDirGuard::new("v072-bm25-filter");
        let repo_rust_ts = tmp.path.join("sevo-repo");
        fs::create_dir_all(repo_rust_ts.join("src-tauri")).unwrap();
        fs::write(repo_rust_ts.join("src-tauri/Cargo.toml"), "[package]\nname = \"sevo\"\n").unwrap();
        fs::write(repo_rust_ts.join("tsconfig.json"), "{}").unwrap();
        fs::write(
            repo_rust_ts.join("package.json"),
            r#"{"dependencies":{"react":"^19.0.0","@tauri-apps/api":"2.0.0"}}"#,
        )
        .unwrap();

        let store = SevoStore::open(tmp.path.join("data")).expect("open store");
        store
            .add_project_path("sevo", &repo_rust_ts.to_string_lossy())
            .expect("bind rust/ts repo");

        // 1. iOS JSContext note in 通用 containing common words "日志" and "运行" in body
        let ios_note = store
            .create_note(
                "通用",
                "JSContext 跨异步 Timer 回调须保持强引用",
                "# JSContext 跨异步 Timer 回调须保持强引用\n\n在 iOS Swift Xcode 运行测试时，注意查看运行日志避免回调提前释放。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&ios_note.id, "排查 iOS JSContext 异步回调未执行时查阅")
            .unwrap();

        // 2. Two notes containing "校验" to test title weight > body weight
        let body_only = store
            .create_note(
                "sevo",
                "构建产物目录说明",
                "# 构建产物目录说明\n\n- 输出前进行 签名密钥 校验 与归档。\n",
            )
            .unwrap();
        let title_hit = store
            .create_note(
                "sevo",
                "签名密钥校验规范",
                "# 签名密钥校验规范\n\n- 严格校验发版密钥。\n",
            )
            .unwrap();
        // Extra unrelated notes so corpus N >= 3 for real FTS5 IDF calculation
        store
            .create_note("sevo", "数据库备份指引", "# 数据库备份指引\n\n- 每日定时导出 sqlite 备份。\n")
            .unwrap();
        store
            .create_note("other-proj", "跨项目无关条目", "# 跨项目无关条目\n\n- 运行日志与签名密钥说明。\n")
            .unwrap();

        // Conversational noise query "看日志 运行合理吗" must NOT recall iOS JSContext note
        let noise_res = store
            .recall_memories(
                "看日志 运行合理吗",
                None,
                Some(&repo_rust_ts.to_string_lossy()),
                None,
                5,
                false,
            )
            .unwrap();
        assert!(
            noise_res.items.is_empty(),
            "conversational noise must not recall iOS/unrelated notes, got: {:?}",
            noise_res.items
        );

        // Multi-column weighted BM25: title_tokens weight (6.0) ranks title_hit ahead of body_only,
        // and project isolation excludes other-proj
        let ranked = store
            .recall_memories(
                "签名密钥校验",
                None,
                Some(&repo_rust_ts.to_string_lossy()),
                None,
                5,
                false,
            )
            .unwrap();
        assert!(!ranked.items.is_empty());
        assert_eq!(ranked.items[0].id, title_hit.id);
        assert!(ranked.items.iter().all(|i| i.project != "other-proj"));
        if let Some(body_pos) = ranked.items.iter().position(|i| i.id == body_only.id) {
            assert!(body_pos > 0);
        }
    }

    #[test]
    fn test_v072_session_usage_dedup_and_clean_slate_migration() {
        let tmp = TempDirGuard::new("v072-migration");
        let data_dir = tmp.path.join("data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        let pinned = store
            .create_note("sevo", "置顶规范", "# 置顶规范\n\n- 始终生效\n")
            .unwrap();
        store.toggle_note_pin(&pinned.id, true).unwrap();
        let normal = store
            .create_note("sevo", "普通条目", "# 普通条目\n\n- 按需点阅\n")
            .unwrap();

        // 1. Session usage accounting: pinned never bumps hit/exposed; read bumps hit once per session
        store
            .record_session_note_pinned("s1", "/tmp/sevo", &[pinned.id.clone()])
            .unwrap();
        store
            .record_session_note_exposures("s1", "/tmp/sevo", &[normal.id.clone(), pinned.id.clone()])
            .unwrap();
        store
            .record_session_note_exposures("s1", "/tmp/sevo", &[normal.id.clone()])
            .unwrap();
        assert_eq!(store.read_note(&pinned.id).unwrap().hit_count, 0);
        assert_eq!(store.read_note(&pinned.id).unwrap().exposed_count, 0);
        assert_eq!(store.read_note(&normal.id).unwrap().exposed_count, 1);

        assert!(store.record_session_note_read("s1", "/tmp/sevo", &normal.id).unwrap());
        assert!(!store.record_session_note_read("s1", "/tmp/sevo", &normal.id).unwrap());
        assert!(store.record_session_note_read("s2", "/tmp/sevo", &normal.id).unwrap());
        assert_eq!(store.read_note(&normal.id).unwrap().hit_count, 2);

        let active = store.lookup_active_notes_for_session(Some("s1"), Some("/tmp/sevo"));
        assert!(active.contains(&pinned.id));
        assert!(active.contains(&normal.id));

        // 2. Simulate legacy polluted state + legacy JSON files + legacy single-column notes_fts
        fs::write(data_dir.join("hook_prompt_dedup.json"), "[]").unwrap();
        fs::write(data_dir.join("session_injected_notes.json"), "[]").unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET hit_count = 13500, exposed_count = 42, last_hit_at = '2026-12-05 00:00:00'",
                [],
            )
            .unwrap();
        store
            .conn
            .execute_batch(
                "DROP TABLE IF EXISTS notes_fts;
                 CREATE VIRTUAL TABLE notes_fts USING fts5(
                     note_id UNINDEXED,
                     scope UNINDEXED,
                     project,
                     title,
                     content,
                     tokens,
                     tokenize='unicode61'
                 );",
            )
            .unwrap();
        store
            .set_setting("migration_v072_progressive_recall_clean_slate_v1", "")
            .unwrap();
        drop(store);

        // Re-opening upgrades notes_fts schema, runs clean-slate migration, deletes legacy JSONs, and rebuilds FTS5
        let reopened = SevoStore::open(data_dir.clone()).expect("reopen store");
        let n_after = reopened.read_note(&normal.id).unwrap();
        assert_eq!(n_after.hit_count, 0);
        assert_eq!(n_after.exposed_count, 0);
        assert_eq!(n_after.last_hit_at, "");
        assert!(!data_dir.join("hook_prompt_dedup.json").exists());
        assert!(!data_dir.join("session_injected_notes.json").exists());
        let usage_count: i64 = reopened
            .conn
            .query_row("SELECT COUNT(*) FROM note_session_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(usage_count, 0);
        assert_eq!(
            reopened
                .get_setting("migration_v072_progressive_recall_clean_slate_v1", "")
                .unwrap(),
            "1"
        );
        // Upgraded multi-column FTS5 works immediately
        let search_res = reopened.search_notes(Some("按需点阅"), Some("personal"), None).unwrap();
        assert_eq!(search_res.len(), 1);
        assert_eq!(search_res[0].id, normal.id);
    }

    #[test]
    fn test_migration_v073_cleans_internal_curator_usage_recomputes_counts_and_updates_settings() {
        let tmp = TempDirGuard::new("v073-clean-internal-loop");
        let home_dir = tmp.path.join("home");
        let data_dir = tmp.path.join("data");
        let store = SevoStore::open_with_home(data_dir.clone(), home_dir.clone())
            .expect("open store with home");

        let pinned = store
            .create_note("Sevo", "置顶规范", "# 置顶规范\n\n- 必守。\n")
            .expect("create pinned");
        store.toggle_note_pin(&pinned.id, true).unwrap();
        let normal = store
            .create_note("Sevo", "真实曝光笔记", "# 真实曝光笔记\n\n- 真实使用。\n")
            .expect("create normal");

        // Real user sessions (1 expose + 1 read)
        store
            .record_session_note_exposures("real-sess-1", "/Users/alice/workspace/sevo", &[normal.id.clone()])
            .unwrap();
        store
            .record_session_note_read("real-sess-1", "/Users/alice/workspace/sevo", &normal.id)
            .unwrap();

        // Polluted internal curator temp cwds (Unix + Windows + sevo-curator + delegation_artifacts)
        store
            .record_session_note_exposures(
                "curator-sess-1",
                "/Users/alice/.sevo/temp/curator-123",
                &[normal.id.clone()],
            )
            .unwrap();
        store
            .record_session_note_exposures(
                "curator-sess-2",
                r"C:\Users\alice\.sevo\temp\curator-456",
                &[normal.id.clone()],
            )
            .unwrap();
        store
            .record_session_note_exposures(
                "curator-sess-3",
                "/tmp/sevo-curator-789",
                &[normal.id.clone()],
            )
            .unwrap();
        store
            .record_session_note_read(
                "curator-sess-4",
                "/Users/alice/.canvas-dev/data/delegation_artifacts/chat-1",
                &normal.id,
            )
            .unwrap();
        // Also simulate pinned note polluted directly in DB
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 99 WHERE id = ?1",
                params![pinned.id],
            )
            .unwrap();
        assert_eq!(store.read_note(&normal.id).unwrap().exposed_count, 4);
        assert_eq!(store.read_note(&normal.id).unwrap().hit_count, 2);

        // Legacy antigravity engine override with args = ["acp"]
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "antigravity".to_string(),
                label: "Antigravity (agy)".to_string(),
                protocol: "acp".to_string(),
                command: "agy".to_string(),
                args: vec!["acp".to_string()],
                env: BTreeMap::new(),
                model: "gemini-4-hydrogen".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();

        // Legacy spam error logs vs legitimate error/ok logs
        let seeded_logs = vec![
            AutomationRunLog {
                id: "spam-1".to_string(),
                started_at: "2026-12-06 10:00:00".to_string(),
                finished_at: "2026-12-06 10:00:02".to_string(),
                trigger: "hook_event".to_string(),
                ok: false,
                summary: "高质量提炼失败：未能从本机 CLI 输出中解析出合法的 JSON 审编结果".to_string(),
                scanned_added: 0,
                triaged_kept: 0,
                triaged_dismissed: 0,
                proposals_created: 0,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: String::new(),
                quality_engine_used: "antigravity".to_string(),
                error: "未能从本机 CLI 输出中解析出合法的 JSON 审编结果".to_string(),
            },
            AutomationRunLog {
                id: "spam-2".to_string(),
                started_at: "2026-12-06 10:00:05".to_string(),
                finished_at: "2026-12-06 10:01:05".to_string(),
                trigger: "hook_event".to_string(),
                ok: false,
                summary: "ACP 调用 session/new 连续 60 秒无响应".to_string(),
                scanned_added: 0,
                triaged_kept: 0,
                triaged_dismissed: 0,
                proposals_created: 0,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: String::new(),
                quality_engine_used: "antigravity".to_string(),
                error: "ACP 调用 session/new 连续 60 秒无响应".to_string(),
            },
            AutomationRunLog {
                id: "real-err".to_string(),
                started_at: "2026-12-06 10:02:00".to_string(),
                finished_at: "2026-12-06 10:02:03".to_string(),
                trigger: "auto".to_string(),
                ok: false,
                summary: "网络连接超时".to_string(),
                scanned_added: 0,
                triaged_kept: 0,
                triaged_dismissed: 0,
                proposals_created: 0,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: String::new(),
                quality_engine_used: String::new(),
                error: "网络连接超时".to_string(),
            },
            AutomationRunLog {
                id: "real-ok".to_string(),
                started_at: "2026-12-06 10:03:00".to_string(),
                finished_at: "2026-12-06 10:03:05".to_string(),
                trigger: "manual".to_string(),
                ok: true,
                summary: "巡检完成".to_string(),
                scanned_added: 1,
                triaged_kept: 1,
                triaged_dismissed: 0,
                proposals_created: 1,
                auto_applied_count: 0,
                gate_held_count: 0,
                fast_engine_used: "fast".to_string(),
                quality_engine_used: "quality".to_string(),
                error: String::new(),
            },
        ];
        store
            .set_setting(
                "automation_run_logs_json",
                &serde_json::to_string(&seeded_logs).unwrap(),
            )
            .unwrap();

        let mcp_cache_dir = home_dir
            .join(".gemini")
            .join("antigravity-cli")
            .join("mcp")
            .join("sevo_submit");
        fs::create_dir_all(&mcp_cache_dir).unwrap();
        fs::write(mcp_cache_dir.join("schema.json"), "{}").unwrap();

        store
            .set_setting("migration_v073_clean_internal_curator_loop_v1", "")
            .unwrap();
        store.run_startup_data_migrations().expect("run v073 migration");

        // 1. Polluted usage records deleted; real user expose & hit preserved!
        let n_after = store.read_note(&normal.id).unwrap();
        assert_eq!(n_after.exposed_count, 1);
        assert_eq!(n_after.hit_count, 1);
        assert_eq!(store.read_note(&pinned.id).unwrap().exposed_count, 0);

        let remaining_usage: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM note_session_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining_usage, 2); // 1 real expose + 1 real read

        // 2. Antigravity args updated in-place
        let (overrides, _) = store.get_curator_engine_overrides().unwrap();
        let agy = overrides.iter().find(|e| e.id == "antigravity").unwrap();
        assert_eq!(
            agy.args,
            vec![
                "acp".to_string(),
                "--include-default-customizations=false".to_string()
            ]
        );
        assert_eq!(agy.model, "gemini-4-hydrogen");

        // 3. Spam logs cleaned while real error & ok logs preserved
        let after_logs = store.list_automation_run_logs().unwrap();
        assert_eq!(after_logs.len(), 2);
        assert!(after_logs.iter().any(|l| l.id == "real-err"));
        assert!(after_logs.iter().any(|l| l.id == "real-ok"));

        // 4. Old MCP cache removed
        assert!(!mcp_cache_dir.exists());
        assert_eq!(
            store
                .get_setting("migration_v073_clean_internal_curator_loop_v1", "")
                .unwrap(),
            "1"
        );
    }

    #[test]
    fn test_v075_strict_admission_slim_refinement_and_bootstrap_isolation_ranking() {
        let tmp = TempDirGuard::new("v075-admission-bootstrap");
        let repo_dir = tmp.path.join("demo-app");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        fs::write(
            repo_dir.join("src/live.ts"),
            "export const activeRunnerHook = () => 1;\n",
        )
        .expect("write live.ts");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-app", &repo_dir.to_string_lossy())
            .expect("bind repo");

        // 1. New note > 550 chars must be rejected by evaluate_autonomous_admission
        let overlong_new = format!("# 超长新增笔记\n\n{}\n", "这是一段凑字数的冗长背景描述。".repeat(45));
        assert!(overlong_new.chars().count() > 550);
        let prop_overlong = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "新增".to_string(),
                title: "超长新增笔记".to_string(),
                scene: "测试新增字数闸门".to_string(),
                note_id: None,
                target_slug: Some("overlong-new".to_string()),
                before_text: None,
                after_text: overlong_new,
                trigger_hint: Some("测试新增闸门".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit overlong new")
            .proposal;
        let err_new = store
            .evaluate_autonomous_admission(&prop_overlong)
            .expect_err("new note > 550 chars must be rejected");
        assert!(err_new.contains("550"));

        // 2. 1200-char bloated note compacted to 240-char structured refinement must PASS admission
        let bloated_body = format!(
            "# 臃肿历史笔记\n\n{}\n",
            "这是冗长且重复的旧版本过程记录和无效日志摘录，需要自动脱水瘦身为精炼卡片。".repeat(32)
        );
        assert!(bloated_body.chars().count() > 1100);
        let bloated_note = store
            .create_note("demo-app", "臃肿历史笔记", &bloated_body)
            .expect("create bloated note");
        let compact_body = format!(
            "# 臃肿历史笔记\n\n- 核心边界：高密度规则约束与真实源码路径校验保持一致，避免跨模块重复定义与过期参数残留。\n- 验证门禁：提交前运行 `cargo test` 与 `pnpm build` 检查。\n- 交付要求：仅保留跨会话真实暗坑与路径锚点，不抄录源码签名。\n"
        );
        let compact_len = compact_body.chars().count();
        assert!(
            (120..=300).contains(&compact_len),
            "compact_len={compact_len}"
        );
        let prop_compact = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "修正".to_string(),
                title: "脱水瘦身《臃肿历史笔记》".to_string(),
                scene: "自动精简超长笔记".to_string(),
                note_id: Some(bloated_note.id.clone()),
                target_slug: None,
                before_text: Some(bloated_body),
                after_text: compact_body,
                trigger_hint: Some("精简超长规则时查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit compact")
            .proposal;
        store
            .evaluate_autonomous_admission(&prop_compact)
            .expect("structured slim refinement >= 120 chars must pass autonomous admission");

        // 2b. Normal note growing > 650 chars must be rejected, while > 650 note slimming down (e.g. 1100 -> 700) is allowed
        let small_note = store
            .create_note(
                "demo-app",
                "普通短笔记",
                "# 普通短笔记\n\n- 原始简短条目一\n- 原始简短条目二\n",
            )
            .expect("create small note");
        let over_650 = format!("# 普通短笔记\n\n{}\n", "扩展内容超出六百五十字限制。".repeat(55));
        assert!(over_650.chars().count() > 650);
        let prop_over_650 = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "修正".to_string(),
                title: "扩写超限".to_string(),
                scene: "测试修订上限".to_string(),
                note_id: Some(small_note.id.clone()),
                target_slug: None,
                before_text: Some(small_note.content.clone()),
                after_text: over_650,
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
            })
            .expect("submit over 650")
            .proposal;
        let err_650 = store
            .evaluate_autonomous_admission(&prop_over_650)
            .expect_err("edit growing past 650 chars must be rejected");
        assert!(err_650.contains("650"));

        // 3. bootstrap_project isolates non-pinned notes with missing path or missing symbol,
        //    keeps pinned notes, and ranks hit notes ahead of dormant zero-hit notes
        let n_stale_path = store
            .create_note(
                "demo-app",
                "失效路径笔记",
                "# 失效路径笔记\n\n- 修改 `src/removed_file.ts` 前先核对。\n",
            )
            .expect("create stale path note");
        let n_stale_sym = store
            .create_note(
                "demo-app",
                "消亡符号笔记",
                "# 消亡符号笔记\n\n- 调用 `shareCardStyleKey` 和 `cupStickerBuilder`。\n",
            )
            .expect("create stale sym note");
        let n_pinned_stale = store
            .create_note(
                "demo-app",
                "置顶保留笔记",
                "# 置顶保留笔记\n\n- 旧脚本 `src/legacy_only.ts` 保留提醒。\n",
            )
            .expect("create pinned stale note");
        store
            .toggle_note_pin(&n_pinned_stale.id, true)
            .expect("pin note");

        let n_dormant_newer = store
            .create_note(
                "demo-app",
                "长期曝光零点阅笔记",
                "# 长期曝光零点阅笔记\n\n- `activeRunnerHook` 基础说明。\n",
            )
            .expect("create dormant note");
        let n_useful = store
            .create_note(
                "demo-app",
                "高频实效笔记",
                "# 高频实效笔记\n\n- 调用 `activeRunnerHook` 时必须校验超时。\n",
            )
            .expect("create useful note");

        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 20, hit_count = 0, updated_at = '2099-01-02 00:00:00' WHERE id = ?1",
                params![n_dormant_newer.id],
            )
            .expect("set dormant stats");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 10, hit_count = 5, updated_at = '2026-01-01 00:00:00' WHERE id = ?1",
                params![n_useful.id],
            )
            .expect("set useful stats");

        let pack = store
            .bootstrap_project(Some("demo-app"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap demo-app");
        let map_ids: Vec<&str> = pack.note_map.iter().map(|n| n.note_id.as_str()).collect();
        assert!(!map_ids.contains(&n_stale_path.id.as_str()));
        assert!(!map_ids.contains(&n_stale_sym.id.as_str()));
        assert!(map_ids.contains(&n_pinned_stale.id.as_str()));
        assert!(map_ids.contains(&n_useful.id.as_str()));
        assert!(map_ids.contains(&n_dormant_newer.id.as_str()));

        let pos_pinned = map_ids
            .iter()
            .position(|id| *id == n_pinned_stale.id)
            .unwrap();
        let pos_useful = map_ids.iter().position(|id| *id == n_useful.id).unwrap();
        let pos_dormant = map_ids
            .iter()
            .position(|id| *id == n_dormant_newer.id)
            .unwrap();
        assert!(pos_pinned < pos_useful);
        assert!(
            pos_useful < pos_dormant,
            "high hit_count note must rank before dormant zero-hit note: {map_ids:?}"
        );
    }

    #[test]
    fn test_v075_historical_reference_repos_do_not_suppress_primary_repo_detection() {
        let tmp = TempDirGuard::new("v075-multi-repo-ref-guard");
        let repo_dir = tmp.path.join("screeps-bot");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        fs::write(
            repo_dir.join("src/main.ts"),
            "export const activeLoop = () => 1;\n",
        )
        .expect("write main.ts");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("screeps-bot", &repo_dir.to_string_lossy())
            .expect("bind primary repo");

        // Primary repo + external reference repos + one same-owner sibling sub-repo
        for rid in [
            "github.com/zkl2333/screeps-bot",
            "github.com/bencbartlett/overmind",
            "github.com/screeps/engine",
            "github.com/zkl2333/screeps-assistant",
        ] {
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO project_identities (repo_identity, project, manual, updated_at)
                     VALUES (?1, 'screeps-bot', 0, '2026-12-06 10:00:00')",
                    params![rid],
                )
                .expect("insert repo identity");
        }

        // 1. Primary repo note with dead symbol & missing unprefixed path MUST be detected (not suppressed by overmind/screeps/engine)
        let n_dead = store
            .create_note(
                "screeps-bot",
                "废弃 `_rampartBackoff` 调度",
                "# 废弃 `_rampartBackoff` 调度\n\n- 原实现在 `roles/legacy-worker.ts` 中调用 `_rampartBackoff`。\n",
            )
            .expect("create dead primary note");

        // 2. Sibling sub-repo note mentioning xxscreeps or screeps-assistant MUST remain exempted
        let n_xx = store
            .create_note(
                "screeps-bot",
                "xxscreeps 私有服兼容",
                "# xxscreeps 私有服兼容\n\n- 仅 `xxscreeps` 引擎加载 `mods/compat.js` 与 `xxCustomHook`。\n",
            )
            .expect("create xxscreeps note");
        let n_sib = store
            .create_note(
                "screeps-bot",
                "screeps-assistant 联动脚本",
                "# screeps-assistant 联动脚本\n\n- 辅助仓 `screeps-assistant` 入口 `cli/sync.ts`。\n",
            )
            .expect("create sibling note");

        let report = store.get_rsi_health_report().expect("rsi report");
        let stale_dead = report
            .stale_anchors
            .iter()
            .find(|s| s.note_id == n_dead.id)
            .expect("primary note with dead path/symbol must appear in stale_anchors");
        assert!(
            stale_dead
                .missing_anchors
                .contains(&"symbol:_rampartBackoff".to_string()),
            "expected symbol:_rampartBackoff in {:?}",
            stale_dead.missing_anchors
        );
        assert!(
            !report.stale_anchors.iter().any(|s| s.note_id == n_xx.id),
            "xxscreeps note must remain exempted"
        );
        assert!(
            !report.stale_anchors.iter().any(|s| s.note_id == n_sib.id),
            "sibling sub-repo note must remain exempted"
        );

        let pack = store
            .bootstrap_project(Some("screeps-bot"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap screeps-bot");
        let map_ids: Vec<&str> = pack.note_map.iter().map(|n| n.note_id.as_str()).collect();
        assert!(
            !map_ids.contains(&n_dead.id.as_str()),
            "primary stale note must be isolated from bootstrap note_map"
        );
        assert!(map_ids.contains(&n_xx.id.as_str()));
        assert!(map_ids.contains(&n_sib.id.as_str()));
    }
}
