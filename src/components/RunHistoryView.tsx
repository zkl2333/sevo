import { useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  Activity,
  AlertCircle,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Cpu,
  Filter,
  History,
  Layers,
  Loader2,
  Play,
  Radar,
  Sparkles,
  Square,
  Zap,
} from 'lucide-react'
import type {
  AutomationRunLog,
  AutomationRuntimeState,
  AutomationSettings,
} from '../types'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import { Heading } from './ui/heading'

export interface RunHistoryViewProps {
  runtime: AutomationRuntimeState | null
  settings: AutomationSettings | null
  embedded?: boolean
  aiBusy?: boolean
  aiBusyLabel?: string
  canStop?: boolean
  canRunNow: boolean
  initialSelectedRunId?: string | null
  onInitialSelectedConsumed?: () => void
  onRunNow: () => void
  onStop: () => void
  onOpenPending: () => void
  onOpenModels: () => void
}

type RunFilter = 'all' | 'ok' | 'error' | 'auto' | 'manual'

export function cleanRunErrorText(raw: string): { clean: string; hasRawHtml: boolean; hint?: string } {
  const trimmed = (raw || '').trim()
  if (!trimmed) return { clean: '', hasRawHtml: false }

  const hasRawHtml = /<\s*(html|head|body|title|!doctype)\b/i.test(trimmed)
  let clean = trimmed

  if (hasRawHtml) {
    const titleMatch = trimmed.match(/<title[^>]*>([\s\S]*?)<\/title>/i)
    const prefix = trimmed.slice(0, trimmed.search(/<\s*(html|!doctype|head)\b/i)).trim()
    const titleText = titleMatch?.[1]?.replace(/\s+/g, ' ').trim()
    if (titleText) {
      clean = prefix
        ? `${prefix.replace(/[:：\s]+$/, '')}：网关返回 ${titleText}`
        : `上游网关返回 ${titleText}`
    } else {
      const stripped = trimmed.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim()
      clean = stripped.length > 180 ? `${stripped.slice(0, 180)}…` : stripped
    }
  }

  // 去重类似 "HTTP 504 Gateway Timeout: 网关返回 504 Gateway Time-out" 的重复状态码后缀
  clean = clean
    .replace(
      /(HTTP\s+(\d{3})\s+[^:：\n]+)[:：]\s*网关返回(?:错误页[（(])?\s*\2\b[^)）\n]*[)）]?/i,
      '$1'
    )
    .replace(/OpenAI 兼容 API 返回 HTTP 504[^\n]*/i, '上游模型网关超时 · HTTP 504')
    .replace(/Anthropic API 返回 HTTP 504[^\n]*/i, '上游模型网关超时 · HTTP 504')
    .replace(/OpenAI 兼容 API 返回 HTTP 502[^\n]*/i, '上游模型网关异常 · HTTP 502')
    .replace(/OpenAI 兼容 API 返回 HTTP 503[^\n]*/i, '上游模型服务暂不可用 · HTTP 503')

  let hint: string | undefined
  if (/504|gateway\s*time-?out|timed?\s*out|超时/i.test(trimmed)) {
    hint = '上游模型网关响应超时，通常是中转站瞬时拥堵或单批请求较重。可稍后重试，或在「模型连接」中调低快模型思考级别。'
  } else if (/502|503|bad\s*gateway|service\s*unavailable/i.test(trimmed)) {
    hint = '上游模型服务暂时不可用，稍等片刻后重试即可恢复。'
  } else if (/429|rate\s*limit|too\s*many\s*requests/i.test(trimmed)) {
    hint = '触发了接口速率限制，建议调大巡检周期或减少单轮快筛批次数。'
  } else if (/401|403|unauthorized|invalid.*key|api\s*key/i.test(trimmed)) {
    hint = '模型 API Key 鉴权未通过，请前往「模型与引擎」核对密钥与接口地址。'
  }

  return { clean, hasRawHtml, hint }
}

export function triggerDisplay(trigger: string): {
  label: string
  tone: 'zinc' | 'sky' | 'emerald' | 'amber' | 'violet'
  isManual: boolean
} {
  if (trigger === 'manual') return { label: '手动整轮', tone: 'violet', isManual: true }
  if (trigger === 'manual_triage') return { label: '手动初筛', tone: 'emerald', isManual: true }
  if (trigger === 'manual_curate') return { label: '手动提炼', tone: 'amber', isManual: true }
  if (trigger === 'scan_event') return { label: '新线索触发', tone: 'sky', isManual: false }
  return { label: '定时巡检', tone: 'zinc', isManual: false }
}

function parseTimestamp(str: string): number | null {
  if (!str) return null
  const normalized = str.trim().replace(' ', 'T')
  const ms = Date.parse(normalized)
  return Number.isNaN(ms) ? null : ms
}

export function formatRunDuration(startedAt: string, finishedAt: string): string {
  const start = parseTimestamp(startedAt)
  const end = parseTimestamp(finishedAt)
  if (start === null || end === null || end < start) return '--'
  const secs = Math.round((end - start) / 1000)
  if (secs < 1) return '< 1 秒'
  if (secs < 60) return `${secs} 秒`
  const mins = Math.floor(secs / 60)
  const rem = secs % 60
  return rem > 0 ? `${mins} 分 ${rem} 秒` : `${mins} 分钟`
}

function runVolume(log: AutomationRunLog): number {
  return (
    log.scannedAdded +
    log.triagedKept +
    log.triagedDismissed +
    (log.proposalsCreated + (log.autoAppliedCount ?? 0)) * 3
  )
}

export function RunHistoryView({
  runtime,
  settings,
  embedded = false,
  aiBusy = false,
  aiBusyLabel = '',
  canStop = true,
  canRunNow,
  initialSelectedRunId,
  onInitialSelectedConsumed,
  onRunNow,
  onStop,
  onOpenPending,
  onOpenModels,
}: RunHistoryViewProps) {
  const runs = runtime?.recentRuns ?? []
  const running = Boolean(runtime?.running || aiBusy)
  const liveDetail = runtime?.detail || aiBusyLabel || '正在执行流水线任务…'

  const [filter, setFilter] = useState<RunFilter>('all')
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [showRawError, setShowRawError] = useState(false)

  useEffect(() => {
    if (initialSelectedRunId) {
      setSelectedId(initialSelectedRunId)
      setFilter('all')
      setShowRawError(false)
      onInitialSelectedConsumed?.()
    }
  }, [initialSelectedRunId, onInitialSelectedConsumed])

  const filteredRuns = useMemo(() => {
    return runs.filter((item) => {
      if (filter === 'ok') return item.ok
      if (filter === 'error') return !item.ok
      if (filter === 'auto') return !triggerDisplay(item.trigger).isManual
      if (filter === 'manual') return triggerDisplay(item.trigger).isManual
      return true
    })
  }, [runs, filter])

  const selectedRun = useMemo(() => {
    if (filteredRuns.length === 0) return null
    if (selectedId) {
      const hit = filteredRuns.find((r) => r.id === selectedId)
      if (hit) return hit
    }
    return filteredRuns[0]
  }, [filteredRuns, selectedId])

  useEffect(() => {
    setShowRawError(false)
  }, [selectedRun?.id])

  const stats = useMemo(() => {
    let okCount = 0
    let scanned = 0
    let kept = 0
    let dismissed = 0
    let proposals = 0
    for (const r of runs) {
      if (r.ok) okCount += 1
      scanned += r.scannedAdded
      kept += r.triagedKept
      dismissed += r.triagedDismissed
      proposals += r.proposalsCreated
    }
    const successRate = runs.length > 0 ? Math.round((okCount / runs.length) * 100) : 0
    const totalTriaged = kept + dismissed
    const denoiseRate = totalTriaged > 0 ? Math.round((dismissed / totalTriaged) * 100) : 0
    return {
      total: runs.length,
      okCount,
      failCount: runs.length - okCount,
      successRate,
      scanned,
      kept,
      dismissed,
      proposals,
      denoiseRate,
    }
  }, [runs])

  // 最近 28 次运行的脉搏柱（从旧到新排列）
  const pulseRuns = useMemo(() => {
    const slice = runs.slice(0, 28).reverse()
    const maxVol = Math.max(1, ...slice.map((r) => runVolume(r)))
    return slice.map((r) => ({
      run: r,
      ratio: Math.max(0.22, Math.min(1, runVolume(r) / maxVol)),
    }))
  }, [runs])

  const selectedCleanSummary = selectedRun ? cleanRunErrorText(selectedRun.summary) : null
  const selectedCleanError = selectedRun?.error ? cleanRunErrorText(selectedRun.error) : null

  return (
    <div className="space-y-5">
      {/* 页头 */}
      {embedded ? (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            {running && (
              <Badge tone="sky">
                <Loader2 className="mr-1 inline size-3 animate-spin" strokeWidth={2} />
                后台运行中
              </Badge>
            )}
            {runtime?.nextRunAt && settings?.mode !== 'manual' && !running && (
              <span className="tabular-nums">下次检查 {runtime.nextRunAt}</span>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-2">
            {running ? (
              canStop ? (
                <Button variant="outline" size="sm" onClick={onStop}>
                  <Square className="size-3 fill-current" strokeWidth={2} />
                  <span>停止当前轮次</span>
                </Button>
              ) : (
                <Badge tone="sky">
                  <Loader2 className="mr-1 inline size-3 animate-spin" strokeWidth={2} />
                  任务执行中
                </Badge>
              )
            ) : (
              <Button
                variant="default"
                size="sm"
                disabled={!canRunNow}
                onClick={onRunNow}
                title="立即执行一轮采集、初筛与提炼"
              >
                <Play className="size-3 fill-current" strokeWidth={2} />
                <span>立即跑一轮</span>
              </Button>
            )}
          </div>
        </div>
      ) : (
        <header className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <Heading>运行记录</Heading>
              {running && (
                <Badge tone="sky">
                  <Loader2 className="mr-1 inline size-3 animate-spin" strokeWidth={2} />
                  后台运行中
                </Badge>
              )}
            </div>
            <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
              追踪每次自动采集、过滤杂音与整理入库的执行明细。
            </p>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            {runtime?.nextRunAt && settings?.mode !== 'manual' && !running && (
              <span className="hidden text-xs tabular-nums text-muted-foreground sm:inline">
                下次检查 {runtime.nextRunAt}
              </span>
            )}
            {running ? (
              canStop ? (
                <Button variant="outline" size="sm" onClick={onStop}>
                  <Square className="size-3 fill-current" strokeWidth={2} />
                  <span>停止当前轮次</span>
                </Button>
              ) : (
                <Badge tone="sky">
                  <Loader2 className="mr-1 inline size-3 animate-spin" strokeWidth={2} />
                  任务执行中
                </Badge>
              )
            ) : (
              <Button
                variant="default"
                size="sm"
                disabled={!canRunNow}
                onClick={onRunNow}
                title="立即执行一轮采集、初筛与提炼"
              >
                <Play className="size-3 fill-current" strokeWidth={2} />
                <span>立即跑一轮</span>
              </Button>
            )}
          </div>
        </header>
      )}

      {/* 顶部成就感累计战报卡（4 格） */}
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <div className="rounded-xl border border-border bg-card p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>累计执行</span>
            <Activity className="size-3.5 text-zinc-400" strokeWidth={1.8} />
          </div>
          <div className="mt-2 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-foreground">
              {stats.total}
            </span>
            <span className="text-xs text-muted-foreground">次</span>
            {stats.total > 0 && (
              <Badge tone={stats.successRate >= 80 ? 'emerald' : 'amber'} className="ml-auto">
                成功率 {stats.successRate}%
              </Badge>
            )}
          </div>
          <div className="mt-1.5 text-[11.5px] tabular-nums text-muted-foreground">
            成功 {stats.okCount} 次 · 异常 {stats.failCount} 次
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>已过滤噪音</span>
            <Zap className="size-3.5 text-emerald-500" strokeWidth={1.85} />
          </div>
          <div className="mt-2 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-emerald-600 dark:text-emerald-400">
              {stats.dismissed}
            </span>
            <span className="text-xs text-muted-foreground">条</span>
            {stats.denoiseRate > 0 && (
              <span className="ml-auto text-[11px] font-medium tabular-nums text-emerald-700/80 dark:text-emerald-400/80">
                降噪 {stats.denoiseRate}%
              </span>
            )}
          </div>
          <div className="mt-1.5 text-[11.5px] text-muted-foreground">
            快模型自动替你屏蔽过程噪音
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>精选高价值线索</span>
            <Radar className="size-3.5 text-sky-500" strokeWidth={1.85} />
          </div>
          <div className="mt-2 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-foreground">
              {stats.kept}
            </span>
            <span className="text-xs text-muted-foreground">条</span>
          </div>
          <div className="mt-1.5 text-[11.5px] tabular-nums text-muted-foreground">
            同期自动采集入库 {stats.scanned} 条
          </div>
        </div>

        <button
          type="button"
          onClick={onOpenPending}
          className="group rounded-xl border border-border bg-card p-3.5 text-left shadow-[0_1px_2px_rgba(15,23,42,0.025)] transition-colors hover:border-foreground/20 hover:bg-accent/40"
        >
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>沉淀知识提案</span>
            <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.85} />
          </div>
          <div className="mt-2 flex items-baseline gap-2">
            <span className="text-2xl font-semibold tracking-tight tabular-nums text-foreground">
              {stats.proposals}
            </span>
            <span className="text-xs text-muted-foreground">篇</span>
            <ArrowRight className="ml-auto size-3.5 text-muted-foreground/60 transition-transform group-hover:translate-x-0.5 group-hover:text-foreground" />
          </div>
          <div className="mt-1.5 text-[11.5px] text-muted-foreground">
            当前待审 {runtime?.pendingProposalCount ?? 0} 篇 · 点击前往审阅
          </div>
        </button>
      </div>

      {/* 近期脉搏条 + 筛选栏 */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <div className="flex flex-wrap items-center gap-1.5">
          <Filter className="mr-1 size-3.5 text-muted-foreground" strokeWidth={1.75} />
          {(
            [
              { id: 'all', label: `全部 (${runs.length})` },
              { id: 'ok', label: `成功 (${stats.okCount})` },
              { id: 'error', label: `异常 (${stats.failCount})` },
              { id: 'auto', label: '自动巡检' },
              { id: 'manual', label: '手动触发' },
            ] as { id: RunFilter; label: string }[]
          ).map((item) => (
            <button
              key={item.id}
              type="button"
              onClick={() => setFilter(item.id)}
              className={clsx(
                'inline-flex h-7 cursor-pointer items-center rounded-md px-2.5 text-xs font-medium transition-colors',
                filter === item.id
                  ? 'bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900'
                  : 'text-muted-foreground hover:bg-muted hover:text-foreground'
              )}
            >
              {item.label}
            </button>
          ))}
        </div>

        {pulseRuns.length > 1 && (
          <div className="flex items-end gap-1" title="最近运行状态脉搏（点击任意柱条定位该次运行）">
            <span className="mr-1.5 self-center text-[11px] text-muted-foreground">近期脉搏</span>
            {pulseRuns.map(({ run, ratio }) => {
              const active = selectedRun?.id === run.id
              return (
                <button
                  key={run.id}
                  type="button"
                  onClick={() => {
                    setFilter('all')
                    setSelectedId(run.id)
                  }}
                  title={`${run.finishedAt.slice(5, 16)} · ${run.ok ? '成功' : '异常'} · ${cleanRunErrorText(run.summary).clean}`}
                  className={clsx(
                    'w-2 cursor-pointer rounded-sm transition-all',
                    run.ok
                      ? active
                        ? 'bg-emerald-500 ring-2 ring-emerald-500/35'
                        : 'bg-emerald-500/55 hover:bg-emerald-500'
                      : active
                        ? 'bg-red-500 ring-2 ring-red-500/35'
                        : 'bg-red-500/60 hover:bg-red-500'
                  )}
                  style={{ height: `${Math.round(ratio * 22)}px` }}
                />
              )
            })}
          </div>
        )}
      </div>

      {/* 主体：左时间线 + 右详情战报 */}
      {filteredRuns.length === 0 ? (
        <div className="space-y-4">
          {running && (
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-sky-500/25 bg-sky-500/[0.08] px-4 py-3">
              <div className="flex min-w-0 flex-1 items-center gap-2.5">
                <Loader2
                  className="size-4 shrink-0 animate-spin text-sky-600 dark:text-sky-400"
                  strokeWidth={2}
                />
                <div className="min-w-0 space-y-0.5">
                  <div className="flex items-center gap-2">
                    <Badge tone="sky">正在执行</Badge>
                  </div>
                  <p className="truncate text-xs text-foreground">{liveDetail}</p>
                </div>
              </div>
              {canStop && (
                <Button variant="outline" size="xs" onClick={onStop}>
                  <Square className="size-3 fill-current" strokeWidth={2} />
                  <span>停止</span>
                </Button>
              )}
            </div>
          )}
          <div className="rounded-xl border border-dashed border-border bg-card/50 px-6 py-14 text-center">
            <History className="mx-auto size-7 text-muted-foreground/50" strokeWidth={1.6} />
            <div className="mt-3 text-[13.5px] font-medium text-foreground">
              {runs.length === 0 ? '还没有运行记录' : '当前筛选条件下暂无记录'}
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              {runs.length === 0
                ? '点击右上角「立即跑一轮」，或在总览开启半自动/全自动流水线后，每次执行战报都会清晰记录在这里。'
                : '切换筛选条件即可查看其他历史运行记录。'}
            </p>
          </div>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
          {/* 左栏：运行时间线列表 */}
          <div className="lg:col-span-5">
            <div className="overflow-hidden rounded-xl border border-border bg-card">
              <div className="flex items-center justify-between border-b border-border/70 bg-muted/35 px-3.5 py-2.5 text-xs">
                <span className="font-medium text-foreground">执行时间线</span>
                <span className="tabular-nums text-muted-foreground">
                  共 {filteredRuns.length} 条
                </span>
              </div>

              {running && (
                <div className="flex items-center justify-between gap-3 border-b border-sky-500/25 bg-sky-500/[0.08] px-4 py-3">
                  <div className="flex min-w-0 flex-1 items-start gap-2.5">
                    <Loader2
                      className="mt-0.5 size-4 shrink-0 animate-spin text-sky-600 dark:text-sky-400"
                      strokeWidth={2}
                    />
                    <div className="min-w-0 space-y-1">
                      <Badge tone="sky">正在执行</Badge>
                      <p className="line-clamp-2 text-xs leading-5 text-foreground">
                        {liveDetail}
                      </p>
                    </div>
                  </div>
                  {canStop && (
                    <Button variant="outline" size="xs" onClick={onStop}>
                      <Square className="size-3 fill-current" strokeWidth={2} />
                      <span>停止</span>
                    </Button>
                  )}
                </div>
              )}

              <ul className="max-h-[34rem] divide-y divide-border/60 overflow-y-auto">
                {filteredRuns.map((log) => {
                  const active = selectedRun?.id === log.id
                  const trig = triggerDisplay(log.trigger)
                  const summaryText = cleanRunErrorText(log.summary).clean
                  const duration = formatRunDuration(log.startedAt, log.finishedAt)
                  return (
                    <li key={log.id}>
                      <button
                        type="button"
                        onClick={() => setSelectedId(log.id)}
                        className={clsx(
                          'relative flex w-full cursor-pointer flex-col gap-1.5 px-3.5 py-3 text-left transition-colors',
                          active
                            ? 'bg-muted/75'
                            : 'hover:bg-muted/40'
                        )}
                      >
                        {active && (
                          <span
                            aria-hidden="true"
                            className="absolute inset-y-2 left-0 w-[3px] rounded-r-full bg-foreground"
                          />
                        )}

                        <div className="flex items-center justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-1.5">
                            {log.ok ? (
                              <CheckCircle2
                                className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                                strokeWidth={2}
                              />
                            ) : (
                              <AlertCircle
                                className="size-3.5 shrink-0 text-red-500"
                                strokeWidth={2}
                              />
                            )}
                            <Badge tone={trig.tone}>{trig.label}</Badge>
                            {duration !== '--' && (
                              <span className="text-[11px] tabular-nums text-muted-foreground">
                                {duration}
                              </span>
                            )}
                          </div>
                          <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                            {log.finishedAt.slice(5, 16)}
                          </span>
                        </div>

                        <p
                          className={clsx(
                            'line-clamp-2 text-xs leading-5',
                            log.ok ? 'text-foreground' : 'text-red-600 dark:text-red-400'
                          )}
                        >
                          {summaryText}
                        </p>

                        {(log.scannedAdded > 0 ||
                          log.triagedKept > 0 ||
                          log.triagedDismissed > 0 ||
                          (log.autoAppliedCount ?? 0) > 0 ||
                          log.proposalsCreated > 0) && (() => {
                          const appliedCount = log.autoAppliedCount ?? 0
                          const pendingCount = Math.max(
                            log.gateHeldCount ?? 0,
                            log.proposalsCreated - appliedCount
                          )
                          return (
                            <div className="flex flex-wrap items-center gap-1.5 pt-0.5 text-[10.5px] tabular-nums text-muted-foreground">
                              {log.scannedAdded > 0 && (
                                <span className="rounded bg-sky-500/10 px-1.5 py-0.5 text-sky-700 dark:text-sky-400">
                                  +{log.scannedAdded} 采集
                                </span>
                              )}
                              {log.triagedKept > 0 && (
                                <span className="rounded bg-emerald-500/10 px-1.5 py-0.5 text-emerald-700 dark:text-emerald-400">
                                  留 {log.triagedKept}
                                </span>
                              )}
                              {log.triagedDismissed > 0 && (
                                <span className="rounded bg-zinc-500/10 px-1.5 py-0.5 text-zinc-600 dark:text-zinc-400">
                                  归档 {log.triagedDismissed}
                                </span>
                              )}
                              {appliedCount > 0 && (
                                <span className="rounded bg-emerald-500/12 px-1.5 py-0.5 font-medium text-emerald-700 dark:text-emerald-400">
                                  +{appliedCount} 生效
                                </span>
                              )}
                              {pendingCount > 0 && (
                                <span className="rounded bg-amber-500/12 px-1.5 py-0.5 font-medium text-amber-700 dark:text-amber-400">
                                  +{pendingCount} 待确认
                                </span>
                              )}
                            </div>
                          )
                        })()}
                      </button>
                    </li>
                  )
                })}
              </ul>
            </div>
          </div>

          {/* 右栏：单次运行详情战报 */}
          <div className="lg:col-span-7">
            {selectedRun && (
              <div className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-5">
                {/* 详情头部 Hero */}
                <div className="flex flex-wrap items-start justify-between gap-3 border-b border-border/70 pb-4">
                  <div className="min-w-0 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-2">
                      {selectedRun.ok ? (
                        <span className="inline-flex items-center gap-1.5 rounded-full bg-emerald-500/10 px-2.5 py-1 text-xs font-medium text-emerald-700 dark:text-emerald-400">
                          <CheckCircle2 className="size-3.5" strokeWidth={2} />
                          <span>执行成功</span>
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1.5 rounded-full bg-red-500/10 px-2.5 py-1 text-xs font-medium text-red-600 dark:text-red-400">
                          <AlertCircle className="size-3.5" strokeWidth={2} />
                          <span>执行异常</span>
                        </span>
                      )}
                      <Badge tone={triggerDisplay(selectedRun.trigger).tone}>
                        {triggerDisplay(selectedRun.trigger).label}
                      </Badge>
                    </div>

                    <h3 className="text-[15px] leading-snug font-semibold text-foreground">
                      {selectedCleanSummary?.clean || selectedRun.summary}
                    </h3>

                    <div className="flex flex-wrap items-center gap-3 text-xs tabular-nums text-muted-foreground">
                      <span className="inline-flex items-center gap-1">
                        <Clock className="size-3.5" strokeWidth={1.75} />
                        <span>
                          {selectedRun.startedAt} → {selectedRun.finishedAt.slice(11)}
                        </span>
                      </span>
                      <span>
                        耗时 {formatRunDuration(selectedRun.startedAt, selectedRun.finishedAt)}
                      </span>
                    </div>
                  </div>
                </div>

                {/* 四阶段产出明细 */}
                <div className="space-y-2.5">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-medium text-foreground">本轮漏斗产出</span>
                    {selectedRun.triagedKept + selectedRun.triagedDismissed > 0 && (
                      <span className="tabular-nums text-muted-foreground">
                        本轮降噪率{' '}
                        {Math.round(
                          (selectedRun.triagedDismissed /
                            (selectedRun.triagedKept + selectedRun.triagedDismissed)) *
                            100
                        )}
                        %
                      </span>
                    )}
                  </div>

                  <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
                    <div className="rounded-lg border border-border/80 bg-muted/35 p-3">
                      <div className="text-[11px] text-muted-foreground">被动采集</div>
                      <div className="mt-1 text-lg font-semibold tabular-nums text-foreground">
                        {selectedRun.scannedAdded > 0 ? `+${selectedRun.scannedAdded}` : '0'}
                      </div>
                      <div className="mt-0.5 text-[11px] text-muted-foreground">新增原始线索</div>
                    </div>

                    <div className="rounded-lg border border-border/80 bg-muted/35 p-3">
                      <div className="text-[11px] text-muted-foreground">初筛留存</div>
                      <div className="mt-1 text-lg font-semibold tabular-nums text-emerald-600 dark:text-emerald-400">
                        {selectedRun.triagedKept}
                      </div>
                      <div className="mt-0.5 text-[11px] text-muted-foreground">高价值待提炼</div>
                    </div>

                    <div className="rounded-lg border border-border/80 bg-muted/35 p-3">
                      <div className="text-[11px] text-muted-foreground">噪音归档</div>
                      <div className="mt-1 text-lg font-semibold tabular-nums text-foreground">
                        {selectedRun.triagedDismissed}
                      </div>
                      <div className="mt-0.5 text-[11px] text-muted-foreground">自动过滤打扰</div>
                    </div>

                    <div className="rounded-lg border border-border/80 bg-muted/35 p-3">
                      <div className="text-[11px] text-muted-foreground">
                        {(selectedRun.autoAppliedCount ?? 0) > 0 ? '自主生效' : '产出提案'}
                      </div>
                      <div
                        className={clsx(
                          'mt-1 text-lg font-semibold tabular-nums',
                          (selectedRun.autoAppliedCount ?? 0) > 0
                            ? 'text-emerald-600 dark:text-emerald-400'
                            : selectedRun.proposalsCreated > 0
                              ? 'text-amber-600 dark:text-amber-400'
                              : 'text-foreground'
                        )}
                      >
                        {(selectedRun.autoAppliedCount ?? 0) > 0
                          ? `+${selectedRun.autoAppliedCount}`
                          : selectedRun.proposalsCreated > 0
                            ? `+${selectedRun.proposalsCreated}`
                            : '0'}
                      </div>
                      <div className="mt-0.5 text-[11px] text-muted-foreground">
                        {(selectedRun.autoAppliedCount ?? 0) > 0
                          ? (selectedRun.gateHeldCount ?? 0) > 0
                            ? `安全挂起 ${selectedRun.gateHeldCount} 条`
                            : '已自动落盘并留存快照'
                          : '等待审阅入库'}
                      </div>
                    </div>
                  </div>

                  {selectedRun.triagedKept + selectedRun.triagedDismissed > 0 && (
                    <div className="space-y-1.5 pt-1">
                      <div className="flex h-2 w-full overflow-hidden rounded-full bg-muted">
                        <div
                          className="h-full bg-emerald-500 transition-all"
                          style={{
                            width: `${
                              (selectedRun.triagedKept /
                                (selectedRun.triagedKept + selectedRun.triagedDismissed)) *
                              100
                            }%`,
                          }}
                        />
                        <div
                          className="h-full bg-zinc-400/50 dark:bg-zinc-600"
                          style={{
                            width: `${
                              (selectedRun.triagedDismissed /
                                (selectedRun.triagedKept + selectedRun.triagedDismissed)) *
                              100
                            }%`,
                          }}
                        />
                      </div>
                      <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                        <span className="inline-flex items-center gap-1.5">
                          <span className="size-2 rounded-full bg-emerald-500" />
                          保留高价值 {selectedRun.triagedKept} 条
                        </span>
                        <span className="inline-flex items-center gap-1.5">
                          <span className="size-2 rounded-full bg-zinc-400/60" />
                          归档噪音 {selectedRun.triagedDismissed} 条
                        </span>
                      </div>
                    </div>
                  )}
                </div>

                {/* 本轮执行模型信息 */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-medium text-foreground">调用模型</span>
                    <button
                      type="button"
                      onClick={onOpenModels}
                      className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] text-muted-foreground transition-colors hover:text-foreground"
                    >
                      <Cpu className="size-3" strokeWidth={1.75} />
                      <span>调整模型配置</span>
                    </button>
                  </div>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <div className="flex items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/25 px-3 py-2 text-xs">
                      <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-muted-foreground">
                        <Zap className="size-3.5 text-emerald-500" strokeWidth={1.9} />
                        <span>快模型</span>
                      </span>
                      <span
                        title={selectedRun.fastEngineUsed || '本轮未调用'}
                        className="min-w-0 truncate font-mono text-[11.5px] font-medium text-foreground"
                      >
                        {selectedRun.fastEngineUsed || '未调用'}
                      </span>
                    </div>
                    <div className="flex items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/25 px-3 py-2 text-xs">
                      <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-muted-foreground">
                        <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.9} />
                        <span>主力模型</span>
                      </span>
                      <span
                        title={selectedRun.qualityEngineUsed || '本轮未调用'}
                        className="min-w-0 truncate font-mono text-[11.5px] font-medium text-foreground"
                      >
                        {selectedRun.qualityEngineUsed || '未调用'}
                      </span>
                    </div>
                  </div>
                </div>

                {/* 异常诊断或成功快捷入口 */}
                {!selectedRun.ok && selectedCleanError && (
                  <div className="rounded-xl border border-red-200/80 dark:border-red-900/60 bg-red-50/55 dark:bg-red-950/25 p-3.5 space-y-2.5">
                    <div className="flex items-start gap-2">
                      <AlertCircle className="mt-0.5 size-4 shrink-0 text-red-500" strokeWidth={2} />
                      <p className="min-w-0 flex-1 text-xs leading-5 text-red-700/90 dark:text-red-300/90">
                        {selectedCleanError.hint || selectedCleanError.clean}
                      </p>
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
                      <button
                        type="button"
                        onClick={() => setShowRawError((prev) => !prev)}
                        className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] font-medium text-red-700/80 hover:text-red-800 dark:text-red-300/80 dark:hover:text-red-200"
                      >
                        {showRawError ? (
                          <ChevronDown className="size-3.5" strokeWidth={1.8} />
                        ) : (
                          <ChevronRight className="size-3.5" strokeWidth={1.8} />
                        )}
                        <span>{showRawError ? '收起原始返回' : '查看原始返回'}</span>
                      </button>

                      {!running && canRunNow && (
                        <Button variant="outline" size="xs" onClick={onRunNow} className="ml-auto">
                          <Play className="size-3 fill-current" strokeWidth={2} />
                          <span>重新跑一轮</span>
                        </Button>
                      )}
                    </div>

                    {showRawError && (
                      <pre className="max-h-40 overflow-auto rounded-lg border border-red-200/70 dark:border-red-900/50 bg-white/80 dark:bg-zinc-950/70 p-2.5 font-mono text-[11px] leading-4 whitespace-pre-wrap break-all text-zinc-700 dark:text-zinc-300">
                        {selectedRun.error}
                      </pre>
                    )}
                  </div>
                )}

                {selectedRun.ok &&
                  (selectedRun.proposalsCreated > 0 ||
                    (selectedRun.autoAppliedCount ?? 0) > 0 ||
                    selectedRun.triagedKept > 0) && (
                    <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-emerald-200/75 dark:border-emerald-900/50 bg-emerald-50/50 dark:bg-emerald-950/20 px-4 py-3">
                      <div className="flex items-center gap-2 text-xs text-emerald-800 dark:text-emerald-300">
                        <Layers className="size-4 shrink-0" strokeWidth={1.8} />
                        <span>
                          {(selectedRun.autoAppliedCount ?? 0) > 0
                            ? `本轮已自主生效 ${selectedRun.autoAppliedCount} 项变更${
                                (selectedRun.gateHeldCount ?? 0) > 0
                                  ? `，另有 ${selectedRun.gateHeldCount} 条安全挂起待确认。`
                                  : '，可在自主进化动态或已生效记录中查看与撤回。'
                              }`
                            : selectedRun.proposalsCreated > 0
                              ? `本轮已生成 ${selectedRun.proposalsCreated} 条待审提案，可前往工作台确认入库。`
                              : `本轮精选保留了 ${selectedRun.triagedKept} 条高价值线索，可前往待处理继续提炼。`}
                        </span>
                      </div>
                      <Button variant="outline" size="xs" onClick={onOpenPending}>
                        <span>前往待处理</span>
                        <ArrowRight className="size-3" strokeWidth={2} />
                      </Button>
                    </div>
                  )}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
