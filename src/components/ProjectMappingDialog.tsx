import { useCallback, useEffect, useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Link2,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Unlink,
  X,
} from 'lucide-react'
import { api, isTauriRuntime } from '../api'
import type { DiscoveredRepo, ProjectOrganizePlan, ProjectRuleGroup } from '../types'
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
import { UiSelect } from './ui/select'

interface ProjectMappingPanelProps {
  active?: boolean
  embedded?: boolean
  onChanged: () => void | Promise<void>
  onNotify?: (message: string, tone?: 'success' | 'info' | 'error') => void
  onBusyChange?: (busy: boolean) => void
}

interface ProjectMappingDialogProps {
  open: boolean
  onClose: () => void
  onChanged: () => void | Promise<void>
  onNotify?: (message: string, tone?: 'success' | 'info' | 'error') => void
}

function getErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message.trim()) return err.message
  const text = String(err ?? '').trim()
  return text || fallback
}

function basenameFromPath(dirPath: string): string {
  return dirPath.replace(/[\\/]+$/, '').split(/[\\/]/).pop() ?? ''
}

function splitPathSegments(dirPath: string): string[] {
  return dirPath.replace(/\\/g, '/').replace(/\/+$/, '').split('/').filter(Boolean)
}

function computeCommonParentDir(dirPaths: string[]): string {
  if (dirPaths.length < 2) return ''
  const segmented = dirPaths.map(splitPathSegments)
  if (segmented.some((segs) => segs.length < 2)) return ''
  const first = segmented[0]
  let commonLen = 0
  const maxCommon = Math.min(...segmented.map((s) => s.length - 1))
  for (let i = 0; i < maxCommon; i += 1) {
    const seg = first[i]
    if (segmented.every((s) => s[i].toLowerCase() === seg.toLowerCase())) {
      commonLen = i + 1
    } else {
      break
    }
  }
  if (commonLen < 2) return ''
  const leadingSlash = dirPaths[0].startsWith('/')
  const prefix = first.slice(0, commonLen).join('/')
  return leadingSlash ? `/${prefix}` : prefix
}

function stripCommonParent(dirPath: string, commonParent: string): string {
  if (!commonParent) return dirPath
  const normalized = dirPath.replace(/\\/g, '/').replace(/\/+$/, '')
  const normPrefix = commonParent.replace(/\\/g, '/').replace(/\/+$/, '')
  if (normalized.toLowerCase().startsWith(`${normPrefix.toLowerCase()}/`)) {
    return normalized.slice(normPrefix.length + 1)
  }
  return dirPath
}

function isWorktreePath(dirPath: string): boolean {
  return /(?:^|[\\/])[^\\/]*worktrees?(?:[\\/]|$)/i.test(dirPath)
}

function compactIdentityLabel(identity: string): string {
  return identity.replace(/^github\.com\//i, '')
}

export function ProjectMappingPanel({
  active = true,
  embedded = false,
  onChanged,
  onNotify,
  onBusyChange,
}: ProjectMappingPanelProps) {
  const [groups, setGroups] = useState<ProjectRuleGroup[]>([])
  const [loadingGroups, setLoadingGroups] = useState(false)

  // 新建项目 / 手动绑定目录展开态
  const [showNewForm, setShowNewForm] = useState(false)
  const [newProject, setNewProject] = useState('')
  const [newDirPath, setNewDirPath] = useState('')
  const [addingPath, setAddingPath] = useState(false)

  // 单个项目卡片原地添加目录（用于浏览器预览或手动输入）
  const [inlineAddProject, setInlineAddProject] = useState<string | null>(null)
  const [inlineDirPath, setInlineDirPath] = useState('')
  const [addingForProject, setAddingForProject] = useState<string | null>(null)

  // 解绑 & 重命名
  const [removingPathId, setRemovingPathId] = useState<number | null>(null)
  const [renamingProject, setRenamingProject] = useState<string | null>(null)
  const [renameDraft, setRenameDraft] = useState('')
  const [renamingBusy, setRenamingBusy] = useState(false)

  // 卡片折叠态、仓库标识展开态与卡片内目录筛选
  const [expandedProjects, setExpandedProjects] = useState<Record<string, boolean>>({})
  const [expandedIdentities, setExpandedIdentities] = useState<Record<string, boolean>>({})
  const [projectPathFilter, setProjectPathFilter] = useState<Record<string, string>>({})

  // 轻量 Git 仓库扫描发现面板
  const [showDiscover, setShowDiscover] = useState(false)
  const [scanRootDir, setScanRootDir] = useState('')
  const [repoFilter, setRepoFilter] = useState('')
  const [onlyUnmapped, setOnlyUnmapped] = useState(false)
  const [batchProjectName, setBatchProjectName] = useState('')
  const [batchBinding, setBatchBinding] = useState(false)
  const [discoveredRepos, setDiscoveredRepos] = useState<DiscoveredRepo[]>([])
  const [scanningRepos, setScanningRepos] = useState(false)
  const [hasScannedRepos, setHasScannedRepos] = useState(false)
  const [bindingRepoPath, setBindingRepoPath] = useState<string | null>(null)

  // AI 一键整理项目与目录映射
  const [organizingAi, setOrganizingAi] = useState(false)
  const [applyingAiPlan, setApplyingAiPlan] = useState(false)
  const [aiPlan, setAiPlan] = useState<ProjectOrganizePlan | null>(null)
  const [selectedSuggestionIdx, setSelectedSuggestionIdx] = useState<number[]>([])

  const notify = useCallback(
    (message: string, tone: 'success' | 'info' | 'error' = 'success') => {
      onNotify?.(message, tone)
    },
    [onNotify]
  )

  const loadGroups = useCallback(async () => {
    setLoadingGroups(true)
    try {
      const [mappingGroups, allProjects, allNotes, allClues] = await Promise.all([
        api.listProjectMappings(),
        api.listProjects(),
        api.searchNotes('', 'all', '全部'),
        api.listClues(),
      ])

      const mappedNames = new Set(mappingGroups.map((g) => g.project))
      const noteCountMap = new Map<string, number>()
      for (const note of allNotes) {
        const key = note.project.trim()
        if (key) noteCountMap.set(key, (noteCountMap.get(key) ?? 0) + 1)
      }
      const clueCountMap = new Map<string, number>()
      for (const clue of allClues) {
        const key = clue.project.trim()
        if (key) clueCountMap.set(key, (clueCountMap.get(key) ?? 0) + 1)
      }

      const autoGroups: ProjectRuleGroup[] = allProjects
        .filter((name) => name.trim() && !mappedNames.has(name))
        .map((project) => ({
          project,
          paths: [],
          identities: [],
          noteCount: noteCountMap.get(project) ?? 0,
          clueCount: clueCountMap.get(project) ?? 0,
        }))

      const merged = [...mappingGroups, ...autoGroups].sort((a, b) => {
        const aMapped = a.paths.length > 0 || (a.identities?.length ?? 0) > 0 ? 1 : 0
        const bMapped = b.paths.length > 0 || (b.identities?.length ?? 0) > 0 ? 1 : 0
        if (bMapped !== aMapped) return bMapped - aMapped
        if (b.noteCount !== a.noteCount) return b.noteCount - a.noteCount
        if (b.paths.length !== a.paths.length) return b.paths.length - a.paths.length
        return a.project.localeCompare(b.project, 'zh-CN')
      })

      setGroups(merged)
    } catch (err) {
      notify(getErrorMessage(err, '加载项目列表失败'), 'error')
    } finally {
      setLoadingGroups(false)
    }
  }, [notify])

  const handleScanRepos = useCallback(
    async (customRoot?: string) => {
      setScanningRepos(true)
      try {
        const targetRoot = (customRoot !== undefined ? customRoot : scanRootDir).trim()
        const repos = await api.discoverGitRepos(targetRoot || undefined)
        setDiscoveredRepos(repos)
        setHasScannedRepos(true)
      } catch (err) {
        notify(getErrorMessage(err, '扫描本地 Git 仓库失败'), 'error')
      } finally {
        setScanningRepos(false)
      }
    },
    [scanRootDir, notify]
  )

  useEffect(() => {
    if (!active) return
    setRenamingProject(null)
    setRenameDraft('')
    void loadGroups()
  }, [active, loadGroups])

  const existingProjectNames = useMemo(() => groups.map((g) => g.project), [groups])

  const filteredRepos = useMemo(() => {
    const q = repoFilter.trim().toLowerCase()
    const seen = new Set<string>()
    return discoveredRepos.filter((repo) => {
      const key = repo.dirPath.trim().toLowerCase()
      if (seen.has(key)) return false
      seen.add(key)
      if (onlyUnmapped && repo.mappedProject) return false
      if (!q) return true
      return (
        repo.repoName.toLowerCase().includes(q) ||
        repo.dirPath.toLowerCase().includes(q) ||
        (repo.remoteIdentity?.toLowerCase().includes(q) ?? false) ||
        (repo.mappedProject?.toLowerCase().includes(q) ?? false)
      )
    })
  }, [discoveredRepos, repoFilter, onlyUnmapped])

  const unmappedTotalCount = useMemo(
    () => discoveredRepos.filter((r) => !r.mappedProject).length,
    [discoveredRepos]
  )

  const refreshAfterMutation = useCallback(async () => {
    await loadGroups()
    if (hasScannedRepos) {
      void handleScanRepos()
    }
    await onChanged()
  }, [loadGroups, hasScannedRepos, handleScanRepos, onChanged])

  // 顶部「+ 绑定新目录」：在桌面端可直接先选文件夹自动带出项目名
  const handlePickForNewForm = async () => {
    try {
      const picked = await api.pickDirectory()
      if (picked) {
        setNewDirPath(picked)
        if (!newProject.trim()) {
          const guessed = basenameFromPath(picked)
          if (guessed) setNewProject(guessed)
        }
      } else if (!isTauriRuntime()) {
        notify('浏览器预览模式请直接输入本地路径，桌面端会自动弹出系统文件夹选择器', 'info')
      }
    } catch (err) {
      notify(getErrorMessage(err, '打开文件夹选择器失败'), 'error')
    }
  }

  const handleSubmitNewBinding = async (e: React.FormEvent) => {
    e.preventDefault()
    const cleanProject = newProject.trim()
    const cleanDir = newDirPath.trim()
    if (!cleanProject || !cleanDir || addingPath) return

    setAddingPath(true)
    try {
      await api.addProjectPath(cleanProject, cleanDir)
      setNewProject('')
      setNewDirPath('')
      setShowNewForm(false)
      await refreshAfterMutation()
      notify(`已将目录绑定到项目「${cleanProject}」`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '绑定目录失败'), 'error')
    } finally {
      setAddingPath(false)
    }
  }

  // 卡片内「+ 添加目录」：桌面端选完文件夹立刻绑定，一步到位
  const handleAddDirToExistingProject = async (projectName: string) => {
    if (addingForProject) return
    if (!isTauriRuntime()) {
      setInlineAddProject((curr) => (curr === projectName ? null : projectName))
      setInlineDirPath('')
      return
    }
    setAddingForProject(projectName)
    try {
      const picked = await api.pickDirectory()
      if (!picked) return
      await api.addProjectPath(projectName, picked)
      await refreshAfterMutation()
      notify(`已为项目「${projectName}」添加目录`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '添加目录失败'), 'error')
    } finally {
      setAddingForProject(null)
    }
  }

  const handleSubmitInlineDir = async (projectName: string) => {
    const cleanDir = inlineDirPath.trim()
    if (!cleanDir || addingForProject) return
    setAddingForProject(projectName)
    try {
      await api.addProjectPath(projectName, cleanDir)
      setInlineAddProject(null)
      setInlineDirPath('')
      await refreshAfterMutation()
      notify(`已为项目「${projectName}」添加目录`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '添加目录失败'), 'error')
    } finally {
      setAddingForProject(null)
    }
  }

  const handleRemovePath = async (projectName: string, pathId: number) => {
    if (removingPathId !== null) return
    setRemovingPathId(pathId)
    try {
      await api.removeProjectPath(pathId)
      await refreshAfterMutation()
      notify(`已解除项目「${projectName}」的一条目录绑定`, 'info')
    } catch (err) {
      notify(getErrorMessage(err, '解绑目录失败'), 'error')
    } finally {
      setRemovingPathId(null)
    }
  }

  const startRename = (projectName: string) => {
    setRenamingProject(projectName)
    setRenameDraft(projectName)
  }

  const cancelRename = () => {
    if (renamingBusy) return
    setRenamingProject(null)
    setRenameDraft('')
  }

  const handleSaveRename = async (oldName: string) => {
    const nextName = renameDraft.trim()
    if (!nextName || renamingBusy) return
    if (nextName === oldName) {
      cancelRename()
      return
    }
    setRenamingBusy(true)
    try {
      await api.renameProject(oldName, nextName)
      setRenamingProject(null)
      setRenameDraft('')
      await refreshAfterMutation()
      notify(`已将项目「${oldName}」重命名为「${nextName}」`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '重命名项目失败'), 'error')
    } finally {
      setRenamingBusy(false)
    }
  }

  const handleToggleDiscover = () => {
    const next = !showDiscover
    setShowDiscover(next)
    if (next && !hasScannedRepos && !scanningRepos) {
      void handleScanRepos()
    }
  }

  const handlePickScanRoot = async () => {
    try {
      const picked = await api.pickDirectory()
      if (picked) {
        setScanRootDir(picked)
        void handleScanRepos(picked)
      } else if (!isTauriRuntime()) {
        notify('浏览器预览模式请直接输入目录路径后点击扫描', 'info')
      }
    } catch (err) {
      notify(getErrorMessage(err, '打开目录选择器失败'), 'error')
    }
  }

  // 扫描结果单行一键归属到某项目
  const handleAssignRepoToProject = async (repo: DiscoveredRepo, targetProject: string) => {
    const cleanTarget = targetProject.trim()
    if (!cleanTarget || bindingRepoPath || batchBinding) return
    setBindingRepoPath(repo.dirPath)
    try {
      await api.addProjectPath(cleanTarget, repo.dirPath)
      await refreshAfterMutation()
      notify(`已将仓库「${repo.repoName}」归入项目「${cleanTarget}」`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '绑定仓库失败'), 'error')
    } finally {
      setBindingRepoPath(null)
    }
  }

  // 将当前关键词筛选出的多仓库一键合并归入同一项目
  const handleAssignFilteredBatch = async () => {
    const target = (batchProjectName.trim() || repoFilter.trim()).trim()
    if (!target || filteredRepos.length === 0 || batchBinding || bindingRepoPath) return
    setBatchBinding(true)
    let bound = 0
    try {
      for (const repo of filteredRepos) {
        if (repo.mappedProject === target) continue
        await api.addProjectPath(target, repo.dirPath)
        bound += 1
      }
      setBatchProjectName('')
      await refreshAfterMutation()
      notify(
        bound > 0
          ? `已将 ${bound} 个筛选仓库合并归入项目「${target}」`
          : `筛选出的仓库均已归属项目「${target}」`,
        bound > 0 ? 'success' : 'info'
      )
    } catch (err) {
      if (bound > 0) await refreshAfterMutation()
      notify(getErrorMessage(err, '批量归入仓库失败'), 'error')
    } finally {
      setBatchBinding(false)
    }
  }

  const handleRunAiOrganize = async () => {
    if (organizingAi || applyingAiPlan) return
    setOrganizingAi(true)
    try {
      const plan = await api.suggestProjectOrganization(scanRootDir.trim() || undefined)
      setAiPlan(plan)
      setSelectedSuggestionIdx(plan.suggestions.map((_, idx) => idx))
      if (plan.suggestions.length === 0) {
        notify(plan.summary || '当前项目与目录已较整洁，暂无需要合并的项目', 'info')
      }
    } catch (err) {
      notify(getErrorMessage(err, 'AI 项目整理失败'), 'error')
    } finally {
      setOrganizingAi(false)
    }
  }

  const toggleSuggestionIndex = (idx: number) => {
    setSelectedSuggestionIdx((prev) =>
      prev.includes(idx) ? prev.filter((item) => item !== idx) : [...prev, idx]
    )
  }

  const handleApplyAiPlan = async () => {
    if (!aiPlan || applyingAiPlan || selectedSuggestionIdx.length === 0) return
    setApplyingAiPlan(true)
    let boundCount = 0
    let renamedCount = 0
    try {
      const picked = aiPlan.suggestions.filter((_, idx) => selectedSuggestionIdx.includes(idx))
      for (const item of picked) {
        if (item.action === 'bind_repos') {
          for (const dirPath of item.dirPaths) {
            await api.addProjectPath(item.targetProject, dirPath)
            boundCount += 1
          }
        } else if (item.action === 'rename_project') {
          for (const src of item.sourceProjects) {
            await api.renameProject(src, item.targetProject)
            renamedCount += 1
          }
        }
      }
      setAiPlan(null)
      setSelectedSuggestionIdx([])
      await refreshAfterMutation()
      const parts: string[] = []
      if (boundCount > 0) parts.push(`绑定 ${boundCount} 个仓库`)
      if (renamedCount > 0) parts.push(`归并 ${renamedCount} 个项目`)
      notify(
        parts.length > 0 ? `AI 整理已生效：${parts.join('，')}` : '已完成项目整理',
        'success'
      )
    } catch (err) {
      if (boundCount > 0 || renamedCount > 0) {
        await refreshAfterMutation()
      }
      notify(getErrorMessage(err, '应用 AI 整理建议失败'), 'error')
    } finally {
      setApplyingAiPlan(false)
    }
  }

  const isBusy =
    addingPath ||
    addingForProject !== null ||
    removingPathId !== null ||
    renamingBusy ||
    bindingRepoPath !== null ||
    batchBinding ||
    organizingAi ||
    applyingAiPlan

  useEffect(() => {
    onBusyChange?.(isBusy)
  }, [isBusy, onBusyChange])

  return (
    <div className="space-y-4">
      {/* 顶部清晰说明与直觉动作 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="min-w-0 flex-1 text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
          自动按 Git 仓库地址与目录名识别，换设备改目录名也能归入同一项目；多仓库合并或普通目录可在此绑定。
        </p>

        <div className="flex flex-wrap shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={organizingAi || applyingAiPlan}
            onClick={() => void handleRunAiOrganize()}
            className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 transition-colors duration-150 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-50 dark:hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {organizingAi ? (
              <Loader2 className="size-3.5 shrink-0 animate-spin text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
            ) : (
              <Sparkles className="size-3.5 shrink-0 text-amber-500 dark:text-amber-400" strokeWidth={1.8} />
            )}
            <span>{organizingAi ? 'AI 分析中…' : 'AI 一键整理'}</span>
          </button>

          <button
            type="button"
            onClick={handleToggleDiscover}
            className={clsx(
              'inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border px-2.5 text-xs leading-none font-medium transition-colors duration-150',
              showDiscover
                ? 'border-zinc-300 dark:border-zinc-700 bg-zinc-100 dark:bg-zinc-800 text-zinc-900 dark:text-zinc-100'
                : 'border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 text-zinc-700 dark:text-zinc-300 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-50 dark:hover:bg-zinc-800'
            )}
          >
            <Search className="size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400" strokeWidth={1.75} />
            <span>扫描本地 Git 仓库</span>
          </button>

          <button
            type="button"
            onClick={() => setShowNewForm((prev) => !prev)}
            className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-colors hover:opacity-90"
          >
            <Plus className="size-3.5 shrink-0" strokeWidth={2} />
            <span>绑定新目录</span>
          </button>
        </div>
      </div>

      {/* 展开区 0：AI 一键整理建议与确认清单 */}
      {organizingAi && !aiPlan && (
        <section className="flex items-center gap-2.5 rounded-xl border border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/75 dark:bg-zinc-800/75 px-4 py-3.5 text-xs text-zinc-600 dark:text-zinc-400">
          <Loader2 className="size-4 shrink-0 animate-spin text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
          <span>正在调用本机 AI 引擎分析现有项目与本地 Git 仓库…</span>
        </section>
      )}

      {aiPlan && (
        <section className="rounded-xl border border-zinc-200/85 dark:border-zinc-800/85 bg-zinc-50/80 dark:bg-zinc-800/80 p-4 space-y-3">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <Sparkles className="size-3.5 shrink-0 text-amber-500 dark:text-amber-400" strokeWidth={1.9} />
                <span className="text-xs font-medium text-zinc-900 dark:text-zinc-100">AI 整理建议</span>
                {aiPlan.engineUsed && (
                  <Badge color="zinc" className="font-mono text-[10.5px]">
                    {aiPlan.engineUsed}
                  </Badge>
                )}
                {aiPlan.scannedRepoCount > 0 && (
                  <span className="text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">
                    已分析 {aiPlan.scannedRepoCount} 个本地仓库
                  </span>
                )}
              </div>
              <p className="text-xs leading-5 text-zinc-500 dark:text-zinc-400">{aiPlan.summary}</p>
            </div>

            <button
              type="button"
              disabled={applyingAiPlan}
              onClick={() => {
                setAiPlan(null)
                setSelectedSuggestionIdx([])
              }}
              className="inline-flex size-6 items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-700 dark:hover:text-zinc-300 disabled:opacity-45"
              aria-label="关闭 AI 整理建议"
            >
              <X className="size-3.5" strokeWidth={1.8} />
            </button>
          </div>

          {aiPlan.suggestions.length === 0 ? (
            <div className="rounded-lg border border-dashed border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 px-4 py-4 text-center text-xs text-zinc-500 dark:text-zinc-400">
              当前项目与本地仓库归类已较整洁，无需额外合并。
            </div>
          ) : (
            <>
              <ul className="divide-y divide-zinc-200/60 dark:divide-zinc-800/60 overflow-hidden rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900">
                {aiPlan.suggestions.map((item, idx) => {
                  const checked = selectedSuggestionIdx.includes(idx)
                  const isBind = item.action === 'bind_repos'
                  return (
                    <li key={`${item.action}-${item.targetProject}-${idx}`}>
                      <label className="flex cursor-pointer items-start gap-3 px-3.5 py-3 transition-colors hover:bg-zinc-50/80 dark:hover:bg-zinc-800/80">
                        <input
                          type="checkbox"
                          checked={checked}
                          disabled={applyingAiPlan}
                          onChange={() => toggleSuggestionIndex(idx)}
                          className="mt-0.5 size-3.5 shrink-0 rounded border-zinc-300 dark:border-zinc-700 text-zinc-900 dark:text-zinc-100 accent-zinc-900"
                        />
                        <div className="min-w-0 flex-1 space-y-1.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge color={isBind ? 'emerald' : 'amber'}>
                              {isBind ? '合并仓库' : '归并项目'}
                            </Badge>
                            <span className="text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              归入「{item.targetProject}」
                            </span>
                            {item.reason && (
                              <span className="text-xs text-zinc-500 dark:text-zinc-400">· {item.reason}</span>
                            )}
                          </div>

                          {isBind ? (
                            <div className="flex flex-wrap gap-1.5">
                              {item.dirPaths.map((dirPath) => (
                                <span
                                  key={dirPath}
                                  title={dirPath}
                                  className="inline-flex max-w-full items-center gap-1 rounded-md bg-zinc-100 dark:bg-zinc-800 px-2 py-0.5 font-mono text-[11px] text-zinc-700 dark:text-zinc-300"
                                >
                                  <GitBranch
                                    className="size-3 shrink-0 text-emerald-600/80 dark:text-emerald-400/80"
                                    strokeWidth={1.8}
                                  />
                                  <span className="truncate">{basenameFromPath(dirPath) || dirPath}</span>
                                </span>
                              ))}
                            </div>
                          ) : (
                            <div className="flex flex-wrap items-center gap-1.5 text-xs text-zinc-600 dark:text-zinc-400">
                              {item.sourceProjects.map((src) => (
                                <span
                                  key={src}
                                  className="rounded-md bg-amber-50 dark:bg-amber-950/50 px-2 py-0.5 font-medium text-amber-800 dark:text-amber-400 ring-1 ring-amber-500/25"
                                >
                                  {src}
                                </span>
                              ))}
                              <span className="text-zinc-400 dark:text-zinc-500">→</span>
                              <span className="font-medium text-zinc-900 dark:text-zinc-100">
                                {item.targetProject}
                              </span>
                            </div>
                          )}
                        </div>
                      </label>
                    </li>
                  )
                })}
              </ul>

              <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
                <span className="text-xs tabular-nums text-zinc-500 dark:text-zinc-400">
                  已选 {selectedSuggestionIdx.length} / {aiPlan.suggestions.length} 项建议
                </span>
                <div className="flex items-center gap-1.5">
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={applyingAiPlan}
                    onClick={() => {
                      setAiPlan(null)
                      setSelectedSuggestionIdx([])
                    }}
                  >
                    取消
                  </Button>
                  <Button
                    size="xs"
                    disabled={applyingAiPlan || selectedSuggestionIdx.length === 0}
                    onClick={() => void handleApplyAiPlan()}
                  >
                    {applyingAiPlan ? (
                      <Loader2 className="size-3 animate-spin" strokeWidth={1.9} />
                    ) : (
                      <Check className="size-3" strokeWidth={2.2} />
                    )}
                    <span>
                      {applyingAiPlan
                        ? '应用中…'
                        : `应用所选整理 (${selectedSuggestionIdx.length})`}
                    </span>
                  </Button>
                </div>
              </div>
            </>
          )}
        </section>
      )}

      {/* 展开区 A：一步绑定新目录 / 新建项目 */}
      {showNewForm && (
        <form
          onSubmit={(e) => void handleSubmitNewBinding(e)}
          className="rounded-xl border border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/75 dark:bg-zinc-800/75 p-4 space-y-3"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-zinc-800 dark:text-zinc-200">
              选择一个本地文件夹，指定它归属的项目名
            </span>
            <button
              type="button"
              onClick={() => setShowNewForm(false)}
              className="inline-flex size-6 items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-700 dark:hover:text-zinc-300"
              aria-label="收起绑定表单"
            >
              <X className="size-3.5" strokeWidth={1.8} />
            </button>
          </div>

          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <div className="flex min-w-0 flex-1 items-center gap-1.5">
              <button
                type="button"
                disabled={addingPath}
                onClick={() => void handlePickForNewForm()}
                className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/90 dark:border-zinc-800/90 bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-50 dark:hover:bg-zinc-800 disabled:opacity-45"
              >
                <FolderOpen className="size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400" strokeWidth={1.75} />
                <span>选择文件夹</span>
              </button>
              <Input
                aria-label="本地目录路径"
                value={newDirPath}
                disabled={addingPath}
                onChange={(e) => {
                  const val = e.target.value
                  setNewDirPath(val)
                  if (!newProject.trim()) {
                    const guessed = basenameFromPath(val)
                    if (guessed) setNewProject(guessed)
                  }
                }}
                placeholder="例如：/Users/you/workspace/my-app"
                className="min-w-0 flex-1 font-mono"
              />
            </div>

            <div className="sm:w-44 sm:shrink-0">
              <Input
                aria-label="归属项目名称"
                list="sevo-existing-project-names"
                value={newProject}
                disabled={addingPath}
                onChange={(e) => setNewProject(e.target.value)}
                placeholder="归属项目名"
              />
              <datalist id="sevo-existing-project-names">
                {existingProjectNames.map((name) => (
                  <option key={name} value={name} />
                ))}
              </datalist>
            </div>

            <button
              type="submit"
              disabled={addingPath || !newProject.trim() || !newDirPath.trim()}
              className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {addingPath ? (
                <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
              ) : (
                <Check className="size-3.5 shrink-0" strokeWidth={2} />
              )}
              <span>{addingPath ? '绑定中…' : '确认绑定'}</span>
            </button>
          </div>
        </form>
      )}

      {/* 展开区 B：扫描本机 Git 仓库（支持实时关键词筛选 + 单行归类 + 筛选结果一键合并） */}
      {showDiscover && (
        <section className="rounded-xl border border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/75 dark:bg-zinc-800/75 p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-medium text-zinc-800 dark:text-zinc-200">
                本地 Git 仓库发现
              </span>
              <span
                title={scanRootDir || '默认自动推断工作区目录'}
                className="max-w-[260px] truncate rounded-md bg-card px-2 py-0.5 font-mono text-[11px] text-muted-foreground ring-1 ring-border"
              >
                范围：{scanRootDir || '默认工作区'}
              </span>
            </div>

            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={scanningRepos || batchBinding}
                onClick={() => void handlePickScanRoot()}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
              >
                <FolderOpen className="size-3 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                <span>更换目录</span>
              </button>
              {scanRootDir && (
                <button
                  type="button"
                  disabled={scanningRepos || batchBinding}
                  onClick={() => {
                    setScanRootDir('')
                    void handleScanRepos('')
                  }}
                  className="inline-flex h-7 items-center justify-center rounded-md px-2 text-[11.5px] text-zinc-500 dark:text-zinc-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-800 dark:hover:text-zinc-200 disabled:opacity-45"
                >
                  恢复默认
                </button>
              )}
              <button
                type="button"
                disabled={scanningRepos || batchBinding}
                onClick={() => void handleScanRepos()}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
              >
                <RefreshCw
                  className={clsx('size-3 shrink-0 text-zinc-400 dark:text-zinc-500', scanningRepos && 'animate-spin')}
                  strokeWidth={1.8}
                />
                <span>{scanningRepos ? '扫描中…' : '重新扫描'}</span>
              </button>
              <button
                type="button"
                onClick={() => setShowDiscover(false)}
                className="inline-flex size-7 items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-700 dark:hover:text-zinc-300"
                aria-label="收起扫描面板"
              >
                <X className="size-3.5" strokeWidth={1.8} />
              </button>
            </div>
          </div>

          {/* 实时关键词筛选栏 */}
          <div className="flex flex-wrap items-center gap-2">
            <div className="relative min-w-[200px] flex-1">
              <Search
                className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-zinc-400 dark:text-zinc-500"
                strokeWidth={1.8}
              />
              <Input
                aria-label="按仓库名或路径实时筛选"
                value={repoFilter}
                onChange={(e) => setRepoFilter(e.target.value)}
                placeholder="输入关键词实时筛选仓库名或路径，如 danmaku…"
                className="pr-7 pl-8"
              />
              {repoFilter && (
                <button
                  type="button"
                  onClick={() => setRepoFilter('')}
                  aria-label="清空筛选"
                  className="absolute top-1/2 right-1.5 inline-flex size-5 -translate-y-1/2 items-center justify-center rounded text-zinc-400 dark:text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800 hover:text-zinc-700 dark:hover:text-zinc-300"
                >
                  <X className="size-3" strokeWidth={2} />
                </button>
              )}
            </div>

            <button
              type="button"
              onClick={() => setOnlyUnmapped((prev) => !prev)}
              className={clsx(
                'inline-flex h-8.5 shrink-0 items-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition-colors',
                onlyUnmapped
                  ? 'border-primary bg-primary text-primary-foreground'
                  : 'border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100'
              )}
            >
              <span>只看未绑定</span>
              <span className="tabular-nums opacity-75">({unmappedTotalCount})</span>
            </button>

            <span className="text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
              显示 {filteredRepos.length} / {discoveredRepos.length}
            </span>
          </div>

          {/* 当筛选出多个相关仓库时，提供一键批量归入同一项目 */}
          {repoFilter.trim() && filteredRepos.length >= 2 && (
            <div className="flex flex-wrap items-center gap-2 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 py-2">
              <span className="text-xs text-zinc-600 dark:text-zinc-400">
                将筛选出的 <strong className="font-semibold text-zinc-900 dark:text-zinc-100">{filteredRepos.length}</strong> 个仓库合并到同一项目：
              </span>
              <Input
                aria-label="合并目标项目名"
                list="sevo-batch-project-names"
                value={batchProjectName}
                onChange={(e) => setBatchProjectName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    void handleAssignFilteredBatch()
                  }
                }}
                placeholder={`默认项目名：${repoFilter.trim()}`}
                className="h-7.5 w-44"
              />
              <datalist id="sevo-batch-project-names">
                {existingProjectNames.map((name) => (
                  <option key={name} value={name} />
                ))}
              </datalist>
              <Button
                size="xs"
                disabled={batchBinding}
                onClick={() => void handleAssignFilteredBatch()}
              >
                {batchBinding ? (
                  <Loader2 className="size-3 animate-spin" strokeWidth={1.9} />
                ) : (
                  <Check className="size-3" strokeWidth={2.2} />
                )}
                <span>一键合并 ({filteredRepos.length})</span>
              </Button>
            </div>
          )}

          {scanningRepos && discoveredRepos.length === 0 ? (
            <div className="flex items-center justify-center gap-2 rounded-lg bg-white dark:bg-zinc-900 py-7 text-xs text-zinc-500 dark:text-zinc-400">
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
              <span>正在扫描目录下的 Git 仓库…</span>
            </div>
          ) : discoveredRepos.length === 0 ? (
            <div className="rounded-lg border border-dashed border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 px-4 py-6 text-center text-xs text-zinc-500 dark:text-zinc-400">
              未发现 Git 仓库，可点击右上角「更换目录」指定你的代码工作区后重新扫描。
            </div>
          ) : filteredRepos.length === 0 ? (
            <div className="rounded-lg border border-dashed border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 px-4 py-6 text-center text-xs text-zinc-500 dark:text-zinc-400">
              没有匹配「{repoFilter}」的仓库，可清空关键词或点击右上角「更换目录」扩大扫描范围。
            </div>
          ) : (
            <ul className="max-h-72 divide-y divide-zinc-200/55 dark:divide-zinc-800/55 overflow-y-auto rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-white dark:bg-zinc-900">
              {filteredRepos.map((repo) => {
                const busyThis = bindingRepoPath === repo.dirPath
                return (
                  <li
                    key={repo.dirPath}
                    className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <GitBranch
                          className="size-3.5 shrink-0 text-emerald-600/80 dark:text-emerald-400/80"
                          strokeWidth={1.75}
                        />
                        <span className="text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                          {repo.repoName}
                        </span>
                        {repo.mappedProject ? (
                          repo.matchedByRemote ? (
                            <Badge tone="emerald">跨设备识别：{repo.mappedProject}</Badge>
                          ) : (
                            <Badge tone="zinc">已归属：{repo.mappedProject}</Badge>
                          )
                        ) : (
                          <Badge tone="sky">未绑定</Badge>
                        )}
                      </div>
                      <div
                        title={repo.dirPath}
                        className="mt-0.5 truncate font-mono text-[11.5px] leading-4 text-zinc-400 dark:text-zinc-500"
                      >
                        {repo.dirPath}
                      </div>
                      {repo.remoteIdentity && (
                        <div className="mt-0.5 flex items-center gap-1 truncate font-mono text-[11px] leading-4 text-zinc-400/90 dark:text-zinc-500">
                          <Link2 className="size-3 shrink-0" strokeWidth={1.7} />
                          <span className="truncate">{repo.remoteIdentity}</span>
                        </div>
                      )}
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      {!repo.mappedProject && (
                        <button
                          type="button"
                          disabled={busyThis || bindingRepoPath !== null || batchBinding}
                          onClick={() => void handleAssignRepoToProject(repo, repo.repoName)}
                          className="inline-flex h-7 items-center justify-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-zinc-50/75 dark:bg-zinc-800/75 px-2 text-[11.5px] font-medium text-zinc-700 dark:text-zinc-300 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-white dark:hover:bg-zinc-900 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
                        >
                          {busyThis ? (
                            <Loader2 className="size-3 animate-spin" strokeWidth={1.8} />
                          ) : (
                            <Plus className="size-3" strokeWidth={2} />
                          )}
                          <span>设为独立项目</span>
                        </button>
                      )}

                      {existingProjectNames.filter((name) => name !== repo.mappedProject).length > 0 && (
                        <UiSelect
                          ariaLabel={`将 ${repo.repoName} 归入已有项目`}
                          disabled={busyThis || bindingRepoPath !== null || batchBinding}
                          size="xs"
                          className="max-w-[155px]"
                          value=""
                          placeholder={repo.mappedProject ? '合并到其他项目…' : '归入已有项目…'}
                          onValueChange={(target) => {
                            if (target) {
                              void handleAssignRepoToProject(repo, target)
                            }
                          }}
                          options={existingProjectNames
                            .filter((name) => name !== repo.mappedProject)
                            .map((name) => ({ value: name, label: name }))}
                        />
                      )}
                    </div>
                  </li>
                )
              })}
            </ul>
          )}
        </section>
      )}

      {/* 主列表：每个项目一张清晰自洽的卡片 */}
      {loadingGroups && groups.length === 0 ? (
        <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/60 dark:border-zinc-800/60 bg-zinc-50/50 dark:bg-zinc-800/50 py-10 text-xs text-zinc-500 dark:text-zinc-400">
          <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
          <span>正在加载项目…</span>
        </div>
      ) : groups.length === 0 ? (
        <div className="rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/50 dark:bg-zinc-800/50 px-5 py-10 text-center">
          <div className="text-[13px] font-medium text-zinc-700 dark:text-zinc-300">还没有项目记录</div>
          <p className="mt-1 text-xs text-zinc-500 dark:text-zinc-400">
            你可以直接点击右上角「绑定新目录」或「扫描本地 Git 仓库」；也可以不绑定，采集线索时会自动按 Git 仓库名建立项目。
          </p>
        </div>
      ) : (
        <div className={clsx('space-y-2.5', !embedded && 'max-h-[26rem] overflow-y-auto pr-0.5')}>
          {groups.map((group) => {
            const isRenaming = renamingProject === group.project
            const isAddingThis = addingForProject === group.project
            const isInlineOpen = inlineAddProject === group.project
            const identities = group.identities ?? []
            const missingCount = group.paths.filter((p) => !p.exists).length
            const isLargeProject = group.paths.length > 3 || identities.length > 3
            const hasDetails = group.paths.length > 0 || identities.length > 0
            const isExpanded =
              expandedProjects[group.project] ?? (!isLargeProject && hasDetails)
            const showAllIdentities =
              expandedIdentities[group.project] ?? identities.length <= 3
            const filterText = projectPathFilter[group.project] ?? ''
            const cleanFilter = filterText.trim().toLowerCase()
            const commonParent = computeCommonParentDir(group.paths.map((p) => p.dirPath))
            const visiblePaths = cleanFilter
              ? group.paths.filter((p) => p.dirPath.toLowerCase().includes(cleanFilter))
              : group.paths
            const visibleIdentities = cleanFilter
              ? identities.filter((id) => id.toLowerCase().includes(cleanFilter))
              : identities

            const toggleExpand = () => {
              if (!hasDetails) return
              setExpandedProjects((prev) => ({
                ...prev,
                [group.project]: !isExpanded,
              }))
            }

            return (
              <section
                key={group.project}
                className="rounded-xl border border-zinc-200/70 dark:border-zinc-800/70 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.025)] transition-colors"
              >
                <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-3">
                  {isRenaming ? (
                    <div className="flex flex-1 flex-wrap items-center gap-2">
                      <Input
                        autoFocus
                        aria-label="输入新的项目名称"
                        value={renameDraft}
                        disabled={renamingBusy}
                        onChange={(e) => setRenameDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.nativeEvent.isComposing) return
                          if (e.key === 'Enter') {
                            e.preventDefault()
                            void handleSaveRename(group.project)
                          } else if (e.key === 'Escape') {
                            e.preventDefault()
                            cancelRename()
                          }
                        }}
                        className="min-w-40 flex-1"
                      />
                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          disabled={!renameDraft.trim() || renamingBusy}
                          onClick={() => void handleSaveRename(group.project)}
                          className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground hover:opacity-90 disabled:opacity-45"
                        >
                          {renamingBusy ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                          ) : (
                            <Check className="size-3.5 shrink-0" strokeWidth={2} />
                          )}
                          <span>{renamingBusy ? '保存中…' : '保存'}</span>
                        </button>
                        <button
                          type="button"
                          disabled={renamingBusy}
                          onClick={cancelRename}
                          className="inline-flex h-8 items-center justify-center rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                        >
                          取消
                        </button>
                      </div>
                    </div>
                  ) : (
                    <>
                      <button
                        type="button"
                        onClick={toggleExpand}
                        disabled={!hasDetails}
                        className={clsx(
                          'flex min-w-0 flex-1 flex-wrap items-center gap-2 text-left',
                          hasDetails ? 'cursor-pointer' : 'cursor-default'
                        )}
                      >
                        {hasDetails && (
                          <span className="inline-flex size-5 shrink-0 items-center justify-center rounded-md text-zinc-400 transition-colors hover:bg-zinc-100 hover:text-zinc-700 dark:text-zinc-500 dark:hover:bg-zinc-800 dark:hover:text-zinc-300">
                            {isExpanded ? (
                              <ChevronDown className="size-3.5" strokeWidth={1.9} />
                            ) : (
                              <ChevronRight className="size-3.5" strokeWidth={1.9} />
                            )}
                          </span>
                        )}
                        <span className="text-[14px] leading-snug font-semibold text-zinc-900 dark:text-zinc-100">
                          {group.project}
                        </span>
                        <span className="text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
                          {group.noteCount} 篇笔记 · {group.clueCount} 条线索
                        </span>

                        {group.paths.length > 0 && (
                          <span className="inline-flex items-center gap-1 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.05] px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-zinc-600 dark:text-zinc-400">
                            <Folder className="size-3 text-zinc-400" strokeWidth={1.75} />
                            <span>{group.paths.length} 目录</span>
                          </span>
                        )}
                        {identities.length > 0 && (
                          <span className="inline-flex items-center gap-1 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.05] px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-zinc-600 dark:text-zinc-400">
                            <Link2 className="size-3 text-emerald-600/80 dark:text-emerald-400/80" strokeWidth={1.8} />
                            <span>{identities.length} 仓库</span>
                          </span>
                        )}
                        {missingCount > 0 && (
                          <span className="inline-flex items-center gap-1 rounded-md bg-amber-400/20 px-1.5 py-0.5 text-[11px] leading-none font-medium tabular-nums text-amber-700 dark:text-amber-400">
                            <AlertCircle className="size-3" strokeWidth={1.85} />
                            <span>{missingCount} 失效</span>
                          </span>
                        )}
                        {group.paths.length === 0 && (
                          identities.length > 0 ? (
                            <span className="rounded-md bg-emerald-500/10 px-1.5 py-0.5 text-[11px] leading-none text-emerald-700 dark:text-emerald-400">
                              跨设备已关联
                            </span>
                          ) : (
                            <span className="rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-1.5 py-0.5 text-[11px] leading-none text-zinc-500 dark:text-zinc-400">
                              按名称自动归类
                            </span>
                          )
                        )}
                      </button>

                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          disabled={isAddingThis}
                          onClick={() => void handleAddDirToExistingProject(group.project)}
                          className="inline-flex h-7 cursor-pointer items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-colors hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
                        >
                          {isAddingThis ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                          ) : (
                            <FolderPlus className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                          )}
                          <span>添加目录</span>
                        </button>

                        <button
                          type="button"
                          onClick={() => startRename(group.project)}
                          className="inline-flex h-7 cursor-pointer items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100"
                        >
                          <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
                          <span>重命名</span>
                        </button>
                      </div>
                    </>
                  )}
                </div>

                {/* 浏览器预览模式下的行内添加目录输入条 */}
                {isInlineOpen && (
                  <div className="mx-4 mb-3 flex items-center gap-1.5 rounded-lg bg-zinc-50 dark:bg-zinc-800 p-2">
                    <Input
                      autoFocus
                      aria-label={`为 ${group.project} 输入本地目录路径`}
                      value={inlineDirPath}
                      onChange={(e) => setInlineDirPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault()
                          void handleSubmitInlineDir(group.project)
                        } else if (e.key === 'Escape') {
                          setInlineAddProject(null)
                        }
                      }}
                      placeholder="输入本地文件夹路径，例如 /Users/you/workspace/repo-b"
                      className="min-w-0 flex-1 font-mono"
                    />
                    <button
                      type="button"
                      disabled={!inlineDirPath.trim() || isAddingThis}
                      onClick={() => void handleSubmitInlineDir(group.project)}
                      className="inline-flex h-8 items-center rounded-lg bg-primary px-3 text-xs font-medium text-primary-foreground hover:opacity-90 disabled:opacity-45"
                    >
                      绑定
                    </button>
                    <button
                      type="button"
                      onClick={() => setInlineAddProject(null)}
                      className="inline-flex h-8 items-center rounded-lg px-2 text-xs text-zinc-500 dark:text-zinc-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60"
                    >
                      取消
                    </button>
                  </div>
                )}

                {/* 展开详情区：跨设备仓库标识 + 本地目录列表 */}
                {isExpanded && hasDetails && (
                  <div className="space-y-3 border-t border-zinc-200/55 dark:border-zinc-800/60 px-4 py-3">
                    {/* 大项目卡片内快速筛选 + 公共根目录提示 */}
                    {(group.paths.length > 6 || commonParent) && (
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        {commonParent ? (
                          <div
                            title={`公共根目录：${commonParent}`}
                            className="flex min-w-0 items-center gap-1.5 text-[11px] text-zinc-500 dark:text-zinc-400"
                          >
                            <FolderOpen className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.7} />
                            <span className="shrink-0">公共根目录</span>
                            <span className="truncate rounded bg-zinc-100 dark:bg-zinc-800 px-1.5 py-0.5 font-mono text-zinc-600 dark:text-zinc-300">
                              {commonParent}
                            </span>
                          </div>
                        ) : (
                          <span />
                        )}

                        {group.paths.length > 6 && (
                          <div className="relative w-full sm:w-56">
                            <Search
                              className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-zinc-400"
                              strokeWidth={1.75}
                            />
                            <input
                              type="text"
                              value={filterText}
                              onChange={(e) =>
                                setProjectPathFilter((prev) => ({
                                  ...prev,
                                  [group.project]: e.target.value,
                                }))
                              }
                              placeholder={`筛选 ${group.paths.length} 个目录或仓库…`}
                              className="h-7 w-full rounded-md border border-zinc-200/80 dark:border-zinc-800 bg-zinc-50/70 dark:bg-zinc-800/60 pr-6 pl-8 text-xs text-zinc-800 dark:text-zinc-200 placeholder:text-zinc-400 focus:border-zinc-400 focus:bg-white focus:outline-none dark:focus:border-zinc-600 dark:focus:bg-zinc-900"
                            />
                            {filterText && (
                              <button
                                type="button"
                                onClick={() =>
                                  setProjectPathFilter((prev) => ({
                                    ...prev,
                                    [group.project]: '',
                                  }))
                                }
                                aria-label="清空筛选"
                                className="absolute top-1/2 right-1.5 -translate-y-1/2 rounded p-0.5 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                              >
                                <X className="size-3" strokeWidth={2} />
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    )}

                    {/* 已绑定的本地文件夹列表（限高可滚动 + 公共前缀压缩） */}
                    {group.paths.length > 0 && (
                      <div className="overflow-hidden rounded-lg border border-zinc-200/60 dark:border-zinc-800/65 bg-zinc-50/50 dark:bg-zinc-800/35">
                        {visiblePaths.length === 0 ? (
                          <div className="px-3 py-4 text-center text-xs text-zinc-400">
                            没有匹配「{filterText}」的本地目录
                          </div>
                        ) : (
                          <ul className="max-h-64 divide-y divide-zinc-200/50 dark:divide-zinc-800/55 overflow-y-auto">
                            {visiblePaths.map((item) => {
                              const removing = removingPathId === item.id
                              const displayPath = stripCommonParent(item.dirPath, commonParent)
                              const worktree = isWorktreePath(item.dirPath)
                              return (
                                <li
                                  key={item.id}
                                  className="flex items-center justify-between gap-2.5 px-3 py-2 transition-colors hover:bg-white/80 dark:hover:bg-zinc-800/70"
                                >
                                  <div className="flex min-w-0 flex-1 items-center gap-2">
                                    {item.isGit ? (
                                      <GitBranch
                                        className="size-3.5 shrink-0 text-emerald-600/80 dark:text-emerald-400/80"
                                        strokeWidth={1.75}
                                      />
                                    ) : (
                                      <Folder
                                        className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500"
                                        strokeWidth={1.75}
                                      />
                                    )}
                                    <span
                                      title={item.dirPath}
                                      className="min-w-0 truncate font-mono text-[12px] leading-snug text-zinc-700 dark:text-zinc-300"
                                    >
                                      {displayPath}
                                    </span>
                                    {worktree && (
                                      <span className="shrink-0 rounded bg-zinc-200/75 dark:bg-zinc-700/70 px-1.5 py-[2px] text-[10px] leading-none font-medium text-zinc-600 dark:text-zinc-300">
                                        worktree
                                      </span>
                                    )}
                                    {!item.exists && (
                                      <span className="inline-flex shrink-0 items-center justify-center gap-1 rounded-md bg-amber-400/20 px-1.5 py-[3px] text-[11px] leading-none font-medium text-amber-700 dark:text-amber-400">
                                        <AlertCircle className="size-3 shrink-0" strokeWidth={1.85} />
                                        <span>路径不存在</span>
                                      </span>
                                    )}
                                  </div>

                                  <button
                                    type="button"
                                    disabled={removingPathId !== null}
                                    onClick={() => void handleRemovePath(group.project, item.id)}
                                    title="解绑此目录"
                                    aria-label={`解绑 ${item.dirPath}`}
                                    className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-zinc-400 dark:text-zinc-500 transition-colors hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
                                  >
                                    {removing ? (
                                      <Loader2 className="size-3.5 animate-spin" strokeWidth={1.8} />
                                    ) : (
                                      <Unlink className="size-3.5" strokeWidth={1.75} />
                                    )}
                                  </button>
                                </li>
                              )
                            })}
                          </ul>
                        )}
                      </div>
                    )}

                    {/* 跨设备 Git 仓库标识（多仓自动收进可折叠整齐网格） */}
                    {identities.length > 0 && (
                      <div className="space-y-2">
                        {identities.length > 3 ? (
                          <button
                            type="button"
                            onClick={() =>
                              setExpandedIdentities((prev) => ({
                                ...prev,
                                [group.project]: !showAllIdentities,
                              }))
                            }
                            className="inline-flex cursor-pointer items-center gap-1.5 text-[11.5px] font-medium text-zinc-500 transition-colors hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200"
                          >
                            {showAllIdentities ? (
                              <ChevronDown className="size-3.5" strokeWidth={1.85} />
                            ) : (
                              <ChevronRight className="size-3.5" strokeWidth={1.85} />
                            )}
                            <Link2 className="size-3 text-emerald-600/80 dark:text-emerald-400/80" strokeWidth={1.8} />
                            <span>
                              已关联 {identities.length} 个跨设备 Git 仓库标识
                              {!showAllIdentities ? ' · 点击展开' : ''}
                            </span>
                          </button>
                        ) : (
                          <div className="flex items-center gap-1.5 text-[11px] font-medium text-zinc-400 dark:text-zinc-500">
                            <Link2 className="size-3 text-emerald-600/75 dark:text-emerald-400/75" strokeWidth={1.8} />
                            <span>已关联跨设备仓库标识</span>
                          </div>
                        )}

                        {showAllIdentities && (
                          <div className="max-h-40 overflow-y-auto rounded-lg border border-zinc-200/55 dark:border-zinc-800/60 bg-zinc-50/45 dark:bg-zinc-800/25 p-2">
                            {visibleIdentities.length === 0 ? (
                              <div className="py-2 text-center text-[11.5px] text-zinc-400">
                                没有匹配「{filterText}」的仓库标识
                              </div>
                            ) : (
                              <div className="grid grid-cols-1 gap-1 sm:grid-cols-2 lg:grid-cols-3">
                                {visibleIdentities.map((identity) => (
                                  <div
                                    key={identity}
                                    title={identity}
                                    className="truncate rounded-md px-2 py-1 font-mono text-[11px] text-zinc-600 dark:text-zinc-400 hover:bg-zinc-200/50 dark:hover:bg-zinc-800"
                                  >
                                    {compactIdentityLabel(identity)}
                                  </div>
                                ))}
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                )}
              </section>
            )
          })}
        </div>
      )}
    </div>
  )
}

export function ProjectMappingDialog({
  open,
  onClose,
  onChanged,
  onNotify,
}: ProjectMappingDialogProps) {
  const [busy, setBusy] = useState(false)

  return (
    <Dialog
      open={open}
      onClose={() => {
        if (!busy) onClose()
      }}
      size="2xl"
    >
      <DialogTitle>项目与本地目录</DialogTitle>
      <DialogDescription>
        指定哪些本地文件夹属于同一个项目；Git 仓库会自动同步仓库地址，换设备改目录名也能归入同一项目。
      </DialogDescription>

      <DialogBody className="mt-4!">
        <ProjectMappingPanel
          active={open}
          onChanged={onChanged}
          onNotify={onNotify}
          onBusyChange={setBusy}
        />
      </DialogBody>

      <DialogActions className="mt-4">
        <Button variant="ghost" disabled={busy} onClick={onClose}>
          关闭
        </Button>
      </DialogActions>
    </Dialog>
  )
}
