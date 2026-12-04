import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  FileCode2,
  FolderOpen,
  Layers,
  Loader2,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  Unlink,
} from 'lucide-react'
import { api } from '../api'
import type {
  AgentSkillTargetInfo,
  DiscoveredSkillGroup,
  DiscoveredSkillLocation,
  ManagedWorkflowSkill,
  SkillHubState,
} from '../types'
import { Badge } from './ui/badge'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Input } from './ui/input'
import { Switch } from './ui/switch'

interface SkillHubPanelProps {
  projectIndexEnabled: boolean
  projectIndexBusy: boolean
  projects?: string[]
  onToggleProjectIndex: (enabled: boolean) => void
  onOpenKnowledge: (project?: string) => void
  onProposalCreated?: () => void
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

const NEW_SKILL_TEMPLATE = `---
name: my-workflow
description: "描述何时触发该工作流 Skill（简明清晰）"
---

# 工作流名称

## 适用场景
- 当需要执行某类重复流程时加载本技能

## 执行步骤
1. 第一步：确认前置条件
2. 第二步：执行核心操作
3. 第三步：验收与校验

## 避坑红线
- 写明不可违反的约束
`

export function SkillHubPanel({
  projectIndexEnabled,
  projectIndexBusy,
  projects = [],
  onToggleProjectIndex,
  onOpenKnowledge,
  onProposalCreated,
  onNotify,
}: SkillHubPanelProps) {
  const [hub, setHub] = useState<SkillHubState | null>(null)
  const [loading, setLoading] = useState(true)
  const [syncing, setSyncing] = useState(false)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const [showAllTargets, setShowAllTargets] = useState(false)
  const [targetQuery, setTargetQuery] = useState('')
  const [showProjectIndexes, setShowProjectIndexes] = useState(true)

  // 一键收编（Adopt）弹窗状态
  const [adoptGroup, setAdoptGroup] = useState<DiscoveredSkillGroup | null>(null)
  const [adoptSourcePath, setAdoptSourcePath] = useState('')
  const [adoptTargets, setAdoptTargets] = useState<string[]>([])
  const [adopting, setAdopting] = useState(false)

  // 新建 / 编辑工作流 Skill 弹窗状态
  const [editorOpen, setEditorOpen] = useState(false)
  const [editingExisting, setEditingExisting] = useState(false)
  const [editSlug, setEditSlug] = useState('')
  const [editName, setEditName] = useState('')
  const [editDesc, setEditDesc] = useState('')
  const [editContent, setEditContent] = useState('')
  const [editTargets, setEditTargets] = useState<string[]>([])
  const [editExtraFiles, setEditExtraFiles] = useState<string[]>([])
  const [savingSkill, setSavingSkill] = useState(false)

  // 从近期经验总结工作流 Skill 弹窗状态
  const [synthOpen, setSynthOpen] = useState(false)
  const [synthProject, setSynthProject] = useState('')
  const [synthFocus, setSynthFocus] = useState('')
  const [synthesizing, setSynthesizing] = useState(false)

  const refreshHub = useCallback(async () => {
    try {
      const next = await api.getSkillHubState()
      setHub(next)
    } catch (err) {
      onNotify(
        `读取 Skills 中心失败：${err instanceof Error ? err.message : String(err)}`,
        'error'
      )
    } finally {
      setLoading(false)
    }
  }, [onNotify])

  useEffect(() => {
    void refreshHub()
  }, [refreshHub])

  const agentTargets = hub?.agentTargets ?? []
  const projectTargets = hub?.projectIndexTargetAgents ?? []
  const workflowSkills = hub?.workflowSkills ?? []
  const unmanagedSkills = hub?.unmanagedSkills ?? []
  const projectIndexSkills = hub?.projectIndexSkills ?? []

  const installedTargets = useMemo(
    () =>
      agentTargets.filter(
        (a) =>
          a.installed ||
          a.isCustom ||
          projectTargets.includes(a.id) ||
          a.managedWorkflowCount > 0 ||
          a.unmanagedCount > 0
      ),
    [agentTargets, projectTargets]
  )

  const extraTargets = useMemo(() => {
    const primaryIds = new Set(installedTargets.map((a) => a.id))
    const q = targetQuery.trim().toLowerCase()
    return agentTargets
      .filter((a) => !primaryIds.has(a.id))
      .filter(
        (a) =>
          !q ||
          a.label.toLowerCase().includes(q) ||
          a.id.toLowerCase().includes(q) ||
          a.skillsDir.toLowerCase().includes(q)
      )
  }, [agentTargets, installedTargets, targetQuery])

  const handleToggleProjectTarget = async (agentId: string) => {
    const nextTargets = projectTargets.includes(agentId)
      ? projectTargets.filter((id) => id !== agentId)
      : [...projectTargets, agentId]
    setSyncing(true)
    try {
      const res = await api.syncAllSkillsMultiAgent(nextTargets)
      setHub(res.state)
      onNotify(`已更新项目索引同步目标并同步 ${res.syncedDirs.length} 个目录`, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncing(false)
    }
  }

  const handleSyncAll = async () => {
    setSyncing(true)
    try {
      const res = await api.syncAllSkillsMultiAgent()
      setHub(res.state)
      if (res.warnings.length > 0) {
        onNotify(`同步完成但有提示：${res.warnings[0]}`, 'info')
      } else {
        onNotify(
          `多端同步完成：覆盖 ${res.syncedDirs.length} 个目录（工作流镜像 ${res.workflowMirrorsWritten} 份，项目索引 ${res.projectIndexSynced} 篇）`,
          'success'
        )
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncing(false)
    }
  }

  const openAdoptModal = (group: DiscoveredSkillGroup) => {
    const firstLoc: DiscoveredSkillLocation | undefined = group.locations[0]
    setAdoptGroup(group)
    setAdoptSourcePath(firstLoc?.dirPath ?? '')
    const defaultIds = Array.from(
      new Set([
        ...group.locations.flatMap((l) => l.agentIds),
        ...installedTargets.filter((a) => a.installed).map((a) => a.id),
      ])
    )
    setAdoptTargets(defaultIds)
  }

  const handleConfirmAdopt = async () => {
    if (!adoptGroup || !adoptSourcePath) return
    setAdopting(true)
    try {
      const next = await api.adoptSkill({
        slug: adoptGroup.slug,
        sourceDirPath: adoptSourcePath,
        targetAgents: adoptTargets,
      })
      setHub(next)
      setAdoptGroup(null)
      onNotify(
        `已收编「${adoptGroup.slug}」至 ~/.sevo/skills/ 真源并镜像同步到 ${adoptTargets.length} 家 Agent（原文件已备份且保留）`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setAdopting(false)
    }
  }

  const openNewSkillEditor = () => {
    const defaults = installedTargets.filter((a) => a.installed).map((a) => a.id)
    setEditingExisting(false)
    setEditSlug('')
    setEditName('')
    setEditDesc('')
    setEditContent(NEW_SKILL_TEMPLATE)
    setEditExtraFiles([])
    setEditTargets(defaults.length > 0 ? defaults : ['codex', 'claude', 'antigravity'])
    setEditorOpen(true)
  }

  const openExistingSkillEditor = async (skill: ManagedWorkflowSkill) => {
    setBusyKey(`read:${skill.slug}`)
    try {
      const detail = await api.readWorkflowSkill(skill.slug)
      setEditingExisting(true)
      setEditSlug(detail.slug)
      setEditName(detail.name)
      setEditDesc(detail.description)
      setEditContent(detail.content)
      setEditExtraFiles(detail.extraFiles)
      setEditTargets([...detail.targetAgents])
      setEditorOpen(true)
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleSaveSkill = async () => {
    setSavingSkill(true)
    try {
      const next = await api.saveWorkflowSkill({
        slug: editSlug.trim(),
        name: editName.trim(),
        description: editDesc.trim(),
        content: editContent,
        enabled: true,
        targetAgents: editTargets,
      })
      setHub(next)
      setEditorOpen(false)
      onNotify(`已保存工作流 Skill「${editSlug.trim()}」并同步到所有目标 Agent`, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingSkill(false)
    }
  }

  const handleReleaseSkill = async (skill: ManagedWorkflowSkill) => {
    setBusyKey(`release:${skill.slug}`)
    try {
      const next = await api.releaseWorkflowSkill(skill.slug, false)
      setHub(next)
      onNotify(
        `已解除「${skill.slug}」托管标记（各 Agent 目录内的 Skill 文件已原样保留，真源亦留存于 ~/.sevo/skills/）`,
        'info'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleRevealDir = async (dirPath: string) => {
    try {
      await api.revealInExplorer(dirPath)
    } catch {
      onNotify(`目录路径：${dirPath}`, 'info')
    }
  }

  const handleSynthesizeSkill = async () => {
    setSynthesizing(true)
    try {
      const res = await api.synthesizeWorkflowSkill({
        project: synthProject.trim() || undefined,
        focusHint: synthFocus.trim() || undefined,
      })
      setSynthOpen(false)
      setSynthFocus('')
      onProposalCreated?.()
      onNotify(
        `已生成工作流 Skill 提案《${res.title}》（${res.engineUsed}），请前往「待处理 → 提案」审阅批准后落盘同步`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSynthesizing(false)
    }
  }

  const renderTargetChip = (
    target: AgentSkillTargetInfo,
    selected: boolean,
    onClick: () => void,
    disabled?: boolean
  ) => (
    <button
      key={target.id}
      type="button"
      disabled={disabled}
      onClick={onClick}
      title={target.skillsDir}
      className={clsx(
        'inline-flex cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition-colors disabled:opacity-50',
        selected
          ? 'border-emerald-500/60 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
          : 'border-border/70 bg-card text-muted-foreground hover:text-foreground'
      )}
    >
      <span>{target.label}</span>
      {target.installed && (
        <span className="size-1.5 rounded-full bg-emerald-500" title="本机已安装" />
      )}
      {target.canonicalSkillsShared && (
        <span className="rounded bg-muted px-1 py-0.5 font-mono text-[9.5px] text-muted-foreground">
          .agents
        </span>
      )}
    </button>
  )

  if (loading && !hub) {
    return (
      <div className="flex items-center gap-2 rounded-xl border border-border/70 bg-card px-4 py-8 text-xs text-muted-foreground">
        <Loader2 className="size-4 animate-spin" />
        <span>正在盘点全机 Agent Skills 目录…</span>
      </div>
    )
  }

  const driftCount = unmanagedSkills.filter((u) => u.hasDrift).length

  return (
    <div className="space-y-6">
      {/* 顶部总控与项目索引多端目标 */}
      <section className="rounded-xl border border-border/70 bg-card p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[14px] font-semibold text-foreground">
                全生态 Skills 中心（唯一真源 + 多端镜像）
              </span>
              <Badge color="emerald">托管工作流 {workflowSkills.length}</Badge>
              <Badge color={unmanagedSkills.length > 0 ? 'amber' : 'zinc'}>
                本机未托管 {unmanagedSkills.length}
              </Badge>
              <Badge color="zinc">项目索引 {projectIndexSkills.length}</Badge>
            </div>
            <p className="text-[12px] leading-relaxed text-muted-foreground">
              唯一真源存于 <code className="font-mono text-[11px]">{hub?.canonicalDir}</code>；编辑或收编后自动安全镜像到所选 Agent 目录（绝不误删未托管的第三方 Skill）。
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" onClick={() => setSynthOpen(true)}>
              <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.8} />
              <span>从经验总结 Skill</span>
            </Button>

            <Button variant="outline" size="sm" onClick={openNewSkillEditor}>
              <Plus className="size-3.5" strokeWidth={1.8} />
              <span>新建工作流 Skill</span>
            </Button>

            <Button
              variant="default"
              size="sm"
              disabled={syncing}
              onClick={() => void handleSyncAll()}
            >
              <RefreshCw
                className={clsx('size-3.5', syncing && 'animate-spin')}
                strokeWidth={1.8}
              />
              <span>{syncing ? '多端同步中…' : '全部多端同步'}</span>
            </Button>
          </div>
        </div>

        {/* 项目知识索引的多端分发目标选择器 */}
        <div className="mt-4 space-y-2.5 rounded-lg border border-border/60 bg-muted/20 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-xs font-medium text-foreground">
                项目知识索引（sevo-*）同步目标
              </span>
              {hub?.lastSyncedAt && (
                <span className="text-[11px] tabular-nums text-muted-foreground">
                  上次同步：{hub.lastSyncedAt}
                </span>
              )}
            </div>
            <div className="flex items-center gap-2">
              <span className="text-[11.5px] text-muted-foreground">自动编译同步</span>
              <Switch
                checked={projectIndexEnabled}
                disabled={projectIndexBusy}
                color="emerald"
                onCheckedChange={(checked) => onToggleProjectIndex(checked)}
              />
            </div>
          </div>

          <div className="flex flex-wrap gap-1.5">
            {installedTargets.map((t) =>
              renderTargetChip(
                t,
                projectTargets.includes(t.id),
                () => void handleToggleProjectTarget(t.id),
                syncing
              )
            )}
          </div>

          <div className="pt-1">
            <button
              type="button"
              onClick={() => setShowAllTargets((v) => !v)}
              className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
            >
              {showAllTargets ? (
                <ChevronUp className="size-3" />
              ) : (
                <ChevronDown className="size-3" />
              )}
              <span>
                {showAllTargets
                  ? '收起全部生态目录'
                  : `展开全部 ${agentTargets.length} 家支持的 Agent 目录（Windsurf / Cursor / Trae / Kiro / Lingma 等）`}
              </span>
            </button>

            {showAllTargets && (
              <div className="mt-2 space-y-2">
                <div className="relative w-60">
                  <Search className="pointer-events-none absolute top-2 left-2.5 size-3.5 text-muted-foreground" />
                  <Input
                    value={targetQuery}
                    onChange={(e) => setTargetQuery(e.target.value)}
                    placeholder="过滤 Agent 名称或路径…"
                    className="h-7 pl-8 text-xs"
                  />
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {extraTargets.map((t) =>
                    renderTargetChip(
                      t,
                      projectTargets.includes(t.id),
                      () => void handleToggleProjectTarget(t.id),
                      syncing
                    )
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </section>

      {/* 区块 1：Sevo 托管工作流 Skills（唯一真源） */}
      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <div className="space-y-0.5">
            <h3 className="text-[13.5px] font-semibold text-foreground">
              托管工作流 Skills（{workflowSkills.length}）
            </h3>
            <p className="text-[12px] text-muted-foreground">
              在此编辑唯一真源，保存即自动同步到所选全部 Agent；解除托管只移除标记、保留原文件。
            </p>
          </div>
          {hub?.canonicalDir && (
            <Button variant="ghost" size="sm" onClick={() => void handleRevealDir(hub.canonicalDir)}>
              <FolderOpen className="size-3.5" strokeWidth={1.75} />
              <span>打开真源目录</span>
            </Button>
          )}
        </div>

        <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          {workflowSkills.length === 0 ? (
            <div className="px-4 py-7 text-center text-xs text-muted-foreground">
              暂无已托管的工作流 Skill。你可以点击下方「一键收编」收编本机存量 Skill，或点右上角「新建工作流 Skill」。
            </div>
          ) : (
            <ul className="divide-y divide-border/60">
              {workflowSkills.map((skill) => (
                <li
                  key={skill.slug}
                  className="flex flex-wrap items-start justify-between gap-3 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <FileCode2
                        className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                        strokeWidth={1.8}
                      />
                      <span className="font-mono text-[13px] font-semibold text-foreground">
                        {skill.slug}
                      </span>
                      {skill.name !== skill.slug && (
                        <span className="text-xs text-muted-foreground">({skill.name})</span>
                      )}
                      {skill.extraFilesCount > 0 && (
                        <Badge color="zinc">含 {skill.extraFilesCount} 个附属文件</Badge>
                      )}
                      {skill.hasDrift && <Badge color="amber">有镜像漂移/待同步</Badge>}
                    </div>

                    {skill.description && (
                      <p className="text-[12px] text-muted-foreground">{skill.description}</p>
                    )}

                    <div className="flex flex-wrap items-center gap-1.5">
                      {skill.targetStatuses.map((ts) => (
                        <span
                          key={ts.agentId}
                          title={`${ts.skillsDir} · 状态: ${ts.status}`}
                          className={clsx(
                            'inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[10.5px] font-medium',
                            ts.status === 'synced'
                              ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400'
                              : 'bg-amber-500/12 text-amber-800 dark:text-amber-300'
                          )}
                        >
                          {ts.status === 'synced' ? (
                            <CheckCircle2 className="size-2.5" />
                          ) : (
                            <AlertTriangle className="size-2.5" />
                          )}
                          <span>{ts.agentLabel}</span>
                        </span>
                      ))}
                      <span className="font-mono text-[10.5px] text-muted-foreground">
                        {skill.lineCount} 行 · 更新于 {skill.updatedAt || '刚刚'}
                      </span>
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1">
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busyKey === `read:${skill.slug}`}
                      onClick={() => void openExistingSkillEditor(skill)}
                    >
                      <Pencil className="size-3.5" strokeWidth={1.75} />
                      <span>编辑</span>
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busyKey === `release:${skill.slug}`}
                      onClick={() => void handleReleaseSkill(skill)}
                      title="仅移除托管标记，各 Agent 目录内文件完好保留"
                    >
                      <Unlink className="size-3.5" strokeWidth={1.75} />
                      <span>解除托管</span>
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>

      {/* 区块 2：本机未托管 Skills 全机盘点（一键收编进真源） */}
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="space-y-0.5">
            <div className="flex items-center gap-2">
              <h3 className="text-[13.5px] font-semibold text-foreground">
                本机散落 / 未托管 Skills 盘点（{unmanagedSkills.length}）
              </h3>
              {driftCount > 0 && <Badge color="amber">{driftCount} 项存在版本漂移</Badge>}
            </div>
            <p className="text-[12px] text-muted-foreground">
              自动扫描全生态 26+ 目录（含 ~/.codex/skills、~/.agents/skills、~/.claude/skills 等）。点「一键收编」会先备份并拷入真源，原位置转交托管不删除文件。
            </p>
          </div>
          <Button variant="ghost" size="sm" onClick={() => void refreshHub()}>
            <RefreshCw className="size-3.5" strokeWidth={1.8} />
            <span>重新盘点</span>
          </Button>
        </div>

        <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          {unmanagedSkills.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-muted-foreground">
              全机暂未发现散落的未托管 Skill（或已全部收编至 Sevo 真源）。
            </div>
          ) : (
            <ul className="divide-y divide-border/60">
              {unmanagedSkills.map((grp) => (
                <li
                  key={grp.slug}
                  className="flex flex-wrap items-start justify-between gap-3 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Archive className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.75} />
                      <span className="font-mono text-[13px] font-semibold text-foreground">
                        {grp.slug}
                      </span>
                      {grp.hasDrift ? (
                        <Badge color="amber">多处同名 · 内容漂移</Badge>
                      ) : grp.hasDuplicate ? (
                        <Badge color="zinc">多处重复副本</Badge>
                      ) : (
                        <Badge color="zinc">单处散落</Badge>
                      )}
                    </div>

                    {grp.description && (
                      <p className="text-[12px] text-muted-foreground">{grp.description}</p>
                    )}

                    <div className="space-y-1">
                      {grp.locations.map((loc) => (
                        <div
                          key={loc.dirPath}
                          className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground"
                        >
                          <span className="rounded bg-muted px-1.5 py-0.5 font-medium text-foreground">
                            {loc.agentLabels.join(' / ')}
                          </span>
                          <code className="truncate font-mono text-[10.5px]">{loc.dirPath}</code>
                          <span className="tabular-nums">
                            ({loc.lineCount} 行
                            {loc.extraFilesCount > 0 ? ` + ${loc.extraFilesCount} 附属文件` : ''})
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>

                  <div className="shrink-0">
                    <Button variant="outline" size="sm" onClick={() => openAdoptModal(grp)}>
                      <ShieldCheck className="size-3.5" strokeWidth={1.8} />
                      <span>一键收编托管</span>
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>

      {/* 区块 3：自动编译的项目知识索引（sevo-*） */}
      <section className="rounded-xl border border-border/70 bg-card p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <button
          type="button"
          onClick={() => setShowProjectIndexes((v) => !v)}
          className="flex w-full cursor-pointer items-center justify-between text-left"
        >
          <div className="flex items-center gap-2">
            <Layers className="size-4 text-muted-foreground" strokeWidth={1.75} />
            <span className="text-[13.5px] font-semibold text-foreground">
              项目知识索引（自动编译 sevo-* · {projectIndexSkills.length} 个项目）
            </span>
          </div>
          {showProjectIndexes ? (
            <ChevronUp className="size-4 text-muted-foreground" />
          ) : (
            <ChevronDown className="size-4 text-muted-foreground" />
          )}
        </button>

        {showProjectIndexes && (
          <div className="mt-3">
            {projectIndexSkills.length === 0 ? (
              <div className="py-3 text-xs text-muted-foreground">
                暂无已编译的项目知识索引，开启上方「自动编译同步」并点击「全部多端同步」即可生成。
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {projectIndexSkills.map((item) => (
                  <button
                    key={item.skillName}
                    type="button"
                    onClick={() => onOpenKnowledge(item.project)}
                    className="flex cursor-pointer items-center justify-between gap-2 rounded-lg border border-border/60 bg-muted/15 px-3 py-2 text-left transition-colors hover:bg-muted/35"
                  >
                    <div className="min-w-0">
                      <div className="truncate text-xs font-medium text-foreground">
                        {item.project}
                      </div>
                      <div className="truncate font-mono text-[10.5px] text-muted-foreground">
                        {item.skillName}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-2 text-[11px] tabular-nums text-muted-foreground">
                      <span>{item.noteCount} 篇</span>
                      {item.pinnedCount > 0 && (
                        <span className="inline-flex items-center gap-0.5 text-amber-600 dark:text-amber-400">
                          <Pin className="size-2.5" />
                          {item.pinnedCount}
                        </span>
                      )}
                    </div>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </section>

      {/* 一键收编确认弹窗 */}
      <Dialog
        open={Boolean(adoptGroup)}
        onClose={() => !adopting && setAdoptGroup(null)}
        size="md"
      >
        <DialogTitle>收编「{adoptGroup?.slug}」为统一真源</DialogTitle>
        <DialogDescription>
          将完整复制该目录（含附属脚本）到 ~/.sevo/skills/{adoptGroup?.slug}，并在原位置打上托管标记（不删除原文件），随后同步至勾选的目标 Agent。
        </DialogDescription>

        <DialogBody className="space-y-3.5">
          {adoptGroup && adoptGroup.locations.length > 1 && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium text-foreground">
                检测到多处副本，请选择以哪一份作为真源基准：
              </label>
              <div className="space-y-1.5">
                {adoptGroup.locations.map((loc) => (
                  <label
                    key={loc.dirPath}
                    className={clsx(
                      'flex cursor-pointer items-start gap-2 rounded-lg border p-2.5 text-xs transition-colors',
                      adoptSourcePath === loc.dirPath
                        ? 'border-emerald-500/60 bg-emerald-500/[0.06]'
                        : 'border-border/70 bg-muted/15'
                    )}
                  >
                    <input
                      type="radio"
                      name="adopt_source"
                      checked={adoptSourcePath === loc.dirPath}
                      onChange={() => setAdoptSourcePath(loc.dirPath)}
                      className="mt-0.5"
                    />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="font-medium text-foreground">
                        {loc.agentLabels.join(' / ')} · {loc.lineCount} 行
                      </div>
                      <div className="truncate font-mono text-[10.5px] text-muted-foreground">
                        {loc.dirPath}
                      </div>
                    </div>
                  </label>
                ))}
              </div>
            </div>
          )}

          <div className="space-y-1.5">
            <label className="text-xs font-medium text-foreground">
              收编后自动镜像同步到以下 Agent 目录：
            </label>
            <div className="flex max-h-40 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-border/50 bg-muted/15 p-2">
              {agentTargets.map((t) =>
                renderTargetChip(t, adoptTargets.includes(t.id), () =>
                  setAdoptTargets((prev) =>
                    prev.includes(t.id) ? prev.filter((x) => x !== t.id) : [...prev, t.id]
                  )
                )
              )}
            </div>
          </div>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" disabled={adopting} onClick={() => setAdoptGroup(null)}>
            取消
          </Button>
          <Button variant="default" disabled={adopting} onClick={() => void handleConfirmAdopt()}>
            {adopting && <Loader2 className="size-3.5 animate-spin" />}
            <span>确认收编并同步</span>
          </Button>
        </DialogActions>
      </Dialog>

      {/* 新建 / 编辑工作流 Skill 弹窗 */}
      <Dialog open={editorOpen} onClose={() => !savingSkill && setEditorOpen(false)} size="lg">
        <DialogTitle>
          {editingExisting ? `编辑工作流 Skill · ${editSlug}` : '新建工作流 Skill'}
        </DialogTitle>
        <DialogDescription>
          保存后立即写入 ~/.sevo/skills/ 真源并镜像同步到所有勾选的 Agent。
        </DialogDescription>

        <DialogBody className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">Skill 标识（目录名 slug）</label>
              <Input
                value={editSlug}
                disabled={editingExisting}
                onChange={(e) => setEditSlug(e.target.value)}
                placeholder="例如 release-desktop"
                className="font-mono text-xs"
              />
            </div>
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">触发简介（若正文无 frontmatter 自动写入）</label>
              <Input
                value={editDesc}
                onChange={(e) => setEditDesc(e.target.value)}
                placeholder="一句话描述适用触发场景"
              />
            </div>
          </div>

          {editExtraFiles.length > 0 && (
            <div className="rounded-lg bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
              随同同步的附属文件：{editExtraFiles.join('、')}
            </div>
          )}

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">SKILL.md 正文</label>
            <textarea
              rows={12}
              value={editContent}
              onChange={(e) => setEditContent(e.target.value)}
              className="w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-xs leading-relaxed text-foreground shadow-2xs outline-none transition-colors focus:border-ring focus:ring-2 focus:ring-ring/20"
            />
          </div>

          <div className="space-y-1.5">
            <label className="text-xs font-medium text-foreground">同步分发目标 Agent</label>
            <div className="flex max-h-32 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-border/50 bg-muted/15 p-2">
              {agentTargets.map((t) =>
                renderTargetChip(t, editTargets.includes(t.id), () =>
                  setEditTargets((prev) =>
                    prev.includes(t.id) ? prev.filter((x) => x !== t.id) : [...prev, t.id]
                  )
                )
              )}
            </div>
          </div>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" disabled={savingSkill} onClick={() => setEditorOpen(false)}>
            取消
          </Button>
          <Button variant="default" disabled={savingSkill} onClick={() => void handleSaveSkill()}>
            {savingSkill && <Loader2 className="size-3.5 animate-spin" />}
            <span>保存并同步</span>
          </Button>
        </DialogActions>
      </Dialog>

      {/* 从近期经验总结工作流 Skill 弹窗 */}
      <Dialog
        open={synthOpen}
        onClose={() => {
          if (!synthesizing) setSynthOpen(false)
        }}
        size="md"
      >
        <DialogTitle>从近期经验总结工作流 Skill</DialogTitle>
        <DialogDescription>
          由总编模型审视近期笔记与实战避坑线索，仅当沉淀出可复用的多步骤 SOP（≥3 步）时才会生成工作流 Skill 提案，并进入「待处理 → 提案」等待你确认后落盘并多端同步。
        </DialogDescription>
        <DialogBody className="space-y-3">
          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">参考范围（可选）</label>
            <select
              value={synthProject}
              onChange={(e) => setSynthProject(e.target.value)}
              disabled={synthesizing}
              className="h-9 w-full rounded-lg border border-input bg-background px-3 text-xs text-foreground shadow-2xs outline-none transition-colors focus:border-ring focus:ring-2 focus:ring-ring/20"
            >
              <option value="">全部项目近期经验</option>
              {projects.map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </select>
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">
              期望聚焦的流程主题（可选）
            </label>
            <Input
              value={synthFocus}
              onChange={(e) => setSynthFocus(e.target.value)}
              disabled={synthesizing}
              placeholder="例如：桌面端打包发布检查、后端数据库迁移 SOP、前端性能排查"
            />
          </div>
        </DialogBody>
        <DialogActions>
          <Button variant="ghost" disabled={synthesizing} onClick={() => setSynthOpen(false)}>
            取消
          </Button>
          <Button
            variant="default"
            disabled={synthesizing}
            onClick={() => void handleSynthesizeSkill()}
          >
            {synthesizing ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Sparkles className="size-3.5" strokeWidth={1.8} />
            )}
            <span>{synthesizing ? '总编总结中…' : '生成 Skill 提案'}</span>
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
