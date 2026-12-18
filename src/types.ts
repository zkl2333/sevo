export interface Overview {
  pendingCount: number
  clueCount: number
  personalNoteCount: number
  teamNoteCount: number
  lastSyncedAt: string
  sharedProjectCount: number
  dataDir: string
  mcpBinaryPath: string
  syncedSkillCount: number
  sourceCursorCount: number
  totalClueCount: number
  dismissedClueCount: number
  activeHitNoteCount: number
  totalHitCount: number
  workflowSkillCount: number
  approvedProposalCount: number
  maintenanceCount: number
  projectHitCounts: Record<string, number>
  projectNoteCounts?: Record<string, number>
}

export interface ProposalSourceClue {
  id: string
  source: string
  sourceLabel: string
  signalKind: string
  project: string
  projectPath?: string | null
  title: string
  summary: string
  anchors: string[]
  createdAt: string
}

export type NoteLifecycle = 'short_term' | 'long_term' | 'preference'

export type NoteStatus = 'active' | 'dormant'

export interface Proposal {
  id: string
  kind: '修正' | '新增' | '清理' | string
  targetType?: 'note' | 'skill' | string
  targetSkillSlug?: string
  title: string
  project: string
  targetNoteId: string
  targetFilePath: string
  sourceContext: string
  beforeText: string
  afterText: string
  triggerHint: string
  status: 'pending' | 'approved' | 'rejected' | 'undone' | string
  rejectReason: string | null
  revisionCount: number
  createdAt: string
  autoApplied?: boolean
  appliedAt?: string
  gateHoldReason?: string
  undoneAt?: string
  summaryPoints?: string[]
  originLabel?: string
  sourceClues?: ProposalSourceClue[]
  targetPinned?: boolean | null
  targetProject?: string
  splitTargetProject?: string
  splitTargetTitle?: string
  observationStatus?: '' | 'observing' | 'verified' | 'auto_rolled_back' | 'manual_undone' | 'superseded' | string
  observedSessions?: number
  rollbackReason?: string
  lifecycle?: NoteLifecycle | '' | string
}

export interface SelfCheckItem {
  key: string
  label: string
  passed: boolean
  detail: string
}

export interface SelfCheckResult {
  proposalId: string
  allPassed: boolean
  items: SelfCheckItem[]
  checkedAt: string
  warnings?: string[]
}

export interface NoteSummary {
  id: string
  scope: 'personal' | 'team' | string
  project: string
  slug: string
  title: string
  excerpt: string
  triggerHint: string
  pinned: boolean
  filePath: string
  version: number
  updatedAt: string
  hitCount: number
  exposedCount?: number
  lastHitAt: string
  lifecycle?: NoteLifecycle | string
  status?: NoteStatus | string
}

export interface NoteDetail {
  id: string
  scope: 'personal' | 'team' | string
  project: string
  slug: string
  title: string
  content: string
  triggerHint: string
  pinned: boolean
  filePath: string
  version: number
  updatedAt: string
  hitCount: number
  exposedCount?: number
  lastHitAt: string
  lifecycle?: NoteLifecycle | string
  status?: NoteStatus | string
}

export interface NoteRevision {
  id: number
  noteId: string
  version: number
  content: string
  summary: string
  createdAt: string
}

export interface TeamInboxItem {
  id: string
  noteId: string
  project: string
  slug: string
  title: string
  content: string
  summary: string
  author: string
  status: 'queued' | 'published' | string
  createdAt: string
  existingTitle?: string | null
  existingContent?: string | null
  existingVersion?: number | null
}

export type ProjectSpaceMode = 'review' | 'peer' | string
export type ProjectSpaceRole = 'maintainer' | 'member' | string

export interface ProjectSpaceView {
  project: string
  mode: ProjectSpaceMode
  localRole: ProjectSpaceRole
  sharedNoteCount: number
  queuedInboxCount: number
  memberPeerIds: string[]
  updatedAt: string
}

export interface TeamState {
  lastSyncedAt: string
  teamNoteCount: number
  spaces: ProjectSpaceView[]
  inbox: TeamInboxItem[]
}

export interface ApproveResult {
  proposal: Proposal
  updatedNote: NoteDetail
  rebasedWithModel?: boolean
}

export interface PublishResult {
  releasedCount: number
  teamState: TeamState
}

export interface ImportFileInput {
  filename: string
  content: string
}

export type ClueSource =
  | 'mcp'
  | 'tspace'
  | 'antigravity'
  | 'codex'
  | 'claude'
  | 'cursor'
  | 'zcode'
  | 'dsh'
  | 'codex_memory'
  | 'tspace_memory'
  | 'claude_memory'
  | 'gemini_memory'
  | 'opencode_memory'
  | 'zcode_memory'
  | 'cursor_and_repo_rules'
  | string
export type ClueSignalKind = '主动上报' | '用户纠正' | '踩坑排障' | '外部记忆' | '仓库规则' | string
export type ClueStatus = 'pending' | 'curated' | 'dismissed' | string

export interface Clue {
  id: string
  source: ClueSource
  canonicalThreadId: string | null
  projectPath: string | null
  project: string
  signalKind: ClueSignalKind
  title: string
  summary: string
  anchors: string[]
  snippet: string
  status: ClueStatus
  proposalId: string | null
  createdAt: string
  occurredAt?: string
  triageStatus?: '' | 'keep' | 'dismissed' | string
  triagePriority?: number
  triageReason?: string
  relatedNoteId?: string
  relatedSkillSlug?: string
}

export interface DropClueInput {
  project: string
  projectPath?: string | null
  signalKind?: ClueSignalKind | null
  title: string
  summary: string
  anchors: string[]
  snippet?: string | null
  sessionId?: string | null
}

export interface ScanSourceStat {
  source: ClueSource
  scannedFiles: number
  addedClues: number
  skippedReason: string | null
}

export interface ScanSessionsResult {
  totalAdded: number
  pendingClueCount: number
  sources: ScanSourceStat[]
  scannedAt: string
}

export type CuratorEngineProtocol =
  | 'acp'
  | 'cli_codex'
  | 'cli_claude'
  | 'cli_agy'
  | 'openai_api'
  | 'anthropic_api'

export interface CuratorModelOption {
  id: string
  label: string
  description: string
}

export interface CuratorEngineConfigInput {
  id: string
  label: string
  protocol: CuratorEngineProtocol
  command: string
  args: string[]
  env: Record<string, string>
  model: string
  baseUrl?: string
  apiKey?: string
  enabled: boolean
  note: string
}

export interface CuratorEngineInfo {
  id: string
  label: string
  protocol: CuratorEngineProtocol
  command: string
  args: string[]
  env: Record<string, string>
  model: string
  baseUrl?: string
  apiKey?: string
  availableModels: CuratorModelOption[]
  binaryPath: string
  available: boolean
  enabled: boolean
  preferred: boolean
  builtin: boolean
  customized: boolean
  note: string
}

export interface CuratorEngineTestResult {
  engineId: string
  ok: boolean
  protocol: CuratorEngineProtocol
  binaryPath: string
  agentName: string
  agentVersion: string
  currentModel: string
  availableModels: CuratorModelOption[]
  latencyMs: number
  message: string
}

export interface RunStepItem {
  action: string
  tone?: 'neutral' | 'good' | 'warn' | 'bad' | 'info' | string
  title: string
  detail?: string
  project?: string
}

export interface RunPipelineStep {
  stage: 'scan' | 'triage' | 'audit' | 'curate' | 'gate' | 'self_heal' | string
  title: string
  status: 'ok' | 'warn' | 'error' | 'skipped' | string
  durationMs?: number
  engineUsed?: string
  switchedFrom?: string
  summary?: string
  contextHints?: string[]
  items?: RunStepItem[]
}

export interface TriageResult {
  scannedCount: number
  keptCount: number
  dismissedCount: number
  engineUsed: string
  switchedFrom?: string | null
  warnings: string[]
  contextHints?: string[]
  stepItems?: RunStepItem[]
}

export interface CurateResult {
  processedCount: number
  createdProposalCount: number
  dismissedCount: number
  engineUsed: string
  switchedFrom?: string | null
  createdProposalIds: string[]
  warnings: string[]
  contextHints?: string[]
  stepItems?: RunStepItem[]
}

export type CuratePhase = 'connecting' | 'streaming' | 'parsing' | 'cancelling' | string

export interface CurateProgressEvent {
  runId: string
  phase: CuratePhase
  engine: string
  message: string
  chunk: string
  totalChars: number
}

export interface TriageProgressEvent {
  runId: string
  phase: 'preparing' | 'calling_model' | 'parsing' | 'saving' | 'done' | 'error' | string
  engine: string
  message: string
  processed: number
  total: number
  kept: number
  dismissed: number
  percent: number
}

export type AutomationMode = 'manual' | 'full_pipeline' | 'autonomous'
export type ReasoningEffort = '' | 'off' | 'low' | 'medium' | 'high' | string

export interface ModelSlotTarget {
  engineId: string
  model: string
  reasoningEffort?: ReasoningEffort
}

export interface EngineCooldownInfo {
  engineId: string
  model: string
  kind: string
  reason: string
  consecutiveFailures: number
  cooldownUntil: number
  updatedAt: number
}

export interface AutomationSettings {
  mode: AutomationMode
  scanIntervalMins: number
  autoSyncEnabled: boolean
  autoSyncIntervalMins: number
  qualitySlots: ModelSlotTarget[]
  fastSlots: ModelSlotTarget[]
  maxTriageBatchesPerRun: number
  minCluesToCurate: number
  maxCurateBatchesPerRun: number
  maxPendingProposals: number
}

export interface AutomationRunLog {
  id: string
  startedAt: string
  finishedAt: string
  trigger: 'auto' | 'manual' | 'scan_event' | string
  ok: boolean
  summary: string
  scannedAdded: number
  triagedKept: number
  triagedDismissed: number
  proposalsCreated: number
  autoAppliedCount?: number
  gateHeldCount?: number
  fastEngineUsed: string
  qualityEngineUsed: string
  error: string
  steps?: RunPipelineStep[]
}

export interface AutomationRuntimeState {
  phase: 'idle' | 'scanning' | 'triaging' | 'curating' | 'paused' | string
  running: boolean
  detail: string
  lastRunAt: string
  nextRunAt: string
  lastError: string
  untriagedClueCount: number
  readyToCurateCount: number
  pendingProposalCount: number
  recentRuns: AutomationRunLog[]
}

export interface RsiStaleAnchorItem {
  noteId: string
  project: string
  title: string
  missingAnchors: string[]
}

export interface RsiRecurringItem {
  clueId: string
  clueTitle: string
  noteId: string
  project: string
  noteTitle: string
  reason: string
  recurrenceKind?: 'recall_miss' | 'exposed_unread' | 'post_hit_recurrence' | string
  noteHitCount?: number
  notePinned?: boolean
  clueSummary?: string
  clueSignalKind?: string
  cluePriority?: number
  clueCreatedAt?: string
  clueAnchors?: string[]
  noteTriggerHint?: string
  noteExcerpt?: string
}

export interface RsiDormantNoteItem {
  noteId: string
  project: string
  title: string
  updatedAt: string
  exposedCount?: number
  lifecycle?: NoteLifecycle | string
  status?: NoteStatus | string
}

export type RsiWeakestStage =
  | 'post_hit_recurrence'
  | 'exposed_unread'
  | 'low_read_rate'
  | 'stale_anchors'
  | 'healthy'
  | string

export interface RsiFunnelMetrics {
  totalExposed: number
  totalReads: number
  recentWindowDays: number
  recentExposed: number
  recentReads: number
  postHitRecurrenceCount: number
  exposedUnreadRecurrenceCount: number
  recallMissRecurrenceCount: number
  lowReadRescueCount: number
  observationVerifiedCount: number
  observationRolledBackCount: number
  observationPendingCount: number
  pendingDormantCount?: number
  dormantNoteCount?: number
  weakestStage: RsiWeakestStage
}

export interface RsiHealthReport {
  checkedAt: string
  totalNotes: number
  totalHits: number
  globalNoteCount: number
  dismissalFeedbackCount: number
  dirtyClueCount?: number
  staleAnchors: RsiStaleAnchorItem[]
  recurringPitfalls: RsiRecurringItem[]
  dormantNotes: RsiDormantNoteItem[]
  skillIssues?: RsiSkillIssueItem[]
  funnel?: RsiFunnelMetrics
}

export interface RsiSkillIssueItem {
  slug: string
  name: string
  issueKind: 'stale_anchor' | 'post_use_correction' | 'drift' | 'overlap' | string
  reason: string
  detail: string
  missingAnchors: string[]
  relatedClueId: string
  relatedClueTitle: string
  overlapSlug: string
}

export interface SanitizeCluesResult {
  scannedCount: number
  cleanedAnchorsCount: number
  reclassifiedProjectsCount: number
}

export interface SelfHealResult {
  proposalId: string
  title: string
  project: string
  engineUsed: string
  action?:
    | 'updated'
    | 'delete_proposed'
    | 'still_valid'
    | 'created'
    | 're_routed'
    | 'split_scope'
    | 'promote_skill'
    | string
  summary?: string
}

export interface ProjectBoundPath {
  id: number
  dirPath: string
  isGit: boolean
  exists: boolean
  createdAt: string
}

export interface ProjectRuleGroup {
  project: string
  paths: ProjectBoundPath[]
  identities?: string[]
  noteCount: number
  clueCount: number
}

export interface DiscoveredRepo {
  dirPath: string
  repoName: string
  mappedProject: string | null
  remoteIdentity?: string | null
  matchedByRemote?: boolean
}

export interface ProjectOrganizeSuggestion {
  action: 'bind_repos' | 'rename_project'
  targetProject: string
  sourceProjects: string[]
  dirPaths: string[]
  reason: string
}

export interface ProjectOrganizePlan {
  engineUsed: string
  summary: string
  scannedRepoCount: number
  suggestions: ProjectOrganizeSuggestion[]
}

export interface BootstrapPinnedItem {
  noteId: string
  title: string
  triggerHint: string
  digest: string
  filePath: string
}

export interface BootstrapIndexItem {
  noteId: string
  scope: 'personal' | 'team' | string
  title: string
  triggerHint: string
  filePath: string
  pinned: boolean
  updatedAt: string
}

export interface BootstrapPack {
  resolvedProject: string
  matchedBy: string
  pinnedRules: BootstrapPinnedItem[]
  noteMap: BootstrapIndexItem[]
  allProjects: string[]
}

export interface SyncedSkillSummary {
  project: string
  skillName: string
  skillFilePath: string
  noteCount: number
  pinnedCount: number
}

export interface SkillSyncState {
  enabled: boolean
  skillsDir: string
  syncedCount: number
  lastSyncedAt: string
  items: SyncedSkillSummary[]
}

export type IngestSourceCategory = 'session' | 'memory' | string

export interface IngestSourceStatus {
  id: string
  category: IngestSourceCategory
  label: string
  description: string
  locationHint: string
  detected: boolean
  enabled: boolean
  capturedCount: number
}

export interface IngestState {
  lastScannedAt: string
  sources: IngestSourceStatus[]
}

export type PeerRole = 'personal' | 'team' | string

export interface TrustedPeerView {
  endpointId: string
  shortId: string
  deviceName: string
  role: PeerRole
  sharedProjects: string[]
  addrHints: string[]
  lanOnline: boolean
  lastSyncedAt: string
  lastSyncStatus: string
  createdAt: string
}

export interface P2pState {
  enabled: boolean
  lanOnly: boolean
  endpointId: string
  shortId: string
  deviceName: string
  running: boolean
  listenAddrs: string[]
  peers: TrustedPeerView[]
}

export interface PairingTicketInfo {
  ticket: string
  role: PeerRole
  projects: string[]
  spaceMode: ProjectSpaceMode
  inviteeRole: ProjectSpaceRole
  expiresAt: string
}

export interface SyncPeerResult {
  endpointId: string
  deviceName: string
  role: PeerRole
  ok: boolean
  message: string
  pulledNotes: number
  pushedNotes: number
  conflictProposals: number
  deliveredInboxItems: number
  syncedAt: string
}

export type UpdatePhase =
  | 'unsupported'
  | 'idle'
  | 'checking'
  | 'current'
  | 'available'
  | 'downloading'
  | 'ready'
  | 'installing'
  | 'error'

export interface UpdateStateSnapshot {
  currentVersion: string
  supported: boolean
  isDevBuild: boolean
  phase: UpdatePhase
  version: string
  date: string
  body: string
  downloadedBytes: number
  totalBytes: number | null
  autoDownload: boolean
  autoInstall: boolean
  checkedAt: number | null
  attemptedAt: number | null
  failures: number
  snoozedVersion: string
  snoozedUntil: number
  skippedVersions: string[]
  busyBlocked: boolean
  errorReason: '' | 'network' | 'location' | 'download' | 'install' | string
  errorMessage: string
  errorDetail: string
  lastBackupPath: string
}

export interface McpServerRecord {
  id: string
  transport: 'stdio' | 'http' | string
  command: string
  args: string[]
  url: string
  env: Record<string, string>
  headers: Record<string, string>
  enabled: boolean
  targetAgents: string[]
  builtinSevo: boolean
  description: string
}

export interface McpServerConfigInput {
  id: string
  transport: 'stdio' | 'http'
  command: string
  args: string[]
  url: string
  env: Record<string, string>
  headers: Record<string, string>
  enabled: boolean
  targetAgents: string[]
  description: string
}

export interface AgentIntegrationStatus {
  id: string
  label: string
  tier: number
  isCustom: boolean
  installed: boolean
  supportsHooks: boolean
  supportsMemoryTakeover: boolean
  supportsMcp: boolean
  hookInstalled: boolean
  memoryTakeoverInstalled: boolean
  supportsNativeAutoMemoryToggle: boolean
  nativeAutoMemoryDisabled: boolean
  sevoMcpConnected: boolean
  existingMcpNames: string[]
  skillsDir: string
  canonicalSkillsShared: boolean
  hookConfigPath: string
  memoryConfigPath: string
  mcpConfigPath: string
  mcpFormat: 'json' | 'toml' | 'none' | string
  notes: string
}

export interface CustomAgentInput {
  id: string
  label: string
  skillsDir: string
  mcpConfigPath: string
  memoryRulePath: string
  notes: string
}

export interface AgentHubState {
  sevoMcpBinary: string
  sevoMcpFound: boolean
  recentHookEventCount: number
  lastHookEventAt: string
  agents: AgentIntegrationStatus[]
  mcpServers: McpServerRecord[]
}

export interface ImportMcpsResult {
  importedCount: number
  mergedCount: number
  state: AgentHubState
}

export interface SyncMcpsResult {
  syncedAgents: string[]
  writtenEntries: number
  removedEntries: number
  warnings: string[]
  state: AgentHubState
}

export interface AgentSkillTargetInfo {
  id: string
  label: string
  tier: number
  isCustom: boolean
  installed: boolean
  skillsDir: string
  canonicalSkillsShared: boolean
  managedWorkflowCount: number
  projectIndexCount: number
  unmanagedCount: number
}

export interface ExternalSkillOrigin {
  isExternal: boolean
  sourceKind: string
  sourceLabel: string
  repoUrl: string
  sourceDetail: string
  canUpdate?: boolean
  updateMethod?: string
  collectionKey?: string
  collectionLabel?: string
  collectionKind?: 'well_known' | 'repo' | 'plugin' | 'cli_bin' | '' | string
}

export interface SkillTargetSyncStatus {
  agentId: string
  agentLabel: string
  skillsDir: string
  status: 'source' | 'synced' | 'drifted' | 'missing' | 'conflict' | string
}

export interface ManagedWorkflowSkill {
  slug: string
  name: string
  description: string
  canonicalPath: string
  contentHash: string
  lineCount: number
  extraFilesCount: number
  enabled: boolean
  targetAgents: string[]
  adoptedFrom: string[]
  updatedAt: string
  hasDrift: boolean
  targetStatuses: SkillTargetSyncStatus[]
  readOnly: boolean
  externalSourcePath: string
  sourceMissing: boolean
  origin: ExternalSkillOrigin
}

export interface DiscoveredSkillLocation {
  agentIds: string[]
  agentLabels: string[]
  dirPath: string
  skillFilePath: string
  contentHash: string
  lineCount: number
  extraFilesCount: number
  description: string
  updatedAt?: string
  preview?: string
  origin: ExternalSkillOrigin
  isSymlink?: boolean
}

export interface DiscoveredSkillGroup {
  slug: string
  name: string
  description: string
  hasDuplicate: boolean
  hasDrift: boolean
  locations: DiscoveredSkillLocation[]
  origin: ExternalSkillOrigin
}

export interface SkillHubState {
  canonicalDir: string
  projectIndexEnabled: boolean
  projectIndexTargetAgents: string[]
  lastSyncedAt: string
  agentTargets: AgentSkillTargetInfo[]
  workflowSkills: ManagedWorkflowSkill[]
  unmanagedSkills: DiscoveredSkillGroup[]
  projectIndexSkills: SyncedSkillSummary[]
}

export interface WorkflowSkillDetail {
  slug: string
  name: string
  description: string
  content: string
  canonicalPath: string
  extraFiles: string[]
  targetAgents: string[]
  enabled: boolean
  readOnly: boolean
  externalSourcePath: string
  sourceMissing: boolean
  origin: ExternalSkillOrigin
}

export interface SaveWorkflowSkillInput {
  slug: string
  name: string
  description: string
  content: string
  enabled: boolean
  targetAgents: string[]
}

export interface AdoptSkillInput {
  slug: string
  sourceDirPath: string
  targetAgents: string[]
  readOnly?: boolean
  repoUrl?: string
}

export interface UpdateSkillDistributionInput {
  slug: string
  enabled: boolean
  targetAgents: string[]
  readOnly?: boolean
  externalSourcePath?: string
  repoUrl?: string
}

export interface UpdateExternalSkillInput {
  slug: string
  sourceDirPath?: string
}

export interface ExternalSkillUpdateResult {
  slug: string
  updated: boolean
  updateMethod: string
  syncedTargets: number
  message: string
  state: SkillHubState
}

export interface SkillSyncMultiResult {
  syncedDirs: string[]
  workflowMirrorsWritten: number
  projectIndexSynced: number
  warnings: string[]
  state: SkillHubState
}

export interface DeleteWorkflowSkillInput {
  slug: string
  deleteTargetMirrors?: boolean
  deleteExternalSource?: boolean
}

export interface DeleteUnmanagedSkillInput {
  slug: string
  dirPaths: string[]
}

export interface SkillDeleteResult {
  slug: string
  deletedCount: number
  removedSymlinksCount: number
  deletedPaths: string[]
  backupDir: string
  message: string
  state: SkillHubState
}

export interface BatchSkillFailure {
  slug: string
  reason: string
}

export interface BatchAdoptSkillItem {
  slug: string
  sourceDirPath: string
  repoUrl?: string
}

export interface BatchAdoptUnmanagedSkillsInput {
  items: BatchAdoptSkillItem[]
  targetAgents: string[]
  managementMode: 'external_readonly' | 'sevo_managed' | string
}

export interface BatchAdoptUnmanagedSkillsResult {
  total: number
  succeededCount: number
  failedCount: number
  syncedTargets: number
  failures: BatchSkillFailure[]
  message: string
  state: SkillHubState
}

export interface BatchUpdateExternalSkillsInput {
  items: UpdateExternalSkillInput[]
}

export interface BatchUpdateExternalSkillsResult {
  total: number
  updatedCount: number
  upToDateCount: number
  failedCount: number
  syncedTargets: number
  failures: BatchSkillFailure[]
  message: string
  state: SkillHubState
}

export interface BatchDeleteWorkflowSkillsInput {
  slugs: string[]
  deleteMirrors?: boolean
  deleteExternalSource?: boolean
}

export interface DeleteUnmanagedSkillLocationsInput {
  slug: string
  dirPaths: string[]
}

export interface BatchDeleteUnmanagedSkillsInput {
  items: DeleteUnmanagedSkillLocationsInput[]
}

export interface BatchDeleteSkillsResult {
  totalSkills: number
  deletedSkills: number
  deletedPaths: string[]
  removedSymlinks: number
  skippedCount: number
  failedCount: number
  backupDir: string
  failures: BatchSkillFailure[]
  message: string
  state: SkillHubState
}
