import { useEffect, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  BadgeCheck,
  Check,
  Copy,
  FolderOpen,
  Globe,
  KeyRound,
  Layers,
  Link2,
  Loader2,
  Pencil,
  Pin,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Users,
  Wifi,
  X,
} from 'lucide-react'
import { api } from '../api'
import type {
  P2pState,
  PairingTicketInfo,
  PeerRole,
  SkillSyncState,
  SyncPeerResult,
  TeamState,
  TrustedPeerView,
} from '../types'
import { Badge } from './catalyst/badge'
import { Heading, Subheading } from './catalyst/heading'
import { Switch } from './catalyst/switch'
import { Code } from './catalyst/text'

export type DeliverySubTab = 'skills' | 'p2p' | 'team'

interface DeliveryViewProps {
  activeSubTab: DeliverySubTab
  onSubTabChange: (tab: DeliverySubTab) => void
  skillSyncState: SkillSyncState | null
  skillSyncBusy: boolean
  teamState: TeamState | null
  teamBusy: boolean
  p2pState: P2pState | null
  p2pSettingsBusy: boolean
  pairingBusy: boolean
  acceptingTicket: boolean
  syncingPeerId: string | null
  syncingAllPeers: boolean
  removingPeerId: string | null
  onToggleSkillSync: (enabled: boolean) => void
  onSyncAllSkills: () => void
  onToggleHost: (enabled: boolean) => void
  onCheckTeamSync: () => void
  onPublishRelease: () => void
  onUpdateP2pSettings: (enabled: boolean, lanOnly: boolean, deviceName: string) => Promise<void>
  onCreatePairingTicket: (role: PeerRole) => Promise<PairingTicketInfo | null>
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
  p2pState,
  p2pSettingsBusy,
  pairingBusy,
  acceptingTicket,
  syncingPeerId,
  syncingAllPeers,
  removingPeerId,
  onToggleSkillSync,
  onSyncAllSkills,
  onToggleHost,
  onCheckTeamSync,
  onPublishRelease,
  onUpdateP2pSettings,
  onCreatePairingTicket,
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
  const [pairingTicket, setPairingTicket] = useState<PairingTicketInfo | null>(null)
  const [incomingTicket, setIncomingTicket] = useState('')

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
  const queuedItems = teamState?.inbox.filter((item) => item.status === 'queued') ?? []
  const peers = p2pState?.peers ?? []
  const p2pEnabled = p2pState?.enabled ?? false
  const canSyncAllPeers = p2pEnabled && peers.length > 0
  const anyPeerSyncing = syncingAllPeers || syncingPeerId !== null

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
    const info = await onCreatePairingTicket(inviteRole)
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

    return (
      <li
        key={peer.endpointId}
        className="flex flex-wrap items-center justify-between gap-4 px-4 py-3 transition-colors duration-150 hover:bg-zinc-900/[0.015]"
      >
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="truncate text-[13.5px] leading-snug font-medium text-zinc-900">
              {peer.deviceName}
            </span>

            {isPersonal ? (
              <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-sky-500/[0.11] px-2 py-[3.5px] text-[11px] leading-none font-medium text-sky-700">
                <span>我的设备</span>
              </span>
            ) : (
              <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.055] px-2 py-[3.5px] text-[11px] leading-none font-medium text-zinc-600">
                <span>团队节点</span>
              </span>
            )}

            {peer.lanOnline && (
              <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11px] leading-none font-medium text-emerald-700">
                <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                <span>局域网在线</span>
              </span>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px] leading-4 text-zinc-400">
            <span className="font-mono text-zinc-500" title={peer.endpointId}>
              ID {peer.shortId}
            </span>
            <span className="tabular-nums">上次同步：{peer.lastSyncedAt || '尚未同步'}</span>
            {peer.lastSyncStatus && (
              <span className="truncate text-zinc-500">{peer.lastSyncStatus}</span>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            disabled={!p2pEnabled || anyPeerSyncing || isRemovingThis}
            onClick={() => void onSyncPeer(peer.endpointId)}
            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium text-zinc-600 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <RefreshCw
              className={clsx(
                'size-3.5 shrink-0',
                isSyncingThis ? 'animate-spin text-zinc-700' : 'text-zinc-400'
              )}
              strokeWidth={1.75}
            />
            <span>{isSyncingThis ? '同步中…' : '立即同步'}</span>
          </button>

          <button
            type="button"
            disabled={isRemovingThis || isSyncingThis}
            onClick={() => void onRemovePeer(peer.endpointId)}
            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-400 transition-[background-color,color] duration-150 hover:bg-red-500/[0.08] hover:text-red-600 disabled:cursor-not-allowed disabled:opacity-40"
          >
            {isRemovingThis ? (
              <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
            ) : (
              <Trash2 className="size-3.5 shrink-0" strokeWidth={1.75} />
            )}
            <span>移除</span>
          </button>
        </div>
      </li>
    )
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>分发与同步</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500">
            将沉淀的项目知识同步至本机全局 Skills、个人多设备或团队共享副本。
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
          className="inline-flex items-center rounded-lg bg-zinc-900/[0.045] p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'skills'}
            onClick={() => onSubTabChange('skills')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'skills'
                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 hover:text-zinc-800'
            )}
          >
            <Layers className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>本机全局 Skills</span>
            {syncedSkillCount > 0 && (
              <span
                className={clsx(
                  'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'skills'
                    ? 'bg-zinc-900/[0.055] text-zinc-600'
                    : 'bg-zinc-900/[0.045] text-zinc-400'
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
                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 hover:text-zinc-800'
            )}
          >
            <ShieldCheck className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>加密直连 (E2EE)</span>
            {peers.length > 0 && (
              <span
                className={clsx(
                  'inline-flex items-center justify-center rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'p2p'
                    ? 'bg-zinc-900/[0.055] text-zinc-600'
                    : 'bg-zinc-900/[0.045] text-zinc-400'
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
                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 hover:text-zinc-800'
            )}
          >
            <Users className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>团队共享发布</span>
            {queuedItems.length > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-amber-400/25 px-1 py-0.5 text-[10.5px] leading-none font-medium tabular-nums text-amber-800">
                {queuedItems.length}
              </span>
            )}
          </button>
        </div>

        {activeSubTab === 'skills' && skillSyncState?.lastSyncedAt && (
          <span className="text-xs leading-none tabular-nums text-zinc-400">
            上次同步：{skillSyncState.lastSyncedAt}
          </span>
        )}
      </div>

      {/* 子面板 1：本机全局 Skills */}
      {activeSubTab === 'skills' && (
        <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1 space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Subheading className="text-[14.5px]! text-zinc-900">本机全局 Skills</Subheading>
                {skillsEnabled ? (
                  <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11.5px] leading-none font-medium tabular-nums text-emerald-700">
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

              <p className="text-[13px] leading-5 text-pretty text-zinc-500">
                为每个有笔记的项目自动生成标准{' '}
                <code className="font-mono text-[12px] text-zinc-700">SKILL.md</code> 到{' '}
                <code className="font-mono text-[12px] text-zinc-700">~/.agents/skills/</code>
                ，各 AI 编程工具进入对应仓库时可自动识别加载，不污染业务代码仓。
              </p>

              {(skillSyncState?.skillsDir || skillSyncState?.lastSyncedAt) && (
                <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-0.5 text-[11.5px] leading-4 text-zinc-400">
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
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-700 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
              >
                <RefreshCw
                  className={clsx(
                    'size-3.5 shrink-0 text-zinc-500',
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
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-600 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {copiedSkillsDir ? (
                  <>
                    <Check className="size-3.5 shrink-0 text-emerald-600" strokeWidth={2} />
                    <span>已复制路径</span>
                  </>
                ) : (
                  <>
                    <FolderOpen className="size-3.5 shrink-0 text-zinc-500" strokeWidth={1.75} />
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
              <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/60 px-4 py-7 text-center text-xs text-zinc-500">
                暂无已生成的本机全局 Skills，新增或导入项目笔记后将自动生成对应目录。
              </div>
            ) : (
              <ul className="divide-y divide-zinc-200/50 rounded-xl bg-zinc-900/[0.025]">
                {skillItems.map((item) => (
                  <li
                    key={`${item.project}-${item.skillName}`}
                    className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                  >
                    <div className="min-w-0">
                      <div className="truncate text-[13px] leading-5 font-medium text-zinc-800">
                        {item.project}
                      </div>
                      <div
                        className="truncate font-mono text-[11px] leading-4 text-zinc-400"
                        title={item.skillFilePath}
                      >
                        {item.skillName}
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-2.5">
                      {item.pinnedCount > 0 && (
                        <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-amber-500/[0.1] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-amber-800/90">
                          <Pin
                            className="size-2.5 shrink-0 fill-amber-600/25 text-amber-700/85"
                            strokeWidth={2}
                          />
                          <span>{item.pinnedCount} 置顶</span>
                        </span>
                      )}
                      <span className="text-xs leading-none tabular-nums text-zinc-500">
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
            <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/65 bg-white py-12 text-xs text-zinc-500 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
              <span>正在读取本机加密直连状态…</span>
            </div>
          ) : (
            <>
              {/* 卡片 A：本机端到端加密节点状态 */}
              <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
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
                            className="h-7 w-48 rounded-lg border border-zinc-300/85 bg-white px-2.5 text-[13px] font-medium text-zinc-900 focus:border-zinc-500 focus:outline-none"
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
                            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2 text-xs leading-none font-medium text-zinc-500 transition-colors hover:bg-zinc-900/[0.05] hover:text-zinc-800"
                          >
                            <X className="size-3 shrink-0" strokeWidth={2} />
                            <span>取消</span>
                          </button>
                        </div>
                      ) : (
                        <>
                          <Subheading className="text-[14.5px]! text-zinc-900">
                            {p2pState.deviceName}
                          </Subheading>
                          <button
                            type="button"
                            disabled={p2pSettingsBusy}
                            onClick={handleStartRename}
                            className="inline-flex h-6 items-center justify-center gap-1.5 rounded-md px-1.5 text-[11.5px] leading-none font-medium text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-700 disabled:opacity-45"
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
                            className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11.5px] leading-none font-medium text-emerald-700 transition-colors duration-150 hover:bg-emerald-500/[0.16]"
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
                              <Check className="size-3 shrink-0 text-emerald-600" strokeWidth={2} />
                            ) : (
                              <Copy className="size-3 shrink-0 opacity-65" strokeWidth={1.75} />
                            )}
                          </button>

                          <span
                            title="所有同步内容均在设备间通过端到端加密（E2EE）传输，身份私钥仅保存在本机"
                            className="inline-flex items-center justify-center gap-1 rounded-md bg-zinc-900/[0.045] px-2 py-[3.5px] text-[11px] leading-none font-medium text-zinc-600"
                          >
                            <ShieldCheck className="size-3 shrink-0 text-emerald-600/90" strokeWidth={1.9} />
                            <span>E2EE · 私钥仅存本机</span>
                          </span>
                        </>
                      ) : (
                        <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.05] px-2 py-[3.5px] text-[11.5px] leading-none font-medium text-zinc-500">
                          <span
                            className="size-1.5 shrink-0 rounded-full bg-zinc-300"
                            aria-hidden="true"
                          />
                          <span>已关闭</span>
                        </span>
                      )}
                    </div>

                    <p className="text-[12.5px] leading-5 text-pretty text-zinc-500">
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
                          ? 'bg-zinc-900/[0.08] text-zinc-900 hover:bg-zinc-900/[0.12]'
                          : 'bg-zinc-900/[0.035] text-zinc-500 hover:bg-zinc-900/[0.06] hover:text-zinc-800'
                      )}
                    >
                      {p2pState.lanOnly ? (
                        <Wifi className="size-3.5 shrink-0 text-emerald-600" strokeWidth={1.8} />
                      ) : (
                        <Globe className="size-3.5 shrink-0 text-zinc-400" strokeWidth={1.75} />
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
              <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="space-y-0.5">
                  <Subheading className="text-[14px]! text-zinc-900">配对新设备</Subheading>
                  <p className="text-xs leading-5 text-pretty text-zinc-500">
                    通过一次性加密配对码完成双向公钥互信，全程端到端加密，无需暴露公网端口。
                  </p>
                </div>

                <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
                  {/* 左栏：邀请其他设备连接本机 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-zinc-900/[0.025] p-4">
                    <div className="space-y-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-zinc-900">
                          邀请其他设备连接本机
                        </div>
                        <p className="text-xs leading-5 text-zinc-500">
                          {inviteRole === 'personal'
                            ? '授权为「我的设备」：双向同步个人笔记与整理习惯。'
                            : '授权为「团队节点」：仅共享团队只读副本与投稿收件箱。'}
                        </p>
                      </div>

                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div
                          role="radiogroup"
                          aria-label="配对授权角色"
                          className="inline-flex items-center rounded-lg bg-zinc-900/[0.05] p-0.5"
                        >
                          <button
                            type="button"
                            role="radio"
                            aria-checked={inviteRole === 'personal'}
                            onClick={() => setInviteRole('personal')}
                            className={clsx(
                              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                              inviteRole === 'personal'
                                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                : 'text-zinc-500 hover:text-zinc-800'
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
                                ? 'bg-white text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                                : 'text-zinc-500 hover:text-zinc-800'
                            )}
                          >
                            <span>团队节点</span>
                          </button>
                        </div>

                        <button
                          type="button"
                          disabled={!p2pState.enabled || pairingBusy}
                          onClick={() => void handleGenerateTicket()}
                          className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-white px-2.5 text-xs leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.06)] transition-[background-color,color] duration-150 hover:bg-zinc-50 hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          {pairingBusy ? (
                            <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                          ) : (
                            <KeyRound
                              className="size-3.5 shrink-0 text-zinc-500"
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
                    </div>

                    {pairingTicket ? (
                      <div className="space-y-2 pt-0.5">
                        <div
                          title={pairingTicket.ticket}
                          className="truncate rounded-lg bg-white px-3 py-2 font-mono text-[11.5px] leading-5 text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.04)] select-all"
                        >
                          {pairingTicket.ticket}
                        </div>

                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[11px] leading-none tabular-nums text-zinc-400">
                            {pairingTicket.role === 'personal' ? '我的设备' : '团队节点'} ·
                            有效期至 {pairingTicket.expiresAt}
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
                      <div className="text-[11.5px] leading-4 text-zinc-400">
                        {p2pState.enabled
                          ? '配对码 15 分钟内单次有效，使用后自动作废。'
                          : '请先在上方开启本机加密直连节点。'}
                      </div>
                    )}
                  </div>

                  {/* 右栏：连接其他设备 */}
                  <div className="flex flex-col justify-between gap-3.5 rounded-xl bg-zinc-900/[0.025] p-4">
                    <div className="space-y-3">
                      <div className="space-y-0.5">
                        <div className="text-[13px] leading-snug font-medium text-zinc-900">
                          连接其他设备
                        </div>
                        <p className="text-xs leading-5 text-zinc-500">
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
                          className="h-8 min-w-0 flex-1 rounded-lg border border-zinc-200/80 bg-white px-3 font-mono text-xs text-zinc-800 shadow-[0_1px_2px_rgba(15,23,42,0.02)] placeholder:font-sans placeholder:text-zinc-400 focus:border-zinc-400 focus:outline-none disabled:cursor-not-allowed disabled:bg-zinc-100/70 disabled:opacity-60"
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

                    <div className="text-[11.5px] leading-4 text-zinc-400">
                      若同篇笔记在两台设备并发修改，将自动生成待审合并提案，不会直接覆盖正文。
                    </div>
                  </div>
                </div>
              </section>

              {/* 卡片 C：已信任设备列表 */}
              <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[14px]! text-zinc-900">已信任设备</Subheading>
                    <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.05] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-zinc-500">
                      {peers.length} 台
                    </span>
                  </div>

                  {peers.length > 0 && (
                    <span className="text-xs leading-none text-zinc-400">
                      {peers.filter((p) => p.lanOnline).length > 0
                        ? `${peers.filter((p) => p.lanOnline).length} 台局域网在线`
                        : '点击单台设备可按需立即同步'}
                    </span>
                  )}
                </div>

                <div className="mt-3.5">
                  {peers.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/60 px-5 py-8 text-center text-xs leading-5 text-zinc-500">
                      尚未绑定可信设备，在上方生成或粘贴一次性加密配对码即可建立端到端互信。
                    </div>
                  ) : (
                    <ul className="divide-y divide-zinc-200/50 rounded-xl bg-zinc-900/[0.025]">
                      {peers.map(renderPeerRow)}
                    </ul>
                  )}
                </div>
              </section>
            </>
          )}
        </div>
      )}

      {/* 子面板 3：团队共享发布 */}
      {activeSubTab === 'team' && teamState && (
        <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1 space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Subheading className="text-[14.5px]! text-zinc-900">团队共享发布</Subheading>
                <Badge color="sky" className="tabular-nums">
                  已同步 · {teamState.lastSyncedAt}
                </Badge>
                <Badge color="zinc" className="tabular-nums">
                  本机只读副本 {teamState.teamNoteCount} 篇
                </Badge>
              </div>
              <p className="text-[13px] leading-5 text-pretty text-zinc-500">
                个人笔记仅留本机或个人配对设备；此处仅同步已发布的团队共享笔记与投稿收件箱。
              </p>
            </div>

            <button
              type="button"
              disabled={teamBusy || anyPeerSyncing}
              onClick={onCheckTeamSync}
              className="inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-700 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
            >
              <RefreshCw
                className={clsx(
                  'size-3.5 shrink-0 text-zinc-500',
                  (teamBusy || anyPeerSyncing) && 'animate-spin'
                )}
                strokeWidth={1.75}
              />
              <span>{teamBusy ? '检查中…' : '检查同步'}</span>
            </button>
          </div>

          <div className="mt-4 rounded-xl bg-zinc-900/[0.028] px-4 py-3.5">
            <div className="flex items-start justify-between gap-4">
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-[13.5px] leading-snug font-medium text-zinc-900">
                    作为团队主节点
                  </span>
                  <Badge color={teamState.hostMode ? 'green' : 'zinc'}>
                    {teamState.hostMode ? '已开启' : '未开启'}
                  </Badge>
                </div>
                <p className="text-xs/5 text-pretty text-zinc-500">
                  开启后由本机汇总团队投稿并发布更新；团队成员通过「加密直连」完成配对即可自动拉取只读副本。
                </p>
                {teamState.hostMode && (
                  <div className="pt-1 text-xs text-zinc-500">
                    本机共享地址：
                    <Code className="font-mono text-[11.5px]">{teamState.hostAddress}</Code>
                  </div>
                )}
              </div>

              <Switch
                aria-label="作为团队主节点"
                checked={teamState.hostMode}
                onChange={onToggleHost}
                color="emerald"
                disabled={teamBusy}
              />
            </div>
          </div>

          <div className="mt-5 space-y-3 border-t border-zinc-200/55 pt-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <Subheading className="text-[13.5px]! text-zinc-800">团队投稿收件箱</Subheading>
                {teamState.hostMode && (
                  <Badge
                    color={queuedItems.length > 0 ? 'amber' : 'zinc'}
                    className="tabular-nums"
                  >
                    {queuedItems.length} 条待合并
                  </Badge>
                )}
              </div>

              {teamState.hostMode && (
                <button
                  type="button"
                  disabled={teamBusy || queuedItems.length === 0}
                  onClick={onPublishRelease}
                  className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  <BadgeCheck className="size-3.5 shrink-0" strokeWidth={1.8} />
                  <span>合并并发布更新</span>
                </button>
              )}
            </div>

            {!teamState.hostMode ? (
              <div className="rounded-xl bg-zinc-900/[0.025] px-4 py-3.5 text-[12.5px] leading-5 text-pretty text-zinc-500">
                当前为成员节点，平时会自动下拉已发布的团队共享更新。如需贡献经验，可在「知识库 → 个人」或「待处理」采纳建议后，点击「分享给团队」投递。
              </div>
            ) : queuedItems.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/60 px-5 py-7 text-center text-xs text-zinc-500">
                收件箱暂无待处理投稿。在「待处理」采纳建议后或「知识库」中点击「分享给团队」即可投递到这里。
              </div>
            ) : (
              <ul className="divide-y divide-zinc-200/50 rounded-xl bg-zinc-900/[0.025]">
                {queuedItems.map((item) => {
                  const preview = buildContentPreview(item.content)
                  return (
                    <li key={item.id} className="space-y-1.5 px-4 py-3">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge color="amber">待合并</Badge>
                          <Badge color="zinc">{item.project}</Badge>
                          <span className="text-[13.5px] font-medium text-zinc-900">
                            {item.title}
                          </span>
                        </div>
                        <span className="text-xs leading-none tabular-nums text-zinc-400">
                          {item.author} · {item.createdAt}
                        </span>
                      </div>
                      <p className="text-xs leading-5 text-pretty text-zinc-600">{item.summary}</p>
                      {preview && (
                        <div className="rounded-lg bg-white/80 px-3 py-2 font-mono text-[11.5px] leading-5 text-zinc-600 line-clamp-2">
                          {preview}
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
    </div>
  )
}
