use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use rusqlite::{params, OptionalExtension};

use crate::models::{
    Clue, DiscoveredRepo,
    ProjectBoundPath,
    ProjectMappingRecord, ProjectRuleGroup, SyncProjectIdentity,
};
use crate::rsi;
use super::*;
use super::fts_and_text::{is_absolute_disk_path, is_path_like_anchor, normalize_anchor_path, slugify};
use super::sync_and_spaces::dedup_non_empty_strings;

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

/// 统一拦截内部维护目录、配额探针临时目录及 ZCode 临时工作区，避免向 Hook 队列与 note_session_usage 写入噪音记录。
pub fn is_ephemeral_or_internal_cwd(cwd: &str) -> bool {
    let norm = cwd.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/.sevo/temp")
        || norm.contains("/sevo-curator-")
        || norm.contains("delegation_artifacts")
        || norm.contains("tspace-quota-")
        || norm.contains("/.zcode/workspace/")
        || norm.ends_with("/.zcode/workspace")
        || norm.contains("/.zcode/tmp/")
        || norm.ends_with("/.zcode/tmp")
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

pub(super) fn is_current_os_username(name: &str) -> bool {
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

pub(super) fn clue_project_needs_reclassify(clue: &Clue) -> bool {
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

pub(super) fn dir_name_from_path(raw: &str) -> Option<String> {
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

pub(super) fn extract_worktree_main_repo_and_name(raw: &str) -> Option<(String, String)> {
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


impl SevoStore {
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
/// 仅当笔记显式提及同 owner/同前缀子仓名时才视作跨子仓笔记。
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

    let mut sub_repo_names: Vec<String> = Vec::new();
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
                if old_proj == clean_project && old_manual == manual {
                    return Ok(false);
                }
                let incoming_wins = match (manual, old_manual) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => ts >= old_ts,
                };
                if !incoming_wins {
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


}
