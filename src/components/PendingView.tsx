import { useMemo, useState } from 'react'
import {
  ChevronDown,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Settings2,
  Share2,
  Sparkles,
  Trash2,
  X,
  Zap,
} from 'lucide-react'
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

type PendingTab = 'pending' | 'approved' | 'all' | 'clues'
type ClueSubFilter = 'pending' | 'processed'

interface PendingViewProps {
  proposals: Proposal[]
  clues: Clue[]
  curatorEngines: CuratorEngineInfo[]
  automationSettings?: AutomationSettings | null
  habits: Habit[]
  pushedNoteIds: Record<string, boolean>
  busyId: string | null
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
      return 'Cursor / 仓库规则'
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

function formatEngineLabel(label: string): string {
  return label.replace(/\s*\([^)]*\)\s*$/, '').trim() || label
}

function countTextLines(text: string): number {
  if (!text.trim()) return 0
  return text.split('\n').length
}

export function PendingView({
  proposals,
  clues,
  curatorEngines,
  automationSettings,
  habits,
  pushedNoteIds,
  busyId,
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
  onAddHabit,
  onUpdateHabit,
  onDeleteHabit,
  onOpenCuratorEngines,
}: PendingViewProps) {
  const [filter, setFilter] = useState<PendingTab>('pending')
  const [clueSubFilter, setClueSubFilter] = useState<ClueSubFilter>('pending')
  const [projectFilter, setProjectFilter] = useState<string>('')
  const [expandedSnippets, setExpandedSnippets] = useState<Record<string, boolean>>({})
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
        label: stat.pending > 0 ? `${name} (${stat.pending})` : name,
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
  const approvedCount = scopedProposals.filter((p) => p.status === 'approved').length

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

  const preferredEngine = useMemo(
    () => availableEngines.find((engine) => engine.preferred) ?? availableEngines[0] ?? null,
    [availableEngines]
  )

  const qualitySlotSummary = useMemo(() => {
    const qId = automationSettings?.qualityEngineId?.trim() || ''
    const eng = (qId ? availableEngines.find((e) => e.id === qId) : null) ?? preferredEngine
    if (!eng) return '未配置'
    const m = automationSettings?.qualityModel?.trim() || eng.model
    const shortModel = m ? m.split('/').pop() : ''
    return shortModel ? `${formatEngineLabel(eng.label)} · ${shortModel}` : formatEngineLabel(eng.label)
  }, [automationSettings?.qualityEngineId, automationSettings?.qualityModel, availableEngines, preferredEngine])

  const fastSlotSummary = useMemo(() => {
    const fId = automationSettings?.fastEngineId?.trim() || ''
    const qId = automationSettings?.qualityEngineId?.trim() || ''
    const eng =
      (fId ? availableEngines.find((e) => e.id === fId) : null) ??
      (qId ? availableEngines.find((e) => e.id === qId) : null) ??
      preferredEngine
    if (!eng) return '未配置'
    const m =
      automationSettings?.fastModel?.trim() ||
      (!fId ? automationSettings?.qualityModel?.trim() : '') ||
      eng.model
    const shortModel = m ? m.split('/').pop() : ''
    return shortModel ? `${formatEngineLabel(eng.label)} · ${shortModel}` : formatEngineLabel(eng.label)
  }, [
    automationSettings?.fastEngineId,
    automationSettings?.fastModel,
    automationSettings?.qualityEngineId,
    automationSettings?.qualityModel,
    availableEngines,
    preferredEngine,
  ])

  const isAnyCurating = curatingTarget !== null
  const isCuratingBatch =
    curatingTarget === '__all__' ||
    (curatingTarget !== null && pendingClues.length > 0 && curatingTarget === pendingClues[0]?.id)
  const canCurate =
    availableEngines.length > 0 && pendingClueCount > 0 && !isAnyCurating && !triagingClues && !scanningSessions
  const canTriage =
    availableEngines.length > 0 &&
    untriagedClueCount > 0 &&
    !isAnyCurating &&
    !triagingClues &&
    !scanningSessions &&
    Boolean(onTriageClues)

  const visibleClues = clueSubFilter === 'pending' ? pendingClues : processedClues

  const filteredProposals = scopedProposals.filter((proposal) => {
    if (filter === 'pending') return proposal.status === 'pending'
    if (filter === 'approved') return proposal.status === 'approved'
    return true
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
          <div className="flex flex-wrap items-center gap-2.5">
            <Heading>待处理</Heading>
            {filter === 'clues' ? (
              <Badge
                tone={pendingClueCount > 0 ? 'amber' : 'zinc'}
                className="tabular-nums"
              >
                {pendingClueCount > 0 ? `${pendingClueCount} 条待提炼` : '线索池已清空'}
              </Badge>
            ) : (
              <Badge
                tone={
                  pendingCount > 0
                    ? 'amber'
                    : scopedProposals.length > 0
                      ? 'green'
                      : 'zinc'
                }
                className="tabular-nums"
              >
                {pendingCount > 0
                  ? `${pendingCount} 条待确认`
                  : scopedProposals.length > 0
                    ? '已全部处理'
                    : pendingClueCount > 0
                      ? `${pendingClueCount} 条线索待提炼`
                      : '暂无待处理'}
              </Badge>
            )}
          </div>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
            {filter === 'clues'
              ? '自动捕获的排障与纠偏线索，经总编核实真实源码后提炼为局部改动提案。'
              : '日常排障后沉淀的笔记改动建议，确认后写入本地文件并更新搜索索引。'}
          </p>
        </div>

        {/* 项目筛选、状态筛选与已采纳清理操作栏 */}
        <div className="flex flex-wrap items-center gap-2">
          {projectOptions.length > 0 && (
            <UiSelect
              ariaLabel="按项目筛选待处理内容"
              size="sm"
              value={effectiveProjectFilter}
              onValueChange={(val) => setProjectFilter(val)}
              className="h-8 min-w-[128px] bg-white dark:bg-zinc-900"
              options={[
                { value: '', label: '全部项目' },
                ...projectOptions,
              ]}
            />
          )}

          <div
            role="tablist"
            aria-label="待处理队列状态筛选"
            className="inline-flex items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
          >
            {(
              [
                { key: 'pending', label: `待确认 (${pendingCount})` },
                { key: 'approved', label: `已采纳 (${approvedCount})` },
                { key: 'all', label: '全部' },
                { key: 'clues', label: `线索池 (${pendingClueCount})` },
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
                      ? 'inline-flex items-center justify-center gap-1.5 rounded-md bg-white dark:bg-zinc-900 px-2.5 py-1.5 text-xs leading-none font-medium tabular-nums text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                      : 'inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:text-zinc-800 dark:hover:text-zinc-200'
                  }
                >
                  <span>{item.label}</span>
                  {item.key === 'clues' && pendingClueCount > 0 && !active && (
                    <span className="size-1.5 shrink-0 rounded-full bg-amber-500/80" aria-hidden="true" />
                  )}
                </button>
              )
            })}
          </div>

          {filter !== 'clues' && approvedCount > 0 && (
            <Button
              variant="ghost"
              size="sm"
              disabled={clearingApproved}
              onClick={() => void handleClearApprovedClick()}
            >
              <Trash2 data-slot="icon" strokeWidth={1.75} />
              <span>{clearingApproved ? '清理中…' : '清理已采纳'}</span>
            </Button>
          )}
        </div>
      </header>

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

      {filter === 'clues' ? (
        <div className="space-y-3.5">
          {/* 线索池顶部紧凑操作栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 px-3.5 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
            <div className="flex flex-wrap items-center gap-2">
              <div
                role="tablist"
                aria-label="线索处理状态"
                className="inline-flex h-8 items-center rounded-lg bg-zinc-900/[0.04] dark:bg-white/[0.04] p-0.5"
              >
                {(
                  [
                    { key: 'pending', label: `待提炼 (${pendingClueCount})` },
                    { key: 'processed', label: `已处理 (${processedClueCount})` },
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
                          ? 'inline-flex h-7 items-center justify-center gap-1.5 rounded-md bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                          : 'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:text-zinc-800 dark:hover:text-zinc-200'
                      }
                    >
                      {item.label}
                    </button>
                  )
                })}
              </div>

              {clueSubFilter === 'processed' && processedClueCount > 0 && (
                <button
                  type="button"
                  disabled={clearingProcessedClues}
                  onClick={() => void onClearProcessedClues()}
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200 disabled:opacity-45"
                >
                  <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                  <span>{clearingProcessedClues ? '清理中…' : '清理已处理'}</span>
                </button>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={scanningSessions || isAnyCurating}
                onClick={() => void onScanSessions()}
                className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50/90 dark:hover:bg-zinc-800/90 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
              >
                <RefreshCw
                  className={`size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400 ${scanningSessions ? 'animate-spin' : ''}`}
                  strokeWidth={1.75}
                />
                <span>{scanningSessions ? '扫描中…' : '扫描已启用源'}</span>
              </button>

              {availableEngines.length > 0 && onOpenCuratorEngines ? (
                <button
                  type="button"
                  onClick={onOpenCuratorEngines}
                  title={`点击调整双模型配置（快模型：${fastSlotSummary} · 高质量模型：${qualitySlotSummary}）`}
                  className="inline-flex h-8 max-w-[260px] items-center gap-1.5 rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/75 dark:bg-zinc-800/60 px-2.5 text-[11.5px] leading-none text-zinc-600 dark:text-zinc-300 transition-colors hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100"
                >
                  <Settings2 className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
                  <span className="truncate font-mono">
                    快:{fastSlotSummary} · 主:{qualitySlotSummary}
                  </span>
                </button>
              ) : onOpenCuratorEngines ? (
                <button
                  type="button"
                  onClick={onOpenCuratorEngines}
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-colors hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100"
                >
                  <Settings2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                  <span>配置模型连接</span>
                </button>
              ) : (
                <span className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-900/[0.035] dark:bg-white/[0.04] px-2.5 text-xs leading-none text-zinc-500 dark:text-zinc-400">
                  未检测到可用模型连接
                </span>
              )}

              {onTriageClues && (
                <button
                  type="button"
                  disabled={!canTriage}
                  onClick={() => void onTriageClues(effectiveProjectFilter || undefined)}
                  title="使用快模型每批初筛最多 25 条未筛选线索，静音归档过程态噪音并按价值分级"
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50/90 dark:hover:bg-zinc-800/90 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  {triagingClues ? (
                    <Loader2 className="size-3.5 shrink-0 animate-spin text-emerald-500" strokeWidth={1.85} />
                  ) : (
                    <Zap className="size-3.5 shrink-0 text-emerald-500" strokeWidth={1.85} />
                  )}
                  <span>
                    {triagingClues
                      ? '快模型初筛中…'
                      : untriagedClueCount > 0
                        ? `快模型初筛 (${untriagedClueCount})`
                        : '已全部初筛'}
                  </span>
                </button>
              )}

              <button
                type="button"
                disabled={!canCurate}
                onClick={() => void handleCurateAction()}
                className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {isCuratingBatch ? (
                  <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                ) : (
                  <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                )}
                <span>
                  {isCuratingBatch
                    ? '总编核实提炼中…'
                    : effectiveProjectFilter
                      ? '提炼当前项目'
                      : '一键提炼提案'}
                </span>
              </button>
            </div>
          </div>

          {/* 线索列表 */}
          {visibleClues.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 dark:border-zinc-700/80 bg-white/75 dark:bg-zinc-900/75 px-6 py-10 text-center">
              {clueSubFilter === 'pending' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前没有待提炼的线索</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    点击「扫描已启用源」或前往左侧「工具接入」管理本机 Harness 与采集源，也可由 AI 通过 MCP 主动上报线索。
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
                        查看已处理 ({processedClueCount})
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
                        查看待提炼 ({pendingClueCount})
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
                                isThisDismissing ||
                                scanningSessions
                              }
                              title={
                                availableEngines.length === 0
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
                              <span>{isThisCurating ? '提炼中…' : '提炼此条'}</span>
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
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前没有待确认提案</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    线索池中有 <span className="font-medium tabular-nums text-zinc-700 dark:text-zinc-300">{pendingClueCount}</span> 条新采集的踩坑线索待提炼，核实源码后即可生成精准改动提案。
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100"
                    >
                      <span>查看线索池 ({pendingClueCount})</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {isCuratingBatch ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>
                          {isCuratingBatch
                            ? '总编核实提炼中…'
                            : effectiveProjectFilter
                              ? '提炼当前项目'
                              : '一键提炼提案'}
                        </span>
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">
                    {effectiveProjectFilter ? `「${effectiveProjectFilter}」暂无待处理改动` : '暂无待处理改动'}
                  </div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    {effectiveProjectFilter
                      ? '可切换其他项目或查看全部项目记录。'
                      : '前往左侧「工具接入」开启本机 Harness 采集或知识库 MCP，日常排障沉淀的笔记改动建议会出现在这里等待你的确认。'}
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
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前没有待确认提案</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    线索池中有 <span className="font-medium tabular-nums text-zinc-700 dark:text-zinc-300">{pendingClueCount}</span> 条新采集的踩坑线索待提炼
                    {approvedCount > 0 ? `，另有 ${approvedCount} 条已采纳记录可查看或分享到项目共享。` : '。'}
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 dark:hover:border-zinc-700/80 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100"
                    >
                      <span>查看线索池 ({pendingClueCount})</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {isCuratingBatch ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>
                          {isCuratingBatch
                            ? '总编核实提炼中…'
                            : effectiveProjectFilter
                              ? '提炼当前项目'
                              : '一键提炼提案'}
                        </span>
                      </button>
                    )}
                    {approvedCount > 0 && (
                      <button
                        type="button"
                        onClick={() => setFilter('approved')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                      >
                        查看已采纳 ({approvedCount})
                      </button>
                    )}
                  </div>
                </>
              ) : filter === 'pending' && approvedCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前没有待确认建议</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    所有建议均已处理完成，当前还有{' '}
                    <span className="tabular-nums">{approvedCount}</span> 条已采纳记录可查看或分享到项目共享。
                  </p>
                  <div className="mt-4">
                    <Button variant="outline" onClick={() => setFilter('approved')}>
                      <span className="tabular-nums">查看已采纳 ({approvedCount})</span>
                    </Button>
                  </div>
                </>
              ) : filter === 'approved' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">暂无已采纳记录</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    采纳待确认建议后，会在这里保留落盘记录并支持分享到项目共享。
                  </p>
                  {pendingCount > 0 && (
                    <div className="mt-4">
                      <Button variant="outline" onClick={() => setFilter('pending')}>
                        <span className="tabular-nums">查看待确认 ({pendingCount})</span>
                      </Button>
                    </div>
                  )}
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700 dark:text-zinc-300">当前筛选下暂无记录</div>
                  <div className="mt-4">
                    <Button variant="outline" onClick={() => setFilter('all')}>
                      查看全部
                    </Button>
                  </div>
                </>
              )}
            </div>
          ) : (
            filteredProposals.map((proposal) => {
              const isBusy = busyId === proposal.id
              const isApproved = proposal.status === 'approved'
              const pushed = Boolean(pushedNoteIds[proposal.targetNoteId])
              const removedLines = countTextLines(proposal.beforeText)
              const addedLines = countTextLines(proposal.afterText)

              return (
                <section
                  key={proposal.id}
                  className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                >
                  {/* 标题与元信息 */}
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="space-y-1.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge tone={kindBadgeColor(proposal.kind)}>{proposal.kind}</Badge>
                        {proposal.targetType === 'skill' && (
                          <Badge tone="sky">
                            工作流 Skill{proposal.targetSkillSlug ? ` · ${proposal.targetSkillSlug}` : ''}
                          </Badge>
                        )}
                        <Badge tone="zinc">{proposal.project}</Badge>
                        {isApproved && <Badge tone="green">已采纳落盘</Badge>}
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
                    {/* 1. 来源现场 — 浅底色差替代套框 */}
                    <div className="rounded-lg bg-zinc-900/[0.028] dark:bg-white/[0.04] px-3.5 py-2.5">
                      <div className="text-[11px] font-medium text-zinc-400 dark:text-zinc-500">来源现场</div>
                      <p className="mt-1 text-[13px] leading-5 text-pretty text-zinc-700 dark:text-zinc-300">
                        {proposal.sourceContext}
                      </p>
                    </div>

                    {/* 2. 改动对比 — 轻描边 + 柔润色块 */}
                    <div className="overflow-hidden rounded-lg border border-zinc-200/60 dark:border-zinc-800/60 bg-white dark:bg-zinc-900">
                      <div className="flex items-center justify-between gap-3 border-b border-zinc-200/50 dark:border-zinc-800/50 bg-zinc-50/75 dark:bg-zinc-800/75 px-3.5 py-1.5 text-xs">
                        <span className="text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400">改动对比</span>
                        <span className="inline-flex items-center gap-1.5 font-mono text-[11px] tabular-nums">
                          <span className="text-red-600/85 dark:text-red-400/85">-{removedLines} 行</span>
                          <span className="text-zinc-300 dark:text-zinc-600">/</span>
                          <span className="text-emerald-700/90 dark:text-emerald-400/90">+{addedLines} 行</span>
                        </span>
                      </div>
                      <div className="max-h-96 divide-y divide-zinc-200/50 dark:divide-zinc-800/50 overflow-y-auto font-mono text-xs/5">
                        {proposal.beforeText.trim() ? (
                          <div className="bg-red-500/10 px-3.5 py-2 text-red-900 dark:bg-red-500/15 dark:text-red-300">
                            {proposal.beforeText.split('\n').map((line, idx) => (
                              <div key={idx} className="whitespace-pre-wrap break-words">
                                - {line}
                              </div>
                            ))}
                          </div>
                        ) : (
                          <div className="bg-muted px-3.5 py-2 text-muted-foreground italic">
                            （新建个人笔记，无旧内容替换）
                          </div>
                        )}
                        <div className="bg-emerald-500/10 px-3.5 py-2 text-emerald-900 dark:bg-emerald-500/15 dark:text-emerald-300">
                          {proposal.afterText.trim() ? (
                            proposal.afterText.split('\n').map((line, idx) => (
                              <div key={idx} className="whitespace-pre-wrap break-words">
                                + {line}
                              </div>
                            ))
                          ) : (
                            <div className="italic text-emerald-800 dark:text-emerald-400">+ （直接删除该条失效说明）</div>
                          )}
                        </div>
                      </div>
                    </div>
                  </div>

                  {/* 操作栏 */}
                  <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-zinc-200/55 dark:border-zinc-800/55 pt-3.5">
                    <div className="text-xs text-zinc-500 dark:text-zinc-400">
                      采纳后立即改写本地 Markdown 文件并保存版本快照。
                    </div>

                    <div className="flex items-center gap-2">
                      {isApproved ? (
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
                            采纳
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
                        <span className="ml-2 text-xs text-zinc-400 dark:text-zinc-500">（{habit.sourceReason}）</span>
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
