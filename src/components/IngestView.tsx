import { useEffect, useMemo, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  Check,
  Copy,
  Cpu,
  FolderGit2,
  Loader2,
  Radar,
  RefreshCw,
  Terminal,
} from 'lucide-react'
import type {
  AutomationSettings,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  IngestSourceStatus,
  IngestState,
  ScanSessionsResult,
} from '../types'
import { CuratorEnginePanel } from './CuratorEnginePanel'
import { ProjectMappingPanel } from './ProjectMappingDialog'
import { Heading, Subheading } from './ui/heading'
import { Switch } from './ui/switch'

export type IngestSubTab = 'sources' | 'projects' | 'engines' | 'mcp'
type McpConfigMode = 'prompt' | 'json'

interface IngestViewProps {
  activeSubTab: IngestSubTab
  onSubTabChange: (tab: IngestSubTab) => void
  ingestState: IngestState | null
  curatorEngines: CuratorEngineInfo[]
  refreshingEngines: boolean
  savingEngine: boolean
  testingEngineId: string | null
  testingSlot?: 'quality' | 'fast' | null
  automationSettings?: AutomationSettings | null
  savingAutomation?: boolean
  onUpdateAutomation?: (next: AutomationSettings) => void
  onTestModelSlot?: (role: 'quality' | 'fast') => Promise<CuratorEngineTestResult | null>
  scanningTarget: string | null
  togglingSourceId: string | null
  mcpBinaryPath: string
  dataDir: string
  onScanSessions: (sources?: string[]) => Promise<ScanSessionsResult | null>
  onToggleIngestSource: (sourceId: string, enabled: boolean) => Promise<void>
  onProjectMappingChanged: () => void | Promise<void>
  onRefreshCuratorEngines: () => Promise<void>
  onSaveCuratorEngine: (config: CuratorEngineConfigInput) => Promise<boolean>
  onDeleteCuratorEngine: (engineId: string) => Promise<void>
  onSetDefaultCuratorEngine: (engineId: string) => Promise<void>
  onTestCuratorEngine: (engineId: string) => Promise<CuratorEngineTestResult | null>
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

async function copyText(text: string): Promise<boolean> {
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

export function IngestView({
  activeSubTab,
  onSubTabChange,
  ingestState,
  curatorEngines,
  refreshingEngines,
  savingEngine,
  testingEngineId,
  testingSlot,
  automationSettings,
  savingAutomation,
  onUpdateAutomation,
  onTestModelSlot,
  scanningTarget,
  togglingSourceId,
  mcpBinaryPath,
  dataDir,
  onScanSessions,
  onToggleIngestSource,
  onProjectMappingChanged,
  onRefreshCuratorEngines,
  onSaveCuratorEngine,
  onDeleteCuratorEngine,
  onSetDefaultCuratorEngine,
  onTestCuratorEngine,
  onNotify,
}: IngestViewProps) {
  const [mcpMode, setMcpMode] = useState<McpConfigMode>('prompt')
  const [copiedMcp, setCopiedMcp] = useState(false)
  const copyTimerRef = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
    }
  }, [])

  const allSources = ingestState?.sources ?? []
  const memorySources = useMemo(
    () => allSources.filter((item) => item.category === 'memory'),
    [allSources]
  )
  const sessionSources = useMemo(
    () => allSources.filter((item) => item.category === 'session'),
    [allSources]
  )

  const enabledCount = useMemo(
    () => allSources.filter((item) => item.enabled).length,
    [allSources]
  )
  const enabledMemoryCount = useMemo(
    () => memorySources.filter((item) => item.enabled).length,
    [memorySources]
  )
  const enabledSessionCount = useMemo(
    () => sessionSources.filter((item) => item.enabled).length,
    [sessionSources]
  )
  const availableEngineCount = useMemo(
    () => curatorEngines.filter((item) => item.available).length,
    [curatorEngines]
  )

  const isScanningAny = scanningTarget !== null
  const isScanningAll = scanningTarget === '__all__'

  const aiSetupPrompt = useMemo(
    () =>
      [
        '请帮我接入本地 Sevo 知识库 MCP 插件，并按以下约定协作：',
        '',
        '1. 插件挂载',
        `- 本机 sevo-mcp 路径：${mcpBinaryPath}（本地数据目录：${dataDir}）`,
        '- 若当前客户端尚未配置 sevo MCP，请先注册为 Stdio MCP 服务（命令即上述路径，无需额外参数）。',
        '',
        '2. 开始任务前读取项目上下文',
        '- 进入仓库开始开发或排查问题前，先调用 sevo_bootstrap（传入当前仓库路径 project_path）读取该项目的置顶重点与笔记索引。',
        '- 遇到与当前任务匹配适用场景的条目，再调用 sevo_read 阅读全文；需要关键词检索时使用 sevo_search。',
        '',
        '3. 排障与纠偏留存线索',
        '- 常规顺畅完成的任务无需上报；仅当出现以下情况时，调用 sevo_drop_clue 记录带真实文件路径、函数名或日志字段的客观线索：',
        '  · 被用户纠正了旧认知或错误做法；',
        '  · 排查反直觉问题后找到明确根因并修复；',
        '  · 用户明确要求记录到知识库。',
        '- 一线协作中不要直接改写已有笔记全文；整理线索池时再使用 sevo_list_clues、sevo_prepare_change 与 sevo_submit_change（传 source_clue_ids）生成提案。',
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

  const handleSwitchMcpMode = (nextMode: McpConfigMode) => {
    setMcpMode(nextMode)
    setCopiedMcp(false)
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current)
      copyTimerRef.current = null
    }
  }

  const handleCopyMcpConfig = async () => {
    const content = mcpMode === 'prompt' ? aiSetupPrompt : mcpConfigJson
    const ok = await copyText(content)
    if (ok) {
      setCopiedMcp(true)
      onNotify(
        mcpMode === 'prompt' ? '已复制 MCP 接入 Prompt' : '已复制 MCP 插件 JSON',
        'success'
      )
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedMcp(false)
        copyTimerRef.current = null
      }, 2000)
    } else {
      onNotify('复制失败，请手动选中下方内容复制', 'error')
    }
  }

  const renderSourceRow = (source: IngestSourceStatus) => {
    const isThisScanning = scanningTarget === source.id
    const isThisToggling = togglingSourceId === source.id

    return (
      <li
        key={source.id}
        className="flex flex-wrap items-center justify-between gap-4 px-5 py-3.5 transition-colors duration-150 hover:bg-accent"
      >
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span
              className={clsx(
                'text-[13.5px] leading-snug font-medium',
                source.enabled ? 'text-zinc-900 dark:text-zinc-100' : 'text-zinc-500 dark:text-zinc-400'
              )}
            >
              {source.label}
            </span>
            {source.detected ? (
              <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.09] px-1.5 py-[3px] text-[11px] leading-none font-medium text-emerald-700 dark:text-emerald-400">
                <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                <span>已就绪</span>
              </span>
            ) : (
              <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium text-zinc-500 dark:text-zinc-400">
                <span className="size-1.5 shrink-0 rounded-full bg-zinc-300 dark:bg-zinc-700" aria-hidden="true" />
                <span>未检测到</span>
              </span>
            )}
          </div>

          <p className="text-xs leading-5 text-pretty text-zinc-500 dark:text-zinc-400">{source.description}</p>

          <div
            title={source.locationHint}
            className="truncate font-mono text-[11px] leading-4 text-zinc-400 dark:text-zinc-500"
          >
            {source.locationHint}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-3">
          <span className="min-w-[4.5rem] text-right text-xs leading-none tabular-nums text-zinc-500 dark:text-zinc-400">
            已采 {source.capturedCount} 条
          </span>

          <button
            type="button"
            disabled={isScanningAny || isThisToggling}
            onClick={() => void onScanSessions([source.id])}
            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <RefreshCw
              className={clsx(
                'size-3.5 shrink-0',
                isThisScanning ? 'animate-spin text-zinc-700 dark:text-zinc-300' : 'text-zinc-400 dark:text-zinc-500'
              )}
              strokeWidth={1.75}
            />
            <span>{isThisScanning ? '扫描中…' : '单独扫描'}</span>
          </button>

          <Switch
            aria-label={`启用 ${source.label}`}
            color="dark/zinc"
            checked={source.enabled}
            disabled={isThisToggling || isScanningAny}
            onChange={(val) => void onToggleIngestSource(source.id, val)}
          />
        </div>
      </li>
    )
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>采集与接入</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
            管理本地会话与跨工具长期记忆采集源、项目目录归属规则及 MCP 接入。
          </p>
        </div>

        <button
          type="button"
          disabled={isScanningAny || enabledCount === 0}
          onClick={() => void onScanSessions()}
          className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
        >
          <RefreshCw
            className={clsx('size-3.5 shrink-0', isScanningAll && 'animate-spin')}
            strokeWidth={1.8}
          />
          <span>{isScanningAll ? '正在扫描…' : '扫描已启用源'}</span>
        </button>
      </header>

      {/* 顶部紧凑分段切换器 + 上次扫描时间 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="采集与接入子面板"
          className="inline-flex items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'sources'}
            onClick={() => onSubTabChange('sources')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'sources'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <Radar className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>被动采集源</span>
            {allSources.length > 0 && (
              <span
                className={clsx(
                  'rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'sources'
                    ? 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400'
                    : 'bg-zinc-900/[0.045] dark:bg-white/[0.04] text-zinc-400 dark:text-zinc-500'
                )}
              >
                {enabledCount}/{allSources.length}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'projects'}
            onClick={() => onSubTabChange('projects')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'projects'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <FolderGit2 className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目目录映射</span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'engines'}
            onClick={() => onSubTabChange('engines')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'engines'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <Cpu className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>提炼引擎 (ACP)</span>
            {curatorEngines.length > 0 && (
              <span
                className={clsx(
                  'rounded px-1 py-0.5 text-[10.5px] leading-none tabular-nums',
                  activeSubTab === 'engines'
                    ? 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400'
                    : 'bg-zinc-900/[0.045] dark:bg-white/[0.04] text-zinc-400 dark:text-zinc-500'
                )}
              >
                {availableEngineCount}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'mcp'}
            onClick={() => onSubTabChange('mcp')}
            className={clsx(
              'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'mcp'
                ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
            )}
          >
            <Terminal className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>MCP 主动接入</span>
          </button>
        </div>

        {activeSubTab === 'sources' && (
          <span className="text-xs leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
            上次扫描：{ingestState?.lastScannedAt || '尚未扫描'}
          </span>
        )}
      </div>

      {/* 子面板 1：被动采集源 */}
      {activeSubTab === 'sources' && (
        <div className="space-y-4">
          {!ingestState ? (
            <div className="flex items-center justify-center gap-2 rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 py-12 text-xs text-zinc-500 dark:text-zinc-400 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.75} />
              <span>正在探测本机采集源状态…</span>
            </div>
          ) : (
            <>
              {/* 分组一：跨工具长期记忆与仓库规则（6 项） */}
              <section className="overflow-hidden rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/55 dark:border-zinc-800/55 bg-zinc-50/60 dark:bg-zinc-800/60 px-5 py-3">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[13.5px]! leading-none text-zinc-800 dark:text-zinc-200">
                      跨工具长期记忆与仓库规则
                    </Subheading>
                    <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400">
                      {memorySources.length} 项
                    </span>
                  </div>
                  <span className="text-xs leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                    已启用 {enabledMemoryCount}/{memorySources.length}
                  </span>
                </div>

                {memorySources.length === 0 ? (
                  <div className="px-5 py-7 text-center text-xs text-zinc-500 dark:text-zinc-400">
                    暂无已注册的长期记忆与规则采集源
                  </div>
                ) : (
                  <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50">
                    {memorySources.map(renderSourceRow)}
                  </ul>
                )}
              </section>

              {/* 分组二：本地会话记录（4 项） */}
              <section className="overflow-hidden rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/55 dark:border-zinc-800/55 bg-zinc-50/60 dark:bg-zinc-800/60 px-5 py-3">
                  <div className="flex items-center gap-2">
                    <Subheading className="text-[13.5px]! leading-none text-zinc-800 dark:text-zinc-200">
                      本地会话记录
                    </Subheading>
                    <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-zinc-500 dark:text-zinc-400">
                      {sessionSources.length} 项
                    </span>
                  </div>
                  <span className="text-xs leading-none tabular-nums text-zinc-400 dark:text-zinc-500">
                    已启用 {enabledSessionCount}/{sessionSources.length}
                  </span>
                </div>

                {sessionSources.length === 0 ? (
                  <div className="px-5 py-7 text-center text-xs text-zinc-500 dark:text-zinc-400">
                    暂无已注册的本地会话采集源
                  </div>
                ) : (
                  <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50">
                    {sessionSources.map(renderSourceRow)}
                  </ul>
                )}
              </section>
            </>
          )}
        </div>
      )}

      {/* 子面板 2：项目目录映射 */}
      {activeSubTab === 'projects' && (
        <ProjectMappingPanel
          active={activeSubTab === 'projects'}
          embedded
          onChanged={onProjectMappingChanged}
          onNotify={onNotify}
        />
      )}

      {/* 子面板 3：可配置提炼引擎 (ACP) */}
      {activeSubTab === 'engines' && (
        <CuratorEnginePanel
          engines={curatorEngines}
          refreshing={refreshingEngines}
          saving={savingEngine}
          testingEngineId={testingEngineId}
          testingSlot={testingSlot}
          automation={automationSettings}
          savingAutomation={savingAutomation}
          onUpdateAutomation={onUpdateAutomation}
          onTestModelSlot={onTestModelSlot}
          onRefresh={onRefreshCuratorEngines}
          onSaveEngine={onSaveCuratorEngine}
          onDeleteEngine={onDeleteCuratorEngine}
          onSetDefaultEngine={onSetDefaultCuratorEngine}
          onTestEngine={onTestCuratorEngine}
        />
      )}

      {/* 子面板 4：MCP 主动接入（纯净输入配置，不含 Skills 输出） */}
      {activeSubTab === 'mcp' && (
        <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 space-y-1">
              <Subheading className="text-[14.5px]! text-zinc-900 dark:text-zinc-100">
                MCP 主动接入配置
              </Subheading>
              <p className="text-xs/5 text-pretty text-zinc-500 dark:text-zinc-400">
                {mcpMode === 'prompt'
                  ? '复制下方引导 Prompt 发给 AI 编程助手即可完成 Stdio MCP 挂载，并约定开发前按需读取项目索引、排障后留存客观线索。'
                  : '适合直接粘贴到 Cursor、Claude Desktop、Windsurf 或其他支持 Stdio MCP 工具的配置文件中。'}
              </p>
            </div>

            <div
              role="tablist"
              aria-label="MCP 配置格式"
              className="inline-flex shrink-0 items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5"
            >
              <button
                type="button"
                role="tab"
                aria-selected={mcpMode === 'prompt'}
                onClick={() => handleSwitchMcpMode('prompt')}
                className={clsx(
                  'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                  mcpMode === 'prompt'
                    ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                    : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                )}
              >
                <span>接入 Prompt</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mcpMode === 'json'}
                onClick={() => handleSwitchMcpMode('json')}
                className={clsx(
                  'inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
                  mcpMode === 'json'
                    ? 'bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.05)]'
                    : 'text-zinc-500 dark:text-zinc-400 hover:text-zinc-800 dark:hover:text-zinc-200'
                )}
              >
                <span>插件 JSON</span>
              </button>
            </div>
          </div>

          <div className="mt-4">
            {mcpMode === 'prompt' ? (
              <div className="max-h-[26rem] overflow-y-auto rounded-xl bg-zinc-900/[0.028] dark:bg-white/[0.04] px-4 py-3.5 text-[12.5px] leading-[1.7] text-zinc-700 dark:text-zinc-300">
                <pre className="whitespace-pre-wrap break-words font-sans">{aiSetupPrompt}</pre>
              </div>
            ) : (
              <div className="overflow-x-auto rounded-xl bg-zinc-900 px-4 py-3.5 font-mono text-xs/5 text-zinc-100">
                <pre className="whitespace-pre-wrap break-all">{mcpConfigJson}</pre>
              </div>
            )}
          </div>

          <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-zinc-200/55 dark:border-zinc-800/55 pt-3.5">
            <div className="min-w-0 space-y-0.5 text-xs text-zinc-500 dark:text-zinc-400">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="shrink-0 text-zinc-400 dark:text-zinc-500">本机 sevo-mcp 路径：</span>
                <code className="truncate rounded bg-zinc-900/[0.04] dark:bg-white/[0.04] px-1.5 py-0.5 font-mono text-[11.5px] text-zinc-700 dark:text-zinc-300">
                  {mcpBinaryPath}
                </code>
              </div>
            </div>

            <button
              type="button"
              onClick={() => void handleCopyMcpConfig()}
              className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:opacity-90"
            >
              {copiedMcp ? (
                <>
                  <Check className="size-3.5 shrink-0" strokeWidth={2} />
                  <span>{mcpMode === 'prompt' ? '已复制 Prompt' : '已复制插件 JSON'}</span>
                </>
              ) : (
                <>
                  <Copy className="size-3.5 shrink-0" strokeWidth={1.75} />
                  <span>{mcpMode === 'prompt' ? '复制 Prompt' : '复制插件 JSON'}</span>
                </>
              )}
            </button>
          </div>
        </section>
      )}
    </div>
  )
}
