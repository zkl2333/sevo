use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::agent_catalog::{resolve_all_agents, ResolvedAgentSpec};
use crate::agent_hub::user_home_dir;
use crate::models::{Clue, RsiSkillIssueItem, SyncedSkillSummary};
use crate::rsi;
use crate::skill_sync::{self, MANAGED_MARKER_FILE};
use crate::store::SevoStore;

const CANONICAL_SKILLS_DIR: &str = "skills";
const SKILL_HUB_META_FILE: &str = "skill_hub_meta.json";
const WORKFLOW_KIND: &str = "workflow";
const EXTERNAL_MIRROR_KIND: &str = "external_mirror";
const MANAGED_BY_SEVO: &str = "sevo";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowSkillMarker {
    managed_by: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    source_slug: String,
    #[serde(default)]
    content_hash: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    source_path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowSkillMeta {
    #[serde(default)]
    target_agents: Vec<String>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    adopted_from: Vec<String>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    external_source_path: String,
    #[serde(default)]
    external_source_kind: String,
    #[serde(default)]
    external_source_label: String,
    #[serde(default)]
    repo_url: String,
    #[serde(default)]
    external_source_detail: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSkillOrigin {
    pub is_external: bool,
    pub source_kind: String,
    pub source_label: String,
    pub repo_url: String,
    pub source_detail: String,
    #[serde(default)]
    pub can_update: bool,
    #[serde(default)]
    pub update_method: String,
    #[serde(default)]
    pub collection_key: String,
    #[serde(default)]
    pub collection_label: String,
    #[serde(default)]
    pub collection_kind: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillHubMeta {
    #[serde(default)]
    project_index_target_agents: Vec<String>,
    #[serde(default)]
    project_index_targets_initialized: bool,
    #[serde(default)]
    workflow_skills: BTreeMap<String, WorkflowSkillMeta>,
    #[serde(default)]
    last_synced_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkillTargetInfo {
    pub id: String,
    pub label: String,
    pub tier: u8,
    pub is_custom: bool,
    pub installed: bool,
    pub skills_dir: String,
    pub canonical_skills_shared: bool,
    pub managed_workflow_count: usize,
    pub project_index_count: usize,
    pub unmanaged_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillTargetSyncStatus {
    pub agent_id: String,
    pub agent_label: String,
    pub skills_dir: String,
    /// source | synced | drifted | missing | conflict
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedWorkflowSkill {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub canonical_path: String,
    pub content_hash: String,
    pub line_count: usize,
    pub extra_files_count: usize,
    pub enabled: bool,
    pub target_agents: Vec<String>,
    pub adopted_from: Vec<String>,
    pub updated_at: String,
    pub has_drift: bool,
    pub target_statuses: Vec<SkillTargetSyncStatus>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub external_source_path: String,
    #[serde(default)]
    pub source_missing: bool,
    #[serde(default)]
    pub origin: ExternalSkillOrigin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSkillLocation {
    pub agent_ids: Vec<String>,
    pub agent_labels: Vec<String>,
    pub dir_path: String,
    pub skill_file_path: String,
    pub content_hash: String,
    pub line_count: usize,
    pub extra_files_count: usize,
    pub description: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub origin: ExternalSkillOrigin,
    #[serde(default)]
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSkillGroup {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub has_duplicate: bool,
    pub has_drift: bool,
    pub locations: Vec<DiscoveredSkillLocation>,
    #[serde(default)]
    pub origin: ExternalSkillOrigin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillHubState {
    pub canonical_dir: String,
    pub project_index_enabled: bool,
    pub project_index_target_agents: Vec<String>,
    pub last_synced_at: String,
    pub agent_targets: Vec<AgentSkillTargetInfo>,
    pub workflow_skills: Vec<ManagedWorkflowSkill>,
    pub unmanaged_skills: Vec<DiscoveredSkillGroup>,
    pub project_index_skills: Vec<SyncedSkillSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSkillDetail {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub content: String,
    pub canonical_path: String,
    pub extra_files: Vec<String>,
    pub target_agents: Vec<String>,
    pub enabled: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub external_source_path: String,
    #[serde(default)]
    pub source_missing: bool,
    #[serde(default)]
    pub origin: ExternalSkillOrigin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveWorkflowSkillInput {
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub content: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub target_agents: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptSkillInput {
    pub slug: String,
    pub source_dir_path: String,
    #[serde(default)]
    pub target_agents: Vec<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub repo_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSkillDistributionInput {
    pub slug: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub target_agents: Vec<String>,
    pub read_only: Option<bool>,
    pub external_source_path: Option<String>,
    pub repo_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateExternalSkillInput {
    pub slug: String,
    #[serde(default)]
    pub source_dir_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSkillUpdateResult {
    pub slug: String,
    pub updated: bool,
    pub update_method: String,
    pub synced_targets: usize,
    pub message: String,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSyncMultiResult {
    pub synced_dirs: Vec<String>,
    pub workflow_mirrors_written: usize,
    pub project_index_synced: usize,
    pub warnings: Vec<String>,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteWorkflowSkillInput {
    pub slug: String,
    #[serde(default = "default_true")]
    pub delete_target_mirrors: bool,
    #[serde(default)]
    pub delete_external_source: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteUnmanagedSkillInput {
    pub slug: String,
    pub dir_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDeleteResult {
    pub slug: String,
    pub deleted_count: usize,
    pub removed_symlinks_count: usize,
    pub deleted_paths: Vec<String>,
    pub backup_dir: String,
    pub message: String,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchSkillFailure {
    pub slug: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchAdoptSkillItem {
    pub slug: String,
    pub source_dir_path: String,
    #[serde(default)]
    pub repo_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchAdoptUnmanagedSkillsInput {
    pub items: Vec<BatchAdoptSkillItem>,
    #[serde(default)]
    pub target_agents: Vec<String>,
    #[serde(default)]
    pub management_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchAdoptUnmanagedSkillsResult {
    pub total: usize,
    pub succeeded_count: usize,
    pub failed_count: usize,
    pub synced_targets: usize,
    pub failures: Vec<BatchSkillFailure>,
    pub message: String,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchUpdateExternalSkillsInput {
    pub items: Vec<UpdateExternalSkillInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchUpdateExternalSkillsResult {
    pub total: usize,
    pub updated_count: usize,
    pub up_to_date_count: usize,
    pub failed_count: usize,
    pub synced_targets: usize,
    pub failures: Vec<BatchSkillFailure>,
    pub message: String,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDeleteWorkflowSkillsInput {
    pub slugs: Vec<String>,
    #[serde(default = "default_true", alias = "deleteTargetMirrors")]
    pub delete_mirrors: bool,
    #[serde(default)]
    pub delete_external_source: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteUnmanagedSkillLocationsInput {
    pub slug: String,
    pub dir_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDeleteUnmanagedSkillsInput {
    pub items: Vec<DeleteUnmanagedSkillLocationsInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDeleteSkillsResult {
    pub total_skills: usize,
    pub deleted_skills: usize,
    pub deleted_paths: Vec<String>,
    pub removed_symlinks: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub backup_dir: String,
    pub failures: Vec<BatchSkillFailure>,
    pub message: String,
    pub state: SkillHubState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillDeleteManifestItem {
    original_path: String,
    is_symlink: bool,
    symlink_target: String,
    archived_subdir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillDeleteManifest {
    deleted_at: String,
    slug: String,
    items: Vec<SkillDeleteManifestItem>,
}

#[derive(Debug, Clone)]
pub struct ManagedSkillSummaryEntry {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub source_dir: PathBuf,
}

fn canonical_root(data_dir: &Path) -> PathBuf {
    data_dir.join(CANONICAL_SKILLS_DIR)
}

fn load_meta(data_dir: &Path) -> SkillHubMeta {
    fs::read_to_string(data_dir.join(SKILL_HUB_META_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<SkillHubMeta>(&s).ok())
        .unwrap_or_default()
}

fn save_meta(data_dir: &Path, meta: &SkillHubMeta) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(meta)
        .map_err(|e| format!("序列化 Skills Hub 元数据失败: {e}"))?;
    fs::write(data_dir.join(SKILL_HUB_META_FILE), format!("{text}\n"))
        .map_err(|e| format!("保存 Skills Hub 元数据失败: {e}"))
}

fn normalize_slug(raw: &str) -> Result<String, String> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if matches!(ch, '-' | '_' | ' ' | '.') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let clean = slug.trim_matches('-').to_string();
    if clean.is_empty() {
        return Err("Skill 标识（slug）必须包含英文字母或数字（例如 deploy-release）".to_string());
    }
    if clean.starts_with("sevo-") {
        return Err("`sevo-` 前缀保留给自动编译的项目知识索引，请换一个工作流 Skill 标识".to_string());
    }
    Ok(clean)
}

const MAX_SKILL_HASH_DEPTH: usize = 4;
const MAX_SKILL_HASH_FILES: usize = 200;

fn is_skipped_skill_subdir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git"
            | ".github"
            | ".claude-plugin"
            | ".codex-plugin"
            | ".agents"
            | "node_modules"
            | ".venv"
            | "venv"
            | "__pycache__"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | ".nuxt"
            | ".cache"
            | ".pytest_cache"
            | "vendor"
            | ".idea"
            | ".vscode"
    )
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn fnv1a_feed(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
}

/// 快速且安全地计算 Skill 目录内容指纹：
/// 1. 跳过 `node_modules` / `.git` / `.venv` / Windows 保留设备名（如 `nul`）；
/// 2. 递归子目录绝不跟随嵌套 Symlink / NTFS Junction，且限制深度与文件数上限；
/// 3. 对 `SKILL.md` 全量哈希正文内容，对附属文件仅哈希 `(相对路径, 字节长度)`，
///    彻底避免 Windows Defender 扫描几百个附属脚本或 26MB 二进制文件导致卡顿。
fn fnv1a_64_dir(dir: &Path) -> (String, usize) {
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    collect_relative_files(dir, dir, 0, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut extra_count = 0usize;
    for (rel, len) in &files {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str != "SKILL.md" {
            extra_count += 1;
        }
        fnv1a_feed(&mut hash, rel_str.as_bytes());
        fnv1a_feed(&mut hash, &[0xff]);

        if rel_str == "SKILL.md" {
            if let Ok(bytes) = fs::read(dir.join(rel)) {
                fnv1a_feed(&mut hash, &bytes);
            } else {
                fnv1a_feed(&mut hash, &len.to_le_bytes());
            }
        } else {
            fnv1a_feed(&mut hash, b"META:");
            fnv1a_feed(&mut hash, &len.to_le_bytes());
        }
    }
    (format!("{hash:016x}"), extra_count)
}

fn fnv1a_64_dir_cached(
    dir: &Path,
    cache: &mut BTreeMap<String, (String, usize)>,
) -> (String, usize) {
    let phys_key = fs::canonicalize(dir)
        .map(|p| normalize_dir_key(&p))
        .unwrap_or_else(|_| normalize_dir_key(dir));
    if let Some(hit) = cache.get(&phys_key) {
        return hit.clone();
    }
    let val = fnv1a_64_dir(dir);
    cache.insert(phys_key, val.clone());
    val
}

fn collect_relative_files(
    base: &Path,
    cur: &Path,
    depth: usize,
    out: &mut Vec<(PathBuf, u64)>,
) {
    if depth > MAX_SKILL_HASH_DEPTH || out.len() >= MAX_SKILL_HASH_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(cur) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SKILL_HASH_FILES {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == MANAGED_MARKER_FILE
            || name == ".DS_Store"
            || name == "Thumbs.db"
            || is_windows_reserved_name(&name)
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // 子目录内绝不跟随 Symlink / NTFS Junction，彻底防循环与 18x 重复膨胀
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            if is_skipped_skill_subdir(&name) {
                continue;
            }
            collect_relative_files(base, &p, depth + 1, out);
        } else if ft.is_file() {
            if let Ok(rel) = p.strip_prefix(base) {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((rel.to_path_buf(), len));
            }
        }
    }
}

fn parse_skill_frontmatter(content: &str, fallback_slug: &str) -> (String, String) {
    let mut name = fallback_slug.to_string();
    let mut description = String::new();
    let trimmed = content.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let lines: Vec<&str> = fm.lines().collect();
            let mut i = 0usize;
            while i < lines.len() {
                let line = lines[i].trim();
                if let Some(val) = line.strip_prefix("name:") {
                    let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                    if !cleaned.is_empty() {
                        name = cleaned.to_string();
                    }
                } else if let Some(val) = line.strip_prefix("description:") {
                    let v = val.trim();
                    if v == ">-" || v == ">" || v == "|" || v == "|-" {
                        let mut block = Vec::new();
                        let mut j = i + 1;
                        while j < lines.len()
                            && (lines[j].starts_with(' ') || lines[j].starts_with('\t'))
                        {
                            let seg = lines[j].trim();
                            if !seg.is_empty() {
                                block.push(seg);
                            }
                            j += 1;
                        }
                        description = block.join(" ");
                        i = j.saturating_sub(1);
                    } else {
                        description = v.trim_matches('"').trim_matches('\'').trim().to_string();
                    }
                }
                i += 1;
            }
        }
    }
    if description.is_empty() {
        for line in content.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with("---") || t.starts_with('#') || t.starts_with("name:")
            {
                continue;
            }
            description = t.chars().take(120).collect();
            break;
        }
    }
    (name, description)
}

fn read_sevo_marker(dir: &Path) -> Option<WorkflowSkillMarker> {
    let raw = fs::read_to_string(dir.join(MANAGED_MARKER_FILE)).ok()?;
    let m: WorkflowSkillMarker = serde_json::from_str(&raw).ok()?;
    if m.managed_by == MANAGED_BY_SEVO {
        Some(m)
    } else {
        None
    }
}

fn is_project_index_dir(dir_name: &str, dir: &Path) -> bool {
    if !dir_name.starts_with("sevo-") {
        return false;
    }
    match read_sevo_marker(dir) {
        Some(m) => m.kind != WORKFLOW_KIND && m.kind != EXTERNAL_MIRROR_KIND,
        None => false,
    }
}

fn is_managed_skill_marker_kind(kind: &str) -> bool {
    kind == WORKFLOW_KIND || kind == EXTERNAL_MIRROR_KIND
}

fn copy_skill_dir_contents(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目标技能目录失败 ({}): {e}", dst.display()))?;

    // 清理目标目录里除 .sevo-managed.json 外的旧文件，保证与真源完全一致
    if let Ok(entries) = fs::read_dir(dst) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == MANAGED_MARKER_FILE {
                continue;
            }
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }

    copy_dir_recursive_excluding_marker(src, dst)
}

fn copy_dir_recursive_excluding_marker(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 ({}): {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("读取技能目录失败 ({}): {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == MANAGED_MARKER_FILE
            || name == ".DS_Store"
            || name == "Thumbs.db"
            || is_skipped_skill_subdir(&name)
            || is_windows_reserved_name(&name)
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if ft.is_dir() {
            copy_dir_recursive_excluding_marker(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to)
                .map_err(|e| format!("复制文件 {} -> {} 失败: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn default_project_index_targets(specs: &[ResolvedAgentSpec]) -> Vec<String> {
    let mut selected = Vec::new();
    let mut seen_dirs = BTreeSet::new();
    // 始终优先纳入已安装的 Agent（含 Antigravity、Claude、Codex 等）
    for s in specs {
        if s.is_installed() {
            let key = normalize_dir_key(&s.skills_dir);
            if seen_dirs.insert(key) {
                selected.push(s.id.clone());
            }
        }
    }
    // 兜底确保通用标准 ~/.agents/skills 在内
    if !selected.iter().any(|id| id == "codex" || id == "pi") {
        selected.push("pi".to_string());
    }
    selected
}

fn normalize_dir_key(p: &Path) -> String {
    let raw = p.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if cfg!(target_os = "windows") || cfg!(target_os = "macos") {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn ensure_frontmatter(slug: &str, name: &str, description: &str, content: &str) -> String {
    let trimmed = content.trim_start();
    if trimmed.starts_with("---") {
        return format!("{}\n", content.trim_end());
    }
    let final_name = if name.trim().is_empty() {
        slug
    } else {
        name.trim()
    };
    let final_desc = description
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ");
    format!(
        "---\nname: {final_name}\ndescription: \"{final_desc}\"\n---\n\n{}\n",
        content.trim()
    )
}

// ============================================================================
// External Skill URL Validation & Deterministic Origin Detector
// ============================================================================

pub const EXTERNAL_READONLY_GUARD_MSG: &str =
    "该 Skill 由外部安装维护，Sevo 不会修改其正文，请通过外部来源更新";

pub fn validate_external_http_url(url: &str) -> Result<String, String> {
    if url.chars().any(|c| c.is_control()) {
        return Err("外部链接包含非法换行或控制字符".to_string());
    }
    let trimmed = url.trim_matches(' ');
    if trimmed.is_empty() {
        return Err("外部链接不能为空".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>'))
    {
        return Err("外部链接包含非法空格或引号".to_string());
    }
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        return Err("仅允许打开 http:// 或 https:// 协议的外部链接".to_string());
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains('@') {
        return Err("外部链接缺少有效主机名".to_string());
    }
    Ok(trimmed.to_string())
}

fn is_owner_repo_shorthand(raw: &str) -> bool {
    let mut parts = raw.split('/');
    let Some(owner) = parts.next() else {
        return false;
    };
    let Some(repo) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || owner.is_empty() || repo.is_empty() {
        return false;
    }
    if owner.starts_with('.') || repo.starts_with('.') {
        return false;
    }
    let valid_part = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    valid_part(owner) && valid_part(repo)
}

fn strip_git_suffix_and_trailing_slash(url: &str) -> String {
    let mut s = url.trim().trim_end_matches('/').to_string();
    if let Some(stripped) = s.strip_suffix(".git") {
        s = stripped.trim_end_matches('/').to_string();
    }
    s
}

fn normalize_repo_url(raw: &str, allow_owner_repo_host: Option<&str>) -> Option<String> {
    let mut s = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("git+") {
        s = rest.trim();
    }
    let candidate = if s.starts_with("https://") || s.starts_with("http://") {
        strip_git_suffix_and_trailing_slash(s)
    } else if let Some(rest) = s.strip_prefix("git://") {
        strip_git_suffix_and_trailing_slash(&format!("https://{rest}"))
    } else if let Some(rest) = s.strip_prefix("ssh://") {
        let without_user = rest.split_once('@').map(|(_, r)| r).unwrap_or(rest);
        // 支持 ssh://git@github.com:22/owner/repo.git 或 ssh://git@github.com/owner/repo.git
        let normalized_host_path = if let Some((host_port, path)) = without_user.split_once('/') {
            let host = host_port.split(':').next().unwrap_or(host_port);
            format!("{host}/{path}")
        } else {
            without_user.to_string()
        };
        strip_git_suffix_and_trailing_slash(&format!("https://{normalized_host_path}"))
    } else if let Some(rest) = s.strip_prefix("git@") {
        // git@github.com:owner/repo.git
        let (host, path) = rest.split_once(':')?;
        let clean_path = path.trim_start_matches('/');
        strip_git_suffix_and_trailing_slash(&format!("https://{host}/{clean_path}"))
    } else if let Some(rest) = s.strip_prefix("github:") {
        let clean = rest.trim_start_matches('/');
        strip_git_suffix_and_trailing_slash(&format!("https://github.com/{clean}"))
    } else if let Some(rest) = s.strip_prefix("gitlab:") {
        let clean = rest.trim_start_matches('/');
        strip_git_suffix_and_trailing_slash(&format!("https://gitlab.com/{clean}"))
    } else if s.starts_with("github.com/")
        || s.starts_with("gitlab.com/")
        || s.starts_with("gitee.com/")
        || s.starts_with("codeberg.org/")
        || s.starts_with("bitbucket.org/")
    {
        strip_git_suffix_and_trailing_slash(&format!("https://{s}"))
    } else if let Some(host) = allow_owner_repo_host {
        let clean = strip_git_suffix_and_trailing_slash(s);
        if is_owner_repo_shorthand(&clean) {
            format!("https://{host}/{clean}")
        } else {
            return None;
        }
    } else {
        return None;
    };

    validate_external_http_url(&candidate).ok()
}

fn extract_repo_short_detail(repo_url: &str) -> String {
    let trimmed = repo_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| repo_url.trim().strip_prefix("http://"))
        .unwrap_or("");
    let parts: Vec<&str> = trimmed
        .split(['/', '?', '#'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() >= 3 {
        format!("{}/{}", parts[1], parts[2])
    } else if !parts.is_empty() {
        parts.join("/")
    } else {
        String::new()
    }
}

/// 解析 HTTP(S) URL 为 `(scheme_lower, host_with_non_default_port_lower, path_without_query_frag)`
fn parse_http_url_parts(raw: &str) -> Option<(String, String, String)> {
    let valid = validate_external_http_url(raw).ok()?;
    let (scheme, rest) = if let Some(r) = valid.strip_prefix("https://") {
        ("https".to_string(), r)
    } else if let Some(r) = valid.strip_prefix("http://") {
        ("http".to_string(), r)
    } else {
        return None;
    };
    let before_qf = rest.split(['?', '#']).next().unwrap_or("");
    let (raw_host, raw_path) = match before_qf.find('/') {
        Some(idx) => (&before_qf[..idx], &before_qf[idx..]),
        None => (before_qf, ""),
    };
    let mut host_lower = raw_host.trim().to_ascii_lowercase();
    if scheme == "https" {
        if let Some(h) = host_lower.strip_suffix(":443") {
            host_lower = h.to_string();
        }
    } else if scheme == "http" {
        if let Some(h) = host_lower.strip_suffix(":80") {
            host_lower = h.to_string();
        }
    }
    if host_lower.is_empty() {
        return None;
    }
    Some((scheme, host_lower, raw_path.to_string()))
}

/// 剥离代码仓 URL 中的 `/tree/...`、`/blob/...`、`/raw/...`、`/-/...` 子路径与 `.git` 后缀，
/// 得到 `(canonical_http_url, canonical_host_lower, repo_display_path)`。
fn canonicalize_repo_url_parts(url: &str) -> Option<(String, String, String)> {
    let (scheme, host_lower, path) = parse_http_url_parts(url)?;
    if path.to_ascii_lowercase().contains("/.well-known/skills") {
        return None;
    }
    let raw_segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if raw_segs.len() < 2 {
        return None;
    }
    let marker_idx = raw_segs
        .iter()
        .enumerate()
        .skip(2)
        .find(|(_, seg)| matches!(seg.to_ascii_lowercase().as_str(), "-" | "tree" | "blob" | "raw"))
        .map(|(idx, _)| idx);

    let mut segs: Vec<String> = match marker_idx {
        Some(idx) => raw_segs[..idx].iter().map(|s| (*s).to_string()).collect(),
        None => raw_segs[..2].iter().map(|s| (*s).to_string()).collect(),
    };
    if segs.len() < 2 {
        return None;
    }
    if let Some(last) = segs.last_mut() {
        if let Some(stripped) = last.strip_suffix(".git") {
            *last = stripped.to_string();
        }
    }
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    let canonical_host = host_lower
        .strip_prefix("www.")
        .unwrap_or(&host_lower)
        .to_string();
    let display_path = segs.join("/");
    let canonical_url = format!("{scheme}://{canonical_host}/{display_path}");
    Some((canonical_url, canonical_host, display_path))
}

/// 统一 URL 来源聚合键推导：
/// - 命中 `/.well-known/skills` -> `("well-known:<host>", "<host>", "well_known")`
/// - 命中代码仓 URL（剥离 `/tree/...`、`/blob/...`、`/raw/...`、`.git`）-> `("repo:<host>/<owner>/<repo>", "<owner>/<repo>", "repo")`
fn derive_collection_from_url(url: &str) -> Option<(String, String, String)> {
    let (_scheme, host_lower, path) = parse_http_url_parts(url)?;
    if path.to_ascii_lowercase().contains("/.well-known/skills") {
        return Some((
            format!("well-known:{host_lower}"),
            host_lower,
            "well_known".to_string(),
        ));
    }
    let (_canonical_url, canonical_host, display_path) = canonicalize_repo_url_parts(url)?;
    let canonical_repo = format!("{canonical_host}/{}", display_path.to_ascii_lowercase());
    Some((format!("repo:{canonical_repo}"), display_path, "repo".to_string()))
}

fn strip_inline_yaml_comment(raw: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_space = true;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double && prev_space => return raw[..idx].trim_end(),
            _ => {}
        }
        prev_space = ch.is_whitespace();
    }
    raw.trim_end()
}

fn clean_yaml_scalar(raw: &str) -> String {
    strip_inline_yaml_comment(raw)
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string()
}

fn parse_inline_yaml_string_list(raw: &str) -> Option<Vec<String>> {
    let cleaned = strip_inline_yaml_comment(raw).trim();
    if !cleaned.starts_with('[') || !cleaned.ends_with(']') {
        return None;
    }
    if let Ok(arr) = serde_json::from_str::<Vec<String>>(cleaned) {
        return Some(
            arr.into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        );
    }
    let inner = cleaned[1..cleaned.len() - 1].trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let items: Vec<String> = inner
        .split(',')
        .map(|part| part.trim().trim_matches('"').trim_matches('\'').trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    Some(items)
}

/// 解析 `SKILL.md` YAML frontmatter 中的 `metadata.requires.bins`；
/// 仅当恰好包含 1 个非空可执行文件名时返回 `Some(bin)`（零厂商/白名单特例）。
fn parse_frontmatter_single_required_bin(content: &str) -> Option<String> {
    let normalized = content.replace("\r\n", "\n");
    let trimmed = normalized.trim_start();
    let rest = trimmed.strip_prefix("---")?;
    let end_idx = rest.find("\n---")?;
    let fm = &rest[..end_idx];

    let lines: Vec<&str> = fm.lines().collect();
    let mut metadata_indent: Option<usize> = None;
    let mut requires_indent: Option<usize> = None;
    let mut bins_indent: Option<usize> = None;
    let mut found_bins: Option<Vec<String>> = None;

    for raw_line in lines {
        let trimmed_line = raw_line.trim();
        if trimmed_line.is_empty() || trimmed_line.starts_with('#') {
            continue;
        }
        let indent = raw_line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .count();

        if let Some(m_ind) = metadata_indent {
            if indent <= m_ind {
                metadata_indent = None;
                requires_indent = None;
                bins_indent = None;
            }
        }
        if let Some(r_ind) = requires_indent {
            if indent <= r_ind {
                requires_indent = None;
                bins_indent = None;
            }
        }
        if let Some(b_ind) = bins_indent {
            if indent < b_ind || (indent == b_ind && !trimmed_line.starts_with('-')) {
                bins_indent = None;
            }
        }

        if let Some(_b_ind) = bins_indent {
            if let Some(item_raw) = trimmed_line.strip_prefix('-') {
                if item_raw.is_empty()
                    || item_raw.starts_with(' ')
                    || item_raw.starts_with('\t')
                {
                    let val = clean_yaml_scalar(item_raw);
                    if !val.is_empty() {
                        found_bins.get_or_insert_with(Vec::new).push(val);
                    }
                    continue;
                }
            }
        }

        let Some((raw_key, raw_val)) = trimmed_line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val_trimmed = strip_inline_yaml_comment(raw_val).trim();

        if metadata_indent.is_none() {
            if indent == 0 && key == "metadata" {
                if val_trimmed.starts_with('{') {
                    if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(val_trimmed) {
                        if let Some(arr) = json_val
                            .get("requires")
                            .and_then(|r| r.get("bins"))
                            .and_then(|b| b.as_array())
                        {
                            let bins: Vec<String> = arr
                                .iter()
                                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                                .filter(|s| !s.is_empty())
                                .collect();
                            found_bins = Some(bins);
                            break;
                        }
                    }
                } else if val_trimmed.is_empty() {
                    metadata_indent = Some(indent);
                }
            }
            continue;
        }

        if requires_indent.is_none() {
            if key == "requires" {
                if val_trimmed.starts_with('{') {
                    if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(val_trimmed) {
                        if let Some(arr) = json_val.get("bins").and_then(|b| b.as_array()) {
                            let bins: Vec<String> = arr
                                .iter()
                                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                                .filter(|s| !s.is_empty())
                                .collect();
                            found_bins = Some(bins);
                            break;
                        }
                    }
                } else if val_trimmed.is_empty() {
                    requires_indent = Some(indent);
                }
            }
            continue;
        }

        if key == "bins" {
            if let Some(inline_items) = parse_inline_yaml_string_list(val_trimmed) {
                found_bins = Some(inline_items);
                break;
            } else if val_trimmed.is_empty() {
                bins_indent = Some(indent);
                found_bins = Some(Vec::new());
            }
        }
    }

    let bins = found_bins?;
    if bins.len() != 1 {
        return None;
    }
    let bin = bins[0].trim().to_string();
    if bin.is_empty() || bin.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(bin)
}

fn is_known_code_host_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com"
            | "www.github.com"
            | "gitlab.com"
            | "www.gitlab.com"
            | "gitee.com"
            | "www.gitee.com"
            | "codeberg.org"
            | "bitbucket.org"
            | "skills.sh"
            | "clawhub.ai"
            | "www.clawhub.ai"
    )
}

fn external_source_priority(kind: &str) -> u8 {
    match kind {
        "skills_lock" => 50,
        "clawhub" => 40,
        "plugin_manifest" => 30,
        "git_repo" => 20,
        "package_manifest" => 15,
        "frontmatter" => 10,
        "manual" => 5,
        _ => 0,
    }
}

fn is_high_confidence_external_kind(kind: &str) -> bool {
    matches!(kind, "skills_lock" | "clawhub" | "git_repo")
}

fn collection_signal_priority(orig: &ExternalSkillOrigin) -> u8 {
    if orig.collection_key.is_empty() {
        return 0;
    }
    if orig.collection_kind == "well_known" || orig.source_kind == "skills_lock" {
        return 40;
    }
    if orig.collection_kind == "plugin" || orig.source_kind == "plugin_manifest" {
        return 30;
    }
    if orig.collection_kind == "repo" {
        return 20;
    }
    if orig.collection_kind == "cli_bin" {
        return 10;
    }
    5
}

fn merge_external_origins(origins: &[ExternalSkillOrigin]) -> ExternalSkillOrigin {
    let best_collection = origins
        .iter()
        .filter(|o| !o.collection_key.is_empty())
        .max_by_key(|o| collection_signal_priority(o));

    let mut best: Option<&ExternalSkillOrigin> = None;
    for orig in origins {
        if !orig.is_external {
            continue;
        }
        let replace = match best {
            None => true,
            Some(cur) => {
                let p_new = external_source_priority(&orig.source_kind);
                let p_cur = external_source_priority(&cur.source_kind);
                p_new > p_cur
                    || (p_new == p_cur
                        && ((!cur.can_update && orig.can_update)
                            || (cur.can_update == orig.can_update
                                && cur.repo_url.is_empty()
                                && !orig.repo_url.is_empty())))
            }
        };
        if replace {
            best = Some(orig);
        }
    }
    let Some(primary) = best else {
        let mut fallback = ExternalSkillOrigin::default();
        if let Some(coll) = best_collection {
            fallback.collection_key = coll.collection_key.clone();
            fallback.collection_label = coll.collection_label.clone();
            fallback.collection_kind = coll.collection_kind.clone();
        }
        return fallback;
    };
    let mut out = primary.clone();

    let mut sorted_external: Vec<&ExternalSkillOrigin> =
        origins.iter().filter(|o| o.is_external).collect();
    sorted_external.sort_by(|a, b| {
        external_source_priority(&b.source_kind)
            .cmp(&external_source_priority(&a.source_kind))
            .then_with(|| b.can_update.cmp(&a.can_update))
    });

    if out.repo_url.is_empty() {
        if let Some(with_url) = sorted_external.iter().find(|o| !o.repo_url.is_empty()) {
            out.repo_url = with_url.repo_url.clone();
        }
    }
    if out.source_detail.is_empty() {
        if let Some(with_detail) = sorted_external.iter().find(|o| !o.source_detail.is_empty()) {
            out.source_detail = with_detail.source_detail.clone();
        }
    }
    if out.source_detail.is_empty() && !out.repo_url.is_empty() {
        out.source_detail = extract_repo_short_detail(&out.repo_url);
    }

    if out.source_kind == "plugin_manifest" {
        out.can_update = false;
        out.update_method.clear();
    } else if !out.can_update || out.update_method.is_empty() {
        if let Some(updatable) = sorted_external
            .iter()
            .find(|o| o.can_update && !o.update_method.is_empty())
        {
            out.can_update = true;
            out.update_method = updatable.update_method.clone();
        } else {
            out.can_update = false;
            out.update_method.clear();
        }
    }

    if let Some(coll) = best_collection {
        if collection_signal_priority(coll) > collection_signal_priority(&out) {
            out.collection_key = coll.collection_key.clone();
            out.collection_label = coll.collection_label.clone();
            out.collection_kind = coll.collection_kind.clone();
        }
    }
    if out.collection_key.is_empty() && !out.repo_url.is_empty() {
        if let Some((ck, cl, ckind)) = derive_collection_from_url(&out.repo_url) {
            out.collection_key = ck;
            out.collection_label = cl;
            out.collection_kind = ckind;
        }
    }
    out
}

#[derive(Debug, Clone)]
struct LockEntryInfo {
    repo_url: String,
    source_detail: String,
    collection_key: String,
    collection_label: String,
    collection_kind: String,
}

#[derive(Debug, Clone)]
struct InstalledPluginInfo {
    plugin_name: String,
    install_path_keys: Vec<String>,
    repo_url: String,
}

struct ExternalSkillDetector {
    skills_lock: BTreeMap<String, LockEntryInfo>,
    installed_plugins: Vec<InstalledPluginInfo>,
    forbidden_git_roots: BTreeSet<String>,
}

impl ExternalSkillDetector {
    fn load(home: &Path, data_dir: &Path) -> Self {
        let mut skills_lock = BTreeMap::new();
        for rel in [".agents/.skill-lock.json", ".agents/skills-lock.json"] {
            let path = home.join(rel);
            Self::load_skills_lock_file(&path, &mut skills_lock);
        }

        let mut installed_plugins = Vec::new();
        let plugins_path = home.join(".claude/plugins/installed_plugins.json");
        Self::load_installed_plugins_file(&plugins_path, &mut installed_plugins);

        let mut forbidden_git_roots = BTreeSet::new();
        for p in [home, data_dir] {
            forbidden_git_roots.insert(normalize_dir_key(p));
            if let Ok(cp) = fs::canonicalize(p) {
                forbidden_git_roots.insert(normalize_dir_key(&cp));
            }
        }

        Self {
            skills_lock,
            installed_plugins,
            forbidden_git_roots,
        }
    }

    fn load_skills_lock_file(path: &Path, out: &mut BTreeMap<String, LockEntryInfo>) {
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        let Some(skills_obj) = val.get("skills").and_then(|v| v.as_object()) else {
            return;
        };
        for (slug, entry) in skills_obj {
            let key = slug.trim().to_ascii_lowercase();
            if key.is_empty() || out.contains_key(&key) {
                continue;
            }
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let source = obj
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let source_type = obj
                .get("sourceType")
                .or_else(|| obj.get("source_type"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let source_url = obj
                .get("sourceUrl")
                .or_else(|| obj.get("source_url"))
                .or_else(|| obj.get("repoUrl"))
                .or_else(|| obj.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();

            let is_well_known = source_type == "well-known"
                || source_url.to_ascii_lowercase().contains("/.well-known/skills")
                || source.to_ascii_lowercase().contains("/.well-known/skills");

            if is_well_known {
                let parsed = parse_http_url_parts(source_url)
                    .or_else(|| parse_http_url_parts(source));
                let (repo_url, host_lower) = if let Some((scheme, host, path)) = parsed {
                    let norm_url = if path.to_ascii_lowercase().contains("/.well-known/skills") {
                        format!("{scheme}://{host}/.well-known/skills/index.json")
                    } else {
                        format!("{scheme}://{host}")
                    };
                    (norm_url, host)
                } else if source_type == "well-known" && !source.is_empty() {
                    let candidate_host = source.trim().trim_end_matches('/').to_ascii_lowercase();
                    let synthetic = format!("https://{candidate_host}/.well-known/skills/index.json");
                    if let Some((_scheme, host, _path)) = parse_http_url_parts(&synthetic) {
                        (format!("https://{host}/.well-known/skills/index.json"), host)
                    } else {
                        (String::new(), candidate_host)
                    }
                } else {
                    (String::new(), String::new())
                };

                let (collection_key, collection_label, collection_kind, source_detail) =
                    if !host_lower.is_empty() {
                        (
                            format!("well-known:{host_lower}"),
                            host_lower.clone(),
                            "well_known".to_string(),
                            host_lower,
                        )
                    } else {
                        (String::new(), String::new(), String::new(), source.to_string())
                    };
                out.insert(
                    key,
                    LockEntryInfo {
                        repo_url,
                        source_detail,
                        collection_key,
                        collection_label,
                        collection_kind,
                    },
                );
                continue;
            }

            let host_for_shorthand = match source_type.as_str() {
                "gitlab" => Some("gitlab.com"),
                "github" | "" => Some("github.com"),
                _ => None,
            };
            let raw_repo_url = normalize_repo_url(source_url, host_for_shorthand)
                .or_else(|| normalize_repo_url(source, host_for_shorthand))
                .unwrap_or_default();
            let (repo_url, collection_key, collection_label, collection_kind) =
                if !raw_repo_url.is_empty() {
                    if let Some((canon_url, canon_host, display_path)) =
                        canonicalize_repo_url_parts(&raw_repo_url)
                    {
                        let canon_repo =
                            format!("{canon_host}/{}", display_path.to_ascii_lowercase());
                        let label = extract_repo_short_detail(&canon_url);
                        (
                            canon_url,
                            format!("repo:{canon_repo}"),
                            if label.is_empty() { display_path } else { label },
                            "repo".to_string(),
                        )
                    } else if let Some((ck, cl, ckind)) = derive_collection_from_url(&raw_repo_url) {
                        (raw_repo_url, ck, cl, ckind)
                    } else if !source.is_empty() {
                        (
                            raw_repo_url,
                            format!("source:{}", source.to_ascii_lowercase()),
                            source.to_string(),
                            "repo".to_string(),
                        )
                    } else {
                        (raw_repo_url, String::new(), String::new(), String::new())
                    }
                } else if !source.is_empty() {
                    (
                        String::new(),
                        format!("source:{}", source.to_ascii_lowercase()),
                        source.to_string(),
                        "repo".to_string(),
                    )
                } else {
                    (String::new(), String::new(), String::new(), String::new())
                };
            let source_detail = if !source.is_empty() {
                source.to_string()
            } else if !repo_url.is_empty() {
                extract_repo_short_detail(&repo_url)
            } else {
                String::new()
            };
            out.insert(
                key,
                LockEntryInfo {
                    repo_url,
                    source_detail,
                    collection_key,
                    collection_label,
                    collection_kind,
                },
            );
        }
    }

    fn load_installed_plugins_file(path: &Path, out: &mut Vec<InstalledPluginInfo>) {
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        let plugins_map = val
            .get("plugins")
            .and_then(|v| v.as_object())
            .or_else(|| val.as_object());
        let Some(map) = plugins_map else {
            return;
        };
        for (plugin_key, entry) in map {
            let mut records: Vec<&serde_json::Map<String, serde_json::Value>> = Vec::new();
            if let Some(arr) = entry.as_array() {
                for item in arr {
                    if let Some(o) = item.as_object() {
                        records.push(o);
                    }
                }
            } else if let Some(o) = entry.as_object() {
                records.push(o);
            }
            for rec in records {
                let mut path_keys = Vec::new();
                for k in ["installPath", "install_path", "path"] {
                    if let Some(p_str) = rec.get(k).and_then(|v| v.as_str()) {
                        let p = Path::new(p_str.trim());
                        if !p_str.trim().is_empty() {
                            path_keys.push(normalize_dir_key(p));
                            if let Ok(cp) = fs::canonicalize(p) {
                                let ck = normalize_dir_key(&cp);
                                if !path_keys.contains(&ck) {
                                    path_keys.push(ck);
                                }
                            }
                        }
                    }
                }
                let repo_url = ["repository", "repoUrl", "homepage", "url"]
                    .iter()
                    .find_map(|k| {
                        rec.get(*k)
                            .and_then(extract_url_from_json_value)
                            .and_then(|u| normalize_repo_url(&u, None))
                    })
                    .unwrap_or_default();
                if !path_keys.is_empty() {
                    out.push(InstalledPluginInfo {
                        plugin_name: plugin_key.clone(),
                        install_path_keys: path_keys,
                        repo_url,
                    });
                }
            }
        }
    }

    fn is_forbidden_git_root(&self, candidate_root: &Path) -> bool {
        let key = normalize_dir_key(candidate_root);
        if self.forbidden_git_roots.contains(&key) {
            return true;
        }
        if let Ok(cp) = fs::canonicalize(candidate_root) {
            let ckey = normalize_dir_key(&cp);
            if self.forbidden_git_roots.contains(&ckey) {
                return true;
            }
            // 若 candidate_root 是 home 或 data_dir 的祖先目录（如 /Users 或 /），同样禁止
            for fkey in &self.forbidden_git_roots {
                if fkey.starts_with(&format!("{ckey}/")) {
                    return true;
                }
            }
        }
        for fkey in &self.forbidden_git_roots {
            if fkey.starts_with(&format!("{key}/")) {
                return true;
            }
        }
        false
    }

    fn detect(&self, slug: &str, dir: &Path) -> ExternalSkillOrigin {
        let mut signals: Vec<ExternalSkillOrigin> = Vec::new();
        let mut fallback_repo_urls: Vec<(u8, String)> = Vec::new();

        // 1. skills_lock 全局索引
        let slug_lower = slug.trim().to_ascii_lowercase();
        if let Some(lock_info) = self.skills_lock.get(&slug_lower) {
            signals.push(ExternalSkillOrigin {
                is_external: true,
                source_kind: "skills_lock".to_string(),
                source_label: "外部安装".to_string(),
                repo_url: lock_info.repo_url.clone(),
                source_detail: lock_info.source_detail.clone(),
                can_update: true,
                update_method: "skills_cli".to_string(),
                collection_key: lock_info.collection_key.clone(),
                collection_label: lock_info.collection_label.clone(),
                collection_kind: lock_info.collection_kind.clone(),
            });
        }

        // 准备待检查目录（原路径 + canonical 真实路径）
        let is_symlink = is_path_symlink_or_junction(dir);
        let canonical = fs::canonicalize(dir).ok();
        let mut check_dirs: Vec<PathBuf> = vec![dir.to_path_buf()];
        if let Some(ref cp) = canonical {
            if normalize_dir_key(cp) != normalize_dir_key(dir) {
                check_dirs.push(cp.clone());
            }
        }

        // 2. ClawHub / OpenClaw
        for d in &check_dirs {
            if let Some(orig) = detect_clawhub_origin(d) {
                signals.push(orig);
                break;
            }
        }

        // 3. Git 仓库（检查目录自身，或若为 symlink 向上回溯最多 4 层）
        if let Some(orig) = self.detect_git_repo_origin(dir, canonical.as_deref(), is_symlink) {
            signals.push(orig);
        }

        // 4. 插件 / 包清单（installed_plugins.json 或 package.json / plugin.json）
        if let Some(orig) = self.detect_plugin_manifest_origin(&check_dirs) {
            signals.push(orig);
        }

        // 5. SKILL.md Frontmatter 仓库声明与 metadata.requires.bins 兜底解析
        let skill_md = dir.join("SKILL.md");
        let skill_md_raw = fs::read_to_string(&skill_md).ok();
        if let Some(ref raw) = skill_md_raw {
            let (fm_origin, fm_url) = detect_frontmatter_origin(raw);
            if let Some(orig) = fm_origin {
                signals.push(orig);
            } else if let Some(u) = fm_url {
                fallback_repo_urls.push((1, u));
            }
        }

        let mut merged = merge_external_origins(&signals);
        if merged.is_external && merged.repo_url.is_empty() {
            if let Some((_, url)) = fallback_repo_urls.first() {
                merged.repo_url = url.clone();
                if merged.source_detail.is_empty() {
                    merged.source_detail = extract_repo_short_detail(url);
                }
            }
        }
        if merged.collection_key.is_empty() && !merged.repo_url.is_empty() {
            if let Some((ck, cl, ckind)) = derive_collection_from_url(&merged.repo_url) {
                merged.collection_key = ck;
                merged.collection_label = cl;
                merged.collection_kind = ckind;
            }
        }
        // 第 4 级兜底：仅当 1~3 级均未产出 collection_key 时，使用 metadata.requires.bins 单一 bin（绝不修改 is_external / source_kind / can_update）
        if merged.collection_key.is_empty() {
            if let Some(ref raw) = skill_md_raw {
                if let Some(bin) = parse_frontmatter_single_required_bin(raw) {
                    merged.collection_key = format!("cli:{}", bin.to_ascii_lowercase());
                    merged.collection_label = bin;
                    merged.collection_kind = "cli_bin".to_string();
                }
            }
        }
        merged
    }

    fn resolve_standalone_git_repo_dir(&self, dir: &Path) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(cp) = fs::canonicalize(dir) {
            candidates.push(cp);
        }
        if !candidates
            .iter()
            .any(|c| normalize_dir_key(c) == normalize_dir_key(dir))
        {
            candidates.push(dir.to_path_buf());
        }
        for root in candidates {
            if self.is_forbidden_git_root(&root) {
                continue;
            }
            if resolve_git_config_path(&root).is_some() {
                return Some(root);
            }
        }
        None
    }

    fn detect_git_repo_origin(
        &self,
        dir: &Path,
        canonical: Option<&Path>,
        is_symlink: bool,
    ) -> Option<ExternalSkillOrigin> {
        // 先查自身目录的 .git（独立仓库才允许 git_ff 自动更新；symlink 回溯父项目只识别不代更）
        let mut candidates: Vec<(PathBuf, bool)> = vec![(dir.to_path_buf(), true)];
        if let Some(cp) = canonical {
            if normalize_dir_key(cp) != normalize_dir_key(dir) {
                candidates.push((cp.to_path_buf(), true));
            }
            if is_symlink {
                let mut cur = cp.parent();
                let mut depth = 0usize;
                while let Some(parent) = cur {
                    if depth >= 4 {
                        break;
                    }
                    candidates.push((parent.to_path_buf(), false));
                    cur = parent.parent();
                    depth += 1;
                }
            }
        }

        for (root, is_standalone) in candidates {
            if self.is_forbidden_git_root(&root) {
                continue;
            }
            if let Some(config_path) = resolve_git_config_path(&root) {
                let repo_url = fs::read_to_string(&config_path)
                    .ok()
                    .and_then(|cfg| parse_git_origin_url(&cfg))
                    .and_then(|raw| normalize_repo_url(&raw, None))
                    .unwrap_or_default();
                let source_detail = if !repo_url.is_empty() {
                    extract_repo_short_detail(&repo_url)
                } else {
                    root.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string()
                };
                let (collection_key, collection_label, collection_kind) = if !repo_url.is_empty() {
                    derive_collection_from_url(&repo_url).unwrap_or_else(|| {
                        let root_phys = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
                        let dir_key = normalize_dir_key(&root_phys);
                        let root_name = root_phys
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("local-git")
                            .to_string();
                        (format!("git-root:{dir_key}"), root_name, "repo".to_string())
                    })
                } else {
                    let root_phys = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
                    let dir_key = normalize_dir_key(&root_phys);
                    let root_name = root_phys
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("local-git")
                        .to_string();
                    (format!("git-root:{dir_key}"), root_name, "repo".to_string())
                };
                return Some(ExternalSkillOrigin {
                    is_external: true,
                    source_kind: "git_repo".to_string(),
                    source_label: "Git 仓库".to_string(),
                    repo_url,
                    source_detail,
                    can_update: is_standalone,
                    update_method: if is_standalone {
                        "git_ff".to_string()
                    } else {
                        String::new()
                    },
                    collection_key,
                    collection_label,
                    collection_kind,
                });
            }
        }
        None
    }

    fn detect_plugin_manifest_origin(&self, check_dirs: &[PathBuf]) -> Option<ExternalSkillOrigin> {
        // 优先匹配 ~/.claude/plugins/installed_plugins.json
        for d in check_dirs {
            let dkey = normalize_dir_key(d);
            for plug in &self.installed_plugins {
                if plug
                    .install_path_keys
                    .iter()
                    .any(|pk| dkey == *pk || dkey.starts_with(&format!("{pk}/")))
                {
                    let (collection_key, collection_label, collection_kind) =
                        if !plug.plugin_name.trim().is_empty() {
                            (
                                format!("plugin:{}", plug.plugin_name.trim().to_ascii_lowercase()),
                                plug.plugin_name.trim().to_string(),
                                "plugin".to_string(),
                            )
                        } else if let Some(derived) = derive_collection_from_url(&plug.repo_url) {
                            derived
                        } else {
                            (String::new(), String::new(), String::new())
                        };
                    return Some(ExternalSkillOrigin {
                        is_external: true,
                        source_kind: "plugin_manifest".to_string(),
                        source_label: "插件安装".to_string(),
                        repo_url: plug.repo_url.clone(),
                        source_detail: plug.plugin_name.clone(),
                        can_update: false,
                        update_method: String::new(),
                        collection_key,
                        collection_label,
                        collection_kind,
                    });
                }
            }
        }

        // 检查 .claude-plugin/plugin.json、plugin.json、package.json
        for d in check_dirs {
            for rel in [".claude-plugin/plugin.json", "plugin.json"] {
                let p = d.join(rel);
                if let Ok(raw) = fs::read_to_string(&p) {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        let repo_url = ["repository", "homepage", "url"]
                            .iter()
                            .find_map(|k| {
                                val.get(*k)
                                    .and_then(extract_url_from_json_value)
                                    .and_then(|u| normalize_repo_url(&u, None))
                            })
                            .unwrap_or_default();
                        let name = val
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let (collection_key, collection_label, collection_kind) = if !name.is_empty()
                        {
                            (
                                format!("plugin:{}", name.to_ascii_lowercase()),
                                name.clone(),
                                "plugin".to_string(),
                            )
                        } else if let Some(derived) = derive_collection_from_url(&repo_url) {
                            derived
                        } else {
                            (String::new(), String::new(), String::new())
                        };
                        return Some(ExternalSkillOrigin {
                            is_external: true,
                            source_kind: "plugin_manifest".to_string(),
                            source_label: "插件安装".to_string(),
                            source_detail: if !name.is_empty() {
                                name
                            } else {
                                extract_repo_short_detail(&repo_url)
                            },
                            repo_url,
                            can_update: false,
                            update_method: String::new(),
                            collection_key,
                            collection_label,
                            collection_kind,
                        });
                    }
                }
            }

            let pkg_path = d.join("package.json");
            if let Ok(raw) = fs::read_to_string(&pkg_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    let repo_url = val
                        .get("repository")
                        .and_then(extract_url_from_json_value)
                        .and_then(|u| normalize_repo_url(&u, Some("github.com")))
                        .or_else(|| {
                            val.get("homepage")
                                .and_then(extract_url_from_json_value)
                                .and_then(|u| normalize_repo_url(&u, None))
                        })
                        .unwrap_or_default();
                    let name = val
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let (collection_key, collection_label, collection_kind) =
                        derive_collection_from_url(&repo_url).unwrap_or_default();
                    return Some(ExternalSkillOrigin {
                        is_external: true,
                        source_kind: "package_manifest".to_string(),
                        source_label: "外部安装".to_string(),
                        source_detail: if !name.is_empty() {
                            name
                        } else {
                            extract_repo_short_detail(&repo_url)
                        },
                        repo_url,
                        can_update: false,
                        update_method: String::new(),
                        collection_key,
                        collection_label,
                        collection_kind,
                    });
                }
            }
        }

        None
    }
}

fn extract_url_from_json_value(v: &serde_json::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(obj) = v.as_object() {
        for k in ["url", "repoUrl", "sourceUrl", "homepage"] {
            if let Some(s) = obj.get(k).and_then(|x| x.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn detect_clawhub_origin(dir: &Path) -> Option<ExternalSkillOrigin> {
    for rel in [".clawhub/origin.json", ".clawdhub/origin.json"] {
        let p = dir.join(rel);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let val = serde_json::from_str::<serde_json::Value>(&raw).ok();
        let repo_url = val
            .as_ref()
            .and_then(|v| {
                ["repo", "repoUrl", "sourceUrl", "url", "registry"]
                    .iter()
                    .find_map(|k| {
                        v.get(*k)
                            .and_then(extract_url_from_json_value)
                            .and_then(|u| normalize_repo_url(&u, Some("github.com")))
                    })
            })
            .unwrap_or_default();
        let detail = val
            .as_ref()
            .and_then(|v| {
                v.get("slug")
                    .or_else(|| v.get("repo"))
                    .or_else(|| v.get("registry"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| extract_repo_short_detail(&repo_url));
        let (collection_key, collection_label, collection_kind) =
            derive_collection_from_url(&repo_url).unwrap_or_default();
        return Some(ExternalSkillOrigin {
            is_external: true,
            source_kind: "clawhub".to_string(),
            source_label: "外部安装".to_string(),
            repo_url,
            source_detail: detail,
            can_update: true,
            update_method: "clawhub_cli".to_string(),
            collection_key,
            collection_label,
            collection_kind,
        });
    }
    None
}

fn resolve_git_config_path(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        let cfg = dot_git.join("config");
        if cfg.is_file() {
            return Some(cfg);
        }
    } else if dot_git.is_file() {
        if let Ok(raw) = fs::read_to_string(&dot_git) {
            if let Some(rest) = raw.trim().strip_prefix("gitdir:") {
                let gpath = PathBuf::from(rest.trim());
                let resolved = if gpath.is_absolute() {
                    gpath
                } else {
                    root.join(gpath)
                };
                let cfg = resolved.join("config");
                if cfg.is_file() {
                    return Some(cfg);
                }
            }
        }
    }
    None
}

fn parse_git_origin_url(config_content: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config_content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let header = trimmed[1..trimmed.len() - 1].trim();
            in_origin = header.eq_ignore_ascii_case("remote \"origin\"");
            continue;
        }
        if in_origin {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case("url") {
                    let val = v.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn detect_frontmatter_origin(content: &str) -> (Option<ExternalSkillOrigin>, Option<String>) {
    let trimmed = content.trim_start();
    let Some(rest) = trimmed.strip_prefix("---") else {
        return (None, None);
    };
    let Some(end_idx) = rest.find("\n---") else {
        return (None, None);
    };
    let fm = &rest[..end_idx];

    let mut in_metadata = false;
    let mut declared_repo_url: Option<String> = None;
    let mut declared_is_repo_field = false;
    let mut fallback_url: Option<String> = None;

    for raw_line in fm.lines() {
        let trimmed_line = raw_line.trim();
        if trimmed_line.is_empty() || trimmed_line.starts_with('#') {
            continue;
        }
        let indented = raw_line.starts_with(' ') || raw_line.starts_with('\t');
        if !indented {
            in_metadata = trimmed_line == "metadata:" || trimmed_line.starts_with("metadata:");
            if in_metadata && trimmed_line == "metadata:" {
                continue;
            }
        }
        let effective_scope = !indented || in_metadata;
        if !effective_scope {
            continue;
        }
        let Some((raw_key, raw_val)) = trimmed_line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim().trim_matches('"').trim_matches('\'').trim();
        if val.is_empty() {
            continue;
        }
        let is_repo_key = matches!(
            key.as_str(),
            "repository" | "repo" | "source" | "source_url" | "sourceurl"
        );
        let is_url_key = is_repo_key || matches!(key.as_str(), "homepage" | "url");
        if !is_url_key {
            continue;
        }
        if let Some(norm) = normalize_repo_url(val, None) {
            if fallback_url.is_none() {
                fallback_url = Some(norm.clone());
            }
            if is_repo_key || is_known_code_host_url(&norm) {
                if declared_repo_url.is_none() || (is_repo_key && !declared_is_repo_field) {
                    declared_repo_url = Some(norm);
                    declared_is_repo_field = is_repo_key;
                }
            }
        }
    }

    if let Some(url) = declared_repo_url {
        let (collection_key, collection_label, collection_kind) =
            derive_collection_from_url(&url).unwrap_or_default();
        let origin = ExternalSkillOrigin {
            is_external: true,
            source_kind: "frontmatter".to_string(),
            source_label: "外部安装".to_string(),
            source_detail: extract_repo_short_detail(&url),
            repo_url: url.clone(),
            can_update: false,
            update_method: String::new(),
            collection_key,
            collection_label,
            collection_kind,
        };
        (Some(origin), Some(url))
    } else {
        (None, fallback_url)
    }
}

fn dir_phys_key(dir: &Path) -> String {
    fs::canonicalize(dir)
        .map(|cp| normalize_dir_key(&cp))
        .unwrap_or_else(|_| normalize_dir_key(dir))
}

fn dirs_physically_same(a: &Path, b: &Path) -> bool {
    normalize_dir_key(a) == normalize_dir_key(b) || dir_phys_key(a) == dir_phys_key(b)
}

fn resolve_managed_external_state(
    data_dir: &Path,
    slug: &str,
    smeta: Option<&WorkflowSkillMeta>,
    detector: &ExternalSkillDetector,
) -> (bool, PathBuf, ExternalSkillOrigin, bool) {
    let cdir = canonical_root(data_dir).join(slug);

    if let Some(m) = smeta {
        if m.read_only {
            let src_dir = if !m.external_source_path.trim().is_empty() {
                PathBuf::from(m.external_source_path.trim())
            } else {
                cdir.clone()
            };
            let source_missing = !src_dir.join("SKILL.md").is_file();
            let detected = if !source_missing {
                detector.detect(slug, &src_dir)
            } else {
                ExternalSkillOrigin::default()
            };
            let stored_kind = m.external_source_kind.trim();
            let stored_kind_valid = !stored_kind.is_empty()
                && stored_kind != "external_marker"
                && stored_kind != "manual";
            let stored_label = m.external_source_label.trim();
            let stored_label_valid = !stored_label.is_empty() && stored_label != "CLI 自管";

            let source_kind = if detected.is_external {
                detected.source_kind.clone()
            } else if stored_kind_valid {
                stored_kind.to_string()
            } else {
                "manual".to_string()
            };
            let source_label = if detected.is_external && !detected.source_label.is_empty() {
                detected.source_label.clone()
            } else if stored_kind_valid && stored_label_valid {
                stored_label.to_string()
            } else {
                "外部维护".to_string()
            };
            let repo_url = if !m.repo_url.trim().is_empty() {
                m.repo_url.trim().to_string()
            } else {
                detected.repo_url.clone()
            };
            let source_detail = if !m.external_source_detail.trim().is_empty()
                && stored_kind != "external_marker"
            {
                m.external_source_detail.trim().to_string()
            } else if !detected.source_detail.is_empty() {
                detected.source_detail.clone()
            } else if !repo_url.is_empty() {
                extract_repo_short_detail(&repo_url)
            } else {
                String::new()
            };
            let (can_update, update_method) = if source_missing {
                (false, String::new())
            } else if detected.is_external {
                (detected.can_update, detected.update_method.clone())
            } else {
                (false, String::new())
            };
            let (collection_key, collection_label, collection_kind) =
                if !detected.collection_key.is_empty() {
                    (
                        detected.collection_key.clone(),
                        detected.collection_label.clone(),
                        detected.collection_kind.clone(),
                    )
                } else if source_kind == "plugin_manifest" && !source_detail.is_empty() {
                    (
                        format!("plugin:{}", source_detail.to_ascii_lowercase()),
                        source_detail.clone(),
                        "plugin".to_string(),
                    )
                } else if let Some(derived) = derive_collection_from_url(&repo_url) {
                    derived
                } else {
                    (String::new(), String::new(), String::new())
                };
            return (
                true,
                src_dir,
                ExternalSkillOrigin {
                    is_external: true,
                    source_kind,
                    source_label,
                    repo_url,
                    source_detail,
                    can_update,
                    update_method,
                    collection_key,
                    collection_label,
                    collection_kind,
                },
                source_missing,
            );
        }
    }

    // 历史已收编项自动识别兜底：检查真源目录与 adopted_from 原目录是否命中高置信外部安装信号
    let mut detected_origins = Vec::new();
    if cdir.is_dir() {
        detected_origins.push(detector.detect(slug, &cdir));
    }
    let mut first_existing_adopted: Option<PathBuf> = None;
    if let Some(m) = smeta {
        for raw_path in &m.adopted_from {
            let p = PathBuf::from(raw_path.trim());
            if p.join("SKILL.md").is_file() {
                if first_existing_adopted.is_none() {
                    first_existing_adopted = Some(p.clone());
                }
                detected_origins.push(detector.detect(slug, &p));
            }
        }
    }
    let merged = merge_external_origins(&detected_origins);
    if merged.is_external && is_high_confidence_external_kind(&merged.source_kind) {
        let effective_src = if let Some(adopted) = first_existing_adopted {
            adopted
        } else {
            cdir
        };
        let source_missing = !effective_src.join("SKILL.md").is_file();
        let mut origin = merged;
        if origin.repo_url.is_empty() {
            if let Some(m) = smeta {
                if !m.repo_url.trim().is_empty() {
                    origin.repo_url = m.repo_url.trim().to_string();
                }
            }
        }
        if origin.collection_key.is_empty() && !origin.repo_url.is_empty() {
            if let Some((ck, cl, ckind)) = derive_collection_from_url(&origin.repo_url) {
                origin.collection_key = ck;
                origin.collection_label = cl;
                origin.collection_kind = ckind;
            }
        }
        if source_missing {
            origin.can_update = false;
            origin.update_method.clear();
        }
        return (true, effective_src, origin, source_missing);
    }

    let source_missing = !cdir.join("SKILL.md").is_file();
    let mut non_ext_origin = ExternalSkillOrigin::default();
    if !merged.collection_key.is_empty() {
        non_ext_origin.collection_key = merged.collection_key;
        non_ext_origin.collection_label = merged.collection_label;
        non_ext_origin.collection_kind = merged.collection_kind;
    }
    (false, cdir, non_ext_origin, source_missing)
}

/// 统一只读护栏：判断指定 slug 是否属于外部安装维护的只读 Skill（显式标记或高置信外部探测命中）
pub fn is_external_read_only_skill(data_dir: &Path, home: &Path, slug: &str) -> bool {
    let Ok(clean_slug) = normalize_slug(slug) else {
        return false;
    };
    let meta = load_meta(data_dir);
    let smeta = meta.workflow_skills.get(&clean_slug);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let (read_only, _, _, _) =
        resolve_managed_external_state(data_dir, &clean_slug, smeta, &detector);
    read_only
}

/// 检查目标路径是否位于已登记的外部 Skill 源目录、已知 Harness Skills 目录或删除归档目录内（供资源管理器打开目录安全放行）
pub fn is_allowed_skill_reveal_path(data_dir: &Path, home: &Path, canonical_target: &Path) -> bool {
    let target_key = normalize_dir_key(canonical_target);
    let trash_skills_dir = data_dir.join("trash").join("skills");
    let raw_trash_key = normalize_dir_key(&trash_skills_dir);
    if target_key == raw_trash_key || target_key.starts_with(&format!("{raw_trash_key}/")) {
        return true;
    }
    if let Ok(ct) = fs::canonicalize(&trash_skills_dir) {
        let tkey = normalize_dir_key(&ct);
        if target_key == tkey || target_key.starts_with(&format!("{tkey}/")) {
            return true;
        }
    }
    let meta = load_meta(data_dir);
    for smeta in meta.workflow_skills.values() {
        let mut candidates: Vec<&str> = Vec::new();
        if !smeta.external_source_path.trim().is_empty() {
            candidates.push(smeta.external_source_path.trim());
        }
        for af in &smeta.adopted_from {
            if !af.trim().is_empty() {
                candidates.push(af.trim());
            }
        }
        for raw in candidates {
            let p = Path::new(raw);
            if let Ok(cp) = fs::canonicalize(p) {
                let pkey = normalize_dir_key(&cp);
                if target_key == pkey || target_key.starts_with(&format!("{pkey}/")) {
                    return true;
                }
            }
        }
    }
    let specs = resolve_all_agents(data_dir, home);
    for spec in specs {
        let mut dirs = vec![spec.skills_dir];
        dirs.extend(spec.extra_scan_skills_dirs);
        for d in dirs {
            if let Ok(cd) = fs::canonicalize(&d) {
                let dkey = normalize_dir_key(&cd);
                if target_key == dkey || target_key.starts_with(&format!("{dkey}/")) {
                    return true;
                }
            }
        }
    }
    false
}

// ============================================================================
// Public Skills Center Operations
// ============================================================================

pub fn get_skill_hub_state(data_dir: &Path, store: &SevoStore) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    get_skill_hub_state_with_home(data_dir, &home, store)
}

pub fn get_skill_hub_state_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
) -> Result<SkillHubState, String> {
    let specs = resolve_all_agents(data_dir, home);
    let meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let project_targets = if meta.project_index_targets_initialized {
        meta.project_index_target_agents.clone()
    } else {
        default_project_index_targets(&specs)
    };

    let croot = canonical_root(data_dir);
    let mut managed_slugs = BTreeSet::new();

    if croot.is_dir() {
        if let Ok(entries) = fs::read_dir(&croot) {
            for entry in entries.flatten() {
                let p = entry.path();
                let skill_md = p.join("SKILL.md");
                if !p.is_dir() || !skill_md.is_file() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                managed_slugs.insert(slug);
            }
        }
    }
    // 纳入所有外部只读分发项（即使 ~/.sevo/skills/<slug> 目录不存在）
    for (slug, smeta) in &meta.workflow_skills {
        if smeta.read_only {
            managed_slugs.insert(slug.clone());
        }
    }

    // 汇总每个物理目录对应的 Agent 列表（避免 ~/.agents/skills 等共享目录重复扫）
    struct DirOwners {
        dir: PathBuf,
        agent_ids: Vec<String>,
        agent_labels: Vec<String>,
    }
    let mut scan_dirs: BTreeMap<String, DirOwners> = BTreeMap::new();
    for spec in &specs {
        let mut dirs = vec![spec.skills_dir.clone()];
        dirs.extend(spec.extra_scan_skills_dirs.iter().cloned());
        for d in dirs {
            let key = normalize_dir_key(&d);
            let entry = scan_dirs.entry(key).or_insert_with(|| DirOwners {
                dir: d.clone(),
                agent_ids: Vec::new(),
                agent_labels: Vec::new(),
            });
            if !entry.agent_ids.contains(&spec.id) {
                entry.agent_ids.push(spec.id.clone());
                entry.agent_labels.push(spec.label.clone());
            }
        }
    }

    // 扫描每个物理目录，统计各 Agent 计数 & 归集未托管 Skills（带物理目标去重缓存，消灭 NTFS Junction 18x 重复扫描）
    let mut dir_counts: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new(); // (wf, proj, unmanaged)
    let mut unmanaged_by_slug: BTreeMap<String, Vec<DiscoveredSkillLocation>> = BTreeMap::new();
    let mut slug_display: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut hash_cache: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut frontmatter_cache: BTreeMap<String, (String, String, usize, String, String)> =
        BTreeMap::new();

    for (dir_key, owners) in &scan_dirs {
        let mut wf_cnt = 0usize;
        let mut proj_cnt = 0usize;
        let mut unm_cnt = 0usize;

        if owners.dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&owners.dir) {
                for entry in entries.flatten() {
                    let slug = entry.file_name().to_string_lossy().to_string();
                    if is_windows_reserved_name(&slug) || is_skipped_skill_subdir(&slug) {
                        continue;
                    }
                    let p = entry.path();
                    let skill_md = p.join("SKILL.md");
                    if !p.is_dir() || !skill_md.is_file() {
                        continue;
                    }
                    if is_project_index_dir(&slug, &p) {
                        proj_cnt += 1;
                        continue;
                    }
                    let marker = read_sevo_marker(&p);
                    if marker
                        .as_ref()
                        .map(|m| is_managed_skill_marker_kind(&m.kind))
                        .unwrap_or(false)
                        || managed_slugs.contains(&slug)
                    {
                        wf_cnt += 1;
                        continue;
                    }
                    // 第三方/散落未托管 Skill（按 canonicalize 真实物理路径缓存 frontmatter 与目录指纹）
                    unm_cnt += 1;
                    let phys_key = dir_phys_key(&p);
                    let (name, desc, line_count, updated_at, preview) =
                        if let Some(cached) = frontmatter_cache.get(&phys_key) {
                            cached.clone()
                        } else {
                            let raw = fs::read_to_string(&skill_md).unwrap_or_default();
                            let (n, d) = parse_skill_frontmatter(&raw, &slug);
                            let lc = raw.lines().count();
                            let modified = fs::metadata(&skill_md)
                                .and_then(|m| m.modified())
                                .ok()
                                .map(|st| {
                                    let dt: chrono::DateTime<Local> = st.into();
                                    dt.format("%Y-%m-%d %H:%M").to_string()
                                })
                                .unwrap_or_default();
                            let body_excerpt: String = raw
                                .lines()
                                .take(24)
                                .collect::<Vec<_>>()
                                .join("\n")
                                .chars()
                                .take(900)
                                .collect();
                            let val = (n, d, lc, modified, body_excerpt);
                            frontmatter_cache.insert(phys_key, val.clone());
                            val
                        };
                    let (hash, extra) = fnv1a_64_dir_cached(&p, &mut hash_cache);
                    let origin = detector.detect(&slug, &p);
                    let is_symlink = is_path_symlink_or_junction(&p);
                    slug_display
                        .entry(slug.clone())
                        .or_insert_with(|| (name, desc.clone()));
                    unmanaged_by_slug
                        .entry(slug)
                        .or_default()
                        .push(DiscoveredSkillLocation {
                            agent_ids: owners.agent_ids.clone(),
                            agent_labels: owners.agent_labels.clone(),
                            dir_path: p.to_string_lossy().to_string(),
                            skill_file_path: skill_md.to_string_lossy().to_string(),
                            content_hash: hash,
                            line_count,
                            extra_files_count: extra,
                            description: desc,
                            updated_at,
                            preview,
                            origin,
                            is_symlink,
                        });
                }
            }
        }
        dir_counts.insert(dir_key.clone(), (wf_cnt, proj_cnt, unm_cnt));
    }

    // 组装 ManagedWorkflowSkill 列表及每个目标 Agent 的实时对齐状态
    let spec_by_id: BTreeMap<&str, &ResolvedAgentSpec> =
        specs.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut workflow_skills = Vec::new();
    for slug in &managed_slugs {
        let smeta = meta.workflow_skills.get(slug).cloned().unwrap_or_default();
        let (effective_read_only, src_dir, origin, source_missing) =
            resolve_managed_external_state(data_dir, slug, Some(&smeta), &detector);

        let (hash, line_count, extra, name, desc) = if !source_missing {
            let skill_md = src_dir.join("SKILL.md");
            let raw = fs::read_to_string(&skill_md).unwrap_or_default();
            let (n, d) = parse_skill_frontmatter(&raw, slug);
            let lc = raw.lines().count();
            let (h, ex) = fnv1a_64_dir_cached(&src_dir, &mut hash_cache);
            (h, lc, ex, n, d)
        } else {
            (String::new(), 0, 0, slug.clone(), String::new())
        };

        let mut target_statuses = Vec::new();
        let mut has_drift = false;

        for aid in &smeta.target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let mirror_dir = spec.skills_dir.join(slug);
            let status = if effective_read_only && dirs_physically_same(&mirror_dir, &src_dir) {
                "source"
            } else if source_missing {
                if mirror_dir.join("SKILL.md").is_file() {
                    "synced"
                } else {
                    "missing"
                }
            } else if !mirror_dir.join("SKILL.md").is_file() {
                has_drift = true;
                "missing"
            } else if read_sevo_marker(&mirror_dir).is_none() {
                let (mhash, _) = fnv1a_64_dir_cached(&mirror_dir, &mut hash_cache);
                if effective_read_only && mhash == hash {
                    "synced"
                } else {
                    has_drift = true;
                    "conflict"
                }
            } else {
                let (mhash, _) = fnv1a_64_dir_cached(&mirror_dir, &mut hash_cache);
                if mhash == hash {
                    "synced"
                } else {
                    has_drift = true;
                    "drifted"
                }
            };
            target_statuses.push(SkillTargetSyncStatus {
                agent_id: spec.id.clone(),
                agent_label: spec.label.clone(),
                skills_dir: spec.skills_dir.to_string_lossy().to_string(),
                status: status.to_string(),
            });
        }

        let external_source_path = if effective_read_only {
            src_dir.to_string_lossy().to_string()
        } else {
            String::new()
        };
        workflow_skills.push(ManagedWorkflowSkill {
            slug: slug.clone(),
            name,
            description: desc,
            canonical_path: src_dir.to_string_lossy().to_string(),
            content_hash: hash,
            line_count,
            extra_files_count: extra,
            enabled: smeta.enabled,
            target_agents: smeta.target_agents,
            adopted_from: smeta.adopted_from,
            updated_at: smeta.updated_at,
            has_drift,
            target_statuses,
            read_only: effective_read_only,
            external_source_path,
            source_missing,
            origin,
        });
    }

    // 组装未托管 Skill 分组（标记重复与内容漂移，聚合外部来源）
    let mut unmanaged_skills = Vec::new();
    for (slug, locations) in unmanaged_by_slug {
        let hashes: BTreeSet<&str> = locations.iter().map(|l| l.content_hash.as_str()).collect();
        let has_duplicate = locations.len() > 1;
        let has_drift = hashes.len() > 1;
        let (name, desc) = slug_display
            .remove(&slug)
            .unwrap_or_else(|| (slug.clone(), String::new()));
        let loc_origins: Vec<ExternalSkillOrigin> =
            locations.iter().map(|l| l.origin.clone()).collect();
        let origin = merge_external_origins(&loc_origins);
        unmanaged_skills.push(DiscoveredSkillGroup {
            slug,
            name,
            description: desc,
            has_duplicate,
            has_drift,
            locations,
            origin,
        });
    }
    unmanaged_skills.sort_by(|a, b| {
        b.has_drift
            .cmp(&a.has_drift)
            .then_with(|| b.has_duplicate.cmp(&a.has_duplicate))
            .then_with(|| a.slug.cmp(&b.slug))
    });

    // 组装 Agent 目标列表
    let mut agent_targets = Vec::with_capacity(specs.len());
    for spec in &specs {
        let key = normalize_dir_key(&spec.skills_dir);
        let (wf, proj, mut unm) = dir_counts.get(&key).copied().unwrap_or((0, 0, 0));
        for extra_dir in &spec.extra_scan_skills_dirs {
            let ek = normalize_dir_key(extra_dir);
            if ek != key {
                if let Some((_, _, eu)) = dir_counts.get(&ek) {
                    unm += *eu;
                }
            }
        }
        agent_targets.push(AgentSkillTargetInfo {
            id: spec.id.clone(),
            label: spec.label.clone(),
            tier: spec.tier,
            is_custom: spec.is_custom,
            installed: spec.is_installed(),
            skills_dir: spec.skills_dir.to_string_lossy().to_string(),
            canonical_skills_shared: spec.canonical_skills_shared,
            managed_workflow_count: wf,
            project_index_count: proj,
            unmanaged_count: unm,
        });
    }

    let legacy_sync_state = store.get_skill_sync_state()?;
    let last_synced_at = if !meta.last_synced_at.is_empty() {
        meta.last_synced_at
    } else {
        legacy_sync_state.last_synced_at
    };

    Ok(SkillHubState {
        canonical_dir: croot.to_string_lossy().to_string(),
        project_index_enabled: legacy_sync_state.enabled,
        project_index_target_agents: project_targets,
        last_synced_at,
        agent_targets,
        workflow_skills,
        unmanaged_skills,
        project_index_skills: legacy_sync_state.items,
    })
}

pub fn read_workflow_skill(data_dir: &Path, slug: &str) -> Result<WorkflowSkillDetail, String> {
    let home = user_home_dir();
    read_workflow_skill_with_home(data_dir, &home, slug)
}

pub fn read_workflow_skill_with_home(
    data_dir: &Path,
    home: &Path,
    slug: &str,
) -> Result<WorkflowSkillDetail, String> {
    let clean = normalize_slug(slug)?;
    let meta = load_meta(data_dir);
    let smeta_opt = meta.workflow_skills.get(&clean);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let (read_only, src_dir, origin, source_missing) =
        resolve_managed_external_state(data_dir, &clean, smeta_opt, &detector);

    if source_missing && smeta_opt.is_none() {
        return Err(format!("未找到托管工作流 Skill: {clean}"));
    }
    if source_missing && !read_only {
        return Err(format!("未找到托管工作流 Skill: {clean}"));
    }

    let (name, description, content, extra_files) = if !source_missing {
        let skill_md = src_dir.join("SKILL.md");
        let raw =
            fs::read_to_string(&skill_md).map_err(|e| format!("读取 SKILL.md 失败: {e}"))?;
        let (n, d) = parse_skill_frontmatter(&raw, &clean);
        let mut files = Vec::new();
        collect_relative_files(&src_dir, &src_dir, 0, &mut files);
        let extras: Vec<String> = files
            .into_iter()
            .map(|(p, _)| p.to_string_lossy().replace('\\', "/"))
            .filter(|s| s != "SKILL.md")
            .collect();
        (n, d, raw, extras)
    } else {
        (clean.clone(), String::new(), String::new(), Vec::new())
    };

    let smeta = smeta_opt.cloned().unwrap_or_default();
    let external_source_path = if read_only {
        src_dir.to_string_lossy().to_string()
    } else {
        String::new()
    };

    Ok(WorkflowSkillDetail {
        slug: clean,
        name,
        description,
        content,
        canonical_path: src_dir.to_string_lossy().to_string(),
        extra_files,
        target_agents: smeta.target_agents,
        enabled: smeta.enabled,
        read_only,
        external_source_path,
        source_missing,
        origin,
    })
}

/// 收编散落 Skill 为自有工作流，或将外部安装 Skill 登记为只读单向跨端分发
pub fn adopt_skill(
    data_dir: &Path,
    store: &SevoStore,
    input: AdoptSkillInput,
) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    adopt_skill_with_home(data_dir, &home, store, input)
}

fn apply_adopt_skill_to_meta(
    data_dir: &Path,
    specs: &[ResolvedAgentSpec],
    detector: &ExternalSkillDetector,
    meta: &mut SkillHubMeta,
    item: &BatchAdoptSkillItem,
    target_agents: &[String],
    read_only: bool,
    now: &str,
) -> Result<(), String> {
    let clean_slug = normalize_slug(&item.slug)?;
    let src_dir = PathBuf::from(item.source_dir_path.trim());
    if !src_dir.is_dir() || !src_dir.join("SKILL.md").is_file() {
        return Err(format!(
            "源技能目录无效或缺少 SKILL.md: {}",
            src_dir.display()
        ));
    }

    let custom_repo_url = if !item.repo_url.trim().is_empty() {
        Some(validate_external_http_url(&item.repo_url)?)
    } else {
        None
    };

    let detected = detector.detect(&clean_slug, &src_dir);

    // 整理同步目标 Harness（自动纳入原目录归属的 Harness）
    let mut targets: BTreeSet<String> = target_agents
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|id| specs.iter().any(|s| s.id == *id))
        .collect();
    if let Some(parent) = src_dir.parent() {
        let pkey = normalize_dir_key(parent);
        for s in specs {
            if normalize_dir_key(&s.skills_dir) == pkey
                || s.extra_scan_skills_dirs
                    .iter()
                    .any(|e| normalize_dir_key(e) == pkey)
            {
                targets.insert(s.id.clone());
            }
        }
    }
    if targets.is_empty() {
        for id in default_project_index_targets(specs) {
            targets.insert(id);
        }
    }

    let src_str = src_dir.to_string_lossy().to_string();

    if read_only {
        // 外部只读跨端分发：不复制到 ~/.sevo/skills，绝不向外部原目录写 .sevo-managed.json 或改动正文
        let entry = meta.workflow_skills.entry(clean_slug).or_default();
        entry.enabled = true;
        entry.read_only = true;
        entry.external_source_path = src_str.clone();
        entry.external_source_kind = if detected.is_external {
            detected.source_kind
        } else {
            "manual".to_string()
        };
        entry.external_source_label = if detected.is_external && !detected.source_label.is_empty() {
            detected.source_label
        } else {
            "外部维护".to_string()
        };
        entry.repo_url = custom_repo_url.unwrap_or(detected.repo_url);
        entry.external_source_detail = if !detected.source_detail.is_empty() {
            detected.source_detail
        } else if !entry.repo_url.is_empty() {
            extract_repo_short_detail(&entry.repo_url)
        } else {
            String::new()
        };
        entry.target_agents = targets.into_iter().collect();
        if !entry.adopted_from.contains(&src_str) {
            entry.adopted_from.push(src_str);
        }
        entry.updated_at = now.to_string();
        return Ok(());
    }

    // 自有工作流收编：
    // 1. 留一份收编前安全快照，防止意外
    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let backup_dir = data_dir
        .join("backups")
        .join("adopted-skills")
        .join(format!("{clean_slug}-{ts}"));
    let _ = copy_dir_recursive_excluding_marker(&src_dir, &backup_dir);

    // 2. 复制进唯一真源 ~/.sevo/skills/<slug>/
    let canonical_dir = canonical_root(data_dir).join(&clean_slug);
    copy_skill_dir_contents(&src_dir, &canonical_dir)?;

    let (hash, _) = fnv1a_64_dir(&canonical_dir);

    // 3. 给原位置原地补写 .sevo-managed.json（不删原文件，转交托管！）
    let marker = WorkflowSkillMarker {
        managed_by: MANAGED_BY_SEVO.to_string(),
        kind: WORKFLOW_KIND.to_string(),
        source_slug: clean_slug.clone(),
        content_hash: hash,
        updated_at: now.to_string(),
        source_path: String::new(),
    };
    if let Ok(mj) = serde_json::to_string_pretty(&marker) {
        let _ = fs::write(src_dir.join(MANAGED_MARKER_FILE), format!("{mj}\n"));
    }

    let entry = meta.workflow_skills.entry(clean_slug).or_default();
    entry.enabled = true;
    entry.read_only = false;
    entry.external_source_path.clear();
    entry.external_source_kind.clear();
    entry.external_source_label.clear();
    entry.external_source_detail.clear();
    if let Some(u) = custom_repo_url {
        entry.repo_url = u;
    }
    entry.target_agents = targets.into_iter().collect();
    if !entry.adopted_from.contains(&src_str) {
        entry.adopted_from.push(src_str);
    }
    entry.updated_at = now.to_string();
    Ok(())
}

pub fn adopt_skill_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: AdoptSkillInput,
) -> Result<SkillHubState, String> {
    let specs = resolve_all_agents(data_dir, home);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut meta = load_meta(data_dir);
    let item = BatchAdoptSkillItem {
        slug: input.slug,
        source_dir_path: input.source_dir_path,
        repo_url: input.repo_url,
    };
    apply_adopt_skill_to_meta(
        data_dir,
        &specs,
        &detector,
        &mut meta,
        &item,
        &input.target_agents,
        input.read_only,
        &now,
    )?;
    save_meta(data_dir, &meta)?;

    let res = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
    Ok(res.state)
}

/// 整组批量接入未托管 Skills（单次读/写 meta 与单次全量同步，单项失败隔离不中断其余项）
pub fn batch_adopt_unmanaged_skills(
    data_dir: &Path,
    store: &SevoStore,
    input: BatchAdoptUnmanagedSkillsInput,
) -> Result<BatchAdoptUnmanagedSkillsResult, String> {
    let home = user_home_dir();
    batch_adopt_unmanaged_skills_with_home(data_dir, &home, store, input)
}

pub fn batch_adopt_unmanaged_skills_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: BatchAdoptUnmanagedSkillsInput,
) -> Result<BatchAdoptUnmanagedSkillsResult, String> {
    if input.items.is_empty() {
        return Err("请至少选择一个要接入的 Skill".to_string());
    }
    let read_only = match input.management_mode.trim() {
        "" | "external_readonly" => true,
        "sevo_managed" => false,
        other => return Err(format!("不支持的接入模式: {other}")),
    };

    let specs = resolve_all_agents(data_dir, home);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut meta = load_meta(data_dir);

    let total = input.items.len();
    let mut succeeded_count = 0usize;
    let mut failures = Vec::new();

    for item in &input.items {
        match apply_adopt_skill_to_meta(
            data_dir,
            &specs,
            &detector,
            &mut meta,
            item,
            &input.target_agents,
            read_only,
            &now,
        ) {
            Ok(()) => succeeded_count += 1,
            Err(reason) => failures.push(BatchSkillFailure {
                slug: item.slug.clone(),
                reason,
            }),
        }
    }

    let (synced_targets, state) = if succeeded_count > 0 {
        save_meta(data_dir, &meta)?;
        let sync_res = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
        (sync_res.workflow_mirrors_written, sync_res.state)
    } else {
        (0, get_skill_hub_state_with_home(data_dir, home, store)?)
    };

    let failed_count = failures.len();
    let mode_text = if read_only {
        "开启外部只读分发"
    } else {
        "收编为自有工作流"
    };
    let message = if failed_count == 0 {
        if synced_targets > 0 {
            format!("已为 {succeeded_count} 个 Skill {mode_text}，同步 {synced_targets} 处 Harness 副本")
        } else {
            format!("已为 {succeeded_count} 个 Skill {mode_text}")
        }
    } else if succeeded_count > 0 {
        format!("已为 {succeeded_count} 个 Skill {mode_text}，另有 {failed_count} 个失败")
    } else {
        format!("批量接入未成功，共 {failed_count} 个失败")
    };

    Ok(BatchAdoptUnmanagedSkillsResult {
        total,
        succeeded_count,
        failed_count,
        synced_targets,
        failures,
        message,
        state,
    })
}

/// 更新工作流 Skill 的分发目标、官方仓库链接，或切换外部只读 / 自有工作流模式
pub fn update_workflow_skill_distribution(
    data_dir: &Path,
    store: &SevoStore,
    input: UpdateSkillDistributionInput,
) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    update_workflow_skill_distribution_with_home(data_dir, &home, store, input)
}

pub fn update_workflow_skill_distribution_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: UpdateSkillDistributionInput,
) -> Result<SkillHubState, String> {
    let clean_slug = normalize_slug(&input.slug)?;
    let validated_repo_url = match input.repo_url {
        Some(ref raw) if raw.trim().is_empty() => Some(String::new()),
        Some(ref raw) => Some(validate_external_http_url(raw)?),
        None => None,
    };

    let cdir = canonical_root(data_dir).join(&clean_slug);
    let mut meta = load_meta(data_dir);
    if !meta.workflow_skills.contains_key(&clean_slug) && !cdir.join("SKILL.md").is_file() {
        return Err(format!("未找到托管工作流 Skill: {clean_slug}"));
    }

    let specs = resolve_all_agents(data_dir, home);
    let valid_ids: BTreeSet<String> = specs.iter().map(|s| s.id.clone()).collect();
    let mut targets: Vec<String> = input
        .target_agents
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| valid_ids.contains(s))
        .collect();
    targets.sort();
    targets.dedup();

    let detector = ExternalSkillDetector::load(home, data_dir);
    let entry = meta
        .workflow_skills
        .entry(clean_slug.clone())
        .or_default();

    if let Some(target_read_only) = input.read_only {
        if target_read_only {
            // 确定外部原目录：调用方指定 > 已有 external_source_path > adopted_from 首存在目录 > canonical_dir
            let explicit_path = input
                .external_source_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let chosen_src = if let Some(p) = explicit_path {
                if !p.join("SKILL.md").is_file() {
                    return Err(format!("指定的外部源目录缺少 SKILL.md: {}", p.display()));
                }
                p
            } else if !entry.external_source_path.trim().is_empty()
                && Path::new(entry.external_source_path.trim())
                    .join("SKILL.md")
                    .is_file()
            {
                PathBuf::from(entry.external_source_path.trim())
            } else if let Some(adopted) = entry
                .adopted_from
                .iter()
                .map(|s| PathBuf::from(s.trim()))
                .find(|p| p.join("SKILL.md").is_file())
            {
                adopted
            } else {
                cdir.clone()
            };

            // 恢复外部原目录干净状态：若原目录不是 ~/.sevo/skills/<slug>，移除其中的 .sevo-managed.json
            if !dirs_physically_same(&chosen_src, &cdir) {
                let marker_file = chosen_src.join(MANAGED_MARKER_FILE);
                if marker_file.is_file() {
                    let _ = fs::remove_file(&marker_file);
                }
            }

            let detected = detector.detect(&clean_slug, &chosen_src);
            entry.read_only = true;
            entry.external_source_path = chosen_src.to_string_lossy().to_string();
            if entry.external_source_kind.trim().is_empty()
                || entry.external_source_kind.trim() == "external_marker"
            {
                entry.external_source_kind = if detected.is_external {
                    detected.source_kind
                } else {
                    "manual".to_string()
                };
            }
            if entry.external_source_label.trim().is_empty()
                || entry.external_source_label.trim() == "CLI 自管"
            {
                entry.external_source_label =
                    if detected.is_external && !detected.source_label.is_empty() {
                        detected.source_label
                    } else {
                        "外部维护".to_string()
                    };
            }
            if validated_repo_url.is_none()
                && entry.repo_url.trim().is_empty()
                && !detected.repo_url.is_empty()
            {
                entry.repo_url = detected.repo_url;
            }
            if entry.external_source_detail.trim().is_empty()
                && !detected.source_detail.is_empty()
            {
                entry.external_source_detail = detected.source_detail;
            }
        } else {
            // 解除外部只读，转回自有工作流：确保 ~/.sevo/skills/<slug> 有真源副本
            if !cdir.join("SKILL.md").is_file() {
                let prev_ext = PathBuf::from(entry.external_source_path.trim());
                if prev_ext.join("SKILL.md").is_file() {
                    copy_skill_dir_contents(&prev_ext, &cdir)?;
                } else {
                    return Err("无法转回自有工作流：外部源目录与 Sevo 真源均缺少 SKILL.md".to_string());
                }
            }
            entry.read_only = false;
            entry.external_source_path.clear();
            entry.external_source_kind.clear();
            entry.external_source_label.clear();
            entry.external_source_detail.clear();
        }
    } else if let Some(ref ext_raw) = input.external_source_path {
        let trimmed = ext_raw.trim();
        if !trimmed.is_empty() && entry.read_only {
            let p = PathBuf::from(trimmed);
            if !p.join("SKILL.md").is_file() {
                return Err(format!("指定的外部源目录缺少 SKILL.md: {}", p.display()));
            }
            if !dirs_physically_same(&p, &cdir) {
                let marker_file = p.join(MANAGED_MARKER_FILE);
                if marker_file.is_file() {
                    let _ = fs::remove_file(&marker_file);
                }
            }
            entry.external_source_path = p.to_string_lossy().to_string();
        }
    }

    if let Some(u) = validated_repo_url {
        entry.repo_url = u;
        if !entry.repo_url.is_empty() && entry.external_source_detail.trim().is_empty() {
            entry.external_source_detail = extract_repo_short_detail(&entry.repo_url);
        }
    }

    entry.enabled = input.enabled;
    entry.target_agents = targets;
    entry.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    save_meta(data_dir, &meta)?;

    let res = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
    Ok(res.state)
}

const EXTERNAL_UPDATE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
struct CmdOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
}

#[derive(Debug, Clone)]
enum ExternalCmdError {
    NotFound(String),
    Timeout(String),
    Other(String),
}

impl ExternalCmdError {
    fn into_message(self) -> String {
        match self {
            Self::NotFound(m) | Self::Timeout(m) | Self::Other(m) => m,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ExternalUpdateBins<'a> {
    git: &'a str,
    skills: &'a str,
    npx: &'a str,
    openclaw: &'a str,
}

impl Default for ExternalUpdateBins<'static> {
    fn default() -> Self {
        Self {
            git: "git",
            skills: if cfg!(target_os = "windows") {
                "skills.cmd"
            } else {
                "skills"
            },
            npx: if cfg!(target_os = "windows") {
                "npx.cmd"
            } else {
                "npx"
            },
            openclaw: if cfg!(target_os = "windows") {
                "openclaw.cmd"
            } else {
                "openclaw"
            },
        }
    }
}

fn validate_external_skill_slug(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-'))
    {
        return Err("Skill 标识包含非法字符，无法执行更新".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_clawhub_slug(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '/' | '-'))
    {
        return Err("ClawHub Skill 标识包含非法字符，无法执行更新".to_string());
    }
    Ok(trimmed.to_string())
}

fn read_clawhub_origin_slug(dir: &Path) -> Option<String> {
    let mut check_dirs = vec![dir.to_path_buf()];
    if let Ok(cp) = fs::canonicalize(dir) {
        if normalize_dir_key(&cp) != normalize_dir_key(dir) {
            check_dirs.push(cp);
        }
    }
    for d in check_dirs {
        for rel in [".clawhub/origin.json", ".clawdhub/origin.json"] {
            let p = d.join(rel);
            let Ok(raw) = fs::read_to_string(&p) else {
                continue;
            };
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(slug) = val
                    .get("slug")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(slug.to_string());
                }
            }
        }
    }
    None
}

fn strip_ansi_codes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn truncate_cmd_output(raw: &str, max_chars: usize) -> String {
    let cleaned = strip_ansi_codes(raw);
    let collapsed = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn concise_cmd_error(out: &CmdOutput) -> String {
    let detail = truncate_cmd_output(&out.stderr, 260);
    if !detail.is_empty() {
        return detail;
    }
    let fallback = truncate_cmd_output(&out.stdout, 260);
    if !fallback.is_empty() {
        return fallback;
    }
    match out.status_code {
        Some(code) => format!("命令退出码 {code}"),
        None => "命令被信号终止".to_string(),
    }
}

fn run_external_cmd(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    timeout: Duration,
) -> Result<CmdOutput, ExternalCmdError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ExternalCmdError::NotFound(format!("未找到命令 `{program}`"))
        } else {
            ExternalCmdError::Other(format!("启动 `{program}` 失败: {e}"))
        }
    })?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(ExternalCmdError::Timeout(format!(
                        "执行 `{program}` 超过 {} 秒已中止",
                        timeout.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(ExternalCmdError::Other(format!("等待 `{program}` 退出失败: {e}")));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    Ok(CmdOutput {
        status_code: status.code(),
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout_bytes).to_string(),
        stderr: String::from_utf8_lossy(&stderr_bytes).to_string(),
    })
}

fn sync_single_external_readonly_mirrors(
    data_dir: &Path,
    home: &Path,
    slug: &str,
    src_dir: &Path,
    target_agents: &[String],
    now: &str,
) -> usize {
    if !src_dir.join("SKILL.md").is_file() || target_agents.is_empty() {
        return 0;
    }
    let specs = resolve_all_agents(data_dir, home);
    let spec_by_id: BTreeMap<&str, &ResolvedAgentSpec> =
        specs.iter().map(|s| (s.id.as_str(), s)).collect();
    let (hash, _) = fnv1a_64_dir(src_dir);
    let mut written_dir_keys = BTreeSet::new();
    let mut synced_targets = 0usize;

    for aid in target_agents {
        let Some(spec) = spec_by_id.get(aid.as_str()) else {
            continue;
        };
        let dkey = normalize_dir_key(&spec.skills_dir);
        let target_dir = spec.skills_dir.join(slug);
        if dirs_physically_same(&target_dir, src_dir) {
            written_dir_keys.insert(dkey);
            continue;
        }
        if !written_dir_keys.insert(dkey) {
            continue;
        }
        if target_dir.exists() {
            match read_sevo_marker(&target_dir) {
                None => continue,
                Some(existing_marker)
                    if existing_marker.kind == EXTERNAL_MIRROR_KIND
                        && target_dir.join("SKILL.md").is_file() =>
                {
                    let (thash, _) = fnv1a_64_dir(&target_dir);
                    if thash == hash {
                        continue;
                    }
                }
                Some(_) => {}
            }
        }
        if copy_skill_dir_contents(src_dir, &target_dir).is_err() {
            continue;
        }
        let marker = WorkflowSkillMarker {
            managed_by: MANAGED_BY_SEVO.to_string(),
            kind: EXTERNAL_MIRROR_KIND.to_string(),
            source_slug: slug.to_string(),
            content_hash: hash.clone(),
            updated_at: now.to_string(),
            source_path: src_dir.to_string_lossy().to_string(),
        };
        if let Ok(mj) = serde_json::to_string_pretty(&marker) {
            let _ = fs::write(target_dir.join(MANAGED_MARKER_FILE), format!("{mj}\n"));
        }
        synced_targets += 1;
    }

    synced_targets
}

/// 对标准外部来源（skills_lock / 独立 git_repo / clawhub）执行手动一键更新，并在托管状态下自动重推跨端副本
pub fn update_external_workflow_skill(
    data_dir: &Path,
    input: UpdateExternalSkillInput,
) -> Result<ExternalSkillUpdateResult, String> {
    let home = user_home_dir();
    update_external_workflow_skill_with_home(data_dir, &home, input)
}

pub fn update_external_workflow_skill_with_home(
    data_dir: &Path,
    home: &Path,
    input: UpdateExternalSkillInput,
) -> Result<ExternalSkillUpdateResult, String> {
    update_external_workflow_skill_with_home_and_bins(
        data_dir,
        home,
        input,
        ExternalUpdateBins::default(),
    )
}

fn run_git_ff_pull(git_dir: &Path, bins: ExternalUpdateBins<'_>) -> Result<(), String> {
    let git_envs = [("GIT_TERMINAL_PROMPT", "0")];
    let status_out = run_external_cmd(
        bins.git,
        &["status", "--porcelain"],
        Some(git_dir),
        &git_envs,
        EXTERNAL_UPDATE_TIMEOUT,
    )
    .map_err(|e| match e {
        ExternalCmdError::NotFound(_) => "未检测到 git 命令，请先安装 Git 后重试".to_string(),
        other => other.into_message(),
    })?;
    if !status_out.success {
        return Err(format!(
            "检查 Git 工作区状态失败：{}",
            concise_cmd_error(&status_out)
        ));
    }
    if !status_out.stdout.trim().is_empty() {
        return Err("外部 Git 仓库存在本地未提交改动，已中止更新以避免覆盖".to_string());
    }

    let pull_out = run_external_cmd(
        bins.git,
        &["pull", "--ff-only"],
        Some(git_dir),
        &git_envs,
        EXTERNAL_UPDATE_TIMEOUT,
    )
    .map_err(|e| match e {
        ExternalCmdError::NotFound(_) => "未检测到 git 命令，请先安装 Git 后重试".to_string(),
        other => other.into_message(),
    })?;
    if !pull_out.success {
        return Err(format!("Git 拉取更新失败：{}", concise_cmd_error(&pull_out)));
    }
    Ok(())
}

fn run_skills_cli_update(
    effective_slug: &str,
    home_str: &str,
    bins: ExternalUpdateBins<'_>,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let cli_envs: Vec<(&str, &str)> = vec![
        ("CI", "1"),
        ("NO_COLOR", "1"),
        ("HOME", home_str),
        ("USERPROFILE", home_str),
    ];
    #[cfg(not(target_os = "windows"))]
    let cli_envs: Vec<(&str, &str)> = vec![("CI", "1"), ("NO_COLOR", "1"), ("HOME", home_str)];

    let out = match run_external_cmd(
        bins.skills,
        &["update", effective_slug],
        None,
        &cli_envs,
        EXTERNAL_UPDATE_TIMEOUT,
    ) {
        Ok(o) => o,
        Err(ExternalCmdError::NotFound(_)) => run_external_cmd(
            bins.npx,
            &["--yes", "skills", "update", effective_slug],
            None,
            &cli_envs,
            EXTERNAL_UPDATE_TIMEOUT,
        )
        .map_err(|e| match e {
            ExternalCmdError::NotFound(_) => {
                "未检测到 skills 或 npx 命令，请先安装 Node.js 后重试".to_string()
            }
            other => other.into_message(),
        })?,
        Err(other) => return Err(other.into_message()),
    };
    if !out.success {
        return Err(format!("执行 skills 更新失败：{}", concise_cmd_error(&out)));
    }
    Ok(())
}

fn run_clawhub_cli_update(
    src_dir: &Path,
    effective_slug: &str,
    home_str: &str,
    bins: ExternalUpdateBins<'_>,
) -> Result<(), String> {
    let raw_target =
        read_clawhub_origin_slug(src_dir).unwrap_or_else(|| effective_slug.to_string());
    let target_slug = validate_clawhub_slug(&raw_target)?;
    #[cfg(target_os = "windows")]
    let cli_envs: Vec<(&str, &str)> = vec![
        ("CI", "1"),
        ("NO_COLOR", "1"),
        ("HOME", home_str),
        ("USERPROFILE", home_str),
    ];
    #[cfg(not(target_os = "windows"))]
    let cli_envs: Vec<(&str, &str)> = vec![("CI", "1"), ("NO_COLOR", "1"), ("HOME", home_str)];

    let out = run_external_cmd(
        bins.openclaw,
        &["skills", "update", &target_slug],
        None,
        &cli_envs,
        EXTERNAL_UPDATE_TIMEOUT,
    )
    .map_err(|e| match e {
        ExternalCmdError::NotFound(_) => {
            "未检测到 openclaw 命令，请先安装 OpenClaw CLI 后重试".to_string()
        }
        other => other.into_message(),
    })?;
    if !out.success {
        return Err(format!("执行 OpenClaw 更新失败：{}", concise_cmd_error(&out)));
    }
    Ok(())
}

struct ResolvedExternalUpdateTarget {
    is_managed: bool,
    effective_slug: String,
    src_dir: PathBuf,
    update_method: String,
    target_agents: Vec<String>,
    enabled: bool,
    before_hash: String,
}

fn resolve_external_update_target(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    meta: &SkillHubMeta,
    detector: &ExternalSkillDetector,
    unmanaged_snapshot: &mut Option<SkillHubState>,
    input: &UpdateExternalSkillInput,
) -> Result<ResolvedExternalUpdateTarget, String> {
    let clean_slug = validate_external_skill_slug(&input.slug)?;
    let normalized_opt = normalize_slug(&clean_slug).ok();
    let managed_key = if meta.workflow_skills.contains_key(&clean_slug) {
        Some(clean_slug.clone())
    } else if let Some(ref ns) = normalized_opt {
        if meta.workflow_skills.contains_key(ns) {
            Some(ns.clone())
        } else if canonical_root(data_dir).join(ns).join("SKILL.md").is_file() {
            Some(ns.clone())
        } else {
            None
        }
    } else if canonical_root(data_dir)
        .join(&clean_slug)
        .join("SKILL.md")
        .is_file()
    {
        Some(clean_slug.clone())
    } else {
        None
    };

    let (is_managed, effective_slug, src_dir, origin, target_agents, enabled) =
        if let Some(mkey) = managed_key {
            let smeta_opt = meta.workflow_skills.get(&mkey);
            let (effective_read_only, resolved_src, resolved_origin, source_missing) =
                resolve_managed_external_state(data_dir, &mkey, smeta_opt, detector);
            if !effective_read_only {
                return Err("该 Skill 由 Sevo 托管维护，不属于外部安装来源".to_string());
            }
            if source_missing {
                return Err("外部源目录不存在，无法更新".to_string());
            }
            if !resolved_origin.can_update || resolved_origin.update_method.is_empty() {
                return Err(
                    "当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新".to_string(),
                );
            }
            let (targets, is_enabled) = smeta_opt
                .map(|m| (m.target_agents.clone(), m.enabled))
                .unwrap_or_else(|| (Vec::new(), true));
            (
                true,
                mkey,
                resolved_src,
                resolved_origin,
                targets,
                is_enabled,
            )
        } else {
            let requested_raw = input.source_dir_path.trim();
            if requested_raw.is_empty() {
                return Err("未找到对应的外部 Skill，请刷新后重试".to_string());
            }
            let requested_path = Path::new(requested_raw);
            if unmanaged_snapshot.is_none() {
                *unmanaged_snapshot = Some(get_skill_hub_state_with_home(data_dir, home, store)?);
            }
            let current_state = unmanaged_snapshot.as_ref().unwrap();
            let matched_loc = current_state
                .unmanaged_skills
                .iter()
                .find(|g| g.slug == clean_slug)
                .and_then(|g| {
                    g.locations
                        .iter()
                        .find(|l| dirs_physically_same(Path::new(&l.dir_path), requested_path))
                });
            let Some(loc) = matched_loc else {
                return Err("指定的外部 Skill 目录不在本机已发现列表中，已拒绝更新".to_string());
            };
            let resolved_src = PathBuf::from(&loc.dir_path);
            if !resolved_src.join("SKILL.md").is_file() {
                return Err("外部源目录不存在，无法更新".to_string());
            }
            if !loc.origin.can_update || loc.origin.update_method.is_empty() {
                return Err(
                    "当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新".to_string(),
                );
            }
            (
                false,
                clean_slug,
                resolved_src,
                loc.origin.clone(),
                Vec::new(),
                false,
            )
        };

    let (before_hash, _) = fnv1a_64_dir(&src_dir);
    Ok(ResolvedExternalUpdateTarget {
        is_managed,
        effective_slug,
        src_dir,
        update_method: origin.update_method,
        target_agents,
        enabled,
        before_hash,
    })
}

fn update_external_workflow_skill_with_home_and_bins(
    data_dir: &Path,
    home: &Path,
    input: UpdateExternalSkillInput,
    bins: ExternalUpdateBins<'_>,
) -> Result<ExternalSkillUpdateResult, String> {
    let store =
        SevoStore::open_with_skills_dir(data_dir.to_path_buf(), home.join(".agents/skills"))?;
    let mut meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let mut snapshot = None;

    let resolved = resolve_external_update_target(
        data_dir,
        home,
        &store,
        &meta,
        &detector,
        &mut snapshot,
        &input,
    )?;

    let home_str = home.to_string_lossy().to_string();
    match resolved.update_method.as_str() {
        "git_ff" => {
            let Some(git_dir) = detector.resolve_standalone_git_repo_dir(&resolved.src_dir) else {
                return Err("该目录不是独立的 Git 仓库，为避免误改父项目已中止更新".to_string());
            };
            run_git_ff_pull(&git_dir, bins)?;
        }
        "skills_cli" => {
            run_skills_cli_update(&resolved.effective_slug, &home_str, bins)?;
        }
        "clawhub_cli" => {
            run_clawhub_cli_update(&resolved.src_dir, &resolved.effective_slug, &home_str, bins)?;
        }
        _ => {
            return Err("当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新".to_string());
        }
    }

    let (after_hash, _) = fnv1a_64_dir(&resolved.src_dir);
    let updated = after_hash != resolved.before_hash;
    let mut synced_targets = 0usize;

    if resolved.is_managed {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        if updated {
            if let Some(entry) = meta.workflow_skills.get_mut(&resolved.effective_slug) {
                entry.updated_at = now.clone();
                save_meta(data_dir, &meta)?;
            }
        }
        if resolved.enabled {
            synced_targets = sync_single_external_readonly_mirrors(
                data_dir,
                home,
                &resolved.effective_slug,
                &resolved.src_dir,
                &resolved.target_agents,
                &now,
            );
        }
    }

    let state = get_skill_hub_state_with_home(data_dir, home, &store)?;
    let effective_slug = resolved.effective_slug;
    let message = if updated && synced_targets > 0 {
        format!("已更新「{effective_slug}」并同步至 {synced_targets} 个 Harness")
    } else if updated {
        format!("已更新「{effective_slug}」至最新版本")
    } else if synced_targets > 0 {
        format!("「{effective_slug}」已是最新版本，已校准 {synced_targets} 个 Harness 副本")
    } else {
        format!("「{effective_slug}」已是最新版本")
    };

    Ok(ExternalSkillUpdateResult {
        slug: effective_slug,
        updated,
        update_method: resolved.update_method,
        synced_targets,
        message,
        state,
    })
}

/// 整组批量更新外部 Skills（`git_ff` 同仓去重只拉取一次，单项失败隔离，末尾仅刷新一次全局状态）
pub fn batch_update_external_skills(
    data_dir: &Path,
    input: BatchUpdateExternalSkillsInput,
) -> Result<BatchUpdateExternalSkillsResult, String> {
    let home = user_home_dir();
    batch_update_external_skills_with_home(data_dir, &home, input)
}

pub fn batch_update_external_skills_with_home(
    data_dir: &Path,
    home: &Path,
    input: BatchUpdateExternalSkillsInput,
) -> Result<BatchUpdateExternalSkillsResult, String> {
    batch_update_external_skills_with_home_and_bins(
        data_dir,
        home,
        input,
        ExternalUpdateBins::default(),
    )
}

fn batch_update_external_skills_with_home_and_bins(
    data_dir: &Path,
    home: &Path,
    input: BatchUpdateExternalSkillsInput,
    bins: ExternalUpdateBins<'_>,
) -> Result<BatchUpdateExternalSkillsResult, String> {
    if input.items.is_empty() {
        return Err("请至少选择一个要更新的外部 Skill".to_string());
    }

    let store =
        SevoStore::open_with_skills_dir(data_dir.to_path_buf(), home.join(".agents/skills"))?;
    let mut meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let mut unmanaged_snapshot: Option<SkillHubState> = None;

    let total = input.items.len();
    let mut failures: Vec<BatchSkillFailure> = Vec::new();
    let mut resolved_items: Vec<ResolvedExternalUpdateTarget> = Vec::new();

    // 先统一解析所有待更新项并记录更新前内容哈希，确保同仓去重拉取后所有关联项都能准确检测内容变化
    for item in &input.items {
        match resolve_external_update_target(
            data_dir,
            home,
            &store,
            &meta,
            &detector,
            &mut unmanaged_snapshot,
            item,
        ) {
            Ok(target) => resolved_items.push(target),
            Err(reason) => failures.push(BatchSkillFailure {
                slug: item.slug.clone(),
                reason,
            }),
        }
    }

    let home_str = home.to_string_lossy().to_string();
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut git_pull_cache: BTreeMap<String, Result<(), String>> = BTreeMap::new();
    let mut updated_count = 0usize;
    let mut up_to_date_count = 0usize;
    let mut synced_targets = 0usize;
    let mut meta_dirty = false;

    for target in resolved_items {
        let exec_res = match target.update_method.as_str() {
            "git_ff" => {
                if let Some(git_dir) = detector.resolve_standalone_git_repo_dir(&target.src_dir) {
                    let repo_key = dir_phys_key(&git_dir);
                    if let Some(cached) = git_pull_cache.get(&repo_key) {
                        cached.clone()
                    } else {
                        let res = run_git_ff_pull(&git_dir, bins);
                        git_pull_cache.insert(repo_key, res.clone());
                        res
                    }
                } else {
                    Err("该目录不是独立的 Git 仓库，为避免误改父项目已中止更新".to_string())
                }
            }
            "skills_cli" => run_skills_cli_update(&target.effective_slug, &home_str, bins),
            "clawhub_cli" => {
                run_clawhub_cli_update(&target.src_dir, &target.effective_slug, &home_str, bins)
            }
            _ => Err("当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新".to_string()),
        };

        if let Err(reason) = exec_res {
            failures.push(BatchSkillFailure {
                slug: target.effective_slug,
                reason,
            });
            continue;
        }

        let (after_hash, _) = fnv1a_64_dir(&target.src_dir);
        let updated = after_hash != target.before_hash;
        if updated {
            updated_count += 1;
        } else {
            up_to_date_count += 1;
        }

        if target.is_managed {
            if updated {
                if let Some(entry) = meta.workflow_skills.get_mut(&target.effective_slug) {
                    entry.updated_at = now.clone();
                    meta_dirty = true;
                }
            }
            if target.enabled {
                synced_targets += sync_single_external_readonly_mirrors(
                    data_dir,
                    home,
                    &target.effective_slug,
                    &target.src_dir,
                    &target.target_agents,
                    &now,
                );
            }
        }
    }

    if meta_dirty {
        save_meta(data_dir, &meta)?;
    }

    let state = get_skill_hub_state_with_home(data_dir, home, &store)?;
    let failed_count = failures.len();
    let message = if failed_count == 0 {
        if updated_count > 0 && synced_targets > 0 {
            format!(
                "已更新 {updated_count} 个 Skill，{up_to_date_count} 个已是最新，同步 {synced_targets} 处 Harness 副本"
            )
        } else if updated_count > 0 {
            format!("已更新 {updated_count} 个 Skill，{up_to_date_count} 个已是最新")
        } else if synced_targets > 0 {
            format!("全部 {up_to_date_count} 个 Skill 已是最新，校准 {synced_targets} 处 Harness 副本")
        } else {
            format!("全部 {up_to_date_count} 个 Skill 均已是最新版本")
        }
    } else if updated_count > 0 || up_to_date_count > 0 {
        format!(
            "已更新 {updated_count} 个，{up_to_date_count} 个已是最新，{failed_count} 个失败"
        )
    } else {
        format!("批量更新失败，共 {failed_count} 个 Skill 更新出错")
    };

    Ok(BatchUpdateExternalSkillsResult {
        total,
        updated_count,
        up_to_date_count,
        failed_count,
        synced_targets,
        failures,
        message,
        state,
    })
}

pub fn save_workflow_skill(
    data_dir: &Path,
    store: &SevoStore,
    input: SaveWorkflowSkillInput,
) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    save_workflow_skill_with_home(data_dir, &home, store, input)
}

pub fn save_workflow_skill_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: SaveWorkflowSkillInput,
) -> Result<SkillHubState, String> {
    let clean_slug = normalize_slug(&input.slug)?;
    if is_external_read_only_skill(data_dir, home, &clean_slug) {
        return Err(EXTERNAL_READONLY_GUARD_MSG.to_string());
    }
    if input.content.trim().is_empty() {
        return Err("SKILL.md 内容不能为空".to_string());
    }

    let canonical_dir = canonical_root(data_dir).join(&clean_slug);
    fs::create_dir_all(&canonical_dir)
        .map_err(|e| format!("创建真源技能目录失败: {e}"))?;
    let formatted = ensure_frontmatter(&clean_slug, &input.name, &input.description, &input.content);
    fs::write(canonical_dir.join("SKILL.md"), formatted)
        .map_err(|e| format!("写入 SKILL.md 失败: {e}"))?;

    let specs = resolve_all_agents(data_dir, home);
    let valid_ids: BTreeSet<String> = specs.iter().map(|s| s.id.clone()).collect();
    let mut targets: Vec<String> = input
        .target_agents
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| valid_ids.contains(s))
        .collect();
    targets.sort();
    targets.dedup();

    let mut meta = load_meta(data_dir);
    let entry = meta.workflow_skills.entry(clean_slug).or_default();
    entry.enabled = input.enabled;
    entry.target_agents = targets;
    entry.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    save_meta(data_dir, &meta)?;

    let res = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
    Ok(res.state)
}

/// 安全解除托管 / 停止分发：仅移除各目标目录的 `.sevo-managed.json` 标记，保留原 Skill 文件不误删；
/// 对外部只读项绝不删除 external_source_path。
pub fn release_workflow_skill(
    data_dir: &Path,
    store: &SevoStore,
    slug: &str,
    delete_canonical: bool,
) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    release_workflow_skill_with_home(data_dir, &home, store, slug, delete_canonical)
}

pub fn release_workflow_skill_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    slug: &str,
    delete_canonical: bool,
) -> Result<SkillHubState, String> {
    let clean_slug = normalize_slug(slug)?;
    let specs = resolve_all_agents(data_dir, home);
    let mut meta = load_meta(data_dir);
    let prev_meta = meta.workflow_skills.get(&clean_slug).cloned();
    let was_read_only = prev_meta.as_ref().map(|m| m.read_only).unwrap_or(false);
    let ext_src_path = prev_meta
        .as_ref()
        .map(|m| m.external_source_path.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    for spec in &specs {
        let mut dirs = vec![spec.skills_dir.join(&clean_slug)];
        for e in &spec.extra_scan_skills_dirs {
            dirs.push(e.join(&clean_slug));
        }
        for d in dirs {
            // 绝对保护外部原目录
            if let Some(ref ext_p) = ext_src_path {
                if dirs_physically_same(&d, ext_p) {
                    continue;
                }
            }
            if let Some(m) = read_sevo_marker(&d) {
                if is_managed_skill_marker_kind(&m.kind) {
                    if was_read_only && delete_canonical && m.kind == EXTERNAL_MIRROR_KIND {
                        let _ = fs::remove_dir_all(&d);
                    } else {
                        let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                    }
                }
            }
        }
    }

    meta.workflow_skills.remove(&clean_slug);
    save_meta(data_dir, &meta)?;

    if delete_canonical {
        let cdir = canonical_root(data_dir).join(&clean_slug);
        let is_ext_source = ext_src_path
            .as_ref()
            .map(|ext_p| dirs_physically_same(&cdir, ext_p))
            .unwrap_or(false);
        if cdir.is_dir() && !is_ext_source {
            let _ = fs::remove_dir_all(&cdir);
        }
    }

    get_skill_hub_state_with_home(data_dir, home, store)
}

// ============================================================================
// Cross-platform Symlink / Junction Guard, Trash Backup & Safe Delete
// ============================================================================

fn path_exists_no_follow(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_path_symlink_or_junction(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn remove_symlink_only(path: &Path) -> Result<(), String> {
    if !is_path_symlink_or_junction(path) {
        return Err(format!("目标不是符号链接，已拒绝按软链移除: {}", path.display()));
    }
    #[cfg(target_os = "windows")]
    {
        if fs::remove_dir(path).is_ok() {
            return Ok(());
        }
        fs::remove_file(path)
            .map_err(|e| format!("移除符号链接失败 ({}): {e}", path.display()))
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::remove_file(path)
            .map_err(|e| format!("移除符号链接失败 ({}): {e}", path.display()))
    }
}

fn copy_dir_recursive_for_backup(src: &Path, dst: &Path) -> Result<(), String> {
    copy_dir_recursive_for_backup_inner(src, dst, 0)
}

fn copy_dir_recursive_for_backup_inner(src: &Path, dst: &Path, depth: usize) -> Result<(), String> {
    const MAX_BACKUP_DEPTH: usize = 32;
    if depth > MAX_BACKUP_DEPTH {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| format!("创建备份目录失败 ({}): {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("读取待备份目录失败 ({}): {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".DS_Store" || name == "Thumbs.db" || is_windows_reserved_name(&name) {
            continue;
        }
        let from = entry.path();
        if is_path_symlink_or_junction(&from) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let to = dst.join(&name);
        if ft.is_dir() {
            copy_dir_recursive_for_backup_inner(&from, &to, depth + 1)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|e| {
                format!("备份文件 {} -> {} 失败: {e}", from.display(), to.display())
            })?;
        }
    }
    Ok(())
}

fn sanitize_archive_label(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let clean = out.trim_matches('-').to_string();
    if clean.is_empty() {
        "copy".to_string()
    } else {
        clean.chars().take(40).collect()
    }
}

struct TrashBatchSession {
    data_dir: PathBuf,
    slug: String,
    batch_dir: Option<PathBuf>,
    items: Vec<SkillDeleteManifestItem>,
    deleted_paths: Vec<String>,
    removed_symlinks_count: usize,
    archived_dirs_count: usize,
}

impl TrashBatchSession {
    fn new(data_dir: &Path, slug: &str) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            slug: slug.to_string(),
            batch_dir: None,
            items: Vec::new(),
            deleted_paths: Vec::new(),
            removed_symlinks_count: 0,
            archived_dirs_count: 0,
        }
    }

    fn ensure_batch_dir(&mut self) -> Result<PathBuf, String> {
        if let Some(ref existing) = self.batch_dir {
            return Ok(existing.clone());
        }
        let root = self.data_dir.join("trash").join("skills");
        fs::create_dir_all(&root).map_err(|e| format!("创建删除归档根目录失败: {e}"))?;
        let ts = Local::now().format("%Y%m%d-%H%M%S");
        let safe_slug = sanitize_archive_label(&self.slug);
        let base_name = format!("{ts}-{safe_slug}");
        let mut candidate = root.join(&base_name);
        let mut suffix = 2usize;
        while candidate.exists() {
            candidate = root.join(format!("{base_name}-{suffix}"));
            suffix += 1;
        }
        fs::create_dir_all(&candidate)
            .map_err(|e| format!("创建本次删除备份目录失败 ({}): {e}", candidate.display()))?;
        self.batch_dir = Some(candidate.clone());
        Ok(candidate)
    }

    fn archive_and_remove_skill_dir(&mut self, target: &Path, label: &str) -> Result<(), String> {
        if !path_exists_no_follow(target) {
            return Ok(());
        }
        let original_path = target.to_string_lossy().to_string();
        if is_path_symlink_or_junction(target) {
            let symlink_target = fs::read_link(target)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            remove_symlink_only(target)?;
            self.items.push(SkillDeleteManifestItem {
                original_path: original_path.clone(),
                is_symlink: true,
                symlink_target,
                archived_subdir: String::new(),
            });
            self.deleted_paths.push(original_path);
            self.removed_symlinks_count += 1;
            return Ok(());
        }

        let batch_dir = self.ensure_batch_dir()?;
        let idx = self.items.len() + 1;
        let safe_label = sanitize_archive_label(label);
        let subdir_name = format!("{idx:02}-{safe_label}");
        let archive_dst = batch_dir.join(&subdir_name);
        let had_skill_md = target.join("SKILL.md").is_file();

        copy_dir_recursive_for_backup(target, &archive_dst)?;
        if !archive_dst.is_dir() || (had_skill_md && !archive_dst.join("SKILL.md").is_file()) {
            return Err(format!(
                "删前备份校验失败，已中止删除原目录: {}",
                target.display()
            ));
        }

        fs::remove_dir_all(target)
            .map_err(|e| format!("删除目录失败 ({}): {e}", target.display()))?;

        self.items.push(SkillDeleteManifestItem {
            original_path: original_path.clone(),
            is_symlink: false,
            symlink_target: String::new(),
            archived_subdir: subdir_name,
        });
        self.deleted_paths.push(original_path);
        self.archived_dirs_count += 1;
        Ok(())
    }

    fn finalize(&mut self) -> Result<String, String> {
        if self.items.is_empty() {
            return Ok(String::new());
        }
        let batch_dir = self.ensure_batch_dir()?;
        let manifest = SkillDeleteManifest {
            deleted_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            slug: self.slug.clone(),
            items: self.items.clone(),
        };
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("序列化删除备份清单失败: {e}"))?;
        fs::write(batch_dir.join("manifest.json"), format!("{text}\n"))
            .map_err(|e| format!("写入删除备份清单失败: {e}"))?;
        Ok(batch_dir.to_string_lossy().to_string())
    }
}

fn is_forbidden_or_ancestor_root(candidate: &Path, home: &Path, data_dir: &Path) -> bool {
    let mut forbidden = BTreeSet::new();
    for root in [home, data_dir] {
        forbidden.insert(normalize_dir_key(root));
        if let Ok(cp) = fs::canonicalize(root) {
            forbidden.insert(normalize_dir_key(&cp));
        }
    }
    let mut check_keys = vec![normalize_dir_key(candidate)];
    if !is_path_symlink_or_junction(candidate) {
        if let Ok(cp) = fs::canonicalize(candidate) {
            check_keys.push(normalize_dir_key(&cp));
        }
    }
    for ck in &check_keys {
        if ck.is_empty() {
            return true;
        }
        for fk in &forbidden {
            if ck == fk || fk.starts_with(&format!("{ck}/")) {
                return true;
            }
        }
    }
    false
}

fn is_whitelisted_harness_skill_dir(
    data_dir: &Path,
    home: &Path,
    clean_slug: &str,
    candidate: &Path,
) -> bool {
    if !candidate.is_absolute() {
        return false;
    }
    if candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let Some(fname) = candidate.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let slug_matches = if cfg!(target_os = "windows") || cfg!(target_os = "macos") {
        fname.eq_ignore_ascii_case(clean_slug)
    } else {
        fname == clean_slug
    };
    if !slug_matches {
        return false;
    }
    if is_forbidden_or_ancestor_root(candidate, home, data_dir) {
        return false;
    }
    let Some(parent) = candidate.parent() else {
        return false;
    };
    if is_forbidden_or_ancestor_root(parent, home, data_dir) {
        return false;
    }

    let mut parent_keys = BTreeSet::new();
    parent_keys.insert(normalize_dir_key(parent));
    if let Ok(cp) = fs::canonicalize(parent) {
        parent_keys.insert(normalize_dir_key(&cp));
    }

    let specs = resolve_all_agents(data_dir, home);
    for spec in specs {
        let mut allowed_dirs = vec![spec.skills_dir];
        allowed_dirs.extend(spec.extra_scan_skills_dirs);
        for d in allowed_dirs {
            if parent_keys.contains(&normalize_dir_key(&d)) {
                return true;
            }
            if let Ok(cd) = fs::canonicalize(&d) {
                if parent_keys.contains(&normalize_dir_key(&cd)) {
                    return true;
                }
            }
        }
    }
    false
}

fn derive_harness_archive_label(path: &Path, specs: &[ResolvedAgentSpec]) -> String {
    if let Some(parent) = path.parent() {
        let mut parent_keys = BTreeSet::new();
        parent_keys.insert(normalize_dir_key(parent));
        if let Ok(cp) = fs::canonicalize(parent) {
            parent_keys.insert(normalize_dir_key(&cp));
        }
        for spec in specs {
            let mut dirs = vec![&spec.skills_dir];
            for e in &spec.extra_scan_skills_dirs {
                dirs.push(e);
            }
            for d in dirs {
                if parent_keys.contains(&normalize_dir_key(d))
                    || fs::canonicalize(d)
                        .map(|cd| parent_keys.contains(&normalize_dir_key(&cd)))
                        .unwrap_or(false)
                {
                    return spec.id.clone();
                }
            }
        }
        if let Some(p_name) = parent.file_name().and_then(|s| s.to_str()) {
            return p_name.to_string();
        }
    }
    "copy".to_string()
}

fn format_delete_result_message(
    slug: &str,
    deleted_count: usize,
    removed_symlinks_count: usize,
    archived_dirs_count: usize,
    backup_dir: &str,
    is_external: bool,
) -> String {
    if deleted_count == 0 {
        if is_external {
            return format!("已移除「{slug}」外部分发记录，本地文件均已保留");
        }
        return format!("已移除「{slug}」托管记录，本地文件均已保留");
    }
    if archived_dirs_count > 0 && removed_symlinks_count > 0 {
        format!(
            "已删除「{slug}」共 {deleted_count} 处，其中 {removed_symlinks_count} 处软链仅移除链接，真实目录已备份至 {backup_dir}"
        )
    } else if archived_dirs_count > 0 {
        format!("已删除「{slug}」共 {deleted_count} 处，删前备份已保存至 {backup_dir}")
    } else {
        format!("已移除「{slug}」共 {removed_symlinks_count} 处软链，原指向目录未受影响")
    }
}

/// 安全删除托管工作流 Skill（含自有工作流彻底删除与外部只读分发镜像/源目录可控清理）
pub fn delete_workflow_skill(
    data_dir: &Path,
    store: &SevoStore,
    input: DeleteWorkflowSkillInput,
) -> Result<SkillDeleteResult, String> {
    let home = user_home_dir();
    delete_workflow_skill_with_home(data_dir, &home, store, input)
}

pub fn delete_workflow_skill_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: DeleteWorkflowSkillInput,
) -> Result<SkillDeleteResult, String> {
    let clean_slug = normalize_slug(&input.slug)?;
    let mut meta = load_meta(data_dir);
    let cdir = canonical_root(data_dir).join(&clean_slug);
    let smeta_opt = meta.workflow_skills.get(&clean_slug).cloned();

    if smeta_opt.is_none() && !path_exists_no_follow(&cdir) {
        return Err(format!("未找到指定托管工作流 Skill: {clean_slug}"));
    }

    let detector = ExternalSkillDetector::load(home, data_dir);
    let (read_only, resolved_src_dir, resolved_origin, _source_missing) =
        resolve_managed_external_state(data_dir, &clean_slug, smeta_opt.as_ref(), &detector);

    // 外部只读删除源目录前置安全校验（先拦再删，杜绝部分执行）
    if read_only && input.delete_external_source {
        let detected_now = if path_exists_no_follow(&resolved_src_dir) {
            detector.detect(&clean_slug, &resolved_src_dir)
        } else {
            ExternalSkillOrigin::default()
        };
        if resolved_origin.source_kind == "plugin_manifest"
            || detected_now.source_kind == "plugin_manifest"
        {
            return Err("插件内置 Skill 不支持直接删除，请在对应插件中卸载".to_string());
        }
        if !path_exists_no_follow(&resolved_src_dir) {
            return Err("外部源目录不存在，无法直接删除源目录".to_string());
        }
        if !is_whitelisted_harness_skill_dir(data_dir, home, &clean_slug, &resolved_src_dir) {
            return Err(
                "外部源目录位于已知 Harness Skills 目录之外，已拒绝直接删除，请前往原目录手动处理"
                    .to_string(),
            );
        }
    }

    let specs = resolve_all_agents(data_dir, home);
    let mut candidate_dirs: Vec<(PathBuf, String)> = Vec::new();
    let mut seen_keys = BTreeSet::new();
    for spec in &specs {
        let mut dirs = vec![spec.skills_dir.join(&clean_slug)];
        for e in &spec.extra_scan_skills_dirs {
            dirs.push(e.join(&clean_slug));
        }
        for d in dirs {
            let key = normalize_dir_key(&d);
            if seen_keys.insert(key) {
                candidate_dirs.push((d, spec.id.clone()));
            }
        }
    }

    let mut recorder = TrashBatchSession::new(data_dir, &clean_slug);

    if !read_only {
        // 自有工作流：收集所有带 Sevo 托管标记的 Harness 镜像目录
        let mut mirror_targets: Vec<(PathBuf, String, bool)> = Vec::new();
        for (d, label) in candidate_dirs {
            if !path_exists_no_follow(&d) {
                continue;
            }
            if let Some(m) = read_sevo_marker(&d) {
                if is_managed_skill_marker_kind(&m.kind) {
                    if input.delete_target_mirrors {
                        let is_sym = is_path_symlink_or_junction(&d);
                        mirror_targets.push((d, label, is_sym));
                    } else {
                        let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                    }
                }
            }
        }
        // 先删软链再归档删除真实镜像目录
        mirror_targets.sort_by(|a, b| b.2.cmp(&a.2));
        for (d, label, _) in mirror_targets {
            recorder.archive_and_remove_skill_dir(&d, &label)?;
        }
        // 归档并删除 ~/.sevo/skills/<slug> 真源目录
        if path_exists_no_follow(&cdir) {
            recorder.archive_and_remove_skill_dir(&cdir, "canonical")?;
        }
    } else {
        // 外部只读分发：先清理 Sevo 分发的只读镜像副本（跳过外部源目录自身）
        let mut mirror_targets: Vec<(PathBuf, String, bool)> = Vec::new();
        for (d, label) in candidate_dirs {
            if !path_exists_no_follow(&d) {
                continue;
            }
            if dirs_physically_same(&d, &resolved_src_dir) {
                continue;
            }
            if let Some(m) = read_sevo_marker(&d) {
                if is_managed_skill_marker_kind(&m.kind) {
                    if input.delete_target_mirrors {
                        let is_sym = is_path_symlink_or_junction(&d);
                        mirror_targets.push((d, label, is_sym));
                    } else {
                        let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                    }
                }
            }
        }
        mirror_targets.sort_by(|a, b| b.2.cmp(&a.2));
        for (d, label, _) in mirror_targets {
            recorder.archive_and_remove_skill_dir(&d, &label)?;
        }

        // 若存在历史遗留的 ~/.sevo/skills/<slug> 且并非外部源目录自身，一并归档移除避免重新浮现
        if path_exists_no_follow(&cdir) && !dirs_physically_same(&cdir, &resolved_src_dir) {
            recorder.archive_and_remove_skill_dir(&cdir, "canonical")?;
        }

        // 仅在用户显式勾选且通过全部白名单与插件护栏时，归档移除外部源目录
        if input.delete_external_source && path_exists_no_follow(&resolved_src_dir) {
            let label = derive_harness_archive_label(&resolved_src_dir, &specs);
            recorder.archive_and_remove_skill_dir(&resolved_src_dir, &format!("source-{label}"))?;
        }
    }

    meta.workflow_skills.remove(&clean_slug);
    save_meta(data_dir, &meta)?;

    let backup_dir = recorder.finalize()?;
    let deleted_count = recorder.deleted_paths.len();
    let removed_symlinks_count = recorder.removed_symlinks_count;
    let message = format_delete_result_message(
        &clean_slug,
        deleted_count,
        removed_symlinks_count,
        recorder.archived_dirs_count,
        &backup_dir,
        read_only,
    );
    let state = get_skill_hub_state_with_home(data_dir, home, store)?;

    Ok(SkillDeleteResult {
        slug: clean_slug,
        deleted_count,
        removed_symlinks_count,
        deleted_paths: recorder.deleted_paths,
        backup_dir,
        message,
        state,
    })
}

/// 安全按副本勾选删除未托管 Skill 目录（严格白名单、软链优先删、删前归档、插件内置拦截）
pub fn delete_unmanaged_skill_locations(
    data_dir: &Path,
    store: &SevoStore,
    input: DeleteUnmanagedSkillInput,
) -> Result<SkillDeleteResult, String> {
    let home = user_home_dir();
    delete_unmanaged_skill_locations_with_home(data_dir, &home, store, input)
}

pub fn delete_unmanaged_skill_locations_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: DeleteUnmanagedSkillInput,
) -> Result<SkillDeleteResult, String> {
    let clean_slug = validate_external_skill_slug(&input.slug)?;
    if clean_slug.to_ascii_lowercase().starts_with("sevo-") {
        return Err("`sevo-` 前缀保留给自动编译的项目知识索引，不支持在此删除".to_string());
    }

    let raw_paths: Vec<String> = input
        .dir_paths
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_paths.is_empty() {
        return Err("请至少选择一处要删除的 Skill 目录".to_string());
    }

    let meta = load_meta(data_dir);
    let croot = canonical_root(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let specs = resolve_all_agents(data_dir, home);
    let normalized_slug_opt = normalize_slug(&clean_slug).ok();
    let is_managed_slug = meta.workflow_skills.contains_key(&clean_slug)
        || normalized_slug_opt.as_ref().is_some_and(|ns| {
            meta.workflow_skills.contains_key(ns) || croot.join(ns).join("SKILL.md").is_file()
        });

    let mut seen_keys = BTreeSet::new();
    let mut validated_targets: Vec<(PathBuf, String, bool)> = Vec::new();

    for raw in raw_paths {
        let p = PathBuf::from(&raw);
        let key = normalize_dir_key(&p);
        if !seen_keys.insert(key) {
            continue;
        }
        if !is_whitelisted_harness_skill_dir(data_dir, home, &clean_slug, &p) {
            return Err(format!(
                "路径不在已知 Harness Skills 白名单目录内，已拒绝删除: {}",
                p.display()
            ));
        }
        if !path_exists_no_follow(&p) {
            continue;
        }
        if is_managed_slug
            && read_sevo_marker(&p)
                .map(|m| is_managed_skill_marker_kind(&m.kind))
                .unwrap_or(false)
        {
            return Err(format!(
                "「{clean_slug}」当前为已托管工作流 Skill，请前往「托管工作流」执行删除"
            ));
        }
        let origin = detector.detect(&clean_slug, &p);
        if origin.source_kind == "plugin_manifest" {
            return Err("插件内置 Skill 不支持直接删除，请在对应插件中卸载".to_string());
        }
        let is_sym = is_path_symlink_or_junction(&p);
        let label = derive_harness_archive_label(&p, &specs);
        validated_targets.push((p, label, is_sym));
    }

    if validated_targets.is_empty() {
        return Err("所选 Skill 目录不存在或已被移除".to_string());
    }

    // 排序：先删除所有软链/Junction，再归档并删除真实目录
    validated_targets.sort_by(|a, b| b.2.cmp(&a.2));

    let mut recorder = TrashBatchSession::new(data_dir, &clean_slug);
    for (p, label, _) in validated_targets {
        recorder.archive_and_remove_skill_dir(&p, &label)?;
    }

    let backup_dir = recorder.finalize()?;
    let deleted_count = recorder.deleted_paths.len();
    let removed_symlinks_count = recorder.removed_symlinks_count;
    let message = format_delete_result_message(
        &clean_slug,
        deleted_count,
        removed_symlinks_count,
        recorder.archived_dirs_count,
        &backup_dir,
        false,
    );
    let state = get_skill_hub_state_with_home(data_dir, home, store)?;

    Ok(SkillDeleteResult {
        slug: clean_slug,
        deleted_count,
        removed_symlinks_count,
        deleted_paths: recorder.deleted_paths,
        backup_dir,
        message,
        state,
    })
}

fn format_batch_delete_message(
    deleted_skills: usize,
    deleted_paths_count: usize,
    removed_symlinks: usize,
    archived_dirs_count: usize,
    skipped_count: usize,
    failed_count: usize,
    backup_dir: &str,
) -> String {
    let base = if deleted_paths_count == 0 {
        if deleted_skills > 0 {
            format!("已移除 {deleted_skills} 个 Skill 托管记录，本地文件均已保留")
        } else if failed_count > 0 {
            format!("批量删除未执行，共 {failed_count} 项被拦截或失败")
        } else {
            "未删除任何本地目录".to_string()
        }
    } else if archived_dirs_count > 0 && removed_symlinks > 0 {
        format!(
            "已清理 {deleted_skills} 个 Skill 共 {deleted_paths_count} 处，其中 {removed_symlinks} 处软链仅移除链接，真实目录已备份至 {backup_dir}"
        )
    } else if archived_dirs_count > 0 {
        format!(
            "已清理 {deleted_skills} 个 Skill 共 {deleted_paths_count} 处，删前备份已保存至 {backup_dir}"
        )
    } else {
        format!(
            "已移除 {deleted_skills} 个 Skill 共 {removed_symlinks} 处软链，原指向目录未受影响"
        )
    };

    if failed_count > 0 && deleted_paths_count > 0 {
        format!("{base}；另有 {failed_count} 项被拦截或失败")
    } else if skipped_count > 0 && deleted_skills > 0 && failed_count == 0 {
        format!("{base}，跳过 {skipped_count} 项")
    } else {
        base
    }
}

/// 整组安全删除托管工作流 Skills（整批共享同一个 TrashBatchSession 备份目录，严格沿用全部安全护栏）
pub fn batch_delete_workflow_skills(
    data_dir: &Path,
    store: &SevoStore,
    input: BatchDeleteWorkflowSkillsInput,
) -> Result<BatchDeleteSkillsResult, String> {
    let home = user_home_dir();
    batch_delete_workflow_skills_with_home(data_dir, &home, store, input)
}

pub fn batch_delete_workflow_skills_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: BatchDeleteWorkflowSkillsInput,
) -> Result<BatchDeleteSkillsResult, String> {
    if input.slugs.is_empty() {
        return Err("请至少选择一个要删除的托管 Skill".to_string());
    }

    let mut unique_slugs: Vec<String> = Vec::new();
    let mut seen_slugs = BTreeSet::new();
    for raw in input.slugs {
        let trimmed = raw.trim().to_string();
        if !trimmed.is_empty() && seen_slugs.insert(trimmed.to_ascii_lowercase()) {
            unique_slugs.push(trimmed);
        }
    }
    if unique_slugs.is_empty() {
        return Err("请至少选择一个要删除的托管 Skill".to_string());
    }

    let total_skills = unique_slugs.len();
    let mut meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let specs = resolve_all_agents(data_dir, home);
    let mut recorder = TrashBatchSession::new(data_dir, "batch-workflow");

    let mut deleted_skills = 0usize;
    let mut skipped_count = 0usize;
    let mut failures: Vec<BatchSkillFailure> = Vec::new();
    let mut meta_dirty = false;

    for raw_slug in unique_slugs {
        let clean_slug = match normalize_slug(&raw_slug) {
            Ok(s) => s,
            Err(reason) => {
                failures.push(BatchSkillFailure {
                    slug: raw_slug,
                    reason,
                });
                continue;
            }
        };

        let cdir = canonical_root(data_dir).join(&clean_slug);
        let smeta_opt = meta.workflow_skills.get(&clean_slug).cloned();
        if smeta_opt.is_none() && !path_exists_no_follow(&cdir) {
            skipped_count += 1;
            continue;
        }

        let (read_only, resolved_src_dir, resolved_origin, _source_missing) =
            resolve_managed_external_state(data_dir, &clean_slug, smeta_opt.as_ref(), &detector);

        // 外部只读删除源目录前置安全校验（先拦再删，绝不部分执行）
        if read_only && input.delete_external_source {
            let detected_now = if path_exists_no_follow(&resolved_src_dir) {
                detector.detect(&clean_slug, &resolved_src_dir)
            } else {
                ExternalSkillOrigin::default()
            };
            if resolved_origin.source_kind == "plugin_manifest"
                || detected_now.source_kind == "plugin_manifest"
            {
                failures.push(BatchSkillFailure {
                    slug: clean_slug,
                    reason: "插件内置 Skill 不支持直接删除，请在对应插件中卸载".to_string(),
                });
                continue;
            }
            if !path_exists_no_follow(&resolved_src_dir) {
                failures.push(BatchSkillFailure {
                    slug: clean_slug,
                    reason: "外部源目录不存在，无法直接删除源目录".to_string(),
                });
                continue;
            }
            if !is_whitelisted_harness_skill_dir(data_dir, home, &clean_slug, &resolved_src_dir) {
                failures.push(BatchSkillFailure {
                    slug: clean_slug,
                    reason:
                        "外部源目录位于已知 Harness Skills 目录之外，已拒绝直接删除，请前往原目录手动处理"
                            .to_string(),
                });
                continue;
            }
        }

        let mut candidate_dirs: Vec<(PathBuf, String)> = Vec::new();
        let mut seen_keys = BTreeSet::new();
        for spec in &specs {
            let mut dirs = vec![spec.skills_dir.join(&clean_slug)];
            for e in &spec.extra_scan_skills_dirs {
                dirs.push(e.join(&clean_slug));
            }
            for d in dirs {
                let key = normalize_dir_key(&d);
                if seen_keys.insert(key) {
                    candidate_dirs.push((d, spec.id.clone()));
                }
            }
        }

        let mut item_err: Option<String> = None;

        if !read_only {
            let mut mirror_targets: Vec<(PathBuf, String, bool)> = Vec::new();
            for (d, label) in candidate_dirs {
                if !path_exists_no_follow(&d) {
                    continue;
                }
                if let Some(m) = read_sevo_marker(&d) {
                    if is_managed_skill_marker_kind(&m.kind) {
                        if input.delete_mirrors {
                            let is_sym = is_path_symlink_or_junction(&d);
                            mirror_targets.push((d, label, is_sym));
                        } else {
                            let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                        }
                    }
                }
            }
            mirror_targets.sort_by(|a, b| b.2.cmp(&a.2));
            for (d, label, _) in mirror_targets {
                if let Err(err) =
                    recorder.archive_and_remove_skill_dir(&d, &format!("{clean_slug}-{label}"))
                {
                    item_err = Some(err);
                    break;
                }
            }
            if item_err.is_none() && path_exists_no_follow(&cdir) {
                if let Err(err) =
                    recorder.archive_and_remove_skill_dir(&cdir, &format!("{clean_slug}-canonical"))
                {
                    item_err = Some(err);
                }
            }
        } else {
            let mut mirror_targets: Vec<(PathBuf, String, bool)> = Vec::new();
            for (d, label) in candidate_dirs {
                if !path_exists_no_follow(&d) {
                    continue;
                }
                if dirs_physically_same(&d, &resolved_src_dir) {
                    continue;
                }
                if let Some(m) = read_sevo_marker(&d) {
                    if is_managed_skill_marker_kind(&m.kind) {
                        if input.delete_mirrors {
                            let is_sym = is_path_symlink_or_junction(&d);
                            mirror_targets.push((d, label, is_sym));
                        } else {
                            let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                        }
                    }
                }
            }
            mirror_targets.sort_by(|a, b| b.2.cmp(&a.2));
            for (d, label, _) in mirror_targets {
                if let Err(err) =
                    recorder.archive_and_remove_skill_dir(&d, &format!("{clean_slug}-{label}"))
                {
                    item_err = Some(err);
                    break;
                }
            }

            if item_err.is_none()
                && path_exists_no_follow(&cdir)
                && !dirs_physically_same(&cdir, &resolved_src_dir)
            {
                if let Err(err) =
                    recorder.archive_and_remove_skill_dir(&cdir, &format!("{clean_slug}-canonical"))
                {
                    item_err = Some(err);
                }
            }

            if item_err.is_none()
                && input.delete_external_source
                && path_exists_no_follow(&resolved_src_dir)
            {
                let label = derive_harness_archive_label(&resolved_src_dir, &specs);
                if let Err(err) = recorder.archive_and_remove_skill_dir(
                    &resolved_src_dir,
                    &format!("{clean_slug}-source-{label}"),
                ) {
                    item_err = Some(err);
                }
            }
        }

        if let Some(reason) = item_err {
            failures.push(BatchSkillFailure {
                slug: clean_slug,
                reason,
            });
            continue;
        }

        meta.workflow_skills.remove(&clean_slug);
        meta_dirty = true;
        deleted_skills += 1;
    }

    if meta_dirty {
        save_meta(data_dir, &meta)?;
    }

    let backup_dir = recorder.finalize()?;
    let failed_count = failures.len();
    let removed_symlinks = recorder.removed_symlinks_count;
    let message = format_batch_delete_message(
        deleted_skills,
        recorder.deleted_paths.len(),
        removed_symlinks,
        recorder.archived_dirs_count,
        skipped_count,
        failed_count,
        &backup_dir,
    );
    let state = get_skill_hub_state_with_home(data_dir, home, store)?;

    Ok(BatchDeleteSkillsResult {
        total_skills,
        deleted_skills,
        deleted_paths: recorder.deleted_paths,
        removed_symlinks,
        skipped_count,
        failed_count,
        backup_dir,
        failures,
        message,
        state,
    })
}

/// 整组安全删除未托管 Skills 选定副本（共享单次 TrashBatchSession 备份目录，软链优先于真实目录删除，插件与越界路径记录跳过/失败而不误删）
pub fn batch_delete_unmanaged_skills(
    data_dir: &Path,
    store: &SevoStore,
    input: BatchDeleteUnmanagedSkillsInput,
) -> Result<BatchDeleteSkillsResult, String> {
    let home = user_home_dir();
    batch_delete_unmanaged_skills_with_home(data_dir, &home, store, input)
}

pub fn batch_delete_unmanaged_skills_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: BatchDeleteUnmanagedSkillsInput,
) -> Result<BatchDeleteSkillsResult, String> {
    if input.items.is_empty() {
        return Err("请至少选择一个要删除的未托管 Skill".to_string());
    }

    let total_skills = input.items.len();
    let meta = load_meta(data_dir);
    let croot = canonical_root(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    let specs = resolve_all_agents(data_dir, home);

    let mut seen_global_keys = BTreeSet::new();
    let mut validated_targets: Vec<(String, PathBuf, String, bool)> = Vec::new();
    let mut skipped_count = 0usize;
    let mut failures: Vec<BatchSkillFailure> = Vec::new();

    for item in input.items {
        let clean_slug = match validate_external_skill_slug(&item.slug) {
            Ok(s) => s,
            Err(reason) => {
                failures.push(BatchSkillFailure {
                    slug: item.slug,
                    reason,
                });
                continue;
            }
        };
        if clean_slug.to_ascii_lowercase().starts_with("sevo-") {
            failures.push(BatchSkillFailure {
                slug: clean_slug,
                reason: "`sevo-` 前缀保留给自动编译的项目知识索引，不支持在此删除".to_string(),
            });
            continue;
        }

        let raw_paths: Vec<String> = item
            .dir_paths
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if raw_paths.is_empty() {
            skipped_count += 1;
            continue;
        }

        let normalized_slug_opt = normalize_slug(&clean_slug).ok();
        let is_managed_slug = meta.workflow_skills.contains_key(&clean_slug)
            || normalized_slug_opt.as_ref().is_some_and(|ns| {
                meta.workflow_skills.contains_key(ns) || croot.join(ns).join("SKILL.md").is_file()
            });

        for raw in raw_paths {
            let p = PathBuf::from(&raw);
            let key = normalize_dir_key(&p);
            if !seen_global_keys.insert(key) {
                continue;
            }
            if !is_whitelisted_harness_skill_dir(data_dir, home, &clean_slug, &p) {
                failures.push(BatchSkillFailure {
                    slug: clean_slug.clone(),
                    reason: format!(
                        "路径不在已知 Harness Skills 白名单目录内，已拒绝删除: {}",
                        p.display()
                    ),
                });
                continue;
            }
            if !path_exists_no_follow(&p) {
                skipped_count += 1;
                continue;
            }
            if is_managed_slug
                && read_sevo_marker(&p)
                    .map(|m| is_managed_skill_marker_kind(&m.kind))
                    .unwrap_or(false)
            {
                failures.push(BatchSkillFailure {
                    slug: clean_slug.clone(),
                    reason: format!(
                        "「{clean_slug}」当前为已托管工作流 Skill，请前往「托管工作流」执行删除"
                    ),
                });
                continue;
            }
            let origin = detector.detect(&clean_slug, &p);
            if origin.source_kind == "plugin_manifest" {
                failures.push(BatchSkillFailure {
                    slug: clean_slug.clone(),
                    reason: "插件内置 Skill 不支持直接删除，请在对应插件中卸载".to_string(),
                });
                continue;
            }
            let is_sym = is_path_symlink_or_junction(&p);
            let label = derive_harness_archive_label(&p, &specs);
            validated_targets.push((
                clean_slug.clone(),
                p,
                format!("{clean_slug}-{label}"),
                is_sym,
            ));
        }
    }

    // 全局排序：整批先移除所有软链/Junction，再归档并删除真实目录
    validated_targets.sort_by(|a, b| b.3.cmp(&a.3));

    let mut recorder = TrashBatchSession::new(data_dir, "batch-unmanaged");
    let mut deleted_slugs = BTreeSet::new();

    for (slug, p, label, _) in validated_targets {
        match recorder.archive_and_remove_skill_dir(&p, &label) {
            Ok(()) => {
                deleted_slugs.insert(slug);
            }
            Err(reason) => {
                failures.push(BatchSkillFailure { slug, reason });
            }
        }
    }

    let backup_dir = recorder.finalize()?;
    let deleted_skills = deleted_slugs.len();
    let failed_count = failures.len();
    let removed_symlinks = recorder.removed_symlinks_count;
    let message = format_batch_delete_message(
        deleted_skills,
        recorder.deleted_paths.len(),
        removed_symlinks,
        recorder.archived_dirs_count,
        skipped_count,
        failed_count,
        &backup_dir,
    );
    let state = get_skill_hub_state_with_home(data_dir, home, store)?;

    Ok(BatchDeleteSkillsResult {
        total_skills,
        deleted_skills,
        deleted_paths: recorder.deleted_paths,
        removed_symlinks,
        skipped_count,
        failed_count,
        backup_dir,
        failures,
        message,
        state,
    })
}

/// 一键多端同步：同时镜像工作流 Skills 与 `sevo-*` 项目知识索引到全部勾选的 Agent 目录
pub fn sync_all_skills_multi_agent(
    data_dir: &Path,
    store: &SevoStore,
    project_index_target_agents: Option<Vec<String>>,
) -> Result<SkillSyncMultiResult, String> {
    let home = user_home_dir();
    sync_all_skills_multi_agent_with_home(data_dir, &home, store, project_index_target_agents)
}

pub fn sync_all_skills_multi_agent_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    project_index_target_agents: Option<Vec<String>>,
) -> Result<SkillSyncMultiResult, String> {
    let specs = resolve_all_agents(data_dir, home);
    let valid_ids: BTreeSet<String> = specs.iter().map(|s| s.id.clone()).collect();
    let spec_by_id: BTreeMap<&str, &ResolvedAgentSpec> =
        specs.iter().map(|s| (s.id.as_str(), s)).collect();

    let mut meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);
    if let Some(custom_targets) = project_index_target_agents {
        let mut clean: Vec<String> = custom_targets
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| valid_ids.contains(s))
            .collect();
        clean.sort();
        clean.dedup();
        meta.project_index_target_agents = clean;
        meta.project_index_targets_initialized = true;
    } else if !meta.project_index_targets_initialized {
        meta.project_index_target_agents = default_project_index_targets(&specs);
        meta.project_index_targets_initialized = true;
    }

    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut synced_dirs = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut workflow_mirrors_written = 0usize;

    // 1. 镜像同步工作流 Skills（按物理目录去重，防止共享 ~/.agents/skills 重复写）
    // 记录每个物理目录当前期望保留哪些托管工作流 slug
    let mut desired_wf_by_dir: BTreeMap<String, (PathBuf, BTreeSet<String>)> = BTreeMap::new();
    for spec in &specs {
        let key = normalize_dir_key(&spec.skills_dir);
        desired_wf_by_dir
            .entry(key)
            .or_insert_with(|| (spec.skills_dir.clone(), BTreeSet::new()));
    }

    // 收集所有受保护的外部源目录物理路径 key，清理阶段绝不删除任何外部源目录
    let mut protected_external_keys = BTreeSet::new();
    let mut resolved_sync_entries: Vec<(String, WorkflowSkillMeta, bool, PathBuf, bool)> =
        Vec::new();
    for (slug, smeta) in &meta.workflow_skills {
        let (is_ro, src_dir, _, source_missing) =
            resolve_managed_external_state(data_dir, slug, Some(smeta), &detector);
        if is_ro {
            protected_external_keys.insert(normalize_dir_key(&src_dir));
            protected_external_keys.insert(dir_phys_key(&src_dir));
            if !smeta.external_source_path.trim().is_empty() {
                let p = Path::new(smeta.external_source_path.trim());
                protected_external_keys.insert(normalize_dir_key(p));
                protected_external_keys.insert(dir_phys_key(p));
            }
        }
        resolved_sync_entries.push((slug.clone(), smeta.clone(), is_ro, src_dir, source_missing));
    }

    for (slug, smeta, is_ro, src_dir, source_missing) in &resolved_sync_entries {
        if !smeta.enabled {
            continue;
        }
        if *source_missing {
            if *is_ro {
                warnings.push(format!(
                    "外部 Skill `{slug}` 源目录缺少 SKILL.md，已跳过分发（保留已有副本）"
                ));
                // 源目录暂时缺失时保留其他端已有副本，不触发误删
                for aid in &smeta.target_agents {
                    if let Some(spec) = spec_by_id.get(aid.as_str()) {
                        let dkey = normalize_dir_key(&spec.skills_dir);
                        if let Some((_, set)) = desired_wf_by_dir.get_mut(&dkey) {
                            set.insert(slug.clone());
                        }
                    }
                }
            }
            continue;
        }
        let (hash, _) = fnv1a_64_dir(src_dir);
        let mut written_dir_keys = BTreeSet::new();

        for aid in &smeta.target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let dkey = normalize_dir_key(&spec.skills_dir);
            if let Some((_, set)) = desired_wf_by_dir.get_mut(&dkey) {
                set.insert(slug.clone());
            }
            let target_dir = spec.skills_dir.join(slug);
            // 外部只读 Skill：绝不向外部原目录写入或创建 .sevo-managed.json
            if *is_ro && dirs_physically_same(&target_dir, src_dir) {
                written_dir_keys.insert(dkey);
                continue;
            }
            if !written_dir_keys.insert(dkey) {
                continue;
            }
            // 安全护栏：若目标目录已存在且没有 Sevo 标记，跳过不暴力覆盖
            if target_dir.exists() && read_sevo_marker(&target_dir).is_none() {
                if *is_ro && target_dir.join("SKILL.md").is_file() {
                    let (thash, _) = fnv1a_64_dir(&target_dir);
                    if thash == hash {
                        // 外部安装器自身已安装同版本副本，安全跳过且不报冲突
                        continue;
                    }
                }
                warnings.push(format!(
                    "{} 中已存在未托管的 `{slug}`，已跳过覆盖（可先盘点收编）",
                    spec.label
                ));
                continue;
            }
            if let Err(err) = copy_skill_dir_contents(src_dir, &target_dir) {
                warnings.push(format!("{} 同步 `{slug}` 失败: {err}", spec.label));
                continue;
            }
            let marker = WorkflowSkillMarker {
                managed_by: MANAGED_BY_SEVO.to_string(),
                kind: if *is_ro {
                    EXTERNAL_MIRROR_KIND.to_string()
                } else {
                    WORKFLOW_KIND.to_string()
                },
                source_slug: slug.clone(),
                content_hash: hash.clone(),
                updated_at: now.clone(),
                source_path: if *is_ro {
                    src_dir.to_string_lossy().to_string()
                } else {
                    String::new()
                },
            };
            if let Ok(mj) = serde_json::to_string_pretty(&marker) {
                let _ = fs::write(target_dir.join(MANAGED_MARKER_FILE), format!("{mj}\n"));
            }
            synced_dirs.insert(spec.skills_dir.to_string_lossy().to_string());
            workflow_mirrors_written += 1;
        }
    }

    // 清理已取消勾选/停用的 Sevo 托管副本（允许 workflow 与 external_mirror，绝不删除任何外部源目录）
    for (_, (dir_path, keep_slugs)) in &desired_wf_by_dir {
        if !dir_path.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(dir_path) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                if keep_slugs.contains(&slug) {
                    continue;
                }
                if protected_external_keys.contains(&normalize_dir_key(&p))
                    || protected_external_keys.contains(&dir_phys_key(&p))
                {
                    continue;
                }
                if let Some(m) = read_sevo_marker(&p) {
                    if is_managed_skill_marker_kind(&m.kind) {
                        let _ = fs::remove_dir_all(&p);
                    }
                }
            }
        }
    }

    // 2. 同步 `sevo-*` 项目知识索引到所有勾选的目标 Agent 目录
    let mut project_index_synced = 0usize;
    let project_enabled = store.get_skill_sync_state()?.enabled;
    let project_inputs = if project_enabled {
        store.collect_skill_project_inputs()?
    } else {
        Vec::new()
    };

    let mut active_proj_dirs = BTreeSet::new();
    let mut target_dir_plans: BTreeMap<String, (PathBuf, String, bool)> = BTreeMap::new();
    for aid in &meta.project_index_target_agents {
        if let Some(spec) = spec_by_id.get(aid.as_str()) {
            let dkey = normalize_dir_key(&spec.skills_dir);
            let want_local_fallback = !spec.supports_mcp();
            target_dir_plans
                .entry(dkey)
                .and_modify(|(_, _, fallback)| {
                    // 共享目录（如 ~/.agents/skills）只要有任一目标 Harness 支持 MCP，即收敛读盘旁路
                    *fallback &= want_local_fallback;
                })
                .or_insert_with(|| (spec.skills_dir.clone(), spec.label.clone(), want_local_fallback));
        }
    }
    for (dkey, (skills_dir, label, include_local_file_fallback)) in target_dir_plans {
        active_proj_dirs.insert(dkey);
        match skill_sync::sync_skills_to_dir(
            &skills_dir,
            &project_inputs,
            &now,
            include_local_file_fallback,
        ) {
            Ok(items) => {
                project_index_synced = project_index_synced.max(items.len());
                synced_dirs.insert(skills_dir.to_string_lossy().to_string());
            }
            Err(err) => warnings.push(format!("{label} 同步项目索引失败: {err}")),
        }
    }
    // 对取消勾选项目索引的 Agent 目录，清理其中 Sevo 自动生成的 sevo-* 索引（不动第三方与 workflow）
    for spec in &specs {
        let dkey = normalize_dir_key(&spec.skills_dir);
        if !active_proj_dirs.contains(&dkey) && spec.skills_dir.is_dir() {
            let _ = skill_sync::sync_skills_to_dir(&spec.skills_dir, &[], &now, false);
        }
    }

    // 保持旧 store 默认状态同步刷新（若默认目录已由上方按 Harness 精确写入则不重复覆写）
    if project_enabled {
        let default_dkey = normalize_dir_key(&store.resolve_skills_dir());
        if active_proj_dirs.contains(&default_dkey) {
            let _ = store.set_setting("skill_last_synced_at", &now);
        } else {
            let _ = store.sync_all_skills();
        }
    }

    meta.last_synced_at = now;
    save_meta(data_dir, &meta)?;

    let state = get_skill_hub_state_with_home(data_dir, home, store)?;
    Ok(SkillSyncMultiResult {
        synced_dirs: synced_dirs.into_iter().collect(),
        workflow_mirrors_written,
        project_index_synced,
        warnings,
        state,
    })
}

/// 提案批准落盘：备份旧版 SKILL.md -> 写入 `~/.sevo/skills/<slug>/SKILL.md` -> 立即多端镜像同步
pub fn apply_approved_skill_proposal(
    data_dir: &Path,
    store: &SevoStore,
    slug: &str,
    name: &str,
    trigger_hint: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let home = user_home_dir();
    apply_approved_skill_proposal_with_home(data_dir, &home, store, slug, name, trigger_hint, content)
}

pub fn apply_approved_skill_proposal_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    slug: &str,
    name: &str,
    trigger_hint: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let clean_slug = normalize_slug(slug)?;
    if is_external_read_only_skill(data_dir, home, &clean_slug) {
        return Err(EXTERNAL_READONLY_GUARD_MSG.to_string());
    }
    if content.trim().is_empty() {
        return Err("工作流 Skill 正文不能为空".to_string());
    }
    let cdir = canonical_root(data_dir).join(&clean_slug);
    let skill_md = cdir.join("SKILL.md");

    // 若已存在旧版，先留一份修订快照
    if skill_md.is_file() {
        let rev_dir = data_dir.join("backups").join("skill-revisions");
        let _ = fs::create_dir_all(&rev_dir);
        let ts = Local::now().format("%Y%m%d-%H%M%S");
        let _ = fs::copy(&skill_md, rev_dir.join(format!("{clean_slug}-{ts}.md")));
    }

    fs::create_dir_all(&cdir).map_err(|e| format!("创建 Skill 真源目录失败: {e}"))?;
    let formatted = ensure_frontmatter(&clean_slug, name, trigger_hint, content);
    fs::write(&skill_md, formatted).map_err(|e| format!("写入 SKILL.md 失败: {e}"))?;

    let specs = resolve_all_agents(data_dir, home);
    let mut meta = load_meta(data_dir);
    let entry = meta.workflow_skills.entry(clean_slug).or_default();
    entry.enabled = true;
    if entry.target_agents.is_empty() {
        entry.target_agents = default_project_index_targets(&specs);
    }
    entry.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    save_meta(data_dir, &meta)?;

    let _ = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
    Ok(skill_md)
}

fn is_generic_skill_cjk_bigram(bigram: &str) -> bool {
    matches!(
        bigram,
        "完成"
            | "更新"
            | "运行"
            | "使用"
            | "支持"
            | "处理"
            | "执行"
            | "配置"
            | "工具"
            | "流程"
            | "工作"
            | "自动"
            | "管理"
            | "检查"
            | "修复"
            | "排障"
            | "命令"
            | "通过"
            | "相关"
            | "可以"
            | "进行"
    )
}

fn tokenize_for_overlap(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let lower = text.to_ascii_lowercase();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            ascii_buf.push(ch);
        } else {
            if ascii_buf.len() >= 3 {
                out.insert(ascii_buf.clone());
            }
            ascii_buf.clear();
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                cjk_chars.push(ch);
            } else {
                if cjk_chars.len() >= 2 {
                    for w in cjk_chars.windows(2) {
                        let bg: String = w.iter().collect();
                        if !is_generic_skill_cjk_bigram(&bg) {
                            out.insert(bg);
                        }
                    }
                }
                cjk_chars.clear();
            }
        }
    }
    if ascii_buf.len() >= 3 {
        out.insert(ascii_buf);
    }
    if cjk_chars.len() >= 2 {
        for w in cjk_chars.windows(2) {
            let bg: String = w.iter().collect();
            if !is_generic_skill_cjk_bigram(&bg) {
                out.insert(bg);
            }
        }
    }
    out
}

fn contains_skill_slug_token(haystack_lower: &str, slug_lower: &str) -> bool {
    if slug_lower.len() < 3 {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let needle = slug_lower.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack_lower[start..].find(slug_lower) {
        let idx = start + rel;
        let end = idx + needle.len();
        let left_ok = idx == 0 || {
            let b = bytes[idx - 1];
            !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        let right_ok = end >= bytes.len() || {
            let b = bytes[end];
            !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
        if start >= haystack_lower.len() {
            break;
        }
    }
    false
}

/// 列出全部已启用的托管工作流 Skills（包含自有与外部只读项，外部项从 external_source_path 读取）
pub fn list_all_enabled_skill_entries(
    data_dir: &Path,
    home: &Path,
) -> Vec<ManagedSkillSummaryEntry> {
    let croot = canonical_root(data_dir);
    let meta = load_meta(data_dir);
    let detector = ExternalSkillDetector::load(home, data_dir);

    let mut slugs = BTreeSet::new();
    if croot.is_dir() {
        if let Ok(entries) = fs::read_dir(&croot) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                if slug.starts_with('.') || !p.join("SKILL.md").is_file() {
                    continue;
                }
                slugs.insert(slug);
            }
        }
    }
    for (slug, smeta) in &meta.workflow_skills {
        if smeta.read_only {
            slugs.insert(slug.clone());
        }
    }

    let mut items = Vec::new();
    for slug in slugs {
        let smeta = meta.workflow_skills.get(&slug);
        let enabled = smeta.map(|m| m.enabled).unwrap_or(true);
        if !enabled {
            continue;
        }
        let (read_only, src_dir, _, source_missing) =
            resolve_managed_external_state(data_dir, &slug, smeta, &detector);
        if source_missing {
            continue;
        }
        let content = fs::read_to_string(src_dir.join("SKILL.md")).unwrap_or_default();
        let (name, description) = parse_skill_frontmatter(&content, &slug);
        items.push(ManagedSkillSummaryEntry {
            slug,
            name,
            description,
            read_only,
            source_dir: src_dir,
        });
    }
    items.sort_by(|a, b| a.slug.cmp(&b.slug));
    items
}

/// 仅列出可编辑的自有工作流 Skills（排除外部安装只读项），供快模型初筛路由 `related_skill_slug` 使用
pub fn list_editable_skill_summaries(data_dir: &Path, home: &Path) -> Vec<(String, String, String)> {
    list_all_enabled_skill_entries(data_dir, home)
        .into_iter()
        .filter(|e| !e.read_only)
        .map(|e| (e.slug, e.name, e.description))
        .collect()
}

/// 列出全部已启用的托管工作流 Skills 轻量索引 `(slug, name, description)`（含外部只读项）
pub fn list_managed_skill_summaries(data_dir: &Path) -> Vec<(String, String, String)> {
    let home = user_home_dir();
    list_all_enabled_skill_entries(data_dir, &home)
        .into_iter()
        .map(|e| (e.slug, e.name, e.description))
        .collect()
}

/// 轻量计算已托管工作流 Skill（含外部只读单向分发项）的跨端镜像漂移 (`drift`)，仅做目录哈希比对，不扫描仓库源码
pub fn compute_skill_drift_issues(data_dir: &Path, home: &Path) -> Vec<RsiSkillIssueItem> {
    let entries = list_all_enabled_skill_entries(data_dir, home);
    if entries.is_empty() {
        return Vec::new();
    }
    let meta = load_meta(data_dir);
    let specs = resolve_all_agents(data_dir, home);
    let spec_by_id: BTreeMap<&str, &ResolvedAgentSpec> =
        specs.iter().map(|s| (s.id.as_str(), s)).collect();

    let mut issues = Vec::new();
    for entry in entries {
        let smeta = meta.workflow_skills.get(&entry.slug);
        let target_agents = smeta.map(|m| m.target_agents.as_slice()).unwrap_or(&[]);
        if target_agents.is_empty() {
            continue;
        }
        let (canonical_hash, _) = fnv1a_64_dir(&entry.source_dir);
        let mut drifted_labels: Vec<String> = Vec::new();
        for aid in target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let tdir = spec.skills_dir.join(&entry.slug);
            if entry.read_only && dirs_physically_same(&tdir, &entry.source_dir) {
                continue;
            }
            if !tdir.join("SKILL.md").is_file() {
                drifted_labels.push(format!("{}(missing)", spec.label));
            } else {
                let (thash, _) = fnv1a_64_dir(&tdir);
                if thash != canonical_hash {
                    drifted_labels.push(format!("{}(drifted)", spec.label));
                }
            }
        }
        if !drifted_labels.is_empty() {
            issues.push(RsiSkillIssueItem {
                slug: entry.slug,
                name: entry.name,
                issue_kind: "drift".to_string(),
                reason: if entry.read_only {
                    "其他 Harness 副本落后于外部 Skill 源目录或缺失".to_string()
                } else {
                    "多端 Agent 镜像与 Sevo 真源不一致或缺失".to_string()
                },
                detail: drifted_labels.join(" · "),
                missing_anchors: Vec::new(),
                related_clue_id: String::new(),
                related_clue_title: String::new(),
                overlap_slug: String::new(),
            });
        }
    }
    issues
}

/// 客观 Skill RSI 健康检测（不依赖命中率）：
/// 1. 路径/脚本锚点失效 (`stale_anchor`) — 跳过外部只读 Skill
/// 2. 流程踩坑复发 (`post_use_correction`) — 跳过外部只读 Skill
/// 3. 跨端镜像漂移 (`drift`) — 包含外部只读 Skill 的其他端副本落后检测
/// 4. 触发描述高度重叠 (`overlap`) — 跳过外部只读 Skill
pub fn compute_skill_rsi_issues(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    repo_dirs: &[String],
    recent_clues: &[Clue],
) -> Vec<RsiSkillIssueItem> {
    let entries = list_all_enabled_skill_entries(data_dir, home);
    if entries.is_empty() {
        return Vec::new();
    }
    let meta = load_meta(data_dir);

    let mut issues = compute_skill_drift_issues(data_dir, home);
    let mut skill_contents: Vec<(String, String, String, String, BTreeSet<String>)> = Vec::new();

    for entry in entries {
        // 外部安装只读 Skill 绝不触发 stale_anchor / post_use_correction / overlap 改写提案
        if entry.read_only {
            continue;
        }
        let slug = entry.slug;
        let cdir = entry.source_dir;
        let skill_md = cdir.join("SKILL.md");
        let content = fs::read_to_string(&skill_md).unwrap_or_default();
        let (name, description) = parse_skill_frontmatter(&content, &slug);

        // 1. 锚点失效检测：
        // - 先纳入 Skill 自身目录 `cdir`（识别包内自带的 `references/`、`scripts/` 等附属文件）；
        // - 全局 Skill 未必属于当前绑定的业务仓库：仅当某 `repo_dir` 在 `SKILL.md` 中至少命中 1 处真实锚点或被显式点名仓库名时，才将该 `repo_dir` 视为此 Skill 的关联仓库做失效路径比对，避免拿无关业务仓库误判第三方/跨仓 CLI Skill。
        {
            let all_anchors = rsi::extract_code_anchors(&content);
            if !all_anchors.is_empty() {
                let content_lower = content.to_ascii_lowercase();
                let mut candidate_roots: Vec<String> =
                    vec![cdir.to_string_lossy().to_string()];
                let mut matched_any_repo = false;
                for rdir in repo_dirs {
                    let rpath = Path::new(rdir);
                    let leaf_mentioned = rpath
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.trim().to_ascii_lowercase())
                        .filter(|n| n.len() >= 3)
                        .map(|leaf| contains_skill_slug_token(&content_lower, &leaf))
                        .unwrap_or(false);
                    let has_existing_anchor = all_anchors.iter().any(|a| rpath.join(a).exists());
                    if leaf_mentioned || has_existing_anchor {
                        matched_any_repo = true;
                        candidate_roots.push(rdir.clone());
                    }
                }
                let has_local_bundle_dirs = ["references", "scripts", "assets", "templates"]
                    .iter()
                    .any(|sub| cdir.join(sub).is_dir());

                if matched_any_repo || has_local_bundle_dirs {
                    // 若仅命中包内附属目录而未关联任何业务仓库，只检查包内附属前缀路径，不误伤文档示例路径
                    let missing_raw = rsi::find_missing_anchors(&content, &candidate_roots);
                    let missing: Vec<String> = if matched_any_repo {
                        missing_raw
                    } else {
                        missing_raw
                            .into_iter()
                            .filter(|a| {
                                let al = a.to_ascii_lowercase();
                                al.starts_with("references/")
                                    || al.starts_with("scripts/")
                                    || al.starts_with("assets/")
                                    || al.starts_with("templates/")
                            })
                            .collect()
                    };
                    if !missing.is_empty() {
                        issues.push(RsiSkillIssueItem {
                            slug: slug.clone(),
                            name: name.clone(),
                            issue_kind: "stale_anchor".to_string(),
                            reason: format!(
                                "Skill 引用的 {} 处源码或附属脚本路径已失效",
                                missing.len()
                            ),
                            detail: format!(
                                "失效路径：{}",
                                missing
                                    .iter()
                                    .take(4)
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join("、")
                            ),
                            missing_anchors: missing,
                            related_clue_id: String::new(),
                            related_clue_title: String::new(),
                            overlap_slug: String::new(),
                        });
                    }
                }
            }
        }

        // 3. 流程踩坑复发（仅认快模型语义关联 `related_skill_slug` 或会话直接提及 Skill 标识符的确定性硬证据，杜绝双字滑窗跨领域误报）
        let slug_lower = slug.to_ascii_lowercase();
        let skill_updated_at = meta
            .workflow_skills
            .get(&slug)
            .map(|m| m.updated_at.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                fs::metadata(&skill_md)
                    .and_then(|m| m.modified())
                    .ok()
                    .map(|st| {
                        chrono::DateTime::<Local>::from(st)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
            })
            .unwrap_or_default();
        for clue in recent_clues.iter().take(600) {
            if clue.triage_status == "dismissed" || clue.triage_status == "dismiss" {
                continue;
            }
            if clue.status != "pending" {
                if !matches!(clue.status.as_str(), "curated" | "dismissed")
                    || clue.triage_status != "keep"
                {
                    continue;
                }
                if !crate::store::is_timestamp_strictly_later(
                    clue.effective_occurred_at(),
                    &skill_updated_at,
                ) {
                    continue;
                }
                if let Some(pid) = clue
                    .proposal_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if store.is_proposal_targeting_skill(pid, &slug) {
                        continue;
                    }
                }
            }
            if matches!(
                clue.signal_kind.as_str(),
                "外部记忆" | "仓库规则" | "全局规则" | "记忆规则"
            ) {
                continue;
            }
            let triage_linked = !clue.related_skill_slug.trim().is_empty()
                && clue.related_skill_slug.trim().eq_ignore_ascii_case(&slug);

            let is_correction_like = matches!(
                clue.signal_kind.as_str(),
                "correction" | "tool_error" | "用户纠正" | "踩坑排障"
            ) || clue.title.contains("错")
                || clue.title.contains("失败")
                || clue.title.contains("修复");

            let direct_mention = if is_correction_like {
                let clue_blob = format!(
                    "{} {} {}",
                    clue.title,
                    clue.summary,
                    clue.anchors.join(" ")
                );
                let clue_lower = clue_blob.to_ascii_lowercase();
                contains_skill_slug_token(&clue_lower, &slug_lower)
                    || clue_lower.contains(&format!("skills/{slug_lower}"))
            } else {
                false
            };

            if triage_linked || direct_mention {
                let reason = if direct_mention {
                    "近期会话直接提及该 Skill 后仍出现纠正/报错线索，疑似 SOP 缺步或命令过时"
                        .to_string()
                } else if !clue.triage_reason.trim().is_empty() {
                    format!(
                        "快模型初筛识别该纠正线索与工作流 Skill 直接相关：{}",
                        clue.triage_reason.trim()
                    )
                } else {
                    "快模型初筛识别该纠正线索暴露了此工作流 Skill 的遗漏步骤".to_string()
                };
                issues.push(RsiSkillIssueItem {
                    slug: slug.clone(),
                    name: name.clone(),
                    issue_kind: "post_use_correction".to_string(),
                    reason,
                    detail: format!("关联线索：《{}》", clue.title),
                    missing_anchors: Vec::new(),
                    related_clue_id: clue.id.clone(),
                    related_clue_title: clue.title.clone(),
                    overlap_slug: String::new(),
                });
                break;
            }
        }

        skill_contents.push((
            slug,
            name.clone(),
            description.clone(),
            content,
            tokenize_for_overlap(&format!("{name} {description}")),
        ));
    }

    // 4. 触发描述重叠检测（Jaccard >= 0.55 且词项 >= 3）
    for i in 0..skill_contents.len() {
        for j in (i + 1)..skill_contents.len() {
            let (slug_a, name_a, _, _, tok_a) = &skill_contents[i];
            let (slug_b, name_b, _, _, tok_b) = &skill_contents[j];
            if tok_a.len() < 3 || tok_b.len() < 3 {
                continue;
            }
            let inter = tok_a.intersection(tok_b).count();
            let union = tok_a.union(tok_b).count();
            if union > 0 && (inter as f64 / union as f64) >= 0.55 {
                issues.push(RsiSkillIssueItem {
                    slug: slug_a.clone(),
                    name: name_a.clone(),
                    issue_kind: "overlap".to_string(),
                    reason: format!("与另一托管 Skill「{name_b} ({slug_b})」触发描述高度重叠，可能导致 Agent 误选"),
                    detail: format!("建议合并职责或区分两个 Skill 的 description 触发条件"),
                    missing_anchors: Vec::new(),
                    related_clue_id: String::new(),
                    related_clue_title: String::new(),
                    overlap_slug: slug_b.clone(),
                });
            }
        }
    }

    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sevo-skill-hub-{name}-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_inventory_drift_adopt_multi_agent_mirror_and_safe_release() {
        let data_dir = temp_dir("data");
        let home = temp_dir("home");
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 模拟 2 处散落同名 Skill 且内容不同（版本漂移），以及 1 处带 scripts/ 的独有 Skill
        let codex_skill = home.join(".codex/skills/tscli-workbench");
        fs::create_dir_all(codex_skill.join("scripts")).unwrap();
        fs::write(
            codex_skill.join("SKILL.md"),
            "---\nname: tscli-workbench\ndescription: \"Run tscli workbench tasks\"\n---\n\n# Steps\n1. Run script\n",
        )
        .unwrap();
        fs::write(codex_skill.join("scripts/run.sh"), "#!/bin/sh\necho ok\n").unwrap();

        let claude_dup = home.join(".claude/skills/deploy-app");
        let cursor_dup = home.join(".cursor/skills/deploy-app");
        fs::create_dir_all(&claude_dup).unwrap();
        fs::create_dir_all(&cursor_dup).unwrap();
        fs::write(
            claude_dup.join("SKILL.md"),
            "---\nname: deploy-app\ndescription: \"Deploy v2\"\n---\nNew version\n",
        )
        .unwrap();
        fs::write(
            cursor_dup.join("SKILL.md"),
            "---\nname: deploy-app\ndescription: \"Deploy v1\"\n---\nOld version\n",
        )
        .unwrap();

        // 1. 全机盘点应识别出 tscli-workbench 与漂移的 deploy-app
        let state0 = get_skill_hub_state_with_home(&data_dir, &home, &store).unwrap();
        assert_eq!(state0.unmanaged_skills.len(), 2);
        let deploy_grp = state0
            .unmanaged_skills
            .iter()
            .find(|g| g.slug == "deploy-app")
            .unwrap();
        assert!(deploy_grp.has_duplicate);
        assert!(deploy_grp.has_drift);

        // 2. 一键收编 tscli-workbench 并分发到 Claude + Antigravity + Codex（~/.agents/skills）
        let state1 = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "tscli-workbench".to_string(),
                source_dir_path: codex_skill.to_string_lossy().to_string(),
                target_agents: vec![
                    "claude".to_string(),
                    "antigravity".to_string(),
                    "codex".to_string(),
                ],
                read_only: false,
                repo_url: String::new(),
            },
        )
        .unwrap();

        // 真源 + 附属脚本 + 备份均存在
        assert!(data_dir
            .join("skills/tscli-workbench/scripts/run.sh")
            .is_file());
        // 原位置不删，且写入了托管标记
        assert!(codex_skill.join("SKILL.md").is_file());
        assert!(codex_skill.join(MANAGED_MARKER_FILE).is_file());
        // 多端同步成功（含 Antigravity ~/.gemini/config/skills 与 Claude ~/.claude/skills）
        assert!(home
            .join(".claude/skills/tscli-workbench/scripts/run.sh")
            .is_file());
        assert!(home
            .join(".gemini/config/skills/tscli-workbench/SKILL.md")
            .is_file());
        assert!(home
            .join(".agents/skills/tscli-workbench/SKILL.md")
            .is_file());
        assert_eq!(state1.workflow_skills.len(), 1);
        assert!(!state1.workflow_skills[0].has_drift);

        // 3. 修改真源后自动同步并覆盖所有托管镜像
        let state2 = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "tscli-workbench".to_string(),
                name: "tscli-workbench".to_string(),
                description: "Updated desc".to_string(),
                content: "---\nname: tscli-workbench\ndescription: \"Updated desc\"\n---\n\n# Updated\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
            },
        )
        .unwrap();
        assert!(fs::read_to_string(home.join(".claude/skills/tscli-workbench/SKILL.md"))
            .unwrap()
            .contains("# Updated"));
        // 取消勾选 codex 后，~/.agents/skills 中的托管副本被安全清理，而 ~/.claude/skills 中未托管的 deploy-app 毫发无损
        assert!(!home.join(".agents/skills/tscli-workbench").exists());
        assert!(claude_dup.join("SKILL.md").is_file());
        assert!(!state2.workflow_skills[0].has_drift);

        // 4. 安全解除托管：仅删标记，保留文件
        let state3 = release_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            "tscli-workbench",
            false,
        )
        .unwrap();
        assert!(home.join(".claude/skills/tscli-workbench/SKILL.md").is_file());
        assert!(!home
            .join(".claude/skills/tscli-workbench")
            .join(MANAGED_MARKER_FILE)
            .exists());
        assert_eq!(state3.workflow_skills.len(), 1); // canonical kept when delete_canonical=false

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_skill_proposal_self_check_revision_backup_and_rsi_health_signals() {
        let data_dir = temp_dir("rsi-data");
        let home = temp_dir("rsi-home");
        let repo_dir = temp_dir("rsi-repo");
        fs::create_dir_all(repo_dir.join("scripts")).unwrap();
        fs::write(repo_dir.join("scripts/existing.sh"), "#!/bin/sh\necho ok\n").unwrap();

        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 1. 提交 Skill 提案 -> 专享 8000 字结构自检通过
        let skill_v1 = "---\nname: release-workflow\ndescription: \"Build and release desktop app packages\"\n---\n\n# Steps\n1. Run `scripts/missing_release.sh`\n2. Run `scripts/existing.sh`\n3. Verify bundle\n";
        let proposal = store
            .submit_skill_proposal(
                "release-workflow",
                "新增",
                "新建桌面端发布工作流 Skill",
                "Sevo",
                "沉淀标准发布流程",
                "",
                skill_v1,
                "Build and release desktop app packages",
                None,
                None,
            )
            .unwrap();
        assert_eq!(proposal.target_type, "skill");
        assert_eq!(proposal.target_skill_slug, "release-workflow");

        let check = store.run_self_check(&proposal.id).unwrap();
        assert!(check.all_passed, "Skill proposal self-check failed: {:?}", check.items);

        // 2. 批准落盘（v1 -> v2）应写入真源、同步多端并生成修订备份
        let path_v1 = apply_approved_skill_proposal_with_home(
            &data_dir,
            &home,
            &store,
            "release-workflow",
            "release-workflow",
            "Build and release desktop app packages",
            skill_v1,
        )
        .unwrap();
        assert!(path_v1.is_file());

        let skill_v2 = "---\nname: release-workflow\ndescription: \"Build and release desktop app packages\"\n---\n\n# Steps\n1. Run `scripts/missing_release.sh`\n2. Run `scripts/existing.sh`\n3. Verify notarization\n";
        apply_approved_skill_proposal_with_home(
            &data_dir,
            &home,
            &store,
            "release-workflow",
            "release-workflow",
            "Build and release desktop app packages",
            skill_v2,
        )
        .unwrap();
        let rev_dir = data_dir.join("backups").join("skill-revisions");
        assert!(rev_dir.is_dir());
        let rev_count = fs::read_dir(&rev_dir).unwrap().count();
        assert!(rev_count >= 1, "Expected at least 1 skill revision backup");

        // 3. 添加一个触发描述高度重叠的兄弟 Skill (overlap)
        let _ = apply_approved_skill_proposal_with_home(
            &data_dir,
            &home,
            &store,
            "release-desktop",
            "release-desktop",
            "Build and release desktop app packages",
            "---\nname: release-desktop\ndescription: \"Build and release desktop app packages\"\n---\n\n# Steps\n1. Build\n2. Release\n3. Verify\n",
        )
        .unwrap();

        // 4. 配置目标 Agent 后人为制造镜像漂移 (drift)
        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "release-workflow".to_string(),
                name: "release-workflow".to_string(),
                description: "Build and release desktop app packages".to_string(),
                content: skill_v2.to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string()],
            },
        )
        .unwrap();
        // 4b. 构造跨领域无关 Skill（如 douyin-open-cli 含「完成/更新/运行」通用动词），验证绝不会被 Screeps 线索误触发
        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "douyin-open-cli".to_string(),
                name: "douyin-open-cli".to_string(),
                description: "抖音开放平台命令行发布与完成状态查询、更新令牌及运行上传任务".to_string(),
                content: "---\nname: douyin-open-cli\ndescription: \"抖音开放平台命令行发布与完成状态查询、更新令牌及运行上传任务\"\n---\n# Douyin Open CLI\n".to_string(),
                enabled: true,
                target_agents: vec![],
            },
        )
        .unwrap();

        // 在全部 save 同步完成后人为制造镜像漂移 (drift)
        fs::write(
            home.join(".claude/skills/release-workflow/SKILL.md"),
            "---\nname: release-workflow\ndescription: \"Manually drifted\"\n---\n# Drifted\n",
        )
        .unwrap();

        // 5. 构造关联纠正线索 + 跨领域通用动词线索
        let recent_clues = vec![
            Clue {
                id: "clue-screeps-unrelated".to_string(),
                source: "tspace".to_string(),
                canonical_thread_id: Some("sess-screeps".to_string()),
                project_path: None,
                project: "screeps-bot".to_string(),
                signal_kind: "踩坑排障".to_string(),
                title: "排障修复：已完成驻防集结按小队分波次放行 (`ROUTE_GARRISON_WAVE`)".to_string(),
                summary: "已完成波次阈值更新并运行单元测试通过".to_string(),
                anchors: vec!["ROUTE_GARRISON_WAVE".to_string()],
                snippet: String::new(),
                status: "pending".to_string(),
                proposal_id: None,
                created_at: "2026-12-04 10:05:00".to_string(),
                occurred_at: "2026-12-04 10:05:00".to_string(),
                triage_status: "keep".to_string(),
                triage_priority: 4,
                triage_reason: String::new(),
                related_note_id: String::new(),
                related_skill_slug: String::new(),
            },
            Clue {
                id: "clue-test-1".to_string(),
                source: "claude".to_string(),
                canonical_thread_id: Some("sess-1".to_string()),
                project_path: None,
                project: "Sevo".to_string(),
                signal_kind: "correction".to_string(),
                title: "release-workflow 打包签名失败修复".to_string(),
                summary: "执行 release-workflow 时忘记签名导致安装包校验失败".to_string(),
                anchors: vec!["scripts/existing.sh".to_string()],
                snippet: "codesign failed".to_string(),
                status: "pending".to_string(),
                proposal_id: None,
                created_at: "2026-12-04 10:00:00".to_string(),
                occurred_at: "2026-12-04 10:00:00".to_string(),
                triage_status: "keep".to_string(),
                triage_priority: 5,
                triage_reason: String::new(),
                related_note_id: String::new(),
                related_skill_slug: String::new(),
            },
        ];

        let repo_dirs = vec![repo_dir.to_string_lossy().to_string()];
        let issues = compute_skill_rsi_issues(&data_dir, &home, &store, &repo_dirs, &recent_clues);
        assert!(
            !issues
                .iter()
                .any(|i| i.slug == "douyin-open-cli" && i.issue_kind == "post_use_correction"),
            "unrelated skill douyin-open-cli must NEVER false-match Screeps clue via generic verbs: {:?}",
            issues
        );
        let kinds: BTreeSet<String> = issues.iter().map(|i| i.issue_kind.clone()).collect();
        assert!(kinds.contains("stale_anchor"), "missing stale_anchor in {:?}", issues);
        assert!(kinds.contains("drift"), "missing drift in {:?}", issues);
        assert!(
            kinds.contains("post_use_correction"),
            "missing post_use_correction in {:?}",
            issues
        );
        assert!(kinds.contains("overlap"), "missing overlap in {:?}", issues);

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_curated_clue_never_retriggers_skill_post_use_correction() {
        let data_dir = temp_dir("curated-clue-no-retrigger-data");
        let home = temp_dir("curated-clue-no-retrigger-home");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        let skill_dir = canonical_root(&data_dir).join("release-workflow");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: release-workflow\ndescription: \"Release desktop build\"\n---\n# Release\n",
        )
        .unwrap();

        let mut clue = Clue {
            id: "clue-skill-once".to_string(),
            source: "tspace".to_string(),
            canonical_thread_id: Some("sess-rel".to_string()),
            project_path: None,
            project: "Sevo".to_string(),
            signal_kind: "用户纠正".to_string(),
            title: "release-workflow 发布前需要更新版本号".to_string(),
            summary: "执行 release-workflow 时遗漏版本抬号步骤".to_string(),
            anchors: vec!["src-tauri/tauri.conf.json".to_string()],
            snippet: "missing version bump".to_string(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: "2026-12-05 10:00:00".to_string(),
            occurred_at: "2026-12-05 10:00:00".to_string(),
            triage_status: "keep".to_string(),
            triage_priority: 5,
            triage_reason: "工作流缺步".to_string(),
            related_note_id: String::new(),
            related_skill_slug: "release-workflow".to_string(),
        };

        let issues_pending =
            compute_skill_rsi_issues(&data_dir, &home, &store, &[], std::slice::from_ref(&clue));
        assert!(
            issues_pending
                .iter()
                .any(|i| i.slug == "release-workflow" && i.issue_kind == "post_use_correction"),
            "pending clue should trigger post_use_correction: {:?}",
            issues_pending
        );

        clue.status = "curated".to_string();
        clue.proposal_id = Some("prop-skill-1".to_string());
        let issues_curated =
            compute_skill_rsi_issues(&data_dir, &home, &store, &[], std::slice::from_ref(&clue));
        assert!(
            !issues_curated
                .iter()
                .any(|i| i.issue_kind == "post_use_correction"),
            "curated clue must NEVER retrigger post_use_correction: {:?}",
            issues_curated
        );

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_copy_skill_dir_contents_skips_scaffolding_hidden_dirs() {
        let base = std::env::temp_dir().join(format!(
            "sevo-skill-copy-skip-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::create_dir_all(src.join(".git")).unwrap();
        fs::create_dir_all(src.join(".github/workflows")).unwrap();
        fs::create_dir_all(src.join(".claude-plugin")).unwrap();
        fs::create_dir_all(src.join(".codex-plugin")).unwrap();
        fs::create_dir_all(src.join(".agents")).unwrap();

        fs::write(src.join("SKILL.md"), "---\nname: demo\ndescription: \"demo\"\n---\n").unwrap();
        fs::write(src.join("scripts/run.sh"), "echo ok\n").unwrap();
        fs::write(src.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(src.join(".github/workflows/ci.yml"), "name: ci\n").unwrap();
        fs::write(src.join(".claude-plugin/plugin.json"), "{}").unwrap();
        fs::write(src.join(".codex-plugin/plugin.json"), "{}").unwrap();
        fs::write(src.join(".agents/config.json"), "{}").unwrap();

        copy_skill_dir_contents(&src, &dst).unwrap();
        assert!(dst.join("SKILL.md").is_file());
        assert!(dst.join("scripts/run.sh").is_file());
        assert!(!dst.join(".git").exists());
        assert!(!dst.join(".github").exists());
        assert!(!dst.join(".claude-plugin").exists());
        assert!(!dst.join(".codex-plugin").exists());
        assert!(!dst.join(".agents").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_multi_agent_skill_sync_omits_local_fallback_for_mcp_agents() {
        let base = std::env::temp_dir().join(format!(
            "sevo-skill-mcp-fallback-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        let data_dir = base.join("data");
        fs::create_dir_all(home.join(".zcode")).unwrap();
        fs::create_dir_all(home.join(".dsh").join("profiles")).unwrap();

        let store = SevoStore::open_with_home(data_dir.clone(), home.clone()).unwrap();
        store
            .create_note("demo", "联调经验", "# 联调经验\n\n优先通过 MCP 读取。\n")
            .unwrap();

        let res = sync_all_skills_multi_agent_with_home(
            &data_dir,
            &home,
            &store,
            Some(vec!["zcode".to_string(), "dsh".to_string()]),
        )
        .expect("multi-agent sync");
        assert!(res.project_index_synced >= 1);

        let zcode_md = fs::read_to_string(
            home.join(".zcode")
                .join("skills")
                .join("sevo-demo")
                .join("SKILL.md"),
        )
        .expect("read zcode SKILL.md");
        assert!(zcode_md.contains("sevo_read"));
        assert!(!zcode_md.contains("或直接只读查看本地文件"));

        let dsh_md = fs::read_to_string(
            home.join(".dsh")
                .join("skills")
                .join("sevo-demo")
                .join("SKILL.md"),
        )
        .expect("read dsh SKILL.md");
        assert!(dsh_md.contains("或直接只读查看本地文件"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_validate_external_http_url_whitelist() {
        assert_eq!(
            validate_external_http_url("https://github.com/vercel-labs/skills").unwrap(),
            "https://github.com/vercel-labs/skills"
        );
        assert_eq!(
            validate_external_http_url("  http://example.com/path?a=1#top  ").unwrap(),
            "http://example.com/path?a=1#top"
        );

        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com/repo",
            "data:text/html,<h1>x</h1>",
            "https://github.com/a/b\nrm -rf /",
            "https://github.com/a/b\r\n",
            "https://github.com/a/\"evil\"",
            "https://github.com/a/`whoami`",
            "https://github.com/a/b with space",
            "https://",
            "https://user@github.com/a/b",
        ] {
            assert!(
                validate_external_http_url(bad).is_err(),
                "expected URL to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn test_external_skill_detector_all_signals_and_home_git_guard() {
        let base = temp_dir("ext-detect");
        let home = base.join("home");
        let data_dir = base.join("data");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        // 在 home 与 data_dir 放置 .git/config 验证硬护栏绝不误判普通 Skill
        fs::create_dir_all(home.join(".git")).unwrap();
        fs::write(
            home.join(".git/config"),
            "[remote \"origin\"]\n\turl = git@github.com:user/dotfiles.git\n",
        )
        .unwrap();
        fs::create_dir_all(data_dir.join(".git")).unwrap();
        fs::write(
            data_dir.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/user/sevo-data.git\n",
        )
        .unwrap();

        // 1. skills_lock 全局索引
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{
  "version": 1,
  "skills": {
    "vercel-react-best-practices": {
      "source": "vercel-labs/agent-skills",
      "sourceType": "github"
    },
    "gitlab-ci-helper": {
      "source": "acme/ci-skills",
      "sourceType": "gitlab"
    }
  }
}"#,
        )
        .unwrap();

        // 2. Claude installed_plugins.json
        let plug_root = home.join(".claude/plugins/cache/demo-plugin");
        let plug_skill = plug_root.join("skills/plugin-demo");
        fs::create_dir_all(&plug_skill).unwrap();
        fs::write(plug_skill.join("SKILL.md"), "---\nname: plugin-demo\n---\n").unwrap();
        fs::write(
            home.join(".claude/plugins/installed_plugins.json"),
            serde_json::json!({
                "plugins": {
                    "demo-plugin@market": [
                        {
                            "installPath": plug_root.to_string_lossy().to_string(),
                            "repository": "https://github.com/example/demo-plugin.git"
                        }
                    ]
                }
            })
            .to_string(),
        )
        .unwrap();

        // 3. 普通散落 Skill（无任何外部元数据，不应命中 home/.git）
        let plain_dir = home.join(".claude/skills/my-plain-skill");
        fs::create_dir_all(&plain_dir).unwrap();
        fs::write(
            plain_dir.join("SKILL.md"),
            "---\nname: my-plain-skill\ndescription: \"plain\"\n---\n# Plain\n",
        )
        .unwrap();

        // 4. skills_lock 命中目录
        let lock_dir = home.join(".agents/skills/vercel-react-best-practices");
        fs::create_dir_all(&lock_dir).unwrap();
        fs::write(lock_dir.join("SKILL.md"), "---\nname: vercel-react-best-practices\n---\n")
            .unwrap();

        // 5. ClawHub origin.json
        let claw_dir = home.join(".claude/skills/claw-skill");
        fs::create_dir_all(claw_dir.join(".clawhub")).unwrap();
        fs::write(claw_dir.join("SKILL.md"), "---\nname: claw-skill\n---\n").unwrap();
        fs::write(
            claw_dir.join(".clawhub/origin.json"),
            r#"{"repo": "openclaw/awesome-skill", "slug": "claw-skill"}"#,
        )
        .unwrap();

        // 6. Git 仓库目录（SSH remote）
        let git_dir = home.join(".claude/skills/git-skill");
        fs::create_dir_all(git_dir.join(".git")).unwrap();
        fs::write(git_dir.join("SKILL.md"), "---\nname: git-skill\n---\n").unwrap();
        fs::write(
            git_dir.join(".git/config"),
            "[remote \"origin\"]\n\turl = git@github.com:acme/git-skill.git\n",
        )
        .unwrap();

        // 7. 非标隐藏标记（.*-managed / .*.managed）不再触发外部识别
        let marker_only_dir = home.join(".claude/skills/cli-tool-skill");
        fs::create_dir_all(&marker_only_dir).unwrap();
        fs::write(marker_only_dir.join(".cli-tool-managed"), "managed").unwrap();
        fs::write(marker_only_dir.join(".custom.managed"), "managed").unwrap();
        fs::write(
            marker_only_dir.join("SKILL.md"),
            "---\nname: cli-tool-skill\n---\n# CLI\n",
        )
        .unwrap();

        // 7b. 插件目录内含 .git 时，plugin_manifest 优先级高于 git_repo 且严禁自动更新
        let plug_with_git_skill = plug_root.join("skills/plugin-git-demo");
        fs::create_dir_all(plug_with_git_skill.join(".git")).unwrap();
        fs::write(
            plug_with_git_skill.join("SKILL.md"),
            "---\nname: plugin-git-demo\n---\n",
        )
        .unwrap();
        fs::write(
            plug_with_git_skill.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/example/plugin-git-demo.git\n",
        )
        .unwrap();

        // 8. 仅 frontmatter repository
        let fm_dir = home.join(".claude/skills/fm-only-skill");
        fs::create_dir_all(&fm_dir).unwrap();
        fs::write(
            fm_dir.join("SKILL.md"),
            "---\nname: fm-only-skill\nrepository: ssh://git@github.com/acme/fm-only.git\n---\n# FM\n",
        )
        .unwrap();

        // 9. 仅 .sevo-managed.json 不应被识别为 external_marker
        let sevo_only_dir = home.join(".claude/skills/sevo-own");
        fs::create_dir_all(&sevo_only_dir).unwrap();
        fs::write(sevo_only_dir.join("SKILL.md"), "---\nname: sevo-own\n---\n").unwrap();
        fs::write(
            sevo_only_dir.join(MANAGED_MARKER_FILE),
            r#"{"managedBy":"sevo","kind":"workflow"}"#,
        )
        .unwrap();

        // 10. Symlink 指向外部 Git 仓库子目录（向上回溯查 .git）
        let ext_repo = base.join("external-repo");
        let ext_repo_skill = ext_repo.join("skills/linked-skill");
        fs::create_dir_all(ext_repo.join(".git")).unwrap();
        fs::create_dir_all(&ext_repo_skill).unwrap();
        fs::write(
            ext_repo.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/acme/mono-skills.git\n",
        )
        .unwrap();
        fs::write(ext_repo_skill.join("SKILL.md"), "---\nname: linked-skill\n---\n").unwrap();
        #[cfg(unix)]
        {
            let link_path = home.join(".claude/skills/linked-skill");
            std::os::unix::fs::symlink(&ext_repo_skill, &link_path).unwrap();
        }

        let detector = ExternalSkillDetector::load(&home, &data_dir);

        let o_plain = detector.detect("my-plain-skill", &plain_dir);
        assert!(!o_plain.is_external, "plain skill must not inherit home/.git: {:?}", o_plain);

        let o_sevo = detector.detect("sevo-own", &sevo_only_dir);
        assert!(!o_sevo.is_external, ".sevo-managed.json must not match external_marker");

        let o_lock = detector.detect("vercel-react-best-practices", &lock_dir);
        assert!(o_lock.is_external);
        assert_eq!(o_lock.source_kind, "skills_lock");
        assert_eq!(o_lock.source_label, "外部安装");
        assert_eq!(o_lock.repo_url, "https://github.com/vercel-labs/agent-skills");
        assert!(o_lock.can_update);
        assert_eq!(o_lock.update_method, "skills_cli");

        let o_claw = detector.detect("claw-skill", &claw_dir);
        assert!(o_claw.is_external);
        assert_eq!(o_claw.source_kind, "clawhub");
        assert_eq!(o_claw.source_label, "外部安装");
        assert_eq!(o_claw.repo_url, "https://github.com/openclaw/awesome-skill");
        assert!(o_claw.can_update);
        assert_eq!(o_claw.update_method, "clawhub_cli");

        let o_git = detector.detect("git-skill", &git_dir);
        assert!(o_git.is_external);
        assert_eq!(o_git.source_kind, "git_repo");
        assert_eq!(o_git.source_label, "Git 仓库");
        assert_eq!(o_git.repo_url, "https://github.com/acme/git-skill");
        assert!(o_git.can_update);
        assert_eq!(o_git.update_method, "git_ff");

        let o_plug = detector.detect("plugin-demo", &plug_skill);
        assert!(o_plug.is_external);
        assert_eq!(o_plug.source_kind, "plugin_manifest");
        assert_eq!(o_plug.source_label, "插件安装");
        assert_eq!(o_plug.repo_url, "https://github.com/example/demo-plugin");
        assert!(!o_plug.can_update);
        assert!(o_plug.update_method.is_empty());

        let o_plug_git = detector.detect("plugin-git-demo", &plug_with_git_skill);
        assert!(o_plug_git.is_external);
        assert_eq!(o_plug_git.source_kind, "plugin_manifest");
        assert_eq!(o_plug_git.source_label, "插件安装");
        assert!(!o_plug_git.can_update, "plugin_manifest must never allow auto update even with .git");
        assert!(o_plug_git.update_method.is_empty());

        let o_marker = detector.detect("cli-tool-skill", &marker_only_dir);
        assert!(
            !o_marker.is_external,
            ".*-managed / .*.managed hidden files must NOT trigger external detection: {:?}",
            o_marker
        );
        assert!(!o_marker.can_update);
        assert!(o_marker.update_method.is_empty());

        let o_fm = detector.detect("fm-only-skill", &fm_dir);
        assert!(o_fm.is_external);
        assert_eq!(o_fm.source_kind, "frontmatter");
        assert_eq!(o_fm.source_label, "外部安装");
        assert_eq!(o_fm.repo_url, "https://github.com/acme/fm-only");
        assert!(!o_fm.can_update);
        assert!(o_fm.update_method.is_empty());

        #[cfg(unix)]
        {
            let link_path = home.join(".claude/skills/linked-skill");
            let o_link = detector.detect("linked-skill", &link_path);
            assert!(o_link.is_external);
            assert_eq!(o_link.source_kind, "git_repo");
            assert_eq!(o_link.source_label, "Git 仓库");
            assert_eq!(o_link.repo_url, "https://github.com/acme/mono-skills");
            assert!(
                !o_link.can_update,
                "symlink into parent monorepo subdir must NOT allow git_ff auto update"
            );
            assert!(o_link.update_method.is_empty());
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_external_readonly_one_way_sync_never_mutates_source() {
        let data_dir = temp_dir("ext-sync-data");
        let home = temp_dir("ext-sync-home");
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 在 Claude 下准备一个由外部安装的 Skill（含 .agents/.skill-lock.json 登记）
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{"skills":{"agent-browser":{"source":"vercel-labs/agent-browser","sourceType":"github"}}}"#,
        )
        .unwrap();
        let ext_src = home.join(".claude/skills/agent-browser");
        fs::create_dir_all(ext_src.join("scripts")).unwrap();
        let v1_md = "---\nname: agent-browser\ndescription: \"Browser automation CLI\"\n---\n# v1\n";
        fs::write(ext_src.join("SKILL.md"), v1_md).unwrap();
        fs::write(ext_src.join("scripts/open.sh"), "echo v1\n").unwrap();

        // Cursor 预先由外部安装器同步了完全相同内容的无标记副本
        let cursor_preinstalled = home.join(".cursor/skills/agent-browser");
        fs::create_dir_all(cursor_preinstalled.join("scripts")).unwrap();
        fs::write(cursor_preinstalled.join("SKILL.md"), v1_md).unwrap();
        fs::write(cursor_preinstalled.join("scripts/open.sh"), "echo v1\n").unwrap();

        // 1. 盘点应识别为未托管外部安装 Skill 并带官方仓库链接
        let state0 = get_skill_hub_state_with_home(&data_dir, &home, &store).unwrap();
        let grp = state0
            .unmanaged_skills
            .iter()
            .find(|g| g.slug == "agent-browser")
            .expect("agent-browser discovered");
        assert!(grp.origin.is_external);
        assert_eq!(grp.origin.source_kind, "skills_lock");
        assert_eq!(grp.origin.repo_url, "https://github.com/vercel-labs/agent-browser");

        // 2. 开启外部只读单向跨端分发到 Claude + Codex + Antigravity + Cursor
        let state1 = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "agent-browser".to_string(),
                source_dir_path: ext_src.to_string_lossy().to_string(),
                target_agents: vec![
                    "claude".to_string(),
                    "codex".to_string(),
                    "antigravity".to_string(),
                    "cursor".to_string(),
                ],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();

        // 严禁复制到 ~/.sevo/skills 作为可编辑真源
        assert!(!data_dir.join("skills/agent-browser").exists());
        // 严禁向外部原目录写入 .sevo-managed.json 或改写正文
        assert!(!ext_src.join(MANAGED_MARKER_FILE).exists());
        assert_eq!(fs::read_to_string(ext_src.join("SKILL.md")).unwrap(), v1_md);

        // 其他勾选 Harness 获得副本并打 kind=external_mirror 标记
        let ag_dir = home.join(".gemini/config/skills/agent-browser");
        let ag_marker = read_sevo_marker(&ag_dir).expect("antigravity marker");
        assert_eq!(ag_marker.kind, EXTERNAL_MIRROR_KIND);
        assert_eq!(ag_marker.source_path, ext_src.to_string_lossy());
        assert!(ag_dir.join("scripts/open.sh").is_file());

        // Cursor 同内容无标记副本不应被覆写打标，也不应报冲突
        assert!(!cursor_preinstalled.join(MANAGED_MARKER_FILE).exists());

        // workflow_skills 收录该外部 Skill，且不再出现在 unmanaged_skills
        assert!(!state1.unmanaged_skills.iter().any(|g| g.slug == "agent-browser"));
        let wf = state1
            .workflow_skills
            .iter()
            .find(|w| w.slug == "agent-browser")
            .expect("agent-browser in workflow_skills");
        assert!(wf.read_only);
        assert!(!wf.source_missing);
        assert!(!wf.has_drift);
        assert_eq!(wf.origin.repo_url, "https://github.com/vercel-labs/agent-browser");
        assert_eq!(
            wf.target_statuses
                .iter()
                .find(|t| t.agent_id == "claude")
                .map(|t| t.status.as_str()),
            Some("source")
        );
        assert_eq!(
            wf.target_statuses
                .iter()
                .find(|t| t.agent_id == "antigravity")
                .map(|t| t.status.as_str()),
            Some("synced")
        );
        assert_eq!(
            wf.target_statuses
                .iter()
                .find(|t| t.agent_id == "cursor")
                .map(|t| t.status.as_str()),
            Some("synced")
        );

        // 3. 外部原目录升级后，drift 检测能发现镜像落后，重新同步单向推送新版
        let v2_md = "---\nname: agent-browser\ndescription: \"Browser automation CLI v2\"\n---\n# v2\n";
        fs::write(ext_src.join("SKILL.md"), v2_md).unwrap();
        let drifts = compute_skill_drift_issues(&data_dir, &home);
        assert!(drifts.iter().any(|d| d.slug == "agent-browser" && d.issue_kind == "drift"));

        let sync_res = sync_all_skills_multi_agent_with_home(&data_dir, &home, &store, None).unwrap();
        assert_eq!(fs::read_to_string(ag_dir.join("SKILL.md")).unwrap(), v2_md);
        assert!(!ext_src.join(MANAGED_MARKER_FILE).exists());
        assert!(sync_res.workflow_mirrors_written >= 1);

        // 4. 取消勾选 Antigravity 与误取消源 Harness（Claude）：清理 external_mirror，绝不删外部原目录
        let _ = update_workflow_skill_distribution_with_home(
            &data_dir,
            &home,
            &store,
            UpdateSkillDistributionInput {
                slug: "agent-browser".to_string(),
                enabled: true,
                target_agents: vec!["codex".to_string()],
                read_only: None,
                external_source_path: None,
                repo_url: Some("https://github.com/vercel-labs/agent-browser".to_string()),
            },
        )
        .unwrap();
        assert!(!ag_dir.exists(), "unchecked external_mirror should be cleaned");
        assert!(ext_src.join("SKILL.md").is_file(), "external source must NEVER be deleted");
        assert!(!ext_src.join(MANAGED_MARKER_FILE).exists());

        // 5. 停止分发（delete_canonical=true 仅清理 external_mirror，绝不删外部原目录）
        let _ = release_workflow_skill_with_home(&data_dir, &home, &store, "agent-browser", true)
            .unwrap();
        assert!(!home.join(".agents/skills/agent-browser").exists());
        assert!(ext_src.join("SKILL.md").is_file(), "release must NEVER delete external source");

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_legacy_adopted_external_skill_auto_guard_and_migrate_to_readonly() {
        let data_dir = temp_dir("legacy-ext-data");
        let home = temp_dir("legacy-ext-home");
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 模拟历史上用旧逻辑收编了一个在 .agents/.skill-lock.json 中登记的外部 Skill
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{"skills":{"legacy-lock-skill":{"source":"example/legacy-lock-skill","sourceType":"github"}}}"#,
        )
        .unwrap();
        let orig_dir = home.join(".claude/skills/legacy-lock-skill");
        fs::create_dir_all(&orig_dir).unwrap();
        fs::write(
            orig_dir.join("SKILL.md"),
            "---\nname: legacy-lock-skill\ndescription: \"Legacy external skill\"\n---\n# Legacy\n",
        )
        .unwrap();

        // 先按旧收编方式写入 ~/.sevo/skills 和原目录 .sevo-managed.json
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "legacy-lock-skill".to_string(),
                source_dir_path: orig_dir.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                read_only: false,
                repo_url: String::new(),
            },
        )
        .unwrap();
        assert!(orig_dir.join(MANAGED_MARKER_FILE).is_file());

        // 1. 即使 meta.read_only=false，高置信标准外部信号兜底应自动识别为 read_only=true 并拦截改写
        let state0 = get_skill_hub_state_with_home(&data_dir, &home, &store).unwrap();
        let wf0 = state0
            .workflow_skills
            .iter()
            .find(|w| w.slug == "legacy-lock-skill")
            .unwrap();
        assert!(wf0.read_only, "legacy external skill must auto-detect read_only");
        assert_eq!(wf0.origin.source_kind, "skills_lock");
        assert_eq!(wf0.origin.source_label, "外部安装");
        assert!(wf0.origin.can_update);
        assert_eq!(wf0.origin.update_method, "skills_cli");
        assert!(is_external_read_only_skill(&data_dir, &home, "legacy-lock-skill"));

        // 2. 通过 update_workflow_skill_distribution 显式切换为外部只读维护：
        // 应移除原目录的 .sevo-managed.json，并把其他 Harness 副本转为 external_mirror
        let state1 = update_workflow_skill_distribution_with_home(
            &data_dir,
            &home,
            &store,
            UpdateSkillDistributionInput {
                slug: "legacy-lock-skill".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                read_only: Some(true),
                external_source_path: None,
                repo_url: Some("https://github.com/example/legacy-lock-skill".to_string()),
            },
        )
        .unwrap();

        assert!(
            !orig_dir.join(MANAGED_MARKER_FILE).exists(),
            "migrating to external readonly must remove .sevo-managed.json from original dir"
        );
        let ag_marker =
            read_sevo_marker(&home.join(".gemini/config/skills/legacy-lock-skill")).unwrap();
        assert_eq!(ag_marker.kind, EXTERNAL_MIRROR_KIND);

        let wf1 = state1
            .workflow_skills
            .iter()
            .find(|w| w.slug == "legacy-lock-skill")
            .unwrap();
        assert!(wf1.read_only);
        assert_eq!(wf1.external_source_path, orig_dir.to_string_lossy());
        assert_eq!(wf1.origin.repo_url, "https://github.com/example/legacy-lock-skill");

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_external_readonly_blocks_all_mutation_and_ai_paths() {
        let data_dir = temp_dir("ext-guard-data");
        let home = temp_dir("ext-guard-home");
        let repo_dir = temp_dir("ext-guard-repo");
        fs::create_dir_all(repo_dir.join("scripts")).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 1. 创建一个手动标记为外部只读的 Skill（无标准元数据，应返回 manual / 外部维护 / can_update=false）
        let ext_dir = home.join(".claude/skills/ext-cli-kit");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(
            ext_dir.join("SKILL.md"),
            "---\nname: ext-cli-kit\ndescription: \"Build and release desktop app packages\"\n---\n# External\nRun `scripts/missing_script.sh`\n",
        )
        .unwrap();
        let state_after_adopt = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "ext-cli-kit".to_string(),
                source_dir_path: ext_dir.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                read_only: true,
                repo_url: "https://github.com/acme/ext-cli-kit".to_string(),
            },
        )
        .unwrap();
        let manual_wf = state_after_adopt
            .workflow_skills
            .iter()
            .find(|w| w.slug == "ext-cli-kit")
            .unwrap();
        assert_eq!(manual_wf.origin.source_kind, "manual");
        assert_eq!(manual_wf.origin.source_label, "外部维护");
        assert!(!manual_wf.origin.can_update);
        assert!(manual_wf.origin.update_method.is_empty());

        // 2. 创建一个自有工作流 Skill
        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "own-workflow".to_string(),
                name: "own-workflow".to_string(),
                description: "Build and release desktop app packages".to_string(),
                content: "---\nname: own-workflow\ndescription: \"Build and release desktop app packages\"\n---\n# Own\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string()],
            },
        )
        .unwrap();

        // A. save_workflow_skill_with_home 硬拦截
        let save_err = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "ext-cli-kit".to_string(),
                name: "ext-cli-kit".to_string(),
                description: "hack".to_string(),
                content: "# hacked\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string()],
            },
        )
        .unwrap_err();
        assert!(save_err.contains("外部安装维护"), "unexpected err: {save_err}");

        // B. apply_approved_skill_proposal_with_home 硬拦截
        let prop_err = apply_approved_skill_proposal_with_home(
            &data_dir,
            &home,
            &store,
            "ext-cli-kit",
            "ext-cli-kit",
            "hack",
            "# hacked\n",
        )
        .unwrap_err();
        assert!(prop_err.contains("外部安装维护"), "unexpected err: {prop_err}");

        // C. self_heal_rsi_skill 硬拦截（不调用模型即拦截）
        let heal_err = crate::curator::self_heal_rsi_skill(
            data_dir.clone(),
            "ext-cli-kit",
            "stale_anchor",
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(heal_err.contains("外部安装维护"), "unexpected err: {heal_err}");

        // D. 初筛可编辑索引排除外部 Skill，但全量摘要保留并显式标注只读禁止 skill_upgrade
        let editable = list_editable_skill_summaries(&data_dir, &home);
        assert!(editable.iter().any(|(s, _, _)| s == "own-workflow"));
        assert!(!editable.iter().any(|(s, _, _)| s == "ext-cli-kit"));

        let digest = crate::curator::collect_managed_skills_digest_with_home(
            &data_dir,
            &home,
            2000,
        );
        assert!(digest.contains("ext-cli-kit"));
        assert!(digest.contains("严禁生成 skill_upgrade 改写"));

        // E. RSI 体检对外部 Skill 跳过 stale_anchor / post_use_correction / overlap，仅保留 drift
        let clue = Clue {
            id: "clue-ext-1".to_string(),
            source: "claude".to_string(),
            canonical_thread_id: Some("s1".to_string()),
            project_path: None,
            project: "Sevo".to_string(),
            signal_kind: "correction".to_string(),
            title: "ext-cli-kit 运行报错修复".to_string(),
            summary: "调用 ext-cli-kit 时参数报错".to_string(),
            anchors: vec![],
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: "2026-12-09 10:00:00".to_string(),
            occurred_at: "2026-12-09 10:00:00".to_string(),
            triage_status: "keep".to_string(),
            triage_priority: 5,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: "ext-cli-kit".to_string(),
        };
        // 人为制造镜像漂移
        fs::write(
            home.join(".gemini/config/skills/ext-cli-kit/SKILL.md"),
            "---\nname: ext-cli-kit\n---\n# stale mirror\n",
        )
        .unwrap();

        let issues = compute_skill_rsi_issues(
            &data_dir,
            &home,
            &store,
            &[repo_dir.to_string_lossy().to_string()],
            &[clue],
        );
        let ext_issues: Vec<&RsiSkillIssueItem> =
            issues.iter().filter(|i| i.slug == "ext-cli-kit").collect();
        assert!(
            ext_issues.iter().any(|i| i.issue_kind == "drift"),
            "external skill should still report mirror drift: {:?}",
            ext_issues
        );
        assert!(
            !ext_issues.iter().any(|i| i.issue_kind != "drift"),
            "external skill must NEVER report stale_anchor/post_use_correction/overlap: {:?}",
            ext_issues
        );

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&repo_dir);
    }

    fn run_git_checked(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap_or_else(|e| panic!("failed to run git {:?}: {e}", args));
        assert!(
            out.status.success(),
            "git {:?} failed in {}:\nstdout: {}\nstderr: {}",
            args,
            cwd.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_git_author_repo(bare_dir: &Path, work_dir: &Path, init_files: &[(&str, &str)]) {
        fs::create_dir_all(bare_dir).unwrap();
        fs::create_dir_all(work_dir).unwrap();
        run_git_checked(bare_dir, &["init", "--bare"]);
        run_git_checked(work_dir, &["init"]);
        run_git_checked(work_dir, &["config", "user.email", "test@sevo.local"]);
        run_git_checked(work_dir, &["config", "user.name", "Sevo Test"]);
        run_git_checked(
            work_dir,
            &["remote", "add", "origin", &bare_dir.to_string_lossy()],
        );
        for (rel, body) in init_files {
            let p = work_dir.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&p, body).unwrap();
        }
        run_git_checked(work_dir, &["add", "."]);
        run_git_checked(work_dir, &["commit", "-m", "init v1"]);
        run_git_checked(work_dir, &["branch", "-M", "main"]);
        run_git_checked(work_dir, &["push", "-u", "origin", "main"]);
        run_git_checked(bare_dir, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    }

    #[test]
    fn test_update_external_git_repo_e2e_ff_pull_and_auto_mirror_sync() {
        let base = temp_dir("ext-git-e2e");
        let data_dir = base.join("data");
        let home = base.join("home");
        let bare_remote = base.join("remote.git");
        let author_repo = base.join("author");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();

        let v1_md = "---\nname: git-e2e-skill\ndescription: \"Git E2E v1\"\n---\n# v1\n";
        init_git_author_repo(
            &bare_remote,
            &author_repo,
            &[("SKILL.md", v1_md), ("scripts/run.sh", "echo v1\n")],
        );

        let cloned_skill = home.join(".claude/skills/git-e2e-skill");
        run_git_checked(
            &base,
            &[
                "clone",
                &bare_remote.to_string_lossy(),
                &cloned_skill.to_string_lossy(),
            ],
        );

        let store =
            SevoStore::open_with_home(data_dir.clone(), home.clone()).unwrap();

        // 1. 接入为外部只读分发到 Claude + Antigravity + Codex
        let adopt_state = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "git-e2e-skill".to_string(),
                source_dir_path: cloned_skill.to_string_lossy().to_string(),
                target_agents: vec![
                    "claude".to_string(),
                    "antigravity".to_string(),
                    "codex".to_string(),
                ],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();
        let wf0 = adopt_state
            .workflow_skills
            .iter()
            .find(|w| w.slug == "git-e2e-skill")
            .unwrap();
        assert!(wf0.read_only);
        assert!(wf0.origin.can_update);
        assert_eq!(wf0.origin.update_method, "git_ff");

        // 2. 远端推送 v2 新提交
        let v2_md = "---\nname: git-e2e-skill\ndescription: \"Git E2E v2\"\n---\n# v2 updated\n";
        fs::write(author_repo.join("SKILL.md"), v2_md).unwrap();
        fs::write(author_repo.join("scripts/run.sh"), "echo v2\n").unwrap();
        run_git_checked(&author_repo, &["add", "."]);
        run_git_checked(&author_repo, &["commit", "-m", "release v2"]);
        run_git_checked(&author_repo, &["push", "origin", "main"]);

        // 3. 一键更新：拉取 v2 + 自动重推 Antigravity & Codex external_mirror，绝不给源目录打标
        let res1 = update_external_workflow_skill_with_home(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "git-e2e-skill".to_string(),
                source_dir_path: String::new(),
            },
        )
        .unwrap();
        assert!(res1.updated, "expected updated=true on first pull: {:?}", res1);
        assert_eq!(res1.update_method, "git_ff");
        assert_eq!(res1.synced_targets, 2);
        assert!(res1.message.contains("已更新「git-e2e-skill」"));
        assert!(res1.message.contains("2 个 Harness"));

        assert_eq!(fs::read_to_string(cloned_skill.join("SKILL.md")).unwrap(), v2_md);
        assert!(!cloned_skill.join(MANAGED_MARKER_FILE).exists());

        let ag_dir = home.join(".gemini/config/skills/git-e2e-skill");
        let codex_dir = home.join(".agents/skills/git-e2e-skill");
        assert_eq!(fs::read_to_string(ag_dir.join("SKILL.md")).unwrap(), v2_md);
        assert_eq!(fs::read_to_string(codex_dir.join("SKILL.md")).unwrap(), v2_md);
        assert_eq!(read_sevo_marker(&ag_dir).unwrap().kind, EXTERNAL_MIRROR_KIND);
        assert_eq!(read_sevo_marker(&codex_dir).unwrap().kind, EXTERNAL_MIRROR_KIND);

        // 4. 二次调用应返回 updated=false 且提示已是最新版本
        let res2 = update_external_workflow_skill_with_home(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "git-e2e-skill".to_string(),
                source_dir_path: String::new(),
            },
        )
        .unwrap();
        assert!(!res2.updated, "second pull with no new commits must return updated=false");
        assert_eq!(res2.synced_targets, 0, "second pull with already aligned mirrors must skip redundant rewrites");
        assert_eq!(res2.message, "「git-e2e-skill」已是最新版本");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_update_external_git_repo_rejects_dirty_worktree_without_overwriting() {
        let base = temp_dir("ext-git-dirty");
        let data_dir = base.join("data");
        let home = base.join("home");
        let bare_remote = base.join("remote.git");
        let author_repo = base.join("author");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();

        let v1_md = "---\nname: dirty-git-skill\ndescription: \"v1\"\n---\n# v1\n";
        init_git_author_repo(&bare_remote, &author_repo, &[("SKILL.md", v1_md)]);

        let cloned_skill = home.join(".claude/skills/dirty-git-skill");
        run_git_checked(
            &base,
            &[
                "clone",
                &bare_remote.to_string_lossy(),
                &cloned_skill.to_string_lossy(),
            ],
        );

        let store = SevoStore::open_with_home(data_dir.clone(), home.clone()).unwrap();
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "dirty-git-skill".to_string(),
                source_dir_path: cloned_skill.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string()],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();

        // 远端推 v2
        fs::write(
            author_repo.join("SKILL.md"),
            "---\nname: dirty-git-skill\ndescription: \"v2\"\n---\n# v2\n",
        )
        .unwrap();
        run_git_checked(&author_repo, &["add", "."]);
        run_git_checked(&author_repo, &["commit", "-m", "v2"]);
        run_git_checked(&author_repo, &["push", "origin", "main"]);

        // 本地制造未提交改动
        let local_dirty = "---\nname: dirty-git-skill\ndescription: \"local wip\"\n---\n# local edit\n";
        fs::write(cloned_skill.join("SKILL.md"), local_dirty).unwrap();

        let err = update_external_workflow_skill_with_home(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "dirty-git-skill".to_string(),
                source_dir_path: String::new(),
            },
        )
        .unwrap_err();
        assert!(
            err.contains("未提交改动"),
            "dirty git repo must be rejected with clear error, got: {err}"
        );
        assert_eq!(
            fs::read_to_string(cloned_skill.join("SKILL.md")).unwrap(),
            local_dirty,
            "local uncommitted edits must NEVER be overwritten"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn test_update_external_rejects_symlink_into_parent_git_repo() {
        let base = temp_dir("ext-git-symlink-parent");
        let data_dir = base.join("data");
        let home = base.join("home");
        let bare_remote = base.join("mono-remote.git");
        let author_repo = base.join("mono-author");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();

        let v1_md = "---\nname: sub-skill\ndescription: \"Monorepo subdir skill\"\n---\n# v1\n";
        init_git_author_repo(
            &bare_remote,
            &author_repo,
            &[("skills/sub-skill/SKILL.md", v1_md)],
        );

        let monorepo_clone = base.join("my-monorepo");
        run_git_checked(
            &base,
            &[
                "clone",
                &bare_remote.to_string_lossy(),
                &monorepo_clone.to_string_lossy(),
            ],
        );
        let head_before = run_git_checked(&monorepo_clone, &["rev-parse", "HEAD"]);

        let link_path = home.join(".claude/skills/sub-skill");
        std::os::unix::fs::symlink(monorepo_clone.join("skills/sub-skill"), &link_path).unwrap();

        // 远端再推一个提交，验证绝不会拉动父仓库
        fs::write(
            author_repo.join("skills/sub-skill/SKILL.md"),
            "---\nname: sub-skill\ndescription: \"v2\"\n---\n# v2\n",
        )
        .unwrap();
        run_git_checked(&author_repo, &["add", "."]);
        run_git_checked(&author_repo, &["commit", "-m", "v2"]);
        run_git_checked(&author_repo, &["push", "origin", "main"]);

        // 1. 识别为 git_repo 但 can_update=false
        let detector = ExternalSkillDetector::load(&home, &data_dir);
        let orig = detector.detect("sub-skill", &link_path);
        assert!(orig.is_external);
        assert_eq!(orig.source_kind, "git_repo");
        assert!(!orig.can_update);
        assert!(orig.update_method.is_empty());

        // 2. 未托管状态调用更新接口应被拒绝
        let err_unmanaged = update_external_workflow_skill_with_home(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "sub-skill".to_string(),
                source_dir_path: link_path.to_string_lossy().to_string(),
            },
        )
        .unwrap_err();
        assert!(
            err_unmanaged.contains("不支持一键更新"),
            "unexpected unmanaged symlink err: {err_unmanaged}"
        );

        // 3. 接入只读分发后调用更新接口同样被拒绝
        let store = SevoStore::open_with_home(data_dir.clone(), home.clone()).unwrap();
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "sub-skill".to_string(),
                source_dir_path: link_path.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string()],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();
        let err_managed = update_external_workflow_skill_with_home(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "sub-skill".to_string(),
                source_dir_path: String::new(),
            },
        )
        .unwrap_err();
        assert!(
            err_managed.contains("不支持一键更新"),
            "unexpected managed symlink err: {err_managed}"
        );

        // 4. 父仓库 HEAD 未被改动
        let head_after = run_git_checked(&monorepo_clone, &["rev-parse", "HEAD"]);
        assert_eq!(head_before, head_after);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_update_external_missing_cli_returns_friendly_chinese_errors_and_guards() {
        let base = temp_dir("ext-missing-cli");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".agents")).unwrap();

        // 1. skills_lock 来源，skills 与 npx 均不存在
        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{"skills":{"lock-demo":{"source":"vercel-labs/agent-skills","sourceType":"github"}}}"#,
        )
        .unwrap();
        let lock_dir = home.join(".agents/skills/lock-demo");
        fs::create_dir_all(&lock_dir).unwrap();
        fs::write(lock_dir.join("SKILL.md"), "---\nname: lock-demo\n---\n# v1\n").unwrap();

        let missing_bins = ExternalUpdateBins {
            git: "__sevo_missing_git_bin__",
            skills: "__sevo_missing_skills_bin__",
            npx: "__sevo_missing_npx_bin__",
            openclaw: "__sevo_missing_openclaw_bin__",
        };
        let err_skills = update_external_workflow_skill_with_home_and_bins(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "lock-demo".to_string(),
                source_dir_path: lock_dir.to_string_lossy().to_string(),
            },
            missing_bins,
        )
        .unwrap_err();
        assert_eq!(
            err_skills,
            "未检测到 skills 或 npx 命令，请先安装 Node.js 后重试"
        );

        // 2. clawhub 来源，openclaw 不存在
        let claw_dir = home.join(".claude/skills/claw-demo");
        fs::create_dir_all(claw_dir.join(".clawhub")).unwrap();
        fs::write(claw_dir.join("SKILL.md"), "---\nname: claw-demo\n---\n# v1\n").unwrap();
        fs::write(
            claw_dir.join(".clawhub/origin.json"),
            r#"{"slug":"openclaw/claw-demo","repo":"openclaw/skills"}"#,
        )
        .unwrap();
        let err_claw = update_external_workflow_skill_with_home_and_bins(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "claw-demo".to_string(),
                source_dir_path: claw_dir.to_string_lossy().to_string(),
            },
            missing_bins,
        )
        .unwrap_err();
        assert_eq!(
            err_claw,
            "未检测到 openclaw 命令，请先安装 OpenClaw CLI 后重试"
        );

        // 3. 未托管路径注入拒绝（指向不在盘点列表中的目录）
        let fake_dir = base.join("outside/lock-demo");
        fs::create_dir_all(&fake_dir).unwrap();
        fs::write(fake_dir.join("SKILL.md"), "---\nname: lock-demo\n---\n").unwrap();
        let err_inject = update_external_workflow_skill_with_home_and_bins(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "lock-demo".to_string(),
                source_dir_path: fake_dir.to_string_lossy().to_string(),
            },
            missing_bins,
        )
        .unwrap_err();
        assert!(
            err_inject.contains("不在本机已发现列表中"),
            "unexpected path injection err: {err_inject}"
        );

        // 4. Sevo 自有托管 Skill 拒绝外部更新
        let store = SevoStore::open_with_home(data_dir.clone(), home.clone()).unwrap();
        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "my-own-skill".to_string(),
                name: "my-own-skill".to_string(),
                description: "own".to_string(),
                content: "---\nname: my-own-skill\n---\n# own\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string()],
            },
        )
        .unwrap();
        let err_own = update_external_workflow_skill_with_home_and_bins(
            &data_dir,
            &home,
            UpdateExternalSkillInput {
                slug: "my-own-skill".to_string(),
                source_dir_path: String::new(),
            },
            missing_bins,
        )
        .unwrap_err();
        assert!(
            err_own.contains("由 Sevo 托管维护"),
            "unexpected own skill err: {err_own}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_own_workflow_skill_with_mirrors_and_trash_backup() {
        let base = temp_dir("del-own-full");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "release-check".to_string(),
                name: "release-check".to_string(),
                description: "Release checklist".to_string(),
                content: "---\nname: release-check\ndescription: \"Release checklist\"\n---\n# Check\n"
                    .to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string(), "codex".to_string()],
            },
        )
        .unwrap();

        // 附加脚本文件到真源并同步，同时在 cursor 放一个无托管标记的同名无关目录
        let cdir = canonical_root(&data_dir).join("release-check");
        fs::create_dir_all(cdir.join("scripts")).unwrap();
        fs::write(cdir.join("scripts/check.sh"), "#!/bin/sh\necho ok\n").unwrap();
        let _ = sync_all_skills_multi_agent_with_home(&data_dir, &home, &store, None).unwrap();

        let claude_mirror = home.join(".claude/skills/release-check");
        let codex_mirror = home.join(".agents/skills/release-check");
        let unmanaged_cursor = home.join(".cursor/skills/release-check");
        fs::create_dir_all(&unmanaged_cursor).unwrap();
        fs::write(
            unmanaged_cursor.join("SKILL.md"),
            "---\nname: release-check\n---\n# Unmanaged local copy\n",
        )
        .unwrap();
        assert!(claude_mirror.join("SKILL.md").is_file());
        assert!(codex_mirror.join("SKILL.md").is_file());

        let res = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "release-check".to_string(),
                delete_target_mirrors: true,
                delete_external_source: false,
            },
        )
        .unwrap();

        assert_eq!(res.slug, "release-check");
        assert_eq!(res.deleted_count, 3);
        assert_eq!(res.removed_symlinks_count, 0);
        assert!(!cdir.exists(), "真源目录应已被移除");
        assert!(!claude_mirror.exists(), "Claude 托管镜像应已被移除");
        assert!(!codex_mirror.exists(), "Codex 托管镜像应已被移除");
        assert!(
            unmanaged_cursor.join("SKILL.md").is_file(),
            "未带托管标记的无关目录必须保持完好"
        );
        assert!(
            !res.state
                .workflow_skills
                .iter()
                .any(|w| w.slug == "release-check")
        );

        // 校验删前归档目录与 manifest.json，以及 is_allowed_skill_reveal_path 放行
        let backup_path = PathBuf::from(&res.backup_dir);
        assert!(backup_path.is_dir());
        assert!(backup_path.starts_with(data_dir.join("trash").join("skills")));
        assert!(is_allowed_skill_reveal_path(
            &data_dir,
            &home,
            &fs::canonicalize(&backup_path).unwrap()
        ));

        let manifest_raw = fs::read_to_string(backup_path.join("manifest.json")).unwrap();
        let manifest: SkillDeleteManifest = serde_json::from_str(&manifest_raw).unwrap();
        assert_eq!(manifest.slug, "release-check");
        assert_eq!(manifest.items.len(), 3);
        for item in &manifest.items {
            assert!(!item.is_symlink);
            assert!(!item.archived_subdir.is_empty());
            assert!(backup_path.join(&item.archived_subdir).join("SKILL.md").is_file());
        }
        assert!(
            manifest.items.iter().any(|item| {
                backup_path
                    .join(&item.archived_subdir)
                    .join("scripts/check.sh")
                    .is_file()
            }),
            "归档目录应保留完整附属脚本"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_own_workflow_skill_keep_mirrors_strips_markers() {
        let base = temp_dir("del-own-keep-mirrors");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "keep-mirrors".to_string(),
                name: "keep-mirrors".to_string(),
                description: "Keep mirrors".to_string(),
                content: "---\nname: keep-mirrors\n---\n# Body\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string(), "codex".to_string()],
            },
        )
        .unwrap();

        let cdir = canonical_root(&data_dir).join("keep-mirrors");
        let claude_mirror = home.join(".claude/skills/keep-mirrors");
        let codex_mirror = home.join(".agents/skills/keep-mirrors");
        assert!(claude_mirror.join(MANAGED_MARKER_FILE).is_file());
        assert!(codex_mirror.join(MANAGED_MARKER_FILE).is_file());

        let res = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "keep-mirrors".to_string(),
                delete_target_mirrors: false,
                delete_external_source: false,
            },
        )
        .unwrap();

        assert_eq!(res.deleted_count, 1);
        assert!(!cdir.exists(), "真源目录应已被删除");
        assert!(claude_mirror.join("SKILL.md").is_file(), "Claude 原文件应保留");
        assert!(codex_mirror.join("SKILL.md").is_file(), "Codex 原文件应保留");
        assert!(
            !claude_mirror.join(MANAGED_MARKER_FILE).exists(),
            "Claude 托管标记应被移除"
        );
        assert!(
            !codex_mirror.join(MANAGED_MARKER_FILE).exists(),
            "Codex 托管标记应被移除"
        );
        assert!(Path::new(&res.backup_dir).join("manifest.json").is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_external_readonly_skill_protects_source_and_allows_explicit_whitelisted() {
        let base = temp_dir("del-ext-ro");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        let ext_src = home.join(".claude/skills/ext-browser");
        fs::create_dir_all(&ext_src).unwrap();
        fs::write(
            ext_src.join("SKILL.md"),
            "---\nname: ext-browser\ndescription: \"External browser\"\n---\n# Ext\n",
        )
        .unwrap();

        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "ext-browser".to_string(),
                source_dir_path: ext_src.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "codex".to_string()],
                read_only: true,
                repo_url: "https://github.com/vercel-labs/agent-browser".to_string(),
            },
        )
        .unwrap();

        let codex_mirror = home.join(".agents/skills/ext-browser");
        assert!(codex_mirror.join("SKILL.md").is_file());
        assert_eq!(
            read_sevo_marker(&codex_mirror).unwrap().kind,
            EXTERNAL_MIRROR_KIND
        );

        // 1. 默认 delete_external_source = false：仅清理分发镜像，外部源目录完好无损
        let res_keep_src = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "ext-browser".to_string(),
                delete_target_mirrors: true,
                delete_external_source: false,
            },
        )
        .unwrap();
        assert_eq!(res_keep_src.deleted_count, 1);
        assert!(!codex_mirror.exists(), "分发镜像应被移除");
        assert!(ext_src.join("SKILL.md").is_file(), "默认保护下外部源目录不得删除");
        assert!(
            !res_keep_src
                .state
                .workflow_skills
                .iter()
                .any(|w| w.slug == "ext-browser")
        );

        // 2. 重新登记后显式 delete_external_source = true（位于白名单 Harness 目录内）
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "ext-browser".to_string(),
                source_dir_path: ext_src.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "codex".to_string()],
                read_only: true,
                repo_url: "https://github.com/vercel-labs/agent-browser".to_string(),
            },
        )
        .unwrap();
        assert!(codex_mirror.join("SKILL.md").is_file());

        let res_del_src = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "ext-browser".to_string(),
                delete_target_mirrors: true,
                delete_external_source: true,
            },
        )
        .unwrap();
        assert_eq!(res_del_src.deleted_count, 2);
        assert!(!codex_mirror.exists());
        assert!(!ext_src.exists(), "显式勾选且在白名单内时外部源目录应被归档删除");
        assert!(Path::new(&res_del_src.backup_dir).join("manifest.json").is_file());

        // 3. 外部源目录位于项目代码仓库（非白名单目录），显式删源目录必须被拒绝
        let repo_ext = base.join("my-project/skills/outside-ext");
        fs::create_dir_all(&repo_ext).unwrap();
        fs::write(repo_ext.join("SKILL.md"), "---\nname: outside-ext\n---\n# Outside\n").unwrap();
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "outside-ext".to_string(),
                source_dir_path: repo_ext.to_string_lossy().to_string(),
                target_agents: vec!["codex".to_string()],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();
        let err_outside = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "outside-ext".to_string(),
                delete_target_mirrors: true,
                delete_external_source: true,
            },
        )
        .unwrap_err();
        assert!(
            err_outside.contains("白名单") || err_outside.contains("已知 Harness Skills 目录之外"),
            "unexpected outside err: {err_outside}"
        );
        assert!(repo_ext.join("SKILL.md").is_file(), "被拒绝后项目目录必须完好无损");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_unmanaged_skill_locations_partial_copy_clears_drift() {
        let base = temp_dir("del-unm-partial");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        let claude_copy = home.join(".claude/skills/deploy-app");
        let cursor_drift = home.join(".cursor/skills/deploy-app");
        fs::create_dir_all(&claude_copy).unwrap();
        fs::create_dir_all(&cursor_drift).unwrap();
        fs::write(
            claude_copy.join("SKILL.md"),
            "---\nname: deploy-app\ndescription: \"v2\"\n---\n# New version\n",
        )
        .unwrap();
        fs::write(
            cursor_drift.join("SKILL.md"),
            "---\nname: deploy-app\ndescription: \"v1\"\n---\n# Old drifted version\n",
        )
        .unwrap();

        let before = get_skill_hub_state_with_home(&data_dir, &home, &store).unwrap();
        let grp_before = before
            .unmanaged_skills
            .iter()
            .find(|g| g.slug == "deploy-app")
            .unwrap();
        assert!(grp_before.has_duplicate);
        assert!(grp_before.has_drift);
        assert_eq!(grp_before.locations.len(), 2);

        let res = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "deploy-app".to_string(),
                dir_paths: vec![cursor_drift.to_string_lossy().to_string()],
            },
        )
        .unwrap();

        assert_eq!(res.deleted_count, 1);
        assert_eq!(res.removed_symlinks_count, 0);
        assert!(!cursor_drift.exists(), "被勾选的漂移副本应已删除");
        assert!(claude_copy.join("SKILL.md").is_file(), "未勾选副本应完好保留");

        let grp_after = res
            .state
            .unmanaged_skills
            .iter()
            .find(|g| g.slug == "deploy-app")
            .unwrap();
        assert_eq!(grp_after.locations.len(), 1);
        assert!(!grp_after.has_duplicate);
        assert!(!grp_after.has_drift, "删掉漂移副本后 has_drift 应自动消失");

        let backup_path = PathBuf::from(&res.backup_dir);
        let manifest_raw = fs::read_to_string(backup_path.join("manifest.json")).unwrap();
        let manifest: SkillDeleteManifest = serde_json::from_str(&manifest_raw).unwrap();
        assert_eq!(manifest.items.len(), 1);
        let archived_md = fs::read_to_string(
            backup_path
                .join(&manifest.items[0].archived_subdir)
                .join("SKILL.md"),
        )
        .unwrap();
        assert!(archived_md.contains("Old drifted version"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_unmanaged_symlink_protects_target_and_orders_before_real() {
        let base = temp_dir("del-unm-symlink");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();
        fs::create_dir_all(home.join(".cursor/skills")).unwrap();
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 1. 指向外部代码仓库子目录的软链
        let repo_subdir = base.join("my-repo/skills/repo-skill");
        fs::create_dir_all(&repo_subdir).unwrap();
        fs::write(
            repo_subdir.join("SKILL.md"),
            "---\nname: repo-skill\ndescription: \"Repo linked skill\"\n---\n# Keep me\n",
        )
        .unwrap();
        fs::write(repo_subdir.join("README.md"), "precious repo file\n").unwrap();

        let claude_link = home.join(".claude/skills/repo-skill");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&repo_subdir, &claude_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&repo_subdir, &claude_link).unwrap();

        let state = get_skill_hub_state_with_home(&data_dir, &home, &store).unwrap();
        let grp = state
            .unmanaged_skills
            .iter()
            .find(|g| g.slug == "repo-skill")
            .unwrap();
        assert!(grp.locations[0].is_symlink, "盘点结果应识别 is_symlink = true");

        let res = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "repo-skill".to_string(),
                dir_paths: vec![claude_link.to_string_lossy().to_string()],
            },
        )
        .unwrap();

        assert_eq!(res.deleted_count, 1);
        assert_eq!(res.removed_symlinks_count, 1);
        assert!(!path_exists_no_follow(&claude_link), "软链本身应被移除");
        assert!(repo_subdir.join("SKILL.md").is_file(), "源仓库目录必须完好无损");
        assert_eq!(
            fs::read_to_string(repo_subdir.join("README.md")).unwrap(),
            "precious repo file\n"
        );
        let manifest_raw = fs::read_to_string(Path::new(&res.backup_dir).join("manifest.json")).unwrap();
        let manifest: SkillDeleteManifest = serde_json::from_str(&manifest_raw).unwrap();
        assert_eq!(manifest.items.len(), 1);
        assert!(manifest.items[0].is_symlink);
        assert!(manifest.items[0].archived_subdir.is_empty());

        // 2. 同时勾选软链与真实目标（故意把真实目录放前面传入），验证软链优先删除顺序
        let agents_real = home.join(".agents/skills/shared-linked");
        fs::create_dir_all(&agents_real).unwrap();
        fs::write(
            agents_real.join("SKILL.md"),
            "---\nname: shared-linked\n---\n# Shared\n",
        )
        .unwrap();
        let cursor_link = home.join(".cursor/skills/shared-linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&agents_real, &cursor_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&agents_real, &cursor_link).unwrap();

        let res_both = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "shared-linked".to_string(),
                dir_paths: vec![
                    agents_real.to_string_lossy().to_string(),
                    cursor_link.to_string_lossy().to_string(),
                ],
            },
        )
        .unwrap();
        assert_eq!(res_both.deleted_count, 2);
        assert_eq!(res_both.removed_symlinks_count, 1);
        assert!(!path_exists_no_follow(&cursor_link));
        assert!(!agents_real.exists());
        assert_eq!(res_both.deleted_paths[0], cursor_link.to_string_lossy());
        assert_eq!(res_both.deleted_paths[1], agents_real.to_string_lossy());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_delete_safety_guards_reject_non_whitelisted_traversal_and_plugin_manifest() {
        let base = temp_dir("del-guards");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // 1. 非白名单目录 ~/Documents/foo
        let docs_foo = home.join("Documents/foo");
        fs::create_dir_all(&docs_foo).unwrap();
        fs::write(docs_foo.join("SKILL.md"), "---\nname: foo\n---\n# Doc\n").unwrap();
        let err_non_wl = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "foo".to_string(),
                dir_paths: vec![docs_foo.to_string_lossy().to_string()],
            },
        )
        .unwrap_err();
        assert!(err_non_wl.contains("白名单"), "unexpected err: {err_non_wl}");
        assert!(docs_foo.join("SKILL.md").is_file());

        // 2. 带 `..` 路径穿越
        let traversal = home.join(".claude/skills/../Documents/foo");
        let err_trav = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "foo".to_string(),
                dir_paths: vec![traversal.to_string_lossy().to_string()],
            },
        )
        .unwrap_err();
        assert!(err_trav.contains("白名单"), "unexpected traversal err: {err_trav}");
        assert!(docs_foo.join("SKILL.md").is_file());

        // 3. slug 与目录名不匹配
        let other_dir = home.join(".claude/skills/other-skill");
        fs::create_dir_all(&other_dir).unwrap();
        fs::write(other_dir.join("SKILL.md"), "---\nname: other-skill\n---\n").unwrap();
        let err_mismatch = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "foo".to_string(),
                dir_paths: vec![other_dir.to_string_lossy().to_string()],
            },
        )
        .unwrap_err();
        assert!(err_mismatch.contains("白名单"), "unexpected mismatch err: {err_mismatch}");
        assert!(other_dir.join("SKILL.md").is_file());

        // 4. plugin_manifest 插件内置 Skill 禁止删除（未托管与托管外部删源双拦截）
        let plugin_skill = home.join(".claude/skills/builtin-plugin-skill");
        fs::create_dir_all(plugin_skill.join(".claude-plugin")).unwrap();
        fs::write(
            plugin_skill.join("SKILL.md"),
            "---\nname: builtin-plugin-skill\n---\n# Plugin\n",
        )
        .unwrap();
        fs::write(
            plugin_skill.join(".claude-plugin/plugin.json"),
            r#"{"name":"demo-plugin","repository":"https://github.com/acme/demo-plugin"}"#,
        )
        .unwrap();

        let err_plugin_unm = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "builtin-plugin-skill".to_string(),
                dir_paths: vec![plugin_skill.to_string_lossy().to_string()],
            },
        )
        .unwrap_err();
        assert_eq!(
            err_plugin_unm,
            "插件内置 Skill 不支持直接删除，请在对应插件中卸载"
        );
        assert!(plugin_skill.join("SKILL.md").is_file());

        // 托管为外部只读后再尝试 delete_external_source = true 也必须拦截
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "builtin-plugin-skill".to_string(),
                source_dir_path: plugin_skill.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "codex".to_string()],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();
        let err_plugin_wf = delete_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            DeleteWorkflowSkillInput {
                slug: "builtin-plugin-skill".to_string(),
                delete_target_mirrors: true,
                delete_external_source: true,
            },
        )
        .unwrap_err();
        assert_eq!(
            err_plugin_wf,
            "插件内置 Skill 不支持直接删除，请在对应插件中卸载"
        );
        assert!(plugin_skill.join("SKILL.md").is_file());

        // 5. 仅含普通 package.json 的脚本类 Skill 不应被误判为插件拦截，应允许正常备份删除
        let pkg_skill = home.join(".claude/skills/node-script-skill");
        fs::create_dir_all(&pkg_skill).unwrap();
        fs::write(
            pkg_skill.join("SKILL.md"),
            "---\nname: node-script-skill\n---\n# Script Skill\n",
        )
        .unwrap();
        fs::write(
            pkg_skill.join("package.json"),
            r#"{"name":"node-script-skill","private":true}"#,
        )
        .unwrap();
        let pkg_res = delete_unmanaged_skill_locations_with_home(
            &data_dir,
            &home,
            &store,
            DeleteUnmanagedSkillInput {
                slug: "node-script-skill".to_string(),
                dir_paths: vec![pkg_skill.to_string_lossy().to_string()],
            },
        )
        .expect("普通带 package.json 的 Skill 应允许正常删除");
        assert_eq!(pkg_res.deleted_count, 1);
        assert!(!pkg_skill.exists());
        assert!(PathBuf::from(&pkg_res.backup_dir).join("manifest.json").is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_collection_derivation_four_levels_zero_special_cases() {
        let base = temp_dir("collection-four-levels");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();
        fs::create_dir_all(home.join(".claude/plugins")).unwrap();

        // Level 1: well-known（完整子路径 URL + 仅域名 + 非默认端口）与 GitHub/GitLab 带子路径仓级归一化
        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{
  "skills": {
    "wk-alpha": {
      "source": "open.feishu.cn",
      "sourceType": "well-known",
      "sourceUrl": "https://open.feishu.cn/.well-known/skills/wk-alpha/SKILL.md"
    },
    "wk-beta": {
      "source": "open.feishu.cn",
      "sourceType": "well-known"
    },
    "wk-port": {
      "sourceUrl": "http://skills.internal:8080/.well-known/skills/wk-port/SKILL.md"
    },
    "gh-one": {
      "sourceType": "github",
      "sourceUrl": "https://github.com/vercel-labs/agent-skills/tree/main/skills/gh-one"
    },
    "gh-two": {
      "sourceType": "github",
      "sourceUrl": "https://github.com/Vercel-Labs/Agent-Skills/blob/main/skills/gh-two/SKILL.md"
    },
    "gl-one": {
      "sourceType": "gitlab",
      "sourceUrl": "https://gitlab.com/team/skills-monorepo/-/tree/main/skills/gl-one"
    }
  }
}"#,
        )
        .unwrap();

        for slug in ["wk-alpha", "wk-beta", "wk-port", "gh-one", "gh-two", "gl-one"] {
            let d = home.join(".agents/skills").join(slug);
            fs::create_dir_all(&d).unwrap();
            // 故意写入 metadata.requires.bins，验证第 1 级优先级严格高于第 4 级兜底
            fs::write(
                d.join("SKILL.md"),
                format!(
                    "---\nname: {slug}\ndescription: \"Lock skill\"\nmetadata:\n  requires:\n    bins: [\"ignored-cli\"]\n---\n# {slug}\n"
                ),
            )
            .unwrap();
        }

        // Level 2: 插件清单（installed_plugins.json 与 .claude-plugin/plugin.json）
        let plugin_root = base.join("installed-plugin-pack");
        let plug_a = plugin_root.join("skills/plug-a");
        fs::create_dir_all(&plug_a).unwrap();
        fs::write(plug_a.join("SKILL.md"), "---\nname: plug-a\n---\n# Plug A\n").unwrap();
        fs::write(
            home.join(".claude/plugins/installed_plugins.json"),
            serde_json::json!({
                "plugins": {
                    "AcmeToolkit": [{
                        "installPath": plugin_root.to_string_lossy().to_string(),
                        "repository": "https://github.com/acme/toolkit"
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();

        let plug_local = home.join(".claude/skills/plug-b");
        fs::create_dir_all(plug_local.join(".claude-plugin")).unwrap();
        fs::write(plug_local.join("SKILL.md"), "---\nname: plug-b\n---\n# Plug B\n").unwrap();
        fs::write(
            plug_local.join(".claude-plugin/plugin.json"),
            r#"{"name":"AcmeToolkit"}"#,
        )
        .unwrap();

        // Level 3: 无 remote origin 的本地共享父 Git 仓库（双 symlink 指向同一本地 git 仓）
        #[cfg(unix)]
        let (local_git_root, git_link_a, git_link_b) = {
            let root = base.join("shared-local-repo");
            fs::create_dir_all(root.join(".git")).unwrap();
            fs::write(root.join(".git/config"), "[core]\n\trepositoryformatversion = 0\n").unwrap();
            let sa = root.join("skills/local-a");
            let sb = root.join("skills/local-b");
            fs::create_dir_all(&sa).unwrap();
            fs::create_dir_all(&sb).unwrap();
            fs::write(sa.join("SKILL.md"), "---\nname: local-a\n---\n# A\n").unwrap();
            fs::write(sb.join("SKILL.md"), "---\nname: local-b\n---\n# B\n").unwrap();
            let la = home.join(".claude/skills/local-a");
            let lb = home.join(".claude/skills/local-b");
            std::os::unix::fs::symlink(&sa, &la).unwrap();
            std::os::unix::fs::symlink(&sb, &lb).unwrap();
            (root, la, lb)
        };

        // Level 4: 标准 frontmatter metadata.requires.bins 兜底（单行数组 & 多行 YAML & 多依赖不触发）
        let cli_inline = home.join(".claude/skills/cli-inline");
        fs::create_dir_all(&cli_inline).unwrap();
        fs::write(
            cli_inline.join("SKILL.md"),
            "---\nname: cli-inline\ndescription: \"Inline bins\"\nmetadata:\n  requires:\n    bins: [\"my-tool\"]\n---\n# Inline\n",
        )
        .unwrap();

        let cli_yaml = home.join(".claude/skills/cli-yaml");
        fs::create_dir_all(&cli_yaml).unwrap();
        fs::write(
            cli_yaml.join("SKILL.md"),
            "---\nname: cli-yaml\ndescription: \"YAML bins\"\nmetadata:\n  requires:\n    bins:\n      - \"my-tool\"\n---\n# YAML\n",
        )
        .unwrap();

        let cli_multi = home.join(".claude/skills/cli-multi");
        fs::create_dir_all(&cli_multi).unwrap();
        fs::write(
            cli_multi.join("SKILL.md"),
            "---\nname: cli-multi\ndescription: \"Multiple bins\"\nmetadata:\n  requires:\n    bins: [\"tool-a\", \"tool-b\"]\n---\n# Multi\n",
        )
        .unwrap();

        let detector = ExternalSkillDetector::load(&home, &data_dir);

        // 校验 Level 1a: well-known
        let o_wk_a = detector.detect("wk-alpha", &home.join(".agents/skills/wk-alpha"));
        let o_wk_b = detector.detect("wk-beta", &home.join(".agents/skills/wk-beta"));
        assert!(o_wk_a.is_external);
        assert_eq!(o_wk_a.collection_key, "well-known:open.feishu.cn");
        assert_eq!(o_wk_a.collection_label, "open.feishu.cn");
        assert_eq!(o_wk_a.collection_kind, "well_known");
        assert_eq!(o_wk_a.source_detail, "open.feishu.cn");
        assert_eq!(
            o_wk_a.repo_url,
            "https://open.feishu.cn/.well-known/skills/index.json"
        );
        assert_eq!(o_wk_b.collection_key, o_wk_a.collection_key);
        assert_eq!(o_wk_b.repo_url, o_wk_a.repo_url);

        let o_wk_p = detector.detect("wk-port", &home.join(".agents/skills/wk-port"));
        assert_eq!(o_wk_p.collection_key, "well-known:skills.internal:8080");
        assert_eq!(
            o_wk_p.repo_url,
            "http://skills.internal:8080/.well-known/skills/index.json"
        );

        // 校验 Level 1b: GitHub / GitLab 子路径剥离仓级聚合
        let o_gh_1 = detector.detect("gh-one", &home.join(".agents/skills/gh-one"));
        let o_gh_2 = detector.detect("gh-two", &home.join(".agents/skills/gh-two"));
        assert_eq!(o_gh_1.collection_key, "repo:github.com/vercel-labs/agent-skills");
        assert_eq!(o_gh_2.collection_key, o_gh_1.collection_key);
        assert_eq!(o_gh_1.collection_kind, "repo");
        assert_eq!(o_gh_1.repo_url, "https://github.com/vercel-labs/agent-skills");

        let o_gl_1 = detector.detect("gl-one", &home.join(".agents/skills/gl-one"));
        assert_eq!(o_gl_1.collection_key, "repo:gitlab.com/team/skills-monorepo");
        assert_eq!(o_gl_1.collection_label, "team/skills-monorepo");
        assert_eq!(o_gl_1.collection_kind, "repo");

        // 校验 Level 2: 插件聚合
        let o_plug_a = detector.detect("plug-a", &plug_a);
        let o_plug_b = detector.detect("plug-b", &plug_local);
        assert_eq!(o_plug_a.collection_key, "plugin:acmetoolkit");
        assert_eq!(o_plug_a.collection_label, "AcmeToolkit");
        assert_eq!(o_plug_a.collection_kind, "plugin");
        assert_eq!(o_plug_b.collection_key, o_plug_a.collection_key);

        // 校验 Level 3: 无 remote 本地共享 Git 仓聚合
        #[cfg(unix)]
        {
            let o_la = detector.detect("local-a", &git_link_a);
            let o_lb = detector.detect("local-b", &git_link_b);
            assert!(o_la.collection_key.starts_with("git-root:"));
            assert_eq!(o_la.collection_key, o_lb.collection_key);
            assert_eq!(o_la.collection_label, "shared-local-repo");
            assert_eq!(o_la.collection_kind, "repo");
            let _ = local_git_root;
        }

        // 校验 Level 4: metadata.requires.bins 单一 bin 兜底且不修改 is_external / source_kind / can_update
        let o_cli_1 = detector.detect("cli-inline", &cli_inline);
        let o_cli_2 = detector.detect("cli-yaml", &cli_yaml);
        let o_cli_m = detector.detect("cli-multi", &cli_multi);
        assert!(!o_cli_1.is_external);
        assert!(o_cli_1.source_kind.is_empty());
        assert!(!o_cli_1.can_update);
        assert_eq!(o_cli_1.collection_key, "cli:my-tool");
        assert_eq!(o_cli_1.collection_label, "my-tool");
        assert_eq!(o_cli_1.collection_kind, "cli_bin");
        assert!(!o_cli_2.is_external);
        assert_eq!(o_cli_2.collection_key, o_cli_1.collection_key);
        assert!(!o_cli_m.is_external);
        assert!(o_cli_m.collection_key.is_empty());

        // 校验托管自有 Skill（非外部）在 resolve_managed_external_state 同样保留第 4 级 cli_bin 聚合键
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();
        let st = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "owned-cli-skill".to_string(),
                name: "owned-cli-skill".to_string(),
                description: "Owned CLI workflow".to_string(),
                content: "---\nname: owned-cli-skill\ndescription: \"Owned\"\nmetadata:\n  requires:\n    bins: [\"my-tool\"]\n---\n# Owned\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string()],
            },
        )
        .unwrap();
        let owned = st
            .workflow_skills
            .iter()
            .find(|w| w.slug == "owned-cli-skill")
            .unwrap();
        assert!(!owned.read_only);
        assert!(!owned.origin.is_external);
        assert_eq!(owned.origin.collection_key, "cli:my-tool");
        assert_eq!(owned.origin.collection_kind, "cli_bin");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_batch_adopt_unmanaged_skills_readonly_and_failure_isolation() {
        let base = temp_dir("batch-adopt");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();

        fs::write(
            home.join(".agents/.skill-lock.json"),
            r#"{
  "skills": {
    "suite-a": {
      "source": "open.feishu.cn",
      "sourceType": "well-known",
      "sourceUrl": "https://open.feishu.cn/.well-known/skills/suite-a/SKILL.md"
    },
    "suite-b": {
      "source": "open.feishu.cn",
      "sourceType": "well-known",
      "sourceUrl": "https://open.feishu.cn/.well-known/skills/suite-b/SKILL.md"
    }
  }
}"#,
        )
        .unwrap();

        let dir_a = home.join(".agents/skills/suite-a");
        let dir_b = home.join(".agents/skills/suite-b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(dir_a.join("SKILL.md"), "---\nname: suite-a\n---\n# A\n").unwrap();
        fs::write(dir_b.join("SKILL.md"), "---\nname: suite-b\n---\n# B\n").unwrap();

        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();
        let res = batch_adopt_unmanaged_skills_with_home(
            &data_dir,
            &home,
            &store,
            BatchAdoptUnmanagedSkillsInput {
                items: vec![
                    BatchAdoptSkillItem {
                        slug: "suite-a".to_string(),
                        source_dir_path: dir_a.to_string_lossy().to_string(),
                        repo_url: String::new(),
                    },
                    BatchAdoptSkillItem {
                        slug: "suite-missing".to_string(),
                        source_dir_path: home
                            .join(".agents/skills/suite-missing")
                            .to_string_lossy()
                            .to_string(),
                        repo_url: String::new(),
                    },
                    BatchAdoptSkillItem {
                        slug: "suite-b".to_string(),
                        source_dir_path: dir_b.to_string_lossy().to_string(),
                        repo_url: String::new(),
                    },
                ],
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                management_mode: "external_readonly".to_string(),
            },
        )
        .unwrap();

        assert_eq!(res.total, 3);
        assert_eq!(res.succeeded_count, 2);
        assert_eq!(res.failed_count, 1);
        assert_eq!(res.failures.len(), 1);
        assert_eq!(res.failures[0].slug, "suite-missing");
        assert!(res.synced_targets >= 4);

        // 外部源目录绝不写入 .sevo-managed.json
        assert!(!dir_a.join(MANAGED_MARKER_FILE).exists());
        assert!(!dir_b.join(MANAGED_MARKER_FILE).exists());
        // 目标 Harness 收到只读镜像
        assert!(home.join(".claude/skills/suite-a/SKILL.md").is_file());
        assert!(home.join(".claude/skills/suite-b/SKILL.md").is_file());
        assert!(home.join(".gemini/config/skills/suite-a/SKILL.md").is_file());
        assert!(home.join(".gemini/config/skills/suite-b/SKILL.md").is_file());

        // 返回的状态中两项已托管并共享同一 well-known collection_key
        let wf_a = res
            .state
            .workflow_skills
            .iter()
            .find(|w| w.slug == "suite-a")
            .unwrap();
        let wf_b = res
            .state
            .workflow_skills
            .iter()
            .find(|w| w.slug == "suite-b")
            .unwrap();
        assert!(wf_a.read_only);
        assert!(wf_b.read_only);
        assert_eq!(wf_a.origin.collection_key, "well-known:open.feishu.cn");
        assert_eq!(wf_b.origin.collection_key, wf_a.origin.collection_key);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn test_batch_update_external_skills_git_dedup_and_failure_isolation() {
        use std::os::unix::fs::PermissionsExt;

        let base = temp_dir("batch-update-git-dedup");
        let data_dir = base.join("data");
        let home = base.join("home");
        let bare_remote = base.join("remote.git");
        let author_repo = base.join("author");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();

        let v1_md = "---\nname: shared-git-skill\ndescription: \"v1\"\n---\n# v1\n";
        init_git_author_repo(&bare_remote, &author_repo, &[("SKILL.md", v1_md)]);

        let cloned_repo = home.join(".claude/skills/shared-git-a");
        run_git_checked(
            &base,
            &[
                "clone",
                &bare_remote.to_string_lossy(),
                &cloned_repo.to_string_lossy(),
            ],
        );
        // 第二个托管 Skill 通过软链指向同一个独立 Git 仓物理路径，用于验证同仓去重只拉取一次
        let symlink_repo = home.join(".claude/skills/shared-git-b");
        std::os::unix::fs::symlink(&cloned_repo, &symlink_repo).unwrap();

        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();
        let _ = batch_adopt_unmanaged_skills_with_home(
            &data_dir,
            &home,
            &store,
            BatchAdoptUnmanagedSkillsInput {
                items: vec![
                    BatchAdoptSkillItem {
                        slug: "shared-git-a".to_string(),
                        source_dir_path: cloned_repo.to_string_lossy().to_string(),
                        repo_url: String::new(),
                    },
                    BatchAdoptSkillItem {
                        slug: "shared-git-b".to_string(),
                        source_dir_path: symlink_repo.to_string_lossy().to_string(),
                        repo_url: String::new(),
                    },
                ],
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                management_mode: "external_readonly".to_string(),
            },
        )
        .unwrap();

        // 远端推送 v2
        fs::write(
            author_repo.join("SKILL.md"),
            "---\nname: shared-git-skill\ndescription: \"v2\"\n---\n# v2 updated\n",
        )
        .unwrap();
        run_git_checked(&author_repo, &["add", "."]);
        run_git_checked(&author_repo, &["commit", "-m", "v2"]);
        run_git_checked(&author_repo, &["push", "origin", "main"]);

        // 构造计数包装脚本统计实际 `git pull` 调用次数
        let pull_log = base.join("git_pull_calls.log");
        let git_wrapper = base.join("git-wrapper.sh");
        fs::write(
            &git_wrapper,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"pull\" ]; then\n  echo \"pull\" >> \"{}\"\nfi\nexec git \"$@\"\n",
                pull_log.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&git_wrapper).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&git_wrapper, perms).unwrap();

        let wrapper_str = git_wrapper.to_string_lossy().to_string();
        let bins = ExternalUpdateBins {
            git: &wrapper_str,
            skills: "__missing_skills__",
            npx: "__missing_npx__",
            openclaw: "__missing_openclaw__",
        };

        let res = batch_update_external_skills_with_home_and_bins(
            &data_dir,
            &home,
            BatchUpdateExternalSkillsInput {
                items: vec![
                    UpdateExternalSkillInput {
                        slug: "shared-git-a".to_string(),
                        source_dir_path: String::new(),
                    },
                    UpdateExternalSkillInput {
                        slug: "non-existent-skill".to_string(),
                        source_dir_path: String::new(),
                    },
                    UpdateExternalSkillInput {
                        slug: "shared-git-b".to_string(),
                        source_dir_path: String::new(),
                    },
                ],
            },
            bins,
        )
        .unwrap();

        assert_eq!(res.total, 3);
        assert_eq!(res.updated_count, 2);
        assert_eq!(res.up_to_date_count, 0);
        assert_eq!(res.failed_count, 1);
        assert_eq!(res.failures[0].slug, "non-existent-skill");
        assert!(res.synced_targets >= 2);

        // 确认同仓去重：`git pull` 仅执行了 1 次
        let pull_lines = fs::read_to_string(&pull_log).unwrap_or_default();
        assert_eq!(
            pull_lines.lines().count(),
            1,
            "same physical git repo must only be pulled once in a batch"
        );
        // 确认两个托管 Skill 的镜像均已更新至 v2
        assert!(fs::read_to_string(home.join(".gemini/config/skills/shared-git-a/SKILL.md"))
            .unwrap()
            .contains("# v2 updated"));
        assert!(fs::read_to_string(home.join(".gemini/config/skills/shared-git-b/SKILL.md"))
            .unwrap()
            .contains("# v2 updated"));

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn test_batch_delete_workflow_and_unmanaged_shared_trash_symlink_first_and_plugin_guard() {
        let base = temp_dir("batch-delete-guards");
        let data_dir = base.join("data");
        let home = base.join("home");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        fs::create_dir_all(home.join(".cursor/skills")).unwrap();
        let store =
            SevoStore::open_with_skills_dir(data_dir.clone(), home.join(".agents/skills")).unwrap();

        // === Part A: batch_delete_unmanaged_skills ===
        let real_a = home.join(".agents/skills/unm-a");
        let sym_a = home.join(".claude/skills/unm-a");
        let real_b = home.join(".cursor/skills/unm-b");
        let plugin_c = home.join(".claude/skills/unm-plugin");
        let outside_dir = base.join("outside/unm-outside");

        fs::create_dir_all(&real_a).unwrap();
        fs::write(real_a.join("SKILL.md"), "---\nname: unm-a\n---\n# Real A\n").unwrap();
        std::os::unix::fs::symlink(&real_a, &sym_a).unwrap();

        fs::create_dir_all(&real_b).unwrap();
        fs::write(real_b.join("SKILL.md"), "---\nname: unm-b\n---\n# Real B\n").unwrap();

        fs::create_dir_all(plugin_c.join(".claude-plugin")).unwrap();
        fs::write(plugin_c.join("SKILL.md"), "---\nname: unm-plugin\n---\n# Plug\n").unwrap();
        fs::write(
            plugin_c.join(".claude-plugin/plugin.json"),
            r#"{"name":"protected-plugin"}"#,
        )
        .unwrap();

        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("SKILL.md"), "---\nname: unm-outside\n---\n").unwrap();

        let unm_res = batch_delete_unmanaged_skills_with_home(
            &data_dir,
            &home,
            &store,
            BatchDeleteUnmanagedSkillsInput {
                items: vec![
                    // 故意先传真实目录、再传指向它的软链，验证内部强制软链优先删除
                    DeleteUnmanagedSkillLocationsInput {
                        slug: "unm-a".to_string(),
                        dir_paths: vec![
                            real_a.to_string_lossy().to_string(),
                            sym_a.to_string_lossy().to_string(),
                        ],
                    },
                    DeleteUnmanagedSkillLocationsInput {
                        slug: "unm-b".to_string(),
                        dir_paths: vec![real_b.to_string_lossy().to_string()],
                    },
                    DeleteUnmanagedSkillLocationsInput {
                        slug: "unm-plugin".to_string(),
                        dir_paths: vec![plugin_c.to_string_lossy().to_string()],
                    },
                    DeleteUnmanagedSkillLocationsInput {
                        slug: "unm-outside".to_string(),
                        dir_paths: vec![outside_dir.to_string_lossy().to_string()],
                    },
                ],
            },
        )
        .unwrap();

        assert_eq!(unm_res.total_skills, 4);
        assert_eq!(unm_res.deleted_skills, 2);
        assert_eq!(unm_res.removed_symlinks, 1);
        assert_eq!(unm_res.deleted_paths.len(), 3);
        assert_eq!(unm_res.failed_count, 2);
        // 共享同一个备份目录和 manifest.json，且第一条为软链
        let manifest_path = PathBuf::from(&unm_res.backup_dir).join("manifest.json");
        assert!(manifest_path.is_file());
        let manifest: SkillDeleteManifest =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(manifest.items.len(), 3);
        assert!(manifest.items[0].is_symlink, "symlink must be removed before real dirs");
        // 真实目录与软链均已删，插件与白名单外目录均完好保留
        assert!(!path_exists_no_follow(&sym_a));
        assert!(!real_a.exists());
        assert!(!real_b.exists());
        assert!(plugin_c.join("SKILL.md").is_file());
        assert!(outside_dir.join("SKILL.md").is_file());

        // === Part B: batch_delete_workflow_skills ===
        // 1. 自有工作流 Skill
        let _ = save_workflow_skill_with_home(
            &data_dir,
            &home,
            &store,
            SaveWorkflowSkillInput {
                slug: "wf-own".to_string(),
                name: "wf-own".to_string(),
                description: "own".to_string(),
                content: "---\nname: wf-own\n---\n# Own\n".to_string(),
                enabled: true,
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
            },
        )
        .unwrap();
        // 2. 外部只读普通 Skill
        let ext_src = home.join(".agents/skills/wf-ext");
        fs::create_dir_all(&ext_src).unwrap();
        fs::write(ext_src.join("SKILL.md"), "---\nname: wf-ext\n---\n# Ext\n").unwrap();
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "wf-ext".to_string(),
                source_dir_path: ext_src.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                read_only: true,
                repo_url: "https://github.com/acme/repo".to_string(),
            },
        )
        .unwrap();
        // 3. 外部只读插件内置 Skill
        let _ = adopt_skill_with_home(
            &data_dir,
            &home,
            &store,
            AdoptSkillInput {
                slug: "unm-plugin".to_string(),
                source_dir_path: plugin_c.to_string_lossy().to_string(),
                target_agents: vec!["claude".to_string(), "antigravity".to_string()],
                read_only: true,
                repo_url: String::new(),
            },
        )
        .unwrap();

        // 整批删（delete_external_source = true）：plugin_manifest 拦截，自有与外部普通项共享同一备份目录清理
        let wf_res = batch_delete_workflow_skills_with_home(
            &data_dir,
            &home,
            &store,
            BatchDeleteWorkflowSkillsInput {
                slugs: vec![
                    "wf-own".to_string(),
                    "wf-ext".to_string(),
                    "unm-plugin".to_string(),
                ],
                delete_mirrors: true,
                delete_external_source: true,
            },
        )
        .unwrap();

        assert_eq!(wf_res.total_skills, 3);
        assert_eq!(wf_res.deleted_skills, 2);
        assert_eq!(wf_res.failed_count, 1);
        assert_eq!(wf_res.failures[0].slug, "unm-plugin");
        assert!(wf_res.failures[0].reason.contains("插件内置"));
        // 单一共享备份目录与 manifest
        let wf_manifest_path = PathBuf::from(&wf_res.backup_dir).join("manifest.json");
        assert!(wf_manifest_path.is_file());
        // 插件内置项完全未被误删（源与托管记录仍在）
        assert!(plugin_c.join("SKILL.md").is_file());
        assert!(wf_res
            .state
            .workflow_skills
            .iter()
            .any(|w| w.slug == "unm-plugin"));
        // wf-own 与 wf-ext 已彻底移除
        assert!(!wf_res
            .state
            .workflow_skills
            .iter()
            .any(|w| w.slug == "wf-own" || w.slug == "wf-ext"));
        assert!(!ext_src.exists());

        let _ = fs::remove_dir_all(&base);
    }
}
