use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

use crate::models::{CuratorEngineInfo, EngineCooldownInfo, ModelSlotTarget};
use crate::store::SevoStore;

use super::engines::{
    invoke_curator_cli, list_curator_engines, save_editor_error_log,
};
use super::{cancel_requested, StreamChunkCallback};

const ENGINE_COOLDOWNS_KEY: &str = "curator_engine_cooldowns_json";
const COOLDOWN_GC_GRACE_SECS: i64 = 24 * 3600;
const LONG_COOLDOWN_SECS: i64 = 6 * 3600;
const MAX_QUOTA_COOLDOWN_SECS: i64 = 12 * 3600;
const RATE_LIMIT_LADDER_SECS: [i64; 3] = [5 * 60, 15 * 60, 60 * 60];
const PROVIDER_ERROR_LADDER_SECS: [i64; 3] = [3 * 60, 10 * 60, 30 * 60];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotRole {
    Quality,
    Fast,
}

/// 按模型槽位解析静默死锁超时：快模型初筛 120 秒熔断，高质量模型提炼/自愈保留 600 秒。
pub(super) fn idle_timeout_for_role(role: SlotRole) -> Duration {
    match role {
        SlotRole::Fast => Duration::from_secs(super::FAST_IDLE_TIMEOUT_SECS),
        SlotRole::Quality => Duration::from_secs(super::QUALITY_IDLE_TIMEOUT_SECS),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooldownScope {
    Engine,
    EngineModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineFailureKind {
    Cancelled,
    ContextOverflow,
    AuthFailed,
    QuotaExhausted,
    Unavailable,
    RateLimited,
    SilentEmpty,
    ProviderOrNetwork,
    FormatParseError,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFailureClassification {
    pub kind: EngineFailureKind,
    pub kind_code: &'static str,
    pub summary: String,
    pub should_fallback: bool,
    pub should_cooldown: bool,
    pub scope: CooldownScope,
    pub retry_after_secs: Option<i64>,
}

impl EngineFailureClassification {
    pub fn cooldown_duration_secs(&self, consecutive_failures: u32) -> i64 {
        if !self.should_cooldown {
            return 0;
        }
        let idx = consecutive_failures.saturating_sub(1).min(2) as usize;
        match self.kind {
            EngineFailureKind::AuthFailed | EngineFailureKind::Unavailable => LONG_COOLDOWN_SECS,
            EngineFailureKind::QuotaExhausted => self
                .retry_after_secs
                .map(|s| s.clamp(1, MAX_QUOTA_COOLDOWN_SECS))
                .unwrap_or(LONG_COOLDOWN_SECS),
            EngineFailureKind::RateLimited => {
                let base = RATE_LIMIT_LADDER_SECS[idx];
                self.retry_after_secs
                    .map(|s| s.max(base).clamp(1, MAX_QUOTA_COOLDOWN_SECS))
                    .unwrap_or(base)
            }
            EngineFailureKind::SilentEmpty => RATE_LIMIT_LADDER_SECS[idx],
            EngineFailureKind::ProviderOrNetwork => PROVIDER_ERROR_LADDER_SECS[idx],
            EngineFailureKind::Cancelled
            | EngineFailureKind::ContextOverflow
            | EngineFailureKind::FormatParseError
            | EngineFailureKind::Other => 0,
        }
    }
}

fn contains_token_number(lower: &str, token: &str) -> bool {
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(token) {
        let idx = pos + rel;
        let before = lower[..idx].chars().next_back();
        let after = lower[idx + token.len()..].chars().next();
        let left_ok = !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let right_ok = !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if left_ok && right_ok {
            return true;
        }
        pos = idx + token.len();
    }
    false
}

fn has_http_status(lower: &str, code: u16) -> bool {
    let code_str = code.to_string();
    let prefixes = [
        format!("http {code_str}"),
        format!("http/{code_str}"),
        format!("http/1.1 {code_str}"),
        format!("http/2 {code_str}"),
        format!("status {code_str}"),
        format!("status: {code_str}"),
        format!("status={code_str}"),
        format!("code {code_str}"),
        format!("code: {code_str}"),
        format!("code={code_str}"),
        format!("({code_str})"),
        format!("[{code_str}]"),
        format!("{code_str} "),
    ];
    for p in prefixes {
        if let Some(idx) = lower.find(&p) {
            let after_idx = idx + p.len();
            let next_ch = lower[after_idx..].chars().next();
            if p.ends_with(' ')
                || p.ends_with(')')
                || p.ends_with(']')
                || !next_ch.is_some_and(|c| c.is_ascii_digit())
            {
                // Avoid false-matching bare "404 " inside non-HTTP contexts unless preceded by separator/start
                if p == format!("{code_str} ") {
                    let prev_ch = lower[..idx].chars().next_back();
                    if prev_ch.is_some_and(|c| c.is_ascii_alphanumeric() || c == ':' || c == '-') {
                        continue;
                    }
                    let rest = &lower[after_idx..];
                    let looks_http_reason = [
                        "unauthorized",
                        "payment",
                        "forbidden",
                        "not found",
                        "payload",
                        "request entity",
                        "too many",
                        "rate limit",
                        "internal server",
                        "bad gateway",
                        "service unavailable",
                        "gateway time",
                        "overloaded",
                        "error",
                        "status",
                    ]
                    .iter()
                    .any(|kw| rest.starts_with(kw));
                    if !looks_http_reason {
                        continue;
                    }
                }
                return true;
            }
        }
    }
    false
}

fn is_quota_signal(lower: &str, raw: &str) -> bool {
    if has_http_status(lower, 402) {
        return true;
    }
    let strong_phrases = [
        "quota_exhausted",
        "insufficient_quota",
        "exceeded your current quota",
        "usage limit",
        "usage_limit",
        "hit your limit",
        "you've hit your",
        "you have hit your",
        "credit balance",
        "insufficient balance",
        "out of credits",
        "plan limit",
        "billing",
        "account_deactivated",
    ];
    if strong_phrases.iter().any(|p| lower.contains(p)) {
        return true;
    }
    if lower.contains("weekly") && lower.contains("limit") {
        return true;
    }
    if lower.contains("quota")
        && (lower.contains("exhaust")
            || lower.contains("exceed")
            || lower.contains("limit")
            || lower.contains("reach")
            || lower.contains("deplet")
            || lower.contains("remaining"))
    {
        return true;
    }
    // Antigravity 流式配额/限流横幅（⚠ ... Resets in Xh Ym）
    if (raw.contains('⚠') || lower.contains("antigravity"))
        && (lower.contains("quota")
            || lower.contains("resets in")
            || lower.contains("limit reached")
            || lower.contains("exhausted"))
    {
        return true;
    }
    false
}

fn parse_duration_expr_secs(fragment: &str) -> Option<i64> {
    let bytes = fragment.as_bytes();
    let mut i = 0;
    let mut total: i64 = 0;
    let mut matched = false;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() || !bytes[i].is_ascii_digit() {
            break;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let num: i64 = fragment[start..i].parse().ok()?;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit = fragment[unit_start..i].to_ascii_lowercase();
        let mult = match unit.as_str() {
            "d" | "day" | "days" => 86400,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "s" | "sec" | "secs" | "second" | "seconds" | "" => 1,
            _ => break,
        };
        total = total.saturating_add(num.saturating_mul(mult));
        matched = true;
        if unit.is_empty() {
            break;
        }
    }

    if matched && total > 0 {
        Some(total)
    } else {
        None
    }
}

pub fn parse_retry_after_secs(err: &str) -> Option<i64> {
    let lower = err.to_ascii_lowercase();
    for marker in [
        "resets in ",
        "reset in ",
        "retry-after:",
        "retry-after=",
        "retry_after:",
        "retry_after=",
        "retry after ",
    ] {
        if let Some(idx) = lower.find(marker) {
            let rest = &lower[idx + marker.len()..];
            let trimmed = rest.trim_start();
            if let Some(secs) = parse_duration_expr_secs(trimmed) {
                return Some(secs.clamp(1, MAX_QUOTA_COOLDOWN_SECS));
            }
        }
    }
    None
}

/// 纯确定性故障分类器：按严格优先级把引擎调用错误归类为回退与冷却决策。
pub fn classify_engine_failure(err: &str) -> EngineFailureClassification {
    let raw = err.trim();
    let lower = raw.to_ascii_lowercase();

    // 1. 用户手动取消：严禁回退、不冷却
    if raw.contains("已手动取消")
        || lower.contains("stopreason=cancelled")
        || lower.contains("stopreason=canceled")
        || lower.contains("\"stopreason\":\"cancelled\"")
        || lower.contains("\"stopreason\":\"canceled\"")
        || lower.contains("cancelled by user")
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::Cancelled,
            kind_code: "cancelled",
            summary: "已手动取消".to_string(),
            should_fallback: false,
            should_cooldown: false,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    // 2. 上下文超限（必须排在 QuotaExhausted 之前防止 "token limit" 误判为额度耗尽）
    if lower.contains("context_length_exceeded")
        || lower.contains("context length exceeded")
        || lower.contains("prompt is too long")
        || lower.contains("maximum context length")
        || lower.contains("context_window_exceeded")
        || lower.contains("too many tokens")
        || lower.contains("token limit")
        || lower.contains("payload too large")
        || lower.contains("request entity too large")
        || has_http_status(&lower, 413)
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::ContextOverflow,
            kind_code: "context_overflow",
            summary: "上下文长度超限".to_string(),
            should_fallback: false,
            should_cooldown: false,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    let retry_after = parse_retry_after_secs(raw);
    let quota_signal = is_quota_signal(&lower, raw);

    // 3. 鉴权失败（403 若明确携带 usage limit / quota 则让位给 QuotaExhausted）
    if has_http_status(&lower, 401)
        || (has_http_status(&lower, 403) && !quota_signal)
        || contains_token_number(&lower, "-32000")
        || lower.contains("unauthorized")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("invalid_api_key")
        || lower.contains("invalid api key")
        || lower.contains("incorrect api key")
        || lower.contains("authentication failed")
        || lower.contains("auth failed")
        || lower.contains("invalid_token")
        || lower.contains("expired token")
        || (lower.contains("forbidden") && !quota_signal)
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::AuthFailed,
            kind_code: "auth_failed",
            summary: "鉴权失败".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    // 4. 额度耗尽（优先于 429 RateLimited，确保 429+quota_exhausted 触发长冷却）
    if quota_signal {
        return EngineFailureClassification {
            kind: EngineFailureKind::QuotaExhausted,
            kind_code: "quota_exhausted",
            summary: "额度已用尽".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: CooldownScope::Engine,
            retry_after_secs: retry_after,
        };
    }

    // 5. 模型或连接不可用（二进制缺失 / 未配 Key 或 Base URL / 模型 404）
    let engine_level_unavailable = raw.contains("未在本机 PATH")
        || raw.contains("未找到可执行文件")
        || raw.contains("启动本机 CLI 进程失败")
        || raw.contains("启动 ACP 进程失败")
        || raw.contains("未配置 API Base URL")
        || raw.contains("尚未指定模型")
        || lower.contains("no such file or directory")
        || lower.contains("cannot find the file")
        || lower.contains("enoent");
    let model_level_unavailable = has_http_status(&lower, 404)
        || lower.contains("model_not_found")
        || lower.contains("model not found")
        || lower.contains("does not exist or you do not have access")
        || lower.contains("unknown model")
        || lower.contains("unsupported model")
        || lower.contains("no such model");
    if engine_level_unavailable || model_level_unavailable {
        return EngineFailureClassification {
            kind: EngineFailureKind::Unavailable,
            kind_code: "unavailable",
            summary: "模型不可用".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: if engine_level_unavailable {
                CooldownScope::Engine
            } else {
                CooldownScope::EngineModel
            },
            retry_after_secs: None,
        };
    }

    // 6. 瞬时限流（429 / 529 / rate_limit / overloaded）
    if has_http_status(&lower, 429)
        || has_http_status(&lower, 529)
        || lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("ratelimit")
        || lower.contains("too many requests")
        || lower.contains("overloaded")
        || lower.contains("resource_exhausted")
        || lower.contains("concurrent request")
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::RateLimited,
            kind_code: "rate_limited",
            summary: "请求限流".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: CooldownScope::Engine,
            retry_after_secs: retry_after,
        };
    }

    // 7. 静默空响应（ACP_SILENT_EMPTY 或空内容）
    if raw.contains("ACP_SILENT_EMPTY")
        || raw.contains("未返回文本或结构化结果")
        || raw.contains("返回内容为空")
        || raw.contains("快模型返回为空")
        || lower.contains("empty response")
        || lower.contains("empty completion")
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::SilentEmpty,
            kind_code: "silent_empty",
            summary: "服务无响应".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    // 8. 服务端或网络/进程异常
    if has_http_status(&lower, 500)
        || has_http_status(&lower, 502)
        || has_http_status(&lower, 503)
        || has_http_status(&lower, 504)
        || has_http_status(&lower, 520)
        || has_http_status(&lower, 521)
        || has_http_status(&lower, 522)
        || has_http_status(&lower, 524)
        || contains_token_number(&lower, "-32603")
        || lower.contains("gateway timeout")
        || lower.contains("gateway time-out")
        || lower.contains("bad gateway")
        || lower.contains("service unavailable")
        || lower.contains("internal server error")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || contains_token_number(&lower, "eof")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("idle timeout")
        || raw.contains("超时")
        || raw.contains("静默死锁保护")
        || raw.contains("秒无响应")
        || raw.contains("无响应")
        || raw.contains("请求 OpenAI 兼容 API 失败")
        || raw.contains("请求 Anthropic API 失败")
        || raw.contains("执行失败 (exit")
        || raw.contains("异常退出")
        || raw.contains("ACP 进程")
        || raw.contains("ACP 握手")
        || raw.contains("ACP session/prompt 异常结束")
        || lower.contains("stopreason=refusal")
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::ProviderOrNetwork,
            kind_code: "provider_error",
            summary: "连接异常".to_string(),
            should_fallback: true,
            should_cooldown: true,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    // 9. 非空输出但 JSON / Schema 解析失败：不拉黑冷却
    if raw.contains("返回格式解析失败")
        || raw.contains("解析失败")
        || raw.contains("无法从总编输出中提取合法")
        || raw.contains("JSON 失败")
        || lower.contains("parse_err=")
        || raw.contains("未生成有效")
    {
        return EngineFailureClassification {
            kind: EngineFailureKind::FormatParseError,
            kind_code: "format_parse_error",
            summary: "输出格式异常".to_string(),
            should_fallback: false,
            should_cooldown: false,
            scope: CooldownScope::Engine,
            retry_after_secs: None,
        };
    }

    // 10. 其他未分类错误：默认不长冷却，允许调用链尝试下一个候选
    EngineFailureClassification {
        kind: EngineFailureKind::Other,
        kind_code: "other",
        summary: "执行异常".to_string(),
        should_fallback: true,
        should_cooldown: false,
        scope: CooldownScope::Engine,
        retry_after_secs: None,
    }
}

/// 单引擎分级冷却持久化存储（基于 SQLite `settings` 表）。
pub struct EngineCooldownStore;

impl EngineCooldownStore {
    pub fn load_entries_at(store: &SevoStore, now: i64) -> Vec<EngineCooldownInfo> {
        let raw = store
            .get_setting(ENGINE_COOLDOWNS_KEY, "[]")
            .unwrap_or_else(|_| "[]".to_string());
        let mut list: Vec<EngineCooldownInfo> =
            serde_json::from_str(&raw).unwrap_or_default();
        list.retain(|entry| {
            !entry.engine_id.trim().is_empty()
                && now.saturating_sub(entry.cooldown_until) <= COOLDOWN_GC_GRACE_SECS
        });
        list
    }

    fn save_entries(store: &SevoStore, entries: &[EngineCooldownInfo]) -> Result<(), String> {
        let encoded = serde_json::to_string(entries)
            .map_err(|e| format!("序列化引擎冷却状态失败: {e}"))?;
        store.set_setting(ENGINE_COOLDOWNS_KEY, &encoded)
    }

    pub fn list_active_at(store: &SevoStore, now: i64) -> Vec<EngineCooldownInfo> {
        let mut active: Vec<EngineCooldownInfo> = Self::load_entries_at(store, now)
            .into_iter()
            .filter(|e| e.cooldown_until > now)
            .collect();
        active.sort_by(|a, b| a.cooldown_until.cmp(&b.cooldown_until));
        active
    }

    pub fn list_active(store: &SevoStore) -> Vec<EngineCooldownInfo> {
        Self::list_active_at(store, Utc::now().timestamp())
    }

    pub fn find_matching(
        entries: &[EngineCooldownInfo],
        engine_id: &str,
        model: &str,
    ) -> Option<EngineCooldownInfo> {
        let target_engine = engine_id.trim().to_ascii_lowercase();
        let target_model = model.trim().to_ascii_lowercase();
        entries
            .iter()
            .filter(|e| {
                e.engine_id.trim().eq_ignore_ascii_case(&target_engine)
                    && (e.model.trim().is_empty()
                        || e.model.trim().eq_ignore_ascii_case(&target_model))
            })
            .max_by_key(|e| e.cooldown_until)
            .cloned()
    }

    pub fn record_failure_at(
        store: &SevoStore,
        engine_id: &str,
        model: &str,
        classification: &EngineFailureClassification,
        now: i64,
    ) -> Option<EngineCooldownInfo> {
        if !classification.should_cooldown {
            return None;
        }
        let clean_engine = engine_id.trim().to_string();
        if clean_engine.is_empty() {
            return None;
        }
        let scoped_model = match classification.scope {
            CooldownScope::Engine => String::new(),
            CooldownScope::EngineModel => model.trim().to_string(),
        };
        let mut entries = Self::load_entries_at(store, now);
        let prev_failures = entries
            .iter()
            .find(|e| {
                e.engine_id.eq_ignore_ascii_case(&clean_engine)
                    && e.model.eq_ignore_ascii_case(&scoped_model)
            })
            .map(|e| e.consecutive_failures)
            .unwrap_or(0);
        let consecutive_failures = prev_failures.saturating_add(1);
        let duration_secs = classification.cooldown_duration_secs(consecutive_failures);
        if duration_secs <= 0 {
            return None;
        }

        entries.retain(|e| {
            !(e.engine_id.eq_ignore_ascii_case(&clean_engine)
                && e.model.eq_ignore_ascii_case(&scoped_model))
        });

        let info = EngineCooldownInfo {
            engine_id: clean_engine,
            model: scoped_model,
            kind: classification.kind_code.to_string(),
            reason: classification.summary.clone(),
            consecutive_failures,
            cooldown_until: now.saturating_add(duration_secs),
            updated_at: now,
        };
        entries.push(info.clone());
        let _ = Self::save_entries(store, &entries);
        Some(info)
    }

    pub fn record_success_at(store: &SevoStore, engine_id: &str, model: &str, now: i64) {
        let clean_engine = engine_id.trim();
        let clean_model = model.trim();
        if clean_engine.is_empty() {
            return;
        }
        let mut entries = Self::load_entries_at(store, now);
        let before = entries.len();
        entries.retain(|e| {
            !(e.engine_id.eq_ignore_ascii_case(clean_engine)
                && (e.model.trim().is_empty() || e.model.trim().eq_ignore_ascii_case(clean_model)))
        });
        if entries.len() != before {
            let _ = Self::save_entries(store, &entries);
        }
    }

    pub fn clear(store: &SevoStore, engine_id: Option<&str>) -> Result<(), String> {
        let target = engine_id.map(str::trim).filter(|s| !s.is_empty());
        match target {
            Some(eid) => {
                let now = Utc::now().timestamp();
                let mut entries = Self::load_entries_at(store, now);
                let before = entries.len();
                entries.retain(|e| !e.engine_id.eq_ignore_ascii_case(eid));
                if entries.len() != before {
                    Self::save_entries(store, &entries)?;
                }
                Ok(())
            }
            None => Self::save_entries(store, &[]),
        }
    }
}

pub fn format_engine_display(engine: &CuratorEngineInfo) -> String {
    if engine.model.trim().is_empty() {
        engine.id.clone()
    } else {
        format!("{} ({})", engine.id, engine.model.trim())
    }
}

fn push_unique_candidate(
    out: &mut Vec<CuratorEngineInfo>,
    seen: &mut HashSet<(String, String)>,
    mut candidate: CuratorEngineInfo,
    slot: Option<&ModelSlotTarget>,
) {
    if let Some(s) = slot {
        if !s.model.trim().is_empty() {
            candidate.model = s.model.trim().to_string();
        }
        candidate.reasoning_effort = s.reasoning_effort.trim().to_string();
    }
    let key = (
        candidate.id.trim().to_ascii_lowercase(),
        candidate.model.trim().to_ascii_lowercase(),
    );
    if seen.insert(key) {
        out.push(candidate);
    }
}

/// 解析指定角色（主力 / 快模型）的有序候选槽位链。
/// 当传入显式 `preferred_engine`（单引擎测试或人工指定重试）时，禁用回退链，只返回该指定引擎。
pub fn resolve_slot_chain(
    store: &SevoStore,
    role: SlotRole,
    preferred_engine: Option<&str>,
) -> Result<Vec<CuratorEngineInfo>, String> {
    let settings = store.get_automation_settings().unwrap_or_default();
    let engines = list_curator_engines(store)?;

    if let Some(req_id) = preferred_engine.map(str::trim).filter(|s| !s.is_empty()) {
        let chosen = engines
            .into_iter()
            .find(|e| e.id.eq_ignore_ascii_case(req_id) && e.available)
            .ok_or_else(|| format!("指定的模型连接 `{req_id}` 不可用，请检查配置与本机状态"))?;
        return Ok(vec![chosen]);
    }

    let configured_slots: &[ModelSlotTarget] = match role {
        SlotRole::Quality => &settings.quality_slots,
        SlotRole::Fast => {
            if settings.fast_slots.is_empty() {
                &settings.quality_slots
            } else {
                &settings.fast_slots
            }
        }
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for slot in configured_slots {
        let eid = slot.engine_id.trim();
        if eid.is_empty() {
            continue;
        }
        if let Some(found) = engines
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(eid) && e.available)
            .cloned()
        {
            push_unique_candidate(&mut out, &mut seen, found, Some(slot));
        }
    }

    if out.is_empty() {
        if let Some(fallback) = engines
            .iter()
            .find(|e| e.preferred && e.available)
            .cloned()
            .or_else(|| engines.iter().find(|e| e.available).cloned())
        {
            push_unique_candidate(&mut out, &mut seen, fallback, None);
        }
    }

    if out.is_empty() {
        return Err(
            "尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API"
                .to_string(),
        );
    }

    Ok(out)
}

/// 根据冷却表重排候选执行队列：
/// - 冷却未到期的槽位跳过（0 延迟直走下一可用备用）；
/// - 冷却已到期的槽位保留原顺位优先半开探活；
/// - 若整条链全在冷却中，选剩余冷却最短的 1 个试探执行，避免全链永久死锁。
pub(super) fn order_candidates_for_dispatch(
    candidates: &[CuratorEngineInfo],
    entries: &[EngineCooldownInfo],
    now: i64,
) -> (Vec<CuratorEngineInfo>, Option<String>) {
    let mut ready = Vec::new();
    let mut cooling: Vec<(i64, CuratorEngineInfo, String)> = Vec::new();

    for cand in candidates {
        if let Some(cd) = EngineCooldownStore::find_matching(entries, &cand.id, &cand.model) {
            if now < cd.cooldown_until {
                cooling.push((cd.cooldown_until, cand.clone(), cd.reason.clone()));
                continue;
            }
        }
        ready.push(cand.clone());
    }

    if !ready.is_empty() {
        let primary_skipped = candidates.first().and_then(|first| {
            let first_ready = ready
                .first()
                .map(|r| {
                    r.id.eq_ignore_ascii_case(&first.id)
                        && r.model.eq_ignore_ascii_case(&first.model)
                })
                .unwrap_or(false);
            if first_ready {
                None
            } else {
                EngineCooldownStore::find_matching(entries, &first.id, &first.model)
                    .map(|cd| format!("{} · {}", format_engine_display(first), cd.reason))
            }
        });
        return (ready, primary_skipped);
    }

    if let Some((_, best, _)) = cooling.into_iter().min_by_key(|(until, _, _)| *until) {
        let primary_skipped = candidates.first().and_then(|first| {
            if best.id.eq_ignore_ascii_case(&first.id) && best.model.eq_ignore_ascii_case(&first.model)
            {
                None
            } else {
                EngineCooldownStore::find_matching(entries, &first.id, &first.model)
                    .map(|cd| format!("{} · {}", format_engine_display(first), cd.reason))
            }
        });
        return (vec![best], primary_skipped);
    }

    (Vec::new(), None)
}

#[derive(Debug, Clone)]
pub struct FallbackInvocationOutput {
    pub raw_stdout: String,
    pub raw_stderr: String,
    pub engine_used: CuratorEngineInfo,
    pub engine_display: String,
    pub switched_from: Option<String>,
}

pub type FallbackChunkCallback = Arc<dyn Fn(&str, &str) + Send + Sync>;

pub(super) fn invoke_with_fallback_at<F>(
    data_dir: &Path,
    store: &SevoStore,
    role: SlotRole,
    preferred_engine: Option<&str>,
    on_chunk: Option<FallbackChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
    now_fn: impl Fn() -> i64,
    mut runner: F,
) -> Result<FallbackInvocationOutput, String>
where
    F: FnMut(&CuratorEngineInfo, Option<StreamChunkCallback>) -> Result<(String, String), String>,
{
    if cancel_requested(&cancel) {
        return Err("已手动取消本次任务".to_string());
    }

    let chain = resolve_slot_chain(store, role, preferred_engine)?;
    let now = now_fn();
    let cooldowns = EngineCooldownStore::load_entries_at(store, now);
    let (attempt_list, skipped_primary_reason) =
        order_candidates_for_dispatch(&chain, &cooldowns, now);

    let mut attempt_errors: Vec<(String, String)> = Vec::new();
    let mut first_failed_switch: Option<String> = skipped_primary_reason;

    for (idx, candidate) in attempt_list.iter().enumerate() {
        if cancel_requested(&cancel) {
            return Err("已手动取消本次任务".to_string());
        }
        let display = format_engine_display(candidate);
        let chunk_cb: Option<StreamChunkCallback> = on_chunk.as_ref().map(|cb| {
            let cb = cb.clone();
            let label = display.clone();
            Arc::new(move |chunk: &str| cb(&label, chunk)) as StreamChunkCallback
        });

        match runner(candidate, chunk_cb) {
            Ok((raw_stdout, raw_stderr)) => {
                EngineCooldownStore::record_success_at(
                    store,
                    &candidate.id,
                    &candidate.model,
                    now_fn(),
                );
                let switched_from = if idx > 0 || first_failed_switch.is_some() {
                    first_failed_switch
                } else {
                    None
                };
                return Ok(FallbackInvocationOutput {
                    raw_stdout,
                    raw_stderr,
                    engine_used: candidate.clone(),
                    engine_display: display,
                    switched_from,
                });
            }
            Err(err) => {
                let classification = classify_engine_failure(&err);
                if classification.kind != EngineFailureKind::Cancelled {
                    save_editor_error_log(data_dir, &candidate.id, &err);
                }
                if classification.should_cooldown {
                    EngineCooldownStore::record_failure_at(
                        store,
                        &candidate.id,
                        &candidate.model,
                        &classification,
                        now_fn(),
                    );
                }
                let has_next = idx + 1 < attempt_list.len();
                if !classification.should_fallback || !has_next {
                    if attempt_errors.is_empty() {
                        return Err(err);
                    }
                    attempt_errors.push((display, err));
                    let summary = attempt_errors
                        .into_iter()
                        .map(|(eng, e)| format!("{eng}: {e}"))
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(format!("可用模型均调用失败：{summary}"));
                }
                if first_failed_switch.is_none() {
                    first_failed_switch = Some(format!("{display} · {}", classification.summary));
                }
                attempt_errors.push((display, err));
            }
        }
    }

    Err("尚未检测到可用的模型连接，请在「采集与接入 → 模型与引擎」中配置本机 CLI 或 HTTP API".to_string())
}

pub(super) fn invoke_with_fallback(
    data_dir: &Path,
    store: &SevoStore,
    role: SlotRole,
    preferred_engine: Option<&str>,
    workdir: &Path,
    schema_path: &Path,
    schema_compact: &str,
    prompt: &str,
    on_chunk: Option<FallbackChunkCallback>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<FallbackInvocationOutput, String> {
    let idle_timeout = idle_timeout_for_role(role);
    invoke_with_fallback_at(
        data_dir,
        store,
        role,
        preferred_engine,
        on_chunk,
        cancel.clone(),
        || Utc::now().timestamp(),
        |candidate, chunk_cb| {
            invoke_curator_cli(
                candidate,
                workdir,
                schema_path,
                schema_compact,
                prompt,
                idle_timeout,
                chunk_cb,
                cancel.clone(),
            )
        },
    )
}
