import { useState } from 'react'
import clsx from 'clsx'
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  FileWarning,
  Loader2,
  RefreshCw,
} from 'lucide-react'
import type { AutomationSettings, RsiHealthReport } from '../types'
import { Badge } from './ui/badge'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'

interface RsiHealthPanelProps {
  report: RsiHealthReport | null
  loading: boolean
  onRefresh: () => void
  onOpenNote?: (project: string) => void
  onOpenPendingClues?: () => void
  automation?: AutomationSettings | null
  savingAutomation?: boolean
  onUpdateAutomation?: (next: AutomationSettings) => void
}

type HealthTab = 'recurring' | 'stale' | 'dormant'

export function RsiHealthPanel({
  report,
  loading,
  onRefresh,
  onOpenNote,
  onOpenPendingClues,
  automation,
  savingAutomation = false,
  onUpdateAutomation,
}: RsiHealthPanelProps) {
  const [activeTab, setActiveTab] = useState<HealthTab>('recurring')

  const recurringCount = report?.recurringPitfalls.length ?? 0
  const staleCount = report?.staleAnchors.length ?? 0
  const dormantCount = report?.dormantNotes.length ?? 0
  const issueTotal = recurringCount + staleCount + dormantCount

  const effectiveTab: HealthTab =
    (activeTab === 'recurring' && recurringCount > 0) ||
    (activeTab === 'stale' && staleCount > 0) ||
    (activeTab === 'dormant' && dormantCount > 0)
      ? activeTab
      : recurringCount > 0
        ? 'recurring'
        : staleCount > 0
          ? 'stale'
          : 'dormant'

  return (
    <section className="rounded-xl border border-zinc-200/70 dark:border-zinc-800/70 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-4">
      {/* 顶栏 */}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <Activity className="size-4 shrink-0 text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
            <h2 className="text-[14.5px] font-semibold text-zinc-900 dark:text-zinc-100">知识库健康与自进化</h2>
            {report && (
              <Badge color={issueTotal === 0 ? 'emerald' : 'amber'} className="tabular-nums">
                {issueTotal === 0 ? '状态良好' : `${issueTotal} 项待关注`}
              </Badge>
            )}
          </div>
          {report ? (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs tabular-nums text-zinc-500 dark:text-zinc-400">
              <span>累计召回 {report.totalHits} 次</span>
              <span className="text-zinc-300 dark:text-zinc-600">·</span>
              <span>通用跨项目经验 {report.globalNoteCount} 篇</span>
              <span className="text-zinc-300 dark:text-zinc-600">·</span>
              <span>已记住 {report.dismissalFeedbackCount} 条忽略偏好</span>
              {report.checkedAt && (
                <>
                  <span className="text-zinc-300 dark:text-zinc-600">·</span>
                  <span className="text-zinc-400 dark:text-zinc-500">上次体检 {report.checkedAt}</span>
                </>
              )}
            </div>
          ) : (
            <p className="text-xs text-zinc-400 dark:text-zinc-500">正在加载知识库体检指标…</p>
          )}
        </div>

        <button
          type="button"
          disabled={loading}
          onClick={onRefresh}
          className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs font-medium text-zinc-600 dark:text-zinc-400 transition-colors hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
        >
          {loading ? (
            <Loader2 className="size-3.5 animate-spin text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
          ) : (
            <RefreshCw className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
          )}
          <span>{loading ? '体检中…' : '重新体检'}</span>
        </button>
      </div>

      {/* 体检结果区 */}
      {report && issueTotal === 0 ? (
        <div className="flex items-center gap-2 rounded-lg bg-emerald-50/60 dark:bg-emerald-950/50/60 px-3.5 py-2.5 text-xs text-emerald-800 dark:text-emerald-400">
          <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.9} />
          <span>所有已绑定仓库的源码锚点均有效，暂未发现同类踩坑复发或长期未命中条目。</span>
        </div>
      ) : report ? (
        <div className="space-y-2.5">
          <div
            role="tablist"
            aria-label="健康体检分类"
            className="inline-flex flex-wrap items-center gap-1 rounded-lg bg-zinc-900/[0.04] dark:bg-white/[0.04] p-0.5"
          >
            {(
              [
                { key: 'recurring', label: '同类踩坑复发', count: recurringCount },
                { key: 'stale', label: '源码锚点失效', count: staleCount },
                { key: 'dormant', label: '长期未命中', count: dormantCount },
              ] as const
            ).map((item) => {
              const active = effectiveTab === item.key
              return (
                <button
                  key={item.key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setActiveTab(item.key)}
                  className={clsx(
                    'inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium tabular-nums transition-colors',
                    active
                      ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                      : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                  )}
                >
                  <span>{item.label}</span>
                  <span
                    className={clsx(
                      'rounded px-1 py-0.5 text-[10.5px] leading-none',
                      item.count > 0 && item.key === 'recurring'
                        ? 'bg-amber-100 text-amber-800 dark:text-amber-400'
                        : item.count > 0 && item.key === 'stale'
                          ? 'bg-red-100 text-red-700 dark:text-red-400'
                          : 'bg-zinc-900/[0.06] dark:bg-white/[0.04] text-zinc-500 dark:text-zinc-400'
                    )}
                  >
                    {item.count}
                  </span>
                </button>
              )
            })}
          </div>

          {effectiveTab === 'recurring' && (
            <ul className="divide-y divide-zinc-200/55 dark:divide-zinc-800/55 overflow-hidden rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/40 dark:bg-zinc-800/40">
              {report.recurringPitfalls.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-zinc-400 dark:text-zinc-500">暂无复发告警</li>
              ) : (
                report.recurringPitfalls.slice(0, 6).map((item) => (
                  <li
                    key={`${item.clueId}-${item.noteId}`}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <AlertTriangle className="size-3.5 shrink-0 text-amber-500 dark:text-amber-400" strokeWidth={1.9} />
                        <Badge color="zinc">{item.project}</Badge>
                        <span className="truncate text-xs font-medium text-zinc-900 dark:text-zinc-100">
                          {item.clueTitle}
                        </span>
                        <span className="text-xs text-zinc-400 dark:text-zinc-500">→</span>
                        <span className="truncate text-xs font-medium text-amber-800 dark:text-amber-400">
                          《{item.noteTitle}》
                        </span>
                      </div>
                      <p className="text-[11.5px] text-zinc-500 dark:text-zinc-400">
                        {item.reason}（建议优化适用场景或置顶）
                      </p>
                    </div>
                    {onOpenPendingClues && (
                      <button
                        type="button"
                        onClick={onOpenPendingClues}
                        className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-900 dark:hover:text-zinc-100"
                      >
                        <span>查看线索</span>
                        <ArrowRight className="size-3" strokeWidth={1.8} />
                      </button>
                    )}
                  </li>
                ))
              )}
            </ul>
          )}

          {effectiveTab === 'stale' && (
            <ul className="divide-y divide-zinc-200/55 dark:divide-zinc-800/55 overflow-hidden rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/40 dark:bg-zinc-800/40">
              {report.staleAnchors.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-zinc-400 dark:text-zinc-500">暂无失效锚点</li>
              ) : (
                report.staleAnchors.slice(0, 6).map((item) => (
                  <li
                    key={item.noteId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <FileWarning className="size-3.5 shrink-0 text-red-500 dark:text-red-400" strokeWidth={1.9} />
                        <Badge color="zinc">{item.project}</Badge>
                        <span className="truncate text-xs font-medium text-zinc-900 dark:text-zinc-100">
                          {item.title}
                        </span>
                      </div>
                      <div className="flex flex-wrap gap-1">
                        {item.missingAnchors.slice(0, 4).map((anchor) => (
                          <span
                            key={anchor}
                            className="rounded bg-red-50 dark:bg-red-950/50 px-1.5 py-0.5 font-mono text-[10.5px] text-red-700 dark:text-red-400 ring-1 ring-red-200/60"
                          >
                            {anchor}
                          </span>
                        ))}
                      </div>
                    </div>
                    {onOpenNote && (
                      <button
                        type="button"
                        onClick={() => onOpenNote(item.project)}
                        className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-900 dark:hover:text-zinc-100"
                      >
                        <span>去核对</span>
                        <ArrowRight className="size-3" strokeWidth={1.8} />
                      </button>
                    )}
                  </li>
                ))
              )}
            </ul>
          )}

          {effectiveTab === 'dormant' && (
            <ul className="divide-y divide-zinc-200/55 dark:divide-zinc-800/55 overflow-hidden rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/40 dark:bg-zinc-800/40">
              {report.dormantNotes.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-zinc-400 dark:text-zinc-500">暂无长期未命中条目</li>
              ) : (
                report.dormantNotes.slice(0, 6).map((item) => (
                  <li
                    key={item.noteId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                      <Clock className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
                      <Badge color="zinc">{item.project}</Badge>
                      <span className="truncate text-xs font-medium text-zinc-800 dark:text-zinc-200">{item.title}</span>
                      <span className="text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">
                        更新于 {item.updatedAt} · 0 次命中
                      </span>
                    </div>
                    {onOpenNote && (
                      <button
                        type="button"
                        onClick={() => onOpenNote(item.project)}
                        className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-900 dark:hover:text-zinc-100"
                      >
                        <span>查看</span>
                        <ArrowRight className="size-3" strokeWidth={1.8} />
                      </button>
                    )}
                  </li>
                ))
              )}
            </ul>
          )}
        </div>
      ) : null}

      {/* 后台自动化控制条 */}
      {automation && onUpdateAutomation && (
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-zinc-200/60 dark:border-zinc-800/60 pt-3.5 text-xs">
          <div className="flex flex-wrap items-center gap-4">
            <div className="flex items-center gap-2">
              <Switch
                aria-label="后台定时自动采集"
                color="dark/zinc"
                checked={automation.autoScanEnabled}
                disabled={savingAutomation}
                onChange={(checked) =>
                  onUpdateAutomation({ ...automation, autoScanEnabled: checked })
                }
              />
              <span className="font-medium text-zinc-700 dark:text-zinc-300">后台自动采集</span>
              {automation.autoScanEnabled && (
                <UiSelect
                  ariaLabel="自动采集周期"
                  size="xs"
                  disabled={savingAutomation}
                  value={String(automation.autoScanIntervalMins)}
                  onValueChange={(val) =>
                    onUpdateAutomation({
                      ...automation,
                      autoScanIntervalMins: Number(val) || 15,
                    })
                  }
                  options={[
                    { value: '10', label: '每 10 分钟' },
                    { value: '15', label: '每 15 分钟' },
                    { value: '30', label: '每 30 分钟' },
                    { value: '60', label: '每 60 分钟' },
                  ]}
                />
              )}
            </div>

            <div className="flex items-center gap-2">
              <Switch
                aria-label="后台定时同步可信设备"
                color="dark/zinc"
                checked={automation.autoSyncEnabled}
                disabled={savingAutomation}
                onChange={(checked) =>
                  onUpdateAutomation({ ...automation, autoSyncEnabled: checked })
                }
              />
              <span className="font-medium text-zinc-700 dark:text-zinc-300">后台自动同步设备</span>
              {automation.autoSyncEnabled && (
                <UiSelect
                  ariaLabel="自动同步周期"
                  size="xs"
                  disabled={savingAutomation}
                  value={String(automation.autoSyncIntervalMins)}
                  onValueChange={(val) =>
                    onUpdateAutomation({
                      ...automation,
                      autoSyncIntervalMins: Number(val) || 10,
                    })
                  }
                  options={[
                    { value: '5', label: '每 5 分钟' },
                    { value: '10', label: '每 10 分钟' },
                    { value: '30', label: '每 30 分钟' },
                  ]}
                />
              )}
            </div>
          </div>
        </div>
      )}
    </section>
  )
}
