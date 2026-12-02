export interface Overview {
  pendingCount: number
  clueCount: number
  personalNoteCount: number
  teamNoteCount: number
  habitCount: number
  lastSyncedAt: string
  hostMode: boolean
  dataDir: string
  mcpBinaryPath: string
}

export interface Proposal {
  id: string
  kind: '修正' | '新增' | '清理' | '转脚本' | string
  title: string
  project: string
  targetNoteId: string
  targetFilePath: string
  sourceContext: string
  beforeText: string
  afterText: string
  status: 'pending' | 'approved' | string
  rejectReason: string | null
  revisionCount: number
  createdAt: string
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
  simulatedIssue: boolean
  items: SelfCheckItem[]
  checkedAt: string
}

export interface Habit {
  id: number
  ruleText: string
  sourceReason: string
  createdAt: string
}

export interface NoteSummary {
  id: string
  scope: 'personal' | 'team' | string
  project: string
  slug: string
  title: string
  excerpt: string
  filePath: string
  version: number
  updatedAt: string
}

export interface NoteDetail {
  id: string
  scope: 'personal' | 'team' | string
  project: string
  slug: string
  title: string
  content: string
  filePath: string
  version: number
  updatedAt: string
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
}

export interface TeamState {
  hostMode: boolean
  lastSyncedAt: string
  teamNoteCount: number
  hostAddress: string
  inbox: TeamInboxItem[]
}

export interface ApproveResult {
  proposal: Proposal
  updatedNote: NoteDetail
}

export interface PublishResult {
  releasedCount: number
  teamState: TeamState
}

export interface ImportFileInput {
  filename: string
  content: string
}

export type ClueSource = 'mcp' | 'tspace' | 'antigravity' | 'codex' | 'cursor' | string
export type ClueSignalKind = '主动上报' | '用户纠正' | '踩坑排障' | string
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
}

export interface DropClueInput {
  project: string
  projectPath?: string | null
  signalKind?: ClueSignalKind | null
  title: string
  summary: string
  anchors: string[]
  snippet?: string | null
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

export interface CuratorEngineInfo {
  id: 'agy' | 'codex' | 'claude' | string
  label: string
  binaryPath: string
  available: boolean
  preferred: boolean
  note: string
}

export interface CurateResult {
  processedCount: number
  createdProposalCount: number
  dismissedCount: number
  engineUsed: string
  createdProposalIds: string[]
  warnings: string[]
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
  noteCount: number
  clueCount: number
}

export interface DiscoveredRepo {
  dirPath: string
  repoName: string
  mappedProject: string | null
}
