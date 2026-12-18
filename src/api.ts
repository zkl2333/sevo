import { invoke } from '@tauri-apps/api/core'
import { runBrowserFallback } from './browserFallback'
import type {
  AdoptSkillInput,
  AgentHubState,
  ApproveResult,
  AutomationRuntimeState,
  AutomationSettings,
  BatchAdoptUnmanagedSkillsInput,
  BatchAdoptUnmanagedSkillsResult,
  BatchDeleteSkillsResult,
  BatchDeleteUnmanagedSkillsInput,
  BatchDeleteWorkflowSkillsInput,
  BatchUpdateExternalSkillsInput,
  BatchUpdateExternalSkillsResult,
  BootstrapPack,
  Clue,
  CurateResult,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineTestResult,
  CuratorModelOption,
  CustomAgentInput,
  DeleteUnmanagedSkillInput,
  DeleteWorkflowSkillInput,
  DiscoveredRepo,
  DropClueInput,
  EngineCooldownInfo,
  ExternalSkillUpdateResult,
  ImportFileInput,
  ImportMcpsResult,
  IngestState,
  McpServerConfigInput,
  NoteDetail,
  NoteLifecycle,
  NoteRevision,
  NoteStatus,
  NoteSummary,
  Overview,
  P2pState,
  PairingTicketInfo,
  PeerRole,
  ProjectOrganizePlan,
  ProjectRuleGroup,
  ProjectSpaceMode,
  ProjectSpaceRole,
  Proposal,
  PublishResult,
  RsiHealthReport,
  SanitizeCluesResult,
  SaveWorkflowSkillInput,
  ScanSessionsResult,
  SelfCheckResult,
  SelfHealResult,
  SkillDeleteResult,
  SkillHubState,
  SkillSyncMultiResult,
  SkillSyncState,
  SyncMcpsResult,
  SyncPeerResult,
  TeamInboxItem,
  TeamState,
  TriageResult,
  UpdateExternalSkillInput,
  UpdateSkillDistributionInput,
  UpdateStateSnapshot,
  WorkflowSkillDetail,
} from './types'

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

async function callCommand<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauriRuntime()) {
    return invoke<T>(cmd, args)
  }
  return runBrowserFallback(cmd, args) as Promise<T>
}

export const api = {
  getOverview: () => callCommand<Overview>('get_overview'),
  listProposals: () => callCommand<Proposal[]>('list_proposals'),
  runSelfCheck: (proposalId: string) =>
    callCommand<SelfCheckResult>('run_self_check', { proposalId }),
  approveProposal: (proposalId: string) =>
    callCommand<ApproveResult>('approve_proposal', { proposalId }),
  undoProposal: (proposalId: string) =>
    callCommand<Proposal>('undo_proposal', { proposalId }),
  dismissProposal: (proposalId: string) =>
    callCommand<void>('dismiss_proposal', { proposalId }),
  clearApprovedProposals: () => callCommand<number>('clear_approved_proposals'),

  listProjects: () => callCommand<string[]>('list_projects'),
  listProjectMappings: () => callCommand<ProjectRuleGroup[]>('list_project_mappings'),
  addProjectPath: (project: string, dirPath: string) =>
    callCommand<ProjectRuleGroup>('add_project_path', { project, dirPath }),
  removeProjectPath: (id: number) => callCommand<void>('remove_project_path', { id }),
  renameProject: (oldProject: string, newProject: string) =>
    callCommand<void>('rename_project', { oldProject, newProject }),
  discoverGitRepos: (rootDir?: string, maxDepth?: number) =>
    callCommand<DiscoveredRepo[]>('discover_git_repos', {
      rootDir: rootDir ?? null,
      maxDepth: maxDepth ?? null,
    }),
  suggestProjectOrganization: (rootDir?: string, engine?: string) =>
    callCommand<ProjectOrganizePlan>('suggest_project_organization', {
      rootDir: rootDir ?? null,
      engine: engine ?? null,
    }),
  pickDirectory: () => callCommand<string | null>('pick_directory'),
  searchNotes: (query?: string, scope?: string, project?: string) =>
    callCommand<NoteSummary[]>('search_notes', {
      query: query ?? null,
      scope: scope ?? null,
      project: project ?? null,
    }),
  readNote: (noteId: string) => callCommand<NoteDetail>('read_note', { noteId }),
  toggleNotePin: (noteId: string, pinned: boolean) =>
    callCommand<NoteDetail>('toggle_note_pin', { noteId, pinned }),
  setNoteStatus: (noteId: string, status: NoteStatus) =>
    callCommand<NoteDetail>('set_note_status', { noteId, status }),
  setNoteLifecycle: (noteId: string, lifecycle: NoteLifecycle) =>
    callCommand<NoteDetail>('set_note_lifecycle', { noteId, lifecycle }),
  updateNoteTrigger: (noteId: string, triggerHint: string) =>
    callCommand<NoteDetail>('update_note_trigger', { noteId, triggerHint }),
  bootstrapProject: (project?: string, projectPath?: string) =>
    callCommand<BootstrapPack>('bootstrap_project', {
      project: project ?? null,
      projectPath: projectPath ?? null,
    }),
  getSkillSyncState: () => callCommand<SkillSyncState>('get_skill_sync_state'),
  toggleSkillSync: (enabled: boolean) =>
    callCommand<SkillSyncState>('toggle_skill_sync', { enabled }),
  syncAllSkills: () => callCommand<SkillSyncState>('sync_all_skills'),
  saveNote: (noteId: string, title: string, content: string, summary?: string) =>
    callCommand<NoteDetail>('save_note', {
      noteId,
      title,
      content,
      summary: summary ?? null,
    }),
  createNote: (project: string, title: string, content: string) =>
    callCommand<NoteDetail>('create_note', { project, title, content }),
  deleteNote: (noteId: string) => callCommand<void>('delete_note', { noteId }),
  moveNoteProject: (noteId: string, project: string) =>
    callCommand<NoteDetail>('move_note_project', { noteId, project }),
  importMarkdownFiles: (project: string, files: ImportFileInput[]) =>
    callCommand<NoteDetail[]>('import_markdown_files', { project, files }),
  revealInExplorer: (path: string) => callCommand<void>('reveal_in_explorer', { path }),
  openExternalUrl: (url: string) => callCommand<void>('open_external_url', { url }),
  listRevisions: (noteId: string) =>
    callCommand<NoteRevision[]>('list_revisions', { noteId }),
  rollbackNote: (noteId: string, revisionId: number) =>
    callCommand<NoteDetail>('rollback_note', { noteId, revisionId }),

  promoteToTeam: (noteId: string, summary?: string) =>
    callCommand<TeamInboxItem>('promote_to_team', {
      noteId,
      summary: summary ?? null,
    }),
  getTeamState: () => callCommand<TeamState>('get_team_state'),
  upsertProjectSpace: (project: string, mode: ProjectSpaceMode, localRole: ProjectSpaceRole) =>
    callCommand<TeamState>('upsert_project_space', { project, mode, localRole }),
  removeProjectSpace: (project: string) =>
    callCommand<TeamState>('remove_project_space', { project }),
  dismissTeamInboxItem: (inboxId: string) =>
    callCommand<TeamState>('dismiss_team_inbox_item', { inboxId }),
  checkTeamSync: () => callCommand<TeamState>('check_team_sync'),
  publishTeamRelease: (project?: string, inboxId?: string) =>
    callCommand<PublishResult>('publish_team_release', {
      project: project ?? null,
      inboxId: inboxId ?? null,
    }),

  listClues: (status?: string) =>
    callCommand<Clue[]>('list_clues', { status: status ?? null }),
  dropClue: (input: DropClueInput) => callCommand<Clue>('drop_clue', { input }),
  dismissClue: (clueId: string) => callCommand<void>('dismiss_clue', { clueId }),
  restoreClue: (clueId: string) => callCommand<Clue>('restore_clue', { clueId }),
  clearProcessedClues: () => callCommand<number>('clear_processed_clues'),
  getIngestState: () => callCommand<IngestState>('get_ingest_state'),
  toggleIngestSource: (sourceId: string, enabled: boolean) =>
    callCommand<IngestState>('toggle_ingest_source', { sourceId, enabled }),
  scanSessions: (sources?: string[]) =>
    callCommand<ScanSessionsResult>('scan_sessions', { sources: sources ?? null }),
  listCuratorEngines: () =>
    callCommand<CuratorEngineInfo[]>('list_curator_engines'),
  saveCuratorEngine: (config: CuratorEngineConfigInput) =>
    callCommand<CuratorEngineInfo[]>('save_curator_engine', { config }),
  deleteCuratorEngine: (engineId: string) =>
    callCommand<CuratorEngineInfo[]>('delete_curator_engine', { engineId }),
  setDefaultCuratorEngine: (engineId: string) =>
    callCommand<CuratorEngineInfo[]>('set_default_curator_engine', { engineId }),
  discoverCuratorEngineModels: (engineId: string) =>
    callCommand<CuratorModelOption[]>('discover_curator_engine_models', { engineId }),
  testCuratorEngine: (engineId: string) =>
    callCommand<CuratorEngineTestResult>('test_curator_engine', { engineId }),
  testModelSlot: (role: 'quality' | 'fast') =>
    callCommand<CuratorEngineTestResult>('test_model_slot', { role }),
  listEngineCooldowns: () =>
    callCommand<EngineCooldownInfo[]>('list_engine_cooldowns'),
  clearEngineCooldown: (engineId?: string) =>
    callCommand<EngineCooldownInfo[]>('clear_engine_cooldown', {
      engineId: engineId ?? null,
    }),
  triageClues: (clueIds?: string[], project?: string, maxBatch?: number, runId?: string) =>
    callCommand<TriageResult>('triage_clues', {
      clueIds: clueIds ?? null,
      project: project ?? null,
      maxBatch: maxBatch ?? null,
      runId: runId ?? null,
    }),
  curateClues: (clueIds?: string[], engine?: string, runId?: string) =>
    callCommand<CurateResult>('curate_clues', {
      clueIds: clueIds ?? null,
      engine: engine ?? null,
      runId: runId ?? null,
    }),
  cancelCurate: (runId: string) => callCommand<boolean>('cancel_curate', { runId }),

  getRsiHealthReport: () => callCommand<RsiHealthReport>('get_rsi_health_report'),
  refreshRsiHealthReport: () => callCommand<RsiHealthReport>('refresh_rsi_health_report'),
  dismissRsiRecurrence: (clueId: string, targetId: string) =>
    callCommand<void>('dismiss_rsi_recurrence', { clueId, targetId }),
  sanitizeExistingClues: () => callCommand<SanitizeCluesResult>('sanitize_existing_clues'),
  selfHealRsiNote: (
    kind: 'stale_anchor' | 'recurrence',
    noteId: string,
    clueId?: string,
    engine?: string
  ) =>
    callCommand<SelfHealResult>('self_heal_rsi_note', {
      kind,
      noteId,
      clueId: clueId ?? null,
      engine: engine ?? null,
    }),
  selfHealRsiSkill: (
    slug: string,
    issueKind: 'stale_anchor' | 'post_use_correction' | 'overlap' | string,
    options?: {
      clueId?: string
      overlapSlug?: string
      engine?: string
    }
  ) =>
    callCommand<SelfHealResult>('self_heal_rsi_skill', {
      slug,
      issueKind,
      clueId: options?.clueId ?? null,
      overlapSlug: options?.overlapSlug ?? null,
      engine: options?.engine ?? null,
    }),
  synthesizeWorkflowSkill: (options?: {
    project?: string
    focusHint?: string
    engine?: string
  }) =>
    callCommand<SelfHealResult>('synthesize_workflow_skill', {
      project: options?.project ?? null,
      focusHint: options?.focusHint ?? null,
      engine: options?.engine ?? null,
    }),
  getAutomationSettings: () => callCommand<AutomationSettings>('get_automation_settings'),
  saveAutomationSettings: (settings: AutomationSettings) =>
    callCommand<AutomationSettings>('save_automation_settings', { settings }),
  getAutomationRuntime: () => callCommand<AutomationRuntimeState>('get_automation_runtime'),
  runAutomationPipelineNow: () => callCommand<boolean>('run_automation_pipeline_now'),
  stopAutomationPipeline: () => callCommand<boolean>('stop_automation_pipeline'),

  getP2pState: () => callCommand<P2pState>('get_p2p_state'),
  updateP2pSettings: (enabled: boolean, lanOnly: boolean, deviceName: string) =>
    callCommand<P2pState>('update_p2p_settings', { enabled, lanOnly, deviceName }),
  createPairingTicket: (
    role: PeerRole,
    options?: {
      projects?: string[]
      spaceMode?: ProjectSpaceMode
      inviteeRole?: ProjectSpaceRole
    }
  ) =>
    callCommand<PairingTicketInfo>('create_pairing_ticket', {
      role,
      projects: options?.projects ?? null,
      spaceMode: options?.spaceMode ?? null,
      inviteeRole: options?.inviteeRole ?? null,
    }),
  updatePeerSharedProjects: (endpointId: string, projects: string[]) =>
    callCommand<P2pState>('update_peer_shared_projects', { endpointId, projects }),
  acceptPairingTicket: (ticket: string) =>
    callCommand<SyncPeerResult>('accept_pairing_ticket', { ticket }),
  syncPeer: (endpointId: string) =>
    callCommand<SyncPeerResult>('sync_peer', { endpointId }),
  syncAllPeers: () => callCommand<SyncPeerResult[]>('sync_all_peers'),
  removeTrustedPeer: (endpointId: string) =>
    callCommand<P2pState>('remove_trusted_peer', { endpointId }),

  getUpdateState: () => callCommand<UpdateStateSnapshot>('get_update_state'),

  checkForUpdates: (manual = true) =>
    callCommand<UpdateStateSnapshot>('check_for_updates', { manual }),

  downloadUpdate: () => callCommand<UpdateStateSnapshot>('download_update'),

  installUpdateNow: (stopBusyTasks = false) =>
    callCommand<UpdateStateSnapshot>('install_update_now', { stopBusyTasks }),

  snoozeUpdate: () => callCommand<UpdateStateSnapshot>('snooze_update'),

  setUpdatePreferences: (prefs: { autoDownload?: boolean; autoInstall?: boolean }) =>
    callCommand<UpdateStateSnapshot>('set_update_preferences', prefs),

  getAgentHubState: () => callCommand<AgentHubState>('get_agent_hub_state'),

  toggleAgentHooks: (agentId: string, enabled: boolean) =>
    callCommand<AgentHubState>('toggle_agent_hooks', { agentId, enabled }),

  toggleAgentMemoryTakeover: (
    agentId: string,
    enabled: boolean,
    disableNativeAutoMemory?: boolean
  ) =>
    callCommand<AgentHubState>('toggle_agent_memory_takeover', {
      agentId,
      enabled,
      disableNativeAutoMemory,
    }),

  toggleAgentSevoMcp: (agentId: string, enabled: boolean) =>
    callCommand<AgentHubState>('toggle_agent_sevo_mcp', { agentId, enabled }),

  importExistingMcps: () => callCommand<ImportMcpsResult>('import_existing_mcps'),

  saveMcpServer: (input: McpServerConfigInput) =>
    callCommand<AgentHubState>('save_mcp_server', { input }),

  deleteMcpServer: (serverId: string) =>
    callCommand<AgentHubState>('delete_mcp_server', { serverId }),

  syncMcpsToAgents: (agentIds?: string[]) =>
    callCommand<SyncMcpsResult>('sync_mcps_to_agents', { agentIds }),

  saveCustomAgent: (input: CustomAgentInput) =>
    callCommand<AgentHubState>('save_custom_agent', { input }),

  deleteCustomAgent: (agentId: string) =>
    callCommand<AgentHubState>('delete_custom_agent', { agentId }),

  getSkillHubState: () => callCommand<SkillHubState>('get_skill_hub_state'),

  readWorkflowSkill: (slug: string) =>
    callCommand<WorkflowSkillDetail>('read_workflow_skill', { slug }),

  adoptSkill: (input: AdoptSkillInput) =>
    callCommand<SkillHubState>('adopt_skill', { input }),

  saveWorkflowSkill: (input: SaveWorkflowSkillInput) =>
    callCommand<SkillHubState>('save_workflow_skill', { input }),

  updateWorkflowSkillDistribution: (input: UpdateSkillDistributionInput) =>
    callCommand<SkillHubState>('update_workflow_skill_distribution', { input }),

  updateExternalWorkflowSkill: (input: UpdateExternalSkillInput) =>
    callCommand<ExternalSkillUpdateResult>('update_external_workflow_skill', { input }),

  releaseWorkflowSkill: (slug: string, deleteCanonical = false) =>
    callCommand<SkillHubState>('release_workflow_skill', { slug, deleteCanonical }),

  deleteWorkflowSkill: (input: DeleteWorkflowSkillInput) =>
    callCommand<SkillDeleteResult>('delete_workflow_skill', { input }),

  deleteUnmanagedSkillLocations: (input: DeleteUnmanagedSkillInput) =>
    callCommand<SkillDeleteResult>('delete_unmanaged_skill_locations', { input }),

  batchAdoptUnmanagedSkills: (input: BatchAdoptUnmanagedSkillsInput) =>
    callCommand<BatchAdoptUnmanagedSkillsResult>('batch_adopt_unmanaged_skills', { input }),

  batchUpdateExternalSkills: (input: BatchUpdateExternalSkillsInput) =>
    callCommand<BatchUpdateExternalSkillsResult>('batch_update_external_skills', { input }),

  batchDeleteWorkflowSkills: (input: BatchDeleteWorkflowSkillsInput) =>
    callCommand<BatchDeleteSkillsResult>('batch_delete_workflow_skills', { input }),

  batchDeleteUnmanagedSkills: (input: BatchDeleteUnmanagedSkillsInput) =>
    callCommand<BatchDeleteSkillsResult>('batch_delete_unmanaged_skills', { input }),

  syncAllSkillsMultiAgent: (projectIndexTargetAgents?: string[]) =>
    callCommand<SkillSyncMultiResult>('sync_all_skills_multi_agent', {
      projectIndexTargetAgents,
    }),
}
