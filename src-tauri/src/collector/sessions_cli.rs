use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use crate::models::{
    ProjectMappingRecord, ScanSourceStat,
    SourceCursor,
};
use crate::store::SevoStore;
use super::*;
use super::signal_extract::{extract_signals_from_turns, file_mtime_and_size, has_nonzero_exit_code, is_session_still_active, persist_signals, TurnEvent};

// ==================== 3. Codex Collector ====================

fn collect_codex_rollout_files(dir: &Path, out: &mut Vec<(i64, i64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_codex_rollout_files(&p, out);
        } else if p.is_file() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with("rollout-") && name.ends_with(".jsonl") {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&p) {
                    out.push((mtime_ms, size, p));
                }
            }
        }
    }
}

fn extract_codex_message_text(payload: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(arr) = payload.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                if !t.trim().is_empty() {
                    parts.push(t);
                }
            }
        }
    } else if let Some(s) = payload.get("text").and_then(|v| v.as_str()) {
        parts.push(s);
    }
    parts.join("\n")
}

fn extract_codex_tool_output(payload: &Value) -> String {
    if let Some(s) = payload.get("output").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    if let Some(arr) = payload.get("output").and_then(|v| v.as_array()) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                parts.push(t);
            }
        }
        return parts.join("\n");
    }
    String::new()
}

pub(super) fn scan_codex(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "codex".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Codex 本地目录".to_string());
        return stat;
    };

    let sessions_dir = root.join("sessions");
    if !sessions_dir.is_dir() {
        stat.skipped_reason = Some("未找到 Codex sessions 目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("codex").unwrap_or(0) == 0;
    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;

    let mut candidates = Vec::new();
    collect_codex_rollout_files(&sessions_dir, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, rollout_path) in candidates {
        let locator = rollout_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("codex", &locator).ok().flatten();
        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let was_cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let should_backfill_cold = allow_zero_backfill && was_cold_skipped && mtime_ms >= cutoff_ms;

        if let Some(ref cur) = prev_cursor {
            if !should_backfill_cold && mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "codex".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut start_offset = if should_backfill_cold {
            0
        } else {
            prev_cursor
                .as_ref()
                .map(|c| c.byte_offset.max(0) as u64)
                .unwrap_or(0)
        };
        if (size as u64) < start_offset {
            start_offset = 0;
            is_internal = false;
        }

        let Ok(mut file) = File::open(&rollout_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut last_ordinal = prev_cursor.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let mut turns = Vec::new();
        let mut line_buf = String::new();
        let mut user_msgs_seen = 0usize;

        loop {
            line_buf.clear();
            let n = match reader.read_line(&mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let trimmed = line_buf.trim();
            if trimmed.is_empty() {
                cur_offset += n as u64;
                continue;
            }
            // Fast pre-skip of huge noisy records before JSON parsing
            if trimmed.contains("\"type\":\"world_state\"")
                || trimmed.contains("\"type\": \"world_state\"")
                || trimmed.contains("\"type\":\"token_usage_record\"")
                || trimmed.contains("\"type\": \"token_usage_record\"")
            {
                cur_offset += n as u64;
                continue;
            }

            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                break;
            };
            cur_offset += n as u64;

            if let Some(ord) = val.get("ordinal").and_then(|v| v.as_i64()) {
                if ord > last_ordinal {
                    last_ordinal = ord;
                }
            }

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(payload) = val.get("payload") else {
                continue;
            };

            match rec_type {
                "world_state" | "token_usage_record" => continue,
                "session_meta" => {
                    if let Some(sid) = payload
                        .get("session_id")
                        .or_else(|| payload.get("id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_session_id = Some(sid.to_string());
                    }
                    if let Some(cwd) = payload
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_cwd = Some(cwd.to_string());
                    }
                }
                "turn_context" => {
                    if let Some(cwd) = payload
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        cached_cwd = Some(cwd.to_string());
                    }
                }
                "response_item" => {
                    if is_internal {
                        continue;
                    }
                    let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match ptype {
                        "additional_tools" | "reasoning" => continue,
                        "message" => {
                            let role = payload.get("role").and_then(|v| v.as_str()).unwrap_or("");
                            if role == "user" {
                                let text = extract_codex_message_text(payload);
                                user_msgs_seen += 1;
                                if user_msgs_seen <= 3 && is_internal_run_text(&text) {
                                    is_internal = true;
                                    turns.clear();
                                    continue;
                                }
                                if !text.trim().is_empty() {
                                    turns.push(TurnEvent::User { text });
                                }
                            } else if role == "assistant" {
                                let text = extract_codex_message_text(payload);
                                if !text.trim().is_empty() {
                                    turns.push(TurnEvent::Assistant { text });
                                }
                            }
                        }
                        "function_call_output" | "custom_tool_call_output" => {
                            let output = extract_codex_tool_output(payload);
                            if has_nonzero_exit_code(&output) {
                                turns.push(TurnEvent::ToolError {
                                    tool: "codex_cmd".to_string(),
                                    detail: output,
                                });
                            } else {
                                turns.push(TurnEvent::ToolOk);
                            }
                        }
                        _ => {}
                    }
                }
                "event_msg" => {
                    if is_internal {
                        continue;
                    }
                    let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ptype == "task_complete" {
                        if let Some(msg) = payload
                            .get("last_agent_message")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                        {
                            let dup_last = matches!(
                                turns.last(),
                                Some(TurnEvent::Assistant { text }) if text.trim() == msg.trim()
                            );
                            if !dup_last {
                                turns.push(TurnEvent::Assistant {
                                    text: msg.to_string(),
                                });
                            }
                        }
                    } else if ptype == "turn_aborted" {
                        let reason = payload
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .unwrap_or("turn_aborted");
                        turns.push(TurnEvent::ToolError {
                            tool: "codex_turn".to_string(),
                            detail: reason.to_string(),
                        });
                    }
                }
                _ => {}
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "codex",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "codex".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: last_ordinal,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

fn collect_claude_session_files(dir: &Path, out: &mut Vec<(i64, i64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name != "memory" && !name.starts_with('.') {
                collect_claude_session_files(&p, out);
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            if let Ok(meta) = fs::metadata(&p) {
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                out.push((mtime_ms, meta.len() as i64, p));
            }
        }
    }
}

fn extract_claude_message_content(msg: &Value) -> (String, Vec<String>, bool) {
    let mut texts = Vec::new();
    let mut tool_errors = Vec::new();
    let mut saw_tool_ok = false;

    if let Some(content) = msg.get("content") {
        if let Some(s) = content.as_str() {
            if !s.trim().is_empty() {
                texts.push(s.trim().to_string());
            }
        } else if let Some(arr) = content.as_array() {
            for part in arr {
                let ptype = part.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ptype {
                    "text" => {
                        if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                texts.push(t.trim().to_string());
                            }
                        }
                    }
                    "tool_result" => {
                        let is_err = part
                            .get("is_error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let raw = part
                            .get("content")
                            .and_then(|c| {
                                c.as_str().map(str::to_string).or_else(|| {
                                    c.as_array().map(|a| {
                                        a.iter()
                                            .filter_map(|x| x.get("text").and_then(|t| t.as_str()))
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                    })
                                })
                            })
                            .unwrap_or_default();
                        if is_err || has_nonzero_exit_code(&raw) {
                            tool_errors.push(raw);
                        } else {
                            saw_tool_ok = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    (texts.join("\n"), tool_errors, saw_tool_ok)
}

pub(super) fn scan_claude(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "claude".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Claude Code 本地目录".to_string());
        return stat;
    };

    let projects_dir = root.join("projects");
    if !projects_dir.is_dir() {
        stat.skipped_reason = Some("未找到 Claude Code projects 会话目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("claude").unwrap_or(0) == 0;
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates = Vec::new();
    collect_claude_session_files(&projects_dir, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, session_path) in candidates {
        let locator = session_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("claude", &locator).ok().flatten();

        if let Some(ref cur) = prev_cursor {
            if mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "claude".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut start_offset = prev_cursor
            .as_ref()
            .map(|c| c.byte_offset.max(0) as u64)
            .unwrap_or(0);
        if (size as u64) < start_offset {
            start_offset = 0;
            is_internal = false;
        }

        let Ok(mut file) = File::open(&session_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut turns = Vec::new();
        let mut line_buf = String::new();
        let mut user_msgs_seen = 0usize;

        loop {
            line_buf.clear();
            let n = match reader.read_line(&mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let trimmed = line_buf.trim();
            if trimmed.is_empty() {
                cur_offset += n as u64;
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                break;
            };
            cur_offset += n as u64;

            if let Some(cwd) = val
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                cached_cwd = Some(cwd.to_string());
            }
            if let Some(sid) = val
                .get("sessionId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                cached_session_id = Some(sid.to_string());
            }

            if is_internal {
                continue;
            }

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(msg) = val.get("message") else {
                continue;
            };
            if rec_type == "user" {
                let (text, tool_errors, saw_tool_ok) = extract_claude_message_content(msg);
                for err_detail in tool_errors {
                    turns.push(TurnEvent::ToolError {
                        tool: "claude_tool".to_string(),
                        detail: err_detail,
                    });
                }
                if saw_tool_ok {
                    turns.push(TurnEvent::ToolOk);
                }
                if !text.trim().is_empty() {
                    user_msgs_seen += 1;
                    if user_msgs_seen <= 3 && is_internal_run_text(&text) {
                        is_internal = true;
                        turns.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text });
                }
            } else if rec_type == "assistant" {
                let (text, _, _) = extract_claude_message_content(msg);
                if !text.trim().is_empty() {
                    turns.push(TurnEvent::Assistant { text });
                }
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "claude",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "claude".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: 0,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}


// ==================== 4.6 DeepSeek Harness (dsh) Collector ====================

fn collect_dsh_session_files(dir: &Path, depth: usize, out: &mut Vec<(i64, i64, PathBuf)>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_dsh_session_files(&p, depth + 1, out);
        } else if p.is_file() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let is_dsh_session = name.starts_with("session.")
                && (name.ends_with(".jsonl.zstd") || name.ends_with(".jsonl"));
            if is_dsh_session {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&p) {
                    out.push((mtime_ms, size, p));
                }
            }
        }
    }
}

pub(super) fn decode_multiframe_zstd(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let is_zstd_magic = bytes.len() >= 4
        && (bytes[0..4] == [0x28, 0xB5, 0x2F, 0xFD]
            || ((bytes[0] & 0xF0) == 0x50 && bytes[1..4] == [0x2A, 0x4D, 0x18]));
    if !is_zstd_magic {
        return Ok(String::from_utf8_lossy(bytes).to_string());
    }

    let mut input = bytes;
    let mut frame_dec = ruzstd::FrameDecoder::new();
    let mut out = Vec::with_capacity(bytes.len().saturating_mul(3).min(8 * 1024 * 1024));
    let mut frame_count = 0usize;

    while !input.is_empty() {
        match ruzstd::StreamingDecoder::new_with_decoder(&mut input, &mut frame_dec) {
            Ok(mut dec) => {
                if let Err(err) = std::io::Read::read_to_end(&mut dec, &mut out) {
                    if frame_count > 0 {
                        // Tolerate partially flushed trailing frame in an active session
                        break;
                    }
                    return Err(format!("Zstd 帧解压失败: {err}"));
                }
                frame_count += 1;
            }
            Err(ruzstd::frame_decoder::FrameDecoderError::ReadFrameHeaderError(
                ruzstd::frame::ReadFrameHeaderError::SkipFrame { length, .. },
            )) => {
                let skip = length as usize;
                if input.len() < skip {
                    break;
                }
                input = &input[skip..];
            }
            Err(err) => {
                if frame_count > 0 {
                    break;
                }
                return Err(format!("Zstd 帧头解析失败: {err}"));
            }
        }
    }

    Ok(String::from_utf8_lossy(&out).to_string())
}

fn extract_dsh_text_blocks(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.trim().to_string();
    }
    let Some(arr) = val.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        if item_type == "text" {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed);
                }
            }
        }
    }
    parts.join("\n")
}

pub(super) fn scan_dsh(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "dsh".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 DeepSeek Harness 本地目录".to_string());
        return stat;
    };

    let sessions_dir = root.join("sessions");
    if !sessions_dir.is_dir() {
        stat.skipped_reason = Some("未找到 DeepSeek Harness sessions 目录".to_string());
        return stat;
    }

    let is_cold_start = store.count_source_cursors("dsh").unwrap_or(0) == 0;
    let window_ms = if allow_zero_backfill {
        SINGLE_SOURCE_BACKFILL_WINDOW_MS
    } else {
        COLD_START_WINDOW_MS
    };
    let cutoff_ms = now_ms - window_ms;

    let mut candidates = Vec::new();
    collect_dsh_session_files(&sessions_dir, 0, &mut candidates);
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (mtime_ms, size, session_path) in candidates {
        let locator = session_path.to_string_lossy().to_string();
        let prev_cursor = store.get_source_cursor("dsh", &locator).ok().flatten();
        let prev_extra: Value = prev_cursor
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let was_cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let should_backfill_cold = allow_zero_backfill && was_cold_skipped && mtime_ms >= cutoff_ms;

        if let Some(ref cur) = prev_cursor {
            if !should_backfill_cold && mtime_ms <= cur.mtime_ms && size == cur.byte_offset {
                continue;
            }
        }

        if is_cold_start && mtime_ms < cutoff_ms {
            let _ = store.upsert_source_cursor(&SourceCursor {
                source: "dsh".to_string(),
                locator,
                mtime_ms,
                byte_offset: size,
                last_seq: 0,
                extra_json: json!({ "cold_skipped": true }).to_string(),
                updated_at: String::new(),
            });
            continue;
        }

        if is_session_still_active(now_ms, mtime_ms, idle_min_secs) {
            continue;
        }

        if *remaining_budget == 0 {
            break;
        }

        let Ok(raw_bytes) = fs::read(&session_path) else {
            continue;
        };
        let Ok(decoded_text) = decode_multiframe_zstd(&raw_bytes) else {
            continue;
        };

        stat.scanned_files += 1;

        let mut cached_cwd = prev_extra
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(String::from);
        let mut cached_session_id = prev_extra
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(String::from);
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut prev_line_count = if should_backfill_cold {
            0usize
        } else {
            prev_cursor
                .as_ref()
                .map(|c| c.last_seq.max(0) as usize)
                .unwrap_or(0)
        };
        if prev_cursor
            .as_ref()
            .is_some_and(|c| !should_backfill_cold && size < c.byte_offset)
        {
            prev_line_count = 0;
            is_internal = false;
        }

        let mut turns = Vec::new();
        let mut tool_names: HashMap<String, String> = HashMap::new();
        let mut parsed_lines = 0usize;
        let mut real_user_seen = 0usize;

        for raw_line in decoded_text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                // Stop before incomplete trailing line
                break;
            };
            parsed_lines += 1;

            let rec_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if rec_type == "session" {
                if let Some(sid) = val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    cached_session_id = Some(sid.to_string());
                }
                if let Some(cwd) = val
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    cached_cwd = Some(cwd.to_string());
                }
                continue;
            }

            if rec_type == "tool/call" {
                if let Some(data) = val.get("data") {
                    if let (Some(cid), Some(name)) = (
                        data.get("callId").and_then(|v| v.as_str()),
                        data.get("name").and_then(|v| v.as_str()),
                    ) {
                        tool_names.insert(cid.to_string(), name.to_string());
                    }
                }
                continue;
            }

            if parsed_lines <= prev_line_count || is_internal {
                continue;
            }

            let Some(data) = val.get("data") else {
                continue;
            };

            match rec_type {
                "user/message" => {
                    // Only capture real user input; drop runtime/context/skill-catalog/model-selection injections
                    let source_kind = data
                        .get("source")
                        .and_then(|s| s.get("kind"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if source_kind != "user" {
                        continue;
                    }
                    let text = extract_dsh_text_blocks(data.get("content"));
                    if text.is_empty() {
                        continue;
                    }
                    real_user_seen += 1;
                    if real_user_seen <= 3 && is_internal_run_text(&text) {
                        is_internal = true;
                        turns.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text });
                }
                "assistant/message" => {
                    let msg = data.get("message").unwrap_or(data);
                    let text = extract_dsh_text_blocks(msg.get("content"));
                    if !text.is_empty() {
                        turns.push(TurnEvent::Assistant { text });
                    }
                }
                "tool/result" => {
                    let msg = data.get("message").unwrap_or(data);
                    let call_id = msg
                        .get("toolCallId")
                        .or_else(|| data.get("callId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let tool_name = tool_names
                        .get(call_id)
                        .cloned()
                        .unwrap_or_else(|| "dsh_tool".to_string());
                    let text = extract_dsh_text_blocks(msg.get("content"));
                    let is_err_flag = msg
                        .get("isError")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let err_obj = data.get("error").filter(|v| !v.is_null());
                    if is_err_flag || err_obj.is_some() || has_nonzero_exit_code(&text) {
                        let err_prefix = err_obj
                            .map(|e| {
                                let name = e.get("name").and_then(|v| v.as_str()).unwrap_or("");
                                let code = e.get("code").and_then(|v| v.as_str()).unwrap_or("");
                                let msg_s = e.get("message").and_then(|v| v.as_str()).unwrap_or("");
                                [name, code, msg_s]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                        let detail = match (err_prefix.is_empty(), text.is_empty()) {
                            (false, false) => format!("{err_prefix}\n{text}"),
                            (false, true) => err_prefix,
                            (true, _) => text,
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: tool_name,
                            detail,
                        });
                    } else {
                        turns.push(TurnEvent::ToolOk);
                    }
                }
                _ => {}
            }
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "dsh",
                cached_session_id.as_deref(),
                cached_cwd.as_deref(),
                signals,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "dsh".to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: parsed_lines as i64,
            extra_json: json!({
                "cwd": cached_cwd,
                "session_id": cached_session_id,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

