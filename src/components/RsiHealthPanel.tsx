import { useState } from 'react'
import clsx from 'clsx'
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  FileWarning,
  Layers,
  Loader2,
  Pin,
  RefreshCw,
  Sparkles,
  Wrench,
} from 'lucide-react'
import type { RsiHealthReport, RsiSkillIssueItem } from '../types'
import { Badge } from './ui/badge'

interface RsiHealthPanelProps {
  report: RsiHealthReport | null
  loading: boolean
  sanitizingClues?: boolean
  healingNoteKey?: string | null
  healingSkillKey?: string | null
  onRefresh: () => void
  onOpenNote?: (project: string, noteId?: string) => void
  onOpenPendingClues?: () => void
  onOpenSkills?: () => void
  onSanitizeClues?: () => void
  onPinNote?: (noteId: string, pinned: boolean) => void
  onSelfHealNote?: (kind: 'stale_anchor' | 'recurrence', noteId: string, clueId?: string) => void
  onSelfHealSkill?: (item: RsiSkillIssueItem) => void
  onSyncSkillDrift?: (slug: string) => void
}

type HealthTab = 'recurring' | 'stale' | 'skills' | 'dormant'

export function RsiHealthPanel({
  report,
  loading,
  sanitizingClues = false,
  healingNoteKey = null,
  healingSkillKey = null,
  onRefresh,
  onOpenNote,
  onOpenPendingClues,
  onOpenSkills,
  onSanitizeClues,
  onPinNote,
  onSelfHealNote,
  onSelfHealSkill,
  onSyncSkillDrift,
}: RsiHealthPanelProps) {
  const [activeTab, setActiveTab] = useState<HealthTab>('recurring')

  const recurringCount = report?.recurringPitfalls.length ?? 0
  const staleCount = report?.staleAnchors.length ?? 0
  const skillIssues = report?.skillIssues ?? []
  const skillIssueCount = skillIssues.length
  const dormantCount = report?.dormantNotes.length ?? 0
  const dirtyClueCount = report?.dirtyClueCount ?? 0
  const postHitCount =
    report?.recurringPitfalls.filter((i) => i.recurrenceKind === 'post_hit_recurrence').length ?? 0
  const issueTotal = recurringCount + staleCount + skillIssueCount + dormantCount

  const effectiveTab: HealthTab =
    (activeTab === 'recurring' && recurringCount > 0) ||
    (activeTab === 'stale' && staleCount > 0) ||
    (activeTab === 'skills' && skillIssueCount > 0) ||
    (activeTab === 'dormant' && dormantCount > 0)
      ? activeTab
      : recurringCount > 0
        ? 'recurring'
        : staleCount > 0
          ? 'stale'
          : skillIssueCount > 0
            ? 'skills'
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
              <Badge
                tone={issueTotal === 0 ? 'emerald' : postHitCount > 0 ? 'red' : 'amber'}
                className="tabular-nums"
              >
                {issueTotal === 0
                  ? '状态良好'
                  : postHitCount > 0
                    ? `${issueTotal} 项待关注 · ${postHitCount} 项命中后复发`
                    : `${issueTotal} 项待关注`}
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

      {/* 历史脏锚点 / 异常项目名一键清洗条 */}
      {report && dirtyClueCount > 0 && onSanitizeClues && (
        <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-lg border border-amber-500/20 bg-amber-500/8 px-3.5 py-2 text-xs text-amber-800 dark:border-amber-400/20 dark:bg-amber-500/10 dark:text-amber-300">
          <div className="flex min-w-0 items-center gap-2">
            <Wrench className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.85} />
            <span className="text-pretty">
              检测到 <span className="font-semibold tabular-nums">{dirtyClueCount}</span> 条存量线索含脏锚点或临时 Worktree / UUID 项目名，一键清洗可提升复发识别与提炼准确率。
            </span>
          </div>
          <button
            type="button"
            disabled={sanitizingClues}
            onClick={onSanitizeClues}
            className="inline-flex h-6.5 shrink-0 cursor-pointer items-center gap-1.5 rounded-md bg-primary px-2.5 text-[11.5px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-45"
          >
            {sanitizingClues && <Loader2 className="size-3 animate-spin" strokeWidth={2} />}
            <span>{sanitizingClues ? '清洗中…' : '一键规范清洗'}</span>
          </button>
        </div>
      )}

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
                { key: 'skills', label: '工作流 Skill', count: skillIssueCount },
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

          {effectiveTab === 'recurring' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.recurringPitfalls.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无复发告警</li>
              ) : (
                report.recurringPitfalls.slice(0, 8).map((item) => {
                  const isPostHit = item.recurrenceKind === 'post_hit_recurrence'
                  const healKey = `recurrence:${item.noteId}:${item.clueId}`
                  const isHealingThis = healingNoteKey === healKey
                  return (
                    <li
                      key={`${item.clueId}-${item.noteId}`}
                      className="flex flex-wrap items-center justify-between gap-2.5 px-3.5 py-2.5"
                    >
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <AlertTriangle
                            className={clsx(
                              'size-3.5 shrink-0',
                              isPostHit
                                ? 'text-red-500 dark:text-red-400'
                                : 'text-amber-500 dark:text-amber-400'
                            )}
                            strokeWidth={1.9}
                          />
                          <Badge tone={isPostHit ? 'red' : 'amber'}>
                            {isPostHit ? '命中后仍复发' : '召回失败'}
                          </Badge>
                          <Badge tone="zinc">{item.project}</Badge>
                          {(item.noteHitCount ?? 0) > 0 && (
                            <span className="text-[11px] tabular-nums text-muted-foreground">
                              已命中 {item.noteHitCount} 次
                            </span>
                          )}
                          <span className="truncate text-xs font-medium text-foreground">
                            {item.clueTitle}
                          </span>
                          <span className="text-xs text-muted-foreground">→</span>
                          <button
                            type="button"
                            onClick={() => onOpenNote?.(item.project, item.noteId)}
                            className="cursor-pointer truncate text-xs font-medium text-amber-700 hover:underline dark:text-amber-300"
                            title="直接定位到该篇笔记"
                          >
                            《{item.noteTitle}》
                          </button>
                        </div>
                        <p className="text-[11.5px] text-muted-foreground">
                          {item.reason}（
                          {isPostHit
                            ? '笔记已召回或置顶但同类坑复发，疑似内容过时或遗漏关键边界，建议 AI 修订'
                            : '此前未有效召回，建议一键置顶或优化适用场景'}
                          ）
                        </p>
                      </div>

                      <div className="flex shrink-0 flex-wrap items-center gap-1">
                        {onPinNote && !item.notePinned && (
                          <button
                            type="button"
                            onClick={() => onPinNote(item.noteId, true)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            title="置顶该笔记，进入仓库时优先注入"
                          >
                            <Pin className="size-3" strokeWidth={1.8} />
                            <span>置顶</span>
                          </button>
                        )}
                        {onSelfHealNote && (
                          <button
                            type="button"
                            disabled={healingNoteKey !== null}
                            onClick={() => onSelfHealNote('recurrence', item.noteId, item.clueId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-45"
                            title="调用本机总编核实源码并基于复发线索生成局部修订提案"
                          >
                            {isHealingThis ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Sparkles className="size-3" strokeWidth={1.8} />
                            )}
                            <span>{isHealingThis ? '修订中…' : 'AI 修订'}</span>
                          </button>
                        )}
                        {onOpenNote && (
                          <button
                            type="button"
                            onClick={() => onOpenNote(item.project, item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>定位笔记</span>
                            <ArrowRight className="size-3" strokeWidth={1.8} />
                          </button>
                        )}
                        {onOpenPendingClues && (
                          <button
                            type="button"
                            onClick={onOpenPendingClues}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-1.5 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>线索</span>
                          </button>
                        )}
                      </div>
                    </li>
                  )
                })
              )}
            </ul>
          )}

          {effectiveTab === 'stale' && (
            <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-muted/60">
              {report.staleAnchors.length === 0 ? (
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无失效锚点</li>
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
                      <div className="flex shrink-0 items-center gap-1">
                        {onSelfHealNote && (
                          <button
                            type="button"
                            disabled={healingNoteKey !== null}
                            onClick={() => onSelfHealNote('stale_anchor', item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-45"
                            title="调用本机总编核实当前仓库路径并生成修正提案"
                          >
                            {isHealingThis ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Sparkles className="size-3" strokeWidth={1.8} />
                            )}
                            <span>{isHealingThis ? '修复中…' : 'AI 修复'}</span>
                          </button>
                        )}
                        {onOpenNote && (
                          <button
                            type="button"
                            onClick={() => onOpenNote(item.project, item.noteId)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>定位笔记</span>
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
                  所有托管工作流 Skill 状态健康
                </li>
              ) : (
                skillIssues.slice(0, 10).map((item) => {
                  const isDrift = item.issueKind === 'drift'
                  const badgeMeta: { label: string; tone: 'red' | 'amber' | 'sky' } =
                    item.issueKind === 'stale_anchor'
                      ? { label: '锚点失效', tone: 'red' }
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
                            disabled={healingSkillKey !== null}
                            onClick={() => onSelfHealSkill(item)}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-primary px-2 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-45"
                            title="调用总编生成新版 SKILL.md 修订提案（需人工批准后生效）"
                          >
                            {isBusyThis ? (
                              <Loader2 className="size-3 animate-spin" strokeWidth={2} />
                            ) : (
                              <Sparkles className="size-3" strokeWidth={1.8} />
                            )}
                            <span>{isBusyThis ? '修订中…' : 'AI 自愈修订'}</span>
                          </button>
                        ) : null}

                        {onOpenSkills && (
                          <button
                            type="button"
                            onClick={onOpenSkills}
                            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                          >
                            <span>Skills 中心</span>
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
                <li className="px-3.5 py-4 text-center text-xs text-muted-foreground">暂无长期未命中条目</li>
              ) : (
                report.dormantNotes.slice(0, 8).map((item) => (
                  <li
                    key={item.noteId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                      <Clock className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.8} />
                      <Badge tone="zinc">{item.project}</Badge>
                      <button
                        type="button"
                        onClick={() => onOpenNote?.(item.project, item.noteId)}
                        className="cursor-pointer truncate text-xs font-medium text-foreground hover:underline"
                      >
                        {item.title}
                      </button>
                      <span className="text-[11px] tabular-nums text-muted-foreground">
                        更新于 {item.updatedAt} · 0 次命中
                      </span>
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      {onPinNote && (
                        <button
                          type="button"
                          onClick={() => onPinNote(item.noteId, true)}
                          className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                        >
                          <Pin className="size-3" strokeWidth={1.8} />
                          <span>置顶</span>
                        </button>
                      )}
                      {onOpenNote && (
                        <button
                          type="button"
                          onClick={() => onOpenNote(item.project, item.noteId)}
                          className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                        >
                          <span>定位笔记</span>
                          <ArrowRight className="size-3" strokeWidth={1.8} />
                        </button>
                      )}
                    </div>
                  </li>
                ))
              )}
            </ul>
          )}
        </div>
      ) : null}
    </section>
  )
}
