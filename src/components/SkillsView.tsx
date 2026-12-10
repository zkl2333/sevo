import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  Eye,
  FileCode2,
  FolderOpen,
  Layers,
  Loader2,
  Lock,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Share2,
  ShieldCheck,
  SlidersHorizontal,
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
  SkillTargetSyncStatus,
  WorkflowSkillDetail,
} from '../types'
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
import { Heading, Subheading } from './ui/heading'
import { Input } from './ui/input'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'
import { HelpTip } from './ui/tooltip'

export type SkillsSubTab = 'workflow' | 'unmanaged' | 'indexes'

interface SkillsViewProps {
  projectIndexEnabled: boolean
  projectIndexBusy: boolean
  projects?: string[]
  initialSkillSlug?: string | null
  onInitialSkillConsumed?: () => void
  onToggleProjectIndex: (enabled: boolean) => void
  onOpenKnowledge: (project?: string) => void
  onProposalCreated?: () => void
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
  aiBusy?: boolean
  aiBusyLabel?: string
  synthesizingSkillKey?: string | null
  onSynthesizeSkill?: (options: {
    key: string
    project?: string
    focusHint?: string
  }) => Promise<boolean>
}

const NEW_SKILL_TEMPLATE = `---
name: my-workflow
description: "描述何时触发该工作流 Skill"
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

function stripYamlFrontmatter(raw: string): string {
  const normalized = raw.replace(/\r\n/g, '\n')
  const match = /^---\n[\s\S]*?\n---\n*/.exec(normalized)
  return match ? normalized.slice(match[0].length).trimStart() : raw
}

export function SkillsView({
  projectIndexEnabled,
  projectIndexBusy,
  projects = [],
  initialSkillSlug = null,
  onInitialSkillConsumed,
  onToggleProjectIndex,
  onOpenKnowledge,
  onProposalCreated,
  onNotify,
  aiBusy = false,
  aiBusyLabel = '',
  synthesizingSkillKey = null,
  onSynthesizeSkill,
}: SkillsViewProps) {
  const [hub, setHub] = useState<SkillHubState | null>(null)
  const [loading, setLoading] = useState(true)
  const [activeTab, setActiveTab] = useState<SkillsSubTab>('workflow')
  const [syncing, setSyncing] = useState(false)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const [showAllTargets, setShowAllTargets] = useState(false)
  const [targetQuery, setTargetQuery] = useState('')

  // 只读预览弹窗状态
  const [previewSkill, setPreviewSkill] = useState<WorkflowSkillDetail | null>(null)

  // 一键收编 / 外部跨端分发弹窗状态
  const [adoptGroup, setAdoptGroup] = useState<DiscoveredSkillGroup | null>(null)
  const [adoptMode, setAdoptMode] = useState<'readonly' | 'adopt'>('readonly')
  const [adoptSourcePath, setAdoptSourcePath] = useState('')
  const [adoptRepoUrl, setAdoptRepoUrl] = useState('')
  const [adoptTargets, setAdoptTargets] = useState<string[]>([])
  const [adopting, setAdopting] = useState(false)
  const [adoptPreviewHash, setAdoptPreviewHash] = useState<string | null>(null)
  const [showAllAdoptTargets, setShowAllAdoptTargets] = useState(false)

  // 外部只读 / 分发设置弹窗状态
  const [distSkill, setDistSkill] = useState<ManagedWorkflowSkill | null>(null)
  const [distReadOnly, setDistReadOnly] = useState(true)
  const [distRepoUrl, setDistRepoUrl] = useState('')
  const [distTargets, setDistTargets] = useState<string[]>([])
  const [distShowAllTargets, setDistShowAllTargets] = useState(false)
  const [savingDist, setSavingDist] = useState(false)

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
  const [localSynthesizing, setLocalSynthesizing] = useState(false)
  const synthesizing = localSynthesizing || synthesizingSkillKey === 'skills-view'
  const synthBlocked = synthesizing || aiBusy

  const refreshHub = useCallback(async () => {
    try {
      const next = await api.getSkillHubState()
      setHub(next)
    } catch (err) {
      onNotify(
        `读取 Skills 失败：${err instanceof Error ? err.message : String(err)}`,
        'error'
      )
    } finally {
      setLoading(false)
    }
  }, [onNotify])

  useEffect(() => {
    void refreshHub()
  }, [refreshHub])

  const openSkillPreviewBySlug = useCallback(
    async (slug: string) => {
      setBusyKey(`preview:${slug}`)
      try {
        const detail = await api.readWorkflowSkill(slug)
        setPreviewSkill(detail)
      } catch (err) {
        onNotify(err instanceof Error ? err.message : String(err), 'error')
      } finally {
        setBusyKey(null)
      }
    },
    [onNotify]
  )

  useEffect(() => {
    if (!hub || !initialSkillSlug) return
    const targetSlug = initialSkillSlug.trim()
    if (!targetSlug) {
      onInitialSkillConsumed?.()
      return
    }
    const managedMatch = hub.workflowSkills.find((s) => s.slug === targetSlug)
    if (managedMatch) {
      setActiveTab('workflow')
      onInitialSkillConsumed?.()
      void openSkillPreviewBySlug(managedMatch.slug)
      return
    }
    const unmanagedMatch = hub.unmanagedSkills.find((u) => u.slug === targetSlug)
    if (unmanagedMatch) {
      setActiveTab('unmanaged')
    }
    onInitialSkillConsumed?.()
  }, [hub, initialSkillSlug, onInitialSkillConsumed, openSkillPreviewBySlug])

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

  const previewSkillMeta = useMemo(
    () => (previewSkill ? workflowSkills.find((s) => s.slug === previewSkill.slug) ?? null : null),
    [previewSkill, workflowSkills]
  )

  const agentLabelMap = useMemo(() => {
    const map = new Map<string, string>()
    for (const target of agentTargets) {
      map.set(target.id, target.label)
    }
    return map
  }, [agentTargets])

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
          `多端同步完成：覆盖 ${res.syncedDirs.length} 个目录，工作流镜像 ${res.workflowMirrorsWritten} 份，项目索引 ${res.projectIndexSynced} 篇`,
          'success'
        )
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncing(false)
    }
  }

  const adoptVersionGroups = useMemo(() => {
    if (!adoptGroup) return []
    const byHash = new Map<
      string,
      {
        hash: string
        primaryLoc: DiscoveredSkillLocation
        locations: DiscoveredSkillLocation[]
        agentLabels: string[]
        lineCount: number
        extraFilesCount: number
        updatedAt: string
        preview: string
      }
    >()
    for (const loc of adoptGroup.locations) {
      const key = loc.contentHash || loc.dirPath
      const existing = byHash.get(key)
      if (!existing) {
        byHash.set(key, {
          hash: key,
          primaryLoc: loc,
          locations: [loc],
          agentLabels: [...loc.agentLabels],
          lineCount: loc.lineCount,
          extraFilesCount: loc.extraFilesCount,
          updatedAt: loc.updatedAt || '',
          preview: loc.preview || '',
        })
      } else {
        existing.locations.push(loc)
        for (const lbl of loc.agentLabels) {
          if (!existing.agentLabels.includes(lbl)) existing.agentLabels.push(lbl)
        }
        if ((loc.updatedAt || '') > existing.updatedAt) {
          existing.updatedAt = loc.updatedAt || ''
          existing.primaryLoc = loc
        }
        if (!existing.preview && loc.preview) {
          existing.preview = loc.preview
        }
      }
    }
    return Array.from(byHash.values()).sort((a, b) => {
      if (a.updatedAt !== b.updatedAt) return b.updatedAt.localeCompare(a.updatedAt)
      if (a.lineCount !== b.lineCount) return b.lineCount - a.lineCount
      return b.locations.length - a.locations.length
    })
  }, [adoptGroup])

  const openAdoptModal = (group: DiscoveredSkillGroup) => {
    const sorted = [...group.locations].sort((a, b) => {
      const ta = a.updatedAt || ''
      const tb = b.updatedAt || ''
      if (ta !== tb) return tb.localeCompare(ta)
      return b.lineCount - a.lineCount
    })
    const bestLoc: DiscoveredSkillLocation | undefined = sorted[0]
    setAdoptGroup(group)
    setAdoptMode('readonly')
    setAdoptSourcePath(bestLoc?.dirPath ?? '')
    setAdoptRepoUrl(group.origin?.repoUrl ?? '')
    setAdoptPreviewHash(null)
    setShowAllAdoptTargets(false)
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
    const isReadOnly = adoptMode === 'readonly'
    const cleanRepoUrl = isReadOnly ? adoptRepoUrl.trim() : ''
    if (
      cleanRepoUrl &&
      !cleanRepoUrl.startsWith('http://') &&
      !cleanRepoUrl.startsWith('https://')
    ) {
      onNotify('官方仓库链接仅支持 http:// 或 https:// 协议', 'error')
      return
    }
    setAdopting(true)
    try {
      const next = await api.adoptSkill({
        slug: adoptGroup.slug,
        sourceDirPath: adoptSourcePath,
        targetAgents: adoptTargets,
        readOnly: isReadOnly,
        repoUrl: cleanRepoUrl,
      })
      setHub(next)
      setAdoptGroup(null)
      onNotify(
        isReadOnly
          ? `已开启「${adoptGroup.slug}」外部只读单向分发，覆盖 ${adoptTargets.length} 个 Harness`
          : `已收编「${adoptGroup.slug}」并镜像同步到 ${adoptTargets.length} 个 Harness`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setAdopting(false)
    }
  }

  const openDistributionModal = (skill: ManagedWorkflowSkill, forceReadOnly?: boolean) => {
    setPreviewSkill(null)
    setEditorOpen(false)
    setDistSkill(skill)
    setDistReadOnly(forceReadOnly ?? (skill.readOnly || Boolean(skill.origin?.isExternal)))
    setDistRepoUrl(skill.origin?.repoUrl ?? '')
    setDistTargets([...skill.targetAgents])
    setDistShowAllTargets(false)
  }

  const handleSaveDistribution = async () => {
    if (!distSkill) return
    const cleanRepoUrl = distRepoUrl.trim()
    if (
      cleanRepoUrl &&
      !cleanRepoUrl.startsWith('http://') &&
      !cleanRepoUrl.startsWith('https://')
    ) {
      onNotify('官方仓库链接仅支持 http:// 或 https:// 协议', 'error')
      return
    }
    setSavingDist(true)
    try {
      const next = await api.updateWorkflowSkillDistribution({
        slug: distSkill.slug,
        enabled: distSkill.enabled,
        targetAgents: distTargets,
        readOnly: distReadOnly,
        repoUrl: cleanRepoUrl,
      })
      setHub(next)
      setDistSkill(null)
      onNotify(
        distReadOnly
          ? `已更新「${distSkill.slug}」外部只读分发设置并完成同步`
          : `已将「${distSkill.slug}」转为自有工作流并完成同步`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingDist(false)
    }
  }

  const handleOpenRepoUrl = async (url: string) => {
    try {
      await api.openExternalUrl(url)
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleUpdateExternalSkill = async (slug: string, sourceDirPath?: string) => {
    setBusyKey(`update:${slug}`)
    try {
      const res = await api.updateExternalWorkflowSkill({
        slug,
        sourceDirPath,
      })
      setHub(res.state)
      if (previewSkill?.slug === slug) {
        try {
          const detail = await api.readWorkflowSkill(slug)
          setPreviewSkill(detail)
        } catch {
          // 忽略预览刷新异常，保留更新结果反馈
        }
      }
      onNotify(res.message, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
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

  const openEditorFromDetail = (detail: WorkflowSkillDetail) => {
    setEditingExisting(true)
    setEditSlug(detail.slug)
    setEditName(detail.name)
    setEditDesc(detail.description)
    setEditContent(detail.content)
    setEditExtraFiles(detail.extraFiles)
    setEditTargets([...detail.targetAgents])
    setPreviewSkill(null)
    setEditorOpen(true)
  }

  const openExistingSkillEditor = async (skill: ManagedWorkflowSkill) => {
    setBusyKey(`read:${skill.slug}`)
    try {
      const detail = await api.readWorkflowSkill(skill.slug)
      openEditorFromDetail(detail)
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
      onNotify(`已保存工作流 Skill「${editSlug.trim()}」并同步到目标 Harness`, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingSkill(false)
    }
  }

  const handleReleaseSkill = async (skill: ManagedWorkflowSkill) => {
    const isExternal = skill.readOnly || Boolean(skill.origin?.isExternal)
    setBusyKey(`release:${skill.slug}`)
    try {
      const next = await api.releaseWorkflowSkill(skill.slug, false)
      setHub(next)
      onNotify(
        isExternal
          ? `已停止「${skill.slug}」单向分发，外部源目录与各 Harness 文件均已原样保留`
          : `已解除「${skill.slug}」托管标记，各 Harness 目录内文件已原样保留`,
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
    if (synthBlocked) return
    if (onSynthesizeSkill) {
      const ok = await onSynthesizeSkill({
        key: 'skills-view',
        project: synthProject.trim() || undefined,
        focusHint: synthFocus.trim() || undefined,
      })
      if (ok) {
        setSynthOpen(false)
        setSynthFocus('')
        onProposalCreated?.()
      }
      return
    }
    setLocalSynthesizing(true)
    try {
      const res = await api.synthesizeWorkflowSkill({
        project: synthProject.trim() || undefined,
        focusHint: synthFocus.trim() || undefined,
      })
      setSynthOpen(false)
      setSynthFocus('')
      onProposalCreated?.()
      onNotify(
        `已生成工作流 Skill 提案《${res.title}》，请前往「待处理」审阅批准后落盘同步`,
        'success'
      )
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setLocalSynthesizing(false)
    }
  }

  const renderRepoLink = (url: string) => (
    <button
      type="button"
      title={url}
      onClick={(e) => {
        e.stopPropagation()
        void handleOpenRepoUrl(url)
      }}
      className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border/70 bg-muted/40 px-1.5 py-[2.5px] text-[11px] leading-none font-medium text-muted-foreground transition-colors hover:border-foreground/25 hover:bg-muted hover:text-foreground"
    >
      <ExternalLink className="size-3 shrink-0" strokeWidth={1.75} />
      <span>官方仓库</span>
    </button>
  )

  const renderTargetStatusChip = (ts: SkillTargetSyncStatus) => {
    const isSource = ts.status === 'source'
    const isSynced = ts.status === 'synced'
    const statusLabel = isSource
      ? '外部只读源目录'
      : isSynced
        ? '已同步'
        : ts.status === 'drifted'
          ? '镜像落后'
          : ts.status === 'conflict'
            ? '目标存在未托管同名目录'
            : '尚未同步'
    return (
      <span
        key={ts.agentId}
        title={`${ts.skillsDir} · ${statusLabel}`}
        className={clsx(
          'inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[10.5px] font-medium',
          isSource
            ? 'bg-sky-500/12 text-sky-700 dark:bg-sky-500/15 dark:text-sky-300'
            : isSynced
              ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400'
              : 'bg-amber-500/12 text-amber-800 dark:text-amber-300'
        )}
      >
        {isSource ? (
          <Lock className="size-2.5 shrink-0" />
        ) : isSynced ? (
          <CheckCircle2 className="size-2.5 shrink-0" />
        ) : (
          <AlertTriangle className="size-2.5 shrink-0" />
        )}
        <span>{ts.agentLabel}</span>
        {isSource && <span className="opacity-80">· 源目录</span>}
      </span>
    )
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

  const driftCount = unmanagedSkills.filter((u) => u.hasDrift).length
  const synthProjectOptions = useMemo(
    () => [
      { value: '', label: '全部项目近期经验' },
      ...projects.map((p) => ({ value: p, label: p })),
    ],
    [projects]
  )

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>Skills</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            统一管理跨 Harness 可复用的工作流 Skill、存量收编与项目知识索引。
          </p>
        </div>

        <div className="flex flex-wrap shrink-0 items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={synthBlocked}
            title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
            onClick={() => setSynthOpen(true)}
          >
            {synthBlocked ? (
              <Loader2 className="size-3.5 animate-spin text-amber-500" strokeWidth={1.8} />
            ) : (
              <Sparkles className="size-3.5 text-amber-500" strokeWidth={1.8} />
            )}
            <span>
              {synthesizing
                ? '总编总结中…'
                : aiBusy
                  ? '后台运行中…'
                  : '从经验总结 Skill'}
            </span>
          </Button>

          <Button variant="outline" size="sm" onClick={openNewSkillEditor}>
            <Plus className="size-3.5" strokeWidth={1.8} />
            <span>新建 Skill</span>
          </Button>

          <Button
            variant="default"
            size="sm"
            disabled={syncing || loading}
            onClick={() => void handleSyncAll()}
          >
            <RefreshCw
              className={clsx('size-3.5', syncing && 'animate-spin')}
              strokeWidth={1.8}
            />
            <span>{syncing ? '多端同步中…' : '全部多端同步'}</span>
          </Button>
        </div>
      </header>

      {/* 顶部紧凑分段切换器 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="Skills 分类"
          className="inline-flex items-center rounded-lg bg-muted p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'workflow'}
            onClick={() => setActiveTab('workflow')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeTab === 'workflow'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <FileCode2 className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>托管工作流</span>
            <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
              {workflowSkills.length}
            </span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'unmanaged'}
            onClick={() => setActiveTab('unmanaged')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeTab === 'unmanaged'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Archive className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>未托管发现</span>
            <span
              className={clsx(
                'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none font-medium tabular-nums',
                unmanagedSkills.length > 0
                  ? 'bg-amber-500/20 text-amber-800 dark:text-amber-300'
                  : 'bg-secondary text-muted-foreground'
              )}
            >
              {unmanagedSkills.length}
            </span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'indexes'}
            onClick={() => setActiveTab('indexes')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeTab === 'indexes'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Layers className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目索引与分发</span>
            <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
              {projectIndexSkills.length}
            </span>
          </button>
        </div>

        {hub?.lastSyncedAt && (
          <span className="text-xs leading-none tabular-nums text-muted-foreground">
            上次同步：{hub.lastSyncedAt}
          </span>
        )}
      </div>

      {loading && !hub ? (
        <div className="flex items-center justify-center gap-2 rounded-xl border border-border bg-card py-12 text-xs text-muted-foreground shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <Loader2 className="size-4 animate-spin" strokeWidth={1.75} />
          <span>正在盘点本机 Harness Skills 目录…</span>
        </div>
      ) : (
        <>
          {/* Tab 1：托管工作流 */}
          {activeTab === 'workflow' && (
            <section className="space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Subheading className="text-[13.5px]">托管工作流 Skills</Subheading>
                  <Badge tone="zinc" className="tabular-nums">
                    {workflowSkills.length}
                  </Badge>
                  <HelpTip
                    content={`真源目录：${hub?.canonicalDir || '~/.sevo/skills'}。点击任意 Skill 可预览全文；编辑真源后自动镜像至所选 Harness，解除托管仅移除托管标记而不删除原文件。`}
                  />
                </div>
                {hub?.canonicalDir && (
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => void handleRevealDir(hub.canonicalDir)}
                  >
                    <FolderOpen className="size-3.5" strokeWidth={1.75} />
                    <span>打开真源目录</span>
                  </Button>
                )}
              </div>

              <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                {workflowSkills.length === 0 ? (
                  <div className="px-4 py-10 text-center text-xs text-muted-foreground">
                    暂无已托管的工作流 Skill，可从「未托管发现」一键收编，或点击右上角「新建 Skill」。
                  </div>
                ) : (
                  <ul className="divide-y divide-border/60">
                    {workflowSkills.map((skill) => {
                      const isPreviewLoading = busyKey === `preview:${skill.slug}`
                      const isUpdating = busyKey === `update:${skill.slug}`
                      const isExternal = skill.readOnly || Boolean(skill.origin?.isExternal)
                      const externalLabel = skill.origin?.sourceLabel || '外部维护'
                      const repoUrl = skill.origin?.repoUrl || ''
                      const canUpdate = Boolean(skill.origin?.canUpdate) && !skill.sourceMissing
                      return (
                        <li
                          key={skill.slug}
                          className="flex flex-wrap items-start justify-between gap-3 px-4 py-3.5 transition-colors hover:bg-muted/20"
                        >
                          <div className="min-w-0 flex-1 space-y-1.5">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <FileCode2
                                className={clsx(
                                  'size-3.5 shrink-0',
                                  isExternal
                                    ? 'text-sky-600 dark:text-sky-400'
                                    : 'text-emerald-600 dark:text-emerald-400'
                                )}
                                strokeWidth={1.8}
                              />
                              <button
                                type="button"
                                disabled={isPreviewLoading}
                                onClick={() => void openSkillPreviewBySlug(skill.slug)}
                                className="cursor-pointer font-mono text-[13px] font-semibold text-foreground transition-colors hover:text-emerald-700 hover:underline dark:hover:text-emerald-400"
                              >
                                {skill.slug}
                              </button>
                              {skill.name && skill.name !== skill.slug && (
                                <span className="text-xs text-muted-foreground">{skill.name}</span>
                              )}
                              {isExternal && <Badge tone="sky">{externalLabel}</Badge>}
                              {isExternal && repoUrl && renderRepoLink(repoUrl)}
                              {skill.sourceMissing && <Badge tone="amber">外部源目录缺失</Badge>}
                              {skill.extraFilesCount > 0 && (
                                <Badge tone="zinc">含 {skill.extraFilesCount} 个附属文件</Badge>
                              )}
                              {skill.hasDrift && <Badge tone="amber">镜像待同步</Badge>}
                            </div>

                            {skill.description && (
                              <p className="text-[12px] leading-5 text-muted-foreground">
                                {skill.description}
                              </p>
                            )}

                            <div className="flex flex-wrap items-center gap-1.5">
                              {skill.targetStatuses.map((ts) => renderTargetStatusChip(ts))}
                              <span className="font-mono text-[10.5px] tabular-nums text-muted-foreground">
                                {skill.sourceMissing
                                  ? `更新于 ${skill.updatedAt || '刚刚'}`
                                  : `${skill.lineCount} 行 · 更新于 ${skill.updatedAt || '刚刚'}`}
                              </span>
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1">
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={isPreviewLoading}
                              onClick={() => void openSkillPreviewBySlug(skill.slug)}
                            >
                              {isPreviewLoading ? (
                                <Loader2 className="size-3.5 animate-spin" strokeWidth={1.8} />
                              ) : (
                                <Eye className="size-3.5" strokeWidth={1.75} />
                              )}
                              <span>查看</span>
                            </Button>
                            {isExternal ? (
                              <>
                                {canUpdate && (
                                  <Button
                                    variant="ghost"
                                    size="sm"
                                    disabled={isUpdating}
                                    onClick={() => void handleUpdateExternalSkill(skill.slug)}
                                    title="拉取外部最新版本并同步至已勾选的 Harness"
                                  >
                                    <RefreshCw
                                      className={clsx('size-3.5', isUpdating && 'animate-spin')}
                                      strokeWidth={1.75}
                                    />
                                    <span>{isUpdating ? '更新中…' : '更新'}</span>
                                  </Button>
                                )}
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  onClick={() => openDistributionModal(skill)}
                                >
                                  <SlidersHorizontal className="size-3.5" strokeWidth={1.75} />
                                  <span>分发设置</span>
                                </Button>
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={busyKey === `release:${skill.slug}`}
                                  onClick={() => void handleReleaseSkill(skill)}
                                  title="停止单向分发并移除镜像标记，外部源目录与各 Harness 文件均保留"
                                >
                                  <Unlink className="size-3.5" strokeWidth={1.75} />
                                  <span>停止分发</span>
                                </Button>
                              </>
                            ) : (
                              <>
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
                                  title="仅移除托管标记，各 Harness 目录内文件完好保留"
                                >
                                  <Unlink className="size-3.5" strokeWidth={1.75} />
                                  <span>解除托管</span>
                                </Button>
                              </>
                            )}
                          </div>
                        </li>
                      )
                    })}
                  </ul>
                )}
              </div>
            </section>
          )}

          {/* Tab 2：未托管发现 */}
          {activeTab === 'unmanaged' && (
            <section className="space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Subheading className="text-[13.5px]">未托管发现</Subheading>
                  <Badge tone={unmanagedSkills.length > 0 ? 'amber' : 'zinc'} className="tabular-nums">
                    {unmanagedSkills.length}
                  </Badge>
                  <HelpTip content="自动盘点本机各 Harness 的 Skills 目录；收编时会先备份再转交托管，不删除原文件。" />
                  {driftCount > 0 && <Badge tone="amber">{driftCount} 项内容漂移</Badge>}
                </div>
                <Button variant="ghost" size="xs" onClick={() => void refreshHub()}>
                  <RefreshCw className="size-3.5" strokeWidth={1.8} />
                  <span>重新盘点</span>
                </Button>
              </div>

              <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                {unmanagedSkills.length === 0 ? (
                  <div className="px-4 py-10 text-center text-xs text-muted-foreground">
                    本机暂未发现散落的未托管 Skill。
                  </div>
                ) : (
                  <ul className="divide-y divide-border/60">
                    {unmanagedSkills.map((grp) => {
                      const isExternal = Boolean(grp.origin?.isExternal)
                      const externalLabel = grp.origin?.sourceLabel || '外部安装'
                      const repoUrl = grp.origin?.repoUrl || ''
                      const updatableLoc =
                        grp.locations.find((l) => l.origin?.canUpdate) ?? grp.locations[0]
                      const canUpdate = Boolean(grp.origin?.canUpdate) && Boolean(updatableLoc)
                      const isUpdating = busyKey === `update:${grp.slug}`
                      return (
                        <li
                          key={grp.slug}
                          className="flex flex-wrap items-start justify-between gap-3 px-4 py-3.5"
                        >
                          <div className="min-w-0 flex-1 space-y-1.5">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <Archive
                                className={clsx(
                                  'size-3.5 shrink-0',
                                  isExternal
                                    ? 'text-sky-600 dark:text-sky-400'
                                    : 'text-muted-foreground'
                                )}
                                strokeWidth={1.75}
                              />
                              <span className="font-mono text-[13px] font-semibold text-foreground">
                                {grp.slug}
                              </span>
                              {isExternal && <Badge tone="sky">{externalLabel}</Badge>}
                              {isExternal && repoUrl && renderRepoLink(repoUrl)}
                              {grp.hasDrift ? (
                                <Badge tone="amber">多处同名 · 内容漂移</Badge>
                              ) : grp.hasDuplicate ? (
                                <Badge tone="zinc">多处重复副本</Badge>
                              ) : !isExternal ? (
                                <Badge tone="zinc">单处散落</Badge>
                              ) : null}
                            </div>

                            {grp.description && (
                              <p className="text-[12px] leading-5 text-muted-foreground">
                                {grp.description}
                              </p>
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
                                  <code className="truncate font-mono text-[10.5px]">
                                    {loc.dirPath}
                                  </code>
                                  <span className="tabular-nums">
                                    {loc.lineCount} 行
                                    {loc.extraFilesCount > 0
                                      ? ` · ${loc.extraFilesCount} 个附属文件`
                                      : ''}
                                  </span>
                                </div>
                              ))}
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1.5">
                            {canUpdate && updatableLoc && (
                              <Button
                                variant="ghost"
                                size="sm"
                                disabled={isUpdating}
                                onClick={() =>
                                  void handleUpdateExternalSkill(grp.slug, updatableLoc.dirPath)
                                }
                                title="拉取外部最新版本"
                              >
                                <RefreshCw
                                  className={clsx('size-3.5', isUpdating && 'animate-spin')}
                                  strokeWidth={1.75}
                                />
                                <span>{isUpdating ? '更新中…' : '更新'}</span>
                              </Button>
                            )}
                            <Button variant="outline" size="sm" onClick={() => openAdoptModal(grp)}>
                              {isExternal ? (
                                <>
                                  <Share2 className="size-3.5" strokeWidth={1.8} />
                                  <span>只读分发</span>
                                </>
                              ) : (
                                <>
                                  <ShieldCheck className="size-3.5" strokeWidth={1.8} />
                                  <span>接入分发</span>
                                </>
                              )}
                            </Button>
                          </div>
                        </li>
                      )
                    })}
                  </ul>
                )}
              </div>
            </section>
          )}

          {/* Tab 3：项目索引与分发 */}
          {activeTab === 'indexes' && (
            <div className="space-y-4">
              {/* 卡片 1：项目知识索引同步目标 */}
              <section className="space-y-3 rounded-xl border border-border/70 bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[14px]">项目知识索引同步目标</Subheading>
                    <HelpTip content="将各项目笔记自动编译为 sevo-* 索引并镜像到所选 Harness 目录。" />
                  </div>

                  <div className="flex items-center gap-2">
                    <span className="text-xs text-muted-foreground">自动编译同步</span>
                    <Switch
                      aria-label="自动编译同步项目知识索引"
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

                <div className="pt-0.5">
                  <button
                    type="button"
                    onClick={() => setShowAllTargets((v) => !v)}
                    className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] text-muted-foreground hover:text-foreground"
                  >
                    {showAllTargets ? (
                      <ChevronUp className="size-3.5" />
                    ) : (
                      <ChevronDown className="size-3.5" />
                    )}
                    <span>
                      {showAllTargets
                        ? '收起全部 Harness 目录'
                        : `展开全部 ${agentTargets.length} 个支持的 Harness 目录`}
                    </span>
                  </button>

                  {showAllTargets && (
                    <div className="mt-2.5 space-y-2.5">
                      <div className="relative w-64">
                        <Search className="pointer-events-none absolute top-2 left-2.5 size-3.5 text-muted-foreground" />
                        <Input
                          value={targetQuery}
                          onChange={(e) => setTargetQuery(e.target.value)}
                          placeholder="过滤 Harness 名称或路径…"
                          className="h-7.5 pl-8 text-xs"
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
              </section>

              {/* 卡片 2：已编译项目索引 */}
              <section className="space-y-3 rounded-xl border border-border/70 bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[14px]">已编译项目索引</Subheading>
                    <Badge tone="zinc" className="tabular-nums">
                      {projectIndexSkills.length}
                    </Badge>
                  </div>
                </div>

                {projectIndexSkills.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border bg-muted/25 px-4 py-7 text-center text-xs text-muted-foreground">
                    暂无已编译的项目知识索引，开启上方「自动编译同步」并点击「全部多端同步」即可生成。
                  </div>
                ) : (
                  <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                    {projectIndexSkills.map((item) => (
                      <button
                        key={item.skillName}
                        type="button"
                        onClick={() => onOpenKnowledge(item.project)}
                        className="flex cursor-pointer items-center justify-between gap-2 rounded-xl border border-border/65 bg-muted/20 px-3.5 py-2.5 text-left transition-colors hover:border-foreground/20 hover:bg-muted/40"
                      >
                        <div className="min-w-0">
                          <div className="truncate text-[13px] font-medium text-foreground">
                            {item.project}
                          </div>
                          <div className="truncate font-mono text-[11px] text-muted-foreground">
                            {item.skillName}
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-2 text-[11px] tabular-nums text-muted-foreground">
                          <span>{item.noteCount} 篇</span>
                          {item.pinnedCount > 0 && (
                            <span className="inline-flex items-center gap-0.5 text-amber-600 dark:text-amber-400">
                              <Pin className="size-3" />
                              {item.pinnedCount}
                            </span>
                          )}
                        </div>
                      </button>
                    ))}
                  </div>
                )}
              </section>
            </div>
          )}
        </>
      )}

      {/* 只读 Skill 预览弹窗 */}
      <Dialog
        open={Boolean(previewSkill)}
        onClose={() => setPreviewSkill(null)}
        size="lg"
      >
        {previewSkill && (() => {
          const isExternal = previewSkill.readOnly || Boolean(previewSkill.origin?.isExternal)
          const externalLabel = previewSkill.origin?.sourceLabel || '外部维护'
          const repoUrl = previewSkill.origin?.repoUrl || ''
          const sourceDirPath = previewSkill.externalSourcePath || previewSkill.canonicalPath
          const canUpdate =
            isExternal && Boolean(previewSkill.origin?.canUpdate) && !previewSkill.sourceMissing
          const isUpdating = busyKey === `update:${previewSkill.slug}`
          return (
            <>
              <div className="flex shrink-0 flex-wrap items-start justify-between gap-2">
                <DialogTitle className="flex flex-wrap items-center gap-2">
                  <span>{previewSkill.name || previewSkill.slug}</span>
                  {previewSkill.name && previewSkill.name !== previewSkill.slug && (
                    <code className="rounded bg-secondary px-1.5 py-0.5 font-mono text-xs font-medium text-muted-foreground">
                      {previewSkill.slug}
                    </code>
                  )}
                  {isExternal && <Badge tone="sky">{externalLabel}</Badge>}
                  {isExternal && repoUrl && renderRepoLink(repoUrl)}
                  {previewSkill.sourceMissing && <Badge tone="amber">外部源目录缺失</Badge>}
                </DialogTitle>

                {canUpdate && (
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={isUpdating}
                    onClick={() => void handleUpdateExternalSkill(previewSkill.slug)}
                  >
                    <RefreshCw
                      className={clsx('size-3.5', isUpdating && 'animate-spin')}
                      strokeWidth={1.8}
                    />
                    <span>{isUpdating ? '更新中…' : '更新'}</span>
                  </Button>
                )}
              </div>

              <DialogBody className="space-y-3">
                <div className="space-y-2 rounded-xl border border-border bg-muted/35 p-3.5">
                  {isExternal && (
                    <div className="flex flex-wrap items-center gap-1.5 text-xs">
                      <span className="font-medium text-muted-foreground">外部源目录：</span>
                      <code className="break-all font-mono text-[11px] text-foreground">
                        {sourceDirPath}
                      </code>
                    </div>
                  )}

                  <div className="text-xs leading-5 text-foreground">
                    <span className="font-medium text-muted-foreground">触发场景：</span>
                    <span>{previewSkill.description || '未设置'}</span>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    {previewSkillMeta ? (
                      previewSkillMeta.targetStatuses.map((ts) => renderTargetStatusChip(ts))
                    ) : (
                      previewSkill.targetAgents.map((agentId) => (
                        <Badge key={agentId} tone="emerald">
                          {agentLabelMap.get(agentId) || agentId}
                        </Badge>
                      ))
                    )}

                    {previewSkill.extraFiles.length > 0 && (
                      <Badge tone="zinc">含 {previewSkill.extraFiles.length} 个附属文件</Badge>
                    )}
                  </div>
                </div>

                {previewSkill.sourceMissing ? (
                  <div className="rounded-xl border border-amber-500/35 bg-amber-500/[0.06] px-4 py-6 text-center text-xs leading-5 text-amber-800 dark:text-amber-300">
                    外部源目录当前缺少 SKILL.md，Sevo 已保留其他 Harness 现有副本。请检查外部安装位置或打开分发设置调整。
                  </div>
                ) : (
                  <div className="max-h-[58vh] overflow-y-auto rounded-xl border border-border bg-muted/20 p-4">
                    <MarkdownViewer content={stripYamlFrontmatter(previewSkill.content)} />
                  </div>
                )}
              </DialogBody>

              <DialogActions className="justify-between sm:flex-row">
                <Button
                  variant="ghost"
                  onClick={() => void handleRevealDir(sourceDirPath)}
                >
                  <FolderOpen className="size-3.5" strokeWidth={1.75} />
                  <span>{isExternal ? '打开源目录' : '打开真源目录'}</span>
                </Button>

                <div className="flex items-center gap-2">
                  {isExternal ? (
                    previewSkillMeta && (
                      <Button
                        variant="outline"
                        onClick={() => openDistributionModal(previewSkillMeta)}
                      >
                        <SlidersHorizontal className="size-3.5" strokeWidth={1.75} />
                        <span>分发设置</span>
                      </Button>
                    )
                  ) : (
                    <Button variant="outline" onClick={() => openEditorFromDetail(previewSkill)}>
                      <Pencil className="size-3.5" strokeWidth={1.75} />
                      <span>编辑</span>
                    </Button>
                  )}
                  <Button variant="default" onClick={() => setPreviewSkill(null)}>
                    关闭
                  </Button>
                </div>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 一键收编 / 外部跨端分发确认弹窗 */}
      <Dialog
        open={Boolean(adoptGroup)}
        onClose={() => !adopting && setAdoptGroup(null)}
        size="lg"
      >
        <DialogTitle className="flex flex-wrap items-center gap-2">
          <span>
            {adoptMode === 'readonly'
              ? `跨端分发「${adoptGroup?.slug}」`
              : `收编「${adoptGroup?.slug}」为统一真源`}
          </span>
          {adoptGroup?.origin?.isExternal && (
            <Badge tone="sky">{adoptGroup.origin.sourceLabel || '外部安装'}</Badge>
          )}
        </DialogTitle>
        <DialogDescription>
          {adoptMode === 'readonly'
            ? '以外部原目录为唯一真源单向同步到所选 Harness，绝不修改原目录正文或写入托管标记。'
            : `将实体复制到 ~/.sevo/skills/${adoptGroup?.slug}，原位置保留文件并转交托管，同时同步到所选 Harness。`}
        </DialogDescription>

        <DialogBody className="space-y-4">
          {/* 维护模式切换 */}
          <div className="space-y-2.5">
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <button
                type="button"
                onClick={() => setAdoptMode('readonly')}
                className={clsx(
                  'flex cursor-pointer flex-col gap-1 rounded-xl border p-3 text-left transition-colors',
                  adoptMode === 'readonly'
                    ? 'border-sky-500/60 bg-sky-500/[0.06] text-foreground'
                    : 'border-border/75 bg-card text-muted-foreground hover:border-border hover:text-foreground'
                )}
              >
                <div className="flex flex-wrap items-center gap-1.5">
                  <Lock className="size-3.5 shrink-0 text-sky-600 dark:text-sky-400" strokeWidth={1.8} />
                  <span className="text-xs font-semibold text-foreground">外部维护与只读分发</span>
                  <Badge tone="sky">默认推荐</Badge>
                </div>
                <p className="text-[11.5px] leading-4.5 text-muted-foreground">
                  保留原目录为唯一真源，Sevo 与 AI 不修改正文，仅向其他勾选 Harness 单向同步。
                </p>
              </button>

              <button
                type="button"
                onClick={() => setAdoptMode('adopt')}
                className={clsx(
                  'flex cursor-pointer flex-col gap-1 rounded-xl border p-3 text-left transition-colors',
                  adoptMode === 'adopt'
                    ? 'border-emerald-500/60 bg-emerald-500/[0.06] text-foreground'
                    : 'border-border/75 bg-card text-muted-foreground hover:border-border hover:text-foreground'
                )}
              >
                <div className="flex flex-wrap items-center gap-1.5">
                  <ShieldCheck
                    className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                    strokeWidth={1.8}
                  />
                  <span className="text-xs font-semibold text-foreground">交给 Sevo 托管演进</span>
                </div>
                <p className="text-[11.5px] leading-4.5 text-muted-foreground">
                  纳入 ~/.sevo/skills，允许手动编辑及 AI 在后续整理中演进完善。
                </p>
              </button>
            </div>

            {adoptMode === 'readonly' && (
              <div className="space-y-1.5 rounded-xl border border-border/70 bg-muted/25 p-3">
                <label className="text-[11.5px] font-medium text-foreground">
                  官方仓库链接
                </label>
                <Input
                  value={adoptRepoUrl}
                  onChange={(e) => setAdoptRepoUrl(e.target.value)}
                  placeholder="可选，例如 https://github.com/owner/repo"
                  className="h-8 font-mono text-xs"
                />
              </div>
            )}
          </div>
          {adoptGroup && adoptVersionGroups.length === 1 && (() => {
            const ver = adoptVersionGroups[0]
            const showPrev = adoptPreviewHash === ver.hash
            return (
              <div className="space-y-2.5 rounded-xl border border-emerald-500/35 bg-emerald-500/[0.05] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2 text-xs">
                    <CheckCircle2
                      className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400"
                      strokeWidth={2}
                    />
                    <span className="font-medium text-foreground">
                      {ver.locations.length > 1
                        ? `检测到 ${ver.locations.length} 处副本 · 内容完全一致`
                        : '已定位本机副本'}
                    </span>
                    <span className="tabular-nums text-muted-foreground">
                      {ver.lineCount} 行
                      {ver.extraFilesCount > 0 ? ` · ${ver.extraFilesCount} 个附属文件` : ''}
                      {ver.updatedAt ? ` · 更新于 ${ver.updatedAt}` : ''}
                    </span>
                  </div>
                  {ver.preview && (
                    <button
                      type="button"
                      onClick={() => setAdoptPreviewHash(showPrev ? null : ver.hash)}
                      className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] font-medium text-emerald-700 hover:underline dark:text-emerald-400"
                    >
                      <FileCode2 className="size-3.5" strokeWidth={1.8} />
                      <span>{showPrev ? '收起预览' : '预览 SKILL.md'}</span>
                    </button>
                  )}
                </div>

                <div className="flex flex-wrap gap-1.5">
                  {ver.agentLabels.map((lbl) => (
                    <span
                      key={lbl}
                      className="rounded-md bg-card px-2 py-0.5 text-[11px] font-medium text-muted-foreground ring-1 ring-border/70"
                    >
                      {lbl}
                    </span>
                  ))}
                </div>

                {showPrev && ver.preview && (
                  <pre className="max-h-48 overflow-auto rounded-lg border border-border/70 bg-card p-2.5 font-mono text-[11px] leading-5 whitespace-pre-wrap text-foreground/90">
                    {ver.preview}
                  </pre>
                )}
              </div>
            )
          })()}

          {adoptGroup && adoptVersionGroups.length > 1 && (
            <div className="space-y-2">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="font-medium text-foreground">
                  发现 {adoptVersionGroups.length} 个不同内容版本，请选择作为真源基准：
                </span>
                <span className="text-[11px] text-muted-foreground">
                  相同内容副本已自动合并
                </span>
              </div>

              <div className="space-y-2">
                {adoptVersionGroups.map((ver, idx) => {
                  const selected = ver.locations.some((l) => l.dirPath === adoptSourcePath)
                  const showPrev = adoptPreviewHash === ver.hash
                  const baseLines = new Set(
                    (adoptVersionGroups[0]?.preview || '').split('\n')
                  )
                  return (
                    <div
                      key={ver.hash}
                      className={clsx(
                        'rounded-xl border p-3 text-xs transition-colors',
                        selected
                          ? 'border-emerald-500/60 bg-emerald-500/[0.06]'
                          : 'border-border/75 bg-muted/15 hover:border-border'
                      )}
                    >
                      <label className="flex cursor-pointer items-start gap-2.5">
                        <input
                          type="radio"
                          name="adopt_source"
                          checked={selected}
                          onChange={() => setAdoptSourcePath(ver.primaryLoc.dirPath)}
                          className="mt-0.5 shrink-0"
                        />
                        <div className="min-w-0 flex-1 space-y-1.5">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="font-semibold text-foreground">版本 {idx + 1}</span>
                              {idx === 0 && <Badge tone="emerald">最新</Badge>}
                              <span className="tabular-nums text-muted-foreground">
                                {ver.lineCount} 行
                                {ver.extraFilesCount > 0 ? ` · ${ver.extraFilesCount} 附属文件` : ''}
                                {ver.updatedAt ? ` · ${ver.updatedAt}` : ''}
                              </span>
                              <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                                #{ver.hash.slice(0, 6)}
                              </span>
                            </div>

                            {ver.preview && (
                              <button
                                type="button"
                                onClick={(e) => {
                                  e.preventDefault()
                                  setAdoptPreviewHash(showPrev ? null : ver.hash)
                                }}
                                className="inline-flex cursor-pointer items-center gap-1 text-[11px] font-medium text-muted-foreground hover:text-foreground"
                              >
                                <FileCode2 className="size-3" strokeWidth={1.8} />
                                <span>{showPrev ? '收起内容' : '查看内容'}</span>
                              </button>
                            )}
                          </div>

                          <div className="flex flex-wrap items-center gap-1">
                            {ver.agentLabels.map((lbl) => (
                              <span
                                key={lbl}
                                className="rounded bg-card px-1.5 py-0.5 text-[10.5px] text-muted-foreground ring-1 ring-border/70"
                              >
                                {lbl}
                              </span>
                            ))}
                          </div>

                          <div
                            title={ver.primaryLoc.dirPath}
                            className="truncate font-mono text-[10.5px] text-muted-foreground/85"
                          >
                            {ver.primaryLoc.dirPath}
                            {ver.locations.length > 1 ? ` 等 ${ver.locations.length} 处` : ''}
                          </div>
                        </div>
                      </label>

                      {showPrev && ver.preview && (
                        <div className="mt-2.5 max-h-44 overflow-auto rounded-lg border border-border/70 bg-card p-2.5 font-mono text-[11px] leading-5">
                          {ver.preview.split('\n').map((line, li) => {
                            const isDiff = idx > 0 && line.trim() !== '' && !baseLines.has(line)
                            return (
                              <div
                                key={li}
                                className={clsx(
                                  'whitespace-pre-wrap break-words',
                                  isDiff && 'rounded bg-amber-500/15 px-1 text-amber-800 dark:text-amber-300'
                                )}
                              >
                                {line || ' '}
                              </div>
                            )
                          })}
                        </div>
                      )}
                    </div>
                  )
                })}
              </div>
            </div>
          )}

          <div className="space-y-2">
            <div className="flex items-center justify-between text-xs">
              <label className="font-medium text-foreground">同步目标 Harness</label>
              <span className="tabular-nums text-muted-foreground">
                已选 {adoptTargets.length} 个
              </span>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {(showAllAdoptTargets ? agentTargets : installedTargets).map((t) =>
                renderTargetChip(t, adoptTargets.includes(t.id), () =>
                  setAdoptTargets((prev) =>
                    prev.includes(t.id) ? prev.filter((x) => x !== t.id) : [...prev, t.id]
                  )
                )
              )}
            </div>
            {agentTargets.length > installedTargets.length && (
              <button
                type="button"
                onClick={() => setShowAllAdoptTargets((v) => !v)}
                className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
              >
                {showAllAdoptTargets ? (
                  <ChevronUp className="size-3" />
                ) : (
                  <ChevronDown className="size-3" />
                )}
                <span>
                  {showAllAdoptTargets
                    ? '仅显示本机已安装的 Harness'
                    : `展开其余 ${agentTargets.length - installedTargets.length} 个未安装 Harness`}
                </span>
              </button>
            )}
          </div>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" disabled={adopting} onClick={() => setAdoptGroup(null)}>
            取消
          </Button>
          <Button variant="default" disabled={adopting} onClick={() => void handleConfirmAdopt()}>
            {adopting && <Loader2 className="size-3.5 animate-spin" />}
            <span>{adoptMode === 'readonly' ? '确认单向分发' : '确认收编并同步'}</span>
          </Button>
        </DialogActions>
      </Dialog>

      {/* 分发设置与外部维护切换弹窗 */}
      <Dialog
        open={Boolean(distSkill)}
        onClose={() => !savingDist && setDistSkill(null)}
        size="lg"
      >
        {distSkill && (() => {
          const sourceDirPath =
            distSkill.externalSourcePath || distSkill.adoptedFrom[0] || distSkill.canonicalPath
          const externalLabel = distSkill.origin?.sourceLabel || '外部维护'
          const validPreviewUrl =
            distRepoUrl.trim().startsWith('http://') || distRepoUrl.trim().startsWith('https://')
          return (
            <>
              <DialogTitle className="flex flex-wrap items-center gap-2">
                <span>分发设置 · {distSkill.slug}</span>
                {distReadOnly && <Badge tone="sky">{externalLabel}</Badge>}
                {distSkill.sourceMissing && distReadOnly && (
                  <Badge tone="amber">外部源目录缺失</Badge>
                )}
              </DialogTitle>
              <DialogDescription>
                {distReadOnly
                  ? '以外部原目录为只读真源单向同步到所选 Harness，绝不改写原目录正文。'
                  : '保存后将切换为 Sevo 自有工作流真源，可在本地编辑并参与自动维护。'}
              </DialogDescription>

              <DialogBody className="space-y-4">
                <div
                  className={clsx(
                    'space-y-2 rounded-xl border p-3.5 text-xs',
                    distReadOnly
                      ? 'border-sky-500/30 bg-sky-500/[0.05]'
                      : 'border-emerald-500/30 bg-emerald-500/[0.05]'
                  )}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-medium text-foreground">
                      {distReadOnly ? '只读外部源目录' : '目标真源目录'}
                    </span>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => void handleRevealDir(sourceDirPath)}
                    >
                      <FolderOpen className="size-3.5" strokeWidth={1.75} />
                      <span>打开源目录</span>
                    </Button>
                  </div>
                  <code className="block break-all rounded-md bg-card/80 px-2.5 py-1.5 font-mono text-[11px] text-foreground ring-1 ring-border/60">
                    {distReadOnly ? sourceDirPath : `~/.sevo/skills/${distSkill.slug}`}
                  </code>
                  <p className="text-[11.5px] leading-5 text-muted-foreground">
                    {distReadOnly
                      ? '外部来源升级原目录后，点击多端同步会自动推送至其他勾选的 Harness。'
                      : '若该 Skill 原本由外部 CLI 或插件安装器更新，建议保持外部只读维护以避免覆盖冲突。'}
                  </p>
                </div>

                {distReadOnly && (
                  <div className="space-y-1.5">
                    <div className="flex items-center justify-between gap-2">
                      <label className="text-xs font-medium text-foreground">官方仓库链接</label>
                      {validPreviewUrl && renderRepoLink(distRepoUrl.trim())}
                    </div>
                    <Input
                      value={distRepoUrl}
                      onChange={(e) => setDistRepoUrl(e.target.value)}
                      placeholder="可选，仅接受 http:// 或 https:// 链接"
                      className="font-mono text-xs"
                    />
                  </div>
                )}

                <div className="space-y-2">
                  <div className="flex items-center justify-between text-xs">
                    <label className="font-medium text-foreground">跨端分发目标 Harness</label>
                    <span className="tabular-nums text-muted-foreground">
                      已选 {distTargets.length} 个
                    </span>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {(distShowAllTargets ? agentTargets : installedTargets).map((t) =>
                      renderTargetChip(t, distTargets.includes(t.id), () =>
                        setDistTargets((prev) =>
                          prev.includes(t.id) ? prev.filter((x) => x !== t.id) : [...prev, t.id]
                        )
                      )
                    )}
                  </div>
                  {agentTargets.length > installedTargets.length && (
                    <button
                      type="button"
                      onClick={() => setDistShowAllTargets((v) => !v)}
                      className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
                    >
                      {distShowAllTargets ? (
                        <ChevronUp className="size-3" />
                      ) : (
                        <ChevronDown className="size-3" />
                      )}
                      <span>
                        {distShowAllTargets
                          ? '仅显示本机已安装的 Harness'
                          : `展开其余 ${agentTargets.length - installedTargets.length} 个未安装 Harness`}
                      </span>
                    </button>
                  )}
                </div>
              </DialogBody>

              <DialogActions className="justify-between sm:flex-row">
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={savingDist}
                  onClick={() => setDistReadOnly((prev) => !prev)}
                >
                  {distReadOnly ? '转回自有工作流' : '转为外部只读维护'}
                </Button>

                <div className="flex items-center gap-2">
                  <Button
                    variant="ghost"
                    disabled={savingDist}
                    onClick={() => setDistSkill(null)}
                  >
                    取消
                  </Button>
                  <Button
                    variant="default"
                    disabled={savingDist}
                    onClick={() => void handleSaveDistribution()}
                  >
                    {savingDist && <Loader2 className="size-3.5 animate-spin" />}
                    <span>保存并同步</span>
                  </Button>
                </div>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 新建 / 编辑工作流 Skill 弹窗 */}
      <Dialog open={editorOpen} onClose={() => !savingSkill && setEditorOpen(false)} size="lg">
        <DialogTitle>
          {editingExisting ? `编辑工作流 Skill · ${editSlug}` : '新建工作流 Skill'}
        </DialogTitle>
        <DialogDescription>
          保存后写入 ~/.sevo/skills/ 真源并同步到勾选的 Harness。
        </DialogDescription>

        <DialogBody className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground">Skill 标识</label>
              <Input
                value={editSlug}
                disabled={editingExisting}
                onChange={(e) => setEditSlug(e.target.value)}
                placeholder="例如 release-desktop"
                className="font-mono text-xs"
              />
            </div>
            <div className="space-y-1">
              <div className="flex items-center gap-1.5">
                <label className="text-xs font-medium text-foreground">触发简介</label>
                <HelpTip content="若 SKILL.md 正文未包含 YAML frontmatter，保存时会自动写入 description。" />
              </div>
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
            <label className="text-xs font-medium text-foreground">同步目标 Harness</label>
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

        <DialogActions className={editingExisting ? 'justify-between sm:flex-row' : undefined}>
          {editingExisting && (() => {
            const matchedSkill = workflowSkills.find((s) => s.slug === editSlug)
            return matchedSkill ? (
              <Button
                variant="ghost"
                size="sm"
                disabled={savingSkill}
                onClick={() => openDistributionModal(matchedSkill, true)}
              >
                <Lock className="size-3.5" strokeWidth={1.75} />
                <span>转为外部维护</span>
              </Button>
            ) : (
              <span />
            )
          })()}
          <div className="flex items-center gap-2">
            <Button variant="ghost" disabled={savingSkill} onClick={() => setEditorOpen(false)}>
              取消
            </Button>
            <Button variant="default" disabled={savingSkill} onClick={() => void handleSaveSkill()}>
              {savingSkill && <Loader2 className="size-3.5 animate-spin" />}
              <span>保存并同步</span>
            </Button>
          </div>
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
          由总编模型审视近期笔记与实战避坑线索，仅当能够提炼出不少于三步的可复用流程时才会生成提案，提交至待处理供你审阅确认。
        </DialogDescription>
        <DialogBody className="space-y-3">
          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">参考项目范围</label>
            <UiSelect
              ariaLabel="参考项目范围"
              value={synthProject}
              onValueChange={setSynthProject}
              disabled={synthesizing}
              size="default"
              className="w-full"
              options={synthProjectOptions}
            />
          </div>

          <div className="space-y-1">
            <label className="text-xs font-medium text-foreground">聚焦流程主题</label>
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
            disabled={synthBlocked}
            title={aiBusy ? aiBusyLabel || '当前已有任务正在执行' : undefined}
            onClick={() => void handleSynthesizeSkill()}
          >
            {synthBlocked ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Sparkles className="size-3.5" strokeWidth={1.8} />
            )}
            <span>
              {synthesizing
                ? '总编总结中…'
                : aiBusy
                  ? '后台运行中…'
                  : '生成 Skill 提案'}
            </span>
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
