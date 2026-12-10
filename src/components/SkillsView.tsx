import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  ExternalLink,
  Eye,
  FileCode2,
  FolderOpen,
  GitBranch,
  Globe,
  Layers,
  LayoutList,
  Link2,
  Loader2,
  Lock,
  Package,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Share2,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Trash2,
  Unlink,
  X,
} from 'lucide-react'
import { api } from '../api'
import type {
  AgentSkillTargetInfo,
  BatchAdoptSkillItem,
  DeleteUnmanagedSkillLocationsInput,
  DiscoveredSkillGroup,
  DiscoveredSkillLocation,
  ExternalSkillOrigin,
  ManagedWorkflowSkill,
  SkillHubState,
  SkillTargetSyncStatus,
  UpdateExternalSkillInput,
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

type UnmanagedFilterMode = 'all' | 'external' | 'drift'
type CollectionViewMode = 'grouped' | 'flat'

interface SkillCollectionGroup<T> {
  kind: 'collection'
  collectionKey: string
  collectionLabel: string
  collectionKind: string
  repoUrl: string
  items: T[]
  totalCount: number
}

interface SkillSingleEntry<T> {
  kind: 'single'
  item: T
}

type GroupedSkillEntry<T> = SkillCollectionGroup<T> | SkillSingleEntry<T>

function getCollectionKindBadge(kind: string): { label: string; tone: 'sky' | 'indigo' | 'violet' | 'zinc' } {
  switch (kind) {
    case 'well_known':
      return { label: '站点发现', tone: 'sky' }
    case 'repo':
      return { label: '代码仓库', tone: 'indigo' }
    case 'plugin':
      return { label: '插件包', tone: 'violet' }
    case 'cli_bin':
      return { label: '关联工具', tone: 'zinc' }
    default:
      return { label: '来源集合', tone: 'zinc' }
  }
}

function groupItemsByCollection<T extends { origin?: ExternalSkillOrigin }>(
  filteredItems: T[],
  allItems: T[],
  options: { hasSearchQuery: boolean; viewMode: CollectionViewMode }
): { entries: GroupedSkillEntry<T>[]; hasCollections: boolean } {
  const fullCounts = new Map<string, number>()
  for (const item of allItems) {
    const key = item.origin?.collectionKey?.trim() || ''
    if (!key) continue
    fullCounts.set(key, (fullCounts.get(key) ?? 0) + 1)
  }
  const hasCollections = Array.from(fullCounts.values()).some((count) => count >= 2)

  if (options.viewMode === 'flat') {
    return {
      entries: filteredItems.map((item) => ({ kind: 'single', item })),
      hasCollections,
    }
  }

  const filteredBuckets = new Map<string, T[]>()
  for (const item of filteredItems) {
    const key = item.origin?.collectionKey?.trim() || ''
    if (!key) continue
    const bucket = filteredBuckets.get(key)
    if (bucket) bucket.push(item)
    else filteredBuckets.set(key, [item])
  }

  const emittedKeys = new Set<string>()
  const entries: GroupedSkillEntry<T>[] = []

  for (const item of filteredItems) {
    const key = item.origin?.collectionKey?.trim() || ''
    if (!key) {
      entries.push({ kind: 'single', item })
      continue
    }
    const bucket = filteredBuckets.get(key) ?? []
    const fullTotal = fullCounts.get(key) ?? bucket.length
    const shouldGroup = options.hasSearchQuery ? fullTotal >= 2 : bucket.length >= 2

    if (!shouldGroup) {
      entries.push({ kind: 'single', item })
      continue
    }
    if (emittedKeys.has(key)) continue
    emittedKeys.add(key)

    const primaryOrigin = bucket.find((x) => x.origin?.collectionLabel)?.origin ?? item.origin
    const repoUrl = bucket.find((x) => x.origin?.repoUrl)?.origin?.repoUrl ?? ''
    entries.push({
      kind: 'collection',
      collectionKey: key,
      collectionLabel: primaryOrigin?.collectionLabel || key,
      collectionKind: primaryOrigin?.collectionKind || '',
      repoUrl,
      items: bucket,
      totalCount: fullTotal,
    })
  }

  return { entries, hasCollections }
}

function selectLatestLocation(locations: DiscoveredSkillLocation[]): DiscoveredSkillLocation | undefined {
  if (locations.length === 0) return undefined
  const sorted = [...locations].sort((a, b) => {
    const ta = a.updatedAt || ''
    const tb = b.updatedAt || ''
    if (ta !== tb) return tb.localeCompare(ta)
    return b.lineCount - a.lineCount
  })
  return sorted[0]
}

interface LocationVersionGroup {
  hash: string
  primaryLoc: DiscoveredSkillLocation
  locations: DiscoveredSkillLocation[]
  agentLabels: string[]
  lineCount: number
  extraFilesCount: number
  updatedAt: string
  preview: string
}

function groupLocationsByContent(
  locations: DiscoveredSkillLocation[],
  sortMode: 'majority' | 'latest' = 'majority'
): LocationVersionGroup[] {
  const byHash = new Map<string, LocationVersionGroup>()
  for (const loc of locations) {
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
    if (sortMode === 'majority') {
      if (a.locations.length !== b.locations.length) {
        return b.locations.length - a.locations.length
      }
      if (a.updatedAt !== b.updatedAt) return b.updatedAt.localeCompare(a.updatedAt)
      return b.lineCount - a.lineCount
    }
    if (a.updatedAt !== b.updatedAt) return b.updatedAt.localeCompare(a.updatedAt)
    if (a.lineCount !== b.lineCount) return b.lineCount - a.lineCount
    return b.locations.length - a.locations.length
  })
}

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
  const [workflowQuery, setWorkflowQuery] = useState('')
  const [workflowViewMode, setWorkflowViewMode] = useState<CollectionViewMode>('grouped')
  const [unmanagedQuery, setUnmanagedQuery] = useState('')
  const [unmanagedFilter, setUnmanagedFilter] = useState<UnmanagedFilterMode>('all')
  const [unmanagedViewMode, setUnmanagedViewMode] = useState<CollectionViewMode>('grouped')
  const [expandedUnmanagedSlugs, setExpandedUnmanagedSlugs] = useState<Set<string>>(
    () => new Set()
  )
  const [expandedManagedSlugs, setExpandedManagedSlugs] = useState<Set<string>>(() => new Set())
  const [expandedManagedCollections, setExpandedManagedCollections] = useState<Set<string>>(
    () => new Set()
  )
  const [expandedUnmanagedCollections, setExpandedUnmanagedCollections] = useState<Set<string>>(
    () => new Set()
  )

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

  // 托管工作流删除确认弹窗状态
  const [deleteManagedSkill, setDeleteManagedSkill] = useState<ManagedWorkflowSkill | null>(null)
  const [deleteManagedMirrors, setDeleteManagedMirrors] = useState(true)
  const [deleteManagedExternalSource, setDeleteManagedExternalSource] = useState(false)
  const [deletingManaged, setDeletingManaged] = useState(false)

  // 未托管发现删除确认弹窗状态
  const [deleteUnmanagedGroup, setDeleteUnmanagedGroup] = useState<DiscoveredSkillGroup | null>(
    null
  )
  const [deleteUnmanagedPaths, setDeleteUnmanagedPaths] = useState<Set<string>>(() => new Set())
  const [deletingUnmanaged, setDeletingUnmanaged] = useState(false)

  // 整组接入弹窗状态
  const [batchAdoptCollection, setBatchAdoptCollection] =
    useState<SkillCollectionGroup<DiscoveredSkillGroup> | null>(null)
  const [batchAdoptMode, setBatchAdoptMode] = useState<'external_readonly' | 'sevo_managed'>(
    'external_readonly'
  )
  const [batchAdoptSlugs, setBatchAdoptSlugs] = useState<Set<string>>(() => new Set())
  const [batchAdoptTargets, setBatchAdoptTargets] = useState<string[]>([])
  const [batchAdoptShowAllTargets, setBatchAdoptShowAllTargets] = useState(false)
  const [batchAdopting, setBatchAdopting] = useState(false)

  // 托管集合整组删除确认弹窗状态
  const [batchDeleteManagedCollection, setBatchDeleteManagedCollection] =
    useState<SkillCollectionGroup<ManagedWorkflowSkill> | null>(null)
  const [batchDeleteManagedSlugs, setBatchDeleteManagedSlugs] = useState<Set<string>>(
    () => new Set()
  )
  const [batchDeleteManagedMirrors, setBatchDeleteManagedMirrors] = useState(true)
  const [batchDeleteManagedExternalSource, setBatchDeleteManagedExternalSource] = useState(false)
  const [batchDeletingManaged, setBatchDeletingManaged] = useState(false)

  // 未托管集合整组删除确认弹窗状态
  const [batchDeleteUnmanagedCollection, setBatchDeleteUnmanagedCollection] =
    useState<SkillCollectionGroup<DiscoveredSkillGroup> | null>(null)
  const [batchDeleteUnmanagedKeys, setBatchDeleteUnmanagedKeys] = useState<Set<string>>(
    () => new Set()
  )
  const [batchDeletingUnmanaged, setBatchDeletingUnmanaged] = useState(false)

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

  const adoptVersionGroups = useMemo(
    () => (adoptGroup ? groupLocationsByContent(adoptGroup.locations, 'latest') : []),
    [adoptGroup]
  )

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

  const openDeleteManagedModal = (skill: ManagedWorkflowSkill) => {
    setDeleteManagedSkill(skill)
    setDeleteManagedMirrors(true)
    setDeleteManagedExternalSource(false)
  }

  const handleConfirmDeleteManaged = async () => {
    if (!deleteManagedSkill) return
    const isExternal =
      deleteManagedSkill.readOnly || Boolean(deleteManagedSkill.origin?.isExternal)
    setDeletingManaged(true)
    try {
      const res = await api.deleteWorkflowSkill({
        slug: deleteManagedSkill.slug,
        deleteTargetMirrors: deleteManagedMirrors,
        deleteExternalSource: isExternal ? deleteManagedExternalSource : false,
      })
      setHub(res.state)
      if (previewSkill?.slug === deleteManagedSkill.slug) {
        setPreviewSkill(null)
      }
      setDeleteManagedSkill(null)
      onNotify(res.message, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setDeletingManaged(false)
    }
  }

  const deleteUnmanagedVersionGroups = useMemo(
    () =>
      deleteUnmanagedGroup ? groupLocationsByContent(deleteUnmanagedGroup.locations, 'majority') : [],
    [deleteUnmanagedGroup]
  )

  const openDeleteUnmanagedModal = (grp: DiscoveredSkillGroup) => {
    const selectable = grp.locations
      .filter((loc) => loc.origin?.sourceKind !== 'plugin_manifest')
      .map((loc) => loc.dirPath)
    setDeleteUnmanagedGroup(grp)
    setDeleteUnmanagedPaths(new Set(selectable))
  }

  const toggleDeleteUnmanagedPath = (dirPath: string) => {
    setDeleteUnmanagedPaths((prev) => {
      const next = new Set(prev)
      if (next.has(dirPath)) next.delete(dirPath)
      else next.add(dirPath)
      return next
    })
  }

  const handleConfirmDeleteUnmanaged = async () => {
    if (!deleteUnmanagedGroup || deleteUnmanagedPaths.size === 0) return
    setDeletingUnmanaged(true)
    try {
      const res = await api.deleteUnmanagedSkillLocations({
        slug: deleteUnmanagedGroup.slug,
        dirPaths: Array.from(deleteUnmanagedPaths),
      })
      setHub(res.state)
      setDeleteUnmanagedGroup(null)
      onNotify(res.message, 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setDeletingUnmanaged(false)
    }
  }

  const openBatchAdoptModal = (collection: SkillCollectionGroup<DiscoveredSkillGroup>) => {
    const allExternal = collection.items.some((g) => Boolean(g.origin?.isExternal))
    const defaultIds = Array.from(
      new Set([
        ...collection.items.flatMap((g) => g.locations.flatMap((l) => l.agentIds)),
        ...installedTargets.filter((a) => a.installed).map((a) => a.id),
      ])
    )
    setBatchAdoptCollection(collection)
    setBatchAdoptMode(allExternal ? 'external_readonly' : 'sevo_managed')
    setBatchAdoptSlugs(new Set(collection.items.map((g) => g.slug)))
    setBatchAdoptTargets(defaultIds)
    setBatchAdoptShowAllTargets(false)
  }

  const handleConfirmBatchAdopt = async () => {
    if (!batchAdoptCollection || batchAdoptSlugs.size === 0) return
    const items: BatchAdoptSkillItem[] = []
    for (const grp of batchAdoptCollection.items) {
      if (!batchAdoptSlugs.has(grp.slug)) continue
      const bestLoc = selectLatestLocation(grp.locations)
      if (!bestLoc) continue
      items.push({
        slug: grp.slug,
        sourceDirPath: bestLoc.dirPath,
        repoUrl: batchAdoptMode === 'external_readonly' ? grp.origin?.repoUrl || '' : '',
      })
    }
    if (items.length === 0) return
    setBatchAdopting(true)
    try {
      const res = await api.batchAdoptUnmanagedSkills({
        items,
        targetAgents: batchAdoptTargets,
        managementMode: batchAdoptMode,
      })
      setHub(res.state)
      setBatchAdoptCollection(null)
      onNotify(res.message, res.failedCount > 0 ? 'info' : 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBatchAdopting(false)
    }
  }

  const handleBatchUpdateManagedCollection = async (
    collection: SkillCollectionGroup<ManagedWorkflowSkill>
  ) => {
    const items: UpdateExternalSkillInput[] = collection.items
      .filter((s) => Boolean(s.origin?.canUpdate) && !s.sourceMissing)
      .map((s) => ({ slug: s.slug }))
    if (items.length === 0) return
    setBusyKey(`batch-update:${collection.collectionKey}`)
    try {
      const res = await api.batchUpdateExternalSkills({ items })
      setHub(res.state)
      onNotify(res.message, res.failedCount > 0 ? 'info' : 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const handleBatchUpdateUnmanagedCollection = async (
    collection: SkillCollectionGroup<DiscoveredSkillGroup>
  ) => {
    const items: UpdateExternalSkillInput[] = []
    for (const grp of collection.items) {
      if (!grp.origin?.canUpdate) continue
      const loc = grp.locations.find((l) => l.origin?.canUpdate) ?? grp.locations[0]
      if (!loc) continue
      items.push({ slug: grp.slug, sourceDirPath: loc.dirPath })
    }
    if (items.length === 0) return
    setBusyKey(`batch-update:${collection.collectionKey}`)
    try {
      const res = await api.batchUpdateExternalSkills({ items })
      setHub(res.state)
      onNotify(res.message, res.failedCount > 0 ? 'info' : 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyKey(null)
    }
  }

  const openBatchDeleteManagedModal = (
    collection: SkillCollectionGroup<ManagedWorkflowSkill>
  ) => {
    setBatchDeleteManagedCollection(collection)
    setBatchDeleteManagedSlugs(new Set(collection.items.map((s) => s.slug)))
    setBatchDeleteManagedMirrors(true)
    setBatchDeleteManagedExternalSource(false)
  }

  const handleConfirmBatchDeleteManaged = async () => {
    if (!batchDeleteManagedCollection || batchDeleteManagedSlugs.size === 0) return
    const selectedItems = batchDeleteManagedCollection.items.filter((s) =>
      batchDeleteManagedSlugs.has(s.slug)
    )
    const hasDeletableExternal = selectedItems.some(
      (s) =>
        (s.readOnly || Boolean(s.origin?.isExternal)) &&
        s.origin?.sourceKind !== 'plugin_manifest' &&
        !s.sourceMissing
    )
    setBatchDeletingManaged(true)
    try {
      const res = await api.batchDeleteWorkflowSkills({
        slugs: selectedItems.map((s) => s.slug),
        deleteMirrors: batchDeleteManagedMirrors,
        deleteExternalSource: hasDeletableExternal ? batchDeleteManagedExternalSource : false,
      })
      setHub(res.state)
      if (previewSkill && batchDeleteManagedSlugs.has(previewSkill.slug)) {
        setPreviewSkill(null)
      }
      setBatchDeleteManagedCollection(null)
      onNotify(res.message, res.failedCount > 0 ? 'info' : 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBatchDeletingManaged(false)
    }
  }

  const makeBatchUnmanagedLocKey = (slug: string, dirPath: string) => `${slug}::${dirPath}`

  const openBatchDeleteUnmanagedModal = (
    collection: SkillCollectionGroup<DiscoveredSkillGroup>
  ) => {
    const selectableKeys = new Set<string>()
    for (const grp of collection.items) {
      for (const loc of grp.locations) {
        if (loc.origin?.sourceKind !== 'plugin_manifest') {
          selectableKeys.add(makeBatchUnmanagedLocKey(grp.slug, loc.dirPath))
        }
      }
    }
    setBatchDeleteUnmanagedCollection(collection)
    setBatchDeleteUnmanagedKeys(selectableKeys)
  }

  const toggleBatchDeleteUnmanagedKey = (key: string) => {
    setBatchDeleteUnmanagedKeys((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  }

  const handleConfirmBatchDeleteUnmanaged = async () => {
    if (!batchDeleteUnmanagedCollection || batchDeleteUnmanagedKeys.size === 0) return
    const items: DeleteUnmanagedSkillLocationsInput[] = []
    for (const grp of batchDeleteUnmanagedCollection.items) {
      const dirPaths = grp.locations
        .filter(
          (loc) =>
            loc.origin?.sourceKind !== 'plugin_manifest' &&
            batchDeleteUnmanagedKeys.has(makeBatchUnmanagedLocKey(grp.slug, loc.dirPath))
        )
        .map((loc) => loc.dirPath)
      if (dirPaths.length > 0) {
        items.push({ slug: grp.slug, dirPaths })
      }
    }
    if (items.length === 0) return
    setBatchDeletingUnmanaged(true)
    try {
      const res = await api.batchDeleteUnmanagedSkills({ items })
      setHub(res.state)
      setBatchDeleteUnmanagedCollection(null)
      onNotify(res.message, res.failedCount > 0 ? 'info' : 'success')
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBatchDeletingUnmanaged(false)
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

  const externalUnmanagedCount = useMemo(
    () => unmanagedSkills.filter((u) => Boolean(u.origin?.isExternal)).length,
    [unmanagedSkills]
  )
  const driftCount = useMemo(
    () => unmanagedSkills.filter((u) => u.hasDrift).length,
    [unmanagedSkills]
  )
  const filteredWorkflowSkills = useMemo(() => {
    const q = workflowQuery.trim().toLowerCase()
    if (!q) return workflowSkills
    return workflowSkills.filter((skill) => {
      if (skill.slug.toLowerCase().includes(q)) return true
      if (skill.name.toLowerCase().includes(q)) return true
      if (skill.description.toLowerCase().includes(q)) return true
      if (skill.origin?.sourceLabel?.toLowerCase().includes(q)) return true
      if (skill.origin?.collectionLabel?.toLowerCase().includes(q)) return true
      return skill.targetStatuses.some((ts) => ts.agentLabel.toLowerCase().includes(q))
    })
  }, [workflowSkills, workflowQuery])

  const workflowGrouped = useMemo(
    () =>
      groupItemsByCollection(filteredWorkflowSkills, workflowSkills, {
        hasSearchQuery: workflowQuery.trim().length > 0,
        viewMode: workflowViewMode,
      }),
    [filteredWorkflowSkills, workflowSkills, workflowQuery, workflowViewMode]
  )

  const filteredUnmanagedSkills = useMemo(() => {
    const q = unmanagedQuery.trim().toLowerCase()
    return unmanagedSkills.filter((grp) => {
      if (unmanagedFilter === 'external' && !grp.origin?.isExternal) return false
      if (unmanagedFilter === 'drift' && !grp.hasDrift) return false
      if (!q) return true
      if (grp.slug.toLowerCase().includes(q)) return true
      if (grp.name.toLowerCase().includes(q)) return true
      if (grp.description.toLowerCase().includes(q)) return true
      if (grp.origin?.sourceLabel?.toLowerCase().includes(q)) return true
      if (grp.origin?.collectionLabel?.toLowerCase().includes(q)) return true
      return grp.locations.some(
        (loc) =>
          loc.dirPath.toLowerCase().includes(q) ||
          loc.agentLabels.some((lbl) => lbl.toLowerCase().includes(q))
      )
    })
  }, [unmanagedSkills, unmanagedQuery, unmanagedFilter])

  const unmanagedGrouped = useMemo(
    () =>
      groupItemsByCollection(filteredUnmanagedSkills, unmanagedSkills, {
        hasSearchQuery: unmanagedQuery.trim().length > 0,
        viewMode: unmanagedViewMode,
      }),
    [filteredUnmanagedSkills, unmanagedSkills, unmanagedQuery, unmanagedViewMode]
  )

  const toggleManagedCollectionExpanded = (collectionKey: string) => {
    setExpandedManagedCollections((prev) => {
      const next = new Set(prev)
      if (next.has(collectionKey)) next.delete(collectionKey)
      else next.add(collectionKey)
      return next
    })
  }

  const toggleUnmanagedCollectionExpanded = (collectionKey: string) => {
    setExpandedUnmanagedCollections((prev) => {
      const next = new Set(prev)
      if (next.has(collectionKey)) next.delete(collectionKey)
      else next.add(collectionKey)
      return next
    })
  }

  const renderCollectionIcon = (kind: string) => {
    switch (kind) {
      case 'well_known':
        return <Globe className="size-3.5 shrink-0 text-sky-600 dark:text-sky-400" strokeWidth={1.8} />
      case 'repo':
        return (
          <GitBranch
            className="size-3.5 shrink-0 text-indigo-600 dark:text-indigo-400"
            strokeWidth={1.8}
          />
        )
      case 'plugin':
        return (
          <Package
            className="size-3.5 shrink-0 text-violet-600 dark:text-violet-400"
            strokeWidth={1.8}
          />
        )
      case 'cli_bin':
        return (
          <Terminal
            className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
            strokeWidth={1.8}
          />
        )
      default:
        return <Layers className="size-3.5 shrink-0 text-muted-foreground" strokeWidth={1.8} />
    }
  }

  const renderCollectionViewSwitcher = (
    section: 'workflow' | 'unmanaged',
    mode: CollectionViewMode,
    onChange: (next: CollectionViewMode) => void
  ) => (
    <div
      role="group"
      aria-label="列表展示方式"
      data-collection-view-toggle={section}
      className="inline-flex items-center rounded-lg bg-muted p-0.5"
    >
      <button
        type="button"
        aria-pressed={mode === 'grouped'}
        data-view-mode="grouped"
        onClick={() => onChange('grouped')}
        className={clsx(
          'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
          mode === 'grouped'
            ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
            : 'text-muted-foreground hover:text-foreground'
        )}
      >
        <Layers className="size-3 shrink-0" strokeWidth={1.75} />
        <span>按来源</span>
      </button>
      <button
        type="button"
        aria-pressed={mode === 'flat'}
        data-view-mode="flat"
        onClick={() => onChange('flat')}
        className={clsx(
          'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
          mode === 'flat'
            ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
            : 'text-muted-foreground hover:text-foreground'
        )}
      >
        <LayoutList className="size-3 shrink-0" strokeWidth={1.75} />
        <span>平铺</span>
      </button>
    </div>
  )

  const toggleUnmanagedExpanded = (slug: string) => {
    setExpandedUnmanagedSlugs((prev) => {
      const next = new Set(prev)
      if (next.has(slug)) next.delete(slug)
      else next.add(slug)
      return next
    })
  }

  const toggleManagedExpanded = (slug: string) => {
    setExpandedManagedSlugs((prev) => {
      const next = new Set(prev)
      if (next.has(slug)) next.delete(slug)
      else next.add(slug)
      return next
    })
  }

  const renderLocationGridItem = (loc: DiscoveredSkillLocation, isDrift = false) => (
    <button
      key={loc.dirPath}
      type="button"
      title={`打开目录：${loc.dirPath}`}
      onClick={() => void handleRevealDir(loc.dirPath)}
      className={clsx(
        'group flex min-w-0 cursor-pointer items-center justify-between gap-2 rounded-md border px-2 py-1.5 text-left text-[11px] transition-colors',
        isDrift
          ? 'border-amber-500/30 bg-card/85 hover:border-amber-500/55 hover:bg-card'
          : 'border-border/60 bg-card/75 hover:border-foreground/25 hover:bg-card'
      )}
    >
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <span
          className={clsx(
            'shrink-0 rounded px-1.5 py-0.5 font-medium',
            isDrift
              ? 'bg-amber-500/15 text-amber-800 dark:text-amber-300'
              : 'bg-muted text-foreground'
          )}
        >
          {loc.agentLabels.join(' / ')}
        </span>
        {loc.isSymlink && (
          <span
            title="符号链接，删除时仅移除链接本身"
            className="inline-flex shrink-0 items-center gap-0.5 rounded bg-muted px-1 py-0.5 text-[10px] font-medium text-muted-foreground"
          >
            <Link2 className="size-2.5 shrink-0" strokeWidth={1.8} />
            <span>软链</span>
          </span>
        )}
        <code
          title={loc.dirPath}
          className="min-w-0 flex-1 truncate font-mono text-[10.5px] text-muted-foreground group-hover:text-foreground"
        >
          {loc.dirPath}
        </code>
      </div>
      <FolderOpen
        className="size-3 shrink-0 text-muted-foreground/60 transition-colors group-hover:text-foreground"
        strokeWidth={1.75}
      />
    </button>
  )

  const synthProjectOptions = useMemo(
    () => [
      { value: '', label: '全部项目近期经验' },
      ...projects.map((p) => ({ value: p, label: p })),
    ],
    [projects]
  )

  const renderManagedSkillRow = (skill: ManagedWorkflowSkill, isChild = false) => {
    const isPreviewLoading = busyKey === `preview:${skill.slug}`
    const isUpdating = busyKey === `update:${skill.slug}`
    const isExternal = skill.readOnly || Boolean(skill.origin?.isExternal)
    const externalLabel = skill.origin?.sourceLabel || '外部维护'
    const repoUrl = skill.origin?.repoUrl || ''
    const canUpdate = Boolean(skill.origin?.canUpdate) && !skill.sourceMissing
    const isManagedExpanded = expandedManagedSlugs.has(skill.slug)
    const shouldCollapseTargets = skill.targetStatuses.length > 6
    const priorityStatuses = skill.targetStatuses.filter((ts) => ts.status !== 'synced')
    const syncedStatuses = skill.targetStatuses.filter((ts) => ts.status === 'synced')
    const syncedLimit = Math.max(0, 5 - priorityStatuses.length)
    const visibleStatuses =
      shouldCollapseTargets && !isManagedExpanded
        ? [...priorityStatuses, ...syncedStatuses.slice(0, syncedLimit)]
        : skill.targetStatuses
    const hiddenSyncedCount =
      shouldCollapseTargets && !isManagedExpanded
        ? Math.max(0, syncedStatuses.length - syncedLimit)
        : 0
    const canCollapseManaged =
      shouldCollapseTargets && isManagedExpanded && syncedStatuses.length > syncedLimit

    return (
      <li
        key={skill.slug}
        data-managed-skill={skill.slug}
        className={clsx(
          'flex flex-wrap items-start justify-between gap-3 transition-colors',
          isChild ? 'py-2.5 pr-4 pl-9 hover:bg-muted/30' : 'px-4 py-3.5 hover:bg-muted/20'
        )}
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
            {!isChild && isExternal && <Badge tone="sky">{externalLabel}</Badge>}
            {!isChild && isExternal && repoUrl && renderRepoLink(repoUrl)}
            {skill.sourceMissing && <Badge tone="amber">外部源目录缺失</Badge>}
            {skill.extraFilesCount > 0 && (
              <Badge tone="zinc">含 {skill.extraFilesCount} 个附属文件</Badge>
            )}
            {skill.hasDrift && <Badge tone="amber">镜像待同步</Badge>}
          </div>

          {skill.description && (
            <p
              title={skill.description}
              className={clsx(
                'text-[12px] leading-5 text-muted-foreground',
                isChild ? 'line-clamp-1' : 'line-clamp-2'
              )}
            >
              {skill.description}
            </p>
          )}

          <div className="flex flex-wrap items-center gap-1.5">
            {visibleStatuses.map((ts) => renderTargetStatusChip(ts))}
            {hiddenSyncedCount > 0 && (
              <button
                type="button"
                aria-expanded={false}
                data-managed-targets-toggle={skill.slug}
                title={`展开其余 ${hiddenSyncedCount} 个已同步目标`}
                onClick={() => toggleManagedExpanded(skill.slug)}
                className="inline-flex cursor-pointer items-center gap-0.5 rounded-md border border-border/70 bg-muted/50 px-1.5 py-0.5 text-[10.5px] font-medium tabular-nums text-muted-foreground transition-colors hover:border-foreground/25 hover:bg-muted hover:text-foreground"
              >
                <span>+{hiddenSyncedCount} 已同步</span>
                <ChevronDown className="size-2.5 shrink-0" />
              </button>
            )}
            {canCollapseManaged && (
              <button
                type="button"
                aria-expanded={true}
                data-managed-targets-toggle={skill.slug}
                title="收起多余已同步目标"
                onClick={() => toggleManagedExpanded(skill.slug)}
                className="inline-flex cursor-pointer items-center gap-0.5 rounded-md border border-border/70 bg-muted/50 px-1.5 py-0.5 text-[10.5px] font-medium text-muted-foreground transition-colors hover:border-foreground/25 hover:bg-muted hover:text-foreground"
              >
                <span>收起</span>
                <ChevronUp className="size-2.5 shrink-0" />
              </button>
            )}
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
          <Button
            variant="ghost"
            size="sm"
            aria-label={`删除 ${skill.slug}`}
            title="删除 Skill"
            data-delete-managed-skill={skill.slug}
            className="px-2 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
            onClick={() => openDeleteManagedModal(skill)}
          >
            <Trash2 className="size-3.5" strokeWidth={1.75} />
          </Button>
        </div>
      </li>
    )
  }

  const renderUnmanagedSkillRow = (grp: DiscoveredSkillGroup, isChild = false) => {
    const isExternal = Boolean(grp.origin?.isExternal)
    const externalLabel = grp.origin?.sourceLabel || '外部安装'
    const repoUrl = grp.origin?.repoUrl || ''
    const updatableLoc = grp.locations.find((l) => l.origin?.canUpdate) ?? grp.locations[0]
    const canUpdate = Boolean(grp.origin?.canUpdate) && Boolean(updatableLoc)
    const isUpdating = busyKey === `update:${grp.slug}`
    const versionGroups = groupLocationsByContent(grp.locations, 'majority')
    const primaryGroup = versionGroups[0]
    const driftGroups = versionGroups.slice(1)
    const isExpanded = expandedUnmanagedSlugs.has(grp.slug)

    const driftAgentLabels: string[] = []
    const driftAgentSet = new Set<string>()
    for (const dg of driftGroups) {
      for (const lbl of dg.agentLabels) {
        if (!driftAgentSet.has(lbl)) {
          driftAgentSet.add(lbl)
          driftAgentLabels.push(lbl)
        }
      }
    }
    const primaryAgentLabels: string[] = []
    if (primaryGroup) {
      for (const lbl of primaryGroup.agentLabels) {
        if (!driftAgentSet.has(lbl) && !primaryAgentLabels.includes(lbl)) {
          primaryAgentLabels.push(lbl)
        }
      }
    }
    const summaryChips = [
      ...driftAgentLabels.map((label) => ({ label, isDrift: true })),
      ...primaryAgentLabels.map((label) => ({ label, isDrift: false })),
    ]
    const visibleSummaryChips = summaryChips.slice(0, 5)
    const hiddenHarnessCount = Math.max(0, summaryChips.length - visibleSummaryChips.length)

    return (
      <li
        key={grp.slug}
        data-unmanaged-skill={grp.slug}
        className={clsx(
          'transition-colors',
          isChild ? 'py-2.5 pr-4 pl-9 hover:bg-muted/30' : 'px-4 py-3.5 hover:bg-muted/15'
        )}
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1.5">
            <div className="flex flex-wrap items-center gap-1.5">
              <Archive
                className={clsx(
                  'size-3.5 shrink-0',
                  isExternal ? 'text-sky-600 dark:text-sky-400' : 'text-muted-foreground'
                )}
                strokeWidth={1.75}
              />
              <span className="font-mono text-[13px] font-semibold text-foreground">
                {grp.slug}
              </span>
              {!isChild && isExternal && <Badge tone="sky">{externalLabel}</Badge>}
              {!isChild && isExternal && repoUrl && renderRepoLink(repoUrl)}
              {grp.hasDrift && <Badge tone="amber">内容漂移</Badge>}
            </div>

            {grp.description && (
              <p
                title={grp.description}
                className={clsx(
                  'text-[12px] leading-5 text-muted-foreground',
                  isChild ? 'line-clamp-1' : 'line-clamp-2'
                )}
              >
                {grp.description}
              </p>
            )}

            {grp.locations.length === 1 ? (
              (() => {
                const loc = grp.locations[0]
                return (
                  <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                    <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 font-medium text-foreground">
                      {loc.agentLabels.join(' / ')}
                    </span>
                    {loc.isSymlink && (
                      <span
                        title="符号链接，删除时仅移除链接本身"
                        className="inline-flex shrink-0 items-center gap-0.5 rounded bg-muted px-1 py-0.5 text-[10px] font-medium text-muted-foreground"
                      >
                        <Link2 className="size-2.5 shrink-0" strokeWidth={1.8} />
                        <span>软链</span>
                      </span>
                    )}
                    <button
                      type="button"
                      title={`打开目录：${loc.dirPath}`}
                      onClick={() => void handleRevealDir(loc.dirPath)}
                      className="min-w-0 max-w-full cursor-pointer truncate font-mono text-[10.5px] text-muted-foreground transition-colors hover:text-foreground hover:underline"
                    >
                      {loc.dirPath}
                    </button>
                    <span className="shrink-0 tabular-nums">
                      {loc.lineCount} 行
                      {loc.extraFilesCount > 0 ? ` · ${loc.extraFilesCount} 个附属文件` : ''}
                    </span>
                  </div>
                )
              })()
            ) : (
              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                {visibleSummaryChips.map((chip) => (
                  <span
                    key={chip.label}
                    className={clsx(
                      'inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-medium',
                      chip.isDrift
                        ? 'bg-amber-500/15 text-amber-800 dark:text-amber-300'
                        : 'bg-muted text-foreground'
                    )}
                  >
                    {chip.isDrift && <AlertTriangle className="size-2.5 shrink-0" />}
                    <span>{chip.isDrift ? `差异 · ${chip.label}` : chip.label}</span>
                  </span>
                ))}
                {hiddenHarnessCount > 0 && (
                  <button
                    type="button"
                    aria-expanded={isExpanded}
                    title={
                      isExpanded
                        ? '收起全部副本路径'
                        : `展开查看其余 ${hiddenHarnessCount} 个 Harness 路径`
                    }
                    onClick={() => toggleUnmanagedExpanded(grp.slug)}
                    className="cursor-pointer rounded bg-muted/80 px-1.5 py-0.5 font-medium tabular-nums text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                  >
                    +{hiddenHarnessCount}
                  </button>
                )}
                {primaryGroup && (
                  <span className="tabular-nums text-muted-foreground">
                    共 {grp.locations.length} 处 · {primaryGroup.lineCount} 行
                    {primaryGroup.extraFilesCount > 0
                      ? ` · ${primaryGroup.extraFilesCount} 个附属文件`
                      : ''}
                  </span>
                )}
                <button
                  type="button"
                  aria-expanded={isExpanded}
                  data-unmanaged-paths-toggle={grp.slug}
                  onClick={() => toggleUnmanagedExpanded(grp.slug)}
                  className="inline-flex cursor-pointer items-center gap-0.5 rounded px-1.5 py-0.5 font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                >
                  <span>{isExpanded ? '收起路径' : '查看路径'}</span>
                  {isExpanded ? (
                    <ChevronUp className="size-3 shrink-0" />
                  ) : (
                    <ChevronDown className="size-3 shrink-0" />
                  )}
                </button>
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {canUpdate && updatableLoc && (
              <Button
                variant="ghost"
                size="sm"
                disabled={isUpdating}
                onClick={() => void handleUpdateExternalSkill(grp.slug, updatableLoc.dirPath)}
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
            <Button
              variant="ghost"
              size="sm"
              aria-label={`删除 ${grp.slug}`}
              title="删除本地副本"
              data-delete-unmanaged-skill={grp.slug}
              className="px-2 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
              onClick={() => openDeleteUnmanagedModal(grp)}
            >
              <Trash2 className="size-3.5" strokeWidth={1.75} />
            </Button>
          </div>
        </div>

        {isExpanded && grp.locations.length >= 2 && (
          <div
            data-unmanaged-paths-panel={grp.slug}
            className="mt-2.5 space-y-2 rounded-lg border border-border/60 bg-muted/20 p-2.5"
          >
            {versionGroups.length === 1 && primaryGroup ? (
              <>
                <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
                  <span className="font-medium tabular-nums text-foreground">
                    共 {primaryGroup.locations.length} 处一致副本 · {primaryGroup.lineCount} 行
                    {primaryGroup.extraFilesCount > 0
                      ? ` · ${primaryGroup.extraFilesCount} 个附属文件`
                      : ''}
                  </span>
                  {primaryGroup.updatedAt && (
                    <span className="tabular-nums">更新于 {primaryGroup.updatedAt}</span>
                  )}
                </div>
                <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                  {primaryGroup.locations.map((loc) => renderLocationGridItem(loc, false))}
                </div>
              </>
            ) : (
              versionGroups.map((ver, idx) => {
                const isDriftVer = idx > 0
                return (
                  <div
                    key={ver.hash}
                    className={clsx(
                      'space-y-1.5 rounded-md border p-2',
                      isDriftVer
                        ? 'border-amber-500/35 bg-amber-500/[0.05]'
                        : 'border-border/60 bg-card/40'
                    )}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge tone={isDriftVer ? 'amber' : 'zinc'}>
                          {isDriftVer ? `差异版本 ${idx}` : '主版本'}
                        </Badge>
                        <span className="tabular-nums text-muted-foreground">
                          {ver.locations.length} 处副本 · {ver.lineCount} 行
                          {ver.extraFilesCount > 0 ? ` · ${ver.extraFilesCount} 个附属文件` : ''}
                          {ver.updatedAt ? ` · ${ver.updatedAt}` : ''}
                        </span>
                      </div>
                      <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                        #{ver.hash.slice(0, 6)}
                      </span>
                    </div>
                    <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                      {ver.locations.map((loc) => renderLocationGridItem(loc, isDriftVer))}
                    </div>
                  </div>
                )
              })
            )}
          </div>
        )}
      </li>
    )
  }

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

              {workflowSkills.length > 0 && (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="relative w-full sm:w-72">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                    <Input
                      value={workflowQuery}
                      onChange={(e) => setWorkflowQuery(e.target.value)}
                      placeholder="搜索 Skill 名称、来源或 Harness…"
                      aria-label="搜索托管 Skill"
                      className={clsx('h-8 pl-8 text-xs', workflowQuery && 'pr-7')}
                    />
                    {workflowQuery && (
                      <button
                        type="button"
                        aria-label="清空搜索"
                        onClick={() => setWorkflowQuery('')}
                        className="absolute top-1/2 right-2 inline-flex size-4 -translate-y-1/2 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                      >
                        <X className="size-3" strokeWidth={1.8} />
                      </button>
                    )}
                  </div>

                  {workflowGrouped.hasCollections &&
                    renderCollectionViewSwitcher('workflow', workflowViewMode, setWorkflowViewMode)}
                </div>
              )}

              <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                {workflowSkills.length === 0 ? (
                  <div className="px-4 py-10 text-center text-xs text-muted-foreground">
                    暂无已托管的工作流 Skill，可从「未托管发现」一键收编，或点击右上角「新建 Skill」。
                  </div>
                ) : workflowGrouped.entries.length === 0 ? (
                  <div className="flex flex-col items-center justify-center gap-2.5 px-4 py-10 text-center text-xs text-muted-foreground">
                    <span>未找到匹配的托管 Skill</span>
                    <Button variant="outline" size="xs" onClick={() => setWorkflowQuery('')}>
                      重置搜索
                    </Button>
                  </div>
                ) : (
                  <ul className="divide-y divide-border/60">
                    {workflowGrouped.entries.map((entry) => {
                      if (entry.kind === 'single') {
                        return renderManagedSkillRow(entry.item, false)
                      }
                      const col = entry
                      const hasQuery = workflowQuery.trim().length > 0
                      const isExpanded = hasQuery || expandedManagedCollections.has(col.collectionKey)
                      const kindMeta = getCollectionKindBadge(col.collectionKind)
                      const updatableCount = col.items.filter(
                        (s) => Boolean(s.origin?.canUpdate) && !s.sourceMissing
                      ).length
                      const isBatchUpdating = busyKey === `batch-update:${col.collectionKey}`
                      const syncedSkillCount = col.items.filter(
                        (s) => !s.hasDrift && !s.sourceMissing
                      ).length
                      const needSyncSkillCount = col.items.length - syncedSkillCount

                      const harnessLabels: string[] = []
                      for (const s of col.items) {
                        for (const ts of s.targetStatuses) {
                          if (!harnessLabels.includes(ts.agentLabel)) {
                            harnessLabels.push(ts.agentLabel)
                          }
                        }
                      }
                      const visibleHarnesses = harnessLabels.slice(0, 5)
                      const hiddenHarnessCount = Math.max(
                        0,
                        harnessLabels.length - visibleHarnesses.length
                      )
                      const previewSlugs = col.items.slice(0, 4).map((s) => s.slug)
                      const moreSlugsCount = Math.max(0, col.items.length - previewSlugs.length)

                      return (
                        <li
                          key={col.collectionKey}
                          data-managed-collection={col.collectionKey}
                          className="transition-colors"
                        >
                          <div className="flex flex-wrap items-start justify-between gap-3 px-4 py-3.5 transition-colors hover:bg-muted/20">
                            <div className="min-w-0 flex-1 space-y-1.5">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <button
                                  type="button"
                                  aria-expanded={isExpanded}
                                  data-collection-toggle={col.collectionKey}
                                  onClick={() => toggleManagedCollectionExpanded(col.collectionKey)}
                                  className="group inline-flex cursor-pointer items-center gap-1.5 rounded-md text-left transition-colors"
                                >
                                  {renderCollectionIcon(col.collectionKind)}
                                  <span className="font-mono text-[13px] font-semibold text-foreground transition-colors group-hover:text-foreground/80">
                                    {col.collectionLabel}
                                  </span>
                                  <span
                                    className={clsx(
                                      'inline-flex items-center gap-0.5 rounded-md border px-1.5 py-[2px] text-[11px] leading-none font-medium tabular-nums transition-colors',
                                      isExpanded
                                        ? 'border-foreground/20 bg-muted text-foreground'
                                        : 'border-border/80 bg-muted/50 text-muted-foreground group-hover:border-foreground/20 group-hover:bg-muted group-hover:text-foreground'
                                    )}
                                  >
                                    <span>{col.totalCount} 个 Skill</span>
                                    {isExpanded ? (
                                      <ChevronDown className="size-3 shrink-0" strokeWidth={1.85} />
                                    ) : (
                                      <ChevronRight className="size-3 shrink-0" strokeWidth={1.85} />
                                    )}
                                  </span>
                                </button>
                                <Badge tone={kindMeta.tone}>{kindMeta.label}</Badge>
                                {col.repoUrl && (
                                  <button
                                    type="button"
                                    title={col.repoUrl}
                                    aria-label={`打开外部链接 ${col.collectionLabel}`}
                                    onClick={(e) => {
                                      e.stopPropagation()
                                      void handleOpenRepoUrl(col.repoUrl)
                                    }}
                                    className="inline-flex size-5 cursor-pointer items-center justify-center rounded-md border border-border/70 bg-muted/40 text-muted-foreground transition-colors hover:border-foreground/25 hover:bg-muted hover:text-foreground"
                                  >
                                    <ExternalLink className="size-3" strokeWidth={1.75} />
                                  </button>
                                )}
                                {hasQuery && (
                                  <Badge tone="emerald" className="tabular-nums">
                                    命中 {col.items.length} / {col.totalCount}
                                  </Badge>
                                )}
                              </div>

                              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                                {visibleHarnesses.map((lbl) => (
                                  <span
                                    key={lbl}
                                    className="rounded bg-muted px-1.5 py-0.5 font-medium text-foreground"
                                  >
                                    {lbl}
                                  </span>
                                ))}
                                {hiddenHarnessCount > 0 && (
                                  <span className="rounded bg-muted/80 px-1.5 py-0.5 font-medium tabular-nums text-muted-foreground">
                                    +{hiddenHarnessCount}
                                  </span>
                                )}
                                {syncedSkillCount > 0 && (
                                  <span className="inline-flex items-center gap-1 rounded bg-emerald-500/10 px-1.5 py-0.5 font-medium tabular-nums text-emerald-700 dark:text-emerald-400">
                                    <CheckCircle2 className="size-2.5 shrink-0" />
                                    <span>已同步 {syncedSkillCount}</span>
                                  </span>
                                )}
                                {needSyncSkillCount > 0 && (
                                  <span className="inline-flex items-center gap-1 rounded bg-amber-500/15 px-1.5 py-0.5 font-medium tabular-nums text-amber-800 dark:text-amber-300">
                                    <AlertTriangle className="size-2.5 shrink-0" />
                                    <span>需同步 {needSyncSkillCount}</span>
                                  </span>
                                )}
                                <span className="truncate font-mono text-[10.5px] text-muted-foreground">
                                  {previewSlugs.join(' · ')}
                                  {moreSlugsCount > 0 ? ` +${moreSlugsCount}` : ''}
                                </span>
                              </div>
                            </div>

                            <div className="flex shrink-0 items-center gap-1">
                              {updatableCount > 0 && (
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={isBatchUpdating}
                                  data-batch-update-collection={col.collectionKey}
                                  onClick={() => void handleBatchUpdateManagedCollection(col)}
                                  title={`更新组内 ${updatableCount} 个可更新的外部 Skill`}
                                >
                                  <RefreshCw
                                    className={clsx(
                                      'size-3.5',
                                      isBatchUpdating && 'animate-spin'
                                    )}
                                    strokeWidth={1.75}
                                  />
                                  <span>{isBatchUpdating ? '更新中…' : '整组更新'}</span>
                                </Button>
                              )}
                              <Button
                                variant="ghost"
                                size="sm"
                                aria-label={`整组删除 ${col.collectionLabel}`}
                                title="整组删除"
                                data-batch-delete-managed-collection={col.collectionKey}
                                className="px-2 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                                onClick={() => openBatchDeleteManagedModal(col)}
                              >
                                <Trash2 className="size-3.5" strokeWidth={1.75} />
                              </Button>
                            </div>
                          </div>

                          {isExpanded && (
                            <div
                              data-managed-collection-body={col.collectionKey}
                              className="border-t border-border/55 bg-muted/[0.22]"
                            >
                              <ul className="divide-y divide-border/45">
                                {col.items.map((skill) => renderManagedSkillRow(skill, true))}
                              </ul>
                            </div>
                          )}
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

              {unmanagedSkills.length > 0 && (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="relative w-full sm:w-72">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                    <Input
                      value={unmanagedQuery}
                      onChange={(e) => setUnmanagedQuery(e.target.value)}
                      placeholder="搜索 Skill 名称、来源、描述或 Harness…"
                      aria-label="搜索未托管 Skill"
                      className={clsx('h-8 pl-8 text-xs', unmanagedQuery && 'pr-7')}
                    />
                    {unmanagedQuery && (
                      <button
                        type="button"
                        aria-label="清空搜索"
                        onClick={() => setUnmanagedQuery('')}
                        className="absolute top-1/2 right-2 inline-flex size-4 -translate-y-1/2 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                      >
                        <X className="size-3" strokeWidth={1.8} />
                      </button>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <div
                      role="group"
                      aria-label="未托管状态筛选"
                      className="inline-flex items-center rounded-lg bg-muted p-0.5"
                    >
                      <button
                        type="button"
                        aria-pressed={unmanagedFilter === 'all'}
                        onClick={() => setUnmanagedFilter('all')}
                        className={clsx(
                          'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                          unmanagedFilter === 'all'
                            ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                            : 'text-muted-foreground hover:text-foreground'
                        )}
                      >
                        <span>全部</span>
                        <span className="rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                          {unmanagedSkills.length}
                        </span>
                      </button>

                      <button
                        type="button"
                        aria-pressed={unmanagedFilter === 'external'}
                        onClick={() => setUnmanagedFilter('external')}
                        className={clsx(
                          'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                          unmanagedFilter === 'external'
                            ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                            : 'text-muted-foreground hover:text-foreground'
                        )}
                      >
                        <span>外部安装</span>
                        <span className="rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                          {externalUnmanagedCount}
                        </span>
                      </button>

                      <button
                        type="button"
                        aria-pressed={unmanagedFilter === 'drift'}
                        onClick={() => setUnmanagedFilter('drift')}
                        className={clsx(
                          'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                          unmanagedFilter === 'drift'
                            ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                            : driftCount > 0
                              ? 'text-muted-foreground hover:text-foreground'
                              : 'text-muted-foreground/60 hover:text-muted-foreground'
                        )}
                      >
                        <span>内容漂移</span>
                        <span
                          className={clsx(
                            'rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                            driftCount > 0
                              ? 'bg-amber-500/20 font-medium text-amber-800 dark:text-amber-300'
                              : 'bg-secondary text-muted-foreground'
                          )}
                        >
                          {driftCount}
                        </span>
                      </button>
                    </div>

                    {unmanagedGrouped.hasCollections &&
                      renderCollectionViewSwitcher(
                        'unmanaged',
                        unmanagedViewMode,
                        setUnmanagedViewMode
                      )}
                  </div>
                </div>
              )}

              <div className="overflow-hidden rounded-xl border border-border/70 bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                {unmanagedSkills.length === 0 ? (
                  <div className="px-4 py-10 text-center text-xs text-muted-foreground">
                    本机暂未发现散落的未托管 Skill。
                  </div>
                ) : unmanagedGrouped.entries.length === 0 ? (
                  <div className="flex flex-col items-center justify-center gap-2.5 px-4 py-10 text-center text-xs text-muted-foreground">
                    <span>未找到匹配的未托管 Skill</span>
                    <Button
                      variant="outline"
                      size="xs"
                      onClick={() => {
                        setUnmanagedQuery('')
                        setUnmanagedFilter('all')
                      }}
                    >
                      重置筛选
                    </Button>
                  </div>
                ) : (
                  <ul className="divide-y divide-border/60">
                    {unmanagedGrouped.entries.map((entry) => {
                      if (entry.kind === 'single') {
                        return renderUnmanagedSkillRow(entry.item, false)
                      }
                      const col = entry
                      const hasQuery = unmanagedQuery.trim().length > 0
                      const isExpanded =
                        hasQuery || expandedUnmanagedCollections.has(col.collectionKey)
                      const kindMeta = getCollectionKindBadge(col.collectionKind)
                      const updatableCount = col.items.filter((g) =>
                        Boolean(g.origin?.canUpdate)
                      ).length
                      const isBatchUpdating = busyKey === `batch-update:${col.collectionKey}`
                      const groupDriftCount = col.items.filter((g) => g.hasDrift).length

                      const harnessLabels: string[] = []
                      for (const g of col.items) {
                        for (const loc of g.locations) {
                          for (const lbl of loc.agentLabels) {
                            if (!harnessLabels.includes(lbl)) {
                              harnessLabels.push(lbl)
                            }
                          }
                        }
                      }
                      const visibleHarnesses = harnessLabels.slice(0, 5)
                      const hiddenHarnessCount = Math.max(
                        0,
                        harnessLabels.length - visibleHarnesses.length
                      )
                      const previewSlugs = col.items.slice(0, 4).map((g) => g.slug)
                      const moreSlugsCount = Math.max(0, col.items.length - previewSlugs.length)

                      return (
                        <li
                          key={col.collectionKey}
                          data-unmanaged-collection={col.collectionKey}
                          className="transition-colors"
                        >
                          <div className="flex flex-wrap items-start justify-between gap-3 px-4 py-3.5 transition-colors hover:bg-muted/15">
                            <div className="min-w-0 flex-1 space-y-1.5">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <button
                                  type="button"
                                  aria-expanded={isExpanded}
                                  data-collection-toggle={col.collectionKey}
                                  onClick={() =>
                                    toggleUnmanagedCollectionExpanded(col.collectionKey)
                                  }
                                  className="group inline-flex cursor-pointer items-center gap-1.5 rounded-md text-left transition-colors"
                                >
                                  {renderCollectionIcon(col.collectionKind)}
                                  <span className="font-mono text-[13px] font-semibold text-foreground transition-colors group-hover:text-foreground/80">
                                    {col.collectionLabel}
                                  </span>
                                  <span
                                    className={clsx(
                                      'inline-flex items-center gap-0.5 rounded-md border px-1.5 py-[2px] text-[11px] leading-none font-medium tabular-nums transition-colors',
                                      isExpanded
                                        ? 'border-foreground/20 bg-muted text-foreground'
                                        : 'border-border/80 bg-muted/50 text-muted-foreground group-hover:border-foreground/20 group-hover:bg-muted group-hover:text-foreground'
                                    )}
                                  >
                                    <span>{col.totalCount} 个 Skill</span>
                                    {isExpanded ? (
                                      <ChevronDown className="size-3 shrink-0" strokeWidth={1.85} />
                                    ) : (
                                      <ChevronRight className="size-3 shrink-0" strokeWidth={1.85} />
                                    )}
                                  </span>
                                </button>
                                <Badge tone={kindMeta.tone}>{kindMeta.label}</Badge>
                                {col.repoUrl && (
                                  <button
                                    type="button"
                                    title={col.repoUrl}
                                    aria-label={`打开外部链接 ${col.collectionLabel}`}
                                    onClick={(e) => {
                                      e.stopPropagation()
                                      void handleOpenRepoUrl(col.repoUrl)
                                    }}
                                    className="inline-flex size-5 cursor-pointer items-center justify-center rounded-md border border-border/70 bg-muted/40 text-muted-foreground transition-colors hover:border-foreground/25 hover:bg-muted hover:text-foreground"
                                  >
                                    <ExternalLink className="size-3" strokeWidth={1.75} />
                                  </button>
                                )}
                                {hasQuery && (
                                  <Badge tone="emerald" className="tabular-nums">
                                    命中 {col.items.length} / {col.totalCount}
                                  </Badge>
                                )}
                              </div>

                              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                                {visibleHarnesses.map((lbl) => (
                                  <span
                                    key={lbl}
                                    className="rounded bg-muted px-1.5 py-0.5 font-medium text-foreground"
                                  >
                                    {lbl}
                                  </span>
                                ))}
                                {hiddenHarnessCount > 0 && (
                                  <span className="rounded bg-muted/80 px-1.5 py-0.5 font-medium tabular-nums text-muted-foreground">
                                    +{hiddenHarnessCount}
                                  </span>
                                )}
                                {groupDriftCount > 0 && (
                                  <Badge tone="amber" className="tabular-nums">
                                    {groupDriftCount} 项内容漂移
                                  </Badge>
                                )}
                                <span className="truncate font-mono text-[10.5px] text-muted-foreground">
                                  {previewSlugs.join(' · ')}
                                  {moreSlugsCount > 0 ? ` +${moreSlugsCount}` : ''}
                                </span>
                              </div>
                            </div>

                            <div className="flex shrink-0 items-center gap-1.5">
                              {updatableCount > 0 && (
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={isBatchUpdating}
                                  data-batch-update-collection={col.collectionKey}
                                  onClick={() => void handleBatchUpdateUnmanagedCollection(col)}
                                  title={`更新组内 ${updatableCount} 个可更新的外部 Skill`}
                                >
                                  <RefreshCw
                                    className={clsx(
                                      'size-3.5',
                                      isBatchUpdating && 'animate-spin'
                                    )}
                                    strokeWidth={1.75}
                                  />
                                  <span>{isBatchUpdating ? '更新中…' : '整组更新'}</span>
                                </Button>
                              )}
                              <Button
                                variant="outline"
                                size="sm"
                                data-batch-adopt-collection={col.collectionKey}
                                onClick={() => openBatchAdoptModal(col)}
                              >
                                <Share2 className="size-3.5" strokeWidth={1.8} />
                                <span>整组接入</span>
                              </Button>
                              <Button
                                variant="ghost"
                                size="sm"
                                aria-label={`整组删除 ${col.collectionLabel}`}
                                title="整组删除"
                                data-batch-delete-unmanaged-collection={col.collectionKey}
                                className="px-2 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                                onClick={() => openBatchDeleteUnmanagedModal(col)}
                              >
                                <Trash2 className="size-3.5" strokeWidth={1.75} />
                              </Button>
                            </div>
                          </div>

                          {isExpanded && (
                            <div
                              data-unmanaged-collection-body={col.collectionKey}
                              className="border-t border-border/55 bg-muted/[0.22]"
                            >
                              <ul className="divide-y divide-border/45">
                                {col.items.map((grp) => renderUnmanagedSkillRow(grp, true))}
                              </ul>
                            </div>
                          )}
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

      {/* 托管工作流 Skill 安全删除确认弹窗 */}
      <Dialog
        open={Boolean(deleteManagedSkill)}
        onClose={() => {
          if (!deletingManaged) setDeleteManagedSkill(null)
        }}
        size="md"
      >
        {deleteManagedSkill && (() => {
          const isExternal =
            deleteManagedSkill.readOnly || Boolean(deleteManagedSkill.origin?.isExternal)
          const isPlugin = deleteManagedSkill.origin?.sourceKind === 'plugin_manifest'
          const sourcePath =
            deleteManagedSkill.externalSourcePath || deleteManagedSkill.canonicalPath
          const mirrorStatuses = deleteManagedSkill.targetStatuses.filter(
            (ts) => ts.status !== 'source'
          )
          const externalSourceDisabled = isPlugin || deleteManagedSkill.sourceMissing
          return (
            <>
              <DialogTitle
                data-delete-managed-dialog={deleteManagedSkill.slug}
                className="flex flex-wrap items-center gap-2"
              >
                <span>
                  {isExternal
                    ? `移除外部 Skill · ${deleteManagedSkill.slug}`
                    : `删除工作流 Skill · ${deleteManagedSkill.slug}`}
                </span>
                {isExternal && (
                  <Badge tone="sky">
                    {deleteManagedSkill.origin?.sourceLabel || '外部维护'}
                  </Badge>
                )}
              </DialogTitle>
              <DialogDescription>
                {isExternal
                  ? '从 Sevo 托管列表中移除该外部 Skill，默认仅清理 Sevo 分发的只读镜像并保留外部源目录。'
                  : '删除 Sevo 真源中的该工作流 Skill，并可选择是否同时清理各 Harness 的托管副本。'}
              </DialogDescription>

              <DialogBody className="space-y-3">
                {!isExternal ? (
                  <>
                    <div className="space-y-1.5 rounded-xl border border-border/70 bg-muted/25 p-3 text-xs">
                      <div className="font-medium text-foreground">将删除 Sevo 真源目录</div>
                      <code className="block break-all rounded-md bg-card/90 px-2 py-1 font-mono text-[11px] text-muted-foreground ring-1 ring-border/60">
                        {deleteManagedSkill.canonicalPath || `~/.sevo/skills/${deleteManagedSkill.slug}`}
                      </code>
                    </div>

                    {mirrorStatuses.length > 0 ? (
                      <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-border/75 bg-card p-3 text-xs transition-colors hover:border-foreground/20">
                        <input
                          type="checkbox"
                          checked={deleteManagedMirrors}
                          disabled={deletingManaged}
                          onChange={(e) => setDeleteManagedMirrors(e.target.checked)}
                          className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive"
                        />
                        <div className="min-w-0 flex-1 space-y-2">
                          <div className="font-medium text-foreground">
                            同时清理已同步的 Harness 副本
                          </div>
                          <div className="flex flex-wrap gap-1.5">
                            {mirrorStatuses.map((ts) => (
                              <span
                                key={ts.agentId}
                                title={ts.skillsDir}
                                className="rounded-md bg-muted px-1.5 py-0.5 text-[10.5px] font-medium text-foreground"
                              >
                                {ts.agentLabel}
                              </span>
                            ))}
                          </div>
                          {!deleteManagedMirrors && (
                            <p className="text-[11px] leading-4.5 text-muted-foreground">
                              取消勾选后仅移除 Sevo 托管标记，各 Harness 中的原文件将保持原样。
                            </p>
                          )}
                        </div>
                      </label>
                    ) : (
                      <div className="rounded-xl border border-border/60 bg-muted/20 px-3 py-2.5 text-xs text-muted-foreground">
                        当前无已同步的 Harness 副本，本次仅删除 Sevo 真源目录。
                      </div>
                    )}
                  </>
                ) : (
                  <>
                    {mirrorStatuses.length > 0 && (
                      <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-border/75 bg-card p-3 text-xs transition-colors hover:border-foreground/20">
                        <input
                          type="checkbox"
                          checked={deleteManagedMirrors}
                          disabled={deletingManaged}
                          onChange={(e) => setDeleteManagedMirrors(e.target.checked)}
                          className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive"
                        />
                        <div className="min-w-0 flex-1 space-y-2">
                          <div className="font-medium text-foreground">
                            同时清理 Sevo 分发的只读镜像副本
                          </div>
                          <div className="flex flex-wrap gap-1.5">
                            {mirrorStatuses.map((ts) => (
                              <span
                                key={ts.agentId}
                                title={ts.skillsDir}
                                className="rounded-md bg-muted px-1.5 py-0.5 text-[10.5px] font-medium text-foreground"
                              >
                                {ts.agentLabel}
                              </span>
                            ))}
                          </div>
                        </div>
                      </label>
                    )}

                    <label
                      className={clsx(
                        'flex items-start gap-2.5 rounded-xl border p-3 text-xs transition-colors',
                        externalSourceDisabled
                          ? 'cursor-not-allowed border-border/60 bg-muted/20 opacity-80'
                          : deleteManagedExternalSource
                            ? 'cursor-pointer border-destructive/45 bg-destructive/[0.05]'
                            : 'cursor-pointer border-border/75 bg-card hover:border-foreground/20'
                      )}
                    >
                      <input
                        type="checkbox"
                        checked={deleteManagedExternalSource}
                        disabled={deletingManaged || externalSourceDisabled}
                        onChange={(e) => setDeleteManagedExternalSource(e.target.checked)}
                        className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive disabled:cursor-not-allowed"
                      />
                      <div className="min-w-0 flex-1 space-y-1.5">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-medium text-foreground">同时删除外部源目录</span>
                          <Badge tone="zinc">默认保护</Badge>
                        </div>
                        <code
                          title={sourcePath}
                          className="block truncate rounded-md bg-muted/60 px-2 py-1 font-mono text-[10.5px] text-muted-foreground"
                        >
                          {sourcePath}
                        </code>
                        {isPlugin ? (
                          <p className="text-[11px] leading-4.5 text-amber-700 dark:text-amber-300">
                            插件内置 Skill 请在对应插件中卸载
                          </p>
                        ) : deleteManagedSkill.sourceMissing ? (
                          <p className="text-[11px] leading-4.5 text-muted-foreground">
                            外部源目录当前不存在，无需清理。
                          </p>
                        ) : (
                          <p className="text-[11px] leading-4.5 text-muted-foreground">
                            默认不勾选以保护外部安装源；仅允许删除位于已知 Harness Skills 目录内的源目录。
                          </p>
                        )}
                      </div>
                    </label>
                  </>
                )}

                <div className="flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-3 py-2.5 text-[11.5px] leading-4.5 text-amber-900 dark:text-amber-200">
                  <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.8} />
                  <span>
                    真实目录删除前会自动备份至 ~/.sevo/trash/skills/；软链仅移除链接本身。
                  </span>
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={deletingManaged}
                  onClick={() => setDeleteManagedSkill(null)}
                >
                  取消
                </Button>
                <Button
                  variant="destructive"
                  data-confirm-delete-managed={deleteManagedSkill.slug}
                  disabled={deletingManaged}
                  onClick={() => void handleConfirmDeleteManaged()}
                >
                  {deletingManaged && <Loader2 className="size-3.5 animate-spin" />}
                  <span>{isExternal ? '确认移除' : '确认删除'}</span>
                </Button>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 未托管发现按副本勾选安全删除弹窗 */}
      <Dialog
        open={Boolean(deleteUnmanagedGroup)}
        onClose={() => {
          if (!deletingUnmanaged) setDeleteUnmanagedGroup(null)
        }}
        size="lg"
      >
        {deleteUnmanagedGroup && (() => {
          const allLocs = deleteUnmanagedGroup.locations
          const selectablePaths = allLocs
            .filter((l) => l.origin?.sourceKind !== 'plugin_manifest')
            .map((l) => l.dirPath)
          const driftSelectablePaths = deleteUnmanagedVersionGroups
            .slice(1)
            .flatMap((ver) => ver.locations)
            .filter((l) => l.origin?.sourceKind !== 'plugin_manifest')
            .map((l) => l.dirPath)
          const selectedCount = allLocs.filter((l) => deleteUnmanagedPaths.has(l.dirPath)).length
          return (
            <>
              <DialogTitle
                data-delete-unmanaged-dialog={deleteUnmanagedGroup.slug}
                className="flex flex-wrap items-center gap-2"
              >
                <span>删除未托管 Skill · {deleteUnmanagedGroup.slug}</span>
                {deleteUnmanagedGroup.hasDrift && <Badge tone="amber">内容漂移</Badge>}
              </DialogTitle>
              <DialogDescription>
                勾选需要清理的本地副本目录，未勾选的副本会保持完好无损。
              </DialogDescription>

              <DialogBody className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/65 bg-muted/25 px-3 py-2 text-xs">
                  <span className="font-medium tabular-nums text-foreground" data-delete-selected-summary>
                    已选 {selectedCount} / {allLocs.length} 处副本
                  </span>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {deleteUnmanagedGroup.hasDrift && driftSelectablePaths.length > 0 && (
                      <Button
                        variant="outline"
                        size="xs"
                        data-select-drift-only
                        disabled={deletingUnmanaged}
                        onClick={() => setDeleteUnmanagedPaths(new Set(driftSelectablePaths))}
                      >
                        <AlertTriangle className="size-3 text-amber-500" strokeWidth={1.8} />
                        <span>仅选差异副本</span>
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={deletingUnmanaged || selectablePaths.length === 0}
                      onClick={() => setDeleteUnmanagedPaths(new Set(selectablePaths))}
                    >
                      全选
                    </Button>
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={deletingUnmanaged || selectedCount === 0}
                      onClick={() => setDeleteUnmanagedPaths(new Set())}
                    >
                      清空
                    </Button>
                  </div>
                </div>

                <div className="max-h-[42vh] space-y-2.5 overflow-y-auto pr-1">
                  {deleteUnmanagedVersionGroups.map((ver, verIdx) => {
                    const isDriftVer = deleteUnmanagedVersionGroups.length > 1 && verIdx > 0
                    return (
                      <div
                        key={ver.hash}
                        className={clsx(
                          'space-y-1.5 rounded-xl border p-2.5',
                          isDriftVer
                            ? 'border-amber-500/35 bg-amber-500/[0.04]'
                            : 'border-border/70 bg-muted/15'
                        )}
                      >
                        {deleteUnmanagedVersionGroups.length > 1 && (
                          <div className="flex flex-wrap items-center justify-between gap-2 px-0.5 text-[11px]">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <Badge tone={isDriftVer ? 'amber' : 'zinc'}>
                                {isDriftVer ? `差异版本 ${verIdx}` : '主版本'}
                              </Badge>
                              <span className="tabular-nums text-muted-foreground">
                                {ver.locations.length} 处副本 · {ver.lineCount} 行
                                {ver.extraFilesCount > 0 ? ` · ${ver.extraFilesCount} 个附属文件` : ''}
                              </span>
                            </div>
                            <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                              #{ver.hash.slice(0, 6)}
                            </span>
                          </div>
                        )}

                        <div className="space-y-1.5">
                          {ver.locations.map((loc) => {
                            const isPlugin = loc.origin?.sourceKind === 'plugin_manifest'
                            const checked = !isPlugin && deleteUnmanagedPaths.has(loc.dirPath)
                            return (
                              <label
                                key={loc.dirPath}
                                data-delete-location-row={loc.dirPath}
                                className={clsx(
                                  'flex items-start gap-2.5 rounded-lg border px-2.5 py-2 text-xs transition-colors',
                                  isPlugin
                                    ? 'cursor-not-allowed border-border/55 bg-muted/25 opacity-75'
                                    : checked
                                      ? isDriftVer
                                        ? 'cursor-pointer border-amber-500/50 bg-card'
                                        : 'cursor-pointer border-destructive/40 bg-card'
                                      : 'cursor-pointer border-border/65 bg-card/70 hover:border-foreground/20 hover:bg-card'
                                )}
                              >
                                <input
                                  type="checkbox"
                                  checked={checked}
                                  disabled={deletingUnmanaged || isPlugin}
                                  onChange={() => toggleDeleteUnmanagedPath(loc.dirPath)}
                                  className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive disabled:cursor-not-allowed"
                                />
                                <div className="min-w-0 flex-1 space-y-1">
                                  <div className="flex flex-wrap items-center justify-between gap-2">
                                    <div className="flex flex-wrap items-center gap-1.5">
                                      <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium text-foreground">
                                        {loc.agentLabels.join(' / ')}
                                      </span>
                                      {loc.isSymlink && (
                                        <span className="inline-flex items-center gap-0.5 rounded bg-secondary px-1.5 py-0.5 text-[10.5px] font-medium text-muted-foreground">
                                          <Link2 className="size-2.5 shrink-0" strokeWidth={1.8} />
                                          <span>软链</span>
                                        </span>
                                      )}
                                      {isDriftVer && (
                                        <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10.5px] font-medium text-amber-800 dark:text-amber-300">
                                          差异
                                        </span>
                                      )}
                                      {isPlugin && (
                                        <span className="text-[11px] font-medium text-amber-700 dark:text-amber-300">
                                          插件内置，请通过插件卸载
                                        </span>
                                      )}
                                    </div>
                                    <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                                      {loc.lineCount} 行
                                      {loc.extraFilesCount > 0 ? ` · ${loc.extraFilesCount} 附属` : ''}
                                    </span>
                                  </div>
                                  <code
                                    title={loc.dirPath}
                                    className="block truncate font-mono text-[10.5px] text-muted-foreground"
                                  >
                                    {loc.dirPath}
                                  </code>
                                </div>
                              </label>
                            )
                          })}
                        </div>
                      </div>
                    )
                  })}
                </div>

                <div className="flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-3 py-2.5 text-[11.5px] leading-4.5 text-amber-900 dark:text-amber-200">
                  <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.8} />
                  <span>
                    真实目录删除前会自动备份至 ~/.sevo/trash/skills/；软链仅移除链接本身，不删除指向目录。
                  </span>
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={deletingUnmanaged}
                  onClick={() => setDeleteUnmanagedGroup(null)}
                >
                  取消
                </Button>
                <Button
                  variant="destructive"
                  data-confirm-delete-unmanaged={deleteUnmanagedGroup.slug}
                  disabled={deletingUnmanaged || selectedCount === 0}
                  onClick={() => void handleConfirmDeleteUnmanaged()}
                >
                  {deletingUnmanaged && <Loader2 className="size-3.5 animate-spin" />}
                  <span>确认删除 {selectedCount} 处</span>
                </Button>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 整组接入弹窗 */}
      <Dialog
        open={Boolean(batchAdoptCollection)}
        onClose={() => {
          if (!batchAdopting) setBatchAdoptCollection(null)
        }}
        size="lg"
      >
        {batchAdoptCollection && (() => {
          const kindMeta = getCollectionKindBadge(batchAdoptCollection.collectionKind)
          const selectedCount = batchAdoptCollection.items.filter((g) =>
            batchAdoptSlugs.has(g.slug)
          ).length
          return (
            <>
              <DialogTitle
                data-batch-adopt-dialog={batchAdoptCollection.collectionKey}
                className="flex flex-wrap items-center gap-2"
              >
                <span>整组接入 · {batchAdoptCollection.collectionLabel}</span>
                <Badge tone="zinc" className="tabular-nums">
                  {batchAdoptCollection.items.length} 个 Skill
                </Badge>
                <Badge tone={kindMeta.tone}>{kindMeta.label}</Badge>
              </DialogTitle>
              <DialogDescription>
                {batchAdoptMode === 'external_readonly'
                  ? '以外部原目录为只读真源单向分发到所选 Harness，绝不改写原目录正文或写入托管标记。'
                  : '将所选 Skill 实体复制到 ~/.sevo/skills/ 统一托管，原位置保留文件并同步到所选 Harness。'}
              </DialogDescription>

              <DialogBody className="space-y-4">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <button
                    type="button"
                    onClick={() => setBatchAdoptMode('external_readonly')}
                    className={clsx(
                      'flex cursor-pointer flex-col gap-1 rounded-xl border p-3 text-left transition-colors',
                      batchAdoptMode === 'external_readonly'
                        ? 'border-sky-500/60 bg-sky-500/[0.06] text-foreground'
                        : 'border-border/75 bg-card text-muted-foreground hover:border-border hover:text-foreground'
                    )}
                  >
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Lock
                        className="size-3.5 shrink-0 text-sky-600 dark:text-sky-400"
                        strokeWidth={1.8}
                      />
                      <span className="text-xs font-semibold text-foreground">
                        外部维护与只读分发
                      </span>
                      <Badge tone="sky">推荐</Badge>
                    </div>
                    <p className="text-[11.5px] leading-4.5 text-muted-foreground">
                      保留各原目录为只读真源，仅向勾选的 Harness 单向同步副本。
                    </p>
                  </button>

                  <button
                    type="button"
                    onClick={() => setBatchAdoptMode('sevo_managed')}
                    className={clsx(
                      'flex cursor-pointer flex-col gap-1 rounded-xl border p-3 text-left transition-colors',
                      batchAdoptMode === 'sevo_managed'
                        ? 'border-emerald-500/60 bg-emerald-500/[0.06] text-foreground'
                        : 'border-border/75 bg-card text-muted-foreground hover:border-border hover:text-foreground'
                    )}
                  >
                    <div className="flex flex-wrap items-center gap-1.5">
                      <ShieldCheck
                        className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                        strokeWidth={1.8}
                      />
                      <span className="text-xs font-semibold text-foreground">
                        交给 Sevo 托管演进
                      </span>
                    </div>
                    <p className="text-[11.5px] leading-4.5 text-muted-foreground">
                      纳入 ~/.sevo/skills 统一编辑，后续可随经验持续更新完善。
                    </p>
                  </button>
                </div>

                <div className="space-y-2">
                  <div className="flex items-center justify-between text-xs">
                    <label className="font-medium text-foreground">单向分发目标 Harness</label>
                    <span className="tabular-nums text-muted-foreground">
                      已选 {batchAdoptTargets.length} 个
                    </span>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {(batchAdoptShowAllTargets ? agentTargets : installedTargets).map((t) =>
                      renderTargetChip(t, batchAdoptTargets.includes(t.id), () =>
                        setBatchAdoptTargets((prev) =>
                          prev.includes(t.id) ? prev.filter((x) => x !== t.id) : [...prev, t.id]
                        )
                      )
                    )}
                  </div>
                  {agentTargets.length > installedTargets.length && (
                    <button
                      type="button"
                      onClick={() => setBatchAdoptShowAllTargets((v) => !v)}
                      className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
                    >
                      {batchAdoptShowAllTargets ? (
                        <ChevronUp className="size-3" />
                      ) : (
                        <ChevronDown className="size-3" />
                      )}
                      <span>
                        {batchAdoptShowAllTargets
                          ? '仅显示本机已安装的 Harness'
                          : `展开其余 ${agentTargets.length - installedTargets.length} 个未安装 Harness`}
                      </span>
                    </button>
                  )}
                </div>

                <div className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/65 bg-muted/25 px-3 py-2 text-xs">
                    <span className="font-medium tabular-nums text-foreground">
                      已选 {selectedCount} / {batchAdoptCollection.items.length} 个 Skill
                    </span>
                    <div className="flex items-center gap-1.5">
                      <Button
                        variant="ghost"
                        size="xs"
                        disabled={batchAdopting}
                        onClick={() =>
                          setBatchAdoptSlugs(new Set(batchAdoptCollection.items.map((g) => g.slug)))
                        }
                      >
                        全选
                      </Button>
                      <Button
                        variant="ghost"
                        size="xs"
                        disabled={batchAdopting || selectedCount === 0}
                        onClick={() => setBatchAdoptSlugs(new Set())}
                      >
                        清空
                      </Button>
                    </div>
                  </div>

                  <div className="max-h-[34vh] divide-y divide-border/60 overflow-y-auto rounded-xl border border-border/70 bg-card">
                    {batchAdoptCollection.items.map((grp) => {
                      const checked = batchAdoptSlugs.has(grp.slug)
                      const latestLoc = selectLatestLocation(grp.locations)
                      return (
                        <label
                          key={grp.slug}
                          className="flex cursor-pointer items-start gap-2.5 px-3 py-2.5 text-xs transition-colors hover:bg-muted/25"
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={batchAdopting}
                            onChange={() =>
                              setBatchAdoptSlugs((prev) => {
                                const next = new Set(prev)
                                if (next.has(grp.slug)) next.delete(grp.slug)
                                else next.add(grp.slug)
                                return next
                              })
                            }
                            className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-emerald-600"
                          />
                          <div className="min-w-0 flex-1 space-y-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="font-mono font-semibold text-foreground">
                                {grp.slug}
                              </span>
                              {grp.hasDrift && (
                                <Badge tone="amber">内容漂移 · 自动选用最新副本</Badge>
                              )}
                              <span className="tabular-nums text-[11px] text-muted-foreground">
                                {grp.locations.length} 处副本
                              </span>
                            </div>
                            {latestLoc && (
                              <code
                                title={latestLoc.dirPath}
                                className="block truncate font-mono text-[10.5px] text-muted-foreground"
                              >
                                {latestLoc.dirPath}
                              </code>
                            )}
                          </div>
                        </label>
                      )
                    })}
                  </div>
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={batchAdopting}
                  onClick={() => setBatchAdoptCollection(null)}
                >
                  取消
                </Button>
                <Button
                  variant="default"
                  data-confirm-batch-adopt={batchAdoptCollection.collectionKey}
                  disabled={batchAdopting || selectedCount === 0}
                  onClick={() => void handleConfirmBatchAdopt()}
                >
                  {batchAdopting && <Loader2 className="size-3.5 animate-spin" />}
                  <span>
                    {batchAdoptMode === 'external_readonly'
                      ? `确认分发 ${selectedCount} 个`
                      : `确认收编 ${selectedCount} 个`}
                  </span>
                </Button>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 托管集合整组安全删除确认弹窗 */}
      <Dialog
        open={Boolean(batchDeleteManagedCollection)}
        onClose={() => {
          if (!batchDeletingManaged) setBatchDeleteManagedCollection(null)
        }}
        size="lg"
      >
        {batchDeleteManagedCollection && (() => {
          const selectedItems = batchDeleteManagedCollection.items.filter((s) =>
            batchDeleteManagedSlugs.has(s.slug)
          )
          const selectedExternalItems = selectedItems.filter(
            (s) => s.readOnly || Boolean(s.origin?.isExternal)
          )
          const hasExternal = selectedExternalItems.length > 0
          const hasPlugin = selectedExternalItems.some(
            (s) => s.origin?.sourceKind === 'plugin_manifest'
          )
          const deletableExternalCount = selectedExternalItems.filter(
            (s) => s.origin?.sourceKind !== 'plugin_manifest' && !s.sourceMissing
          ).length
          const externalSourceDisabled = deletableExternalCount === 0
          return (
            <>
              <DialogTitle
                data-batch-delete-managed-dialog={batchDeleteManagedCollection.collectionKey}
                className="flex flex-wrap items-center gap-2"
              >
                <span>整组删除 · {batchDeleteManagedCollection.collectionLabel}</span>
                <Badge tone="zinc" className="tabular-nums">
                  {batchDeleteManagedCollection.items.length} 个 Skill
                </Badge>
              </DialogTitle>
              <DialogDescription>
                勾选要从 Sevo 移除的 Skill，同批删除的真实目录将合并备份到同一归档目录中。
              </DialogDescription>

              <DialogBody className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/65 bg-muted/25 px-3 py-2 text-xs">
                  <span className="font-medium tabular-nums text-foreground">
                    已选 {selectedItems.length} / {batchDeleteManagedCollection.items.length} 个 Skill
                  </span>
                  <div className="flex items-center gap-1.5">
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={batchDeletingManaged}
                      onClick={() =>
                        setBatchDeleteManagedSlugs(
                          new Set(batchDeleteManagedCollection.items.map((s) => s.slug))
                        )
                      }
                    >
                      全选
                    </Button>
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={batchDeletingManaged || selectedItems.length === 0}
                      onClick={() => setBatchDeleteManagedSlugs(new Set())}
                    >
                      清空
                    </Button>
                  </div>
                </div>

                <div className="max-h-[30vh] divide-y divide-border/60 overflow-y-auto rounded-xl border border-border/70 bg-card">
                  {batchDeleteManagedCollection.items.map((skill) => {
                    const checked = batchDeleteManagedSlugs.has(skill.slug)
                    const isExternal = skill.readOnly || Boolean(skill.origin?.isExternal)
                    const isPlugin = skill.origin?.sourceKind === 'plugin_manifest'
                    const mirrorCount = skill.targetStatuses.filter(
                      (ts) => ts.status !== 'source'
                    ).length
                    return (
                      <label
                        key={skill.slug}
                        className="flex cursor-pointer items-center justify-between gap-2.5 px-3 py-2 text-xs transition-colors hover:bg-muted/25"
                      >
                        <div className="flex min-w-0 items-center gap-2">
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={batchDeletingManaged}
                            onChange={() =>
                              setBatchDeleteManagedSlugs((prev) => {
                                const next = new Set(prev)
                                if (next.has(skill.slug)) next.delete(skill.slug)
                                else next.add(skill.slug)
                                return next
                              })
                            }
                            className="size-3.5 shrink-0 cursor-pointer rounded accent-destructive"
                          />
                          <span className="truncate font-mono font-semibold text-foreground">
                            {skill.slug}
                          </span>
                          {isPlugin ? (
                            <Badge tone="violet">插件内置</Badge>
                          ) : isExternal ? (
                            <Badge tone="sky">{skill.origin?.sourceLabel || '外部维护'}</Badge>
                          ) : (
                            <Badge tone="emerald">自有工作流</Badge>
                          )}
                        </div>
                        <span className="shrink-0 tabular-nums text-[11px] text-muted-foreground">
                          {mirrorCount} 处副本
                        </span>
                      </label>
                    )
                  })}
                </div>

                <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-border/75 bg-card p-3 text-xs transition-colors hover:border-foreground/20">
                  <input
                    type="checkbox"
                    checked={batchDeleteManagedMirrors}
                    disabled={batchDeletingManaged}
                    onChange={(e) => setBatchDeleteManagedMirrors(e.target.checked)}
                    className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive"
                  />
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="font-medium text-foreground">同时删除各 Harness 副本目录</div>
                    <p className="text-[11px] leading-4.5 text-muted-foreground">
                      取消勾选时仅移除托管标记，各 Harness 中的副本文件保持原样。
                    </p>
                  </div>
                </label>

                {hasExternal && (
                  <label
                    className={clsx(
                      'flex items-start gap-2.5 rounded-xl border p-3 text-xs transition-colors',
                      externalSourceDisabled
                        ? 'cursor-not-allowed border-border/60 bg-muted/20 opacity-80'
                        : batchDeleteManagedExternalSource
                          ? 'cursor-pointer border-destructive/45 bg-destructive/[0.05]'
                          : 'cursor-pointer border-border/75 bg-card hover:border-foreground/20'
                    )}
                  >
                    <input
                      type="checkbox"
                      checked={!externalSourceDisabled && batchDeleteManagedExternalSource}
                      disabled={batchDeletingManaged || externalSourceDisabled}
                      onChange={(e) => setBatchDeleteManagedExternalSource(e.target.checked)}
                      className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive disabled:cursor-not-allowed"
                    />
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-medium text-foreground">同时删除外部源目录</span>
                        <Badge tone="zinc">默认保护</Badge>
                      </div>
                      {externalSourceDisabled && hasPlugin ? (
                        <p className="text-[11px] leading-4.5 text-amber-700 dark:text-amber-300">
                          插件内置 Skill 不支持直接删除源文件，请在对应插件中卸载。
                        </p>
                      ) : externalSourceDisabled ? (
                        <p className="text-[11px] leading-4.5 text-muted-foreground">
                          外部源目录当前不存在，无需清理。
                        </p>
                      ) : (
                        <p className="text-[11px] leading-4.5 text-muted-foreground">
                          默认不勾选以保护外部源目录；仅允许删除位于已知 Harness Skills 目录内的源目录
                          {hasPlugin ? '，插件内置项将自动拦截保护' : ''}。
                        </p>
                      )}
                    </div>
                  </label>
                )}

                <div className="flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-3 py-2.5 text-[11.5px] leading-4.5 text-amber-900 dark:text-amber-200">
                  <ShieldCheck
                    className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
                    strokeWidth={1.8}
                  />
                  <span>
                    真实目录删除前会自动备份至 ~/.sevo/trash/skills/；软链仅移除链接本身。
                  </span>
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={batchDeletingManaged}
                  onClick={() => setBatchDeleteManagedCollection(null)}
                >
                  取消
                </Button>
                <Button
                  variant="destructive"
                  data-confirm-batch-delete-managed={batchDeleteManagedCollection.collectionKey}
                  disabled={batchDeletingManaged || selectedItems.length === 0}
                  onClick={() => void handleConfirmBatchDeleteManaged()}
                >
                  {batchDeletingManaged && <Loader2 className="size-3.5 animate-spin" />}
                  <span>确认删除 {selectedItems.length} 个</span>
                </Button>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>

      {/* 未托管集合整组安全删除确认弹窗 */}
      <Dialog
        open={Boolean(batchDeleteUnmanagedCollection)}
        onClose={() => {
          if (!batchDeletingUnmanaged) setBatchDeleteUnmanagedCollection(null)
        }}
        size="lg"
      >
        {batchDeleteUnmanagedCollection && (() => {
          const allLocEntries = batchDeleteUnmanagedCollection.items.flatMap((grp) => {
            const groups = groupLocationsByContent(grp.locations, 'majority')
            const driftPaths = new Set(groups.slice(1).flatMap((v) => v.locations.map((l) => l.dirPath)))
            return grp.locations.map((loc) => ({
              slug: grp.slug,
              loc,
              key: makeBatchUnmanagedLocKey(grp.slug, loc.dirPath),
              isPlugin: loc.origin?.sourceKind === 'plugin_manifest',
              isDrift: grp.hasDrift && driftPaths.has(loc.dirPath),
            }))
          })
          const selectableKeys = allLocEntries.filter((e) => !e.isPlugin).map((e) => e.key)
          const driftSelectableKeys = allLocEntries
            .filter((e) => !e.isPlugin && e.isDrift)
            .map((e) => e.key)
          const selectedCount = allLocEntries.filter(
            (e) => !e.isPlugin && batchDeleteUnmanagedKeys.has(e.key)
          ).length
          return (
            <>
              <DialogTitle
                data-batch-delete-unmanaged-dialog={batchDeleteUnmanagedCollection.collectionKey}
                className="flex flex-wrap items-center gap-2"
              >
                <span>整组删除 · {batchDeleteUnmanagedCollection.collectionLabel}</span>
                <Badge tone="zinc" className="tabular-nums">
                  {batchDeleteUnmanagedCollection.items.length} 个 Skill
                </Badge>
              </DialogTitle>
              <DialogDescription>
                勾选需要清理的本地副本目录，整批将共享同一个备份目录；软链优先仅移除链接本身。
              </DialogDescription>

              <DialogBody className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/65 bg-muted/25 px-3 py-2 text-xs">
                  <span className="font-medium tabular-nums text-foreground">
                    已选 {selectedCount} / {allLocEntries.length} 处副本
                  </span>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {driftSelectableKeys.length > 0 && (
                      <Button
                        variant="outline"
                        size="xs"
                        data-batch-select-drift-only
                        disabled={batchDeletingUnmanaged}
                        onClick={() => setBatchDeleteUnmanagedKeys(new Set(driftSelectableKeys))}
                      >
                        <AlertTriangle className="size-3 text-amber-500" strokeWidth={1.8} />
                        <span>仅选差异副本</span>
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={batchDeletingUnmanaged || selectableKeys.length === 0}
                      onClick={() => setBatchDeleteUnmanagedKeys(new Set(selectableKeys))}
                    >
                      全选
                    </Button>
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={batchDeletingUnmanaged || selectedCount === 0}
                      onClick={() => setBatchDeleteUnmanagedKeys(new Set())}
                    >
                      清空
                    </Button>
                  </div>
                </div>

                <div className="max-h-[42vh] divide-y divide-border/60 overflow-y-auto rounded-xl border border-border/70 bg-card">
                  {batchDeleteUnmanagedCollection.items.map((grp) => {
                    const verGroups = groupLocationsByContent(grp.locations, 'majority')
                    const driftSet = new Set(
                      verGroups.slice(1).flatMap((v) => v.locations.map((l) => l.dirPath))
                    )
                    return (
                      <div key={grp.slug} className="space-y-1.5 px-3 py-2.5">
                        <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-mono font-semibold text-foreground">
                              {grp.slug}
                            </span>
                            {grp.hasDrift && <Badge tone="amber">内容漂移</Badge>}
                          </div>
                          <span className="tabular-nums text-[11px] text-muted-foreground">
                            {grp.locations.length} 处副本
                          </span>
                        </div>

                        <div className="space-y-1">
                          {grp.locations.map((loc) => {
                            const key = makeBatchUnmanagedLocKey(grp.slug, loc.dirPath)
                            const isPlugin = loc.origin?.sourceKind === 'plugin_manifest'
                            const isDrift = grp.hasDrift && driftSet.has(loc.dirPath)
                            const checked = !isPlugin && batchDeleteUnmanagedKeys.has(key)
                            return (
                              <label
                                key={key}
                                className={clsx(
                                  'flex items-start gap-2 rounded-lg px-2 py-1.5 text-xs transition-colors',
                                  isPlugin
                                    ? 'cursor-not-allowed bg-muted/25 opacity-70'
                                    : checked
                                      ? isDrift
                                        ? 'cursor-pointer bg-amber-500/[0.08]'
                                        : 'cursor-pointer bg-destructive/[0.05]'
                                      : 'cursor-pointer hover:bg-muted/30'
                                )}
                              >
                                <input
                                  type="checkbox"
                                  checked={checked}
                                  disabled={batchDeletingUnmanaged || isPlugin}
                                  onChange={() => toggleBatchDeleteUnmanagedKey(key)}
                                  className="mt-0.5 size-3.5 shrink-0 cursor-pointer rounded accent-destructive disabled:cursor-not-allowed"
                                />
                                <div className="min-w-0 flex-1 space-y-0.5">
                                  <div className="flex flex-wrap items-center gap-1.5">
                                    <span className="rounded bg-muted px-1.5 py-0.5 text-[10.5px] font-medium text-foreground">
                                      {loc.agentLabels.join(' / ')}
                                    </span>
                                    {loc.isSymlink && (
                                      <span className="inline-flex items-center gap-0.5 rounded bg-secondary px-1 py-0.5 text-[10px] font-medium text-muted-foreground">
                                        <Link2 className="size-2.5 shrink-0" strokeWidth={1.8} />
                                        <span>软链</span>
                                      </span>
                                    )}
                                    {isDrift && (
                                      <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] font-medium text-amber-800 dark:text-amber-300">
                                        差异
                                      </span>
                                    )}
                                    {isPlugin && (
                                      <span className="text-[10.5px] font-medium text-amber-700 dark:text-amber-300">
                                        插件内置，请通过插件卸载
                                      </span>
                                    )}
                                  </div>
                                  <code
                                    title={loc.dirPath}
                                    className="block truncate font-mono text-[10.5px] text-muted-foreground"
                                  >
                                    {loc.dirPath}
                                  </code>
                                </div>
                              </label>
                            )
                          })}
                        </div>
                      </div>
                    )
                  })}
                </div>

                <div className="flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-3 py-2.5 text-[11.5px] leading-4.5 text-amber-900 dark:text-amber-200">
                  <ShieldCheck
                    className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
                    strokeWidth={1.8}
                  />
                  <span>
                    真实目录删除前会自动备份至 ~/.sevo/trash/skills/；软链仅移除链接本身，不删除指向目录。
                  </span>
                </div>
              </DialogBody>

              <DialogActions>
                <Button
                  variant="ghost"
                  disabled={batchDeletingUnmanaged}
                  onClick={() => setBatchDeleteUnmanagedCollection(null)}
                >
                  取消
                </Button>
                <Button
                  variant="destructive"
                  data-confirm-batch-delete-unmanaged={batchDeleteUnmanagedCollection.collectionKey}
                  disabled={batchDeletingUnmanaged || selectedCount === 0}
                  onClick={() => void handleConfirmBatchDeleteUnmanaged()}
                >
                  {batchDeletingUnmanaged && <Loader2 className="size-3.5 animate-spin" />}
                  <span>确认删除 {selectedCount} 处</span>
                </Button>
              </DialogActions>
            </>
          )
        })()}
      </Dialog>
    </div>
  )
}
