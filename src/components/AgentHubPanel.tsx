import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Download,
  Layers,
  Loader2,
  Pencil,
  Plus,
  Radar,
  RefreshCw,
  Search,
  Server,
  Sparkles,
  Trash2,
  Zap,
} from 'lucide-react'
import { api } from '../api'
import type {
  AgentHubState,
  AgentIntegrationStatus,
  CustomAgentInput,
  IngestSourceStatus,
  IngestState,
  McpServerConfigInput,
  McpServerRecord,
  ScanSessionsResult,
} from '../types'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Input } from './ui/input'
import { Switch } from './ui/switch'
import { HelpTip, SimpleTooltip } from './ui/tooltip'

interface AgentHubPanelProps {
  ingestState?: IngestState | null
  scanningTarget?: string | null
  togglingSourceId?: string | null
  onScanSessions?: (sources?: string[]) => Promise<ScanSessionsResult | null>
  onToggleIngestSource?: (sourceId: string, enabled: boolean) => Promise<void>
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

const HARNESS_INGEST_SOURCE_MAP: Record<string, string[]> = {
  claude: ['claude', 'claude_memory'],
  codex: ['codex', 'codex_memory'],
  antigravity: ['antigravity', 'gemini_memory'],
  gemini: ['gemini_memory'],
  cursor: ['cursor', 'cursor_and_repo_rules'],
  opencode: ['opencode_memory'],
  pi: ['opencode_memory'],
  zcode: ['zcode', 'zcode_memory'],
  dsh: ['dsh'],
}

const ADE_SOURCE_IDS = new Set(['tspace', 'tspace_memory'])

function kvToText(map: Record<string, string>): string {
  return Object.entries(map)
    .map(([k, v]) => `${k}=${v}`)
    .join('\n')
}

function textToKv(raw: string): Record<string, string> {
  const out: Record<string, string> = {}
  for (const line of raw.split('\n')) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const idx = trimmed.indexOf('=')
    if (idx <= 0) continue
    const k = trimmed.slice(0, idx).trim()
    const v = trimmed.slice(idx + 1).trim()
    if (k) out[k] = v
  }
  return out
}

const MATRIX_GRID =
  'md:grid md:grid-cols-[minmax(175px,1.5fr)_72px_74px_82px_92px_96px_30px] md:items-center md:gap-1.5'

export function AgentHubPanel({
  ingestState,
  scanningTarget = null,
  togglingSourceId = null,
  onScanSessions,
  onToggleIngestSource,
  onNotify,
}: AgentHubPanelProps) {
  const [hub, setHub] = useState<AgentHubState | null>(null)
  const [loading, setLoading] = useState(true)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const [importing, setImporting] = useState(false)
  const [syncingAll, setSyncingAll] = useState(false)
  const [quickConnecting, setQuickConnecting] = useState(false)
  const [expandedAgentId, setExpandedAgentId] = useState<string | null>(null)
  const [showAllAgents, setShowAllAgents] = useState(false)
  const [showAllSources, setShowAllSources] = useState(false)
  const [agentQuery, setAgentQuery] = useState('')

  // MCP 弹窗状态
  const [mcpModalOpen, setMcpModalOpen] = useState(false)
  const [editingBuiltin, setEditingBuiltin] = useState(false)
  const [mcpId, setMcpId] = useState('')
  const [mcpTransport, setMcpTransport] = useState<'stdio' | 'http'>('stdio')
  const [mcpCommand, setMcpCommand] = useState('')
  const [mcpArgsText, setMcpArgsText] = useState('')
  const [mcpUrl, setMcpUrl] = useState('')
  const [mcpKvText, setMcpKvText] = useState('')
  const [mcpDesc, setMcpDesc] = useState('')
  const [mcpTargets, setMcpTargets] = useState<string[]>([])
  const [savingMcp, setSavingMcp] = useState(false)

  // 自定义 Harness 弹窗状态
  const [customModalOpen, setCustomModalOpen] = useState(false)
  const [customId, setCustomId] = useState('')
  const [customLabel, setCustomLabel] = useState('')
  const [customSkillsDir, setCustomSkillsDir] = useState('')
  const [customMcpPath, setCustomMcpPath] = useState('')
  const [customRulePath, setCustomRulePath] = useState('')
  const [customNotes, setCustomNotes] = useState('')
  const [savingCustom, setSavingCustom] = useState(false)

  const refreshHub = useCallback(async () => {
    try {
      const next = await api.getAgentHubState()
      setHub(next)
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      onNotify(`读取 Harness 接入状态失败：${msg}`, 'error')
    } finally {
      setLoading(false)
    }
  }, [onNotify])

  useEffect(() => {
    void refreshHub()
  }, [refreshHub])

  const agents = hub?.agents ?? []
  const servers = hub?.mcpServers ?? []
  const allSources = ingestState?.sources ?? []

  const sourceById = useMemo(() => {
    const map = new Map<string, IngestSourceStatus>()
    for (const s of allSources) map.set(s.id, s)
    return map
  }, [allSources])

  const adeSources = useMemo(
    () => allSources.filter((s) => ADE_SOURCE_IDS.has(s.id)),
    [allSources]
  )

  const agentLabelMap = useMemo(() => {
    const map = new Map<string, string>()
    for (const a of agents) map.set(a.id, a.label)
    return map
  }, [agents])

  const primaryAgents = useMemo(
    () =>
      agents.filter(
        (a) =>
          a.installed ||
          a.isCustom ||
          a.hookInstalled ||
          a.memoryTakeoverInstalled ||
          a.sevoMcpConnected
      ),
    [agents]
  )

  const extraAgents = useMemo(() => {
    const primarySet = new Set(primaryAgents.map((a) => a.id))
    const q = agentQuery.trim().toLowerCase()
    return agents
      .filter((a) => !primarySet.has(a.id))
      .filter(
        (a) =>
          !q ||
          a.label.toLowerCase().includes(q) ||
          a.id.toLowerCase().includes(q) ||
          a.skillsDir.toLowerCase().includes(q)
      )
  }, [agents, primaryAgents, agentQuery])

  const mcpCapableAgents = useMemo(() => agents.filter((a) => a.supportsMcp), [agents])

  const getHarnessSources = useCallback(
    (agentId: string): IngestSourceStatus[] => {
      const ids = HARNESS_INGEST_SOURCE_MAP[agentId] ?? []
      return ids
        .map((id) => sourceById.get(id))
        .filter((item): item is IngestSourceStatus => Boolean(item))
    },
    [sourceById]
  )

  const handleToggleHarnessIngest = async (
    agent: AgentIntegrationStatus,
    enabled: boolean
  ) => {
    if (!onToggleIngestSource) return
    const linked = getHarnessSources(agent.id)
    if (linked.length === 0) return
    setBusyKey(`ingest:${agent.id}`)
    try {
      for (const src of linked) {
        if (src.enabled !== enabled) {
          await onToggleIngestSource(src.id, enabled)
        }
      }
    } finally {
      setBusyKey(null)
    }
  }

  const handleQuickConnectInstalled = async () => {
    const targets = primaryAgents.filter((a) => a.installed)
    if (targets.length === 0) {
      onNotify('暂未检测到本机已安装的 Harness', 'info')
      return
    }
    setQuickConnecting(true)
    let mcpConnected = 0
    let ingestEnabled = 0
    try {
      let latestHub = hub
      for (const agent of targets) {
        if (agent.supportsMcp && !agent.sevoMcpConnected) {
          latestHub = await api.toggleAgentSevoMcp(agent.id, true)
          mcpConnected += 1
        }
        if (onToggleIngestSource) {
          for (const src of getHarnessSources(agent.id)) {
            if (!src.enabled) {
              await onToggleIngestSource(src.id, true)
              ingestEnabled += 1
            }
          }
        }
      }
      if (latestHub) setHub(latestHub)
      if (mcpConnected === 0 && ingestEnabled === 0) {
        onNotify('所有已检测 Harness 的采集与知识库 MCP 均已开启', 'info')
      } else {
        const parts: string[] = []
        if (mcpConnected > 0) parts.push(`接入 ${mcpConnected} 个知识库 MCP`)
        if (ingestEnabled > 0) parts.push(`启用 ${ingestEnabled} 项采集源`)
        onNotify(`一键推荐接入完成：${parts.join('，')}`, 'success')
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setQuickConnecting(false)
    }
  }

  const handleToggleHook = async (agent: AgentIntegrationStatus, enabled: boolean) => {
    setBusyKey(`hook:${agent.id}`)
    try {
      const next = await api.toggleAgentHooks(agent.id, enabled)
      setHub(next)
      onNotify(
        enabled ? `已为 ${agent.label} 开启 Sevo Hook` : `已关闭 ${agent.label} 的 Sevo Hook`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleToggleMemory = async (
    agent: AgentIntegrationStatus,
    enabled: boolean,
    disableNative?: boolean
  ) => {
    setBusyKey(`mem:${agent.id}`)
    try {
      const next = await api.toggleAgentMemoryTakeover(agent.id, enabled, disableNative)
      setHub(next)
      onNotify(
        enabled ? `已更新 ${agent.label} 的记忆接管配置` : `已关闭 ${agent.label} 的记忆接管`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleToggleSevoMcp = async (agent: AgentIntegrationStatus, enabled: boolean) => {
    setBusyKey(`mcp:${agent.id}`)
    try {
      const next = await api.toggleAgentSevoMcp(agent.id, enabled)
      setHub(next)
      onNotify(
        enabled
          ? `已将 Sevo 知识库 MCP 写入 ${agent.label}`
          : `已从 ${agent.label} 断开 Sevo 知识库 MCP`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleDeleteCustomAgent = async (agent: AgentIntegrationStatus) => {
    setBusyKey(`del-agent:${agent.id}`)
    try {
      const next = await api.deleteCustomAgent(agent.id)
      setHub(next)
      onNotify(`已移除自定义 Harness「${agent.label}」`, 'info')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleSaveCustomAgent = async () => {
    const input: CustomAgentInput = {
      id: customId.trim(),
      label: customLabel.trim(),
      skillsDir: customSkillsDir.trim(),
      mcpConfigPath: customMcpPath.trim(),
      memoryRulePath: customRulePath.trim(),
      notes: customNotes.trim(),
    }
    setSavingCustom(true)
    try {
      const next = await api.saveCustomAgent(input)
      setHub(next)
      setCustomModalOpen(false)
      setCustomId('')
      setCustomLabel('')
      setCustomSkillsDir('')
      setCustomMcpPath('')
      setCustomRulePath('')
      setCustomNotes('')
      onNotify(`已添加自定义 Harness「${input.label}」`, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingCustom(false)
    }
  }

  const handleImportMcps = async () => {
    setImporting(true)
    try {
      const res = await api.importExistingMcps()
      setHub(res.state)
      if (res.importedCount === 0 && res.mergedCount === 0) {
        onNotify(`已扫描 ${mcpCapableAgents.length} 个 Harness，未发现新增 MCP 服务`, 'info')
      } else {
        onNotify(
          `导入完成：新增 ${res.importedCount} 个 MCP，合并 ${res.mergedCount} 处目标关联`,
          'success'
        )
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setImporting(false)
    }
  }

  const handleSyncAllMcps = async () => {
    setSyncingAll(true)
    try {
      const res = await api.syncMcpsToAgents()
      setHub(res.state)
      if (res.warnings.length > 0) {
        onNotify(`同步完成但有告警：${res.warnings[0]}`, 'info')
      } else {
        onNotify(
          `已同步至 ${res.syncedAgents.length} 个 Harness · 写入 ${res.writtenEntries} 项、清理 ${res.removedEntries} 项`,
          'success'
        )
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncingAll(false)
    }
  }

  const openCreateMcp = () => {
    const installedMcpIds = mcpCapableAgents.filter((a) => a.installed).map((a) => a.id)
    setEditingBuiltin(false)
    setMcpId('')
    setMcpTransport('stdio')
    setMcpCommand('')
    setMcpArgsText('')
    setMcpUrl('')
    setMcpKvText('')
    setMcpDesc('')
    setMcpTargets(installedMcpIds.length > 0 ? installedMcpIds : ['claude', 'codex'])
    setMcpModalOpen(true)
  }

  const openEditMcp = (rec: McpServerRecord) => {
    setEditingBuiltin(rec.builtinSevo)
    setMcpId(rec.id)
    setMcpTransport(rec.transport === 'http' ? 'http' : 'stdio')
    setMcpCommand(rec.command)
    setMcpArgsText(rec.args.join(' '))
    setMcpUrl(rec.url)
    setMcpKvText(rec.transport === 'http' ? kvToText(rec.headers) : kvToText(rec.env))
    setMcpDesc(rec.description)
    setMcpTargets([...rec.targetAgents])
    setMcpModalOpen(true)
  }

  const handleToggleTargetAgent = (agentId: string) => {
    setMcpTargets((prev) =>
      prev.includes(agentId) ? prev.filter((id) => id !== agentId) : [...prev, agentId]
    )
  }

  const handleSaveMcp = async () => {
    const parsedArgs = mcpArgsText
      .split(/\s+/)
      .map((s) => s.trim())
      .filter(Boolean)
    const kv = textToKv(mcpKvText)
    const input: McpServerConfigInput = {
      id: mcpId.trim(),
      transport: mcpTransport,
      command: mcpTransport === 'stdio' ? mcpCommand.trim() : '',
      args: mcpTransport === 'stdio' ? parsedArgs : [],
      url: mcpTransport === 'http' ? mcpUrl.trim() : '',
      env: mcpTransport === 'stdio' ? kv : {},
      headers: mcpTransport === 'http' ? kv : {},
      enabled: true,
      targetAgents: mcpTargets,
      description: mcpDesc.trim(),
    }
    setSavingMcp(true)
    try {
      const next = await api.saveMcpServer(input)
      setHub(next)
      setMcpModalOpen(false)
      onNotify(`已保存 MCP「${input.id}」，点击「同步 MCP」即可分发`, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingMcp(false)
    }
  }

  const handleDeleteMcp = async (rec: McpServerRecord) => {
    setBusyKey(`del:${rec.id}`)
    try {
      const next = await api.deleteMcpServer(rec.id)
      setHub(next)
      onNotify(`已移除 MCP「${rec.id}」`, 'info')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const renderMatrixHeader = () => (
    <div
      className={clsx(
        'hidden border-b border-border/70 bg-muted/35 px-4 py-2 text-[11.5px] font-medium text-muted-foreground',
        MATRIX_GRID
      )}
    >
      <div>Harness</div>
      <div className="flex items-center justify-center gap-1">
        <span>采集</span>
        <HelpTip content="只读增量读取该客户端的本地会话日志与长期记忆，不改动任何原文件。" />
      </div>
      <div className="flex items-center justify-center gap-1">
        <span>Hook</span>
        <HelpTip content="会话启动时自动注入相关经验，结束或压缩前实时唤醒采集，保留原有钩子。" />
      </div>
      <div className="flex items-center justify-center gap-1">
        <span>记忆接管</span>
        <HelpTip content="在全局规则中写入 Sevo 托管块，统一沉淀经验，不改动原有手写规则。" />
      </div>
      <div className="flex items-center justify-center gap-1">
        <span>知识库 MCP</span>
        <HelpTip content="自动将本地 sevo-mcp 写入该 Harness 的 MCP 配置。" />
      </div>
      <div className="flex items-center justify-center gap-1">
        <span>关闭原生记忆</span>
        <HelpTip content="停用客户端自带的零散 Auto Memory，避免与 Sevo 重复消耗上下文。" />
      </div>
      <div />
    </div>
  )

  const renderHarnessRow = (agent: AgentIntegrationStatus) => {
    const expanded = expandedAgentId === agent.id
    const linkedSources = getHarnessSources(agent.id)
    const supportsIngest = linkedSources.length > 0 && Boolean(onToggleIngestSource)
    const ingestChecked = linkedSources.some((s) => s.enabled)
    const capturedTotal = linkedSources.reduce((acc, s) => acc + s.capturedCount, 0)
    const ingestBusy =
      busyKey === `ingest:${agent.id}` ||
      linkedSources.some((s) => togglingSourceId === s.id) ||
      scanningTarget !== null
    const hookBusy = busyKey === `hook:${agent.id}`
    const memBusy = busyKey === `mem:${agent.id}`
    const mcpBusy = busyKey === `mcp:${agent.id}`

    return (
      <li key={agent.id} className="transition-colors hover:bg-muted/25">
        <div className={clsx('px-4 py-2.5', MATRIX_GRID)}>
          {/* 列 1：Harness 名称与状态 */}
          <div className="flex min-w-0 items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-2">
              <span
                className={clsx(
                  'size-2 shrink-0 rounded-full',
                  agent.installed ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                )}
                title={agent.installed ? '本机已检测到' : '未发现本地配置'}
              />
              <span className="truncate text-[13px] font-medium text-foreground">{agent.label}</span>
              {agent.isCustom && <Badge color="zinc">自定义</Badge>}
              {capturedTotal > 0 && (
                <SimpleTooltip
                  content={linkedSources
                    .map((s) => `${s.label}：已采 ${s.capturedCount} 条`)
                    .join(' · ')}
                >
                  <span className="shrink-0 cursor-default rounded bg-muted px-1.5 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                    {capturedTotal} 线索
                  </span>
                </SimpleTooltip>
              )}
              {agent.existingMcpNames.length > 0 && (
                <SimpleTooltip
                  content={`当前已配 MCP：${agent.existingMcpNames.join('、')}`}
                >
                  <span className="shrink-0 cursor-default rounded bg-muted px-1.5 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                    {agent.existingMcpNames.length} MCP
                  </span>
                </SimpleTooltip>
              )}
              {agent.isCustom && (
                <button
                  type="button"
                  disabled={busyKey === `del-agent:${agent.id}`}
                  onClick={() => void handleDeleteCustomAgent(agent)}
                  title="移除自定义 Harness"
                  className="cursor-pointer rounded p-0.5 text-muted-foreground transition-colors hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400"
                >
                  <Trash2 className="size-3.5" />
                </button>
              )}
            </div>

            <button
              type="button"
              onClick={() => setExpandedAgentId(expanded ? null : agent.id)}
              aria-label="查看配置详情"
              className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground md:hidden"
            >
              {expanded ? (
                <ChevronDown className="size-3.5" strokeWidth={1.85} />
              ) : (
                <ChevronRight className="size-3.5" strokeWidth={1.85} />
              )}
            </button>
          </div>

          {/* 列 2：被动采集 */}
          <div className="hidden justify-center md:flex">
            {supportsIngest ? (
              <Switch
                aria-label={`${agent.label} 被动采集`}
                checked={ingestChecked}
                disabled={ingestBusy}
                color="emerald"
                onCheckedChange={(checked) => void handleToggleHarnessIngest(agent, checked)}
              />
            ) : (
              <span className="text-xs text-muted-foreground/35">—</span>
            )}
          </div>

          {/* 列 3：Hook */}
          <div className="hidden justify-center md:flex">
            {agent.supportsHooks ? (
              <Switch
                aria-label={`${agent.label} Hook`}
                checked={agent.hookInstalled}
                disabled={hookBusy}
                color="emerald"
                onCheckedChange={(checked) => void handleToggleHook(agent, checked)}
              />
            ) : (
              <span className="text-xs text-muted-foreground/35">—</span>
            )}
          </div>

          {/* 列 4：记忆接管 */}
          <div className="hidden justify-center md:flex">
            {agent.supportsMemoryTakeover ? (
              <Switch
                aria-label={`${agent.label} 记忆接管`}
                checked={agent.memoryTakeoverInstalled}
                disabled={memBusy}
                color="emerald"
                onCheckedChange={(checked) =>
                  void handleToggleMemory(
                    agent,
                    checked,
                    agent.supportsNativeAutoMemoryToggle
                      ? checked
                        ? agent.nativeAutoMemoryDisabled
                        : false
                      : undefined
                  )
                }
              />
            ) : (
              <span className="text-xs text-muted-foreground/35">—</span>
            )}
          </div>

          {/* 列 5：知识库 MCP */}
          <div className="hidden justify-center md:flex">
            {agent.supportsMcp ? (
              <Switch
                aria-label={`${agent.label} 知识库 MCP`}
                checked={agent.sevoMcpConnected}
                disabled={mcpBusy}
                color="emerald"
                onCheckedChange={(checked) => void handleToggleSevoMcp(agent, checked)}
              />
            ) : (
              <span className="text-xs text-muted-foreground/35">—</span>
            )}
          </div>

          {/* 列 6：关闭原生记忆 */}
          <div className="hidden justify-center md:flex">
            {agent.supportsNativeAutoMemoryToggle ? (
              <Switch
                aria-label={`${agent.label} 关闭原生记忆`}
                checked={agent.nativeAutoMemoryDisabled}
                disabled={memBusy}
                onCheckedChange={(checked) =>
                  void handleToggleMemory(agent, agent.memoryTakeoverInstalled, checked)
                }
              />
            ) : (
              <span className="text-xs text-muted-foreground/35">—</span>
            )}
          </div>

          {/* 列 7：展开路径与采集子项 */}
          <div className="hidden justify-end md:flex">
            <button
              type="button"
              onClick={() => setExpandedAgentId(expanded ? null : agent.id)}
              title={expanded ? '收起详情' : '查看路径与采集明细'}
              aria-label={expanded ? '收起详情' : '查看路径与采集明细'}
              className="inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            >
              {expanded ? (
                <ChevronDown className="size-3.5" strokeWidth={1.85} />
              ) : (
                <ChevronRight className="size-3.5" strokeWidth={1.85} />
              )}
            </button>
          </div>

          {/* 窄屏回退开关行 */}
          <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-2 md:hidden">
            {supportsIngest && (
              <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <span>采集</span>
                <Switch
                  checked={ingestChecked}
                  disabled={ingestBusy}
                  color="emerald"
                  onCheckedChange={(checked) => void handleToggleHarnessIngest(agent, checked)}
                />
              </label>
            )}
            {agent.supportsHooks && (
              <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <span>Hook</span>
                <Switch
                  checked={agent.hookInstalled}
                  disabled={hookBusy}
                  color="emerald"
                  onCheckedChange={(checked) => void handleToggleHook(agent, checked)}
                />
              </label>
            )}
            {agent.supportsMemoryTakeover && (
              <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <span>记忆接管</span>
                <Switch
                  checked={agent.memoryTakeoverInstalled}
                  disabled={memBusy}
                  color="emerald"
                  onCheckedChange={(checked) =>
                    void handleToggleMemory(
                      agent,
                      checked,
                      agent.supportsNativeAutoMemoryToggle
                        ? checked
                          ? agent.nativeAutoMemoryDisabled
                          : false
                        : undefined
                    )
                  }
                />
              </label>
            )}
            {agent.supportsMcp && (
              <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <span>知识库 MCP</span>
                <Switch
                  checked={agent.sevoMcpConnected}
                  disabled={mcpBusy}
                  color="emerald"
                  onCheckedChange={(checked) => void handleToggleSevoMcp(agent, checked)}
                />
              </label>
            )}
            {agent.supportsNativeAutoMemoryToggle && (
              <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <span>关闭原生记忆</span>
                <Switch
                  checked={agent.nativeAutoMemoryDisabled}
                  disabled={memBusy}
                  onCheckedChange={(checked) =>
                    void handleToggleMemory(agent, agent.memoryTakeoverInstalled, checked)
                  }
                />
              </label>
            )}
          </div>
        </div>

        {/* 展开详情：配置路径 + 关联采集子源独立控制 */}
        {expanded && (
          <div className="space-y-2.5 border-t border-border/50 bg-muted/25 px-4 py-3 text-[11px] text-muted-foreground">
            <div className="grid grid-cols-1 gap-x-6 gap-y-1 font-mono sm:grid-cols-2">
              <div className="truncate" title={agent.skillsDir}>
                <span className="text-muted-foreground/70">Skills: </span>
                <span>{agent.skillsDir}</span>
              </div>
              {agent.hookConfigPath && (
                <div className="truncate" title={agent.hookConfigPath}>
                  <span className="text-muted-foreground/70">Hook: </span>
                  <span>{agent.hookConfigPath}</span>
                </div>
              )}
              {agent.memoryConfigPath && (
                <div className="truncate" title={agent.memoryConfigPath}>
                  <span className="text-muted-foreground/70">规则: </span>
                  <span>{agent.memoryConfigPath}</span>
                </div>
              )}
              {agent.mcpConfigPath && (
                <div className="truncate" title={agent.mcpConfigPath}>
                  <span className="text-muted-foreground/70">MCP: </span>
                  <span>{agent.mcpConfigPath}</span>
                  {agent.mcpFormat && (
                    <span className="ml-1.5 rounded bg-muted px-1 py-0.5 text-[9.5px] uppercase">
                      {agent.mcpFormat}
                    </span>
                  )}
                </div>
              )}
            </div>

            {linkedSources.length > 0 && onToggleIngestSource && (
              <div className="space-y-1.5 border-t border-border/50 pt-2">
                <div className="text-[11px] font-medium text-foreground/80">关联采集源</div>
                <div className="space-y-1">
                  {linkedSources.map((src) => {
                    const scanningThis = scanningTarget === src.id
                    return (
                      <div
                        key={src.id}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-card/80 px-2.5 py-1.5"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span
                              className={clsx(
                                'size-1.5 rounded-full',
                                src.detected ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                              )}
                            />
                            <span className="text-xs font-medium text-foreground">{src.label}</span>
                            <span className="tabular-nums text-[11px] text-muted-foreground">
                              已采 {src.capturedCount} 条
                            </span>
                          </div>
                          <div className="truncate font-mono text-[10.5px] text-muted-foreground/80">
                            {src.locationHint}
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                          {onScanSessions && (
                            <Button
                              variant="ghost"
                              size="xs"
                              disabled={scanningTarget !== null}
                              onClick={() => void onScanSessions([src.id])}
                            >
                              <RefreshCw
                                className={clsx('size-3', scanningThis && 'animate-spin')}
                                strokeWidth={1.8}
                              />
                              <span>{scanningThis ? '扫描中…' : '单独扫描'}</span>
                            </Button>
                          )}
                          <Switch
                            aria-label={`切换 ${src.label}`}
                            checked={src.enabled}
                            disabled={togglingSourceId === src.id || scanningTarget !== null}
                            color="emerald"
                            onCheckedChange={(val) => void onToggleIngestSource(src.id, val)}
                          />
                        </div>
                      </div>
                    )
                  })}
                </div>
              </div>
            )}
          </div>
        )}
      </li>
    )
  }

  const renderSourceRow = (source: IngestSourceStatus) => {
    const isThisScanning = scanningTarget === source.id
    const isThisToggling = togglingSourceId === source.id
    return (
      <li
        key={source.id}
        className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5 transition-colors hover:bg-muted/25"
      >
        <div className="min-w-0 flex-1 space-y-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <span
              className={clsx(
                'size-2 shrink-0 rounded-full',
                source.detected ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
              )}
              title={source.detected ? '本机已检测到' : '未检测到本地数据'}
            />
            <span
              className={clsx(
                'text-[13px] font-medium',
                source.enabled ? 'text-foreground' : 'text-muted-foreground'
              )}
            >
              {source.label}
            </span>
            <span className="text-[11px] tabular-nums text-muted-foreground">
              已采 {source.capturedCount} 条
            </span>
          </div>
          <div
            title={source.locationHint}
            className="truncate pl-4 font-mono text-[11px] text-muted-foreground/80"
          >
            {source.locationHint}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2.5">
          {onScanSessions && (
            <Button
              variant="ghost"
              size="xs"
              disabled={scanningTarget !== null || isThisToggling}
              onClick={() => void onScanSessions([source.id])}
            >
              <RefreshCw
                className={clsx('size-3', isThisScanning && 'animate-spin')}
                strokeWidth={1.8}
              />
              <span>{isThisScanning ? '扫描中…' : '单独扫描'}</span>
            </Button>
          )}
          {onToggleIngestSource && (
            <Switch
              aria-label={`启用 ${source.label}`}
              color="emerald"
              checked={source.enabled}
              disabled={isThisToggling || scanningTarget !== null}
              onCheckedChange={(val) => void onToggleIngestSource(source.id, val)}
            />
          )}
        </div>
      </li>
    )
  }

  if (loading && !hub) {
    return (
      <div className="flex items-center gap-2 rounded-xl border border-border/70 bg-card px-4 py-8 text-xs text-muted-foreground">
        <Loader2 className="size-4 animate-spin" />
        <span>正在探测本机 Harness 与采集环境…</span>
      </div>
    )
  }

  const installedCount = agents.filter((a) => a.installed).length
  const hookEnabledCount = agents.filter((a) => a.hookInstalled).length
  const mcpConnectedCount = agents.filter((a) => a.sevoMcpConnected).length
  const enabledSourceCount = allSources.filter((s) => s.enabled).length
  const hasUnconnectedInstalled = primaryAgents.some(
    (a) =>
      a.installed &&
      ((a.supportsMcp && !a.sevoMcpConnected) ||
        getHarnessSources(a.id).some((s) => !s.enabled))
  )

  return (
    <div className="space-y-5">
      {/* 顶部紧凑状态与动作条 */}
      <section className="rounded-xl border border-border/70 bg-card p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[14px] font-semibold text-foreground">本机 Harness 矩阵</span>
            <HelpTip content="在一张表里统一管理各客户端的被动采集、Hook、记忆接管与知识库 MCP；写入时自动保留原有钩子、手写规则与私有服务。" />
            <span className="text-xs tabular-nums text-muted-foreground">
              已检测 {installedCount} · 采集源 {enabledSourceCount}/{allSources.length} · MCP{' '}
              {mcpConnectedCount} · Hook {hookEnabledCount}
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <Button variant="ghost" size="xs" onClick={() => void refreshHub()}>
              <RefreshCw className="size-3.5" strokeWidth={1.8} />
              <span>重新探测</span>
            </Button>

            {hasUnconnectedInstalled && (
              <Button
                variant="outline"
                size="xs"
                disabled={quickConnecting}
                onClick={() => void handleQuickConnectInstalled()}
                title="为所有本机已安装的 Harness 一键开启采集与知识库 MCP"
              >
                {quickConnecting ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.85} />
                )}
                <span>一键推荐接入</span>
              </Button>
            )}

            <Button variant="outline" size="xs" onClick={() => setCustomModalOpen(true)}>
              <Plus className="size-3.5" strokeWidth={1.8} />
              <span>自定义 Harness</span>
            </Button>
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/40 px-3 py-1.5 text-[11px] text-muted-foreground">
          <div className="flex min-w-0 items-center gap-1.5">
            <Zap
              className={clsx(
                'size-3 shrink-0',
                hub?.sevoMcpFound ? 'text-emerald-600 dark:text-emerald-400' : 'text-amber-500'
              )}
              strokeWidth={1.9}
            />
            <code className="truncate font-mono">{hub?.sevoMcpBinary || 'sevo-mcp'}</code>
          </div>
          <div className="flex shrink-0 items-center gap-3 tabular-nums">
            {ingestState?.lastScannedAt && (
              <span>上次扫描 {ingestState.lastScannedAt}</span>
            )}
            {hub && hub.recentHookEventCount > 0 ? (
              <span>Hook 唤醒 {hub.recentHookEventCount} 次</span>
            ) : (
              <span>{hub?.sevoMcpFound ? '执行器就绪' : '未检测到 sevo-mcp'}</span>
            )}
          </div>
        </div>
      </section>

      {/* 分区一：本机已检测 / 已接入 Harness 紧凑矩阵 */}
      <section className="space-y-2.5">
        {primaryAgents.length === 0 ? (
          <div className="rounded-xl border border-dashed border-border bg-card px-4 py-7 text-center text-xs text-muted-foreground">
            暂未检测到本机 Harness，可展开下方生态目录或点击「自定义 Harness」手动添加。
          </div>
        ) : (
          <div className="overflow-hidden rounded-xl border border-border/75 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
            {renderMatrixHeader()}
            <ul className="divide-y divide-border/55">
              {primaryAgents.map(renderHarnessRow)}
            </ul>
          </div>
        )}

        {/* 折叠：更多未安装的内置 Harness */}
        <div className="overflow-hidden rounded-xl border border-border/70 bg-card/60">
          <div className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5">
            <button
              type="button"
              onClick={() => setShowAllAgents((v) => !v)}
              className="inline-flex cursor-pointer items-center gap-1.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
            >
              {showAllAgents ? (
                <ChevronUp className="size-3.5" />
              ) : (
                <ChevronDown className="size-3.5" />
              )}
              <span>更多内置 Harness</span>
              <span className="rounded bg-muted px-1.5 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {agents.length - primaryAgents.length}
              </span>
            </button>

            {showAllAgents && (
              <div className="relative w-56">
                <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                <Input
                  value={agentQuery}
                  onChange={(e) => setAgentQuery(e.target.value)}
                  placeholder="搜索 Cursor / Windsurf / Trae…"
                  className="h-7 pl-8 text-xs"
                />
              </div>
            )}
          </div>

          {showAllAgents && (
            <div className="border-t border-border/60">
              {extraAgents.length === 0 ? (
                <div className="px-4 py-5 text-center text-xs text-muted-foreground">
                  没有匹配「{agentQuery}」的内置 Harness
                </div>
              ) : (
                <>
                  {renderMatrixHeader()}
                  <ul className="max-h-72 divide-y divide-border/55 overflow-y-auto">
                    {extraAgents.map(renderHarnessRow)}
                  </ul>
                </>
              )}
            </div>
          )}
        </div>
      </section>

      {/* 分区二：聚合工作台与采集源明细（TSpace 等 ADE + 全部细粒度采集源） */}
      {allSources.length > 0 && (
        <section className="space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Layers className="size-3.5 text-muted-foreground" strokeWidth={1.8} />
              <h3 className="text-[13.5px] font-semibold text-foreground">聚合工作台与采集源</h3>
              <HelpTip content="TSpace 等 ACP 聚合工作台的会话与助手记忆由 Sevo 直接只读采集，MCP / Hook / Skills 通过底层 Harness 穿透生效。" />
            </div>

            <button
              type="button"
              onClick={() => setShowAllSources((v) => !v)}
              className="inline-flex cursor-pointer items-center gap-1 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
            >
              <Radar className="size-3.5" strokeWidth={1.75} />
              <span>
                {showAllSources
                  ? '收起全部采集源'
                  : `查看全部 ${allSources.length} 项细粒度采集源`}
              </span>
              {showAllSources ? (
                <ChevronUp className="size-3.5" />
              ) : (
                <ChevronDown className="size-3.5" />
              )}
            </button>
          </div>

          {adeSources.length > 0 && !showAllSources && (
            <div className="overflow-hidden rounded-xl border border-border/75 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
              <ul className="divide-y divide-border/55">{adeSources.map(renderSourceRow)}</ul>
            </div>
          )}

          {showAllSources && (
            <div className="overflow-hidden rounded-xl border border-border/75 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
              <ul className="divide-y divide-border/55">{allSources.map(renderSourceRow)}</ul>
            </div>
          )}
        </section>
      )}

      {/* 分区三：MCP 注册表 */}
      <section className="space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h3 className="text-[13.5px] font-semibold text-foreground">MCP 注册表</h3>
            <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] leading-none font-medium tabular-nums text-muted-foreground">
              {servers.length}
            </span>
            <HelpTip content="一处维护并按各 Harness 原生 JSON / TOML 格式自动分发，环境变量支持 ${ENV_VAR} 引用。" />
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button
              variant="outline"
              size="xs"
              disabled={importing}
              onClick={() => void handleImportMcps()}
            >
              {importing ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <Download className="size-3.5" strokeWidth={1.8} />
              )}
              <span>导入本机 MCP</span>
            </Button>
            <Button
              variant="outline"
              size="xs"
              disabled={syncingAll}
              onClick={() => void handleSyncAllMcps()}
            >
              <RefreshCw
                className={clsx('size-3.5', syncingAll && 'animate-spin')}
                strokeWidth={1.8}
              />
              <span>{syncingAll ? '同步中…' : '同步 MCP'}</span>
            </Button>
            <Button variant="default" size="xs" onClick={openCreateMcp}>
              <Plus className="size-3.5" strokeWidth={1.8} />
              <span>添加 MCP</span>
            </Button>
          </div>
        </div>

        <div className="overflow-hidden rounded-xl border border-border/75 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
          {servers.length === 0 ? (
            <div className="px-4 py-7 text-center text-xs text-muted-foreground">
              暂无 MCP 配置，点击右上角「导入本机 MCP」或「添加 MCP」开始统一管理。
            </div>
          ) : (
            <ul className="divide-y divide-border/60">
              {servers.map((rec) => (
                <li
                  key={rec.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Server className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.75} />
                      <span className="font-mono text-[13px] font-semibold text-foreground">
                        {rec.id}
                      </span>
                      {rec.builtinSevo && <Badge color="emerald">内置</Badge>}
                      <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] uppercase text-muted-foreground">
                        {rec.transport}
                      </span>
                      {rec.targetAgents.length > 0 ? (
                        <div className="flex flex-wrap items-center gap-1">
                          {rec.targetAgents.map((aid) => (
                            <span
                              key={aid}
                              className="inline-flex items-center gap-0.5 rounded-md bg-emerald-500/10 px-1.5 py-0.5 text-[10.5px] font-medium text-emerald-700 dark:text-emerald-400"
                            >
                              <CheckCircle2 className="size-2.5" />
                              {agentLabelMap.get(aid) ?? aid}
                            </span>
                          ))}
                        </div>
                      ) : (
                        <span className="text-[11px] text-muted-foreground">未指定分发目标</span>
                      )}
                    </div>

                    <div className="truncate font-mono text-[11px] text-muted-foreground">
                      {rec.transport === 'http'
                        ? rec.url
                        : [rec.command, ...rec.args].filter(Boolean).join(' ')}
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1">
                    <Button variant="ghost" size="xs" onClick={() => openEditMcp(rec)}>
                      <Pencil className="size-3.5" strokeWidth={1.75} />
                      <span>编辑</span>
                    </Button>
                    {!rec.builtinSevo && (
                      <Button
                        variant="ghost"
                        size="xs"
                        disabled={busyKey === `del:${rec.id}`}
                        onClick={() => void handleDeleteMcp(rec)}
                        className="text-muted-foreground hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400"
                      >
                        <Trash2 className="size-3.5" strokeWidth={1.75} />
                        <span>删除</span>
                      </Button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>

      {/* 新增 / 编辑 MCP 弹窗 */}
      <Dialog open={mcpModalOpen} onClose={() => !savingMcp && setMcpModalOpen(false)} size="md">
        <DialogTitle>
          {editingBuiltin ? '编辑内置 Sevo MCP' : mcpId ? `编辑 MCP · ${mcpId}` : '添加 MCP'}
        </DialogTitle>
        <DialogDescription>
          保存后点击「同步 MCP」即可写入目标 Harness 配置。
        </DialogDescription>

        <DialogBody className="space-y-3.5">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">服务标识</label>
              <Input
                value={mcpId}
                disabled={editingBuiltin}
                onChange={(e) => setMcpId(e.target.value)}
                placeholder="唯一名称，如 github / context7"
              />
            </div>

            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">传输协议</label>
              <div className="inline-flex h-9 w-full items-center rounded-lg bg-muted p-0.5">
                <button
                  type="button"
                  disabled={editingBuiltin}
                  onClick={() => setMcpTransport('stdio')}
                  className={clsx(
                    'flex-1 cursor-pointer rounded-md py-1.5 text-xs font-medium transition-colors',
                    mcpTransport === 'stdio'
                      ? 'bg-card text-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  Stdio
                </button>
                <button
                  type="button"
                  disabled={editingBuiltin}
                  onClick={() => setMcpTransport('http')}
                  className={clsx(
                    'flex-1 cursor-pointer rounded-md py-1.5 text-xs font-medium transition-colors',
                    mcpTransport === 'http'
                      ? 'bg-card text-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  HTTP
                </button>
              </div>
            </div>
          </div>

          {mcpTransport === 'stdio' ? (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="space-y-1">
                <label className="text-xs font-medium text-foreground">启动命令</label>
                <Input
                  value={mcpCommand}
                  onChange={(e) => setMcpCommand(e.target.value)}
                  placeholder="npx / uvx / 可执行路径"
                />
              </div>
              <div className="space-y-1">
                <label className="text-xs font-medium text-foreground">启动参数</label>
                <Input
                  value={mcpArgsText}
                  onChange={(e) => setMcpArgsText(e.target.value)}
                  placeholder="空格分隔，如 -y @modelcontextprotocol/server-github"
                />
              </div>
            </div>
          ) : (
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">服务地址</label>
              <Input
                value={mcpUrl}
                onChange={(e) => setMcpUrl(e.target.value)}
                placeholder="https://developers.openai.com/mcp"
              />
            </div>
          )}

          <div className="space-y-1">
            <div className="flex items-center gap-1">
              <label className="text-xs font-medium text-foreground">
                {mcpTransport === 'stdio' ? '环境变量' : 'HTTP 请求头'}
              </label>
              <HelpTip
                content={
                  mcpTransport === 'stdio'
                    ? '每行一条 KEY=VALUE，支持使用 ${ENV_VAR} 引用本机环境变量。'
                    : '每行一条 Header=Value。'
                }
              />
            </div>
            <textarea
              rows={3}
              value={mcpKvText}
              onChange={(e) => setMcpKvText(e.target.value)}
              placeholder={
                mcpTransport === 'stdio'
                  ? 'GITHUB_TOKEN=${GITHUB_TOKEN}'
                  : 'Authorization=Bearer ${API_TOKEN}'
              }
              className="w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-xs text-foreground shadow-2xs outline-none transition-colors placeholder:text-muted-foreground focus:border-ring focus:ring-2 focus:ring-ring/20"
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">备注</label>
            <Input
              value={mcpDesc}
              onChange={(e) => setMcpDesc(e.target.value)}
              placeholder="选填，简短说明用途"
            />
          </div>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-xs">
              <label className="font-medium text-foreground">分发目标 Harness</label>
              <span className="tabular-nums text-muted-foreground">
                已选 {mcpTargets.length}/{mcpCapableAgents.length}
              </span>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {mcpCapableAgents.map((a) => {
                const selected = mcpTargets.includes(a.id)
                return (
                  <button
                    key={a.id}
                    type="button"
                    onClick={() => handleToggleTargetAgent(a.id)}
                    className={clsx(
                      'inline-flex cursor-pointer items-center gap-1 rounded-md border px-2 py-1 text-[11.5px] font-medium transition-colors',
                      selected
                        ? 'border-emerald-500/60 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                        : 'border-border/70 bg-card text-muted-foreground hover:text-foreground'
                    )}
                  >
                    <span>{a.label}</span>
                    {a.installed && (
                      <span className="size-1.5 rounded-full bg-emerald-500" title="本机已安装" />
                    )}
                  </button>
                )
              })}
            </div>
          </div>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" disabled={savingMcp} onClick={() => setMcpModalOpen(false)}>
            取消
          </Button>
          <Button variant="default" disabled={savingMcp} onClick={() => void handleSaveMcp()}>
            {savingMcp && <Loader2 className="size-3.5 animate-spin" />}
            <span>保存</span>
          </Button>
        </DialogActions>
      </Dialog>

      {/* 添加自定义 Harness 弹窗 */}
      <Dialog
        open={customModalOpen}
        onClose={() => !savingCustom && setCustomModalOpen(false)}
        size="md"
      >
        <DialogTitle>添加自定义 Harness</DialogTitle>
        <DialogDescription>
          配置目录路径后，即可参与 Skills 分发、MCP 同步与记忆接管。
        </DialogDescription>

        <DialogBody className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">标识</label>
              <Input
                value={customId}
                onChange={(e) => setCustomId(e.target.value)}
                placeholder="英文小写，如 my-harness"
              />
            </div>
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">名称</label>
              <Input
                value={customLabel}
                onChange={(e) => setCustomLabel(e.target.value)}
                placeholder="例如 My Harness"
              />
            </div>
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">Skills 目录</label>
            <Input
              value={customSkillsDir}
              onChange={(e) => setCustomSkillsDir(e.target.value)}
              placeholder="必填，支持 ~，如 ~/.my-harness/skills"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <div className="flex items-center gap-1">
              <label className="text-xs font-medium text-foreground">MCP 配置文件</label>
              <HelpTip content="标准 mcpServers 格式的 JSON 文件路径，留空则不参与 MCP 同步。" />
            </div>
            <Input
              value={customMcpPath}
              onChange={(e) => setCustomMcpPath(e.target.value)}
              placeholder="选填，如 ~/.my-harness/mcp.json"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <div className="flex items-center gap-1">
              <label className="text-xs font-medium text-foreground">全局规则文件</label>
              <HelpTip content="Markdown 规则文件路径，用于写入 Sevo 托管记忆区块。" />
            </div>
            <Input
              value={customRulePath}
              onChange={(e) => setCustomRulePath(e.target.value)}
              placeholder="选填，如 ~/.my-harness/AGENTS.md"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">备注</label>
            <Input
              value={customNotes}
              onChange={(e) => setCustomNotes(e.target.value)}
              placeholder="选填"
            />
          </div>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" disabled={savingCustom} onClick={() => setCustomModalOpen(false)}>
            取消
          </Button>
          <Button
            variant="default"
            disabled={savingCustom}
            onClick={() => void handleSaveCustomAgent()}
          >
            {savingCustom && <Loader2 className="size-3.5 animate-spin" />}
            <span>保存并接入</span>
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
