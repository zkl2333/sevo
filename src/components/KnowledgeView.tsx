import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
} from 'react'
import {
  BookOpen,
  Check,
  Clock,
  Code2,
  Copy,
  FileText,
  FolderGit2,
  FolderInput,
  FolderOpen,
  History,
  Moon,
  Pencil,
  Pin,
  RotateCcw,
  Search,
  Share2,
  Trash2,
  Upload,
  X,
} from 'lucide-react'
import clsx from 'clsx'
import { api } from '../api'
import type {
  ImportFileInput,
  NoteDetail,
  NoteLifecycle,
  NoteRevision,
  NoteSummary,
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
import { Field, Label } from './ui/field'
import { Heading, Subheading } from './ui/heading'
import { Input, InputGroup } from './ui/input'
import { UiSelect } from './ui/select'

interface KnowledgeViewProps {
  lastSyncedAt: string
  onPromoteToTeam: (noteId: string, title: string, project?: string) => void
  onNotesChanged: () => void
  onNotify?: (message: string, tone?: 'success' | 'info' | 'error') => void
  onOpenProjectMapping?: () => void
  projectVersion?: number
  pushedNoteIds: Record<string, boolean>
  initialProject?: string | null
  initialNoteId?: string | null
  onInitialProjectConsumed?: () => void
  onInitialNoteConsumed?: () => void
}

type SortBy = 'updated' | 'title'
type ViewMode = 'read' | 'source'

const ALL_PROJECT = '全部'
const DEFAULT_IMPORT_PROJECT = '通用'
const SUPPORTED_IMPORT_EXT = /\.(markdown|md|txt)$/i

const LIFECYCLE_OPTIONS: { value: NoteLifecycle; label: string }[] = [
  { value: 'short_term', label: '短期经验' },
  { value: 'long_term', label: '长期经验' },
  { value: 'preference', label: '长期偏好' },
]

function lifecycleLabel(lifecycle?: NoteLifecycle | string): string {
  switch (lifecycle) {
    case 'short_term':
      return '短期经验'
    case 'preference':
      return '长期偏好'
    default:
      return '长期经验'
  }
}

function lifecycleBadgeTone(lifecycle?: NoteLifecycle | string): 'amber' | 'violet' | 'zinc' {
  switch (lifecycle) {
    case 'short_term':
      return 'amber'
    case 'preference':
      return 'violet'
    default:
      return 'zinc'
  }
}

async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
      return true
    }
    const el = document.createElement('textarea')
    el.value = text
    el.style.position = 'fixed'
    el.style.opacity = '0'
    document.body.appendChild(el)
    el.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(el)
    return ok
  } catch {
    return false
  }
}

function parseUpdatedTimestamp(value: string): number | null {
  const trimmed = value.trim()
  if (!trimmed) return null
  if (trimmed === '刚刚') return Number.MAX_SAFE_INTEGER
  const parsed = Date.parse(trimmed.replace(' ', 'T'))
  return Number.isFinite(parsed) ? parsed : null
}

function sortNoteList(rows: NoteSummary[], sortBy: SortBy): NoteSummary[] {
  if (rows.length <= 1) return rows
  const indexed = rows.map((item, index) => ({ item, index }))
  indexed.sort((a, b) => {
    if (a.item.pinned !== b.item.pinned) {
      return a.item.pinned ? -1 : 1
    }
    if (sortBy === 'title') {
      const cmp = a.item.title.localeCompare(b.item.title, 'zh-CN', {
        numeric: true,
        sensitivity: 'base',
      })
      return cmp !== 0 ? cmp : a.index - b.index
    }
    const ta = parseUpdatedTimestamp(a.item.updatedAt)
    const tb = parseUpdatedTimestamp(b.item.updatedAt)
    if (ta !== null && tb !== null && ta !== tb) {
      return tb - ta
    }
    if (ta !== null && tb === null) return -1
    if (ta === null && tb !== null) return 1
    if (a.item.updatedAt !== b.item.updatedAt) {
      return b.item.updatedAt.localeCompare(a.item.updatedAt)
    }
    return a.index - b.index
  })
  return indexed.map((entry) => entry.item)
}

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

function getErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message.trim()) return err.message
  const text = String(err ?? '').trim()
  return text || fallback
}

export function KnowledgeView({
  lastSyncedAt,
  onPromoteToTeam,
  onNotesChanged,
  onNotify,
  onOpenProjectMapping,
  projectVersion = 0,
  pushedNoteIds,
  initialProject = null,
  initialNoteId = null,
  onInitialProjectConsumed,
  onInitialNoteConsumed,
}: KnowledgeViewProps) {
  const [scope, setScope] = useState<'personal' | 'team'>('personal')
  const [projects, setProjects] = useState<string[]>([])
  const [project, setProject] = useState(ALL_PROJECT)
  const pendingNoteIdRef = useRef<string | null>(null)

  useEffect(() => {
    if (initialProject && initialProject.trim()) {
      setProject(initialProject.trim())
      onInitialProjectConsumed?.()
    }
  }, [initialProject, onInitialProjectConsumed])

  useEffect(() => {
    if (initialNoteId && initialNoteId.trim()) {
      const target = initialNoteId.trim()
      pendingNoteIdRef.current = target
      selectedIdRef.current = target
      setScope('personal')
      setQuery('')
      onInitialNoteConsumed?.()
    }
  }, [initialNoteId, onInitialNoteConsumed])
  const [query, setQuery] = useState('')
  const [sortBy, setSortBy] = useState<SortBy>('updated')

  const [notes, setNotes] = useState<NoteSummary[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [detail, setDetail] = useState<NoteDetail | null>(null)
  const [revisions, setRevisions] = useState<NoteRevision[]>([])
  const [viewMode, setViewMode] = useState<ViewMode>('read')
  const [showHistory, setShowHistory] = useState(false)
  const [rollingBackId, setRollingBackId] = useState<number | null>(null)

  const [copiedContent, setCopiedContent] = useState(false)
  const [copiedPath, setCopiedPath] = useState(false)
  const [togglingPin, setTogglingPin] = useState(false)
  const [updatingStatus, setUpdatingStatus] = useState(false)
  const [updatingLifecycle, setUpdatingLifecycle] = useState(false)
  const [editingTrigger, setEditingTrigger] = useState(false)
  const [triggerDraft, setTriggerDraft] = useState('')
  const [savingTrigger, setSavingTrigger] = useState(false)

  // 导入 Markdown 弹窗
  const [importOpen, setImportOpen] = useState(false)
  const [importProject, setImportProject] = useState(DEFAULT_IMPORT_PROJECT)
  const [importFiles, setImportFiles] = useState<File[]>([])
  const [isDragging, setIsDragging] = useState(false)
  const [importing, setImporting] = useState(false)
  const [importError, setImportError] = useState<string | null>(null)

  // 移动分类弹窗
  const [moveOpen, setMoveOpen] = useState(false)
  const [moveTarget, setMoveTarget] = useState('')
  const [moving, setMoving] = useState(false)
  const [moveError, setMoveError] = useState<string | null>(null)

  // 删除确认弹窗
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [deleteError, setDeleteError] = useState<string | null>(null)

  const selectedIdRef = useRef<string | null>(null)
  const listReqSeqRef = useRef(0)
  const detailReqSeqRef = useRef(0)
  const prevQueryRef = useRef(query)
  const sortByRef = useRef<SortBy>(sortBy)
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const dragDepthRef = useRef(0)
  const historySectionRef = useRef<HTMLDivElement | null>(null)
  const triggerInputRef = useRef<HTMLInputElement | null>(null)
  const copyContentTimerRef = useRef<number | null>(null)
  const copyPathTimerRef = useRef<number | null>(null)

  sortByRef.current = sortBy

  const showNotice = useCallback(
    (message: string, tone: 'success' | 'info' | 'error' = 'success') => {
      onNotify?.(message, tone)
    },
    [onNotify]
  )

  useEffect(() => {
    return () => {
      if (copyContentTimerRef.current !== null) window.clearTimeout(copyContentTimerRef.current)
      if (copyPathTimerRef.current !== null) window.clearTimeout(copyPathTimerRef.current)
    }
  }, [])

  const loadProjects = useCallback(async (): Promise<string[]> => {
    try {
      const list = await api.listProjects()
      setProjects(list)
      return list
    } catch {
      return []
    }
  }, [])

  const selectNote = useCallback(async (noteId: string, preserveHistoryOpen = false) => {
    const isSwitching = selectedIdRef.current !== noteId
    selectedIdRef.current = noteId
    setSelectedId(noteId)
    if (isSwitching && !preserveHistoryOpen) {
      setShowHistory(false)
    }
    setCopiedContent(false)
    setCopiedPath(false)
    setEditingTrigger(false)
    setTriggerDraft('')

    const seq = ++detailReqSeqRef.current
    try {
      const [note, revs] = await Promise.all([api.readNote(noteId), api.listRevisions(noteId)])
      if (seq !== detailReqSeqRef.current) return
      setDetail(note)
      setRevisions(revs)
    } catch (err) {
      if (seq !== detailReqSeqRef.current) return
      showNotice(getErrorMessage(err, '读取笔记详情失败'), 'error')
    }
  }, [showNotice])

  const loadList = useCallback(
    async (
      nextScope: 'personal' | 'team',
      nextProject: string,
      nextQuery: string,
      preferredId?: string | null
    ) => {
      const seq = ++listReqSeqRef.current
      try {
        const rows = await api.searchNotes(nextQuery, nextScope, nextProject)
        if (seq !== listReqSeqRef.current) return
        setNotes(rows)
        if (rows.length === 0) {
          selectedIdRef.current = null
          setSelectedId(null)
          setDetail(null)
          setRevisions([])
          return
        }
        const sorted = sortNoteList(rows, sortByRef.current)
        const targetId =
          preferredId !== undefined
            ? preferredId
            : pendingNoteIdRef.current ?? selectedIdRef.current
        const matched = targetId ? sorted.find((r) => r.id === targetId) : undefined
        if (matched && pendingNoteIdRef.current === matched.id) {
          pendingNoteIdRef.current = null
        }
        const keep = matched ?? sorted[0]
        await selectNote(keep.id)
      } catch (err) {
        if (seq !== listReqSeqRef.current) return
        showNotice(getErrorMessage(err, '加载笔记列表失败'), 'error')
      }
    },
    [selectNote, showNotice]
  )

  const prevProjectVersionRef = useRef(projectVersion)

  useEffect(() => {
    void loadProjects()
  }, [loadProjects])

  useEffect(() => {
    if (prevProjectVersionRef.current === projectVersion) return
    prevProjectVersionRef.current = projectVersion
    void (async () => {
      const nextProjects = await loadProjects()
      const nextFilterProject =
        project !== ALL_PROJECT && !nextProjects.includes(project) ? ALL_PROJECT : project
      if (nextFilterProject !== project) {
        setProject(nextFilterProject)
      }
      await loadList(scope, nextFilterProject, query)
    })()
  }, [projectVersion, loadProjects, loadList, scope, project, query])

  useEffect(() => {
    const queryChanged = prevQueryRef.current !== query
    prevQueryRef.current = query

    if (queryChanged) {
      const timer = window.setTimeout(() => {
        void loadList(scope, project, query)
      }, 180)
      return () => window.clearTimeout(timer)
    }

    void loadList(scope, project, query)
  }, [scope, project, query, loadList])

  const sortedNotes = useMemo(() => sortNoteList(notes, sortBy), [notes, sortBy])

  const projectOptions = useMemo(() => {
    const set = new Set<string>(projects)
    if (project !== ALL_PROJECT) {
      set.add(project)
    }
    return [ALL_PROJECT, ...Array.from(set)]
  }, [projects, project])

  const handleTogglePin = async () => {
    if (!detail || togglingPin) return
    setTogglingPin(true)
    try {
      const updated = await api.toggleNotePin(detail.id, !detail.pinned)
      setDetail(updated)
      setNotes((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...item, pinned: updated.pinned, triggerHint: updated.triggerHint }
            : item
        )
      )
      onNotesChanged()
      showNotice(updated.pinned ? '已置顶笔记' : '已取消置顶', updated.pinned ? 'success' : 'info')
    } catch (err) {
      showNotice(getErrorMessage(err, '更新置顶状态失败'), 'error')
    } finally {
      setTogglingPin(false)
    }
  }

  const handleToggleStatus = async () => {
    if (!detail || detail.scope !== 'personal' || updatingStatus) return
    const nextStatus = detail.status === 'dormant' ? 'active' : 'dormant'
    setUpdatingStatus(true)
    try {
      const updated = await api.setNoteStatus(detail.id, nextStatus)
      setDetail(updated)
      setNotes((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...item, status: updated.status, exposedCount: updated.exposedCount }
            : item
        )
      )
      onNotesChanged()
      showNotice(
        updated.status === 'dormant' ? '已设为休眠，开场不再自动注入' : '已恢复活跃状态',
        updated.status === 'dormant' ? 'info' : 'success'
      )
    } catch (err) {
      showNotice(getErrorMessage(err, '更新休眠状态失败'), 'error')
    } finally {
      setUpdatingStatus(false)
    }
  }

  const handleChangeLifecycle = async (nextLifecycle: NoteLifecycle) => {
    if (!detail || detail.scope !== 'personal' || updatingLifecycle) return
    if ((detail.lifecycle || 'long_term') === nextLifecycle) return
    setUpdatingLifecycle(true)
    try {
      const updated = await api.setNoteLifecycle(detail.id, nextLifecycle)
      setDetail(updated)
      setNotes((prev) =>
        prev.map((item) =>
          item.id === updated.id ? { ...item, lifecycle: updated.lifecycle } : item
        )
      )
      onNotesChanged()
      showNotice(`已切换为${lifecycleLabel(updated.lifecycle)}`, 'success')
    } catch (err) {
      showNotice(getErrorMessage(err, '更新经验类型失败'), 'error')
    } finally {
      setUpdatingLifecycle(false)
    }
  }

  const startEditTrigger = () => {
    if (!detail || detail.scope !== 'personal') return
    setTriggerDraft(detail.triggerHint ?? '')
    setEditingTrigger(true)
    window.requestAnimationFrame(() => {
      triggerInputRef.current?.focus()
      triggerInputRef.current?.select()
    })
  }

  const cancelEditTrigger = () => {
    if (savingTrigger) return
    setEditingTrigger(false)
    setTriggerDraft('')
  }

  const handleSaveTrigger = async () => {
    if (!detail || detail.scope !== 'personal' || savingTrigger) return
    setSavingTrigger(true)
    try {
      const updated = await api.updateNoteTrigger(detail.id, triggerDraft.trim())
      setDetail(updated)
      setNotes((prev) =>
        prev.map((item) =>
          item.id === updated.id ? { ...item, triggerHint: updated.triggerHint } : item
        )
      )
      setEditingTrigger(false)
      setTriggerDraft('')
      onNotesChanged()
      showNotice('已更新适用场景', 'success')
    } catch (err) {
      showNotice(getErrorMessage(err, '更新适用场景失败'), 'error')
    } finally {
      setSavingTrigger(false)
    }
  }

  const handleCopyContent = async () => {
    if (!detail) return
    const ok = await copyToClipboard(detail.content)
    if (!ok) {
      showNotice('复制正文失败，请尝试切换源码手动复制', 'error')
      return
    }
    setCopiedContent(true)
    if (copyContentTimerRef.current !== null) {
      window.clearTimeout(copyContentTimerRef.current)
    }
    copyContentTimerRef.current = window.setTimeout(() => {
      setCopiedContent(false)
      copyContentTimerRef.current = null
    }, 1800)
  }

  const handleCopyPath = async () => {
    if (!detail) return
    const ok = await copyToClipboard(detail.filePath)
    if (!ok) {
      showNotice('复制磁盘路径失败', 'error')
      return
    }
    setCopiedPath(true)
    if (copyPathTimerRef.current !== null) {
      window.clearTimeout(copyPathTimerRef.current)
    }
    copyPathTimerRef.current = window.setTimeout(() => {
      setCopiedPath(false)
      copyPathTimerRef.current = null
    }, 1800)
  }

  const handleRevealInExplorer = async (filePath: string) => {
    try {
      await api.revealInExplorer(filePath)
    } catch (err) {
      showNotice(getErrorMessage(err, '无法在文件管理器中定位该文件'), 'error')
    }
  }

  const handleToggleHistory = () => {
    setShowHistory((prev) => {
      const next = !prev
      if (next) {
        window.requestAnimationFrame(() => {
          historySectionRef.current?.scrollIntoView({ behavior: 'smooth', block: 'nearest' })
        })
      }
      return next
    })
  }

  const handleRollback = async (revisionId: number) => {
    if (!detail || rollingBackId !== null) return
    setRollingBackId(revisionId)
    try {
      const updated = await api.rollbackNote(detail.id, revisionId)
      setDetail(updated)
      const revs = await api.listRevisions(detail.id)
      setRevisions(revs)
      await loadList(scope, project, query, updated.id)
      onNotesChanged()
      showNotice(`已回滚并生成 v${updated.version} 快照`)
    } catch (err) {
      showNotice(getErrorMessage(err, '回滚版本失败'), 'error')
    } finally {
      setRollingBackId(null)
    }
  }

  // ---- 移动分类 ----
  const openMoveDialog = () => {
    if (!detail) return
    setMoveTarget(detail.project)
    setMoveError(null)
    setMoveOpen(true)
    void loadProjects()
  }

  const handleConfirmMove = async () => {
    if (!detail) return
    const target = moveTarget.trim()
    if (!target) {
      setMoveError('请输入或选择目标项目名称')
      return
    }
    if (target === detail.project) {
      setMoveError('目标分类与当前所属项目相同')
      return
    }

    setMoving(true)
    setMoveError(null)
    try {
      const updated = await api.moveNoteProject(detail.id, target)
      setMoveOpen(false)
      await loadProjects()
      const nextFilterProject = project === ALL_PROJECT ? ALL_PROJECT : updated.project
      if (nextFilterProject !== project) {
        setProject(nextFilterProject)
      }
      await loadList(scope, nextFilterProject, query, updated.id)
      onNotesChanged()
      showNotice(`已将《${updated.title}》移动至「${updated.project}」`)
    } catch (err) {
      setMoveError(getErrorMessage(err, '移动分类失败'))
    } finally {
      setMoving(false)
    }
  }

  // ---- 删除笔记（个人笔记 / 已退出协作的只读副本） ----
  const openDeleteDialog = () => {
    if (!detail) return
    setDeleteError(null)
    setDeleteOpen(true)
  }

  const handleConfirmDelete = async () => {
    if (!detail) return
    const deletingTitle = detail.title
    const deletingId = detail.id
    const deletingIsTeam = detail.scope === 'team'
    setDeleting(true)
    setDeleteError(null)
    try {
      await api.deleteNote(deletingId)
      setDeleteOpen(false)
      const nextProjects = await loadProjects()
      const nextFilterProject =
        project !== ALL_PROJECT && !nextProjects.includes(project) ? ALL_PROJECT : project
      if (nextFilterProject !== project) {
        setProject(nextFilterProject)
      }
      selectedIdRef.current = null
      await loadList(scope, nextFilterProject, query, null)
      onNotesChanged()
      showNotice(
        deletingIsTeam
          ? `已移除本地副本《${deletingTitle}》`
          : `已删除笔记《${deletingTitle}》及本地快照`
      )
    } catch (err) {
      setDeleteError(getErrorMessage(err, '删除笔记失败'))
    } finally {
      setDeleting(false)
    }
  }

  // ---- 批量导入 Markdown ----
  const openImportDialog = () => {
    setImportProject(
      project !== ALL_PROJECT ? project : (projects[0] || DEFAULT_IMPORT_PROJECT)
    )
    setImportFiles([])
    setImportError(null)
    setIsDragging(false)
    dragDepthRef.current = 0
    setImportOpen(true)
    void loadProjects()
  }

  const appendSelectedFiles = (incoming: FileList | File[]) => {
    const valid: File[] = []
    const rejected: string[] = []
    for (const file of Array.from(incoming)) {
      if (SUPPORTED_IMPORT_EXT.test(file.name)) {
        valid.push(file)
      } else {
        rejected.push(file.name)
      }
    }

    if (valid.length > 0) {
      setImportFiles((prev) => {
        const seen = new Set(prev.map((f) => `${f.name}:${f.size}:${f.lastModified}`))
        const next = [...prev]
        for (const f of valid) {
          const key = `${f.name}:${f.size}:${f.lastModified}`
          if (!seen.has(key)) {
            seen.add(key)
            next.push(f)
          }
        }
        return next
      })
    }

    if (rejected.length > 0) {
      setImportError(
        `已忽略不支持的文件格式：${rejected.slice(0, 3).join('、')}${rejected.length > 3 ? ` 等 ${rejected.length} 个` : ''} · 仅支持 .md / .markdown / .txt`
      )
    } else {
      setImportError(null)
    }
  }

  const handleFileInputChange = (e: ChangeEvent<HTMLInputElement>) => {
    if (e.target.files && e.target.files.length > 0) {
      appendSelectedFiles(e.target.files)
    }
    e.target.value = ''
  }

  const handleDropzoneDragEnter = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    e.stopPropagation()
    dragDepthRef.current += 1
    setIsDragging(true)
  }

  const handleDropzoneDragOver = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    e.stopPropagation()
  }

  const handleDropzoneDragLeave = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    e.stopPropagation()
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1)
    if (dragDepthRef.current === 0) {
      setIsDragging(false)
    }
  }

  const handleDropzoneDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    e.stopPropagation()
    dragDepthRef.current = 0
    setIsDragging(false)
    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      appendSelectedFiles(e.dataTransfer.files)
    }
  }

  const handleRemoveImportFile = (index: number) => {
    setImportFiles((prev) => prev.filter((_, i) => i !== index))
  }

  const handleConfirmImport = async () => {
    const targetProject = importProject.trim()
    if (!targetProject) {
      setImportError('请输入或选择导入目标项目')
      return
    }
    if (importFiles.length === 0) {
      setImportError('请至少选择一个 Markdown 文件')
      return
    }

    setImporting(true)
    setImportError(null)
    try {
      const payload: ImportFileInput[] = await Promise.all(
        importFiles.map(async (file) => ({
          filename: file.name,
          content: await file.text(),
        }))
      )
      const created = await api.importMarkdownFiles(targetProject, payload)
      setImportOpen(false)
      setImportFiles([])

      await loadProjects()
      const firstId = created[0]?.id ?? null
      const nextFilterProject =
        project === ALL_PROJECT || project === targetProject ? project : targetProject

      setScope('personal')
      setProject(nextFilterProject)
      setQuery('')
      prevQueryRef.current = ''
      await loadList('personal', nextFilterProject, '', firstId)
      onNotesChanged()
      showNotice(`已导入 ${created.length} 篇 Markdown 笔记至「${targetProject}」`)
    } catch (err) {
      setImportError(getErrorMessage(err, '导入 Markdown 文件失败'))
    } finally {
      setImporting(false)
    }
  }

  return (
    <div className="space-y-4">
      {/* 顶部标题与导入按钮 */}
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>知识库</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
            本地 Markdown 只读查阅、分类整理与版本回滚；内容撰写与修订由 AI 助手提交审批。
          </p>
        </div>
        <Button variant="default" onClick={openImportDialog}>
          <Upload data-slot="icon" strokeWidth={1.85} />
          <span>导入 Markdown</span>
        </Button>
      </header>

      {/* 筛选、排序与全文搜索 */}
      <div className="flex flex-wrap items-center gap-2.5">
        <div className="inline-flex h-[34px] items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5">
          <button
            type="button"
            onClick={() => setScope('personal')}
            className={clsx(
              'inline-flex h-full items-center rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              scope === 'personal'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            个人
          </button>
          <button
            type="button"
            onClick={() => setScope('team')}
            className={clsx(
              'inline-flex h-full items-center rounded-md px-2.5 text-xs leading-none font-medium tabular-nums transition-[background-color,color,box-shadow] duration-150',
              scope === 'team'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            共享 · 已同步 · {lastSyncedAt}
          </button>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <UiSelect
            ariaLabel="按项目筛选"
            size="default"
            className="w-36"
            value={project}
            onValueChange={(val) => setProject(val)}
            options={projectOptions.map((p) => ({ value: p, label: p }))}
          />
          {onOpenProjectMapping && (
            <button
              type="button"
              onClick={onOpenProjectMapping}
              title="管理项目划分与目录映射"
              className="inline-flex h-[34px] shrink-0 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 shadow-[0_1px_2px_rgba(15,23,42,0.025)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/85 dark:hover:border-zinc-700/85 hover:bg-zinc-50/90 dark:hover:bg-zinc-800/90 hover:text-zinc-900 dark:hover:text-zinc-100"
            >
              <FolderGit2 className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
              <span>项目映射</span>
            </button>
          )}
        </div>

        <div className="min-w-52 flex-1">
          <InputGroup>
            <Search data-slot="icon" strokeWidth={1.75} />
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="按标题、字段名或报错关键词实时检索…"
            />
          </InputGroup>
        </div>

        <div
          role="group"
          aria-label="列表排序方式"
          className="inline-flex h-[34px] shrink-0 items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
        >
          <button
            type="button"
            onClick={() => setSortBy('updated')}
            className={clsx(
              'inline-flex h-full items-center rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              sortBy === 'updated'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            最近更新
          </button>
          <button
            type="button"
            onClick={() => setSortBy('title')}
            className={clsx(
              'inline-flex h-full items-center rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              sortBy === 'title'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            按标题
          </button>
        </div>
      </div>

      {/* 左右独立滚动双栏 */}
      <div className="grid gap-4 lg:h-[calc(100vh-13.5rem)] lg:min-h-[26rem] lg:grid-cols-12 lg:overflow-hidden">
        {/* 左侧笔记目录 */}
        <div className="flex flex-col lg:col-span-4 lg:h-full lg:min-h-0">
          <div className="mb-2 flex items-center justify-between pr-2 pl-[15px] text-xs text-zinc-400 dark:text-zinc-500">
            <span className="tabular-nums">共 {sortedNotes.length} 篇笔记</span>
            {project !== ALL_PROJECT && (
              <button
                type="button"
                onClick={() => setProject(ALL_PROJECT)}
                className="text-zinc-500 dark:text-zinc-400 underline decoration-zinc-300 underline-offset-2 transition-colors hover:text-zinc-900 dark:hover:text-zinc-100"
              >
                清除项目筛选
              </button>
            )}
          </div>

          <div className="space-y-2 lg:min-h-0 lg:flex-1 lg:overflow-y-auto lg:pr-1">
            {sortedNotes.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-white/70 dark:bg-zinc-900/70 p-6 text-center text-[13px] text-zinc-500 dark:text-zinc-400">
                {query.trim() === '' && project === ALL_PROJECT
                  ? scope === 'personal'
                    ? '还没有个人笔记，可点击右上角「导入 Markdown」或接入 AI 自动沉淀'
                    : '还没有项目共享笔记'
                  : '未找到匹配的笔记'}
              </div>
            ) : (
              sortedNotes.map((item) => {
                const active = item.id === selectedId
                const isDormant = item.status === 'dormant'
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => void selectNote(item.id)}
                    className={clsx(
                      'w-full rounded-xl border px-3.5 py-3 text-left transition-[border-color,background-color,box-shadow,opacity] duration-150',
                      active
                        ? 'border-foreground/15 bg-accent shadow-[0_1px_2px_rgba(15,23,42,0.04)]'
                        : isDormant
                          ? 'border-border/80 bg-muted/35 opacity-75 hover:border-foreground/15 hover:bg-card/85 hover:opacity-100'
                          : 'border-border bg-card/80 shadow-[0_1px_2px_rgba(15,23,42,0.015)] hover:border-foreground/15 hover:bg-card'
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <Badge
                          tone="zinc"
                          className={clsx(active && 'bg-card/90 text-foreground/80')}
                        >
                          {item.project}
                        </Badge>
                        <Badge tone={lifecycleBadgeTone(item.lifecycle)}>
                          {lifecycleLabel(item.lifecycle)}
                        </Badge>
                        {isDormant && (
                          <Badge tone="zinc" className="text-zinc-500 dark:text-zinc-400">
                            已休眠
                          </Badge>
                        )}
                        {item.pinned && (
                          <span className="inline-flex shrink-0 items-center justify-center gap-1 rounded-md bg-amber-500/[0.1] px-1.5 py-[3px] text-[11px] leading-none font-medium text-amber-800/90 dark:text-amber-400/90">
                            <Pin
                              className="size-2.5 shrink-0 fill-amber-600/25 text-amber-700/85 dark:text-amber-400/85"
                              strokeWidth={2}
                            />
                            <span>置顶</span>
                          </span>
                        )}
                      </div>
                      <span className="shrink-0 text-[11px] leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                        {item.scope === 'team' ? '只读共享' : `v${item.version}`}
                      </span>
                    </div>
                    <div
                      className={clsx(
                        'mt-2 text-[13.5px]/5 font-medium text-balance',
                        active ? 'text-zinc-900 dark:text-zinc-100' : 'text-zinc-800 dark:text-zinc-200'
                      )}
                    >
                      {item.title}
                    </div>
                    {(item.triggerHint || item.excerpt) && (
                      <div className="mt-1 line-clamp-2 text-xs/5 text-pretty text-zinc-500 dark:text-zinc-400">
                        {item.triggerHint || item.excerpt}
                      </div>
                    )}
                    <div className="mt-2 flex items-center gap-1.5 text-[11px] leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                      <Clock className="size-3 shrink-0 text-zinc-400/75 dark:text-zinc-500/75" strokeWidth={1.75} />
                      <span>{item.updatedAt}</span>
                      {item.pinned && (
                        <span className="ml-1 rounded bg-amber-50 dark:bg-amber-950/50 px-1 py-0.5 text-[10px] leading-none text-amber-700 dark:text-amber-400">
                          常驻
                        </span>
                      )}
                      {item.hitCount > 0 ? (
                        <span className="ml-1 rounded bg-emerald-50 dark:bg-emerald-950/50 px-1 py-0.5 text-[10px] leading-none text-emerald-700 dark:text-emerald-400">
                          点阅 {item.hitCount}
                        </span>
                      ) : (
                        !item.pinned &&
                        (item.exposedCount ?? 0) > 0 && (
                          <span className="ml-1 rounded bg-zinc-100 dark:bg-zinc-800/80 px-1 py-0.5 text-[10px] leading-none text-zinc-500 dark:text-zinc-400">
                            曝光 {item.exposedCount}
                          </span>
                        )
                      )}
                    </div>
                  </button>
                )
              })
            )}
          </div>
        </div>

        {/* 右侧只读阅读与整理面板 */}
        <div className="flex flex-col lg:col-span-8 lg:h-full lg:min-h-0">
          {detail ? (
            <div className="flex flex-col rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)] lg:h-full lg:min-h-0 lg:overflow-hidden">
              {/* 固定头部：标签与轻量工具栏、标题与更新时间、无框路径元信息、阅读切换 */}
              <div className="shrink-0 border-b border-zinc-200/60 dark:border-zinc-800/60 px-5 pt-4 pb-3">
                {/* 顶行：标签 + 无框轻量 Ghost 工具栏 */}
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Badge tone={detail.scope === 'team' ? 'sky' : 'zinc'} className="tabular-nums">
                      {detail.scope === 'team'
                        ? `共享只读副本 · 已同步 · ${lastSyncedAt}`
                        : `个人 · v${detail.version}`}
                    </Badge>
                    <Badge tone="zinc">{detail.project}</Badge>
                    {detail.scope === 'personal' ? (
                      <UiSelect
                        ariaLabel="经验类型"
                        size="xs"
                        disabled={updatingLifecycle}
                        className="w-auto min-w-[5.25rem]"
                        value={detail.lifecycle || 'long_term'}
                        onValueChange={(val) => void handleChangeLifecycle(val as NoteLifecycle)}
                        options={LIFECYCLE_OPTIONS}
                      />
                    ) : (
                      <Badge tone={lifecycleBadgeTone(detail.lifecycle)}>
                        {lifecycleLabel(detail.lifecycle)}
                      </Badge>
                    )}
                    {detail.status === 'dormant' && (
                      <Badge tone="zinc" className="text-zinc-500 dark:text-zinc-400">
                        已休眠
                      </Badge>
                    )}
                  </div>

                  <div
                    role="toolbar"
                    aria-label="笔记操作工具栏"
                    className="-mr-2.5 flex flex-wrap items-center gap-0.5"
                  >
                    <button
                      type="button"
                      disabled={togglingPin}
                      onClick={() => void handleTogglePin()}
                      className={clsx(
                        'inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium transition-colors duration-150 disabled:opacity-50',
                        detail.pinned
                          ? 'bg-amber-500/[0.1] text-amber-800 dark:text-amber-400 hover:bg-amber-500/[0.16]'
                          : 'text-zinc-600 dark:text-zinc-400 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100'
                      )}
                    >
                      <Pin
                        className={clsx(
                          'size-3.5 shrink-0',
                          detail.pinned ? 'fill-amber-600/25 text-amber-700 dark:text-amber-400' : ''
                        )}
                        strokeWidth={1.75}
                      />
                      <span>{detail.pinned ? '已置顶' : '置顶'}</span>
                    </button>

                    {detail.scope === 'personal' && (
                      <button
                        type="button"
                        disabled={updatingStatus}
                        onClick={() => void handleToggleStatus()}
                        className={clsx(
                          'inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium transition-colors duration-150 disabled:opacity-50',
                          detail.status === 'dormant'
                            ? 'bg-emerald-500/[0.1] text-emerald-700 dark:text-emerald-400 hover:bg-emerald-500/[0.16]'
                            : 'text-zinc-600 dark:text-zinc-400 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100'
                        )}
                      >
                        {detail.status === 'dormant' ? (
                          <RotateCcw className="size-3.5 shrink-0" strokeWidth={1.75} />
                        ) : (
                          <Moon className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>{detail.status === 'dormant' ? '恢复活跃' : '设为休眠'}</span>
                      </button>
                    )}

                    <button
                      type="button"
                      onClick={handleToggleHistory}
                      className={clsx(
                        'inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium transition-colors duration-150',
                        showHistory
                          ? 'bg-zinc-900/[0.06] dark:bg-white/[0.04] text-zinc-900 dark:text-zinc-100'
                          : 'text-zinc-600 dark:text-zinc-400 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100'
                      )}
                    >
                      <History className="size-3.5 shrink-0" strokeWidth={1.75} />
                      <span className="tabular-nums">历史版本 ({revisions.length})</span>
                    </button>

                    {detail.scope === 'personal' && (
                      <>
                        <button
                          type="button"
                          onClick={openMoveDialog}
                          className="inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-colors duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100"
                        >
                          <FolderInput className="size-3.5 shrink-0" strokeWidth={1.75} />
                          <span>移动分类</span>
                        </button>
                        <button
                          type="button"
                          disabled={Boolean(pushedNoteIds[detail.id])}
                          onClick={() => onPromoteToTeam(detail.id, detail.title, detail.project)}
                          className="inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-colors duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:pointer-events-none disabled:opacity-45"
                        >
                          <Share2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                          <span>{pushedNoteIds[detail.id] ? '已分享到项目共享' : '分享到项目共享'}</span>
                        </button>
                        <button
                          type="button"
                          onClick={openDeleteDialog}
                          className="inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400"
                        >
                          <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                          <span>删除</span>
                        </button>
                      </>
                    )}

                    {detail.scope === 'team' && (
                      <button
                        type="button"
                        onClick={openDeleteDialog}
                        className="inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400"
                      >
                        <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                        <span>移除本地副本</span>
                      </button>
                    )}
                  </div>
                </div>

                {/* 标题与更新时间 */}
                <div className="mt-2.5 flex flex-wrap items-baseline justify-between gap-3">
                  <Subheading className="text-[16px]/6 font-semibold tracking-[-0.015em] text-zinc-900 dark:text-zinc-100">
                    {detail.title}
                  </Subheading>
                  <span className="shrink-0 text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
                    更新于 {detail.updatedAt}
                    {detail.pinned && (
                      <span className="ml-1.5 rounded bg-amber-50 dark:bg-amber-950/50 px-1 py-0.5 text-[10.5px] leading-none text-amber-700 dark:text-amber-400">
                        常驻注入
                      </span>
                    )}
                    {detail.hitCount > 0 && (
                      <span className="ml-1.5 rounded bg-emerald-50 dark:bg-emerald-950/50 px-1 py-0.5 text-[10.5px] leading-none text-emerald-700 dark:text-emerald-400">
                        点阅 {detail.hitCount} 次
                      </span>
                    )}
                    {!detail.pinned && (detail.exposedCount ?? 0) > 0 && (
                      <span className="ml-1.5 rounded bg-zinc-100 dark:bg-zinc-800/80 px-1 py-0.5 text-[10.5px] leading-none text-zinc-500 dark:text-zinc-400">
                        目录曝光 {detail.exposedCount} 场
                      </span>
                    )}
                  </span>
                </div>

                {/* 适用场景无框轻量元信息行 */}
                <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-[12px] leading-5 text-zinc-500 dark:text-zinc-400">
                  {editingTrigger ? (
                    <div className="flex min-w-0 flex-1 items-center gap-1.5">
                      <span className="shrink-0 text-[11.5px] leading-none text-zinc-400 dark:text-zinc-500">
                        适用场景：
                      </span>
                      <input
                        ref={triggerInputRef}
                        type="text"
                        value={triggerDraft}
                        disabled={savingTrigger}
                        onChange={(e) => setTriggerDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.nativeEvent.isComposing) return
                          if (e.key === 'Enter') {
                            e.preventDefault()
                            void handleSaveTrigger()
                          } else if (e.key === 'Escape') {
                            e.preventDefault()
                            cancelEditTrigger()
                          }
                        }}
                        placeholder="一句话说明在什么场景下查阅此笔记 · 留空自动生成"
                        className="h-7 min-w-0 flex-1 rounded-md border border-zinc-300/80 dark:border-zinc-700/80 bg-zinc-50/70 dark:bg-zinc-800/70 px-2 text-xs text-zinc-800 dark:text-zinc-200 placeholder:text-zinc-400 dark:placeholder:text-zinc-500 focus:border-zinc-500 focus:bg-white dark:focus:bg-zinc-900 focus:outline-none"
                      />
                      <button
                        type="button"
                        disabled={savingTrigger}
                        onClick={() => void handleSaveTrigger()}
                        className="inline-flex h-7 shrink-0 items-center justify-center gap-1 rounded-md bg-primary px-2.5 text-[11.5px] leading-none font-medium text-primary-foreground transition-colors duration-150 hover:opacity-90 disabled:opacity-45"
                      >
                        <span>{savingTrigger ? '保存中…' : '保存'}</span>
                      </button>
                      <button
                        type="button"
                        disabled={savingTrigger}
                        onClick={cancelEditTrigger}
                        className="inline-flex h-7 shrink-0 items-center justify-center gap-1 rounded-md px-2 text-[11.5px] leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200 disabled:opacity-45"
                      >
                        <span>取消</span>
                      </button>
                    </div>
                  ) : (
                    <>
                      <div className="min-w-0 flex-1 truncate" title={detail.triggerHint || undefined}>
                        <span className="text-[11.5px] text-zinc-400 dark:text-zinc-500">适用场景：</span>
                        <span className="text-[12px] text-zinc-600 dark:text-zinc-400">
                          {detail.triggerHint || '未填写'}
                        </span>
                      </div>
                      {detail.scope === 'personal' && (
                        <button
                          type="button"
                          onClick={startEditTrigger}
                          className="-mr-2 inline-flex shrink-0 items-center justify-center gap-1 rounded-md px-2 py-1 text-[11.5px] leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                        >
                          <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
                          <span>修改</span>
                        </button>
                      )}
                    </>
                  )}
                </div>

                {/* 磁盘路径无框轻量元信息行 */}
                <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-[11.5px] leading-none text-zinc-400 dark:text-zinc-500">
                  <div className="min-w-0 flex-1 truncate" title={detail.filePath}>
                    <span>磁盘路径：</span>
                    <span className="font-mono text-zinc-500 dark:text-zinc-400">{detail.filePath}</span>
                  </div>
                  <div className="-mr-2 flex shrink-0 items-center gap-0.5">
                    <button
                      type="button"
                      onClick={() => void handleRevealInExplorer(detail.filePath)}
                      className="inline-flex items-center justify-center gap-1 rounded-md px-2 py-1 text-[11.5px] leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors duration-150 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
                    >
                      <FolderOpen className="size-3 shrink-0" strokeWidth={1.75} />
                      <span>定位文件</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyPath()}
                      className={clsx(
                        'inline-flex items-center justify-center gap-1 rounded-md px-2 py-1 text-[11.5px] leading-none font-medium transition-colors duration-150',
                        copiedPath
                          ? 'bg-emerald-50 dark:bg-emerald-950/50 text-emerald-700 dark:text-emerald-400'
                          : 'text-zinc-500 dark:text-zinc-400 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      {copiedPath ? (
                        <>
                          <Check className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                          <span>已复制</span>
                        </>
                      ) : (
                        <>
                          <Copy className="size-3 shrink-0" strokeWidth={1.75} />
                          <span>复制路径</span>
                        </>
                      )}
                    </button>
                  </div>
                </div>

                {/* 阅读 / 源码分段切换与复制正文 */}
                <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-zinc-200/50 dark:border-zinc-800/50 pt-2.5">
                  <div
                    role="tablist"
                    aria-label="正文视图切换"
                    className="inline-flex rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={viewMode === 'read'}
                      onClick={() => setViewMode('read')}
                      className={clsx(
                        'inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                        viewMode === 'read'
                          ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                          : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      <BookOpen className="size-3.5 shrink-0" strokeWidth={1.75} />
                      <span>阅读</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={viewMode === 'source'}
                      onClick={() => setViewMode('source')}
                      className={clsx(
                        'inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                        viewMode === 'source'
                          ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                          : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      <Code2 className="size-3.5 shrink-0" strokeWidth={1.75} />
                      <span>源码</span>
                    </button>
                  </div>

                  <button
                    type="button"
                    onClick={() => void handleCopyContent()}
                    className={clsx(
                      '-mr-2.5 inline-flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs leading-none font-medium transition-colors duration-150',
                      copiedContent
                        ? 'bg-emerald-50 dark:bg-emerald-950/50 text-emerald-700 dark:text-emerald-400'
                        : 'text-zinc-600 dark:text-zinc-400 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100'
                    )}
                  >
                    {copiedContent ? (
                      <>
                        <Check className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                        <span>已复制正文</span>
                      </>
                    ) : (
                      <>
                        <Copy className="size-3.5 shrink-0" strokeWidth={1.75} />
                        <span>复制正文</span>
                      </>
                    )}
                  </button>
                </div>
              </div>

              {/* 可独立滚动的正文与历史快照区 */}
              <div className="flex-1 px-6 py-5 lg:min-h-0 lg:overflow-y-auto">
                {viewMode === 'read' ? (
                  <MarkdownViewer content={detail.content} />
                ) : (
                  <pre className="overflow-x-auto rounded-xl bg-zinc-900/[0.028] dark:bg-white/[0.04] p-4 font-mono text-[12.5px]/6 whitespace-pre-wrap break-words text-zinc-700 dark:text-zinc-300">
                    {detail.content}
                  </pre>
                )}

                {showHistory && (
                  <div
                    ref={historySectionRef}
                    className="mt-6 border-t border-zinc-200/60 dark:border-zinc-800/60 pt-5"
                  >
                    <div className="mb-2.5 flex items-center justify-between">
                      <span className="text-xs font-medium text-zinc-600 dark:text-zinc-400">
                        历史快照 · 共 {revisions.length} 个版本
                      </span>
                      <button
                        type="button"
                        onClick={() => setShowHistory(false)}
                        className="text-xs text-zinc-400 dark:text-zinc-500 transition-colors hover:text-zinc-700 dark:hover:text-zinc-300"
                      >
                        收起
                      </button>
                    </div>
                    {revisions.length === 0 ? (
                      <div className="rounded-lg border border-dashed border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/60 dark:bg-zinc-800/60 px-3.5 py-4 text-center text-xs text-zinc-400 dark:text-zinc-500">
                        暂无历史版本记录
                      </div>
                    ) : (
                      <div className="space-y-1.5">
                        {revisions.map((rev) => (
                          <div
                            key={rev.id}
                            className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-zinc-900/[0.028] dark:bg-white/[0.04] px-3.5 py-2.5 text-xs"
                          >
                            <div className="flex flex-wrap items-center gap-2">
                              <Badge tone="zinc">v{rev.version}</Badge>
                              <span className="font-medium text-zinc-800 dark:text-zinc-200">{rev.summary}</span>
                              <span className="tabular-nums text-zinc-400 dark:text-zinc-500">{rev.createdAt}</span>
                              {rev.version === detail.version && (
                                <span className="rounded bg-zinc-900/[0.06] dark:bg-white/[0.04] px-1.5 py-0.5 text-[10px] leading-none font-medium text-zinc-600 dark:text-zinc-400">
                                  当前版本
                                </span>
                              )}
                            </div>
                            {detail.scope === 'personal' && rev.version !== detail.version && (
                              <Button
                                variant="outline"
                                size="sm"
                                disabled={rollingBackId !== null}
                                onClick={() => void handleRollback(rev.id)}
                              >
                                <RotateCcw data-slot="icon" strokeWidth={1.75} />
                                <span>{rollingBackId === rev.id ? '回滚中…' : '回滚到此版本'}</span>
                              </Button>
                            )}
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <div className="flex flex-1 items-center justify-center rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-white/70 dark:bg-zinc-900/70 p-10 text-center text-sm text-zinc-500 dark:text-zinc-400">
              {sortedNotes.length === 0
                ? scope === 'personal'
                  ? '暂无个人笔记，点击右上角「导入 Markdown」或接入 AI 自动沉淀知识'
                  : '暂无共享只读副本，开启项目共享或加入他人项目后将在此展示'
                : '从左侧选择一条笔记查看详情'}
            </div>
          )}
        </div>
      </div>

      {/* 批量导入 Markdown 弹窗 */}
      <Dialog
        open={importOpen}
        onClose={() => {
          if (!importing) setImportOpen(false)
        }}
        size="lg"
      >
        <DialogTitle>导入本地 Markdown</DialogTitle>
        <DialogDescription>
          选择或拖拽本地 .md、.markdown、.txt 文件批量导入到个人知识库，并自动建立索引与初始快照。
        </DialogDescription>
        <DialogBody className="space-y-4">
          <Field>
            <Label>目标项目</Label>
            <Input
              value={importProject}
              onChange={(e) => setImportProject(e.target.value)}
              placeholder="输入项目名称，或点击下方已有项目"
            />
            {projects.length > 0 && (
              <div className="mt-2 flex flex-wrap gap-1.5">
                {projects.map((p) => {
                  const selected = importProject.trim() === p
                  return (
                    <button
                      key={p}
                      type="button"
                      onClick={() => setImportProject(p)}
                      className={clsx(
                        'rounded-md border px-2.5 py-1 text-xs leading-none font-medium transition-colors',
                        selected
                          ? 'border-primary bg-primary text-primary-foreground'
                          : 'border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/80 dark:bg-zinc-800/80 text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-100 dark:hover:bg-zinc-800'
                      )}
                    >
                      {p}
                    </button>
                  )
                })}
              </div>
            )}
          </Field>

          <div>
            <input
              ref={fileInputRef}
              type="file"
              multiple
              accept=".md,.markdown,.txt"
              className="hidden"
              onChange={handleFileInputChange}
            />
            <div
              role="button"
              tabIndex={0}
              onClick={() => fileInputRef.current?.click()}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault()
                  fileInputRef.current?.click()
                }
              }}
              onDragEnter={handleDropzoneDragEnter}
              onDragOver={handleDropzoneDragOver}
              onDragLeave={handleDropzoneDragLeave}
              onDrop={handleDropzoneDrop}
              className={clsx(
                'flex cursor-pointer flex-col items-center justify-center rounded-xl border-2 border-dashed px-6 py-7 text-center transition-colors duration-150',
                isDragging
                  ? 'border-zinc-700 bg-zinc-100/90 dark:bg-zinc-800/90'
                  : 'border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/60 dark:bg-zinc-800/60 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-50 dark:hover:bg-zinc-800'
              )}
            >
              <Upload
                className={clsx('size-5', isDragging ? 'text-zinc-800 dark:text-zinc-200' : 'text-zinc-400 dark:text-zinc-500')}
                strokeWidth={1.75}
              />
              <div className="mt-2 text-sm font-medium text-zinc-800 dark:text-zinc-200">
                拖拽文件到此处，或点击选择本地文件
              </div>
              <div className="mt-1 text-xs text-zinc-500 dark:text-zinc-400">
                支持 .md、.markdown、.txt 格式，可批量多选导入
              </div>
            </div>
          </div>

          {importFiles.length > 0 && (
            <div className="space-y-2">
              <div className="flex items-center justify-between text-xs text-zinc-500 dark:text-zinc-400">
                <span className="font-medium tabular-nums text-zinc-700 dark:text-zinc-300">
                  待导入文件 · {importFiles.length} 个
                </span>
                <button
                  type="button"
                  onClick={() => setImportFiles([])}
                  className="text-zinc-500 dark:text-zinc-400 transition-colors hover:text-zinc-900 dark:hover:text-zinc-100"
                >
                  清空列表
                </button>
              </div>
              <div className="max-h-44 space-y-1.5 overflow-y-auto pr-0.5">
                {importFiles.map((file, idx) => (
                  <div
                    key={`${file.name}-${file.size}-${file.lastModified}`}
                    className="flex items-center justify-between gap-3 rounded-lg border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 px-3 py-2 text-xs"
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <FileText className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                      <span className="truncate font-medium text-zinc-800 dark:text-zinc-200" title={file.name}>
                        {file.name}
                      </span>
                      <span className="shrink-0 tabular-nums text-zinc-400 dark:text-zinc-500">
                        {formatFileSize(file.size)}
                      </span>
                    </div>
                    <button
                      type="button"
                      onClick={() => handleRemoveImportFile(idx)}
                      aria-label={`移除 ${file.name}`}
                      className="rounded p-1 text-zinc-400 dark:text-zinc-500 transition-colors hover:bg-zinc-100 dark:hover:bg-zinc-800 hover:text-zinc-700 dark:hover:text-zinc-300"
                    >
                      <X className="size-3.5" strokeWidth={1.75} />
                    </button>
                  </div>
                ))}
              </div>
            </div>
          )}

          {importError && (
            <div className="rounded-lg border border-red-200 dark:border-red-900 bg-red-50 dark:bg-red-950/50 px-3 py-2 text-xs text-red-700 dark:text-red-400">
              {importError}
            </div>
          )}
        </DialogBody>
        <DialogActions>
          <Button variant="ghost" disabled={importing} onClick={() => setImportOpen(false)}>
            取消
          </Button>
          <Button
            variant="default"
            disabled={importing || !importProject.trim() || importFiles.length === 0}
            onClick={() => void handleConfirmImport()}
          >
            {importing ? '导入中…' : `开始导入 (${importFiles.length})`}
          </Button>
        </DialogActions>
      </Dialog>

      {/* 移动分类弹窗 */}
      <Dialog
        open={moveOpen}
        onClose={() => {
          if (!moving) setMoveOpen(false)
        }}
        size="md"
      >
        <DialogTitle>移动笔记分类</DialogTitle>
        <DialogDescription>
          将《{detail?.title ?? ''}》迁移到目标项目目录，磁盘文件会同步调整并记入历史快照。
        </DialogDescription>
        <DialogBody className="space-y-4">
          {detail && (
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <span>当前所属项目：</span>
              <Badge tone="zinc">{detail.project}</Badge>
            </div>
          )}
          <Field>
            <Label>目标项目</Label>
            <Input
              value={moveTarget}
              onChange={(e) => {
                setMoveTarget(e.target.value)
                setMoveError(null)
              }}
              placeholder="输入新项目名，或从下方已有项目中点选"
            />
            {projects.length > 0 && (
              <div className="mt-2.5 flex flex-wrap gap-1.5">
                {projects.map((p) => {
                  const isCurrent = detail?.project === p
                  const isSelected = moveTarget.trim() === p
                  return (
                    <button
                      key={p}
                      type="button"
                      onClick={() => {
                        setMoveTarget(p)
                        setMoveError(null)
                      }}
                      className={clsx(
                        'rounded-md border px-2.5 py-1 text-xs leading-none font-medium transition-colors',
                        isSelected
                          ? 'border-primary bg-primary text-primary-foreground'
                          : 'border-border bg-muted text-muted-foreground hover:border-foreground/20 hover:bg-accent hover:text-foreground'
                      )}
                    >
                      {p}
                      {isCurrent ? ' · 当前' : ''}
                    </button>
                  )
                })}
              </div>
            )}
          </Field>

          {moveError && (
            <div className="rounded-lg border border-red-200 dark:border-red-900 bg-red-50 dark:bg-red-950/50 px-3 py-2 text-xs text-red-700 dark:text-red-400">
              {moveError}
            </div>
          )}
        </DialogBody>
        <DialogActions>
          <Button variant="ghost" disabled={moving} onClick={() => setMoveOpen(false)}>
            取消
          </Button>
          <Button
            variant="default"
            disabled={moving || !moveTarget.trim() || moveTarget.trim() === detail?.project}
            onClick={() => void handleConfirmMove()}
          >
            {moving ? '移动中…' : '确认移动'}
          </Button>
        </DialogActions>
      </Dialog>

      {/* 删除笔记确认弹窗 */}
      <Dialog
        open={deleteOpen}
        onClose={() => {
          if (!deleting) setDeleteOpen(false)
        }}
        size="md"
      >
        <DialogTitle>
          {detail?.scope === 'team' ? '确认移除本地副本' : '确认删除个人笔记'}
        </DialogTitle>
        <DialogDescription>
          {detail?.scope === 'team'
            ? '仅移除本机的共享只读副本，不影响源笔记；下次加入该项目共享后会重新同步。此操作不可撤销。'
            : '删除后将同步移除本地 Markdown 文件及该笔记的全部历史快照，此操作不可撤销。'}
        </DialogDescription>
        <DialogBody className="space-y-3">
          {detail && (
            <div className="rounded-xl bg-zinc-900/[0.03] dark:bg-white/[0.04] p-3.5 text-xs">
              <div className="flex items-center gap-2">
                <Badge tone="zinc">{detail.project}</Badge>
                <span className="font-medium text-foreground">{detail.title}</span>
              </div>
              <div className="mt-2 truncate font-mono text-[11px] text-zinc-500 dark:text-zinc-400" title={detail.filePath}>
                {detail.filePath}
              </div>
            </div>
          )}
          {deleteError && (
            <div className="rounded-lg border border-red-200 dark:border-red-900 bg-red-50 dark:bg-red-950/50 px-3 py-2 text-xs text-red-700 dark:text-red-400">
              {deleteError}
            </div>
          )}
        </DialogBody>
        <DialogActions>
          <Button variant="ghost" disabled={deleting} onClick={() => setDeleteOpen(false)}>
            取消
          </Button>
          <Button variant="destructive" disabled={deleting} onClick={() => void handleConfirmDelete()}>
            {deleting ? '删除中…' : '确认删除'}
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
