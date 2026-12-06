import { useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  Activity,
  AlertCircle,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  History,
  Loader2,
  SlidersHorizontal,
  Sparkles,
  Square,
  Zap,
} from 'lucide-react'
import type {
  AutomationRuntimeState,
  AutomationSettings,
  CuratorEngineInfo,
} from '../types'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'
import { HelpTip } from './ui/tooltip'
import { cleanRunErrorText, formatRunDuration, triggerDisplay } from './RunHistoryView'

interface AutomationPipelineCardProps {
  settings: AutomationSettings | null
  runtime: AutomationRuntimeState | null
  engines: CuratorEngineInfo[]
  aiBusy?: boolean
  aiBusyLabel?: string
  saving: boolean
  onUpdateSettings: (next: AutomationSettings) => void
  onStop: () => void
  onOpenModels: () => void
  onOpenPending: () => void
  onOpenRunHistory?: (runId?: string) => void
}

function phaseLabel(phase: string, running: boolean): { text: string; tone: 'zinc' | 'sky' | 'emerald' | 'amber' } {
  if (running) {
    if (phase === 'scanning') return { text: '采集中', tone: 'sky' }
    if (phase === 'triaging') return { text: '快筛清仓中', tone: 'emerald' }
    if (phase === 'curating') return { text: '高质量提炼中', tone: 'amber' }
    return { text: '运行中', tone: 'sky' }
  }
  if (phase === 'paused') return { text: '已触达上限暂停', tone: 'amber' }
  return { text: '空闲', tone: 'zinc' }
}

function formatSlotSummary(
  engines: CuratorEngineInfo[],
  slots: { engineId: string; model: string }[],
  fallbackEngine: CuratorEngineInfo | null,
  fallbackModel: string
): string {
  const available = engines.filter((e) => e.available)
  const primary = slots[0]
  const engineId = primary?.engineId?.trim() || ''
  const model = primary?.model?.trim() || ''
  const resolved =
    (engineId ? available.find((e) => e.id === engineId) : null) ?? fallbackEngine
  if (!resolved) return '未配置'
  const effectiveModel = model || (!engineId && fallbackModel ? fallbackModel : resolved.model)
  const shortModel = effectiveModel ? effectiveModel.split('/').pop() : ''
  const base = shortModel ? `${resolved.label} · ${shortModel}` : resolved.label
  const backupCount = Math.max(0, slots.filter((s) => s.engineId.trim()).length - 1)
  return backupCount > 0 ? `${base} +${backupCount} 备用` : base
}

export function AutomationPipelineCard({
  settings,
  runtime,
  engines,
  aiBusy = false,
  aiBusyLabel = '',
  saving,
  onUpdateSettings,
  onStop,
  onOpenModels,
  onOpenPending,
  onOpenRunHistory,
}: AutomationPipelineCardProps) {
  const [showLogs, setShowLogs] = useState(false)
  const [showTuning, setShowTuning] = useState(false)

  const qualitySlots = settings?.qualitySlots ?? []
  const fastSlots = settings?.fastSlots ?? []
  const qualityPrimary = qualitySlots[0]

  const qualityEngine = useMemo(() => {
    const avail = engines.filter((e) => e.available)
    const id = qualityPrimary?.engineId?.trim() || ''
    if (id) {
      const found = avail.find((e) => e.id === id)
      if (found) return found
    }
    return avail.find((e) => e.preferred) ?? avail[0] ?? null
  }, [engines, qualityPrimary?.engineId])

  if (!settings) return null

  const running = Boolean(runtime?.running || aiBusy)
  const phase = phaseLabel(runtime?.phase ?? (aiBusy ? 'curating' : 'idle'), running)
  const recentRuns = runtime?.recentRuns ?? []
  const liveDetail = runtime?.detail || aiBusyLabel

  const qualityText = formatSlotSummary(
    engines,
    qualitySlots,
    qualityEngine,
    ''
  )
  const fastText = formatSlotSummary(
    engines,
    fastSlots.length > 0 ? fastSlots : qualitySlots,
    qualityEngine,
    qualityPrimary?.model || ''
  )

  const autoEnabled = settings.mode !== 'manual'
  const applyOptions: { value: 'autonomous' | 'full_pipeline'; label: string; hint: string }[] = [
    {
      value: 'autonomous',
      label: '自动生效',
      hint: '通过安全检查后直接更新知识库，每次改动留有记录可随时撤回',
    },
    {
      value: 'full_pipeline',
      label: '先经我确认',
      hint: '生成修改建议放入记录页，由你确认后再写入',
    },
  ]
  const idleHint = !autoEnabled
    ? '已暂停后台自动整理，可在总览点击立即整理手动运行。'
    : applyOptions.find((m) => m.value === settings.mode)?.hint

  return (
    <section className="rounded-xl border border-border bg-card p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-3.5">
      {/* 顶行：标题 + 实时阶段 + 后台自动整理开关 + 停止 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <Activity className="size-4 shrink-0 text-muted-foreground" strokeWidth={1.85} />
            <h2 className="text-[14px] font-semibold text-foreground">自动运行方式</h2>
            <Badge tone={phase.tone}>
              {running && <Loader2 className="mr-1 inline size-3 animate-spin" strokeWidth={2} />}
              {phase.text}
            </Badge>
            {runtime?.nextRunAt && autoEnabled && !running && (
              <span className="text-[11.5px] tabular-nums text-muted-foreground">
                下次巡检 {runtime.nextRunAt}
              </span>
            )}
          </div>
          <p className="text-[12px] text-muted-foreground">
            {running && liveDetail
              ? liveDetail
              : runtime?.lastError
                ? `上次运行异常：${cleanRunErrorText(runtime.lastError).clean}`
                : liveDetail
                  ? liveDetail
                  : idleHint}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-foreground">
            <span>后台自动整理</span>
            <Switch
              aria-label="后台自动整理"
              color="emerald"
              checked={autoEnabled}
              disabled={saving}
              onCheckedChange={(checked) =>
                onUpdateSettings({ ...settings, mode: checked ? 'autonomous' : 'manual' })
              }
            />
          </label>

          {running && (
            <Button variant="outline" size="xs" onClick={onStop}>
              <Square className="size-3 fill-current" strokeWidth={2} />
              <span>停止</span>
            </Button>
          )}
        </div>
      </div>

      {/* 入库方式二选一：仅开启后台自动整理时展示 */}
      {autoEnabled && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/35 px-3.5 py-2.5 text-xs">
          <div className="min-w-0 space-y-0.5">
            <div className="font-medium text-foreground">入库方式</div>
            <div className="text-[11.5px] text-muted-foreground">
              {applyOptions.find((m) => m.value === settings.mode)?.hint}
            </div>
          </div>
          <div
            role="radiogroup"
            aria-label="入库方式"
            className="inline-flex shrink-0 items-center rounded-lg bg-muted p-0.5 ring-1 ring-border/70"
          >
            {applyOptions.map((opt) => {
              const active = settings.mode === opt.value
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  disabled={saving}
                  onClick={() => onUpdateSettings({ ...settings, mode: opt.value })}
                  className={clsx(
                    'inline-flex h-7 cursor-pointer items-center justify-center rounded-md px-3 text-[11.5px] leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                    active
                      ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  {opt.label}
                </button>
              )
            })}
          </div>
        </div>
      )}

      {/* 中间漏斗状态条 + 双模型槽位胶囊 */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border/80 bg-muted/45 px-3.5 py-2.5 text-xs">
        <button
          type="button"
          onClick={onOpenPending}
          className="flex flex-wrap items-center gap-2 text-left transition-opacity hover:opacity-85"
        >
          <span className="inline-flex items-center gap-1 tabular-nums text-foreground">
            <span className="text-muted-foreground">未初筛</span>
            <strong className="font-semibold">{runtime?.untriagedClueCount ?? 0}</strong>
          </span>
          <ArrowRight className="size-3 text-muted-foreground/60" />
          <span className="inline-flex items-center gap-1 tabular-nums text-foreground">
            <span className="text-muted-foreground">
              {settings.mode === 'autonomous' ? '待提炼' : '高价值待提炼'}
            </span>
            <strong className="font-semibold text-emerald-700 dark:text-emerald-400">
              {runtime?.readyToCurateCount ?? 0}
            </strong>
          </span>
          <ArrowRight className="size-3 text-muted-foreground/60" />
          <span className="inline-flex items-center gap-1 tabular-nums text-foreground">
            <span className="text-muted-foreground">
              {settings.mode === 'autonomous' ? '待确认隔离' : '待确认提案'}
            </span>
            <strong className="font-semibold">
              {runtime?.pendingProposalCount ?? 0} / {settings.maxPendingProposals}
            </strong>
          </span>
        </button>

        <button
          type="button"
          onClick={onOpenModels}
          className="flex flex-wrap items-center gap-2 text-[11.5px] text-muted-foreground transition-colors hover:text-foreground"
          title="点击调整双模型槽位与 API / CLI 连接"
        >
          <span className="inline-flex items-center gap-1">
            <Zap className="size-3 text-emerald-500" strokeWidth={2} />
            <span className="font-mono">{fastText}</span>
          </span>
          <span className="text-border">→</span>
          <span className="inline-flex items-center gap-1">
            <Sparkles className="size-3 text-amber-500" strokeWidth={2} />
            <span className="font-mono">{qualityText}</span>
          </span>
        </button>
      </div>

      {/* 底部折叠栏：运行日志 & 节奏上限设置 */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/70 pt-2.5 text-xs">
        <div className="flex flex-wrap items-center gap-3">
          <button
            type="button"
            onClick={() => setShowLogs((prev) => !prev)}
            className="inline-flex cursor-pointer items-center gap-1.5 font-medium text-muted-foreground transition-colors hover:text-foreground"
          >
            {showLogs ? (
              <ChevronDown className="size-3.5" strokeWidth={1.8} />
            ) : (
              <ChevronRight className="size-3.5" strokeWidth={1.8} />
            )}
            <History className="size-3.5" strokeWidth={1.75} />
            <span>最近运行记录 · {recentRuns.length}</span>
          </button>

          {onOpenRunHistory && (
            <button
              type="button"
              onClick={() => onOpenRunHistory()}
              className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-zinc-600 transition-colors hover:bg-muted hover:text-foreground dark:text-zinc-400"
            >
              <span>查看运行记录</span>
              <ArrowRight className="size-3" strokeWidth={1.9} />
            </button>
          )}

          <button
            type="button"
            onClick={() => setShowTuning((prev) => !prev)}
            className="inline-flex cursor-pointer items-center gap-1.5 font-medium text-muted-foreground transition-colors hover:text-foreground"
          >
            {showTuning ? (
              <ChevronDown className="size-3.5" strokeWidth={1.8} />
            ) : (
              <ChevronRight className="size-3.5" strokeWidth={1.8} />
            )}
            <SlidersHorizontal className="size-3.5" strokeWidth={1.75} />
            <span>节奏与上限</span>
          </button>
        </div>

        <div className="flex items-center gap-2">
          <Switch
            aria-label="后台定时同步可信设备"
            color="dark/zinc"
            checked={settings.autoSyncEnabled}
            disabled={saving}
            onChange={(checked) => onUpdateSettings({ ...settings, autoSyncEnabled: checked })}
          />
          <span className="text-muted-foreground">设备自动同步</span>
          {settings.autoSyncEnabled && (
            <UiSelect
              ariaLabel="自动同步周期"
              size="xs"
              disabled={saving}
              value={String(settings.autoSyncIntervalMins)}
              onValueChange={(val) =>
                onUpdateSettings({
                  ...settings,
                  autoSyncIntervalMins: Number(val) || 10,
                })
              }
              options={[
                { value: '5', label: '每 5 分' },
                { value: '10', label: '每 10 分' },
                { value: '30', label: '每 30 分' },
              ]}
            />
          )}
        </div>
      </div>

      {/* 展开区 1：最近运行记录 */}
      {showLogs && (
        <div className="rounded-lg border border-border bg-muted/40">
          {recentRuns.length === 0 ? (
            <div className="px-3.5 py-4 text-center text-xs text-muted-foreground">
              暂无运行记录，后台自动整理或点击总览右上角「立即整理」后，这里会记录每次明细。
            </div>
          ) : (
            <ul className="divide-y divide-border/70">
              {recentRuns.slice(0, 6).map((log) => {
                const trig = triggerDisplay(log.trigger)
                const cleanSummary = cleanRunErrorText(log.summary).clean
                const dur = formatRunDuration(log.startedAt, log.finishedAt)
                return (
                  <li key={log.id}>
                    <button
                      type="button"
                      onClick={() => onOpenRunHistory?.(log.id)}
                      className="flex w-full cursor-pointer flex-wrap items-center justify-between gap-2 px-3.5 py-2 text-left text-xs transition-colors hover:bg-muted/70"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        {log.ok ? (
                          <CheckCircle2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.9} />
                        ) : (
                          <AlertCircle className="size-3.5 shrink-0 text-red-500" strokeWidth={1.9} />
                        )}
                        <Badge tone={trig.tone}>{trig.label}</Badge>
                        <span className="truncate text-foreground">{cleanSummary}</span>
                      </div>
                      <div className="flex shrink-0 items-center gap-2 text-[11px] text-muted-foreground">
                        {dur !== '--' && <span className="hidden tabular-nums sm:inline">{dur}</span>}
                        <span className="tabular-nums">{log.finishedAt.slice(5, 16)}</span>
                        {onOpenRunHistory && <ArrowRight className="size-3 opacity-60" strokeWidth={1.8} />}
                      </div>
                    </button>
                  </li>
                )
              })}
            </ul>
          )}
        </div>
      )}

      {/* 展开区 2：节奏与清仓上限 */}
      {showTuning && (
        <div className="grid grid-cols-1 gap-3 rounded-lg border border-border bg-muted/40 p-3 text-xs sm:grid-cols-2 lg:grid-cols-4">
          <div className="space-y-1">
            <span className="block text-[11px] text-muted-foreground">巡检周期</span>
            <UiSelect
              ariaLabel="巡检周期"
              size="xs"
              disabled={saving}
              value={String(settings.scanIntervalMins)}
              onValueChange={(val) =>
                onUpdateSettings({ ...settings, scanIntervalMins: Number(val) || 15 })
              }
              className="w-full bg-card"
              options={[
                { value: '10', label: '每 10 分钟' },
                { value: '15', label: '每 15 分钟' },
                { value: '30', label: '每 30 分钟' },
                { value: '60', label: '每 60 分钟' },
              ]}
            />
          </div>

          <div className="space-y-1">
            <span className="block text-[11px] text-muted-foreground">单轮快筛清仓上限</span>
            <UiSelect
              ariaLabel="单轮快筛上限"
              size="xs"
              disabled={saving}
              value={String(settings.maxTriageBatchesPerRun)}
              onValueChange={(val) =>
                onUpdateSettings({ ...settings, maxTriageBatchesPerRun: Number(val) || 4 })
              }
              className="w-full bg-card"
              options={[
                { value: '2', label: '2 批 · 50 条' },
                { value: '4', label: '4 批 · 100 条' },
                { value: '8', label: '8 批 · 200 条' },
                { value: '16', label: '16 批 · 400 条' },
              ]}
            />
          </div>

          <div className="space-y-1">
            <span className="block text-[11px] text-muted-foreground">唤醒高质量提炼门槛</span>
            <UiSelect
              ariaLabel="提炼最小线索数"
              size="xs"
              disabled={saving}
              value={String(settings.minCluesToCurate)}
              onValueChange={(val) =>
                onUpdateSettings({ ...settings, minCluesToCurate: Number(val) || 3 })
              }
              className="w-full bg-card"
              options={[
                { value: '1', label: '满 1 条高价值即提炼' },
                { value: '3', label: '满 3 条高价值提炼' },
                { value: '5', label: '满 5 条高价值提炼' },
                { value: '8', label: '满 8 条高价值提炼' },
              ]}
            />
          </div>

          <div className="space-y-1">
            <span className="flex items-center gap-1 text-[11px] text-muted-foreground">
              <span>待审提案上限</span>
              <HelpTip content="待审提案达到该数量时自动暂停后台提炼，避免积压打扰。" />
            </span>
            <UiSelect
              ariaLabel="待确认提案上限"
              size="xs"
              disabled={saving}
              value={String(settings.maxPendingProposals)}
              onValueChange={(val) =>
                onUpdateSettings({ ...settings, maxPendingProposals: Number(val) || 10 })
              }
              className="w-full bg-card"
              options={[
                { value: '5', label: '满 5 条自动暂停' },
                { value: '10', label: '满 10 条自动暂停' },
                { value: '20', label: '满 20 条自动暂停' },
              ]}
            />
          </div>
        </div>
      )}
    </section>
  )
}
