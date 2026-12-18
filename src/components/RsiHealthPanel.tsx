import { useState } from 'react'
import clsx from 'clsx'
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  FileWarning,
  HelpCircle,
  Layers,
  Loader2,
  RefreshCw,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react'
import type { RsiHealthReport, RsiSkillIssueItem } from '../types'
import { Badge } from './ui/badge'

interface RsiHealthPanelProps {
  report: RsiHealthReport | null
  loading: boolean
  healingNoteKey?: string | null
  healingSkillKey?: string | null
  cleaningNoteId?: string | null
  aiBusy?: boolean
  aiBusyLabel?: string
  onRefresh: () => void
  onOpenNote?: (project: string, noteId?: string) => void
  onOpenPendingClues?: () => void
  onOpenSkills?: (slug?: string) => void
  onCleanupNote?: (noteId: string, title: string) => void
  onRestoreDormantNote?: (noteId: string) => void
  onDismissRecurrence?: (clueId: string, targetId: string) => void
  onSelfHealNote?: (kind: 'stale_anchor' | 'recurrence', noteId: string, clueId?: string) => void
  onSelfHealSkill?: (item: RsiSkillIssueItem) => void
  onSyncSkillDrift?: (slug: string) => void
}

type HealthTab = 'recurring' | 'stale' | 'skills' | 'dormant'

export function RsiHealthPanel({
  report,
  loading,
  healingNoteKey = null,
  healingSkillKey = null,
  cleaningNoteId = null,
  aiBusy = false,
  aiBusyLabel = '',
  onRefresh,
  onOpenNote,
  onOpenPendingClues,
  onOpenSkills,
  onCleanupNote,
  onRestoreDormantNote,
  onDismissRecurrence,
  onSelfHealNote,
  onSelfHealSkill,
  onSyncSkillDrift,
}: RsiHealthPanelProps) {
  const [selectedTab, setSelectedTab] = useState<HealthTab | null>(null)
  const [collapsedCards, setCollapsedCards] = useState<Record<string, boolean>>({})

  const recurringCount = report?.recurringPitfalls.length ?? 0
  const staleCount = report?.staleAnchors.length ?? 0
  const skillIssues = report?.skillIssues ?? []
  const skillIssueCount = skillIssues.length
  const dormantCount = report?.funnel?.dormantNoteCount ?? report?.dormantNotes.length ?? 0
  const pendingDormantCount = report?.funnel?.pendingDormantCount ?? 0
  const postHitCount =
    report?.recurringPitfalls.filter((i) => i.recurrenceKind === 'post_hit_recurrence').length ?? 0
  const issueTotal = recurringCount + staleCount + skillIssueCount
  const aiLocked = aiBusy || healingNoteKey !== null || healingSkillKey !== null
  const aiLockedTitle = aiBusyLabel || '当前已有提炼任务正在执行'

  const defaultTab: HealthTab =
    recurringCount > 0
      ? 'recurring'
      : staleCount > 0
        ? 'stale'
        : skillIssueCount > 0
          ? 'skills'
          : 'dormant'
  const effectiveTab: HealthTab = selectedTab ?? defaultTab

  return (
    <section className="space-y-4 rounded-xl border border-border bg-card p-5 text-card-foreground shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
      {/* 顶栏 */}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <Activity className="size-4 shrink-0 text-muted-foreground" strokeWidth={1.8} />
            <h2 className="text-[14.5px] font-semibold text-foreground">知识库健康与自进化</h2>
            {report && (
              <Badge
                tone={issueTotal === 0 ? 'emerald' : postHitCount > 0 ? 'red' : 'amber'}
                className="tabular-nums"
              >
                {issueTotal === 0
                  ? '状态良好'
                  : postHitCount > 0
                    ? `${issueTotal} 项待关注 · ${postHitCount} 项触发后仍踩坑`
                    : `${issueTotal} 项待关注`}
              </Badge>
            )}
          </div>
          {report ? (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs tabular-nums text-muted-foreground">
              <span>累计点阅 {report.totalHits} 次</span>
              {report.funnel && report.funnel.recentExposed > 0 && (
                <>
                  <span className="text-border">·</span>
                  <span>
                    近 {report.funnel.recentWindowDays} 天点阅 {report.funnel.recentReads}/
                    {report.funnel.recentExposed}
                  </span>
                </>
              )}
              {report.funnel && report.funnel.lowReadRescueCount > 0 && (
                <>
                  <span className="text-border">·</span>
                  <span>待优化触发词 {report.funnel.lowReadRescueCount} 篇</span>
                </>
              )}
              {pendingDormantCount > 0 && (
                <>
                  <span className="text-border">·</span>
                  <span>待休眠 {pendingDormantCount} 篇</span>
                </>
              )}
              {dormantCount > 0 && (
                <>
                  <span className="text-border">·</span>
                  <span>已休眠 {dormantCount} 篇</span>
                </>
              )}
              {report.funnel &&
                report.funnel.observationVerifiedCount +
                  report.funnel.observationRolledBackCount +
                  report.funnel.observationPendingCount >
                  0 && (
                  <>
                    <span className="text-border">·</span>
                    <span>
                      生效验证 {report.funnel.observationVerifiedCount} 通过 ·{' '}
                      {report.funnel.observationRolledBackCount} 回退
                    </span>
                  </>
                )}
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
      {report && issueTotal === 0 && dormantCount === 0 ? (
        <div className="flex items-center gap-2 rounded-lg border border-emerald-500/20 bg-emerald-500/8 px-3.5 py-2.5 text-xs text-emerald-700 dark:border-emerald-400/20 dark:bg-emerald-500/10 dark:text-emerald-300">
          <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.9} />
          <span>所有已绑定仓库的笔记路径均有效，暂未发现踩坑复发或疑似过时条目。</span>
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
                { key: 'recurring', label: '踩坑复发', count: recurringCount },
                { key: 'stale', label: '疑似过时', count: staleCount },
                { key: 'skills', label: 'Skill 待升级', count: skillIssueCount },
                { key: 'dormant', label: '长期未用', count: dormantCount },
              ] as const
            ).map((item) => {
              const active = effectiveTab === item.key
              return (
                <button
                  key={item.key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setSelectedTab(item.key)}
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
                        ? postHitCount > 0
                          ? 'bg-red-500/15 text-red-700 dark:text-red-300'
                          : 'bg-amber-500/15 text-amber-800 dark:text-amber-300'
                        : item.count > 0 && item.key === 'stale'
                          ? 'bg-red-500/15 text-red-700 dark:text-red-300'
                          : item.count > 0 && item.key === 'skills'
                            ? 'bg-amber-500/15 text-amber-800 dark:text-amber-300'
                            : 'bg-secondary text-muted-foreground'
                    )}
                  >
                    {item.count}
                  </span>
                </button>
              )
            })}
          </div>

          <p className="px-0.5 text-[11.5px] leading-relaxed text-muted-foreground">
            {effectiveTab === 'recurring'
              ? '已有同类笔记仍再次遇到问题；全自动模式会自动合并起草，也可点「AI 合并修订」立即生成待审建议。'
              : effectiveTab === 'stale'
                ? '笔记提到的代码文件已移动或删除；主分支干净稳定时会自动核查源码，也可点「AI 核查代码」立即生成修订或清理建议。'
                : effectiveTab === 'skills'
                  ? '近期实战发现了关联全局工作流 Skill 的新经验或副本漂移；点升级将在待处理生成新版说明供你确认。'
                  : '满 25 场曝光仍 0 点阅的笔记会自动休眠，不占用开场目录，可通过主动检索找回并在真实点阅后唤醒。'}
          </p>

          {effectiveTab === 'recurring' && (
            <div className="space-y-2.5">
              {report.recurringPitfalls.length === 0 ? (
                <div className="rounded-lg border border-border bg-muted/60 px-3.5 py-4 text-center text-xs text-muted-foreground">
                  当前没有踩坑复发告警
                </div>
              ) : (
                report.recurringPitfalls.slice(0, 8).map((item) => {
                  const isPostHit = item.recurrenceKind === 'post_hit_recurrence'
                  const isExposedUnread = item.recurrenceKind === 'exposed_unread'
                  const cardKey = `${item.clueId}:${item.noteId}`
                  const isCollapsed = Boolean(collapsedCards[cardKey])
                  const healKey = `recurrence:${item.noteId}:${item.clueId}`
                  const isHealingThis = healingNoteKey === healKey
                  const statusTooltip = isPostHit
                    ? '该笔记已置顶或被读过全文，但仍出现同类踩坑，建议核查内容过时或升格为工作流 Skill'
                    : isExposedUnread
                      ? '该笔记已出现在开局目录但本次未点阅，建议改写适用场景或转为置顶'
                      : '库内已有同类笔记，但本次开局目录未覆盖，建议调整项目归属或适用场景'
                  const statusLabel = isPostHit
                    ? '触发后仍踩坑'
                    : isExposedUnread
                      ? '目录已展示未点阅'
                      : '开局未展示'
                  const statusTone = isPostHit ? 'red' : isExposedUnread ? 'amber' : 'zinc'
                  const signalMeta = [
                    item.clueSignalKind?.trim(),
                    (item.cluePriority ?? 0) > 0 ? `P${item.cluePriority}` : '',
                  ]
                    .filter(Boolean)
                    .join(' · ')

                  return (
                    <div
                      key={cardKey}
                      className="space-y-2.5 rounded-lg border border-border bg-muted/40 p-3"
                    >
                      {/* 卡片顶栏 */}
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                          <AlertTriangle
                            className={clsx(
                              'size-3.5 shrink-0',
                              isPostHit
                                ? 'text-red-500 dark:text-red-400'
                                : isExposedUnread
                                  ? 'text-amber-500 dark:text-amber-400'
                                  : 'text-zinc-500 dark:text-zinc-400'
                            )}
                            strokeWidth={1.9}
                          />
                          <Badge
                            tone={statusTone}
                            className="inline-flex items-center gap-1"
                          >
                            <span>{statusLabel}</span>
                            <span
                              title={statusTooltip}
                              aria-label={statusTooltip}
                              className="inline-flex cursor-help items-center opacity-75 transition-opacity hover:opacity-100"
                            >
                              <HelpCircle className="size-3" strokeWidth={2} />
                            </span>
                          </Badge>
                          <Badge tone="zinc">{item.project}</Badge>
                          <span className="min-w-0 truncate text-[11.5px] text-muted-foreground">
                            {item.reason}
                          </span>
                        </div>

                        <div className="flex shrink-0 flex-wrap items-center gap-1">
                          {onSelfHealNote && (
                            <button
                              type="button"
                              disabled={aiLocked}
                              onClick={() => onSelfHealNote('recurrence', item.noteId, item.clueId)}
                              title={!isHealingThis && aiBusy ? aiLockedTitle : undefined}
                              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              {isHealingThis || aiBusy ? (
                                <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                              ) : (
                                <Sparkles className="size-3" strokeWidth={1.8} />
                              )}
                              <span>
                                {isHealingThis
                                  ? '修订中…'
                                  : aiBusy
                                    ? '后台运行中…'
                                    : 'AI 合并修订'}
                              </span>
                            </button>
                          )}
                          {onDismissRecurrence && (
                            <button
                              type="button"
                              onClick={() => onDismissRecurrence(item.clueId, item.noteId)}
                              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            >
                              <X className="size-3" strokeWidth={1.8} />
                              <span>判定无关</span>
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() =>
                              setCollapsedCards((prev) => ({
                                ...prev,
                                [cardKey]: !prev[cardKey],
                              }))
                            }
                            className="inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                          >
                            {isCollapsed ? '对照 ▾' : '收起 ▴'}
                          </button>
                        </div>
                      </div>

                      {isCollapsed ? (
                        <p className="truncate text-xs text-muted-foreground">
                          新线索：<span className="font-medium text-foreground">{item.clueTitle}</span>
                          {' · '}
                          旧笔记：<span className="font-medium text-foreground">《{item.noteTitle}》</span>
                        </p>
                      ) : (
                        <div className="grid grid-cols-1 gap-2.5 md:grid-cols-2">
                          {/* 左栏：本次新线索 */}
                          <div className="flex flex-col justify-between gap-2 rounded-md border border-border bg-card p-3">
                            <div className="space-y-1.5">
                              <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                                <span className="truncate">
                                  本次新线索{signalMeta ? ` · ${signalMeta}` : ''}
                                </span>
                                {onOpenPendingClues && (
                                  <button
                                    type="button"
                                    onClick={onOpenPendingClues}
                                    className="shrink-0 cursor-pointer text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground"
                                  >
                                    查看原线索 ↗
                                  </button>
                                )}
                              </div>
                              <h3 className="line-clamp-2 text-[12.5px] font-semibold leading-snug text-foreground">
                                {item.clueTitle}
                              </h3>
                              <p className="line-clamp-3 text-[11.5px] leading-relaxed text-muted-foreground">
                                {item.clueSummary?.trim() || '暂无摘要'}
                              </p>
                            </div>
                            {item.clueAnchors && item.clueAnchors.length > 0 && (
                              <div className="flex flex-wrap gap-1 pt-0.5">
                                {item.clueAnchors.slice(0, 4).map((anchor) => (
                                  <code
                                    key={anchor}
                                    className="rounded bg-secondary px-1.5 py-0.5 font-mono text-[10.5px] text-muted-foreground"
                                  >
                                    {anchor}
                                  </code>
                                ))}
                              </div>
                            )}
                          </div>

                          {/* 右栏：库内已有笔记 */}
                          <div
                            className={clsx(
                              'flex flex-col justify-between gap-2 rounded-md border border-border border-l-2 bg-card p-3',
                              isPostHit
                                ? 'border-l-red-500 dark:border-l-red-400'
                                : 'border-l-amber-500 dark:border-l-amber-400'
                            )}
                          >
                            <div className="space-y-1.5">
                              <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                                <span className="truncate tabular-nums">
                                  库内已有笔记 ·{' '}
                                  {item.notePinned ? '已置顶' : `点阅 ${item.noteHitCount ?? 0} 次`}
                                </span>
                                {onOpenNote && (
                                  <button
                                    type="button"
                                    onClick={() => onOpenNote(item.project, item.noteId)}
                                    className="shrink-0 cursor-pointer text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground"
                                  >
                                    打开笔记 ↗
                                  </button>
                                )}
                              </div>
                              <h3 className="line-clamp-2 text-[12.5px] font-semibold leading-snug text-foreground">
                                《{item.noteTitle}》
                              </h3>
                              <div>
                                <span className="inline-flex max-w-full items-center rounded bg-secondary/80 px-2 py-0.5 text-[11px] text-muted-foreground">
                                  <span className="truncate">
                                    触发场景：{item.noteTriggerHint?.trim() || '未设置'}
                                  </span>
                                </span>
                              </div>
                              <p className="line-clamp-3 text-[11.5px] leading-relaxed text-muted-foreground">
                                {item.noteExcerpt?.trim() || '暂无正文摘录'}
                              </p>
                            </div>
                          </div>
                        </div>
                      )}
                    </div>
                  )
                })
              )}
            </div>
          )}

          {effectiveTab === 'stale' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.staleAnchors.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">当前没有疑似过时条目</li>
              ) : (
                report.staleAnchors.slice(0, 8).map((item) => {
                  const healKey = `stale_anchor:${item.noteId}:`
                  const isHealingThis = healingNoteKey === healKey
                  return (
                    <li
                      key={item.noteId}
                      className="flex flex-wrap items-center justify-between gap-2.5 px-3.5 py-2.5"
                    >
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <FileWarning className="size-3.5 shrink-0 text-red-500 dark:text-red-400" strokeWidth={1.9} />
                          <Badge tone="zinc">{item.project}</Badge>
                          <button
                            type="button"
                            onClick={() => onOpenNote?.(item.project, item.noteId)}
                            className="cursor-pointer truncate text-xs font-medium text-foreground hover:underline"
                          >
                            {item.title}
                          </button>
                        </div>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[11px] text-muted-foreground">本地仓库未找到</span>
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
                      <div className="flex shrink-0 items-center gap-1">
                        {onSelfHealNote && (
                          <button
                            type="button"
                            disabled={aiLocked}
                            onClick={() => onSelfHealNote('stale_anchor', item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                            title={
                              !isHealingThis && aiBusy
                                ? aiLockedTitle
                                : '对照当前仓库代码与 Git 重构历史，生成修订或清理建议'
                            }
                          >
                            {isHealingThis || aiBusy ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Sparkles className="size-3" strokeWidth={1.8} />
                            )}
                            <span>
                              {isHealingThis
                                ? '核查中…'
                                : aiBusy
                                  ? '后台运行中…'
                                  : 'AI 核查代码'}
                            </span>
                          </button>
                        )}
                        {onDismissRecurrence && (
                          <button
                            type="button"
                            onClick={() => onDismissRecurrence('stale_anchor', item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                          >
                            <X className="size-3" strokeWidth={1.8} />
                            <span>忽略</span>
                          </button>
                        )}
                        {onOpenNote && (
                          <button
                            type="button"
                            onClick={() => onOpenNote(item.project, item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>查看笔记</span>
                            <ArrowRight className="size-3" strokeWidth={1.8} />
                          </button>
                        )}
                      </div>
                    </li>
                  )
                })
              )}
            </ul>
          )}

          {effectiveTab === 'skills' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {skillIssues.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">
                  所有托管工作流 Skill 状态良好
                </li>
              ) : (
                skillIssues.slice(0, 10).map((item) => {
                  const isDrift = item.issueKind === 'drift'
                  const badgeMeta: { label: string; tone: 'red' | 'amber' | 'sky' } =
                    item.issueKind === 'stale_anchor'
                      ? { label: '路径变动', tone: 'red' }
                      : item.issueKind === 'post_use_correction'
                        ? { label: '踩坑复发', tone: 'red' }
                        : item.issueKind === 'overlap'
                          ? { label: '触发重叠', tone: 'amber' }
                          : { label: '镜像漂移', tone: 'amber' }
                  const healKey = isDrift
                    ? `drift:${item.slug}:`
                    : `${item.issueKind}:${item.slug}:${item.relatedClueId || item.overlapSlug}`
                  const isBusyThis = healingSkillKey === healKey

                  return (
                    <li
                      key={`${item.slug}-${item.issueKind}-${item.relatedClueId}-${item.overlapSlug}`}
                      className="flex flex-wrap items-center justify-between gap-2.5 px-3.5 py-2.5"
                    >
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Layers
                            className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
                            strokeWidth={1.85}
                          />
                          <Badge tone={badgeMeta.tone}>{badgeMeta.label}</Badge>
                          <span className="truncate text-xs font-medium text-foreground">
                            {item.name}
                          </span>
                          <code className="rounded bg-secondary px-1.5 py-0.5 font-mono text-[10.5px] text-muted-foreground">
                            {item.slug}
                          </code>
                        </div>
                        <p className="text-[11.5px] text-muted-foreground">{item.reason}</p>
                        {item.detail && (
                          <p className="text-[11px] text-muted-foreground/80">{item.detail}</p>
                        )}
                      </div>

                      <div className="flex shrink-0 flex-wrap items-center gap-1">
                        {isDrift && onSyncSkillDrift ? (
                          <button
                            type="button"
                            disabled={healingSkillKey !== null}
                            onClick={() => onSyncSkillDrift(item.slug)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-45"
                            title="立即以 Sevo 真源覆盖多端镜像"
                          >
                            {isBusyThis ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <RefreshCw className="size-3" strokeWidth={1.8} />
                            )}
                            <span>{isBusyThis ? '对齐中…' : '立即对齐真源'}</span>
                          </button>
                        ) : !isDrift && onSelfHealSkill ? (
                          <button
                            type="button"
                            disabled={aiLocked}
                            onClick={() => onSelfHealSkill(item)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                            title={
                              !isBusyThis && aiBusy
                                ? aiLockedTitle
                                : '调用总编生成新版 SKILL.md 修订提案'
                            }
                          >
                            {isBusyThis || aiBusy ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Sparkles className="size-3" strokeWidth={1.8} />
                            )}
                            <span>
                              {isBusyThis
                                ? '升级中…'
                                : aiBusy
                                  ? '后台运行中…'
                                  : 'AI 升级 Skill'}
                            </span>
                          </button>
                        ) : null}

                        {item.issueKind === 'post_use_correction' &&
                          item.relatedClueId &&
                          onDismissRecurrence && (
                            <button
                              type="button"
                              onClick={() => onDismissRecurrence(item.relatedClueId, item.slug)}
                              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            >
                              <X className="size-3" strokeWidth={1.8} />
                              <span>判定无关</span>
                            </button>
                          )}

                        {onOpenSkills && (
                          <button
                            type="button"
                            onClick={() => onOpenSkills(item.slug)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>查看 Skill</span>
                            <ArrowRight className="size-3" strokeWidth={1.8} />
                          </button>
                        )}
                      </div>
                    </li>
                  )
                })
              )}
            </ul>
          )}

          {effectiveTab === 'dormant' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.dormantNotes.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">当前没有长期未用条目</li>
              ) : (
                report.dormantNotes.slice(0, 8).map((item) => {
                  const isCleaningThis = cleaningNoteId === item.noteId
                  return (
                    <li
                      key={item.noteId}
                      className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                    >
                      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                        <Clock className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.8} />
                        <Badge tone="zinc">{item.project}</Badge>
                        <Badge tone={item.lifecycle === 'short_term' ? 'amber' : item.lifecycle === 'preference' ? 'violet' : 'zinc'}>
                          {item.lifecycle === 'short_term'
                            ? '短期经验'
                            : item.lifecycle === 'preference'
                              ? '长期偏好'
                              : '长期经验'}
                        </Badge>
                        <button
                          type="button"
                          onClick={() => onOpenNote?.(item.project, item.noteId)}
                          className="cursor-pointer truncate text-xs font-medium text-foreground hover:underline"
                        >
                          {item.title}
                        </button>
                        <span className="text-[11px] tabular-nums text-muted-foreground">
                          已休眠 · 休眠前曝光 {item.exposedCount ?? 25} 场 · 0 次点阅
                        </span>
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        {onRestoreDormantNote && (
                          <button
                            type="button"
                            onClick={() => onRestoreDormantNote(item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:border-emerald-500/30 hover:bg-emerald-500/10 hover:text-emerald-700 dark:hover:text-emerald-400"
                          >
                            <span>恢复活跃</span>
                          </button>
                        )}
                        {onCleanupNote && (
                          <button
                            type="button"
                            disabled={cleaningNoteId !== null}
                            onClick={() => onCleanupNote(item.noteId, item.title)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:border-red-500/30 hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-45"
                          >
                            {isCleaningThis ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Trash2 className="size-3" strokeWidth={1.8} />
                            )}
                            <span>{isCleaningThis ? '清理中…' : '一键清理'}</span>
                          </button>
                        )}
                        {onOpenNote && (
                          <button
                            type="button"
                            onClick={() => onOpenNote(item.project, item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>查看笔记</span>
                            <ArrowRight className="size-3" strokeWidth={1.8} />
                          </button>
                        )}
                      </div>
                    </li>
                  )
                })
              )}
            </ul>
          )}
        </div>
      ) : null}
    </section>
  )
}
