use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::DateTime;
use rusqlite::{params, types::ValueRef};
use serde_json::{json, Value};

use crate::models::{
    ProjectMappingRecord, ScanSourceStat,
    SourceCursor,
};
use crate::store::{is_ephemeral_or_internal_cwd, SevoStore};
use super::*;
use super::note_evidence::SessionNoteEvidenceCollector;
use super::signal_extract::{
    decode_file_uri, extract_signals_from_turns, extract_signals_from_turns_with_options,
    file_mtime_and_size, has_nonzero_exit_code, is_session_still_active, open_sqlite_readonly,
    persist_signals, prepare_file_session_candidate, TurnEvent,
};

// ==================== 1. TSpace Collector ====================

fn load_tspace_delegations(
    root: &Path,
    workspace_paths: &HashMap<String, String>,
) -> HashMap<String, Option<String>> {
    let mut map = HashMap::new();
    let delegations_dir = root.join("delegations");
    let Ok(entries) = fs::read_dir(&delegations_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let task_json = dir.join("task.json");
        let closed_json = dir.join("closed.json");
        if !task_json.is_file() && !closed_json.is_file() {
            continue;
        }
        let session_name = entry.file_name().to_string_lossy().to_string();
        let mut candidate_path: Option<String> = None;
        for meta_path in [&closed_json, &task_json] {
            if let Ok(text) = fs::read_to_string(meta_path) {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    let nested = val.get("delegation");
                    let extract_wt = |obj: &Value| -> Option<String> {
                        obj.get("worktree")
                            .and_then(|v| {
                                v.as_str()
                                    .or_else(|| v.get("path").and_then(|p| p.as_str()))
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    };
                    let extract_str = |obj: &Value, key: &str| -> Option<String> {
                        obj.get(key)
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    };
                    let wt = nested.and_then(extract_wt).or_else(|| extract_wt(&val));
                    let cwd = nested
                        .and_then(|d| extract_str(d, "cwd"))
                        .or_else(|| extract_str(&val, "cwd"));
                    let ws_fallback = nested
                        .and_then(|d| extract_str(d, "workspace_id"))
                        .or_else(|| extract_str(&val, "workspace_id"))
                        .and_then(|wid| workspace_paths.get(&wid).cloned());
                    candidate_path = wt.or(cwd).or(ws_fallback);
                    if candidate_path.is_some() {
                        break;
                    }
                }
            }
        }
        map.insert(session_name, candidate_path);
    }
    map
}

fn load_tspace_bot_sessions(
    root: &Path,
    workspace_paths: &HashMap<String, String>,
) -> (HashSet<String>, HashMap<String, String>) {
    let mut work_sessions = HashSet::new();
    let mut session_paths = HashMap::new();
    let bots_json_path = root.join("bots").join("bots.json");
    let Ok(raw) = fs::read_to_string(&bots_json_path) else {
        return (work_sessions, session_paths);
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return (work_sessions, session_paths);
    };
    let bots = parsed
        .get("bots")
        .and_then(|v| v.as_array())
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();

    for bot in bots {
        let bot_path = bot
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                bot.get("workspace_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "__bot__")
                    .and_then(|wid| workspace_paths.get(wid).cloned())
            });

        if let Some(ws) = bot
            .get("work_session")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            work_sessions.insert(ws.to_string());
            if let Some(ref p) = bot_path {
                session_paths.insert(ws.to_string(), p.clone());
            }
        }

        if let Some(cs) = bot
            .get("current_session")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(ref p) = bot_path {
                session_paths.insert(cs.to_string(), p.clone());
            }
        }

        if let Some(prev_arr) = bot.get("previous_sessions").and_then(|v| v.as_array()) {
            for item in prev_arr {
                let s = item
                    .as_str()
                    .or_else(|| item.get("session").and_then(|v| v.as_str()))
                    .or_else(|| item.get("name").and_then(|v| v.as_str()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let (Some(sess), Some(ref p)) = (s, &bot_path) {
                    session_paths.insert(sess.to_string(), p.clone());
                }
            }
        }
    }

    (work_sessions, session_paths)
}

pub(super) fn scan_tspace(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "tspace".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 TSpace 本地会话目录".to_string());
        return stat;
    };

    let threads_dir = root.join("agent_threads");
    if !threads_dir.is_dir() {
        stat.skipped_reason = Some("未找到 agent_threads 目录".to_string());
        return stat;
    }

    // Load workspaces map: workspace_id -> project_path
    let mut workspace_paths: HashMap<String, String> = HashMap::new();
    let workspaces_dir = root.join("workspaces");
    if let Ok(entries) = fs::read_dir(&workspaces_dir) {
        for entry in entries.flatten() {
            let ws_json = entry.path().join("workspace.json");
            if let Ok(text) = fs::read_to_string(&ws_json) {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    let ws_id = entry.file_name().to_string_lossy().to_string();
                    if let Some(p) = val
                        .get("project_path")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        workspace_paths.insert(ws_id, p.to_string());
                    }
                }
            }
        }
    }

    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates: Vec<(i64, i64, String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&threads_dir) {
        for entry in entries.flatten() {
            let snap = entry.path().join("snapshot.json");
            if snap.is_file() {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&snap) {
                    let session_name = entry.file_name().to_string_lossy().to_string();
                    candidates.push((mtime_ms, size, session_name, snap));
                }
            }
        }
    }

    let mut pending = Vec::new();
    for (mtime_ms, size, session_name, snap_path) in candidates {
        let locator = snap_path.to_string_lossy().to_string();
        if let Some((prev_cursor, prev_extra, _)) = prepare_file_session_candidate(
            store,
            "tspace",
            &locator,
            mtime_ms,
            size,
            now_ms,
            cutoff_ms,
            false,
            idle_min_secs,
        ) {
            pending.push((
                mtime_ms,
                size,
                session_name,
                snap_path,
                locator,
                prev_cursor,
                prev_extra,
            ));
        }
    }
    pending.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.4.cmp(&b.4)));

    let sessions_dir = root.join("sessions");
    let delegation_paths = load_tspace_delegations(root, &workspace_paths);
    let (bot_work_sessions, bot_session_paths) = load_tspace_bot_sessions(root, &workspace_paths);

    for (mtime_ms, size, session_name, snap_path, locator, _prev_cursor, prev_extra) in pending {
        if *remaining_budget == 0 {
            break;
        }

        let Ok(raw) = fs::read_to_string(&snap_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        stat.scanned_files += 1;

        let seq = val.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
        let items = val
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let prev_processed = prev_extra
            .get("processed_items")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let start_idx = if cold_skipped || items.len() < prev_processed {
            0
        } else {
            prev_processed
        };

        // Check anti-self-ingestion across first 6 items
        let is_internal = items.iter().take(6).any(|item| {
            item.get("text")
                .and_then(|v| v.as_str())
                .map(is_internal_run_text)
                .unwrap_or(false)
        });

        let mut new_processed = start_idx;
        let mut turns = Vec::new();
        let mut evidence = SessionNoteEvidenceCollector::new(Some(store.data_dir()));
        if !is_internal && start_idx < items.len() {
            for (offset, item) in items[start_idx..].iter().enumerate() {
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if status.eq_ignore_ascii_case("running")
                    || status.eq_ignore_ascii_case("in_progress")
                {
                    break;
                }
                new_processed = start_idx + offset + 1;
                match item_type {
                    "userMessage" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            turns.push(TurnEvent::User {
                                text: t.to_string(),
                            });
                        }
                    }
                    "agentMessage" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                turns.push(TurnEvent::Assistant {
                                    text: t.to_string(),
                                });
                            }
                        }
                    }
                    "mcpToolCall" => {
                        let tool = item
                            .get("tool")
                            .and_then(|v| v.as_str())
                            .unwrap_or("tool")
                            .to_string();
                        let err_flag = item
                            .get("error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let failed = err_flag || status.eq_ignore_ascii_case("failed");
                        let result_text = item
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if failed || has_nonzero_exit_code(result_text) {
                            turns.push(TurnEvent::ToolError {
                                tool,
                                detail: result_text.to_string(),
                            });
                        } else if status.eq_ignore_ascii_case("completed") {
                            let input_val = item.get("arguments").or_else(|| item.get("input"));
                            evidence.observe_tool_call(&tool, input_val, Some(result_text), true);
                            turns.push(TurnEvent::ToolOk);
                        }
                    }
                    _ => {}
                }
            }
        } else if is_internal {
            new_processed = items.len();
        }

        // Load session metadata for canonical_thread_id & project_path
        let session_meta = fs::read_to_string(sessions_dir.join(format!("{session_name}.json")))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());

        let canonical_thread_id = session_meta
            .as_ref()
            .and_then(|m| m.get("external_id").and_then(|v| v.as_str()))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                val.get("thread_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(&session_name)
            .to_string();

        let is_delegated_worker = delegation_paths.contains_key(&session_name);
        let is_bot_work_session = bot_work_sessions.contains(&session_name);

        let project_path = session_meta
            .as_ref()
            .and_then(|m| {
                m.get("cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        m.get("workspace_id")
                            .and_then(|v| v.as_str())
                            .and_then(|wid| workspace_paths.get(wid).cloned())
                    })
            })
            .or_else(|| {
                delegation_paths
                    .get(&session_name)
                    .and_then(|opt| opt.clone())
            })
            .or_else(|| bot_session_paths.get(&session_name).cloned());

        if !is_internal && !evidence.is_empty() {
            let _ = store.reconcile_session_note_evidence(
                &canonical_thread_id,
                project_path.as_deref().unwrap_or(""),
                &evidence.into_input(),
                Some(mtime_ms),
            );
        }

        if !turns.is_empty() {
            let allow_user_directives = !(is_delegated_worker || is_bot_work_session);
            let signals = extract_signals_from_turns_with_options(&turns, allow_user_directives);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "tspace",
                Some(&canonical_thread_id),
                project_path.as_deref(),
                signals,
                mtime_ms,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "tspace".to_string(),
            locator,
            mtime_ms,
            byte_offset: size,
            last_seq: seq,
            extra_json: json!({
                "processed_items": new_processed,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    stat
}

// ==================== 2. Antigravity Collector ====================

fn load_antigravity_workspaces(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let db_path = root.join("conversation_summaries.db");
    if !db_path.is_file() {
        return map;
    }
    let Ok(conn) = open_sqlite_readonly(&db_path) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT conversation_id, COALESCE(workspace_uris, '') FROM conversation_summaries",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (conv_id, uris_json) = row;
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(&uris_json) {
            if let Some(first) = arr.first() {
                if let Some(local_path) = decode_file_uri(first) {
                    map.insert(conv_id, local_path);
                }
            }
        }
    }
    map
}

pub(super) fn scan_antigravity(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "antigravity".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Antigravity 本地目录".to_string());
        return stat;
    };

    let brain_dir = root.join("brain");
    if !brain_dir.is_dir() {
        stat.skipped_reason = Some("未找到 brain 日志目录".to_string());
        return stat;
    }

    let workspace_map = load_antigravity_workspaces(root);
    let cutoff_ms = now_ms - COLD_START_WINDOW_MS;

    let mut candidates: Vec<(i64, i64, String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&brain_dir) {
        for entry in entries.flatten() {
            let transcript = entry
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            if transcript.is_file() {
                if let Some((mtime_ms, size)) = file_mtime_and_size(&transcript) {
                    let conv_id = entry.file_name().to_string_lossy().to_string();
                    candidates.push((mtime_ms, size, conv_id, transcript));
                }
            }
        }
    }

    let mut pending = Vec::new();
    for (mtime_ms, size, conv_id, transcript_path) in candidates {
        let locator = transcript_path.to_string_lossy().to_string();
        if let Some((prev_cursor, prev_extra, _)) = prepare_file_session_candidate(
            store,
            "antigravity",
            &locator,
            mtime_ms,
            size,
            now_ms,
            cutoff_ms,
            false,
            idle_min_secs,
        ) {
            pending.push((
                mtime_ms,
                size,
                conv_id,
                transcript_path,
                locator,
                prev_cursor,
                prev_extra,
            ));
        }
    }
    pending.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.4.cmp(&b.4)));

    for (mtime_ms, size, conv_id, transcript_path, locator, prev_cursor, prev_extra) in pending {
        if *remaining_budget == 0 {
            break;
        }

        let was_cold_skipped = prev_extra
            .get("cold_skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut start_offset = if was_cold_skipped {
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

        let Ok(mut file) = File::open(&transcript_path) else {
            continue;
        };
        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            continue;
        }

        stat.scanned_files += 1;
        let mut reader = BufReader::new(file);
        let mut cur_offset = start_offset;
        let mut last_step = prev_cursor.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let mut turns = Vec::new();
        let mut evidence = SessionNoteEvidenceCollector::new(Some(store.data_dir()));
        let mut line_buf = String::new();
        let mut parsed_lines = 0usize;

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
                // Incomplete trailing line: do not advance past it
                break;
            };
            let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status.eq_ignore_ascii_case("RUNNING") {
                // Stop before running tail line so next scan picks it up when completed
                break;
            }

            cur_offset += n as u64;
            parsed_lines += 1;

            if let Some(step) = val.get("step_index").and_then(|v| v.as_i64()) {
                if step > last_step {
                    last_step = step;
                }
            }

            let content = val.get("content").and_then(|v| v.as_str()).unwrap_or("");
            if start_offset == 0 && parsed_lines <= 6 && is_internal_run_text(content) {
                is_internal = true;
                evidence.clear();
            }
            if is_internal {
                continue;
            }

            let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let source_kind = val.get("source").and_then(|v| v.as_str()).unwrap_or("");
            if msg_type == "SYSTEM_MESSAGE" || source_kind == "SYSTEM" {
                continue;
            }

            match msg_type {
                "USER_INPUT" => {
                    if !content.trim().is_empty() {
                        turns.push(TurnEvent::User {
                            text: content.to_string(),
                        });
                    }
                }
                "PLANNER_RESPONSE" => {
                    if !content.trim().is_empty() {
                        turns.push(TurnEvent::Assistant {
                            text: content.to_string(),
                        });
                    }
                }
                "GENERIC" => {
                    let err_str = val
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    let is_err = status.eq_ignore_ascii_case("ERROR")
                        || !err_str.is_empty()
                        || has_nonzero_exit_code(content);
                    if is_err {
                        let detail = if !err_str.is_empty() {
                            format!("{err_str}\n{content}")
                        } else {
                            content.to_string()
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: "tool".to_string(),
                            detail,
                        });
                    } else if status.eq_ignore_ascii_case("DONE") {
                        if let Some(tool_name) = val
                            .get("tool_name")
                            .or_else(|| val.get("tool"))
                            .or_else(|| val.get("name"))
                            .and_then(|v| v.as_str())
                        {
                            let input_val = val
                                .get("input")
                                .or_else(|| val.get("arguments"))
                                .or_else(|| val.get("args"));
                            evidence.observe_tool_call(tool_name, input_val, Some(content), true);
                        }
                        turns.push(TurnEvent::ToolOk);
                    }
                }
                _ => {}
            }
        }

        let project_path = workspace_map.get(&conv_id).cloned();
        if !is_internal && !evidence.is_empty() {
            let _ = store.reconcile_session_note_evidence(
                &conv_id,
                project_path.as_deref().unwrap_or(""),
                &evidence.into_input(),
                Some(mtime_ms),
            );
        }
        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "antigravity",
                Some(&conv_id),
                project_path.as_deref(),
                signals,
                mtime_ms,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "antigravity".to_string(),
            locator,
            mtime_ms,
            byte_offset: cur_offset as i64,
            last_seq: last_step,
            extra_json: json!({ "internal_run": is_internal }).to_string(),
            updated_at: String::new(),
        });
    }

    stat
}


// ==================== 4. Cursor Collector ====================

fn load_cursor_workspace_map(cursor_root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let ws_root = cursor_root.join("workspaceStorage");
    let Ok(entries) = fs::read_dir(&ws_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let ws_json = entry.path().join("workspace.json");
        if let Ok(raw) = fs::read_to_string(&ws_json) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                let uri = val
                    .get("folder")
                    .or_else(|| val.get("workspace"))
                    .and_then(|v| v.as_str());
                if let Some(u) = uri {
                    if let Some(local) = decode_file_uri(u) {
                        let wid = entry.file_name().to_string_lossy().to_string();
                        map.insert(wid, local);
                    }
                }
            }
        }
    }
    map
}

fn extract_lexical_text(val: &Value, out: &mut String) {
    if let Some(t) = val.get("text").and_then(|v| v.as_str()) {
        out.push_str(t);
    }
    if let Some(children) = val.get("children").and_then(|v| v.as_array()) {
        for child in children {
            extract_lexical_text(child, out);
        }
        if val.get("type").and_then(|v| v.as_str()) == Some("paragraph") {
            out.push('\n');
        }
    }
    if let Some(root) = val.get("root") {
        extract_lexical_text(root, out);
    }
}

fn parse_bubble_ts_ms(val: &Value) -> i64 {
    if let Some(ms) = val.get("startedAtMs").and_then(|v| v.as_i64()) {
        return ms;
    }
    if let Some(iso) = val.get("createdAt").and_then(|v| v.as_str()) {
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            return dt.timestamp_millis();
        }
    }
    0
}

pub(super) fn scan_cursor(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "cursor".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 Cursor 本地目录".to_string());
        return stat;
    };

    let db_path = root.join("globalStorage").join("state.vscdb");
    if !db_path.is_file() {
        stat.skipped_reason = Some("未找到 Cursor globalStorage/state.vscdb".to_string());
        return stat;
    }

    let wal_path = root.join("globalStorage").join("state.vscdb-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let global_cursor = store
        .get_source_cursor("cursor", "__global__")
        .ok()
        .flatten();
    let is_cold_start = global_cursor.is_none();

    if !allow_zero_backfill {
        if let Some(ref gc) = global_cursor {
            if combined_mtime > 0 && combined_mtime <= gc.mtime_ms {
                return stat;
            }
        }
    }

    let conn = match open_sqlite_readonly(&db_path) {
        Ok(c) => c,
        Err(err) => {
            stat.skipped_reason = Some(err);
            return stat;
        }
    };

    let cutoff_ms = now_ms
        - if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
    let watermark = if is_cold_start || allow_zero_backfill {
        cutoff_ms
    } else {
        global_cursor.as_ref().map(|c| c.last_seq).unwrap_or(0)
    };

    let max_updated_in_db: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(lastUpdatedAt), 0) FROM composerHeaders",
            [],
            |row| row.get(0),
        )
        .unwrap_or(watermark);

    let mut stmt = match conn.prepare(
        "SELECT composerId, COALESCE(workspaceId, ''), COALESCE(createdAt, 0),
                COALESCE(lastUpdatedAt, 0), COALESCE(value, '')
         FROM composerHeaders
         WHERE lastUpdatedAt > ?1
           AND COALESCE(isSubagent, 0) = 0
           AND COALESCE(isArchived, 0) = 0
         ORDER BY lastUpdatedAt ASC, composerId ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("查询 composerHeaders 失败: {err}"));
            return stat;
        }
    };

    let headers: Vec<(String, String, i64, i64, String)> = match stmt.query_map(params![watermark], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) {
        Ok(rows) => rows.flatten().collect(),
        Err(err) => {
            stat.skipped_reason = Some(format!("读取 composerHeaders 失败: {err}"));
            return stat;
        }
    };

    let ws_map = load_cursor_workspace_map(root);

    // Strictly indexed B-tree range scan on cursorDiskKV (NEVER LIKE / full scan)
    let mut bubble_stmt = match conn.prepare(
        "SELECT key, value FROM cursorDiskKV
         WHERE key >= 'bubbleId:' || ?1 || ':' AND key < 'bubbleId:' || ?1 || ';'",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 cursorDiskKV 范围查询失败: {err}"));
            return stat;
        }
    };

    let prev_global_mtime = global_cursor.as_ref().map(|c| c.mtime_ms).unwrap_or(0);
    let mut min_deferred_ts: Option<i64> = None;
    let mut first_unprocessed_ts: Option<i64> = None;

    for (composer_id, workspace_id, _created_at, last_updated_at, header_val_str) in headers {
        let prev_comp = store
            .get_source_cursor("cursor", &composer_id)
            .ok()
            .flatten();
        if let Some(ref cur) = prev_comp {
            if last_updated_at <= cur.mtime_ms {
                continue;
            }
        }
        if is_session_still_active(now_ms, last_updated_at, idle_min_secs) {
            min_deferred_ts = Some(match min_deferred_ts {
                Some(prev) => prev.min(last_updated_at),
                None => last_updated_at,
            });
            continue;
        }
        if *remaining_budget == 0 {
            first_unprocessed_ts = Some(last_updated_at);
            break;
        }
        let prev_bubble_ts = prev_comp.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let prev_extra: Value = prev_comp
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut seen_bubbles: HashSet<String> = prev_extra
            .get("seen_bubbles")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        // Resolve workspace path: prefer composerHeaders.value.workspaceIdentifier.uri.fsPath, fallback to workspaceStorage
        let mut project_path: Option<String> = None;
        if let Ok(hval) = serde_json::from_str::<Value>(&header_val_str) {
            project_path = hval
                .pointer("/workspaceIdentifier/uri/fsPath")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    hval.pointer("/workspaceIdentifier/uri/external")
                        .and_then(|v| v.as_str())
                        .and_then(decode_file_uri)
                });
        }
        if project_path.is_none() && !workspace_id.is_empty() {
            project_path = ws_map.get(&workspace_id).cloned();
        }

        let mut raw_bubbles: Vec<(i64, String, Value)> = Vec::new();
        if let Ok(rows) = bubble_stmt.query_map(params![composer_id], |row| {
            let key: String = row.get(0)?;
            let raw_text = match row.get_ref(1)? {
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).to_string(),
                ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).to_string(),
                _ => String::new(),
            };
            Ok((key, raw_text))
        }) {
            for (key, raw_text) in rows.flatten() {
                if let Ok(bval) = serde_json::from_str::<Value>(&raw_text) {
                    let ts = parse_bubble_ts_ms(&bval);
                    let bid = bval
                        .get("bubbleId")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| key.rsplit(':').next().unwrap_or(&key).to_string());
                    raw_bubbles.push((ts, bid, bval));
                }
            }
        }
        stat.scanned_files += 1;

        raw_bubbles.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        // Anti-self-ingestion check on early bubbles
        let is_internal = raw_bubbles.iter().take(6).any(|(_, _, v)| {
            v.get("text")
                .and_then(|t| t.as_str())
                .map(is_internal_run_text)
                .unwrap_or(false)
        });

        let mut max_bubble_ts = prev_bubble_ts;
        let mut turns = Vec::new();
        let mut evidence = SessionNoteEvidenceCollector::new(Some(store.data_dir()));
        for (ts, bid, bval) in raw_bubbles {
            if ts > max_bubble_ts {
                max_bubble_ts = ts;
            }
            if seen_bubbles.contains(&bid) {
                continue;
            }
            if prev_bubble_ts > 0 && ts > 0 && ts < prev_bubble_ts {
                seen_bubbles.insert(bid);
                continue;
            }
            seen_bubbles.insert(bid);

            if is_internal {
                continue;
            }

            let btype = bval.get("type").and_then(|v| v.as_i64()).unwrap_or(0);
            if btype == 1 {
                let mut text = bval
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if text.is_empty() {
                    if let Some(rt) = bval.get("richText").and_then(|v| v.as_str()) {
                        if let Ok(lex) = serde_json::from_str::<Value>(rt) {
                            extract_lexical_text(&lex, &mut text);
                        }
                    }
                }
                if !text.trim().is_empty() {
                    turns.push(TurnEvent::User { text });
                }
            } else if btype == 2 {
                if let Some(tool_data) = bval.get("toolFormerData").filter(|v| v.is_object()) {
                    let tool_name = tool_data
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("cursor_tool")
                        .to_string();
                    let status = tool_data
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let result_str = tool_data
                        .get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let err_str = tool_data
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let has_err_field = !err_str.trim().is_empty() && err_str.trim() != "{}";
                    if status.eq_ignore_ascii_case("error")
                        || status.eq_ignore_ascii_case("failed")
                        || has_err_field
                        || has_nonzero_exit_code(result_str)
                    {
                        let detail = if !err_str.trim().is_empty() {
                            err_str.to_string()
                        } else {
                            result_str.to_string()
                        };
                        turns.push(TurnEvent::ToolError {
                            tool: tool_name,
                            detail,
                        });
                    } else if status.eq_ignore_ascii_case("completed") {
                        let input_val = tool_data
                            .get("params")
                            .or_else(|| tool_data.get("rawArgs"))
                            .or_else(|| tool_data.get("input"));
                        evidence.observe_tool_call(&tool_name, input_val, Some(result_str), true);
                        turns.push(TurnEvent::ToolOk);
                    }
                } else if let Some(text) = bval
                    .get("text")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    turns.push(TurnEvent::Assistant {
                        text: text.to_string(),
                    });
                }
            }
        }

        if !is_internal && !evidence.is_empty() {
            let _ = store.reconcile_session_note_evidence(
                &composer_id,
                project_path.as_deref().unwrap_or(""),
                &evidence.into_input(),
                Some(last_updated_at),
            );
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "cursor",
                Some(&composer_id),
                project_path.as_deref(),
                signals,
                last_updated_at,
                remaining_budget,
            );
        }

        // Keep at most last 500 bubble IDs in cursor extra_json to bound storage size
        let mut seen_vec: Vec<String> = seen_bubbles.into_iter().collect();
        if seen_vec.len() > 500 {
            seen_vec.sort();
            seen_vec = seen_vec.split_off(seen_vec.len() - 500);
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "cursor".to_string(),
            locator: composer_id,
            mtime_ms: last_updated_at,
            byte_offset: 0,
            last_seq: max_bubble_ts,
            extra_json: json!({
                "seen_bubbles": seen_vec,
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    let earliest_incomplete_ts = match (min_deferred_ts, first_unprocessed_ts) {
        (Some(d), Some(u)) => Some(d.min(u)),
        (Some(d), None) => Some(d),
        (None, Some(u)) => Some(u),
        (None, None) => None,
    };

    let (next_global_mtime, next_global_seq) = if let Some(incomplete_ts) = earliest_incomplete_ts {
        (
            prev_global_mtime,
            incomplete_ts.saturating_sub(1).max(watermark),
        )
    } else {
        (combined_mtime, max_updated_in_db.max(watermark))
    };

    let _ = store.upsert_source_cursor(&SourceCursor {
        source: "cursor".to_string(),
        locator: "__global__".to_string(),
        mtime_ms: next_global_mtime,
        byte_offset: 0,
        last_seq: next_global_seq,
        extra_json: "{}".to_string(),
        updated_at: String::new(),
    });

    stat
}

// ==================== 4.5 ZCode Collector ====================

pub(super) fn is_zcode_ephemeral_workspace(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/.zcode/workspace/")
        || norm.ends_with("/.zcode/workspace")
        || norm.contains("/.zcode/tmp/")
}

fn is_zcode_internal_user_message(meta: Option<&Value>) -> bool {
    let Some(m) = meta.and_then(|v| v.as_object()) else {
        return false;
    };
    if m.get("visibility")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("model-only"))
    {
        return true;
    }
    if m.contains_key("runtimeMessage") {
        return true;
    }
    if let Some(src) = m.get("source").and_then(|v| v.as_str()) {
        if matches!(
            src,
            "model"
                | "environment"
                | "agent_listing_delta"
                | "skills_listing"
                | "total_tokens_reminder"
                | "system"
        ) {
            return true;
        }
    }
    false
}

pub(super) fn scan_zcode(
    store: &SevoStore,
    mappings: &[ProjectMappingRecord],
    root: Option<&Path>,
    now_ms: i64,
    allow_zero_backfill: bool,
    idle_min_secs: u64,
    remaining_budget: &mut usize,
) -> ScanSourceStat {
    let mut stat = ScanSourceStat {
        source: "zcode".to_string(),
        scanned_files: 0,
        added_clues: 0,
        skipped_reason: None,
    };
    let Some(root) = root.filter(|p| p.exists()) else {
        stat.skipped_reason = Some("未检测到 ZCode 本地目录".to_string());
        return stat;
    };

    let db_path = root.join("cli").join("db").join("db.sqlite");
    if !db_path.is_file() {
        stat.skipped_reason = Some("未找到 ZCode cli/db/db.sqlite".to_string());
        return stat;
    }

    let wal_path = root.join("cli").join("db").join("db.sqlite-wal");
    let db_mtime = file_mtime_and_size(&db_path).map(|(m, _)| m).unwrap_or(0);
    let wal_mtime = file_mtime_and_size(&wal_path).map(|(m, _)| m).unwrap_or(0);
    let combined_mtime = db_mtime.max(wal_mtime);

    let global_cursor = store
        .get_source_cursor("zcode", "__global__")
        .ok()
        .flatten();
    let is_cold_start = global_cursor.is_none();

    if !allow_zero_backfill {
        if let Some(ref gc) = global_cursor {
            if combined_mtime > 0 && combined_mtime <= gc.mtime_ms {
                return stat;
            }
        }
    }

    let conn = match open_sqlite_readonly(&db_path) {
        Ok(c) => c,
        Err(err) => {
            stat.skipped_reason = Some(err);
            return stat;
        }
    };

    let cutoff_ms = now_ms
        - if allow_zero_backfill {
            SINGLE_SOURCE_BACKFILL_WINDOW_MS
        } else {
            COLD_START_WINDOW_MS
        };
    let watermark = if is_cold_start || allow_zero_backfill {
        cutoff_ms
    } else {
        global_cursor.as_ref().map(|c| c.last_seq).unwrap_or(0)
    };

    let max_updated_in_db: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(time_updated), 0) FROM session WHERE time_deleted IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap_or(watermark);

    let mut sess_stmt = match conn.prepare(
        "SELECT id, COALESCE(owner_project_path, directory, path, ''), COALESCE(time_updated, 0)
         FROM session
         WHERE time_updated > ?1
           AND parent_id IS NULL
           AND time_deleted IS NULL
         ORDER BY time_updated ASC, id ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("查询 ZCode session 失败: {err}"));
            return stat;
        }
    };

    let sessions: Vec<(String, String, i64)> = match sess_stmt.query_map(params![watermark], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    }) {
        Ok(rows) => rows.flatten().collect(),
        Err(err) => {
            stat.skipped_reason = Some(format!("读取 ZCode session 失败: {err}"));
            return stat;
        }
    };

    let mut msg_stmt = match conn.prepare(
        "SELECT id, COALESCE(sequence, 0), COALESCE(time_created, 0), COALESCE(data, '')
         FROM message
         WHERE session_id = ?1
         ORDER BY sequence ASC, time_created ASC, id ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 ZCode message 查询失败: {err}"));
            return stat;
        }
    };

    let mut part_stmt = match conn.prepare(
        "SELECT COALESCE(data, '')
         FROM part
         WHERE message_id = ?1
         ORDER BY sequence ASC, time_created ASC, id ASC",
    ) {
        Ok(s) => s,
        Err(err) => {
            stat.skipped_reason = Some(format!("准备 ZCode part 查询失败: {err}"));
            return stat;
        }
    };

    let prev_global_mtime = global_cursor.as_ref().map(|c| c.mtime_ms).unwrap_or(0);
    let mut min_deferred_ts: Option<i64> = None;
    let mut first_unprocessed_ts: Option<i64> = None;

    for (session_id, raw_dir, time_updated) in sessions {
        let prev_sess = store
            .get_source_cursor("zcode", &session_id)
            .ok()
            .flatten();
        if let Some(ref cur) = prev_sess {
            if time_updated <= cur.mtime_ms {
                continue;
            }
        }
        if is_session_still_active(now_ms, time_updated, idle_min_secs) {
            min_deferred_ts = Some(match min_deferred_ts {
                Some(prev) => prev.min(time_updated),
                None => time_updated,
            });
            continue;
        }
        if *remaining_budget == 0 {
            first_unprocessed_ts = Some(time_updated);
            break;
        }
        let prev_seq = prev_sess.as_ref().map(|c| c.last_seq).unwrap_or(-1);
        let prev_extra: Value = prev_sess
            .as_ref()
            .and_then(|c| serde_json::from_str(&c.extra_json).ok())
            .unwrap_or_else(|| json!({}));
        let mut is_internal = prev_extra
            .get("internal_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let messages: Vec<(String, i64, i64, String)> = match msg_stmt
            .query_map(params![session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            }) {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => continue,
        };
        stat.scanned_files += 1;

        let mut max_seq = prev_seq;
        let mut turns = Vec::new();
        let mut evidence = SessionNoteEvidenceCollector::new(Some(store.data_dir()));
        let mut real_user_seen = 0usize;

        for (msg_id, seq, _tc, mdata) in messages {
            if seq > max_seq {
                max_seq = seq;
            }
            if seq <= prev_seq {
                continue;
            }
            if is_internal {
                continue;
            }
            let Ok(mval) = serde_json::from_str::<Value>(&mdata) else {
                continue;
            };
            let role = mval.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role == "user" && is_zcode_internal_user_message(mval.get("metadata")) {
                continue;
            }
            if role != "user" && role != "assistant" {
                continue;
            }

            let parts: Vec<String> = match part_stmt.query_map(params![msg_id], |row| row.get::<_, String>(0)) {
                Ok(rows) => rows.flatten().collect(),
                Err(_) => Vec::new(),
            };

            if role == "user" {
                let mut texts = Vec::new();
                for pstr in parts {
                    let Ok(pval) = serde_json::from_str::<Value>(&pstr) else {
                        continue;
                    };
                    if pval.get("synthetic").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    if pval.get("type").and_then(|v| v.as_str()) == Some("text") {
                        if let Some(t) = pval.get("text").and_then(|v| v.as_str()) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                texts.push(trimmed.to_string());
                            }
                        }
                    }
                }
                let combined = texts.join("\n");
                if !combined.is_empty() {
                    real_user_seen += 1;
                    if real_user_seen <= 3 && is_internal_run_text(&combined) {
                        is_internal = true;
                        turns.clear();
                        evidence.clear();
                        continue;
                    }
                    turns.push(TurnEvent::User { text: combined });
                }
            } else if role == "assistant" {
                let mut text_chunks = Vec::new();
                for pstr in parts {
                    let Ok(pval) = serde_json::from_str::<Value>(&pstr) else {
                        continue;
                    };
                    if pval.get("synthetic").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    match pval.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = pval.get("text").and_then(|v| v.as_str()) {
                                let trimmed = t.trim();
                                if !trimmed.is_empty() {
                                    text_chunks.push(trimmed.to_string());
                                }
                            }
                        }
                        "tool" => {
                            if !text_chunks.is_empty() {
                                turns.push(TurnEvent::Assistant {
                                    text: text_chunks.join("\n"),
                                });
                                text_chunks.clear();
                            }
                            let tool_name = pval
                                .get("tool")
                                .and_then(|v| v.as_str())
                                .unwrap_or("zcode_tool")
                                .to_string();
                            let state = pval.get("state").and_then(|v| v.as_object());
                            let status = state
                                .and_then(|s| s.get("status"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let err_str = state
                                .and_then(|s| s.get("error"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let out_str = state
                                .and_then(|s| s.get("output"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if status.eq_ignore_ascii_case("error")
                                || status.eq_ignore_ascii_case("failed")
                                || !err_str.trim().is_empty()
                                || has_nonzero_exit_code(out_str)
                            {
                                let detail = if !err_str.trim().is_empty() {
                                    err_str.to_string()
                                } else {
                                    out_str.to_string()
                                };
                                turns.push(TurnEvent::ToolError {
                                    tool: tool_name,
                                    detail,
                                });
                            } else if status.eq_ignore_ascii_case("completed") {
                                let input_val = state.and_then(|s| s.get("input"));
                                evidence.observe_tool_call(&tool_name, input_val, Some(out_str), true);
                                turns.push(TurnEvent::ToolOk);
                            }
                        }
                        _ => {}
                    }
                }
                if !text_chunks.is_empty() {
                    turns.push(TurnEvent::Assistant {
                        text: text_chunks.join("\n"),
                    });
                }
            }
        }

        let project_path_opt = if raw_dir.trim().is_empty() || is_zcode_ephemeral_workspace(&raw_dir)
        {
            None
        } else {
            Some(raw_dir.as_str())
        };

        if !is_internal && !is_ephemeral_or_internal_cwd(&raw_dir) && !evidence.is_empty() {
            let _ = store.reconcile_session_note_evidence(
                &session_id,
                project_path_opt.unwrap_or(""),
                &evidence.into_input(),
                Some(time_updated),
            );
        }

        if !is_internal && !turns.is_empty() {
            let signals = extract_signals_from_turns(&turns);
            stat.added_clues += persist_signals(
                store,
                mappings,
                "zcode",
                Some(&session_id),
                project_path_opt,
                signals,
                time_updated,
                remaining_budget,
            );
        }

        let _ = store.upsert_source_cursor(&SourceCursor {
            source: "zcode".to_string(),
            locator: session_id,
            mtime_ms: time_updated,
            byte_offset: 0,
            last_seq: max_seq,
            extra_json: json!({
                "internal_run": is_internal
            })
            .to_string(),
            updated_at: String::new(),
        });
    }

    let earliest_incomplete_ts = match (min_deferred_ts, first_unprocessed_ts) {
        (Some(d), Some(u)) => Some(d.min(u)),
        (Some(d), None) => Some(d),
        (None, Some(u)) => Some(u),
        (None, None) => None,
    };

    let (next_global_mtime, next_global_seq) = if let Some(incomplete_ts) = earliest_incomplete_ts {
        (
            prev_global_mtime,
            incomplete_ts.saturating_sub(1).max(watermark),
        )
    } else {
        (combined_mtime, max_updated_in_db.max(watermark))
    };

    let _ = store.upsert_source_cursor(&SourceCursor {
        source: "zcode".to_string(),
        locator: "__global__".to_string(),
        mtime_ms: next_global_mtime,
        byte_offset: 0,
        last_seq: next_global_seq,
        extra_json: "{}".to_string(),
        updated_at: String::new(),
    });

    stat
}

