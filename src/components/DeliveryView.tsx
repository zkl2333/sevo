import { useEffect, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  ArrowRight,
  BadgeCheck,
  BookOpen,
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
  LogOut,
  Pencil,
  Pin,
  Plug,
  Plus,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  UserMinus,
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
import { MarkdownViewer } from './MarkdownViewer'
import { AgentHubPanel } from './AgentHubPanel'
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
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'

export type DeliverySubTab = 'agents' | 'skills' | 'p2p' | 'team'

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
  onOpenKnowledge: (project?: string) => void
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
  onPublishRelease,
  onUpdateP2pSettings,
  onCreatePairingTicket,
  onUpdatePeerProjects,
  onAcceptPairingTicket,
  onSyncPeer,
  onSyncAllPeers,
  onRemovePeer,
  onOpenKnowledge,
  onNotify,
}: DeliveryViewProps) {
  const [copiedSkillsDir, setCopiedSkillsDir] = useState(false)
  const [copiedEndpointId, setCopiedEndpointId] = useState(false)
  const [copiedTicket, setCopiedTicket] = useState(false)
  const [editingName, setEditingName] = useState(false)
  const [nameDraft, setNameDraft] = useState('')
  const [pairingTicket, setPairingTicket] = useState<PairingTicketInfo | null>(null)
  const [incomingDeviceTicket, setIncomingDeviceTicket] = useState('')
  const [incomingShareTicket, setIncomingShareTicket] = useState('')
  const [newSpaceProject, setNewSpaceProject] = useState('')
  const [spaceTicketMap, setSpaceTicketMap] = useState<Record<string, PairingTicketInfo>>({})
  const [spaceInviteRoleMap, setSpaceInviteRoleMap] = useState<Record<string, ProjectSpaceRole>>({})
  const [copiedSpaceProject, setCopiedSpaceProject] = useState<string | null>(null)
  const [leavingSpaceProject, setLeavingSpaceProject] = useState<string | null>(null)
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

  const peers = p2pState?.peers ?? []
  const personalPeers = peers.filter((p) => p.role === 'personal')
  const sharePeers = peers.filter((p) => p.role === 'team')
  const activeSpaceNames = new Set(spaces.map((s) => s.project))
  const orphanSharePeers = sharePeers.filter(
    (peer) => !peer.sharedProjects.some((proj) => activeSpaceNames.has(proj))
  )

  const p2pEnabled = p2pState?.enabled ?? false
  const canSyncAllPeers = p2pEnabled && peers.length > 0
  const anyPeerSyncing = syncingAllPeers || syncingPeerId !== null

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

  const unsharedProjectChoices = Array.from(
    new Set([...projects, ...peers.flatMap((p) => p.sharedProjects)])
  ).filter((p) => p.trim().length > 0 && !activeSpaceNames.has(p))

  const handleCreateSpace = () => {
    const target = newSpaceProject.trim()
    if (!target) {
      onNotify('请先选择或输入要开启共享的项目名', 'info')
      return
    }
    // 默认采用最轻量的「平等互信」模式，开启后可在卡片内按需切换审稿发布
    onUpsertProjectSpace(target, 'peer', 'maintainer')
    setNewSpaceProject('')
  }

  const handleGenerateSpaceInvite = async (
    space: ProjectSpaceView,
    roleForInvitee: ProjectSpaceRole
  ) => {
    if (!p2pEnabled) {
      onNotify('请先点击上方「立即开启互联」启用端到端加密通道', 'info')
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
      onNotify(`已复制项目「${project}」共享邀请码`, 'success')
      window.setTimeout(() => {
        setCopiedSpaceProject((curr) => (curr === project ? null : curr))
      }, 2000)
    } else {
      onNotify('复制邀请码失败，请手动选中复制', 'error')
    }
  }

  const handleRemoveMemberFromSpace = async (member: TrustedPeerView, project: string) => {
    const remaining = member.sharedProjects.filter((p) => p !== project)
    if (remaining.length === 0) {
      await onRemovePeer(member.endpointId)
    } else {
      await onUpdatePeerProjects(member.endpointId, remaining)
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
      onNotify('已复制本机完整公钥指纹', 'success')
      if (endpointCopyTimerRef.current !== null) {
        window.clearTimeout(endpointCopyTimerRef.current)
      }
      endpointCopyTimerRef.current = window.setTimeout(() => {
        setCopiedEndpointId(false)
        endpointCopyTimerRef.current = null
      }, 2000)
    } else {
      onNotify('复制公钥指纹失败，请稍后重试', 'error')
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

  const handleGeneratePersonalTicket = async () => {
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
      onNotify('已复制我的设备配对码', 'success')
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

  const handleAcceptDeviceTicket = async () => {
    const trimmed = incomingDeviceTicket.trim()
    if (!trimmed) {
      onNotify('请先粘贴对方生成的 sevo-peer:// 配对码', 'info')
      return
    }
    const res = await onAcceptPairingTicket(trimmed)
    if (res) {
      setIncomingDeviceTicket('')
    }
  }

  const handleAcceptShareTicket = async () => {
    const trimmed = incomingShareTicket.trim()
    if (!trimmed) {
      onNotify('请先粘贴对方发来的 sevo-peer:// 共享邀请码', 'info')
      return
    }
    const res = await onAcceptPairingTicket(trimmed)
    if (res) {
      setIncomingShareTicket('')
    }
  }

  const handleEnableP2pInline = async () => {
    if (!p2pState) return
    await onUpdateP2pSettings(true, p2pState.lanOnly, p2pState.deviceName)
  }

  const renderPersonalPeerRow = (peer: TrustedPeerView) => {
    const isSyncingThis = syncingPeerId === peer.endpointId || syncingAllPeers
    const isRemovingThis = removingPeerId === peer.endpointId

    return (
      <li
        key={peer.endpointId}
        className="px-4 py-3 transition-colors duration-150 hover:bg-accent"
      >
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="truncate text-[13.5px] leading-snug font-medium text-foreground">
                {peer.deviceName}
              </span>
              <Badge tone="sky">我的设备</Badge>
              {peer.lanOnline && (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/12 px-2 py-[3.5px] text-[11px] leading-none font-medium text-emerald-700 dark:text-emerald-400">
                  <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                  <span>局域网在线</span>
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px] leading-4 text-muted-foreground">
              <span className="font-mono" title={peer.endpointId}>
                ID {peer.shortId}
              </span>
              <span className="tabular-nums">上次同步：{peer.lastSyncedAt || '尚未同步'}</span>
              {peer.lastSyncStatus && (
                <span className="truncate">{peer.lastSyncStatus}</span>
              )}
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              disabled={!p2pEnabled || anyPeerSyncing || isRemovingThis}
              onClick={() => void onSyncPeer(peer.endpointId)}
              className="inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-40"
            >
              <RefreshCw
                className={clsx('size-3.5 shrink-0', isSyncingThis && 'animate-spin text-foreground')}
                strokeWidth={1.75}
              />
              <span>{isSyncingThis ? '同步中…' : '立即同步'}</span>
            </button>

            <button
              type="button"
              disabled={isRemovingThis || isSyncingThis}
              onClick={() => void onRemovePeer(peer.endpointId)}
              className="inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400 disabled:cursor-not-allowed disabled:opacity-40"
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
      </li>
    )
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>分发与同步</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            统一接管本机 Agent 的 Hook、记忆与 MCP 配置，或将知识分发到全局 Skills、我的多台设备与项目共享空间。
          </p>
        </div>

        {canSyncAllPeers && (
          <Button
            variant="default"
            disabled={anyPeerSyncing}
            onClick={() => void onSyncAllPeers()}
          >
            <RefreshCw
              className={clsx('size-3.5 shrink-0', syncingAllPeers && 'animate-spin')}
              strokeWidth={1.8}
            />
            <span>{syncingAllPeers ? '正在同步…' : '同步全部连接'}</span>
          </Button>
        )}
      </header>

      {/* 顶部紧凑分段切换器（3 子面板） */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="分发与同步子面板"
          className="inline-flex items-center rounded-lg bg-muted p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'agents'}
            onClick={() => onSubTabChange('agents')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'agents'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Plug className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>Agent 接入中心</span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'skills'}
            onClick={() => onSubTabChange('skills')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'skills'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Layers className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>本机全局 Skills</span>
            {syncedSkillCount > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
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
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'p2p'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <ShieldCheck className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>我的设备</span>
            {personalPeers.length > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {personalPeers.length}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'team'}
            onClick={() => onSubTabChange('team')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'team'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Users className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目共享</span>
            {queuedItems.length > 0 ? (
              <span className="inline-flex items-center justify-center rounded bg-amber-500/20 px-1 py-0.5 text-[10.5px] leading-none font-medium tabular-nums text-amber-800 dark:text-amber-300">
                {queuedItems.length}
              </span>
            ) : spaces.length > 0 ? (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {spaces.length}
              </span>
            ) : null}
          </button>
        </div>

        {activeSubTab === 'skills' && skillSyncState?.lastSyncedAt && (
          <span className="text-xs leading-none tabular-nums text-muted-foreground">
            上次同步：{skillSyncState.lastSyncedAt}
          </span>
        )}
      </div>

      {/* 子面板 0：统一 Agent 接入中心（Hook + 记忆接管 + MCP 注册表） */}
      {activeSubTab === 'agents' && <AgentHubPanel onNotify={onNotify} />}

      {/* 子面板 1：本机全局 Skills */}
      {activeSubTab === 'skills' && (
        <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1 space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Subheading className="text-[14.5px]">本机全局 Skills</Subheading>
                {skillsEnabled ? (
                  <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/12 px-2 py-[3.5px] text-[11.5px] leading-none font-medium tabular-nums text-emerald-700 dark:text-emerald-400">
                    <span
                      className="size-1.5 shrink-0 rounded-full bg-emerald-500"
                      aria-hidden="true"
                    />
                    <span>自动同步中 · {syncedSkillCount} 项</span>
                  </span>
                ) : (
                  <Badge tone="zinc">已暂停</Badge>
                )}
              </div>

              <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
                为每个有笔记的项目自动生成标准{' '}
                <code className="font-mono text-[12px] text-foreground/85">SKILL.md</code> 到{' '}
                <code className="font-mono text-[12px] text-foreground/85">~/.agents/skills/</code>
                ，各 AI 编程工具进入对应仓库时可自动识别加载，不污染业务代码仓。
              </p>

              {(skillSyncState?.skillsDir || skillSyncState?.lastSyncedAt) && (
                <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-0.5 text-[11.5px] leading-4 text-muted-foreground">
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
                className="inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-45"
              >
                <RefreshCw
                  className={clsx('size-3.5 shrink-0', skillSyncBusy && 'animate-spin')}
                  strokeWidth={1.75}
                />
                <span>{skillSyncBusy ? '同步中…' : '立即同步'}</span>
              </button>

              <button
                type="button"
                disabled={!skillSyncState?.skillsDir}
                onClick={() => void handleOpenSkillsDir()}
                className="inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-45"
              >
                {copiedSkillsDir ? (
                  <>
                    <Check className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                    <span>已复制路径</span>
                  </>
                ) : (
                  <>
                    <FolderOpen className="size-3.5 shrink-0" strokeWidth={1.75} />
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
              <div className="rounded-xl border border-dashed border-border bg-muted/60 px-4 py-7 text-center text-xs text-muted-foreground">
                暂无已生成的本机全局 Skills，新增或导入项目笔记后将自动生成对应目录。
              </div>
            ) : (
              <ul className="divide-y divide-border rounded-xl bg-muted/60">
                {skillItems.map((item) => (
                  <li
                    key={`${item.project}-${item.skillName}`}
                    className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                  >
                    <div className="min-w-0">
                      <div className="truncate text-[13px] leading-5 font-medium text-foreground">
                        {item.project}
                      </div>
                      <div
                        className="truncate font-mono text-[11px] leading-4 text-muted-foreground"
                        title={item.skillFilePath}
                      >
                        {item.skillName}
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-2.5">
                      {item.pinnedCount > 0 && (
                        <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-amber-500/12 px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-amber-800 dark:text-amber-300">
                          <Pin
                            className="size-2.5 shrink-0 fill-amber-600/25 text-amber-700 dark:text-amber-400"
                            strokeWidth={2}
                          />
                          <span>{item.pinnedCount} 置顶</span>
                        </span>
                      )}
                      <span className="text-xs leading-none tabular-nums text-muted-foreground">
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

      {/* 子面板 2：我的设备（专注个人多设备加密直连） */}
      {activeSubTab === 'p2p' && (
        <div className="space-y-4">
          {!p2pState ? (
            <div className="flex items-center justify-center gap-2 rounded-xl border border-border bg-card py-12 text-xs text-muted-foreground shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
              <span>正在读取本机加密直连状态…</span>
            </div>
          ) : (
            <>
              {/* 卡片 A：本机端到端加密节点状态 */}
              <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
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
                            className="h-7 w-48 rounded-lg border border-border bg-card px-2.5 text-[13px] font-medium text-foreground focus:border-ring focus:outline-none"
                          />
                          <Button
                            size="xs"
                            variant="default"
                            disabled={p2pSettingsBusy}
                            onClick={() => void handleSubmitRename()}
                          >
                            <Check className="size-3 shrink-0" strokeWidth={2} />
                            <span>保存</span>
                          </Button>
                          <Button
                            size="xs"
                            variant="ghost"
                            disabled={p2pSettingsBusy}
                            onClick={handleCancelRename}
                          >
                            <X className="size-3 shrink-0" strokeWidth={2} />
                            <span>取消</span>
                          </Button>
                        </div>
                      ) : (
                        <>
                          <Subheading className="text-[14.5px]">{p2pState.deviceName}</Subheading>
                          <button
                            type="button"
                            disabled={p2pSettingsBusy}
                            onClick={handleStartRename}
                            className="inline-flex h-6 cursor-pointer items-center justify-center gap-1 rounded-md px-1.5 text-[11.5px] leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground disabled:opacity-45"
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
                            className="inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-md bg-emerald-500/12 px-2 py-[3.5px] text-[11.5px] leading-none font-medium text-emerald-700 transition-colors duration-150 hover:bg-emerald-500/18 dark:text-emerald-400"
                          >
                            <span
                              className="size-1.5 shrink-0 rounded-full bg-emerald-500"
                              aria-hidden="true"
                            />
                            <span>
                              加密通道就绪 · <span className="font-mono">{p2pState.shortId}</span>
                            </span>
                            {copiedEndpointId ? (
                              <Check className="size-3 shrink-0" strokeWidth={2} />
                            ) : (
                              <Copy className="size-3 shrink-0 opacity-65" strokeWidth={1.75} />
                            )}
                          </button>

                          <span
                            title="所有同步内容均在设备间通过端到端加密（E2EE）传输，身份私钥仅保存在本机"
                            className="inline-flex items-center justify-center gap-1 rounded-md bg-secondary px-2 py-[3.5px] text-[11px] leading-none font-medium text-muted-foreground"
                          >
                            <ShieldCheck
                              className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400"
                              strokeWidth={1.9}
                            />
                            <span>E2EE · 私钥仅存本机</span>
                          </span>
                        </>
                      ) : (
                        <Badge tone="zinc">已关闭</Badge>
                      )}
                    </div>

                    <p className="text-[12.5px] leading-5 text-pretty text-muted-foreground">
                      {!p2pState.enabled
                        ? '端到端加密直连已关闭；开启后可在个人多台设备与项目共享成员间直接加密同步，不经过第三方云存储。'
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
                        'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-full px-2.5 text-xs leading-none font-medium transition-[background-color,color] duration-150 disabled:cursor-not-allowed disabled:opacity-40',
                        p2pState.lanOnly
                          ? 'bg-secondary text-foreground hover:bg-accent'
                          : 'bg-muted text-muted-foreground hover:bg-accent hover:text-foreground'
                      )}
                    >
                      {p2pState.lanOnly ? (
                        <Wifi className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
                      ) : (
                        <Globe className="size-3.5 shrink-0" strokeWidth={1.75} />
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

              {/* 卡片 B：绑定我的另一台设备 */}
              <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="space-y-0.5">
                    <Subheading className="text-[14px]">绑定我的另一台设备</Subheading>
                    <p className="text-xs leading-5 text-pretty text-muted-foreground">
                      用于同步你自己的全部个人笔记与整理习惯；如需邀请他人共享单个项目，请前往「项目共享」。
                    </p>
                  </div>
                </div>

                <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
                  {/* 左栏：生成我的设备配对码 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-muted/60 p-4">
                    <div className="flex items-start justify-between gap-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-foreground">
                          在此设备生成配对码
                        </div>
                        <p className="text-xs leading-5 text-muted-foreground">
                          生成一次性加密配对码，在你的另一台电脑上粘贴即可互信。
                        </p>
                      </div>

                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!p2pState.enabled || pairingBusy}
                        onClick={() => void handleGeneratePersonalTicket()}
                      >
                        {pairingBusy ? (
                          <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                        ) : (
                          <KeyRound className="size-3.5 shrink-0" strokeWidth={1.75} />
                        )}
                        <span>
                          {pairingBusy ? '生成中…' : pairingTicket ? '重新生成' : '生成配对码'}
                        </span>
                      </Button>
                    </div>

                    {pairingTicket ? (
                      <div className="space-y-2 pt-0.5">
                        <div
                          title={pairingTicket.ticket}
                          className="truncate rounded-lg border border-border bg-card px-3 py-2 font-mono text-[11.5px] leading-5 text-foreground/85 select-all"
                        >
                          {pairingTicket.ticket}
                        </div>

                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[11px] leading-none tabular-nums text-muted-foreground">
                            我的设备 · 有效期至 {pairingTicket.expiresAt}
                          </span>

                          <Button
                            size="xs"
                            variant="default"
                            onClick={() => void handleCopyTicket()}
                          >
                            {copiedTicket ? (
                              <>
                                <Check className="size-3.5 shrink-0" strokeWidth={2} />
                                <span>已复制</span>
                              </>
                            ) : (
                              <>
                                <Copy className="size-3.5 shrink-0" strokeWidth={1.75} />
                                <span>复制配对码</span>
                              </>
                            )}
                          </Button>
                        </div>
                      </div>
                    ) : (
                      <div className="text-[11.5px] leading-4 text-muted-foreground">
                        {p2pState.enabled
                          ? '配对码 15 分钟内单次有效，使用后自动作废。'
                          : '请先在上方开启本机加密直连开关。'}
                      </div>
                    )}
                  </div>

                  {/* 右栏：连接我的另一台设备 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-muted/60 p-4">
                    <div className="space-y-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-foreground">
                          输入配对码连接设备
                        </div>
                        <p className="text-xs leading-5 text-muted-foreground">
                          粘贴另一台电脑生成的配对码，自动校验公钥并立即同步。
                        </p>
                      </div>

                      <div className="flex items-center gap-2">
                        <input
                          type="text"
                          value={incomingDeviceTicket}
                          disabled={!p2pState.enabled || acceptingTicket}
                          onChange={(e) => setIncomingDeviceTicket(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                              e.preventDefault()
                              void handleAcceptDeviceTicket()
                            }
                          }}
                          placeholder="粘贴 sevo-peer:// 加密配对码…"
                          aria-label="粘贴另一台设备生成的配对码"
                          className="h-8 min-w-0 flex-1 rounded-lg border border-border bg-card px-3 font-mono text-xs text-foreground placeholder:font-sans placeholder:text-muted-foreground/75 focus:border-ring focus:outline-none disabled:cursor-not-allowed disabled:opacity-55"
                        />

                        <Button
                          variant="default"
                          size="sm"
                          disabled={
                            !p2pState.enabled || acceptingTicket || !incomingDeviceTicket.trim()
                          }
                          onClick={() => void handleAcceptDeviceTicket()}
                        >
                          {acceptingTicket ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
                          ) : (
                            <Link2 className="size-3.5 shrink-0" strokeWidth={1.8} />
                          )}
                          <span>{acceptingTicket ? '连接中…' : '连接配对'}</span>
                        </Button>
                      </div>
                    </div>

                    <div className="text-[11.5px] leading-4 text-muted-foreground">
                      若同篇笔记在两台设备并发修改，将自动生成待审合并提案，不会直接覆盖正文。
                    </div>
                  </div>
                </div>
              </section>

              {/* 卡片 C：我的已绑定设备 */}
              <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[14px]">已绑定的个人设备</Subheading>
                    <Badge tone="zinc" className="tabular-nums">
                      {personalPeers.length} 台
                    </Badge>
                  </div>

                  {personalPeers.length > 0 && (
                    <span className="text-xs leading-none text-muted-foreground">
                      {personalPeers.filter((p) => p.lanOnline).length > 0
                        ? `${personalPeers.filter((p) => p.lanOnline).length} 台局域网在线`
                        : '点击单台设备可按需立即同步'}
                    </span>
                  )}
                </div>

                <div className="mt-3.5">
                  {personalPeers.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-border bg-muted/60 px-5 py-8 text-center text-xs leading-5 text-muted-foreground">
                      尚未绑定其他个人设备，在上方生成或粘贴配对码即可在多台电脑间加密同步。
                    </div>
                  ) : (
                    <ul className="divide-y divide-border rounded-xl bg-muted/60">
                      {personalPeers.map(renderPersonalPeerRow)}
                    </ul>
                  )}
                </div>
              </section>
            </>
          )}
        </div>
      )}

      {/* 子面板 3：项目共享（开启、加入、成员管理、邀请、投稿审阅一站闭环） */}
      {activeSubTab === 'team' && teamState && (
        <div className="space-y-4">
          {/* 本机 E2EE 关闭时的就地一键开启条 */}
          {p2pState && !p2pState.enabled && (
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-amber-500/25 bg-amber-500/10 px-4 py-3 text-xs text-amber-800 dark:text-amber-300">
              <div className="flex items-center gap-2">
                <ShieldAlert className="size-4 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.9} />
                <span>本机加密直连尚未开启，开启后才能邀请共享成员、加入他人项目或同步更新。</span>
              </div>
              <Button
                size="xs"
                variant="default"
                disabled={p2pSettingsBusy}
                onClick={() => void handleEnableP2pInline()}
              >
                {p2pSettingsBusy ? '开启中…' : '立即开启互联'}
              </Button>
            </div>
          )}

          {/* 顶部卡片：开启新项目共享 + 原地粘贴邀请码加入 */}
          <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0 flex-1 space-y-1.5">
                <div className="flex flex-wrap items-center gap-2">
                  <Subheading className="text-[14.5px]">项目共享</Subheading>
                  <Badge tone="sky" className="tabular-nums">
                    已同步 · {teamState.lastSyncedAt}
                  </Badge>
                  <Badge tone="zinc" className="tabular-nums">
                    共享项目 {spaces.length} 个 · 共享笔记 {teamState.teamNoteCount} 篇
                  </Badge>
                </div>
                <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
                  按项目与同事加密共享经验笔记，不影响各自的个人笔记。
                </p>
              </div>
            </div>

            <div className="mt-4 grid grid-cols-1 gap-3.5 lg:grid-cols-2">
              {/* 左：开启新项目共享（默认平等互信，一步到位） */}
              <div className="space-y-2.5 rounded-xl bg-muted/60 p-3.5">
                <div className="space-y-0.5">
                  <div className="text-xs font-medium text-foreground">开启项目共享</div>
                  <p className="text-[11.5px] leading-4 text-muted-foreground">
                    默认「平等互信」直接双向同步，开启后可在卡片内按需切换审稿发布。
                  </p>
                </div>

                <div className="flex items-center gap-2">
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
                    placeholder="选择或输入项目名…"
                    aria-label="要开启共享的项目名"
                    className="h-8 min-w-0 flex-1 rounded-lg border border-border bg-card px-2.5 text-xs text-foreground placeholder:text-muted-foreground/75 focus:border-ring focus:outline-none"
                  />
                  <datalist id="sevo-project-space-choices">
                    {unsharedProjectChoices.map((p) => (
                      <option key={p} value={p} />
                    ))}
                  </datalist>

                  <Button
                    variant="default"
                    size="sm"
                    disabled={teamBusy || !newSpaceProject.trim()}
                    onClick={handleCreateSpace}
                  >
                    <Plus className="size-3.5 shrink-0" strokeWidth={2} />
                    <span>开启共享</span>
                  </Button>
                </div>

                {unsharedProjectChoices.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                    <span className="text-[11px] text-muted-foreground">快捷选择：</span>
                    {unsharedProjectChoices.slice(0, 5).map((proj) => (
                      <button
                        key={proj}
                        type="button"
                        disabled={teamBusy}
                        onClick={() => setNewSpaceProject(proj)}
                        className="inline-flex h-5.5 cursor-pointer items-center rounded-md border border-border bg-card px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:border-foreground/20 hover:text-foreground disabled:opacity-45"
                      >
                        {proj}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {/* 右：原地粘贴邀请码加入他人的共享项目 */}
              <div className="space-y-2.5 rounded-xl bg-muted/60 p-3.5">
                <div className="space-y-0.5">
                  <div className="text-xs font-medium text-foreground">加入共享项目</div>
                  <p className="text-[11.5px] leading-4 text-muted-foreground">
                    粘贴对方发来的项目共享邀请码，自动建立加密连接并拉取共享笔记。
                  </p>
                </div>

                <div className="flex items-center gap-2">
                  <input
                    type="text"
                    value={incomingShareTicket}
                    disabled={!p2pEnabled || acceptingTicket}
                    onChange={(e) => setIncomingShareTicket(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault()
                        void handleAcceptShareTicket()
                      }
                    }}
                    placeholder="粘贴 sevo-peer:// 共享邀请码…"
                    aria-label="粘贴项目共享邀请码"
                    className="h-8 min-w-0 flex-1 rounded-lg border border-border bg-card px-2.5 font-mono text-xs text-foreground placeholder:font-sans placeholder:text-muted-foreground/75 focus:border-ring focus:outline-none disabled:cursor-not-allowed disabled:opacity-55"
                  />

                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!p2pEnabled || acceptingTicket || !incomingShareTicket.trim()}
                    onClick={() => void handleAcceptShareTicket()}
                  >
                    {acceptingTicket ? (
                      <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
                    ) : (
                      <Link2 className="size-3.5 shrink-0" strokeWidth={1.8} />
                    )}
                    <span>{acceptingTicket ? '加入中…' : '加入项目'}</span>
                  </Button>
                </div>
              </div>
            </div>
          </section>

          {/* 已开启的共享项目卡片列表 */}
          {spaces.length === 0 ? (
            <section className="rounded-xl border border-dashed border-border bg-card px-6 py-10 text-center text-xs leading-6 text-muted-foreground">
              还没有开启共享的项目。在上方选一个项目点击「开启共享」，或直接粘贴同事发来的邀请码加入。
            </section>
          ) : (
            <div className="space-y-3.5">
              {spaces.map((space) => {
                const spaceInbox = queuedItems.filter((item) => item.project === space.project)
                const spaceMembers = sharePeers.filter((p) =>
                  p.sharedProjects.includes(space.project)
                )
                const canPublish = space.mode === 'peer' || space.localRole === 'maintainer'
                const ticketInfo = spaceTicketMap[space.project]
                const inviteeRoleForSpace: ProjectSpaceRole =
                  spaceInviteRoleMap[space.project] ?? 'member'

                return (
                  <section
                    key={space.project}
                    className="space-y-3.5 rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                  >
                    {/* 卡片头部：项目名、状态、共享笔记入口、模式切换与邀请 */}
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div className="min-w-0 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <Subheading className="text-[14.5px]">{space.project}</Subheading>
                          <Badge tone={space.mode === 'peer' ? 'emerald' : 'sky'}>
                            {space.mode === 'peer' ? '平等互信' : '审稿发布'}
                          </Badge>
                          {space.mode === 'review' && (
                            <Badge tone={space.localRole === 'maintainer' ? 'amber' : 'zinc'}>
                              {space.localRole === 'maintainer' ? '本机：维护者' : '本机：协作者'}
                            </Badge>
                          )}
                          <button
                            type="button"
                            onClick={() => onOpenKnowledge(space.project)}
                            className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-xs tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            title={`在知识库中查看「${space.project}」的笔记`}
                          >
                            <BookOpen className="size-3 shrink-0" strokeWidth={1.75} />
                            <span>{space.sharedNoteCount} 篇共享笔记</span>
                          </button>
                        </div>
                        <p className="text-xs leading-5 text-muted-foreground">
                          {space.mode === 'peer'
                            ? '成员间直接双向同步，同篇并发冲突时自动生成待审合并提案。'
                            : space.localRole === 'maintainer'
                              ? '成员投稿需经维护者确认后合入共享副本。'
                              : '自动接收最新共享副本，本地提交的笔记交由维护者合入。'}
                        </p>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        <UiSelect
                          ariaLabel={`${space.project} 共享模式`}
                          disabled={teamBusy}
                          size="xs"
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
                            { value: 'peer', label: '平等互信' },
                            { value: 'review', label: '审稿发布' },
                          ]}
                        />

                        {space.mode === 'review' && (
                          <UiSelect
                            ariaLabel={`${space.project} 本机角色`}
                            disabled={teamBusy}
                            size="xs"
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

                        {space.mode === 'review' && (
                          <UiSelect
                            ariaLabel={`邀请加入 ${space.project} 的对方角色`}
                            disabled={pairingBusy || !p2pEnabled}
                            size="xs"
                            value={inviteeRoleForSpace}
                            onValueChange={(val) =>
                              setSpaceInviteRoleMap((prev) => ({
                                ...prev,
                                [space.project]: val as ProjectSpaceRole,
                              }))
                            }
                            options={[
                              { value: 'member', label: '邀为协作者' },
                              { value: 'maintainer', label: '邀为维护者' },
                            ]}
                          />
                        )}

                        <Button
                          variant="outline"
                          size="xs"
                          disabled={pairingBusy || !p2pEnabled}
                          onClick={() =>
                            void handleGenerateSpaceInvite(
                              space,
                              space.mode === 'peer' ? 'maintainer' : inviteeRoleForSpace
                            )
                          }
                          title={
                            p2pEnabled
                              ? `生成仅限「${space.project}」的加密共享邀请码`
                              : '请先在上方开启加密直连'
                          }
                        >
                          <KeyRound className="size-3 shrink-0" strokeWidth={1.75} />
                          <span>邀请成员</span>
                        </Button>

                        <button
                          type="button"
                          disabled={teamBusy}
                          onClick={() => setLeavingSpaceProject(space.project)}
                          title="退出该项目共享"
                          aria-label={`退出 ${space.project} 项目共享`}
                          className="inline-flex h-6.5 cursor-pointer items-center justify-center rounded-md px-1.5 text-muted-foreground transition-colors hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
                        >
                          <LogOut className="size-3.5" strokeWidth={1.75} />
                        </button>
                      </div>
                    </div>

                    {/* 原地生成的本项目专属邀请码 */}
                    {ticketInfo && (
                      <div className="space-y-2 rounded-lg border border-border bg-muted/60 p-3">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[11.5px] font-medium text-foreground">
                            「{space.project}」共享邀请码（有效期至 {ticketInfo.expiresAt}）
                          </span>
                          <div className="flex items-center gap-1.5">
                            <Button
                              size="xs"
                              variant="default"
                              onClick={() =>
                                void handleCopySpaceTicket(space.project, ticketInfo.ticket)
                              }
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
                            </Button>
                            <button
                              type="button"
                              onClick={() =>
                                setSpaceTicketMap((prev) => {
                                  const next = { ...prev }
                                  delete next[space.project]
                                  return next
                                })
                              }
                              className="inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
                              aria-label="关闭邀请码"
                            >
                              <X className="size-3.5" strokeWidth={1.8} />
                            </button>
                          </div>
                        </div>
                        <div
                          title={ticketInfo.ticket}
                          className="truncate rounded-md border border-border bg-card px-2.5 py-1.5 font-mono text-[11px] text-foreground/85 select-all"
                        >
                          {ticketInfo.ticket}
                        </div>
                      </div>
                    )}

                    {/* 原地成员管理列表（支持单点同步与精准移出） */}
                    <div className="space-y-2 border-t border-border pt-3">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-xs font-medium text-foreground/85">
                          共享成员 ({spaceMembers.length})
                        </span>
                      </div>

                      {spaceMembers.length === 0 ? (
                        <div className="rounded-lg bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
                          暂无共享成员，点击右上角「邀请成员」生成加密邀请码发给同事，对方在「项目共享 → 加入共享项目」粘贴即可连通。
                        </div>
                      ) : (
                        <ul className="divide-y divide-border rounded-lg bg-muted/50">
                          {spaceMembers.map((member) => {
                            const isSyncingMember =
                              syncingPeerId === member.endpointId || syncingAllPeers
                            const isRemovingMember = removingPeerId === member.endpointId
                            return (
                              <li
                                key={member.endpointId}
                                className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                              >
                                <div className="flex min-w-0 flex-wrap items-center gap-2">
                                  <span
                                    className={clsx(
                                      'size-1.5 shrink-0 rounded-full',
                                      member.lanOnline ? 'bg-emerald-500' : 'bg-muted-foreground/40'
                                    )}
                                    title={member.lanOnline ? '局域网在线' : '离线或跨网'}
                                  />
                                  <span className="truncate font-medium text-foreground">
                                    {member.deviceName}
                                  </span>
                                  <span className="font-mono text-[11px] text-muted-foreground">
                                    {member.shortId}
                                  </span>
                                  <span className="text-[11px] tabular-nums text-muted-foreground">
                                    {member.lastSyncStatus || `上次同步：${member.lastSyncedAt || '尚未同步'}`}
                                  </span>
                                </div>

                                <div className="flex shrink-0 items-center gap-1">
                                  <button
                                    type="button"
                                    disabled={!p2pEnabled || anyPeerSyncing || isRemovingMember}
                                    onClick={() => void onSyncPeer(member.endpointId)}
                                    className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-40"
                                  >
                                    <RefreshCw
                                      className={clsx(
                                        'size-3 shrink-0',
                                        isSyncingMember && 'animate-spin'
                                      )}
                                      strokeWidth={1.8}
                                    />
                                    <span>{isSyncingMember ? '同步中…' : '同步'}</span>
                                  </button>

                                  <button
                                    type="button"
                                    disabled={isRemovingMember || isSyncingMember}
                                    onClick={() =>
                                      void handleRemoveMemberFromSpace(member, space.project)
                                    }
                                    title={
                                      member.sharedProjects.length > 1
                                        ? `仅取消「${member.deviceName}」对本项目的共享权限`
                                        : `移出共享成员「${member.deviceName}」`
                                    }
                                    className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11.5px] font-medium text-muted-foreground transition-colors hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400 disabled:cursor-not-allowed disabled:opacity-40"
                                  >
                                    <UserMinus className="size-3 shrink-0" strokeWidth={1.8} />
                                    <span>移出</span>
                                  </button>
                                </div>
                              </li>
                            )
                          })}
                        </ul>
                      )}
                    </div>

                    {/* 零共享笔记时的快捷跳转引导 */}
                    {space.sharedNoteCount === 0 && spaceInbox.length === 0 && (
                      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed border-border bg-muted/35 px-3.5 py-2.5 text-xs text-muted-foreground">
                        <span>该项目还没有共享笔记，可在知识库中挑选需要共享的经验。</span>
                        <button
                          type="button"
                          onClick={() => onOpenKnowledge(space.project)}
                          className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
                        >
                          <span>前往知识库挑选</span>
                          <ArrowRight className="size-3" strokeWidth={1.8} />
                        </button>
                      </div>
                    )}

                    {/* 本项目待审投稿队列 */}
                    {spaceInbox.length > 0 && (
                      <div className="space-y-2.5 border-t border-border pt-3.5">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-2">
                            <span className="text-xs font-medium text-foreground">待审投稿</span>
                            <Badge tone="amber" className="tabular-nums">
                              {spaceInbox.length} 条
                            </Badge>
                          </div>

                          {canPublish ? (
                            <Button
                              size="xs"
                              variant="default"
                              disabled={teamBusy}
                              onClick={() => onPublishRelease(space.project)}
                            >
                              <BadgeCheck className="size-3.5 shrink-0" strokeWidth={1.8} />
                              <span>全部通过发布 ({spaceInbox.length})</span>
                            </Button>
                          ) : (
                            <span className="text-[11.5px] text-muted-foreground">
                              同步后将自动递交给项目维护者审阅
                            </span>
                          )}
                        </div>

                        <ul className="divide-y divide-border rounded-xl bg-muted/60">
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
                                    <Badge tone={isUpdate ? 'sky' : 'emerald'}>
                                      {isUpdate
                                        ? `更新 v${item.existingVersion ?? 1}`
                                        : '新增笔记'}
                                    </Badge>
                                    <button
                                      type="button"
                                      onClick={() => openReviewItem(item)}
                                      className="cursor-pointer truncate text-left text-[13px] font-medium text-foreground hover:underline"
                                    >
                                      {item.title}
                                    </button>
                                    <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                                      {isUpdate && diffStat ? (
                                        diffStat.hasChanges ? (
                                          <>
                                            <span className="text-red-600 dark:text-red-400">
                                              -{diffStat.removedCount}
                                            </span>
                                            <span className="mx-0.5 text-border">/</span>
                                            <span className="text-emerald-700 dark:text-emerald-400">
                                              +{diffStat.addedCount} 行
                                            </span>
                                          </>
                                        ) : (
                                          '内容一致'
                                        )
                                      ) : (
                                        <span className="text-emerald-700 dark:text-emerald-400">
                                          +{lineCount} 行
                                        </span>
                                      )}
                                    </span>
                                  </div>

                                  <div className="flex shrink-0 items-center gap-1">
                                    <span className="mr-1.5 text-[11.5px] leading-none tabular-nums text-muted-foreground">
                                      {item.author} · {item.createdAt}
                                    </span>
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      onClick={() => openReviewItem(item)}
                                    >
                                      {isUpdate ? (
                                        <FileDiff className="size-3" strokeWidth={1.8} />
                                      ) : (
                                        <Eye className="size-3" strokeWidth={1.8} />
                                      )}
                                      <span>审阅</span>
                                    </Button>
                                    {canPublish && (
                                      <Button
                                        size="xs"
                                        variant="default"
                                        disabled={teamBusy}
                                        onClick={() => onPublishRelease(space.project, item.id)}
                                      >
                                        <Check className="size-3" strokeWidth={2.2} />
                                        <span>通过</span>
                                      </Button>
                                    )}
                                    <Button
                                      size="xs"
                                      variant="ghost"
                                      disabled={teamBusy}
                                      onClick={() => onDismissInboxItem(item.id)}
                                    >
                                      忽略
                                    </Button>
                                  </div>
                                </div>
                                {item.summary && (
                                  <p className="text-xs leading-5 text-pretty text-muted-foreground">
                                    {item.summary}
                                  </p>
                                )}
                                {preview && (
                                  <div
                                    onClick={() => openReviewItem(item)}
                                    className="line-clamp-2 cursor-pointer rounded-lg border border-border/60 bg-card/85 px-3 py-1.5 text-[11.5px] leading-5 text-muted-foreground transition-colors hover:bg-card hover:text-foreground"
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

          {/* 兜底：已退出所有项目但仍保留连接的孤立共享设备 */}
          {orphanSharePeers.length > 0 && (
            <section className="rounded-xl border border-border bg-card p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
              <div className="space-y-0.5">
                <Subheading className="text-[13.5px]">未关联活跃项目的共享成员</Subheading>
                <p className="text-xs text-muted-foreground">
                  以下成员关联的项目当前已退出共享，你可以直接移除连接。
                </p>
              </div>
              <ul className="mt-3 divide-y divide-border rounded-lg bg-muted/50">
                {orphanSharePeers.map((member) => (
                  <li
                    key={member.endpointId}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-xs"
                  >
                    <div className="flex min-w-0 flex-wrap items-center gap-2">
                      <span className="font-medium text-foreground">{member.deviceName}</span>
                      <span className="font-mono text-[11px] text-muted-foreground">
                        {member.shortId}
                      </span>
                      {member.sharedProjects.length > 0 && (
                        <span className="text-[11px] text-muted-foreground">
                          原关联：{member.sharedProjects.join('、')}
                        </span>
                      )}
                    </div>
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={removingPeerId === member.endpointId}
                      onClick={() => void onRemovePeer(member.endpointId)}
                      className="hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400"
                    >
                      <Trash2 className="size-3" strokeWidth={1.8} />
                      <span>移除连接</span>
                    </Button>
                  </li>
                ))}
              </ul>
            </section>
          )}
        </div>
      )}

      {/* 退出项目共享二次确认弹窗 */}
      <Dialog
        open={leavingSpaceProject !== null}
        onClose={() => !teamBusy && setLeavingSpaceProject(null)}
        size="md"
      >
        <DialogTitle>退出「{leavingSpaceProject}」项目共享？</DialogTitle>
        <DialogDescription>
          退出后本机将停止接收该项目的共享更新。本机已同步的共享只读副本会继续保留在知识库中，你可以随时按需单篇移除。
        </DialogDescription>
        <DialogActions>
          <Button
            variant="ghost"
            disabled={teamBusy}
            onClick={() => setLeavingSpaceProject(null)}
          >
            取消
          </Button>
          <Button
            variant="destructive"
            disabled={teamBusy}
            onClick={() => {
              if (!leavingSpaceProject) return
              onRemoveProjectSpace(leavingSpaceProject)
              setLeavingSpaceProject(null)
            }}
          >
            确认退出共享
          </Button>
        </DialogActions>
      </Dialog>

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
                  <Badge tone="zinc">{reviewingItem.project}</Badge>
                  <Badge tone={reviewingHasExisting ? 'sky' : 'emerald'}>
                    {reviewingHasExisting
                      ? `更新现有笔记 (v${reviewingItem.existingVersion ?? 1})`
                      : '新增共享笔记'}
                  </Badge>
                  <span className="text-xs tabular-nums text-muted-foreground">
                    {reviewingItem.author} · {reviewingItem.createdAt}
                  </span>
                </div>
                <DialogTitle className="text-[16px]">{reviewingItem.title}</DialogTitle>
                {reviewingHasExisting &&
                  reviewingItem.existingTitle &&
                  reviewingItem.existingTitle !== reviewingItem.title && (
                    <div className="text-xs text-muted-foreground">
                      原标题：<span className="line-through">{reviewingItem.existingTitle}</span>
                    </div>
                  )}
              </div>

              <div className="flex shrink-0 items-center gap-2">
                {reviewingHasExisting && (
                  <div
                    role="tablist"
                    aria-label="审阅视图模式"
                    className="inline-flex items-center rounded-lg bg-muted p-0.5"
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={reviewViewMode === 'diff'}
                      onClick={() => setReviewViewMode('diff')}
                      className={clsx(
                        'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2.5 text-xs font-medium transition-colors',
                        reviewViewMode === 'diff'
                          ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                          : 'text-muted-foreground hover:text-foreground'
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
                        'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2.5 text-xs font-medium transition-colors',
                        reviewViewMode === 'preview'
                          ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                          : 'text-muted-foreground hover:text-foreground'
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
                  className="inline-flex size-7 cursor-pointer items-center justify-center rounded-lg text-muted-foreground hover:bg-accent hover:text-foreground"
                  aria-label="关闭审阅窗口"
                >
                  <X className="size-4" strokeWidth={1.8} />
                </button>
              </div>
            </div>

            <DialogBody className="mt-4 space-y-3">
              {reviewingItem.summary && (
                <div className="rounded-lg bg-muted/60 px-3.5 py-2.5 text-xs leading-5 text-muted-foreground">
                  <span className="font-medium text-foreground">投稿说明：</span>
                  {reviewingItem.summary}
                </div>
              )}

              {reviewingHasExisting && reviewViewMode === 'diff' && reviewingDiff ? (
                <div className="overflow-hidden rounded-xl border border-border bg-card">
                  <div className="flex items-center justify-between gap-2 border-b border-border bg-muted/50 px-3.5 py-2 text-xs">
                    <span className="font-medium text-muted-foreground">
                      与当前共享版本（v{reviewingItem.existingVersion ?? 1}）逐行对比
                    </span>
                    <span className="font-mono text-[11.5px] tabular-nums">
                      {reviewingDiff.hasChanges ? (
                        <>
                          <span className="text-red-600 dark:text-red-400">
                            -{reviewingDiff.removedCount} 行
                          </span>
                          <span className="mx-1.5 text-border">/</span>
                          <span className="text-emerald-700 dark:text-emerald-400">
                            +{reviewingDiff.addedCount} 行
                          </span>
                        </>
                      ) : (
                        <span className="text-muted-foreground">正文内容完全一致</span>
                      )}
                    </span>
                  </div>

                  {!reviewingDiff.hasChanges ? (
                    <div className="px-4 py-8 text-center text-xs text-muted-foreground">
                      本次投稿正文与当前共享笔记一致，可切换「全文预览」核对。
                    </div>
                  ) : (
                    <div className="max-h-[54vh] overflow-y-auto font-mono text-xs leading-5">
                      {reviewingDiff.lines.map((line, idx) => {
                        if (line.kind === 'hunk') {
                          return (
                            <div
                              key={idx}
                              className="border-y border-border bg-muted/50 px-3.5 py-1 text-center text-[11px] text-muted-foreground"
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
                              line.kind === 'add' &&
                                'bg-emerald-500/10 text-emerald-900 dark:bg-emerald-500/15 dark:text-emerald-300',
                              line.kind === 'remove' &&
                                'bg-red-500/10 text-red-900 dark:bg-red-500/15 dark:text-red-300',
                              line.kind === 'context' && 'text-muted-foreground'
                            )}
                          >
                            <span className="w-8 shrink-0 pr-2 text-right text-[10.5px] tabular-nums text-muted-foreground/70 select-none">
                              {line.oldLine ?? ''}
                            </span>
                            <span className="w-8 shrink-0 pr-2 text-right text-[10.5px] tabular-nums text-muted-foreground/70 select-none">
                              {line.newLine ?? ''}
                            </span>
                            <span className="w-4 shrink-0 font-semibold opacity-70 select-none">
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
                <div className="max-h-[54vh] overflow-y-auto rounded-xl border border-border bg-card px-5 py-4">
                  <MarkdownViewer content={reviewingItem.content} />
                </div>
              )}
            </DialogBody>

            <DialogActions className="flex-wrap justify-between gap-2 sm:flex-row">
              <div className="flex items-center gap-1.5">
                {reviewingProjectQueue.length > 1 && (
                  <>
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={reviewingIndex <= 0}
                      onClick={() => openReviewItem(reviewingProjectQueue[reviewingIndex - 1])}
                    >
                      <ChevronLeft className="size-3.5" strokeWidth={1.8} />
                      <span>上一条</span>
                    </Button>
                    <span className="px-1 text-xs tabular-nums text-muted-foreground">
                      {reviewingIndex + 1} / {reviewingProjectQueue.length}
                    </span>
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={reviewingIndex >= reviewingProjectQueue.length - 1}
                      onClick={() => openReviewItem(reviewingProjectQueue[reviewingIndex + 1])}
                    >
                      <span>下一条</span>
                      <ChevronRight className="size-3.5" strokeWidth={1.8} />
                    </Button>
                  </>
                )}
              </div>

              <div className="flex items-center gap-2">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={teamBusy}
                  onClick={() => {
                    const current = reviewingItem
                    onDismissInboxItem(current.id)
                    advanceAfterReviewAction(current)
                  }}
                >
                  忽略此条
                </Button>
                {canPublishReviewing && (
                  <Button
                    size="sm"
                    variant="default"
                    disabled={teamBusy}
                    onClick={() => {
                      const current = reviewingItem
                      onPublishRelease(current.project, current.id)
                      advanceAfterReviewAction(current)
                    }}
                  >
                    <BadgeCheck className="size-3.5" strokeWidth={1.8} />
                    <span>通过并发布此条</span>
                  </Button>
                )}
              </div>
            </DialogActions>
          </>
        )}
      </Dialog>
    </div>
  )
}
