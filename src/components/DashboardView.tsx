import { useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  ArrowRight,
  BookOpen,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Cpu,
  Eye,
  FileDiff,
  FolderGit2,
  Inbox,
  Layers,
  Loader2,
  Radar,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Users,
  Zap,
} from 'lucide-react'
import { computeLineDiff } from '../lib/lineDiff'
import type {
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
  RsiSkillIssueItem,
  SkillSyncState,
  TeamState,
} from '../types'
import { Heading } from './ui/heading'
import { AutomationPipelineCard } from './AutomationPipelineCard'
import { MarkdownViewer } from './MarkdownViewer'
import { RsiHealthPanel } from './RsiHealthPanel'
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
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'

interface DashboardViewProps {
  overview: Overview | null
  proposals: Proposal[]
  clues: Clue[]
  curatorEngines: CuratorEngineInfo[]
  ingestState: IngestState | null
  skillSyncState: SkillSyncState | null
  teamState: TeamState | null
  p2pState: P2pState | null
  projectMappings: ProjectRuleGroup[]
  scanningSessions: boolean
  syncingAllPeers: boolean
  syncingPeerId: string | null
  rsiReport: RsiHealthReport | null
  rsiLoading: boolean
  healingNoteKey: string | null
  healingSkillKey: string | null
  cleaningNoteId: string | null
  automationSettings: AutomationSettings | null
  automationRuntime: AutomationRuntimeState | null
  aiBusy?: boolean
  aiBusyLabel?: string
  savingAutomation: boolean
  undoingProposalId?: string | null
  onUndoProposal?: (proposalId: string) => Promise<void> | void
  onRefreshRsi: () => void
  onCleanupRsiNote: (noteId: string, title: string) => void
  onDismissRsiRecurrence: (clueId: string, targetId: string) => void
  onSelfHealNote: (kind: 'stale_anchor' | 'recurrence', noteId: string, clueId?: string) => void
  onSelfHealSkill: (item: RsiSkillIssueItem) => void
  onSyncSkillDrift: (slug: string) => void
  onUpdateAutomation: (next: AutomationSettings) => void
  onRunAutomationNow: () => void
  onStopAutomation: () => void
  onScanSessions: () => void
  onToggleIngestSource?: (sourceId: string, enabled: boolean) => void
  togglingSourceId?: string | null
  onSyncAllPeers: () => void
  onSyncPeer: (endpointId: string) => void
  onOpenPending: () => void
  onOpenApprovedHistory?: () => void
  onOpenKnowledge: (project?: string, noteId?: string) => void
  onOpenRunHistory?: (runId?: string) => void
  onOpenIngestSources: () => void
  onOpenProjectMapping: () => void
  onOpenCuratorEngines: () => void
  onOpenP2p: () => void
  onOpenProjectSpaces: () => void
  onOpenSkills: (slug?: string) => void
}

export function DashboardView({
  overview,
  proposals,
  clues,
  curatorEngines,
  ingestState,
  skillSyncState,
  teamState,
  p2pState,
  projectMappings,
  scanningSessions,
  syncingAllPeers,
  syncingPeerId,
  rsiReport,
  rsiLoading,
  healingNoteKey,
  healingSkillKey,
  cleaningNoteId,
  automationSettings,
  automationRuntime,
  aiBusy = false,
  aiBusyLabel = '',
  savingAutomation,
  undoingProposalId = null,
  onUndoProposal,
  onRefreshRsi,
  onCleanupRsiNote,
  onDismissRsiRecurrence,
  onSelfHealNote,
  onSelfHealSkill,
  onSyncSkillDrift,
  onUpdateAutomation,
  onRunAutomationNow,
  onStopAutomation,
  onScanSessions,
  onToggleIngestSource,
  togglingSourceId,
  onSyncAllPeers,
  onSyncPeer,
  onOpenPending,
  onOpenApprovedHistory,
  onOpenKnowledge,
  onOpenRunHistory,
  onOpenIngestSources,
  onOpenProjectMapping,
  onOpenCuratorEngines,
  onOpenP2p,
  onOpenProjectSpaces,
  onOpenSkills,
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
  const pendingClues = useMemo(
    () => clues.filter((c) => c.status === 'pending'),
    [clues]
  )
  const isAutonomous = automationSettings?.mode === 'autonomous'
  const [inspectProposal, setInspectProposal] = useState<Proposal | null>(null)
  const [inspectViewMode, setInspectViewMode] = useState<'diff' | 'preview'>('diff')
  const [inspectFullDiff, setInspectFullDiff] = useState(false)

  const openInspectProposal = (p: Proposal) => {
    setInspectProposal(p)
    setInspectFullDiff(false)
    const isNew = p.kind === '新增' && !p.beforeText.trim()
    setInspectViewMode(isNew ? 'preview' : 'diff')
  }
  const personalNotes = overview?.personalNoteCount ?? 0
  const sharedNotes = overview?.teamNoteCount ?? 0
  const totalNotes = personalNotes + sharedNotes

  const spaces = teamState?.spaces ?? []
  const queuedInbox = useMemo(
    () => (teamState?.inbox ?? []).filter((i) => i.status === 'queued'),
    [teamState]
  )

  const peers = p2pState?.peers ?? []
  const onlinePeerCount = peers.filter((p) => p.lanOnline).length

  const [showSourceSwitches, setShowSourceSwitches] = useState(false)

  const availableEngines = useMemo(
    () => curatorEngines.filter((e) => e.available),
    [curatorEngines]
  )
  const preferredEngine = useMemo(
    () =>
      availableEngines.find((e) => e.preferred) ??
      availableEngines[0] ??
      null,
    [availableEngines]
  )
  const readyEngineCount = availableEngines.length

  const enabledIngestSources = useMemo(
    () => (ingestState?.sources ?? []).filter((s) => s.enabled).length,
    [ingestState]
  )
  const totalIngestSources = ingestState?.sources.length ?? 0

  // 汇总每个项目的笔记量、线索量、目录绑定数、协作状态
  const projectRows = useMemo(() => {
    const map = new Map<
      string,
      {
        project: string
        noteCount: number
        clueCount: number
        pathCount: number
        sharedMode: string | null
      }
    >()

    for (const group of projectMappings) {
      map.set(group.project, {
        project: group.project,
        noteCount: group.noteCount,
        clueCount: group.clueCount,
        pathCount: group.paths.length,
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
          noteCount: sp.sharedNoteCount,
          clueCount: 0,
          pathCount: 0,
          sharedMode: sp.mode,
        })
      }
    }

    for (const clue of pendingClues) {
      const key = clue.project.trim()
      if (!key) continue
      const existing = map.get(key)
      if (!existing) {
        map.set(key, {
          project: key,
          noteCount: 0,
          clueCount: 1,
          pathCount: 0,
          sharedMode: null,
        })
      }
    }

    return Array.from(map.values())
      .sort((a, b) => {
        if (b.noteCount !== a.noteCount) return b.noteCount - a.noteCount
        if (b.clueCount !== a.clueCount) return b.clueCount - a.clueCount
        return a.project.localeCompare(b.project, 'zh-CN')
      })
      .slice(0, 8)
  }, [projectMappings, spaces, pendingClues])

  const maxProjectNotes = useMemo(
    () => Math.max(1, ...projectRows.map((r) => r.noteCount)),
    [projectRows]
  )

  const summaryLine = useMemo(() => {
    const parts: string[] = []
    if (pendingProposals.length > 0) {
      parts.push(
        isAutonomous
          ? `${pendingProposals.length} 条待确认隔离项`
          : `${pendingProposals.length} 条待确认提案`
      )
    }
    if (pendingClues.length > 0) parts.push(`${pendingClues.length} 条待提炼线索`)
    if (queuedInbox.length > 0) parts.push(`${queuedInbox.length} 条项目待审投稿`)
    if (isAutonomous && pendingProposals.length === 0 && queuedInbox.length === 0) {
      const cluePart = pendingClues.length > 0 ? ` · ${pendingClues.length} 条新线索待消化` : ''
      return `自主演进运行中 · 安全闸门无拦截，已沉淀 ${totalNotes} 篇知识${cluePart}`
    }
    if (parts.length === 0) {
      return `所有待办已清零 · 本地沉淀 ${totalNotes} 篇知识，随时供本机 AI 助手检索调用。`
    }
    return `当前有 ${parts.join('、')}，可按需核对或提炼落盘。`
  }, [isAutonomous, pendingProposals.length, pendingClues.length, queuedInbox.length, totalNotes])

  const canSyncPeers = Boolean(p2pState?.enabled && peers.length > 0)

  return (
    <div className="space-y-5">
      {/* 顶部欢迎与高频动作 */}
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>总览</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">{summaryLine}</p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button variant="outline" disabled={scanningSessions} onClick={onScanSessions}>
            {scanningSessions ? (
              <Loader2 className="size-3.5 animate-spin text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
            ) : (
              <Sparkles className="size-3.5 text-zinc-500 dark:text-zinc-400" strokeWidth={1.75} />
            )}
            <span>{scanningSessions ? '扫描中…' : '扫描本机线索'}</span>
          </Button>

          {canSyncPeers && (
            <Button
              variant="default"
              disabled={syncingAllPeers || syncingPeerId !== null}
              onClick={onSyncAllPeers}
            >
              <RefreshCw
                className={`size-3.5 ${syncingAllPeers ? 'animate-spin' : ''}`}
                strokeWidth={1.8}
              />
              <span>{syncingAllPeers ? '同步中…' : '同步全部设备'}</span>
            </Button>
          )}
        </div>
      </header>

      {/* 四维核心指标卡片 */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <button
          type="button"
          onClick={() => onOpenKnowledge()}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">知识沉淀</span>
            <BookOpen
              className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
              strokeWidth={1.75}
            />
          </div>
          <div className="mt-2.5 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-zinc-900 dark:text-zinc-100">
              {totalNotes}
            </span>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">篇</span>
          </div>
          <div className="mt-2 flex items-center justify-between text-[11.5px] text-zinc-500 dark:text-zinc-400">
            <span className="tabular-nums">
              个人 {personalNotes} · 共享 {sharedNotes}
            </span>
            <ArrowRight className="size-3 text-zinc-300 dark:text-zinc-600 transition-transform group-hover:translate-x-0.5 group-hover:text-zinc-600 dark:group-hover:text-zinc-400" />
          </div>
        </button>

        <button
          type="button"
          onClick={onOpenPending}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">
              {isAutonomous ? '待确认隔离' : '待审与线索'}
            </span>
            <Inbox
              className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
              strokeWidth={1.75}
            />
          </div>
          <div className="mt-2.5 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-zinc-900 dark:text-zinc-100">
              {pendingProposals.length}
            </span>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">条待确认</span>
          </div>
          <div className="mt-2 flex items-center justify-between text-[11.5px] text-zinc-500 dark:text-zinc-400">
            <span className="tabular-nums">待提炼线索 {pendingClues.length} 条</span>
            <ArrowRight className="size-3 text-zinc-300 dark:text-zinc-600 transition-transform group-hover:translate-x-0.5 group-hover:text-zinc-600 dark:group-hover:text-zinc-400" />
          </div>
        </button>

        <button
          type="button"
          onClick={() => onOpenSkills()}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">工作流 Skills</span>
            <Layers
              className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
              strokeWidth={1.75}
            />
          </div>
          <div className="mt-2.5 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-zinc-900 dark:text-zinc-100">
              {skillSyncState?.syncedCount ?? overview?.syncedSkillCount ?? 0}
            </span>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">项已同步</span>
          </div>
          <div className="mt-2 flex items-center justify-between text-[11.5px] text-zinc-500 dark:text-zinc-400">
            <span>{skillSyncState?.enabled === false ? '自动同步已暂停' : '自动同步已开启'}</span>
            <ArrowRight className="size-3 text-zinc-300 dark:text-zinc-600 transition-transform group-hover:translate-x-0.5 group-hover:text-zinc-600 dark:group-hover:text-zinc-400" />
          </div>
        </button>

        <button
          type="button"
          onClick={spaces.length > 0 ? onOpenProjectSpaces : onOpenP2p}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">设备与共享</span>
            {spaces.length > 0 ? (
              <Users
                className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
                strokeWidth={1.75}
              />
            ) : (
              <ShieldCheck
                className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
                strokeWidth={1.75}
              />
            )}
          </div>
          <div className="mt-2.5 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-zinc-900 dark:text-zinc-100">
              {spaces.length > 0 ? spaces.length : peers.length}
            </span>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">
              {spaces.length > 0 ? '个共享项目' : '台已连设备'}
            </span>
          </div>
          <div className="mt-2 flex items-center justify-between text-[11.5px] text-zinc-500 dark:text-zinc-400">
            <span className="tabular-nums">
              {spaces.length > 0
                ? `已连设备 ${peers.length} 台${onlinePeerCount > 0 ? ` · ${onlinePeerCount} 在线` : ''}`
                : peers.length > 0
                  ? onlinePeerCount > 0
                    ? `${onlinePeerCount} 台在线 · 加密直连已就绪`
                    : '加密直连已就绪'
                  : '配对电脑或开启项目共享'}
            </span>
            <ArrowRight className="size-3 text-zinc-300 dark:text-zinc-600 transition-transform group-hover:translate-x-0.5 group-hover:text-zinc-600 dark:group-hover:text-zinc-400" />
          </div>
        </button>
      </div>

      {/* 自动消化流水线（事件串联 + 清仓流 + 实时状态与运行日志） */}
      <AutomationPipelineCard
        settings={automationSettings}
        runtime={automationRuntime}
        engines={curatorEngines}
        aiBusy={aiBusy}
        aiBusyLabel={aiBusyLabel}
        saving={savingAutomation}
        onUpdateSettings={onUpdateAutomation}
        onRunNow={onRunAutomationNow}
        onStop={onStopAutomation}
        onOpenModels={onOpenCuratorEngines}
        onOpenPending={onOpenPending}
        onOpenRunHistory={onOpenRunHistory}
      />

      {/* 知识库健康与自进化体检 */}
      <RsiHealthPanel
        report={rsiReport}
        loading={rsiLoading}
        healingNoteKey={healingNoteKey}
        healingSkillKey={healingSkillKey}
        cleaningNoteId={cleaningNoteId}
        aiBusy={aiBusy}
        aiBusyLabel={aiBusyLabel}
        onRefresh={onRefreshRsi}
        onOpenNote={(project, noteId) => onOpenKnowledge(project, noteId)}
        onOpenPendingClues={onOpenPending}
        onOpenSkills={onOpenSkills}
        onCleanupNote={onCleanupRsiNote}
        onDismissRecurrence={onDismissRsiRecurrence}
        onSelfHealNote={onSelfHealNote}
        onSelfHealSkill={onSelfHealSkill}
        onSyncSkillDrift={onSyncSkillDrift}
      />

      {/* 主体两栏态势 */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
        {/* 左栏（7 列）：项目知识分布 + 待办快览 */}
        <div className="space-y-4 lg:col-span-7">
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>项目知识分布</CardTitle>
                <CardDescription>点击任意项目直达知识库筛选，或管理本地目录绑定。</CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenProjectMapping}>
                <FolderGit2 className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                <span>管理目录</span>
              </Button>
            </CardHeader>
            <CardContent>
              {projectRows.length === 0 ? (
                <div className="rounded-lg border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/50 dark:bg-zinc-800/50 px-4 py-7 text-center text-xs text-zinc-500 dark:text-zinc-400">
                  还没有项目知识沉淀，扫描本机线索或绑定代码仓库后会自动汇总在这里。
                </div>
              ) : (
                <ul className="space-y-2">
                  {projectRows.map((row) => {
                    const widthPct = Math.max(6, Math.round((row.noteCount / maxProjectNotes) * 100))
                    return (
                      <li key={row.project}>
                        <button
                          type="button"
                          onClick={() => onOpenKnowledge(row.project)}
                          className="group w-full cursor-pointer rounded-lg px-2.5 py-2 text-left transition-colors hover:bg-accent"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                                {row.project}
                              </span>
                              {row.sharedMode && (
                                <Badge tone={row.sharedMode === 'peer' ? 'emerald' : 'sky'}>
                                  {row.sharedMode === 'peer' ? '平等互信' : '审稿发布'}
                                </Badge>
                              )}
                              {row.pathCount > 0 && (
                                <span className="text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">
                                  {row.pathCount} 目录
                                </span>
                              )}
                            </div>
                            <span className="shrink-0 text-xs tabular-nums text-zinc-500 dark:text-zinc-400">
                              {row.noteCount} 篇
                              {row.clueCount > 0 ? ` · ${row.clueCount} 线索` : ''}
                            </span>
                          </div>
                          <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-muted">
                            <div
                              className="h-full rounded-full bg-primary/75 transition-all duration-300 group-hover:bg-primary"
                              style={{ width: `${row.noteCount > 0 ? widthPct : 0}%` }}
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

          {(pendingProposals.length > 0 || queuedInbox.length > 0) && (
            <Card>
              <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
                <div>
                  <div className="flex items-center gap-2">
                    <CardTitle>待确认隔离项</CardTitle>
                    <Badge tone="amber" className="tabular-nums">
                      {pendingProposals.length + queuedInbox.length}
                    </Badge>
                  </div>
                  <CardDescription>触发安全闸门拦截或等待审阅合并的变更。</CardDescription>
                </div>
                <Button variant="ghost" size="xs" onClick={onOpenPending}>
                  <span>前往处理</span>
                  <ArrowRight className="size-3" />
                </Button>
              </CardHeader>
              <CardContent>
                <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                  {pendingProposals.slice(0, 4).map((proposal) => (
                    <li key={proposal.id}>
                      <button
                        type="button"
                        onClick={onOpenPending}
                        className="flex w-full cursor-pointer items-center justify-between gap-3 px-3.5 py-2.5 text-left transition-colors hover:bg-accent"
                      >
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge tone="amber">{proposal.kind}</Badge>
                            {proposal.targetType === 'skill' ? (
                              <Badge tone="sky">
                                Skill{proposal.targetSkillSlug ? ` · ${proposal.targetSkillSlug}` : ''}
                              </Badge>
                            ) : (
                              <Badge tone="zinc">{proposal.project}</Badge>
                            )}
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {proposal.title}
                            </span>
                          </div>
                          {proposal.gateHoldReason ? (
                            <div className="flex items-center gap-1.5 text-xs text-amber-700 dark:text-amber-300">
                              <ShieldAlert className="size-3.5 shrink-0" strokeWidth={1.9} />
                              <span className="truncate">安全闸门拦截：{proposal.gateHoldReason}</span>
                            </div>
                          ) : (
                            <p className="truncate text-xs text-zinc-500 dark:text-zinc-400">
                              {proposal.sourceContext}
                            </p>
                          )}
                        </div>
                        <ArrowRight className="size-3.5 shrink-0 text-zinc-300 dark:text-zinc-600" />
                      </button>
                    </li>
                  ))}
                  {queuedInbox.slice(0, 2).map((item) => (
                    <li key={item.id}>
                      <button
                        type="button"
                        onClick={onOpenProjectSpaces}
                        className="flex w-full cursor-pointer items-center justify-between gap-3 px-3.5 py-2.5 text-left transition-colors hover:bg-accent"
                      >
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge tone="sky">项目投稿</Badge>
                            <Badge tone="zinc">{item.project}</Badge>
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {item.title}
                            </span>
                          </div>
                          <p className="truncate text-xs text-zinc-500 dark:text-zinc-400">
                            {item.author} · {item.summary}
                          </p>
                        </div>
                        <ArrowRight className="size-3.5 shrink-0 text-zinc-300 dark:text-zinc-600" />
                      </button>
                    </li>
                  ))}
                </ul>
              </CardContent>
            </Card>
          )}

          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>自主进化动态</CardTitle>
                <CardDescription>最近自动落盘、人工采纳与已撤回的知识演进记录。</CardDescription>
              </div>
              <Button
                variant="ghost"
                size="xs"
                onClick={onOpenApprovedHistory ?? onOpenPending}
              >
                <span>全部记录</span>
                <ArrowRight className="size-3" />
              </Button>
            </CardHeader>
            <CardContent>
              {evolutionFeed.length === 0 ? (
                <div className="flex items-center gap-2.5 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04] px-4 py-4 text-xs text-zinc-500 dark:text-zinc-400">
                  <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
                  <span>
                    暂无已生效演进动态，流水线自动生效或手动采纳的变更会记录在这里并支持一键撤回。
                  </span>
                </div>
              ) : (
                <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                  {evolutionFeed.map((item) => {
                    const isUndone = item.status === 'undone'
                    const isUndoing = undoingProposalId === item.id
                    const summaryText = item.summaryPoints?.[0] || item.sourceContext
                    const timeText = (item.undoneAt || item.appliedAt || item.createdAt).slice(5, 16)
                    const kindTone =
                      item.kind === '修正' ? 'amber' : item.kind === '新增' ? 'green' : 'zinc'
                    return (
                      <li
                        key={item.id}
                        className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                      >
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            {isUndone ? (
                              <Badge tone="zinc">已撤回</Badge>
                            ) : item.autoApplied ? (
                              <Badge tone="emerald">自主生效</Badge>
                            ) : (
                              <Badge tone="green">已采纳</Badge>
                            )}
                            <Badge tone={kindTone}>{item.kind}</Badge>
                            {item.targetType === 'skill' ? (
                              <Badge tone="sky">
                                Skill{item.targetSkillSlug ? ` · ${item.targetSkillSlug}` : ''}
                              </Badge>
                            ) : (
                              <Badge tone="zinc">{item.project}</Badge>
                            )}
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {item.title}
                            </span>
                          </div>
                          <p className="truncate text-xs text-zinc-500 dark:text-zinc-400">
                            {summaryText}
                          </p>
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
        </div>

        {/* 右栏（5 列）：引擎与采集健康 + 加密直连设备 */}
        <div className="space-y-4 lg:col-span-5">
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <div className="flex items-center gap-2">
                  <CardTitle>提炼引擎与采集</CardTitle>
                  <span
                    className="inline-flex items-center gap-1 text-[11px] font-medium text-muted-foreground"
                    title="本机可用的 CLI / HTTP API 模型连接数"
                  >
                    <span
                      className={`size-1.5 rounded-full ${
                        preferredEngine ? 'bg-emerald-500' : 'bg-amber-400'
                      }`}
                    />
                    <span>{preferredEngine ? `${readyEngineCount} 个就绪` : '未就绪'}</span>
                  </span>
                </div>
                <CardDescription>快速切换双模型槽位与本机采集源开关。</CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenCuratorEngines}>
                <Cpu className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                <span>详细配置</span>
              </Button>
            </CardHeader>

            <CardContent className="divide-y divide-border/65 pt-0">
              {/* 1. 双模型快捷切换 */}
              {(() => {
                const qId = automationSettings?.qualityEngineId?.trim() || ''
                const qEngine =
                  (qId ? availableEngines.find((e) => e.id === qId) : null) ?? preferredEngine
                const qModel = automationSettings?.qualityModel?.trim() || qEngine?.model || ''
                const qModels = qEngine?.availableModels ?? []
                const qModelOptions = [
                  {
                    value: '',
                    label: qEngine?.model ? `默认 (${qEngine.model.split('/').pop()})` : '连接默认',
                  },
                  ...qModels.map((m) => ({
                    value: m.id,
                    label: m.id.split('/').pop() || m.id,
                  })),
                ]
                if (
                  automationSettings?.qualityModel &&
                  !qModels.some((m) => m.id === automationSettings.qualityModel)
                ) {
                  qModelOptions.push({
                    value: automationSettings.qualityModel,
                    label: automationSettings.qualityModel.split('/').pop() || automationSettings.qualityModel,
                  })
                }

                const fastId = automationSettings?.fastEngineId?.trim() || ''
                const fastEngine =
                  (fastId ? availableEngines.find((e) => e.id === fastId) : null) ?? qEngine
                const fastModel = automationSettings?.fastModel?.trim() || ''
                const fastModels = fastEngine?.availableModels ?? []
                const fastModelOptions = [
                  {
                    value: '',
                    label: fastEngine?.model
                      ? `默认 (${fastEngine.model.split('/').pop()})`
                      : '跟随默认',
                  },
                  ...fastModels.map((m) => ({
                    value: m.id,
                    label: m.id.split('/').pop() || m.id,
                  })),
                ]
                if (fastModel && !fastModels.some((m) => m.id === fastModel)) {
                  fastModelOptions.push({
                    value: fastModel,
                    label: fastModel.split('/').pop() || fastModel,
                  })
                }

                const engineOptions = availableEngines.map((e) => ({
                  value: e.id,
                  label: e.label,
                }))

                return (
                  <div className="space-y-3 pb-3.5">
                    {!preferredEngine || !automationSettings ? (
                      <div className="rounded-lg border border-dashed border-border bg-muted/30 px-3.5 py-3 text-xs text-muted-foreground">
                        尚未检测到可用 CLI 或 HTTP API 连接，点击右上角「详细配置」接入模型。
                      </div>
                    ) : (
                      <>
                        {/* 主力模型 */}
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2 text-xs">
                            <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
                              <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.9} />
                              <span>主力提炼</span>
                            </span>
                            {qModel && (
                              <span
                                title={qModel}
                                className="max-w-[160px] truncate font-mono text-[11px] text-muted-foreground"
                              >
                                {qModel.split('/').pop()}
                              </span>
                            )}
                          </div>
                          <div className="grid grid-cols-2 gap-1.5">
                            <UiSelect
                              ariaLabel="快捷切换主力提炼引擎"
                              size="xs"
                              disabled={savingAutomation || engineOptions.length === 0}
                              value={qEngine?.id ?? ''}
                              onValueChange={(val) => {
                                const picked = availableEngines.find((e) => e.id === val)
                                onUpdateAutomation({
                                  ...automationSettings,
                                  qualityEngineId: val,
                                  qualityModel: picked?.model || '',
                                })
                              }}
                              options={engineOptions}
                            />
                            <UiSelect
                              ariaLabel="快捷切换主力提炼模型"
                              size="xs"
                              disabled={savingAutomation || !qEngine}
                              value={automationSettings.qualityModel || ''}
                              onValueChange={(val) =>
                                onUpdateAutomation({
                                  ...automationSettings,
                                  qualityModel: val,
                                })
                              }
                              options={qModelOptions}
                            />
                          </div>
                        </div>

                        {/* 批量初筛快模型 */}
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2 text-xs">
                            <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
                              <Zap className="size-3.5 text-emerald-500" strokeWidth={1.9} />
                              <span>批量初筛</span>
                            </span>
                            <span
                              title={fastModel || fastEngine?.model || '跟随主力'}
                              className="max-w-[160px] truncate font-mono text-[11px] text-muted-foreground"
                            >
                              {fastId || fastModel
                                ? (fastModel || fastEngine?.model || fastEngine?.label || '').split('/').pop()
                                : '跟随主力'}
                            </span>
                          </div>
                          <div className="grid grid-cols-2 gap-1.5">
                            <UiSelect
                              ariaLabel="快捷切换批量初筛引擎"
                              size="xs"
                              disabled={savingAutomation}
                              value={fastId}
                              onValueChange={(val) => {
                                const picked = availableEngines.find((e) => e.id === val)
                                onUpdateAutomation({
                                  ...automationSettings,
                                  fastEngineId: val,
                                  fastModel: val ? picked?.model || '' : '',
                                })
                              }}
                              options={[
                                { value: '', label: '跟随主力连接' },
                                ...engineOptions,
                              ]}
                            />
                            <UiSelect
                              ariaLabel="快捷切换批量初筛模型"
                              size="xs"
                              disabled={savingAutomation || !fastEngine}
                              value={fastModel}
                              onValueChange={(val) =>
                                onUpdateAutomation({
                                  ...automationSettings,
                                  fastModel: val,
                                })
                              }
                              options={fastModelOptions}
                            />
                          </div>
                        </div>
                      </>
                    )}
                  </div>
                )
              })()}

              {/* 2. 采集来源状态与快捷开关 */}
              <div className="space-y-2.5 pt-3.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                      <Radar className="size-3.5 text-muted-foreground" strokeWidth={1.8} />
                      <span>本机采集来源</span>
                      <span className="tabular-nums text-muted-foreground">
                        {enabledIngestSources}/{totalIngestSources}
                      </span>
                    </div>
                    <div className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
                      上次扫描：{ingestState?.lastScannedAt || '尚未扫描'}
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1">
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      disabled={scanningSessions || enabledIngestSources === 0}
                      onClick={onScanSessions}
                      title="立即扫描所有已启用采集源"
                      aria-label="立即扫描采集源"
                    >
                      <RefreshCw
                        className={`size-3.5 text-muted-foreground ${scanningSessions ? 'animate-spin' : ''}`}
                        strokeWidth={1.8}
                      />
                    </Button>
                    {onToggleIngestSource && (ingestState?.sources?.length ?? 0) > 0 && (
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={() => setShowSourceSwitches((prev) => !prev)}
                      >
                        <span>{showSourceSwitches ? '收起' : '快捷开关'}</span>
                        {showSourceSwitches ? (
                          <ChevronUp className="size-3" strokeWidth={1.9} />
                        ) : (
                          <ChevronDown className="size-3" strokeWidth={1.9} />
                        )}
                      </Button>
                    )}
                  </div>
                </div>

                {/* 极简启用占比条 */}
                {totalIngestSources > 0 && (
                  <div className="h-1 w-full overflow-hidden rounded-full bg-muted">
                    <div
                      className="h-full rounded-full bg-foreground/75 transition-all duration-300"
                      style={{
                        width: `${Math.round((enabledIngestSources / totalIngestSources) * 100)}%`,
                      }}
                    />
                  </div>
                )}

                {showSourceSwitches && onToggleIngestSource && ingestState && (
                  <ul className="max-h-52 divide-y divide-border/55 overflow-y-auto rounded-lg border border-border/75 bg-muted/25">
                    {ingestState.sources.map((src) => {
                      const busy = togglingSourceId === src.id || scanningSessions
                      return (
                        <li
                          key={src.id}
                          className="flex items-center justify-between gap-2 px-2.5 py-2 text-xs"
                        >
                          <div className="flex min-w-0 items-center gap-1.5">
                            <span
                              className={`size-1.5 shrink-0 rounded-full ${
                                src.detected ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                              }`}
                              title={src.detected ? '本机已检测到' : '未检测到数据'}
                            />
                            <span
                              className={`truncate ${
                                src.enabled ? 'text-foreground' : 'text-muted-foreground'
                              }`}
                            >
                              {src.label}
                            </span>
                          </div>
                          <Switch
                            aria-label={`切换采集源 ${src.label}`}
                            color="dark/zinc"
                            checked={src.enabled}
                            disabled={busy}
                            onChange={(val) => onToggleIngestSource(src.id, val)}
                          />
                        </li>
                      )
                    })}
                  </ul>
                )}

                <div className="flex justify-end">
                  <button
                    type="button"
                    onClick={onOpenIngestSources}
                    className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] font-medium text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <span>管理全部采集源</span>
                    <ArrowRight className="size-3" strokeWidth={1.85} />
                  </button>
                </div>
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>加密直连</CardTitle>
                <CardDescription>
                  {p2pState?.enabled
                    ? `${p2pState.deviceName} · ${p2pState.lanOnly ? '仅限局域网' : '直连 + 加密穿透'}`
                    : '本机设备互联已暂停'}
                </CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenP2p}>
                <ShieldCheck className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                <span>管理设备</span>
              </Button>
            </CardHeader>
            <CardContent>
              {peers.length === 0 ? (
                <div className="rounded-lg border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/50 dark:bg-zinc-800/50 px-4 py-6 text-center text-xs text-zinc-500 dark:text-zinc-400">
                  暂未配对其他设备，前往「设备与共享 → 我的设备」即可用一次性配对码连接我的多台设备或项目共享成员。
                </div>
              ) : (
                <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                  {peers.slice(0, 5).map((peer) => {
                    const isSyncing = syncingPeerId === peer.endpointId || syncingAllPeers
                    return (
                      <li
                        key={peer.endpointId}
                        className="flex items-center justify-between gap-2.5 px-3.5 py-2.5"
                      >
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span
                              className={`size-1.5 shrink-0 rounded-full ${
                                peer.lanOnline ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                              }`}
                            />
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {peer.deviceName}
                            </span>
                            <Badge tone={peer.role === 'personal' ? 'sky' : 'zinc'}>
                              {peer.role === 'personal'
                                ? '我的设备'
                                : peer.sharedProjects.length > 0
                                  ? peer.sharedProjects.slice(0, 2).join('、')
                                  : '共享成员'}
                            </Badge>
                          </div>
                          <div className="truncate text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">
                            {peer.lastSyncStatus || `上次同步：${peer.lastSyncedAt}`}
                          </div>
                        </div>

                        <Button
                          variant="ghost"
                          size="icon-sm"
                          disabled={!p2pState?.enabled || isSyncing}
                          onClick={() => onSyncPeer(peer.endpointId)}
                          title="立即同步此设备"
                          aria-label={`立即同步 ${peer.deviceName}`}
                        >
                          <RefreshCw
                            className={`size-3.5 text-zinc-500 dark:text-zinc-400 ${isSyncing ? 'animate-spin' : ''}`}
                            strokeWidth={1.75}
                          />
                        </Button>
                      </li>
                    )
                  })}
                </ul>
              )}
            </CardContent>
          </Card>
        </div>
      </div>

      {/* 自主进化动态只读详情与撤回弹窗 */}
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
                    <Badge tone="zinc">已撤回</Badge>
                  ) : inspectProposal.autoApplied ? (
                    <Badge tone="emerald">自主生效</Badge>
                  ) : (
                    <Badge tone="green">已采纳</Badge>
                  )}
                  <Badge
                    tone={
                      inspectProposal.kind === '修正'
                        ? 'amber'
                        : inspectProposal.kind === '新增'
                          ? 'green'
                          : 'zinc'
                    }
                  >
                    {inspectProposal.kind}
                  </Badge>
                  {inspectProposal.targetType === 'skill' ? (
                    <Badge tone="sky">
                      工作流 Skill
                      {inspectProposal.targetSkillSlug
                        ? ` · ${inspectProposal.targetSkillSlug}`
                        : ''}
                    </Badge>
                  ) : (
                    <Badge tone="zinc">{inspectProposal.project}</Badge>
                  )}
                </div>
                <DialogTitle>{inspectProposal.title}</DialogTitle>
                <DialogDescription>
                  {isUndone
                    ? `已于 ${inspectProposal.undoneAt || inspectProposal.createdAt} 撤回`
                    : `${inspectProposal.autoApplied ? '自主生效' : '采纳'}于 ${
                        inspectProposal.appliedAt || inspectProposal.createdAt
                      }`}
                  {inspectProposal.targetFilePath ? ` · ${inspectProposal.targetFilePath}` : ''}
                </DialogDescription>
              </div>

              <DialogBody className="space-y-3">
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
                    <div className="text-[11px] font-medium text-muted-foreground">溯源依据</div>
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
                    <div className="max-h-72 overflow-y-auto bg-red-500/10 px-3.5 py-2.5 font-mono text-xs leading-5 text-red-900 dark:bg-red-500/15 dark:text-red-300">
                      {inspectProposal.beforeText.trim() ? (
                        inspectProposal.beforeText.split('\n').map((line, idx) => (
                          <div key={idx} className="whitespace-pre-wrap break-words">
                            - {line}
                          </div>
                        ))
                      ) : (
                        <div>已归档清理该沉睡或过时笔记，支持一键恢复原稿。</div>
                      )}
                    </div>
                  ) : inspectViewMode === 'preview' ? (
                    <div className="max-h-80 overflow-y-auto px-4 py-3.5">
                      <MarkdownViewer content={stripFm(inspectProposal.afterText)} />
                    </div>
                  ) : !diff.hasChanges ? (
                    <div className="px-4 py-6 text-center text-xs text-muted-foreground">
                      内容无逐行差异，可切换「排版预览」查看全文。
                    </div>
                  ) : (
                    <div className="max-h-80 overflow-y-auto font-mono text-xs leading-5">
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
