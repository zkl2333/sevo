import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import {
  CheckCircleIcon,
  ExclamationCircleIcon,
  InformationCircleIcon,
  XMarkIcon,
} from '@heroicons/react/20/solid'
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  BookOpen,
  Download,
  FolderOpen,
  Inbox,
  RefreshCw,
} from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { api, isTauriRuntime } from './api'
import { DeliveryView, type DeliverySubTab } from './components/DeliveryView'
import { IngestView, type IngestSubTab } from './components/IngestView'
import { KnowledgeView } from './components/KnowledgeView'
import { PendingView } from './components/PendingView'
import { UpdateModal, type AvailableUpdateView } from './components/UpdateModal'
import { WindowTitleBar } from './components/WindowTitleBar'
import { Badge } from './components/catalyst/badge'
import { Navbar, NavbarItem, NavbarSection } from './components/catalyst/navbar'
import {
  Sidebar,
  SidebarBody,
  SidebarFooter,
  SidebarItem,
  SidebarLabel,
  SidebarSection,
} from './components/catalyst/sidebar'
import { SidebarLayout } from './components/catalyst/sidebar-layout'
import type {
  Clue,
  CurateResult,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  Habit,
  IngestState,
  Overview,
  P2pState,
  PairingTicketInfo,
  PeerRole,
  ProjectSpaceMode,
  ProjectSpaceRole,
  Proposal,
  ScanSessionsResult,
  SelfCheckResult,
  SkillSyncState,
  SyncPeerResult,
  TeamState,
} from './types'

type NavTab = 'pending' | 'knowledge' | 'ingest' | 'delivery'
export type ToastTone = 'success' | 'info' | 'error'

interface ToastState {
  id: number
  message: string
  tone: ToastTone
}

export default function App() {
  const [tab, setTab] = useState<NavTab>('pending')
  const [ingestSubTab, setIngestSubTab] = useState<IngestSubTab>('sources')
  const [deliverySubTab, setDeliverySubTab] = useState<DeliverySubTab>('skills')
  const [overview, setOverview] = useState<Overview | null>(null)
  const [proposals, setProposals] = useState<Proposal[]>([])
  const [clues, setClues] = useState<Clue[]>([])
  const [curatorEngines, setCuratorEngines] = useState<CuratorEngineInfo[]>([])
  const [refreshingEngines, setRefreshingEngines] = useState(false)
  const [savingEngine, setSavingEngine] = useState(false)
  const [testingEngineId, setTestingEngineId] = useState<string | null>(null)
  const [habits, setHabits] = useState<Habit[]>([])
  const [teamState, setTeamState] = useState<TeamState | null>(null)
  const [projects, setProjects] = useState<string[]>([])
  const [ingestState, setIngestState] = useState<IngestState | null>(null)
  const [skillSyncState, setSkillSyncState] = useState<SkillSyncState | null>(null)
  const [p2pState, setP2pState] = useState<P2pState | null>(null)
  const [checkResults, setCheckResults] = useState<Record<string, SelfCheckResult>>({})
  const [pushedNoteIds, setPushedNoteIds] = useState<Record<string, boolean>>({})
  const [busyId, setBusyId] = useState<string | null>(null)
  const [clearingApproved, setClearingApproved] = useState(false)
  const [scanningTarget, setScanningTarget] = useState<string | null>(null)
  const [togglingSourceId, setTogglingSourceId] = useState<string | null>(null)
  const [curatingTarget, setCuratingTarget] = useState<string | null>(null)
  const [dismissingClueId, setDismissingClueId] = useState<string | null>(null)
  const [clearingProcessedClues, setClearingProcessedClues] = useState(false)
  const [teamBusy, setTeamBusy] = useState(false)
  const [skillSyncBusy, setSkillSyncBusy] = useState(false)
  const [p2pSettingsBusy, setP2pSettingsBusy] = useState(false)
  const [pairingBusy, setPairingBusy] = useState(false)
  const [acceptingTicket, setAcceptingTicket] = useState(false)
  const [syncingPeerId, setSyncingPeerId] = useState<string | null>(null)
  const [syncingAllPeers, setSyncingAllPeers] = useState(false)
  const [removingPeerId, setRemovingPeerId] = useState<string | null>(null)
  const [toast, setToast] = useState<ToastState | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [projectVersion, setProjectVersion] = useState(0)
  const [appVersion, setAppVersion] = useState('0.3.2')
  const [checkingUpdate, setCheckingUpdate] = useState(false)
  const [availableUpdate, setAvailableUpdate] = useState<AvailableUpdateView | null>(null)
  const [updateModalOpen, setUpdateModalOpen] = useState(false)
  const [installingUpdate, setInstallingUpdate] = useState(false)
  const [updateDownloadedBytes, setUpdateDownloadedBytes] = useState(0)
  const [updateTotalBytes, setUpdateTotalBytes] = useState<number | null>(null)
  const pendingUpdateRef = useRef<Update | null>(null)
  const checkingUpdateRef = useRef(false)
  const startupUpdateCheckedRef = useRef(false)
  const toastTimerRef = useRef<number | null>(null)
  const toastIdRef = useRef(0)
  const refreshingRef = useRef(false)

  const dismissToast = useCallback(() => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current)
      toastTimerRef.current = null
    }
    setToast(null)
  }, [])

  const showToast = useCallback((message: string, tone: ToastTone = 'success') => {
    const id = ++toastIdRef.current
    setToast({ id, message, tone })
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current)
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToast((curr) => (curr?.id === id ? null : curr))
      toastTimerRef.current = null
    }, 3200)
  }, [])

  const applySnapshot = useCallback(
    (ov: Overview, props: Proposal[], habs: Habit[], team: TeamState, clueList: Clue[]) => {
      setOverview((prev) => (JSON.stringify(prev) === JSON.stringify(ov) ? prev : ov))
      setProposals((prev) => {
        if (JSON.stringify(prev) === JSON.stringify(props)) return prev
        const prevMap = new Map(prev.map((item) => [item.id, item]))
        const changedIds = props
          .filter((item) => {
            const old = prevMap.get(item.id)
            return !old || old.afterText !== item.afterText || old.status !== item.status
          })
          .map((item) => item.id)
        if (changedIds.length > 0) {
          setCheckResults((curr) => {
            const copy = { ...curr }
            for (const id of changedIds) {
              delete copy[id]
            }
            return copy
          })
        }
        return props
      })
      setClues((prev) => (JSON.stringify(prev) === JSON.stringify(clueList) ? prev : clueList))
      setHabits((prev) => (JSON.stringify(prev) === JSON.stringify(habs) ? prev : habs))
      setTeamState((prev) => (JSON.stringify(prev) === JSON.stringify(team) ? prev : team))

      const queuedMap: Record<string, boolean> = {}
      for (const item of team.inbox) {
        if (item.status === 'queued') {
          queuedMap[item.noteId] = true
        }
      }
      setPushedNoteIds((prev) =>
        JSON.stringify(prev) === JSON.stringify(queuedMap) ? prev : queuedMap
      )
    },
    []
  )

  const refreshAll = useCallback(
    async (silent = false) => {
      if (refreshingRef.current) return
      refreshingRef.current = true
      try {
        if (!silent) {
          setLoadError(null)
        }
        const [ov, props, habs, team, clueList, skillState, nextIngest, nextP2p, nextProjects] =
          await Promise.all([
            api.getOverview(),
            api.listProposals(),
            api.listHabits(),
            api.getTeamState(),
            api.listClues(),
            api.getSkillSyncState().catch(() => null),
            api.getIngestState().catch(() => null),
            api.getP2pState().catch(() => null),
            api.listProjects().catch(() => []),
          ])
        setLoadError(null)
        applySnapshot(ov, props, habs, team, clueList)
        setProjects((prev) =>
          JSON.stringify(prev) === JSON.stringify(nextProjects) ? prev : nextProjects
        )
        if (skillState) {
          setSkillSyncState((prev) =>
            JSON.stringify(prev) === JSON.stringify(skillState) ? prev : skillState
          )
        }
        if (nextIngest) {
          setIngestState((prev) =>
            JSON.stringify(prev) === JSON.stringify(nextIngest) ? prev : nextIngest
          )
        }
        if (nextP2p) {
          setP2pState((prev) =>
            JSON.stringify(prev) === JSON.stringify(nextP2p) ? prev : nextP2p
          )
        }
      } catch (err) {
        if (!silent) {
          const msg = err instanceof Error ? err.message : String(err)
          setLoadError(msg || '初始化加载数据失败，请检查本地存储状态')
        }
      } finally {
        refreshingRef.current = false
      }
    },
    [applySnapshot]
  )

  useEffect(() => {
    void refreshAll(false)
    void api
      .listCuratorEngines()
      .then((engines) => {
        setCuratorEngines(engines)
      })
      .catch(() => {
        // 本机 CLI 探测失败不阻塞主界面加载
      })
  }, [refreshAll])

  const handleCheckForUpdates = useCallback(
    async (silent = false) => {
      if (!isTauriRuntime()) {
        if (!silent) {
          showToast('当前为浏览器预览模式，桌面端安装包支持一键检查更新', 'info')
        }
        return
      }
      if (checkingUpdateRef.current) return
      checkingUpdateRef.current = true
      setCheckingUpdate(true)
      try {
        const update = await check()
        if (update) {
          pendingUpdateRef.current = update
          setAvailableUpdate({
            version: update.version,
            currentVersion: update.currentVersion,
            date: update.date,
            body: update.body,
          })
          if (!silent) {
            setUpdateModalOpen(true)
          } else {
            showToast(`发现新版本 v${update.version}，点击左下角即可更新`, 'info')
          }
        } else if (!silent) {
          showToast(`当前已是最新版本 (v${appVersion})`, 'success')
        }
      } catch (err) {
        if (!silent) {
          const msg = err instanceof Error ? err.message : String(err)
          showToast(`检查更新失败：${msg}`, 'error')
        }
      } finally {
        checkingUpdateRef.current = false
        setCheckingUpdate(false)
      }
    },
    [appVersion, showToast]
  )

  const handleInstallUpdate = async () => {
    const update = pendingUpdateRef.current
    if (!update || installingUpdate) return
    setInstallingUpdate(true)
    setUpdateDownloadedBytes(0)
    setUpdateTotalBytes(null)
    try {
      let downloaded = 0
      await update.downloadAndInstall((event) => {
        if (event.event === 'Started') {
          setUpdateTotalBytes(event.data.contentLength ?? null)
        } else if (event.event === 'Progress') {
          downloaded += event.data.chunkLength
          setUpdateDownloadedBytes(downloaded)
        }
      })
      showToast('更新包安装完成，正在重启 Sevo…', 'success')
      await relaunch()
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      showToast(`下载或安装更新失败：${msg}`, 'error')
      setInstallingUpdate(false)
    }
  }

  useEffect(() => {
    const onFocus = () => {
      void refreshAll(true)
    }
    const timer = window.setInterval(() => {
      void refreshAll(true)
    }, 4000)
    window.addEventListener('focus', onFocus)

    let unlistenTray: (() => void) | undefined
    let unlistenUpdate: (() => void) | undefined
    if (isTauriRuntime()) {
      void getVersion()
        .then((ver) => setAppVersion(ver))
        .catch(() => {})
      void listen<string>('sevo:refresh', () => {
        void refreshAll(true)
      })
        .then((fn) => {
          unlistenTray = fn
        })
        .catch(() => {})
      void listen<string>('sevo:check-update', () => {
        void handleCheckForUpdates(false)
      })
        .then((fn) => {
          unlistenUpdate = fn
        })
        .catch(() => {})
    }

    return () => {
      window.clearInterval(timer)
      window.removeEventListener('focus', onFocus)
      unlistenTray?.()
      unlistenUpdate?.()
    }
  }, [refreshAll, handleCheckForUpdates])

  useEffect(() => {
    if (!isTauriRuntime() || startupUpdateCheckedRef.current) return
    startupUpdateCheckedRef.current = true
    const timer = window.setTimeout(() => {
      void handleCheckForUpdates(true)
    }, 4500)
    return () => window.clearTimeout(timer)
  }, [handleCheckForUpdates])

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current)
      }
    }
  }, [])

  const handleRunSelfCheck = async (proposalId: string) => {
    setBusyId(proposalId)
    try {
      const res = await api.runSelfCheck(proposalId, false)
      setCheckResults((prev) => ({ ...prev, [proposalId]: res }))
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyId(null)
    }
  }

  const handleApprove = async (proposalId: string) => {
    setBusyId(proposalId)
    try {
      const res = await api.approveProposal(proposalId)
      showToast(`已采纳并写入《${res.updatedNote.title}》`, 'success')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyId(null)
    }
  }

  const handleDismissProposal = async (proposalId: string) => {
    setBusyId(proposalId)
    try {
      await api.dismissProposal(proposalId)
      setCheckResults((prev) => {
        const copy = { ...prev }
        delete copy[proposalId]
        return copy
      })
      showToast('已忽略该改动建议', 'info')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      throw err
    } finally {
      setBusyId(null)
    }
  }

  const handleClearApproved = async () => {
    setClearingApproved(true)
    try {
      const removed = await api.clearApprovedProposals()
      showToast(
        removed > 0 ? `已清理 ${removed} 条已采纳记录` : '暂无可清理的已采纳记录',
        removed > 0 ? 'success' : 'info'
      )
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      throw err
    } finally {
      setClearingApproved(false)
    }
  }

  const handleToggleIngestSource = async (sourceId: string, enabled: boolean) => {
    if (togglingSourceId !== null) return
    setTogglingSourceId(sourceId)
    try {
      const next = await api.toggleIngestSource(sourceId, enabled)
      setIngestState(next)
      const label = next.sources.find((s) => s.id === sourceId)?.label ?? sourceId
      showToast(
        enabled ? `已启用「${label}」` : `已暂停「${label}」`,
        enabled ? 'success' : 'info'
      )
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTogglingSourceId(null)
    }
  }

  const handleScanSessions = async (sources?: string[]): Promise<ScanSessionsResult | null> => {
    if (scanningTarget !== null) return null
    const targetKey = sources && sources.length === 1 ? sources[0] : '__all__'
    setScanningTarget(targetKey)
    try {
      const res = await api.scanSessions(sources)
      if (sources && sources.length === 1) {
        const label = ingestState?.sources.find((s) => s.id === sources[0])?.label ?? sources[0]
        showToast(
          `已扫描「${label}」，新增 ${res.totalAdded} 条线索`,
          res.totalAdded > 0 ? 'success' : 'info'
        )
      } else {
        showToast(
          `已扫描 ${res.sources.length} 个已启用源，新增 ${res.totalAdded} 条线索`,
          res.totalAdded > 0 ? 'success' : 'info'
        )
      }
      await refreshAll()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setScanningTarget(null)
    }
  }

  const handleCurateClues = async (
    clueIds?: string[],
    engine?: string
  ): Promise<CurateResult | null> => {
    if (curatingTarget !== null) return null
    const targetKey = clueIds && clueIds.length === 1 ? clueIds[0] : '__all__'
    setCuratingTarget(targetKey)
    try {
      const res = await api.curateClues(clueIds, engine)
      if (res.createdProposalCount > 0) {
        const noisePart = res.dismissedCount > 0 ? `，过滤 ${res.dismissedCount} 条噪音` : ''
        showToast(`总编已生成 ${res.createdProposalCount} 条提案${noisePart}`, 'success')
      } else {
        const warningSuffix = res.warnings.length > 0 ? `（${res.warnings[0]}）` : ''
        showToast(
          `已核实 ${res.processedCount} 条线索，过滤 ${res.dismissedCount} 条噪音，未生成新提案${warningSuffix}`,
          'info'
        )
      }
      await refreshAll()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setCuratingTarget(null)
    }
  }

  const handleDismissClue = async (clueId: string) => {
    if (dismissingClueId !== null) return
    setDismissingClueId(clueId)
    try {
      await api.dismissClue(clueId)
      showToast('已忽略该条线索', 'info')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setDismissingClueId(null)
    }
  }

  const handleClearProcessedClues = async () => {
    if (clearingProcessedClues) return
    setClearingProcessedClues(true)
    try {
      const removed = await api.clearProcessedClues()
      showToast(
        removed > 0 ? `已清理 ${removed} 条已处理线索` : '暂无可清理的已处理线索',
        removed > 0 ? 'success' : 'info'
      )
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setClearingProcessedClues(false)
    }
  }

  const handlePromoteToTeam = async (noteId: string, title: string) => {
    try {
      const item = await api.promoteToTeam(noteId, `分享《${title}》到项目协作`)
      if (item.status === 'published') {
        showToast(`《${title}》已直接发布到项目「${item.project}」共享库`, 'success')
      } else {
        showToast(`《${title}》已投递到项目「${item.project}」待审队列`, 'success')
      }
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleAddHabit = async (ruleText: string) => {
    try {
      await api.addHabit(ruleText)
      showToast('已添加整理习惯', 'success')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      throw err
    }
  }

  const handleUpdateHabit = async (id: number, ruleText: string) => {
    try {
      await api.updateHabit(id, ruleText)
      showToast('已更新整理习惯', 'success')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      throw err
    }
  }

  const handleDeleteHabit = async (id: number) => {
    try {
      await api.deleteHabit(id)
      showToast('已删除整理习惯', 'info')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleUpsertProjectSpace = async (
    project: string,
    mode: ProjectSpaceMode,
    localRole: ProjectSpaceRole
  ) => {
    setTeamBusy(true)
    try {
      const next = await api.upsertProjectSpace(project, mode, localRole)
      setTeamState(next)
      setOverview(await api.getOverview())
      showToast(
        `已更新项目「${project}」协作配置（${mode === 'peer' ? '平等互信' : localRole === 'maintainer' ? '审稿 · 维护者' : '审稿 · 协作者'}）`,
        'success'
      )
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const handleRemoveProjectSpace = async (project: string) => {
    setTeamBusy(true)
    try {
      const next = await api.removeProjectSpace(project)
      setTeamState(next)
      await refreshAll(true)
      showToast(`已退出项目「${project}」的共享协作（本地已拉取的共享笔记仍保留）`, 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const handleDismissTeamInboxItem = async (inboxId: string) => {
    setTeamBusy(true)
    try {
      const next = await api.dismissTeamInboxItem(inboxId)
      setTeamState(next)
      showToast('已忽略该条待审投稿', 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const formatPeerSyncMessage = (res: SyncPeerResult, paired = false): { message: string; tone: ToastTone } => {
    if (!res.ok) {
      return {
        message: `${paired ? '配对后同步' : '与'}「${res.deviceName}」${paired ? '未完成' : '同步失败'}：${res.message || '请稍后重试'}`,
        tone: 'error',
      }
    }
    const prefix = paired ? `已配对并同步「${res.deviceName}」` : `已与「${res.deviceName}」同步`
    const hasDelta =
      res.pulledNotes > 0 ||
      res.pushedNotes > 0 ||
      res.syncedHabits > 0 ||
      res.deliveredInboxItems > 0
    const detail = hasDelta
      ? `拉取 ${res.pulledNotes} 篇、推送 ${res.pushedNotes} 篇`
      : res.message || '已是最新'
    const conflictSuffix =
      res.conflictProposals > 0
        ? `；发现 ${res.conflictProposals} 处并发修改，已生成待审合并提案`
        : ''
    return {
      message: `${prefix}：${detail}${conflictSuffix}`,
      tone: res.conflictProposals > 0 ? 'info' : 'success',
    }
  }

  const handleUpdateP2pSettings = async (
    enabled: boolean,
    lanOnly: boolean,
    deviceName: string
  ) => {
    if (p2pSettingsBusy) return
    const prev = p2pState
    setP2pSettingsBusy(true)
    try {
      const next = await api.updateP2pSettings(enabled, lanOnly, deviceName)
      setP2pState(next)
      if (prev && prev.enabled !== next.enabled) {
        showToast(
          next.enabled ? '已开启本机端到端加密直连' : '已关闭本机加密直连',
          next.enabled ? 'success' : 'info'
        )
      } else if (prev && prev.lanOnly !== next.lanOnly) {
        showToast(
          next.lanOnly
            ? '已切换为仅限局域网模式（E2EE · 零公网外联）'
            : '已恢复默认端到端加密直连模式',
          'info'
        )
      } else if (prev && prev.deviceName !== next.deviceName) {
        showToast(`本机设备名称已更新为「${next.deviceName}」`, 'success')
      } else {
        showToast('已更新加密直连设置', 'success')
      }
      await refreshAll(true)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setP2pSettingsBusy(false)
    }
  }

  const handleCreatePairingTicket = async (
    role: PeerRole,
    options?: {
      projects?: string[]
      spaceMode?: ProjectSpaceMode
      inviteeRole?: ProjectSpaceRole
    }
  ): Promise<PairingTicketInfo | null> => {
    if (pairingBusy) return null
    setPairingBusy(true)
    try {
      const info = await api.createPairingTicket(role, options)
      if (role === 'personal') {
        showToast('已生成「我的设备」一次性配对码', 'success')
      } else {
        showToast(`已生成「${info.projects.join('、')}」项目协作配对码`, 'success')
        await refreshAll(true)
      }
      return info
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setPairingBusy(false)
    }
  }

  const handleUpdatePeerProjects = async (endpointId: string, sharedProjects: string[]) => {
    try {
      const next = await api.updatePeerSharedProjects(endpointId, sharedProjects)
      setP2pState(next)
      await refreshAll(true)
      showToast('已更新该协作设备的共享项目范围', 'success')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleAcceptPairingTicket = async (ticket: string): Promise<SyncPeerResult | null> => {
    if (acceptingTicket) return null
    setAcceptingTicket(true)
    try {
      const res = await api.acceptPairingTicket(ticket)
      const feedback = formatPeerSyncMessage(res, true)
      showToast(feedback.message, feedback.tone)
      await refreshAll()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setAcceptingTicket(false)
    }
  }

  const handleSyncPeer = async (endpointId: string) => {
    if (syncingPeerId !== null || syncingAllPeers) return
    setSyncingPeerId(endpointId)
    try {
      const res = await api.syncPeer(endpointId)
      const feedback = formatPeerSyncMessage(res, false)
      showToast(feedback.message, feedback.tone)
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncingPeerId(null)
    }
  }

  const handleSyncAllPeers = async () => {
    if (syncingAllPeers || syncingPeerId !== null) return
    setSyncingAllPeers(true)
    try {
      const results = await api.syncAllPeers()
      if (results.length === 0) {
        showToast('当前暂无已配对设备可同步', 'info')
      } else {
        const okCount = results.filter((r) => r.ok).length
        const failCount = results.length - okCount
        const pulled = results.reduce((sum, r) => sum + r.pulledNotes, 0)
        const pushed = results.reduce((sum, r) => sum + r.pushedNotes, 0)
        const conflicts = results.reduce((sum, r) => sum + r.conflictProposals, 0)
        const deltaText =
          pulled > 0 || pushed > 0 ? `：拉取 ${pulled} 篇、推送 ${pushed} 篇` : '，内容已是最新'
        const failSuffix = failCount > 0 ? `（${failCount} 台连接失败）` : ''
        const conflictSuffix =
          conflicts > 0 ? `；发现 ${conflicts} 处并发修改，已生成待审合并提案` : ''
        showToast(
          `已完成 ${okCount}/${results.length} 台设备同步${deltaText}${failSuffix}${conflictSuffix}`,
          failCount > 0 && okCount === 0 ? 'error' : conflicts > 0 || failCount > 0 ? 'info' : 'success'
        )
      }
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSyncingAllPeers(false)
    }
  }

  const handleRemovePeer = async (endpointId: string) => {
    if (removingPeerId !== null) return
    const targetName =
      p2pState?.peers.find((peer) => peer.endpointId === endpointId)?.deviceName ?? '该设备'
    setRemovingPeerId(endpointId)
    try {
      const next = await api.removeTrustedPeer(endpointId)
      setP2pState(next)
      showToast(`已移除信任设备「${targetName}」`, 'info')
      await refreshAll(true)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setRemovingPeerId(null)
    }
  }

  const handleCheckTeamSync = async () => {
    setTeamBusy(true)
    try {
      const allPeers = p2pState?.enabled ? p2pState.peers : []
      const teamPeers = allPeers.filter((peer) => peer.role === 'team')
      const targetPeers = teamPeers.length > 0 ? teamPeers : allPeers

      let syncResults: SyncPeerResult[] = []
      if (targetPeers.length > 0) {
        if (teamPeers.length > 0) {
          syncResults = await Promise.all(
            teamPeers.map((peer) =>
              api.syncPeer(peer.endpointId).catch(
                (err): SyncPeerResult => ({
                  endpointId: peer.endpointId,
                  deviceName: peer.deviceName,
                  role: peer.role,
                  ok: false,
                  message: err instanceof Error ? err.message : String(err),
                  pulledNotes: 0,
                  pushedNotes: 0,
                  conflictProposals: 0,
                  syncedHabits: 0,
                  deliveredInboxItems: 0,
                  syncedAt: '',
                })
              )
            )
          )
        } else {
          syncResults = await api.syncAllPeers().catch(() => [])
        }
      }

      const next = await api.checkTeamSync()
      setTeamState(next)
      await refreshAll()

      if (syncResults.length > 0) {
        const okCount = syncResults.filter((r) => r.ok).length
        const pulled = syncResults.reduce((sum, r) => sum + r.pulledNotes, 0)
        const conflicts = syncResults.reduce((sum, r) => sum + r.conflictProposals, 0)
        const conflictSuffix =
          conflicts > 0 ? `；发现 ${conflicts} 处并发修改，已生成待审合并提案` : ''
        if (okCount === 0) {
          showToast(
            `团队节点暂不可达，已刷新本地副本 · ${next.lastSyncedAt}`,
            'info'
          )
        } else if (pulled > 0) {
          showToast(
            `已从 ${okCount} 台节点拉取 ${pulled} 篇团队笔记 · ${next.lastSyncedAt}${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        } else {
          showToast(
            `已检查 ${okCount} 台节点同步，团队副本已是最新 · ${next.lastSyncedAt}${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        }
      } else {
        showToast(`团队同步已更新 · 已同步 · ${next.lastSyncedAt}`, 'success')
      }
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const handlePublishRelease = async (project?: string) => {
    setTeamBusy(true)
    try {
      const res = await api.publishTeamRelease(project)
      setTeamState(res.teamState)
      setOverview(await api.getOverview())
      await refreshAll(true)
      showToast(
        project
          ? `已发布项目「${project}」更新（${res.releasedCount} 项） · ${res.teamState.lastSyncedAt}`
          : `已合并并发布共享更新（${res.releasedCount} 项） · ${res.teamState.lastSyncedAt}`,
        'success'
      )
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const handleToggleSkillSync = async (enabled: boolean) => {
    if (skillSyncBusy) return
    setSkillSyncBusy(true)
    try {
      const next = await api.toggleSkillSync(enabled)
      setSkillSyncState(next)
      await refreshAll(true)
      showToast(
        enabled
          ? `已开启全局 Skills 自动同步（共 ${next.syncedCount} 项）`
          : '已暂停全局 Skills 自动同步',
        enabled ? 'success' : 'info'
      )
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSkillSyncBusy(false)
    }
  }

  const handleSyncAllSkills = async () => {
    if (skillSyncBusy) return
    setSkillSyncBusy(true)
    try {
      const next = await api.syncAllSkills()
      setSkillSyncState(next)
      await refreshAll(true)
      showToast(`已同步 ${next.syncedCount} 个项目的全局 Skills`, 'success')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSkillSyncBusy(false)
    }
  }

  const handleRevealDataDir = async () => {
    if (!overview?.dataDir) return
    try {
      await api.revealInExplorer(overview.dataDir)
    } catch (err) {
      showToast(err instanceof Error ? err.message : '无法打开本地数据目录', 'error')
    }
  }

  const handleProjectMappingChanged = useCallback(async () => {
    setProjectVersion((v) => v + 1)
    await refreshAll()
  }, [refreshAll])

  const handleOpenProjectMapping = useCallback(() => {
    setIngestSubTab('projects')
    setTab('ingest')
  }, [])

  const handleOpenCuratorEngines = useCallback(() => {
    setIngestSubTab('engines')
    setTab('ingest')
  }, [])

  const handleRefreshCuratorEngines = async () => {
    setRefreshingEngines(true)
    try {
      const next = await api.listCuratorEngines()
      setCuratorEngines(next)
      const ready = next.filter((e) => e.available).length
      showToast(`已重新探测提炼引擎：${ready} / ${next.length} 项就绪`, 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setRefreshingEngines(false)
    }
  }

  const handleSaveCuratorEngine = async (
    config: CuratorEngineConfigInput
  ): Promise<boolean> => {
    setSavingEngine(true)
    try {
      const next = await api.saveCuratorEngine(config)
      setCuratorEngines(next)
      showToast(`已保存提炼引擎「${config.label}」`, 'success')
      return true
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return false
    } finally {
      setSavingEngine(false)
    }
  }

  const handleDeleteCuratorEngine = async (engineId: string) => {
    setSavingEngine(true)
    try {
      const target = curatorEngines.find((e) => e.id === engineId)
      const next = await api.deleteCuratorEngine(engineId)
      setCuratorEngines(next)
      showToast(
        target?.builtin ? `已重置「${target.label}」为默认预设` : '已删除自定义引擎',
        'info'
      )
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingEngine(false)
    }
  }

  const handleSetDefaultCuratorEngine = async (engineId: string) => {
    setSavingEngine(true)
    try {
      const next = await api.setDefaultCuratorEngine(engineId)
      setCuratorEngines(next)
      const target = next.find((e) => e.id === engineId)
      showToast(`已将「${target?.label ?? engineId}」设为默认提炼引擎`, 'success')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingEngine(false)
    }
  }

  const handleTestCuratorEngine = async (
    engineId: string
  ): Promise<CuratorEngineTestResult | null> => {
    setTestingEngineId(engineId)
    try {
      const res = await api.testCuratorEngine(engineId)
      showToast(res.message, res.ok ? 'success' : 'error')
      if (res.ok && res.availableModels.length > 0) {
        const refreshed = await api.listCuratorEngines().catch(() => null)
        if (refreshed) {
          setCuratorEngines(refreshed)
        }
      }
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setTestingEngineId(null)
    }
  }

  const pendingCount = overview?.pendingCount ?? 0
  const clueCount = overview?.clueCount ?? clues.filter((c) => c.status === 'pending').length
  const totalNoteCount = (overview?.personalNoteCount ?? 0) + (overview?.teamNoteCount ?? 0)
  const queuedTeamCount = teamState?.inbox.filter((i) => i.status === 'queued').length ?? 0
  const syncedSkillCount = skillSyncState?.syncedCount ?? overview?.syncedSkillCount ?? 0
  const skillSyncEnabled = skillSyncState?.enabled ?? true
  const trustedPeerCount = p2pState?.peers.length ?? 0
  const deliveryBadgeCount = (skillSyncEnabled ? syncedSkillCount : 0) + trustedPeerCount
  const mcpBinaryPath = overview?.mcpBinaryPath || 'sevo-mcp.exe'
  const dataDir = overview?.dataDir || '默认本地数据目录'

  const { enabledIngestCount, totalIngestCount } = useMemo(() => {
    const list = ingestState?.sources ?? []
    return {
      enabledIngestCount: list.filter((s) => s.enabled).length,
      totalIngestCount: list.length,
    }
  }, [ingestState])

  return (
    <div className="flex h-screen flex-col overflow-clip border border-zinc-950/[0.07] bg-[#F5F5F7]">
      <WindowTitleBar />

      <SidebarLayout
        navbar={
          <Navbar>
            <NavbarSection>
              <NavbarItem current>Sevo</NavbarItem>
            </NavbarSection>
          </Navbar>
        }
        sidebar={
          <Sidebar>
            <SidebarBody className="pt-3!">
              <div className="space-y-1">
                <div className="px-2.5 text-[11px] font-medium tracking-wide text-zinc-400">
                  工作台
                </div>
                <SidebarSection>
                  <SidebarItem current={tab === 'pending'} onClick={() => setTab('pending')}>
                    <Inbox data-slot="icon" strokeWidth={1.75} />
                    <SidebarLabel className="text-[13px]">待处理</SidebarLabel>
                    {pendingCount > 0 ? (
                      <Badge
                        color="amber"
                        className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums"
                      >
                        {pendingCount}
                      </Badge>
                    ) : clueCount > 0 ? (
                      <Badge
                        color="zinc"
                        className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums"
                      >
                        {clueCount}
                      </Badge>
                    ) : null}
                  </SidebarItem>

                  <SidebarItem current={tab === 'knowledge'} onClick={() => setTab('knowledge')}>
                    <BookOpen data-slot="icon" strokeWidth={1.75} />
                    <SidebarLabel className="text-[13px]">知识库</SidebarLabel>
                    {totalNoteCount > 0 && (
                      <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400">
                        {totalNoteCount}
                      </span>
                    )}
                  </SidebarItem>
                </SidebarSection>
              </div>

              <div className="mt-5 space-y-1">
                <div className="px-2.5 text-[11px] font-medium tracking-wide text-zinc-400">
                  流转与连接
                </div>
                <SidebarSection>
                  <SidebarItem current={tab === 'ingest'} onClick={() => setTab('ingest')}>
                    <ArrowDownToLine data-slot="icon" strokeWidth={1.75} />
                    <SidebarLabel className="text-[13px]">采集与接入</SidebarLabel>
                    {totalIngestCount > 0 && (
                      <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400">
                        {enabledIngestCount}/{totalIngestCount}
                      </span>
                    )}
                  </SidebarItem>

                  <SidebarItem current={tab === 'delivery'} onClick={() => setTab('delivery')}>
                    <ArrowUpFromLine data-slot="icon" strokeWidth={1.75} />
                    <SidebarLabel className="text-[13px]">分发与同步</SidebarLabel>
                    {queuedTeamCount > 0 ? (
                      <Badge
                        color="amber"
                        className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums"
                      >
                        {queuedTeamCount}
                      </Badge>
                    ) : deliveryBadgeCount > 0 ? (
                      <span
                        title={`全局 Skills ${skillSyncEnabled ? syncedSkillCount : 0} 项 · 已配对设备 ${trustedPeerCount} 台`}
                        className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400"
                      >
                        {deliveryBadgeCount}
                      </span>
                    ) : null}
                  </SidebarItem>
                </SidebarSection>
              </div>
            </SidebarBody>

            <SidebarFooter className="space-y-1 border-t-zinc-950/[0.045]! px-3.5! py-2.5!">
              <div className="flex items-center justify-between gap-2 px-2 py-0.5">
                <span className="font-mono text-[10.5px] leading-none text-zinc-400">
                  v{appVersion}
                </span>
                {availableUpdate ? (
                  <button
                    type="button"
                    onClick={() => setUpdateModalOpen(true)}
                    className="inline-flex items-center gap-1 rounded-md bg-emerald-500/[0.11] px-1.5 py-1 text-[10.5px] leading-none font-medium text-emerald-700 transition-colors hover:bg-emerald-500/[0.18]"
                  >
                    <Download className="size-3 shrink-0" strokeWidth={1.9} />
                    <span>更新 v{availableUpdate.version}</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    disabled={checkingUpdate}
                    onClick={() => void handleCheckForUpdates(false)}
                    className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[10.5px] leading-none font-medium text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.04] hover:text-zinc-600 disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`size-2.5 shrink-0 ${checkingUpdate ? 'animate-spin' : ''}`}
                      strokeWidth={1.9}
                    />
                    <span>{checkingUpdate ? '检查中…' : '检查更新'}</span>
                  </button>
                )}
              </div>

              {overview?.dataDir && (
                <button
                  type="button"
                  onClick={() => void handleRevealDataDir()}
                  title={`在资源管理器中打开：${overview.dataDir}`}
                  className="group flex w-full items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-[11px] leading-none text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.04] hover:text-zinc-600"
                >
                  <FolderOpen
                    className="size-3.5 shrink-0 text-zinc-400/85 transition-colors duration-150 group-hover:text-zinc-600"
                    strokeWidth={1.75}
                  />
                  <span className="min-w-0 flex-1 truncate font-mono text-[10.5px]">
                    {overview.dataDir}
                  </span>
                </button>
              )}
            </SidebarFooter>
          </Sidebar>
        }
      >
        {loadError && (
          <div className="mb-4 flex items-start justify-between gap-4 rounded-xl border border-red-200/80 bg-red-50/90 px-4 py-3 text-[13px] text-red-800 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="min-w-0">
              <div className="font-semibold">初始化数据加载失败</div>
              <div className="mt-0.5 break-all text-xs text-red-700">{loadError}</div>
            </div>
            <button
              type="button"
              onClick={() => void refreshAll()}
              className="shrink-0 rounded-md border border-red-200 bg-white px-2.5 py-1 text-xs font-medium text-red-700 transition-colors hover:bg-red-100/70"
            >
              重试
            </button>
          </div>
        )}

        {tab === 'pending' && (
          <PendingView
            proposals={proposals}
            clues={clues}
            curatorEngines={curatorEngines}
            habits={habits}
            checkResults={checkResults}
            pushedNoteIds={pushedNoteIds}
            busyId={busyId}
            clearingApproved={clearingApproved}
            scanningSessions={scanningTarget !== null}
            curatingTarget={curatingTarget}
            dismissingClueId={dismissingClueId}
            clearingProcessedClues={clearingProcessedClues}
            onRunSelfCheck={handleRunSelfCheck}
            onApprove={(id) => void handleApprove(id)}
            onDismiss={handleDismissProposal}
            onClearApproved={handleClearApproved}
            onScanSessions={() => handleScanSessions()}
            onCurateClues={handleCurateClues}
            onDismissClue={handleDismissClue}
            onClearProcessedClues={handleClearProcessedClues}
            onPromoteToTeam={(noteId, title) => void handlePromoteToTeam(noteId, title)}
            onAddHabit={handleAddHabit}
            onUpdateHabit={handleUpdateHabit}
            onDeleteHabit={handleDeleteHabit}
            onOpenProjectMapping={handleOpenProjectMapping}
            onOpenCuratorEngines={handleOpenCuratorEngines}
          />
        )}

        {tab === 'knowledge' && (
          <KnowledgeView
            lastSyncedAt={overview?.lastSyncedAt ?? '--:--'}
            onPromoteToTeam={(noteId, title) => void handlePromoteToTeam(noteId, title)}
            onNotesChanged={() => void refreshAll()}
            onNotify={showToast}
            onOpenProjectMapping={handleOpenProjectMapping}
            projectVersion={projectVersion}
            pushedNoteIds={pushedNoteIds}
          />
        )}

        {tab === 'ingest' && (
          <IngestView
            activeSubTab={ingestSubTab}
            onSubTabChange={setIngestSubTab}
            ingestState={ingestState}
            curatorEngines={curatorEngines}
            refreshingEngines={refreshingEngines}
            savingEngine={savingEngine}
            testingEngineId={testingEngineId}
            scanningTarget={scanningTarget}
            togglingSourceId={togglingSourceId}
            mcpBinaryPath={mcpBinaryPath}
            dataDir={dataDir}
            onScanSessions={handleScanSessions}
            onToggleIngestSource={handleToggleIngestSource}
            onProjectMappingChanged={handleProjectMappingChanged}
            onRefreshCuratorEngines={handleRefreshCuratorEngines}
            onSaveCuratorEngine={handleSaveCuratorEngine}
            onDeleteCuratorEngine={handleDeleteCuratorEngine}
            onSetDefaultCuratorEngine={handleSetDefaultCuratorEngine}
            onTestCuratorEngine={handleTestCuratorEngine}
            onNotify={showToast}
          />
        )}

        {tab === 'delivery' && (
          <DeliveryView
            activeSubTab={deliverySubTab}
            onSubTabChange={setDeliverySubTab}
            skillSyncState={skillSyncState}
            skillSyncBusy={skillSyncBusy}
            teamState={teamState}
            teamBusy={teamBusy}
            projects={projects}
            p2pState={p2pState}
            p2pSettingsBusy={p2pSettingsBusy}
            pairingBusy={pairingBusy}
            acceptingTicket={acceptingTicket}
            syncingPeerId={syncingPeerId}
            syncingAllPeers={syncingAllPeers}
            removingPeerId={removingPeerId}
            onToggleSkillSync={(enabled) => void handleToggleSkillSync(enabled)}
            onSyncAllSkills={() => void handleSyncAllSkills()}
            onUpsertProjectSpace={(project, mode, role) =>
              void handleUpsertProjectSpace(project, mode, role)
            }
            onRemoveProjectSpace={(project) => void handleRemoveProjectSpace(project)}
            onDismissInboxItem={(inboxId) => void handleDismissTeamInboxItem(inboxId)}
            onCheckTeamSync={() => void handleCheckTeamSync()}
            onPublishRelease={(project) => void handlePublishRelease(project)}
            onUpdateP2pSettings={handleUpdateP2pSettings}
            onCreatePairingTicket={handleCreatePairingTicket}
            onUpdatePeerProjects={handleUpdatePeerProjects}
            onAcceptPairingTicket={handleAcceptPairingTicket}
            onSyncPeer={handleSyncPeer}
            onSyncAllPeers={handleSyncAllPeers}
            onRemovePeer={handleRemovePeer}
            onNotify={showToast}
          />
        )}
      </SidebarLayout>

      <UpdateModal
        open={updateModalOpen}
        update={availableUpdate}
        installing={installingUpdate}
        downloadedBytes={updateDownloadedBytes}
        totalBytes={updateTotalBytes}
        onClose={() => setUpdateModalOpen(false)}
        onInstall={() => void handleInstallUpdate()}
      />

      {/* 右下角固定浮动 Toast（不占位、零布局抖动） */}
      <div
        aria-live="polite"
        aria-atomic="true"
        className="pointer-events-none fixed right-5 bottom-5 z-50 flex max-w-sm justify-end"
      >
        <AnimatePresence initial={false} mode="wait">
          {toast && (
            <motion.div
              key={toast.id}
              role="status"
              initial={{ opacity: 0, y: 10, scale: 0.98 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 6, scale: 0.98 }}
              transition={{ duration: 0.18, ease: [0.2, 0, 0, 1] }}
              className="pointer-events-auto flex items-center gap-2.5 rounded-xl bg-white/95 py-2.5 pr-2.5 pl-3.5 text-[13px] leading-5 font-medium tabular-nums text-zinc-800 shadow-[0_4px_12px_rgba(15,23,42,0.08),0_12px_28px_-6px_rgba(15,23,42,0.12)] ring-1 ring-zinc-950/[0.08] backdrop-blur-md"
            >
              {toast.tone === 'error' ? (
                <ExclamationCircleIcon className="size-4 shrink-0 text-red-500" />
              ) : toast.tone === 'info' ? (
                <InformationCircleIcon className="size-4 shrink-0 text-amber-500" />
              ) : (
                <CheckCircleIcon className="size-4 shrink-0 text-emerald-600" />
              )}
              <span className="min-w-0 break-words text-zinc-800">{toast.message}</span>
              <button
                type="button"
                onClick={dismissToast}
                aria-label="关闭提示"
                className="ml-0.5 inline-flex size-6 shrink-0 items-center justify-center rounded-md text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-100 hover:text-zinc-700"
              >
                <XMarkIcon className="size-3.5" />
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  )
}
