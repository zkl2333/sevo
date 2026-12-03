import { useEffect, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  BadgeCheck,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Eye,
  FileDiff,
  FileText,
  FolderOpen,
  Globe,
  KeyRound,
  Layers,
  Link2,
  Loader2,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Users,
  Wifi,
  X,
} from 'lucide-react'
import { api } from '../api'
import { computeLineDiff } from '../lib/lineDiff'
import type {
  P2pState,
  PairingTicketInfo,
  PeerRole,
  ProjectSpaceMode,
  ProjectSpaceRole,
  ProjectSpaceView,
  SkillSyncState,
  SyncPeerResult,
  TeamInboxItem,
  TeamState,
  TrustedPeerView,
} from '../types'
import { Badge } from './catalyst/badge'
import { Heading, Subheading } from './catalyst/heading'
import { MarkdownViewer } from './MarkdownViewer'
import { Dialog, DialogActions, DialogBody, DialogTitle } from './ui/dialog'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'

export type DeliverySubTab = 'skills' | 'p2p' | 'team'

interface DeliveryViewProps {
  activeSubTab: DeliverySubTab
  onSubTabChange: (tab: DeliverySubTab) => void
  skillSyncState: SkillSyncState | null
  skillSyncBusy: boolean
  teamState: TeamState | null
  teamBusy: boolean
  projects: string[]
  p2pState: P2pState | null
  p2pSettingsBusy: boolean
  pairingBusy: boolean
  acceptingTicket: boolean
  syncingPeerId: string | null
  syncingAllPeers: boolean
  removingPeerId: string | null
  onToggleSkillSync: (enabled: boolean) => void
  onSyncAllSkills: () => void
  onUpsertProjectSpace: (
    project: string,
    mode: ProjectSpaceMode,
    localRole: ProjectSpaceRole
  ) => void
  onRemoveProjectSpace: (project: string) => void
  onDismissInboxItem: (inboxId: string) => void
  onCheckTeamSync: () => void
  onPublishRelease: (project?: string, inboxId?: string) => void
  onUpdateP2pSettings: (enabled: boolean, lanOnly: boolean, deviceName: string) => Promise<void>
  onCreatePairingTicket: (
    role: PeerRole,
    options?: {
      projects?: string[]
      spaceMode?: ProjectSpaceMode
      inviteeRole?: ProjectSpaceRole
    }
  ) => Promise<PairingTicketInfo | null>
  onUpdatePeerProjects: (endpointId: string, projects: string[]) => Promise<void>
  onAcceptPairingTicket: (ticket: string) => Promise<SyncPeerResult | null>
  onSyncPeer: (endpointId: string) => Promise<void>
  onSyncAllPeers: () => Promise<void>
  onRemovePeer: (endpointId: string) => Promise<void>
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

function buildContentPreview(content: string): string {
  const lines = content
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith('#') && !line.startsWith('```'))
  if (lines.length === 0) return ''
  return lines.slice(0, 2).join(' ')
}

async function copyPlainText(text: string): Promise<boolean> {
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

export function DeliveryView({
  activeSubTab,
  onSubTabChange,
  skillSyncState,
  skillSyncBusy,
  teamState,
  teamBusy,
  projects,
  p2pState,
  p2pSettingsBusy,
  pairingBusy,
  acceptingTicket,
  syncingPeerId,
  syncingAllPeers,
  removingPeerId,
  onToggleSkillSync,
  onSyncAllSkills,
  onUpsertProjectSpace,
  onRemoveProjectSpace,
  onDismissInboxItem,
  onCheckTeamSync,
  onPublishRelease,
  onUpdateP2pSettings,
  onCreatePairingTicket,
  onUpdatePeerProjects,
  onAcceptPairingTicket,
  onSyncPeer,
  onSyncAllPeers,
  onRemovePeer,
  onNotify,
}: DeliveryViewProps) {
  const [copiedSkillsDir, setCopiedSkillsDir] = useState(false)
  const [copiedEndpointId, setCopiedEndpointId] = useState(false)
  const [copiedTicket, setCopiedTicket] = useState(false)
  const [editingName, setEditingName] = useState(false)
  const [nameDraft, setNameDraft] = useState('')
  const [inviteRole, setInviteRole] = useState<PeerRole>('personal')
  const [inviteProjects, setInviteProjects] = useState<string[]>([])
  const [inviteCustomProject, setInviteCustomProject] = useState('')
  const [inviteSpaceMode, setInviteSpaceMode] = useState<ProjectSpaceMode>('review')
  const [inviteeRole, setInviteeRole] = useState<ProjectSpaceRole>('member')
  const [pairingTicket, setPairingTicket] = useState<PairingTicketInfo | null>(null)
  const [incomingTicket, setIncomingTicket] = useState('')
  const [editingPeerId, setEditingPeerId] = useState<string | null>(null)
  const [editingPeerProjects, setEditingPeerProjects] = useState<string[]>([])
  const [newSpaceProject, setNewSpaceProject] = useState('')
  const [newSpaceMode, setNewSpaceMode] = useState<ProjectSpaceMode>('review')
  const [newSpaceRole, setNewSpaceRole] = useState<ProjectSpaceRole>('maintainer')
  const [spaceTicketMap, setSpaceTicketMap] = useState<Record<string, PairingTicketInfo>>({})
  const [copiedSpaceProject, setCopiedSpaceProject] = useState<string | null>(null)
  const [reviewingInboxId, setReviewingInboxId] = useState<string | null>(null)
  const [reviewViewMode, setReviewViewMode] = useState<'diff' | 'preview'>('diff')

  const skillsCopyTimerRef = useRef<number | null>(null)
  const endpointCopyTimerRef = useRef<number | null>(null)
  const ticketCopyTimerRef = useRef<number | null>(null)
  const nameInputRef = useRef<HTMLInputElement | null>(null)

  useEffect(() => {
    return () => {
      if (skillsCopyTimerRef.current !== null) window.clearTimeout(skillsCopyTimerRef.current)
      if (endpointCopyTimerRef.current !== null) window.clearTimeout(endpointCopyTimerRef.current)
      if (ticketCopyTimerRef.current !== null) window.clearTimeout(ticketCopyTimerRef.current)
    }
  }, [])

  useEffect(() => {
    if (editingName) {
      nameInputRef.current?.focus()
      nameInputRef.current?.select()
    }
  }, [editingName])

  const skillsEnabled = skillSyncState?.enabled ?? true
  const syncedSkillCount = skillSyncState?.syncedCount ?? 0
  const skillItems = skillSyncState?.items ?? []
  const spaces = teamState?.spaces ?? []
  const queuedItems = teamState?.inbox.filter((item) => item.status === 'queued') ?? []
  const reviewingItem: TeamInboxItem | null =
    reviewingInboxId ? queuedItems.find((item) => item.id === reviewingInboxId) ?? null : null
  const reviewingProjectQueue = reviewingItem
    ? queuedItems.filter((item) => item.project === reviewingItem.project)
    : []
  const reviewingIndex = reviewingItem
    ? reviewingProjectQueue.findIndex((item) => item.id === reviewingItem.id)
    : -1
  const reviewingSpace = reviewingItem
    ? spaces.find((s) => s.project === reviewingItem.project) ?? null
    : null
  const canPublishReviewing = reviewingSpace
    ? reviewingSpace.mode === 'peer' || reviewingSpace.localRole === 'maintainer'
    : true
  const reviewingHasExisting = Boolean(
    reviewingItem?.existingContent !== null && reviewingItem?.existingContent !== undefined
  )
  const reviewingDiff = reviewingItem
    ? computeLineDiff(reviewingItem.existingContent ?? '', reviewingItem.content)
    : null

  const openReviewItem = (item: TeamInboxItem) => {
    setReviewingInboxId(item.id)
    setReviewViewMode(
      item.existingContent !== null && item.existingContent !== undefined ? 'diff' : 'preview'
    )
  }

  const advanceAfterReviewAction = (currentItem: TeamInboxItem) => {
    const siblings = queuedItems.filter(
      (i) => i.project === currentItem.project && i.id !== currentItem.id
    )
    if (siblings.length > 0) {
      openReviewItem(siblings[0])
    } else {
      setReviewingInboxId(null)
    }
  }
  const peers = p2pState?.peers ?? []
  const p2pEnabled = p2pState?.enabled ?? false
  const canSyncAllPeers = p2pEnabled && peers.length > 0
  const anyPeerSyncing = syncingAllPeers || syncingPeerId !== null

  const allProjectChoices = Array.from(
    new Set([
      ...spaces.map((s) => s.project),
      ...projects,
      ...peers.flatMap((p) => p.sharedProjects),
    ])
  ).filter((p) => p.trim().length > 0)

  const toggleInviteProject = (proj: string) => {
    setInviteProjects((prev) =>
      prev.includes(proj) ? prev.filter((item) => item !== proj) : [...prev, proj]
    )
  }

  const addCustomInviteProject = () => {
    const clean = inviteCustomProject.trim()
    if (!clean) return
    setInviteProjects((prev) => (prev.includes(clean) ? prev : [...prev, clean]))
    setInviteCustomProject('')
  }

  const handleCreateSpace = () => {
    const target = newSpaceProject.trim()
    if (!target) {
      onNotify('请先选择或输入要开启协作的项目名', 'info')
      return
    }
    onUpsertProjectSpace(target, newSpaceMode, newSpaceMode === 'peer' ? 'maintainer' : newSpaceRole)
    setNewSpaceProject('')
  }

  const handleGenerateSpaceInvite = async (
    space: ProjectSpaceView,
    roleForInvitee: ProjectSpaceRole
  ) => {
    if (!p2pEnabled) {
      onNotify('请先在「加密直连 (E2EE)」开启本机互联开关', 'info')
      return
    }
    const info = await onCreatePairingTicket('team', {
      projects: [space.project],
      spaceMode: space.mode,
      inviteeRole: space.mode === 'peer' ? 'maintainer' : roleForInvitee,
    })
    if (info) {
      setSpaceTicketMap((prev) => ({ ...prev, [space.project]: info }))
      setCopiedSpaceProject(null)
    }
  }

  const handleCopySpaceTicket = async (project: string, ticket: string) => {
    const ok = await copyPlainText(ticket)
    if (ok) {
      setCopiedSpaceProject(project)
      onNotify(`已复制项目「${project}」协作邀请码`, 'success')
      window.setTimeout(() => {
        setCopiedSpaceProject((curr) => (curr === project ? null : curr))
      }, 2000)
    } else {
      onNotify('复制邀请码失败，请手动选中复制', 'error')
    }
  }

  const handleOpenSkillsDir = async () => {
    const targetDir = skillSyncState?.skillsDir?.trim()
    if (!targetDir) return
    try {
      await api.revealInExplorer(targetDir)
    } catch {
      const ok = await copyPlainText(targetDir)
      if (ok) {
        setCopiedSkillsDir(true)
        if (skillsCopyTimerRef.current !== null) {
          window.clearTimeout(skillsCopyTimerRef.current)
        }
        skillsCopyTimerRef.current = window.setTimeout(() => {
          setCopiedSkillsDir(false)
          skillsCopyTimerRef.current = null
        }, 2000)
        onNotify('目录尚未创建或无法直接定位，已复制目录路径', 'info')
      } else {
        onNotify('无法打开 Skills 目录，请检查目录是否已生成', 'error')
      }
    }
  }

  const handleCopyEndpointId = async () => {
    const endpointId = p2pState?.endpointId?.trim()
    if (!endpointId) return
    const ok = await copyPlainText(endpointId)
    if (ok) {
      setCopiedEndpointId(true)
      onNotify('已复制本机完整节点 ID', 'success')
      if (endpointCopyTimerRef.current !== null) {
        window.clearTimeout(endpointCopyTimerRef.current)
      }
      endpointCopyTimerRef.current = window.setTimeout(() => {
        setCopiedEndpointId(false)
        endpointCopyTimerRef.current = null
      }, 2000)
    } else {
      onNotify('复制节点 ID 失败，请稍后重试', 'error')
    }
  }

  const handleStartRename = () => {
    if (!p2pState) return
    setNameDraft(p2pState.deviceName)
    setEditingName(true)
  }

  const handleCancelRename = () => {
    setEditingName(false)
    setNameDraft('')
  }

  const handleSubmitRename = async () => {
    if (!p2pState) return
    const trimmed = nameDraft.trim()
    if (!trimmed) {
      onNotify('设备名称不能为空', 'info')
      return
    }
    if (trimmed === p2pState.deviceName) {
      setEditingName(false)
      return
    }
    await onUpdateP2pSettings(p2pState.enabled, p2pState.lanOnly, trimmed)
    setEditingName(false)
  }

  const handleGenerateTicket = async () => {
    if (inviteRole === 'team') {
      const selected = Array.from(
        new Set([
          ...inviteProjects,
          ...(inviteCustomProject.trim() ? [inviteCustomProject.trim()] : []),
        ])
      )
      if (selected.length === 0) {
        onNotify('邀请项目协作成员时，请至少勾选或输入 1 个共享项目', 'info')
        return
      }
      const info = await onCreatePairingTicket('team', {
        projects: selected,
        spaceMode: inviteSpaceMode,
        inviteeRole: inviteSpaceMode === 'peer' ? 'maintainer' : inviteeRole,
      })
      if (info) {
        setPairingTicket(info)
        setCopiedTicket(false)
        setInviteCustomProject('')
      }
      return
    }

    const info = await onCreatePairingTicket('personal')
    if (info) {
      setPairingTicket(info)
      setCopiedTicket(false)
    }
  }

  const handleCopyTicket = async () => {
    if (!pairingTicket?.ticket) return
    const ok = await copyPlainText(pairingTicket.ticket)
    if (ok) {
      setCopiedTicket(true)
      onNotify('已复制一次性配对码', 'success')
      if (ticketCopyTimerRef.current !== null) {
        window.clearTimeout(ticketCopyTimerRef.current)
      }
      ticketCopyTimerRef.current = window.setTimeout(() => {
        setCopiedTicket(false)
        ticketCopyTimerRef.current = null
      }, 2000)
    } else {
      onNotify('复制配对码失败，请手动选中复制', 'error')
    }
  }

  const handleAcceptTicket = async () => {
    const trimmed = incomingTicket.trim()
    if (!trimmed) {
      onNotify('请先粘贴对方生成的 sevo-peer:// 配对码', 'info')
      return
    }
    const res = await onAcceptPairingTicket(trimmed)
    if (res) {
      setIncomingTicket('')
    }
  }

  const renderPeerRow = (peer: TrustedPeerView) => {
    const isSyncingThis = syncingPeerId === peer.endpointId || syncingAllPeers
    const isRemovingThis = removingPeerId === peer.endpointId
    const isPersonal = peer.role === 'personal'
    const isEditingProjects = editingPeerId === peer.endpointId

    const toggleEditingProject = (proj: string) => {
      setEditingPeerProjects((prev) =>
        prev.includes(proj) ? prev.filter((item) => item !== proj) : [...prev, proj]
      )
    }

    const savePeerProjects = async () => {
      await onUpdatePeerProjects(peer.endpointId, editingPeerProjects)
      setEditingPeerId(null)
    }

    return (
      <li
        key={peer.endpointId}
        className="px-4 py-3 transition-colors duration-150 hover:bg-zinc-900/[0.015] dark:bg-white/[0.04]"
      >
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="truncate text-[13.5px] leading-snug font-medium text-zinc-900 dark:text-zinc-100">
                {peer.deviceName}
              </span>

              {isPersonal ? (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-sky-500/[0.11] px-2 py-[3.5px] text-[11px] leading-none font-medium text-sky-700 dark:text-sky-400">
                  <span>我的设备</span>
                </span>
              ) : (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.055] dark:bg-white/[0.04] px-2 py-[3.5px] text-[11px] leading-none font-medium text-zinc-600 dark:text-zinc-400">
                  <span>项目协作成员</span>
                </span>
              )}

              {peer.lanOnline && (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11px] leading-none font-medium text-emerald-700 dark:text-emerald-400">
                  <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                  <span>局域网在线</span>
                </span>
              )}
            </div>

            {!isPersonal && (
              <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                <span className="text-[11px] text-zinc-400 dark:text-zinc-500">授权项目：</span>
                {peer.sharedProjects.length > 0 ? (
                  peer.sharedProjects.map((proj) => (
                    <span
                      key={proj}
                      className="inline-flex items-center rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-0.5 text-[11px] leading-none font-medium text-zinc-700 dark:text-zinc-300"
                    >
                      {proj}
                    </span>
                  ))
                ) : (
                  <span className="text-[11px] text-amber-600 dark:text-amber-400">尚未勾选授权项目</span>
                )}
              </div>
            )}

            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px] leading-4 text-zinc-400 dark:text-zinc-500">
              <span className="font-mono text-zinc-500 dark:text-zinc-400" title={peer.endpointId}>
                ID {peer.shortId}
              </span>
              <span className="tabular-nums">上次同步：{peer.lastSyncedAt || '尚未同步'}</span>
              {peer.lastSyncStatus && (
                <span className="truncate text-zinc-500 dark:text-zinc-400">{peer.lastSyncStatus}</span>
              )}
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {!isPersonal && (
              <button
                type="button"
                onClick={() => {
                  if (isEditingProjects) {
                    setEditingPeerId(null)
                  } else {
                    setEditingPeerId(peer.endpointId)
                    setEditingPeerProjects([...peer.sharedProjects])
                  }
                }}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100"
              >
                <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
                <span>授权项目</span>
              </button>
            )}

            <button
              type="button"
              disabled={!p2pEnabled || anyPeerSyncing || isRemovingThis}
              onClick={() => void onSyncPeer(peer.endpointId)}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40"
            >
              <RefreshCw
                className={clsx(
                  'size-3.5 shrink-0',
                  isSyncingThis ? 'animate-spin text-zinc-700 dark:text-zinc-300' : 'text-zinc-400 dark:text-zinc-500'
                )}
                strokeWidth={1.75}
              />
              <span>{isSyncingThis ? '同步中…' : '立即同步'}</span>
            </button>

            <button
              type="button"
              disabled={isRemovingThis || isSyncingThis}
              onClick={() => void onRemovePeer(peer.endpointId)}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 hover:bg-red-500/[0.08] hover:text-red-600 dark:hover:text-red-400 disabled:cursor-not-allowed disabled:opacity-40"
            >
              {isRemovingThis ? (
                <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
              ) : (
                <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
              )}
              <span>移除</span>
            </button>
          </div>
        </div>

        {isEditingProjects && !isPersonal && (
          <div className="mt-3 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 p-3 space-y-2.5">
            <div className="text-xs font-medium text-zinc-700 dark:text-zinc-300">
              选择与「{peer.deviceName}」共享的项目
            </div>
            <div className="flex flex-wrap gap-1.5">
              {allProjectChoices.length === 0 ? (
                <span className="text-xs text-zinc-400 dark:text-zinc-500">暂无可选项目</span>
              ) : (
                allProjectChoices.map((proj) => {
                  const active = editingPeerProjects.includes(proj)
                  return (
                    <button
                      key={proj}
                      type="button"
                      onClick={() => toggleEditingProject(proj)}
                      className={clsx(
                        'inline-flex h-6 items-center gap-1 rounded-md border px-2 text-[11.5px] font-medium transition-colors',
                        active
                          ? 'border-zinc-800 bg-zinc-800 text-white'
                          : 'border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-800 text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100'
                      )}
                    >
                      {active && <Check className="size-3" strokeWidth={2.2} />}
                      <span>{proj}</span>
                    </button>
                  )
                })
              )}
            </div>
            <div className="flex justify-end gap-1.5">
              <button
                type="button"
                onClick={() => setEditingPeerId(null)}
                className="inline-flex h-7 items-center rounded-md px-2.5 text-xs text-zinc-500 dark:text-zinc-400 hover:bg-zinc-100 dark:hover:bg-zinc-800 hover:text-zinc-800 dark:hover:text-zinc-200"
              >
                取消
              </button>
              <button
                type="button"
                onClick={() => void savePeerProjects()}
                className="inline-flex h-7 items-center rounded-md bg-zinc-800 px-2.5 text-xs font-medium text-white hover:bg-zinc-700"
              >
                保存授权范围
              </button>
            </div>
          </div>
        )}
      </li>
    )
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>分发与同步</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
            将沉淀的项目知识同步至本机全局 Skills、个人多设备或项目协作共享副本。
          </p>
        </div>

        {canSyncAllPeers && (
          <button
            type="button"
            disabled={anyPeerSyncing}
            onClick={() => void onSyncAllPeers()}
            className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
          >
            <RefreshCw
              className={clsx('size-3.5 shrink-0', syncingAllPeers && 'animate-spin')}
              strokeWidth={1.8}
            />
            <span>{syncingAllPeers ? '正在同步…' : '同步全部设备'}</span>
          </button>
        )}
      </header>

      {/* 顶部紧凑分段切换器（3 子面板） */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="分发与同步子面板"
          className="inline-flex items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'skills'}
            onClick={() => onSubTabChange('skills')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'skills'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <Layers className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>本机全局 Skills</span>
            {syncedSkillCount > 0 && (
              <span
                className={clsx(
                  'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'skills'
                    ? 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400'
                    : 'bg-zinc-900/[0.045] dark:bg-white/[0.04] text-zinc-400 dark:text-zinc-500'
                )}
              >
                {syncedSkillCount}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'p2p'}
            onClick={() => onSubTabChange('p2p')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'p2p'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <ShieldCheck className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>加密直连 (E2EE)</span>
            {peers.length > 0 && (
              <span
                className={clsx(
                  'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'p2p'
                    ? 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400'
                    : 'bg-zinc-900/[0.045] dark:bg-white/[0.04] text-zinc-400 dark:text-zinc-500'
                )}
              >
                {peers.length}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'team'}
            onClick={() => onSubTabChange('team')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'team'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <Users className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目协作</span>
            {queuedItems.length > 0 ? (
              <span className="inline-flex items-center justify-center rounded bg-amber-400/25 px-1 py-0.5 text-[10.5px] leading-none font-medium tabular-nums text-amber-800 dark:text-amber-400">
                {queuedItems.length}
              </span>
            ) : spaces.length > 0 ? (
              <span
                className={clsx(
                  'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'team'
                    ? 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400'
                    : 'bg-zinc-900/[0.045] dark:bg-white/[0.04] text-zinc-400 dark:text-zinc-500'
                )}
              >
                {spaces.length}
              </span>
            ) : null}
          </button>
        </div>

        {activeSubTab === 'skills' && skillSyncState?.lastSyncedAt && (
          <span className="text-xs leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
            上次同步：{skillSyncState.lastSyncedAt}
          </span>
        )}
      </div>

      {/* 子面板 1：本机全局 Skills */}
      {activeSubTab === 'skills' && (
        <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1 space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Subheading className="text-[14.5px]! text-zinc-900 dark:text-zinc-100">本机全局 Skills</Subheading>
                {skillsEnabled ? (
                  <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11.5px] leading-none font-medium tabular-nums text-emerald-700 dark:text-emerald-400">
                    <span
                      className="size-1.5 shrink-0 rounded-full bg-emerald-500"
                      aria-hidden="true"
                    />
                    <span>自动同步中 · {syncedSkillCount} 项</span>
                  </span>
                ) : (
                  <Badge color="zinc">已暂停</Badge>
                )}
              </div>

              <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                为每个有笔记的项目自动生成标准{' '}
                <code className="font-mono text-[12px] text-zinc-700 dark:text-zinc-300">SKILL.md</code> 到{' '}
                <code className="font-mono text-[12px] text-zinc-700 dark:text-zinc-300">~/.agents/skills/</code>
                ，各 AI 编程工具进入对应仓库时可自动识别加载，不污染业务代码仓。
              </p>

              {(skillSyncState?.skillsDir || skillSyncState?.lastSyncedAt) && (
                <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-0.5 text-[11.5px] leading-4 text-zinc-400 dark:text-zinc-500">
                  {skillSyncState?.skillsDir && (
                    <span className="truncate font-mono" title={skillSyncState.skillsDir}>
                      输出目录：{skillSyncState.skillsDir}
                    </span>
                  )}
                  {skillSyncState?.lastSyncedAt && (
                    <span className="shrink-0 tabular-nums">
                      上次同步：{skillSyncState.lastSyncedAt}
                    </span>
                  )}
                </div>
              )}
            </div>

            <div className="flex shrink-0 items-center gap-1.5">
              <button
                type="button"
                disabled={skillSyncBusy}
                onClick={onSyncAllSkills}
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
              >
                <RefreshCw
                  className={clsx(
                    'size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400',
                    skillSyncBusy && 'animate-spin'
                  )}
                  strokeWidth={1.75}
                />
                <span>{skillSyncBusy ? '同步中…' : '立即同步'}</span>
              </button>

              <button
                type="button"
                disabled={!skillSyncState?.skillsDir}
                onClick={() => void handleOpenSkillsDir()}
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {copiedSkillsDir ? (
                  <>
                    <Check className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                    <span>已复制路径</span>
                  </>
                ) : (
                  <>
                    <FolderOpen className="size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400" strokeWidth={1.75} />
                    <span>打开目录</span>
                  </>
                )}
              </button>

              <div className="pl-1.5">
                <Switch
                  aria-label="自动同步本机全局 Skills"
                  color="dark/zinc"
                  checked={skillsEnabled}
                  disabled={skillSyncBusy}
                  onChange={onToggleSkillSync}
                />
              </div>
            </div>
          </div>

          <div className="mt-4">
            {skillItems.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/60 dark:bg-zinc-800/60 px-4 py-7 text-center text-xs text-zinc-500 dark:text-zinc-400">
                暂无已生成的本机全局 Skills，新增或导入项目笔记后将自动生成对应目录。
              </div>
            ) : (
              <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-xl bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                {skillItems.map((item) => (
                  <li
                    key={`${item.project}-${item.skillName}`}
                    className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                  >
                    <div className="min-w-0">
                      <div className="truncate text-[13px] leading-5 font-medium text-zinc-800 dark:text-zinc-200">
                        {item.project}
                      </div>
                      <div
                        className="truncate font-mono text-[11px] leading-4 text-zinc-400 dark:text-zinc-500"
                        title={item.skillFilePath}
                      >
                        {item.skillName}
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-2.5">
                      {item.pinnedCount > 0 && (
                        <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-amber-500/[0.1] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-amber-800/90 dark:text-amber-400/90">
                          <Pin
                            className="size-2.5 shrink-0 fill-amber-600/25 text-amber-700/85 dark:text-amber-400/85"
                            strokeWidth={2}
                          />
                          <span>{item.pinnedCount} 置顶</span>
                        </span>
                      )}
                      <span className="text-xs leading-none tabular-nums text-zinc-500 dark:text-zinc-400">
                        {item.noteCount} 篇笔记
                      </span>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </section>
      )}

      {/* 子面板 2：加密直连 (E2EE) */}
      {activeSubTab === 'p2p' && (
        <div className="space-y-4">
          {!p2pState ? (
            <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 py-12 text-xs text-zinc-500 dark:text-zinc-400 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
              <span>正在读取本机加密直连状态…</span>
            </div>
          ) : (
            <>
              {/* 卡片 A：本机端到端加密节点状态 */}
              <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="min-w-0 flex-1 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-2">
                      {editingName ? (
                        <div className="flex flex-wrap items-center gap-1.5">
                          <input
                            ref={nameInputRef}
                            type="text"
                            value={nameDraft}
                            disabled={p2pSettingsBusy}
                            onChange={(e) => setNameDraft(e.target.value)}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') {
                                e.preventDefault()
                                void handleSubmitRename()
                              } else if (e.key === 'Escape') {
                                e.preventDefault()
                                handleCancelRename()
                              }
                            }}
                            aria-label="本机设备名称"
                            className="h-7 w-48 rounded-lg border border-zinc-300/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 px-2.5 text-[13px] font-medium text-zinc-900 dark:text-zinc-100 focus:border-zinc-500 focus:outline-none"
                          />
                          <button
                            type="button"
                            disabled={p2pSettingsBusy}
                            onClick={() => void handleSubmitRename()}
                            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-2.5 text-xs leading-none font-medium text-white transition-colors hover:bg-zinc-700 disabled:opacity-45"
                          >
                            <Check className="size-3 shrink-0" strokeWidth={2} />
                            <span>保存</span>
                          </button>
                          <button
                            type="button"
                            disabled={p2pSettingsBusy}
                            onClick={handleCancelRename}
                            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-colors hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-800 dark:hover:text-zinc-200"
                          >
                            <X className="size-3 shrink-0" strokeWidth={2} />
                            <span>取消</span>
                          </button>
                        </div>
                      ) : (
                        <>
                          <Subheading className="text-[14.5px]! text-zinc-900 dark:text-zinc-100">
                            {p2pState.deviceName}
                          </Subheading>
                          <button
                            type="button"
                            disabled={p2pSettingsBusy}
                            onClick={handleStartRename}
                            className="inline-flex h-6 items-center justify-center gap-1.5 rounded-md px-1.5 text-[11.5px] leading-none font-medium text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-700 dark:hover:text-zinc-300 disabled:opacity-45"
                          >
                            <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
                            <span>改名</span>
                          </button>
                        </>
                      )}

                      {p2pState.running ? (
                        <>
                          <button
                            type="button"
                            onClick={() => void handleCopyEndpointId()}
                            title={`点击复制完整公钥指纹：${p2pState.endpointId}`}
                            className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11.5px] leading-none font-medium text-emerald-700 dark:text-emerald-400 transition-colors duration-150 hover:bg-emerald-500/[0.16]"
                          >
                            <span
                              className="size-1.5 shrink-0 rounded-full bg-emerald-500"
                              aria-hidden="true"
                            />
                            <span>
                              加密通道就绪 ·{' '}
                              <span className="font-mono">{p2pState.shortId}</span>
                            </span>
                            {copiedEndpointId ? (
                              <Check className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                            ) : (
                              <Copy className="size-3 shrink-0 opacity-65" strokeWidth={1.75} />
                            )}
                          </button>

                          <span
                            title="所有同步内容均在设备间通过端到端加密（E2EE）传输，身份私钥仅保存在本机"
                            className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-2 py-[3.5px] text-[11px] leading-none font-medium text-zinc-600 dark:text-zinc-400"
                          >
                            <ShieldCheck className="size-3 shrink-0 text-emerald-600/90 dark:text-emerald-400/90" strokeWidth={1.9} />
                            <span>E2EE · 私钥仅存本机</span>
                          </span>
                        </>
                      ) : (
                        <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-2 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-500 dark:text-zinc-400">
                          <span
                            className="size-1.5 shrink-0 rounded-full bg-zinc-300 dark:bg-zinc-700"
                            aria-hidden="true"
                          />
                          <span>已关闭</span>
                        </span>
                      )}
                    </div>

                    <p className="text-[12.5px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                      {!p2pState.enabled
                        ? '端到端加密直连已关闭；开启后可在可信设备间直接加密同步笔记与整理习惯，不经过第三方云存储。'
                        : p2pState.lanOnly
                          ? '仅限局域网模式（E2EE）：全程端到端加密并在本地局域网直连互访，零公网外联。'
                          : '端到端加密直连（E2EE）：优先局域网自动发现直连，跨网络时经加密通道穿透，不留存云端副本。'}
                    </p>
                  </div>

                  <div className="flex shrink-0 items-center gap-2.5">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={p2pState.lanOnly}
                      disabled={p2pSettingsBusy || !p2pState.enabled}
                      onClick={() =>
                        void onUpdateP2pSettings(
                          p2pState.enabled,
                          !p2pState.lanOnly,
                          p2pState.deviceName
                        )
                      }
                      title={
                        p2pState.lanOnly
                          ? '当前仅限局域网（零公网外联），点击恢复默认跨网 + 局域网模式'
                          : '当前支持局域网自动发现与跨网穿透，点击切换为仅限局域网模式'
                      }
                      className={clsx(
                        'inline-flex h-7 items-center justify-center gap-1.5 rounded-full px-2.5 text-xs leading-none font-medium transition-[background-color,color] duration-150 disabled:cursor-not-allowed disabled:opacity-40',
                        p2pState.lanOnly
                          ? 'bg-zinc-900/[0.08] dark:bg-white/[0.04] text-zinc-900 dark:text-zinc-100 hover:bg-zinc-900/[0.12] dark:bg-white/[0.04]'
                          : 'bg-zinc-900/[0.035] dark:bg-white/[0.04] text-zinc-500 dark:text-zinc-400 hover:bg-zinc-900/[0.06] dark:bg-white/[0.04] hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      {p2pState.lanOnly ? (
                        <Wifi className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
                      ) : (
                        <Globe className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.75} />
                      )}
                      <span>仅限局域网</span>
                    </button>

                    <div className="pl-0.5">
                      <Switch
                        aria-label="启用端到端加密直连"
                        color="dark/zinc"
                        checked={p2pState.enabled}
                        disabled={p2pSettingsBusy}
                        onChange={(enabled) =>
                          void onUpdateP2pSettings(
                            enabled,
                            p2pState.lanOnly,
                            p2pState.deviceName
                          )
                        }
                      />
                    </div>
                  </div>
                </div>
              </section>

              {/* 卡片 B：配对新设备（左右分栏，无弹窗套弹窗） */}
              <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="space-y-0.5">
                  <Subheading className="text-[14px]! text-zinc-900 dark:text-zinc-100">配对新设备</Subheading>
                  <p className="text-xs leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                    通过一次性配对码建立端到端加密连接。
                  </p>
                </div>

                <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
                  {/* 左栏：邀请其他设备连接本机 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-zinc-900/[0.025] dark:bg-white/[0.04] p-4">
                    <div className="space-y-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-zinc-900 dark:text-zinc-100">
                          邀请其他设备连接本机
                        </div>
                        <p className="text-xs leading-5 text-zinc-500 dark:text-zinc-400">
                          {inviteRole === 'personal'
                            ? '同步全部个人笔记与整理习惯。'
                            : '仅同步下方勾选项目的共享笔记。'}
                        </p>
                      </div>

                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div
                          role="radiogroup"
                          aria-label="配对授权角色"
                          className="inline-flex items-center rounded-lg bg-zinc-900/[0.05] dark:bg-white/[0.04] p-0.5"
                        >
                          <button
                            type="button"
                            role="radio"
                            aria-checked={inviteRole === 'personal'}
                            onClick={() => setInviteRole('personal')}
                            className={clsx(
                              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                              inviteRole === 'personal'
                                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                            )}
                          >
                            <span>我的设备</span>
                          </button>
                          <button
                            type="button"
                            role="radio"
                            aria-checked={inviteRole === 'team'}
                            onClick={() => setInviteRole('team')}
                            className={clsx(
                              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                              inviteRole === 'team'
                                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                            )}
                          >
                            <span>项目协作成员</span>
                          </button>
                        </div>

                        <button
                          type="button"
                          disabled={!p2pState.enabled || pairingBusy}
                          onClick={() => void handleGenerateTicket()}
                          className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.06)] transition-[background-color,color] duration-150 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          {pairingBusy ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                          ) : (
                            <KeyRound
                              className="size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400"
                              strokeWidth={1.75}
                            />
                          )}
                          <span>
                            {pairingBusy
                              ? '生成中…'
                              : pairingTicket
                                ? '重新生成'
                                : '生成配对码'}
                          </span>
                        </button>
                      </div>

                      {inviteRole === 'team' && (
                        <div className="space-y-2.5 rounded-lg border border-zinc-200/75 dark:border-zinc-800/75 bg-white/80 dark:bg-zinc-900/80 p-3">
                          <div className="space-y-1.5">
                            <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                              选择要共享给对方的项目（支持多选）
                            </span>
                            <div className="flex flex-wrap gap-1.5">
                              {allProjectChoices.map((proj) => {
                                const selected = inviteProjects.includes(proj)
                                return (
                                  <button
                                    key={proj}
                                    type="button"
                                    onClick={() => toggleInviteProject(proj)}
                                    className={clsx(
                                      'inline-flex h-6 items-center gap-1 rounded-md border px-2 text-[11.5px] font-medium transition-colors',
                                      selected
                                        ? 'border-zinc-800 bg-zinc-800 text-white'
                                        : 'border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-800 text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100'
                                    )}
                                  >
                                    {selected && <Check className="size-3" strokeWidth={2.2} />}
                                    <span>{proj}</span>
                                  </button>
                                )
                              })}
                            </div>
                            <div className="flex items-center gap-1.5 pt-0.5">
                              <input
                                type="text"
                                value={inviteCustomProject}
                                onChange={(e) => setInviteCustomProject(e.target.value)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    e.preventDefault()
                                    addCustomInviteProject()
                                  }
                                }}
                                placeholder="或输入新项目名后回车添加…"
                                className="h-7 min-w-0 flex-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-xs text-zinc-800 dark:text-zinc-200 placeholder:text-zinc-400 dark:placeholder:text-zinc-500 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                              />
                              {inviteCustomProject.trim() && (
                                <button
                                  type="button"
                                  onClick={addCustomInviteProject}
                                  className="inline-flex h-7 items-center rounded-md bg-zinc-100 dark:bg-zinc-800 px-2 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                                >
                                  添加
                                </button>
                              )}
                            </div>
                          </div>

                          <div className="flex flex-wrap items-center gap-3 pt-0.5 text-xs">
                            <div className="inline-flex items-center gap-1.5 text-zinc-600 dark:text-zinc-400">
                              <span>模式</span>
                              <UiSelect
                                ariaLabel="配对项目协作模式"
                                size="xs"
                                value={inviteSpaceMode}
                                onValueChange={(val) =>
                                  setInviteSpaceMode(val as ProjectSpaceMode)
                                }
                                options={[
                                  { value: 'review', label: '审稿发布（维护者合入）' },
                                  { value: 'peer', label: '平等互信（免主节点）' },
                                ]}
                              />
                            </div>

                            {inviteSpaceMode === 'review' && (
                              <div className="inline-flex items-center gap-1.5 text-zinc-600 dark:text-zinc-400">
                                <span>对方角色</span>
                                <UiSelect
                                  ariaLabel="对方协作角色"
                                  size="xs"
                                  value={inviteeRole}
                                  onValueChange={(val) =>
                                    setInviteeRole(val as ProjectSpaceRole)
                                  }
                                  options={[
                                    { value: 'member', label: '协作者（拉取 + 投稿）' },
                                    { value: 'maintainer', label: '共同维护者（可审稿发布）' },
                                  ]}
                                />
                              </div>
                            )}
                          </div>
                        </div>
                      )}
                    </div>

                    {pairingTicket ? (
                      <div className="space-y-2 pt-0.5">
                        <div
                          title={pairingTicket.ticket}
                          className="truncate rounded-lg bg-white dark:bg-zinc-900 px-3 py-2 font-mono text-[11.5px] leading-5 text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.04)] select-all"
                        >
                          {pairingTicket.ticket}
                        </div>

                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[11px] leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                            {pairingTicket.role === 'personal'
                              ? '我的设备'
                              : `项目协作：${pairingTicket.projects.join('、')}`}{' '}
                            · 有效期至 {pairingTicket.expiresAt}
                          </span>

                          <button
                            type="button"
                            onClick={() => void handleCopyTicket()}
                            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-2.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-colors duration-150 hover:bg-zinc-700"
                          >
                            {copiedTicket ? (
                              <>
                                <Check className="size-3.5 shrink-0" strokeWidth={2} />
                                <span>已复制配对码</span>
                              </>
                            ) : (
                              <>
                                <Copy className="size-3.5 shrink-0" strokeWidth={1.75} />
                                <span>复制配对码</span>
                              </>
                            )}
                          </button>
                        </div>
                      </div>
                    ) : (
                      <div className="text-[11.5px] leading-4 text-zinc-400 dark:text-zinc-500">
                        {p2pState.enabled
                          ? '配对码 15 分钟内单次有效，使用后自动作废。'
                          : '请先在上方开启本机加密直连节点。'}
                      </div>
                    )}
                  </div>

                  {/* 右栏：连接其他设备 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-zinc-900/[0.025] dark:bg-white/[0.04] p-4">
                    <div className="space-y-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-zinc-900 dark:text-zinc-100">
                          连接其他设备
                        </div>
                        <p className="text-xs leading-5 text-zinc-500 dark:text-zinc-400">
                          粘贴对方的一次性配对码，自动校验公钥并建立端到端加密通道。
                        </p>
                      </div>

                      <div className="flex items-center gap-2">
                        <input
                          type="text"
                          value={incomingTicket}
                          disabled={!p2pState.enabled || acceptingTicket}
                          onChange={(e) => setIncomingTicket(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                              e.preventDefault()
                              void handleAcceptTicket()
                            }
                          }}
                          placeholder="粘贴对方生成的 sevo-peer:// 加密配对码…"
                          aria-label="粘贴对方生成的配对码"
                          className="h-8 min-w-0 flex-1 rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-white dark:bg-zinc-900 px-3 font-mono text-xs text-zinc-800 dark:text-zinc-200 shadow-[0_1px_2px_rgba(15,23,42,0.02)] placeholder:font-sans placeholder:text-zinc-400 dark:placeholder:text-zinc-500 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none disabled:cursor-not-allowed disabled:bg-zinc-100/70 dark:disabled:bg-zinc-800/70 disabled:opacity-60"
                        />

                        <button
                          type="button"
                          disabled={
                            !p2pState.enabled || acceptingTicket || !incomingTicket.trim()
                          }
                          onClick={() => void handleAcceptTicket()}
                          className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          {acceptingTicket ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
                          ) : (
                            <Link2 className="size-3.5 shrink-0" strokeWidth={1.8} />
                          )}
                          <span>{acceptingTicket ? '连接中…' : '连接配对'}</span>
                        </button>
                      </div>
                    </div>

                    <div className="text-[11.5px] leading-4 text-zinc-400 dark:text-zinc-500">
                      若同篇笔记在两台设备并发修改，将自动生成待审合并提案，不会直接覆盖正文。
                    </div>
                  </div>
                </div>
              </section>

              {/* 卡片 C：已信任设备列表 */}
              <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[14px]! text-zinc-900 dark:text-zinc-100">已信任设备</Subheading>
                    <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400">
                      {peers.length} 台
                    </span>
                  </div>

                  {peers.length > 0 && (
                    <span className="text-xs leading-none text-zinc-400 dark:text-zinc-500">
                      {peers.filter((p) => p.lanOnline).length > 0
                        ? `${peers.filter((p) => p.lanOnline).length} 台局域网在线`
                        : '点击单台设备可按需立即同步'}
                    </span>
                  )}
                </div>

                <div className="mt-3.5">
                  {peers.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/60 dark:bg-zinc-800/60 px-5 py-8 text-center text-xs leading-5 text-zinc-500 dark:text-zinc-400">
                      尚未绑定可信设备，在上方生成或粘贴一次性加密配对码即可建立端到端互信。
                    </div>
                  ) : (
                    <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-xl bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                      {peers.map(renderPeerRow)}
                    </ul>
                  )}
                </div>
              </section>
            </>
          )}
        </div>
      )}

      {/* 子面板 3：按项目隔离的协作共享 */}
      {activeSubTab === 'team' && teamState && (
        <div className="space-y-4">
          <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="flex flex-wrap items-start justify-between gap-4">
              <div className="min-w-0 flex-1 space-y-1.5">
                <div className="flex flex-wrap items-center gap-2">
                  <Subheading className="text-[14.5px]! text-zinc-900 dark:text-zinc-100">
                    项目协作
                  </Subheading>
                  <Badge color="sky" className="tabular-nums">
                    已同步 · {teamState.lastSyncedAt}
                  </Badge>
                  <Badge color="zinc" className="tabular-nums">
                    协作项目 {spaces.length} 个 · 共享笔记 {teamState.teamNoteCount} 篇
                  </Badge>
                </div>
                <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
                  选择项目开启共享，并邀请对应成员参与协作。
                </p>
              </div>

              <button
                type="button"
                disabled={teamBusy || anyPeerSyncing}
                onClick={onCheckTeamSync}
                className="inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-45"
              >
                <RefreshCw
                  className={clsx(
                    'size-3.5 shrink-0 text-zinc-500 dark:text-zinc-400',
                    (teamBusy || anyPeerSyncing) && 'animate-spin'
                  )}
                  strokeWidth={1.75}
                />
                <span>{teamBusy ? '同步中…' : '立即同步全部'}</span>
              </button>
            </div>

            {/* 开启新项目协作 */}
            <div className="mt-4 flex flex-wrap items-center gap-2 rounded-xl bg-zinc-900/[0.028] dark:bg-white/[0.04] p-3">
              <input
                type="text"
                list="sevo-project-space-choices"
                value={newSpaceProject}
                onChange={(e) => setNewSpaceProject(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    handleCreateSpace()
                  }
                }}
                placeholder="选择或输入项目名以开启协作…"
                className="h-8 min-w-[180px] flex-1 rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs text-zinc-900 dark:text-zinc-100 placeholder:text-zinc-400 dark:placeholder:text-zinc-500 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
              />
              <datalist id="sevo-project-space-choices">
                {allProjectChoices
                  .filter((p) => !spaces.some((s) => s.project === p))
                  .map((p) => (
                    <option key={p} value={p} />
                  ))}
              </datalist>

              <UiSelect
                ariaLabel="项目协作模式"
                size="default"
                value={newSpaceMode}
                onValueChange={(val) => setNewSpaceMode(val as ProjectSpaceMode)}
                options={[
                  { value: 'review', label: '审稿发布' },
                  { value: 'peer', label: '平等互信' },
                ]}
              />

              {newSpaceMode === 'review' && (
                <UiSelect
                  ariaLabel="本机项目角色"
                  size="default"
                  value={newSpaceRole}
                  onValueChange={(val) => setNewSpaceRole(val as ProjectSpaceRole)}
                  options={[
                    { value: 'maintainer', label: '本机：维护者' },
                    { value: 'member', label: '本机：协作者' },
                  ]}
                />
              )}

              <button
                type="button"
                disabled={teamBusy || !newSpaceProject.trim()}
                onClick={handleCreateSpace}
                className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
              >
                <Plus className="size-3.5 shrink-0" strokeWidth={2} />
                <span>开启项目协作</span>
              </button>
            </div>
          </section>

          {spaces.length === 0 ? (
            <section className="rounded-xl border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-white dark:bg-zinc-900 px-6 py-10 text-center text-xs leading-6 text-zinc-500 dark:text-zinc-400">
              还没有开启协作的项目，在上方选择一个项目即可开始。
            </section>
          ) : (
            <div className="space-y-3.5">
              {spaces.map((space) => {
                const spaceInbox = queuedItems.filter((item) => item.project === space.project)
                const spaceMembers = peers.filter(
                  (p) => p.role === 'team' && p.sharedProjects.includes(space.project)
                )
                const canPublish = space.mode === 'peer' || space.localRole === 'maintainer'
                const ticketInfo = spaceTicketMap[space.project]

                return (
                  <section
                    key={space.project}
                    className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-3.5"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div className="min-w-0 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <Subheading className="text-[14.5px]! text-zinc-900 dark:text-zinc-100">
                            {space.project}
                          </Subheading>
                          <Badge color={space.mode === 'peer' ? 'emerald' : 'sky'}>
                            {space.mode === 'peer' ? '平等互信' : '审稿发布'}
                          </Badge>
                          {space.mode === 'review' && (
                            <Badge color={space.localRole === 'maintainer' ? 'amber' : 'zinc'}>
                              {space.localRole === 'maintainer' ? '本机：维护者' : '本机：协作者'}
                            </Badge>
                          )}
                          <span className="text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
                            {space.sharedNoteCount} 篇共享 · {spaceMembers.length} 位协作成员
                          </span>
                        </div>
                        <p className="text-xs leading-5 text-zinc-500 dark:text-zinc-400">
                          {space.mode === 'peer'
                            ? '成员间直接双向同步，冲突时生成待审合并提案。'
                            : space.localRole === 'maintainer'
                              ? '成员投稿需由维护者确认后合入。'
                              : '自动获取共享更新，提交的笔记交由维护者合入。'}
                        </p>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        <UiSelect
                          ariaLabel={`${space.project} 协作模式`}
                          disabled={teamBusy}
                          size="xs"
                          className="bg-zinc-50/70 dark:bg-zinc-800/70"
                          value={space.mode}
                          onValueChange={(val) => {
                            const nextMode = val as ProjectSpaceMode
                            onUpsertProjectSpace(
                              space.project,
                              nextMode,
                              nextMode === 'peer' ? 'maintainer' : space.localRole
                            )
                          }}
                          options={[
                            { value: 'review', label: '审稿发布' },
                            { value: 'peer', label: '平等互信' },
                          ]}
                        />

                        {space.mode === 'review' && (
                          <UiSelect
                            ariaLabel={`${space.project} 本机角色`}
                            disabled={teamBusy}
                            size="xs"
                            className="bg-zinc-50/70 dark:bg-zinc-800/70"
                            value={space.localRole}
                            onValueChange={(val) =>
                              onUpsertProjectSpace(
                                space.project,
                                space.mode,
                                val as ProjectSpaceRole
                              )
                            }
                            options={[
                              { value: 'maintainer', label: '维护者' },
                              { value: 'member', label: '协作者' },
                            ]}
                          />
                        )}

                        <button
                          type="button"
                          disabled={pairingBusy || !p2pEnabled}
                          onClick={() =>
                            void handleGenerateSpaceInvite(
                              space,
                              space.mode === 'peer' ? 'maintainer' : 'member'
                            )
                          }
                          title={
                            p2pEnabled
                              ? `生成仅限「${space.project}」的加密协作邀请码`
                              : '请先在「加密直连 (E2EE)」开启互联开关'
                          }
                          className="inline-flex h-7 items-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-50 dark:hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          <KeyRound className="size-3.5 text-zinc-500 dark:text-zinc-400" strokeWidth={1.75} />
                          <span>邀请成员</span>
                        </button>

                        <button
                          type="button"
                          disabled={teamBusy}
                          onClick={() => onRemoveProjectSpace(space.project)}
                          title="退出该项目协作配置（保留本地已同步笔记）"
                          className="inline-flex h-7 items-center justify-center rounded-md px-1.5 text-zinc-400 dark:text-zinc-500 hover:bg-red-500/[0.08] hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
                        >
                          <Trash2 className="size-3.5" strokeWidth={1.75} />
                        </button>
                      </div>
                    </div>

                    {/* 已关联的本项目协作成员 */}
                    <div className="flex flex-wrap items-center gap-1.5 text-xs">
                      <span className="text-zinc-400 dark:text-zinc-500">协作成员：</span>
                      {spaceMembers.length === 0 ? (
                        <span className="text-zinc-400 dark:text-zinc-500">
                          暂无成员，点击右侧「邀请成员」生成邀请码
                        </span>
                      ) : (
                        spaceMembers.map((member) => (
                          <span
                            key={member.endpointId}
                            className="inline-flex items-center gap-1.5 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-2 py-0.5 text-[11.5px] font-medium text-zinc-700 dark:text-zinc-300"
                          >
                            {member.lanOnline && (
                              <span className="size-1.5 rounded-full bg-emerald-500" />
                            )}
                            <span>{member.deviceName}</span>
                          </span>
                        ))
                      )}
                    </div>

                    {/* 原地生成的本项目专属邀请码 */}
                    {ticketInfo && (
                      <div className="rounded-lg border border-zinc-200/80 dark:border-zinc-800/80 bg-zinc-50/80 dark:bg-zinc-800/80 p-3 space-y-2">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[11.5px] font-medium text-zinc-700 dark:text-zinc-300">
                            「{space.project}」邀请码（有效期至 {ticketInfo.expiresAt}）
                          </span>
                          <div className="flex items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() =>
                                void handleCopySpaceTicket(space.project, ticketInfo.ticket)
                              }
                              className="inline-flex h-6 items-center gap-1 rounded-md bg-zinc-800 px-2 text-[11.5px] font-medium text-white hover:bg-zinc-700"
                            >
                              {copiedSpaceProject === space.project ? (
                                <>
                                  <Check className="size-3" strokeWidth={2} />
                                  <span>已复制</span>
                                </>
                              ) : (
                                <>
                                  <Copy className="size-3" strokeWidth={1.8} />
                                  <span>复制邀请码</span>
                                </>
                              )}
                            </button>
                            <button
                              type="button"
                              onClick={() =>
                                setSpaceTicketMap((prev) => {
                                  const next = { ...prev }
                                  delete next[space.project]
                                  return next
                                })
                              }
                              className="inline-flex h-6 items-center rounded-md px-1 text-zinc-400 dark:text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-700 dark:hover:text-zinc-300"
                              aria-label="关闭邀请码"
                            >
                              <X className="size-3.5" strokeWidth={1.8} />
                            </button>
                          </div>
                        </div>
                        <div
                          title={ticketInfo.ticket}
                          className="truncate rounded-md bg-white dark:bg-zinc-900 px-2.5 py-1.5 font-mono text-[11px] text-zinc-700 dark:text-zinc-300 select-all"
                        >
                          {ticketInfo.ticket}
                        </div>
                      </div>
                    )}

                    {/* 本项目待审投稿队列 */}
                    {spaceInbox.length > 0 && (
                      <div className="space-y-2.5 border-t border-zinc-200/55 dark:border-zinc-800/55 pt-3.5">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-2">
                            <span className="text-xs font-medium text-zinc-800 dark:text-zinc-200">
                              待审投稿
                            </span>
                            <Badge color="amber" className="tabular-nums">
                              {spaceInbox.length} 条
                            </Badge>
                          </div>

                          {canPublish ? (
                            <button
                              type="button"
                              disabled={teamBusy}
                              onClick={() => onPublishRelease(space.project)}
                              className="inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-2.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                            >
                              <BadgeCheck className="size-3.5 shrink-0" strokeWidth={1.8} />
                              <span>全部通过发布 ({spaceInbox.length})</span>
                            </button>
                          ) : (
                            <span className="text-[11.5px] text-zinc-400 dark:text-zinc-500">
                              同步后将自动递交给项目维护者审阅
                            </span>
                          )}
                        </div>

                        <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 rounded-xl bg-zinc-900/[0.025] dark:bg-white/[0.04]">
                          {spaceInbox.map((item) => {
                            const isUpdate =
                              item.existingContent !== null && item.existingContent !== undefined
                            const diffStat = isUpdate
                              ? computeLineDiff(item.existingContent ?? '', item.content)
                              : null
                            const lineCount = item.content.trim()
                              ? item.content.split('\n').length
                              : 0
                            const preview = buildContentPreview(item.content)
                            return (
                              <li key={item.id} className="space-y-1.5 px-3.5 py-3">
                                <div className="flex flex-wrap items-center justify-between gap-2">
                                  <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                                    <Badge color={isUpdate ? 'sky' : 'emerald'}>
                                      {isUpdate
                                        ? `更新 v${item.existingVersion ?? 1}`
                                        : '新增笔记'}
                                    </Badge>
                                    <button
                                      type="button"
                                      onClick={() => openReviewItem(item)}
                                      className="truncate text-left text-[13px] font-medium text-zinc-900 dark:text-zinc-100 hover:underline"
                                    >
                                      {item.title}
                                    </button>
                                    <span className="font-mono text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">
                                      {isUpdate && diffStat ? (
                                        diffStat.hasChanges ? (
                                          <>
                                            <span className="text-red-600/80 dark:text-red-400/80">
                                              -{diffStat.removedCount}
                                            </span>
                                            <span className="mx-0.5 text-zinc-300 dark:text-zinc-600">/</span>
                                            <span className="text-emerald-700/85 dark:text-emerald-400/85">
                                              +{diffStat.addedCount} 行
                                            </span>
                                          </>
                                        ) : (
                                          '内容一致'
                                        )
                                      ) : (
                                        <span className="text-emerald-700/85 dark:text-emerald-400/85">
                                          +{lineCount} 行
                                        </span>
                                      )}
                                    </span>
                                  </div>

                                  <div className="flex shrink-0 items-center gap-1">
                                    <span className="mr-1.5 text-[11.5px] leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                                      {item.author} · {item.createdAt}
                                    </span>
                                    <button
                                      type="button"
                                      onClick={() => openReviewItem(item)}
                                      className="inline-flex h-6 items-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-[11.5px] font-medium text-zinc-700 dark:text-zinc-300 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100"
                                    >
                                      {isUpdate ? (
                                        <FileDiff className="size-3 text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
                                      ) : (
                                        <Eye className="size-3 text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
                                      )}
                                      <span>审阅</span>
                                    </button>
                                    {canPublish && (
                                      <button
                                        type="button"
                                        disabled={teamBusy}
                                        onClick={() => onPublishRelease(space.project, item.id)}
                                        className="inline-flex h-6 items-center gap-1 rounded-md bg-zinc-800 px-2 text-[11.5px] font-medium text-white hover:bg-zinc-700 disabled:opacity-45"
                                      >
                                        <Check className="size-3" strokeWidth={2.2} />
                                        <span>通过</span>
                                      </button>
                                    )}
                                    <button
                                      type="button"
                                      disabled={teamBusy}
                                      onClick={() => onDismissInboxItem(item.id)}
                                      className="inline-flex h-6 items-center rounded-md px-1.5 text-[11.5px] text-zinc-400 dark:text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60 hover:text-zinc-700 dark:hover:text-zinc-300 disabled:opacity-45"
                                    >
                                      忽略
                                    </button>
                                  </div>
                                </div>
                                {item.summary && (
                                  <p className="text-xs leading-5 text-pretty text-zinc-600 dark:text-zinc-400">
                                    {item.summary}
                                  </p>
                                )}
                                {preview && (
                                  <div
                                    onClick={() => openReviewItem(item)}
                                    className="cursor-pointer rounded-lg bg-white/85 dark:bg-zinc-900/85 px-3 py-1.5 text-[11.5px] leading-5 text-zinc-500 dark:text-zinc-400 line-clamp-2 transition-colors hover:bg-white dark:hover:bg-zinc-900 hover:text-zinc-700 dark:hover:text-zinc-300"
                                  >
                                    {preview}
                                  </div>
                                )}
                              </li>
                            )
                          })}
                        </ul>
                      </div>
                    )}
                  </section>
                )
              })}
            </div>
          )}
        </div>
      )}

      {/* 投稿审阅弹窗：支持全文 Markdown 预览、与现网共享笔记逐行 Diff、逐条切换与单独通过/忽略 */}
      <Dialog
        open={reviewingItem !== null}
        onClose={() => setReviewingInboxId(null)}
        size="3xl"
      >
        {reviewingItem && (
          <>
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0 flex-1 space-y-1">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge color="zinc">{reviewingItem.project}</Badge>
                  <Badge color={reviewingHasExisting ? 'sky' : 'emerald'}>
                    {reviewingHasExisting
                      ? `更新现有笔记 (v${reviewingItem.existingVersion ?? 1})`
                      : '新增共享笔记'}
                  </Badge>
                  <span className="text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
                    {reviewingItem.author} · {reviewingItem.createdAt}
                  </span>
                </div>
                <DialogTitle className="text-[16px]">
                  {reviewingItem.title}
                </DialogTitle>
                {reviewingHasExisting &&
                  reviewingItem.existingTitle &&
                  reviewingItem.existingTitle !== reviewingItem.title && (
                    <div className="text-xs text-zinc-500 dark:text-zinc-400">
                      原标题：<span className="line-through">{reviewingItem.existingTitle}</span>
                    </div>
                  )}
              </div>

              <div className="flex shrink-0 items-center gap-2">
                {reviewingHasExisting && (
                  <div
                    role="tablist"
                    aria-label="审阅视图模式"
                    className="inline-flex items-center rounded-lg bg-zinc-900/[0.05] dark:bg-white/[0.04] p-0.5"
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={reviewViewMode === 'diff'}
                      onClick={() => setReviewViewMode('diff')}
                      className={clsx(
                        'inline-flex h-7 items-center gap-1 rounded-md px-2.5 text-xs font-medium transition-colors',
                        reviewViewMode === 'diff'
                          ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                          : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      <FileDiff className="size-3.5" strokeWidth={1.75} />
                      <span>改动对比</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={reviewViewMode === 'preview'}
                      onClick={() => setReviewViewMode('preview')}
                      className={clsx(
                        'inline-flex h-7 items-center gap-1 rounded-md px-2.5 text-xs font-medium transition-colors',
                        reviewViewMode === 'preview'
                          ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                          : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                      )}
                    >
                      <FileText className="size-3.5" strokeWidth={1.75} />
                      <span>全文预览</span>
                    </button>
                  </div>
                )}

                <button
                  type="button"
                  onClick={() => setReviewingInboxId(null)}
                  className="inline-flex size-7 items-center justify-center rounded-lg text-zinc-400 dark:text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800 hover:text-zinc-700 dark:hover:text-zinc-300"
                  aria-label="关闭审阅窗口"
                >
                  <X className="size-4" strokeWidth={1.8} />
                </button>
              </div>
            </div>

            <DialogBody className="mt-4 space-y-3">
              {reviewingItem.summary && (
                <div className="rounded-lg bg-zinc-900/[0.03] dark:bg-white/[0.04] px-3.5 py-2.5 text-xs leading-5 text-zinc-600 dark:text-zinc-400">
                  <span className="font-medium text-zinc-700 dark:text-zinc-300">投稿说明：</span>
                  {reviewingItem.summary}
                </div>
              )}

              {reviewingHasExisting && reviewViewMode === 'diff' && reviewingDiff ? (
                <div className="overflow-hidden rounded-xl border border-zinc-200/75 dark:border-zinc-800/75 bg-white dark:bg-zinc-900">
                  <div className="flex items-center justify-between gap-2 border-b border-zinc-200/60 dark:border-zinc-800/60 bg-zinc-50/80 dark:bg-zinc-800/80 px-3.5 py-2 text-xs">
                    <span className="font-medium text-zinc-600 dark:text-zinc-400">
                      与当前共享版本（v{reviewingItem.existingVersion ?? 1}）逐行对比
                    </span>
                    <span className="font-mono text-[11.5px] tabular-nums">
                      {reviewingDiff.hasChanges ? (
                        <>
                          <span className="text-red-600 dark:text-red-400">-{reviewingDiff.removedCount} 行</span>
                          <span className="mx-1.5 text-zinc-300 dark:text-zinc-600">/</span>
                          <span className="text-emerald-700 dark:text-emerald-400">+{reviewingDiff.addedCount} 行</span>
                        </>
                      ) : (
                        <span className="text-zinc-400 dark:text-zinc-500">正文内容完全一致</span>
                      )}
                    </span>
                  </div>

                  {!reviewingDiff.hasChanges ? (
                    <div className="px-4 py-8 text-center text-xs text-zinc-500 dark:text-zinc-400">
                      本次投稿正文与当前共享笔记一致，可切换「全文预览」核对。
                    </div>
                  ) : (
                    <div className="max-h-[54vh] overflow-y-auto font-mono text-xs leading-5">
                      {reviewingDiff.lines.map((line, idx) => {
                        if (line.kind === 'hunk') {
                          return (
                            <div
                              key={idx}
                              className="border-y border-zinc-200/60 dark:border-zinc-800/60 bg-zinc-50 dark:bg-zinc-800 px-3.5 py-1 text-center text-[11px] text-zinc-400 dark:text-zinc-500"
                            >
                              {line.text}
                            </div>
                          )
                        }
                        return (
                          <div
                            key={idx}
                            className={clsx(
                              'flex items-start px-3 py-0.5',
                              line.kind === 'add' && 'bg-emerald-50/65 dark:bg-emerald-950/50/65 text-emerald-950 dark:text-emerald-300',
                              line.kind === 'remove' && 'bg-red-50/65 dark:bg-red-950/50/65 text-red-900 dark:text-red-400',
                              line.kind === 'context' && 'text-zinc-600 dark:text-zinc-400'
                            )}
                          >
                            <span className="w-8 shrink-0 select-none pr-2 text-right text-[10.5px] tabular-nums text-zinc-400 dark:text-zinc-500">
                              {line.oldLine ?? ''}
                            </span>
                            <span className="w-8 shrink-0 select-none pr-2 text-right text-[10.5px] tabular-nums text-zinc-400 dark:text-zinc-500">
                              {line.newLine ?? ''}
                            </span>
                            <span className="w-4 shrink-0 select-none font-semibold opacity-70">
                              {line.kind === 'add' ? '+' : line.kind === 'remove' ? '-' : ' '}
                            </span>
                            <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">
                              {line.text || ' '}
                            </span>
                          </div>
                        )
                      })}
                    </div>
                  )}
                </div>
              ) : (
                <div className="max-h-[56vh] overflow-y-auto rounded-xl border border-zinc-200/75 dark:border-zinc-800/75 bg-white dark:bg-zinc-900 px-5 py-4">
                  <MarkdownViewer content={reviewingItem.content} />
                </div>
              )}
            </DialogBody>

            <DialogActions className="flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-1.5">
                {reviewingProjectQueue.length > 1 && (
                  <>
                    <button
                      type="button"
                      disabled={reviewingIndex <= 0}
                      onClick={() => openReviewItem(reviewingProjectQueue[reviewingIndex - 1])}
                      className="inline-flex h-7 items-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-xs text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
                    >
                      <ChevronLeft className="size-3.5" strokeWidth={1.8} />
                      <span>上一条</span>
                    </button>
                    <span className="px-1 text-xs tabular-nums text-zinc-400 dark:text-zinc-500">
                      {reviewingIndex + 1} / {reviewingProjectQueue.length}
                    </span>
                    <button
                      type="button"
                      disabled={
                        reviewingIndex < 0 || reviewingIndex >= reviewingProjectQueue.length - 1
                      }
                      onClick={() => openReviewItem(reviewingProjectQueue[reviewingIndex + 1])}
                      className="inline-flex h-7 items-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2 text-xs text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
                    >
                      <span>下一条</span>
                      <ChevronRight className="size-3.5" strokeWidth={1.8} />
                    </button>
                  </>
                )}
              </div>

              <div className="flex items-center gap-2">
                {canPublishReviewing ? (
                  <>
                    <button
                      type="button"
                      disabled={teamBusy}
                      onClick={() => {
                        const target = reviewingItem
                        advanceAfterReviewAction(target)
                        onDismissInboxItem(target.id)
                      }}
                      className="inline-flex h-8 items-center rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-3 text-xs font-medium text-zinc-600 dark:text-zinc-400 hover:border-zinc-300 dark:hover:border-zinc-700 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
                    >
                      忽略此条
                    </button>
                    <button
                      type="button"
                      disabled={teamBusy}
                      onClick={() => {
                        const target = reviewingItem
                        advanceAfterReviewAction(target)
                        onPublishRelease(target.project, target.id)
                      }}
                      className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-zinc-800 px-3.5 text-xs font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:bg-zinc-700 disabled:opacity-45"
                    >
                      <BadgeCheck className="size-3.5" strokeWidth={1.8} />
                      <span>通过并合入</span>
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    onClick={() => setReviewingInboxId(null)}
                    className="inline-flex h-8 items-center rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-3 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-50 dark:hover:bg-zinc-800"
                  >
                    关闭
                  </button>
                )}
              </div>
            </DialogActions>
          </>
        )}
      </Dialog>
    </div>
  )
}
