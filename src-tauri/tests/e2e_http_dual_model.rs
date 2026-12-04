use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use sevo_lib::curator::{
    curate_clues_with_cli, test_curator_engine, test_model_slot, triage_pending_clues,
};
use sevo_lib::models::{
    AutomationSettings, CuratorEngineConfigInput, DropClueInput, ImportFileInput,
};
use sevo_lib::store::SevoStore;

fn spawn_mock_http_server<F>(handler: F) -> (String, thread::JoinHandle<()>)
where
    F: Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock http server");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}/v1");
    let handler = Arc::new(handler);

    let handle = thread::spawn(move || {
        // Accept up to 32 requests in this test server
        for stream in listener.incoming().take(32) {
            let Ok(mut stream) = stream else { break };
            let handler = Arc::clone(&handler);
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_length = 0usize;

                loop {
                    let Ok(n) = stream.read(&mut chunk) else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let headers_str = String::from_utf8_lossy(&buf[..pos]);
                            for line in headers_str.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_length = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if buf.len() >= end + content_length {
                            break;
                        }
                    }
                }

                let Some(end) = header_end else { return };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let body = String::from_utf8_lossy(&buf[end..]).to_string();
                let first_line = head.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let path = parts.next().unwrap_or("/");

                let (status, resp_body) = handler(method, &format!("{path}\n{head}"), &body);
                let status_text = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });

    (base_url, handle)
}

#[test]
fn test_e2e_dual_http_engines_triage_curate_and_restore() {
    let temp_dir = std::env::temp_dir().join(format!(
        "sevo-e2e-http-{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let store = SevoStore::open(temp_dir.clone()).unwrap();

    // Seed an existing note and a managed workflow skill so fast-model semantic recurrence links are tested end-to-end
    let seeded_notes = store
        .import_markdown_files(
            "Sevo",
            vec![ImportFileInput {
                filename: "tauri-async-mutex.md".to_string(),
                content: "# Tauri 异步任务锁边界\n\n> 适用场景：编写 Tauri 后台任务读取共享状态时\n\n避免锁竞争阻塞主线程。\n".to_string(),
            }],
        )
        .unwrap();
    let seeded_note_id = seeded_notes[0].id.clone();

    let managed_skill_dir = temp_dir.join("skills").join("rust-async-audit");
    std::fs::create_dir_all(&managed_skill_dir).unwrap();
    std::fs::write(
        managed_skill_dir.join("SKILL.md"),
        "---\nname: rust-async-audit\ndescription: \"检查 Rust/Tokio 异步任务锁与 Send 边界\"\n---\n# Rust Async Audit\n",
    )
    .unwrap();

    // Seed two pending clues: one high-value architectural rule, one noisy status log
    let high_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            title: "Rust MutexGuard 不能跨 await 持有".to_string(),
            summary: "在 Tauri async_runtime::spawn 里，match store.lock() 的 Err 分支若包含 tokio::time::sleep().await，会触发 future cannot be sent between threads safely，必须先释放锁再 await。".to_string(),
            snippet: None,
            anchors: vec!["src-tauri/src/lib.rs".to_string()],
            signal_kind: Some("correction".to_string()),
            project_path: None,
        })
        .unwrap();
    let noise_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            title: "正在运行类型检查".to_string(),
            summary: "pnpm exec tsc --noEmit 正在运行，请稍候。".to_string(),
            snippet: None,
            anchors: vec!["pnpm exec tsc --noEmit".to_string()],
            signal_kind: Some("manual".to_string()),
            project_path: None,
        })
        .unwrap();

    let high_id_for_openai = high_clue.id.clone();
    let noise_id_for_openai = noise_clue.id.clone();
    let seeded_note_for_openai = seeded_note_id.clone();
    let json_mode_400_hits = Arc::new(AtomicUsize::new(0));
    let json_mode_400_hits_clone = Arc::clone(&json_mode_400_hits);

    // 1. Mock OpenAI-compatible HTTP Server (fast model)
    // Intentionally rejects response_format=json_object with HTTP 400 to test automatic fallback!
    let (openai_base, _openai_handle) = spawn_mock_http_server(move |method, path_and_head, body| {
        let path = path_and_head.lines().next().unwrap_or("");
        if method == "GET" && path.ends_with("/models") {
            return (
                200,
                serde_json::json!({
                    "data": [
                        { "id": "deepseek-chat" },
                        { "id": "deepseek-reasoner" }
                    ]
                })
                .to_string(),
            );
        }
        if method == "POST" && path.ends_with("/chat/completions") {
            if body.contains("json_object") {
                json_mode_400_hits_clone.fetch_add(1, Ordering::SeqCst);
                return (
                    400,
                    r#"{"error":{"message":"response_format json_object unsupported"}}"#.to_string(),
                );
            }
            if body.contains("初筛分诊员") {
                assert!(
                    body.contains("\"submit_result\"")
                        && body.contains("managed_skills_index")
                        && body.contains(&seeded_note_for_openai),
                    "OpenAI triage request must attach submit_result tool schema, note_id index, and managed_skills_index"
                );
                let args_json = serde_json::json!({
                    "decisions": [
                        {
                            "clue_id": high_id_for_openai,
                            "verdict": "keep",
                            "priority": 5,
                            "reason": "明确 Rust 异步锁避坑规则",
                            "related_note_id": seeded_note_for_openai,
                            "related_skill_slug": "rust-async-audit"
                        },
                        {
                            "clue_id": noise_id_for_openai,
                            "verdict": "dismiss",
                            "priority": 1,
                            "reason": "纯过程态播报无复用价值",
                            "related_note_id": "hallucinated-nonexistent-note",
                            "related_skill_slug": "hallucinated-nonexistent-skill"
                        }
                    ]
                })
                .to_string();
                return (
                    200,
                    serde_json::json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "call_triage_01",
                                    "type": "function",
                                    "function": {
                                        "name": "submit_result",
                                        "arguments": args_json
                                    }
                                }]
                            }
                        }]
                    })
                    .to_string(),
                );
            }
            return (
                200,
                serde_json::json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": r#"{"ok":true}"# }
                    }]
                })
                .to_string(),
            );
        }
        (404, "{}".to_string())
    });

    // 2. Mock Anthropic Messages API Server (quality model)
    let high_id_for_anthropic = high_clue.id.clone();
    let anthropic_header_ok = Arc::new(AtomicUsize::new(0));
    let anthropic_header_ok_clone = Arc::clone(&anthropic_header_ok);

    let (anthropic_base, _anthropic_handle) =
        spawn_mock_http_server(move |method, path_and_head, body| {
            let path = path_and_head.lines().next().unwrap_or("");
            let head_lower = path_and_head.to_ascii_lowercase();
            if head_lower.contains("x-api-key: sk-ant-e2e-test")
                && head_lower.contains("anthropic-version: 2023-06-01")
            {
                anthropic_header_ok_clone.fetch_add(1, Ordering::SeqCst);
            }
            if method == "GET" && path.ends_with("/models") {
                return (
                    200,
                    serde_json::json!({
                        "data": [
                            { "id": "claude-sonnet-4-6", "display_name": "Claude Sonnet 4.6" }
                        ]
                    })
                    .to_string(),
                );
            }
            if method == "POST" && path.ends_with("/messages") {
                if body.contains("只回复 JSON") {
                    return (
                        200,
                        serde_json::json!({
                            "id": "msg_e2e_ping",
                            "content": [{ "type": "text", "text": r#"{"ok":true}"# }]
                        })
                        .to_string(),
                    );
                }
                assert!(
                    body.contains("\"submit_result\""),
                    "Anthropic curate request must attach submit_result tool schema"
                );
                let tool_input = serde_json::json!({
                    "actions": [{
                        "decision": "propose",
                        "source_clue_ids": [high_id_for_anthropic],
                        "reason": "高频异步编程避坑规则，值得沉淀",
                        "project": "Sevo",
                        "kind": "新增",
                        "title": "Rust MutexGuard 严禁跨 await 持有",
                        "scene": "Tauri 后台异步任务读取 Mutex 锁数据时",
                        "trigger_hint": "在 Tauri/Tokio async 任务中读取 Mutex 锁数据时",
                        "after_text": "## 规则\n\n在 `tokio::spawn` 或 `tauri::async_runtime::spawn` 中读取 `std::sync::Mutex` 时，必须先提取数据并释放 `MutexGuard`，严禁在 `match lock()` 的分支里直接 `.await`。\n"
                    }]
                });
                return (
                    200,
                    serde_json::json!({
                        "id": "msg_e2e_01",
                        "content": [{
                            "type": "tool_use",
                            "id": "toolu_curate_01",
                            "name": "submit_result",
                            "input": tool_input
                        }]
                    })
                    .to_string(),
                );
            }
            (404, "{}".to_string())
        });

    // Save both HTTP API engines via Store API
    store
        .save_curator_engine_override(&CuratorEngineConfigInput {
            id: "api-deepseek-e2e".to_string(),
            label: "DeepSeek 测试".to_string(),
            protocol: "openai_api".to_string(),
            command: String::new(),
            base_url: openai_base,
            api_key: "sk-ds-e2e".to_string(),
            args: vec![],
            env: Default::default(),
            model: "deepseek-chat".to_string(),
            note: String::new(),
            enabled: true,
        })
        .unwrap();

    store
        .save_curator_engine_override(&CuratorEngineConfigInput {
            id: "api-anthropic-e2e".to_string(),
            label: "Anthropic 测试".to_string(),
            protocol: "anthropic_api".to_string(),
            command: String::new(),
            base_url: anthropic_base,
            api_key: "sk-ant-e2e-test".to_string(),
            args: vec![],
            env: Default::default(),
            model: "claude-sonnet-4-6".to_string(),
            note: String::new(),
            enabled: true,
        })
        .unwrap();

    // Configure symmetric dual model slots
    let settings = AutomationSettings {
        mode: "full_pipeline".to_string(),
        quality_engine_id: "api-anthropic-e2e".to_string(),
        quality_model: "claude-sonnet-4-6".to_string(),
        fast_engine_id: "api-deepseek-e2e".to_string(),
        fast_model: "deepseek-chat".to_string(),
        ..AutomationSettings::default()
    };
    store.save_automation_settings(&settings).unwrap();

    // Test connection discovery (/models) on OpenAI engine
    let conn_test = test_curator_engine(temp_dir.clone(), "api-deepseek-e2e").unwrap();
    assert!(conn_test.ok, "OpenAI connection test failed: {}", conn_test.message);
    assert_eq!(conn_test.available_models.len(), 2);

    // Test symmetric dual slots (real ping)
    let fast_slot_test = test_model_slot(temp_dir.clone(), "fast").unwrap();
    assert!(fast_slot_test.ok, "fast slot failed: {}", fast_slot_test.message);
    assert!(
        json_mode_400_hits.load(Ordering::SeqCst) >= 1,
        "should have triggered 400 fallback for response_format=json_object"
    );

    let quality_slot_test = test_model_slot(temp_dir.clone(), "quality").unwrap();
    assert!(
        quality_slot_test.ok,
        "quality slot failed: {}",
        quality_slot_test.message
    );
    assert!(
        anthropic_header_ok.load(Ordering::SeqCst) >= 1,
        "Anthropic headers x-api-key and anthropic-version must be sent"
    );

    // Step A: Fast model triage
    let triage_res = triage_pending_clues(temp_dir.clone(), None, None, None, None).unwrap();
    assert_eq!(triage_res.scanned_count, 2);
    assert_eq!(triage_res.kept_count, 1);
    assert_eq!(triage_res.dismissed_count, 1);

    let pending_after_triage = store.list_clues(Some("pending")).unwrap();
    assert_eq!(pending_after_triage.len(), 1);
    assert_eq!(pending_after_triage[0].id, high_clue.id);
    assert_eq!(pending_after_triage[0].triage_status, "keep");
    assert_eq!(pending_after_triage[0].triage_priority, 5);
    assert_eq!(pending_after_triage[0].related_note_id, seeded_note_id);
    assert_eq!(
        pending_after_triage[0].related_skill_slug,
        "rust-async-audit"
    );

    // Hallucinated IDs on dismissed clue must have been stripped to "" by whitelist check
    let dismissed_record = store.get_clue(&noise_clue.id).unwrap();
    assert_eq!(dismissed_record.related_note_id, "");
    assert_eq!(dismissed_record.related_skill_slug, "");

    // RSI health report must surface both fast-model note recurrence (with dual-pane metadata) & skill post_use_correction without bigram guessing
    let rsi_report = store.get_rsi_health_report().unwrap();
    let rec = rsi_report
        .recurring_pitfalls
        .iter()
        .find(|r| r.clue_id == high_clue.id && r.note_id == seeded_note_id)
        .expect("RSI report should surface fast-model related_note_id recurrence");
    assert_eq!(rec.clue_summary, high_clue.summary);
    assert_eq!(rec.clue_signal_kind, high_clue.signal_kind);
    assert_eq!(rec.clue_priority, 5);
    assert!(!rec.clue_created_at.is_empty());
    assert!(
        rec.clue_anchors.is_empty(),
        "generic entry basename src-tauri/src/lib.rs should be filtered from display anchors: {:?}",
        rec.clue_anchors
    );
    assert!(
        rec.note_trigger_hint
            .contains("编写 Tauri 后台任务读取共享状态时"),
        "note_trigger_hint should contain seeded trigger text: {}",
        rec.note_trigger_hint
    );
    assert!(
        rec.note_excerpt.contains("避免锁竞争阻塞主线程"),
        "note_excerpt should contain digest of note body: {}",
        rec.note_excerpt
    );
    assert!(
        rsi_report
            .skill_issues
            .iter()
            .any(|s| s.slug == "rust-async-audit"
                && s.issue_kind == "post_use_correction"
                && s.related_clue_id == high_clue.id),
        "RSI report should surface fast-model related_skill_slug issue: {:?}",
        rsi_report.skill_issues
    );

    // Dismissing note + skill recurrence persists across get_rsi_health_report()
    let extra_skill_dir = temp_dir.join("skills").join("skill-dismiss-check");
    std::fs::create_dir_all(&extra_skill_dir).unwrap();
    std::fs::write(
        extra_skill_dir.join("SKILL.md"),
        "---\nname: skill-dismiss-check\ndescription: \"验证数据库迁移与脚本部署校验\"\n---\n# Skill Dismiss Check\n",
    )
    .unwrap();
    let extra_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            title: "二次验证判定无关".to_string(),
            summary: "验证 dismiss_rsi_recurrence 持久化抑制".to_string(),
            snippet: None,
            anchors: vec!["src/main.ts".to_string()],
            signal_kind: Some("correction".to_string()),
            project_path: None,
        })
        .unwrap();
    store
        .apply_clue_triage_with_relations(
            &extra_clue.id,
            true,
            3,
            "重复踩坑复测",
            &seeded_note_id,
            "skill-dismiss-check",
        )
        .unwrap();
    let rsi_with_extra = store.get_rsi_health_report().unwrap();
    assert!(rsi_with_extra
        .recurring_pitfalls
        .iter()
        .any(|r| r.clue_id == extra_clue.id && r.note_id == seeded_note_id));
    assert!(rsi_with_extra
        .skill_issues
        .iter()
        .any(|s| s.slug == "skill-dismiss-check"
            && s.issue_kind == "post_use_correction"
            && s.related_clue_id == extra_clue.id));

    store
        .dismiss_rsi_recurrence(&extra_clue.id, &seeded_note_id)
        .unwrap();
    store
        .dismiss_rsi_recurrence(&extra_clue.id, "skill-dismiss-check")
        .unwrap();
    let rsi_after_dismiss = store.get_rsi_health_report().unwrap();
    assert!(!rsi_after_dismiss
        .recurring_pitfalls
        .iter()
        .any(|r| r.clue_id == extra_clue.id && r.note_id == seeded_note_id));
    assert!(!rsi_after_dismiss
        .skill_issues
        .iter()
        .any(|s| s.slug == "skill-dismiss-check"
            && s.issue_kind == "post_use_correction"
            && s.related_clue_id == extra_clue.id));
    store.dismiss_clue_by_user(&extra_clue.id).unwrap();

    // Step B: Restore dismissed clue works cleanly (safety net)
    let restored_clue = store.restore_clue(&noise_clue.id).unwrap();
    assert_eq!(restored_clue.status, "pending");
    assert_eq!(restored_clue.triage_status, "keep");
    assert_eq!(restored_clue.triage_priority, 4);
    let pending_after_restore = store.list_clues(Some("pending")).unwrap();
    assert_eq!(pending_after_restore.len(), 2);
    // High priority clue (P5) stays sorted first!
    assert_eq!(pending_after_restore[0].id, high_clue.id);
    let restored = pending_after_restore
        .iter()
        .find(|c| c.id == noise_clue.id)
        .unwrap();
    assert_eq!(restored.triage_status, "keep");

    // Step C: Quality model curates high-value clue into a real Proposal
    let curate_res = curate_clues_with_cli(
        temp_dir.clone(),
        Some(vec![high_clue.id.clone()]),
        None,
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(curate_res.created_proposal_count, 1);
    let proposals = store.list_proposals().unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].title, "Rust MutexGuard 严禁跨 await 持有");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_real_user_db_copy_schema_migration_if_present() {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return;
    };
    let real_sevo_dir = {
        let primary = PathBuf::from(&home).join(".sevo");
        if primary.join("sevo.db").exists() {
            primary
        } else {
            sevo_lib::agent_hub::user_home_dir().join(".sevo")
        }
    };
    let real_db = real_sevo_dir.join("sevo.db");
    if !real_db.exists() {
        return;
    }
    let temp_dir = std::env::temp_dir().join(format!(
        "sevo-real-db-copy-{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::copy(&real_db, temp_dir.join("sevo.db")).unwrap();

    let store = SevoStore::open(temp_dir.clone()).expect("open temp copy of real ~/.sevo/sevo.db");
    let _pending = store.list_clues(Some("pending")).unwrap();
    let settings = store.get_automation_settings().unwrap();
    let logs = store.list_automation_run_logs().unwrap();
    assert!(["manual", "triage_only", "full_pipeline"].contains(&settings.mode.as_str()));
    assert!(logs.len() <= 100);

    // Copy real managed skills (if present) into temp_dir and verify zero false-positive douyin-open-cli / tscli-workbench issues
    let real_skills = real_sevo_dir.join("skills");
    if real_skills.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&real_skills) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && p.join("SKILL.md").is_file() {
                    let dst = temp_dir.join("skills").join(entry.file_name());
                    let _ = std::fs::create_dir_all(&dst);
                    let _ = std::fs::copy(p.join("SKILL.md"), dst.join("SKILL.md"));
                }
            }
        }
        let report = store.get_rsi_health_report().unwrap();
        assert!(
            !report.skill_issues.iter().any(|i| {
                (i.slug == "douyin-open-cli" || i.slug == "tscli-workbench")
                    && (i.issue_kind == "stale_anchor" || i.issue_kind == "post_use_correction")
            }),
            "global CLI skills must not falsely trigger stale_anchor or post_use_correction against unrelated bound repos: {:?}",
            report.skill_issues
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}
