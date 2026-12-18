import type {
  AgentHubState,
  ApproveResult,
  AutomationMode,
  AutomationRunLog,
  AutomationRuntimeState,
  AutomationSettings,
  BatchAdoptUnmanagedSkillsInput,
  BatchAdoptUnmanagedSkillsResult,
  BatchDeleteSkillsResult,
  BatchDeleteUnmanagedSkillsInput,
  BatchDeleteWorkflowSkillsInput,
  BatchSkillFailure,
  BatchUpdateExternalSkillsInput,
  BatchUpdateExternalSkillsResult,
  BootstrapPack,
  Clue,
  CurateResult,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  DiscoveredRepo,
  DropClueInput,
  EngineCooldownInfo,
  ImportFileInput,
  ImportMcpsResult,
  IngestSourceStatus,
  IngestState,
  McpServerConfigInput,
  ModelSlotTarget,
  NoteDetail,
  NoteRevision,
  NoteSummary,
  Overview,
  P2pState,
  PairingTicketInfo,
  ProjectBoundPath,
  ProjectRuleGroup,
  ProjectSpaceMode,
  ProjectSpaceRole,
  ProjectSpaceView,
  Proposal,
  PublishResult,
  RsiHealthReport,
  ScanSessionsResult,
  SelfCheckResult,
  SkillHubState,
  SkillSyncMultiResult,
  SkillSyncState,
  SyncMcpsResult,
  SyncedSkillSummary,
  SyncPeerResult,
  TeamInboxItem,
  TeamState,
  TriageResult,
  TrustedPeerView,
  UpdateExternalSkillInput,
  UpdateSkillDistributionInput,
  UpdateStateSnapshot,
  WorkflowSkillDetail,
  CustomAgentInput,
  SaveWorkflowSkillInput,
  AdoptSkillInput,
  DeleteWorkflowSkillInput,
  DeleteUnmanagedSkillInput,
  SkillDeleteResult,
  ExternalSkillOrigin,
  ExternalSkillUpdateResult,
} from './types'

let mockDismissedRsiPairs = new Set<string>()

let mockUpdateState: UpdateStateSnapshot = {
  currentVersion: '0.3.5',
  supported: true,
  isDevBuild: true,
  phase: 'idle',
  version: '',
  date: '',
  body: '',
  downloadedBytes: 0,
  totalBytes: null,
  autoDownload: true,
  autoInstall: true,
  checkedAt: null,
  attemptedAt: null,
  failures: 0,
  snoozedVersion: '',
  snoozedUntil: 0,
  skippedVersions: [],
  busyBlocked: false,
  errorReason: '',
  errorMessage: '',
  errorDetail: '',
  lastBackupPath: '',
}

let mockAgentHubState: AgentHubState = {
  sevoMcpBinary: '/Applications/Sevo.app/Contents/Resources/sevo-mcp',
  sevoMcpFound: true,
  recentHookEventCount: 3,
  lastHookEventAt: '2026-12-04 08:15:00',
  agents: [
    {
      id: 'claude',
      label: 'Claude Code',
      tier: 1,
      isCustom: false,
      installed: true,
      supportsHooks: true,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: false,
      memoryTakeoverInstalled: false,
      supportsNativeAutoMemoryToggle: true,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: false,
      existingMcpNames: [],
      skillsDir: '~/.claude/skills',
      canonicalSkillsShared: false,
      hookConfigPath: '~/.claude/settings.json',
      memoryConfigPath: '~/.claude/CLAUDE.md',
      mcpConfigPath: '~/.claude.json',
      mcpFormat: 'json',
      notes: '支持 SessionStart/PreCompact/Stop/SessionEnd 钩子与关闭原生 Auto Memory',
    },
    {
      id: 'codex',
      label: 'Codex CLI',
      tier: 1,
      isCustom: false,
      installed: true,
      supportsHooks: true,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: true,
      memoryTakeoverInstalled: true,
      supportsNativeAutoMemoryToggle: false,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: true,
      existingMcpNames: ['sevo'],
      skillsDir: '~/.agents/skills',
      canonicalSkillsShared: true,
      hookConfigPath: '~/.codex/hooks.json',
      memoryConfigPath: '~/.codex/AGENTS.md',
      mcpConfigPath: '~/.codex/config.toml',
      mcpFormat: 'toml',
      notes: 'MCP 用 toml_edit 无损更新 config.toml；共享 ~/.agents/skills',
    },
    {
      id: 'antigravity',
      label: 'Antigravity',
      tier: 1,
      isCustom: false,
      installed: true,
      supportsHooks: true,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: false,
      memoryTakeoverInstalled: false,
      supportsNativeAutoMemoryToggle: false,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: false,
      existingMcpNames: ['screeps-assistant'],
      skillsDir: '~/.gemini/config/skills',
      canonicalSkillsShared: false,
      hookConfigPath: '~/.gemini/config/hooks.json',
      memoryConfigPath: '~/.gemini/GEMINI.md',
      mcpConfigPath: '~/.gemini/config/mcp_config.json',
      mcpFormat: 'json',
      notes: '全局 Skills 读取 ~/.gemini/config/skills；钩子写独立命名块 sevo-memory',
    },
    {
      id: 'cursor',
      label: 'Cursor',
      tier: 1,
      isCustom: false,
      installed: false,
      supportsHooks: true,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: false,
      memoryTakeoverInstalled: false,
      supportsNativeAutoMemoryToggle: false,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: false,
      existingMcpNames: [],
      skillsDir: '~/.cursor/skills',
      canonicalSkillsShared: false,
      hookConfigPath: '~/.cursor/hooks.json',
      memoryConfigPath: '~/.cursor/rules/sevo-memory.mdc',
      mcpConfigPath: '~/.cursor/mcp.json',
      mcpFormat: 'json',
      notes: '支持 stop 钩子、~/.cursor/skills 与 ~/.cursor/mcp.json',
    },
    {
      id: 'windsurf',
      label: 'Windsurf',
      tier: 1,
      isCustom: false,
      installed: false,
      supportsHooks: false,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: false,
      memoryTakeoverInstalled: false,
      supportsNativeAutoMemoryToggle: false,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: false,
      existingMcpNames: [],
      skillsDir: '~/.codeium/windsurf/skills',
      canonicalSkillsShared: false,
      hookConfigPath: '',
      memoryConfigPath: '~/.codeium/windsurf/memories/global_rules.md',
      mcpConfigPath: '~/.codeium/windsurf/mcp_config.json',
      mcpFormat: 'json',
      notes: '支持 Windsurf global_rules.md 围栏接管与 mcp_config.json',
    },
    {
      id: 'opencode',
      label: 'OpenCode',
      tier: 1,
      isCustom: false,
      installed: true,
      supportsHooks: true,
      supportsMemoryTakeover: true,
      supportsMcp: true,
      hookInstalled: false,
      memoryTakeoverInstalled: false,
      supportsNativeAutoMemoryToggle: false,
      nativeAutoMemoryDisabled: false,
      sevoMcpConnected: false,
      existingMcpNames: [],
      skillsDir: '~/.config/opencode/skills',
      canonicalSkillsShared: false,
      hookConfigPath: '~/.config/opencode/plugins/sevo-memory.js',
      memoryConfigPath: '~/.config/opencode/AGENTS.md',
      mcpConfigPath: '~/.config/opencode/opencode.json',
      mcpFormat: 'json',
      notes: '通过独立插件 sevo-memory.js 与 opencode.json mcp 区块接入',
    },
  ],
  mcpServers: [
    {
      id: 'sevo',
      transport: 'stdio',
      command: '/Applications/Sevo.app/Contents/Resources/sevo-mcp',
      args: [],
      url: '',
      env: {},
      headers: {},
      enabled: true,
      targetAgents: ['codex'],
      builtinSevo: true,
      description: 'Sevo 本地知识工作台只读检索、线索沉淀与提案提交服务',
    },
  ],
}

const EMPTY_EXTERNAL_ORIGIN: ExternalSkillOrigin = {
  isExternal: false,
  sourceKind: '',
  sourceLabel: '',
  repoUrl: '',
  sourceDetail: '',
  canUpdate: false,
  updateMethod: '',
  collectionKey: '',
  collectionLabel: '',
  collectionKind: '',
}

const mockUpdatedExternalSlugs = new Set<string>()

const mockSkillContents: Record<string, string> = {
  'release-desktop-app': `---
name: release-desktop-app
description: "打包并发布桌面端签名安装包前的版本校验与构建检查流程"
---

# 桌面端打包发布检查

## 适用场景
- 准备发布新版本桌面安装包或更新 CHANGELOG.md 前执行。

## 执行步骤
1. 核对根目录 CHANGELOG.md 是否已补充对应版本中文日志。
2. 运行前端类型检查与构建：\`pnpm exec tsc --noEmit && pnpm build\`。
3. 运行后端全量单测与二进制编译检查：\`cargo test && cargo check --bins\`。
`,
  'agent-browser': `---
name: agent-browser
description: "Browser automation CLI for AI agents to navigate pages, inspect DOM, and capture screenshots"
---

# agent-browser

由外部安装器维护的浏览器自动化 Skill，Sevo 仅只读读取外部原目录并单向分发至其他勾选的 Harness。

## 常用命令
- \`agent-browser open https://example.com\`
- \`agent-browser snapshot -i\`
- \`agent-browser screenshot page.png\`

## 更新说明
- 支持在 Sevo 中手动一键更新原目录并自动重推跨端副本。
`,
  'git-deploy-skill': `---
name: git-deploy-skill
description: "独立 Git 仓库维护的多环境发布检查清单，支持快进拉取更新"
---

# git-deploy-skill

由独立 Git 仓库维护的外部工作流 Skill，Sevo 仅只读读取该仓库并单向分发至其他勾选的 Harness。

## 检查步骤
1. 核对目标环境构建产物与签名校验结果。
2. 确认回滚脚本与健康检查地址均可用。
`,
  'vercel-composition-patterns': `---
name: vercel-composition-patterns
description: "Composable React component patterns and slot architecture guidelines"
---

# vercel-composition-patterns

由外部代码仓维护的 React 组合模式参考技能，通过 Sevo 单向分发至多端 Harness。

## 核心原则
1. 优先使用显式组合替代过度布尔属性。
2. 保持受控与非受控状态边界清晰。
`,
  'vercel-nextjs-app-router': `---
name: vercel-nextjs-app-router
description: "Next.js App Router server components, caching, and streaming best practices"
---

# vercel-nextjs-app-router

由外部代码仓维护的 App Router 服务端组件与流式渲染实践指南。
`,
  'vercel-web-design-guidelines': `---
name: vercel-web-design-guidelines
description: "Web UI layout, typography, accessibility, and motion quality checklist"
---

# vercel-web-design-guidelines

由外部代码仓维护的 Web 界面排版、无障碍与视觉一致性审查清单。
`,
}

let mockSkillHubState: SkillHubState = {
  canonicalDir: '~/.sevo/skills',
  projectIndexEnabled: true,
  projectIndexTargetAgents: ['codex', 'antigravity', 'claude'],
  lastSyncedAt: '2026-12-10 10:30:00',
  agentTargets: mockAgentHubState.agents.map((a) => ({
    id: a.id,
    label: a.label,
    tier: a.tier,
    isCustom: a.isCustom,
    installed: a.installed,
    skillsDir: a.skillsDir,
    canonicalSkillsShared: a.canonicalSkillsShared,
    managedWorkflowCount: a.installed ? 3 : 0,
    projectIndexCount: a.installed ? 2 : 0,
    unmanagedCount: a.id === 'codex' ? 2 : 0,
  })),
  workflowSkills: [
    {
      slug: 'release-desktop-app',
      name: 'release-desktop-app',
      description: '打包并发布桌面端签名安装包前的版本校验与构建检查流程',
      canonicalPath: '~/.sevo/skills/release-desktop-app',
      contentHash: 'own1234567890abc',
      lineCount: 28,
      extraFilesCount: 1,
      enabled: true,
      targetAgents: ['claude', 'codex', 'antigravity'],
      adoptedFrom: [],
      updatedAt: '2026-12-10 09:40:00',
      hasDrift: false,
      targetStatuses: [
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'synced',
        },
        {
          agentId: 'codex',
          agentLabel: 'Codex CLI',
          skillsDir: '~/.agents/skills',
          status: 'synced',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
      ],
      readOnly: false,
      externalSourcePath: '',
      sourceMissing: false,
      origin: { ...EMPTY_EXTERNAL_ORIGIN },
    },
    {
      slug: 'agent-browser',
      name: 'agent-browser',
      description:
        'Browser automation CLI for AI agents to navigate pages, inspect DOM trees, verify interactive flows, and capture reproducible screenshots across light and dark themes in headless Chromium.',
      canonicalPath: '~/.claude/skills/agent-browser',
      contentHash: 'ext8899aabbccdde',
      lineCount: 64,
      extraFilesCount: 2,
      enabled: true,
      targetAgents: [
        'claude',
        'codex',
        'antigravity',
        'cursor',
        'windsurf',
        'opencode',
        'cline',
        'roo',
        'copilot',
      ],
      adoptedFrom: ['~/.claude/skills/agent-browser'],
      updatedAt: '2026-12-10 10:12:00',
      hasDrift: false,
      targetStatuses: [
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'source',
        },
        {
          agentId: 'codex',
          agentLabel: 'Codex CLI',
          skillsDir: '~/.agents/skills',
          status: 'synced',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
        {
          agentId: 'cursor',
          agentLabel: 'Cursor',
          skillsDir: '~/.cursor/skills',
          status: 'synced',
        },
        {
          agentId: 'windsurf',
          agentLabel: 'Windsurf',
          skillsDir: '~/.codeium/windsurf/skills',
          status: 'synced',
        },
        {
          agentId: 'opencode',
          agentLabel: 'OpenCode',
          skillsDir: '~/.config/opencode/skills',
          status: 'synced',
        },
        {
          agentId: 'cline',
          agentLabel: 'Cline',
          skillsDir: '~/.cline/skills',
          status: 'synced',
        },
        {
          agentId: 'roo',
          agentLabel: 'Roo Code',
          skillsDir: '~/.roo/skills',
          status: 'synced',
        },
        {
          agentId: 'copilot',
          agentLabel: 'GitHub Copilot',
          skillsDir: '~/.copilot/skills',
          status: 'synced',
        },
      ],
      readOnly: true,
      externalSourcePath: '~/.claude/skills/agent-browser',
      sourceMissing: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/vercel-labs/agent-browser',
        sourceDetail: 'vercel-labs/agent-browser',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/vercel-labs/agent-browser',
        collectionLabel: 'vercel-labs/agent-browser',
        collectionKind: 'repo',
      },
    },
    {
      slug: 'vercel-composition-patterns',
      name: 'vercel-composition-patterns',
      description: 'Composable React component patterns and slot architecture guidelines',
      canonicalPath: '~/.agents/skills/vercel-composition-patterns',
      contentHash: 'vcp112233445566a',
      lineCount: 74,
      extraFilesCount: 2,
      enabled: true,
      targetAgents: ['codex', 'claude', 'antigravity'],
      adoptedFrom: ['~/.agents/skills/vercel-composition-patterns'],
      updatedAt: '2026-12-10 10:05:00',
      hasDrift: false,
      targetStatuses: [
        {
          agentId: 'codex',
          agentLabel: 'Codex CLI',
          skillsDir: '~/.agents/skills',
          status: 'source',
        },
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'synced',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
      ],
      readOnly: true,
      externalSourcePath: '~/.agents/skills/vercel-composition-patterns',
      sourceMissing: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/vercel-labs/agent-skills',
        sourceDetail: 'vercel-labs/agent-skills',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/vercel-labs/agent-skills',
        collectionLabel: 'vercel-labs/agent-skills',
        collectionKind: 'repo',
      },
    },
    {
      slug: 'vercel-nextjs-app-router',
      name: 'vercel-nextjs-app-router',
      description: 'Next.js App Router server components, caching, and streaming best practices',
      canonicalPath: '~/.agents/skills/vercel-nextjs-app-router',
      contentHash: 'vnx223344556677b',
      lineCount: 88,
      extraFilesCount: 1,
      enabled: true,
      targetAgents: ['codex', 'claude', 'antigravity', 'cursor'],
      adoptedFrom: ['~/.agents/skills/vercel-nextjs-app-router'],
      updatedAt: '2026-12-10 09:50:00',
      hasDrift: true,
      targetStatuses: [
        {
          agentId: 'codex',
          agentLabel: 'Codex CLI',
          skillsDir: '~/.agents/skills',
          status: 'source',
        },
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'synced',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
        {
          agentId: 'cursor',
          agentLabel: 'Cursor',
          skillsDir: '~/.cursor/skills',
          status: 'drifted',
        },
      ],
      readOnly: true,
      externalSourcePath: '~/.agents/skills/vercel-nextjs-app-router',
      sourceMissing: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/vercel-labs/agent-skills',
        sourceDetail: 'vercel-labs/agent-skills',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/vercel-labs/agent-skills',
        collectionLabel: 'vercel-labs/agent-skills',
        collectionKind: 'repo',
      },
    },
    {
      slug: 'vercel-web-design-guidelines',
      name: 'vercel-web-design-guidelines',
      description: 'Web UI layout, typography, accessibility, and motion quality checklist',
      canonicalPath: '~/.agents/skills/vercel-web-design-guidelines',
      contentHash: 'vwd334455667788c',
      lineCount: 56,
      extraFilesCount: 0,
      enabled: true,
      targetAgents: ['codex', 'claude', 'antigravity'],
      adoptedFrom: ['~/.agents/skills/vercel-web-design-guidelines'],
      updatedAt: '2026-12-10 09:30:00',
      hasDrift: false,
      targetStatuses: [
        {
          agentId: 'codex',
          agentLabel: 'Codex CLI',
          skillsDir: '~/.agents/skills',
          status: 'source',
        },
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'synced',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
      ],
      readOnly: true,
      externalSourcePath: '~/.agents/skills/vercel-web-design-guidelines',
      sourceMissing: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/vercel-labs/agent-skills',
        sourceDetail: 'vercel-labs/agent-skills',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/vercel-labs/agent-skills',
        collectionLabel: 'vercel-labs/agent-skills',
        collectionKind: 'repo',
      },
    },
    {
      slug: 'git-deploy-skill',
      name: 'git-deploy-skill',
      description: '独立 Git 仓库维护的多环境发布检查清单，支持快进拉取更新',
      canonicalPath: '~/.claude/skills/git-deploy-skill',
      contentHash: 'git554433221100f',
      lineCount: 48,
      extraFilesCount: 1,
      enabled: true,
      targetAgents: ['claude', 'antigravity'],
      adoptedFrom: ['~/.claude/skills/git-deploy-skill'],
      updatedAt: '2026-12-09 18:20:00',
      hasDrift: false,
      targetStatuses: [
        {
          agentId: 'claude',
          agentLabel: 'Claude Code',
          skillsDir: '~/.claude/skills',
          status: 'source',
        },
        {
          agentId: 'antigravity',
          agentLabel: 'Antigravity',
          skillsDir: '~/.gemini/config/skills',
          status: 'synced',
        },
      ],
      readOnly: true,
      externalSourcePath: '~/.claude/skills/git-deploy-skill',
      sourceMissing: false,
      origin: {
        isExternal: true,
        sourceKind: 'git_repo',
        sourceLabel: 'Git 仓库',
        repoUrl: 'https://github.com/acme/git-deploy-skill',
        sourceDetail: 'acme/git-deploy-skill',
        canUpdate: true,
        updateMethod: 'git_ff',
        collectionKey: 'repo:github.com/acme/git-deploy-skill',
        collectionLabel: 'acme/git-deploy-skill',
        collectionKind: 'repo',
      },
    },
  ],
  unmanagedSkills: [
    {
      slug: 'lark-doc',
      name: 'lark-doc',
      description: '读取、检索与编辑云文档及知识库目录，支持 Markdown 双向转换与权限核对。',
      hasDuplicate: true,
      hasDrift: true,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
        sourceDetail: 'open.feishu.cn',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'well-known:open.feishu.cn',
        collectionLabel: 'open.feishu.cn',
        collectionKind: 'well_known',
      },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/lark-doc',
          skillFilePath: '~/.agents/skills/lark-doc/SKILL.md',
          contentHash: 'larkdoc_v2_a1b2c3',
          lineCount: 112,
          extraFilesCount: 3,
          description: '读取、检索与编辑云文档及知识库目录，支持 Markdown 双向转换与权限核对。',
          updatedAt: '2026-12-10 11:05',
          preview: '---\nname: lark-doc\ndescription: Cloud document and wiki operations\n---\n\n# lark-doc\n1. Search wiki nodes\n2. Read and patch blocks',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
        {
          agentIds: ['claude'],
          agentLabels: ['Claude Code'],
          dirPath: '~/.claude/skills/lark-doc',
          skillFilePath: '~/.claude/skills/lark-doc/SKILL.md',
          contentHash: 'larkdoc_v2_a1b2c3',
          lineCount: 112,
          extraFilesCount: 3,
          description: '读取、检索与编辑云文档及知识库目录，支持 Markdown 双向转换与权限核对。',
          updatedAt: '2026-12-10 11:05',
          preview: '---\nname: lark-doc\ndescription: Cloud document and wiki operations\n---\n\n# lark-doc\n1. Search wiki nodes\n2. Read and patch blocks',
          isSymlink: true,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
        {
          agentIds: ['cursor'],
          agentLabels: ['Cursor'],
          dirPath: '~/.cursor/skills/lark-doc',
          skillFilePath: '~/.cursor/skills/lark-doc/SKILL.md',
          contentHash: 'larkdoc_v1_old987',
          lineCount: 96,
          extraFilesCount: 2,
          description: '读取、检索与编辑云文档及知识库目录，支持 Markdown 双向转换与权限核对。',
          updatedAt: '2026-12-08 18:40',
          preview: '---\nname: lark-doc\ndescription: Cloud document operations v1\n---\n\n# lark-doc\n1. Read legacy doc blocks',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
      ],
    },
    {
      slug: 'lark-im',
      name: 'lark-im',
      description: '查询群组会话、检索消息记录与发送结构化通知卡片。',
      hasDuplicate: true,
      hasDrift: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
        sourceDetail: 'open.feishu.cn',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'well-known:open.feishu.cn',
        collectionLabel: 'open.feishu.cn',
        collectionKind: 'well_known',
      },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/lark-im',
          skillFilePath: '~/.agents/skills/lark-im/SKILL.md',
          contentHash: 'larkim_v1_112233',
          lineCount: 84,
          extraFilesCount: 2,
          description: '查询群组会话、检索消息记录与发送结构化通知卡片。',
          updatedAt: '2026-12-10 11:00',
          preview: '---\nname: lark-im\ndescription: Group chat and message lookup\n---\n\n# lark-im',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
        {
          agentIds: ['claude'],
          agentLabels: ['Claude Code'],
          dirPath: '~/.claude/skills/lark-im',
          skillFilePath: '~/.claude/skills/lark-im/SKILL.md',
          contentHash: 'larkim_v1_112233',
          lineCount: 84,
          extraFilesCount: 2,
          description: '查询群组会话、检索消息记录与发送结构化通知卡片。',
          updatedAt: '2026-12-10 11:00',
          preview: '---\nname: lark-im\ndescription: Group chat and message lookup\n---\n\n# lark-im',
          isSymlink: true,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
      ],
    },
    {
      slug: 'lark-calendar',
      name: 'lark-calendar',
      description: '查看日程空闲时段、创建会议日程与同步参会人状态。',
      hasDuplicate: true,
      hasDrift: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
        sourceDetail: 'open.feishu.cn',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'well-known:open.feishu.cn',
        collectionLabel: 'open.feishu.cn',
        collectionKind: 'well_known',
      },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/lark-calendar',
          skillFilePath: '~/.agents/skills/lark-calendar/SKILL.md',
          contentHash: 'larkcal_v1_445566',
          lineCount: 68,
          extraFilesCount: 1,
          description: '查看日程空闲时段、创建会议日程与同步参会人状态。',
          updatedAt: '2026-12-10 10:55',
          preview: '---\nname: lark-calendar\ndescription: Calendar schedule lookup\n---\n\n# lark-calendar',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
        {
          agentIds: ['antigravity'],
          agentLabels: ['Antigravity'],
          dirPath: '~/.gemini/config/skills/lark-calendar',
          skillFilePath: '~/.gemini/config/skills/lark-calendar/SKILL.md',
          contentHash: 'larkcal_v1_445566',
          lineCount: 68,
          extraFilesCount: 1,
          description: '查看日程空闲时段、创建会议日程与同步参会人状态。',
          updatedAt: '2026-12-10 10:55',
          preview: '---\nname: lark-calendar\ndescription: Calendar schedule lookup\n---\n\n# lark-calendar',
          isSymlink: true,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
      ],
    },
    {
      slug: 'lark-base',
      name: 'lark-base',
      description: '查询多维表格数据表结构、筛选记录与批量更新字段。',
      hasDuplicate: false,
      hasDrift: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
        sourceDetail: 'open.feishu.cn',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'well-known:open.feishu.cn',
        collectionLabel: 'open.feishu.cn',
        collectionKind: 'well_known',
      },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/lark-base',
          skillFilePath: '~/.agents/skills/lark-base/SKILL.md',
          contentHash: 'larkbase_v1_778899',
          lineCount: 78,
          extraFilesCount: 2,
          description: '查询多维表格数据表结构、筛选记录与批量更新字段。',
          updatedAt: '2026-12-10 10:50',
          preview: '---\nname: lark-base\ndescription: Bitable records query and update\n---\n\n# lark-base',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://open.feishu.cn/.well-known/skills/index.json',
            sourceDetail: 'open.feishu.cn',
            canUpdate: true,
            updateMethod: 'skills_cli',
            collectionKey: 'well-known:open.feishu.cn',
            collectionLabel: 'open.feishu.cn',
            collectionKind: 'well_known',
          },
        },
      ],
    },
    {
      slug: 'frontend-design',
      name: 'frontend-design',
      description:
        'Create distinctive, production-grade frontend interfaces with high design quality. 适用于从零构建或深度重构桌面端与 Web 页面布局，涵盖字体层级、色彩系统、交互密度控制、深浅双模式一致性、响应式栅格断点与组件可访问性验收清单，避免通用模板化视觉堆砌，并在交付前结合无头浏览器截图逐项核验。',
      hasDuplicate: true,
      hasDrift: true,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/anthropics/skills',
        sourceDetail: 'anthropics/skills',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/anthropics/skills',
        collectionLabel: 'anthropics/skills',
        collectionKind: 'repo',
      },
      locations: [
        ...(
          [
            ['claude', 'Claude Code', '~/.claude/skills/frontend-design', true],
            ['codex', 'Codex CLI', '~/.agents/skills/frontend-design', false],
            ['antigravity', 'Antigravity', '~/.gemini/config/skills/frontend-design', false],
            ['cursor', 'Cursor', '~/.cursor/skills/frontend-design', true],
            ['windsurf', 'Windsurf', '~/.codeium/windsurf/skills/frontend-design', true],
            ['opencode', 'OpenCode', '~/.config/opencode/skills/frontend-design', true],
            ['cline', 'Cline', '~/.cline/skills/frontend-design', true],
            ['roo', 'Roo Code', '~/.roo/skills/frontend-design', true],
            ['copilot', 'GitHub Copilot', '~/.copilot/skills/frontend-design', true],
            ['amp', 'Amp', '~/.amp/skills/frontend-design', true],
            ['kilo', 'Kilo Code', '~/.kilo/skills/frontend-design', true],
          ] as const
        ).map(([agentId, agentLabel, dirPath, isSymlink]) => ({
          agentIds: [agentId],
          agentLabels: [agentLabel],
          dirPath,
          skillFilePath: `${dirPath}/SKILL.md`,
          contentHash: 'a7f3c1e8b20491d0',
          lineCount: 146,
          extraFilesCount: 8,
          description:
            'Create distinctive, production-grade frontend interfaces with high design quality. 适用于从零构建或深度重构桌面端与 Web 页面布局，涵盖字体层级、色彩系统、交互密度控制、深浅双模式一致性、响应式栅格断点与组件可访问性验收清单，避免通用模板化视觉堆砌，并在交付前结合无头浏览器截图逐项核验。',
          updatedAt: '2026-12-10 09:50',
          preview:
            '---\nname: frontend-design\ndescription: Create distinctive, production-grade frontend interfaces\n---\n\n# Frontend Design\n1. Define typography and spacing scale\n2. Keep information density crisp\n3. Verify light and dark mode contrast',
          isSymlink,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://github.com/anthropics/skills',
            sourceDetail: 'anthropics/skills',
            canUpdate: true,
            updateMethod: 'skills_cli',
          },
        })),
        {
          agentIds: ['factory'],
          agentLabels: ['Factory Droid'],
          dirPath: '~/.factory/skills/frontend-design',
          skillFilePath: '~/.factory/skills/frontend-design/SKILL.md',
          contentHash: 'd94e8a2c51f07b63',
          lineCount: 158,
          extraFilesCount: 9,
          description:
            'Create distinctive, production-grade frontend interfaces with high design quality. 适用于从零构建或深度重构桌面端与 Web 页面布局，涵盖字体层级、色彩系统、交互密度控制、深浅双模式一致性、响应式栅格断点与组件可访问性验收清单，避免通用模板化视觉堆砌，并在交付前结合无头浏览器截图逐项核验。',
          updatedAt: '2026-12-10 11:20',
          preview:
            '---\nname: frontend-design\ndescription: Create distinctive, production-grade frontend interfaces\n---\n\n# Frontend Design\n1. Define typography and spacing scale\n2. Keep information density crisp\n3. Verify light and dark mode contrast\n4. Factory Droid local override for token audit',
          isSymlink: false,
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://github.com/anthropics/skills',
            sourceDetail: 'anthropics/skills',
            canUpdate: true,
            updateMethod: 'skills_cli',
          },
        },
      ],
    },
    {
      slug: 'code-review-checklist',
      name: 'code-review-checklist',
      description:
        '提交前自查与跨端回归核对清单，重点检查边界错误处理、状态竞态、跨平台路径拼接与界面文案门禁。',
      hasDuplicate: true,
      hasDrift: false,
      origin: { ...EMPTY_EXTERNAL_ORIGIN },
      locations: [
        {
          agentIds: ['claude'],
          agentLabels: ['Claude Code'],
          dirPath: '~/.claude/skills/code-review-checklist',
          skillFilePath: '~/.claude/skills/code-review-checklist/SKILL.md',
          contentHash: 'crc4455667788990',
          lineCount: 68,
          extraFilesCount: 2,
          description:
            '提交前自查与跨端回归核对清单，重点检查边界错误处理、状态竞态、跨平台路径拼接与界面文案门禁。',
          updatedAt: '2026-12-09 20:15',
          preview:
            '---\nname: code-review-checklist\ndescription: Pre-commit verification checklist\n---\n\n# Code Review Checklist\n1. Check error handling\n2. Check cross-platform path normalization',
          origin: { ...EMPTY_EXTERNAL_ORIGIN },
        },
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/code-review-checklist',
          skillFilePath: '~/.agents/skills/code-review-checklist/SKILL.md',
          contentHash: 'crc4455667788990',
          lineCount: 68,
          extraFilesCount: 2,
          description:
            '提交前自查与跨端回归核对清单，重点检查边界错误处理、状态竞态、跨平台路径拼接与界面文案门禁。',
          updatedAt: '2026-12-09 20:15',
          preview:
            '---\nname: code-review-checklist\ndescription: Pre-commit verification checklist\n---\n\n# Code Review Checklist\n1. Check error handling\n2. Check cross-platform path normalization',
          origin: { ...EMPTY_EXTERNAL_ORIGIN },
        },
        {
          agentIds: ['cursor'],
          agentLabels: ['Cursor'],
          dirPath: '~/.cursor/skills/code-review-checklist',
          skillFilePath: '~/.cursor/skills/code-review-checklist/SKILL.md',
          contentHash: 'crc4455667788990',
          lineCount: 68,
          extraFilesCount: 2,
          description:
            '提交前自查与跨端回归核对清单，重点检查边界错误处理、状态竞态、跨平台路径拼接与界面文案门禁。',
          updatedAt: '2026-12-09 20:15',
          preview:
            '---\nname: code-review-checklist\ndescription: Pre-commit verification checklist\n---\n\n# Code Review Checklist\n1. Check error handling\n2. Check cross-platform path normalization',
          origin: { ...EMPTY_EXTERNAL_ORIGIN },
        },
      ],
    },
    {
      slug: 'vercel-react-best-practices',
      name: 'vercel-react-best-practices',
      description: 'React and Next.js performance optimization guidelines maintained by Vercel',
      hasDuplicate: false,
      hasDrift: false,
      origin: {
        isExternal: true,
        sourceKind: 'skills_lock',
        sourceLabel: '外部安装',
        repoUrl: 'https://github.com/vercel-labs/agent-skills',
        sourceDetail: 'vercel-labs/agent-skills',
        canUpdate: true,
        updateMethod: 'skills_cli',
        collectionKey: 'repo:github.com/vercel-labs/agent-skills',
        collectionLabel: 'vercel-labs/agent-skills',
        collectionKind: 'repo',
      },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.agents/skills/vercel-react-best-practices',
          skillFilePath: '~/.agents/skills/vercel-react-best-practices/SKILL.md',
          contentHash: 'vrb9988776655443',
          lineCount: 92,
          extraFilesCount: 3,
          description: 'React and Next.js performance optimization guidelines maintained by Vercel',
          updatedAt: '2026-12-10 08:15',
          preview: '---\nname: vercel-react-best-practices\ndescription: React and Next.js performance optimization guidelines\n---\n\n# React Best Practices\n1. Eliminate waterfalls\n2. Reduce bundle size',
          origin: {
            isExternal: true,
            sourceKind: 'skills_lock',
            sourceLabel: '外部安装',
            repoUrl: 'https://github.com/vercel-labs/agent-skills',
            sourceDetail: 'vercel-labs/agent-skills',
            canUpdate: true,
            updateMethod: 'skills_cli',
          },
        },
      ],
    },
    {
      slug: 'tscli-workbench',
      name: 'tscli-workbench',
      description: '示例：在 ~/.codex/skills 中发现的普通散落 Skill',
      hasDuplicate: false,
      hasDrift: false,
      origin: { ...EMPTY_EXTERNAL_ORIGIN },
      locations: [
        {
          agentIds: ['codex'],
          agentLabels: ['Codex CLI'],
          dirPath: '~/.codex/skills/tscli-workbench',
          skillFilePath: '~/.codex/skills/tscli-workbench/SKILL.md',
          contentHash: 'demo1234567890ab',
          lineCount: 42,
          extraFilesCount: 1,
          description: '示例：在 ~/.codex/skills 中发现的普通散落 Skill',
          updatedAt: '2026-12-08 16:40',
          preview: '---\nname: tscli-workbench\ndescription: Local helper workflow\n---\n\n# tscli-workbench\n1. Check workspace',
          origin: { ...EMPTY_EXTERNAL_ORIGIN },
        },
      ],
    },
  ],
  projectIndexSkills: [],
}

let automationSettingsDb: AutomationSettings = {
  mode: 'autonomous',
  scanIntervalMins: 15,
  autoSyncEnabled: true,
  autoSyncIntervalMins: 10,
  qualitySlots: [],
  fastSlots: [],
  maxTriageBatchesPerRun: 4,
  minCluesToCurate: 3,
  maxCurateBatchesPerRun: 2,
  maxPendingProposals: 10,
}

let engineCooldownsDb: EngineCooldownInfo[] = []

function sanitizeBrowserSlots(raw: unknown): ModelSlotTarget[] {
  if (!Array.isArray(raw)) return []
  const out: ModelSlotTarget[] = []
  const seen = new Set<string>()
  for (const item of raw) {
    const slot = item as Partial<ModelSlotTarget> | null
    const engineId = String(slot?.engineId ?? '').trim()
    if (!engineId) continue
    const model = String(slot?.model ?? '').trim()
    const reasoningEffort = String(slot?.reasoningEffort ?? '').trim()
    const key = `${engineId.toLowerCase()}::${model.toLowerCase()}`
    if (!seen.has(key)) {
      seen.add(key)
      out.push({ engineId, model, reasoningEffort })
      if (out.length >= 3) break
    }
  }
  return out
}

const automationRunLogsDb: AutomationRunLog[] = [
  {
    id: 'run-demo-autonomous-full',
    startedAt: '2026-12-09 10:15:00',
    finishedAt: '2026-12-09 10:15:18',
    trigger: 'auto',
    ok: true,
    summary: '新采 6 条 · 初筛 6 条 · 留 4 / 归 2 · 自主生效 2 项 · 待确认 1 条 · 核查消警 1 项',
    scannedAdded: 6,
    triagedKept: 4,
    triagedDismissed: 2,
    proposalsCreated: 3,
    autoAppliedCount: 2,
    gateHeldCount: 1,
    fastEngineUsed: 'codex (gpt-5.1-codex-mini)',
    qualityEngineUsed: 'claude (claude-sonnet-4-5)',
    error: '',
    steps: [
      {
        stage: 'scan',
        title: '旁路采集',
        status: 'ok',
        durationMs: 420,
        summary: '新采 6 条原始线索，来自 2 个来源',
        contextHints: ['扫描 6 个来源 · 24 个会话文件'],
        items: [
          {
            action: '新采',
            tone: 'info',
            title: 'Claude Code 会话',
            detail: '新增 4 条线索 · 扫描 14 个文件',
          },
          {
            action: '新采',
            tone: 'info',
            title: 'TSpace 会话',
            detail: '新增 2 条线索 · 扫描 10 个文件',
          },
        ],
      },
      {
        stage: 'triage',
        title: '快模型初筛',
        status: 'ok',
        durationMs: 2150,
        engineUsed: 'codex (gpt-5.1-codex-mini)',
        summary: '处理 6 条线索 · 保留 4 条 · 归档 2 条',
        contextHints: [
          '输入 6 条待初筛线索',
          '覆盖项目：桌面客户端、云端控制台、通用',
          '对照 18 篇既有笔记索引',
        ],
        items: [
          {
            action: '保留',
            tone: 'good',
            title: '桌面客户端掉线排查需核对 client_id 与重连退避上限',
            detail: '补充客户端上报标识与退避策略，跨会话高频复用',
            project: '桌面客户端',
          },
          {
            action: '保留',
            tone: 'good',
            title: '华东日志集群检索必须带 trace_id 时间窗避免全表超时',
            detail: '线上排查明确约束，关联现有日志入口笔记',
            project: '云端控制台',
          },
          {
            action: '保留',
            tone: 'good',
            title: '多端发布前固定执行构建与签名核验清单',
            detail: '多步重复发布流程，适合升格为可执行 Skill',
            project: '桌面客户端',
          },
          {
            action: '保留',
            tone: 'good',
            title: '隔离 HOME 下无头 Chrome 启动需禁用钥匙串弹窗',
            detail: '跨项目通用的 macOS 隐式环境陷阱',
            project: '通用',
          },
          {
            action: '归档',
            tone: 'neutral',
            title: '单次单测通过率播报 24/26 通过',
            detail: '单次执行过程态战报，无长期复用价值',
            project: '桌面客户端',
          },
          {
            action: '归档',
            tone: 'neutral',
            title: '已随提交修复的局部拼写错误',
            detail: '已随当前代码改动彻底根除，无需沉淀笔记',
            project: '云端控制台',
          },
        ],
      },
      {
        stage: 'audit',
        title: '近期变更复核',
        status: 'ok',
        durationMs: 1380,
        engineUsed: 'claude (claude-sonnet-4-5)',
        summary: '验证通过 1 项 · 待修订 1 项',
        contextHints: ['观察中 2 项 · 达标通过 1 项', '复核 1 条改后负反馈候选'],
        items: [
          {
            action: '通过',
            tone: 'good',
            title: '客户端上报标识说明',
            detail: '已平稳通过 3 场会话观察，未出现同类负反馈',
            project: '桌面客户端',
          },
          {
            action: '待修订',
            tone: 'info',
            title: '常用日志查询入口',
            detail: '原入口方向正确，新线索补充了时间窗前置条件',
            project: '云端控制台',
          },
        ],
      },
      {
        stage: 'curate',
        title: '主力模型提炼与合并',
        status: 'ok',
        durationMs: 8420,
        engineUsed: 'claude (claude-sonnet-4-5)',
        summary: '提炼 4 条线索 · 产出 3 项变更 · 归档 1 条',
        contextHints: [
          '带入 4 条待提炼线索',
          '涉及项目：桌面客户端、云端控制台、通用',
          '参考既有笔记：客户端上报标识说明、常用日志查询入口 等 5 篇',
          '对照 4 个托管 Skills',
        ],
        items: [
          {
            action: '合并更新',
            tone: 'good',
            title: '常用日志查询入口',
            detail: '补充华东集群 trace_id 时间窗过滤约定，避免查询超时',
            project: '云端控制台',
          },
          {
            action: '新建笔记',
            tone: 'good',
            title: 'macOS 隔离 HOME 启动无头 Chrome 避坑',
            detail: '记录 --use-mock-keychain 与 --password-store=basic 启动参数',
            project: '通用',
          },
          {
            action: '升级 Skill',
            tone: 'info',
            title: '桌面端发版与签名核验流程',
            detail: '将多步发布前校验固化为可执行工作流 Skill',
            project: '桌面客户端',
          },
          {
            action: '归档',
            tone: 'neutral',
            title: '桌面客户端掉线排查需核对 client_id 与重连退避上限',
            detail: '核心字段约定已被既有置顶笔记覆盖，避免重复微调',
            project: '桌面客户端',
          },
        ],
      },
      {
        stage: 'gate',
        title: '门禁校验与生效',
        status: 'warn',
        durationMs: 185,
        summary: '自动生效 2 项 · 安全挂起 1 项',
        contextHints: ['本轮共评估 3 条待审提案'],
        items: [
          {
            action: '生效',
            tone: 'good',
            title: '常用日志查询入口',
            detail: '修订内容已自动落盘并留存回退快照',
            project: '云端控制台',
          },
          {
            action: '生效',
            tone: 'good',
            title: 'macOS 隔离 HOME 启动无头 Chrome 避坑',
            detail: '新笔记已自动落盘并留存回退快照',
            project: '通用',
          },
          {
            action: '挂起',
            tone: 'warn',
            title: '桌面端发版与签名核验流程',
            detail: '新增工作流 Skill 涉及全局发布命令，已挂起等待人工确认',
            project: '桌面客户端',
          },
        ],
      },
      {
        stage: 'self_heal',
        title: '知识库健康核查',
        status: 'ok',
        durationMs: 3120,
        engineUsed: 'claude (claude-sonnet-4-5)',
        summary: '产出修订 1 项 · 静默消警 1 项',
        contextHints: ['健康诊断：1 项复发 · 1 项失效锚点', '命中 2 项可自愈候选'],
        items: [
          {
            action: '精简压缩',
            tone: 'good',
            title: '异步队列幂等消费规范',
            detail: '压缩冗余示例段落，正文由 820 字精炼至 460 字',
            project: '云端控制台',
          },
          {
            action: '静默消警',
            tone: 'good',
            title: '客户端上报标识说明',
            detail: '核实源码路径依然存在，已自动消除失效锚点告警',
            project: '桌面客户端',
          },
        ],
      },
    ],
  },
  {
    id: 'run-demo-fallback-switch',
    startedAt: '2026-12-09 09:30:00',
    finishedAt: '2026-12-09 09:30:14',
    trigger: 'manual',
    ok: true,
    summary: '新采 2 条 · 初筛 2 条 · 留 2 / 归 0 · 自主生效 1 项 · 主用受限已切备用',
    scannedAdded: 2,
    triagedKept: 2,
    triagedDismissed: 0,
    proposalsCreated: 1,
    autoAppliedCount: 1,
    gateHeldCount: 0,
    fastEngineUsed: 'claude (claude-haiku-4-5)',
    qualityEngineUsed: 'antigravity (gemini-2.5-pro)',
    error: '',
    steps: [
      {
        stage: 'scan',
        title: '旁路采集',
        status: 'ok',
        durationMs: 310,
        summary: '新采 2 条原始线索，来自 1 个来源',
        contextHints: ['扫描 6 个来源 · 12 个会话文件'],
        items: [
          {
            action: '新采',
            tone: 'info',
            title: 'Codex CLI 会话',
            detail: '新增 2 条线索 · 扫描 8 个文件',
          },
        ],
      },
      {
        stage: 'triage',
        title: '快模型初筛',
        status: 'ok',
        durationMs: 2890,
        engineUsed: 'claude (claude-haiku-4-5)',
        switchedFrom: 'codex (gpt-5.1-codex-mini)',
        summary: '处理 2 条线索 · 保留 2 条 · 归档 0 条',
        contextHints: ['输入 2 条待初筛线索', '覆盖项目：桌面客户端'],
        items: [
          {
            action: '保留',
            tone: 'good',
            title: 'Windows 子进程执行命令需显式隐藏控制台窗口',
            detail: '跨平台打包高频坑点，值得沉淀',
            project: '桌面客户端',
          },
          {
            action: '保留',
            tone: 'good',
            title: '软链接路径比对前先做 canonicalize 归一',
            detail: 'macOS /var 与 /private/var 路径不一致根因',
            project: '桌面客户端',
          },
        ],
      },
      {
        stage: 'curate',
        title: '主力模型提炼与合并',
        status: 'ok',
        durationMs: 7640,
        engineUsed: 'antigravity (gemini-2.5-pro)',
        switchedFrom: 'claude (claude-sonnet-4-5)',
        summary: '提炼 2 条线索 · 产出 1 项变更',
        contextHints: [
          '带入 2 条待提炼线索',
          '涉及项目：桌面客户端',
          '参考既有笔记：客户端上报标识说明',
        ],
        items: [
          {
            action: '新建笔记',
            tone: 'good',
            title: '双端路径归一与子进程无窗执行约定',
            detail: '合并 macOS 路径 canonicalize 与 Windows CREATE_NO_WINDOW 约束',
            project: '桌面客户端',
          },
        ],
      },
      {
        stage: 'gate',
        title: '门禁校验与生效',
        status: 'ok',
        durationMs: 95,
        summary: '自动生效 1 项',
        contextHints: ['本轮共评估 1 条待审提案'],
        items: [
          {
            action: '生效',
            tone: 'good',
            title: '双端路径归一与子进程无窗执行约定',
            detail: '新笔记已自动落盘并留存回退快照',
            project: '桌面客户端',
          },
        ],
      },
    ],
  },
  {
    id: 'run-demo-legacy-summary',
    startedAt: '2026-12-08 21:00:00',
    finishedAt: '2026-12-08 21:00:09',
    trigger: 'auto',
    ok: true,
    summary: '新采 3 条 · 初筛 5 条 · 留 2 / 归 3 · 自主生效 1 项',
    scannedAdded: 3,
    triagedKept: 2,
    triagedDismissed: 3,
    proposalsCreated: 1,
    autoAppliedCount: 1,
    gateHeldCount: 0,
    fastEngineUsed: 'codex (gpt-5.1-codex-mini)',
    qualityEngineUsed: 'claude (claude-sonnet-4-5)',
    error: '',
  },
]

const notesDb: NoteDetail[] = [
  {
    id: 'personal-desktop-client-client-identity',
    scope: 'personal',
    project: '桌面客户端',
    slug: 'client-identity',
    title: '客户端上报标识说明',
    content:
      '# 客户端上报标识说明\n\n排查掉线和登录异常时，先核对日志里的上报字段：\n\n- 统一使用 `client_id` 区分终端来源\n- 旧字段 `device_tag` 已废弃，不再用于新版本统计\n- 核对日志索引：`gateway-client-*`\n',
    triggerHint: '排查桌面端掉线或查询客户端上报日志字段时查阅',
    pinned: true,
    filePath: '.sevo/personal/desktop-client/client-identity.md',
    version: 1,
    updatedAt: '2026-12-02 10:00:00',
    hitCount: 3,
    exposedCount: 5,
    lastHitAt: '2026-12-02 14:20:00',
    lifecycle: 'preference',
    status: 'active',
  },
  {
    id: 'personal-cloud-console-elk-domains',
    scope: 'personal',
    project: '云端控制台',
    slug: 'elk-domains',
    title: '常用日志查询入口',
    content:
      '# 常用日志查询入口\n\n排查多区域与异步订单问题时，按环境选择对应入口：\n\n- 主集群正式环境：`logs.internal.example`\n- 旧版备用入口：`legacy-logs.internal.example`（历史兼容说明，遇到超时可切换）\n- 华东集群环境：`logs-east.internal.example`\n- 华西集群环境：`logs-west.internal.example`\n',
    triggerHint: '排查多区域异步订单日志、选择对应集群查询入口时阅读',
    pinned: false,
    filePath: '.sevo/personal/cloud-console/elk-domains.md',
    version: 1,
    updatedAt: '2026-12-02 10:00:00',
    hitCount: 0,
    exposedCount: 6,
    lastHitAt: '',
    lifecycle: 'long_term',
    status: 'active',
  },
  {
    id: 'personal-mobile-app-gray-release-check',
    scope: 'personal',
    project: '移动端 App',
    slug: 'gray-release-check',
    title: '灰度上线临时核查步骤',
    content:
      '# 灰度上线临时核查步骤\n\n每次发版后需人工打开后台逐项核对以下指标：\n\n1. 进入日志平台筛选 `app_version`\n2. 手动对比近 30 分钟错误率与崩溃率\n3. 确认无批量 `401` 掉线告警后通知群里放量\n',
    triggerHint: '移动端灰度发版或检查批量 401 掉线告警时阅读',
    pinned: false,
    filePath: '.sevo/personal/mobile-app/gray-release-check.md',
    version: 1,
    updatedAt: '2026-12-02 10:00:00',
    hitCount: 0,
    exposedCount: 26,
    lastHitAt: '',
    lifecycle: 'short_term',
    status: 'dormant',
  },
  {
    id: 'team-desktop-client-ws-error-codes',
    scope: 'team',
    project: '桌面客户端',
    slug: 'ws-error-codes',
    title: 'WebSocket 常见错误码对照',
    content:
      '# WebSocket 常见错误码对照\n\n- `4001`：登录态过期，需重新扫码\n- `4003`：同一账号在其他设备抢占登录\n- `4008`：心跳超时，检查本地代理或休眠策略\n',
    triggerHint: '排查 WebSocket 断连错误码（4001/4003/4008）时阅读',
    pinned: false,
    filePath: '.sevo/team/desktop-client/ws-error-codes.md',
    version: 1,
    updatedAt: '2026-12-02 10:00:00',
    hitCount: 0,
    lastHitAt: '',
    lifecycle: 'long_term',
    status: 'active',
  },
]

const proposalsDb: Proposal[] = [
  {
    id: 'prop-client-identity',
    kind: '修正',
    title: '桌面客户端与移动端上报标识分开写',
    project: '桌面客户端',
    targetNoteId: 'personal-desktop-client-client-identity',
    targetFilePath: '.sevo/personal/desktop-client/client-identity.md',
    sourceContext:
      '排查移动端掉线工单时，按笔记里的 client_id 未查到记录；核对源码后确认 PC 端用 pc_client_id，移动端用 mobile_device_id。',
    beforeText: '- 统一使用 `client_id` 区分终端来源',
    afterText:
      '- PC 端日志请筛选 `pc_client_id`（对应前端采集模块中的 PC 上报逻辑，详见 `src/main/telemetry.ts`）\n- 移动端日志请筛选 `mobile_device_id`（移动端使用独立上报通道，排查时请勿与 PC 字段混查）',
    triggerHint: '排查 PC 或移动端掉线工单、核对上报设备标识字段时阅读',
    status: 'pending',
    rejectReason: null,
    revisionCount: 0,
    createdAt: '2026-12-02 10:00:00',
    summaryPoints: [
      '区分 PC 端 `pc_client_id` 与移动端 `mobile_device_id` 上报字段',
      '补充 `src/main/telemetry.ts` 源码定位锚点，避免排查混查',
    ],
    originLabel: 'Harness 主动上报',
    sourceClues: [],
  },
  {
    id: 'prop-remove-old-domain',
    kind: '清理',
    title: '移除已停用的旧域名排查说明',
    project: '云端控制台',
    targetNoteId: 'personal-cloud-console-elk-domains',
    targetFilePath: '.sevo/personal/cloud-console/elk-domains.md',
    sourceContext:
      '同事按笔记访问 legacy-logs.internal.example 持续超时；运维确认该旧域名上月已下线，移除避免误导。',
    beforeText: '- 旧版备用入口：`legacy-logs.internal.example`（历史兼容说明，遇到超时可切换）',
    afterText: '',
    triggerHint: '查询多区域订单日志并选择正确日志集群域名时阅读',
    status: 'pending',
    rejectReason: null,
    revisionCount: 0,
    createdAt: '2026-12-02 10:00:00',
    summaryPoints: [
      '移除已下线域名 `legacy-logs.internal.example` 排查条目',
    ],
    originLabel: 'Harness 提交',
    sourceClues: [],
  },
  {
    id: 'prop-gray-script',
    kind: '修正',
    title: '灰度上线核查查询固化为命令',
    project: '移动端 App',
    targetNoteId: 'personal-mobile-app-gray-release-check',
    targetFilePath: '.sevo/personal/mobile-app/gray-release-check.md',
    sourceContext:
      '本周连续 3 次发版都在手工筛选 app_version 并统计 401；将固定查询固化为单条核查命令。',
    beforeText:
      '1. 进入日志平台筛选 `app_version`\n2. 手动对比近 30 分钟错误率与崩溃率\n3. 确认无批量 `401` 掉线告警后通知群里放量',
    afterText:
      '发版后执行一键核查脚本检查最近 30 分钟的错误率、崩溃率与 401 告警情况：\n```bash\npnpm check:gray --version <版本号> --window 30m\n```\n当脚本返回错误率低于 0.5% 且无批量 401 掉线记录时，即可通知群内继续放量。',
    triggerHint: '移动端灰度发版执行一键错误率与 401 核查命令时阅读',
    status: 'pending',
    rejectReason: null,
    revisionCount: 0,
    createdAt: '2026-12-02 10:00:00',
  },
]

const cluesDb: Clue[] = [
  {
    id: 'clue-tspace-demo-1',
    source: 'tspace',
    canonicalThreadId: 'e53ef675-fb5a-4f10-811a-0001',
    projectPath: 'E:\\workspace\\work\\desktop-client',
    project: '桌面客户端',
    signalKind: '用户纠正',
    title: '用户纠正：PC 客户端重连超时应查 ws_heartbeat_timeout 而非 http_timeout',
    summary: '用户在排查掉线工单时纠正了旧日志字段名，明确 PC 端心跳超时字段为 ws_heartbeat_timeout。',
    anchors: ['src/main/ws/heartbeat.ts', 'gateway-client-*', 'ws_heartbeat_timeout'],
    snippet: '[用户纠正]\n不对，PC 端掉线超时不是查 http_timeout，应该是 ws_heartbeat_timeout，看 src/main/ws/heartbeat.ts。\n\n[助手结论]\n已核对 src/main/ws/heartbeat.ts，PC 端 WebSocket 心跳超时事件固定上报 ws_heartbeat_timeout。',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 18:10:00',
  },
  {
    id: 'clue-cursor-demo-2',
    source: 'cursor',
    canonicalThreadId: 'cursor-comp-9012',
    projectPath: 'E:\\workspace\\work\\sevo',
    project: 'Sevo',
    signalKind: '踩坑排障',
    title: '排障修复：Cursor 新版 state.vscdb 必须用 bubbleId 前缀范围索引读取',
    summary: '连续 2 次按 fullConversationHeadersOnly 读取返回空数组后，改用 cursorDiskKV 主键前缀范围查询成功提取全部气泡。',
    anchors: ['src-tauri/src/collector.rs', 'cursorDiskKV', 'composerHeaders'],
    snippet: '[连续报错(2次)]\ncursor_tool: fullConversationHeadersOnly returned []\ncursor_tool: LIKE query timed out on 1.97GB state.vscdb\n\n[最终修复]\n改为 SELECT key, value FROM cursorDiskKV WHERE key >= \'bubbleId:\' || ?1 || \':\' AND key < \'bubbleId:\' || ?1 || \';\' 命中主键 B-tree 索引，毫秒级返回。',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 18:25:00',
  },
  {
    id: 'clue-codex-demo-3',
    source: 'codex',
    canonicalThreadId: 'codex-sess-7741',
    projectPath: 'E:\\workspace\\work\\cloud-console',
    project: '云端控制台',
    signalKind: '踩坑排障',
    title: '排障修复：批量订单导出偶发 504 需检查 logs-east 慢查询索引',
    summary: '连续 2 次导出接口压测超时后定位到缺失分片时间范围条件，补齐日期范围后恢复 300ms 内响应。',
    anchors: ['src/services/orderExport.ts', 'logs-east.internal.example'],
    snippet: '[连续报错(2次)]\ncodex_cmd: Process exited with code 1 (504 Gateway Timeout)\n\n[最终修复]\n在 src/services/orderExport.ts 补齐默认 7 天时间窗口过滤后接口恢复正常。',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 18:40:00',
  },
  {
    id: 'clue-mcp-demo-4',
    source: 'mcp',
    canonicalThreadId: null,
    projectPath: 'E:\\workspace\\work\\mobile-app',
    project: '移动端 App',
    signalKind: '主动上报',
    title: 'iOS 后台切回前台后需延迟 500ms 再重连长连接通道',
    summary: 'iOS 刚从后台唤醒时网络栈尚未就绪，立即重连容易触发连续 401，延迟 500ms 重连可避免误判掉线。',
    anchors: ['lib/services/realtime_socket.dart', 'mobile_device_id'],
    snippet: '移动端切回前台生命周期事件监听中增加 500ms 防抖后再发起重连握手，已在线上灰度验证通过。',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 19:00:00',
  },
  {
    id: 'clue-codex-memory-demo-5',
    source: 'codex_memory',
    canonicalThreadId: 'memhash:preview-codex-memory-01',
    projectPath: 'E:\\workspace\\work\\desktop-client',
    project: '桌面客户端',
    signalKind: '外部记忆',
    title: 'Codex 记忆：桌面端打包与 IPC 调试偏好',
    summary: '新增记忆章节（E:\\workspace\\work\\desktop-client）：桌面端主进程与渲染进程通信变更后需同步更新 preload 类型声明',
    anchors: ['~/.codex/memories/MEMORY.md', 'src/preload/index.ts'],
    snippet: '[来源] Codex MEMORY.md / Task Group: 桌面端打包与 IPC 调试偏好\n\n### User preferences\n- 修改 IPC 通道后同步核对 preload 与渲染层类型定义\n\n### Reusable knowledge\n- 打包前先执行 typecheck 与单测，避免发布阶段才暴露字段不匹配',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 19:15:00',
  },
  {
    id: 'clue-repo-rules-demo-6',
    source: 'cursor_and_repo_rules',
    canonicalThreadId: 'memhash:preview-repo-rules-01',
    projectPath: 'E:\\workspace\\work\\sevo',
    project: 'Sevo',
    signalKind: '仓库规则',
    title: '仓库规则(AGENTS.md)：构建与验证命令',
    summary: '新增记忆章节：后端改动完成后需运行 cargo test 与 cargo check --bins，前端改动需通过 tsc --noEmit',
    anchors: ['AGENTS.md', 'src-tauri/src/collector.rs'],
    snippet: '[来源] AGENTS.md / 构建与验证命令\n\n```bash\n# 后端校验\ncargo test\ncargo check --bins\n```',
    status: 'pending',
    proposalId: null,
    createdAt: '2026-12-02 19:20:00',
  },
]

const curatorEnginesMock: CuratorEngineInfo[] = [
  {
    id: 'antigravity',
    label: 'Antigravity (agy)',
    protocol: 'acp',
    command: 'agy',
    args: ['acp'],
    env: {},
    model: '',
    availableModels: [],
    binaryPath: '/Users/dev/.local/bin/agy',
    available: true,
    enabled: true,
    preferred: true,
    builtin: true,
    customized: false,
    note: '标准 ACP 协议（agy acp），只读沙盒执行（预览模式）',
  },
  {
    id: 'kimi',
    label: 'Kimi Code',
    protocol: 'acp',
    command: 'kimi',
    args: ['acp'],
    env: {},
    model: 'kimi-code/k3',
    availableModels: [
      { id: 'kimi-code/kimi-for-coding', label: 'K2.8 Preview', description: '' },
      { id: 'kimi-code/k3', label: 'K3', description: '' },
      { id: 'kimi-code/k3.1-pro', label: 'K3.1 Pro', description: '' },
    ],
    binaryPath: '/Users/dev/.local/bin/kimi',
    available: true,
    enabled: true,
    preferred: false,
    builtin: true,
    customized: true,
    note: '标准 ACP 协议（kimi acp）（预览模式）',
  },
  {
    id: 'gemini',
    label: 'Gemini CLI',
    protocol: 'acp',
    command: 'gemini',
    args: ['--acp'],
    env: {},
    model: '',
    availableModels: [],
    binaryPath: '',
    available: false,
    enabled: true,
    preferred: false,
    builtin: true,
    customized: false,
    note: '本机未检测到 `gemini` · 标准 ACP 协议（gemini --acp）',
  },
  {
    id: 'opencode',
    label: 'OpenCode',
    protocol: 'acp',
    command: 'opencode',
    args: ['acp'],
    env: {},
    model: '',
    availableModels: [],
    binaryPath: '',
    available: false,
    enabled: true,
    preferred: false,
    builtin: true,
    customized: false,
    note: '本机未检测到 `opencode` · 标准 ACP 协议（opencode acp）',
  },
  {
    id: 'codex',
    label: 'Codex CLI',
    protocol: 'cli_codex',
    command: 'codex',
    args: [],
    env: {},
    model: '',
    availableModels: [
      { id: 'gpt-5.4', label: 'gpt-5.4', description: '' },
      { id: 'gpt-5.3-codex', label: 'gpt-5.3-codex', description: '' },
      { id: 'gpt-5.4-mini', label: 'gpt-5.4-mini', description: '' },
    ],
    binaryPath: '/Users/dev/.local/bin/codex',
    available: true,
    enabled: true,
    preferred: false,
    builtin: true,
    customized: false,
    note: '原生只读沙盒 · codex exec --ephemeral',
  },
  {
    id: 'claude',
    label: 'Claude Code CLI',
    protocol: 'cli_claude',
    command: 'claude',
    args: [],
    env: {},
    model: '',
    availableModels: [
      { id: 'sonnet', label: 'Claude Sonnet', description: '' },
      { id: 'opus', label: 'Claude Opus', description: '' },
      { id: 'haiku', label: 'Claude Haiku', description: '' },
    ],
    binaryPath: '',
    available: false,
    enabled: true,
    preferred: false,
    builtin: true,
    customized: false,
    note: '本机未检测到 `claude` · 原生非交互模式',
  },
]

const revisionsDb: NoteRevision[] = notesDb.map((n, i) => ({
  id: i + 1,
  noteId: n.id,
  version: n.version,
  content: n.content,
  summary: '初始版本',
  createdAt: n.updatedAt,
}))

function nowHhmm(): string {
  const d = new Date()
  const hh = String(d.getHours()).padStart(2, '0')
  const mm = String(d.getMinutes()).padStart(2, '0')
  return `${hh}:${mm}`
}

const projectSpacesDb: Array<{
  project: string
  mode: ProjectSpaceMode
  localRole: ProjectSpaceRole
  updatedAt: string
}> = [
  {
    project: '桌面客户端',
    mode: 'review',
    localRole: 'maintainer',
    updatedAt: '2026-12-03 09:00:00',
  },
]
let lastSyncedAt = nowHhmm()
let skillSyncEnabled = true
let skillLastSyncedAt = '2026-12-02 10:00:00'
let ingestLastScannedAt = '2026-12-02 19:20:00'
const disabledIngestSources = new Set<string>()
const inboxDb: TeamInboxItem[] = []

let p2pEnabled = true
let p2pLanOnly = false
let p2pDeviceName = 'Office Workstation'
const p2pLocalEndpointId = '7f3a9c12e4b8d051a2c3e4f5061728394a5b6c7d8e9f00112233445566778899'
const p2pPeersDb: TrustedPeerView[] = [
  {
    endpointId: '1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f809',
    shortId: '1a2b3c4d5e',
    deviceName: 'Home Laptop',
    role: 'personal',
    sharedProjects: [],
    addrHints: ['192.168.1.24:51420'],
    lanOnline: true,
    lastSyncedAt: '2026-12-03 09:42:00',
    lastSyncStatus: '同步完成（拉取 2 / 推送 1）',
    createdAt: '2026-12-02 10:00:00',
  },
  {
    endpointId: '9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d',
    shortId: '9c8d7e6f5a',
    deviceName: '后端同事 MacBook',
    role: 'team',
    sharedProjects: ['桌面客户端'],
    addrHints: ['10.0.12.8:51420'],
    lanOnline: false,
    lastSyncedAt: '2026-12-03 08:30:00',
    lastSyncStatus: '项目共享知识已是最新',
    createdAt: '2026-12-01 15:20:00',
  },
]

function buildMockP2pState(): P2pState {
  return {
    enabled: p2pEnabled,
    lanOnly: p2pLanOnly,
    endpointId: p2pLocalEndpointId,
    shortId: p2pLocalEndpointId.slice(0, 10),
    deviceName: p2pDeviceName,
    running: p2pEnabled,
    listenAddrs: p2pEnabled
      ? p2pLanOnly
        ? ['192.168.1.18:51420']
        : ['192.168.1.18:51420', 'https://aps1-1.relay.n0.iroh-canary.iroh.link./']
      : [],
    peers: p2pPeersDb.map((p) => ({
      ...p,
      sharedProjects: [...p.sharedProjects],
      addrHints: [...p.addrHints],
    })),
  }
}

function buildMockTeamState(): TeamState {
  const spaces: ProjectSpaceView[] = projectSpacesDb.map((sp) => ({
    project: sp.project,
    mode: sp.mode,
    localRole: sp.localRole,
    sharedNoteCount: notesDb.filter((n) => n.scope === 'team' && n.project === sp.project).length,
    queuedInboxCount: inboxDb.filter((i) => i.status === 'queued' && i.project === sp.project).length,
    memberPeerIds: p2pPeersDb
      .filter((p) => p.role === 'team' && p.sharedProjects.includes(sp.project))
      .map((p) => p.endpointId),
    updatedAt: sp.updatedAt,
  }))
  return {
    lastSyncedAt,
    teamNoteCount: notesDb.filter((n) => n.scope === 'team').length,
    spaces,
    inbox: inboxDb
      .filter((i) => i.status === 'queued')
      .map((item) => {
        const teamId = `team-${item.project}-${item.slug}`
        const existing = notesDb.find((n) => n.id === teamId)
        return {
          ...item,
          existingTitle: existing?.title ?? null,
          existingContent: existing?.content ?? null,
          existingVersion: existing?.version ?? null,
        }
      }),
  }
}

interface MockIngestSourceMeta {
  id: string
  category: 'session' | 'memory'
  label: string
  description: string
  locationHint: string
  detected: boolean
}

const mockIngestCatalog: MockIngestSourceMeta[] = [
  {
    id: 'tspace',
    category: 'session',
    label: 'TSpace 会话记录',
    description: '增量提取 TSpace 本地会话中的用户纠正与排障修复线索',
    locationHint: '~/.canvas-dev-local/data-local/agent_threads',
    detected: true,
  },
  {
    id: 'antigravity',
    category: 'session',
    label: 'Antigravity 会话日志',
    description: '增量解析 Antigravity 对话转录日志中的用户纠正与排障线索',
    locationHint: '~/.gemini/antigravity-cli/brain',
    detected: true,
  },
  {
    id: 'codex',
    category: 'session',
    label: 'Codex 终端会话',
    description: '增量读取 Codex CLI 终端会话中的工具报错修复与纠正信号',
    locationHint: '~/.codex/sessions',
    detected: true,
  },
  {
    id: 'cursor',
    category: 'session',
    label: 'Cursor 对话记录',
    description: '只读检索 Cursor 本地会话数据库中的近期对话线索',
    locationHint: '%APPDATA%\\Cursor\\User\\globalStorage\\state.vscdb',
    detected: true,
  },
  {
    id: 'zcode',
    category: 'session',
    label: 'ZCode 会话记录',
    description: '只读增量读取 ZCode 本地会话数据库中的用户纠正与工具报错修复线索',
    locationHint: '~/.zcode/cli/db/db.sqlite',
    detected: true,
  },
  {
    id: 'codex_memory',
    category: 'memory',
    label: 'Codex 长期记忆',
    description: '按任务分组与章节哈希增量采集 Codex 长期记忆与全局 AGENTS.md 规则',
    locationHint: '~/.codex/memories/MEMORY.md · ~/.codex/AGENTS.md',
    detected: true,
  },
  {
    id: 'tspace_memory',
    category: 'memory',
    label: 'TSpace 助手记忆',
    description: '采集 TSpace 助手配置中的长期记忆与主题页，自动跳过运行时快照',
    locationHint: '~/.canvas-dev-local/data-local/bots/bots.json',
    detected: true,
  },
  {
    id: 'claude_memory',
    category: 'memory',
    label: 'Claude Code 记忆与规则',
    description: '增量采集 Claude Code 全局规则、rules 目录与项目记忆文件',
    locationHint: '~/.claude/CLAUDE.md · ~/.claude/rules/*.md',
    detected: true,
  },
  {
    id: 'gemini_memory',
    category: 'memory',
    label: 'Gemini / Antigravity 全局规则',
    description: '增量采集 Gemini 全局说明与 Antigravity 自定义规则目录',
    locationHint: '~/.gemini/GEMINI.md · ~/.gemini/config/rules/*.md',
    detected: true,
  },
  {
    id: 'opencode_memory',
    category: 'memory',
    label: 'OpenCode / Pi 全局规则',
    description: '增量采集 OpenCode 与 Pi 代理的全局 AGENTS.md 规则章节',
    locationHint: '~/.config/opencode/AGENTS.md · ~/.pi/agent/AGENTS.md',
    detected: true,
  },
  {
    id: 'zcode_memory',
    category: 'memory',
    label: 'ZCode 长期记忆与规则',
    description: '增量采集 ZCode 全局 AGENTS.md 与各项目长期记忆卡片',
    locationHint: '~/.zcode/AGENTS.md · ~/.zcode/cli/memories/projects/*/memory/*.md',
    detected: true,
  },
  {
    id: 'cursor_and_repo_rules',
    category: 'memory',
    label: 'Cursor 个人记忆',
    description: '只读采集 Cursor 全局个人偏好与候选记忆',
    locationHint: 'Cursor state.vscdb',
    detected: true,
  },
]

function buildMockIngestState(): IngestState {
  const counts = new Map<string, number>()
  for (const clue of cluesDb) {
    counts.set(clue.source, (counts.get(clue.source) ?? 0) + 1)
  }
  const sources: IngestSourceStatus[] = mockIngestCatalog.map((item) => ({
    ...item,
    enabled: !disabledIngestSources.has(item.id),
    capturedCount: counts.get(item.id) ?? 0,
  }))
  return {
    lastScannedAt: ingestLastScannedAt,
    sources,
  }
}

function deriveMockTriggerHint(title: string, content: string): string {
  const firstPoint = content
    .split(/\r?\n/)
    .map((l) => l.trim())
    .find((l) => l && !l.startsWith('#') && !l.startsWith('```'))
    ?.replace(/^[-*+\d.、\s]+/, '')
    .trim()
  const raw = firstPoint ? `涉及「${title}」时阅读：${firstPoint}` : `涉及「${title}」相关开发或排查时阅读`
  return raw.length > 60 ? `${raw.slice(0, 59)}…` : raw
}

function fnv1a32Hex(input: string): string {
  let hash = 0x811c9dc5
  const bytes = new TextEncoder().encode(input)
  for (const b of bytes) {
    hash ^= b
    hash = Math.imul(hash, 0x01000193) >>> 0
  }
  return hash.toString(16).padStart(8, '0')
}

function safeMockSkillSlug(project: string): string {
  const trimmed = project.trim()
  let ascii = ''
  let prevDash = false
  let hasNonAscii = false
  for (const ch of trimmed) {
    if (/[a-zA-Z0-9]/.test(ch)) {
      ascii += ch.toLowerCase()
      prevDash = false
    } else if (/[\s_\-/\\.]/.test(ch)) {
      if (!prevDash && ascii.length > 0) {
        ascii += '-'
        prevDash = true
      }
    } else if (ch.charCodeAt(0) > 127) {
      hasNonAscii = true
      if (!prevDash && ascii.length > 0) {
        ascii += '-'
        prevDash = true
      }
    }
  }
  const clean = ascii.replace(/^-+|-+$/g, '').slice(0, 40).replace(/-+$/, '')
  if (!hasNonAscii && clean) return clean
  const hash = fnv1a32Hex(trimmed)
  return clean ? `${clean}-${hash}` : `proj-${hash}`
}

function buildMockSkillItems(): SyncedSkillSummary[] {
  const grouped = new Map<string, NoteDetail[]>()
  for (const n of notesDb) {
    const arr = grouped.get(n.project) ?? []
    arr.push(n)
    grouped.set(n.project, arr)
  }
  return Array.from(grouped.entries())
    .map(([project, list]) => {
      const skillName = `sevo-${safeMockSkillSlug(project)}`
      return {
        project,
        skillName,
        skillFilePath: `~/.agents/skills/${skillName}/SKILL.md`,
        noteCount: list.length,
        pinnedCount: list.filter((x) => x.pinned).length,
      }
    })
    .sort((a, b) => b.noteCount - a.noteCount || a.project.localeCompare(b.project))
}

interface MockProjectMapping {
  id: number
  project: string
  dirPath: string
  isGit: boolean
  createdAt: string
}

let nextMappingId = 5
const projectMappingsDb: MockProjectMapping[] = [
  {
    id: 1,
    project: '桌面客户端',
    dirPath: 'E:/workspace/work/desktop-client',
    isGit: true,
    createdAt: '2026-12-02 09:50:00',
  },
  {
    id: 2,
    project: '桌面客户端',
    dirPath: 'E:/workspace/work/shared-client-sdk',
    isGit: true,
    createdAt: '2026-12-02 09:52:00',
  },
  {
    id: 3,
    project: 'Sevo',
    dirPath: 'E:/workspace/work/sevo',
    isGit: true,
    createdAt: '2026-12-02 10:00:00',
  },
  {
    id: 4,
    project: '前端设计规范',
    dirPath: 'E:/workspace/docs/design-specs',
    isGit: false,
    createdAt: '2026-12-02 10:05:00',
  },
]

function normalizeDirPath(raw: string): string {
  const cleaned = raw.trim().replace(/^['"]|['"]$/g, '').replace(/\\/g, '/').replace(/\/+/g, '/')
  if (!cleaned) return ''
  const upperDrive = /^[a-z]:/.test(cleaned) ? cleaned[0].toUpperCase() + cleaned.slice(1) : cleaned
  if (upperDrive === '/' || /^[A-Z]:\/$/.test(upperDrive)) return upperDrive
  return upperDrive.replace(/\/+$/, '')
}

function buildRuleGroups(): ProjectRuleGroup[] {
  const byProject = new Map<string, ProjectBoundPath[]>()
  for (const m of projectMappingsDb) {
    const arr = byProject.get(m.project) ?? []
    arr.push({
      id: m.id,
      dirPath: m.dirPath,
      isGit: m.isGit,
      exists: true,
      createdAt: m.createdAt,
    })
    byProject.set(m.project, arr)
  }
  return Array.from(byProject.entries())
    .map(([project, paths]) => ({
      project,
      paths,
      identities: paths.filter((p) => p.isGit).map((p) => `github.com/demo/${p.dirPath.split('/').pop() || project}`),
      noteCount: notesDb.filter((n) => n.project === project).length,
      clueCount: cluesDb.filter((c) => c.project === project).length,
    }))
    .sort((a, b) => b.noteCount - a.noteCount || a.project.localeCompare(b.project))
}

function projectFolder(project: string): string {
  const cleaned = project
    .trim()
    .toLowerCase()
    .replace(/[\s_]+/g, '-')
    .replace(/[/\\:*?"<>|]/g, '')
    .replace(/-+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '')
  return cleaned || 'general'
}

function slugify(input: string): string {
  const cleaned = input
    .trim()
    .toLowerCase()
    .replace(/[\s_]+/g, '-')
    .replace(/[/\\:]/g, '')
    .replace(/-+/g, '-')
    .replace(/^-+|-+$/g, '')
  return cleaned || `note-${Date.now()}`
}

function stripMarkdownExt(filename: string): string {
  const base = filename.split(/[/\\]/).pop()?.trim() ?? ''
  return base.replace(/\.(markdown|md|txt)$/i, '').trim()
}

function extractImportTitle(content: string, fileStem: string): string {
  const firstLine = content.split(/\r?\n/, 1)[0] ?? ''
  if (firstLine.startsWith('# ')) {
    const heading = firstLine.slice(2).trim()
    if (heading) return heading
  }
  return fileStem || '未命名导入笔记'
}

export async function runBrowserFallback(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
  switch (cmd) {
    case 'get_overview': {
      const projectHitCounts: Record<string, number> = {}
      let totalHitCount = 0
      let activeHitNoteCount = 0
      for (const note of notesDb) {
        const hits = note.hitCount ?? 0
        totalHitCount += hits
        if (hits > 0) activeHitNoteCount += 1
        if (note.project.trim()) {
          projectHitCounts[note.project] = (projectHitCounts[note.project] ?? 0) + hits
        }
      }
      const approvedProposals = proposalsDb.filter((p) => p.status === 'approved')
      return {
        pendingCount: proposalsDb.filter((p) => p.status === 'pending').length,
        clueCount: cluesDb.filter((c) => c.status === 'pending').length,
        personalNoteCount: notesDb.filter((n) => n.scope === 'personal').length,
        teamNoteCount: notesDb.filter((n) => n.scope === 'team').length,
        lastSyncedAt,
        sharedProjectCount: projectSpacesDb.length,
        dataDir: '.sevo（浏览器预览模式）',
        mcpBinaryPath: 'sevo-mcp.exe',
        syncedSkillCount: buildMockSkillItems().length,
        sourceCursorCount: buildMockIngestState().sources.reduce((acc, s) => acc + s.capturedCount, 0),
        totalClueCount: cluesDb.length,
        dismissedClueCount: cluesDb.filter((c) => c.status === 'dismissed').length,
        activeHitNoteCount,
        totalHitCount,
        workflowSkillCount: mockSkillHubState.workflowSkills.length,
        approvedProposalCount: approvedProposals.length,
        maintenanceCount: approvedProposals.filter((p) => p.kind === '清理' || p.kind === '修正').length,
        projectHitCounts,
      } satisfies Overview
    }
    case 'list_proposals':
      return [...proposalsDb]
    case 'run_self_check': {
      const pid = String(args.proposalId)
      return {
        proposalId: pid,
        allPassed: true,
        checkedAt: '刚刚',
        items: [
          { key: 'length', label: '篇幅检查', passed: true, detail: '符合简洁标准' },
          { key: 'regression', label: '回归检查', passed: true, detail: '通过基础规范校验' },
        ],
        warnings: [],
      } satisfies SelfCheckResult
    }
    case 'approve_proposal': {
      const p = proposalsDb.find((x) => x.id === args.proposalId)!
      const nIdx = notesDb.findIndex((x) => x.id === p.targetNoteId)
      const n = nIdx >= 0 ? notesDb[nIdx] : undefined
      p.status = 'approved'
      p.appliedAt = '刚刚'
      p.gateHoldReason = ''
      p.undoneAt = ''
      p.observationStatus = ''
      p.observedSessions = 0
      p.rollbackReason = ''
      if (n && p.kind === '清理' && !p.afterText.trim()) {
        const snapshot = { ...n, version: n.version + 1, content: `已清理移除过时笔记《${n.title}》` }
        revisionsDb.unshift({
          id: revisionsDb.length + 1,
          noteId: n.id,
          version: snapshot.version,
          content: n.content,
          summary: `清理移除过时笔记：${p.title}`,
          createdAt: '刚刚',
        })
        notesDb.splice(nIdx, 1)
        return { proposal: { ...p }, updatedNote: snapshot, rebasedWithModel: false } satisfies ApproveResult
      }
      if (!n) {
        if (p.kind === '新增' || p.targetType === 'skill') {
          return {
            proposal: { ...p },
            updatedNote: {
              id: p.targetNoteId || `mock-${p.id}`,
              scope: 'personal',
              project: p.project,
              slug: p.targetSkillSlug || p.id,
              title: p.title,
              content: p.afterText,
              triggerHint: p.triggerHint,
              pinned: false,
              filePath: p.targetFilePath,
              version: 1,
              updatedAt: '刚刚',
              hitCount: 0,
              lastHitAt: '',
              lifecycle: p.lifecycle || 'long_term',
              status: 'active',
            },
            rebasedWithModel: false,
          } satisfies ApproveResult
        }
        throw new Error(`未找到笔记: ${p.targetNoteId}`)
      }
      n.content = p.beforeText
        ? n.content.replace(p.beforeText, p.afterText)
        : p.afterText
      if (p.triggerHint?.trim()) {
        n.triggerHint = p.triggerHint.trim()
      }
      n.version += 1
      revisionsDb.unshift({
        id: revisionsDb.length + 1,
        noteId: n.id,
        version: n.version,
        content: n.content,
        summary: `采纳建议：${p.title}`,
        createdAt: '刚刚',
      })
      return { proposal: { ...p }, updatedNote: { ...n }, rebasedWithModel: false } satisfies ApproveResult
    }
    case 'undo_proposal': {
      const pid = String(args.proposalId ?? '')
      const p = proposalsDb.find((x) => x.id === pid)
      if (!p || p.status !== 'approved' || p.undoneAt) {
        throw new Error('仅支持撤回已生效且尚未撤回的提案')
      }
      if (p.kind === '新增' && p.targetNoteId) {
        const idx = notesDb.findIndex((x) => x.id === p.targetNoteId)
        if (idx >= 0) notesDb.splice(idx, 1)
      } else if (p.kind === '清理' && p.targetNoteId && p.beforeText) {
        notesDb.unshift({
          id: p.targetNoteId,
          scope: 'personal',
          project: p.project,
          slug: p.targetNoteId,
          title: p.title,
          content: p.beforeText,
          triggerHint: p.triggerHint,
          pinned: false,
          filePath: p.targetFilePath,
          version: 1,
          updatedAt: '刚刚',
          hitCount: 0,
          lastHitAt: '',
          lifecycle: p.lifecycle || 'long_term',
          status: 'active',
        })
      } else if (p.targetNoteId && p.beforeText) {
        const n = notesDb.find((x) => x.id === p.targetNoteId)
        if (n) {
          n.content = p.beforeText
          n.version += 1
        }
      }
      p.status = 'undone'
      p.undoneAt = '刚刚'
      p.observationStatus = 'manual_undone'
      p.rollbackReason = ''
      return { ...p }
    }
    case 'dismiss_proposal': {
      const pid = String(args.proposalId ?? '')
      const idx = proposalsDb.findIndex((p) => p.id === pid)
      if (idx < 0) {
        throw new Error(`未找到对应建议: ${pid}`)
      }
      proposalsDb.splice(idx, 1)
      return undefined
    }
    case 'clear_approved_proposals': {
      let removed = 0
      for (let i = proposalsDb.length - 1; i >= 0; i -= 1) {
        if (proposalsDb[i].status === 'approved' || proposalsDb[i].status === 'undone') {
          proposalsDb.splice(i, 1)
          removed += 1
        }
      }
      return removed
    }
    case 'list_projects': {
      const counts = new Map<string, number>()
      const mapped = new Set<string>()
      for (const note of notesDb) {
        const proj = note.project.trim()
        if (!proj) continue
        counts.set(proj, (counts.get(proj) ?? 0) + 1)
      }
      for (const m of projectMappingsDb) {
        const proj = m.project.trim()
        if (!proj) continue
        mapped.add(proj)
        if (!counts.has(proj)) counts.set(proj, 0)
      }
      for (const clue of cluesDb) {
        const proj = clue.project.trim()
        if (!proj) continue
        if (!counts.has(proj)) counts.set(proj, 0)
      }
      return Array.from(counts.entries())
        .sort((a, b) => {
          if (b[1] !== a[1]) return b[1] - a[1]
          const ma = mapped.has(a[0]) ? 1 : 0
          const mb = mapped.has(b[0]) ? 1 : 0
          if (mb !== ma) return mb - ma
          return a[0].localeCompare(b[0])
        })
        .map(([proj]) => proj)
    }
    case 'list_project_mappings':
      return buildRuleGroups()
    case 'add_project_path': {
      const cleanProject = String(args.project ?? '').trim()
      const normPath = normalizeDirPath(String(args.dirPath ?? ''))
      if (!cleanProject) throw new Error('项目名称不能为空')
      if (!normPath) throw new Error('绑定目录路径不能为空')
      const existing = projectMappingsDb.find(
        (m) => m.dirPath.toLowerCase() === normPath.toLowerCase(),
      )
      if (existing) {
        existing.project = cleanProject
        existing.dirPath = normPath
      } else {
        projectMappingsDb.push({
          id: nextMappingId++,
          project: cleanProject,
          dirPath: normPath,
          isGit: !normPath.toLowerCase().includes('docs'),
          createdAt: '刚刚',
        })
      }
      return (
        buildRuleGroups().find((g) => g.project === cleanProject) ?? {
          project: cleanProject,
          paths: [],
          noteCount: 0,
          clueCount: 0,
        }
      )
    }
    case 'remove_project_path': {
      const id = Number(args.id)
      const idx = projectMappingsDb.findIndex((m) => m.id === id)
      if (idx < 0) throw new Error(`未找到对应项目路径绑定: ${id}`)
      projectMappingsDb.splice(idx, 1)
      return undefined
    }
    case 'rename_project': {
      const oldName = String(args.oldProject ?? '').trim()
      const newName = String(args.newProject ?? '').trim()
      if (!oldName || !newName) throw new Error('原项目名称和新项目名称均不能为空')
      if (oldName === newName) return undefined
      for (const m of projectMappingsDb) {
        if (m.project === oldName) m.project = newName
      }
      for (const n of notesDb) {
        if (n.project === oldName) {
          n.project = newName
          n.filePath = `.sevo/${n.scope}/${projectFolder(newName)}/${n.slug}.md`
        }
      }
      for (const p of proposalsDb) {
        if (p.project === oldName) p.project = newName
      }
      for (const c of cluesDb) {
        if (c.project === oldName) c.project = newName
      }
      for (const item of inboxDb) {
        if (item.project === oldName) item.project = newName
      }
      return undefined
    }
    case 'discover_git_repos': {
      const base = normalizeDirPath(String(args.rootDir ?? '')) || 'E:/workspace/work'
      const mockRepos = [
        `${base}/sevo`,
        `${base}/desktop-client`,
        `${base}/cloud-web`,
        `${base}/cloud-api`,
        `${base}/cloud-worker`,
      ]
      return mockRepos.map<DiscoveredRepo>((dirPath) => {
        const repoName = dirPath.split('/').pop() || dirPath
        const mapped =
          projectMappingsDb.find((m) => m.dirPath.toLowerCase() === dirPath.toLowerCase())
            ?.project ?? null
        return {
          dirPath,
          repoName,
          mappedProject: mapped,
          remoteIdentity: `github.com/demo/${repoName}`,
          matchedByRemote: false,
        }
      })
    }
    case 'suggest_project_organization': {
      const base = normalizeDirPath(String(args.rootDir ?? '')) || 'E:/workspace/work'
      const mockRepos = [
        `${base}/sevo`,
        `${base}/desktop-client`,
        `${base}/cloud-web`,
        `${base}/cloud-api`,
        `${base}/cloud-worker`,
      ]
      const cloudPaths = mockRepos.filter((dirPath) => {
        const name = dirPath.split('/').pop() || ''
        const mapped = projectMappingsDb.find(
          (m) => m.dirPath.toLowerCase() === dirPath.toLowerCase()
        )?.project
        return name.startsWith('cloud-') && mapped !== 'cloud'
      })
      const suggestions =
        cloudPaths.length >= 2
          ? [
              {
                action: 'bind_repos' as const,
                targetProject: 'cloud',
                sourceProjects: [],
                dirPaths: cloudPaths,
                reason: '同一产品的多端/服务仓库，建议合并管理',
              },
            ]
          : []
      return {
        engineUsed: 'browser-preview',
        summary:
          suggestions.length > 0
            ? `发现 ${suggestions.length} 组可合并的多仓库项目`
            : '当前项目与仓库映射已较清晰，暂无需要合并的项目。',
        scannedRepoCount: mockRepos.length,
        suggestions,
      }
    }
    case 'pick_directory':
      return null
    case 'delete_note': {
      const noteId = String(args.noteId ?? '')
      const idx = notesDb.findIndex((n) => n.id === noteId)
      if (idx < 0) {
        throw new Error(`未找到笔记: ${noteId}`)
      }
      if (notesDb[idx].scope !== 'personal') {
        const project = notesDb[idx].project
        if (projectSpacesDb.some((sp) => sp.project === project)) {
          throw new Error('该项目仍在共享中，请先在「设备与共享 → 项目共享」退出共享，再删除本地副本')
        }
      }
      notesDb.splice(idx, 1)
      for (let i = revisionsDb.length - 1; i >= 0; i -= 1) {
        if (revisionsDb[i].noteId === noteId) {
          revisionsDb.splice(i, 1)
        }
      }
      for (let i = inboxDb.length - 1; i >= 0; i -= 1) {
        if (inboxDb[i].noteId === noteId) {
          inboxDb.splice(i, 1)
        }
      }
      return undefined
    }
    case 'move_note_project': {
      const noteId = String(args.noteId ?? '')
      const cleanProject = String(args.project ?? '').trim()
      const note = notesDb.find((n) => n.id === noteId)
      if (!note) {
        throw new Error(`未找到笔记: ${noteId}`)
      }
      if (note.scope !== 'personal') {
        throw new Error('共享只读副本为只读笔记，不能调整项目分类')
      }
      if (!cleanProject) {
        throw new Error('目标分类不能为空')
      }
      if (note.project === cleanProject) {
        return { ...note }
      }
      const baseSlug = note.slug.trim() || slugify(note.title)
      let targetSlug = baseSlug
      let suffix = 2
      while (
        notesDb.some(
          (other) =>
            other.id !== note.id &&
            other.scope === 'personal' &&
            other.project === cleanProject &&
            other.slug === targetSlug,
        )
      ) {
        targetSlug = `${baseSlug}-${suffix}`
        suffix += 1
      }
      note.project = cleanProject
      note.slug = targetSlug
      note.filePath = `.sevo/personal/${projectFolder(cleanProject)}/${targetSlug}.md`
      note.version += 1
      note.updatedAt = '刚刚'
      revisionsDb.unshift({
        id: revisionsDb.length + 1,
        noteId: note.id,
        version: note.version,
        content: note.content,
        summary: `调整分类至「${cleanProject}」`,
        createdAt: '刚刚',
      })
      return { ...note }
    }
    case 'import_markdown_files': {
      const cleanProject = String(args.project ?? '').trim()
      if (!cleanProject) {
        throw new Error('导入目标分类不能为空')
      }
      const rawFiles = Array.isArray(args.files) ? (args.files as ImportFileInput[]) : []
      if (rawFiles.length === 0) {
        throw new Error('请至少选择一个 Markdown 文件')
      }
      const created: NoteDetail[] = []
      const folder = projectFolder(cleanProject)
      for (const file of rawFiles) {
        const normalized = String(file.content ?? '').replace(/^\uFEFF/, '')
        if (!normalized.trim()) continue
        const fileStem = stripMarkdownExt(String(file.filename ?? ''))
        const title = extractImportTitle(normalized, fileStem)
        const baseSlug = slugify(fileStem || title)
        let slug = baseSlug
        let suffix = 2
        while (
          notesDb.some(
            (n) =>
              (n.scope === 'personal' && n.project === cleanProject && n.slug === slug) ||
              n.id === `personal-${folder}-${slug}`,
          )
        ) {
          slug = `${baseSlug}-${suffix}`
          suffix += 1
        }
        const id = `personal-${folder}-${slug}`
        const detail: NoteDetail = {
          id,
          scope: 'personal',
          project: cleanProject,
          slug,
          title,
          content: normalized,
          triggerHint: deriveMockTriggerHint(title, normalized),
          pinned: false,
          filePath: `.sevo/personal/${folder}/${slug}.md`,
          version: 1,
          updatedAt: '刚刚',
          hitCount: 0,
          lastHitAt: '',
          lifecycle: 'long_term',
          status: 'active',
        }
        notesDb.unshift(detail)
        revisionsDb.unshift({
          id: revisionsDb.length + 1,
          noteId: id,
          version: 1,
          content: normalized,
          summary: '本地导入 Markdown',
          createdAt: '刚刚',
        })
        created.push({ ...detail })
      }
      if (created.length === 0) {
        throw new Error('所选文件内容均为空，未导入任何笔记')
      }
      return created
    }
    case 'reveal_in_explorer': {
      const targetPath = String(args.path ?? '').trim()
      if (!targetPath) {
        throw new Error('目标路径不能为空')
      }
      return undefined
    }
    case 'search_notes': {
      const q = String(args.query || '').trim().toLowerCase()
      const scope = args.scope ? String(args.scope) : null
      const project = args.project ? String(args.project) : null
      return notesDb
        .filter((n) => (!scope || scope === 'all' || n.scope === scope))
        .filter((n) => (!project || project === '全部' || n.project === project))
        .filter(
          (n) =>
            !q ||
            n.title.toLowerCase().includes(q) ||
            n.content.toLowerCase().includes(q) ||
            n.triggerHint.toLowerCase().includes(q),
        )
        .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt.localeCompare(a.updatedAt))
        .map<NoteSummary>((n) => ({
          id: n.id,
          scope: n.scope,
          project: n.project,
          slug: n.slug,
          title: n.title,
          excerpt: n.content.split('\n').find((l) => l && !l.startsWith('#')) || '',
          triggerHint: n.triggerHint || deriveMockTriggerHint(n.title, n.content),
          pinned: n.pinned,
          filePath: n.filePath,
          version: n.version,
          updatedAt: n.updatedAt,
          hitCount: n.hitCount ?? 0,
          exposedCount: n.exposedCount ?? 0,
          lastHitAt: n.lastHitAt ?? '',
          lifecycle: n.lifecycle ?? 'long_term',
          status: n.status ?? 'active',
        }))
    }
    case 'read_note':
      return { ...notesDb.find((n) => n.id === args.noteId)! }
    case 'toggle_note_pin': {
      const noteId = String(args.noteId ?? '')
      const n = notesDb.find((x) => x.id === noteId)
      if (!n) throw new Error(`未找到笔记: ${noteId}`)
      n.pinned = Boolean(args.pinned)
      return { ...n }
    }
    case 'set_note_status': {
      const noteId = String(args.noteId ?? '')
      const n = notesDb.find((x) => x.id === noteId)
      if (!n) throw new Error(`未找到笔记: ${noteId}`)
      const status = String(args.status ?? '').trim() === 'dormant' ? 'dormant' : 'active'
      n.status = status
      if (status === 'active') {
        n.exposedCount = 0
      }
      return { ...n }
    }
    case 'set_note_lifecycle': {
      const noteId = String(args.noteId ?? '')
      const n = notesDb.find((x) => x.id === noteId)
      if (!n) throw new Error(`未找到笔记: ${noteId}`)
      const raw = String(args.lifecycle ?? '').trim()
      n.lifecycle =
        raw === 'short_term' || raw === 'preference' || raw === 'long_term' ? raw : 'long_term'
      return { ...n }
    }
    case 'update_note_trigger': {
      const noteId = String(args.noteId ?? '')
      const n = notesDb.find((x) => x.id === noteId)
      if (!n) throw new Error(`未找到笔记: ${noteId}`)
      const hint = String(args.triggerHint ?? '').trim()
      n.triggerHint = hint || deriveMockTriggerHint(n.title, n.content)
      n.exposedCount = 0
      return { ...n }
    }
    case 'bootstrap_project': {
      const explicitProject = String(args.project ?? '').trim()
      const projectPath = normalizeDirPath(String(args.projectPath ?? ''))
      const allProjects = Array.from(new Set(notesDb.map((n) => n.project)))
      let resolvedProject = ''
      let matchedBy = 'overview'
      if (projectPath) {
        const lower = projectPath.toLowerCase()
        const hit = projectMappingsDb.find(
          (m) => lower === m.dirPath.toLowerCase() || lower.startsWith(`${m.dirPath.toLowerCase()}/`),
        )
        if (hit) {
          resolvedProject = hit.project
          matchedBy = 'mapped_path'
        } else if (explicitProject) {
          resolvedProject = explicitProject
          matchedBy = 'explicit_project'
        } else {
          const leaf = projectPath.split('/').pop() || ''
          if (leaf) {
            resolvedProject = leaf
            matchedBy = 'git_root'
          }
        }
      } else if (explicitProject) {
        resolvedProject = explicitProject
        matchedBy = 'explicit_project'
      }
      const matchedNotes = resolvedProject
        ? notesDb
            .filter((n) => n.project === resolvedProject && (n.status ?? 'active') === 'active')
            .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt.localeCompare(a.updatedAt))
        : []
      return {
        resolvedProject,
        matchedBy,
        pinnedRules: matchedNotes
          .filter((n) => n.pinned)
          .map((n) => ({
            noteId: n.id,
            title: n.title,
            triggerHint: n.triggerHint || deriveMockTriggerHint(n.title, n.content),
            digest: n.content.replace(/^# .*\n+/, '').trim().slice(0, 280),
            filePath: n.filePath,
          })),
        noteMap: matchedNotes.map((n) => ({
          noteId: n.id,
          scope: n.scope,
          title: n.title,
          triggerHint: n.triggerHint || deriveMockTriggerHint(n.title, n.content),
          filePath: n.filePath,
          pinned: n.pinned,
          updatedAt: n.updatedAt,
        })),
        allProjects,
      } satisfies BootstrapPack
    }
    case 'get_skill_sync_state': {
      const items = buildMockSkillItems()
      return {
        enabled: skillSyncEnabled,
        skillsDir: '~/.agents/skills（浏览器预览模式）',
        syncedCount: items.length,
        lastSyncedAt: skillLastSyncedAt,
        items,
      } satisfies SkillSyncState
    }
    case 'toggle_skill_sync': {
      skillSyncEnabled = Boolean(args.enabled)
      if (skillSyncEnabled) {
        skillLastSyncedAt = `2026-12-02 ${nowHhmm()}:00`
      }
      return runBrowserFallback('get_skill_sync_state')
    }
    case 'sync_all_skills': {
      skillLastSyncedAt = `2026-12-02 ${nowHhmm()}:00`
      return runBrowserFallback('get_skill_sync_state')
    }
    case 'save_note': {
      const n = notesDb.find((x) => x.id === args.noteId)!
      n.title = String(args.title)
      n.content = String(args.content)
      n.version += 1
      n.exposedCount = 0
      revisionsDb.unshift({
        id: revisionsDb.length + 1,
        noteId: n.id,
        version: n.version,
        content: n.content,
        summary: String(args.summary || '手动编辑保存'),
        createdAt: '刚刚',
      })
      return { ...n }
    }
    case 'create_note': {
      const id = `personal-${Date.now()}`
      const title = String(args.title)
      const content = String(args.content)
      const n: NoteDetail = {
        id,
        scope: 'personal',
        project: String(args.project),
        slug: `note-${Date.now()}`,
        title,
        content,
        triggerHint: deriveMockTriggerHint(title, content),
        pinned: false,
        filePath: `.sevo/personal/${Date.now()}.md`,
        version: 1,
        updatedAt: '刚刚',
        hitCount: 0,
        exposedCount: 0,
        lastHitAt: '',
        lifecycle: 'long_term',
        status: 'active',
      }
      notesDb.unshift(n)
      revisionsDb.unshift({ id: revisionsDb.length + 1, noteId: id, version: 1, content: n.content, summary: '新建笔记', createdAt: '刚刚' })
      return { ...n }
    }
    case 'list_revisions':
      return revisionsDb.filter((r) => r.noteId === args.noteId)
    case 'rollback_note': {
      const n = notesDb.find((x) => x.id === args.noteId)!
      const r = revisionsDb.find((x) => x.id === args.revisionId)!
      n.content = r.content
      n.version += 1
      revisionsDb.unshift({
        id: revisionsDb.length + 1,
        noteId: n.id,
        version: n.version,
        content: n.content,
        summary: `回滚至 v${r.version}`,
        createdAt: '刚刚',
      })
      return { ...n }
    }
    case 'promote_to_team': {
      const n = notesDb.find((x) => x.id === args.noteId)!
      let space = projectSpacesDb.find((s) => s.project === n.project)
      if (!space) {
        space = {
          project: n.project,
          mode: 'review',
          localRole: 'maintainer',
          updatedAt: '刚刚',
        }
        projectSpacesDb.unshift(space)
      }
      const item: TeamInboxItem = {
        id: `inbox-${Date.now()}`,
        noteId: n.id,
        project: n.project,
        slug: n.slug,
        title: n.title,
        content: n.content,
        summary: String(args.summary || `分享《${n.title}》到项目共享`),
        author: '我（本机）',
        status: 'queued',
        createdAt: '刚刚',
      }
      const dupIdx = inboxDb.findIndex((i) => i.noteId === n.id && i.status === 'queued')
      if (dupIdx >= 0) {
        inboxDb.splice(dupIdx, 1)
      }
      inboxDb.unshift(item)
      if (space.mode === 'peer') {
        await runBrowserFallback('publish_team_release', { project: n.project })
        return { ...item, status: 'published' }
      }
      return item
    }
    case 'get_team_state':
      return buildMockTeamState()
    case 'upsert_project_space': {
      const project = String(args.project ?? '').trim()
      const mode = String(args.mode ?? 'review').trim() === 'peer' ? 'peer' : 'review'
      const localRole =
        mode === 'peer'
          ? 'maintainer'
          : String(args.localRole ?? 'maintainer').trim() === 'member'
            ? 'member'
            : 'maintainer'
      if (!project) throw new Error('项目名称不能为空')
      const existing = projectSpacesDb.find((s) => s.project === project)
      if (existing) {
        existing.mode = mode
        existing.localRole = localRole
        existing.updatedAt = '刚刚'
      } else {
        projectSpacesDb.unshift({ project, mode, localRole, updatedAt: '刚刚' })
      }
      return buildMockTeamState()
    }
    case 'remove_project_space': {
      const project = String(args.project ?? '').trim()
      const idx = projectSpacesDb.findIndex((s) => s.project === project)
      if (idx >= 0) projectSpacesDb.splice(idx, 1)
      for (const peer of p2pPeersDb) {
        peer.sharedProjects = peer.sharedProjects.filter((p) => p !== project)
      }
      return buildMockTeamState()
    }
    case 'dismiss_team_inbox_item': {
      const inboxId = String(args.inboxId ?? '').trim()
      const idx = inboxDb.findIndex((i) => i.id === inboxId)
      if (idx >= 0) inboxDb.splice(idx, 1)
      return buildMockTeamState()
    }
    case 'check_team_sync':
      lastSyncedAt = nowHhmm()
      return buildMockTeamState()
    case 'publish_team_release': {
      const inboxIdFilter = args.inboxId ? String(args.inboxId).trim() : null
      const projectFilter = args.project ? String(args.project).trim() : null
      const matchesTarget = (i: TeamInboxItem) => {
        if (i.status !== 'queued') return false
        if (inboxIdFilter) return i.id === inboxIdFilter
        return !projectFilter || i.project === projectFilter
      }
      const queued = inboxDb.filter(matchesTarget)
      for (const item of queued) {
        const teamId = `team-${item.project}-${item.slug}`
        const existing = notesDb.find((n) => n.id === teamId)
        if (existing) {
          existing.title = item.title
          existing.content = item.content
          existing.version += 1
          existing.updatedAt = nowHhmm()
        } else {
          notesDb.unshift({
            id: teamId,
            scope: 'team',
            project: item.project,
            slug: item.slug,
            title: item.title,
            content: item.content,
            triggerHint: deriveMockTriggerHint(item.title, item.content),
            pinned: false,
            filePath: `.sevo/team/${item.slug}.md`,
            version: 1,
            updatedAt: nowHhmm(),
            hitCount: 0,
            lastHitAt: '',
            lifecycle: 'long_term',
            status: 'active',
          })
        }
      }
      for (let i = inboxDb.length - 1; i >= 0; i -= 1) {
        if (matchesTarget(inboxDb[i])) {
          inboxDb.splice(i, 1)
        }
      }
      lastSyncedAt = nowHhmm()
      return {
        releasedCount: queued.length,
        teamState: buildMockTeamState(),
      } satisfies PublishResult
    }
    case 'list_clues': {
      const status = args.status ? String(args.status) : null
      if (status && status !== 'all') {
        return cluesDb.filter((c) => c.status === status).map((c) => ({ ...c, anchors: [...c.anchors] }))
      }
      return cluesDb.map((c) => ({ ...c, anchors: [...c.anchors] }))
    }
    case 'drop_clue': {
      const input = (args.input ?? {}) as DropClueInput
      const title = String(input.title ?? '').trim()
      const summary = String(input.summary ?? '').trim()
      const anchors = Array.isArray(input.anchors)
        ? input.anchors.map((a) => String(a).trim()).filter(Boolean)
        : []
      if (!title) throw new Error('线索标题不能为空')
      if (!summary) throw new Error('线索摘要不能为空')
      if (anchors.length === 0) throw new Error('至少需要提供 1 项证据锚点')
      const created: Clue = {
        id: `clue-mcp-${Date.now()}`,
        source: 'mcp',
        canonicalThreadId: null,
        projectPath: input.projectPath ?? null,
        project: String(input.project || '通用').trim() || '通用',
        signalKind: input.signalKind || '主动上报',
        title,
        summary,
        anchors,
        snippet: String(input.snippet ?? '').trim(),
        status: 'pending',
        proposalId: null,
        createdAt: '刚刚',
      }
      cluesDb.unshift(created)
      return { ...created, anchors: [...created.anchors] }
    }
    case 'dismiss_clue': {
      const clueId = String(args.clueId ?? '')
      const target = cluesDb.find((c) => c.id === clueId)
      if (!target) {
        throw new Error(`未找到对应线索: ${clueId}`)
      }
      target.status = 'dismissed'
      return undefined
    }
    case 'clear_processed_clues': {
      let removed = 0
      for (let i = cluesDb.length - 1; i >= 0; i -= 1) {
        if (cluesDb[i].status === 'curated' || cluesDb[i].status === 'dismissed') {
          cluesDb.splice(i, 1)
          removed += 1
        }
      }
      return removed
    }
    case 'get_ingest_state':
      return buildMockIngestState()
    case 'toggle_ingest_source': {
      const sourceId = String(args.sourceId ?? '').trim().toLowerCase()
      const enabled = Boolean(args.enabled)
      if (!mockIngestCatalog.some((s) => s.id === sourceId)) {
        throw new Error(`未知的输入采集源: ${sourceId}`)
      }
      if (enabled) {
        disabledIngestSources.delete(sourceId)
      } else {
        disabledIngestSources.add(sourceId)
      }
      return buildMockIngestState()
    }
    case 'scan_sessions': {
      const reqSources = Array.isArray(args.sources) && args.sources.length > 0
        ? (args.sources as string[])
        : mockIngestCatalog.filter((s) => !disabledIngestSources.has(s.id)).map((s) => s.id)
      const addedId = `clue-antigravity-scan-${Date.now()}`
      const alreadyHasScanned = cluesDb.some((c) => c.source === 'antigravity')
      let added = 0
      if (!alreadyHasScanned && reqSources.includes('antigravity')) {
        cluesDb.unshift({
          id: addedId,
          source: 'antigravity',
          canonicalThreadId: 'ag-conv-preview-01',
          projectPath: 'E:\\workspace\\work\\sevo',
          project: 'Sevo',
          signalKind: '用户纠正',
          title: '用户纠正：Windows 启动外部 CLI 必须加 CREATE_NO_WINDOW 防黑框闪出',
          summary: '桌面端调用 agy/codex 子进程时需设置 creation_flags(0x08000000)，避免 Windows 控制台弹窗。',
          anchors: ['src-tauri/src/curator.rs', 'CREATE_NO_WINDOW'],
          snippet: '[用户纠正]\n不要直接 Command::new 就 spawn，Windows 下会闪黑框，必须加 creation_flags(0x08000000)。',
          status: 'pending',
          proposalId: null,
          createdAt: '刚刚',
        })
        added = 1
      }
      ingestLastScannedAt = `2026-12-02 ${nowHhmm()}:00`
      return {
        totalAdded: added,
        pendingClueCount: cluesDb.filter((c) => c.status === 'pending').length,
        sources: reqSources.map((src) => ({
          source: src,
          scannedFiles: src === 'cursor' ? 2 : 3,
          addedClues: src === 'antigravity' ? added : 0,
          skippedReason: null,
        })),
        scannedAt: ingestLastScannedAt,
      } satisfies ScanSessionsResult
    }
    case 'list_curator_engines':
      return curatorEnginesMock.map((e) => ({
        ...e,
        args: [...e.args],
        env: { ...e.env },
        availableModels: e.availableModels.map((m) => ({ ...m })),
      }))
    case 'save_curator_engine': {
      const cfg = args.config as CuratorEngineConfigInput
      const isHttp = cfg.protocol === 'openai_api' || cfg.protocol === 'anthropic_api'
      const existing = curatorEnginesMock.find((e) => e.id === cfg.id)
      if (existing) {
        existing.label = cfg.label
        existing.protocol = cfg.protocol
        existing.command = isHttp ? 'http' : cfg.command
        existing.args = [...cfg.args]
        existing.env = { ...cfg.env }
        existing.model = cfg.model ?? ''
        existing.baseUrl = cfg.baseUrl ?? ''
        existing.apiKey = cfg.apiKey ?? ''
        existing.binaryPath = isHttp ? (cfg.baseUrl ?? '') : (existing.binaryPath || cfg.command)
        existing.enabled = cfg.enabled
        existing.available = cfg.enabled && Boolean(existing.binaryPath)
        existing.customized = true
        existing.note = cfg.note || existing.note
      } else {
        curatorEnginesMock.push({
          id: cfg.id,
          label: cfg.label,
          protocol: cfg.protocol,
          command: isHttp ? 'http' : cfg.command,
          args: [...cfg.args],
          env: { ...cfg.env },
          model: cfg.model ?? '',
          baseUrl: cfg.baseUrl ?? '',
          apiKey: cfg.apiKey ?? '',
          availableModels: isHttp
            ? [
                { id: cfg.model || 'deepseek-chat', label: cfg.model || 'deepseek-chat', description: '' },
              ]
            : [],
          binaryPath: isHttp ? (cfg.baseUrl ?? '') : cfg.command,
          available: cfg.enabled,
          enabled: cfg.enabled,
          preferred: false,
          builtin: false,
          customized: true,
          note: cfg.note || (isHttp ? 'HTTP API 连接（预览模式）' : '自定义 ACP 引擎（预览模式）'),
        })
      }
      return curatorEnginesMock.map((e) => ({
        ...e,
        args: [...e.args],
        env: { ...e.env },
        availableModels: e.availableModels.map((m) => ({ ...m })),
      }))
    }
    case 'delete_curator_engine': {
      const targetId = String(args.engineId ?? '')
      const idx = curatorEnginesMock.findIndex((e) => e.id === targetId)
      if (idx >= 0) {
        if (curatorEnginesMock[idx].builtin) {
          curatorEnginesMock[idx].customized = false
          curatorEnginesMock[idx].model = ''
          curatorEnginesMock[idx].enabled = true
        } else {
          curatorEnginesMock.splice(idx, 1)
        }
      }
      return curatorEnginesMock.map((e) => ({
        ...e,
        args: [...e.args],
        env: { ...e.env },
        availableModels: e.availableModels.map((m) => ({ ...m })),
      }))
    }
    case 'set_default_curator_engine': {
      const targetId = String(args.engineId ?? '').trim()
      for (const e of curatorEnginesMock) {
        e.preferred = e.id === targetId && e.available
      }
      if (targetId) {
        const rest = automationSettingsDb.qualitySlots.slice(1)
        automationSettingsDb = {
          ...automationSettingsDb,
          qualitySlots: [{ engineId: targetId, model: '', reasoningEffort: '' }, ...rest].slice(0, 3),
        }
      }
      return curatorEnginesMock.map((e) => ({
        ...e,
        args: [...e.args],
        env: { ...e.env },
        availableModels: e.availableModels.map((m) => ({ ...m })),
      }))
    }
    case 'discover_curator_engine_models': {
      const targetId = String(args.engineId ?? '')
      const target = curatorEnginesMock.find((e) => e.id === targetId)
      if (!target || !target.enabled) return []
      if (target.protocol === 'acp' && target.binaryPath && target.availableModels.length === 0) {
        target.availableModels = [
          { id: `${target.id}-default`, label: `${target.label} Default`, description: '' },
          { id: `${target.id}-pro`, label: `${target.label} Pro`, description: '' },
        ]
      }
      if (
        (target.protocol === 'openai_api' || target.protocol === 'anthropic_api') &&
        target.baseUrl &&
        target.availableModels.length === 0
      ) {
        const isLocal = /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\]|0\.0\.0\.0)(:|\/|$)/i.test(
          target.baseUrl
        )
        if (!isLocal && !target.apiKey) return []
        const defaultId = target.model || 'deepseek-chat'
        target.availableModels = [{ id: defaultId, label: defaultId, description: '' }]
      }
      return target.availableModels.map((m) => ({ ...m }))
    }
    case 'test_curator_engine': {
      const targetId = String(args.engineId ?? '')
      const target = curatorEnginesMock.find((e) => e.id === targetId)
      if (!target || !target.binaryPath) {
        return {
          engineId: targetId,
          ok: false,
          protocol: target?.protocol ?? 'acp',
          binaryPath: '',
          agentName: '',
          agentVersion: '',
          currentModel: '',
          availableModels: [],
          latencyMs: 12,
          message: '预览模式：未检测到可执行文件',
        } satisfies CuratorEngineTestResult
      }
      if (target.protocol === 'acp' && target.availableModels.length === 0) {
        target.availableModels = [
          { id: `${target.id}-default`, label: `${target.label} Default`, description: '' },
          { id: `${target.id}-pro`, label: `${target.label} Pro`, description: '' },
        ]
      }
      return {
        engineId: target.id,
        ok: true,
        protocol: target.protocol,
        binaryPath: target.binaryPath,
        agentName: target.label,
        agentVersion: '1.0.0-preview',
        currentModel: target.availableModels[0]?.id ?? '',
        availableModels: target.availableModels.map((m) => ({ ...m })),
        latencyMs: 142,
        message:
          target.protocol === 'acp'
            ? `ACP v1 握手成功（${target.label}，已探测 ${target.availableModels.length} 个模型，142ms · 预览模式）`
            : `CLI 探测通过（142ms · 预览模式）`,
      } satisfies CuratorEngineTestResult
    }
    case 'curate_clues': {
      const clueIds = Array.isArray(args.clueIds) ? (args.clueIds as string[]) : null
      const engine = args.engine ? String(args.engine) : 'antigravity'
      const batch = cluesDb
        .filter((c) => c.status === 'pending' && (!clueIds || clueIds.length === 0 || clueIds.includes(c.id)))
        .slice(0, 8)
      if (batch.length === 0) {
        throw new Error('当前没有待提炼的线索')
      }
      const createdIds: string[] = []
      for (const clue of batch) {
        const pid = `prop-curated-${Date.now()}-${createdIds.length + 1}`
        proposalsDb.unshift({
          id: pid,
          kind: '新增',
          title: clue.title.replace(/^(用户纠正：|排障修复：)/, ''),
          project: clue.project,
          targetNoteId: '',
          targetFilePath: `.sevo/personal/${projectFolder(clue.project)}/${slugify(clue.title)}.md`,
          sourceContext: clue.summary,
          beforeText: '',
          afterText: `- ${clue.summary}\n- 参考锚点：${clue.anchors.map((a) => `\`${a}\``).join('、')}`,
          triggerHint: `处理「${clue.title.replace(/^(用户纠正：|排障修复：)/, '')}」相关场景时阅读`,
          status: 'pending',
          rejectReason: null,
          revisionCount: 0,
          createdAt: '刚刚',
          summaryPoints: [clue.summary],
          originLabel: `${clue.source} 会话`,
          sourceClues: [
            {
              id: clue.id,
              source: clue.source,
              sourceLabel: clue.source,
              signalKind: clue.signalKind,
              project: clue.project,
              projectPath: clue.projectPath,
              title: clue.title,
              summary: clue.summary,
              anchors: clue.anchors,
              createdAt: clue.createdAt,
            },
          ],
        })
        clue.status = 'curated'
        clue.proposalId = pid
        createdIds.push(pid)
      }
      return {
        processedCount: batch.length,
        createdProposalCount: createdIds.length,
        dismissedCount: 0,
        engineUsed: engine,
        createdProposalIds: createdIds,
        warnings: [],
      } satisfies CurateResult
    }
    case 'get_p2p_state':
      return buildMockP2pState()
    case 'update_p2p_settings': {
      p2pEnabled = Boolean(args.enabled)
      p2pLanOnly = Boolean(args.lanOnly)
      const name = String(args.deviceName ?? '').trim()
      if (name) {
        p2pDeviceName = name
      }
      return buildMockP2pState()
    }
    case 'create_pairing_ticket': {
      const role = String(args.role ?? 'personal').trim()
      if (role !== 'personal' && role !== 'team') {
        throw new Error('配对角色仅支持 personal 或 team')
      }
      if (!p2pEnabled) {
        throw new Error('请先开启本机加密直连服务后再生成配对码')
      }
      const projects = Array.isArray(args.projects)
        ? (args.projects as string[]).map((p) => String(p).trim()).filter(Boolean)
        : []
      if (role === 'team' && projects.length === 0) {
        throw new Error('邀请项目共享成员时，请至少选择 1 个共享项目')
      }
      const spaceMode = role === 'team' ? (String(args.spaceMode ?? 'review') === 'peer' ? 'peer' : 'review') : ''
      const inviteeRole =
        role === 'team'
          ? spaceMode === 'peer'
            ? 'maintainer'
            : String(args.inviteeRole ?? 'member') === 'maintainer'
              ? 'maintainer'
              : 'member'
          : ''
      const payload = {
        v: 2,
        endpointId: p2pLocalEndpointId,
        deviceName: p2pDeviceName,
        role,
        projects,
        spaceMode,
        inviteeRole,
        token: Math.random().toString(16).slice(2) + Date.now().toString(16),
      }
      const encoded = btoa(unescape(encodeURIComponent(JSON.stringify(payload))))
        .replace(/\+/g, '-')
        .replace(/\//g, '_')
        .replace(/=+$/g, '')
      const expires = new Date(Date.now() + 15 * 60 * 1000)
      const pad = (n: number) => String(n).padStart(2, '0')
      const expiresAt = `${expires.getFullYear()}-${pad(expires.getMonth() + 1)}-${pad(expires.getDate())} ${pad(expires.getHours())}:${pad(expires.getMinutes())}:${pad(expires.getSeconds())}`
      return {
        ticket: `sevo-peer://${encoded}`,
        role,
        projects,
        spaceMode,
        inviteeRole,
        expiresAt,
      } satisfies PairingTicketInfo
    }
    case 'update_peer_shared_projects': {
      const eid = String(args.endpointId ?? '').trim()
      const projects = Array.isArray(args.projects)
        ? (args.projects as string[]).map((p) => String(p).trim()).filter(Boolean)
        : []
      const peer = p2pPeersDb.find((p) => p.endpointId === eid)
      if (peer && peer.role === 'team') {
        peer.sharedProjects = Array.from(new Set(projects))
      }
      return buildMockP2pState()
    }
    case 'accept_pairing_ticket': {
      const ticket = String(args.ticket ?? '').trim()
      if (!ticket.startsWith('sevo-peer://')) {
        throw new Error('配对码格式无效，应以 sevo-peer:// 开头')
      }
      let parsedRole: 'personal' | 'team' = 'personal'
      let parsedName = 'Remote Laptop'
      let parsedProjects: string[] = []
      try {
        const raw = ticket.slice('sevo-peer://'.length).replace(/-/g, '+').replace(/_/g, '/')
        const padded = raw + '='.repeat((4 - (raw.length % 4)) % 4)
        const json = decodeURIComponent(escape(atob(padded)))
        const obj = JSON.parse(json) as { role?: string; deviceName?: string; projects?: string[] }
        if (obj.role === 'team') parsedRole = 'team'
        if (obj.deviceName && typeof obj.deviceName === 'string' && obj.deviceName.trim()) {
          parsedName = obj.deviceName.trim()
        }
        if (Array.isArray(obj.projects)) {
          parsedProjects = obj.projects.map((p) => String(p).trim()).filter(Boolean)
        }
      } catch {
        // 使用默认预览设备信息
      }
      const newId = `peer${Date.now().toString(16).padEnd(60, '0')}`.slice(0, 64)
      const added: TrustedPeerView = {
        endpointId: newId,
        shortId: newId.slice(0, 10),
        deviceName: parsedName,
        role: parsedRole,
        sharedProjects: parsedRole === 'team' ? parsedProjects : [],
        addrHints: ['192.168.1.66:51420'],
        lanOnline: true,
        lastSyncedAt: `2026-12-03 ${nowHhmm()}:00`,
        lastSyncStatus: '同步完成（拉取 1 / 推送 0）',
        createdAt: `2026-12-03 ${nowHhmm()}:00`,
      }
      p2pPeersDb.unshift(added)
      return {
        endpointId: added.endpointId,
        deviceName: added.deviceName,
        role: added.role,
        ok: true,
        message: added.lastSyncStatus,
        pulledNotes: 1,
        pushedNotes: 0,
        conflictProposals: 0,
        deliveredInboxItems: 0,
        syncedAt: added.lastSyncedAt,
      } satisfies SyncPeerResult
    }
    case 'sync_peer': {
      const eid = String(args.endpointId ?? '').trim()
      const peer = p2pPeersDb.find((p) => p.endpointId === eid)
      if (!peer) {
        throw new Error(`未找到已配对设备: ${eid}`)
      }
      const syncedAt = `2026-12-03 ${nowHhmm()}:00`
      peer.lastSyncedAt = syncedAt
      peer.lastSyncStatus = '已是最新'
      lastSyncedAt = nowHhmm()
      return {
        endpointId: peer.endpointId,
        deviceName: peer.deviceName,
        role: peer.role,
        ok: true,
        message: '已是最新',
        pulledNotes: 0,
        pushedNotes: 0,
        conflictProposals: 0,
        deliveredInboxItems: 0,
        syncedAt,
      } satisfies SyncPeerResult
    }
    case 'sync_all_peers': {
      const syncedAt = `2026-12-03 ${nowHhmm()}:00`
      lastSyncedAt = nowHhmm()
      return p2pPeersDb.map<SyncPeerResult>((peer) => {
        peer.lastSyncedAt = syncedAt
        peer.lastSyncStatus = '已是最新'
        return {
          endpointId: peer.endpointId,
          deviceName: peer.deviceName,
          role: peer.role,
          ok: true,
          message: '已是最新',
          pulledNotes: 0,
          pushedNotes: 0,
          conflictProposals: 0,
          deliveredInboxItems: 0,
          syncedAt,
        }
      })
    }
    case 'remove_trusted_peer': {
      const eid = String(args.endpointId ?? '').trim()
      const idx = p2pPeersDb.findIndex((p) => p.endpointId === eid)
      if (idx >= 0) {
        p2pPeersDb.splice(idx, 1)
      }
      return buildMockP2pState()
    }
    case 'cancel_curate':
      return true
    case 'get_automation_settings':
      return {
        ...automationSettingsDb,
        qualitySlots: automationSettingsDb.qualitySlots.map((s) => ({ ...s })),
        fastSlots: automationSettingsDb.fastSlots.map((s) => ({ ...s })),
      }
    case 'save_automation_settings': {
      const next = args.settings as AutomationSettings
      const rawMode = String(next?.mode ?? '')
      const mode: AutomationMode =
        rawMode === 'full_pipeline'
          ? 'full_pipeline'
          : rawMode === 'autonomous' || rawMode === 'triage_only'
            ? 'autonomous'
            : 'manual'
      automationSettingsDb = {
        mode,
        scanIntervalMins: Math.min(Math.max(Number(next?.scanIntervalMins) || 15, 5), 24 * 60),
        autoSyncEnabled: Boolean(next?.autoSyncEnabled),
        autoSyncIntervalMins: Math.min(Math.max(Number(next?.autoSyncIntervalMins) || 10, 5), 24 * 60),
        qualitySlots: sanitizeBrowserSlots(next?.qualitySlots),
        fastSlots: sanitizeBrowserSlots(next?.fastSlots),
        maxTriageBatchesPerRun: Math.min(Math.max(Number(next?.maxTriageBatchesPerRun) || 4, 1), 20),
        minCluesToCurate: Math.min(Math.max(Number(next?.minCluesToCurate) || 3, 1), 20),
        maxCurateBatchesPerRun: Math.min(Math.max(Number(next?.maxCurateBatchesPerRun) || 2, 1), 10),
        maxPendingProposals: Math.min(Math.max(Number(next?.maxPendingProposals) || 10, 1), 50),
      }
      return {
        ...automationSettingsDb,
        qualitySlots: automationSettingsDb.qualitySlots.map((s) => ({ ...s })),
        fastSlots: automationSettingsDb.fastSlots.map((s) => ({ ...s })),
      }
    }
    case 'get_automation_runtime': {
      const pendingClues = cluesDb.filter((c) => c.status === 'pending')
      return {
        phase: 'idle',
        running: false,
        detail: '',
        lastRunAt: automationRunLogsDb[0]?.finishedAt ?? '',
        nextRunAt: automationSettingsDb.mode === 'manual' ? '' : '15 分钟后',
        lastError: '',
        untriagedClueCount: pendingClues.filter((c) => !c.triageStatus).length,
        readyToCurateCount: pendingClues.filter((c) => c.triageStatus === 'keep').length,
        pendingProposalCount: proposalsDb.filter((p) => p.status === 'pending').length,
        recentRuns: [...automationRunLogsDb],
      } satisfies AutomationRuntimeState
    }
    case 'run_automation_pipeline_now': {
      const now = new Date().toLocaleString('zh-CN', { hour12: false })
      const qualityPrimary = automationSettingsDb.qualitySlots[0]
      const fastPrimary = automationSettingsDb.fastSlots[0] ?? qualityPrimary
      automationRunLogsDb.unshift({
        id: `run-${Date.now()}`,
        startedAt: now,
        finishedAt: now,
        trigger: 'manual',
        ok: true,
        summary: '预览模式已模拟完成一轮流水线巡检',
        scannedAdded: 0,
        triagedKept: 1,
        triagedDismissed: 1,
        proposalsCreated: 0,
        autoAppliedCount: 0,
        gateHeldCount: 0,
        fastEngineUsed: fastPrimary?.engineId || 'mock-fast',
        qualityEngineUsed: qualityPrimary?.engineId || 'mock-quality',
        error: '',
        steps: [
          {
            stage: 'scan',
            title: '旁路采集',
            status: 'ok',
            durationMs: 180,
            summary: '扫描完成，暂无新增线索',
            contextHints: ['扫描 6 个来源 · 8 个会话文件'],
            items: [],
          },
          {
            stage: 'triage',
            title: '快模型初筛',
            status: 'ok',
            durationMs: 920,
            engineUsed: fastPrimary?.engineId || 'mock-fast',
            summary: '处理 2 条线索 · 保留 1 条 · 归档 1 条',
            contextHints: ['输入 2 条待初筛线索', '覆盖项目：桌面客户端'],
            items: [
              {
                action: '保留',
                tone: 'good',
                title: '预览模拟保留的高价值线索',
                detail: '具备跨会话复用价值，已进入待提炼队列',
                project: '桌面客户端',
              },
              {
                action: '归档',
                tone: 'neutral',
                title: '预览模拟过滤的过程噪音',
                detail: '单次中间排查日志，自动归档不打扰',
                project: '桌面客户端',
              },
            ],
          },
        ],
      })
      return true
    }
    case 'stop_automation_pipeline':
      return false
    case 'list_engine_cooldowns': {
      const nowSecs = Math.floor(Date.now() / 1000)
      return engineCooldownsDb.filter((c) => c.cooldownUntil > nowSecs)
    }
    case 'clear_engine_cooldown': {
      const eid = String(args.engineId ?? '').trim().toLowerCase()
      engineCooldownsDb = eid
        ? engineCooldownsDb.filter((c) => c.engineId.toLowerCase() !== eid)
        : []
      const nowSecs = Math.floor(Date.now() / 1000)
      return engineCooldownsDb.filter((c) => c.cooldownUntil > nowSecs)
    }
    case 'test_model_slot': {
      const role = String(args.role ?? 'quality')
      const slot =
        role === 'fast'
          ? automationSettingsDb.fastSlots[0] ?? automationSettingsDb.qualitySlots[0]
          : automationSettingsDb.qualitySlots[0]
      const eid = slot?.engineId || 'antigravity'
      const m = slot?.model || ''
      engineCooldownsDb = engineCooldownsDb.filter((c) => c.engineId.toLowerCase() !== eid.toLowerCase())
      return {
        engineId: eid,
        ok: true,
        protocol: 'acp',
        binaryPath: '/usr/local/bin/mock',
        agentName: eid,
        agentVersion: 'mock',
        currentModel: m || 'default',
        availableModels: [],
        latencyMs: 120,
        message: `模型槽位${role === 'fast' ? ' · 快模型' : ' · 主力模型'}预览连通正常 · 120ms`,
      } satisfies CuratorEngineTestResult
    }
    case 'restore_clue': {
      const cid = String(args.clueId ?? '')
      const found = cluesDb.find((c) => c.id === cid)
      if (!found) throw new Error(`未找到线索 ${cid}`)
      found.status = 'pending'
      found.triageStatus = 'keep'
      found.triagePriority = found.triagePriority || 4
      return { ...found }
    }
    case 'triage_clues': {
      const pending = cluesDb.filter((c) => c.status === 'pending' && !c.triageStatus)
      const batch = pending.slice(0, Number(args.maxBatch) || 25)
      let keptCount = 0
      let dismissedCount = 0
      batch.forEach((clue, idx) => {
        if (idx % 2 === 0) {
          clue.triageStatus = 'keep'
          clue.triagePriority = 4
          clue.triageReason = '明确排障结论，建议总编提炼'
          keptCount += 1
        } else {
          clue.status = 'dismissed'
          clue.triageStatus = 'dismissed'
          clue.triagePriority = 0
          clue.triageReason = '过程态播报，已静音归档'
          dismissedCount += 1
        }
      })
      const fastPrimary = automationSettingsDb.fastSlots[0] ?? automationSettingsDb.qualitySlots[0]
      return {
        scannedCount: batch.length,
        keptCount,
        dismissedCount,
        engineUsed: fastPrimary?.engineId || 'mock-fast',
        warnings: [],
      } satisfies TriageResult
    }
    case 'get_rsi_health_report':
    case 'refresh_rsi_health_report': {
      const totalHits = notesDb.reduce((acc, n) => acc + (n.hitCount ?? 0), 0)
      const sampleRecurring = [
        {
          clueId: 'clue-tspace-demo-1',
          clueTitle: '用户纠正：PC 客户端重连超时应查 ws_heartbeat_timeout 而非 http_timeout',
          noteId: 'personal-desktop-client-client-identity',
          project: '桌面客户端',
          noteTitle: '客户端上报标识说明',
          reason: '快模型识别：同一掉线排查日志字段混淆问题',
          recurrenceKind: 'post_hit_recurrence',
          noteHitCount: 3,
          notePinned: true,
          clueSummary: '用户在排查掉线工单时纠正了旧日志字段名，明确 PC 端心跳超时字段为 ws_heartbeat_timeout。',
          clueSignalKind: '用户纠正',
          cluePriority: 4,
          clueCreatedAt: '2026-12-02 18:10:00',
          clueAnchors: ['src/main/ws/heartbeat.ts', 'ws_heartbeat_timeout'],
          noteTriggerHint: '排查桌面端掉线或查询客户端上报日志字段时查阅',
          noteExcerpt: '排查掉线和登录异常时，先核对日志里的上报字段：统一使用 client_id 区分终端来源，旧字段 device_tag 已废弃。',
        },
        {
          clueId: 'clue-codex-demo-3',
          clueTitle: '排障修复：批量订单导出偶发 504 需检查 logs-east 慢查询索引',
          noteId: 'personal-cloud-console-elk-domains',
          project: '云端控制台',
          noteTitle: '常用日志查询入口',
          reason: '快模型识别：华东集群慢查询入口已展示但未点阅',
          recurrenceKind: 'exposed_unread',
          noteHitCount: 0,
          notePinned: false,
          clueSummary: '连续 2 次导出接口压测超时后定位到缺失分片时间范围条件，补齐日期范围后恢复 300ms 内响应。',
          clueSignalKind: '踩坑排障',
          cluePriority: 3,
          clueCreatedAt: '2026-12-02 18:40:00',
          clueAnchors: ['src/services/orderExport.ts'],
          noteTriggerHint: '排查多区域异步订单日志、选择对应集群查询入口时阅读',
          noteExcerpt: '排查多区域与异步订单问题时，按环境选择对应入口：主集群 logs.internal.example、华东集群 logs-east.internal.example。',
        },
      ].filter((item) => !mockDismissedRsiPairs.has(`${item.clueId}:${item.noteId.toLowerCase()}`))
      const postHitRecurrenceCount = sampleRecurring.filter(
        (item) => item.recurrenceKind === 'post_hit_recurrence'
      ).length
      const exposedUnreadRecurrenceCount = sampleRecurring.filter(
        (item) => item.recurrenceKind === 'exposed_unread'
      ).length
      const recallMissRecurrenceCount =
        sampleRecurring.length - postHitRecurrenceCount - exposedUnreadRecurrenceCount
      const lowReadRescueCount = 2
      const recentExposed = 46
      const recentReads = 12
      const weakestStage =
        postHitRecurrenceCount > 0
          ? 'post_hit_recurrence'
          : exposedUnreadRecurrenceCount > 0
            ? 'exposed_unread'
            : lowReadRescueCount > 0
              ? 'low_read_rate'
              : 'healthy'
      const dormantNotes = notesDb
        .filter((n) => n.scope === 'personal' && n.status === 'dormant')
        .map((n) => ({
          noteId: n.id,
          project: n.project,
          title: n.title,
          updatedAt: n.updatedAt,
          exposedCount: n.exposedCount ?? 25,
          lifecycle: n.lifecycle ?? 'long_term',
          status: n.status ?? 'dormant',
        }))
      return {
        checkedAt: new Date().toLocaleString('zh-CN', { hour12: false }),
        totalNotes: notesDb.filter((n) => n.scope === 'personal').length,
        totalHits,
        globalNoteCount: notesDb.filter((n) => n.project === '通用').length,
        dismissalFeedbackCount: 0,
        dirtyClueCount: 0,
        staleAnchors: [],
        recurringPitfalls: sampleRecurring,
        dormantNotes,
        skillIssues: [],
        funnel: {
          totalExposed: 148,
          totalReads: 34,
          recentWindowDays: 14,
          recentExposed,
          recentReads,
          postHitRecurrenceCount,
          exposedUnreadRecurrenceCount,
          recallMissRecurrenceCount,
          lowReadRescueCount,
          observationVerifiedCount: 5,
          observationRolledBackCount: 1,
          observationPendingCount: 1,
          pendingDormantCount: 0,
          dormantNoteCount: dormantNotes.length,
          weakestStage,
        },
      } satisfies RsiHealthReport
    }
    case 'dismiss_rsi_recurrence': {
      const clueId = String(args.clueId ?? '').trim()
      const targetId = String(args.targetId ?? '').trim().toLowerCase()
      if (clueId && targetId) {
        mockDismissedRsiPairs.add(`${clueId}:${targetId}`)
      }
      return undefined
    }
    case 'sanitize_existing_clues': {
      return {
        scannedCount: cluesDb.filter((c) => c.status === 'pending').length,
        cleanedAnchorsCount: 0,
        reclassifiedProjectsCount: 0,
      }
    }
    case 'self_heal_rsi_note': {
      const noteId = String(args.noteId ?? '')
      const note = notesDb.find((n) => n.id === noteId)
      return {
        proposalId: `prop-heal-${Date.now()}`,
        title: note ? `修订《${note.title}》` : 'RSI 自愈修订提案',
        project: note?.project ?? '通用',
        engineUsed: 'preview-mock',
        action: 'updated',
        summary: '已对照当前代码生成修订建议',
      }
    }
    case 'self_heal_rsi_skill': {
      const slug = String(args.slug ?? 'workflow-skill')
      return {
        proposalId: `prop-skill-heal-${Date.now()}`,
        title: `修订工作流 Skill《${slug}》`,
        project: '工作流Skill',
        engineUsed: 'preview-mock',
        action: 'updated',
        summary: '已生成工作流 Skill 修订建议',
      }
    }
    case 'synthesize_workflow_skill': {
      const project = String(args.project ?? '工作流Skill') || '工作流Skill'
      return {
        proposalId: `prop-skill-synth-${Date.now()}`,
        title: `新建工作流 Skill：${project}`,
        project,
        engineUsed: 'preview-mock',
        action: 'created',
        summary: '已生成工作流 Skill 提案',
      }
    }
    case 'get_update_state': {
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'check_for_updates': {
      mockUpdateState = {
        ...mockUpdateState,
        phase: 'current',
        checkedAt: Date.now(),
        attemptedAt: Date.now(),
        errorReason: '',
        errorMessage: '',
        errorDetail: '',
      }
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'download_update': {
      mockUpdateState = {
        ...mockUpdateState,
        phase: 'ready',
      }
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'install_update_now': {
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'snooze_update': {
      if (mockUpdateState.version) {
        mockUpdateState = {
          ...mockUpdateState,
          snoozedVersion: mockUpdateState.version,
          snoozedUntil: Date.now() + 24 * 60 * 60 * 1000,
        }
      }
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'set_update_preferences': {
      if (typeof args.autoDownload === 'boolean') {
        mockUpdateState.autoDownload = args.autoDownload
      }
      if (typeof args.autoInstall === 'boolean') {
        mockUpdateState.autoInstall = args.autoInstall
      }
      return { ...mockUpdateState } satisfies UpdateStateSnapshot
    }
    case 'get_agent_hub_state': {
      return structuredClone(mockAgentHubState)
    }
    case 'toggle_agent_hooks': {
      const aid = String(args.agentId ?? '')
      const enabled = Boolean(args.enabled)
      const target = mockAgentHubState.agents.find((a) => a.id === aid)
      if (target) target.hookInstalled = enabled
      return structuredClone(mockAgentHubState)
    }
    case 'toggle_agent_memory_takeover': {
      const aid = String(args.agentId ?? '')
      const enabled = Boolean(args.enabled)
      const target = mockAgentHubState.agents.find((a) => a.id === aid)
      if (target) {
        target.memoryTakeoverInstalled = enabled
        if (typeof args.disableNativeAutoMemory === 'boolean') {
          target.nativeAutoMemoryDisabled = args.disableNativeAutoMemory
        }
      }
      return structuredClone(mockAgentHubState)
    }
    case 'toggle_agent_sevo_mcp': {
      const aid = String(args.agentId ?? '')
      const enabled = Boolean(args.enabled)
      const target = mockAgentHubState.agents.find((a) => a.id === aid)
      if (target) target.sevoMcpConnected = enabled
      const sevoRec = mockAgentHubState.mcpServers.find((m) => m.builtinSevo)
      if (sevoRec) {
        sevoRec.targetAgents = sevoRec.targetAgents.filter((x) => x !== aid)
        if (enabled) sevoRec.targetAgents.push(aid)
      }
      return structuredClone(mockAgentHubState)
    }
    case 'import_existing_mcps': {
      return {
        importedCount: 0,
        mergedCount: 0,
        state: structuredClone(mockAgentHubState),
      } satisfies ImportMcpsResult
    }
    case 'save_mcp_server': {
      const input = args.input as McpServerConfigInput
      const idx = mockAgentHubState.mcpServers.findIndex((m) => m.id === input.id)
      const rec = { ...input, builtinSevo: input.id === 'sevo' }
      if (idx >= 0) mockAgentHubState.mcpServers[idx] = rec
      else mockAgentHubState.mcpServers.push(rec)
      return structuredClone(mockAgentHubState)
    }
    case 'delete_mcp_server': {
      const sid = String(args.serverId ?? '')
      mockAgentHubState.mcpServers = mockAgentHubState.mcpServers.filter((m) => m.id !== sid)
      return structuredClone(mockAgentHubState)
    }
    case 'sync_mcps_to_agents': {
      return {
        syncedAgents: ['claude', 'codex'],
        writtenEntries: mockAgentHubState.mcpServers.length,
        removedEntries: 0,
        warnings: [],
        state: structuredClone(mockAgentHubState),
      } satisfies SyncMcpsResult
    }
    case 'save_custom_agent': {
      const input = args.input as CustomAgentInput
      mockAgentHubState.agents = mockAgentHubState.agents.filter((a) => a.id !== input.id)
      mockAgentHubState.agents.push({
        id: input.id,
        label: input.label,
        tier: 3,
        isCustom: true,
        installed: true,
        supportsHooks: false,
        supportsMemoryTakeover: Boolean(input.memoryRulePath),
        supportsMcp: Boolean(input.mcpConfigPath),
        hookInstalled: false,
        memoryTakeoverInstalled: false,
        supportsNativeAutoMemoryToggle: false,
        nativeAutoMemoryDisabled: false,
        sevoMcpConnected: false,
        existingMcpNames: [],
        skillsDir: input.skillsDir,
        canonicalSkillsShared: false,
        hookConfigPath: '',
        memoryConfigPath: input.memoryRulePath,
        mcpConfigPath: input.mcpConfigPath,
        mcpFormat: input.mcpConfigPath ? 'json' : 'none',
        notes: input.notes || '自定义扩展 Agent',
      })
      return structuredClone(mockAgentHubState)
    }
    case 'delete_custom_agent': {
      const aid = String(args.agentId ?? '')
      mockAgentHubState.agents = mockAgentHubState.agents.filter((a) => a.id !== aid)
      return structuredClone(mockAgentHubState)
    }
    case 'open_external_url': {
      const url = String(args.url ?? '').trim()
      if (!url.startsWith('http://') && !url.startsWith('https://')) {
        throw new Error('仅允许打开 http:// 或 https:// 协议的外部链接')
      }
      if (typeof window !== 'undefined') {
        window.open(url, '_blank', 'noopener,noreferrer')
      }
      return undefined
    }
    case 'get_skill_hub_state': {
      return structuredClone(mockSkillHubState)
    }
    case 'read_workflow_skill': {
      const slug = String(args.slug ?? '')
      const wf = mockSkillHubState.workflowSkills.find((s) => s.slug === slug)
      return {
        slug,
        name: wf?.name ?? slug,
        description: wf?.description ?? '',
        content:
          mockSkillContents[slug] ??
          `---\nname: ${slug}\ndescription: "${wf?.description ?? ''}"\n---\n\n# ${slug}\n`,
        canonicalPath: wf?.canonicalPath ?? `~/.sevo/skills/${slug}`,
        extraFiles: wf && wf.extraFilesCount > 0 ? ['scripts/check.sh'] : [],
        targetAgents: wf?.targetAgents ?? ['codex', 'claude'],
        enabled: wf?.enabled ?? true,
        readOnly: wf?.readOnly ?? false,
        externalSourcePath: wf?.externalSourcePath ?? '',
        sourceMissing: wf?.sourceMissing ?? false,
        origin: wf?.origin ? structuredClone(wf.origin) : { ...EMPTY_EXTERNAL_ORIGIN },
      } satisfies WorkflowSkillDetail
    }
    case 'adopt_skill': {
      const input = args.input as AdoptSkillInput
      const prevGrp = mockSkillHubState.unmanagedSkills.find((g) => g.slug === input.slug)
      mockSkillHubState.unmanagedSkills = mockSkillHubState.unmanagedSkills.filter(
        (g) => g.slug !== input.slug
      )
      const isReadOnly = Boolean(input.readOnly)
      const cleanRepoUrl = (input.repoUrl ?? '').trim()
      const origin: ExternalSkillOrigin = isReadOnly
        ? {
            isExternal: true,
            sourceKind: prevGrp?.origin?.isExternal ? prevGrp.origin.sourceKind : 'manual',
            sourceLabel: prevGrp?.origin?.isExternal
              ? prevGrp.origin.sourceLabel || '外部安装'
              : '外部维护',
            repoUrl: cleanRepoUrl || prevGrp?.origin?.repoUrl || '',
            sourceDetail: prevGrp?.origin?.sourceDetail || '',
            canUpdate: Boolean(prevGrp?.origin?.canUpdate),
            updateMethod: prevGrp?.origin?.updateMethod || '',
            collectionKey: prevGrp?.origin?.collectionKey || '',
            collectionLabel: prevGrp?.origin?.collectionLabel || '',
            collectionKind: prevGrp?.origin?.collectionKind || '',
          }
        : {
            ...EMPTY_EXTERNAL_ORIGIN,
            collectionKey: prevGrp?.origin?.collectionKind === 'cli_bin' ? prevGrp.origin.collectionKey || '' : '',
            collectionLabel: prevGrp?.origin?.collectionKind === 'cli_bin' ? prevGrp.origin.collectionLabel || '' : '',
            collectionKind: prevGrp?.origin?.collectionKind === 'cli_bin' ? prevGrp.origin.collectionKind || '' : '',
          }
      const srcAgentIds = new Set(prevGrp?.locations.flatMap((l) => l.agentIds) ?? [])
      const targetAgents = Array.from(new Set([...input.targetAgents, ...srcAgentIds]))
      const labelById = new Map(mockSkillHubState.agentTargets.map((a) => [a.id, a]))
      mockSkillHubState.workflowSkills.push({
        slug: input.slug,
        name: prevGrp?.name || input.slug,
        description: prevGrp?.description || '已加入 Sevo Skills 中心',
        canonicalPath: isReadOnly ? input.sourceDirPath : `~/.sevo/skills/${input.slug}`,
        contentHash: 'adopted123456789',
        lineCount: prevGrp?.locations[0]?.lineCount ?? 40,
        extraFilesCount: prevGrp?.locations[0]?.extraFilesCount ?? 0,
        enabled: true,
        targetAgents,
        adoptedFrom: [input.sourceDirPath],
        updatedAt: new Date().toLocaleString('zh-CN', { hour12: false }),
        hasDrift: false,
        targetStatuses: targetAgents.map((aid) => ({
          agentId: aid,
          agentLabel: labelById.get(aid)?.label ?? aid,
          skillsDir: labelById.get(aid)?.skillsDir ?? '~/.agents/skills',
          status: isReadOnly && srcAgentIds.has(aid) ? 'source' : 'synced',
        })),
        readOnly: isReadOnly,
        externalSourcePath: isReadOnly ? input.sourceDirPath : '',
        sourceMissing: false,
        origin,
      })
      return structuredClone(mockSkillHubState)
    }
    case 'save_workflow_skill': {
      const input = args.input as SaveWorkflowSkillInput
      const existing = mockSkillHubState.workflowSkills.find((w) => w.slug === input.slug)
      if (existing?.readOnly) {
        throw new Error('该 Skill 由外部安装维护，Sevo 不会修改其正文，请通过外部来源更新')
      }
      const labelById = new Map(mockSkillHubState.agentTargets.map((a) => [a.id, a]))
      mockSkillContents[input.slug] = input.content
      mockSkillHubState.workflowSkills = mockSkillHubState.workflowSkills.filter(
        (w) => w.slug !== input.slug
      )
      mockSkillHubState.workflowSkills.push({
        slug: input.slug,
        name: input.name || input.slug,
        description: input.description,
        canonicalPath: `~/.sevo/skills/${input.slug}`,
        contentHash: 'saved1234567890a',
        lineCount: input.content.split('\n').length,
        extraFilesCount: existing?.extraFilesCount ?? 0,
        enabled: input.enabled,
        targetAgents: input.targetAgents,
        adoptedFrom: existing?.adoptedFrom ?? [],
        updatedAt: new Date().toLocaleString('zh-CN', { hour12: false }),
        hasDrift: false,
        targetStatuses: input.targetAgents.map((aid) => ({
          agentId: aid,
          agentLabel: labelById.get(aid)?.label ?? aid,
          skillsDir: labelById.get(aid)?.skillsDir ?? '~/.agents/skills',
          status: 'synced',
        })),
        readOnly: false,
        externalSourcePath: '',
        sourceMissing: false,
        origin: { ...EMPTY_EXTERNAL_ORIGIN },
      })
      return structuredClone(mockSkillHubState)
    }
    case 'update_workflow_skill_distribution': {
      const input = args.input as UpdateSkillDistributionInput
      const target = mockSkillHubState.workflowSkills.find((w) => w.slug === input.slug)
      if (!target) {
        throw new Error(`未找到托管工作流 Skill: ${input.slug}`)
      }
      if (input.repoUrl !== undefined) {
        const cleanUrl = input.repoUrl.trim()
        if (cleanUrl && !cleanUrl.startsWith('http://') && !cleanUrl.startsWith('https://')) {
          throw new Error('仅允许 http:// 或 https:// 协议的外部链接')
        }
        target.origin.repoUrl = cleanUrl
      }
      if (input.readOnly !== undefined) {
        target.readOnly = input.readOnly
        if (input.readOnly) {
          target.externalSourcePath =
            input.externalSourcePath?.trim() ||
            target.externalSourcePath ||
            target.adoptedFrom[0] ||
            target.canonicalPath
          target.canonicalPath = target.externalSourcePath
          target.origin.isExternal = true
          if (!target.origin.sourceKind) target.origin.sourceKind = 'manual'
          if (!target.origin.sourceLabel) target.origin.sourceLabel = '外部维护'
          if (target.origin.sourceKind === 'manual') {
            target.origin.canUpdate = false
            target.origin.updateMethod = ''
          }
        } else {
          target.externalSourcePath = ''
          target.canonicalPath = `~/.sevo/skills/${target.slug}`
          target.origin = { ...EMPTY_EXTERNAL_ORIGIN }
        }
      }
      const labelById = new Map(mockSkillHubState.agentTargets.map((a) => [a.id, a]))
      target.enabled = input.enabled
      target.targetAgents = [...input.targetAgents]
      target.updatedAt = new Date().toLocaleString('zh-CN', { hour12: false })
      target.targetStatuses = input.targetAgents.map((aid) => {
        const info = labelById.get(aid)
        const isSource =
          target.readOnly &&
          Boolean(info) &&
          target.externalSourcePath.startsWith(info!.skillsDir)
        return {
          agentId: aid,
          agentLabel: info?.label ?? aid,
          skillsDir: info?.skillsDir ?? '~/.agents/skills',
          status: isSource ? 'source' : 'synced',
        }
      })
      return structuredClone(mockSkillHubState)
    }
    case 'update_external_workflow_skill': {
      const input = args.input as UpdateExternalSkillInput
      const slug = String(input.slug ?? '').trim()
      const nowLabel = new Date().toLocaleString('zh-CN', { hour12: false })
      const managed = mockSkillHubState.workflowSkills.find((w) => w.slug === slug)
      if (managed) {
        if (!managed.readOnly) {
          throw new Error('该 Skill 由 Sevo 托管维护，不属于外部安装来源')
        }
        if (managed.sourceMissing) {
          throw new Error('外部源目录不存在，无法更新')
        }
        if (!managed.origin?.canUpdate || !managed.origin?.updateMethod) {
          throw new Error('当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新')
        }
        const firstUpdate = !mockUpdatedExternalSlugs.has(slug)
        if (firstUpdate) {
          mockUpdatedExternalSlugs.add(slug)
          managed.updatedAt = nowLabel
          managed.contentHash = `upd${Date.now().toString(16).slice(-12)}`
          if (mockSkillContents[slug] && !mockSkillContents[slug].includes('最近更新验证')) {
            mockSkillContents[slug] = `${mockSkillContents[slug].trimEnd()}\n\n## 最近更新验证\n- 已于 ${nowLabel} 拉取最新版本并同步至所有已勾选 Harness。\n`
            managed.lineCount = mockSkillContents[slug].split('\n').length
          }
        }
        const syncedTargets = firstUpdate
          ? managed.targetStatuses.filter((t) => t.status !== 'source').length
          : managed.targetStatuses.filter((t) => t.status !== 'source' && t.status !== 'synced').length
        managed.hasDrift = false
        managed.targetStatuses = managed.targetStatuses.map((t) =>
          t.status === 'source' ? t : { ...t, status: 'synced' }
        )
        const message = firstUpdate
          ? syncedTargets > 0
            ? `已更新「${slug}」并同步至 ${syncedTargets} 个 Harness`
            : `已更新「${slug}」至最新版本`
          : syncedTargets > 0
            ? `「${slug}」已是最新版本，已校准 ${syncedTargets} 个 Harness 副本`
            : `「${slug}」已是最新版本`
        return {
          slug,
          updated: firstUpdate,
          updateMethod: managed.origin.updateMethod,
          syncedTargets,
          message,
          state: structuredClone(mockSkillHubState),
        } satisfies ExternalSkillUpdateResult
      }

      const unmanaged = mockSkillHubState.unmanagedSkills.find((g) => g.slug === slug)
      if (!unmanaged) {
        throw new Error('未找到对应的外部 Skill，请刷新后重试')
      }
      const matchedLoc = input.sourceDirPath
        ? unmanaged.locations.find((l) => l.dirPath === input.sourceDirPath)
        : unmanaged.locations[0]
      if (!matchedLoc) {
        throw new Error('指定的外部 Skill 目录不在本机已发现列表中，已拒绝更新')
      }
      if (!matchedLoc.origin?.canUpdate || !matchedLoc.origin?.updateMethod) {
        throw new Error('当前外部来源不支持一键更新，请前往官方仓库或原工具手动更新')
      }
      const firstUpdate = !mockUpdatedExternalSlugs.has(slug)
      if (firstUpdate) {
        mockUpdatedExternalSlugs.add(slug)
        matchedLoc.updatedAt = nowLabel.slice(0, 16)
      }
      const message = firstUpdate ? `已更新「${slug}」至最新版本` : `「${slug}」已是最新版本`
      return {
        slug,
        updated: firstUpdate,
        updateMethod: matchedLoc.origin.updateMethod,
        syncedTargets: 0,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies ExternalSkillUpdateResult
    }
    case 'release_workflow_skill': {
      const slug = String(args.slug ?? '')
      mockSkillHubState.workflowSkills = mockSkillHubState.workflowSkills.filter(
        (w) => w.slug !== slug
      )
      return structuredClone(mockSkillHubState)
    }
    case 'delete_workflow_skill': {
      const input = (args.input ?? {}) as DeleteWorkflowSkillInput
      const slug = String(input.slug ?? '').trim()
      const target = mockSkillHubState.workflowSkills.find((w) => w.slug === slug)
      if (!target) {
        throw new Error(`未找到指定托管工作流 Skill: ${slug}`)
      }
      const deleteTargetMirrors = input.deleteTargetMirrors !== false
      const deleteExternalSource = Boolean(input.deleteExternalSource)
      if (target.readOnly && deleteExternalSource) {
        if (target.origin?.sourceKind === 'plugin_manifest') {
          throw new Error('插件内置 Skill 不支持直接删除，请在对应插件中卸载')
        }
        if (target.sourceMissing) {
          throw new Error('外部源目录不存在，无法直接删除源目录')
        }
      }

      const deletedPaths: string[] = []
      if (!target.readOnly) {
        if (deleteTargetMirrors) {
          for (const ts of target.targetStatuses) {
            const p = `${ts.skillsDir}/${slug}`
            if (!deletedPaths.includes(p)) deletedPaths.push(p)
          }
        }
        deletedPaths.push(target.canonicalPath || `~/.sevo/skills/${slug}`)
      } else {
        if (deleteTargetMirrors) {
          for (const ts of target.targetStatuses) {
            if (ts.status === 'source') continue
            const p = `${ts.skillsDir}/${slug}`
            if (!deletedPaths.includes(p)) deletedPaths.push(p)
          }
        }
        if (deleteExternalSource) {
          const extPath = target.externalSourcePath || target.canonicalPath
          if (extPath && !deletedPaths.includes(extPath)) {
            deletedPaths.push(extPath)
          }
        }
      }

      mockSkillHubState.workflowSkills = mockSkillHubState.workflowSkills.filter(
        (w) => w.slug !== slug
      )
      delete mockSkillContents[slug]

      for (const agent of mockSkillHubState.agentTargets) {
        agent.managedWorkflowCount = mockSkillHubState.workflowSkills.filter((w) =>
          w.targetAgents.includes(agent.id)
        ).length
      }

      const tsStamp = new Date()
        .toISOString()
        .replace(/[-:]/g, '')
        .replace('T', '-')
        .slice(0, 15)
      const backupDir =
        deletedPaths.length > 0 ? `~/.sevo/trash/skills/${tsStamp}-${slug}` : ''
      const message =
        deletedPaths.length === 0
          ? target.readOnly
            ? `已移除「${slug}」外部分发记录，本地文件均已保留`
            : `已移除「${slug}」托管记录，本地文件均已保留`
          : `已删除「${slug}」共 ${deletedPaths.length} 处，删前备份已保存至 ${backupDir}`

      return {
        slug,
        deletedCount: deletedPaths.length,
        removedSymlinksCount: 0,
        deletedPaths,
        backupDir,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies SkillDeleteResult
    }
    case 'delete_unmanaged_skill_locations': {
      const input = (args.input ?? {}) as DeleteUnmanagedSkillInput
      const slug = String(input.slug ?? '').trim()
      const rawPaths = Array.isArray(input.dirPaths)
        ? input.dirPaths.map((p) => String(p).trim()).filter(Boolean)
        : []
      if (rawPaths.length === 0) {
        throw new Error('请至少选择一处要删除的 Skill 目录')
      }
      const grp = mockSkillHubState.unmanagedSkills.find((g) => g.slug === slug)
      if (!grp) {
        throw new Error('所选 Skill 目录不存在或已被移除')
      }
      const selectedSet = new Set(rawPaths)
      const matchedLocs = grp.locations.filter((l) => selectedSet.has(l.dirPath))
      if (matchedLocs.length === 0) {
        throw new Error('所选 Skill 目录不存在或已被移除')
      }
      if (matchedLocs.some((l) => l.origin?.sourceKind === 'plugin_manifest')) {
        throw new Error('插件内置 Skill 不支持直接删除，请在对应插件中卸载')
      }

      const orderedLocs = [...matchedLocs].sort(
        (a, b) => Number(Boolean(b.isSymlink)) - Number(Boolean(a.isSymlink))
      )
      const removedSymlinksCount = orderedLocs.filter((l) => Boolean(l.isSymlink)).length
      const archivedDirsCount = orderedLocs.length - removedSymlinksCount
      const deletedPaths = orderedLocs.map((l) => l.dirPath)

      grp.locations = grp.locations.filter((l) => !selectedSet.has(l.dirPath))
      if (grp.locations.length === 0) {
        mockSkillHubState.unmanagedSkills = mockSkillHubState.unmanagedSkills.filter(
          (g) => g.slug !== slug
        )
      } else {
        grp.hasDuplicate = grp.locations.length > 1
        grp.hasDrift = new Set(grp.locations.map((l) => l.contentHash)).size > 1
      }

      for (const agent of mockSkillHubState.agentTargets) {
        agent.unmanagedCount = mockSkillHubState.unmanagedSkills.filter((g) =>
          g.locations.some((l) => l.agentIds.includes(agent.id))
        ).length
      }

      const tsStamp = new Date()
        .toISOString()
        .replace(/[-:]/g, '')
        .replace('T', '-')
        .slice(0, 15)
      const backupDir = `~/.sevo/trash/skills/${tsStamp}-${slug}`
      const message =
        archivedDirsCount > 0 && removedSymlinksCount > 0
          ? `已删除「${slug}」共 ${deletedPaths.length} 处，其中 ${removedSymlinksCount} 处软链仅移除链接，真实目录已备份至 ${backupDir}`
          : archivedDirsCount > 0
            ? `已删除「${slug}」共 ${deletedPaths.length} 处，删前备份已保存至 ${backupDir}`
            : `已移除「${slug}」共 ${removedSymlinksCount} 处软链，原指向目录未受影响`

      return {
        slug,
        deletedCount: deletedPaths.length,
        removedSymlinksCount,
        deletedPaths,
        backupDir,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies SkillDeleteResult
    }
    case 'batch_adopt_unmanaged_skills': {
      const input = (args.input ?? {}) as BatchAdoptUnmanagedSkillsInput
      const items = Array.isArray(input.items) ? input.items : []
      if (items.length === 0) {
        throw new Error('请至少选择一个要接入的 Skill')
      }
      const isReadOnly = (input.managementMode || 'external_readonly') !== 'sevo_managed'
      const labelById = new Map(mockSkillHubState.agentTargets.map((a) => [a.id, a]))
      const nowLabel = new Date().toLocaleString('zh-CN', { hour12: false })
      const failures: BatchSkillFailure[] = []
      let succeededCount = 0
      let syncedTargets = 0

      for (const item of items) {
        const slug = String(item.slug ?? '').trim()
        const prevGrp = mockSkillHubState.unmanagedSkills.find((g) => g.slug === slug)
        if (!slug || !item.sourceDirPath) {
          failures.push({ slug: slug || 'unknown', reason: '源技能目录无效或缺少 SKILL.md' })
          continue
        }
        mockSkillHubState.unmanagedSkills = mockSkillHubState.unmanagedSkills.filter(
          (g) => g.slug !== slug
        )
        const cleanRepoUrl = (item.repoUrl ?? '').trim()
        const origin: ExternalSkillOrigin = isReadOnly
          ? {
              isExternal: true,
              sourceKind: prevGrp?.origin?.isExternal ? prevGrp.origin.sourceKind : 'manual',
              sourceLabel: prevGrp?.origin?.isExternal
                ? prevGrp.origin.sourceLabel || '外部安装'
                : '外部维护',
              repoUrl: cleanRepoUrl || prevGrp?.origin?.repoUrl || '',
              sourceDetail: prevGrp?.origin?.sourceDetail || '',
              canUpdate: Boolean(prevGrp?.origin?.canUpdate),
              updateMethod: prevGrp?.origin?.updateMethod || '',
              collectionKey: prevGrp?.origin?.collectionKey || '',
              collectionLabel: prevGrp?.origin?.collectionLabel || '',
              collectionKind: prevGrp?.origin?.collectionKind || '',
            }
          : { ...EMPTY_EXTERNAL_ORIGIN }
        const srcAgentIds = new Set(prevGrp?.locations.flatMap((l) => l.agentIds) ?? [])
        const targetAgents = Array.from(new Set([...(input.targetAgents ?? []), ...srcAgentIds]))
        mockSkillHubState.workflowSkills = mockSkillHubState.workflowSkills.filter(
          (w) => w.slug !== slug
        )
        const targetStatuses = targetAgents.map((aid) => ({
          agentId: aid,
          agentLabel: labelById.get(aid)?.label ?? aid,
          skillsDir: labelById.get(aid)?.skillsDir ?? '~/.agents/skills',
          status: isReadOnly && srcAgentIds.has(aid) ? 'source' : 'synced',
        }))
        syncedTargets += targetStatuses.filter((t) => t.status !== 'source').length
        mockSkillHubState.workflowSkills.push({
          slug,
          name: prevGrp?.name || slug,
          description: prevGrp?.description || '已加入 Sevo Skills 中心',
          canonicalPath: isReadOnly ? item.sourceDirPath : `~/.sevo/skills/${slug}`,
          contentHash: `batch${Date.now().toString(16).slice(-10)}`,
          lineCount: prevGrp?.locations[0]?.lineCount ?? 48,
          extraFilesCount: prevGrp?.locations[0]?.extraFilesCount ?? 0,
          enabled: true,
          targetAgents,
          adoptedFrom: [item.sourceDirPath],
          updatedAt: nowLabel,
          hasDrift: false,
          targetStatuses,
          readOnly: isReadOnly,
          externalSourcePath: isReadOnly ? item.sourceDirPath : '',
          sourceMissing: false,
          origin,
        })
        succeededCount += 1
      }

      for (const agent of mockSkillHubState.agentTargets) {
        agent.managedWorkflowCount = mockSkillHubState.workflowSkills.filter((w) =>
          w.targetAgents.includes(agent.id)
        ).length
        agent.unmanagedCount = mockSkillHubState.unmanagedSkills.filter((g) =>
          g.locations.some((l) => l.agentIds.includes(agent.id))
        ).length
      }

      const modeText = isReadOnly ? '开启外部只读分发' : '收编为自有工作流'
      const message =
        failures.length === 0
          ? `已为 ${succeededCount} 个 Skill ${modeText}，同步 ${syncedTargets} 处 Harness 副本`
          : `已为 ${succeededCount} 个 Skill ${modeText}，另有 ${failures.length} 个失败`

      return {
        total: items.length,
        succeededCount,
        failedCount: failures.length,
        syncedTargets,
        failures,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies BatchAdoptUnmanagedSkillsResult
    }
    case 'batch_update_external_skills': {
      const input = (args.input ?? {}) as BatchUpdateExternalSkillsInput
      const items = Array.isArray(input.items) ? input.items : []
      if (items.length === 0) {
        throw new Error('请至少选择一个要更新的外部 Skill')
      }
      const nowLabel = new Date().toLocaleString('zh-CN', { hour12: false })
      let updatedCount = 0
      let upToDateCount = 0
      let syncedTargets = 0
      const failures: BatchSkillFailure[] = []

      for (const item of items) {
        const slug = String(item.slug ?? '').trim()
        const managed = mockSkillHubState.workflowSkills.find((w) => w.slug === slug)
        if (managed) {
          if (!managed.readOnly || !managed.origin?.canUpdate || managed.sourceMissing) {
            failures.push({ slug, reason: '当前外部来源不支持一键更新' })
            continue
          }
          const firstUpdate = !mockUpdatedExternalSlugs.has(slug)
          if (firstUpdate) {
            mockUpdatedExternalSlugs.add(slug)
            managed.updatedAt = nowLabel
            managed.contentHash = `bupd${Date.now().toString(16).slice(-10)}`
            updatedCount += 1
          } else {
            upToDateCount += 1
          }
          const syncedHere = firstUpdate
            ? managed.targetStatuses.filter((t) => t.status !== 'source').length
            : managed.targetStatuses.filter((t) => t.status !== 'source' && t.status !== 'synced').length
          syncedTargets += syncedHere
          managed.hasDrift = false
          managed.targetStatuses = managed.targetStatuses.map((t) =>
            t.status === 'source' ? t : { ...t, status: 'synced' }
          )
          continue
        }

        const unmanaged = mockSkillHubState.unmanagedSkills.find((g) => g.slug === slug)
        if (!unmanaged || !unmanaged.origin?.canUpdate) {
          failures.push({ slug, reason: '未找到可更新的外部 Skill' })
          continue
        }
        const firstUpdate = !mockUpdatedExternalSlugs.has(slug)
        if (firstUpdate) {
          mockUpdatedExternalSlugs.add(slug)
          for (const loc of unmanaged.locations) {
            loc.updatedAt = nowLabel.slice(0, 16)
          }
          updatedCount += 1
        } else {
          upToDateCount += 1
        }
      }

      const message =
        failures.length === 0
          ? updatedCount > 0
            ? `已更新 ${updatedCount} 个 Skill，${upToDateCount} 个已是最新${syncedTargets > 0 ? `，同步 ${syncedTargets} 处 Harness 副本` : ''}`
            : `全部 ${upToDateCount} 个 Skill 均已是最新版本`
          : `已更新 ${updatedCount} 个，${upToDateCount} 个已是最新，${failures.length} 个失败`

      return {
        total: items.length,
        updatedCount,
        upToDateCount,
        failedCount: failures.length,
        syncedTargets,
        failures,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies BatchUpdateExternalSkillsResult
    }
    case 'batch_delete_workflow_skills': {
      const input = (args.input ?? {}) as BatchDeleteWorkflowSkillsInput
      const slugs = Array.isArray(input.slugs)
        ? Array.from(new Set(input.slugs.map((s) => String(s).trim()).filter(Boolean)))
        : []
      if (slugs.length === 0) {
        throw new Error('请至少选择一个要删除的托管 Skill')
      }
      const deleteMirrors = input.deleteMirrors !== false
      const deleteExternalSource = Boolean(input.deleteExternalSource)
      const deletedPaths: string[] = []
      const failures: BatchSkillFailure[] = []
      let deletedSkills = 0
      let skippedCount = 0

      for (const slug of slugs) {
        const target = mockSkillHubState.workflowSkills.find((w) => w.slug === slug)
        if (!target) {
          skippedCount += 1
          continue
        }
        if (target.readOnly && deleteExternalSource) {
          if (target.origin?.sourceKind === 'plugin_manifest') {
            failures.push({ slug, reason: '插件内置 Skill 不支持直接删除，请在对应插件中卸载' })
            continue
          }
          if (target.sourceMissing) {
            failures.push({ slug, reason: '外部源目录不存在，无法直接删除源目录' })
            continue
          }
        }
        if (!target.readOnly) {
          if (deleteMirrors) {
            for (const ts of target.targetStatuses) {
              const p = `${ts.skillsDir}/${slug}`
              if (!deletedPaths.includes(p)) deletedPaths.push(p)
            }
          }
          deletedPaths.push(target.canonicalPath || `~/.sevo/skills/${slug}`)
        } else {
          if (deleteMirrors) {
            for (const ts of target.targetStatuses) {
              if (ts.status === 'source') continue
              const p = `${ts.skillsDir}/${slug}`
              if (!deletedPaths.includes(p)) deletedPaths.push(p)
            }
          }
          if (deleteExternalSource) {
            const extPath = target.externalSourcePath || target.canonicalPath
            if (extPath && !deletedPaths.includes(extPath)) deletedPaths.push(extPath)
          }
        }
        mockSkillHubState.workflowSkills = mockSkillHubState.workflowSkills.filter(
          (w) => w.slug !== slug
        )
        delete mockSkillContents[slug]
        deletedSkills += 1
      }

      for (const agent of mockSkillHubState.agentTargets) {
        agent.managedWorkflowCount = mockSkillHubState.workflowSkills.filter((w) =>
          w.targetAgents.includes(agent.id)
        ).length
      }

      const tsStamp = new Date()
        .toISOString()
        .replace(/[-:]/g, '')
        .replace('T', '-')
        .slice(0, 15)
      const backupDir =
        deletedPaths.length > 0 ? `~/.sevo/trash/skills/${tsStamp}-batch-workflow` : ''
      const message =
        deletedPaths.length > 0
          ? `已清理 ${deletedSkills} 个 Skill 共 ${deletedPaths.length} 处，删前备份已保存至 ${backupDir}`
          : `已移除 ${deletedSkills} 个 Skill 托管记录，本地文件均已保留`

      return {
        totalSkills: slugs.length,
        deletedSkills,
        deletedPaths,
        removedSymlinks: 0,
        skippedCount,
        failedCount: failures.length,
        backupDir,
        failures,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies BatchDeleteSkillsResult
    }
    case 'batch_delete_unmanaged_skills': {
      const input = (args.input ?? {}) as BatchDeleteUnmanagedSkillsInput
      const items = Array.isArray(input.items) ? input.items : []
      if (items.length === 0) {
        throw new Error('请至少选择一个要删除的未托管 Skill')
      }
      const deletedPaths: string[] = []
      const failures: BatchSkillFailure[] = []
      let deletedSkills = 0
      let removedSymlinks = 0
      let skippedCount = 0

      for (const item of items) {
        const slug = String(item.slug ?? '').trim()
        const rawPaths = Array.isArray(item.dirPaths)
          ? item.dirPaths.map((p) => String(p).trim()).filter(Boolean)
          : []
        if (rawPaths.length === 0) {
          skippedCount += 1
          continue
        }
        const grp = mockSkillHubState.unmanagedSkills.find((g) => g.slug === slug)
        if (!grp) {
          skippedCount += 1
          continue
        }
        const selectedSet = new Set(rawPaths)
        const matchedLocs = grp.locations.filter((l) => selectedSet.has(l.dirPath))
        const allowedLocs = matchedLocs.filter((l) => {
          if (l.origin?.sourceKind === 'plugin_manifest') {
            failures.push({ slug, reason: '插件内置 Skill 不支持直接删除，请在对应插件中卸载' })
            return false
          }
          return true
        })
        if (allowedLocs.length === 0) continue

        const ordered = [...allowedLocs].sort(
          (a, b) => Number(Boolean(b.isSymlink)) - Number(Boolean(a.isSymlink))
        )
        const removedSet = new Set<string>()
        for (const loc of ordered) {
          removedSet.add(loc.dirPath)
          deletedPaths.push(loc.dirPath)
          if (loc.isSymlink) removedSymlinks += 1
        }
        grp.locations = grp.locations.filter((l) => !removedSet.has(l.dirPath))
        if (grp.locations.length === 0) {
          mockSkillHubState.unmanagedSkills = mockSkillHubState.unmanagedSkills.filter(
            (g) => g.slug !== slug
          )
        } else {
          grp.hasDuplicate = grp.locations.length > 1
          grp.hasDrift = new Set(grp.locations.map((l) => l.contentHash)).size > 1
        }
        deletedSkills += 1
      }

      for (const agent of mockSkillHubState.agentTargets) {
        agent.unmanagedCount = mockSkillHubState.unmanagedSkills.filter((g) =>
          g.locations.some((l) => l.agentIds.includes(agent.id))
        ).length
      }

      const archivedDirs = deletedPaths.length - removedSymlinks
      const tsStamp = new Date()
        .toISOString()
        .replace(/[-:]/g, '')
        .replace('T', '-')
        .slice(0, 15)
      const backupDir =
        deletedPaths.length > 0 ? `~/.sevo/trash/skills/${tsStamp}-batch-unmanaged` : ''
      const message =
        archivedDirs > 0 && removedSymlinks > 0
          ? `已清理 ${deletedSkills} 个 Skill 共 ${deletedPaths.length} 处，其中 ${removedSymlinks} 处软链仅移除链接，真实目录已备份至 ${backupDir}`
          : archivedDirs > 0
            ? `已清理 ${deletedSkills} 个 Skill 共 ${deletedPaths.length} 处，删前备份已保存至 ${backupDir}`
            : `已移除 ${deletedSkills} 个 Skill 共 ${removedSymlinks} 处软链，原指向目录未受影响`

      return {
        totalSkills: items.length,
        deletedSkills,
        deletedPaths,
        removedSymlinks,
        skippedCount,
        failedCount: failures.length,
        backupDir,
        failures,
        message,
        state: structuredClone(mockSkillHubState),
      } satisfies BatchDeleteSkillsResult
    }
    case 'sync_all_skills_multi_agent': {
      if (Array.isArray(args.projectIndexTargetAgents)) {
        mockSkillHubState.projectIndexTargetAgents = args.projectIndexTargetAgents as string[]
      }
      mockSkillHubState.lastSyncedAt = new Date().toLocaleString('zh-CN', { hour12: false })
      return {
        syncedDirs: ['~/.agents/skills', '~/.gemini/config/skills', '~/.claude/skills'],
        workflowMirrorsWritten: mockSkillHubState.workflowSkills.length,
        projectIndexSynced: mockSkillHubState.projectIndexSkills.length,
        warnings: [],
        state: structuredClone(mockSkillHubState),
      } satisfies SkillSyncMultiResult
    }
    default:
      throw new Error(`Unknown command: ${cmd}`)
  }
}
