import { useMemo, useState } from 'react'
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  FolderGit2,
  Loader2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Settings2,
  Share2,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react'
import { Badge } from './catalyst/badge'
import { Button } from './catalyst/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './catalyst/dialog'
import { Divider } from './catalyst/divider'
import { Field, Label } from './catalyst/fieldset'
import { Heading, Subheading } from './catalyst/heading'
import { Input } from './catalyst/input'
import type {
  Clue,
  ClueSignalKind,
  ClueSource,
  CurateResult,
  CuratorEngineInfo,
  Habit,
  Proposal,
  ScanSessionsResult,
  SelfCheckResult,
} from '../types'

type PendingTab = 'pending' | 'approved' | 'all' | 'clues'
type ClueSubFilter = 'pending' | 'processed'

interface PendingViewProps {
  proposals: Proposal[]
  clues: Clue[]
  curatorEngines: CuratorEngineInfo[]
  habits: Habit[]
  checkResults: Record<string, SelfCheckResult>
  pushedNoteIds: Record<string, boolean>
  busyId: string | null
  clearingApproved: boolean
  scanningSessions: boolean
  curatingTarget: string | null
  dismissingClueId: string | null
  clearingProcessedClues: boolean
  onRunSelfCheck: (proposalId: string) => void
  onApprove: (proposalId: string) => void
  onReject: (proposalId: string, reason: string) => Promise<void>
  onDismiss: (proposalId: string) => Promise<void>
  onClearApproved: () => Promise<void>
  onScanSessions: () => Promise<ScanSessionsResult | null>
  onCurateClues: (clueIds?: string[], engine?: string) => Promise<CurateResult | null>
  onDismissClue: (clueId: string) => Promise<void>
  onClearProcessedClues: () => Promise<void>
  onPromoteToTeam: (noteId: string, title: string) => void
  onAddHabit: (ruleText: string) => Promise<void>
  onUpdateHabit: (id: number, ruleText: string) => Promise<void>
  onDeleteHabit: (id: number) => Promise<void>
  onOpenProjectMapping?: () => void
  onOpenCuratorEngines?: () => void
}

const QUICK_REASONS = ['太啰嗦', '缺源码出处', 'PC 与移动混在一起']

function kindBadgeColor(kind: string): 'amber' | 'green' | 'zinc' | 'sky' {
  if (kind === '修正') return 'amber'
  if (kind === '新增') return 'green'
  if (kind === '转脚本') return 'sky'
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
    case 'cursor':
      return 'Cursor'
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
  habits,
  checkResults,
  pushedNoteIds,
  busyId,
  clearingApproved,
  scanningSessions,
  curatingTarget,
  dismissingClueId,
  clearingProcessedClues,
  onRunSelfCheck,
  onApprove,
  onReject,
  onDismiss,
  onClearApproved,
  onScanSessions,
  onCurateClues,
  onDismissClue,
  onClearProcessedClues,
  onPromoteToTeam,
  onAddHabit,
  onUpdateHabit,
  onDeleteHabit,
  onOpenProjectMapping,
  onOpenCuratorEngines,
}: PendingViewProps) {
  const [filter, setFilter] = useState<PendingTab>('pending')
  const [clueSubFilter, setClueSubFilter] = useState<ClueSubFilter>('pending')
  const [selectedEngine, setSelectedEngine] = useState<string>('')
  const [expandedSnippets, setExpandedSnippets] = useState<Record<string, boolean>>({})
  const [rejectTarget, setRejectTarget] = useState<Proposal | null>(null)
  const [rejectReason, setRejectReason] = useState('')
  const [rejectSubmitting, setRejectSubmitting] = useState(false)
  const [dismissTarget, setDismissTarget] = useState<Proposal | null>(null)
  const [dismissSubmitting, setDismissSubmitting] = useState(false)

  const [newHabit, setNewHabit] = useState('')
  const [addingHabit, setAddingHabit] = useState(false)
  const [editingHabitId, setEditingHabitId] = useState<number | null>(null)
  const [editingHabitText, setEditingHabitText] = useState('')
  const [editingHabitSaving, setEditingHabitSaving] = useState(false)

  const pendingCount = proposals.filter((p) => p.status === 'pending').length
  const approvedCount = proposals.filter((p) => p.status === 'approved').length

  const pendingClues = useMemo(() => clues.filter((c) => c.status === 'pending'), [clues])
  const processedClues = useMemo(() => clues.filter((c) => c.status !== 'pending'), [clues])
  const pendingClueCount = pendingClues.length
  const processedClueCount = processedClues.length

  const availableEngines = useMemo(
    () => curatorEngines.filter((engine) => engine.available),
    [curatorEngines]
  )

  const preferredEngine = useMemo(
    () => availableEngines.find((engine) => engine.preferred) ?? availableEngines[0] ?? null,
    [availableEngines]
  )

  const effectiveEngine = useMemo(() => {
    if (selectedEngine && availableEngines.some((engine) => engine.id === selectedEngine)) {
      return selectedEngine
    }
    return preferredEngine?.id ?? ''
  }, [selectedEngine, availableEngines, preferredEngine])

  const activeEngineInfo = useMemo(
    () => availableEngines.find((engine) => engine.id === effectiveEngine) ?? null,
    [availableEngines, effectiveEngine]
  )

  const isAnyCurating = curatingTarget !== null
  const isCuratingAll = curatingTarget === '__all__'
  const canCurate = availableEngines.length > 0 && pendingClueCount > 0 && !isAnyCurating && !scanningSessions

  const visibleClues = clueSubFilter === 'pending' ? pendingClues : processedClues

  const filteredProposals = proposals.filter((proposal) => {
    if (filter === 'pending') return proposal.status === 'pending'
    if (filter === 'approved') return proposal.status === 'approved'
    return true
  })

  const toggleSnippet = (clueId: string) => {
    setExpandedSnippets((prev) => ({ ...prev, [clueId]: !prev[clueId] }))
  }

  const handleCurateAction = async (clueIds?: string[]) => {
    if (availableEngines.length === 0) return
    const res = await onCurateClues(clueIds, effectiveEngine || undefined)
    if (res && res.createdProposalCount > 0) {
      setFilter('pending')
    }
  }

  const handleConfirmReject = async () => {
    if (!rejectTarget || !rejectReason.trim()) return
    setRejectSubmitting(true)
    try {
      await onReject(rejectTarget.id, rejectReason.trim())
      setRejectTarget(null)
      setRejectReason('')
    } catch {
      // 错误已通过外层 Toast 提示，保留弹窗内容供用户调整
    } finally {
      setRejectSubmitting(false)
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
                color={pendingClueCount > 0 ? 'amber' : 'zinc'}
                className="tabular-nums"
              >
                {pendingClueCount > 0 ? `${pendingClueCount} 条待提炼` : '线索池已清空'}
              </Badge>
            ) : (
              <Badge
                color={
                  pendingCount > 0
                    ? 'amber'
                    : proposals.length > 0
                      ? 'green'
                      : 'zinc'
                }
                className="tabular-nums"
              >
                {pendingCount > 0
                  ? `${pendingCount} 条待确认`
                  : proposals.length > 0
                    ? '已全部处理'
                    : pendingClueCount > 0
                      ? `${pendingClueCount} 条线索待提炼`
                      : '暂无待处理'}
              </Badge>
            )}
          </div>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500">
            {filter === 'clues'
              ? '自动捕获的排障与纠偏线索，经总编核实真实源码后提炼为局部改动提案。'
              : '日常排障后沉淀的笔记改动建议，确认后写入本地文件并更新搜索索引。'}
          </p>
        </div>

        {/* 状态筛选与已采纳清理操作栏 */}
        <div className="flex flex-wrap items-center gap-2">
          <div
            role="tablist"
            aria-label="待处理队列状态筛选"
            className="inline-flex items-center rounded-lg bg-zinc-900/[0.045] p-0.5"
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
                      ? 'inline-flex items-center justify-center gap-1.5 rounded-md bg-white px-2.5 py-1.5 text-xs leading-none font-medium tabular-nums text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                      : 'inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs leading-none font-medium tabular-nums text-zinc-500 transition-colors duration-150 hover:text-zinc-800'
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
              plain
              disabled={clearingApproved}
              onClick={() => void handleClearApprovedClick()}
            >
              <Trash2 data-slot="icon" strokeWidth={1.75} />
              <span>{clearingApproved ? '清理中…' : '清理已采纳'}</span>
            </Button>
          )}
        </div>
      </header>

      {filter === 'clues' ? (
        <div className="space-y-3.5">
          {/* 线索池顶部紧凑操作栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-zinc-200/65 bg-white px-3.5 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
            <div className="flex flex-wrap items-center gap-2">
              <div
                role="tablist"
                aria-label="线索处理状态"
                className="inline-flex h-8 items-center rounded-lg bg-zinc-900/[0.04] p-0.5"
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
                          ? 'inline-flex h-7 items-center justify-center gap-1.5 rounded-md bg-white px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                          : 'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 transition-colors duration-150 hover:text-zinc-800'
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
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-800 disabled:opacity-45"
                >
                  <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                  <span>{clearingProcessedClues ? '清理中…' : '清理已处理'}</span>
                </button>
              )}

              {onOpenProjectMapping && (
                <button
                  type="button"
                  onClick={onOpenProjectMapping}
                  title="配置项目划分与目录映射"
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-900"
                >
                  <FolderGit2 className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
                  <span>项目映射</span>
                </button>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={scanningSessions || isAnyCurating}
                onClick={() => void onScanSessions()}
                className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-3 text-xs leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 hover:bg-zinc-50/90 hover:text-zinc-900 disabled:opacity-45"
              >
                <RefreshCw
                  className={`size-3.5 shrink-0 text-zinc-500 ${scanningSessions ? 'animate-spin' : ''}`}
                  strokeWidth={1.75}
                />
                <span>{scanningSessions ? '扫描中…' : '扫描已启用源'}</span>
              </button>

              {availableEngines.length > 0 ? (
                <div className="inline-flex items-center gap-1">
                  <div className="relative inline-flex h-8 items-center">
                    <select
                      aria-label="选择总编提炼引擎"
                      value={effectiveEngine}
                      disabled={isAnyCurating}
                      title={
                        activeEngineInfo
                          ? `${activeEngineInfo.label} (${activeEngineInfo.protocol.toUpperCase()}) · ${activeEngineInfo.note}`
                          : '选择总编提炼引擎'
                      }
                      onChange={(e) => setSelectedEngine(e.target.value)}
                      className="h-8 appearance-none rounded-lg border border-zinc-200/80 bg-zinc-50/75 pr-7 pl-2.5 text-xs leading-none font-medium text-zinc-700 transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 hover:bg-white focus:border-zinc-400 focus:bg-white focus:outline-none disabled:opacity-45"
                    >
                      {availableEngines.map((engine) => (
                        <option key={engine.id} value={engine.id}>
                          {formatEngineLabel(engine.label)}
                        </option>
                      ))}
                    </select>
                    <ChevronDown
                      className="pointer-events-none absolute top-1/2 right-2 size-3.5 -translate-y-1/2 text-zinc-400"
                      strokeWidth={1.75}
                    />
                  </div>
                  {onOpenCuratorEngines && (
                    <button
                      type="button"
                      onClick={onOpenCuratorEngines}
                      title="配置 ACP / CLI 提炼引擎与预设"
                      aria-label="配置提炼引擎"
                      className="inline-flex size-8 items-center justify-center rounded-lg text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-800"
                    >
                      <Settings2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                    </button>
                  )}
                </div>
              ) : onOpenCuratorEngines ? (
                <button
                  type="button"
                  onClick={onOpenCuratorEngines}
                  className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-900/[0.045] px-2.5 text-xs leading-none font-medium text-zinc-600 transition-colors hover:bg-zinc-900/[0.08] hover:text-zinc-900"
                >
                  <Settings2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                  <span>配置 ACP / CLI 引擎</span>
                </button>
              ) : (
                <span className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-900/[0.035] px-2.5 text-xs leading-none text-zinc-500">
                  未检测到本机引擎，可在「采集与接入」中配置 ACP
                </span>
              )}

              <button
                type="button"
                disabled={!canCurate}
                onClick={() => void handleCurateAction()}
                className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {isCuratingAll ? (
                  <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                ) : (
                  <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                )}
                <span>{isCuratingAll ? '总编核实提炼中…' : '一键提炼提案'}</span>
              </button>
            </div>
          </div>

          {/* 线索列表 */}
          {visibleClues.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 bg-white/75 px-6 py-10 text-center">
              {clueSubFilter === 'pending' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700">当前没有待提炼的线索</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    点击「扫描已启用源」或前往左侧「采集与接入」管理本机会话与跨工具长期记忆源，也可由 AI 通过 MCP 主动上报线索。
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      disabled={scanningSessions || isAnyCurating}
                      onClick={() => void onScanSessions()}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-3 text-xs leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 hover:bg-zinc-50 hover:text-zinc-900 disabled:opacity-45"
                    >
                      <RefreshCw
                        className={`size-3.5 shrink-0 text-zinc-500 ${scanningSessions ? 'animate-spin' : ''}`}
                        strokeWidth={1.75}
                      />
                      <span>{scanningSessions ? '扫描中…' : '扫描已启用源'}</span>
                    </button>
                    {processedClueCount > 0 && (
                      <button
                        type="button"
                        onClick={() => setClueSubFilter('processed')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-800"
                      >
                        查看已处理 ({processedClueCount})
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700">暂无已处理线索</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    提炼转为提案或忽略的线索会归档在这里，可随时清理。
                  </p>
                  {pendingClueCount > 0 && (
                    <div className="mt-4">
                      <button
                        type="button"
                        onClick={() => setClueSubFilter('pending')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 transition-[background-color,border-color] duration-150 hover:border-zinc-300/80 hover:bg-zinc-50"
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
                    className="rounded-xl border border-zinc-200/65 bg-white px-5 py-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                  >
                    {/* 顶栏：左侧徽标组 + 右侧时间与轻量 Ghost 操作 */}
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.06] px-1.5 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-700">
                          {clueSourceLabel(clue.source)}
                        </span>
                        <Badge color={clueSignalBadgeColor(clue.signalKind)}>
                          {clue.signalKind}
                        </Badge>
                        <span className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.035] px-1.5 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-500">
                          {clue.project}
                        </span>
                      </div>

                      <div className="flex items-center gap-1">
                        <span className="mr-1.5 text-[11.5px] leading-none tabular-nums text-zinc-400">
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
                              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              {isThisCurating ? (
                                <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                              ) : (
                                <Sparkles className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
                              )}
                              <span>{isThisCurating ? '提炼中…' : '提炼此条'}</span>
                            </button>

                            <button
                              type="button"
                              disabled={isAnyCurating || isThisDismissing}
                              onClick={() => void onDismissClue(clue.id)}
                              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 transition-[background-color,color] duration-150 hover:bg-red-50 hover:text-red-600 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              <X className="size-3.5 shrink-0" strokeWidth={1.75} />
                              <span>{isThisDismissing ? '忽略中…' : '忽略'}</span>
                            </button>
                          </>
                        ) : clue.status === 'curated' ? (
                          <Badge color="green">已转为提案</Badge>
                        ) : (
                          <Badge color="zinc">已忽略</Badge>
                        )}
                      </div>
                    </div>

                    {/* 主体：14px 标题 + 13px 摘要 */}
                    <h3 className="mt-2.5 text-[14px] leading-snug font-semibold text-zinc-900">
                      {clue.title}
                    </h3>
                    <p className="mt-1 text-[13px] leading-5 text-pretty text-zinc-600">
                      {clue.summary}
                    </p>

                    {/* 证据锚点行 */}
                    {clue.anchors.length > 0 && (
                      <div className="mt-3 flex flex-wrap items-center gap-1.5">
                        {clue.anchors.map((anchor, idx) => (
                          <span
                            key={`${clue.id}-anchor-${idx}`}
                            title={anchor}
                            className="inline-flex max-w-full items-center justify-center rounded-md bg-zinc-900/[0.04] px-2 py-1 font-mono text-[11.5px] leading-none text-zinc-600"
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
                          className="-ml-1.5 inline-flex items-center justify-center gap-1.5 rounded-md px-1.5 py-1 text-xs leading-none font-medium text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-700"
                        >
                          <ChevronDown
                            className={`size-3.5 shrink-0 transition-transform duration-150 ${expanded ? 'rotate-180' : ''}`}
                            strokeWidth={1.75}
                          />
                          <span>{expanded ? '收起现场片段' : '展开现场片段'}</span>
                        </button>

                        {expanded && (
                          <div className="mt-2 max-h-52 overflow-y-auto rounded-lg bg-zinc-900/[0.03] px-3.5 py-2.5 font-mono text-[11.5px] leading-5 text-zinc-600">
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
          {proposals.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 bg-white/75 px-6 py-11 text-center">
              {pendingClueCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700">当前没有待确认提案</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    线索池中有 <span className="font-medium tabular-nums text-zinc-700">{pendingClueCount}</span> 条新采集的踩坑线索待提炼，核实源码后即可生成精准改动提案。
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 hover:bg-zinc-50 hover:text-zinc-900"
                    >
                      <span>查看线索池 ({pendingClueCount})</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {isCuratingAll ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>{isCuratingAll ? '总编核实提炼中…' : '一键提炼提案'}</span>
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700">暂无待处理改动</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    前往左侧「采集与接入」扫描本机会话/记忆或复制 MCP 接入配置，日常排障沉淀的笔记改动建议会出现在这里等待你的确认。
                  </p>
                </>
              )}
            </div>
          ) : filteredProposals.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-300/80 bg-white/75 px-6 py-10 text-center">
              {filter === 'pending' && pendingClueCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700">当前没有待确认提案</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    线索池中有 <span className="font-medium tabular-nums text-zinc-700">{pendingClueCount}</span> 条新采集的踩坑线索待提炼
                    {approvedCount > 0 ? `，另有 ${approvedCount} 条已采纳记录可查看或分享给团队。` : '。'}
                  </p>
                  <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={() => setFilter('clues')}
                      className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-3 text-xs leading-none font-medium tabular-nums text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/80 hover:bg-zinc-50 hover:text-zinc-900"
                    >
                      <span>查看线索池 ({pendingClueCount})</span>
                    </button>
                    {availableEngines.length > 0 && (
                      <button
                        type="button"
                        disabled={!canCurate}
                        onClick={() => void handleCurateAction()}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        {isCuratingAll ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                        ) : (
                          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>{isCuratingAll ? '总编核实提炼中…' : '一键提炼提案'}</span>
                      </button>
                    )}
                    {approvedCount > 0 && (
                      <button
                        type="button"
                        onClick={() => setFilter('approved')}
                        className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium tabular-nums text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-800"
                      >
                        查看已采纳 ({approvedCount})
                      </button>
                    )}
                  </div>
                </>
              ) : filter === 'pending' && approvedCount > 0 ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700">当前没有待确认建议</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    所有建议均已处理完成，当前还有{' '}
                    <span className="tabular-nums">{approvedCount}</span> 条已采纳记录可查看或分享给团队。
                  </p>
                  <div className="mt-4">
                    <Button outline onClick={() => setFilter('approved')}>
                      <span className="tabular-nums">查看已采纳 ({approvedCount})</span>
                    </Button>
                  </div>
                </>
              ) : filter === 'approved' ? (
                <>
                  <div className="text-sm font-semibold text-zinc-700">暂无已采纳记录</div>
                  <p className="mt-1.5 text-[13px] leading-5 text-pretty text-zinc-500">
                    采纳待确认建议后，会在这里保留落盘记录并支持分享给团队。
                  </p>
                  {pendingCount > 0 && (
                    <div className="mt-4">
                      <Button outline onClick={() => setFilter('pending')}>
                        <span className="tabular-nums">查看待确认 ({pendingCount})</span>
                      </Button>
                    </div>
                  )}
                </>
              ) : (
                <>
                  <div className="text-sm font-semibold text-zinc-700">当前筛选下暂无记录</div>
                  <div className="mt-4">
                    <Button outline onClick={() => setFilter('all')}>
                      查看全部
                    </Button>
                  </div>
                </>
              )}
            </div>
          ) : (
            filteredProposals.map((proposal) => {
              const check = checkResults[proposal.id]
              const isBusy = busyId === proposal.id
              const isApproved = proposal.status === 'approved'
              const blockedByCheck = Boolean(check && !check.allPassed)
              const pushed = Boolean(pushedNoteIds[proposal.targetNoteId])
              const removedLines = countTextLines(proposal.beforeText)
              const addedLines = countTextLines(proposal.afterText)

              return (
                <section
                  key={proposal.id}
                  className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                >
                  {/* 标题与元信息 */}
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="space-y-1.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge color={kindBadgeColor(proposal.kind)}>{proposal.kind}</Badge>
                        <Badge color="zinc">{proposal.project}</Badge>
                        {proposal.revisionCount > 0 && (
                          <Badge color="indigo" className="tabular-nums">
                            已按习惯重写 {proposal.revisionCount} 次
                          </Badge>
                        )}
                        {isApproved && <Badge color="green">已采纳落盘</Badge>}
                      </div>
                      <Subheading className="text-[15px]/6 text-zinc-900">
                        {proposal.title}
                      </Subheading>
                      {proposal.triggerHint?.trim() && (
                        <p className="text-xs leading-5 text-pretty text-zinc-500">
                          <span className="text-zinc-400">适用场景：</span>
                          {proposal.triggerHint.trim()}
                        </p>
                      )}
                    </div>
                    <span
                      className="max-w-full truncate rounded-md bg-zinc-900/[0.035] px-2 py-1 font-mono text-[11.5px] leading-none text-zinc-500"
                      title={proposal.targetFilePath}
                    >
                      {proposal.targetFilePath}
                    </span>
                  </div>

                  <div className="mt-3.5 space-y-3">
                    {/* 1. 来源现场 — 浅底色差替代套框 */}
                    <div className="rounded-lg bg-zinc-900/[0.028] px-3.5 py-2.5">
                      <div className="text-[11px] font-medium text-zinc-400">来源现场</div>
                      <p className="mt-1 text-[13px] leading-5 text-pretty text-zinc-700">
                        {proposal.sourceContext}
                      </p>
                    </div>

                    {/* 2. 改动对比 — 轻描边 + 柔润色块 */}
                    <div className="overflow-hidden rounded-lg border border-zinc-200/60 bg-white">
                      <div className="flex items-center justify-between gap-3 border-b border-zinc-200/50 bg-zinc-50/75 px-3.5 py-1.5 text-xs">
                        <span className="text-[11.5px] font-medium text-zinc-500">改动对比</span>
                        <span className="inline-flex items-center gap-1.5 font-mono text-[11px] tabular-nums">
                          <span className="text-red-600/85">-{removedLines} 行</span>
                          <span className="text-zinc-300">/</span>
                          <span className="text-emerald-700/90">+{addedLines} 行</span>
                        </span>
                      </div>
                      <div className="max-h-96 divide-y divide-zinc-200/50 overflow-y-auto font-mono text-xs/5">
                        {proposal.beforeText.trim() ? (
                          <div className="bg-red-50/50 px-3.5 py-2 text-red-900/90">
                            {proposal.beforeText.split('\n').map((line, idx) => (
                              <div key={idx} className="whitespace-pre-wrap break-words">
                                - {line}
                              </div>
                            ))}
                          </div>
                        ) : (
                          <div className="bg-zinc-50/50 px-3.5 py-2 text-zinc-500 italic">
                            （新建个人笔记，无旧内容替换）
                          </div>
                        )}
                        <div className="bg-emerald-50/50 px-3.5 py-2 text-emerald-950/90">
                          {proposal.afterText.trim() ? (
                            proposal.afterText.split('\n').map((line, idx) => (
                              <div key={idx} className="whitespace-pre-wrap break-words">
                                + {line}
                              </div>
                            ))
                          ) : (
                            <div className="italic text-emerald-800">+ （直接删除该条失效说明）</div>
                          )}
                        </div>
                      </div>
                    </div>

                    {/* 3. 自检 — 浅底色差替代套框 */}
                    <div className="rounded-lg bg-zinc-900/[0.028] px-3.5 py-2.5">
                      <div className="flex flex-wrap items-center justify-between gap-3">
                        <div className="flex items-center gap-2.5">
                          <span className="text-xs font-medium text-zinc-700">自检</span>
                          {check ? (
                            <Badge color={check.allPassed ? 'green' : 'red'}>
                              {check.allPassed ? `${check.items.length} 项全部通过` : '发现风险项，已拦截'}
                            </Badge>
                          ) : (
                            <span className="text-xs text-zinc-500">采纳前可核对分端隔离、原文锚点与篇幅</span>
                          )}
                        </div>

                        <Button
                          outline
                          disabled={isBusy}
                          onClick={() => onRunSelfCheck(proposal.id)}
                        >
                          <Play data-slot="icon" strokeWidth={1.75} />
                          <span>运行自检</span>
                        </Button>
                      </div>

                      {check && (
                        <div className="mt-2.5 grid gap-2 sm:grid-cols-2">
                          {check.items.map((item) => (
                            <div
                              key={item.key}
                              className="flex items-start gap-2 rounded-lg bg-white px-3 py-2 text-xs shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                            >
                              {item.passed ? (
                                <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-600" strokeWidth={1.9} />
                              ) : (
                                <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-red-500" strokeWidth={1.9} />
                              )}
                              <div className="min-w-0">
                                <div className="font-medium text-zinc-800">{item.label}</div>
                                <div className={item.passed ? 'text-zinc-500' : 'text-red-700'}>
                                  {item.detail}
                                </div>
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>

                  {/* 操作栏 */}
                  <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-zinc-200/55 pt-3.5">
                    <div className="text-xs text-zinc-500">
                      {blockedByCheck
                        ? '自检未通过，请打回修改或调整内容后重新运行自检。'
                        : proposal.rejectReason
                          ? `上次打回原因：${proposal.rejectReason}`
                          : '采纳后立即改写本地 Markdown 文件并保存版本快照。'}
                    </div>

                    <div className="flex items-center gap-2">
                      {isApproved ? (
                        <Button
                          outline
                          disabled={pushed}
                          onClick={() => onPromoteToTeam(proposal.targetNoteId, proposal.title)}
                        >
                          <Share2 data-slot="icon" strokeWidth={1.75} />
                          <span>{pushed ? '已分享给团队' : '分享给团队'}</span>
                        </Button>
                      ) : (
                        <>
                          <Button
                            plain
                            disabled={isBusy}
                            onClick={() => setDismissTarget(proposal)}
                          >
                            忽略
                          </Button>
                          <Button
                            outline
                            disabled={isBusy}
                            onClick={() => {
                              setRejectTarget(proposal)
                              setRejectReason('')
                            }}
                          >
                            打回
                          </Button>
                          <Button
                            color="dark/zinc"
                            disabled={isBusy || blockedByCheck}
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

      <Divider soft />

      {/* 底部紧凑整理习惯卡片 */}
      <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="space-y-0.5">
          <div className="flex items-center gap-2">
            <Subheading>整理习惯</Subheading>
            <Badge color="zinc" className="tabular-nums">
              {habits.length} 条
            </Badge>
          </div>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500">
            打回建议时会自动记住你的偏好，后续改动直接按习惯输出。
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
          <Button type="submit" outline disabled={!newHabit.trim() || addingHabit}>
            <Plus data-slot="icon" strokeWidth={1.85} />
            <span>添加</span>
          </Button>
        </form>

        {habits.length === 0 ? (
          <div className="mt-3.5 rounded-lg border border-dashed border-zinc-200/80 bg-zinc-50/60 px-4 py-5 text-center text-xs text-zinc-500">
            暂无整理习惯，可上方手动添加，或在打回 AI 建议时自动沉淀偏好。
          </div>
        ) : (
          <ul className="mt-3.5 divide-y divide-zinc-200/55 rounded-lg bg-zinc-900/[0.028]">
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
                          color="dark/zinc"
                          disabled={!editingHabitText.trim() || editingHabitSaving}
                          onClick={() => void handleSaveHabitEdit(habit.id)}
                        >
                          {editingHabitSaving ? '保存中…' : '保存'}
                        </Button>
                        <Button
                          plain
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
                        <span className="font-medium text-zinc-800">{habit.ruleText}</span>
                        <span className="ml-2 text-xs text-zinc-400">（{habit.sourceReason}）</span>
                      </div>
                      <div className="flex shrink-0 items-center gap-0.5">
                        <button
                          type="button"
                          onClick={() => startEditHabit(habit)}
                          className="relative inline-flex size-7 shrink-0 items-center justify-center rounded-md text-zinc-400 transition-[background-color,color] duration-150 after:absolute after:inset-[-4px] hover:bg-zinc-900/[0.05] hover:text-zinc-700"
                          title="编辑习惯"
                          aria-label="编辑习惯"
                        >
                          <Pencil className="size-3.5" strokeWidth={1.75} />
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleDeleteHabitClick(habit.id)}
                          className="relative inline-flex size-7 shrink-0 items-center justify-center rounded-md text-zinc-400 transition-[background-color,color] duration-150 after:absolute after:inset-[-4px] hover:bg-red-50 hover:text-red-600"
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
            <div className="rounded-lg border border-zinc-200/80 bg-zinc-50 px-3 py-2.5 text-xs">
              <div className="font-medium text-zinc-900">{dismissTarget.title}</div>
              <div className="mt-1 truncate font-mono text-[11px] text-zinc-500">
                {dismissTarget.targetFilePath}
              </div>
            </div>
          </DialogBody>
        )}
        <DialogActions>
          <Button
            plain
            disabled={dismissSubmitting}
            onClick={() => setDismissTarget(null)}
          >
            取消
          </Button>
          <Button
            color="red"
            disabled={dismissSubmitting}
            onClick={() => void handleConfirmDismiss()}
          >
            {dismissSubmitting ? '忽略中…' : '确认忽略'}
          </Button>
        </DialogActions>
      </Dialog>

      {/* 打回弹窗 */}
      <Dialog
        open={Boolean(rejectTarget)}
        onClose={() => {
          if (!rejectSubmitting) setRejectTarget(null)
        }}
        size="md"
      >
        <DialogTitle>打回并按习惯重写</DialogTitle>
        <DialogDescription>
          选择或输入打回原因后，会记住这条整理习惯，并立刻重写一版更符合要求的内容。
        </DialogDescription>
        <DialogBody className="space-y-4">
          <div className="flex flex-wrap gap-2">
            {QUICK_REASONS.map((reason) => (
              <Button
                key={reason}
                {...(rejectReason === reason ? { color: 'dark/zinc' as const } : { outline: true as const })}
                onClick={() => setRejectReason(reason)}
              >
                {reason}
              </Button>
            ))}
          </div>
          <Field>
            <Label>具体原因</Label>
            <Input
              value={rejectReason}
              onChange={(e) => setRejectReason(e.target.value)}
              placeholder="输入其他要求，例如：加上日志文件目录"
            />
          </Field>
        </DialogBody>
        <DialogActions>
          <Button
            plain
            disabled={rejectSubmitting}
            onClick={() => setRejectTarget(null)}
          >
            取消
          </Button>
          <Button
            color="dark/zinc"
            disabled={!rejectReason.trim() || rejectSubmitting}
            onClick={() => void handleConfirmReject()}
          >
            {rejectSubmitting ? '重写中…' : '确认打回'}
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
