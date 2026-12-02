import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  CheckCircleIcon,
  ExclamationCircleIcon,
  InformationCircleIcon,
  XMarkIcon,
} from '@heroicons/react/20/solid'
import { BookOpen, Check, Copy, FolderOpen, Inbox, RefreshCw, Terminal } from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { api } from './api'
import { KnowledgeView } from './components/KnowledgeView'
import { PendingView } from './components/PendingView'
import { ProjectMappingDialog } from './components/ProjectMappingDialog'
import { TeamView } from './components/TeamView'
import { WindowTitleBar } from './components/WindowTitleBar'
import { Badge } from './components/catalyst/badge'
import { Button } from './components/catalyst/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './components/catalyst/dialog'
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
  CuratorEngineInfo,
  Habit,
  Overview,
  Proposal,
  ScanSessionsResult,
  SelfCheckResult,
  TeamState,
} from './types'

type NavTab = 'pending' | 'knowledge' | 'team'
type AiSetupTab = 'prompt' | 'json'
export type ToastTone = 'success' | 'info' | 'error'

interface ToastState {
  id: number
  message: string
  tone: ToastTone
}

export default function App() {
  const [tab, setTab] = useState<NavTab>('pending')
  const [overview, setOverview] = useState<Overview | null>(null)
  const [proposals, setProposals] = useState<Proposal[]>([])
  const [clues, setClues] = useState<Clue[]>([])
  const [curatorEngines, setCuratorEngines] = useState<CuratorEngineInfo[]>([])
  const [habits, setHabits] = useState<Habit[]>([])
  const [teamState, setTeamState] = useState<TeamState | null>(null)
  const [checkResults, setCheckResults] = useState<Record<string, SelfCheckResult>>({})
  const [pushedNoteIds, setPushedNoteIds] = useState<Record<string, boolean>>({})
  const [busyId, setBusyId] = useState<string | null>(null)
  const [clearingApproved, setClearingApproved] = useState(false)
  const [scanningSessions, setScanningSessions] = useState(false)
  const [curatingTarget, setCuratingTarget] = useState<string | null>(null)
  const [dismissingClueId, setDismissingClueId] = useState<string | null>(null)
  const [clearingProcessedClues, setClearingProcessedClues] = useState(false)
  const [teamBusy, setTeamBusy] = useState(false)
  const [toast, setToast] = useState<ToastState | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [aiDialogOpen, setAiDialogOpen] = useState(false)
  const [aiDialogTab, setAiDialogTab] = useState<AiSetupTab>('prompt')
  const [copiedAiSetup, setCopiedAiSetup] = useState(false)
  const [projectDialogOpen, setProjectDialogOpen] = useState(false)
  const [projectVersion, setProjectVersion] = useState(0)
  const copyTimerRef = useRef<number | null>(null)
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
      setPushedNoteIds((prev) => (JSON.stringify(prev) === JSON.stringify(queuedMap) ? prev : queuedMap))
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
        const [ov, props, habs, team, clueList] = await Promise.all([
          api.getOverview(),
          api.listProposals(),
          api.listHabits(),
          api.getTeamState(),
          api.listClues(),
        ])
        setLoadError(null)
        applySnapshot(ov, props, habs, team, clueList)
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

  useEffect(() => {
    const onFocus = () => {
      void refreshAll(true)
    }
    const timer = window.setInterval(() => {
      void refreshAll(true)
    }, 4000)
    window.addEventListener('focus', onFocus)
    return () => {
      window.clearInterval(timer)
      window.removeEventListener('focus', onFocus)
    }
  }, [refreshAll])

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

  const handleReject = async (proposalId: string, reason: string) => {
    setBusyId(proposalId)
    try {
      await api.rejectProposal(proposalId, reason)
      showToast('已记住整理习惯并生成更精简的版本', 'success')
      setCheckResults((prev) => {
        const copy = { ...prev }
        delete copy[proposalId]
        return copy
      })
      await refreshAll()
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      throw err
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

  const handleScanSessions = async (): Promise<ScanSessionsResult | null> => {
    if (scanningSessions) return null
    setScanningSessions(true)
    try {
      const res = await api.scanSessions()
      showToast(
        `已扫描 TSpace / Antigravity / Codex / Cursor，新增 ${res.totalAdded} 条线索`,
        res.totalAdded > 0 ? 'success' : 'info'
      )
      await refreshAll()
      return res
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error')
      return null
    } finally {
      setScanningSessions(false)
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
        showToast(
          `总编已生成 ${res.createdProposalCount} 条提案${noisePart}`,
          'success'
        )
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
    await api.promoteToTeam(noteId, `分享《${title}》给团队`)
    showToast(`《${title}》已分享给团队，等待主节点合并发布`, 'success')
    await refreshAll()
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

  const handleToggleHost = async (enabled: boolean) => {
    setTeamBusy(true)
    try {
      const next = await api.toggleHostMode(enabled)
      setTeamState(next)
      setOverview(await api.getOverview())
      showToast(
        enabled ? '已开启「作为团队主节点」' : '已关闭「作为团队主节点」',
        enabled ? 'success' : 'info'
      )
    } finally {
      setTeamBusy(false)
    }
  }

  const handleCheckTeamSync = async () => {
    setTeamBusy(true)
    try {
      const next = await api.checkTeamSync()
      setTeamState(next)
      setOverview(await api.getOverview())
      showToast(`团队同步已更新 · 已同步 · ${next.lastSyncedAt}`, 'success')
    } finally {
      setTeamBusy(false)
    }
  }

  const handlePublishRelease = async () => {
    setTeamBusy(true)
    try {
      const res = await api.publishTeamRelease()
      setTeamState(res.teamState)
      setOverview(await api.getOverview())
      setPushedNoteIds({})
      showToast(
        `已合并并发布团队更新（${res.releasedCount} 项） · ${res.teamState.lastSyncedAt}`,
        'success'
      )
    } finally {
      setTeamBusy(false)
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

  const pendingCount = overview?.pendingCount ?? 0
  const clueCount = overview?.clueCount ?? clues.filter((c) => c.status === 'pending').length
  const queuedTeamCount = teamState?.inbox.filter((i) => i.status === 'queued').length ?? 0
  const mcpBinaryPath = overview?.mcpBinaryPath || 'sevo-mcp.exe'
  const dataDir = overview?.dataDir || '默认本地数据目录'

  const aiSetupPrompt = useMemo(
    () =>
      [
        '请帮我接入本地 Sevo 知识库 MCP 插件，并按以下双轨约定协作：',
        '',
        '1. 插件挂载',
        `- 本机 sevo-mcp 路径：${mcpBinaryPath}（本地数据目录：${dataDir}）`,
        '- 若当前客户端尚未配置 sevo MCP，请先注册为 Stdio MCP 服务（命令即上述路径，无需额外参数）。',
        '',
        '2. 日常排查与防乱报约定（一线模型遵守）',
        '- 排查问题或改代码前，先用 sevo_search / sevo_read 查阅对应项目已有经验，避免重复踩坑。',
        '- 普通顺畅完成的任务不要主动上报；仅当遇到以下情况时，调用 sevo_drop_clue 投递客观线索：',
        '  · 被用户当场纠正了错误认知或旧口径；',
        '  · 排查踩了反直觉弯路后最终修通；',
        '  · 用户明确要求记录到知识库。',
        '- 投递线索必须附带本机真实存在的源码文件路径、函数名或日志字段等锚点，禁止直接改写已有笔记全文。',
        '',
        '3. 总编提炼模式（当用户要求整理线索池时）',
        '- 先调用 sevo_list_clues 拉取待提炼线索与整理习惯，并按锚点核对本机真实源码与已有笔记。',
        '- 确认有复用价值的条目用 sevo_submit_change（传 source_clue_ids）生成精炼提案；无价值噪音用 sevo_dismiss_clue 忽略。',
      ].join('\n'),
    [mcpBinaryPath, dataDir]
  )

  const mcpConfigJson = useMemo(
    () =>
      JSON.stringify(
        {
          mcpServers: {
            sevo: {
              command: mcpBinaryPath,
            },
          },
        },
        null,
        2
      ),
    [mcpBinaryPath]
  )

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current)
      }
    }
  }, [])

  const handleSwitchAiTab = (nextTab: AiSetupTab) => {
    setAiDialogTab(nextTab)
    setCopiedAiSetup(false)
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current)
      copyTimerRef.current = null
    }
  }

  const handleCopyAiSetup = async () => {
    const content = aiDialogTab === 'prompt' ? aiSetupPrompt : mcpConfigJson
    const successToast = aiDialogTab === 'prompt' ? '已复制 AI 接入 Prompt' : '已复制 MCP 插件 JSON'
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(content)
      } else {
        const el = document.createElement('textarea')
        el.value = content
        el.style.position = 'fixed'
        el.style.opacity = '0'
        document.body.appendChild(el)
        el.select()
        document.execCommand('copy')
        document.body.removeChild(el)
      }
      setCopiedAiSetup(true)
      showToast(successToast, 'success')
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedAiSetup(false)
        copyTimerRef.current = null
      }, 2000)
    } catch {
      showToast('复制失败，请手动选中下方内容复制', 'error')
    }
  }

  return (
    <div className="flex h-screen flex-col overflow-hidden border border-zinc-950/[0.07] bg-[#F5F5F7]">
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
              <div className="mb-1.5 px-2.5 text-[11px] font-medium tracking-wide text-zinc-400">
                工作台
              </div>
              <SidebarSection>
                <SidebarItem current={tab === 'pending'} onClick={() => setTab('pending')}>
                  <Inbox data-slot="icon" strokeWidth={1.75} />
                  <SidebarLabel className="text-[13px]">待处理</SidebarLabel>
                  {pendingCount > 0 ? (
                    <Badge color="amber" className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums">
                      {pendingCount}
                    </Badge>
                  ) : clueCount > 0 ? (
                    <Badge color="zinc" className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums">
                      {clueCount}
                    </Badge>
                  ) : null}
                </SidebarItem>

                <SidebarItem current={tab === 'knowledge'} onClick={() => setTab('knowledge')}>
                  <BookOpen data-slot="icon" strokeWidth={1.75} />
                  <SidebarLabel className="text-[13px]">知识库</SidebarLabel>
                  {(overview?.personalNoteCount ?? 0) > 0 && (
                    <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400">
                      {overview?.personalNoteCount}
                    </span>
                  )}
                </SidebarItem>

                <SidebarItem current={tab === 'team'} onClick={() => setTab('team')}>
                  <RefreshCw data-slot="icon" strokeWidth={1.75} />
                  <SidebarLabel className="text-[13px]">团队同步</SidebarLabel>
                  {queuedTeamCount > 0 && (
                    <Badge color="sky" className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums">
                      {queuedTeamCount}
                    </Badge>
                  )}
                </SidebarItem>
              </SidebarSection>
            </SidebarBody>

            <SidebarFooter className="gap-2.5 px-4! py-3!">
              <button
                type="button"
                onClick={() => setAiDialogOpen(true)}
                className="group flex w-full items-center justify-between gap-2 rounded-lg border border-zinc-200/70 bg-white/80 px-2.5 py-2 text-left text-[12.5px] leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.025)] transition-[border-color,background-color,color,transform] duration-150 hover:border-zinc-300/80 hover:bg-white hover:text-zinc-900 active:scale-[0.98]"
              >
                <span className="flex min-w-0 items-center gap-2">
                  <Terminal
                    className="size-3.5 shrink-0 text-zinc-400 transition-colors duration-150 group-hover:text-zinc-700"
                    strokeWidth={1.75}
                  />
                  <span className="truncate">AI 接入</span>
                </span>
                <span className="shrink-0 rounded bg-zinc-900/[0.045] px-1.5 py-0.5 text-[10px] leading-none font-medium tracking-tight text-zinc-400 transition-colors duration-150 group-hover:text-zinc-600">
                  Prompt / JSON
                </span>
              </button>

              <div className="space-y-1.5 rounded-lg bg-zinc-900/[0.03] px-2.5 py-2">
                <div className="flex items-center justify-between gap-2 text-[11px] leading-4">
                  <span className="text-zinc-400">团队镜像</span>
                  <span className="inline-flex items-center gap-1.5 font-medium tabular-nums text-zinc-600">
                    <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" />
                    <span>已同步 · {overview?.lastSyncedAt ?? '--:--'}</span>
                  </span>
                </div>

                {overview?.dataDir && (
                  <button
                    type="button"
                    onClick={() => void handleRevealDataDir()}
                    title={`在资源管理器中打开：${overview.dataDir}`}
                    className="group -mx-1 flex w-[calc(100%+0.5rem)] items-center gap-1.5 rounded px-1 py-0.5 text-left text-[11px] leading-4 text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.045] hover:text-zinc-700"
                  >
                    <FolderOpen
                      className="size-3 shrink-0 text-zinc-400 transition-colors duration-150 group-hover:text-zinc-600"
                      strokeWidth={1.75}
                    />
                    <span className="min-w-0 flex-1 truncate font-mono text-[10.5px]">
                      {overview.dataDir}
                    </span>
                  </button>
                )}
              </div>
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
            scanningSessions={scanningSessions}
            curatingTarget={curatingTarget}
            dismissingClueId={dismissingClueId}
            clearingProcessedClues={clearingProcessedClues}
            onRunSelfCheck={handleRunSelfCheck}
            onApprove={(id) => void handleApprove(id)}
            onReject={handleReject}
            onDismiss={handleDismissProposal}
            onClearApproved={handleClearApproved}
            onScanSessions={handleScanSessions}
            onCurateClues={handleCurateClues}
            onDismissClue={handleDismissClue}
            onClearProcessedClues={handleClearProcessedClues}
            onPromoteToTeam={(noteId, title) => void handlePromoteToTeam(noteId, title)}
            onAddHabit={handleAddHabit}
            onUpdateHabit={handleUpdateHabit}
            onDeleteHabit={handleDeleteHabit}
            onOpenProjectMapping={() => setProjectDialogOpen(true)}
          />
        )}

        {tab === 'knowledge' && (
          <KnowledgeView
            lastSyncedAt={overview?.lastSyncedAt ?? '--:--'}
            onPromoteToTeam={(noteId, title) => void handlePromoteToTeam(noteId, title)}
            onNotesChanged={() => void refreshAll()}
            onNotify={showToast}
            onOpenProjectMapping={() => setProjectDialogOpen(true)}
            projectVersion={projectVersion}
            pushedNoteIds={pushedNoteIds}
          />
        )}

        {tab === 'team' && (
          <TeamView
            teamState={teamState}
            busy={teamBusy}
            onToggleHost={(enabled) => void handleToggleHost(enabled)}
            onCheckSync={() => void handleCheckTeamSync()}
            onPublishRelease={() => void handlePublishRelease()}
          />
        )}
      </SidebarLayout>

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

      <ProjectMappingDialog
        open={projectDialogOpen}
        onClose={() => setProjectDialogOpen(false)}
        onChanged={handleProjectMappingChanged}
        onNotify={showToast}
      />

      <Dialog open={aiDialogOpen} onClose={() => setAiDialogOpen(false)} size="2xl">
        <DialogTitle>AI 接入</DialogTitle>
        <DialogDescription>
          复制双轨协作 Prompt 让 AI 自动挂载插件并遵守防乱报规范，或复制插件 JSON 手动写入客户端配置。
        </DialogDescription>
        <DialogBody className="space-y-3">
          <div
            role="tablist"
            aria-label="AI 接入方式"
            className="grid grid-cols-2 rounded-lg bg-zinc-900/[0.045] p-0.5"
          >
            <button
              type="button"
              role="tab"
              aria-selected={aiDialogTab === 'prompt'}
              onClick={() => handleSwitchAiTab('prompt')}
              className={
                aiDialogTab === 'prompt'
                  ? 'rounded-md bg-white px-3 py-1.5 text-xs leading-none font-medium text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                  : 'rounded-md px-3 py-1.5 text-xs leading-none font-medium text-zinc-500 transition-colors duration-150 hover:text-zinc-800'
              }
            >
              接入 Prompt
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={aiDialogTab === 'json'}
              onClick={() => handleSwitchAiTab('json')}
              className={
                aiDialogTab === 'json'
                  ? 'rounded-md bg-white px-3 py-1.5 text-xs leading-none font-medium text-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.05)] transition-[background-color,color,box-shadow] duration-150'
                  : 'rounded-md px-3 py-1.5 text-xs leading-none font-medium text-zinc-500 transition-colors duration-150 hover:text-zinc-800'
              }
            >
              插件 JSON
            </button>
          </div>

          {aiDialogTab === 'prompt' ? (
            <>
              <p className="text-xs/5 text-zinc-500">
                直接发给 AI 编程助手自动挂载 MCP，或写入项目/全局规则，让一线排查克制上报、总编核对源码后再出提案。
              </p>
              <div className="max-h-[28rem] overflow-y-auto rounded-xl border border-zinc-200/65 bg-zinc-50/80 px-4 py-3.5 text-[12px] leading-[1.65] text-zinc-700">
                <pre className="whitespace-pre-wrap break-words font-sans">{aiSetupPrompt}</pre>
              </div>
            </>
          ) : (
            <>
              <p className="text-xs/5 text-zinc-500">
                适合手动粘贴到 Cursor、Claude Desktop、Windsurf 等工具的{' '}
                <code className="font-mono text-zinc-700">mcpServers</code> 配置文件中。
              </p>
              <div className="overflow-x-auto rounded-xl border border-zinc-200/65 bg-zinc-900 p-4 font-mono text-xs/5 text-zinc-100">
                <pre className="whitespace-pre-wrap break-all">{mcpConfigJson}</pre>
              </div>
              <div className="text-xs text-zinc-500">
                接入程序路径：<span className="font-mono text-zinc-700">{mcpBinaryPath}</span>
              </div>
            </>
          )}
        </DialogBody>
        <DialogActions>
          <Button plain onClick={() => setAiDialogOpen(false)}>
            关闭
          </Button>
          <Button color="dark/zinc" onClick={() => void handleCopyAiSetup()}>
            {copiedAiSetup ? (
              <>
                <Check data-slot="icon" strokeWidth={1.9} />
                <span>{aiDialogTab === 'prompt' ? '已复制 Prompt' : '已复制插件 JSON'}</span>
              </>
            ) : (
              <>
                <Copy data-slot="icon" strokeWidth={1.75} />
                <span>{aiDialogTab === 'prompt' ? '复制 Prompt' : '复制插件 JSON'}</span>
              </>
            )}
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
