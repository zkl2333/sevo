use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::SyncedSkillSummary;

pub const MANAGED_MARKER_FILE: &str = ".sevo-managed.json";
const MANAGED_BY_VALUE: &str = "sevo";
const SKILL_PREFIX: &str = "sevo-";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedSkillMarker {
    pub managed_by: String,
    pub project: String,
    pub updated_at: String,
    #[serde(default)]
    pub note_count: usize,
    #[serde(default)]
    pub pinned_count: usize,
}

#[derive(Debug, Clone)]
pub struct SkillNoteEntry {
    pub note_id: String,
    pub scope: String,
    pub title: String,
    pub trigger_hint: String,
    pub digest: String,
    pub file_path: String,
    pub pinned: bool,
    pub from_global: bool,
}

#[derive(Debug, Clone)]
pub struct SkillProjectInput {
    pub project: String,
    pub bound_repo_names: Vec<String>,
    pub notes: Vec<SkillNoteEntry>,
}

/// Deterministic 32-bit FNV-1a hash (8 lowercase hex chars) for collision-free ASCII slugs.
fn fnv1a_32_hex(input: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for b in input.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Convert any project name (ASCII, Chinese, mixed) into a safe lowercase `[a-z0-9-]` slug.
pub fn safe_project_slug(project: &str) -> String {
    let trimmed = project.trim();
    let mut ascii_slug = String::new();
    let mut prev_dash = false;
    let mut has_non_ascii = false;

    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            ascii_slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if matches!(ch, ' ' | '_' | '-' | '/' | '\\' | '.') {
            if !prev_dash && !ascii_slug.is_empty() {
                ascii_slug.push('-');
                prev_dash = true;
            }
        } else if !ch.is_ascii() {
            has_non_ascii = true;
            if !prev_dash && !ascii_slug.is_empty() {
                ascii_slug.push('-');
                prev_dash = true;
            }
        }
    }

    let clean_ascii = ascii_slug.trim_matches('-');
    let truncated_ascii: String = clean_ascii.chars().take(40).collect();
    let truncated_ascii = truncated_ascii.trim_end_matches('-');

    if !has_non_ascii && !truncated_ascii.is_empty() {
        truncated_ascii.to_string()
    } else {
        let hash = fnv1a_32_hex(trimmed);
        if truncated_ascii.is_empty() {
            format!("proj-{hash}")
        } else {
            format!("{truncated_ascii}-{hash}")
        }
    }
}

pub fn skill_dir_name(project: &str) -> String {
    format!("{SKILL_PREFIX}{}", safe_project_slug(project))
}

fn escape_yaml_double_quoted(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_string()
}

fn single_line(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_sevo_managed_dir(dir: &Path) -> Option<ManagedSkillMarker> {
    let marker_path = dir.join(MANAGED_MARKER_FILE);
    if !marker_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&marker_path).ok()?;
    let marker: ManagedSkillMarker = serde_json::from_str(&raw).ok()?;
    if marker.managed_by == MANAGED_BY_VALUE {
        Some(marker)
    } else {
        None
    }
}

pub fn render_skill_markdown(
    skill_name: &str,
    input: &SkillProjectInput,
    include_local_file_fallback: bool,
) -> String {
    let note_count = input.notes.len();
    let pinned_notes: Vec<&SkillNoteEntry> = input.notes.iter().filter(|n| n.pinned).collect();
    let pinned_count = pinned_notes.len();

    let bound_part = if input.bound_repo_names.is_empty() {
        String::new()
    } else {
        format!("（关联目录：{}）", input.bound_repo_names.join("、"))
    };

    let desc_raw = format!(
        "Sevo 本地整理的「{}」项目笔记索引{}。在 {} 相关仓库开发、排查问题、修改代码或查阅历史约定时，建议先加载本技能查看置顶重点与按需查阅目录。",
        input.project.trim(),
        bound_part,
        input.project.trim(),
    );
    let desc_escaped = escape_yaml_double_quoted(&desc_raw);

    let mut out = String::with_capacity(2048);
    out.push_str("---\n");
    out.push_str(&format!("name: {skill_name}\n"));
    out.push_str(&format!("description: \"{desc_escaped}\"\n"));
    out.push_str("---\n\n");

    out.push_str(&format!("# {} · 项目笔记索引\n\n", input.project.trim()));
    out.push_str(&format!(
        "> 由 Sevo 本地知识工作台自动同步（共 {note_count} 篇笔记，{pinned_count} 篇已置顶）。请先浏览下方置顶重点；如当前任务匹配笔记索引中的适用场景，再按需查阅对应全文。\n\n"
    ));

    out.push_str("## 一、置顶重点\n\n");
    if pinned_notes.is_empty() {
        out.push_str("暂无置顶笔记。\n\n");
    } else {
        for note in &pinned_notes {
            out.push_str(&format!("### 《{}》\n", single_line(&note.title)));
            out.push_str(&format!(
                "- **适用场景**：{}\n",
                single_line(&note.trigger_hint)
            ));
            let digest_lines = note.digest.trim();
            if !digest_lines.is_empty() {
                out.push_str(&format!(
                    "- **摘要要点**：{}\n",
                    single_line(digest_lines)
                ));
            }
            if include_local_file_fallback {
                out.push_str(&format!(
                    "- **查看全文**：调用 MCP `sevo_read`（`note_id`: `{}`），或直接只读查看本地文件 `{}`\n\n",
                    note.note_id, note.file_path
                ));
            } else {
                out.push_str(&format!(
                    "- **查看全文**：调用 MCP `sevo_read`（`note_id`: `{}`）\n\n",
                    note.note_id
                ));
            }
        }
    }

    out.push_str("## 二、按需查阅目录\n\n");
    for note in &input.notes {
        let mut tags: Vec<&str> = Vec::new();
        if note.pinned {
            tags.push("已置顶");
        }
        if note.from_global {
            tags.push("通用");
        }
        if note.scope == "team" {
            tags.push("共享");
        }
        let badge = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(" · "))
        };
        out.push_str(&format!(
            "- **《{}》**{} — 适用场景：{}\n",
            single_line(&note.title),
            badge,
            single_line(&note.trigger_hint)
        ));
        if include_local_file_fallback {
            out.push_str(&format!(
                "  - 查看全文：调用 MCP `sevo_read`（`note_id`: `{}`），或直接只读查看本地文件 `{}`\n",
                note.note_id, note.file_path
            ));
        } else {
            out.push_str(&format!(
                "  - 查看全文：调用 MCP `sevo_read`（`note_id`: `{}`）\n",
                note.note_id
            ));
        }
    }

    out
}

/// Compile active projects into `<skills_dir>/sevo-<slug>/SKILL.md` + `.sevo-managed.json`,
/// and safely prune stale Sevo-managed directories (NEVER touching unmanaged third-party skills).
pub fn sync_skills_to_dir(
    skills_dir: &Path,
    projects: &[SkillProjectInput],
    now: &str,
    include_local_file_fallback: bool,
) -> Result<Vec<SyncedSkillSummary>, String> {
    let active_projects: Vec<&SkillProjectInput> =
        projects.iter().filter(|p| !p.notes.is_empty()).collect();

    if !active_projects.is_empty() {
        fs::create_dir_all(skills_dir)
            .map_err(|e| format!("创建本地 Skills 目录失败 ({}): {e}", skills_dir.display()))?;
    }

    let mut active_dir_names: HashSet<String> = HashSet::new();
    let mut synced_items: Vec<SyncedSkillSummary> = Vec::new();

    for proj in active_projects {
        let mut dir_name = skill_dir_name(&proj.project);
        if active_dir_names.contains(&dir_name) {
            dir_name = format!(
                "{SKILL_PREFIX}{}-{}",
                safe_project_slug(&proj.project),
                fnv1a_32_hex(&format!("dup:{}", proj.project))
            );
        }

        let target_dir = skills_dir.join(&dir_name);
        // Safety guard: if a directory with this name already exists WITHOUT our managed marker,
        // never overwrite or delete it.
        if target_dir.exists() && is_sevo_managed_dir(&target_dir).is_none() {
            continue;
        }

        fs::create_dir_all(&target_dir)
            .map_err(|e| format!("创建技能目录失败 ({}): {e}", target_dir.display()))?;

        let markdown = render_skill_markdown(&dir_name, proj, include_local_file_fallback);
        let skill_file_path = target_dir.join("SKILL.md");
        fs::write(&skill_file_path, markdown)
            .map_err(|e| format!("写入 SKILL.md 失败 ({}): {e}", skill_file_path.display()))?;

        let note_count = proj.notes.len();
        let pinned_count = proj.notes.iter().filter(|n| n.pinned).count();
        let marker = ManagedSkillMarker {
            managed_by: MANAGED_BY_VALUE.to_string(),
            project: proj.project.clone(),
            updated_at: now.to_string(),
            note_count,
            pinned_count,
        };
        let marker_json = serde_json::to_string_pretty(&marker)
            .map_err(|e| format!("序列化托管标记失败: {e}"))?;
        fs::write(target_dir.join(MANAGED_MARKER_FILE), marker_json)
            .map_err(|e| format!("写入托管标记失败: {e}"))?;

        active_dir_names.insert(dir_name.clone());
        synced_items.push(SyncedSkillSummary {
            project: proj.project.clone(),
            skill_name: dir_name,
            skill_file_path: skill_file_path.to_string_lossy().to_string(),
            note_count,
            pinned_count,
        });
    }

    // Safely prune stale Sevo-managed directories ONLY.
    if skills_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(skills_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                if !name.starts_with(SKILL_PREFIX) {
                    continue;
                }
                if active_dir_names.contains(&name) {
                    continue;
                }
                // Strictly require valid `.sevo-managed.json` with managedBy == "sevo" before deletion.
                if is_sevo_managed_dir(&path).is_some() {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        }
    }

    synced_items.sort_by(|a, b| {
        b.note_count
            .cmp(&a.note_count)
            .then_with(|| a.project.cmp(&b.project))
    });

    Ok(synced_items)
}

/// Inspect currently synced Sevo-managed skills in `skills_dir` without modifying disk.
pub fn inspect_synced_skills(skills_dir: &Path) -> Vec<SyncedSkillSummary> {
    let mut items = Vec::new();
    if !skills_dir.is_dir() {
        return items;
    }
    let Ok(entries) = fs::read_dir(skills_dir) else {
        return items;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if !name.starts_with(SKILL_PREFIX) {
            continue;
        }
        let skill_file = path.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        if let Some(marker) = is_sevo_managed_dir(&path) {
            items.push(SyncedSkillSummary {
                project: marker.project,
                skill_name: name,
                skill_file_path: skill_file.to_string_lossy().to_string(),
                note_count: marker.note_count,
                pinned_count: marker.pinned_count,
            });
        }
    }

    items.sort_by(|a, b| {
        b.note_count
            .cmp(&a.note_count)
            .then_with(|| a.project.cmp(&b.project))
    });
    items
}

pub fn default_user_skills_dir() -> PathBuf {
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        return PathBuf::from(home).join(".agents").join("skills");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".agents")
        .join("skills")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_skill_markdown_converges_local_file_fallback_by_mcp_support() {
        let input = SkillProjectInput {
            project: "sevo".to_string(),
            bound_repo_names: vec!["sevo".to_string()],
            notes: vec![
                SkillNoteEntry {
                    note_id: "personal-sevo-pinned".to_string(),
                    scope: "personal".to_string(),
                    title: "置顶红线".to_string(),
                    trigger_hint: "任何修改前".to_string(),
                    digest: "保持测试全绿。".to_string(),
                    file_path: "/Users/demo/.sevo/personal/sevo/pinned.md".to_string(),
                    pinned: true,
                    from_global: false,
                },
                SkillNoteEntry {
                    note_id: "personal-sevo-normal".to_string(),
                    scope: "personal".to_string(),
                    title: "按需指南".to_string(),
                    trigger_hint: "修改 Hook 前查阅".to_string(),
                    digest: String::new(),
                    file_path: "/Users/demo/.sevo/personal/sevo/normal.md".to_string(),
                    pinned: false,
                    from_global: false,
                },
            ],
        };

        // supports_mcp = true -> include_local_file_fallback = false
        let mcp_md = render_skill_markdown("sevo-sevo", &input, false);
        assert!(mcp_md.contains("调用 MCP `sevo_read`（`note_id`: `personal-sevo-pinned`）"));
        assert!(mcp_md.contains("调用 MCP `sevo_read`（`note_id`: `personal-sevo-normal`）"));
        assert!(!mcp_md.contains("或直接只读查看本地文件"));
        assert!(!mcp_md.contains("/Users/demo/.sevo/personal/sevo/pinned.md"));
        assert!(!mcp_md.contains("/Users/demo/.sevo/personal/sevo/normal.md"));

        // supports_mcp = false -> include_local_file_fallback = true
        let no_mcp_md = render_skill_markdown("sevo-sevo", &input, true);
        assert!(no_mcp_md.contains("或直接只读查看本地文件 `/Users/demo/.sevo/personal/sevo/pinned.md`"));
        assert!(no_mcp_md.contains("或直接只读查看本地文件 `/Users/demo/.sevo/personal/sevo/normal.md`"));
    }
}
