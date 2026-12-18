use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use sevo_lib::curator::{
    curate_clues_with_cli, run_autonomous_rsi_self_heal_pass, run_observation_audit_pass,
    self_heal_rsi_note, test_curator_engine, test_model_slot, triage_pending_clues,
};

static CURATOR_E2E_LOCK: Mutex<()> = Mutex::new(());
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
    let _curator_guard = CURATOR_E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

    // Seed three pending clues: one note-bound rule, one skill-bound workflow correction, one noisy status log
    let high_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            title: "Rust MutexGuard 不能跨 await 持有".to_string(),
            summary: "在 Tauri async_runtime::spawn 里，match store.lock() 的 Err 分支若包含 tokio::time::sleep().await，会触发 future cannot be sent between threads safely，必须先释放锁再 await。".to_string(),
            snippet: None,
            anchors: vec!["src-tauri/src/lib.rs".to_string()],
            signal_kind: Some("correction".to_string()),
            project_path: None,
            ..Default::default()
        })
        .unwrap();
    let skill_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            title: "rust-async-audit 执行检查前须先确认 Cargo.lock 同步".to_string(),
            summary: "按工作流排查 Tokio 异步任务时未先更新依赖树导致审计漏报。".to_string(),
            snippet: None,
            anchors: vec!["src-tauri/Cargo.toml".to_string()],
            signal_kind: Some("correction".to_string()),
            project_path: None,
            ..Default::default()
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
            ..Default::default()
        })
        .unwrap();

    let high_id_for_openai = high_clue.id.clone();
    let skill_id_for_openai = skill_clue.id.clone();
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
                            "related_skill_slug": ""
                        },
                        {
                            "clue_id": skill_id_for_openai,
                            "verdict": "keep",
                            "priority": 4,
                            "reason": "工作流 Skill 补步（模型误同时填 note_id 应被互斥剥离）",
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
        quality_slots: vec![sevo_lib::models::ModelSlotTarget {
            engine_id: "api-anthropic-e2e".to_string(),
            model: "claude-sonnet-4-6".to_string(),
            reasoning_effort: String::new(),
        }],
        fast_slots: vec![sevo_lib::models::ModelSlotTarget {
            engine_id: "api-deepseek-e2e".to_string(),
            model: "deepseek-chat".to_string(),
            reasoning_effort: String::new(),
        }],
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
    assert_eq!(triage_res.scanned_count, 3);
    assert_eq!(triage_res.kept_count, 2);
    assert_eq!(triage_res.dismissed_count, 1);

    let pending_after_triage = store.list_clues(Some("pending")).unwrap();
    assert_eq!(pending_after_triage.len(), 2);
    let triaged_high = pending_after_triage
        .iter()
        .find(|c| c.id == high_clue.id)
        .expect("high_clue kept");
    assert_eq!(triaged_high.triage_status, "keep");
    assert_eq!(triaged_high.triage_priority, 5);
    assert_eq!(triaged_high.related_note_id, seeded_note_id);
    assert_eq!(triaged_high.related_skill_slug, "");

    // Mutual exclusion: skill-routed clue must strip related_note_id even if fast model returned both
    let triaged_skill = pending_after_triage
        .iter()
        .find(|c| c.id == skill_clue.id)
        .expect("skill_clue kept");
    assert_eq!(triaged_skill.triage_status, "keep");
    assert_eq!(triaged_skill.triage_priority, 4);
    assert_eq!(triaged_skill.related_note_id, "");
    assert_eq!(triaged_skill.related_skill_slug, "rust-async-audit");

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
                && s.related_clue_id == skill_clue.id),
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
            ..Default::default()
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
    let rsi_with_extra = store.refresh_rsi_diagnostics().unwrap();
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
    assert_eq!(pending_after_restore.len(), 3);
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
fn test_e2e_stale_anchor_three_state_self_heal() {
    let _curator_guard = CURATOR_E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let suffix = format!(
        "{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    );
    let temp_dir = std::env::temp_dir().join(format!("sevo-e2e-stale-heal-{suffix}"));
    let repo_dir = std::env::temp_dir().join(format!("sevo-e2e-stale-repo-{suffix}"));
    let utils_dir = repo_dir.join("src").join("utils");
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::create_dir_all(&utils_dir).unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init"]);
    run_git(&["config", "user.name", "Sevo E2E"]);
    run_git(&["config", "user.email", "sevo-e2e@example.com"]);
    std::fs::write(
        utils_dir.join("utilities.ts"),
        "export function groupByKey<T>(items: T[]) { return items; }\n",
    )
    .unwrap();
    std::fs::write(
        repo_dir.join("src").join("index.ts"),
        "import { groupByKey } from './utils/utilities';\nexport const run = () => groupByKey([]);\n",
    )
    .unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "feat: add utilities helper"]);

    run_git(&["rm", "src/utils/utilities.ts"]);
    std::fs::create_dir_all(&utils_dir).unwrap();
    std::fs::write(
        utils_dir.join("collections.ts"),
        "export function groupByKey<T>(items: T[], key: keyof T) { return items; }\n",
    )
    .unwrap();
    std::fs::write(
        repo_dir.join("src").join("index.ts"),
        "import { groupByKey } from './utils/collections';\nexport const run = () => groupByKey([], 'id' as never);\n",
    )
    .unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "refactor: replace utilities with collections"]);

    let store = SevoStore::open(temp_dir.clone()).unwrap();
    store
        .add_project_path("Sevo", &repo_dir.to_string_lossy())
        .unwrap();

    let notes = store
        .import_markdown_files(
            "Sevo",
            vec![
                ImportFileInput {
                    filename: "stale-delete.md".to_string(),
                    content: "# 旧版兼容开关\n\n> 适用场景：排查旧版兼容开关时\n\n依赖 `src/utils/utilities.ts` 中的旧机制。\n".to_string(),
                },
                ImportFileInput {
                    filename: "stale-keep.md".to_string(),
                    content: "# 全局类型约束\n\n> 适用场景：编写严格类型校验时\n\n核心类型约束仍有效，历史曾放在 `src/utils/utilities.ts`。\n".to_string(),
                },
                ImportFileInput {
                    filename: "stale-update.md".to_string(),
                    content: "# 集合分组入口约定\n\n> 适用场景：调用 `groupByKey` 做数据分组时\n\n当前应从 `src/utils/utilities.ts` 引入 `groupByKey`，入口在 `src/index.ts`。\n".to_string(),
                },
            ],
        )
        .unwrap();
    let note_delete_id = notes[0].id.clone();
    let note_keep_id = notes[1].id.clone();
    let note_update_id = notes[2].id.clone();

    let initial_report = store.get_rsi_health_report().unwrap();
    assert_eq!(initial_report.stale_anchors.len(), 3);

    let (mock_base, _mock_handle) = spawn_mock_http_server(move |method, path_and_head, body| {
        let path = path_and_head.lines().next().unwrap_or("");
        if method == "POST" && path.ends_with("/messages") {
            assert!(
                body.contains("collections.ts") && body.contains("utilities.ts"),
                "stale_anchor prompt must include gathered git/repo evidence"
            );
            let tool_input = if body.contains("stale-delete") || body.contains("旧版兼容开关") {
                serde_json::json!({
                    "decision": "delete",
                    "title": "清理过时笔记：《旧版兼容开关》",
                    "trigger_hint": "",
                    "scene": "utilities.ts 与旧兼容机制已随重构删除",
                    "before_text": "",
                    "after_text": ""
                })
            } else if body.contains("stale-keep") || body.contains("全局类型约束") {
                serde_json::json!({
                    "decision": "keep",
                    "title": "",
                    "trigger_hint": "",
                    "scene": "缺失路径仅为历史背景提及，核心类型约束仍有效",
                    "before_text": "",
                    "after_text": ""
                })
            } else {
                serde_json::json!({
                    "decision": "update",
                    "title": "更新《集合分组入口约定》为 collections.ts",
                    "trigger_hint": "调用 groupByKey 进行数据分组时",
                    "scene": "utilities.ts 已重命名为 collections.ts 并新增 key 参数",
                    "before_text": "",
                    "after_text": "# 集合分组入口约定\n\n- 请从 `src/utils/collections.ts` 引入 `groupByKey(items, key)`，入口见 `src/index.ts`。\n"
                })
            };
            return (
                200,
                serde_json::json!({
                    "id": "msg_stale_heal",
                    "content": [{
                        "type": "tool_use",
                        "id": "toolu_stale_heal",
                        "name": "submit_result",
                        "input": tool_input
                    }]
                })
                .to_string(),
            );
        }
        (404, "{}".to_string())
    });

    store
        .save_curator_engine_override(&CuratorEngineConfigInput {
            id: "api-anthropic-stale-test".to_string(),
            label: "Anthropic Stale Test".to_string(),
            protocol: "anthropic_api".to_string(),
            command: String::new(),
            base_url: mock_base,
            api_key: "sk-ant-stale-test".to_string(),
            args: vec![],
            env: Default::default(),
            model: "claude-sonnet-4-6".to_string(),
            note: String::new(),
            enabled: true,
        })
        .unwrap();
    store
        .save_automation_settings(&AutomationSettings {
            mode: "full_pipeline".to_string(),
            quality_slots: vec![sevo_lib::models::ModelSlotTarget {
                engine_id: "api-anthropic-stale-test".to_string(),
                model: "claude-sonnet-4-6".to_string(),
                reasoning_effort: String::new(),
            }],
            ..AutomationSettings::default()
        })
        .unwrap();

    // 1. decision = "delete" -> kind == "清理" 待审提案
    let delete_res = self_heal_rsi_note(
        temp_dir.clone(),
        "stale_anchor",
        &note_delete_id,
        None,
        None,
    )
    .unwrap();
    assert_eq!(delete_res.action, "delete_proposed");
    assert!(!delete_res.proposal_id.is_empty());
    let proposals_after_delete = store.list_proposals().unwrap();
    assert_eq!(proposals_after_delete.len(), 1);
    assert_eq!(proposals_after_delete[0].kind, "清理");
    assert_eq!(proposals_after_delete[0].after_text, "");
    assert_eq!(proposals_after_delete[0].target_note_id, note_delete_id);

    // 2. decision = "keep" -> 无新增提案且 stale_anchors 中消失
    let keep_res = self_heal_rsi_note(
        temp_dir.clone(),
        "stale_anchor",
        &note_keep_id,
        None,
        None,
    )
    .unwrap();
    assert_eq!(keep_res.action, "still_valid");
    assert!(keep_res.proposal_id.is_empty());
    assert_eq!(store.list_proposals().unwrap().len(), 1);
    let report_after_keep = store.get_rsi_health_report().unwrap();
    assert!(
        !report_after_keep
            .stale_anchors
            .iter()
            .any(|item| item.note_id == note_keep_id),
        "keep decision must dismiss stale_anchor alert for note_keep_id"
    );

    // 3. decision = "update" -> kind == "修正" 待审提案
    let update_res = self_heal_rsi_note(
        temp_dir.clone(),
        "stale_anchor",
        &note_update_id,
        None,
        None,
    )
    .unwrap();
    assert_eq!(update_res.action, "updated");
    assert!(!update_res.proposal_id.is_empty());
    let proposals_after_update = store.list_proposals().unwrap();
    assert_eq!(proposals_after_update.len(), 2);
    let update_prop = proposals_after_update
        .iter()
        .find(|p| p.id == update_res.proposal_id)
        .unwrap();
    assert_eq!(update_prop.kind, "修正");
    assert!(update_prop.after_text.contains("src/utils/collections.ts"));

    let _ = std::fs::remove_dir_all(&temp_dir);
    let _ = std::fs::remove_dir_all(&repo_dir);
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
    assert!(["manual", "triage_only", "full_pipeline", "autonomous"].contains(&settings.mode.as_str()));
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

#[test]
fn test_autonomous_rsi_self_heal_pass_dedups_note_across_recurrence_and_dormant() {
    let _curator_guard = CURATOR_E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp_dir = std::env::temp_dir().join(format!(
        "sevo-self-heal-dedup-{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let store = SevoStore::open(temp_dir.clone()).unwrap();
    let seeded = store
        .import_markdown_files(
            "sevo",
            vec![ImportFileInput {
                filename: "dup-target.md".to_string(),
                content: "# 重复触发测试笔记\n\n> 适用场景：排查打包异常时\n\n保留旧规则。\n".to_string(),
            }],
        )
        .unwrap();
    let target_note_id = seeded[0].id.clone();

    let clue = store
        .drop_clue(DropClueInput {
            project: "sevo".to_string(),
            title: "打包脚本异常复发".to_string(),
            summary: "需要补充打包校验说明".to_string(),
            snippet: None,
            anchors: vec!["scripts/tauri-build.mjs".to_string()],
            signal_kind: Some("踩坑排障".to_string()),
            project_path: None,
            ..Default::default()
        })
        .unwrap();
    {
        let db = rusqlite::Connection::open(temp_dir.join("sevo.db")).unwrap();
        db.execute(
            "UPDATE notes SET exposed_count = 30, hit_count = 0 WHERE id = ?1",
            rusqlite::params![target_note_id],
        )
        .unwrap();
        db.execute(
            "UPDATE clues SET triage_status = 'keep', triage_priority = 5, triage_reason = '复发', related_note_id = ?1 WHERE id = ?2",
            rusqlite::params![target_note_id, clue.id],
        )
        .unwrap();
    }

    let report = store.get_rsi_health_report().unwrap();
    assert!(
        report.recurring_pitfalls.iter().any(|r| r.note_id == target_note_id),
        "note should appear in recurring_pitfalls"
    );
    assert!(
        report.funnel.pending_dormant_count == 1
            && store
                .list_pending_dormancy_candidates(10)
                .unwrap()
                .iter()
                .any(|d| d.note_id == target_note_id),
        "note should also enter pending dormancy candidates"
    );

    let (mock_base, _handle) = spawn_mock_http_server(|_method, _head, _body| {
        let tool_input = serde_json::json!({
            "decision": "update",
            "title": "补充《重复触发测试笔记》校验说明",
            "trigger_hint": "排查打包异常时",
            "scene": "补充打包校验步骤",
            "before_text": "",
            "after_text": "# 重复触发测试笔记\n\n> 适用场景：排查打包异常时\n\n- 保留旧规则。\n- 新增打包校验步骤。\n"
        });
        (
            200,
            serde_json::json!({
                "id": "msg_dedup_heal",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_dedup_heal",
                    "name": "submit_result",
                    "input": tool_input
                }]
            })
            .to_string(),
        )
    });

    store
        .save_curator_engine_override(&CuratorEngineConfigInput {
            id: "api-anthropic-dedup-test".to_string(),
            label: "Anthropic Dedup Test".to_string(),
            protocol: "anthropic_api".to_string(),
            command: String::new(),
            base_url: mock_base,
            api_key: "sk-ant-dedup-test".to_string(),
            args: vec![],
            env: Default::default(),
            model: "claude-sonnet-4-6".to_string(),
            note: String::new(),
            enabled: true,
        })
        .unwrap();
    store
        .save_automation_settings(&AutomationSettings {
            mode: "autonomous".to_string(),
            quality_slots: vec![sevo_lib::models::ModelSlotTarget {
                engine_id: "api-anthropic-dedup-test".to_string(),
                model: "claude-sonnet-4-6".to_string(),
                reasoning_effort: String::new(),
            }],
            ..AutomationSettings::default()
        })
        .unwrap();

    let res = run_autonomous_rsi_self_heal_pass(temp_dir.clone(), 2, 0, None).unwrap();
    assert_eq!(
        res.proposals_created, 1,
        "same note_id in both recurring_pitfalls and pending dormancy must only create 1 proposal in the same pass"
    );
    assert_eq!(res.silent_resolved_count, 0);
    assert_eq!(store.read_note(&target_note_id).unwrap().status, "active");
    let proposals = store.list_proposals().unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].kind, "修正");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_e2e_observation_regression_auto_rollback_and_unrelated_promotion() {
    let _curator_guard = CURATOR_E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp_dir = std::env::temp_dir().join(format!(
        "sevo-obs-rollback-e2e-{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let store = SevoStore::open(temp_dir.clone()).unwrap();

    // 1. Seed a note that will be auto-mutated (pinned + split_scope), and a second unrelated pinned note
    let bad_orig_content = "# 通用构建基线\n\n- 通用规范：构建前确认环境变量。\n";
    let bad_note = store
        .create_note("通用", "通用构建基线", bad_orig_content)
        .unwrap();
    store
        .update_note_trigger(&bad_note.id, "构建任意项目前查阅")
        .unwrap();

    let innocent_note = store
        .create_note(
            "通用",
            "无辜置顶规范",
            "# 无辜置顶规范\n\n- 提交代码前跑单测。\n",
        )
        .unwrap();

    // Auto-apply Proposal A: sets target_pinned = true AND creates split_scope note (introduces side effect)
    let bad_prop = store
        .submit_change(sevo_lib::models::SubmitChangeInput {
            project: "通用".to_string(),
            kind: "修正".to_string(),
            title: "误加置顶与错误拆分".to_string(),
            scene: "自动整理误判".to_string(),
            note_id: Some(bad_note.id.clone()),
            target_slug: None,
            before_text: Some(bad_orig_content.to_string()),
            after_text: "# 通用构建基线\n\n- 通用规范：构建前必须清空缓存。\n".to_string(),
            trigger_hint: Some("构建出错后查阅".to_string()),
            force_draft: Some(true),
            target_pinned: Some(true),
            split_note: Some(sevo_lib::models::SplitNotePayload {
                project: "Sevo".to_string(),
                title: "Sevo 错误拆分规则".to_string(),
                trigger_hint: "构建 Sevo 前查阅".to_string(),
                content: "# Sevo 错误拆分规则\n\n- 错误的构建命令。\n".to_string(),
            }),
            ..Default::default()
        })
        .unwrap()
        .proposal;
    store.approve_proposal_internal(&bad_prop.id, true).unwrap();

    // Auto-apply Proposal B on innocent_note (sets pinned = true)
    let innocent_prop = store
        .submit_change(sevo_lib::models::SubmitChangeInput {
            project: "通用".to_string(),
            kind: "修正".to_string(),
            title: "置顶无辜规范".to_string(),
            scene: "置顶高频规范".to_string(),
            note_id: Some(innocent_note.id.clone()),
            target_slug: None,
            before_text: None,
            after_text: "- 提交前跑 cargo test。".to_string(),
            trigger_hint: Some("提交代码前查阅".to_string()),
            force_draft: Some(true),
            target_pinned: Some(true),
            ..Default::default()
        })
        .unwrap()
        .proposal;
    store.approve_proposal_internal(&innocent_prop.id, true).unwrap();

    // Verify Proposal A mutated bad_note and created the split note
    let mutated_bad = store.read_note(&bad_note.id).unwrap();
    assert!(mutated_bad.pinned);
    assert!(mutated_bad.content.contains("清空缓存"));
    let split_created = store
        .search_notes(None, Some("personal"), Some("Sevo"))
        .unwrap()
        .into_iter()
        .find(|n| n.title == "Sevo 错误拆分规则")
        .expect("split note should exist after apply");

    // 2. Next coding session injects BOTH notes as pinned and hits a user correction clue caused by Proposal A
    store
        .record_session_note_pinned(
            "session-regression-1",
            "/ws/Sevo",
            &[bad_note.id.clone(), innocent_note.id.clone()],
        )
        .unwrap();
    let regression_clue = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            project_path: Some("/ws/Sevo".to_string()),
            signal_kind: Some("用户纠正".to_string()),
            title: "别再建议清空缓存了，导致全量重编极慢".to_string(),
            summary: "刚被注入的通用构建基线要求清空缓存，完全错误且拖慢编译。".to_string(),
            anchors: vec!["src-tauri/Cargo.toml".to_string()],
            snippet: None,
            session_id: Some("session-regression-1".to_string()),
        })
        .unwrap();

    // Seed pending proposals up to max_pending_proposals=1 to prove run_autonomous_rsi_self_heal_pass
    // STILL executes observation rollback BEFORE early-returning on full pending queue!
    let blocker_prop = store
        .submit_change(sevo_lib::models::SubmitChangeInput {
            project: "Sevo".to_string(),
            kind: "新增".to_string(),
            title: "占满待审队列的提案".to_string(),
            scene: "测试满队列仍能先执行回退".to_string(),
            note_id: None,
            target_slug: None,
            before_text: None,
            after_text: "# 占满待审队列的提案\n\n- 占位。\n".to_string(),
            trigger_hint: Some("占位测试时查阅".to_string()),
            force_draft: Some(true),
            ..Default::default()
        })
        .unwrap()
        .proposal;

    let bad_prop_id_for_mock = bad_prop.id.clone();
    let innocent_prop_id_for_mock = innocent_prop.id.clone();
    let (mock_base, _handle) = spawn_mock_http_server(move |_method, _head, body| {
        let tool_input = if body.contains(&bad_prop_id_for_mock) {
            serde_json::json!({
                "verdict": "rollback",
                "clue_disposition": "resolved_by_rollback",
                "reason": "误加清空缓存要求（引发编译变慢）"
            })
        } else if body.contains(&innocent_prop_id_for_mock) {
            serde_json::json!({
                "verdict": "unrelated",
                "clue_disposition": "re_curate",
                "reason": "仅作为置顶规范同场出现，与本次纠偏无关"
            })
        } else {
            serde_json::json!({
                "verdict": "unrelated",
                "clue_disposition": "re_curate",
                "reason": "无关"
            })
        };
        (
            200,
            serde_json::json!({
                "id": "msg_obs_audit",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_obs_audit",
                    "name": "submit_result",
                    "input": tool_input
                }]
            })
            .to_string(),
        )
    });

    store
        .save_curator_engine_override(&CuratorEngineConfigInput {
            id: "api-anthropic-obs-e2e".to_string(),
            label: "Anthropic Obs E2E".to_string(),
            protocol: "anthropic_api".to_string(),
            command: String::new(),
            base_url: mock_base,
            api_key: "sk-ant-obs-e2e".to_string(),
            args: vec![],
            env: Default::default(),
            model: "claude-sonnet-4-6".to_string(),
            note: String::new(),
            enabled: true,
        })
        .unwrap();
    store
        .save_automation_settings(&AutomationSettings {
            mode: "autonomous".to_string(),
            quality_slots: vec![sevo_lib::models::ModelSlotTarget {
                engine_id: "api-anthropic-obs-e2e".to_string(),
                model: "claude-sonnet-4-6".to_string(),
                reasoning_effort: String::new(),
            }],
            max_pending_proposals: 1,
            ..AutomationSettings::default()
        })
        .unwrap();

    let heal_res = run_autonomous_rsi_self_heal_pass(temp_dir.clone(), 4, 0, None).unwrap();
    assert_eq!(heal_res.auto_rolled_back_count, 1);
    assert_eq!(heal_res.proposals_created, 0, "pending queue is full so no new self-heal proposals");

    // Verify bad_note was 100% restored (content, pinned=false, trigger_hint, split note removed)
    let restored_bad = store.read_note(&bad_note.id).unwrap();
    assert_eq!(restored_bad.content, bad_orig_content);
    assert!(!restored_bad.pinned);
    assert_eq!(restored_bad.trigger_hint, "构建任意项目前查阅");
    assert!(
        store.read_note(&split_created.id).is_err(),
        "split derivative note must be deleted on auto-rollback"
    );

    // Verify proposal status, cleaned rollback_reason (no fullwidth parens), dismissal_feedback, and clue status
    let bad_after = store
        .list_proposals()
        .unwrap()
        .into_iter()
        .find(|p| p.id == bad_prop.id)
        .unwrap();
    assert_eq!(bad_after.status, "undone");
    assert_eq!(bad_after.observation_status, "auto_rolled_back");
    assert_eq!(bad_after.rollback_reason, "误加清空缓存要求 引发编译变慢");
    assert!(!bad_after.rollback_reason.contains('（'));

    let feedbacks = store.list_dismissal_feedback(10).unwrap();
    assert!(
        feedbacks.iter().any(|f| f.kind == "自动回退·修正" && f.title == bad_prop.title),
        "auto-rollback must write dismissal_feedback"
    );

    let updated_clue = store.get_clue(&regression_clue.id).unwrap();
    assert_eq!(updated_clue.status, "resolved");

    // Verify innocent_prop received obs_ignore pair, remains observing, and promotes to verified after 2 more sessions
    let dismissed = store.list_dismissed_rsi_pairs_pub();
    assert!(dismissed.contains(&format!("obs_ignore:{}:{}", innocent_prop.id, regression_clue.id)));
    let innocent_mid = store
        .list_proposals()
        .unwrap()
        .into_iter()
        .find(|p| p.id == innocent_prop.id)
        .unwrap();
    assert_eq!(innocent_mid.observation_status, "observing");
    assert_eq!(innocent_mid.observed_sessions, 1);

    store
        .record_session_note_read("session-obs-2", "/ws/Sevo", &innocent_note.id)
        .unwrap();
    store
        .record_session_note_pinned("session-obs-3", "/ws/Sevo", &[innocent_note.id.clone()])
        .unwrap();
    let (sum_final, _) = store.refresh_proposal_observations().unwrap();
    assert_eq!(sum_final.verified_count, 1);
    let innocent_final = store
        .list_proposals()
        .unwrap()
        .into_iter()
        .find(|p| p.id == innocent_prop.id)
        .unwrap();
    assert_eq!(innocent_final.observation_status, "verified");
    assert_eq!(innocent_final.observed_sessions, 3);

    store.dismiss_proposal(&blocker_prop.id).unwrap();

    // 3. Deterministic circuit-breaker fallback when NO quality engine is available:
    // Disable all available engines, require >= 2 distinct sessions with Condition A + post_hit_recurrence
    store.delete_curator_engine_override("api-anthropic-obs-e2e").unwrap();
    for eng in sevo_lib::curator::list_curator_engines(&store).unwrap() {
        if eng.available {
            store
                .save_curator_engine_override(&CuratorEngineConfigInput {
                    id: eng.id,
                    label: eng.label,
                    protocol: eng.protocol,
                    command: eng.command,
                    args: eng.args,
                    env: eng.env,
                    model: eng.model,
                    base_url: eng.base_url,
                    api_key: eng.api_key,
                    enabled: false,
                    note: eng.note,
                })
                .unwrap();
        }
    }
    assert!(sevo_lib::curator::resolve_quality_engine(&store, None).is_err());
    let cb_orig = "# 熔断测试笔记\n\n- 原始稳定规则。\n";
    let cb_note = store.create_note("Sevo", "熔断测试笔记", cb_orig).unwrap();
    let cb_prop = store
        .submit_change(sevo_lib::models::SubmitChangeInput {
            project: "Sevo".to_string(),
            kind: "修正".to_string(),
            title: "引入故障的自动修订".to_string(),
            scene: "测试无模型确定性熔断".to_string(),
            note_id: Some(cb_note.id.clone()),
            target_slug: None,
            before_text: Some(cb_orig.to_string()),
            after_text: "# 熔断测试笔记\n\n- 错误的强制规则。\n".to_string(),
            trigger_hint: None,
            force_draft: Some(true),
            ..Default::default()
        })
        .unwrap()
        .proposal;
    store.approve_proposal_internal(&cb_prop.id, true).unwrap();

    // Session 1 recurrence alone must NOT trigger deterministic fallback
    store
        .record_session_note_read("cb-sess-1", "/ws/Sevo", &cb_note.id)
        .unwrap();
    let cb_clue_1 = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            project_path: Some("/ws/Sevo".to_string()),
            signal_kind: Some("用户纠正".to_string()),
            title: "熔断复发1".to_string(),
            summary: "规则有误".to_string(),
            anchors: vec!["src-tauri/src/lib.rs".to_string()],
            snippet: None,
            session_id: Some("cb-sess-1".to_string()),
        })
        .unwrap();
    store
        .apply_clue_triage_with_relations(&cb_clue_1.id, true, 5, "复发", &cb_note.id, "")
        .unwrap();
    let audit_one = run_observation_audit_pass(temp_dir.clone(), 4, None).unwrap();
    assert_eq!(audit_one.rolled_back_count, 0);

    // Session 2 explicit recurrence triggers deterministic circuit-breaker rollback with re_curate
    store
        .record_session_note_read("cb-sess-2", "/ws/Sevo", &cb_note.id)
        .unwrap();
    let cb_clue_2 = store
        .drop_clue(DropClueInput {
            project: "Sevo".to_string(),
            project_path: Some("/ws/Sevo".to_string()),
            signal_kind: Some("用户纠正".to_string()),
            title: "熔断复发2".to_string(),
            summary: "再次踩坑，必须先回退再重提炼".to_string(),
            anchors: vec!["src-tauri/src/lib.rs".to_string()],
            snippet: None,
            session_id: Some("cb-sess-2".to_string()),
        })
        .unwrap();
    store
        .apply_clue_triage_with_relations(&cb_clue_2.id, true, 5, "再次复发", &cb_note.id, "")
        .unwrap();

    let audit_two = run_observation_audit_pass(temp_dir.clone(), 4, None).unwrap();
    assert_eq!(audit_two.rolled_back_count, 1);
    let cb_note_restored = store.read_note(&cb_note.id).unwrap();
    assert_eq!(cb_note_restored.content, cb_orig);
    let cb_prop_after = store
        .list_proposals()
        .unwrap()
        .into_iter()
        .find(|p| p.id == cb_prop.id)
        .unwrap();
    assert_eq!(cb_prop_after.observation_status, "auto_rolled_back");
    assert_eq!(store.get_clue(&cb_clue_2.id).unwrap().status, "pending");

    let _ = std::fs::remove_dir_all(&temp_dir);
}
