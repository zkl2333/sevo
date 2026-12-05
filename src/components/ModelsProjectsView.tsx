import { useMemo } from 'react'
import clsx from 'clsx'
import { Cpu, FolderGit2, Radar, RefreshCw } from 'lucide-react'
import type {
  AutomationRuntimeState,
  AutomationSettings,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  IngestState,
  ScanSessionsResult,
} from '../types'
import { AutomationPipelineCard } from './AutomationPipelineCard'
import { CuratorEnginePanel } from './CuratorEnginePanel'
import { ProjectMappingPanel } from './ProjectMappingDialog'
import { Button } from './ui/button'
import { Heading } from './ui/heading'
import { Switch } from './ui/switch'

export type ModelsProjectsSubTab = 'engines' | 'sources' | 'projects'

interface ModelsProjectsViewProps {
  activeSubTab: ModelsProjectsSubTab
  onSubTabChange: (tab: ModelsProjectsSubTab) => void
  curatorEngines: CuratorEngineInfo[]
  refreshingEngines: boolean
  savingEngine: boolean
  testingEngineId: string | null
  testingSlot?: 'quality' | 'fast' | null
  automationSettings?: AutomationSettings | null
  automationRuntime?: AutomationRuntimeState | null
  aiBusy?: boolean
  aiBusyLabel?: string
  savingAutomation?: boolean
  onUpdateAutomation?: (next: AutomationSettings) => void
  onRunAutomationNow?: () => void
  onStopAutomation?: () => void
  onOpenRecords?: () => void
  onOpenRunHistory?: (runId?: string) => void
  ingestState?: IngestState | null
  scanningTarget?: string | null
  togglingSourceId?: string | null
  onScanSessions?: (sources?: string[]) => Promise<ScanSessionsResult | null>
  onToggleIngestSource?: (sourceId: string, enabled: boolean) => Promise<void>
  onTestModelSlot?: (role: 'quality' | 'fast') => Promise<CuratorEngineTestResult | null>
  onProjectMappingChanged: () => void | Promise<void>
  onRefreshCuratorEngines: () => Promise<void>
  onSaveCuratorEngine: (config: CuratorEngineConfigInput) => Promise<boolean>
  onDeleteCuratorEngine: (engineId: string) => Promise<void>
  onSetDefaultCuratorEngine: (engineId: string) => Promise<void>
  onTestCuratorEngine: (engineId: string) => Promise<CuratorEngineTestResult | null>
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

export function ModelsProjectsView({
  activeSubTab,
  onSubTabChange,
  curatorEngines,
  refreshingEngines,
  savingEngine,
  testingEngineId,
  testingSlot,
  automationSettings,
  automationRuntime = null,
  aiBusy = false,
  aiBusyLabel = '',
  savingAutomation = false,
  onUpdateAutomation,
  onRunAutomationNow,
  onStopAutomation,
  onOpenRecords,
  onOpenRunHistory,
  ingestState = null,
  scanningTarget = null,
  togglingSourceId = null,
  onScanSessions,
  onToggleIngestSource,
  onTestModelSlot,
  onProjectMappingChanged,
  onRefreshCuratorEngines,
  onSaveCuratorEngine,
  onDeleteCuratorEngine,
  onSetDefaultCuratorEngine,
  onTestCuratorEngine,
  onNotify,
}: ModelsProjectsViewProps) {
  const availableEngineCount = useMemo(
    () => curatorEngines.filter((item) => item.available).length,
    [curatorEngines]
  )
  const sources = ingestState?.sources ?? []
  const enabledSourceCount = useMemo(
    () => sources.filter((item) => item.enabled).length,
    [sources]
  )
  const sessionSources = useMemo(
    () => sources.filter((item) => item.category === 'session'),
    [sources]
  )
  const memorySources = useMemo(
    () => sources.filter((item) => item.category !== 'session'),
    [sources]
  )
  const isScanningAll = scanningTarget === '__all__'

  const renderSourceGroup = (title: string, items: typeof sources) => {
    if (items.length === 0) return null
    return (
      <section className="overflow-hidden rounded-xl border border-border bg-card shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex items-center justify-between border-b border-border/70 bg-muted/35 px-4 py-2.5">
          <h3 className="text-xs font-semibold text-foreground">{title}</h3>
          <span className="text-[11px] tabular-nums text-muted-foreground">
            已启用 {items.filter((s) => s.enabled).length} / {items.length}
          </span>
        </div>
        <ul className="divide-y divide-border/60">
          {items.map((source) => {
            const isThisScanning = scanningTarget === source.id
            const isThisToggling = togglingSourceId === source.id
            return (
              <li
                key={source.id}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-muted/20"
              >
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={clsx(
                        'size-2 shrink-0 rounded-full',
                        source.detected ? 'bg-emerald-500' : 'bg-zinc-300 dark:bg-zinc-700'
                      )}
                      title={source.detected ? '本机已检测到' : '未检测到本地数据'}
                    />
                    <span
                      className={clsx(
                        'text-[13px] font-medium',
                        source.enabled ? 'text-foreground' : 'text-muted-foreground'
                      )}
                    >
                      {source.label}
                    </span>
                    <span className="text-[11px] tabular-nums text-muted-foreground">
                      已采 {source.capturedCount} 条
                    </span>
                  </div>
                  {source.description && (
                    <p className="pl-4 text-xs text-muted-foreground">{source.description}</p>
                  )}
                  <div
                    title={source.locationHint}
                    className="truncate pl-4 font-mono text-[11px] text-muted-foreground/80"
                  >
                    {source.locationHint}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-2.5">
                  {onScanSessions && (
                    <Button
                      variant="ghost"
                      size="xs"
                      disabled={scanningTarget !== null || isThisToggling}
                      onClick={() => void onScanSessions([source.id])}
                    >
                      <RefreshCw
                        className={clsx('size-3', isThisScanning && 'animate-spin')}
                        strokeWidth={1.8}
                      />
                      <span>{isThisScanning ? '扫描中…' : '立即扫描'}</span>
                    </Button>
                  )}
                  {onToggleIngestSource && (
                    <Switch
                      aria-label={`启用 ${source.label}`}
                      color="emerald"
                      checked={source.enabled}
                      disabled={isThisToggling || scanningTarget !== null}
                      onCheckedChange={(val) => void onToggleIngestSource(source.id, val)}
                    />
                  )}
                </div>
              </li>
            )
          })}
        </ul>
      </section>
    )
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>设置</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            配置自动运行方式、模型连接、采集来源与项目目录。
          </p>
        </div>
      </header>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="设置子面板"
          className="inline-flex h-8 items-center rounded-lg bg-muted p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'engines'}
            onClick={() => onSubTabChange('engines')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'engines'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Cpu className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>自动运行与模型</span>
            {curatorEngines.length > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {availableEngineCount}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'sources'}
            onClick={() => onSubTabChange('sources')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'sources'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <Radar className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>采集来源</span>
            {sources.length > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {enabledSourceCount}/{sources.length}
              </span>
            )}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === 'projects'}
            onClick={() => onSubTabChange('projects')}
            className={clsx(
              'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium transition-[background-color,color,box-shadow] duration-150',
              activeSubTab === 'projects'
                ? 'bg-card text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.06)]'
                : 'text-muted-foreground hover:text-foreground'
            )}
          >
            <FolderGit2 className="size-3.5 shrink-0" strokeWidth={1.75} />
            <span>项目目录</span>
          </button>
        </div>
      </div>

      {activeSubTab === 'engines' && (
        <div className="space-y-5">
          {automationSettings && onUpdateAutomation && (
            <AutomationPipelineCard
              settings={automationSettings}
              runtime={automationRuntime}
              engines={curatorEngines}
              aiBusy={aiBusy}
              aiBusyLabel={aiBusyLabel}
              saving={savingAutomation}
              onUpdateSettings={onUpdateAutomation}
              onRunNow={() => onRunAutomationNow?.()}
              onStop={() => onStopAutomation?.()}
              onOpenModels={() => onSubTabChange('engines')}
              onOpenPending={() => onOpenRecords?.()}
              onOpenRunHistory={onOpenRunHistory}
            />
          )}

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
        </div>
      )}

      {activeSubTab === 'sources' && (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-3 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="space-y-0.5 text-xs">
              <div className="font-medium text-foreground">
                已启用 {enabledSourceCount} / {sources.length} 项采集来源
              </div>
              <div className="tabular-nums text-muted-foreground">
                上次扫描：{ingestState?.lastScannedAt || '尚未扫描'}
              </div>
            </div>
            {onScanSessions && (
              <Button
                variant="outline"
                size="sm"
                disabled={scanningTarget !== null || enabledSourceCount === 0}
                onClick={() => void onScanSessions()}
              >
                <RefreshCw
                  className={clsx('size-3.5', isScanningAll && 'animate-spin')}
                  strokeWidth={1.8}
                />
                <span>{isScanningAll ? '扫描中…' : '扫描已启用源'}</span>
              </Button>
            )}
          </div>

          {sources.length === 0 ? (
            <div className="rounded-xl border border-dashed border-border bg-card px-4 py-8 text-center text-xs text-muted-foreground">
              暂无可用的采集来源配置。
            </div>
          ) : (
            <div className="space-y-4">
              {renderSourceGroup('会话记录采集', sessionSources)}
              {renderSourceGroup('外部记忆与规则采集', memorySources)}
            </div>
          )}
        </div>
      )}

      {activeSubTab === 'projects' && (
        <ProjectMappingPanel
          active={activeSubTab === 'projects'}
          embedded
          onChanged={onProjectMappingChanged}
          onNotify={onNotify}
        />
      )}
    </div>
  )
}
