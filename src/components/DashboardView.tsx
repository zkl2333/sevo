import { useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  ArrowRight,
  CheckCircle2,
  Eye,
  FileDiff,
  FolderGit2,
  Laptop,
  Loader2,
  Plug,
  RotateCcw,
  ShieldCheck,
  Sparkles,
  Square,
} from 'lucide-react'
import { computeLineDiff } from '../lib/lineDiff'
import type {
  AgentHubState,
  AgentIntegrationStatus,
  AutomationRuntimeState,
  AutomationSettings,
  Clue,
  CuratorEngineInfo,
  IngestState,
  Overview,
  P2pState,
  ProjectRuleGroup,
  Proposal,
  RsiHealthReport,
  SkillSyncState,
  TeamState,
} from '../types'
import { MarkdownViewer } from './MarkdownViewer'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from './ui/card'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Heading } from './ui/heading'

const HARNESS_SOURCE_MAP: Record<string, string[]> = {
  claude: ['claude', 'claude_memory'],
  codex: ['codex', 'codex_memory'],
  antigravity: ['antigravity', 'gemini_memory'],
  gemini: ['gemini_memory'],
  cursor: ['cursor', 'cursor_and_repo_rules'],
  opencode: ['opencode_memory'],
  pi: ['opencode_memory'],
  zcode: ['zcode', 'zcode_memory'],
  dsh: ['dsh'],
  tspace: ['tspace', 'tspace_memory'],
}

interface DashboardViewProps {
  overview: Overview | null
  proposals: Proposal[]
  clues: Clue[]
  curatorEngines: CuratorEngineInfo[]
  ingestState: IngestState | null
  agentHubState: AgentHubState | null
  skillSyncState: SkillSyncState | null
  teamState: TeamState | null
  p2pState: P2pState | null
  projectMappings: ProjectRuleGroup[]
  scanningSessions: boolean
  rsiReport: RsiHealthReport | null
  automationSettings: AutomationSettings | null
  automationRuntime: AutomationRuntimeState | null
  aiBusy?: boolean
  aiCancellable?: boolean
  undoingProposalId?: string | null
  onUndoProposal?: (proposalId: string) => Promise<void> | void
  onStopAutomation: () => void
  onScanSessions: () => void
  onOpenPending: () => void
  onOpenApprovedHistory: () => void
  onOpenKnowledge: (project?: string, noteId?: string) => void
  onOpenRunHistory: (runId?: string) => void
  onOpenToolsHub: () => void
  onOpenProjectMapping: () => void
  onOpenCuratorEngines: () => void
  onOpenP2p: () => void
  onOpenProjectSpaces: () => void
}

function shortModelName(model: string): string {
  const clean = model.trim()
  if (!clean) return '未配置'
  return clean.split('/').pop() || clean
}

function formatShortTime(raw?: string | null): string {
  const s = (raw || '').trim()
  if (!s) return '尚未扫描'
  const match = /\b(\d{2}:\d{2})(?::\d{2})?\b/.exec(s)
  return match ? match[1] : s
}

function modeBadgeInfo(mode?: string): { label: string; tone: 'emerald' | 'sky' | 'zinc' } {
  if (mode === 'autonomous') return { label: '全自动', tone: 'emerald' }
  if (mode === 'full_pipeline') return { label: '生成待审', tone: 'sky' }
  return { label: '手动', tone: 'zinc' }
}

function displayProposalKind(proposal: Proposal): string {
  if (proposal.targetType === 'skill') return 'Skill 更新'
  if (proposal.kind === '修正') return '修改'
  return proposal.kind
}

function isAgentConnected(agent: AgentIntegrationStatus, enabledSourceIds: Set<string>): boolean {
  if (agent.hookInstalled || agent.memoryTakeoverInstalled || agent.sevoMcpConnected) {
    return true
  }
  const linked = HARNESS_SOURCE_MAP[agent.id] ?? []
  return linked.some((id) => enabledSourceIds.has(id))
}

function harnessMethodText(agent: AgentIntegrationStatus, enabledSourceIds: Set<string>): string {
  const parts: string[] = []
  if (agent.hookInstalled) {
    parts.push('Hook')
  } else if (agent.memoryTakeoverInstalled) {
    parts.push('接管')
  }
  if (agent.sevoMcpConnected) {
    parts.push('MCP')
  }
  if (parts.length === 0) {
    const linked = HARNESS_SOURCE_MAP[agent.id] ?? []
    if (linked.some((id) => enabledSourceIds.has(id))) {
      parts.push('采集')
    }
  }
  return parts.length > 0 ? parts.join(' + ') : '未连接'
}

export function DashboardView({
  overview,
  proposals,
  clues,
  curatorEngines,
  ingestState,
  agentHubState,
  skillSyncState,
  teamState,
  p2pState,
  projectMappings,
  scanningSessions,
  rsiReport,
  automationSettings,
  automationRuntime,
  aiBusy = false,
  aiCancellable = false,
  undoingProposalId = null,
  onUndoProposal,
  onStopAutomation,
  onScanSessions,
  onOpenPending,
  onOpenApprovedHistory,
  onOpenKnowledge,
  onOpenRunHistory,
  onOpenToolsHub,
  onOpenProjectMapping,
  onOpenCuratorEngines,
  onOpenP2p,
  onOpenProjectSpaces,
}: DashboardViewProps) {
  const pendingProposals = useMemo(
    () => proposals.filter((p) => p.status === 'pending'),
    [proposals]
  )
  const evolutionFeed = useMemo(
    () =>
      proposals
        .filter((p) => p.status === 'approved' || p.status === 'undone')
        .slice(0, 6),
    [proposals]
  )
  const queuedInbox = useMemo(
    () => (teamState?.inbox ?? []).filter((i) => i.status === 'queued'),
    [teamState]
  )

  const [inspectProposal, setInspectProposal] = useState<Proposal | null>(null)
  const [inspectViewMode, setInspectViewMode] = useState<'diff' | 'preview'>('diff')
  const [inspectFullDiff, setInspectFullDiff] = useState(false)

  const openInspectProposal = (p: Proposal) => {
    setInspectProposal(p)
    setInspectFullDiff(false)
    const isNew = p.kind === '新增' && !p.beforeText.trim()
    setInspectViewMode(isNew ? 'preview' : 'diff')
  }

  const totalNotes = (overview?.personalNoteCount ?? 0) + (overview?.teamNoteCount ?? 0)
  const workflowSkills =
    overview?.workflowSkillCount ?? skillSyncState?.syncedCount ?? overview?.syncedSkillCount ?? 0
  const totalHits = overview?.totalHitCount ?? rsiReport?.totalHits ?? 0
  const activeHitNotes = overview?.activeHitNoteCount ?? 0
  const activeNotePct = totalNotes > 0 ? Math.round((activeHitNotes / totalNotes) * 100) : 0
  const sourceCursorCount = overview?.sourceCursorCount ?? 0
  const totalClueCount = overview?.totalClueCount ?? clues.length
  const dismissedClueCount =
    overview?.dismissedClueCount ?? clues.filter((c) => c.status === 'dismissed').length
  const noiseFilterPct =
    totalClueCount > 0 ? Math.round((dismissedClueCount / totalClueCount) * 1000) / 10 : 0
  const maintenanceCount = overview?.maintenanceCount ?? 0

  const enabledSourceIds = useMemo(() => {
    const set = new Set<string>()
    for (const src of ingestState?.sources ?? []) {
      if (src.enabled) set.add(src.id)
    }
    return set
  }, [ingestState])

  const installedAgents = useMemo(() => {
    const list = (agentHubState?.agents ?? []).filter((a) => a.installed)
    return [...list].sort((a, b) => {
      const ac = isAgentConnected(a, enabledSourceIds) ? 0 : 1
      const bc = isAgentConnected(b, enabledSourceIds) ? 0 : 1
      if (ac !== bc) return ac - bc
      return a.tier - b.tier
    })
  }, [agentHubState, enabledSourceIds])

  const installedCount = installedAgents.length
  const connectedCount = useMemo(
    () => installedAgents.filter((a) => isAgentConnected(a, enabledSourceIds)).length,
    [installedAgents, enabledSourceIds]
  )

  const visibleAgents = useMemo(
    () => (installedAgents.length > 8 ? installedAgents.slice(0, 7) : installedAgents),
    [installedAgents]
  )
  const overflowAgents = useMemo(
    () => (installedAgents.length > 8 ? installedAgents.slice(7) : []),
    [installedAgents]
  )
  const overflowConnectedCount = useMemo(
    () => overflowAgents.filter((a) => isAgentConnected(a, enabledSourceIds)).length,
    [overflowAgents, enabledSourceIds]
  )

  const availableEngines = useMemo(
    () => curatorEngines.filter((e) => e.available),
    [curatorEngines]
  )
  const preferredEngine = useMemo(
    () => availableEngines.find((e) => e.preferred) ?? availableEngines[0] ?? null,
    [availableEngines]
  )
  const qualityPrimary = automationSettings?.qualitySlots?.[0]
  const fastPrimary = automationSettings?.fastSlots?.[0] ?? qualityPrimary

  const qualityEngine = useMemo(() => {
    const id = qualityPrimary?.engineId?.trim() || ''
    return (id ? availableEngines.find((e) => e.id === id) : null) ?? preferredEngine
  }, [qualityPrimary?.engineId, availableEngines, preferredEngine])
  const fastEngine = useMemo(() => {
    const id = fastPrimary?.engineId?.trim() || ''
    return (id ? availableEngines.find((e) => e.id === id) : null) ?? qualityEngine
  }, [fastPrimary?.engineId, availableEngines, qualityEngine])

  const shortQuality = shortModelName(
    qualityPrimary?.model?.trim() || qualityEngine?.model || qualityEngine?.label || ''
  )
  const shortFast = shortModelName(
    fastPrimary?.model?.trim() || fastEngine?.model || fastEngine?.label || ''
  )

  const runs = automationRuntime?.recentRuns ?? []
  const okRunCount = useMemo(() => runs.filter((r) => r.ok).length, [runs])
  const pulseRuns = useMemo(() => {
    const slice = runs.slice(0, 20).reverse()
    const volumes = slice.map(
      (r) =>
        r.scannedAdded +
        r.triagedKept +
        r.triagedDismissed +
        (r.proposalsCreated + (r.autoAppliedCount ?? 0)) * 3
    )
    const maxVol = Math.max(1, ...volumes)
    return slice.map((r, idx) => ({
      run: r,
      ratio: Math.max(0.24, Math.min(1, volumes[idx] / maxVol)),
    }))
  }, [runs])

  const spaces = teamState?.spaces ?? []
  const projectRows = useMemo(() => {
    const hitMap = overview?.projectHitCounts ?? {}
    const noteCountMap = overview?.projectNoteCounts ?? {}
    const map = new Map<
      string,
      {
        project: string
        noteCount: number
        hitCount: number
        sharedMode: string | null
      }
    >()

    for (const group of projectMappings) {
      map.set(group.project, {
        project: group.project,
        noteCount: noteCountMap[group.project] ?? group.noteCount,
        hitCount: hitMap[group.project] ?? 0,
        sharedMode: null,
      })
    }

    for (const sp of spaces) {
      const existing = map.get(sp.project)
      if (existing) {
        existing.sharedMode = sp.mode
      } else {
        map.set(sp.project, {
          project: sp.project,
          noteCount: noteCountMap[sp.project] ?? sp.sharedNoteCount,
          hitCount: hitMap[sp.project] ?? 0,
          sharedMode: sp.mode,
        })
      }
    }

    for (const [project, cnt] of Object.entries(noteCountMap)) {
      if (!map.has(project)) {
        map.set(project, {
          project,
          noteCount: cnt,
          hitCount: hitMap[project] ?? 0,
          sharedMode: null,
        })
      }
    }

    for (const [project, hits] of Object.entries(hitMap)) {
      if (!map.has(project)) {
        map.set(project, {
          project,
          noteCount: noteCountMap[project] ?? 0,
          hitCount: hits,
          sharedMode: null,
        })
      }
    }

    return Array.from(map.values())
      .filter((r) => r.noteCount > 0 || r.hitCount > 0 || r.sharedMode !== null)
      .sort((a, b) => {
        if (b.hitCount !== a.hitCount) return b.hitCount - a.hitCount
        if (b.noteCount !== a.noteCount) return b.noteCount - a.noteCount
        return a.project.localeCompare(b.project, 'zh-CN')
      })
      .slice(0, 8)
  }, [overview?.projectHitCounts, overview?.projectNoteCounts, projectMappings, spaces])

  const maxProjectScore = useMemo(
    () => Math.max(1, ...projectRows.map((r) => Math.max(r.noteCount, r.hitCount))),
    [projectRows]
  )

  const staleCount = rsiReport?.staleAnchors.length ?? 0
  const recurCount = rsiReport?.recurringPitfalls.length ?? 0
  const skillIssues = rsiReport?.skillIssues ?? []
  const skillDriftCount = skillIssues.filter((i) => i.issueKind === 'drift').length
  const skillOtherIssueCount = skillIssues.filter((i) => i.issueKind !== 'drift').length
  const funnel = rsiReport?.funnel
  const recentWindowDays = funnel?.recentWindowDays ?? 14
  const recentExposed = funnel?.recentExposed ?? 0
  const recentReads = funnel?.recentReads ?? 0
  const recentReadRatePct =
    recentExposed > 0 ? Math.min(100, Math.round((recentReads / recentExposed) * 100)) : null
  const lowReadRescueCount = funnel?.lowReadRescueCount ?? 0
  const dormantNoteCount = funnel?.dormantNoteCount ?? rsiReport?.dormantNotes.length ?? 0
  const obsVerifiedCount = funnel?.observationVerifiedCount ?? 0
  const obsRolledBackCount = funnel?.observationRolledBackCount ?? 0
  const obsPendingCount = funnel?.observationPendingCount ?? 0
  const obsTotalCount = obsVerifiedCount + obsRolledBackCount + obsPendingCount
  const postHitRecurCount = funnel?.postHitRecurrenceCount ?? 0
  const exposedUnreadRecurCount = funnel?.exposedUnreadRecurrenceCount ?? 0
  const healthPendingCount = staleCount + recurCount + skillIssues.length + lowReadRescueCount

  const peers = p2pState?.peers ?? []
  const peerSummary =
    peers.length === 1 ? peers[0].deviceName : `${peers.length} 台设备`

  const modeMeta = modeBadgeInfo(automationSettings?.mode)
  const isRunning = Boolean(aiBusy || scanningSessions)
  const maxPendingLimit = automationSettings?.maxPendingProposals ?? 10
  const isPausedByPendingCap =
    automationSettings?.mode !== 'manual' && pendingProposals.length >= maxPendingLimit
  const isPaused =
    !isRunning && (isPausedByPendingCap || automationRuntime?.phase === 'paused')
  const pauseReason = isPausedByPendingCap
    ? `待确认已满 ${pendingProposals.length}/${maxPendingLimit}`
    : automationRuntime?.detail?.trim() || ''
  const headerStatusText =
    automationSettings?.mode === 'manual'
      ? '手动整理模式'
      : isPaused && isPausedByPendingCap
        ? `待确认已满 ${pendingProposals.length}/${maxPendingLimit}，后台提炼已暂停`
        : isPaused
          ? '后台整理已暂停'
          : '后台自动整理维护中'
  const confirmCount = pendingProposals.length + queuedInbox.length
  const firstConfirmTitle = pendingProposals[0]?.title || queuedInbox[0]?.title || ''
  const firstConfirmReason = pendingProposals[0]?.gateHoldReason?.trim() || ''

  const lastScannedShort = formatShortTime(ingestState?.lastScannedAt)
  const nextRunText = automationRuntime?.nextRunAt
    ? `下次检查 ${automationRuntime.nextRunAt}`
    : automationSettings?.mode === 'manual'
      ? '手动模式'
      : '定时巡检待命'

  return (
    <div className="space-y-4">
      {/* 页头 */}
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>总览</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            {headerStatusText} · {totalNotes} 篇笔记与 {workflowSkills} 项 Skill 已在编程会话中点阅{' '}
            {totalHits.toLocaleString()} 次。
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {isRunning ? (
            <>
              <Button variant="outline" size="sm" disabled>
                <Loader2 className="size-3.5 animate-spin text-sky-600 dark:text-sky-400" strokeWidth={2} />
                <span>运行中…</span>
              </Button>
              {aiCancellable && (
                <Button variant="outline" size="sm" onClick={onStopAutomation}>
                  <Square className="size-3 fill-current" strokeWidth={2} />
                  <span>停止</span>
                </Button>
              )}
            </>
          ) : (
            <Button variant="outline" size="sm" onClick={onScanSessions}>
              <Sparkles className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
              <span>立即整理</span>
            </Button>
          )}
        </div>
      </header>

      {/* 条件式待确认横幅：无待确认项时完全不渲染，占 0 高度 */}
      {confirmCount > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-amber-500/30 bg-amber-500/[0.08] px-4 py-2.5 text-xs text-amber-950 dark:border-amber-400/25 dark:bg-amber-500/[0.10] dark:text-amber-100">
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <span className="size-2 shrink-0 rounded-full bg-amber-500" aria-hidden="true" />
            <span className="shrink-0 font-medium">有 {confirmCount} 项待确认</span>
            {firstConfirmTitle && (
              <>
                <span className="shrink-0 text-amber-700/50 dark:text-amber-200/45" aria-hidden="true">
                  ·
                </span>
                <span className="min-w-0 truncate">{firstConfirmTitle}</span>
              </>
            )}
            {firstConfirmReason && (
              <span className="hidden min-w-0 truncate text-amber-800/80 dark:text-amber-200/80 sm:inline">
                — {firstConfirmReason}
              </span>
            )}
          </div>
          <Button
            variant="outline"
            size="xs"
            onClick={pendingProposals.length > 0 ? onOpenPending : onOpenProjectSpaces}
            className="shrink-0 border-amber-500/35 bg-background/80 text-amber-900 hover:bg-background dark:text-amber-100"
          >
            <span>去确认</span>
            <ArrowRight className="size-3" strokeWidth={1.9} />
          </Button>
        </div>
      )}

      {/* 顶部核心卡片：运行状态 */}
      <Card>
        <CardContent className="space-y-4 pt-4">
          {/* 卡片顶栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <span
                className={clsx(
                  'size-2 shrink-0 rounded-full',
                  isRunning
                    ? 'animate-pulse bg-sky-500'
                    : automationSettings?.mode === 'manual'
                      ? 'bg-zinc-400'
                      : isPaused
                        ? 'bg-amber-500'
                        : 'bg-emerald-500'
                )}
                aria-hidden="true"
              />
              <h2 className="text-[14px] font-semibold text-foreground">运行状态</h2>
              <Badge tone={modeMeta.tone}>{modeMeta.label}</Badge>
              {isPaused && <Badge tone="amber">已暂停</Badge>}
              {isPaused && pauseReason && (
                <span className="text-[12px] text-amber-700 dark:text-amber-300">
                  {pauseReason}
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-muted-foreground">
              <button
                type="button"
                onClick={onOpenCuratorEngines}
                className="inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-border/75 bg-muted/45 px-2.5 py-1 transition-colors hover:bg-muted hover:text-foreground"
                title="前往设置调整模型连接"
              >
                <span>
                  提炼 <code className="font-mono text-foreground">{shortQuality}</code>
                </span>
                <span className="text-border">·</span>
                <span>
                  初筛 <code className="font-mono text-foreground">{shortFast}</code>
                </span>
              </button>

              <button
                type="button"
                onClick={() => onOpenRunHistory()}
                className="inline-flex cursor-pointer items-center gap-1 rounded-md px-2 py-1 tabular-nums transition-colors hover:bg-muted hover:text-foreground"
              >
                {runs.length === 0 ? (
                  <span>暂无运行记录</span>
                ) : okRunCount === runs.length ? (
                  <span className="text-emerald-700 dark:text-emerald-400">
                    近 {runs.length} 次运行 全部成功
                  </span>
                ) : (
                  <span>
                    近 {runs.length} 次运行 成功 {okRunCount} 次
                  </span>
                )}
              </button>
            </div>
          </div>

          {/* 五列核心指标栅格 */}
          <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3 xl:grid-cols-5">
            <div className="flex flex-col justify-between rounded-lg border border-border/70 bg-muted/25 p-3">
              <div className="text-[11.5px] font-medium text-muted-foreground">1 · 采集经验</div>
              <div className="mt-1.5 flex items-baseline gap-1.5">
                <span className="text-xl font-semibold tracking-tight tabular-nums text-foreground">
                  {sourceCursorCount.toLocaleString()}
                </span>
                <span className="text-[11.5px] text-muted-foreground">场会话</span>
              </div>
              <div className="mt-1 truncate text-[11px] text-muted-foreground">
                覆盖 {connectedCount} 个本机 Harness
              </div>
              <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full rounded-full bg-emerald-500/80 transition-all duration-300"
                  style={{
                    width: `${
                      installedCount > 0
                        ? Math.max(sourceCursorCount > 0 ? 15 : 0, Math.round((connectedCount / installedCount) * 100))
                        : sourceCursorCount > 0
                          ? 60
                          : 0
                    }%`,
                  }}
                />
              </div>
            </div>

            <div className="flex flex-col justify-between rounded-lg border border-border/70 bg-muted/25 p-3">
              <div className="text-[11.5px] font-medium text-muted-foreground">2 · 过滤杂音</div>
              <div className="mt-1.5 flex items-baseline gap-1.5">
                <span className="text-xl font-semibold tracking-tight tabular-nums text-foreground">
                  {totalClueCount > 0 ? `${noiseFilterPct}%` : '就绪'}
                </span>
                {totalClueCount > 0 && (
                  <span className="text-[11.5px] text-muted-foreground">拦下</span>
                )}
              </div>
              <div className="mt-1 truncate text-[11px] text-muted-foreground">
                自动跳过派单与过程报错
              </div>
              <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full rounded-full bg-emerald-500/80 transition-all duration-300"
                  style={{ width: `${totalClueCount > 0 ? Math.min(100, Math.round(noiseFilterPct)) : 0}%` }}
                />
              </div>
            </div>

            <div className="flex flex-col justify-between rounded-lg border border-border/70 bg-muted/25 p-3">
              <div className="text-[11.5px] font-medium text-muted-foreground">3 · 自动入库</div>
              <div className="mt-1.5 flex items-baseline gap-1.5">
                <span className="text-xl font-semibold tracking-tight tabular-nums text-foreground">
                  {(totalNotes + workflowSkills).toLocaleString()}
                </span>
                <span className="text-[11.5px] text-muted-foreground">项沉淀</span>
              </div>
              <div className="mt-1 truncate text-[11px] tabular-nums text-muted-foreground">
                {totalNotes} 篇笔记 · {workflowSkills} 项 Skill
              </div>
              <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full rounded-full bg-emerald-500/80 transition-all duration-300"
                  style={{ width: `${totalNotes + workflowSkills > 0 ? 100 : 0}%` }}
                />
              </div>
            </div>

            <div className="flex flex-col justify-between rounded-lg border border-border/70 bg-muted/25 p-3">
              <div className="text-[11.5px] font-medium text-muted-foreground">4 · 实战点阅</div>
              <div className="mt-1.5 flex items-baseline gap-1.5">
                <span className="text-xl font-semibold tracking-tight tabular-nums text-foreground">
                  {totalHits.toLocaleString()}
                </span>
                <span className="text-[11.5px] text-muted-foreground">次</span>
              </div>
              <div className="mt-1 truncate text-[11px] tabular-nums text-muted-foreground">
                {activeNotePct}% 的笔记真正在用
              </div>
              <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full rounded-full bg-emerald-500/80 transition-all duration-300"
                  style={{ width: `${activeNotePct}%` }}
                />
              </div>
            </div>

            <div className="flex flex-col justify-between rounded-lg border border-border/70 bg-muted/25 p-3">
              <div className="text-[11.5px] font-medium text-muted-foreground">5 · 过期清理</div>
              <div className="mt-1.5 flex items-baseline gap-1.5">
                <span className="text-xl font-semibold tracking-tight tabular-nums text-foreground">
                  {maintenanceCount.toLocaleString()}
                </span>
                <span className="text-[11.5px] text-muted-foreground">次维护</span>
              </div>
              <div className="mt-1 truncate text-[11px] text-muted-foreground">
                改名自动跟进 · 不用自动归档
              </div>
              <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full rounded-full bg-emerald-500/80 transition-all duration-300"
                  style={{ width: `${maintenanceCount > 0 ? 100 : 0}%` }}
                />
              </div>
            </div>
          </div>

          {/* 卡片底栏脉冲条 */}
          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/65 pt-3 text-[11.5px] text-muted-foreground">
            <div className="tabular-nums">
              上次扫描 {lastScannedShort} · {nextRunText} · 会话结束自动触发
            </div>

            <div className="flex items-center gap-2.5">
              <span>近期运行</span>
              {pulseRuns.length === 0 ? (
                <span className="text-[11px] text-muted-foreground/70">暂无脉冲</span>
              ) : (
                <div className="flex h-4 items-end gap-0.5" aria-label="近期运行脉冲">
                  {pulseRuns.map(({ run, ratio }) => (
                    <button
                      key={run.id}
                      type="button"
                      onClick={() => onOpenRunHistory(run.id)}
                      title={`${run.finishedAt} · ${run.summary}`}
                      aria-label={`查看运行记录 ${run.finishedAt}`}
                      style={{ height: `${Math.round(ratio * 16)}px` }}
                      className={clsx(
                        'w-1.5 cursor-pointer rounded-[2px] transition-opacity hover:opacity-75',
                        run.ok
                          ? 'bg-emerald-500/85 dark:bg-emerald-400/85'
                          : 'bg-red-500/85 dark:bg-red-400/85'
                      )}
                    />
                  ))}
                </div>
              )}
            </div>
          </div>
        </CardContent>
      </Card>

      {/* 下方 12 列主栅格 */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
        {/* 左栏 7 列 */}
        <div className="space-y-4 lg:col-span-7">
          {/* 卡片 1：最近更新 */}
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>最近更新</CardTitle>
                <CardDescription>
                  后台自动完成的新增、修改与清理，觉得不对随时点撤回。
                </CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenApprovedHistory}>
                <span>全部记录</span>
                <ArrowRight className="size-3" strokeWidth={1.85} />
              </Button>
            </CardHeader>
            <CardContent>
              {evolutionFeed.length === 0 ? (
                <div className="flex items-center gap-2.5 rounded-lg bg-zinc-900/[0.025] px-4 py-4 text-xs text-muted-foreground dark:bg-white/[0.04]">
                  <CheckCircle2
                    className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400"
                    strokeWidth={1.8}
                  />
                  <span>
                    暂无已完成的更新记录，自动整理或人工采纳的改动会显示在这里并支持撤回。
                  </span>
                </div>
              ) : (
                <ul className="divide-y divide-border/60 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                  {evolutionFeed.map((item) => {
                    const isUndone = item.status === 'undone'
                    const isAutoRolledBack =
                      isUndone && item.observationStatus === 'auto_rolled_back'
                    const isUndoing = undoingProposalId === item.id
                    const summaryText = item.summaryPoints?.[0] || item.sourceContext
                    const subtitleText = isAutoRolledBack
                      ? item.rollbackReason?.trim() || summaryText
                      : summaryText
                    const timeText = (item.undoneAt || item.appliedAt || item.createdAt).slice(5, 16)
                    const kindLabel = displayProposalKind(item)
                    const kindTone =
                      item.targetType === 'skill'
                        ? 'sky'
                        : item.kind === '修正'
                          ? 'amber'
                          : item.kind === '新增'
                            ? 'green'
                            : 'zinc'
                    const targetLabel =
                      item.targetType === 'skill'
                        ? item.targetSkillSlug || 'Skills'
                        : item.project
                    return (
                      <li
                        key={item.id}
                        className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                      >
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            {isUndone ? (
                              isAutoRolledBack ? (
                                <Badge tone="amber">已自动回退</Badge>
                              ) : (
                                <Badge tone="zinc">已撤回</Badge>
                              )
                            ) : item.autoApplied ? (
                              <>
                                <Badge tone="emerald">自动完成</Badge>
                                {item.observationStatus === 'observing' && (
                                  <Badge tone="sky">观察 {item.observedSessions ?? 0}/3</Badge>
                                )}
                                {item.observationStatus === 'verified' && (
                                  <Badge tone="emerald">已验证</Badge>
                                )}
                              </>
                            ) : (
                              <Badge tone="green">已采纳</Badge>
                            )}
                            <Badge tone={kindTone}>{kindLabel}</Badge>
                            {targetLabel && <Badge tone="zinc">{targetLabel}</Badge>}
                            <span className="truncate text-[13px] font-medium text-foreground">
                              {item.title}
                            </span>
                          </div>
                          <div className="flex items-center gap-2 text-xs text-muted-foreground">
                            <span className="min-w-0 truncate">{subtitleText}</span>
                            {item.originLabel && (
                              <span className="hidden shrink-0 text-[11px] sm:inline">
                                · {item.originLabel}
                              </span>
                            )}
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-1.5">
                          <span className="hidden text-[11px] tabular-nums text-muted-foreground sm:inline">
                            {timeText}
                          </span>
                          <Button
                            variant="ghost"
                            size="xs"
                            onClick={() => openInspectProposal(item)}
                          >
                            <Eye className="size-3" strokeWidth={1.8} />
                            <span>查看</span>
                          </Button>
                          {!isUndone && onUndoProposal && (
                            <Button
                              variant="outline"
                              size="xs"
                              disabled={undoingProposalId !== null}
                              onClick={() => void onUndoProposal(item.id)}
                            >
                              {isUndoing ? (
                                <Loader2 className="size-3 animate-spin" strokeWidth={1.9} />
                              ) : (
                                <RotateCcw className="size-3" strokeWidth={1.9} />
                              )}
                              <span>{isUndoing ? '撤回中…' : '撤回'}</span>
                            </Button>
                          )}
                        </div>
                      </li>
                    )
                  })}
                </ul>
              )}
            </CardContent>
          </Card>

          {/* 卡片 2：各项目知识 */}
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>各项目知识</CardTitle>
                <CardDescription>点击项目查看对应笔记。</CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenProjectMapping}>
                <FolderGit2 className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                <span>管理目录</span>
              </Button>
            </CardHeader>
            <CardContent>
              {projectRows.length === 0 ? (
                <div className="rounded-lg border border-dashed border-border bg-muted/25 px-4 py-7 text-center text-xs text-muted-foreground">
                  还没有项目笔记，扫描本机会话或绑定代码仓库后会自动汇总在这里。
                </div>
              ) : (
                <ul className="space-y-1.5">
                  {projectRows.map((row) => {
                    const score = Math.max(row.noteCount, row.hitCount)
                    const widthPct = score > 0 ? Math.max(8, Math.round((score / maxProjectScore) * 100)) : 0
                    return (
                      <li key={row.project}>
                        <button
                          type="button"
                          onClick={() => onOpenKnowledge(row.project)}
                          className="group w-full cursor-pointer rounded-lg px-2.5 py-2 text-left transition-colors hover:bg-accent"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="truncate text-[13px] font-medium text-foreground">
                                {row.project}
                              </span>
                              {row.sharedMode && (
                                <Badge tone={row.sharedMode === 'peer' ? 'emerald' : 'sky'}>
                                  {row.sharedMode === 'peer' ? '平等互信' : '审稿发布'}
                                </Badge>
                              )}
                            </div>
                            <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                              {row.noteCount} 篇 · 点阅 {row.hitCount.toLocaleString()} 次
                            </span>
                          </div>
                          <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-muted">
                            <div
                              className="h-full rounded-full bg-gradient-to-r from-emerald-500/80 to-emerald-400/95 transition-all duration-300 group-hover:from-emerald-500 group-hover:to-teal-400"
                              style={{ width: `${widthPct}%` }}
                            />
                          </div>
                        </button>
                      </li>
                    )
                  })}
                </ul>
              )}
            </CardContent>
          </Card>
        </div>

        {/* 右栏 5 列 */}
        <div className="space-y-4 lg:col-span-5">
          {/* 卡片 1：知识库健康 */}
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>知识库健康</CardTitle>
                <CardDescription>
                  后台自动检查代码路径、重复踩坑和长期不用的笔记。
                </CardDescription>
              </div>
              {healthPendingCount === 0 ? (
                <Badge tone="emerald">正常</Badge>
              ) : (
                <Badge tone="sky">后台跟进中</Badge>
              )}
            </CardHeader>
            <CardContent>
              <div className="grid grid-cols-2 gap-2.5">
                <div className="rounded-lg border border-border/70 bg-muted/25 p-3">
                  <div className="text-[11.5px] font-medium text-muted-foreground">
                    代码路径检查
                  </div>
                  <div className="mt-1 text-[14px] font-semibold text-foreground">
                    {staleCount === 0 ? '全部有效' : `${staleCount} 项待核查`}
                  </div>
                  <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                    {staleCount === 0
                      ? `${totalNotes} 篇笔记引用的文件均存在`
                      : '代码仓库空闲后将自动更新路径'}
                  </p>
                </div>

                <div className="rounded-lg border border-border/70 bg-muted/25 p-3">
                  <div className="text-[11.5px] font-medium text-muted-foreground">同类踩坑</div>
                  <div className="mt-1 text-[14px] font-semibold text-foreground">
                    {recurCount === 0 ? '0 项未处理' : `${recurCount} 项跟进中`}
                  </div>
                  <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                    {postHitRecurCount > 0 || exposedUnreadRecurCount > 0
                      ? [
                          postHitRecurCount > 0 ? `${postHitRecurCount} 项已读复发` : '',
                          exposedUnreadRecurCount > 0 ? `${exposedUnreadRecurCount} 项未点阅` : '',
                        ]
                          .filter(Boolean)
                          .join(' · ')
                      : '发现重复问题会自动补充规则'}
                  </p>
                </div>

                <div className="rounded-lg border border-border/70 bg-muted/25 p-3">
                  <div className="text-[11.5px] font-medium text-muted-foreground">Skill 同步</div>
                  <div className="mt-1 text-[14px] font-semibold tabular-nums text-foreground">
                    {skillDriftCount === 0 && skillOtherIssueCount === 0
                      ? `${workflowSkills} / ${workflowSkills} 一致`
                      : `${skillDriftCount + skillOtherIssueCount} 项待同步`}
                  </div>
                  <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                    {skillDriftCount === 0 && skillOtherIssueCount === 0
                      ? '本机各工具版本完全一致'
                      : '后台将自动补齐或更新版本'}
                  </p>
                </div>

                <div className="rounded-lg border border-border/70 bg-muted/25 p-3">
                  <div className="text-[11.5px] font-medium text-muted-foreground">目录点阅转化</div>
                  <div className="mt-1 text-[14px] font-semibold tabular-nums text-foreground">
                    {recentReadRatePct !== null ? `${recentReadRatePct}%` : `${activeNotePct}%`}
                  </div>
                  <p className="mt-0.5 text-[11px] leading-4 tabular-nums text-muted-foreground">
                    {lowReadRescueCount > 0
                      ? `${lowReadRescueCount} 篇待优化触发词`
                      : recentReadRatePct !== null
                        ? `近 ${recentWindowDays} 天点阅 ${recentReads} / ${recentExposed} 场`
                        : dormantNoteCount > 0
                          ? `已休眠 ${dormantNoteCount} 篇长期未用笔记`
                          : '长期不用的笔记会自动休眠'}
                  </p>
                </div>
              </div>

              <div className="mt-3 flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-t border-border/65 pt-2.5 text-[11px] tabular-nums text-muted-foreground">
                <span>
                  {recentExposed > 0
                    ? `近 ${recentWindowDays} 天目录曝光 ${recentExposed} 场 · 点阅 ${recentReads} 次${dormantNoteCount > 0 ? ` · 已休眠 ${dormantNoteCount} 篇` : ''}`
                    : `活跃笔记 ${activeNotePct}% · 累计曝光 ${(funnel?.totalExposed ?? 0).toLocaleString()} 场${dormantNoteCount > 0 ? ` · 已休眠 ${dormantNoteCount} 篇` : ''}`}
                </span>
                <span>
                  {obsTotalCount > 0
                    ? `生效验证 ${obsVerifiedCount} 通过 · ${obsRolledBackCount} 回退${obsPendingCount > 0 ? ` · ${obsPendingCount} 观察中` : ''}`
                    : lowReadRescueCount > 0
                      ? `待优化触发词 ${lowReadRescueCount} 篇`
                      : '近期无待观察变更'}
                </span>
              </div>
            </CardContent>
          </Card>

          {/* 卡片 2：已接入 Harness */}
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>已接入 Harness</CardTitle>
                <CardDescription>
                  本机已连接的编程工具共用同一份知识库与 Skills。
                </CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenToolsHub}>
                <Plug className="size-3.5 text-muted-foreground" strokeWidth={1.75} />
                <span className="tabular-nums">
                  {connectedCount} / {installedCount} 已连接
                </span>
              </Button>
            </CardHeader>
            <CardContent className="space-y-3">
              {installedAgents.length === 0 ? (
                <button
                  type="button"
                  onClick={onOpenToolsHub}
                  className="w-full cursor-pointer rounded-lg border border-dashed border-border bg-muted/25 px-4 py-6 text-center text-xs text-muted-foreground transition-colors hover:bg-muted/45 hover:text-foreground"
                >
                  点击前往 Harness 接入页配置本机编程工具
                </button>
              ) : (
                <div className="grid grid-cols-2 gap-2">
                  {visibleAgents.map((agent) => {
                    const connected = isAgentConnected(agent, enabledSourceIds)
                    const methodText = harnessMethodText(agent, enabledSourceIds)
                    return (
                      <button
                        key={agent.id}
                        type="button"
                        onClick={onOpenToolsHub}
                        className="flex cursor-pointer items-center justify-between gap-2 rounded-lg border border-border/70 bg-muted/25 px-2.5 py-2 text-left transition-colors hover:border-foreground/20 hover:bg-muted/45"
                      >
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span
                            className={clsx(
                              'size-1.5 shrink-0 rounded-full',
                              connected ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-600'
                            )}
                          />
                          <span className="truncate text-xs font-medium text-foreground">
                            {agent.label}
                          </span>
                        </div>
                        <span className="shrink-0 text-[10.5px] text-muted-foreground">
                          {methodText}
                        </span>
                      </button>
                    )
                  })}

                  {overflowAgents.length > 0 && (
                    <button
                      type="button"
                      onClick={onOpenToolsHub}
                      className="flex cursor-pointer items-center justify-between gap-2 rounded-lg border border-border/70 bg-muted/25 px-2.5 py-2 text-left transition-colors hover:border-foreground/20 hover:bg-muted/45"
                    >
                      <span className="truncate text-xs font-medium text-foreground">
                        其余 {overflowAgents.length} 个工具
                      </span>
                      <span className="shrink-0 text-[10.5px] text-muted-foreground">
                        {overflowConnectedCount > 0 ? '已连接' : '查看全部'}
                      </span>
                    </button>
                  )}
                </div>
              )}

              {/* 底栏：设备加密直连状态 */}
              <button
                type="button"
                onClick={onOpenP2p}
                className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-lg border border-border/65 bg-muted/30 px-3 py-2 text-left text-[11.5px] text-muted-foreground transition-colors hover:bg-muted/55 hover:text-foreground"
              >
                <div className="flex min-w-0 items-center gap-2">
                  {peers.length > 0 ? (
                    <ShieldCheck className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
                  ) : (
                    <Laptop className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.8} />
                  )}
                  <span className="truncate">
                    {peers.length > 0
                      ? `${p2pState?.deviceName || '本机'} ↔ ${peerSummary} · 加密直连 · 已同步`
                      : '点击配对其他电脑开启加密直连同步'}
                  </span>
                </div>
                <ArrowRight className="size-3 shrink-0 opacity-60" strokeWidth={1.85} />
              </button>
            </CardContent>
          </Card>
        </div>
      </div>

      {/* 最近更新只读详情与撤回弹窗 */}
      <Dialog
        open={Boolean(inspectProposal)}
        onClose={() => {
          if (undoingProposalId === null) setInspectProposal(null)
        }}
        size="2xl"
      >
        {inspectProposal && (() => {
          const isUndone = inspectProposal.status === 'undone'
          const isDeleteCleanup =
            inspectProposal.kind === '清理' && !inspectProposal.afterText.trim()
          const diff = computeLineDiff(
            inspectProposal.beforeText,
            inspectProposal.afterText,
            inspectFullDiff ? 9999 : 3
          )
          const hasHunks = diff.lines.some((l) => l.kind === 'hunk')
          const isUndoing = undoingProposalId === inspectProposal.id
          const stripFm = (raw: string) => {
            if (inspectProposal.targetType !== 'skill') return raw
            const norm = raw.replace(/\r\n/g, '\n')
            const m = /^---\n[\s\S]*?\n---\n*/.exec(norm)
            return m ? norm.slice(m[0].length).trimStart() : raw
          }
          return (
            <>
              <div className="shrink-0 space-y-1.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  {isUndone ? (
                    inspectProposal.observationStatus === 'auto_rolled_back' ? (
                      <Badge tone="amber">已自动回退</Badge>
                    ) : (
                      <Badge tone="zinc">已撤回</Badge>
                    )
                  ) : inspectProposal.autoApplied ? (
                    <>
                      <Badge tone="emerald">自动完成</Badge>
                      {inspectProposal.observationStatus === 'observing' && (
                        <Badge tone="sky">
                          观察 {inspectProposal.observedSessions ?? 0}/3
                        </Badge>
                      )}
                      {inspectProposal.observationStatus === 'verified' && (
                        <Badge tone="emerald">已验证</Badge>
                      )}
                    </>
                  ) : (
                    <Badge tone="green">已采纳</Badge>
                  )}
                  <Badge
                    tone={
                      inspectProposal.targetType === 'skill'
                        ? 'sky'
                        : inspectProposal.kind === '修正'
                          ? 'amber'
                          : inspectProposal.kind === '新增'
                            ? 'green'
                            : 'zinc'
                    }
                  >
                    {displayProposalKind(inspectProposal)}
                  </Badge>
                  {inspectProposal.targetType === 'skill' ? (
                    <Badge tone="zinc">
                      {inspectProposal.targetSkillSlug || 'Skills'}
                    </Badge>
                  ) : (
                    <Badge tone="zinc">{inspectProposal.project}</Badge>
                  )}
                </div>
                <DialogTitle>{inspectProposal.title}</DialogTitle>
                <DialogDescription>
                  {isUndone
                    ? `已于 ${inspectProposal.undoneAt || inspectProposal.createdAt} 撤回`
                    : `${inspectProposal.autoApplied ? '自动完成' : '采纳'}于 ${
                        inspectProposal.appliedAt || inspectProposal.createdAt
                      }`}
                  {inspectProposal.targetFilePath ? ` · ${inspectProposal.targetFilePath}` : ''}
                </DialogDescription>
              </div>

              <DialogBody className="space-y-3">
                {inspectProposal.observationStatus === 'auto_rolled_back' &&
                  inspectProposal.rollbackReason?.trim() && (
                    <div className="flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/[0.08] px-3.5 py-2.5 text-xs text-amber-900 dark:border-amber-400/30 dark:bg-amber-500/[0.10] dark:text-amber-200">
                      <RotateCcw
                        className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
                        strokeWidth={1.9}
                      />
                      <div className="min-w-0 flex-1 font-medium">
                        回退原因：{inspectProposal.rollbackReason.trim()}
                      </div>
                    </div>
                  )}

                {inspectProposal.summaryPoints && inspectProposal.summaryPoints.length > 0 && (
                  <div className="rounded-lg border border-emerald-500/20 bg-emerald-500/[0.04] px-3.5 py-2.5 dark:border-emerald-400/20 dark:bg-emerald-500/[0.06]">
                    <div className="text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                      改动要点
                    </div>
                    <ul className="mt-1 space-y-1 text-[13px] leading-5 text-foreground">
                      {inspectProposal.summaryPoints.map((pt, idx) => (
                        <li key={idx} className="flex items-start gap-2">
                          <span
                            className="mt-2 size-1.5 shrink-0 rounded-full bg-emerald-500/80"
                            aria-hidden="true"
                          />
                          <span className="min-w-0 flex-1 text-pretty">{pt}</span>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {inspectProposal.sourceContext && (
                  <div className="rounded-lg bg-muted/45 px-3.5 py-2.5">
                    <div className="text-[11px] font-medium text-muted-foreground">来源说明</div>
                    <p className="mt-1 text-[12.5px] leading-5 text-pretty text-foreground/90">
                      {inspectProposal.sourceContext}
                    </p>
                  </div>
                )}

                <div className="overflow-hidden rounded-lg border border-border bg-card">
                  <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 bg-muted/40 px-3 py-1.5 text-xs">
                    <div className="flex items-center gap-2">
                      {isDeleteCleanup ? (
                        <span className="text-[11.5px] font-medium text-muted-foreground">
                          整篇移除预览
                        </span>
                      ) : (
                        <>
                          <div className="inline-flex h-7 items-center rounded-md bg-muted/80 p-0.5">
                            <button
                              type="button"
                              onClick={() => setInspectViewMode('diff')}
                              className={clsx(
                                'inline-flex h-6 cursor-pointer items-center gap-1 rounded px-2 text-[11.5px] font-medium transition-colors',
                                inspectViewMode === 'diff'
                                  ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                  : 'text-muted-foreground hover:text-foreground'
                              )}
                            >
                              <FileDiff className="size-3" strokeWidth={1.75} />
                              <span>改动对比</span>
                            </button>
                            <button
                              type="button"
                              onClick={() => setInspectViewMode('preview')}
                              className={clsx(
                                'inline-flex h-6 cursor-pointer items-center gap-1 rounded px-2 text-[11.5px] font-medium transition-colors',
                                inspectViewMode === 'preview'
                                  ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                  : 'text-muted-foreground hover:text-foreground'
                              )}
                            >
                              <Eye className="size-3" strokeWidth={1.75} />
                              <span>排版预览</span>
                            </button>
                          </div>
                          {inspectViewMode === 'diff' && (hasHunks || inspectFullDiff) && (
                            <button
                              type="button"
                              onClick={() => setInspectFullDiff((prev) => !prev)}
                              className="inline-flex h-6 cursor-pointer items-center rounded px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            >
                              {inspectFullDiff ? '折叠未改段落' : '展开上下文'}
                            </button>
                          )}
                        </>
                      )}
                    </div>
                    <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                      -{diff.removedCount} / +{diff.addedCount} 行
                    </span>
                  </div>

                  {isDeleteCleanup ? (
                    <div className="bg-red-500/10 px-3.5 py-2.5 font-mono text-xs leading-5 text-red-900 dark:bg-red-500/15 dark:text-red-300">
                      {inspectProposal.beforeText.trim() ? (
                        inspectProposal.beforeText.split('\n').map((line, idx) => (
                          <div key={idx} className="whitespace-pre-wrap break-words">
                            - {line}
                          </div>
                        ))
                      ) : (
                        <div>已归档清理该长期未用或过时笔记，支持一键恢复原稿。</div>
                      )}
                    </div>
                  ) : inspectViewMode === 'preview' ? (
                    <div className="px-4 py-3.5">
                      <MarkdownViewer content={stripFm(inspectProposal.afterText)} />
                    </div>
                  ) : !diff.hasChanges ? (
                    <div className="px-4 py-6 text-center text-xs text-muted-foreground">
                      内容无逐行差异，可切换「排版预览」查看全文。
                    </div>
                  ) : (
                    <div className="font-mono text-xs leading-5">
                      {diff.lines.map((line, idx) =>
                        line.kind === 'hunk' ? (
                          <div
                            key={idx}
                            className="border-y border-border/60 bg-muted/70 px-3.5 py-1 text-center text-[11px] text-muted-foreground select-none"
                          >
                            {line.text}
                          </div>
                        ) : (
                          <div
                            key={idx}
                            className={clsx(
                              'flex items-start px-3 py-0.5',
                              line.kind === 'add' &&
                                'bg-emerald-500/10 text-emerald-900 dark:bg-emerald-500/15 dark:text-emerald-300',
                              line.kind === 'remove' &&
                                'bg-red-500/10 text-red-900 dark:bg-red-500/15 dark:text-red-300',
                              line.kind === 'context' && 'text-muted-foreground'
                            )}
                          >
                            <span className="w-8 shrink-0 pr-2 text-right text-[10.5px] tabular-nums text-muted-foreground/70 select-none">
                              {line.oldLine ?? ''}
                            </span>
                            <span className="w-8 shrink-0 pr-2 text-right text-[10.5px] tabular-nums text-muted-foreground/70 select-none">
                              {line.newLine ?? ''}
                            </span>
                            <span className="w-4 shrink-0 font-semibold opacity-70 select-none">
                              {line.kind === 'add' ? '+' : line.kind === 'remove' ? '-' : ' '}
                            </span>
                            <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">
                              {line.text || ' '}
                            </span>
                          </div>
                        )
                      )}
                    </div>
                  )}
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={isUndoing}
                  onClick={() => setInspectProposal(null)}
                >
                  关闭
                </Button>
                {!isUndone && onUndoProposal && (
                  <Button
                    variant="outline"
                    disabled={undoingProposalId !== null}
                    onClick={async () => {
                      await onUndoProposal(inspectProposal.id)
                      setInspectProposal(null)
                    }}
                  >
                    {isUndoing ? (
                      <Loader2 className="size-3.5 animate-spin" strokeWidth={1.9} />
                    ) : (
                      <RotateCcw className="size-3.5" strokeWidth={1.9} />
                    )}
                    <span>{isUndoing ? '撤回中…' : '撤回此次变更'}</span>
                  </Button>
                )}
              </DialogActions>
            </>
          )
        })()}
      </Dialog>
    </div>
  )
}
