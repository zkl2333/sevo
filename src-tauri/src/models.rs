use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub pending_count: usize,
    pub clue_count: usize,
    pub personal_note_count: usize,
    pub team_note_count: usize,
    pub last_synced_at: String,
    pub shared_project_count: usize,
    pub data_dir: String,
    pub mcp_binary_path: String,
    pub synced_skill_count: usize,
    #[serde(default)]
    pub source_cursor_count: usize,
    #[serde(default)]
    pub total_clue_count: usize,
    #[serde(default)]
    pub dismissed_clue_count: usize,
    #[serde(default)]
    pub active_hit_note_count: usize,
    #[serde(default)]
    pub total_hit_count: u64,
    #[serde(default)]
    pub workflow_skill_count: usize,
    #[serde(default)]
    pub approved_proposal_count: usize,
    #[serde(default)]
    pub maintenance_count: usize,
    #[serde(default)]
    pub project_hit_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub project_note_counts: BTreeMap<String, usize>,
}

fn default_proposal_target_type() -> String {
    "note".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalSourceClue {
    pub id: String,
    pub source: String,
    pub source_label: String,
    pub signal_kind: String,
    pub project: String,
    #[serde(default)]
    pub project_path: Option<String>,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub anchors: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitNotePayload {
    pub project: String,
    pub title: String,
    #[serde(default, alias = "trigger_hint")]
    pub trigger_hint: String,
    pub content: String,
}

pub const OBSERVATION_TARGET_SESSIONS: u32 = 3;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalPreApplyMeta {
    #[serde(default)]
    pub prev_pinned: bool,
    #[serde(default)]
    pub prev_project: String,
    #[serde(default)]
    pub prev_trigger_hint: String,
    #[serde(default)]
    pub prev_title: String,
    #[serde(default)]
    pub prev_lifecycle: String,
    #[serde(default)]
    pub created_split_note_id: String,
    #[serde(default)]
    pub created_split_note_version: u32,
    #[serde(default)]
    pub merged_split_note_id: String,
    #[serde(default)]
    pub merged_split_prev_content: String,
    #[serde(default)]
    pub applied_max_usage_rowid: i64,
    #[serde(default)]
    pub applied_max_clue_rowid: i64,
    #[serde(default)]
    pub applied_content_hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationRefreshSummary {
    pub verified_count: usize,
    pub superseded_count: usize,
    pub active_observing_count: usize,
    #[serde(default)]
    pub verified_items: Vec<RunStepItem>,
}

#[derive(Debug, Clone)]
pub struct ObservationRegressionCandidate {
    pub proposal: Proposal,
    pub applied_note_version: u32,
    pub suspect_clue: Clue,
    pub contact_tier: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNoteContacts {
    #[serde(default)]
    pub pinned_ids: Vec<String>,
    #[serde(default)]
    pub read_ids: Vec<String>,
    #[serde(default)]
    pub exposed_unread_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub kind: String,
    #[serde(default = "default_proposal_target_type")]
    pub target_type: String, // "note" | "skill"
    #[serde(default)]
    pub target_skill_slug: String,
    pub title: String,
    pub project: String,
    pub target_note_id: String,
    pub target_file_path: String,
    pub source_context: String,
    pub before_text: String,
    pub after_text: String,
    pub trigger_hint: String,
    pub status: String,
    pub reject_reason: Option<String>,
    pub revision_count: u32,
    pub created_at: String,
    #[serde(default)]
    pub auto_applied: bool,
    #[serde(default)]
    pub applied_at: String,
    #[serde(default)]
    pub gate_hold_reason: String,
    #[serde(default)]
    pub undone_at: String,
    #[serde(default)]
    pub summary_points: Vec<String>,
    #[serde(default)]
    pub origin_label: String,
    #[serde(default)]
    pub source_clues: Vec<ProposalSourceClue>,
    #[serde(default)]
    pub target_pinned: Option<bool>,
    #[serde(default)]
    pub target_project: String,
    #[serde(default)]
    pub split_target_project: String,
    #[serde(default)]
    pub split_target_title: String,
    #[serde(default)]
    pub observation_status: String,
    #[serde(default)]
    pub observed_sessions: u32,
    #[serde(default)]
    pub rollback_reason: String,
    #[serde(default)]
    pub lifecycle: String,
}

fn default_note_lifecycle() -> String {
    "long_term".to_string()
}

fn default_note_status() -> String {
    "active".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckItem {
    pub key: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckResult {
    pub proposal_id: String,
    pub all_passed: bool,
    pub items: Vec<SelfCheckItem>,
    pub checked_at: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummary {
    pub id: String,
    pub scope: String,
    pub project: String,
    pub slug: String,
    pub title: String,
    pub excerpt: String,
    pub trigger_hint: String,
    pub pinned: bool,
    pub file_path: String,
    pub version: u32,
    pub updated_at: String,
    #[serde(default)]
    pub hit_count: u32,
    #[serde(default)]
    pub exposed_count: u32,
    #[serde(default)]
    pub last_hit_at: String,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDetail {
    pub id: String,
    pub scope: String,
    pub project: String,
    pub slug: String,
    pub title: String,
    pub content: String,
    pub trigger_hint: String,
    pub pinned: bool,
    pub file_path: String,
    pub version: u32,
    pub updated_at: String,
    #[serde(default)]
    pub hit_count: u32,
    #[serde(default)]
    pub exposed_count: u32,
    #[serde(default)]
    pub last_hit_at: String,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRevision {
    pub id: i64,
    pub note_id: String,
    pub version: u32,
    pub content: String,
    pub summary: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxItem {
    pub id: String,
    pub note_id: String,
    pub project: String,
    pub slug: String,
    pub title: String,
    pub content: String,
    pub summary: String,
    pub author: String,
    pub status: String,
    pub created_at: String,
    #[serde(default)]
    pub existing_title: Option<String>,
    #[serde(default)]
    pub existing_content: Option<String>,
    #[serde(default)]
    pub existing_version: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSpaceView {
    pub project: String,
    /// `"review"` (审稿发布) | `"peer"` (小团队平等互信)
    pub mode: String,
    /// `"maintainer"` (项目维护者) | `"member"` (协作者)
    pub local_role: String,
    pub shared_note_count: usize,
    pub queued_inbox_count: usize,
    pub member_peer_ids: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamState {
    pub last_synced_at: String,
    pub team_note_count: usize,
    pub spaces: Vec<ProjectSpaceView>,
    pub inbox: Vec<TeamInboxItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveResult {
    pub proposal: Proposal,
    pub updated_note: NoteDetail,
    #[serde(default)]
    pub rebased_with_model: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishResult {
    pub released_count: usize,
    pub team_state: TeamState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareChangeNote {
    pub id: String,
    pub title: String,
    pub project: String,
    pub slug: String,
    pub file_path: String,
    pub excerpt: String,
    pub content_snippet: String,
    pub version: u32,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedProposalHint {
    pub proposal_id: String,
    pub kind: String,
    pub title: String,
    pub project: String,
    pub target_note_id: String,
    pub reject_reason: String,
    pub after_text: String,
    pub revision_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareChangeResult {
    pub project: String,
    pub existing_notes: Vec<PrepareChangeNote>,
    pub rejected_proposals: Vec<RejectedProposalHint>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitChangeInput {
    pub project: String,
    pub kind: String,
    pub title: String,
    pub scene: String,
    pub note_id: Option<String>,
    pub target_slug: Option<String>,
    pub before_text: Option<String>,
    pub after_text: String,
    #[serde(default, alias = "trigger_hint")]
    pub trigger_hint: Option<String>,
    pub force_draft: Option<bool>,
    #[serde(default, alias = "source_clue_ids")]
    pub source_clue_ids: Option<Vec<String>>,
    #[serde(default, alias = "summary_points")]
    pub summary_points: Option<Vec<String>>,
    #[serde(default, alias = "target_pinned")]
    pub target_pinned: Option<bool>,
    #[serde(default, alias = "target_project")]
    pub target_project: Option<String>,
    #[serde(default, alias = "split_note")]
    pub split_note: Option<SplitNotePayload>,
    #[serde(default)]
    pub lifecycle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitChangeResult {
    pub proposal: Proposal,
    pub self_check: SelfCheckResult,
    pub forced_draft: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResubmitRejectedResult {
    pub proposal: Proposal,
    pub self_check: SelfCheckResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFileInput {
    pub filename: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clue {
    pub id: String,
    pub source: String,
    pub canonical_thread_id: Option<String>,
    pub project_path: Option<String>,
    pub project: String,
    pub signal_kind: String,
    pub title: String,
    pub summary: String,
    pub anchors: Vec<String>,
    pub snippet: String,
    pub status: String,
    pub proposal_id: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub occurred_at: String,
    #[serde(default)]
    pub triage_status: String,
    #[serde(default)]
    pub triage_priority: u8,
    #[serde(default)]
    pub triage_reason: String,
    #[serde(default)]
    pub related_note_id: String,
    #[serde(default)]
    pub related_skill_slug: String,
}

impl Clue {
    pub fn effective_occurred_at(&self) -> &str {
        let occ = self.occurred_at.trim();
        if !occ.is_empty() {
            occ
        } else {
            self.created_at.trim()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DropClueInput {
    pub project: String,
    #[serde(default, alias = "project_path")]
    pub project_path: Option<String>,
    #[serde(default, alias = "signal_kind")]
    pub signal_kind: Option<String>,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub anchors: Vec<String>,
    #[serde(default)]
    pub snippet: Option<String>,
    #[serde(default, alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceCursor {
    pub source: String,
    pub locator: String,
    pub mtime_ms: i64,
    pub byte_offset: i64,
    pub last_seq: i64,
    pub extra_json: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSourceStat {
    pub source: String,
    pub scanned_files: usize,
    pub added_clues: usize,
    pub skipped_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSessionsResult {
    pub total_added: usize,
    pub pending_clue_count: usize,
    pub sources: Vec<ScanSourceStat>,
    pub scanned_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratorModelOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratorEngineConfigInput {
    pub id: String,
    pub label: String,
    /// Protocol driver: `"acp"` | `"cli_codex"` | `"cli_claude"` | `"cli_agy"` | `"openai_api"`
    pub protocol: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub model: String,
    /// OpenAI 兼容 HTTP API 地址（仅 `protocol == "openai_api"` 使用，如 https://api.deepseek.com/v1 或 http://127.0.0.1:11434/v1）
    #[serde(default)]
    pub base_url: String,
    /// OpenAI 兼容 HTTP API Key（本地 Ollama 可留空）
    #[serde(default)]
    pub api_key: String,
    pub enabled: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratorEngineInfo {
    pub id: String,
    pub label: String,
    pub protocol: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub available_models: Vec<CuratorModelOption>,
    pub binary_path: String,
    pub available: bool,
    pub enabled: bool,
    pub preferred: bool,
    pub builtin: bool,
    pub customized: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratorEngineTestResult {
    pub engine_id: String,
    pub ok: bool,
    pub protocol: String,
    pub binary_path: String,
    pub agent_name: String,
    pub agent_version: String,
    pub current_model: String,
    pub available_models: Vec<CuratorModelOption>,
    pub latency_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriageResult {
    pub scanned_count: usize,
    pub kept_count: usize,
    pub dismissed_count: usize,
    pub engine_used: String,
    #[serde(default)]
    pub switched_from: Option<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub context_hints: Vec<String>,
    #[serde(default)]
    pub step_items: Vec<RunStepItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurateResult {
    pub processed_count: usize,
    pub created_proposal_count: usize,
    pub dismissed_count: usize,
    pub engine_used: String,
    #[serde(default)]
    pub switched_from: Option<String>,
    pub created_proposal_ids: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub context_hints: Vec<String>,
    #[serde(default)]
    pub step_items: Vec<RunStepItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBoundPath {
    pub id: i64,
    pub dir_path: String,
    pub is_git: bool,
    pub exists: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRuleGroup {
    pub project: String,
    pub paths: Vec<ProjectBoundPath>,
    #[serde(default)]
    pub identities: Vec<String>,
    pub note_count: usize,
    pub clue_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredRepo {
    pub dir_path: String,
    pub repo_name: String,
    pub mapped_project: Option<String>,
    #[serde(default)]
    pub remote_identity: Option<String>,
    #[serde(default)]
    pub matched_by_remote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProjectIdentity {
    pub repo_identity: String,
    pub project: String,
    #[serde(default)]
    pub manual: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMappingRecord {
    pub id: i64,
    pub project: String,
    pub dir_path: String,
    pub is_git: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapPinnedItem {
    pub note_id: String,
    pub title: String,
    pub trigger_hint: String,
    pub digest: String,
    pub file_path: String,
    #[serde(default)]
    pub from_global: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapIndexItem {
    pub note_id: String,
    pub scope: String,
    pub title: String,
    pub trigger_hint: String,
    pub file_path: String,
    pub pinned: bool,
    pub updated_at: String,
    #[serde(default)]
    pub from_global: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapPack {
    pub resolved_project: String,
    pub matched_by: String,
    pub pinned_rules: Vec<BootstrapPinnedItem>,
    pub note_map: Vec<BootstrapIndexItem>,
    pub all_projects: Vec<String>,
    #[serde(default)]
    pub detected_tech_tags: Vec<String>,
    #[serde(default)]
    pub global_injected_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncedSkillSummary {
    pub project: String,
    pub skill_name: String,
    pub skill_file_path: String,
    pub note_count: usize,
    pub pinned_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSyncState {
    pub enabled: bool,
    pub skills_dir: String,
    pub synced_count: usize,
    pub last_synced_at: String,
    pub items: Vec<SyncedSkillSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestSourceStatus {
    pub id: String,
    pub category: String,
    pub label: String,
    pub description: String,
    pub location_hint: String,
    pub detected: bool,
    pub enabled: bool,
    pub captured_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestState {
    pub last_scanned_at: String,
    pub sources: Vec<IngestSourceStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedPeer {
    pub endpoint_id: String,
    pub device_name: String,
    pub role: String,
    #[serde(default)]
    pub shared_projects: Vec<String>,
    pub addr_hints: Vec<String>,
    pub last_synced_at: String,
    pub last_sync_status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedPeerView {
    pub endpoint_id: String,
    pub short_id: String,
    pub device_name: String,
    pub role: String,
    pub shared_projects: Vec<String>,
    pub addr_hints: Vec<String>,
    pub lan_online: bool,
    pub last_synced_at: String,
    pub last_sync_status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct P2pState {
    pub enabled: bool,
    pub lan_only: bool,
    pub endpoint_id: String,
    pub short_id: String,
    pub device_name: String,
    pub running: bool,
    pub listen_addrs: Vec<String>,
    pub peers: Vec<TrustedPeerView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicketInfo {
    pub ticket: String,
    pub role: String,
    pub projects: Vec<String>,
    pub space_mode: String,
    pub invitee_role: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPeerResult {
    pub endpoint_id: String,
    pub device_name: String,
    pub role: String,
    pub ok: bool,
    pub message: String,
    pub pulled_notes: usize,
    pub pushed_notes: usize,
    pub conflict_proposals: usize,
    pub delivered_inbox_items: usize,
    pub synced_at: String,
}

#[derive(Debug, Clone)]
pub struct P2pStoredConfig {
    pub secret_key_hex: String,
    pub device_name: String,
    pub enabled: bool,
    pub lan_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSyncNote {
    pub project: String,
    pub slug: String,
    pub title: String,
    pub content: String,
    pub content_hash: String,
    pub trigger_hint: String,
    pub pinned: bool,
    pub version: u32,
    pub updated_at: String,
    pub revision_hashes: Vec<String>,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSyncTombstone {
    pub project: String,
    pub slug: String,
    pub deleted_at: String,
    #[serde(default)]
    pub content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSyncSnapshot {
    pub device_name: String,
    pub notes: Vec<PersonalSyncNote>,
    #[serde(default)]
    pub project_identities: Vec<SyncProjectIdentity>,
    #[serde(default)]
    pub deleted_notes: Vec<PersonalSyncTombstone>,
}

#[derive(Debug, Clone, Default)]
pub struct PersonalSyncApplyReport {
    pub added_notes: usize,
    pub updated_notes: usize,
    pub deleted_notes: usize,
    pub conflict_proposals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSyncNote {
    pub project: String,
    pub slug: String,
    pub title: String,
    pub content: String,
    pub content_hash: String,
    pub trigger_hint: String,
    pub version: u32,
    pub updated_at: String,
    #[serde(default)]
    pub revision_hashes: Vec<String>,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct TeamSyncApplyReport {
    pub added_notes: usize,
    pub updated_notes: usize,
    pub conflict_proposals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOrganizeSuggestion {
    /// "bind_repos" | "rename_project"
    pub action: String,
    pub target_project: String,
    #[serde(default)]
    pub source_projects: Vec<String>,
    #[serde(default)]
    pub dir_paths: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOrganizePlan {
    pub engine_used: String,
    pub summary: String,
    pub scanned_repo_count: usize,
    pub suggestions: Vec<ProjectOrganizeSuggestion>,
}

fn default_automation_mode() -> String {
    "autonomous".to_string()
}

fn default_scan_interval_mins() -> u32 {
    15
}

fn default_sync_interval_mins() -> u32 {
    10
}

fn default_true() -> bool {
    true
}

fn default_max_triage_batches_per_run() -> u32 {
    4
}

fn default_min_clues_to_curate() -> u32 {
    3
}

fn default_max_curate_batches_per_run() -> u32 {
    2
}

fn default_max_pending_proposals() -> u32 {
    10
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelSlotTarget {
    #[serde(default)]
    pub engine_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EngineCooldownInfo {
    pub engine_id: String,
    #[serde(default)]
    pub model: String,
    pub kind: String,
    pub reason: String,
    pub consecutive_failures: u32,
    pub cooldown_until: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationSettings {
    /// 流水线运行模式：`"manual"` | `"full_pipeline"` | `"autonomous"`
    #[serde(default = "default_automation_mode")]
    pub mode: String,
    /// 后台巡检/采集周期（分钟）
    #[serde(default = "default_scan_interval_mins")]
    pub scan_interval_mins: u32,
    /// 后台定时同步可信设备
    #[serde(default = "default_true")]
    pub auto_sync_enabled: bool,
    #[serde(default = "default_sync_interval_mins")]
    pub auto_sync_interval_mins: u32,
    /// 高质量模型（主力总编）有序槽位链：第 0 项为主力，最多 3 项；空表示自动选首个可用连接
    #[serde(default)]
    pub quality_slots: Vec<ModelSlotTarget>,
    /// 快模型（批量初筛）有序槽位链：最多 3 项；为空表示跟随主力模型链
    #[serde(default)]
    pub fast_slots: Vec<ModelSlotTarget>,
    /// 单轮清仓最多连续执行的快模型初筛批次数（每批最多 25 条）
    #[serde(default = "default_max_triage_batches_per_run")]
    pub max_triage_batches_per_run: u32,
    /// 触发高质量提炼所需的最小「已初筛保留」线索数
    #[serde(default = "default_min_clues_to_curate")]
    pub min_clues_to_curate: u32,
    /// 单轮清仓最多连续执行的高质量提炼批次数（每批最多 8 条）
    #[serde(default = "default_max_curate_batches_per_run")]
    pub max_curate_batches_per_run: u32,
    /// 待确认提案达到此上限时自动暂停提炼，保留人工确认门禁不打扰
    #[serde(default = "default_max_pending_proposals")]
    pub max_pending_proposals: u32,
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self {
            mode: default_automation_mode(),
            scan_interval_mins: default_scan_interval_mins(),
            auto_sync_enabled: true,
            auto_sync_interval_mins: default_sync_interval_mins(),
            quality_slots: Vec::new(),
            fast_slots: Vec::new(),
            max_triage_batches_per_run: default_max_triage_batches_per_run(),
            min_clues_to_curate: default_min_clues_to_curate(),
            max_curate_batches_per_run: default_max_curate_batches_per_run(),
            max_pending_proposals: default_max_pending_proposals(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunStepItem {
    /// 动作标签，如 "新采" | "保留" | "归档" | "新建笔记" | "合并更新" | "精简压缩" | "升级 Skill" | "生效" | "挂起" | "重排" | "通过" | "自动回退" | "待修订" | "跳过"
    pub action: String,
    /// 视觉语义："neutral" | "good" | "warn" | "bad" | "info"
    #[serde(default)]
    pub tone: String,
    /// 主标题（线索/笔记/Skill/来源名，写入前按字符安全截断 <= 80 字符）
    pub title: String,
    /// 简短补充说明（归档原因、合并目标、拦截原因、扫描统计等，写入前按字符安全截断 <= 160 字符）
    #[serde(default)]
    pub detail: String,
    /// 所属项目名（可选，<= 40 字符）
    #[serde(default)]
    pub project: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunPipelineStep {
    /// 阶段标识："scan" | "triage" | "audit" | "curate" | "gate" | "self_heal"
    pub stage: String,
    /// 中文阶段名："旁路采集" | "快模型初筛" | "近期变更复核" | "主力模型提炼与合并" | "门禁校验与生效" | "知识库健康核查"
    pub title: String,
    /// "ok" | "warn" | "error" | "skipped"
    pub status: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub engine_used: String,
    #[serde(default)]
    pub switched_from: String,
    #[serde(default)]
    pub summary: String,
    /// 精简上下文摘要标签（<= 6 条，每条 <= 100 字符）
    #[serde(default)]
    pub context_hints: Vec<String>,
    /// 本阶段结构化动作明细（单阶段最多保留 20 条，超出时在第 21 条追加汇总项）
    #[serde(default)]
    pub items: Vec<RunStepItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunLog {
    pub id: String,
    pub started_at: String,
    pub finished_at: String,
    /// "auto" | "manual" | "scan_event"
    pub trigger: String,
    pub ok: bool,
    pub summary: String,
    pub scanned_added: usize,
    pub triaged_kept: usize,
    pub triaged_dismissed: usize,
    pub proposals_created: usize,
    #[serde(default)]
    pub auto_applied_count: usize,
    #[serde(default)]
    pub gate_held_count: usize,
    pub fast_engine_used: String,
    pub quality_engine_used: String,
    pub error: String,
    #[serde(default)]
    pub steps: Vec<RunPipelineStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRuntimeState {
    /// "idle" | "scanning" | "triaging" | "curating" | "paused"
    pub phase: String,
    pub running: bool,
    pub detail: String,
    pub last_run_at: String,
    pub next_run_at: String,
    pub last_error: String,
    pub untriaged_clue_count: usize,
    pub ready_to_curate_count: usize,
    pub pending_proposal_count: usize,
    pub recent_runs: Vec<AutomationRunLog>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsiStaleAnchorItem {
    pub note_id: String,
    pub project: String,
    pub title: String,
    pub missing_anchors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsiRecurringItem {
    pub clue_id: String,
    pub clue_title: String,
    pub note_id: String,
    pub project: String,
    pub note_title: String,
    pub reason: String,
    #[serde(default)]
    pub recurrence_kind: String,
    #[serde(default)]
    pub note_hit_count: u32,
    #[serde(default)]
    pub note_pinned: bool,
    #[serde(default)]
    pub clue_summary: String,
    #[serde(default)]
    pub clue_signal_kind: String,
    #[serde(default)]
    pub clue_priority: u8,
    #[serde(default)]
    pub clue_created_at: String,
    #[serde(default)]
    pub clue_anchors: Vec<String>,
    #[serde(default)]
    pub note_trigger_hint: String,
    #[serde(default)]
    pub note_excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsiDormantNoteItem {
    pub note_id: String,
    pub project: String,
    pub title: String,
    pub updated_at: String,
    #[serde(default)]
    pub exposed_count: u32,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsiSkillIssueItem {
    pub slug: String,
    pub name: String,
    /// stale_anchor | post_use_correction | drift | overlap
    pub issue_kind: String,
    pub reason: String,
    pub detail: String,
    #[serde(default)]
    pub missing_anchors: Vec<String>,
    #[serde(default)]
    pub related_clue_id: String,
    #[serde(default)]
    pub related_clue_title: String,
    #[serde(default)]
    pub overlap_slug: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RsiFunnelMetrics {
    pub total_exposed: u32,
    pub total_reads: u32,
    pub recent_window_days: u32,
    pub recent_exposed: u32,
    pub recent_reads: u32,
    pub post_hit_recurrence_count: u32,
    pub exposed_unread_recurrence_count: u32,
    pub recall_miss_recurrence_count: u32,
    pub low_read_rescue_count: u32,
    pub observation_verified_count: u32,
    pub observation_rolled_back_count: u32,
    pub observation_pending_count: u32,
    #[serde(default)]
    pub pending_dormant_count: u32,
    #[serde(default)]
    pub dormant_note_count: u32,
    pub weakest_stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RsiHealthReport {
    pub checked_at: String,
    pub total_notes: usize,
    pub total_hits: u64,
    pub global_note_count: usize,
    pub dismissal_feedback_count: usize,
    #[serde(default)]
    pub dirty_clue_count: usize,
    pub stale_anchors: Vec<RsiStaleAnchorItem>,
    pub recurring_pitfalls: Vec<RsiRecurringItem>,
    pub dormant_notes: Vec<RsiDormantNoteItem>,
    #[serde(default)]
    pub skill_issues: Vec<RsiSkillIssueItem>,
    #[serde(default)]
    pub funnel: RsiFunnelMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizeCluesResult {
    pub scanned_count: usize,
    pub cleaned_anchors_count: usize,
    pub reclassified_projects_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfHealResult {
    pub proposal_id: String,
    pub title: String,
    pub project: String,
    pub engine_used: String,
    #[serde(default)]
    pub switched_from: Option<String>,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DismissalFeedbackItem {
    pub id: i64,
    pub project: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurateProgressEvent {
    pub run_id: String,
    pub phase: String,
    pub engine: String,
    pub message: String,
    #[serde(default)]
    pub chunk: String,
    #[serde(default)]
    pub total_chars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriageProgressEvent {
    pub run_id: String,
    /// preparing | calling_model | parsing | saving | done | error
    pub phase: String,
    pub engine: String,
    pub message: String,
    pub processed: usize,
    pub total: usize,
    pub kept: usize,
    pub dismissed: usize,
    /// 0..=100 百分比
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallMemoryItem {
    pub id: String,
    /// "note"
    pub kind: String,
    pub title: String,
    pub project: String,
    pub scope: String,
    pub trigger_hint: String,
    pub digest: String,
    pub score: f64,
    pub pinned: bool,
    pub updated_at: String,
    #[serde(default = "default_note_lifecycle")]
    pub lifecycle: String,
    #[serde(default = "default_note_status")]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallResult {
    pub query: String,
    pub resolved_project: String,
    pub items: Vec<RecallMemoryItem>,
}
