import { useMemo } from 'react'
import clsx from 'clsx'
import { Cpu, FolderGit2 } from 'lucide-react'
import type {
  AutomationSettings,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
} from '../types'
import { CuratorEnginePanel } from './CuratorEnginePanel'
import { ProjectMappingPanel } from './ProjectMappingDialog'
import { Heading } from './ui/heading'

export type ModelsProjectsSubTab = 'engines' | 'projects'

interface ModelsProjectsViewProps {
  activeSubTab: ModelsProjectsSubTab
  onSubTabChange: (tab: ModelsProjectsSubTab) => void
  curatorEngines: CuratorEngineInfo[]
  refreshingEngines: boolean
  savingEngine: boolean
  testingEngineId: string | null
  testingSlot?: 'quality' | 'fast' | null
  automationSettings?: AutomationSettings | null
  savingAutomation?: boolean
  onUpdateAutomation?: (next: AutomationSettings) => void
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
  savingAutomation,
  onUpdateAutomation,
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

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>模型与项目</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            配置主力与快模型连接，并管理代码仓库与项目的本地目录归属。
          </p>
        </div>
      </header>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="模型与项目子面板"
          className="inline-flex items-center rounded-lg bg-muted p-0.5"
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
            <span>双模型与连接</span>
            {curatorEngines.length > 0 && (
              <span className="inline-flex items-center justify-center rounded bg-secondary px-1 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                {availableEngineCount}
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
            <span>项目目录映射</span>
          </button>
        </div>
      </div>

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
