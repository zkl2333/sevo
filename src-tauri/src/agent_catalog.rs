use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const CUSTOM_AGENTS_FILE: &str = "custom_agents.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookAdapterKind {
    None,
    ClaudeSettings,
    CodexHooks,
    AntigravityNamed,
    CursorHooks,
    OpenCodePlugin,
    GeminiSettings,
    DshCordisPlugin,
    ZCodeConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAdapterKind {
    None,
    StandardJson,
    CodexToml,
    OpenCodeJson,
    WindsurfJson,
    ZCodeJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRuleKind {
    None,
    MarkdownFenced,
    CursorMdc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentInput {
    pub id: String,
    pub label: String,
    pub skills_dir: String,
    #[serde(default)]
    pub mcp_config_path: String,
    #[serde(default)]
    pub memory_rule_path: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentRecord {
    pub id: String,
    pub label: String,
    pub skills_dir: String,
    #[serde(default)]
    pub mcp_config_path: String,
    #[serde(default)]
    pub memory_rule_path: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedAgentSpec {
    pub id: String,
    pub label: String,
    pub tier: u8, // 1 = 全能力主力, 2 = 生态通用/扩展, 3 = 自定义
    pub is_custom: bool,
    pub detect_paths: Vec<PathBuf>,
    pub skills_dir: PathBuf,
    /// 除主全局 skills_dir 外，盘点时顺带扫描的历史/兼容目录（如 ~/.codex/skills、~/.cline/skills）
    pub extra_scan_skills_dirs: Vec<PathBuf>,
    pub canonical_skills_shared: bool,
    pub hook_adapter: HookAdapterKind,
    pub hook_config: Option<PathBuf>,
    pub memory_rule_kind: MemoryRuleKind,
    pub memory_config: Option<PathBuf>,
    pub supports_native_auto_memory_toggle: bool,
    pub mcp_adapter: McpAdapterKind,
    pub mcp_config: Option<PathBuf>,
    pub mcp_format: String,
    pub notes: String,
}

fn is_symlink_or_reparse_point(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

/// 判断 Agent 根目录是否包含除 `skills/` 之外的真实 harness 证据（避免把 `npx skills` 自动创建的空壳目录误判为已安装）
fn dir_has_non_skill_evidence(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if matches!(name.as_str(), "skills" | "skill" | ".ds_store" | "thumbs.db") {
            continue;
        }
        return true;
    }
    false
}

/// 判断独立 skills 目录里是否至少存在一个真实的非链接条目（排除 `npx skills` 批量建立的纯 symlink / NTFS Junction 空壳）
fn skills_dir_has_real_non_link_entry(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if matches!(name.as_str(), ".ds_store" | "thumbs.db") {
            continue;
        }
        if !is_symlink_or_reparse_point(&entry.path()) {
            return true;
        }
    }
    false
}

impl ResolvedAgentSpec {
    pub fn is_installed(&self) -> bool {
        if self.mcp_config.as_ref().is_some_and(|p| p.is_file())
            || self.hook_config.as_ref().is_some_and(|p| p.is_file())
            || self.memory_config.as_ref().is_some_and(|p| p.is_file())
        {
            return true;
        }
        if self.detect_paths.iter().any(|p| {
            if p.is_file() {
                true
            } else if p.is_dir() {
                dir_has_non_skill_evidence(p)
            } else {
                false
            }
        }) {
            return true;
        }
        !self.canonical_skills_shared
            && self.skills_dir.is_dir()
            && skills_dir_has_real_non_link_entry(&self.skills_dir)
    }

    pub fn supports_hooks(&self) -> bool {
        self.hook_adapter != HookAdapterKind::None && self.hook_config.is_some()
    }

    pub fn supports_memory_takeover(&self) -> bool {
        self.memory_rule_kind != MemoryRuleKind::None && self.memory_config.is_some()
    }

    pub fn supports_mcp(&self) -> bool {
        self.mcp_adapter != McpAdapterKind::None && self.mcp_config.is_some()
    }
}

struct BuiltinAgentDef {
    id: &'static str,
    label: &'static str,
    tier: u8,
    detect_rels: &'static [&'static str],
    skills_rel: &'static str,
    extra_scan_skills_rels: &'static [&'static str],
    canonical_skills_shared: bool,
    hook_adapter: HookAdapterKind,
    hook_rel: Option<&'static str>,
    memory_rule_kind: MemoryRuleKind,
    memory_rel: Option<&'static str>,
    supports_native_auto_memory_toggle: bool,
    mcp_adapter: McpAdapterKind,
    mcp_rel: Option<&'static str>,
    notes: &'static str,
}

/// 对齐 `vercel-labs/skills` (`npx skills`) + 主流 MCP / Hook 规范的声明式全生态清单（26 家内置）
const BUILTIN_AGENTS: &[BuiltinAgentDef] = &[
    // ==================== Tier 1: 全能力深度接入 ====================
    BuiltinAgentDef {
        id: "claude",
        label: "Claude Code",
        tier: 1,
        detect_rels: &[".claude"],
        skills_rel: ".claude/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::ClaudeSettings,
        hook_rel: Some(".claude/settings.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".claude/CLAUDE.md"),
        supports_native_auto_memory_toggle: true,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".claude.json"),
        notes: "支持 SessionStart/PreCompact/Stop/SessionEnd 钩子与关闭原生 Auto Memory",
    },
    BuiltinAgentDef {
        id: "codex",
        label: "Codex CLI",
        tier: 1,
        detect_rels: &[".codex"],
        skills_rel: ".agents/skills",
        extra_scan_skills_rels: &[".codex/skills"],
        canonical_skills_shared: true,
        hook_adapter: HookAdapterKind::CodexHooks,
        hook_rel: Some(".codex/hooks.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".codex/AGENTS.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::CodexToml,
        mcp_rel: Some(".codex/config.toml"),
        notes: "MCP 用 toml_edit 无损更新 config.toml；共享 ~/.agents/skills 并盘点 ~/.codex/skills",
    },
    BuiltinAgentDef {
        id: "antigravity",
        label: "Antigravity",
        tier: 1,
        detect_rels: &[".gemini/antigravity", ".gemini/antigravity-cli", ".gemini/antigravity-ide"],
        skills_rel: ".gemini/config/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::AntigravityNamed,
        hook_rel: Some(".gemini/config/hooks.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".gemini/GEMINI.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".gemini/config/mcp_config.json"),
        notes: "全局 Skills 读取 ~/.gemini/config/skills；钩子写独立命名块 sevo-memory，与 TSpace 隔离",
    },
    BuiltinAgentDef {
        id: "gemini-cli",
        label: "Gemini CLI",
        tier: 1,
        detect_rels: &[".gemini/settings.json", ".gemini/skills"],
        skills_rel: ".gemini/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::GeminiSettings,
        hook_rel: Some(".gemini/settings.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".gemini/GEMINI.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".gemini/settings.json"),
        notes: "通过 ~/.gemini/settings.json 接入 SessionStart/AfterAgent 钩子与 mcpServers",
    },
    BuiltinAgentDef {
        id: "cursor",
        label: "Cursor",
        tier: 1,
        detect_rels: &[".cursor"],
        skills_rel: ".cursor/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::CursorHooks,
        hook_rel: Some(".cursor/hooks.json"),
        memory_rule_kind: MemoryRuleKind::CursorMdc,
        memory_rel: Some(".cursor/rules/sevo-memory.mdc"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".cursor/mcp.json"),
        notes: "支持 stop 钩子、~/.cursor/skills 与 ~/.cursor/mcp.json，不改动 Cursor 私有库",
    },
    BuiltinAgentDef {
        id: "windsurf",
        label: "Windsurf",
        tier: 1,
        detect_rels: &[".codeium/windsurf"],
        skills_rel: ".codeium/windsurf/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".codeium/windsurf/memories/global_rules.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::WindsurfJson,
        mcp_rel: Some(".codeium/windsurf/mcp_config.json"),
        notes: "支持 Windsurf global_rules.md 围栏接管与 mcp_config.json（自动适配 serverUrl）",
    },
    BuiltinAgentDef {
        id: "opencode",
        label: "OpenCode",
        tier: 1,
        detect_rels: &[".config/opencode", ".opencode"],
        skills_rel: ".config/opencode/skills",
        extra_scan_skills_rels: &[".config/opencode/skill"],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::OpenCodePlugin,
        hook_rel: Some(".config/opencode/plugins/sevo-memory.js"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".config/opencode/AGENTS.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::OpenCodeJson,
        mcp_rel: Some(".config/opencode/opencode.json"),
        notes: "通过独立插件 sevo-memory.js 与 opencode.json mcp 区块接入（兼容 skill/skills 目录）",
    },
    BuiltinAgentDef {
        id: "trae",
        label: "Trae",
        tier: 1,
        detect_rels: &[".trae"],
        skills_rel: ".trae/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::ClaudeSettings,
        hook_rel: Some(".trae/hooks.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".trae/rules/sevo-memory.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".trae/mcp.json"),
        notes: "兼容 Claude Hook 格式（~/.trae/hooks.json）与标准 skills/MCP 目录",
    },
    BuiltinAgentDef {
        id: "trae-cn",
        label: "Trae CN",
        tier: 1,
        detect_rels: &[".trae-cn"],
        skills_rel: ".trae-cn/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::ClaudeSettings,
        hook_rel: Some(".trae-cn/hooks.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".trae-cn/rules/sevo-memory.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".trae-cn/mcp.json"),
        notes: "Trae 国内版配置目录（~/.trae-cn）全能力适配",
    },
    BuiltinAgentDef {
        id: "zcode",
        label: "ZCode",
        tier: 1,
        detect_rels: &[".zcode", ".zcode/cli/config.json"],
        skills_rel: ".zcode/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::ZCodeConfig,
        hook_rel: Some(".zcode/cli/config.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".zcode/AGENTS.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::ZCodeJson,
        mcp_rel: Some(".zcode/cli/config.json"),
        notes: "支持 ~/.zcode/cli/config.json 的 MCP 与原生 Hook 同步、~/.zcode/AGENTS.md 全局规则与 ~/.zcode/skills",
    },
    BuiltinAgentDef {
        id: "dsh",
        label: "DeepSeek Harness",
        tier: 1,
        detect_rels: &[".dsh/profiles", ".dsh/sessions", ".dsh/storages"],
        skills_rel: ".dsh/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::DshCordisPlugin,
        hook_rel: Some(".dsh/plugins/sevo-memory.mjs"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".dsh/prompt-inject.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "通过 Cordis 插件 sevo-memory.mjs 挂载自动记忆注入与采集唤醒，支持 ~/.dsh/skills 与 ~/.dsh/prompt-inject.md",
    },
    BuiltinAgentDef {
        id: "droid",
        label: "Factory Droid",
        tier: 1,
        detect_rels: &[".factory"],
        skills_rel: ".factory/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::CodexHooks,
        hook_rel: Some(".factory/hooks.json"),
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".factory/AGENTS.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".factory/mcp.json"),
        notes: "支持 ~/.factory/hooks.json、AGENTS.md、skills 与 mcp.json",
    },
    BuiltinAgentDef {
        id: "cline",
        label: "Cline",
        tier: 1,
        detect_rels: &[".cline"],
        skills_rel: ".agents/skills",
        extra_scan_skills_rels: &[".cline/skills"],
        canonical_skills_shared: true,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".cline/rules/sevo-memory.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".cline/data/settings/cline_mcp_settings.json"),
        notes: "共享 ~/.agents/skills 并盘点 ~/.cline/skills，MCP 写入 cline_mcp_settings.json",
    },
    BuiltinAgentDef {
        id: "github-copilot",
        label: "GitHub Copilot",
        tier: 1,
        detect_rels: &[".copilot"],
        skills_rel: ".copilot/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".copilot/copilot-instructions.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".copilot/mcp-config.json"),
        notes: "支持 Copilot CLI 全局 skills、copilot-instructions.md 与 mcp-config.json",
    },
    // ==================== Tier 2: 全生态主流工具（对齐 npx skills） ====================
    BuiltinAgentDef {
        id: "kiro-cli",
        label: "Kiro CLI",
        tier: 2,
        detect_rels: &[".kiro"],
        skills_rel: ".kiro/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".kiro/settings/mcp.json"),
        notes: "自动加载 ~/.kiro/skills 与 ~/.kiro/settings/mcp.json",
    },
    BuiltinAgentDef {
        id: "roo",
        label: "Roo Code",
        tier: 2,
        detect_rels: &[".roo"],
        skills_rel: ".roo/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".roo/mcp.json"),
        notes: "支持 ~/.roo/skills 与 ~/.roo/mcp.json",
    },
    BuiltinAgentDef {
        id: "goose",
        label: "Goose",
        tier: 2,
        detect_rels: &[".config/goose"],
        skills_rel: ".config/goose/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.config/goose/skills 同步分发",
    },
    BuiltinAgentDef {
        id: "amp",
        label: "Amp",
        tier: 2,
        detect_rels: &[".config/amp"],
        skills_rel: ".config/agents/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "对齐 npx skills：全局 skills 路径 ~/.config/agents/skills",
    },
    BuiltinAgentDef {
        id: "qwen-code",
        label: "Qwen Code",
        tier: 2,
        detect_rels: &[".qwen"],
        skills_rel: ".qwen/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".qwen/QWEN.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::StandardJson,
        mcp_rel: Some(".qwen/settings.json"),
        notes: "支持 ~/.qwen/skills、QWEN.md 与 settings.json mcpServers",
    },
    BuiltinAgentDef {
        id: "qoder",
        label: "Qoder",
        tier: 2,
        detect_rels: &[".qoder"],
        skills_rel: ".qoder/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.qoder/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "qoder-cn",
        label: "Qoder CN",
        tier: 2,
        detect_rels: &[".qoder-cn"],
        skills_rel: ".qoder-cn/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.qoder-cn/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "lingma",
        label: "通义灵码 (Lingma)",
        tier: 2,
        detect_rels: &[".lingma"],
        skills_rel: ".lingma/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.lingma/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "codebuddy",
        label: "CodeBuddy",
        tier: 2,
        detect_rels: &[".codebuddy"],
        skills_rel: ".codebuddy/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.codebuddy/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "continue",
        label: "Continue",
        tier: 2,
        detect_rels: &[".continue"],
        skills_rel: ".continue/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.continue/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "kilo",
        label: "Kilo Code",
        tier: 2,
        detect_rels: &[".kilo"],
        skills_rel: ".kilo/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.kilo/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "openclaw",
        label: "OpenClaw",
        tier: 2,
        detect_rels: &[".openclaw"],
        skills_rel: ".openclaw/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.openclaw/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "hermes-agent",
        label: "Hermes Agent",
        tier: 2,
        detect_rels: &[".hermes"],
        skills_rel: ".hermes/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: false,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::None,
        memory_rel: None,
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "支持 ~/.hermes/skills 全局盘点与镜像同步",
    },
    BuiltinAgentDef {
        id: "pi",
        label: "Pi / Kimi / 通用标准",
        tier: 2,
        detect_rels: &[".pi", ".kimi", ".agents/skills"],
        skills_rel: ".agents/skills",
        extra_scan_skills_rels: &[],
        canonical_skills_shared: true,
        hook_adapter: HookAdapterKind::None,
        hook_rel: None,
        memory_rule_kind: MemoryRuleKind::MarkdownFenced,
        memory_rel: Some(".pi/agent/AGENTS.md"),
        supports_native_auto_memory_toggle: false,
        mcp_adapter: McpAdapterKind::None,
        mcp_rel: None,
        notes: "代表 ~/.agents/skills 通用标准目录（覆盖 Pi / Kimi Code / Warp / Zed 等）",
    },
];

/// 按跨平台原生路径分隔符安全拼接相对路径（避免 Windows 下产出 `C:\Users\foo\.claude/skills` 这类混拼斜杠）
pub fn join_rel_path(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for seg in rel.split(['/', '\\']) {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        out.push(s);
    }
    out
}

pub fn expand_user_path(home: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return join_rel_path(home, rest);
    }
    let normalized = if cfg!(target_os = "windows") {
        trimmed.replace('/', "\\")
    } else {
        trimmed.to_string()
    };
    let p = PathBuf::from(&normalized);
    if p.is_absolute() {
        p
    } else {
        join_rel_path(home, trimmed)
    }
}

pub fn load_custom_agents(data_dir: &Path) -> Vec<CustomAgentRecord> {
    fs::read_to_string(data_dir.join(CUSTOM_AGENTS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<CustomAgentRecord>>(&s).ok())
        .unwrap_or_default()
}

pub fn save_custom_agent_record(
    data_dir: &Path,
    input: CustomAgentInput,
) -> Result<Vec<CustomAgentRecord>, String> {
    let id = input.id.trim().to_ascii_lowercase();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err("自定义 Agent ID 仅支持小写字母、数字、短横线或下划线".to_string());
    }
    if BUILTIN_AGENTS.iter().any(|b| b.id == id) {
        return Err(format!("`{id}` 为内置 Agent ID，请换一个自定义标识"));
    }
    let label = input.label.trim().to_string();
    if label.is_empty() {
        return Err("请填写自定义 Agent 显示名称".to_string());
    }
    let skills_dir = input.skills_dir.trim().to_string();
    if skills_dir.is_empty() {
        return Err("请填写该 Agent 的全局 Skills 目录路径（例如 ~/.my-agent/skills）".to_string());
    }

    let mut list = load_custom_agents(data_dir);
    let rec = CustomAgentRecord {
        id: id.clone(),
        label,
        skills_dir,
        mcp_config_path: input.mcp_config_path.trim().to_string(),
        memory_rule_path: input.memory_rule_path.trim().to_string(),
        notes: if input.notes.trim().is_empty() {
            "用户自定义扩展 Agent".to_string()
        } else {
            input.notes.trim().to_string()
        },
    };
    if let Some(pos) = list.iter().position(|c| c.id == id) {
        list[pos] = rec;
    } else {
        list.push(rec);
    }

    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(&list)
        .map_err(|e| format!("序列化自定义 Agent 失败: {e}"))?;
    fs::write(data_dir.join(CUSTOM_AGENTS_FILE), format!("{text}\n"))
        .map_err(|e| format!("保存自定义 Agent 失败: {e}"))?;
    Ok(list)
}

pub fn delete_custom_agent_record(
    data_dir: &Path,
    agent_id: &str,
) -> Result<Vec<CustomAgentRecord>, String> {
    let target = agent_id.trim().to_ascii_lowercase();
    if BUILTIN_AGENTS.iter().any(|b| b.id == target) {
        return Err("内置 Agent 不可删除".to_string());
    }
    let mut list = load_custom_agents(data_dir);
    list.retain(|c| c.id != target);
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(&list)
        .map_err(|e| format!("序列化自定义 Agent 失败: {e}"))?;
    fs::write(data_dir.join(CUSTOM_AGENTS_FILE), format!("{text}\n"))
        .map_err(|e| format!("更新自定义 Agent 失败: {e}"))?;
    Ok(list)
}

fn mcp_format_label(adapter: McpAdapterKind) -> &'static str {
    match adapter {
        McpAdapterKind::CodexToml => "toml",
        McpAdapterKind::None => "none",
        _ => "json",
    }
}

pub fn resolve_all_agents(data_dir: &Path, home: &Path) -> Vec<ResolvedAgentSpec> {
    let mut out = Vec::with_capacity(BUILTIN_AGENTS.len() + 4);

    for def in BUILTIN_AGENTS {
        let mut skills_dir = join_rel_path(home, def.skills_rel);
        let mut extra_scan_skills_dirs: Vec<PathBuf> = def
            .extra_scan_skills_rels
            .iter()
            .map(|r| join_rel_path(home, r))
            .collect();
        let mut hook_config = def.hook_rel.map(|r| join_rel_path(home, r));
        let mut mcp_config = def.mcp_rel.map(|r| join_rel_path(home, r));

        // 兼容 Antigravity IDE 常见 MCP 路径：若 `.gemini/antigravity/mcp_config.json` 已存在而 `.gemini/config/mcp_config.json` 不存在，则优先接管实际在用的那份
        if def.id == "antigravity" {
            let ide_mcp = join_rel_path(home, ".gemini/antigravity/mcp_config.json");
            let cfg_mcp = join_rel_path(home, ".gemini/config/mcp_config.json");
            if ide_mcp.is_file() && !cfg_mcp.is_file() {
                mcp_config = Some(ide_mcp);
            }
        }

        // 兼容 OpenCode 单数 skill 目录与 `.opencode/plugins` 目录
        if def.id == "opencode" {
            let singular_skill = join_rel_path(home, ".config/opencode/skill");
            if singular_skill.is_dir() && !skills_dir.is_dir() {
                let plural_skill = skills_dir;
                skills_dir = singular_skill;
                extra_scan_skills_dirs = vec![plural_skill];
            }
            let alt_plugins_dir = join_rel_path(home, ".opencode/plugins");
            let cfg_plugins_dir = join_rel_path(home, ".config/opencode/plugins");
            if alt_plugins_dir.is_dir() && !cfg_plugins_dir.is_dir() {
                hook_config = Some(alt_plugins_dir.join("sevo-memory.js"));
            }
        }

        out.push(ResolvedAgentSpec {
            id: def.id.to_string(),
            label: def.label.to_string(),
            tier: def.tier,
            is_custom: false,
            detect_paths: def
                .detect_rels
                .iter()
                .map(|r| join_rel_path(home, r))
                .collect(),
            skills_dir,
            extra_scan_skills_dirs,
            canonical_skills_shared: def.canonical_skills_shared,
            hook_adapter: def.hook_adapter,
            hook_config,
            memory_rule_kind: def.memory_rule_kind,
            memory_config: def.memory_rel.map(|r| join_rel_path(home, r)),
            supports_native_auto_memory_toggle: def.supports_native_auto_memory_toggle,
            mcp_adapter: def.mcp_adapter,
            mcp_config,
            mcp_format: mcp_format_label(def.mcp_adapter).to_string(),
            notes: def.notes.to_string(),
        });
    }

    for custom in load_custom_agents(data_dir) {
        let skills_dir = expand_user_path(home, &custom.skills_dir);
        let mcp_config = if custom.mcp_config_path.trim().is_empty() {
            None
        } else {
            Some(expand_user_path(home, &custom.mcp_config_path))
        };
        let memory_config = if custom.memory_rule_path.trim().is_empty() {
            None
        } else {
            Some(expand_user_path(home, &custom.memory_rule_path))
        };
        let mut detect_paths = vec![skills_dir.clone()];
        if let Some(parent) = skills_dir.parent() {
            if parent != home {
                detect_paths.push(parent.to_path_buf());
            }
        }
        let mcp_adapter = if mcp_config.is_some() {
            McpAdapterKind::StandardJson
        } else {
            McpAdapterKind::None
        };
        let memory_rule_kind = if memory_config.is_some() {
            MemoryRuleKind::MarkdownFenced
        } else {
            MemoryRuleKind::None
        };

        out.push(ResolvedAgentSpec {
            id: custom.id,
            label: custom.label,
            tier: 3,
            is_custom: true,
            detect_paths,
            skills_dir,
            extra_scan_skills_dirs: Vec::new(),
            canonical_skills_shared: false,
            hook_adapter: HookAdapterKind::None,
            hook_config: None,
            memory_rule_kind,
            memory_config,
            supports_native_auto_memory_toggle: false,
            mcp_adapter,
            mcp_config,
            mcp_format: mcp_format_label(mcp_adapter).to_string(),
            notes: custom.notes,
        });
    }

    out
}

pub fn resolve_agent(data_dir: &Path, home: &Path, agent_id: &str) -> Option<ResolvedAgentSpec> {
    let target = agent_id.trim().to_ascii_lowercase();
    resolve_all_agents(data_dir, home)
        .into_iter()
        .find(|a| a.id == target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sevo-catalog-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_npx_skills_stub_dir_not_detected_as_installed() {
        let home = make_temp_dir("stub-home");
        let data = make_temp_dir("stub-data");

        // 1. Empty skills stub created by npx skills (e.g. ~/.roo/skills only, no real files)
        fs::create_dir_all(home.join(".roo").join("skills")).unwrap();
        let roo = resolve_agent(&data, &home, "roo").unwrap();
        assert!(
            !roo.is_installed(),
            "empty .roo/skills stub must not be treated as installed"
        );

        // 2. Real non-skill config file under ~/.roo => installed
        fs::write(home.join(".roo").join("settings.json"), "{}").unwrap();
        assert!(roo.is_installed());

        // 3. Real non-link skill directory under ~/.kiro/skills => installed
        fs::create_dir_all(home.join(".kiro").join("skills").join("my-custom-skill")).unwrap();
        let kiro = resolve_agent(&data, &home, "kiro-cli").unwrap();
        assert!(kiro.is_installed());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&data);
    }
}
