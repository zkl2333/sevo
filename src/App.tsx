import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  AlertCircle,
  BookOpen,
  CheckCircle2,
  Download,
  FolderOpen,
  History,
  Info,
  Layers,
  LayoutDashboard,
  Loader2,
  Monitor,
  Moon,
  Plug,
  RefreshCw,
  Settings2,
  ShieldCheck,
  Sun,
  X,
} from 'lucide-react'
import { isTauriRuntime } from './api'
import appIcon from './assets/app-icon.png'
import { Badge } from './components/ui/badge'
import { TooltipProvider } from './components/ui/tooltip'
import {
  AppShell,
  Sidebar,
  SidebarBody,
  SidebarFooter,
  SidebarItem,
  SidebarLabel,
  SidebarSection,
} from './components/ui/app-shell'
import { DashboardView } from './components/DashboardView'
import { DeliveryView, type DeliverySubTab } from './components/DeliveryView'
import { KnowledgeView } from './components/KnowledgeView'
import { ModelsProjectsView, type ModelsProjectsSubTab } from './components/ModelsProjectsView'
import { PendingView, type PendingTab } from './components/PendingView'
import { SkillsView } from './components/SkillsView'
import { ToolsHubView } from './components/ToolsHubView'
import { UpdateModal } from './components/UpdateModal'
import { WindowTitleBar, isMacOverlayTitleBar } from './components/WindowTitleBar'
import { useSevoWorkspace } from './hooks/useSevoWorkspace'
import { useToast } from './hooks/useToast'
import { useUpdater } from './hooks/useUpdater'
import { useTheme } from './hooks/useTheme'

export type { ToastTone } from './hooks/useToast'

type NavTab = 'dashboard' | 'records' | 'knowledge' | 'skills' | 'tools' | 'sync' | 'settings'

const HARNESS_SOURCE_MAP: Record<string, string[]> = {
  claude: ['claude', 'claude_memory'],
  codex: ['codex', 'codex_memory'],
  antigravity: ['antigravity', 'gemini_memory'],
  gemini: ['gemini_memory'],
  cursor: ['cursor', 'cursor_and_repo_rules'],
  opencode: ['opencode_memory'],
  pi: ['opencode_memory'],
  zcode: ['zcode', 'zcode_memory'],
  dsh: ['dsh'],
  tspace: ['tspace', 'tspace_memory'],
}

export default function App() {
  const [tab, setTab] = useState<NavTab>('dashboard')
  const [settingsSubTab, setSettingsSubTab] = useState<ModelsProjectsSubTab>('engines')
  const [deliverySubTab, setDeliverySubTab] = useState<DeliverySubTab>('p2p')
  const [knowledgeInitialProject, setKnowledgeInitialProject] = useState<string | null>(null)
  const [knowledgeInitialNoteId, setKnowledgeInitialNoteId] = useState<string | null>(null)
  const [skillsInitialSlug, setSkillsInitialSlug] = useState<string | null>(null)
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null)
  const [recordsInitialTab, setRecordsInitialTab] = useState<PendingTab | null>(null)

  const { toast, showToast, dismissToast } = useToast()
  const updater = useUpdater(showToast)
  const ws = useSevoWorkspace(showToast)
  const { theme, cycleTheme } = useTheme()
  const didMountTabRef = useRef(false)

  useEffect(() => {
    if (!didMountTabRef.current) {
      didMountTabRef.current = true
      return
    }
    void ws.refreshTabSlice(tab)
  }, [tab, ws.refreshTabSlice])

  const handleOpenProjectMapping = useCallback(() => {
    setSettingsSubTab('projects')
    setTab('settings')
  }, [])

  const handleOpenCuratorEngines = useCallback(() => {
    setSettingsSubTab('engines')
    setTab('settings')
  }, [])

  const handleOpenKnowledge = useCallback((project?: string, noteId?: string) => {
    setKnowledgeInitialProject(project?.trim() || null)
    setKnowledgeInitialNoteId(noteId?.trim() || null)
    setTab('knowledge')
  }, [])

  const handleOpenP2p = useCallback(() => {
    setDeliverySubTab('p2p')
    setTab('sync')
  }, [])

  const handleOpenProjectSpaces = useCallback(() => {
    setDeliverySubTab('team')
    setTab('sync')
  }, [])

  const handleOpenSkills = useCallback((slug?: string) => {
    setSkillsInitialSlug(slug?.trim() || null)
    setTab('skills')
  }, [])

  const handleOpenRuns = useCallback((runId?: string) => {
    setSelectedRunId(runId?.trim() || null)
    setRecordsInitialTab('runs')
    setTab('records')
  }, [])

  const handleOpenPending = useCallback(() => {
    setRecordsInitialTab('pending')
    setTab('records')
  }, [])

  const handleOpenApprovedHistory = useCallback(() => {
    setRecordsInitialTab('approved')
    setTab('records')
  }, [])

  const inTauri = isTauriRuntime()
  const useMacOverlayBar = isMacOverlayTitleBar()
  const useWinOuterBar = inTauri && !useMacOverlayBar
  const themeTitle =
    theme === 'light'
      ? '当前外观：浅色，点击切换深色'
      : theme === 'dark'
        ? '当前外观：深色，点击跟随系统'
        : '当前外观：跟随系统，点击切换浅色'

  const pendingCount = ws.overview?.pendingCount ?? 0
  const approvedProposalCount =
    ws.overview?.approvedProposalCount ??
    ws.proposals.filter((p) => p.status === 'approved').length
  const totalNoteCount =
    (ws.overview?.personalNoteCount ?? 0) + (ws.overview?.teamNoteCount ?? 0)
  const queuedTeamCount =
    ws.teamState?.inbox.filter((i) => i.status === 'queued').length ?? 0
  const syncedSkillCount =
    ws.skillSyncState?.syncedCount ?? ws.overview?.syncedSkillCount ?? 0
  const workflowSkillCount = ws.overview?.workflowSkillCount ?? 0
  const skillsNavCount = workflowSkillCount || syncedSkillCount
  const skillSyncEnabled = ws.skillSyncState?.enabled ?? true
  const trustedPeerCount = ws.p2pState?.peers.length ?? 0
  const mcpBinaryPath = ws.overview?.mcpBinaryPath || 'sevo-mcp.exe'
  const dataDir = ws.overview?.dataDir || '默认本地数据目录'

  const { installedHarnessCount, connectedHarnessCount } = useMemo(() => {
    const enabledSourceIds = new Set<string>()
    for (const src of ws.ingestState?.sources ?? []) {
      if (src.enabled) enabledSourceIds.add(src.id)
    }
    const installed = (ws.agentHubState?.agents ?? []).filter((a) => a.installed)
    const connected = installed.filter(
      (a) =>
        a.hookInstalled ||
        a.memoryTakeoverInstalled ||
        a.sevoMcpConnected ||
        (HARNESS_SOURCE_MAP[a.id] ?? []).some((id) => enabledSourceIds.has(id))
    )
    return {
      installedHarnessCount: installed.length,
      connectedHarnessCount: connected.length,
    }
  }, [ws.agentHubState, ws.ingestState])

  const sidebarLiveTitle =
    ws.scanningTarget !== null && !ws.aiBusy
      ? '扫描会话线索中'
      : ws.curatingTarget !== null || ws.automationRuntime?.phase === 'curating'
        ? '整理笔记中'
        : ws.triagingClues || ws.automationRuntime?.phase === 'triaging'
          ? '过滤杂音中'
          : ws.healingNoteKey !== null || ws.healingSkillKey !== null
            ? '健康检查中'
            : ws.synthesizingSkillKey !== null
              ? '总结 Skill 中'
              : ws.automationRuntime?.phase === 'scanning'
                ? '扫描会话线索中'
                : '后台运行中'

  const sidebarLiveDetail =
    ws.scanningTarget !== null && !ws.aiBusy
      ? '正在扫描本机会话…'
      : ws.aiBusyLabel || '正在后台执行任务…'

  const ThemeIcon = theme === 'light' ? Sun : theme === 'dark' ? Moon : Monitor

  return (
    <TooltipProvider>
      <div
        className={
          useWinOuterBar
            ? 'flex h-screen flex-col overflow-clip bg-sidebar text-foreground shadow-[inset_0_0_0_1px_var(--border)]'
            : 'flex h-screen flex-col overflow-clip border border-border bg-background text-foreground'
        }
      >
        {useWinOuterBar && <WindowTitleBar />}
        <AppShell
          macOverlay={useMacOverlayBar}
          outerTitleBar={useWinOuterBar}
          sidebar={
            <Sidebar>
              {useMacOverlayBar && <div data-tauri-drag-region className="h-[38px] shrink-0" />}
              <SidebarBody className={useMacOverlayBar ? 'pt-1' : 'pt-2'}>
                <div
                  data-tauri-drag-region
                  className="mb-4 flex items-center justify-between gap-2 px-2 select-none"
                >
                  <div
                    data-tauri-drag-region
                    className="pointer-events-none flex min-w-0 items-center gap-2"
                  >
                    <img
                      src={appIcon}
                      alt=""
                      aria-hidden="true"
                      draggable={false}
                      className="pointer-events-none size-5 shrink-0 rounded-[5px] object-cover ring-1 ring-black/10 dark:ring-white/15"
                    />
                    <span className="pointer-events-none truncate text-[13.5px] font-semibold tracking-tight text-foreground">
                      Sevo
                    </span>
                    {!inTauri && (
                      <span className="pointer-events-none rounded bg-secondary px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                        预览
                      </span>
                    )}
                  </div>

                  {ws.aiBusy || ws.scanningTarget !== null ? (
                    <button
                      type="button"
                      data-tauri-drag-region="false"
                      onClick={() => handleOpenRuns()}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-full bg-sky-500/15 px-2 py-0.5 text-[10.5px] leading-none font-medium text-sky-700 transition-colors hover:bg-sky-500/25 dark:bg-sky-400/15 dark:text-sky-300"
                    >
                      <Loader2 className="size-2.5 animate-spin" strokeWidth={2.2} />
                      <span>整理中</span>
                    </button>
                  ) : ws.automationSettings?.mode === 'autonomous' ? (
                    <button
                      type="button"
                      data-tauri-drag-region="false"
                      onClick={handleOpenCuratorEngines}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-full bg-emerald-500/12 px-2 py-1 text-[10.5px] leading-none font-medium text-emerald-700 transition-colors hover:bg-emerald-500/20 dark:bg-emerald-400/15 dark:text-emerald-300"
                    >
                      <span className="size-1.5 rounded-full bg-emerald-500" aria-hidden="true" />
                      <span>自动运行</span>
                    </button>
                  ) : ws.automationSettings?.mode === 'full_pipeline' ? (
                    <button
                      type="button"
                      data-tauri-drag-region="false"
                      onClick={handleOpenCuratorEngines}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-full bg-sky-500/12 px-2 py-1 text-[10.5px] leading-none font-medium text-sky-700 transition-colors hover:bg-sky-500/20 dark:bg-sky-400/15 dark:text-sky-300"
                    >
                      <span className="size-1.5 rounded-full bg-sky-500" aria-hidden="true" />
                      <span>需确认</span>
                    </button>
                  ) : ws.automationSettings ? (
                    <button
                      type="button"
                      data-tauri-drag-region="false"
                      onClick={handleOpenCuratorEngines}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-full bg-zinc-500/12 px-2 py-1 text-[10.5px] leading-none font-medium text-zinc-600 transition-colors hover:bg-zinc-500/20 dark:bg-zinc-400/15 dark:text-zinc-400"
                    >
                      <span className="size-1.5 rounded-full bg-zinc-400" aria-hidden="true" />
                      <span>已暂停</span>
                    </button>
                  ) : null}
                </div>

                <div className="space-y-1">
                  <div className="px-2.5 text-[11px] font-medium tracking-wide text-muted-foreground/80">
                    工作台
                  </div>
                  <SidebarSection>
                    <SidebarItem
                      current={tab === 'dashboard'}
                      onClick={() => setTab('dashboard')}
                    >
                      <LayoutDashboard data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">总览</SidebarLabel>
                    </SidebarItem>

                    <SidebarItem
                      current={tab === 'records'}
                      onClick={() => {
                        setRecordsInitialTab(pendingCount > 0 ? 'pending' : 'approved')
                        setTab('records')
                      }}
                    >
                      <History data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">记录</SidebarLabel>
                      {pendingCount > 0 ? (
                        <Badge
                          tone="amber"
                          className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums"
                        >
                          {pendingCount}
                        </Badge>
                      ) : approvedProposalCount > 0 ? (
                        <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400 dark:text-zinc-500">
                          {approvedProposalCount}
                        </span>
                      ) : null}
                    </SidebarItem>

                    <SidebarItem
                      current={tab === 'knowledge'}
                      onClick={() => handleOpenKnowledge()}
                    >
                      <BookOpen data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">知识库</SidebarLabel>
                      {totalNoteCount > 0 && (
                        <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400 dark:text-zinc-500">
                          {totalNoteCount}
                        </span>
                      )}
                    </SidebarItem>

                    <SidebarItem
                      current={tab === 'skills'}
                      onClick={() => handleOpenSkills()}
                    >
                      <Layers data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">Skills</SidebarLabel>
                      {skillsNavCount > 0 && (
                        <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400 dark:text-zinc-500">
                          {skillsNavCount}
                        </span>
                      )}
                    </SidebarItem>
                  </SidebarSection>
                </div>

                <div className="mt-5 space-y-1">
                  <div className="px-2.5 text-[11px] font-medium tracking-wide text-muted-foreground/80">
                    连接与配置
                  </div>
                  <SidebarSection>
                    <SidebarItem current={tab === 'tools'} onClick={() => setTab('tools')}>
                      <Plug data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">Harness 接入</SidebarLabel>
                      {installedHarnessCount > 0 && (
                        <span className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400 dark:text-zinc-500">
                          {connectedHarnessCount}/{installedHarnessCount}
                        </span>
                      )}
                    </SidebarItem>

                    <SidebarItem current={tab === 'sync'} onClick={() => setTab('sync')}>
                      <ShieldCheck data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">设备与共享</SidebarLabel>
                      {queuedTeamCount > 0 ? (
                        <Badge
                          tone="amber"
                          className="ml-auto px-1.5 py-[2.5px] text-[11px] tabular-nums"
                        >
                          {queuedTeamCount}
                        </Badge>
                      ) : trustedPeerCount > 0 ? (
                        <span
                          title={`已配对设备 ${trustedPeerCount} 台`}
                          className="ml-auto text-[11px] leading-none font-medium tabular-nums text-zinc-400 dark:text-zinc-500"
                        >
                          {trustedPeerCount} 台
                        </span>
                      ) : null}
                    </SidebarItem>

                    <SidebarItem current={tab === 'settings'} onClick={() => setTab('settings')}>
                      <Settings2 data-slot="icon" strokeWidth={1.75} />
                      <SidebarLabel className="text-[13px]">设置</SidebarLabel>
                    </SidebarItem>
                  </SidebarSection>
                </div>
              </SidebarBody>

              {(ws.aiBusy || ws.scanningTarget !== null) && (
                <div className="mx-2 mb-1.5 rounded-lg border border-sky-500/25 bg-sky-500/[0.07] p-2.5 dark:border-sky-400/25 dark:bg-sky-400/[0.10]">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <Loader2
                        className="size-3.5 shrink-0 animate-spin text-sky-600 dark:text-sky-400"
                        strokeWidth={2.1}
                      />
                      <span className="truncate text-[11.5px] font-semibold text-foreground">
                        {sidebarLiveTitle}
                      </span>
                    </div>
                  </div>
                  <p className="mt-1 line-clamp-2 text-[11px] leading-4 text-muted-foreground">
                    {sidebarLiveDetail}
                  </p>
                  <div className="mt-2 flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => handleOpenRuns()}
                      className="inline-flex h-6 cursor-pointer items-center rounded-md bg-background/80 px-2 text-[11px] font-medium text-foreground ring-1 ring-border/70 transition-colors hover:bg-accent"
                    >
                      查看
                    </button>
                    {ws.aiCancellable && (
                      <button
                        type="button"
                        onClick={() => void ws.handleStopAutomation()}
                        className="inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                      >
                        停止
                      </button>
                    )}
                  </div>
                </div>
              )}

              <SidebarFooter className="space-y-1">
                <div className="flex items-center justify-between gap-2 px-2 py-0.5">
                  <div className="flex min-w-0 items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => void updater.openUpdateCenter(false)}
                      title="查看软件更新与无感升级设置"
                      className="cursor-pointer font-mono text-[10.5px] leading-none text-muted-foreground transition-colors hover:text-foreground"
                    >
                      v{updater.appVersion}
                    </button>
                    {updater.shouldShowReminder && updater.state.phase === 'ready' ? (
                      <button
                        type="button"
                        onClick={() => void updater.openUpdateCenter(false)}
                        className="inline-flex cursor-pointer items-center gap-1 rounded-md bg-emerald-500/12 px-1.5 py-1 text-[10.5px] leading-none font-medium text-emerald-700 transition-colors hover:bg-emerald-500/20 dark:text-emerald-400"
                      >
                        <RefreshCw className="size-2.5 shrink-0" strokeWidth={1.9} />
                        <span>重启更新 v{updater.state.version}</span>
                      </button>
                    ) : updater.state.phase === 'downloading' ? (
                      <button
                        type="button"
                        onClick={() => void updater.openUpdateCenter(false)}
                        className="inline-flex cursor-pointer items-center gap-1 rounded-md bg-muted px-1.5 py-1 text-[10.5px] leading-none font-medium text-muted-foreground transition-colors hover:text-foreground"
                      >
                        <Download className="size-2.5 shrink-0 animate-pulse" strokeWidth={1.9} />
                        <span className="tabular-nums">
                          {updater.state.totalBytes && updater.state.totalBytes > 0
                            ? `下载 ${Math.min(100, Math.round((updater.state.downloadedBytes / updater.state.totalBytes) * 100))}%`
                            : '后台下载中…'}
                        </span>
                      </button>
                    ) : updater.shouldShowReminder && updater.state.phase === 'available' ? (
                      <button
                        type="button"
                        onClick={() => void updater.openUpdateCenter(false)}
                        className="inline-flex cursor-pointer items-center gap-1 rounded-md bg-emerald-500/12 px-1.5 py-1 text-[10.5px] leading-none font-medium text-emerald-700 transition-colors hover:bg-emerald-500/20 dark:text-emerald-400"
                      >
                        <Download className="size-3 shrink-0" strokeWidth={1.9} />
                        <span>新版本 v{updater.state.version}</span>
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={updater.checkingUpdate}
                        onClick={() => void updater.openUpdateCenter(true)}
                        className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-1 text-[10.5px] leading-none font-medium text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground disabled:opacity-50"
                      >
                        <RefreshCw
                          className={`size-2.5 shrink-0 ${updater.checkingUpdate ? 'animate-spin' : ''}`}
                          strokeWidth={1.9}
                        />
                        <span>{updater.checkingUpdate ? '检查中…' : '检查更新'}</span>
                      </button>
                    )}
                  </div>
                  <button
                    type="button"
                    onClick={cycleTheme}
                    title={themeTitle}
                    aria-label={themeTitle}
                    className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
                  >
                    <ThemeIcon className="size-3.5" strokeWidth={1.85} />
                  </button>
                </div>

                {ws.overview?.dataDir && (
                  <button
                    type="button"
                    onClick={() => void ws.handleRevealDataDir()}
                    title={`在资源管理器中打开：${ws.overview.dataDir}`}
                    className="group flex w-full cursor-pointer items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-[11px] leading-none text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground"
                  >
                    <FolderOpen
                      className="size-3.5 shrink-0 text-muted-foreground/80 transition-colors duration-150 group-hover:text-foreground"
                      strokeWidth={1.75}
                    />
                    <span className="min-w-0 flex-1 truncate font-mono text-[10.5px]">
                      {ws.overview.dataDir}
                    </span>
                  </button>
                )}
              </SidebarFooter>
            </Sidebar>
          }
        >
          {ws.loadError && (
            <div className="mb-4 flex items-start justify-between gap-4 rounded-xl border border-red-200/80 bg-red-50/90 px-4 py-3 text-[13px] text-red-800 shadow-[0_1px_2px_rgba(15,23,42,0.03)] dark:border-red-900/70 dark:bg-red-950/45 dark:text-red-300">
              <div className="min-w-0">
                <div className="font-semibold">初始化数据加载失败</div>
                <div className="mt-0.5 break-all text-xs text-red-700 dark:text-red-400">{ws.loadError}</div>
              </div>
              <button
                type="button"
                onClick={() => void ws.refreshAll()}
                className="shrink-0 cursor-pointer rounded-lg border border-red-300 bg-card px-2.5 py-1 text-xs font-medium text-red-700 hover:bg-red-50 dark:border-red-800/70 dark:text-red-300 dark:hover:bg-red-950/60"
              >
                重试加载
              </button>
            </div>
          )}

          {tab === 'dashboard' && (
            <DashboardView
              overview={ws.overview}
              proposals={ws.proposals}
              clues={ws.clues}
              curatorEngines={ws.curatorEngines}
              ingestState={ws.ingestState}
              agentHubState={ws.agentHubState}
              skillSyncState={ws.skillSyncState}
              teamState={ws.teamState}
              p2pState={ws.p2pState}
              projectMappings={ws.projectMappings}
              scanningSessions={ws.scanningTarget !== null}
              rsiReport={ws.rsiReport}
              automationSettings={ws.automationSettings}
              automationRuntime={ws.automationRuntime}
              aiBusy={ws.aiBusy}
              aiCancellable={ws.aiCancellable}
              undoingProposalId={ws.undoingProposalId}
              onUndoProposal={ws.handleUndoProposal}
              onStopAutomation={() => void ws.handleStopAutomation()}
              onScanSessions={() => void ws.handleRunAutomationNow()}
              onOpenPending={handleOpenPending}
              onOpenApprovedHistory={handleOpenApprovedHistory}
              onOpenKnowledge={handleOpenKnowledge}
              onOpenRunHistory={handleOpenRuns}
              onOpenToolsHub={() => setTab('tools')}
              onOpenProjectMapping={handleOpenProjectMapping}
              onOpenCuratorEngines={handleOpenCuratorEngines}
              onOpenP2p={handleOpenP2p}
              onOpenProjectSpaces={handleOpenProjectSpaces}
            />
          )}

          {tab === 'records' && (
            <PendingView
              proposals={ws.proposals}
              clues={ws.clues}
              curatorEngines={ws.curatorEngines}
              pushedNoteIds={ws.pushedNoteIds}
              busyId={ws.busyId}
              undoingProposalId={ws.undoingProposalId}
              automationMode={ws.automationSettings?.mode}
              automationRuntime={ws.automationRuntime}
              automationSettings={ws.automationSettings}
              initialTab={recordsInitialTab}
              onInitialTabConsumed={() => setRecordsInitialTab(null)}
              initialSelectedRunId={selectedRunId}
              onInitialSelectedRunConsumed={() => setSelectedRunId(null)}
              clearingApproved={ws.clearingApproved}
              curatingTarget={ws.curatingTarget}
              curateProgress={ws.curateProgress}
              curateStreamText={ws.curateStreamText}
              cancellingCurate={ws.cancellingCurate}
              triagingClues={ws.triagingClues}
              triageProgress={ws.triageProgress}
              cancellingTriage={ws.cancellingTriage}
              dismissingClueId={ws.dismissingClueId}
              restoringClueId={ws.restoringClueId}
              clearingProcessedClues={ws.clearingProcessedClues}
              onApprove={(id) => void ws.handleApprove(id)}
              onUndoProposal={ws.handleUndoProposal}
              onDismiss={ws.handleDismissProposal}
              onClearApproved={ws.handleClearApproved}
              onCancelTriage={() => void ws.handleCancelTriage()}
              onCancelCurate={() => void ws.handleCancelCurate()}
              onDismissClue={ws.handleDismissClue}
              onRestoreClue={ws.handleRestoreClue}
              onClearProcessedClues={ws.handleClearProcessedClues}
              onPromoteToTeam={(noteId, title, project) =>
                void ws.handlePromoteToTeam(noteId, title, project)
              }
              noteVersions={ws.noteVersions}
              synthesizingSkillKey={ws.synthesizingSkillKey}
              onSynthesizeSkill={ws.handleSynthesizeSkill}
              aiBusy={ws.aiBusy}
              aiBusyLabel={ws.aiBusyLabel}
              canStopAi={ws.aiCancellable}
              onStopAi={ws.aiCancellable ? () => void ws.handleStopAutomation() : undefined}
              onOpenRuns={() => handleOpenRuns()}
              onOpenCuratorEngines={handleOpenCuratorEngines}
            />
          )}

          {tab === 'knowledge' && (
            <KnowledgeView
              lastSyncedAt={ws.overview?.lastSyncedAt ?? '--:--'}
              onPromoteToTeam={(noteId, title, project) =>
                void ws.handlePromoteToTeam(noteId, title, project)
              }
              onNotesChanged={() => void ws.refreshAll()}
              onNotify={showToast}
              onOpenProjectMapping={handleOpenProjectMapping}
              projectVersion={ws.projectVersion}
              pushedNoteIds={ws.pushedNoteIds}
              initialProject={knowledgeInitialProject}
              initialNoteId={knowledgeInitialNoteId}
              onInitialProjectConsumed={() => setKnowledgeInitialProject(null)}
              onInitialNoteConsumed={() => setKnowledgeInitialNoteId(null)}
            />
          )}

          {tab === 'skills' && (
            <SkillsView
              projectIndexEnabled={skillSyncEnabled}
              projectIndexBusy={ws.skillSyncBusy}
              projects={ws.projects}
              initialSkillSlug={skillsInitialSlug}
              onInitialSkillConsumed={() => setSkillsInitialSlug(null)}
              onToggleProjectIndex={(enabled) => void ws.handleToggleSkillSync(enabled)}
              onOpenKnowledge={handleOpenKnowledge}
              onProposalCreated={() => void ws.refreshAll()}
              onNotify={showToast}
              aiBusy={ws.aiBusy}
              aiBusyLabel={ws.aiBusyLabel}
              synthesizingSkillKey={ws.synthesizingSkillKey}
              onSynthesizeSkill={ws.handleSynthesizeSkill}
            />
          )}

          {tab === 'tools' && (
            <ToolsHubView
              ingestState={ws.ingestState}
              togglingSourceId={ws.togglingSourceId}
              mcpBinaryPath={mcpBinaryPath}
              dataDir={dataDir}
              onToggleIngestSource={ws.handleToggleIngestSource}
              onNotify={showToast}
            />
          )}

          {tab === 'settings' && (
            <ModelsProjectsView
              activeSubTab={settingsSubTab}
              onSubTabChange={setSettingsSubTab}
              curatorEngines={ws.curatorEngines}
              engineCooldowns={ws.engineCooldowns}
              discoveringEngineIds={ws.discoveringEngineIds}
              refreshingEngines={ws.refreshingEngines}
              savingEngine={ws.savingEngine}
              testingEngineId={ws.testingEngineId}
              testingSlot={ws.testingSlot}
              automationSettings={ws.automationSettings}
              automationRuntime={ws.automationRuntime}
              aiBusy={ws.aiBusy}
              aiBusyLabel={ws.aiBusyLabel}
              savingAutomation={ws.savingAutomation}
              onUpdateAutomation={(next) => void ws.handleUpdateAutomation(next)}
              onStopAutomation={() => void ws.handleStopAutomation()}
              onOpenRecords={handleOpenPending}
              onOpenRunHistory={handleOpenRuns}
              ingestState={ws.ingestState}
              togglingSourceId={ws.togglingSourceId}
              onToggleIngestSource={ws.handleToggleIngestSource}
              onTestModelSlot={ws.handleTestModelSlot}
              onDiscoverModels={ws.handleDiscoverEngineModels}
              onProjectMappingChanged={ws.handleProjectMappingChanged}
              onRefreshCuratorEngines={ws.handleRefreshCuratorEngines}
              onSaveCuratorEngine={ws.handleSaveCuratorEngine}
              onDeleteCuratorEngine={ws.handleDeleteCuratorEngine}
              onSetDefaultCuratorEngine={ws.handleSetDefaultCuratorEngine}
              onTestCuratorEngine={ws.handleTestCuratorEngine}
              onClearEngineCooldown={ws.handleClearEngineCooldown}
              onNotify={showToast}
            />
          )}

          {tab === 'sync' && (
            <DeliveryView
              activeSubTab={deliverySubTab}
              onSubTabChange={setDeliverySubTab}
              teamState={ws.teamState}
              teamBusy={ws.teamBusy}
              projects={ws.projects}
              p2pState={ws.p2pState}
              p2pSettingsBusy={ws.p2pSettingsBusy}
              pairingBusy={ws.pairingBusy}
              acceptingTicket={ws.acceptingTicket}
              syncingPeerId={ws.syncingPeerId}
              syncingAllPeers={ws.syncingAllPeers}
              removingPeerId={ws.removingPeerId}
              onUpsertProjectSpace={(project, mode, role) =>
                void ws.handleUpsertProjectSpace(project, mode, role)
              }
              onRemoveProjectSpace={(project) => void ws.handleRemoveProjectSpace(project)}
              onDismissInboxItem={(inboxId) => void ws.handleDismissTeamInboxItem(inboxId)}
              onCheckTeamSync={() => void ws.handleCheckTeamSync()}
              onPublishRelease={(project, inboxId) =>
                void ws.handlePublishRelease(project, inboxId)
              }
              onUpdateP2pSettings={ws.handleUpdateP2pSettings}
              onCreatePairingTicket={ws.handleCreatePairingTicket}
              onUpdatePeerProjects={ws.handleUpdatePeerProjects}
              onAcceptPairingTicket={ws.handleAcceptPairingTicket}
              onSyncPeer={ws.handleSyncPeer}
              onSyncAllPeers={ws.handleSyncAllPeers}
              onRemovePeer={ws.handleRemovePeer}
              onOpenKnowledge={handleOpenKnowledge}
              onNotify={showToast}
            />
          )}
        </AppShell>

        <UpdateModal
          open={updater.updateModalOpen}
          state={updater.state}
          onClose={() => updater.setUpdateModalOpen(false)}
          onCheck={() => void updater.checkForUpdates(true)}
          onDownload={() => void updater.downloadUpdate()}
          onInstall={(stopBusy) => void updater.installUpdate(stopBusy)}
          onSnooze={() => void updater.snoozeUpdate()}
          onUpdatePrefs={(prefs) => void updater.setPreferences(prefs)}
        />

        {/* 右下角固定浮动 Toast */}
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
                className="pointer-events-auto flex items-center gap-2.5 rounded-xl border border-border bg-popover/95 py-2.5 pr-2.5 pl-3.5 text-[13px] leading-5 font-medium tabular-nums text-popover-foreground shadow-[0_4px_12px_rgba(15,23,42,0.12),0_12px_28px_-6px_rgba(15,23,42,0.18)] backdrop-blur-md"
              >
                {toast.tone === 'error' ? (
                  <AlertCircle className="size-4 shrink-0 text-red-500 dark:text-red-400" strokeWidth={2} />
                ) : toast.tone === 'info' ? (
                  <Info className="size-4 shrink-0 text-amber-500 dark:text-amber-400" strokeWidth={2} />
                ) : (
                  <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
                )}
                <span className="min-w-0 flex-1 break-words">{toast.message}</span>
                <button
                  type="button"
                  onClick={dismissToast}
                  aria-label="关闭通知"
                  className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                >
                  <X className="size-3.5" strokeWidth={1.8} />
                </button>
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </div>
    </TooltipProvider>
  )
}
