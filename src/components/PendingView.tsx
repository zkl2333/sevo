import { useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  ChevronDown,
  Eye,
  FileDiff,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Settings2,
  Share2,
  ShieldAlert,
  Sparkles,
  Trash2,
  X,
  Zap,
} from 'lucide-react'
import { computeLineDiff } from '../lib/lineDiff'
import { MarkdownViewer } from './MarkdownViewer'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { UiSelect } from './ui/select'
import { Separator } from './ui/separator'
import { Heading, Subheading } from './ui/heading'
import { Input } from './ui/input'
import type {
  AutomationMode,
  AutomationRuntimeState,
  AutomationSettings,
  Clue,
  ClueSignalKind,
  ClueSource,
  CurateProgressEvent,
  CurateResult,
  CuratorEngineInfo,
  Habit,
  Proposal,
  ScanSessionsResult,
  TriageProgressEvent,
  TriageResult,
} from '../types'
import { CurateStreamBanner } from './CurateStreamBanner'
import { RunHistoryView } from './RunHistoryView'

export type PendingTab = 'approved' | 'pending' | 'runs' | 'clues'
type ClueSubFilter = 'pending' | 'processed'

interface PendingViewProps {
  proposals: Proposal[]
  clues: Clue[]
  curatorEngines: CuratorEngineInfo[]
  habits: Habit[]
  pushedNoteIds: Record<string, boolean>
  busyId: string | null
  undoingProposalId?: string | null
  automationMode?: AutomationMode
  automationRuntime?: AutomationRuntimeState | null
  automationSettings?: AutomationSettings | null
  initialTab?: PendingTab | null
  onInitialTabConsumed?: () => void
  initialSelectedRunId?: string | null
  onInitialSelectedRunConsumed?: () => void
  clearingApproved: boolean
  scanningSessions: boolean
  curatingTarget: string | null
  curateProgress: CurateProgressEvent | null
  curateStreamText: string
  cancellingCurate: boolean
  triagingClues?: boolean
  triageProgress?: TriageProgressEvent | null
  cancellingTriage?: boolean
  dismissingClueId: string | null
  restoringClueId?: string | null
  clearingProcessedClues: boolean
  onApprove: (proposalId: string) => void
  onUndoProposal?: (proposalId: string) => Promise<void> | void
  onDismiss: (proposalId: string) => Promise<void>
  onClearApproved: () => Promise<void>
  onScanSessions: () => Promise<ScanSessionsResult | null>
  onTriageClues?: (project?: string) => Promise<TriageResult | null>
  onCancelTriage?: () => void
  onCurateClues: (clueIds?: string[], engine?: string) => Promise<CurateResult | null>
  onCancelCurate: () => void
  onDismissClue: (clueId: string) => Promise<void>
  onRestoreClue?: (clueId: string) => Promise<void>
  onClearProcessedClues: () => Promise<void>
  onPromoteToTeam: (noteId: string, title: string, project?: string) => void
  noteVersions?: Record<string, number>
  synthesizingSkillKey?: string | null
  onSynthesizeSkill?: (options: {
    key: string
    project?: string
    focusHint?: string
  }) => Promise<boolean | void>
  aiBusy?: boolean
  aiBusyPhase?: string
  aiBusyLabel?: string
  canStopAi?: boolean
  onStopAi?: () => void
  onRunAutomationNow?: () => void
  onOpenRuns?: () => void
  onAddHabit: (ruleText: string) => Promise<void>
  onUpdateHabit: (id: number, ruleText: string) => Promise<void>
  onDeleteHabit: (id: number) => Promise<void>
  onOpenCuratorEngines?: () => void
}

function kindBadgeColor(kind: string): 'amber' | 'green' | 'zinc' {
  if (kind === '修正') return 'amber'
  if (kind === '新增') return 'green'
  return 'zinc'
}

function clueSourceLabel(source: ClueSource): string {
  switch (source) {
    case 'mcp':
      return 'MCP 主动'
    case 'tspace':
      return 'TSpace'
    case 'antigravity':
      return 'Antigravity'
    case 'codex':
      return 'Codex'
    case 'claude':
      return 'Claude Code'
    case 'cursor':
      return 'Cursor'
    case 'zcode':
      return 'ZCode'
    case 'dsh':
      return 'DeepSeek Harness'
    case 'codex_memory':
      return 'Codex 记忆'
    case 'tspace_memory':
      return 'TSpace 记忆'
    case 'claude_memory':
      return 'Claude 记忆'
    case 'gemini_memory':
      return 'Gemini 规则'
    case 'opencode_memory':
      return 'OpenCode 规则'
    case 'zcode_memory':
      return 'ZCode 记忆'
    case 'cursor_and_repo_rules':
      return 'Cursor 个人记忆'
    default:
      return source
  }
}

function clueSignalBadgeColor(kind: ClueSignalKind): 'amber' | 'sky' | 'indigo' | 'emerald' | 'zinc' {
  if (kind === '用户纠正') return 'amber'
  if (kind === '踩坑排障') return 'sky'
  if (kind === '外部记忆') return 'indigo'
  if (kind === '仓库规则') return 'emerald'
  return 'zinc'
}

function countTextLines(text: string): number {
  if (!text.trim()) return 0
  return text.split('\n').length
}

function stripFrontmatterIfSkill(proposal: Proposal): string {
  if (proposal.targetType !== 'skill') return proposal.afterText
  const normalized = proposal.afterText.replace(/\r\n/g, '\n')
  const match = /^---\n[\s\S]*?\n---\n*/.exec(normalized)
  return match ? normalized.slice(match[0].length).trimStart() : proposal.afterText
}

function shouldOfferSkillEscalation(proposal: Proposal, noteVersion?: number): boolean {
  if (proposal.targetType === 'skill') return false
  if (proposal.kind === '清理' && !proposal.afterText.trim()) return false
  if ((noteVersion ?? 0) >= 3 || proposal.revisionCount >= 2) {
    return true
  }
  const text = `${proposal.afterText}\n${proposal.sourceContext}`
  const hasCommandOrFence =
    text.includes('```') ||
    /(?:^|\s)(?:pnpm|npm|cargo|git|python3?|bash|sh|curl|sevo-mcp)\s+/m.test(text)
  const numberedStepCount = (proposal.afterText.match(/^\s*\d+\.\s+/gm) ?? []).length
  const checklistCount = (proposal.afterText.match(/^\s*-\s+\[[ xX]\]/gm) ?? []).length
  const hasChecklistHint = /步骤|核查|清单|工作流|SOP/i.test(text)
  return (
    numberedStepCount >= 3 ||
    checklistCount >= 2 ||
    (hasCommandOrFence && (numberedStepCount >= 2 || hasChecklistHint))
  )
}

export function PendingView({
  proposals,
  clues,
  curatorEngines,
  habits,
  pushedNoteIds,
  busyId,
  undoingProposalId = null,
  automationMode,
  automationRuntime = null,
  automationSettings = null,
  initialTab = null,
  onInitialTabConsumed,
  initialSelectedRunId = null,
  onInitialSelectedRunConsumed,
  clearingApproved,
  scanningSessions,
  curatingTarget,
  curateProgress,
  curateStreamText,
  cancellingCurate,
  triagingClues = false,
  triageProgress = null,
  cancellingTriage = false,
  dismissingClueId,
  restoringClueId = null,
  clearingProcessedClues,
  onApprove,
  onUndoProposal,
  onDismiss,
  onClearApproved,
  onScanSessions,
  onTriageClues,
  onCancelTriage,
  onCurateClues,
  onCancelCurate,
  onDismissClue,
  onRestoreClue,
  onClearProcessedClues,
  onPromoteToTeam,
  noteVersions,
  synthesizingSkillKey = null,
  onSynthesizeSkill,
  aiBusy = false,
  aiBusyPhase = 'idle',
  aiBusyLabel = '',
  canStopAi = false,
  onStopAi,
  onRunAutomationNow,
  onOpenRuns,
  onAddHabit,
  onUpdateHabit,
  onDeleteHabit,
  onOpenCuratorEngines,
}: PendingViewProps) {
  const [filter, setFilter] = useState<PendingTab>(() => {
    if (initialTab) return initialTab
    return proposals.some((p) => p.status === 'pending') ? 'pending' : 'approved'
  })
  const [clueSubFilter, setClueSubFilter] = useState<ClueSubFilter>('pending')

  useEffect(() => {
    if (initialTab) {
      setFilter(initialTab)
      onInitialTabConsumed?.()
    }
  }, [initialTab, onInitialTabConsumed])
  const [projectFilter, setProjectFilter] = useState<string>('')
  const [expandedSnippets, setExpandedSnippets] = useState<Record<string, boolean>>({})
  const [expandedSourceClues, setExpandedSourceClues] = useState<Record<string, boolean>>({})
  const [proposalViewMode, setProposalViewMode] = useState<Record<string, 'diff' | 'preview'>>({})
  const [expandedFullDiff, setExpandedFullDiff] = useState<Record<string, boolean>>({})
  const [dismissTarget, setDismissTarget] = useState<Proposal | null>(null)
  const [dismissSubmitting, setDismissSubmitting] = useState(false)

  const [newHabit, setNewHabit] = useState('')
  const [addingHabit, setAddingHabit] = useState(false)
  const [editingHabitId, setEditingHabitId] = useState<number | null>(null)
  const [editingHabitText, setEditingHabitText] = useState('')
  const [editingHabitSaving, setEditingHabitSaving] = useState(false)

  const projectOptions = useMemo(() => {
    const counts = new Map<string, { total: number; pending: number }>()
    for (const p of proposals) {
      const name = p.project.trim()
      if (!name) continue
      const entry = counts.get(name) ?? { total: 0, pending: 0 }
      entry.total += 1
      if (p.status === 'pending') entry.pending += 1
      counts.set(name, entry)
    }
    for (const c of clues) {
      const name = c.project.trim()
      if (!name) continue
      const entry = counts.get(name) ?? { total: 0, pending: 0 }
      entry.total += 1
      if (c.status === 'pending') entry.pending += 1
      counts.set(name, entry)
    }
    return Array.from(counts.entries())
      .sort((a, b) => {
        if (b[1].pending !== a[1].pending) return b[1].pending - a[1].pending
        if (b[1].total !== a[1].total) return b[1].total - a[1].total
        return a[0].localeCompare(b[0], 'zh-CN')
      })
      .map(([name, stat]) => ({
        value: name,
        label: stat.pending > 0 ? `${name} · ${stat.pending}` : name,
        description: `共 ${stat.total} 条`,
      }))
  }, [proposals, clues])

  const effectiveProjectFilter = useMemo(() => {
    if (!projectFilter) return ''
    return projectOptions.some((opt) => opt.value === projectFilter) ? projectFilter : ''
  }, [projectFilter, projectOptions])

  const scopedProposals = useMemo(
    () =>
      effectiveProjectFilter
        ? proposals.filter((p) => p.project.trim() === effectiveProjectFilter)
        : proposals,
    [proposals, effectiveProjectFilter]
  )

  const scopedClues = useMemo(
    () =>
      effectiveProjectFilter
        ? clues.filter((c) => c.project.trim() === effectiveProjectFilter)
        : clues,
    [clues, effectiveProjectFilter]
  )

  const pendingCount = scopedProposals.filter((p) => p.status === 'pending').length
  const appliedCount = scopedProposals.filter(
    (p) => p.status === 'approved' || p.status === 'undone'
  ).length

  const pendingClues = useMemo(() => scopedClues.filter((c) => c.status === 'pending'), [scopedClues])
  const processedClues = useMemo(() => scopedClues.filter((c) => c.status !== 'pending'), [scopedClues])
  const pendingClueCount = pendingClues.length
  const untriagedClueCount = useMemo(
    () => pendingClues.filter((c) => !c.triageStatus).length,
    [pendingClues]
  )
  const processedClueCount = processedClues.length

  const availableEngines = useMemo(
    () => curatorEngines.filter((engine) => engine.available),
    [curatorEngines]
  )

  const isAnyCurating = curatingTarget !== null
  const isCuratingBatch =
    curatingTarget === '__all__' ||
    (curatingTarget !== null && pendingClues.length > 0 && curatingTarget === pendingClues[0]?.id)
  const curateBusy = isCuratingBatch || (aiBusy && aiBusyPhase === 'curating')
  const triageBusy = triagingClues || (aiBusy && aiBusyPhase === 'triaging')
  const curateButtonLabel = curateBusy
    ? '总编提炼中…'
    : aiBusy
      ? '任务执行中…'
      : effectiveProjectFilter
        ? '提炼当前项目'
        : '一键提炼提案'
  const canCurate =
    availableEngines.length > 0 &&
    pendingClueCount > 0 &&
    !isAnyCurating &&
    !triagingClues &&
    !scanningSessions &&
    !aiBusy
  const canTriage =
    availableEngines.length > 0 &&
    untriagedClueCount > 0 &&
    !isAnyCurating &&
    !triagingClues &&
    !scanningSessions &&
    !aiBusy &&
    Boolean(onTriageClues)

  const visibleClues = clueSubFilter === 'pending' ? pendingClues : processedClues

  const filteredProposals = scopedProposals.filter((proposal) => {
    if (filter === 'pending') return proposal.status === 'pending'
    return proposal.status === 'approved' || proposal.status === 'undone'
  })

  const toggleSnippet = (clueId: string) => {
    setExpandedSnippets((prev) => ({ ...prev, [clueId]: !prev[clueId] }))
  }

  const handleCurateAction = async (clueIds?: string[]) => {
    if (availableEngines.length === 0) return
    const targetIds =
      clueIds ??
      (effectiveProjectFilter ? pendingClues.map((clue) => clue.id) : undefined)
    const res = await onCurateClues(targetIds, undefined)
    if (res && res.createdProposalCount > 0) {
      setFilter('pending')
    }
  }

  const handleConfirmDismiss = async () => {
    if (!dismissTarget) return
    setDismissSubmitting(true)
    try {
      await onDismiss(dismissTarget.id)
      setDismissTarget(null)
    } catch {
      // 错误已通过外层 Toast 提示
    } finally {
      setDismissSubmitting(false)
    }
  }

  const handleClearApprovedClick = async () => {
    try {
      await onClearApproved()
      if (filter === 'approved') {
        setFilter('pending')
      }
    } catch {
      // 错误已通过外层 Toast 提示
    }
  }

  const handleAddHabitSubmit = async (e: React.FormEvent) => {
    e.preventDefault()
    const trimmed = newHabit.trim()
    if (!trimmed || addingHabit) return
    setAddingHabit(true)
    try {
      await onAddHabit(trimmed)
      setNewHabit('')
    } catch {
      // 错误已通过外层 Toast 提示，保留输入内容
    } finally {
      setAddingHabit(false)
    }
  }

  const startEditHabit = (habit: Habit) => {
    setEditingHabitId(habit.id)
    setEditingHabitText(habit.ruleText)
  }

  const cancelEditHabit = () => {
    if (editingHabitSaving) return
    setEditingHabitId(null)
    setEditingHabitText('')
  }

  const handleSaveHabitEdit = async (id: number) => {
    const trimmed = editingHabitText.trim()
    if (!trimmed || editingHabitSaving) return
    setEditingHabitSaving(true)
    try {
      await onUpdateHabit(id, trimmed)
      setEditingHabitId(null)
      setEditingHabitText('')
    } catch {
      // 错误已通过外层 Toast 提示，保持编辑态以便修改重试
    } finally {
      setEditingHabitSaving(false)
    }
  }

  const handleDeleteHabitClick = async (id: number) => {
    if (editingHabitId === id) {
      setEditingHabitId(null)
      setEditingHabitText('')
    }
    await onDeleteHabit(id)
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>记录</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            查看后台自动更新历史、运行明细与待确认修改。
          </p>
        </div>

        {filter !== 'runs' && projectOptions.length > 0 && (
          <UiSelect
            ariaLabel="按项目筛选记录"
            size="sm"
            value={effectiveProjectFilter}
            onValueChange={(val) => setProjectFilter(val)}
            className="h-8 min-w-[136px] bg-card"
            options={[
              { value: '', label: '全部项目' },
              ...projectOptions,
            ]}
          />
        )}
      </header>

      {/* 统一二级标签与上下文操作栏 */}
      <div className="flex min-h-8 flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <div
            role="tablist"
            aria-label="记录分类切换"
            className="inline-flex h-8 items-center rounded-lg bg-muted p-0.5"
          >
            {(
              [
                { key: 'approved', label: `更新历史 ${appliedCount}` },
                { key: 'pending', label: `待确认 ${pendingCount}` },
                {
                  key: 'runs',
                  label: `运行记录 ${automationRuntime?.recentRuns?.length ?? 0}`,
                },
                { key: 'clues', label: `原始线索 ${pendingClueCount}` },
              ] as const
            ).map((item) => {
              const active = filter === item.key
              return (
                <button
                  key={item.key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setFilter(item.key)}
                  className={
                    active
                      ? 'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md bg-card px-3 text-xs leading-none font-medium tabular-nums text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)] transition-[background-color,color,box-shadow] duration-150'
                      : 'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium tabular-nums text-muted-foreground transition-colors duration-150 hover:text-foreground'
                  }
                >
                  <span>{item.label}</span>
                  {item.key === 'pending' && pendingCount > 0 && !active && (
                    <span className="size-1.5 shrink-0 rounded-full bg-amber-500/90" aria-hidden="true" />
                  )}
                </button>
              )
            })}
          </div>

          {filter === 'clues' && (
            <>
              <span className="hidden h-4 w-px bg-border sm:inline-block" aria-hidden="true" />
              <div
                role="tablist"
                aria-label="线索处理状态"
                className="inline-flex h-8 items-center rounded-lg bg-muted p-0.5"
              >
                {(
                  [
                    { key: 'pending', label: `待提炼 ${pendingClueCount}` },
                    { key: 'processed', label: `已处理 ${processedClueCount}` },
                  ] as const
                ).map((item) => {
                  const active = clueSubFilter === item.key
                  return (
                    <button
                      key={item.key}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      onClick={() => setClueSubFilter(item.key)}
                      className={
                        active
                          ? 'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md bg-card px-2.5 text-xs leading-none font-medium tabular-nums text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)] transition-[background-color,color,box-shadow] duration-150'
                          : 'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium tabular-nums text-muted-foreground transition-colors duration-150 hover:text-foreground'
                      }
                    >
                      {item.label}
                    </button>
                  )
                })}
              </div>
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {filter === 'approved' && appliedCount > 0 && (
            <Button
              variant="ghost"
              size="sm"
              className="h-8"
              disabled={clearingApproved}
              onClick={() => void handleClearApprovedClick()}
            >
              <Trash2 data-slot="icon" strokeWidth={1.75} />
              <span>{clearingApproved ? '清理中…' : '清理记录'}</span>
            </Button>
          )}

          {filter === 'clues' && (
            <>
              {clueSubFilter === 'processed' && processedClueCount > 0 && (
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-8"
                  disabled={clearingProcessedClues}
                  onClick={() => void onClearProcessedClues()}
                >
                  <Trash2 data-slot="icon" strokeWidth={1.75} />
                  <span>{clearingProcessedClues ? '清理中…' : '清理已处理'}</span>
                </Button>
              )}

              <Button
                variant="outline"
                size="sm"
                className="h-8"
                disabled={scanningSessions || isAnyCurating}
                onClick={() => void onScanSessions()}
              >
                <RefreshCw
                  className={`size-3.5 shrink-0 text-muted-foreground ${scanningSessions ? 'animate-spin' : ''}`}
                  strokeWidth={1.75}
                />
                <span>{scanningSessions ? '扫描中…' : '扫描已启用源'}</span>
              </Button>

              {availableEngines.length === 0 && onOpenCuratorEngines && (
                <Button
                  variant="outline"
                  size="sm"
                  className="h-8"
                  onClick={onOpenCuratorEngines}
                >
                  <Settings2 className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.75} />
                  <span>配置模型</span>
                </Button>
              )}

              {onTriageClues && (
                <Button
                  variant="outline"
                  size="sm"
                  className="h-8"
                  disabled={!canTriage}
                  onClick={() => void onTriageClues(effectiveProjectFilter || undefined)}
                  title={
                    aiBusy
                      ? aiBusyLabel || '当前已有任务正在执行'
                      : '使用快模型每批初筛最多 25 条未筛选线索，静音归档过程态噪音并按价值分级'
                  }
                >
                  {triageBusy ? (
                    <Loader2 className="size-3.5 shrink-0 animate-spin text-emerald-500" strokeWidth={1.85} />
                  ) : (
                    <Zap className="size-3.5 shrink-0 text-emerald-500" strokeWidth={1.85} />
                  )}
                  <span>
                    {triageBusy
                      ? '快模型初筛中…'
                      : aiBusy
                        ? '任务执行中…'
                        : untriagedClueCount > 0
                          ? `快模型初筛 ${untriagedClueCount} 条`
                          : '已全部初筛'}
                  </span>
                </Button>
              )}

              <Button
                variant="default"
                size="sm"
                className="h-8"
                disabled={!canCurate}
                title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
                onClick={() => void handleCurateAction()}
              >
                {curateBusy ? (
                  <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                ) : (
                  <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                )}
                <span>{curateButtonLabel}</span>
              </Button>
            </>
          )}
        </div>
      </div>

      {/* 跨视图 AI 任务进行中提示横幅 */}
      {filter !== 'runs' && aiBusy && curatingTarget === null && !triagingClues && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-sky-500/25 bg-sky-500/[0.06] px-3.5 py-2.5 text-xs">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <Loader2
              className="size-3.5 shrink-0 animate-spin text-sky-600 dark:text-sky-400"
              strokeWidth={2}
            />
            <span className="font-medium text-foreground">
              {aiBusyLabel || '后台正在运行中…'}
            </span>
            <span className="text-muted-foreground">
              待当前任务完成后即可手动发起初筛或提炼
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button variant="ghost" size="xs" onClick={() => (onOpenRuns ? onOpenRuns() : setFilter('runs'))}>
              查看运行记录
            </Button>
            {onStopAi && (
              <Button variant="outline" size="xs" onClick={onStopAi}>
                停止
              </Button>
            )}
          </div>
        </div>
      )}

      {/* 总编流式进度横幅 */}
      <CurateStreamBanner
        active={curatingTarget !== null}
        progress={curateProgress}
        streamText={curateStreamText}
        cancelling={cancellingCurate}
        onCancel={onCancelCurate}
      />

      {/* 快模型初筛实时进度条 */}
      {triagingClues && (
        <div className="rounded-xl border border-emerald-200/80 dark:border-emerald-900/60 bg-emerald-500/[0.06] px-4 py-3 space-y-2 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-2 text-xs">
              <Loader2 className="size-3.5 shrink-0 animate-spin text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
              <span className="font-medium text-emerald-900 dark:text-emerald-200">
                快模型初筛进行中
              </span>
              {triageProgress?.engine && (
                <span className="truncate rounded bg-emerald-500/12 px-1.5 py-0.5 font-mono text-[10.5px] text-emerald-700 dark:text-emerald-300">
                  {triageProgress.engine}
                </span>
              )}
              <span className="truncate text-emerald-800/80 dark:text-emerald-300/85">
                {triageProgress?.message || '正在向快模型发送待初筛线索…'}
              </span>
            </div>

            <div className="flex shrink-0 items-center gap-2.5 text-[11px] tabular-nums">
              {triageProgress && triageProgress.total > 0 && (
                <span className="text-emerald-800/85 dark:text-emerald-300/85">
                  {triageProgress.processed} / {triageProgress.total} 条
                  {(triageProgress.kept > 0 || triageProgress.dismissed > 0) &&
                    ` · 保留 ${triageProgress.kept} · 归档 ${triageProgress.dismissed}`}
                </span>
              )}
              <span className="font-mono font-semibold text-emerald-700 dark:text-emerald-300">
                {triageProgress?.percent ?? 8}%
              </span>
              {onCancelTriage && (
                <button
                  type="button"
                  disabled={cancellingTriage}
                  onClick={onCancelTriage}
                  className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-emerald-300/80 dark:border-emerald-800 bg-white/80 dark:bg-zinc-900/80 px-2 text-[11px] font-medium text-emerald-800 dark:text-emerald-200 transition-colors hover:bg-emerald-50 dark:hover:bg-emerald-950/60 disabled:opacity-50"
                >
                  <X className="size-3" strokeWidth={2} />
                  <span>{cancellingTriage ? '中止中…' : '中止'}</span>
                </button>
              )}
            </div>
          </div>

          <div className="h-1.5 w-full overflow-hidden rounded-full bg-emerald-950/10 dark:bg-emerald-100/10">
            <div
              className="h-full rounded-full bg-emerald-500 transition-[width] duration-300 ease-out"
              style={{ width: `${Math.max(6, triageProgress?.percent ?? 8)}%` }}
            />
          </div>
        </div>
      )}

      {filter === 'runs' ? (
        <RunHistoryView
          embedded
          runtime={automationRuntime}
          settings={automationSettings}
          aiBusy={aiBusy}
          aiBusyLabel={aiBusyLabel}
          canStop={canStopAi}
          canRunNow={availableEngines.length > 0}
          initialSelectedRunId={initialSelectedRunId}
          onInitialSelectedConsumed={onInitialSelectedRunConsumed}
          onRunNow={() => onRunAutomationNow?.()}
          onStop={() => onStopAi?.()}
          onOpenPending={() => setFilter('pending')}
          onOpenModels={() => onOpenCuratorEngines?.()}
        />
      ) : filter === 'clues' ? (
        <div className="space-y-3.5">
          {/* 线索列表 */}
          {visibleClues.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 dark:border-zinc-700/80 bg-white/75 dark:bg-zinc-900/75 px-6 py-10 text-center">
              {clueSubFilter === 'pending' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前没有待提炼的线索</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    点击「扫描已启用源」或前往左侧「Harness 接入」管理本机 Harness 与采集源，也可由 AI 通过 MCP 主动上报线索。
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      disabled={scanningSessions || isAnyCurating}
                      onClick={() => void onScanSessions()}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
                    >
                      <RefreshCw
                        className={`size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400 ${scanningSessions ? 'animate-spin' : ''}`}
                        strokeWidth={1.75}
                      />
                      <span>{scanningSessions ? '扫描中…' : '扫描已启用源'}</span>
                    </button>
                    {processedClueCount > 0 && (
                      <button
                        type="button"
                        onClick={() => setClueSubFilter('processed')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                      >
                        查看已处理 {processedClueCount} 条
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">暂无已处理线索</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    提炼转为提案或忽略的线索会归档在这里，可随时清理。
                  </p>
                  {pendingClueCount > 0 && (
                    <div className="mt-4">
                      <button
                        type="button"
                        onClick={() => setClueSubFilter('pending')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 dark:text-zinc-300 transition-[background-color,border-color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800"
                      >
                        查看待提炼 {pendingClueCount} 条
                      </button>
                    </div>
                  )}
                </>
              )}
            </div>
          ) : (
            <div className="space-y-3">
              {visibleClues.map((clue) => {
                const isPendingClue = clue.status === 'pending'
                const isThisCurating = curatingTarget === clue.id
                const isThisDismissing = dismissingClueId === clue.id
                const expanded = Boolean(expandedSnippets[clue.id])
                const hasSnippet = Boolean(clue.snippet.trim())

                return (
                  <article
                    key={clue.id}
                    className="min-w-0 overflow-hidden rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 px-5 py-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                  >
                    {/* 顶栏：左侧徽标组 + 右侧时间与轻量 Ghost 操作 */}
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.06] dark:bg-white/[0.04] px-1.5 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-700 dark:text-zinc-300">
                          {clueSourceLabel(clue.source)}
                        </span>
                        <Badge tone={clueSignalBadgeColor(clue.signalKind)}>
                          {clue.signalKind}
                        </Badge>
                        <span className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.035] dark:bg-white/[0.04] px-1.5 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-500 dark:text-zinc-400">
                          {clue.project}
                        </span>
                        {isPendingClue && clue.triageStatus === 'keep' && (
                          <Badge tone="emerald">
                            已初筛 · P{clue.triagePriority || 3}
                          </Badge>
                        )}
                      </div>

                      <div className="flex items-center gap-1">
                        <span className="mr-1.5 text-[11.5px] leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                          {clue.createdAt}
                        </span>

                        {isPendingClue ? (
                          <>
                            <button
                              type="button"
                              disabled={
                                availableEngines.length === 0 ||
                                isAnyCurating ||
                                aiBusy ||
                                isThisDismissing ||
                                scanningSessions
                              }
                              title={
                                aiBusy
                                  ? aiBusyLabel || '当前已有任务正在执行'
                                  : availableEngines.length === 0
                                    ? '未检测到本机 CLI，可在 TSpace / MCP 总编提炼'
                                    : '核实源码并将此条线索提炼为提案'
                              }
                              onClick={() => void handleCurateAction([clue.id])}
                              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              {isThisCurating ? (
                                <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                              ) : (
                                <Sparkles className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                              )}
                              <span>
                                {isThisCurating ? '提炼中…' : aiBusy ? '运行中…' : '提炼此条'}
                              </span>
                            </button>

                            <button
                              type="button"
                              disabled={isAnyCurating || isThisDismissing}
                              onClick={() => void onDismissClue(clue.id)}
                              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              <X className="size-3.5 shrink-0" strokeWidth={1.75} />
                              <span>{isThisDismissing ? '忽略中…' : '忽略'}</span>
                            </button>
                          </>
                        ) : clue.status === 'curated' ? (
                          <Badge tone="green">已转为提案</Badge>
                        ) : (
                          <div className="flex items-center gap-1.5">
                            <Badge tone="zinc">已忽略</Badge>
                            {onRestoreClue && (
                              <button
                                type="button"
                                disabled={restoringClueId === clue.id}
                                onClick={() => void onRestoreClue(clue.id)}
                                className="inline-flex h-6 items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400 transition-colors hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
                                title="恢复此条线索到待提炼队列"
                              >
                                <RotateCcw className="size-3 shrink-0" strokeWidth={1.8} />
                                <span>{restoringClueId === clue.id ? '恢复中…' : '恢复'}</span>
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    </div>

                    {clue.triageReason && (
                      <div className="mt-2 inline-flex items-center gap-1.5 rounded-md bg-zinc-900/[0.03] dark:bg-white/[0.04] px-2 py-1 text-[11.5px] text-zinc-500 dark:text-zinc-400">
                        <Zap className="size-3 shrink-0 text-emerald-500" strokeWidth={1.85} />
                        <span>初筛说明：{clue.triageReason}</span>
                      </div>
                    )}

                    {/* 主体：14px 标题 + 13px 摘要 */}
                    <h3 className="mt-2.5 break-words text-[14px] leading-snug font-semibold text-zinc-900 dark:text-zinc-100">
                      {clue.title}
                    </h3>
                    <p className="mt-1 break-words text-[13px] leading-5 text-pretty text-zinc-600 dark:text-zinc-400">
                      {clue.summary}
                    </p>

                    {/* 证据锚点行 */}
                    {clue.anchors.length > 0 && (
                      <div className="mt-3 flex min-w-0 flex-wrap items-center gap-1.5">
                        {clue.anchors.map((anchor, idx) => (
                          <span
                            key={`${clue.id}-anchor-${idx}`}
                            title={anchor}
                            className="inline-flex min-w-0 max-w-full items-center justify-center rounded-md bg-zinc-900/[0.04] dark:bg-white/[0.04] px-2 py-1 font-mono text-[11.5px] leading-none text-zinc-600 dark:text-zinc-400"
                          >
                            <span className="truncate">{anchor}</span>
                          </span>
                        ))}
                      </div>
                    )}

                    {/* 原始轨迹片段（默认折叠） */}
                    {hasSnippet && (
                      <div className="mt-2.5">
                        <button
                          type="button"
                          onClick={() => toggleSnippet(clue.id)}
                          aria-expanded={expanded}
                          className="-ml-1.5 inline-flex items-center justify-center gap-1.5 rounded-md px-1.5 py-1 text-xs leading-none font-medium text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-700 dark:hover:text-zinc-300"
                        >
                          <ChevronDown
                            className={`size-3.5 shrink-0 transition-transform duration-150 ${expanded ? 'rotate-180' : ''}`}
                            strokeWidth={1.75}
                          />
                          <span>{expanded ? '收起现场片段' : '展开现场片段'}</span>
                        </button>

                        {expanded && (
                          <div className="mt-2 max-h-52 overflow-y-auto rounded-lg bg-zinc-900/[0.03] dark:bg-white/[0.04] px-3.5 py-2.5 font-mono text-[11.5px] leading-5 text-zinc-600 dark:text-zinc-400">
                            <pre className="whitespace-pre-wrap break-words font-mono">
                              {clue.snippet}
                            </pre>
                          </div>
                        )}
                      </div>
                    )}
                  </article>
                )
              })}
            </div>
          )}
        </div>
      ) : (
        <div className="space-y-4">
          {scopedProposals.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 dark:border-zinc-700/80 bg-white/75 dark:bg-zinc-900/75 px-6 py-11 text-center">
              {pendingClueCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">
                    {automationMode === 'autonomous' ? '安全闸门无拦截项' : '当前没有待确认提案'}
                  </div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    {automationMode === 'autonomous'
                      ? `日常变更已自动演进生效；线索池中有 ${pendingClueCount} 条新线索待消化。`
                      : `线索池中有 ${pendingClueCount} 条新采集的踩坑线索待提炼，核实源码后即可生成精准改动提案。`}
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100"
                    >
                      <span>查看线索池 {pendingClueCount} 条</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {curateBusy ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>{curateButtonLabel}</span>
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">
                    {effectiveProjectFilter
                      ? `「${effectiveProjectFilter}」暂无待处理改动`
                      : automationMode === 'autonomous'
                        ? '安全闸门无拦截项'
                        : '暂无待处理改动'}
                  </div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    {effectiveProjectFilter
                      ? '可切换其他项目或查看全部项目记录。'
                      : automationMode === 'autonomous'
                        ? '安全闸门无拦截项，日常变更已自动演进生效，可切至已生效记录查看或撤回。'
                        : '前往左侧「Harness 接入」开启本机 Harness 采集或知识库 MCP，日常排障沉淀的笔记改动建议会出现在这里等待你的确认。'}
                  </p>
                  {effectiveProjectFilter && (
                    <div className="mt-4">
                      <Button variant="outline" onClick={() => setProjectFilter('')}>
                        显示全部项目
                      </Button>
                    </div>
                  )}
                </>
              )}
            </div>
          ) : filteredProposals.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 dark:border-zinc-700/80 bg-white/75 dark:bg-zinc-900/75 px-6 py-10 text-center">
              {filter === 'pending' && pendingClueCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">
                    {automationMode === 'autonomous' ? '安全闸门无拦截项' : '当前没有待确认提案'}
                  </div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    {automationMode === 'autonomous'
                      ? `日常变更已自动演进生效${appliedCount > 0 ? '，可切至已生效记录查看或撤回' : ''}；线索池中有 ${pendingClueCount} 条新线索待消化。`
                      : `线索池中有 ${pendingClueCount} 条新采集的踩坑线索待提炼${
                          appliedCount > 0 ? `，另有 ${appliedCount} 条已生效记录可查看或撤回。` : '。'
                        }`}
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100"
                    >
                      <span>查看线索池 {pendingClueCount} 条</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {curateBusy ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>{curateButtonLabel}</span>
                      </button>
                    )}
                    {appliedCount > 0 && (
                      <button
                        type="button"
                        onClick={() => setFilter('approved')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                      >
                        查看已生效记录 {appliedCount} 条
                      </button>
                    )}
                  </div>
                </>
              ) : filter === 'pending' && appliedCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">
                    {automationMode === 'autonomous' ? '安全闸门无拦截项' : '当前没有待确认建议'}
                  </div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    {automationMode === 'autonomous'
                      ? `安全闸门无拦截项，日常变更已自动演进生效，当前有 ${appliedCount} 条已生效记录可查看或撤回。`
                      : `所有建议均已处理完成，当前还有 ${appliedCount} 条已生效记录可查看、撤回或分享到项目共享。`}
                  </p>
                  <div className="mt-4">
                    <Button variant="outline" onClick={() => setFilter('approved')}>
                      <span className="tabular-nums">查看已生效记录 {appliedCount} 条</span>
                    </Button>
                  </div>
                </>
              ) : filter === 'approved' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">暂无已生效记录</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    自动生效或手动采纳的提案会保留在这里，支持查看详情与一键撤回。
                  </p>
                  {pendingCount > 0 && (
                    <div className="mt-4">
                      <Button variant="outline" onClick={() => setFilter('pending')}>
                        <span className="tabular-nums">查看待确认 {pendingCount} 条</span>
                      </Button>
                    </div>
                  )}
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前筛选下暂无记录</div>
                  <div className="mt-4">
                    <Button variant="outline" onClick={() => setFilter('approved')}>
                      查看已生效记录
                    </Button>
                  </div>
                </>
              )}
            </div>
          ) : (
            filteredProposals.map((proposal) => {
              const isBusy = busyId === proposal.id
              const isApproved = proposal.status === 'approved'
              const isUndone = proposal.status === 'undone'
              const isUndoing = undoingProposalId === proposal.id
              const isDeleteCleanup = proposal.kind === '清理' && !proposal.afterText.trim()
              const pushed = Boolean(pushedNoteIds[proposal.targetNoteId])
              const isFullDiff = Boolean(expandedFullDiff[proposal.id])
              const diff = computeLineDiff(
                proposal.beforeText,
                proposal.afterText,
                isFullDiff ? 9999 : 3
              )
              const contextLineCount = diff.lines.filter((line) => line.kind === 'context').length
              const isWholesaleRewrite =
                diff.removedCount > 25 && diff.addedCount > 25 && contextLineCount < 4
              const defaultViewMode: 'diff' | 'preview' =
                (proposal.kind === '新增' && !proposal.beforeText.trim()) || isWholesaleRewrite
                  ? 'preview'
                  : 'diff'
              const viewMode = isDeleteCleanup
                ? 'diff'
                : (proposalViewMode[proposal.id] ?? defaultViewMode)
              const hasHunks = diff.lines.some((line) => line.kind === 'hunk')
              const removedLines = isDeleteCleanup
                ? countTextLines(proposal.beforeText)
                : diff.removedCount
              const addedLines = diff.addedCount
              const targetVersion = proposal.targetNoteId
                ? noteVersions?.[proposal.targetNoteId]
                : undefined
              const showSkillEscalation =
                Boolean(onSynthesizeSkill) && shouldOfferSkillEscalation(proposal, targetVersion)
              const isSynthesizingSkill = synthesizingSkillKey === proposal.id

              return (
                <section
                  key={proposal.id}
                  className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                >
                  {proposal.status === 'pending' && proposal.gateHoldReason?.trim() && (
                    <div className="mb-3 flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/[0.08] px-3.5 py-2.5 text-xs text-amber-900 dark:border-amber-400/30 dark:bg-amber-500/[0.10] dark:text-amber-200">
                      <ShieldAlert
                        className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400"
                        strokeWidth={1.9}
                      />
                      <div className="min-w-0 flex-1 font-medium">
                        安全闸门拦截：{proposal.gateHoldReason}
                      </div>
                    </div>
                  )}

                  {/* 标题与元信息 */}
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="space-y-1.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge tone={kindBadgeColor(proposal.kind)}>{proposal.kind}</Badge>
                        {proposal.targetType === 'skill' ? (
                          <>
                            <Badge tone="sky">
                              工作流 Skill{proposal.targetSkillSlug ? ` · ${proposal.targetSkillSlug}` : ''}
                            </Badge>
                            {proposal.project && proposal.project !== '工作流Skill' && (
                              <Badge tone="zinc">{proposal.project}</Badge>
                            )}
                          </>
                        ) : (
                          <Badge tone="zinc">{proposal.project}</Badge>
                        )}
                        {proposal.originLabel && (
                          <Badge tone="zinc">来源 · {proposal.originLabel}</Badge>
                        )}
                        {isUndone ? (
                          <Badge tone="zinc">已撤回</Badge>
                        ) : isApproved && proposal.autoApplied ? (
                          <Badge tone="emerald">自动完成</Badge>
                        ) : isApproved ? (
                          <Badge tone="green">已采纳</Badge>
                        ) : null}
                      </div>
                      <Subheading className="text-[15px]/6 text-zinc-900 dark:text-zinc-100">
                        {proposal.title}
                      </Subheading>
                      {proposal.triggerHint?.trim() && (
                        <p className="text-xs leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                          <span className="text-zinc-400 dark:text-zinc-500">适用场景：</span>
                          {proposal.triggerHint.trim()}
                        </p>
                      )}
                    </div>
                    <span
                      className="max-w-full truncate rounded-md bg-zinc-900/[0.035] dark:bg-white/[0.04] px-2 py-1 font-mono text-[11.5px] leading-none text-zinc-500 dark:text-zinc-400"
                      title={proposal.targetFilePath}
                    >
                      {proposal.targetFilePath}
                    </span>
                  </div>

                  <div className="mt-3.5 space-y-3">
                    {/* 1. 改动要点 */}
                    {proposal.summaryPoints && proposal.summaryPoints.length > 0 && (
                      <div className="rounded-lg border border-emerald-500/20 bg-emerald-500/[0.04] px-3.5 py-2.5 dark:border-emerald-400/20 dark:bg-emerald-500/[0.06]">
                        <div className="text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                          改动要点
                        </div>
                        <ul className="mt-1 space-y-1 text-[13px] leading-5 text-foreground">
                          {proposal.summaryPoints.map((point, idx) => (
                            <li key={idx} className="flex items-start gap-2">
                              <span
                                className="mt-2 size-1.5 shrink-0 rounded-full bg-emerald-500/80 dark:bg-emerald-400/80"
                                aria-hidden="true"
                              />
                              <span className="min-w-0 flex-1 text-pretty">{point}</span>
                            </li>
                          ))}
                        </ul>
                      </div>
                    )}

                    {/* 2. 溯源依据 */}
                    <div className="rounded-lg bg-muted/45 px-3.5 py-2.5 space-y-2">
                      <div className="text-[11px] font-medium text-muted-foreground">溯源依据</div>
                      <p className="text-[12.5px] leading-5 text-pretty text-foreground/90">
                        {proposal.sourceContext}
                      </p>
                      {proposal.sourceClues && proposal.sourceClues.length > 0 && (
                        <div className="space-y-1.5 border-t border-border/60 pt-2">
                          {proposal.sourceClues.map((clue) => {
                            const clueKey = `${proposal.id}:${clue.id}`
                            const isClueExpanded = Boolean(expandedSourceClues[clueKey])
                            return (
                              <div
                                key={clue.id}
                                className="rounded-md bg-background/60 px-2.5 py-2 text-xs"
                              >
                                <div className="flex flex-wrap items-center justify-between gap-2">
                                  <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                                    <Badge tone={clueSignalBadgeColor(clue.signalKind)}>
                                      {clue.signalKind}
                                    </Badge>
                                    <span className="text-[11px] font-medium text-muted-foreground">
                                      {clue.sourceLabel || clueSourceLabel(clue.source)}
                                    </span>
                                    <span className="min-w-0 break-words font-medium text-xs text-foreground">
                                      《{clue.title}》
                                    </span>
                                  </div>
                                  <div className="flex shrink-0 items-center gap-2">
                                    <span className="text-[11px] tabular-nums text-muted-foreground">
                                      {clue.createdAt}
                                    </span>
                                    <button
                                      type="button"
                                      onClick={() =>
                                        setExpandedSourceClues((prev) => ({
                                          ...prev,
                                          [clueKey]: !prev[clueKey],
                                        }))
                                      }
                                      aria-expanded={isClueExpanded}
                                      className="inline-flex h-6 cursor-pointer items-center gap-0.5 rounded px-1.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                                    >
                                      <span>{isClueExpanded ? '收起 ▴' : '详情 ▾'}</span>
                                    </button>
                                  </div>
                                </div>

                                {isClueExpanded && (
                                  <div className="mt-2 space-y-1.5 border-t border-border/50 pt-2 text-[12px] leading-5 text-muted-foreground">
                                    {clue.summary && (
                                      <p className="text-pretty text-foreground/85">{clue.summary}</p>
                                    )}
                                    {clue.projectPath && (
                                      <div className="break-all font-mono text-[11px] text-muted-foreground">
                                        目录：
                                        <code className="rounded bg-muted px-1 py-0.5">
                                          {clue.projectPath}
                                        </code>
                                      </div>
                                    )}
                                    {clue.anchors && clue.anchors.length > 0 && (
                                      <div className="flex flex-wrap items-center gap-1">
                                        {clue.anchors.map((anchor, aIdx) => (
                                          <code
                                            key={`${clue.id}-a-${aIdx}`}
                                            className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] text-foreground/80"
                                          >
                                            {anchor}
                                          </code>
                                        ))}
                                      </div>
                                    )}
                                  </div>
                                )}
                              </div>
                            )
                          })}
                        </div>
                      )}
                    </div>

                    {/* 3. 改动对比 / 排版预览 */}
                    <div className="overflow-hidden rounded-lg border border-zinc-200/60 dark:border-zinc-800/60 bg-white dark:bg-zinc-900">
                      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/50 dark:border-zinc-800/50 bg-zinc-50/75 dark:bg-zinc-800/75 px-3.5 py-1.5 text-xs">
                        <div className="flex items-center gap-2">
                          {isDeleteCleanup ? (
                            <span className="text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400">
                              整篇移除预览
                            </span>
                          ) : (
                            <>
                              <div className="inline-flex h-7 items-center rounded-md bg-muted/80 p-0.5">
                                <button
                                  type="button"
                                  onClick={() =>
                                    setProposalViewMode((prev) => ({
                                      ...prev,
                                      [proposal.id]: 'diff',
                                    }))
                                  }
                                  className={clsx(
                                    'inline-flex h-6 cursor-pointer items-center gap-1 rounded px-2 text-[11.5px] font-medium transition-colors',
                                    viewMode === 'diff'
                                      ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                      : 'text-muted-foreground hover:text-foreground'
                                  )}
                                >
                                  <FileDiff className="size-3" strokeWidth={1.75} />
                                  <span>改动对比</span>
                                </button>
                                <button
                                  type="button"
                                  onClick={() =>
                                    setProposalViewMode((prev) => ({
                                      ...prev,
                                      [proposal.id]: 'preview',
                                    }))
                                  }
                                  className={clsx(
                                    'inline-flex h-6 cursor-pointer items-center gap-1 rounded px-2 text-[11.5px] font-medium transition-colors',
                                    viewMode === 'preview'
                                      ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                      : 'text-muted-foreground hover:text-foreground'
                                  )}
                                >
                                  <Eye className="size-3" strokeWidth={1.75} />
                                  <span>排版预览</span>
                                </button>
                              </div>
                              {viewMode === 'diff' && (hasHunks || isFullDiff) && (
                                <button
                                  type="button"
                                  onClick={() =>
                                    setExpandedFullDiff((prev) => ({
                                      ...prev,
                                      [proposal.id]: !prev[proposal.id],
                                    }))
                                  }
                                  className="inline-flex h-6 cursor-pointer items-center rounded px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                                >
                                  {isFullDiff ? '折叠未改段落' : '展开上下文'}
                                </button>
                              )}
                            </>
                          )}
                        </div>
                        <span className="inline-flex items-center gap-1.5 font-mono text-[11px] tabular-nums">
                          <span className="text-red-600/85 dark:text-red-400/85">-{removedLines} 行</span>
                          {isDeleteCleanup ? (
                            <span className="text-red-600/85 dark:text-red-400/85">· 整篇移除</span>
                          ) : (
                            <>
                              <span className="text-zinc-300 dark:text-zinc-600">/</span>
                              <span className="text-emerald-700/90 dark:text-emerald-400/90">+{addedLines} 行</span>
                            </>
                          )}
                        </span>
                      </div>

                      {isDeleteCleanup ? (
                        <div className="max-h-96 overflow-y-auto font-mono text-xs/5">
                          <div className="bg-red-500/10 px-3.5 py-2.5 text-red-900 dark:bg-red-500/15 dark:text-red-300">
                            {proposal.beforeText.trim() ? (
                              proposal.beforeText.split('\n').map((line, idx) => (
                                <div key={idx} className="whitespace-pre-wrap break-words">
                                  - {line}
                                </div>
                              ))
                            ) : (
                              <div className="italic">将整篇移除该过期笔记并清理本地检索索引</div>
                            )}
                          </div>
                        </div>
                      ) : viewMode === 'preview' ? (
                        <div className="max-h-[440px] overflow-y-auto px-4 py-3.5">
                          <MarkdownViewer content={stripFrontmatterIfSkill(proposal)} />
                        </div>
                      ) : !diff.hasChanges ? (
                        <div className="px-4 py-6 text-center text-xs text-muted-foreground">
                          内容无逐行差异，可切换「排版预览」核对全文。
                        </div>
                      ) : (
                        <div className="max-h-96 overflow-y-auto font-mono text-xs leading-5">
                          {diff.lines.map((line, idx) => {
                            if (line.kind === 'hunk') {
                              return (
                                <div
                                  key={idx}
                                  className="border-y border-border/60 bg-muted/70 px-3.5 py-1 text-center text-[11px] text-muted-foreground select-none"
                                >
                                  {line.text}
                                </div>
                              )
                            }
                            return (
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
                          })}
                        </div>
                      )}
                    </div>
                  </div>

                  {/* 操作栏 */}
                  <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-zinc-200/55 dark:border-zinc-800/55 pt-3.5">
                    <div className="text-xs text-zinc-500 dark:text-zinc-400">
                      {isUndone
                        ? `已于 ${proposal.undoneAt || proposal.createdAt} 撤回此项变更并恢复上一版本。`
                        : isApproved
                          ? `${proposal.autoApplied ? '自主生效' : '已采纳'}于 ${
                              proposal.appliedAt || proposal.createdAt
                            }${isDeleteCleanup ? ' · 已留存恢复快照' : ''}`
                          : isDeleteCleanup
                            ? '确认移除后将先备份版本快照，再删除本地笔记文件与检索索引。'
                            : '采纳后立即改写本地 Markdown 文件并保存版本快照。'}
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      {showSkillEscalation && onSynthesizeSkill && (
                        <Button
                          variant="outline"
                          disabled={synthesizingSkillKey !== null || aiBusy}
                          title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
                          onClick={() =>
                            void onSynthesizeSkill({
                              key: proposal.id,
                              project: proposal.project,
                              focusHint: `将《${proposal.title}》的流程规范提炼为可执行工作流 Skill：${proposal.triggerHint || proposal.sourceContext}`,
                            })
                          }
                        >
                          {isSynthesizingSkill || aiBusy ? (
                            <Loader2 data-slot="icon" className="animate-spin" strokeWidth={1.75} />
                          ) : (
                            <Sparkles data-slot="icon" strokeWidth={1.75} />
                          )}
                          <span>
                            {isSynthesizingSkill
                              ? '提炼 Skill 中…'
                              : aiBusy
                                ? '后台运行中…'
                                : '提炼为工作流 Skill'}
                          </span>
                        </Button>
                      )}
                      {isUndone ? (
                        <Badge tone="zinc">已撤回</Badge>
                      ) : isApproved ? (
                        <>
                          {!isDeleteCleanup &&
                            proposal.targetType !== 'skill' &&
                            Boolean(proposal.targetNoteId) && (
                              <Button
                                variant="outline"
                                disabled={pushed}
                                onClick={() =>
                                  onPromoteToTeam(proposal.targetNoteId, proposal.title, proposal.project)
                                }
                              >
                                <Share2 data-slot="icon" strokeWidth={1.75} />
                                <span>{pushed ? '已分享到项目共享' : '分享到项目共享'}</span>
                              </Button>
                            )}
                          {onUndoProposal && (
                            <Button
                              variant="outline"
                              disabled={undoingProposalId !== null}
                              onClick={() => void onUndoProposal(proposal.id)}
                            >
                              {isUndoing ? (
                                <Loader2 data-slot="icon" className="animate-spin" strokeWidth={1.85} />
                              ) : (
                                <RotateCcw data-slot="icon" strokeWidth={1.85} />
                              )}
                              <span>{isUndoing ? '撤回中…' : '撤回变更'}</span>
                            </Button>
                          )}
                        </>
                      ) : (
                        <>
                          <Button
                            variant="ghost"
                            disabled={isBusy}
                            onClick={() => setDismissTarget(proposal)}
                          >
                            忽略
                          </Button>
                          <Button
                            variant="default"
                            disabled={isBusy}
                            onClick={() => onApprove(proposal.id)}
                          >
                            {isDeleteCleanup ? '确认移除笔记' : '采纳'}
                          </Button>
                        </>
                      )}
                    </div>
                  </div>
                </section>
              )
            })
          )}
        </div>
      )}

      {filter !== 'runs' && (
        <>
          <Separator soft />

          {/* 底部紧凑整理习惯卡片 */}
          <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="space-y-0.5">
          <div className="flex items-center gap-2">
            <Subheading>整理习惯</Subheading>
            <Badge tone="zinc" className="tabular-nums">
              {habits.length} 条
            </Badge>
          </div>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
            提炼线索和生成建议时，AI 总编会自动遵循你在这里维护的写作与沉淀偏好。
          </p>
        </div>

        <form onSubmit={(e) => void handleAddHabitSubmit(e)} className="mt-3.5 flex gap-2">
          <Input
            value={newHabit}
            onChange={(e) => setNewHabit(e.target.value)}
            placeholder="新增一条整理习惯，例如：命令行参数必须带默认值说明"
            className="flex-1"
            disabled={addingHabit}
          />
          <Button type="submit" variant="outline" disabled={!newHabit.trim() || addingHabit}>
            <Plus data-slot="icon" strokeWidth={1.85} />
            <span>添加</span>
          </Button>
        </form>

        {habits.length === 0 ? (
          <div className="mt-3.5 rounded-lg border border-dashed border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/60 dark:bg-zinc-800/60 px-4 py-5 text-center text-xs text-zinc-500 dark:text-zinc-400">
            暂无整理习惯，可在上方直接添加你的写作风格或沉淀偏好。
          </div>
        ) : (
          <ul className="mt-3.5 divide-y divide-zinc-200/55 dark:divide-zinc-800/55 rounded-lg bg-zinc-900/[0.028] dark:bg-white/[0.04]">
            {habits.map((habit) => {
              const isEditing = editingHabitId === habit.id
              return (
                <li
                  key={habit.id}
                  className="flex items-center justify-between gap-3 px-3.5 py-2 text-[13px] leading-5"
                >
                  {isEditing ? (
                    <div className="flex flex-1 flex-wrap items-center gap-2">
                      <Input
                        autoFocus
                        aria-label="编辑整理习惯"
                        value={editingHabitText}
                        disabled={editingHabitSaving}
                        onChange={(e) => setEditingHabitText(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.nativeEvent.isComposing) return
                          if (e.key === 'Enter') {
                            e.preventDefault()
                            void handleSaveHabitEdit(habit.id)
                          } else if (e.key === 'Escape') {
                            e.preventDefault()
                            cancelEditHabit()
                          }
                        }}
                        className="min-w-0 flex-1"
                      />
                      <div className="flex shrink-0 items-center gap-1.5">
                        <Button
                          variant="default"
                          size="sm"
                          disabled={!editingHabitText.trim() || editingHabitSaving}
                          onClick={() => void handleSaveHabitEdit(habit.id)}
                        >
                          {editingHabitSaving ? '保存中…' : '保存'}
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={editingHabitSaving}
                          onClick={cancelEditHabit}
                        >
                          取消
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <>
                      <div className="min-w-0">
                        <span className="font-medium text-zinc-800 dark:text-zinc-200">{habit.ruleText}</span>
                        <span className="ml-2 text-xs text-zinc-400 dark:text-zinc-500">· {habit.sourceReason}</span>
                      </div>
                      <div className="flex shrink-0 items-center gap-0.5">
                        <button
                          type="button"
                          onClick={() => startEditHabit(habit)}
                          className="relative inline-flex size-7 shrink-0 items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 after:absolute after:inset-[-4px] hover:bg-accent hover:text-zinc-700 dark:hover:text-zinc-300"
                          title="编辑习惯"
                          aria-label="编辑习惯"
                        >
                          <Pencil className="size-3.5" strokeWidth={1.75} />
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleDeleteHabitClick(habit.id)}
                          className="relative inline-flex size-7 shrink-0 items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 after:absolute after:inset-[-4px] hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400"
                          title="删除习惯"
                          aria-label="删除习惯"
                        >
                          <Trash2 className="size-3.5" strokeWidth={1.75} />
                        </button>
                      </div>
                    </>
                  )}
                </li>
              )
            })}
          </ul>
        )}
      </section>
        </>
      )}

      {/* 忽略轻确认弹窗 */}
      <Dialog
        open={Boolean(dismissTarget)}
        onClose={() => {
          if (!dismissSubmitting) setDismissTarget(null)
        }}
        size="sm"
      >
        <DialogTitle>忽略这条改动建议？</DialogTitle>
        <DialogDescription>
          仅丢弃本条建议，不会写入整理习惯，也不会修改任何本地笔记。
        </DialogDescription>
        {dismissTarget && (
          <DialogBody>
            <div className="rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50 dark:bg-zinc-800 px-3 py-2.5 text-xs">
              <div className="font-medium text-zinc-900 dark:text-zinc-100">{dismissTarget.title}</div>
              <div className="mt-1 truncate font-mono text-[11px] text-zinc-500 dark:text-zinc-400">
                {dismissTarget.targetFilePath}
              </div>
            </div>
          </DialogBody>
        )}
        <DialogActions>
          <Button
            variant="ghost"
            disabled={dismissSubmitting}
            onClick={() => setDismissTarget(null)}
          >
            取消
          </Button>
          <Button
            variant="destructive"
            disabled={dismissSubmitting}
            onClick={() => void handleConfirmDismiss()}
          >
            {dismissSubmitting ? '忽略中…' : '确认忽略'}
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
