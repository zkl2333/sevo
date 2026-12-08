import { useCallback, useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api, isTauriRuntime } from '../api'
import type {
  AgentHubState,
  AutomationRuntimeState,
  AutomationSettings,
  Clue,
  CurateProgressEvent,
  CurateResult,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  CuratorModelOption,
  EngineCooldownInfo,
  IngestState,
  Overview,
  P2pState,
  PairingTicketInfo,
  PeerRole,
  ProjectRuleGroup,
  ProjectSpaceMode,
  ProjectSpaceRole,
  Proposal,
  RsiHealthReport,
  RsiSkillIssueItem,
  ScanSessionsResult,
  SkillSyncState,
  SyncPeerResult,
  TeamState,
  TriageProgressEvent,
} from '../types'
import type { ToastTone } from './useToast'

function formatPeerSyncMessage(
  res: SyncPeerResult,
  paired = false
): { message: string; tone: ToastTone } {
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

export function useSevoWorkspace(showToast: (message: string, tone?: ToastTone) => void) {
  const [overview, setOverview] = useState<Overview | null>(null)
  const [proposals, setProposals] = useState<Proposal[]>([])
  const [clues, setClues] = useState<Clue[]>([])
  const [curatorEngines, setCuratorEngines] = useState<CuratorEngineInfo[]>([])
  const [engineCooldowns, setEngineCooldowns] = useState<EngineCooldownInfo[]>([])
  const [discoveringEngineIds, setDiscoveringEngineIds] = useState<Record<string, boolean>>({})
  const [refreshingEngines, setRefreshingEngines] = useState(false)
  const [savingEngine, setSavingEngine] = useState(false)
  const [testingEngineId, setTestingEngineId] = useState<string | null>(null)
  const [teamState, setTeamState] = useState<TeamState | null>(null)
  const [projects, setProjects] = useState<string[]>([])
  const [projectMappings, setProjectMappings] = useState<ProjectRuleGroup[]>([])
  const [ingestState, setIngestState] = useState<IngestState | null>(null)
  const [agentHubState, setAgentHubState] = useState<AgentHubState | null>(null)
  const [skillSyncState, setSkillSyncState] = useState<SkillSyncState | null>(null)
  const [p2pState, setP2pState] = useState<P2pState | null>(null)
  const [pushedNoteIds, setPushedNoteIds] = useState<Record<string, boolean>>({})
  const [busyId, setBusyId] = useState<string | null>(null)
  const [undoingProposalId, setUndoingProposalId] = useState<string | null>(null)
  const [clearingApproved, setClearingApproved] = useState(false)
  const [scanningTarget, setScanningTarget] = useState<string | null>(null)
  const [togglingSourceId, setTogglingSourceId] = useState<string | null>(null)
  const [curatingTarget, setCuratingTarget] = useState<string | null>(null)
  const [curateProgress, setCurateProgress] = useState<CurateProgressEvent | null>(null)
  const [curateStreamText, setCurateStreamText] = useState('')
  const [cancellingCurate, setCancellingCurate] = useState(false)
  const [rsiReport, setRsiReport] = useState<RsiHealthReport | null>(null)
  const [rsiLoading, setRsiLoading] = useState(false)
  const [healingNoteKey, setHealingNoteKey] = useState<string | null>(null)
  const [healingSkillKey, setHealingSkillKey] = useState<string | null>(null)
  const [cleaningRsiNoteId, setCleaningRsiNoteId] = useState<string | null>(null)
  const [synthesizingSkillKey, setSynthesizingSkillKey] = useState<string | null>(null)
  const [noteVersions, setNoteVersions] = useState<Record<string, number>>({})
  const [automationSettings, setAutomationSettings] = useState<AutomationSettings | null>(null)
  const [automationRuntime, setAutomationRuntime] = useState<AutomationRuntimeState | null>(null)
  const [savingAutomation, setSavingAutomation] = useState(false)
  const [testingSlot, setTestingSlot] = useState<'quality' | 'fast' | null>(null)
  const [triagingClues, setTriagingClues] = useState(false)
  const [triageProgress, setTriageProgress] = useState<TriageProgressEvent | null>(null)
  const [cancellingTriage, setCancellingTriage] = useState(false)
  const [dismissingClueId, setDismissingClueId] = useState<string | null>(null)
  const [restoringClueId, setRestoringClueId] = useState<string | null>(null)
  const [clearingProcessedClues, setClearingProcessedClues] = useState(false)
  const [teamBusy, setTeamBusy] = useState(false)
  const [skillSyncBusy, setSkillSyncBusy] = useState(false)
  const [p2pSettingsBusy, setP2pSettingsBusy] = useState(false)
  const [pairingBusy, setPairingBusy] = useState(false)
  const [acceptingTicket, setAcceptingTicket] = useState(false)
  const [syncingPeerId, setSyncingPeerId] = useState<string | null>(null)
  const [syncingAllPeers, setSyncingAllPeers] = useState(false)
  const [removingPeerId, setRemovingPeerId] = useState<string | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [projectVersion, setProjectVersion] = useState(0)

  const refreshingRef = useRef(false)
  const lightRefreshingRef = useRef(false)
  const tauriVisibleRef = useRef(true)
  const effectiveVisibleRef = useRef(
    typeof document !== 'undefined' ? document.visibilityState !== 'hidden' : true
  )
  const lastResumeRefreshAtRef = useRef(0)
  const dirtyWhileHiddenRef = useRef(false)
  const discoveringEngineIdsRef = useRef<Set<string>>(new Set())
  const prevAutomationRunningRef = useRef(false)
  const activeCurateRunIdRef = useRef<string | null>(null)
  const activeTriageRunIdRef = useRef<string | null>(null)

  const isBusyConflictError = (message: string) =>
    message.includes('正在提炼线索中') || message.includes('当前正在执行')

  const refreshAutomationRuntimeQuietly = useCallback(() => {
    void api.getAutomationRuntime().then((rt) => setAutomationRuntime(rt)).catch(() => {})
  }, [])

  const aiBusy =
    Boolean(automationRuntime?.running) ||
    curatingTarget !== null ||
    triagingClues ||
    healingNoteKey !== null ||
    healingSkillKey !== null ||
    synthesizingSkillKey !== null

  const aiBusyLabel =
    curatingTarget !== null
      ? curateProgress?.message || '正在执行总编提炼…'
      : triagingClues
        ? triageProgress?.message || '正在执行快模型初筛…'
        : healingNoteKey !== null
          ? '正在核查并修订笔记…'
          : healingSkillKey !== null
            ? '正在升级工作流 Skill…'
            : synthesizingSkillKey !== null
              ? '正在总结工作流 Skill…'
              : automationRuntime?.running
                ? automationRuntime.detail || '流水线正在后台执行…'
                : ''

  const aiCancellable =
    curatingTarget !== null ||
    triagingClues ||
    Boolean(
      automationRuntime?.running &&
        healingNoteKey === null &&
        healingSkillKey === null &&
        synthesizingSkillKey === null
    )

  const applySnapshot = useCallback(
    (ov: Overview, props: Proposal[], team: TeamState, clueList: Clue[]) => {
      setOverview((prev) => (JSON.stringify(prev) === JSON.stringify(ov) ? prev : ov))
      setProposals((prev) => (JSON.stringify(prev) === JSON.stringify(props) ? prev : props))
      setClues((prev) => (JSON.stringify(prev) === JSON.stringify(clueList) ? prev : clueList))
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
        const [
          ov,
          props,
          team,
          clueList,
          skillState,
          nextIngest,
          nextP2p,
          nextProjects,
          nextMappings,
          personalNotes,
        ] = await Promise.all([
          api.getOverview(),
          api.listProposals(),
          api.getTeamState(),
          api.listClues(),
          api.getSkillSyncState().catch(() => null),
          api.getIngestState().catch(() => null),
          api.getP2pState().catch(() => null),
          api.listProjects().catch(() => []),
          api.listProjectMappings().catch(() => []),
          api.searchNotes('', 'personal', '全部').catch(() => []),
        ])
        setLoadError(null)
        applySnapshot(ov, props, team, clueList)
        const nextVersions: Record<string, number> = {}
        for (const n of personalNotes) {
          nextVersions[n.id] = n.version
        }
        setNoteVersions((prev) =>
          JSON.stringify(prev) === JSON.stringify(nextVersions) ? prev : nextVersions
        )
        setProjects((prev) =>
          JSON.stringify(prev) === JSON.stringify(nextProjects) ? prev : nextProjects
        )
        setProjectMappings((prev) =>
          JSON.stringify(prev) === JSON.stringify(nextMappings) ? prev : nextMappings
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

  const refreshRsiReport = useCallback(
    async (silent = false) => {
      if (!silent) setRsiLoading(true)
      try {
        const report = silent
          ? await api.getRsiHealthReport()
          : await api.refreshRsiHealthReport()
        setRsiReport(report)
      } catch (err) {
        if (!silent) {
          showToast(err instanceof Error ? err.message : String(err), 'error')
        }
      } finally {
        if (!silent) setRsiLoading(false)
      }
    },
    [showToast]
  )

  const refreshAgentHubState = useCallback(async () => {
    try {
      const next = await api.getAgentHubState()
      setAgentHubState((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next))
    } catch {
      // 忽略静默拉取异常
    }
  }, [])

  const refreshEngineCooldowns = useCallback(async () => {
    try {
      const next = await api.listEngineCooldowns()
      setEngineCooldowns((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next))
    } catch {
      // 忽略静默拉取异常
    }
  }, [])

  const syncWindowHiddenAttr = useCallback(() => {
    const visible =
      tauriVisibleRef.current &&
      (typeof document === 'undefined' || document.visibilityState !== 'hidden')
    if (typeof document !== 'undefined') {
      if (visible) {
        delete document.documentElement.dataset.windowHidden
      } else {
        document.documentElement.dataset.windowHidden = 'true'
      }
    }
    return visible
  }, [])

  const refreshLight = useCallback(async () => {
    if (refreshingRef.current || lightRefreshingRef.current) return
    if (!syncWindowHiddenAttr()) return
    lightRefreshingRef.current = true
    try {
      const [ov, props, rt] = await Promise.all([
        api.getOverview(),
        api.listProposals(),
        api.getAutomationRuntime().catch(() => null),
      ])
      setOverview((prev) => (JSON.stringify(prev) === JSON.stringify(ov) ? prev : ov))
      setProposals((prev) => (JSON.stringify(prev) === JSON.stringify(props) ? prev : props))
      if (rt) {
        setAutomationRuntime((prev) => (JSON.stringify(prev) === JSON.stringify(rt) ? prev : rt))
      }
    } catch {
      // 前台兜底轻刷新静默容错，不打断用户当前操作
    } finally {
      lightRefreshingRef.current = false
    }
  }, [syncWindowHiddenAttr])

  const refreshTabSlice = useCallback(
    async (tab: 'dashboard' | 'records' | 'knowledge' | 'skills' | 'tools' | 'sync' | 'settings') => {
      try {
        if (tab === 'dashboard') {
          await refreshAgentHubState()
        } else if (tab === 'records') {
          const [props, clueList] = await Promise.all([
            api.listProposals(),
            api.listClues(),
          ])
          setProposals((prev) => (JSON.stringify(prev) === JSON.stringify(props) ? prev : props))
          setClues((prev) => (JSON.stringify(prev) === JSON.stringify(clueList) ? prev : clueList))
        } else if (tab === 'skills') {
          const [skillState, nextProjects] = await Promise.all([
            api.getSkillSyncState().catch(() => null),
            api.listProjects().catch(() => null),
          ])
          if (skillState) {
            setSkillSyncState((prev) =>
              JSON.stringify(prev) === JSON.stringify(skillState) ? prev : skillState
            )
          }
          if (nextProjects) {
            setProjects((prev) =>
              JSON.stringify(prev) === JSON.stringify(nextProjects) ? prev : nextProjects
            )
          }
        } else if (tab === 'tools') {
          const [nextIngest] = await Promise.all([
            api.getIngestState().catch(() => null),
            refreshAgentHubState(),
          ])
          if (nextIngest) {
            setIngestState((prev) =>
              JSON.stringify(prev) === JSON.stringify(nextIngest) ? prev : nextIngest
            )
          }
        } else if (tab === 'sync') {
          const [team, nextP2p, nextProjects] = await Promise.all([
            api.getTeamState().catch(() => null),
            api.getP2pState().catch(() => null),
            api.listProjects().catch(() => null),
          ])
          if (team) {
            setTeamState((prev) => (JSON.stringify(prev) === JSON.stringify(team) ? prev : team))
          }
          if (nextP2p) {
            setP2pState((prev) => (JSON.stringify(prev) === JSON.stringify(nextP2p) ? prev : nextP2p))
          }
          if (nextProjects) {
            setProjects((prev) =>
              JSON.stringify(prev) === JSON.stringify(nextProjects) ? prev : nextProjects
            )
          }
        } else if (tab === 'settings') {
          const [nextIngest, nextMappings] = await Promise.all([
            api.getIngestState().catch(() => null),
            api.listProjectMappings().catch(() => null),
          ])
          if (nextIngest) {
            setIngestState((prev) =>
              JSON.stringify(prev) === JSON.stringify(nextIngest) ? prev : nextIngest
            )
          }
          if (nextMappings) {
            setProjectMappings((prev) =>
              JSON.stringify(prev) === JSON.stringify(nextMappings) ? prev : nextMappings
            )
          }
        }
      } catch {
        // 切换页签时的轻刷新静默容错
      }
    },
    [refreshAgentHubState]
  )

  useEffect(() => {
    void refreshAll(false)
    void api
      .listCuratorEngines()
      .then((engines) => setCuratorEngines(engines))
      .catch(() => {})
    void refreshEngineCooldowns()
    void api
      .getAutomationSettings()
      .then((s) => setAutomationSettings(s))
      .catch(() => {})
    void api
      .getAutomationRuntime()
      .then((rt) => setAutomationRuntime(rt))
      .catch(() => {})
    void refreshAgentHubState()
    void refreshRsiReport(true)
  }, [refreshAll, refreshAgentHubState, refreshEngineCooldowns, refreshRsiReport])

  useEffect(() => {
    const nowRunning = Boolean(automationRuntime?.running)
    if (prevAutomationRunningRef.current && !nowRunning) {
      void refreshRsiReport(true)
      void refreshEngineCooldowns()
    }
    prevAutomationRunningRef.current = nowRunning
  }, [automationRuntime?.running, refreshEngineCooldowns, refreshRsiReport])

  // 总编流式进度 & 快模型初筛进度事件订阅（仅 Tauri 桌面端）
  useEffect(() => {
    if (!isTauriRuntime()) return
    let unlistenCurate: (() => void) | undefined
    let unlistenTriage: (() => void) | undefined
    void listen<CurateProgressEvent>('sevo:curate-progress', (event) => {
      const payload = event.payload
      if (!payload || payload.runId !== activeCurateRunIdRef.current) return
      setCurateProgress(payload)
      if (payload.chunk) {
        setCurateStreamText((prev) => {
          const next = prev + payload.chunk
          return next.length > 6000 ? next.slice(-6000) : next
        })
      }
    })
      .then((fn) => {
        unlistenCurate = fn
      })
      .catch(() => {})
    void listen<TriageProgressEvent>('sevo:triage-progress', (event) => {
      const payload = event.payload
      if (!payload || payload.runId !== activeTriageRunIdRef.current) return
      setTriageProgress(payload)
    })
      .then((fn) => {
        unlistenTriage = fn
      })
      .catch(() => {})
    return () => {
      unlistenCurate?.()
      unlistenTriage?.()
    }
  }, [])

  useEffect(() => {
    let disposed = false
    let pollTimer: number | null = null

    const stopPolling = () => {
      if (pollTimer !== null) {
        window.clearInterval(pollTimer)
        pollTimer = null
      }
    }

    const startPolling = () => {
      if (pollTimer !== null || !syncWindowHiddenAttr()) return
      pollTimer = window.setInterval(() => {
        if (syncWindowHiddenAttr()) {
          void refreshLight()
        }
      }, 30_000)
    }

    const triggerResumeRefresh = () => {
      const now = Date.now()
      const hadPendingBackendRefresh = dirtyWhileHiddenRef.current
      if (!hadPendingBackendRefresh && now - lastResumeRefreshAtRef.current < 1500) {
        return
      }
      lastResumeRefreshAtRef.current = now
      dirtyWhileHiddenRef.current = false
      void refreshAll(true)
      refreshAutomationRuntimeQuietly()
      if (hadPendingBackendRefresh) {
        void refreshRsiReport(true)
        void refreshAgentHubState()
      }
    }

    const applyVisibilityChange = () => {
      const prevVisible = effectiveVisibleRef.current
      const nextVisible = syncWindowHiddenAttr()
      effectiveVisibleRef.current = nextVisible
      if (nextVisible) {
        startPolling()
        if (!prevVisible) {
          triggerResumeRefresh()
        }
      } else {
        stopPolling()
      }
    }

    const onVisibilityChange = () => {
      applyVisibilityChange()
    }

    const onFocus = () => {
      if (syncWindowHiddenAttr()) {
        triggerResumeRefresh()
      }
    }

    if (syncWindowHiddenAttr()) {
      startPolling()
    }
    document.addEventListener('visibilitychange', onVisibilityChange)
    window.addEventListener('focus', onFocus)

    let unlistenTray: (() => void) | undefined
    let unlistenAuto: (() => void) | undefined
    let unlistenVisibility: (() => void) | undefined
    if (isTauriRuntime()) {
      const currentWin = getCurrentWindow()
      void Promise.all([currentWin.isVisible(), currentWin.isMinimized()])
        .then(([visible, minimized]) => {
          if (disposed) return
          tauriVisibleRef.current = visible && !minimized
          applyVisibilityChange()
        })
        .catch(() => {})

      void listen<boolean>('sevo:window-visibility', (event) => {
        tauriVisibleRef.current = Boolean(event.payload)
        applyVisibilityChange()
      })
        .then((fn) => {
          if (disposed) {
            fn()
          } else {
            unlistenVisibility = fn
          }
        })
        .catch(() => {})

      void listen<string>('sevo:refresh', () => {
        if (!syncWindowHiddenAttr()) {
          dirtyWhileHiddenRef.current = true
          return
        }
        void refreshAll(true)
        void refreshRsiReport(true)
        void refreshAgentHubState()
        refreshAutomationRuntimeQuietly()
      })
        .then((fn) => {
          if (disposed) {
            fn()
          } else {
            unlistenTray = fn
          }
        })
        .catch(() => {})

      void listen<AutomationRuntimeState>('sevo:automation-status', (event) => {
        if (event.payload) {
          setAutomationRuntime(event.payload)
        }
      })
        .then((fn) => {
          if (disposed) {
            fn()
          } else {
            unlistenAuto = fn
          }
        })
        .catch(() => {})
    }

    return () => {
      disposed = true
      stopPolling()
      document.removeEventListener('visibilitychange', onVisibilityChange)
      window.removeEventListener('focus', onFocus)
      unlistenTray?.()
      unlistenAuto?.()
      unlistenVisibility?.()
      if (typeof document !== 'undefined') {
        delete document.documentElement.dataset.windowHidden
      }
    }
  }, [
    refreshAgentHubState,
    refreshAll,
    refreshAutomationRuntimeQuietly,
    refreshLight,
    refreshRsiReport,
    syncWindowHiddenAttr,
  ])

  const handleApprove = async (proposalId: string) => {
    setBusyId(proposalId)
    try {
      const res = await api.approveProposal(proposalId)
      const isDeleteCleanup = res.proposal.kind === '清理' && !res.proposal.afterText.trim()
      showToast(
        isDeleteCleanup
          ? `已清理移除过时笔记《${res.updatedNote.title}》`
          : res.rebasedWithModel
            ? `已结合最新笔记融合采纳《${res.updatedNote.title}》`
            : `已采纳并写入《${res.updatedNote.title}》`,
        'success'
      )
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setBusyId(null)
    }
  }

  const handleUndoProposal = async (proposalId: string) => {
    if (undoingProposalId !== null) return
    setUndoingProposalId(proposalId)
    try {
      await api.undoProposal(proposalId)
      showToast('已撤回变更并恢复上一版本', 'success')
      await Promise.all([refreshAll(), refreshRsiReport(true)])
      setProjectVersion((v) => v + 1)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setUndoingProposalId(null)
    }
  }

  const handleDismissProposal = async (proposalId: string) => {
    setBusyId(proposalId)
    try {
      await api.dismissProposal(proposalId)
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
      showToast(enabled ? `已启用「${label}」` : `已暂停「${label}」`, enabled ? 'success' : 'info')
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
    const runId = `curate-${Date.now()}`
    activeCurateRunIdRef.current = runId
    setCurateProgress(null)
    setCurateStreamText('')
    setCancellingCurate(false)
    setCuratingTarget(targetKey)
    try {
      const res = await api.curateClues(clueIds, engine, runId)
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
      void refreshRsiReport(true)
      return res
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, message.includes('取消') ? 'info' : 'error')
      }
      return null
    } finally {
      setCuratingTarget(null)
      activeCurateRunIdRef.current = null
      setCurateProgress(null)
      setCurateStreamText('')
      setCancellingCurate(false)
    }
  }

  const handleCancelCurate = async () => {
    const runId = activeCurateRunIdRef.current
    if (!runId || cancellingCurate) return
    setCancellingCurate(true)
    setCurateProgress((prev) =>
      prev
        ? { ...prev, phase: 'cancelling', message: '正在中止本机引擎执行…' }
        : { runId, phase: 'cancelling', engine: '', message: '正在中止本机引擎执行…', chunk: '', totalChars: 0 }
    )
    try {
      await api.cancelCurate(runId)
    } catch {
      setCancellingCurate(false)
    }
  }

  const handleUpdateAutomation = async (next: AutomationSettings) => {
    if (savingAutomation) return
    const prev = automationSettings
    setAutomationSettings(next)
    setSavingAutomation(true)
    try {
      const saved = await api.saveAutomationSettings(next)
      setAutomationSettings(saved)
      const [refreshedEngines, rt] = await Promise.all([
        api.listCuratorEngines().catch(() => null),
        api.getAutomationRuntime().catch(() => null),
      ])
      if (refreshedEngines) setCuratorEngines(refreshedEngines)
      if (rt) setAutomationRuntime(rt)
      void refreshEngineCooldowns()
    } catch (err) {
      setAutomationSettings(prev)
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setSavingAutomation(false)
    }
  }

  const handleRunAutomationNow = async () => {
    try {
      const started = await api.runAutomationPipelineNow()
      if (started) {
        showToast('已启动一轮自动消化流水线', 'info')
      } else {
        showToast('流水线正在运行中', 'info')
      }
      const rt = await api.getAutomationRuntime().catch(() => null)
      if (rt) setAutomationRuntime(rt)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleStopAutomation = async () => {
    try {
      await api.stopAutomationPipeline()
      showToast('正在停止当前流水线…', 'info')
      const rt = await api.getAutomationRuntime().catch(() => null)
      if (rt) setAutomationRuntime(rt)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleTestModelSlot = async (
    role: 'quality' | 'fast'
  ): Promise<CuratorEngineTestResult | null> => {
    setTestingSlot(role)
    try {
      const res = await api.testModelSlot(role)
      showToast(res.message, res.ok ? 'success' : 'error')
      if (res.ok && res.availableModels.length > 0) {
        const refreshed = await api.listCuratorEngines().catch(() => null)
        if (refreshed) setCuratorEngines(refreshed)
      }
      void refreshEngineCooldowns()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setTestingSlot(null)
    }
  }

  const handleCleanupRsiNote = async (noteId: string, title: string) => {
    if (cleaningRsiNoteId !== null) return
    setCleaningRsiNoteId(noteId)
    try {
      await api.deleteNote(noteId)
      showToast(`已清理移除笔记《${title}》，原稿已留存本地备份`, 'success')
      await Promise.all([refreshAll(), refreshRsiReport(true)])
      setProjectVersion((v) => v + 1)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setCleaningRsiNoteId(null)
    }
  }

  const handleDismissRsiRecurrence = async (clueId: string, targetId: string) => {
    try {
      await api.dismissRsiRecurrence(clueId, targetId)
      showToast(
        clueId === 'stale_anchor'
          ? '已忽略该路径变动提醒，更新笔记正文后将自动恢复检查'
          : '已标记为无关，后续不再重复提醒',
        'info'
      )
      await refreshRsiReport(true)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleSelfHealRsiNote = async (
    kind: 'stale_anchor' | 'recurrence',
    noteId: string,
    clueId?: string
  ) => {
    if (healingNoteKey !== null) return
    const key = `${kind}:${noteId}:${clueId ?? ''}`
    setHealingNoteKey(key)
    try {
      const res = await api.selfHealRsiNote(kind, noteId, clueId)
      const msg =
        res.action === 'delete_proposed'
          ? '核查发现该笔记核心机制已随代码重构过时，已在待处理生成清理建议'
          : res.action === 'still_valid'
            ? `核查确认《${res.title}》核心结论仍有效，已自动解除过时提醒`
            : `已对照当前代码生成修订建议《${res.title}》，请前往待处理审阅`
      showToast(msg, 'success')
      await Promise.all([refreshAll(), refreshRsiReport(true)])
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, 'error')
      }
    } finally {
      setHealingNoteKey(null)
    }
  }

  const handleSelfHealRsiSkill = async (item: RsiSkillIssueItem) => {
    if (healingSkillKey !== null) return
    const key = `${item.issueKind}:${item.slug}:${item.relatedClueId || item.overlapSlug}`
    setHealingSkillKey(key)
    try {
      const res = await api.selfHealRsiSkill(item.slug, item.issueKind, {
        clueId: item.relatedClueId || undefined,
        overlapSlug: item.overlapSlug || undefined,
      })
      showToast(
        `已生成工作流 Skill 修订提案《${res.title}》，请前往待处理审阅`,
        'success'
      )
      await Promise.all([refreshAll(), refreshRsiReport(true)])
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, 'error')
      }
    } finally {
      setHealingSkillKey(null)
    }
  }

  const handleSyncSkillDrift = async (slug: string) => {
    if (healingSkillKey !== null) return
    const key = `drift:${slug}:`
    setHealingSkillKey(key)
    try {
      const res = await api.syncAllSkillsMultiAgent()
      showToast(
        `已将「${slug}」等工作流 Skill 对齐真源并同步至 ${res.syncedDirs.length} 个 Agent 目录`,
        'success'
      )
      await refreshRsiReport(true)
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, 'error')
      }
    } finally {
      setHealingSkillKey(null)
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

  const handleRestoreClue = async (clueId: string) => {
    if (restoringClueId !== null) return
    setRestoringClueId(clueId)
    try {
      await api.restoreClue(clueId)
      showToast('已恢复到待提炼队列', 'success')
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setRestoringClueId(null)
    }
  }

  const handleTriageClues = async (project?: string) => {
    if (triagingClues || curatingTarget !== null) return null
    const runId = `triage-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`
    activeTriageRunIdRef.current = runId
    setTriagingClues(true)
    setCancellingTriage(false)
    setTriageProgress({
      runId,
      phase: 'preparing',
      engine: '',
      message: '正在准备本批待初筛线索…',
      processed: 0,
      total: 0,
      kept: 0,
      dismissed: 0,
      percent: 8,
    })
    const smoothTimer = window.setInterval(() => {
      setTriageProgress((prev) => {
        if (!prev || prev.runId !== runId) return prev
        if (prev.phase !== 'calling_model' && prev.phase !== 'preparing') return prev
        const ceiling = prev.phase === 'preparing' ? 24 : 70
        if (prev.percent >= ceiling) return prev
        return { ...prev, percent: Math.min(ceiling, prev.percent + 2) }
      })
    }, 650)
    try {
      const res = await api.triageClues(undefined, project, undefined, runId)
      showToast(
        `快模型初筛 ${res.scannedCount} 条（${res.engineUsed}）：保留 ${res.keptCount} 条高价值 · 静音归档 ${res.dismissedCount} 条`,
        res.dismissedCount > 0 || res.keptCount > 0 ? 'success' : 'info'
      )
      await Promise.all([refreshAll(), refreshRsiReport(true)])
      return res
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, message.includes('取消') ? 'info' : 'error')
      }
      return null
    } finally {
      window.clearInterval(smoothTimer)
      activeTriageRunIdRef.current = null
      setTriagingClues(false)
      setTriageProgress(null)
      setCancellingTriage(false)
    }
  }

  const handleCancelTriage = async () => {
    const runId = activeTriageRunIdRef.current
    if (!runId || cancellingTriage) return
    setCancellingTriage(true)
    try {
      await api.cancelCurate(runId)
      showToast('正在中止快模型初筛…', 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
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

  const handlePromoteToTeam = async (noteId: string, title: string, project?: string) => {
    try {
      const targetProject = project?.trim()
      if (targetProject && !(teamState?.spaces ?? []).some((s) => s.project === targetProject)) {
        await api.upsertProjectSpace(targetProject, 'peer', 'maintainer')
      }
      const item = await api.promoteToTeam(noteId, `分享《${title}》到项目共享`)
      const hasMembers = (p2pState?.peers ?? []).some(
        (p) => p.role === 'team' && p.sharedProjects.includes(item.project)
      )
      if (item.status === 'published') {
        showToast(
          hasMembers
            ? `《${title}》已同步到「${item.project}」项目共享`
            : `《${title}》已加入「${item.project}」项目共享，可在「设备与共享 → 项目共享」邀请成员`,
          'success'
        )
      } else {
        showToast(`《${title}》已投递到「${item.project}」待审队列`, 'success')
      }
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  const handleSynthesizeSkill = async (options: {
    key: string
    project?: string
    focusHint?: string
  }): Promise<boolean> => {
    if (synthesizingSkillKey !== null) return false
    setSynthesizingSkillKey(options.key)
    try {
      const res = await api.synthesizeWorkflowSkill({
        project: options.project,
        focusHint: options.focusHint,
      })
      showToast(
        `已生成工作流 Skill 提案《${res.title}》，请前往「待处理 → 提案」审阅`,
        'success'
      )
      await refreshAll()
      return true
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (isBusyConflictError(message)) {
        showToast(message, 'info')
        refreshAutomationRuntimeQuietly()
      } else {
        showToast(message, 'error')
      }
      return false
    } finally {
      setSynthesizingSkillKey(null)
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
        `已更新项目「${project}」共享配置（${mode === 'peer' ? '平等互信' : localRole === 'maintainer' ? '审稿 · 维护者' : '审稿 · 协作者'}）`,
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
        showToast(`已生成「${info.projects.join('、')}」项目共享邀请码`, 'success')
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
      showToast('已更新该成员的项目共享范围', 'success')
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
        showToast('暂无已配对设备可同步', 'info')
      } else {
        const okCount = results.filter((r) => r.ok).length
        const pulled = results.reduce((sum, r) => sum + r.pulledNotes, 0)
        const pushed = results.reduce((sum, r) => sum + r.pushedNotes, 0)
        const conflicts = results.reduce((sum, r) => sum + r.conflictProposals, 0)
        const conflictSuffix =
          conflicts > 0 ? `；发现 ${conflicts} 处并发冲突，已生成待审合并提案` : ''
        if (okCount === 0) {
          showToast('全部设备暂不可达，请确认对方 Sevo 已开启', 'error')
        } else if (pulled > 0 || pushed > 0) {
          showToast(
            `已同步 ${okCount}/${results.length} 台设备（拉取 ${pulled} / 推送 ${pushed}）${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        } else {
          showToast(
            `已同步 ${okCount}/${results.length} 台设备，均已是最新${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        }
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
    setRemovingPeerId(endpointId)
    try {
      const target = p2pState?.peers.find((p) => p.endpointId === endpointId)
      const next = await api.removeTrustedPeer(endpointId)
      setP2pState(next)
      showToast(`已解除与「${target?.deviceName ?? '该设备'}」的信任绑定`, 'info')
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
      let syncResults: SyncPeerResult[] = []
      if (p2pState?.enabled && p2pState.peers.length > 0) {
        const teamPeers = p2pState.peers.filter((p) => p.role === 'team')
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
          showToast(`协作节点暂不可达，已刷新本地副本 · ${next.lastSyncedAt}`, 'info')
        } else if (pulled > 0) {
          showToast(
            `已从 ${okCount} 台节点拉取 ${pulled} 篇共享笔记 · ${next.lastSyncedAt}${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        } else {
          showToast(
            `已检查 ${okCount} 台节点同步，共享副本已是最新 · ${next.lastSyncedAt}${conflictSuffix}`,
            conflicts > 0 ? 'info' : 'success'
          )
        }
      } else {
        showToast(`项目同步已更新 · ${next.lastSyncedAt}`, 'success')
      }
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setTeamBusy(false)
    }
  }

  const handlePublishRelease = async (project?: string, inboxId?: string) => {
    setTeamBusy(true)
    try {
      const res = await api.publishTeamRelease(project, inboxId)
      setTeamState(res.teamState)
      setOverview(await api.getOverview())
      await refreshAll(true)
      showToast(
        inboxId
          ? `已审核通过并合入项目「${project ?? ''}」共享知识库 · ${res.teamState.lastSyncedAt}`
          : project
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

  const handleRefreshCuratorEngines = async () => {
    setRefreshingEngines(true)
    try {
      const next = await api.listCuratorEngines()
      setCuratorEngines(next)
      void refreshEngineCooldowns()
      const ready = next.filter((e) => e.available).length
      showToast(`已重新探测提炼引擎：${ready} / ${next.length} 项就绪`, 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    } finally {
      setRefreshingEngines(false)
    }
  }

  const handleDiscoverEngineModels = useCallback(
    async (engineId: string): Promise<CuratorModelOption[]> => {
      const cleanId = engineId.trim()
      if (!cleanId || discoveringEngineIdsRef.current.has(cleanId)) return []
      discoveringEngineIdsRef.current.add(cleanId)
      setDiscoveringEngineIds((prev) => ({ ...prev, [cleanId]: true }))
      try {
        const models = await api.discoverCuratorEngineModels(cleanId)
        if (models.length > 0) {
          const refreshed = await api.listCuratorEngines().catch(() => null)
          if (refreshed) {
            setCuratorEngines(refreshed)
          }
        }
        return models
      } catch {
        // 后台静默拉取，异常静默吞掉，绝不弹错误 Toast
        return []
      } finally {
        discoveringEngineIdsRef.current.delete(cleanId)
        setDiscoveringEngineIds((prev) => {
          const next = { ...prev }
          delete next[cleanId]
          return next
        })
      }
    },
    []
  )

  const handleSaveCuratorEngine = async (config: CuratorEngineConfigInput): Promise<boolean> => {
    setSavingEngine(true)
    try {
      const next = await api.saveCuratorEngine(config)
      setCuratorEngines(next)
      void refreshEngineCooldowns()
      showToast(`已保存提炼引擎「${config.label}」`, 'success')
      void handleDiscoverEngineModels(config.id)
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
      void refreshEngineCooldowns()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setTestingEngineId(null)
    }
  }

  const handleClearEngineCooldown = async (engineId?: string) => {
    try {
      const next = await api.clearEngineCooldown(engineId)
      setEngineCooldowns(next)
      showToast(engineId ? '已解除冷却状态，下轮将立即重试' : '已清除全部冷却记录', 'info')
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
  }

  return {
    overview,
    proposals,
    clues,
    curatorEngines,
    engineCooldowns,
    discoveringEngineIds,
    refreshingEngines,
    savingEngine,
    testingEngineId,
    teamState,
    projects,
    projectMappings,
    ingestState,
    agentHubState,
    skillSyncState,
    p2pState,
    pushedNoteIds,
    busyId,
    undoingProposalId,
    clearingApproved,
    scanningTarget,
    togglingSourceId,
    curatingTarget,
    curateProgress,
    curateStreamText,
    cancellingCurate,
    rsiReport,
    rsiLoading,
    healingNoteKey,
    healingSkillKey,
    cleaningRsiNoteId,
    synthesizingSkillKey,
    noteVersions,
    automationSettings,
    automationRuntime,
    aiBusy,
    aiBusyLabel,
    aiCancellable,
    savingAutomation,
    testingSlot,
    triagingClues,
    triageProgress,
    cancellingTriage,
    dismissingClueId,
    restoringClueId,
    clearingProcessedClues,
    teamBusy,
    skillSyncBusy,
    p2pSettingsBusy,
    pairingBusy,
    acceptingTicket,
    syncingPeerId,
    syncingAllPeers,
    removingPeerId,
    loadError,
    projectVersion,
    refreshAll,
    refreshTabSlice,
    refreshAgentHubState,
    handleApprove,
    handleUndoProposal,
    handleDismissProposal,
    handleClearApproved,
    handleToggleIngestSource,
    handleScanSessions,
    handleCurateClues,
    handleCancelCurate,
    refreshRsiReport,
    handleCleanupRsiNote,
    handleDismissRsiRecurrence,
    handleSelfHealRsiNote,
    handleSelfHealRsiSkill,
    handleSynthesizeSkill,
    handleSyncSkillDrift,
    handleUpdateAutomation,
    handleRunAutomationNow,
    handleStopAutomation,
    handleTestModelSlot,
    handleTriageClues,
    handleCancelTriage,
    handleDismissClue,
    handleRestoreClue,
    handleClearProcessedClues,
    handlePromoteToTeam,
    handleUpsertProjectSpace,
    handleRemoveProjectSpace,
    handleDismissTeamInboxItem,
    handleUpdateP2pSettings,
    handleCreatePairingTicket,
    handleUpdatePeerProjects,
    handleAcceptPairingTicket,
    handleSyncPeer,
    handleSyncAllPeers,
    handleRemovePeer,
    handleCheckTeamSync,
    handlePublishRelease,
    handleToggleSkillSync,
    handleSyncAllSkills,
    handleRevealDataDir,
    handleProjectMappingChanged,
    handleRefreshCuratorEngines,
    handleDiscoverEngineModels,
    handleSaveCuratorEngine,
    handleDeleteCuratorEngine,
    handleSetDefaultCuratorEngine,
    handleTestCuratorEngine,
    handleClearEngineCooldown,
  }
}
