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
    <section className="space-y-4 rounded-xl border border-border bg-card p-5 text-card-foreground shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
      {/* 顶栏 */}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <Activity className="size-4 shrink-0 text-muted-foreground" strokeWidth={1.8} />
            <h2 className="text-[14.5px] font-semibold text-foreground">知识库健康与自进化</h2>
            {report && (
              <Badge tone={issueTotal === 0 ? 'emerald' : 'amber'} className="tabular-nums">
                {issueTotal === 0 ? '状态良好' : `${issueTotal} 项待关注`}
              </Badge>
            )}
          </div>
          {report ? (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs tabular-nums text-muted-foreground">
              <span>累计召回 {report.totalHits} 次</span>
              <span className="text-border">·</span>
              <span>通用跨项目经验 {report.globalNoteCount} 篇</span>
              <span className="text-border">·</span>
              <span>已记住 {report.dismissalFeedbackCount} 条忽略偏好</span>
              {report.checkedAt && (
                <>
                  <span className="text-border">·</span>
                  <span className="text-muted-foreground/75">上次体检 {report.checkedAt}</span>
                </>
              )}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground/75">正在加载知识库体检指标…</p>
          )}
        </div>

        <button
          type="button"
          disabled={loading}
          onClick={onRefresh}
          className="inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-lg border border-border bg-card px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:border-foreground/20 hover:bg-accent hover:text-foreground disabled:opacity-45"
        >
          {loading ? (
            <Loader2 className="size-3.5 animate-spin text-muted-foreground" strokeWidth={1.8} />
          ) : (
            <RefreshCw className="size-3.5 text-muted-foreground" strokeWidth={1.8} />
          )}
          <span>{loading ? '体检中…' : '重新体检'}</span>
        </button>
      </div>

      {/* 体检结果区 */}
      {report && issueTotal === 0 ? (
        <div className="flex items-center gap-2 rounded-lg border border-emerald-500/20 bg-emerald-500/8 px-3.5 py-2.5 text-xs text-emerald-700 dark:border-emerald-400/20 dark:bg-emerald-500/10 dark:text-emerald-300">
          <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.9} />
          <span>所有已绑定仓库的源码锚点均有效，暂未发现同类踩坑复发或长期未命中条目。</span>
        </div>
      ) : report ? (
        <div className="space-y-2.5">
          <div
            role="tablist"
            aria-label="健康体检分类"
            className="inline-flex flex-wrap items-center gap-1 rounded-lg bg-muted p-0.5"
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
                    'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium tabular-nums transition-colors',
                    active
                      ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)]'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  <span>{item.label}</span>
                  <span
                    className={clsx(
                      'rounded px-1 py-0.5 text-[10.5px] leading-none',
                      item.count > 0 && item.key === 'recurring'
                        ? 'bg-amber-500/15 text-amber-800 dark:text-amber-300'
                        : item.count > 0 && item.key === 'stale'
                          ? 'bg-red-500/15 text-red-700 dark:text-red-300'
                          : 'bg-secondary text-muted-foreground'
                    )}
                  >
                    {item.count}
                  </span>
                </button>
              )
            })}
          </div>

          {effectiveTab === 'recurring' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.recurringPitfalls.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无复发告警</li>
              ) : (
                report.recurringPitfalls.slice(0, 6).map((item) => (
                  <li
                    key={`${item.clueId}-${item.noteId}`}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <AlertTriangle className="size-3.5 shrink-0 text-amber-500 dark:text-amber-400" strokeWidth={1.9} />
                        <Badge tone="zinc">{item.project}</Badge>
                        <span className="truncate text-xs font-medium text-foreground">
                          {item.clueTitle}
                        </span>
                        <span className="text-xs text-muted-foreground">→</span>
                        <span className="truncate text-xs font-medium text-amber-700 dark:text-amber-300">
                          《{item.noteTitle}》
                        </span>
                      </div>
                      <p className="text-[11.5px] text-muted-foreground">
                        {item.reason}（建议优化适用场景或置顶）
                      </p>
                    </div>
                    {onOpenPendingClues && (
                      <button
                        type="button"
                        onClick={onOpenPendingClues}
                        className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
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
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.staleAnchors.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无失效锚点</li>
              ) : (
                report.staleAnchors.slice(0, 6).map((item) => (
                  <li
                    key={item.noteId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <FileWarning className="size-3.5 shrink-0 text-red-500 dark:text-red-400" strokeWidth={1.9} />
                        <Badge tone="zinc">{item.project}</Badge>
                        <span className="truncate text-xs font-medium text-foreground">
                          {item.title}
                        </span>
                      </div>
                      <div className="flex flex-wrap gap-1">
                        {item.missingAnchors.slice(0, 4).map((anchor) => (
                          <span
                            key={anchor}
                            className="rounded bg-red-500/10 px-1.5 py-0.5 font-mono text-[10.5px] text-red-700 ring-1 ring-red-500/20 dark:text-red-300"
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
                        className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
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
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.dormantNotes.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无长期未命中条目</li>
              ) : (
                report.dormantNotes.slice(0, 6).map((item) => (
                  <li
                    key={item.noteId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                      <Clock className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.8} />
                      <Badge tone="zinc">{item.project}</Badge>
                      <span className="truncate text-xs font-medium text-foreground">{item.title}</span>
                      <span className="text-[11px] tabular-nums text-muted-foreground">
                        更新于 {item.updatedAt} · 0 次命中
                      </span>
                    </div>
                    {onOpenNote && (
                      <button
                        type="button"
                        onClick={() => onOpenNote(item.project)}
                        className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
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
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3.5 text-xs">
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
              <span className="font-medium text-foreground/85">后台自动采集</span>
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
              <span className="font-medium text-foreground/85">后台自动同步设备</span>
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
