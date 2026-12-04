import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Download,
  Loader2,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  Sparkles,
  Trash2,
  Zap,
} from 'lucide-react'
import { api } from '../api'
import type {
  AgentHubState,
  AgentIntegrationStatus,
  CustomAgentInput,
  McpServerConfigInput,
  McpServerRecord,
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

interface AgentHubPanelProps {
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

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

export function AgentHubPanel({ onNotify }: AgentHubPanelProps) {
  const [hub, setHub] = useState<AgentHubState | null>(null)
  const [loading, setLoading] = useState(true)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const [importing, setImporting] = useState(false)
  const [syncingAll, setSyncingAll] = useState(false)
  const [expandedAgentId, setExpandedAgentId] = useState<string | null>(null)
  const [showAllAgents, setShowAllAgents] = useState(false)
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

  // 自定义 Agent 弹窗状态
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
      onNotify(`读取 Agent 接入状态失败：${msg}`, 'error')
    } finally {
      setLoading(false)
    }
  }, [onNotify])

  useEffect(() => {
    void refreshHub()
  }, [refreshHub])

  const agents = hub?.agents ?? []
  const servers = hub?.mcpServers ?? []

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

  const handleToggleHook = async (agent: AgentIntegrationStatus, enabled: boolean) => {
    setBusyKey(`hook:${agent.id}`)
    try {
      const next = await api.toggleAgentHooks(agent.id, enabled)
      setHub(next)
      onNotify(
        enabled
          ? `已为 ${agent.label} 开启 Sevo 生命周期 Hook（保留原有钩子）`
          : `已卸载 ${agent.label} 的 Sevo Hook`,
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
        enabled
          ? `已向 ${agent.label} 写入 Sevo 记忆接管块（保留手写规则）`
          : `已移除 ${agent.label} 的 Sevo 记忆接管块`,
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
          ? `已将 Sevo 知识库 MCP 同步写入 ${agent.label}`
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
      onNotify(`已移除自定义 Agent「${agent.label}」`, 'info')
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
      onNotify(`已添加自定义 Agent「${input.label}」，在 MCP 与 Skills 中心均可同步`, 'success')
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
        onNotify(`已扫描全生态 ${mcpCapableAgents.length} 家支持 MCP 的 Agent，未发现新服务`, 'info')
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
          `已同步至 ${res.syncedAgents.length} 个 Agent（写入 ${res.writtenEntries} 项，清理 ${res.removedEntries} 项）`,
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
      onNotify(`已保存 MCP「${input.id}」，点击「全部同步 MCP」即可分发到目标 Agent`, 'success')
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
      onNotify(`已从注册表移除「${rec.id}」，点「全部同步 MCP」可清理已托管副本`, 'info')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const renderAgentCard = (agent: AgentIntegrationStatus) => {
    const expanded = expandedAgentId === agent.id
    const hookBusy = busyKey === `hook:${agent.id}`
    const memBusy = busyKey === `mem:${agent.id}`
    const mcpBusy = busyKey === `mcp:${agent.id}`
    const hasAnyInteractiveSwitch =
      agent.supportsHooks || agent.supportsMemoryTakeover || agent.supportsMcp

    return (
      <div
        key={agent.id}
        className="flex flex-col justify-between rounded-xl border border-border/70 bg-card p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
      >
        <div className="space-y-3">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0 space-y-0.5">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[13.5px] font-semibold text-foreground">{agent.label}</span>
                <Badge color={agent.installed ? 'emerald' : 'zinc'}>
                  {agent.installed ? '已检测到' : '未发现配置'}
                </Badge>
                {agent.isCustom && <Badge color="zinc">自定义</Badge>}
                {agent.supportsMcp && (
                  <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] uppercase text-muted-foreground">
                    {agent.mcpFormat}
                  </span>
                )}
              </div>
              <p className="text-[11.5px] leading-snug text-muted-foreground">{agent.notes}</p>
            </div>
            {agent.isCustom && (
              <button
                type="button"
                disabled={busyKey === `del-agent:${agent.id}`}
                onClick={() => void handleDeleteCustomAgent(agent)}
                title="移除自定义 Agent"
                className="cursor-pointer rounded-md p-1 text-muted-foreground transition-colors hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400"
              >
                <Trash2 className="size-3.5" />
              </button>
            )}
          </div>

          {hasAnyInteractiveSwitch ? (
            <div className="divide-y divide-border/50 rounded-lg border border-border/60 bg-muted/15 px-3">
              {agent.supportsHooks && (
                <div className="flex items-center justify-between gap-3 py-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                      <Zap className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                      <span>生命周期 Hook</span>
                    </div>
                    <div className="text-[11px] text-muted-foreground">
                      启动自动注入记忆 · 结束/压缩实时唤醒采集
                    </div>
                  </div>
                  <Switch
                    checked={agent.hookInstalled}
                    disabled={hookBusy}
                    color="emerald"
                    onCheckedChange={(checked) => void handleToggleHook(agent, checked)}
                  />
                </div>
              )}

              {agent.supportsMemoryTakeover && (
                <div className="flex items-center justify-between gap-3 py-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                      <Sparkles className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                      <span>记忆接管协议块</span>
                    </div>
                    <div className="text-[11px] text-muted-foreground">
                      引导停用零散局部记忆，统一走 Sevo 提炼
                    </div>
                  </div>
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
                </div>
              )}

              {agent.supportsNativeAutoMemoryToggle && (
                <div className="flex items-center justify-between gap-3 py-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                      <ShieldCheck className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                      <span>关闭原生 Auto Memory</span>
                    </div>
                    <div className="text-[11px] text-muted-foreground">
                      写入 autoMemoryEnabled=false，避免重复消耗 Token
                    </div>
                  </div>
                  <Switch
                    checked={agent.nativeAutoMemoryDisabled}
                    disabled={memBusy}
                    onCheckedChange={(checked) =>
                      void handleToggleMemory(agent, agent.memoryTakeoverInstalled, checked)
                    }
                  />
                </div>
              )}

              {agent.supportsMcp && (
                <div className="flex items-center justify-between gap-3 py-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                      <Plug className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                      <span>接入 Sevo 知识库 MCP</span>
                    </div>
                    <div className="text-[11px] text-muted-foreground">
                      {agent.existingMcpNames.length > 0
                        ? `当前已配 ${agent.existingMcpNames.length} 个：${agent.existingMcpNames.slice(0, 3).join('、')}`
                        : '尚未配置任何 MCP 服务'}
                    </div>
                  </div>
                  <Switch
                    checked={agent.sevoMcpConnected}
                    disabled={mcpBusy}
                    color="emerald"
                    onCheckedChange={(checked) => void handleToggleSevoMcp(agent, checked)}
                  />
                </div>
              )}
            </div>
          ) : (
            <div className="rounded-lg border border-border/50 bg-muted/15 px-3 py-2 text-[11.5px] text-muted-foreground">
              该工具已纳入「Skills 中心」全生态盘点与镜像分发（目录：
              <code className="ml-1 font-mono text-[10.5px]">{agent.skillsDir}</code>）
            </div>
          )}
        </div>

        <div className="mt-2.5">
          <button
            type="button"
            onClick={() => setExpandedAgentId(expanded ? null : agent.id)}
            className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground transition-colors hover:text-foreground"
          >
            {expanded ? <ChevronUp className="size-3" /> : <ChevronDown className="size-3" />}
            <span>{expanded ? '收起路径详情' : '查看路径详情'}</span>
          </button>
          {expanded && (
            <div className="mt-2 space-y-1 rounded-lg bg-muted/35 px-2.5 py-2 font-mono text-[10.5px] text-muted-foreground">
              <div className="truncate" title={agent.skillsDir}>
                Skills: {agent.skillsDir}
                {agent.canonicalSkillsShared ? ' (通用共享)' : ''}
              </div>
              {agent.hookConfigPath && (
                <div className="truncate" title={agent.hookConfigPath}>
                  Hook: {agent.hookConfigPath}
                </div>
              )}
              {agent.memoryConfigPath && (
                <div className="truncate" title={agent.memoryConfigPath}>
                  规则: {agent.memoryConfigPath}
                </div>
              )}
              {agent.mcpConfigPath && (
                <div className="truncate" title={agent.mcpConfigPath}>
                  MCP: {agent.mcpConfigPath}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    )
  }

  if (loading && !hub) {
    return (
      <div className="flex items-center gap-2 rounded-xl border border-border/70 bg-card px-4 py-8 text-xs text-muted-foreground">
        <Loader2 className="size-4 animate-spin" />
        <span>正在探测全生态 Agent 配置与 MCP 环境…</span>
      </div>
    )
  }

  const installedCount = agents.filter((a) => a.installed).length
  const hookEnabledCount = agents.filter((a) => a.hookInstalled).length

  return (
    <div className="space-y-6">
      {/* 顶部概览与全局操作 */}
      <section className="rounded-xl border border-border/70 bg-card p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[14px] font-semibold text-foreground">
                全生态 Agent 接入与配置同步
              </span>
              <Badge color="emerald">本机已检测 {installedCount} 家</Badge>
              <Badge color="zinc">内置 + 自定义共 {agents.length} 家</Badge>
              <Badge color={hookEnabledCount > 0 ? 'emerald' : 'zinc'}>
                Hook 已接入 {hookEnabledCount}
              </Badge>
            </div>
            <p className="text-[12px] leading-relaxed text-muted-foreground">
              对齐 npx skills 生态目录，自动置顶本机已安装工具，并支持自由添加自定义 Agent；写入时始终保留原有 TSpace 钩子、手写规则与私有 MCP。
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" onClick={() => setCustomModalOpen(true)}>
              <Plus className="size-3.5" strokeWidth={1.8} />
              <span>自定义 Agent</span>
            </Button>

            <Button
              variant="outline"
              size="sm"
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
              variant="default"
              size="sm"
              disabled={syncingAll}
              onClick={() => void handleSyncAllMcps()}
            >
              <RefreshCw
                className={clsx('size-3.5', syncingAll && 'animate-spin')}
                strokeWidth={1.8}
              />
              <span>{syncingAll ? '同步中…' : '全部同步 MCP'}</span>
            </Button>
          </div>
        </div>

        <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/60 bg-muted/25 px-3 py-2 text-[11.5px] text-muted-foreground">
          <div className="flex min-w-0 items-center gap-1.5">
            <Zap
              className={clsx(
                'size-3.5 shrink-0',
                hub?.sevoMcpFound ? 'text-emerald-600 dark:text-emerald-400' : 'text-amber-500'
              )}
              strokeWidth={1.8}
            />
            <span className="shrink-0 font-medium text-foreground">原生执行器：</span>
            <code className="truncate font-mono text-[11px]">{hub?.sevoMcpBinary || 'sevo-mcp'}</code>
          </div>
          <div className="shrink-0 tabular-nums">
            {hub && hub.recentHookEventCount > 0
              ? `累计收到 ${hub.recentHookEventCount} 次 Hook 唤醒 · 最近 ${hub.lastHookEventAt}`
              : '开启任意 Agent Hook 后，会话结束或压缩前将自动实时唤醒采集'}
          </div>
        </div>
      </section>

      {/* 分区一：本机已检测 / 已启用 Agent */}
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="space-y-0.5">
            <h3 className="text-[13.5px] font-semibold text-foreground">
              本机已检测到与已接入的 Agent（{primaryAgents.length}）
            </h3>
            <p className="text-[12px] text-muted-foreground">
              所有开关均独立可逆，未安装的生态工具折叠在下方目录库中按需展开。
            </p>
          </div>
          <Button variant="ghost" size="sm" onClick={() => void refreshHub()}>
            <RefreshCw className="size-3.5" strokeWidth={1.8} />
            <span>重新探测</span>
          </Button>
        </div>

        {primaryAgents.length === 0 ? (
          <div className="rounded-xl border border-border/70 bg-card px-4 py-6 text-center text-xs text-muted-foreground">
            暂未在默认目录检测到已安装的 Coding Agent，可展开下方全部生态库或点击「自定义 Agent」手动接入。
          </div>
        ) : (
          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            {primaryAgents.map(renderAgentCard)}
          </div>
        )}

        {/* 折叠生态目录（支持搜索全部 26+ 内置 Agent） */}
        <div className="rounded-xl border border-border/70 bg-muted/15 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <button
              type="button"
              onClick={() => setShowAllAgents((v) => !v)}
              className="inline-flex cursor-pointer items-center gap-1.5 text-xs font-medium text-foreground"
            >
              {showAllAgents ? (
                <ChevronUp className="size-3.5" />
              ) : (
                <ChevronDown className="size-3.5" />
              )}
              <span>
                {showAllAgents
                  ? '收起更多支持的 Agent 生态库'
                  : `展开更多内置 Agent 生态库（还有 ${agents.length - primaryAgents.length} 家未安装工具）`}
              </span>
            </button>

            {showAllAgents && (
              <div className="relative w-56">
                <Search className="pointer-events-none absolute top-2 left-2.5 size-3.5 text-muted-foreground" />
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
            <div className="mt-3 grid grid-cols-1 gap-3 md:grid-cols-2">
              {extraAgents.map(renderAgentCard)}
              {extraAgents.length === 0 && (
                <div className="col-span-full py-4 text-center text-xs text-muted-foreground">
                  没有匹配「{agentQuery}」的内置 Agent，可点右上角「自定义 Agent」自由添加。
                </div>
              )}
            </div>
          )}
        </div>
      </section>

      {/* 分区二：统一 MCP 注册表 */}
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="space-y-0.5">
            <h3 className="text-[13.5px] font-semibold text-foreground">
              统一 MCP 注册表（跨 Agent 单真源）
            </h3>
            <p className="text-[12px] text-muted-foreground">
              一处维护并自动转为各工具原生 JSON / TOML / Windsurf serverUrl 格式分发，支持 `${'{ENV_VAR}'}` 占位符。
            </p>
          </div>
          <Button variant="outline" size="sm" onClick={openCreateMcp}>
            <Plus className="size-3.5" strokeWidth={1.8} />
            <span>添加 MCP 服务</span>
          </Button>
        </div>

        <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          {servers.length === 0 ? (
            <div className="px-4 py-8 text-center text-xs text-muted-foreground">
              暂无 MCP 配置，点击上方「导入本机 MCP」或「添加 MCP 服务」开始统一管理。
            </div>
          ) : (
            <ul className="divide-y divide-border/60">
              {servers.map((rec) => (
                <li
                  key={rec.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Server className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.75} />
                      <span className="font-mono text-[13px] font-semibold text-foreground">
                        {rec.id}
                      </span>
                      {rec.builtinSevo && <Badge color="emerald">Sevo 内置</Badge>}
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
                        <span className="text-[11px] text-muted-foreground">未选择同步目标</span>
                      )}
                    </div>

                    <div className="truncate font-mono text-[11px] text-muted-foreground">
                      {rec.transport === 'http'
                        ? rec.url
                        : [rec.command, ...rec.args].filter(Boolean).join(' ')}
                    </div>
                    {rec.description && (
                      <div className="text-[11.5px] text-muted-foreground">{rec.description}</div>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-1">
                    <Button variant="ghost" size="sm" onClick={() => openEditMcp(rec)}>
                      <Pencil className="size-3.5" strokeWidth={1.75} />
                      <span>编辑</span>
                    </Button>
                    {!rec.builtinSevo && (
                      <Button
                        variant="ghost"
                        size="sm"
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
          {editingBuiltin ? '编辑内置 Sevo MCP' : mcpId ? `编辑 MCP · ${mcpId}` : '添加 MCP 服务'}
        </DialogTitle>
        <DialogDescription>
          保存后点击「全部同步 MCP」，Sevo 会按各工具原生格式写入并保留非托管配置。
        </DialogDescription>

        <DialogBody className="space-y-3.5">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">服务标识（唯一名称）</label>
              <Input
                value={mcpId}
                disabled={editingBuiltin}
                onChange={(e) => setMcpId(e.target.value)}
                placeholder="例如 github / context7"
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
                  Stdio（本地命令）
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
                  HTTP / Streamable
                </button>
              </div>
            </div>
          </div>

          {mcpTransport === 'stdio' ? (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="space-y-1">
                <label className="text-xs font-medium text-foreground">启动命令（command）</label>
                <Input
                  value={mcpCommand}
                  onChange={(e) => setMcpCommand(e.target.value)}
                  placeholder="例如 npx / uvx / /path/to/bin"
                />
              </div>
              <div className="space-y-1">
                <label className="text-xs font-medium text-foreground">启动参数（空格分隔）</label>
                <Input
                  value={mcpArgsText}
                  onChange={(e) => setMcpArgsText(e.target.value)}
                  placeholder="例如 -y @modelcontextprotocol/server-github"
                />
              </div>
            </div>
          ) : (
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">服务地址（URL）</label>
              <Input
                value={mcpUrl}
                onChange={(e) => setMcpUrl(e.target.value)}
                placeholder="https://developers.openai.com/mcp"
              />
            </div>
          )}

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">
              {mcpTransport === 'stdio'
                ? '环境变量（每行 KEY=VALUE，推荐用 ${ENV_VAR} 引用本机变量）'
                : 'HTTP 请求头（每行 Header=Value）'}
            </label>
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
            <label className="text-xs font-medium text-foreground">用途备注（可选）</label>
            <Input
              value={mcpDesc}
              onChange={(e) => setMcpDesc(e.target.value)}
              placeholder="简短说明该 MCP 的用途"
            />
          </div>

          <div className="space-y-1.5">
            <label className="text-xs font-medium text-foreground">
              同步分发目标 Agent（支持 MCP 的 {mcpCapableAgents.length} 家）
            </label>
            <div className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-border/50 bg-muted/15 p-2">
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
            <span>保存配置</span>
          </Button>
        </DialogActions>
      </Dialog>

      {/* 添加自定义 Agent 弹窗 */}
      <Dialog
        open={customModalOpen}
        onClose={() => !savingCustom && setCustomModalOpen(false)}
        size="md"
      >
        <DialogTitle>添加自定义 Agent</DialogTitle>
        <DialogDescription>
          为任意新出或企业内部 Coding Agent 配置目录路径，立刻纳入 Sevo 的 Skills 盘点分发与 MCP / 规则同步。
        </DialogDescription>

        <DialogBody className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">Agent 标识（英文小写）</label>
              <Input
                value={customId}
                onChange={(e) => setCustomId(e.target.value)}
                placeholder="例如 my-agent"
              />
            </div>
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">显示名称</label>
              <Input
                value={customLabel}
                onChange={(e) => setCustomLabel(e.target.value)}
                placeholder="例如 My Coding Agent"
              />
            </div>
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">
              全局 Skills 目录路径（必填，支持 ~）
            </label>
            <Input
              value={customSkillsDir}
              onChange={(e) => setCustomSkillsDir(e.target.value)}
              placeholder="例如 ~/.my-agent/skills"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">
              MCP JSON 配置文件路径（可选，标准 mcpServers 格式）
            </label>
            <Input
              value={customMcpPath}
              onChange={(e) => setCustomMcpPath(e.target.value)}
              placeholder="例如 ~/.my-agent/mcp.json"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">
              全局规则 Markdown 文件路径（可选，用于围栏记忆接管）
            </label>
            <Input
              value={customRulePath}
              onChange={(e) => setCustomRulePath(e.target.value)}
              placeholder="例如 ~/.my-agent/AGENTS.md"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">备注（可选）</label>
            <Input
              value={customNotes}
              onChange={(e) => setCustomNotes(e.target.value)}
              placeholder="说明工具用途或特殊目录约定"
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
