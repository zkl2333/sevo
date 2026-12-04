import { useMemo } from 'react'
import {
  ArrowRight,
  BookOpen,
  CheckCircle2,
  Cpu,
  FolderGit2,
  Inbox,
  Layers,
  Loader2,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Users,
} from 'lucide-react'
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
import { RsiHealthPanel } from './RsiHealthPanel'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from './ui/card'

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
  sanitizingClues: boolean
  healingNoteKey: string | null
  healingSkillKey: string | null
  automationSettings: AutomationSettings | null
  automationRuntime: AutomationRuntimeState | null
  savingAutomation: boolean
  onRefreshRsi: () => void
  onSanitizeClues: () => void
  onPinRsiNote: (noteId: string, pinned: boolean) => void
  onSelfHealNote: (kind: 'stale_anchor' | 'recurrence', noteId: string, clueId?: string) => void
  onSelfHealSkill: (item: RsiSkillIssueItem) => void
  onSyncSkillDrift: (slug: string) => void
  onUpdateAutomation: (next: AutomationSettings) => void
  onRunAutomationNow: () => void
  onStopAutomation: () => void
  onScanSessions: () => void
  onSyncAllPeers: () => void
  onSyncPeer: (endpointId: string) => void
  onOpenPending: () => void
  onOpenKnowledge: (project?: string, noteId?: string) => void
  onOpenIngestSources: () => void
  onOpenProjectMapping: () => void
  onOpenCuratorEngines: () => void
  onOpenP2p: () => void
  onOpenProjectSpaces: () => void
  onOpenSkills: () => void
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
  sanitizingClues,
  healingNoteKey,
  healingSkillKey,
  automationSettings,
  automationRuntime,
  savingAutomation,
  onRefreshRsi,
  onSanitizeClues,
  onPinRsiNote,
  onSelfHealNote,
  onSelfHealSkill,
  onSyncSkillDrift,
  onUpdateAutomation,
  onRunAutomationNow,
  onStopAutomation,
  onScanSessions,
  onSyncAllPeers,
  onSyncPeer,
  onOpenPending,
  onOpenKnowledge,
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
  const pendingClues = useMemo(
    () => clues.filter((c) => c.status === 'pending'),
    [clues]
  )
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

  const preferredEngine = useMemo(
    () =>
      curatorEngines.find((e) => e.preferred && e.available) ??
      curatorEngines.find((e) => e.available) ??
      null,
    [curatorEngines]
  )
  const readyEngineCount = useMemo(
    () => curatorEngines.filter((e) => e.available).length,
    [curatorEngines]
  )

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
    if (pendingProposals.length > 0) parts.push(`${pendingProposals.length} 条待确认提案`)
    if (pendingClues.length > 0) parts.push(`${pendingClues.length} 条待提炼线索`)
    if (queuedInbox.length > 0) parts.push(`${queuedInbox.length} 条项目待审投稿`)
    if (parts.length === 0) {
      return `所有待办已清零 · 本地沉淀 ${totalNotes} 篇知识，随时供本机 AI 助手检索调用。`
    }
    return `当前有 ${parts.join('、')}，可按需核对或提炼落盘。`
  }, [pendingProposals.length, pendingClues.length, queuedInbox.length, totalNotes])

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
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">待审与线索</span>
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
          onClick={onOpenProjectSpaces}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">项目共享与设备</span>
            <Users
              className="size-3.5 text-zinc-400 dark:text-zinc-500 transition-colors group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
              strokeWidth={1.75}
            />
          </div>
          <div className="mt-2.5 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-zinc-900 dark:text-zinc-100">
              {spaces.length}
            </span>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">个共享项目</span>
          </div>
          <div className="mt-2 flex items-center justify-between text-[11.5px] text-zinc-500 dark:text-zinc-400">
            <span className="tabular-nums">
              已信设备 {peers.length} 台{onlinePeerCount > 0 ? ` · ${onlinePeerCount} 在线` : ''}
            </span>
            <ArrowRight className="size-3 text-zinc-300 dark:text-zinc-600 transition-transform group-hover:translate-x-0.5 group-hover:text-zinc-600 dark:group-hover:text-zinc-400" />
          </div>
        </button>

        <button
          type="button"
          onClick={onOpenSkills}
          className="group flex cursor-pointer flex-col justify-between rounded-xl border border-border bg-card p-4 text-left shadow-[0_1px_2px_rgba(15,23,42,0.03)] transition-[border-color,box-shadow] duration-150 hover:border-foreground/20 hover:shadow-[0_2px_8px_rgba(15,23,42,0.06)]"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-500 dark:text-zinc-400">全局 Skills 分发</span>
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
      </div>

      {/* 自动消化流水线（事件串联 + 清仓流 + 实时状态与运行日志） */}
      <AutomationPipelineCard
        settings={automationSettings}
        runtime={automationRuntime}
        engines={curatorEngines}
        saving={savingAutomation}
        onUpdateSettings={onUpdateAutomation}
        onRunNow={onRunAutomationNow}
        onStop={onStopAutomation}
        onOpenModels={onOpenCuratorEngines}
        onOpenPending={onOpenPending}
      />

      {/* 知识库健康与自进化体检 */}
      <RsiHealthPanel
        report={rsiReport}
        loading={rsiLoading}
        sanitizingClues={sanitizingClues}
        healingNoteKey={healingNoteKey}
        healingSkillKey={healingSkillKey}
        onRefresh={onRefreshRsi}
        onOpenNote={(project, noteId) => onOpenKnowledge(project, noteId)}
        onOpenPendingClues={onOpenPending}
        onOpenSkills={onOpenSkills}
        onSanitizeClues={onSanitizeClues}
        onPinNote={onPinRsiNote}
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

          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>近期需要处理</CardTitle>
                <CardDescription>待确认提案与待合并项目投稿。</CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenPending}>
                <span>进入待处理</span>
                <ArrowRight className="size-3" />
              </Button>
            </CardHeader>
            <CardContent>
              {pendingProposals.length === 0 && queuedInbox.length === 0 ? (
                <div className="flex items-center gap-2.5 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04] px-4 py-4 text-xs text-zinc-500 dark:text-zinc-400">
                  <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
                  <span>
                    当前没有积压的提案或项目投稿
                    {pendingClues.length > 0
                      ? `；线索池还有 ${pendingClues.length} 条新线索可随时提炼。`
                      : '，知识工作台保持整洁。'}
                  </span>
                </div>
              ) : (
                <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-lg bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                  {pendingProposals.slice(0, 3).map((proposal) => (
                    <li key={proposal.id}>
                      <button
                        type="button"
                        onClick={onOpenPending}
                        className="flex w-full cursor-pointer items-center justify-between gap-3 px-3.5 py-2.5 text-left transition-colors hover:bg-accent"
                      >
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge tone="amber">{proposal.kind}</Badge>
                            <Badge tone="zinc">{proposal.project}</Badge>
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {proposal.title}
                            </span>
                          </div>
                          <p className="truncate text-xs text-zinc-500 dark:text-zinc-400">{proposal.sourceContext}</p>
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
              )}
            </CardContent>
          </Card>
        </div>

        {/* 右栏（5 列）：引擎与采集健康 + 加密直连设备 */}
        <div className="space-y-4 lg:col-span-5">
          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>提炼引擎与采集</CardTitle>
                <CardDescription>默认总编模型与本机数据源状态。</CardDescription>
              </div>
              <Button variant="ghost" size="xs" onClick={onOpenCuratorEngines}>
                <Cpu className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                <span>配置引擎</span>
              </Button>
            </CardHeader>
            <CardContent className="space-y-3">
              <div className="rounded-lg bg-zinc-900/[0.028] dark:bg-white/[0.04] px-3.5 py-3 space-y-2.5">
                <div>
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400">高质量总编</span>
                    <Badge tone={preferredEngine ? 'emerald' : 'amber'}>
                      {preferredEngine ? `已就绪 (${readyEngineCount})` : '未检测到'}
                    </Badge>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-1.5">
                    {(() => {
                      const qId = automationSettings?.qualityEngineId?.trim() || ''
                      const qEngine =
                        (qId ? curatorEngines.find((e) => e.id === qId && e.available) : null) ??
                        preferredEngine
                      const qModel = automationSettings?.qualityModel?.trim() || qEngine?.model || ''
                      return (
                        <>
                          <span className="text-[13.5px] font-medium text-zinc-900 dark:text-zinc-100">
                            {qEngine ? qEngine.label : '尚未就绪任何 CLI 或 HTTP API 连接'}
                          </span>
                          {qModel && (
                            <Badge tone="violet" className="font-mono text-[10.5px]">
                              {qModel}
                            </Badge>
                          )}
                        </>
                      )
                    })()}
                  </div>
                </div>

                {preferredEngine && (
                  <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2 text-[11.5px]">
                    <span className="text-zinc-500 dark:text-zinc-400">快模型（批量初筛）</span>
                    <span className="inline-flex items-center gap-1.5 font-medium text-zinc-700 dark:text-zinc-300">
                      {(() => {
                        const fastId = automationSettings?.fastEngineId?.trim() || ''
                        const fastModel = automationSettings?.fastModel?.trim() || ''
                        const fastEngine = fastId
                          ? curatorEngines.find((e) => e.id === fastId && e.available) ?? preferredEngine
                          : preferredEngine
                        const label = fastId || fastModel ? fastEngine.label : '跟随总编'
                        return (
                          <>
                            <span>{label}</span>
                            {fastModel && (
                              <Badge tone="emerald" className="font-mono text-[10px]">
                                {fastModel}
                              </Badge>
                            )}
                          </>
                        )
                      })()}
                    </span>
                  </div>
                )}
              </div>

              <button
                type="button"
                onClick={onOpenIngestSources}
                className="flex w-full cursor-pointer items-center justify-between gap-3 rounded-lg border border-border px-3.5 py-2.5 text-left transition-colors hover:border-foreground/20 hover:bg-accent"
              >
                <div className="space-y-0.5">
                  <div className="text-xs font-medium text-zinc-800 dark:text-zinc-200">
                    已启用 {enabledIngestSources} / {totalIngestSources} 个采集来源
                  </div>
                  <div className="text-[11.5px] tabular-nums text-zinc-400 dark:text-zinc-500">
                    上次扫描：{ingestState?.lastScannedAt || '尚未扫描'}
                  </div>
                </div>
                <ArrowRight className="size-3.5 text-zinc-400 dark:text-zinc-500" />
              </button>
            </CardContent>
          </Card>

          <Card>
            <CardHeader className="flex flex-wrap items-center justify-between gap-2 pb-3">
              <div>
                <CardTitle>加密直连 (E2EE)</CardTitle>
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
                  暂未配对其他设备，前往「分发与同步」即可用一次性配对码连接我的多台设备或项目共享成员。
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
    </div>
  )
}
