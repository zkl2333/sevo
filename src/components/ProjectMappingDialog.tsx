import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  AlertCircle,
  Check,
  Folder,
  FolderGit2,
  FolderOpen,
  GitBranch,
  GitMerge,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Unlink,
  X,
} from 'lucide-react'
import { api, isTauriRuntime } from '../api'
import type { DiscoveredRepo, ProjectRuleGroup } from '../types'
import { Badge } from './catalyst/badge'
import { Button } from './catalyst/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './catalyst/dialog'
import { Input } from './catalyst/input'

type DialogTab = 'mappings' | 'discover'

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

export function ProjectMappingPanel({
  active = true,
  embedded = false,
  onChanged,
  onNotify,
  onBusyChange,
}: ProjectMappingPanelProps) {
  const [activeTab, setActiveTab] = useState<DialogTab>('mappings')

  // Tab A: 项目与绑定目录
  const [groups, setGroups] = useState<ProjectRuleGroup[]>([])
  const [loadingGroups, setLoadingGroups] = useState(false)
  const [newProject, setNewProject] = useState('')
  const [newDirPath, setNewDirPath] = useState('')
  const [addingPath, setAddingPath] = useState(false)
  const [removingPathId, setRemovingPathId] = useState<number | null>(null)

  // 原地重命名状态
  const [renamingProject, setRenamingProject] = useState<string | null>(null)
  const [renameDraft, setRenameDraft] = useState('')
  const [renamingBusy, setRenamingBusy] = useState(false)

  // Tab B: 扫描合并 Git 仓库
  const [scanRootDir, setScanRootDir] = useState('')
  const [discoveredRepos, setDiscoveredRepos] = useState<DiscoveredRepo[]>([])
  const [scanningRepos, setScanningRepos] = useState(false)
  const [hasScannedRepos, setHasScannedRepos] = useState(false)
  const [selectedRepoPaths, setSelectedRepoPaths] = useState<string[]>([])
  const [mergeTargetProject, setMergeTargetProject] = useState('')
  const [mergingRepos, setMergingRepos] = useState(false)

  const dirInputRef = useRef<HTMLInputElement | null>(null)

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
        if (!key) continue
        noteCountMap.set(key, (noteCountMap.get(key) ?? 0) + 1)
      }
      const clueCountMap = new Map<string, number>()
      for (const clue of allClues) {
        const key = clue.project.trim()
        if (!key) continue
        clueCountMap.set(key, (clueCountMap.get(key) ?? 0) + 1)
      }

      const autoGroups: ProjectRuleGroup[] = allProjects
        .filter((name) => name.trim() && !mappedNames.has(name))
        .map((project) => ({
          project,
          paths: [],
          noteCount: noteCountMap.get(project) ?? 0,
          clueCount: clueCountMap.get(project) ?? 0,
        }))

      const merged = [...mappingGroups, ...autoGroups].sort((a, b) => {
        const aMapped = a.paths.length > 0 ? 1 : 0
        const bMapped = b.paths.length > 0 ? 1 : 0
        if (bMapped !== aMapped) return bMapped - aMapped
        if (b.noteCount !== a.noteCount) return b.noteCount - a.noteCount
        if (b.paths.length !== a.paths.length) return b.paths.length - a.paths.length
        return a.project.localeCompare(b.project, 'zh-CN')
      })

      setGroups(merged)
    } catch (err) {
      notify(getErrorMessage(err, '加载项目映射失败'), 'error')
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
        const validSet = new Set(repos.map((r) => r.dirPath))
        setSelectedRepoPaths((prev) => prev.filter((p) => validSet.has(p)))
      } catch (err) {
        notify(getErrorMessage(err, '扫描 Git 仓库失败'), 'error')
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

  useEffect(() => {
    if (!active) return
    if (activeTab === 'discover' && !hasScannedRepos && !scanningRepos) {
      void handleScanRepos()
    }
  }, [active, activeTab, hasScannedRepos, scanningRepos, handleScanRepos])

  const existingProjectNames = useMemo(
    () => groups.map((g) => g.project),
    [groups]
  )

  const unmappedRepos = useMemo(
    () => discoveredRepos.filter((r) => !r.mappedProject),
    [discoveredRepos]
  )

  const selectedSet = useMemo(() => new Set(selectedRepoPaths), [selectedRepoPaths])

  const handlePickAddDirectory = async () => {
    try {
      const picked = await api.pickDirectory()
      if (picked) {
        setNewDirPath(picked)
        if (!newProject.trim()) {
          const folderName = picked.replace(/[\\/]+$/, '').split(/[\\/]/).pop()
          if (folderName) setNewProject(folderName)
        }
      } else if (!isTauriRuntime()) {
        notify('浏览器预览模式请直接输入本地路径，桌面端可呼出系统目录选择器', 'info')
        dirInputRef.current?.focus()
      }
    } catch (err) {
      notify(getErrorMessage(err, '打开系统目录选择器失败'), 'error')
    }
  }

  const handlePickScanRoot = async () => {
    try {
      const picked = await api.pickDirectory()
      if (picked) {
        setScanRootDir(picked)
        void handleScanRepos(picked)
      } else if (!isTauriRuntime()) {
        notify('浏览器预览模式请直接输入工作区根目录路径', 'info')
      }
    } catch (err) {
      notify(getErrorMessage(err, '打开系统目录选择器失败'), 'error')
    }
  }

  const handleAddPath = async (e: React.FormEvent) => {
    e.preventDefault()
    const cleanProject = newProject.trim()
    const cleanDir = newDirPath.trim()
    if (!cleanProject || !cleanDir || addingPath) return

    setAddingPath(true)
    try {
      await api.addProjectPath(cleanProject, cleanDir)
      setNewDirPath('')
      await loadGroups()
      if (hasScannedRepos) {
        void handleScanRepos()
      }
      await onChanged()
      notify(`已将目录绑定至「${cleanProject}」`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '绑定目录失败'), 'error')
    } finally {
      setAddingPath(false)
    }
  }

  const handleRemovePath = async (projectName: string, pathId: number) => {
    if (removingPathId !== null) return
    setRemovingPathId(pathId)
    try {
      await api.removeProjectPath(pathId)
      await loadGroups()
      if (hasScannedRepos) {
        void handleScanRepos()
      }
      await onChanged()
      notify(`已解除「${projectName}」的一条目录绑定`, 'info')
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
      if (newProject.trim() === oldName) {
        setNewProject(nextName)
      }
      if (mergeTargetProject.trim() === oldName) {
        setMergeTargetProject(nextName)
      }
      await loadGroups()
      if (hasScannedRepos) {
        void handleScanRepos()
      }
      await onChanged()
      notify(`已将「${oldName}」重命名为「${nextName}」，笔记与线索已同步更新`, 'success')
    } catch (err) {
      notify(getErrorMessage(err, '重命名项目失败'), 'error')
    } finally {
      setRenamingBusy(false)
    }
  }

  const toggleRepoSelect = (dirPath: string) => {
    setSelectedRepoPaths((prev) =>
      prev.includes(dirPath) ? prev.filter((item) => item !== dirPath) : [...prev, dirPath]
    )
  }

  const handleSelectAllUnmapped = () => {
    setSelectedRepoPaths(unmappedRepos.map((r) => r.dirPath))
  }

  const handleClearSelection = () => {
    setSelectedRepoPaths([])
  }

  const handleMergeRepos = async () => {
    const target = mergeTargetProject.trim()
    if (!target || selectedRepoPaths.length === 0 || mergingRepos) return

    setMergingRepos(true)
    let boundCount = 0
    try {
      for (const dirPath of selectedRepoPaths) {
        await api.addProjectPath(target, dirPath)
        boundCount += 1
      }
      setSelectedRepoPaths([])
      setMergeTargetProject('')
      await loadGroups()
      await handleScanRepos()
      await onChanged()
      setActiveTab('mappings')
      notify(`已将 ${boundCount} 个 Git 仓库归并至「${target}」`, 'success')
    } catch (err) {
      if (boundCount > 0) {
        await loadGroups()
        await onChanged()
      }
      notify(
        getErrorMessage(
          err,
          boundCount > 0 ? `已归并 ${boundCount} 个仓库，其余失败` : '批量归并仓库失败'
        ),
        'error'
      )
    } finally {
      setMergingRepos(false)
    }
  }

  const isBusy = addingPath || removingPathId !== null || renamingBusy || mergingRepos

  useEffect(() => {
    onBusyChange?.(isBusy)
  }, [isBusy, onBusyChange])

  return (
    <div className="space-y-4">
      {embedded && (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-[13px] leading-5 text-pretty text-zinc-500">
            未绑定时默认按 Git 仓库名自动归类；可将多个关联仓库归并为同一项目，或指定任意非 Git 目录。
          </p>
        </div>
      )}

      {/* 顶部双选项卡 Segmented Control */}
      <div
        role="tablist"
        aria-label="项目映射视图切换"
        className={clsx(
          'rounded-lg bg-zinc-900/[0.045] p-0.5',
          embedded ? 'inline-grid grid-cols-2' : 'grid grid-cols-2'
        )}
      >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'mappings'}
            onClick={() => setActiveTab('mappings')}
            className={clsx(
              'inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeTab === 'mappings'
                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 hover:text-zinc-800'
            )}
          >
            <FolderGit2 className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目与绑定目录</span>
            {groups.length > 0 && (
              <span
                className={clsx(
                  'rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeTab === 'mappings'
                    ? 'bg-zinc-900/[0.055] text-zinc-600'
                    : 'bg-zinc-900/[0.045] text-zinc-400'
                )}
              >
                {groups.length}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'discover'}
            onClick={() => setActiveTab('discover')}
            className={clsx(
              'inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeTab === 'discover'
                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 hover:text-zinc-800'
            )}
          >
            <GitBranch className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>扫描合并 Git 仓库</span>
          </button>
        </div>

        {activeTab === 'mappings' ? (
          <div className="space-y-3.5">
            {/* 顶部快捷添加条（柔和浅底，无嵌套重框） */}
            <form
              onSubmit={(e) => void handleAddPath(e)}
              className="space-y-2.5 rounded-xl bg-zinc-900/[0.03] p-3"
            >
              <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
                <div className="sm:w-32 sm:shrink-0">
                  <Input
                    aria-label="项目名称"
                    value={newProject}
                    disabled={addingPath}
                    onChange={(e) => setNewProject(e.target.value)}
                    placeholder="项目名称"
                  />
                </div>

                <div className="flex min-w-0 flex-1 items-center gap-1.5">
                  <Input
                    ref={dirInputRef}
                    aria-label="本地目录路径"
                    value={newDirPath}
                    disabled={addingPath}
                    onChange={(e) => setNewDirPath(e.target.value)}
                    placeholder="本地目录路径（Git 或普通目录）"
                    className="min-w-0 flex-1 font-mono"
                  />
                  <button
                    type="button"
                    disabled={addingPath}
                    onClick={() => void handlePickAddDirectory()}
                    className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-2.5 text-xs leading-none font-medium text-zinc-600 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/85 hover:bg-zinc-50 hover:text-zinc-900 disabled:opacity-45"
                  >
                    <FolderOpen className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
                    <span>选择文件夹</span>
                  </button>
                </div>

                <button
                  type="submit"
                  disabled={addingPath || !newProject.trim() || !newDirPath.trim()}
                  className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  {addingPath ? (
                    <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                  ) : (
                    <Plus className="size-3.5 shrink-0" strokeWidth={1.9} />
                  )}
                  <span>{addingPath ? '绑定中…' : '绑定目录'}</span>
                </button>
              </div>

              {existingProjectNames.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-[11px] leading-none text-zinc-400">已有项目：</span>
                  {existingProjectNames.map((name) => {
                    const selected = newProject.trim() === name
                    return (
                      <button
                        key={name}
                        type="button"
                        onClick={() => {
                          setNewProject(name)
                          dirInputRef.current?.focus()
                        }}
                        className={clsx(
                          'inline-flex items-center justify-center gap-1 rounded-md px-2 py-1 text-[11.5px] leading-none font-medium transition-colors duration-150',
                          selected
                            ? 'bg-zinc-800 text-white'
                            : 'bg-white/85 text-zinc-600 ring-1 ring-zinc-200/75 hover:bg-white hover:text-zinc-900'
                        )}
                      >
                        {name}
                      </button>
                    )
                  })}
                </div>
              )}
            </form>

            {/* 项目分组列表 */}
            {loadingGroups && groups.length === 0 ? (
              <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/60 bg-zinc-50/50 py-10 text-xs text-zinc-500">
                <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
                <span>正在加载项目映射…</span>
              </div>
            ) : groups.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/50 px-5 py-9 text-center">
                <div className="text-[13px] font-medium text-zinc-700">暂无项目映射或笔记</div>
                <p className="mt-1 text-xs text-zinc-500">
                  在上方输入项目名称并绑定本地目录，或切换到「扫描合并 Git 仓库」快速批量归类。
                </p>
              </div>
            ) : (
              <div
                className={clsx(
                  'space-y-2',
                  !embedded && 'max-h-[25rem] overflow-y-auto pr-0.5'
                )}
              >
                {groups.map((group) => {
                  const isRenaming = renamingProject === group.project
                  const isAutoDiscovered = group.paths.length === 0

                  return (
                    <section
                      key={group.project}
                      className="rounded-xl border border-zinc-200/65 bg-white px-3.5 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.02)]"
                    >
                      {/* 项目标题与统计 */}
                      <div className="flex flex-wrap items-center justify-between gap-2">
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
                                className="inline-flex h-8 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:opacity-45"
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
                                className="inline-flex h-8 items-center justify-center gap-1 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-500 transition-colors duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-800"
                              >
                                取消
                              </button>
                            </div>
                          </div>
                        ) : (
                          <>
                            <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                              <span className="text-[13.5px] leading-snug font-semibold text-zinc-900">
                                {group.project}
                              </span>
                              <Badge color="zinc" className="tabular-nums">
                                {group.noteCount} 篇笔记
                              </Badge>
                              <Badge color="zinc" className="tabular-nums text-zinc-500!">
                                {group.clueCount} 条线索
                              </Badge>
                              {isAutoDiscovered && (
                                <Badge color="sky">自动发现</Badge>
                              )}
                            </div>

                            <button
                              type="button"
                              onClick={() => startRename(group.project)}
                              className="-mr-1.5 inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-900"
                            >
                              <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
                              <span>重命名</span>
                            </button>
                          </>
                        )}
                      </div>

                      {/* 绑定目录列表 */}
                      {group.paths.length > 0 ? (
                        <ul className="mt-2 divide-y divide-zinc-200/50 rounded-lg bg-zinc-900/[0.025]">
                          {group.paths.map((item) => {
                            const removing = removingPathId === item.id
                            return (
                              <li
                                key={item.id}
                                className="flex items-center justify-between gap-2.5 px-3 py-1.5"
                              >
                                <div className="flex min-w-0 flex-1 items-center gap-2">
                                  {item.isGit ? (
                                    <GitBranch
                                      className="size-3.5 shrink-0 text-emerald-600/80"
                                      strokeWidth={1.75}
                                    />
                                  ) : (
                                    <Folder
                                      className="size-3.5 shrink-0 text-zinc-400"
                                      strokeWidth={1.75}
                                    />
                                  )}
                                  <span
                                    title={item.dirPath}
                                    className="min-w-0 truncate font-mono text-[12px] leading-none text-zinc-700"
                                  >
                                    {item.dirPath}
                                  </span>
                                  <span
                                    className={clsx(
                                      'inline-flex shrink-0 items-center justify-center gap-1 rounded-md px-1.5 py-[3px] text-[11px] leading-none font-medium',
                                      item.isGit
                                        ? 'bg-emerald-500/12 text-emerald-700'
                                        : 'bg-zinc-900/[0.055] text-zinc-600'
                                    )}
                                  >
                                    {item.isGit ? 'Git 仓库' : '普通目录'}
                                  </span>
                                  {!item.exists && (
                                    <span className="inline-flex shrink-0 items-center justify-center gap-1 rounded-md bg-amber-400/20 px-1.5 py-[3px] text-[11px] leading-none font-medium text-amber-700">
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
                                  className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-zinc-400 transition-[background-color,color] duration-150 hover:bg-red-50 hover:text-red-600 disabled:opacity-40"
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
                      ) : (
                        <p className="mt-1.5 text-[11.5px] leading-4 text-zinc-400">
                          未绑定固定目录，当前按 Git 仓库名或已有记录自动归类。
                        </p>
                      )}
                    </section>
                  )
                })}
              </div>
            )}
          </div>
        ) : (
          <div className="space-y-3.5">
            {/* 顶部扫描根目录栏 */}
            <form
              onSubmit={(e) => {
                e.preventDefault()
                void handleScanRepos()
              }}
              className="flex flex-col gap-2 rounded-xl bg-zinc-900/[0.03] p-3.5 sm:flex-row sm:items-center"
            >
              <Input
                aria-label="工作区根目录路径"
                value={scanRootDir}
                disabled={scanningRepos || mergingRepos}
                onChange={(e) => setScanRootDir(e.target.value)}
                placeholder="工作区根目录路径（留空则扫描默认工作区）"
                className="min-w-0 flex-1 font-mono"
              />
              <div className="flex shrink-0 items-center gap-1.5">
                <button
                  type="button"
                  disabled={scanningRepos || mergingRepos}
                  onClick={() => void handlePickScanRoot()}
                  className="inline-flex h-[34px] items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-2.5 text-xs leading-none font-medium text-zinc-600 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/85 hover:bg-zinc-50 hover:text-zinc-900 disabled:opacity-45"
                >
                  <FolderOpen className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
                  <span>选择根目录</span>
                </button>
                <button
                  type="submit"
                  disabled={scanningRepos || mergingRepos}
                  className="inline-flex h-[34px] items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:opacity-45"
                >
                  {scanningRepos ? (
                    <RefreshCw className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
                  ) : (
                    <Search className="size-3.5 shrink-0" strokeWidth={1.8} />
                  )}
                  <span>{scanningRepos ? '扫描中…' : '扫描仓库'}</span>
                </button>
              </div>
            </form>

            {/* 扫描结果计数与快捷选择栏 */}
            <div className="flex flex-wrap items-center justify-between gap-2 px-0.5 text-xs">
              <span className="tabular-nums text-zinc-500">
                {scanningRepos
                  ? '正在扫描目录下的 Git 仓库…'
                  : `共发现 ${discoveredRepos.length} 个 Git 仓库${
                      selectedRepoPaths.length > 0 ? `，已勾选 ${selectedRepoPaths.length} 个` : ''
                    }`}
              </span>

              {discoveredRepos.length > 0 && (
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    disabled={unmappedRepos.length === 0 || mergingRepos}
                    onClick={handleSelectAllUnmapped}
                    className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-900 disabled:opacity-40"
                  >
                    全选未映射 ({unmappedRepos.length})
                  </button>
                  <button
                    type="button"
                    disabled={selectedRepoPaths.length === 0 || mergingRepos}
                    onClick={handleClearSelection}
                    className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-900 disabled:opacity-40"
                  >
                    <X className="size-3 shrink-0" strokeWidth={1.75} />
                    <span>清空选择</span>
                  </button>
                </div>
              )}
            </div>

            {/* 扫描仓库列表 */}
            {scanningRepos && discoveredRepos.length === 0 ? (
              <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/60 bg-zinc-50/50 py-10 text-xs text-zinc-500">
                <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
                <span>正在扫描本地 Git 仓库…</span>
              </div>
            ) : discoveredRepos.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/50 px-5 py-9 text-center">
                <div className="text-[13px] font-medium text-zinc-700">未扫描到 Git 仓库</div>
                <p className="mt-1 text-xs text-zinc-500">
                  请选择包含代码仓库的上级工作区目录后重新扫描。
                </p>
              </div>
            ) : (
              <div
                className={clsx(
                  'divide-y divide-zinc-200/55 rounded-xl border border-zinc-200/65 bg-white',
                  !embedded && 'max-h-[18.5rem] overflow-y-auto'
                )}
              >
                {discoveredRepos.map((repo) => {
                  const checked = selectedSet.has(repo.dirPath)
                  return (
                    <label
                      key={repo.dirPath}
                      className={clsx(
                        'relative flex cursor-pointer items-center gap-3 px-3.5 py-2 transition-colors duration-150',
                        checked ? 'bg-zinc-900/[0.03]' : 'hover:bg-zinc-900/[0.018]'
                      )}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={mergingRepos}
                        onChange={() => toggleRepoSelect(repo.dirPath)}
                        className="sr-only left-3.5 top-1/2"
                      />
                      <span
                        aria-hidden="true"
                        className={clsx(
                          'inline-flex size-4 shrink-0 items-center justify-center rounded-[5px] border transition-colors duration-150',
                          checked
                            ? 'border-zinc-800 bg-zinc-800 text-white'
                            : 'border-zinc-300 bg-white text-transparent'
                        )}
                      >
                        <Check className="size-3" strokeWidth={2.5} />
                      </span>

                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <GitBranch
                            className="size-3.5 shrink-0 text-zinc-400"
                            strokeWidth={1.75}
                          />
                          <span className="text-[13px] leading-snug font-medium text-zinc-900">
                            {repo.repoName}
                          </span>
                          {repo.mappedProject ? (
                            <Badge color="zinc">已归属：{repo.mappedProject}</Badge>
                          ) : (
                            <Badge color="sky">未映射</Badge>
                          )}
                        </div>
                        <div
                          title={repo.dirPath}
                          className="mt-0.5 truncate font-mono text-[11.5px] leading-4 text-zinc-500"
                        >
                          {repo.dirPath}
                        </div>
                      </div>
                    </label>
                  )
                })}
              </div>
            )}

            {/* 底部归并栏：勾选 ≥ 1 个仓库时显示 */}
            {selectedRepoPaths.length > 0 && (
              <div className="space-y-2.5 rounded-xl bg-zinc-900/[0.035] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                  <span className="font-medium tabular-nums text-zinc-700">
                    已选 {selectedRepoPaths.length} 个仓库，合并归属到同一项目
                  </span>
                </div>

                <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
                  <Input
                    aria-label="目标项目名称"
                    value={mergeTargetProject}
                    disabled={mergingRepos}
                    onChange={(e) => setMergeTargetProject(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.nativeEvent.isComposing) return
                      if (e.key === 'Enter') {
                        e.preventDefault()
                        void handleMergeRepos()
                      }
                    }}
                    placeholder="输入新项目名，或点选下方已有项目"
                    className="min-w-0 flex-1"
                  />
                  <button
                    type="button"
                    disabled={!mergeTargetProject.trim() || mergingRepos}
                    onClick={() => void handleMergeRepos()}
                    className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3.5 text-xs leading-none font-medium tabular-nums text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {mergingRepos ? (
                      <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.85} />
                    ) : (
                      <GitMerge className="size-3.5 shrink-0" strokeWidth={1.8} />
                    )}
                    <span>
                      {mergingRepos ? '归并中…' : `归并到该项目 (${selectedRepoPaths.length})`}
                    </span>
                  </button>
                </div>

                {existingProjectNames.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[11px] leading-none text-zinc-400">快速选择：</span>
                    {existingProjectNames.map((name) => {
                      const selected = mergeTargetProject.trim() === name
                      return (
                        <button
                          key={name}
                          type="button"
                          disabled={mergingRepos}
                          onClick={() => setMergeTargetProject(name)}
                          className={clsx(
                            'inline-flex items-center justify-center gap-1 rounded-md px-2 py-1 text-[11.5px] leading-none font-medium transition-colors duration-150',
                            selected
                              ? 'bg-zinc-800 text-white'
                              : 'bg-white/90 text-zinc-600 ring-1 ring-zinc-200/75 hover:bg-white hover:text-zinc-900'
                          )}
                        >
                          {name}
                        </button>
                      )
                    })}
                  </div>
                )}
              </div>
            )}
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
      <DialogTitle>项目划分与目录映射</DialogTitle>
      <DialogDescription>
        未绑定时默认按 Git 仓库名自动归类；你也可以将多个关联 Git 仓库合并为同一项目，或指定任意非 Git 目录。
      </DialogDescription>

      <DialogBody className="mt-4!">
        <ProjectMappingPanel
          active={open}
          onChanged={onChanged}
          onNotify={onNotify}
          onBusyChange={setBusy}
        />
      </DialogBody>

      <DialogActions className="mt-4!">
        <Button plain disabled={busy} onClick={onClose}>
          关闭
        </Button>
      </DialogActions>
    </Dialog>
  )
}
