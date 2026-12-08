use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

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
}

fn default_true() -> bool {
    true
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
    /// synced | drifted | missing | conflict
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
        Some(m) => m.kind != WORKFLOW_KIND,
        None => false,
    }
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
    let project_targets = if meta.project_index_targets_initialized {
        meta.project_index_target_agents.clone()
    } else {
        default_project_index_targets(&specs)
    };

    let croot = canonical_root(data_dir);
    let mut canonical_slugs = BTreeSet::new();
    let mut canonical_hashes: BTreeMap<String, (String, usize, usize, String, String, PathBuf)> =
        BTreeMap::new();

    if croot.is_dir() {
        if let Ok(entries) = fs::read_dir(&croot) {
            for entry in entries.flatten() {
                let p = entry.path();
                let skill_md = p.join("SKILL.md");
                if !p.is_dir() || !skill_md.is_file() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                let raw = fs::read_to_string(&skill_md).unwrap_or_default();
                let (name, desc) = parse_skill_frontmatter(&raw, &slug);
                let line_count = raw.lines().count();
                let (hash, extra) = fnv1a_64_dir(&p);
                canonical_slugs.insert(slug.clone());
                canonical_hashes.insert(slug, (hash, line_count, extra, name, desc, p));
            }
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
                    if marker.as_ref().map(|m| m.kind == WORKFLOW_KIND).unwrap_or(false)
                        || canonical_slugs.contains(&slug)
                    {
                        wf_cnt += 1;
                        continue;
                    }
                    // 第三方/散落未托管 Skill（按 canonicalize 真实物理路径缓存 frontmatter 与目录指纹）
                    unm_cnt += 1;
                    let phys_key = fs::canonicalize(&p)
                        .map(|cp| normalize_dir_key(&cp))
                        .unwrap_or_else(|_| normalize_dir_key(&p));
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
    for (slug, (hash, line_count, extra, name, desc, path)) in &canonical_hashes {
        let smeta = meta.workflow_skills.get(slug).cloned().unwrap_or_default();
        let mut target_statuses = Vec::new();
        let mut has_drift = false;

        for aid in &smeta.target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let mirror_dir = spec.skills_dir.join(slug);
            let status = if !mirror_dir.join("SKILL.md").is_file() {
                has_drift = true;
                "missing"
            } else if read_sevo_marker(&mirror_dir).is_none() {
                has_drift = true;
                "conflict"
            } else {
                let (mhash, _) = fnv1a_64_dir_cached(&mirror_dir, &mut hash_cache);
                if &mhash == hash {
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

        workflow_skills.push(ManagedWorkflowSkill {
            slug: slug.clone(),
            name: name.clone(),
            description: desc.clone(),
            canonical_path: path.to_string_lossy().to_string(),
            content_hash: hash.clone(),
            line_count: *line_count,
            extra_files_count: *extra,
            enabled: smeta.enabled,
            target_agents: smeta.target_agents,
            adopted_from: smeta.adopted_from,
            updated_at: smeta.updated_at,
            has_drift,
            target_statuses,
        });
    }

    // 组装未托管 Skill 分组（标记重复与内容漂移）
    let mut unmanaged_skills = Vec::new();
    for (slug, locations) in unmanaged_by_slug {
        let hashes: BTreeSet<&str> = locations.iter().map(|l| l.content_hash.as_str()).collect();
        let has_duplicate = locations.len() > 1;
        let has_drift = hashes.len() > 1;
        let (name, desc) = slug_display
            .remove(&slug)
            .unwrap_or_else(|| (slug.clone(), String::new()));
        unmanaged_skills.push(DiscoveredSkillGroup {
            slug,
            name,
            description: desc,
            has_duplicate,
            has_drift,
            locations,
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
    let clean = normalize_slug(slug)?;
    let dir = canonical_root(data_dir).join(&clean);
    let skill_md = dir.join("SKILL.md");
    if !skill_md.is_file() {
        return Err(format!("未找到托管工作流 Skill: {clean}"));
    }
    let content =
        fs::read_to_string(&skill_md).map_err(|e| format!("读取 SKILL.md 失败: {e}"))?;
    let (name, description) = parse_skill_frontmatter(&content, &clean);
    let mut files = Vec::new();
    collect_relative_files(&dir, &dir, 0, &mut files);
    let extra_files: Vec<String> = files
        .into_iter()
        .map(|(p, _)| p.to_string_lossy().replace('\\', "/"))
        .filter(|s| s != "SKILL.md")
        .collect();
    let meta = load_meta(data_dir);
    let smeta = meta.workflow_skills.get(&clean).cloned().unwrap_or_default();

    Ok(WorkflowSkillDetail {
        slug: clean,
        name,
        description,
        content,
        canonical_path: dir.to_string_lossy().to_string(),
        extra_files,
        target_agents: smeta.target_agents,
        enabled: smeta.enabled,
    })
}

/// 一键收编本机散落 Skill 进 `~/.sevo/skills/<slug>/`（先备份，不删原文件，原地打标接管并同步多端）
pub fn adopt_skill(
    data_dir: &Path,
    store: &SevoStore,
    input: AdoptSkillInput,
) -> Result<SkillHubState, String> {
    let home = user_home_dir();
    adopt_skill_with_home(data_dir, &home, store, input)
}

pub fn adopt_skill_with_home(
    data_dir: &Path,
    home: &Path,
    store: &SevoStore,
    input: AdoptSkillInput,
) -> Result<SkillHubState, String> {
    let clean_slug = normalize_slug(&input.slug)?;
    let src_dir = PathBuf::from(input.source_dir_path.trim());
    if !src_dir.is_dir() || !src_dir.join("SKILL.md").is_file() {
        return Err(format!("源技能目录无效或缺少 SKILL.md: {}", src_dir.display()));
    }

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
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    // 3. 给原位置原地补写 .sevo-managed.json（不删原文件，转交托管！）
    let marker = WorkflowSkillMarker {
        managed_by: MANAGED_BY_SEVO.to_string(),
        kind: WORKFLOW_KIND.to_string(),
        source_slug: clean_slug.clone(),
        content_hash: hash.clone(),
        updated_at: now.clone(),
    };
    if let Ok(mj) = serde_json::to_string_pretty(&marker) {
        let _ = fs::write(src_dir.join(MANAGED_MARKER_FILE), format!("{mj}\n"));
    }

    // 4. 登记元数据：自动把原本所在目录归属的 Agent 纳入同步目标
    let specs = resolve_all_agents(data_dir, home);
    let mut targets: BTreeSet<String> = input
        .target_agents
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|id| specs.iter().any(|s| s.id == *id))
        .collect();
    if let Some(parent) = src_dir.parent() {
        let pkey = normalize_dir_key(parent);
        for s in &specs {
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
        for id in default_project_index_targets(&specs) {
            targets.insert(id);
        }
    }

    let mut meta = load_meta(data_dir);
    let entry = meta
        .workflow_skills
        .entry(clean_slug.clone())
        .or_default();
    entry.enabled = true;
    entry.target_agents = targets.into_iter().collect();
    let src_str = src_dir.to_string_lossy().to_string();
    if !entry.adopted_from.contains(&src_str) {
        entry.adopted_from.push(src_str);
    }
    entry.updated_at = now;
    save_meta(data_dir, &meta)?;

    // 5. 立即镜像同步到所有勾选的目标 Agent
    let res = sync_all_skills_multi_agent_with_home(data_dir, home, store, None)?;
    Ok(res.state)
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

/// 安全解除托管：仅移除各目标目录的 `.sevo-managed.json` 标记，保留原 Skill 文件不误删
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

    for spec in &specs {
        let mut dirs = vec![spec.skills_dir.join(&clean_slug)];
        for e in &spec.extra_scan_skills_dirs {
            dirs.push(e.join(&clean_slug));
        }
        for d in dirs {
            if let Some(m) = read_sevo_marker(&d) {
                if m.kind == WORKFLOW_KIND {
                    let _ = fs::remove_file(d.join(MANAGED_MARKER_FILE));
                }
            }
        }
    }

    let mut meta = load_meta(data_dir);
    meta.workflow_skills.remove(&clean_slug);
    save_meta(data_dir, &meta)?;

    if delete_canonical {
        let cdir = canonical_root(data_dir).join(&clean_slug);
        if cdir.is_dir() {
            let _ = fs::remove_dir_all(&cdir);
        }
    }

    get_skill_hub_state_with_home(data_dir, home, store)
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
    let croot = canonical_root(data_dir);
    // 记录每个物理目录当前期望保留哪些托管工作流 slug
    let mut desired_wf_by_dir: BTreeMap<String, (PathBuf, BTreeSet<String>)> = BTreeMap::new();
    // 把所有已知目标目录先登记，便于清理取消勾选后残留的托管副本
    for spec in &specs {
        let key = normalize_dir_key(&spec.skills_dir);
        desired_wf_by_dir
            .entry(key)
            .or_insert_with(|| (spec.skills_dir.clone(), BTreeSet::new()));
    }

    for (slug, smeta) in &meta.workflow_skills {
        if !smeta.enabled {
            continue;
        }
        let src_dir = croot.join(slug);
        if !src_dir.join("SKILL.md").is_file() {
            continue;
        }
        let (hash, _) = fnv1a_64_dir(&src_dir);
        let mut written_dir_keys = BTreeSet::new();

        for aid in &smeta.target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let dkey = normalize_dir_key(&spec.skills_dir);
            if let Some((_, set)) = desired_wf_by_dir.get_mut(&dkey) {
                set.insert(slug.clone());
            }
            if !written_dir_keys.insert(dkey) {
                continue;
            }
            let target_dir = spec.skills_dir.join(slug);
            // 安全护栏：若目标目录已存在且没有 Sevo 标记，跳过不暴力覆盖
            if target_dir.exists() && read_sevo_marker(&target_dir).is_none() {
                warnings.push(format!(
                    "{} 中已存在未托管的 `{slug}`，已跳过覆盖（可先盘点收编）",
                    spec.label
                ));
                continue;
            }
            if let Err(err) = copy_skill_dir_contents(&src_dir, &target_dir) {
                warnings.push(format!("{} 同步 `{slug}` 失败: {err}", spec.label));
                continue;
            }
            let marker = WorkflowSkillMarker {
                managed_by: MANAGED_BY_SEVO.to_string(),
                kind: WORKFLOW_KIND.to_string(),
                source_slug: slug.clone(),
                content_hash: hash.clone(),
                updated_at: now.clone(),
            };
            if let Ok(mj) = serde_json::to_string_pretty(&marker) {
                let _ = fs::write(target_dir.join(MANAGED_MARKER_FILE), format!("{mj}\n"));
            }
            synced_dirs.insert(spec.skills_dir.to_string_lossy().to_string());
            workflow_mirrors_written += 1;
        }
    }

    // 清理已取消勾选/停用的 Sevo 托管工作流副本（严格要求 .sevo-managed.json kind == "workflow"）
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
                if let Some(m) = read_sevo_marker(&p) {
                    if m.kind == WORKFLOW_KIND {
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

/// 列出 `~/.sevo/skills` 下已启用的托管工作流 Skills 轻量索引 `(slug, name, description)`，
/// 供快模型批量初筛顺手做语义级复发关联（纯本地目录读取，零外部全盘扫描）。
pub fn list_managed_skill_summaries(data_dir: &Path) -> Vec<(String, String, String)> {
    let croot = canonical_root(data_dir);
    if !croot.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(&croot) else {
        return Vec::new();
    };
    let meta = load_meta(data_dir);
    let mut items: Vec<(String, String, String)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().to_string();
        let skill_md = p.join("SKILL.md");
        if slug.starts_with('.') || !skill_md.is_file() {
            continue;
        }
        let enabled = meta
            .workflow_skills
            .get(&slug)
            .map(|m| m.enabled)
            .unwrap_or(true);
        if !enabled {
            continue;
        }
        let content = fs::read_to_string(&skill_md).unwrap_or_default();
        let (name, description) = parse_skill_frontmatter(&content, &slug);
        items.push((slug, name, description));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

fn collect_managed_skill_dirs(data_dir: &Path) -> Vec<(String, PathBuf)> {
    let croot = canonical_root(data_dir);
    if !croot.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(&croot) else {
        return Vec::new();
    };
    let mut managed_dirs: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().to_string();
        if slug.starts_with('.') || !p.join("SKILL.md").is_file() {
            continue;
        }
        managed_dirs.push((slug, p));
    }
    managed_dirs.sort_by(|a, b| a.0.cmp(&b.0));
    managed_dirs
}

/// 轻量计算已托管工作流 Skill 的跨端镜像漂移 (`drift`)，仅做目录哈希比对，不扫描仓库源码
pub fn compute_skill_drift_issues(data_dir: &Path, home: &Path) -> Vec<RsiSkillIssueItem> {
    let managed_dirs = collect_managed_skill_dirs(data_dir);
    if managed_dirs.is_empty() {
        return Vec::new();
    }
    let meta = load_meta(data_dir);
    let specs = resolve_all_agents(data_dir, home);
    let spec_by_id: BTreeMap<&str, &ResolvedAgentSpec> =
        specs.iter().map(|s| (s.id.as_str(), s)).collect();

    let mut issues = Vec::new();
    for (slug, cdir) in managed_dirs {
        let smeta = meta.workflow_skills.get(&slug);
        let enabled = smeta.map(|m| m.enabled).unwrap_or(true);
        let target_agents = smeta.map(|m| m.target_agents.as_slice()).unwrap_or(&[]);
        if !enabled || target_agents.is_empty() {
            continue;
        }
        let content = fs::read_to_string(cdir.join("SKILL.md")).unwrap_or_default();
        let (name, _) = parse_skill_frontmatter(&content, &slug);
        let (canonical_hash, _) = fnv1a_64_dir(&cdir);
        let mut drifted_labels: Vec<String> = Vec::new();
        for aid in target_agents {
            let Some(spec) = spec_by_id.get(aid.as_str()) else {
                continue;
            };
            let tdir = spec.skills_dir.join(&slug);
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
                slug,
                name,
                issue_kind: "drift".to_string(),
                reason: "多端 Agent 镜像与 Sevo 真源不一致或缺失".to_string(),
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
/// 1. 路径/脚本锚点失效 (`stale_anchor`)
/// 2. 流程踩坑复发 (`post_use_correction`)
/// 3. 跨端镜像漂移 (`drift`)
/// 4. 触发描述高度重叠 (`overlap`)
pub fn compute_skill_rsi_issues(
    data_dir: &Path,
    home: &Path,
    _store: &SevoStore,
    repo_dirs: &[String],
    recent_clues: &[Clue],
) -> Vec<RsiSkillIssueItem> {
    // 快路径：仅检查 `~/.sevo/skills` 下的已托管工作流 Skills，绝不触发全机 26+ Agent 未托管目录扫描
    let managed_dirs = collect_managed_skill_dirs(data_dir);
    if managed_dirs.is_empty() {
        return Vec::new();
    }

    let mut issues = compute_skill_drift_issues(data_dir, home);
    let mut skill_contents: Vec<(String, String, String, String, BTreeSet<String>)> = Vec::new();

    for (slug, cdir) in managed_dirs {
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
        for clue in recent_clues.iter().take(80) {
            if clue.status != "pending"
                || clue.triage_status == "dismissed"
                || clue.triage_status == "dismiss"
            {
                continue;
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
}
