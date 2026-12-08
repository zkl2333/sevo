    use super::*;
    use super::signal_extract::*;
    use super::memory_diff::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use rusqlite::{params, Connection};
    use serde_json::json;
    use crate::store::{normalize_dir_path, SevoStore};

    static COLL_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(name: &str) -> Self {
            let id = COLL_TEST_SEQ.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "sevo-collector-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn test_project_classification_and_system_message_noise_filtering() {
        // Without explicit mappings or .git on disk, leaf non-generic folder name is used
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\app-mobile")),
            "app-mobile"
        );
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\backend-api")),
            "backend-api"
        );
        assert_eq!(
            classify_project(Some(r"E:\workspace\work\my-tool.code-workspace")),
            "my-tool"
        );
        assert_eq!(classify_project(Some(r"E:\workspace\work")), "通用");
        assert_eq!(classify_project(Some(r"E:\workspace")), "通用");
        assert_eq!(classify_project(None), "通用");

        // Pure system notification containing correction keywords must be filtered out
        assert!(clean_user_message("<SYSTEM_MESSAGE>子任务状态不对，请不要用旧接口</SYSTEM_MESSAGE>").is_none());
        assert!(clean_user_message("[TSpace 子任务通知] 检查错了项，请忽略").is_none());

        // Real user message wrapped after <tspace-mode> must be unwrapped cleanly
        let wrapped = "<tspace-mode v=\"1\">不要用 Markdown 表格</tspace-mode>不对，日志字段写反了，应该是 pc_client_id";
        let cleaned = clean_user_message(wrapped).expect("wrapped real user text");
        assert_eq!(cleaned, "不对，日志字段写反了，应该是 pc_client_id");
        assert!(is_high_signal_user_directive(&cleaned));

        // TSpace mode header alone containing "不要用" with benign user text must NOT trigger correction
        let benign = "<tspace-mode v=\"1\">不要用 Markdown 表格</tspace-mode>请帮我看看今天有几个需求";
        let cleaned_benign = clean_user_message(benign).expect("benign user text");
        assert!(!is_high_signal_user_directive(&cleaned_benign));
    }

    #[test]
    fn test_four_sources_incremental_collection_dedup_and_anti_self_ingestion() {
        let tmp = TestTempDir::new("four-sources");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Explicitly bind two repos via generic project_mappings; leave others unmapped to verify fallback
        store
            .add_project_path("桌面端产品", r"E:\workspace\work\desktop-app")
            .expect("bind desktop-app");
        store
            .add_project_path("Sevo", r"E:\workspace\work\sevo")
            .expect("bind sevo");

        // ---------- 1. Antigravity fixture (with shared UUID for cross-source dedup + RUNNING tail + internal run) ----------
        let ag_root = tmp.path.join("antigravity");
        fs::create_dir_all(&ag_root).unwrap();
        let ag_db = ag_root.join("conversation_summaries.db");
        {
            let conn = Connection::open(&ag_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversation_summaries (
                    conversation_id TEXT PRIMARY KEY,
                    workspace_uris TEXT
                );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_summaries (conversation_id, workspace_uris) VALUES (?1, ?2)",
                params![
                    "shared-uuid-1001",
                    r#"["file:///E:/workspace/work/desktop-app"]"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_summaries (conversation_id, workspace_uris) VALUES (?1, ?2)",
                params![
                    "internal-uuid-9999",
                    r#"["file:///E:/workspace/work/sevo"]"#
                ],
            )
            .unwrap();
        }

        let ag_shared_log = ag_root
            .join("brain")
            .join("shared-uuid-1001")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(ag_shared_log.parent().unwrap()).unwrap();
        fs::write(
            &ag_shared_log,
            concat!(
                "{\"step_index\":0,\"source\":\"SYSTEM\",\"type\":\"SYSTEM_MESSAGE\",\"status\":\"DONE\",\"content\":\"<SYSTEM_MESSAGE>不对，系统自动通知不要用旧版</SYSTEM_MESSAGE>\"}\n",
                "{\"step_index\":1,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"不对，PC 端掉线日志字段搞混了，应该是 `pc_client_id`，在 `src/main/telemetry.ts` 里\"}\n",
                "{\"step_index\":2,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"确认已在 `src/main/telemetry.ts` 核实，PC 端固定上报 `pc_client_id`，移动端为 `mobile_device_id`。\"}\n",
                "{\"step_index\":3,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"RUNNING\",\"content\":\"不对，这条还在生成中不要提前推进游标\"}\n"
            ),
        )
        .unwrap();

        // Antigravity internal curator run must be completely skipped
        let ag_internal_log = ag_root
            .join("brain")
            .join("internal-uuid-9999")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(ag_internal_log.parent().unwrap()).unwrap();
        fs::write(
            &ag_internal_log,
            "{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"<!-- SEVO_EDITOR_INTERNAL_RUN -->\\n不对，这是内部总编自跑测试，严禁自吞\"}\n",
        )
        .unwrap();

        // ---------- 2. TSpace fixture (overlapping shared-uuid-1001 + exclusive chat-pi session) ----------
        let ts_root = tmp.path.join("tspace");
        fs::create_dir_all(ts_root.join("workspaces").join("ws-mobile")).unwrap();
        fs::write(
            ts_root.join("workspaces").join("ws-mobile").join("workspace.json"),
            r#"{"project_path":"E:\\workspace\\work\\mobile-app","name":"mobile"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("sessions")).unwrap();
        // Overlapping session with same external_id = shared-uuid-1001
        fs::write(
            ts_root.join("sessions").join("chat-antigravity-dup.json"),
            r#"{"name":"chat-antigravity-dup","external_id":"shared-uuid-1001","cwd":"E:\\workspace\\work\\desktop-app"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-antigravity-dup")).unwrap();
        fs::write(
            ts_root.join("agent_threads").join("chat-antigravity-dup").join("snapshot.json"),
            r#"{"seq":5,"thread_id":"shared-uuid-1001","items":[
                {"type":"userMessage","text":"不对，PC 端掉线日志字段搞混了，应该是 `pc_client_id`，在 `src/main/telemetry.ts` 里","status":"completed"},
                {"type":"agentMessage","text":"确认已在 `src/main/telemetry.ts` 核实，PC 端固定上报 `pc_client_id`。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        // Exclusive TSpace chat-pi session with repeated tool errors then fix
        fs::write(
            ts_root.join("sessions").join("chat-pi-excl.json"),
            r#"{"name":"chat-pi-excl","workspace_id":"ws-mobile"}"#,
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-pi-excl")).unwrap();
        fs::write(
            ts_root.join("agent_threads").join("chat-pi-excl").join("snapshot.json"),
            r#"{"seq":10,"thread_id":"pi-thread-2002","items":[
                {"type":"userMessage","text":"排查移动端灰度打包报错","status":"completed"},
                {"type":"mcpToolCall","tool":"run_command","result":"gradle build failed: missing signing key","error":true,"status":"failed"},
                {"type":"mcpToolCall","tool":"run_command","result":"gradle build failed: wrong keystore alias","error":true,"status":"failed"},
                {"type":"mcpToolCall","tool":"run_command","result":"BUILD SUCCESSFUL","error":false,"status":"completed"},
                {"type":"agentMessage","text":"已修复打包问题，原因是 `android/app/build.gradle` 里的 keystore alias 写错，更新配置后编译通过，联系 13800138000 勿留明文。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        // ---------- 3. Codex fixture ----------
        let codex_root = tmp.path.join("codex");
        let codex_day = codex_root.join("sessions").join("2026").join("12").join("02");
        fs::create_dir_all(&codex_day).unwrap();
        let codex_rollout = codex_day.join("rollout-2026-12-02T10-00-00-codex-uuid-3003.jsonl");
        fs::write(
            &codex_rollout,
            concat!(
                "{\"timestamp\":\"2026-12-02T10:00:00Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{\"session_id\":\"codex-uuid-3003\",\"cwd\":\"E:\\\\workspace\\\\work\\\\order-service\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:01Z\",\"ordinal\":1,\"type\":\"world_state\",\"payload\":{\"huge\":\"ignored\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:02Z\",\"ordinal\":2,\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"type\":\"input_text\",\"text\":\"不要用系统提示词误判\"}]}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:03Z\",\"ordinal\":3,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c1\",\"output\":\"Process exited with code 1\\nTypeError in src/order/export.ts\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:04Z\",\"ordinal\":4,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c2\",\"output\":\"Process exited with code 1\\nTimeout in logs-east query\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:05Z\",\"ordinal\":5,\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"c3\",\"output\":\"Process exited with code 0\\nAll tests passed\"}}\n",
                "{\"timestamp\":\"2026-12-02T10:00:06Z\",\"ordinal\":6,\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"last_agent_message\":\"已修复 `src/order/export.ts` 导出超时，补齐 7 天分片范围后验证通过。\"}}\n"
            ),
        )
        .unwrap();

        // ---------- 4. Cursor fixture (globalStorage/state.vscdb with composerHeaders + cursorDiskKV _v=18 NAL) ----------
        let cursor_root = tmp.path.join("cursor");
        fs::create_dir_all(cursor_root.join("globalStorage")).unwrap();
        fs::create_dir_all(cursor_root.join("workspaceStorage").join("ws-hash-01")).unwrap();
        fs::write(
            cursor_root
                .join("workspaceStorage")
                .join("ws-hash-01")
                .join("workspace.json"),
            r#"{"folder":"file:///e%3A/workspace/work/sevo"}"#,
        )
        .unwrap();
        let cursor_db = cursor_root.join("globalStorage").join("state.vscdb");
        {
            let conn = Connection::open(&cursor_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE composerHeaders (
                    composerId TEXT PRIMARY KEY,
                    workspaceId TEXT,
                    createdAt INTEGER,
                    lastUpdatedAt INTEGER,
                    isArchived INTEGER,
                    isSubagent INTEGER,
                    recency INTEGER,
                    checkpointAt INTEGER,
                    value TEXT,
                    subagentTypeName TEXT
                );
                CREATE TABLE cursorDiskKV (
                    key TEXT UNIQUE ON CONFLICT REPLACE,
                    value BLOB
                );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    "comp-4004",
                    "ws-hash-01",
                    now_ms - 60_000,
                    now_ms - 10_000,
                    r#"{"name":"Cursor 排查会话"}"#
                ],
            )
            .unwrap();
            // Old composer > COLD_START_WINDOW_MS (14d) ago must be skipped on cold start
            conn.execute(
                "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    "comp-old-999",
                    "ws-hash-01",
                    now_ms - 21 * 24 * 3600 * 1000,
                    now_ms - 20 * 24 * 3600 * 1000,
                    r#"{"name":"陈旧历史会话"}"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-4004:b1",
                    format!(
                        r#"{{"type":1,"bubbleId":"b1","startedAtMs":{},"text":"不要用 LIKE 查 cursorDiskKV，应该用主键前缀范围索引 `src-tauri/src/collector.rs`"}}"#,
                        now_ms - 30_000
                    )
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-4004:b2",
                    format!(
                        r#"{{"type":2,"bubbleId":"b2","startedAtMs":{},"text":"已改为 B-tree 前缀范围查询 `key >= 'bubbleId:' || ?1 || ':'`，避免 1.97GB 全表扫描。"}}"#,
                        now_ms - 20_000
                    )
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params![
                    "bubbleId:comp-old-999:b1",
                    format!(
                        r#"{{"type":1,"bubbleId":"b1","startedAtMs":{},"text":"不对，这条是四天前的陈旧纠正"}}"#,
                        now_ms - 96 * 3600 * 1000
                    )
                ],
            )
            .unwrap();
        }

        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            antigravity_root: Some(ag_root),
            codex_root: Some(codex_root),
            cursor_root: Some(cursor_root),
            ..Default::default()
        };

        // First scan: should collect exactly 4 clues (1 antigravity, 1 codex, 1 cursor, 1 tspace exclusive)
        let first = scan_sessions_with_roots(&store, &roots, None, now_ms).expect("first scan");
        assert_eq!(first.total_added, 4, "stats: {:?}", first.sources);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 4);

        // Antigravity captured shared-uuid-1001 (mapped to 桌面端产品), TSpace duplicate was deduped
        let ag_clues: Vec<_> = clues.iter().filter(|c| c.source == "antigravity").collect();
        assert_eq!(ag_clues.len(), 1);
        assert_eq!(ag_clues[0].project, "桌面端产品");
        assert_eq!(ag_clues[0].signal_kind, "用户纠正");
        assert_eq!(
            ag_clues[0].canonical_thread_id.as_deref(),
            Some("shared-uuid-1001")
        );

        // TSpace captured exclusive chat-pi session (unmapped -> folder name mobile-app) without redacting snippet text
        let ts_clues: Vec<_> = clues.iter().filter(|c| c.source == "tspace").collect();
        assert_eq!(ts_clues.len(), 1);
        assert_eq!(ts_clues[0].project, "mobile-app");
        assert_eq!(ts_clues[0].signal_kind, "踩坑排障");
        assert!(ts_clues[0].snippet.contains("13800138000"));
        assert!(!ts_clues[0].snippet.contains("[REDACTED]"));

        // Codex captured order-service troubleshooting clue
        let codex_clues: Vec<_> = clues.iter().filter(|c| c.source == "codex").collect();
        assert_eq!(codex_clues.len(), 1);
        assert_eq!(codex_clues[0].project, "order-service");
        assert_eq!(codex_clues[0].signal_kind, "踩坑排障");

        // Cursor captured sevo -> Sevo (via explicit mapping) clue and skipped >48h old composer
        let cursor_clues: Vec<_> = clues.iter().filter(|c| c.source == "cursor").collect();
        assert_eq!(cursor_clues.len(), 1);
        assert_eq!(cursor_clues[0].project, "Sevo");
        assert_eq!(cursor_clues[0].signal_kind, "用户纠正");

        // Internal run clue must NEVER exist
        assert!(clues
            .iter()
            .all(|c| !c.snippet.contains("SEVO_EDITOR_INTERNAL_RUN")
                && !c.title.contains("内部总编自跑")));

        // Second scan with no file modifications must add 0 clues (idempotent cursors!)
        let second =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 5_000).expect("second scan");
        assert_eq!(second.total_added, 0);
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 4);
    }

    #[test]
    fn test_parent_cwd_resolves_child_repo_via_existing_anchor_paths() {
        let tmp = TestTempDir::new("parent-cwd-anchor");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Create a generic parent dir `work` containing two child Git repos
        let parent_work = tmp.path.join("work");
        let child_repo_a = parent_work.join("billing-engine");
        let child_repo_b = parent_work.join("payment-gateway");
        fs::create_dir_all(child_repo_a.join(".git")).unwrap();
        fs::create_dir_all(child_repo_a.join("src")).unwrap();
        let file_a = child_repo_a.join("src").join("invoice.rs");
        fs::write(&file_a, "pub fn calc() {}").unwrap();

        fs::create_dir_all(child_repo_b.join(".git")).unwrap();
        fs::create_dir_all(child_repo_b.join("src")).unwrap();
        let file_b = child_repo_b.join("src").join("checkout.ts");
        fs::write(&file_b, "export const pay = () => {}").unwrap();

        // Map child_repo_b explicitly; leave child_repo_a unmapped (Git auto-discovery)
        store
            .add_project_path("支付中心", &child_repo_b.to_string_lossy())
            .expect("bind payment-gateway");

        // Codex session opened at generic parent `.../work`, but conversation mentions real child files
        let codex_root = tmp.path.join("codex");
        let codex_day = codex_root.join("sessions").join("2026").join("12").join("02");
        fs::create_dir_all(&codex_day).unwrap();
        let parent_cwd_json = serde_json::to_string(&parent_work.to_string_lossy().to_string()).unwrap();
        let abs_file_b_json = file_b.to_string_lossy().replace('\\', "/");

        let rollout = codex_day.join("rollout-2026-12-02T11-00-00-parent-cwd.jsonl");
        fs::write(
            &rollout,
            format!(
                concat!(
                    "{{\"timestamp\":\"2026-12-02T11:00:00Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"parent-cwd-1\",\"cwd\":{cwd}}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:01Z\",\"ordinal\":1,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"不对，计费税率字段搞混了，看 `billing-engine/src/invoice.rs` 应该是 tax_cents\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:02Z\",\"ordinal\":2,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"已在 `billing-engine/src/invoice.rs` 核实，税额字段固定为 tax_cents。\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:03Z\",\"ordinal\":3,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"错了，支付回调签名校验在 `{file_b}` 里应该用 hmac_sha256\"}}]}}}}\n",
                    "{{\"timestamp\":\"2026-12-02T11:00:04Z\",\"ordinal\":4,\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"已确认 `{file_b}` 使用 hmac_sha256 验签。\"}}]}}}}\n"
                ),
                cwd = parent_cwd_json,
                file_b = abs_file_b_json,
            ),
        )
        .unwrap();

        let roots = CollectorRoots {
            tspace_root: None,
            antigravity_root: None,
            codex_root: Some(codex_root),
            cursor_root: None,
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex".to_string()]),
            now_ms,
        )
        .expect("scan codex");
        assert_eq!(res.total_added, 2);

        let clues = store.list_clues(Some("pending")).unwrap();
        let invoice_clue = clues
            .iter()
            .find(|c| c.snippet.contains("tax_cents"))
            .expect("billing clue");
        assert_eq!(invoice_clue.project, "billing-engine");

        let pay_clue = clues
            .iter()
            .find(|c| c.snippet.contains("hmac_sha256"))
            .expect("payment clue");
        assert_eq!(pay_clue.project, "支付中心");
    }

    #[test]
    fn test_fence_aware_markdown_splitter_and_sha256() {
        // FIPS 180-4 SHA-256 test vectors
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let md = r#"---
description: "Desktop client build guidelines"
globs: "src/**/*.ts"
alwaysApply: false
---
# Desktop Client Guide

## 构建命令

执行以下命令启动开发环境：

```bash
# 安装依赖
pnpm install
## 这不是标题，只是代码围栏里的注释
pnpm dev
```

~~~sh
# 另一种围栏里的注释也不应切分章节
pnpm test
~~~

## 调试约定

- 日志默认输出至本地 logs 目录
"#;

        let (meta, sections) = split_markdown_sections(md);
        assert_eq!(
            meta.description.as_deref(),
            Some("Desktop client build guidelines")
        );
        assert_eq!(meta.globs.as_deref(), Some("src/**/*.ts"));
        assert_eq!(meta.always_apply, Some(false));

        assert_eq!(
            sections.len(),
            2,
            "code fence comments must NOT split sections: {:?}",
            sections.iter().map(|s| &s.heading).collect::<Vec<_>>()
        );
        assert_eq!(sections[0].heading, "构建命令");
        assert!(sections[0].body.contains("# 安装依赖"));
        assert!(sections[0]
            .body
            .contains("## 这不是标题，只是代码围栏里的注释"));
        assert!(sections[0]
            .body
            .contains("# 另一种围栏里的注释也不应切分章节"));
        assert_eq!(sections[1].heading, "调试约定");
    }

    #[test]
    fn test_section_level_hash_diff_idempotency_and_partial_update() {
        let tmp = TestTempDir::new("hash-diff-idempotency");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let desktop_repo = tmp.path.join("desktop-client");
        fs::create_dir_all(&desktop_repo).unwrap();
        store
            .add_project_path("桌面客户端", &desktop_repo.to_string_lossy())
            .expect("bind desktop-client");

        // 1. Codex MEMORY.md (Task Group aggregation) + AGENTS.md (section hash-diff)
        // Also place redundant files (raw_memories.md, memory_summary.md, rollout_summaries/) to verify they are excluded
        let codex_root = tmp.path.join("codex");
        fs::create_dir_all(codex_root.join("memories").join("rollout_summaries")).unwrap();
        fs::write(
            codex_root.join("memories").join("raw_memories.md"),
            "# Raw Memories\n\n## Thread raw-1\n不应被重复采集的原始中间产物\n",
        )
        .unwrap();
        fs::write(
            codex_root.join("memories").join("memory_summary.md"),
            "## User Profile\n不应被重复采集的汇总镜像\n",
        )
        .unwrap();
        fs::write(
            codex_root
                .join("memories")
                .join("rollout_summaries")
                .join("2026-12-02-abc.md"),
            "## Task 1\n不应被重复采集的滚动摘要\n",
        )
        .unwrap();

        let desktop_cwd = desktop_repo.to_string_lossy().to_string();
        let memory_md_path = codex_root.join("memories").join("MEMORY.md");
        fs::write(
            &memory_md_path,
            format!(
                r#"# Task Group: {desktop_cwd} / IPC 通道调试

桌面端主进程与渲染进程通信变更记录。

## Task 1: 修复 preload 声明

### rollout_summary_files
- rollout_summaries/2026-12-02-abc.md

### keywords
- ipc, preload, desktop-client

## User preferences
- 修改 IPC 后同步更新 `src/preload/index.ts` 类型声明

## Reusable knowledge
- 主进程处理器统一注册在 `src/main/ipc.ts`

## Failures and how to do differently
- 忘记重新编译 preload 会导致渲染层拿到 undefined

# Task Group: global / 通用代码评审偏好

## User preferences
- 结论优先给出具体文件路径与命令

## Reusable knowledge
- 变更前先跑 `cargo check --bins`
"#
            ),
        )
        .unwrap();

        let agents_md_path = codex_root.join("AGENTS.md");
        fs::write(
            &agents_md_path,
            r#"## 构建习惯
- 修改 Rust 后端后先运行 `cargo test`

## 响应风格
- 保持表达简洁平实，直接给出核心结论

## 目录约定
- 临时脚本统一放在 scratch 目录，不污染仓库根目录
"#,
        )
        .unwrap();

        // 2. TSpace bots.json (memory + memory_pages + memory-history.jsonl rev) + ignored contexts/chat-*.md
        let tspace_root = tmp.path.join("tspace");
        let bots_dir = tspace_root.join("bots");
        fs::create_dir_all(bots_dir.join("bot-alpha")).unwrap();
        fs::create_dir_all(bots_dir.join("contexts")).unwrap();
        fs::write(
            bots_dir.join("contexts").join("chat-snapshot.md"),
            "## Bot 记忆\n运行时拼接快照绝不可采集\n",
        )
        .unwrap();
        fs::write(
            bots_dir.join("bot-alpha").join("memory-history.jsonl"),
            "{\"rev\":1,\"op\":\"append\",\"text\":\"旧版本已覆盖内容\"}\n{\"rev\":7,\"op\":\"replace_line\",\"text\":\"最新行\"}\n",
        )
        .unwrap();
        fs::write(
            bots_dir.join("bots.json"),
            serde_json::to_string_pretty(&json!({
                "version": 1,
                "bots": [
                    {
                        "id": "bot-alpha",
                        "name": "研发助手",
                        "cwd": desktop_cwd,
                        "memory": "## 常用路径\n- 桌面端入口在 `src/main/index.ts`\n",
                        "memory_pages": {
                            "release": "## 发版核查\n- 发布前先检查版本号与更新日志\n"
                        }
                    },
                    {
                        "id": "bot-empty",
                        "name": "空白助手",
                        "memory": "",
                        "memory_pages": null
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        // 3. Cursor ItemTable (aicontext.personalContext + cursor/pendingMemories)
        let cursor_root = tmp.path.join("cursor");
        fs::create_dir_all(cursor_root.join("globalStorage")).unwrap();
        let cursor_db = cursor_root.join("globalStorage").join("state.vscdb");
        {
            let conn = Connection::open(&cursor_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB);
                 CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "aicontext.personalContext",
                    "请始终使用中文交流，并优先执行最小改动验证。"
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "cursor/pendingMemories",
                    r#"[{"id":"pm-1","title":"偏好 pnpm","memory":"前端仓库统一使用 pnpm 管理依赖，不混用 npm lockfile","requestId":"r1","composerId":"c1","timestamp":1764700000000}]"#
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                params!["secret://token", "不应读取敏感键"],
            )
            .unwrap();
        }

        let roots = CollectorRoots {
            codex_root: Some(codex_root.clone()),
            tspace_root: Some(tspace_root),
            cursor_root: Some(cursor_root),
            ..Default::default()
        };

        // First scan:
        // - codex_memory: 2 Task Groups + 3 AGENTS.md sections = 5
        // - tspace_memory: 1 memory section + 1 memory_page section = 2
        // - cursor_and_repo_rules: 1 personalContext + 1 pendingMemory = 2
        let scan1 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "tspace_memory".to_string(),
                "cursor_and_repo_rules".to_string(),
            ]),
            now_ms,
        )
        .expect("first memory scan");
        assert_eq!(scan1.total_added, 9, "stats: {:?}", scan1.sources);

        let clues1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues1.len(), 9);
        assert!(clues1.iter().all(|c| c.signal_kind == "外部记忆"));
        // Verify excluded redundant / snapshot files never leaked into clues
        assert!(clues1.iter().all(|c| !c.snippet.contains("原始中间产物")
            && !c.snippet.contains("汇总镜像")
            && !c.snippet.contains("滚动摘要")
            && !c.snippet.contains("运行时拼接快照")
            && !c.snippet.contains("旧版本已覆盖内容")
            && !c.snippet.contains("不应读取敏感键")));
        // Verify Task Group project classification & skipped rollout_summary_files/keywords
        let desktop_group_clue = clues1
            .iter()
            .find(|c| c.source == "codex_memory" && c.title.contains("IPC 通道调试"))
            .expect("codex desktop task group clue");
        assert_eq!(desktop_group_clue.project, "桌面客户端");
        assert!(!desktop_group_clue.snippet.contains("rollout_summaries/"));
        assert!(!desktop_group_clue.snippet.contains("keywords"));
        // Verify TSpace bot history rev watermark recorded on cursor
        let bot_cursor = store
            .get_source_cursor("tspace_memory", "tspace:bot:bot-alpha")
            .unwrap()
            .expect("tspace bot cursor");
        assert_eq!(bot_cursor.last_seq, 7);

        // Second scan with NO modifications -> strictly 0 added (idempotent!)
        let scan2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "tspace_memory".to_string(),
                "cursor_and_repo_rules".to_string(),
            ]),
            now_ms + 5_000,
        )
        .expect("second memory scan");
        assert_eq!(scan2.total_added, 0, "second scan stats: {:?}", scan2.sources);

        // Third scan: modify ONLY 1 section ("响应风格") in AGENTS.md -> must emit ONLY that 1 section!
        fs::write(
            &agents_md_path,
            r#"## 构建习惯
- 修改 Rust 后端后先运行 `cargo test`

## 响应风格
- 保持表达简洁平实，结论附带验证命令与结果

## 目录约定
- 临时脚本统一放在 scratch 目录，不污染仓库根目录
"#,
        )
        .unwrap();

        let scan3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("third memory scan after 1-section edit");
        assert_eq!(scan3.total_added, 1, "only modified section should emit: {:?}", scan3.sources);

        let clues3 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues3.len(), 9);
        let updated_clue = &clues3[0];
        assert!(updated_clue.title.contains("响应风格"));
        assert!(updated_clue.title.contains("更新"));
        assert!(updated_clue.snippet.contains("[内容哈希变更]"));
        assert!(updated_clue.snippet.contains("[本次新增/变更条目]"));
        assert!(updated_clue.snippet.contains("结论附带验证命令与结果"));
        let dismissed3 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed3.len(), 1);
        assert_eq!(dismissed3[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // Fourth scan with no further changes -> 0 added
        let scan4 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 15_000,
        )
        .expect("fourth memory scan");
        assert_eq!(scan4.total_added, 0);
    }

    #[test]
    fn test_cross_harness_identical_section_dedup_ignores_html_comments() {
        let tmp = TestTempDir::new("cross-harness-dedup");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let codex_root = tmp.path.join("codex");
        let claude_root = tmp.path.join("claude");
        let gemini_root = tmp.path.join("gemini");
        let opencode_root = tmp.path.join("opencode");
        fs::create_dir_all(&codex_root).unwrap();
        fs::create_dir_all(&claude_root).unwrap();
        fs::create_dir_all(&gemini_root).unwrap();
        fs::create_dir_all(&opencode_root).unwrap();

        // Identical CodeGraph section across 4 harnesses with different HTML comments and blank lines
        fs::write(
            codex_root.join("AGENTS.md"),
            "<!-- CODEGRAPH_START -->\n## CodeGraph\n\nIn repositories indexed by CodeGraph, call codegraph explore first.\n<!-- CODEGRAPH_END -->\n\n## Codex 独有偏好\n- 终端命令优先使用非交互参数\n",
        )
        .unwrap();
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore first.\n\n## Claude 独有偏好\n- 每次修改后检查未使用的导入\n",
        )
        .unwrap();
        fs::write(
            gemini_root.join("GEMINI.md"),
            "<!-- CODEGRAPH_START -->\n## CodeGraph\n\nIn repositories indexed by CodeGraph, call codegraph explore first.\n\n<!-- CODEGRAPH_END -->\n",
        )
        .unwrap();
        fs::write(
            opencode_root.join("AGENTS.md"),
            "<!-- context7 -->\n<!-- From: global-template -->\n## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore first.\n",
        )
        .unwrap();

        let roots = CollectorRoots {
            codex_root: Some(codex_root),
            claude_root: Some(claude_root.clone()),
            gemini_root: Some(gemini_root),
            opencode_root: Some(opencode_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "claude_memory".to_string(),
                "gemini_memory".to_string(),
                "opencode_memory".to_string(),
            ]),
            now_ms,
        )
        .expect("cross-harness scan");

        // 1 shared CodeGraph + 1 Codex unique + 1 Claude unique = 3 total!
        assert_eq!(res.total_added, 3, "stats: {:?}", res.sources);
        let clues = store.list_clues(Some("pending")).unwrap();
        let cg_clues: Vec<_> = clues
            .iter()
            .filter(|c| c.title.contains("CodeGraph"))
            .collect();
        assert_eq!(cg_clues.len(), 1, "CodeGraph must only be ingested once across all 4 harnesses");
        assert_eq!(cg_clues[0].source, "codex_memory");
        assert_eq!(cg_clues[0].project, "通用");

        // Re-scan must add 0
        let res2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&[
                "codex_memory".to_string(),
                "claude_memory".to_string(),
                "gemini_memory".to_string(),
                "opencode_memory".to_string(),
            ]),
            now_ms + 5_000,
        )
        .expect("rescan");
        assert_eq!(res2.total_added, 0);

        // Updating CodeGraph in claude_root produces 1 updated clue
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## CodeGraph\nIn repositories indexed by CodeGraph, call codegraph explore before grep or find.\n\n## Claude 独有偏好\n- 每次修改后检查未使用的导入\n",
        )
        .unwrap();
        let res3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["claude_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("update scan");
        assert_eq!(res3.total_added, 1);
    }

    #[test]
    fn test_repo_rules_pointers_dangling_symlink_and_anti_feedback_guardrails() {
        let tmp = TestTempDir::new("repo-rules-guardrails");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        // Direct unit check on pointer detection
        assert!(is_pointer_only_markdown("@AGENTS.md"));
        assert!(is_pointer_only_markdown("  @./AGENTS.md \n"));
        assert!(is_pointer_only_markdown("E:/workspace/work/desktop-client/AGENTS.md"));
        assert!(is_pointer_only_markdown("D:\\workspace\\mobile-app\\AGENTS.md"));
        assert!(is_pointer_only_markdown("../AGENTS.md"));
        assert!(is_pointer_only_markdown("   \n  "));
        assert!(!is_pointer_only_markdown(
            "请先阅读 AGENTS.md 再开始修改代码"
        ));
        assert!(!is_pointer_only_markdown(
            "## 规则\n- 参考 AGENTS.md\n"
        ));

        // Build a bound repo with valid rules + pointers + worktree copy + .sevo-managed.json + internal marker + dangling symlink
        let repo = tmp.path.join("desktop-client");
        fs::create_dir_all(&repo).unwrap();
        fs::write(
            repo.join("AGENTS.md"),
            "# Desktop Client\n\n## 打包校验\n```bash\n# 编译前检查\npnpm build\n```\n",
        )
        .unwrap();
        // Single-line @AGENTS.md pointer must be skipped
        fs::write(repo.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();

        // Git textified symlink path in subdir must be skipped
        fs::create_dir_all(repo.join("packages").join("ptr")).unwrap();
        fs::write(
            repo.join("packages").join("ptr").join("CLAUDE.md"),
            "E:/workspace/work/desktop-client/AGENTS.md\n",
        )
        .unwrap();

        // Independent CLAUDE.md in subdir must be ingested
        fs::create_dir_all(repo.join("packages").join("renderer")).unwrap();
        fs::write(
            repo.join("packages").join("renderer").join("CLAUDE.md"),
            "## 渲染层规范\n- 状态管理模块统一位于 `src/renderer/store`\n",
        )
        .unwrap();

        // .cursor/rules/*.mdc with YAML frontmatter must be ingested
        fs::create_dir_all(repo.join(".cursor").join("rules")).unwrap();
        fs::write(
            repo.join(".cursor").join("rules").join("ipc-style.mdc"),
            "---\ndescription: \"IPC 命名规范\"\nglobs: \"src/ipc/**/*.ts\"\nalwaysApply: false\n---\n## 命名约定\n- 所有 IPC 事件名使用小写短横线分隔\n",
        )
        .unwrap();

        // .claude/worktrees copy must be skipped
        fs::create_dir_all(repo.join(".claude").join("worktrees").join("wt-1")).unwrap();
        fs::write(
            repo.join(".claude")
                .join("worktrees")
                .join("wt-1")
                .join("AGENTS.md"),
            "## Worktree 副本\n- 这条来自 worktree 副本不应被采集\n",
        )
        .unwrap();

        // Directory with .sevo-managed.json must be unconditionally skipped
        fs::create_dir_all(repo.join("managed-export")).unwrap();
        fs::write(
            repo.join("managed-export").join(".sevo-managed.json"),
            r#"{"managedBy":"sevo","project":"桌面客户端"}"#,
        )
        .unwrap();
        fs::write(
            repo.join("managed-export").join("AGENTS.md"),
            "## Sevo 托管输出\n- 严禁回流采集\n",
        )
        .unwrap();

        // skills/sevo-* directory must be skipped
        fs::create_dir_all(repo.join("skills").join("sevo-desktop-client")).unwrap();
        fs::write(
            repo.join("skills")
                .join("sevo-desktop-client")
                .join("AGENTS.md"),
            "## 技能同步副本\n- 严禁回流采集\n",
        )
        .unwrap();

        // File with SEVO_EDITOR_INTERNAL_RUN must be skipped
        fs::create_dir_all(repo.join("internal-dir")).unwrap();
        fs::write(
            repo.join("internal-dir").join("AGENTS.md"),
            "<!-- SEVO_EDITOR_INTERNAL_RUN -->\n## 内部整理\n- 绝不应采集\n",
        )
        .unwrap();

        // Dangling symlink test (try real OS symlink if permitted; always verify safe resolver on missing path)
        let dangling_dir = repo.join("packages").join("dangling");
        fs::create_dir_all(&dangling_dir).unwrap();
        let dangling_link = dangling_dir.join("CLAUDE.md");
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(
            repo.join("non-existent-target").join("AGENTS.md"),
            &dangling_link,
        );
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(
            repo.join("non-existent-target").join("AGENTS.md"),
            &dangling_link,
        );
        assert!(resolve_rule_file_safely(&dangling_link).is_none());

        store
            .add_project_path("桌面客户端", &repo.to_string_lossy())
            .expect("bind repo");

        let roots = CollectorRoots::default();
        // Bound repository alone without Cursor state.vscdb must NOT mark cursor_and_repo_rules detected
        let state_without_cursor = build_ingest_state(&store, &roots).expect("ingest state");
        assert!(
            !state_without_cursor
                .sources
                .iter()
                .find(|s| s.id == "cursor_and_repo_rules")
                .unwrap()
                .detected,
            "bound repo alone must not detect cursor_and_repo_rules"
        );

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["cursor_and_repo_rules".to_string()]),
            now_ms,
        )
        .expect("scan without cursor db");

        // Repository static AGENTS.md / CLAUDE.md / .cursor/rules/*.mdc must never produce clues
        assert_eq!(res.total_added, 0, "repo rules must be ignored: {:?}", res.sources);
        assert!(store.list_clues(Some("pending")).unwrap().is_empty());

        // Cursor state.vscdb personal memory must still be detected and ingested normally
        let cursor_root = tmp.path.join("cursor-user");
        let cursor_db_dir = cursor_root.join("globalStorage");
        fs::create_dir_all(&cursor_db_dir).unwrap();
        {
            let conn = Connection::open(cursor_db_dir.join("state.vscdb")).unwrap();
            conn.execute_batch(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                params![
                    "aicontext.personalContext",
                    "- 始终保留现有文档注释与类型约束，不擅自删除外部接口注释"
                ],
            )
            .unwrap();
        }
        let roots_with_cursor = CollectorRoots {
            cursor_root: Some(cursor_root),
            ..Default::default()
        };
        let state_with_cursor = build_ingest_state(&store, &roots_with_cursor).expect("state with cursor");
        assert!(
            state_with_cursor
                .sources
                .iter()
                .find(|s| s.id == "cursor_and_repo_rules")
                .unwrap()
                .detected
        );
        let res_cursor = scan_sessions_with_roots(
            &store,
            &roots_with_cursor,
            Some(&["cursor_and_repo_rules".to_string()]),
            now_ms + 1_000,
        )
        .expect("scan cursor memory");
        assert_eq!(res_cursor.total_added, 1, "stats: {:?}", res_cursor.sources);
        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 1);
        assert_eq!(clues[0].source, "cursor_and_repo_rules");
        assert!(clues[0].snippet.contains("始终保留现有文档注释"));
        assert!(clues.iter().all(|c| c.signal_kind != "仓库规则"));
    }

    #[test]
    fn test_ingest_state_and_toggle_source_skips_disabled_on_scan() {
        let tmp = TestTempDir::new("ingest-state-toggle");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        let now_ms = Local::now().timestamp_millis();

        let codex_root = tmp.path.join("codex");
        let claude_root = tmp.path.join("claude");
        let gemini_root = tmp.path.join("gemini");
        fs::create_dir_all(&codex_root).unwrap();
        fs::create_dir_all(&claude_root).unwrap();
        fs::create_dir_all(&gemini_root).unwrap();

        fs::write(
            codex_root.join("AGENTS.md"),
            "## Codex 专属规则\n- 使用非交互式构建参数\n",
        )
        .unwrap();
        fs::write(
            claude_root.join("CLAUDE.md"),
            "## Claude 专属规则\n- 保持模块边界清晰，避免跨层直接引用\n",
        )
        .unwrap();
        fs::write(
            gemini_root.join("GEMINI.md"),
            "## Gemini 专属规则\n- 修改接口类型后同步更新前端定义\n",
        )
        .unwrap();

        let roots = CollectorRoots {
            codex_root: Some(codex_root),
            claude_root: Some(claude_root),
            gemini_root: Some(gemini_root),
            ..Default::default()
        };

        // 1. Default ingest state has 14 sources (7 session + 7 memory), all enabled
        let initial = build_ingest_state(&store, &roots).expect("initial ingest state");
        assert_eq!(initial.sources.len(), 14);
        assert_eq!(
            initial
                .sources
                .iter()
                .filter(|s| s.category == "session")
                .count(),
            7
        );
        assert_eq!(
            initial
                .sources
                .iter()
                .filter(|s| s.category == "memory")
                .count(),
            7
        );
        assert!(initial.sources.iter().all(|s| s.enabled));
        assert!(initial
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .detected);
        assert!(!initial
            .sources
            .iter()
            .find(|s| s.id == "tspace")
            .unwrap()
            .detected);

        // 2. Unknown source toggle must fail cleanly
        assert!(toggle_ingest_source_with_roots(&store, &roots, "unknown_src", false).is_err());

        // 3. Disable codex_memory and gemini_memory
        let after_disable =
            toggle_ingest_source_with_roots(&store, &roots, "codex_memory", false)
                .expect("disable codex_memory");
        assert!(!after_disable
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .enabled);
        let after_disable2 =
            toggle_ingest_source_with_roots(&store, &roots, "gemini_memory", false)
                .expect("disable gemini_memory");
        assert!(!after_disable2
            .sources
            .iter()
            .find(|s| s.id == "gemini_memory")
            .unwrap()
            .enabled);

        // 4. Persistence across store reopen
        drop(store);
        let reopened = SevoStore::open(data_dir).expect("reopen store");
        let persisted = build_ingest_state(&reopened, &roots).expect("persisted state");
        assert!(!persisted
            .sources
            .iter()
            .find(|s| s.id == "codex_memory")
            .unwrap()
            .enabled);
        assert!(!persisted
            .sources
            .iter()
            .find(|s| s.id == "gemini_memory")
            .unwrap()
            .enabled);
        assert!(persisted
            .sources
            .iter()
            .find(|s| s.id == "claude_memory")
            .unwrap()
            .enabled);

        // 5. Auto scan (sources = None) skips disabled sources and scans only enabled ones
        let scan_res = scan_sessions_with_roots(&reopened, &roots, None, now_ms).expect("auto scan");
        assert_eq!(scan_res.total_added, 1, "stats: {:?}", scan_res.sources);
        assert!(scan_res.sources.iter().all(|s| s.source != "codex_memory" && s.source != "gemini_memory"));
        assert!(scan_res.sources.iter().any(|s| s.source == "claude_memory" && s.added_clues == 1));

        let post_scan_state = build_ingest_state(&reopened, &roots).expect("post scan state");
        assert!(!post_scan_state.last_scanned_at.is_empty());
        assert_eq!(
            post_scan_state
                .sources
                .iter()
                .find(|s| s.id == "claude_memory")
                .unwrap()
                .captured_count,
            1
        );
        assert_eq!(
            post_scan_state
                .sources
                .iter()
                .find(|s| s.id == "codex_memory")
                .unwrap()
                .captured_count,
            0
        );

        // 6. Explicit single-source scan still works on demand
        let targeted = scan_sessions_with_roots(
            &reopened,
            &roots,
            Some(&["codex_memory".to_string()]),
            now_ms + 1_000,
        )
        .expect("targeted codex_memory scan");
        assert_eq!(targeted.total_added, 1);
        assert_eq!(targeted.sources.len(), 1);
        assert_eq!(targeted.sources[0].source, "codex_memory");

        // 7. Re-enable gemini_memory and run auto scan
        toggle_ingest_source_with_roots(&reopened, &roots, "gemini_memory", true)
            .expect("re-enable gemini_memory");
        let scan_after_enable =
            scan_sessions_with_roots(&reopened, &roots, None, now_ms + 2_000)
                .expect("scan after re-enable");
        assert_eq!(scan_after_enable.total_added, 1);
        assert!(scan_after_enable
            .sources
            .iter()
            .any(|s| s.source == "gemini_memory" && s.added_clues == 1));
    }

    #[test]
    fn test_codex_json_exit_code_and_zcode_session_and_memory_collection() {
        // 1. Codex new JSON exit_code format (including multi-item array with first 0 then 1)
        assert!(has_nonzero_exit_code(
            r#"[{"status":"fulfilled","value":{"exit_code":0}},{"status":"fulfilled","value":{"exit_code":1}}]"#
        ));
        assert!(!has_nonzero_exit_code(
            r#"{"chunk_id":"abc","exit_code":0,"output":"ok"}"#
        ));
        assert!(has_nonzero_exit_code("Exit code: 2\nfailed"));

        // 2. ZCode SQLite session + project memory collection
        let tmp = TestTempDir::new("zcode-e2e");
        let data_dir = tmp.path.join("sevo-data");
        let zcode_root = tmp.path.join(".zcode");
        let db_path = zcode_root.join("cli").join("db").join("db.sqlite");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();

        let now_ms: i64 = 1_796_370_000_000;
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                parent_id TEXT,
                directory TEXT,
                path TEXT,
                owner_project_path TEXT,
                time_created INTEGER,
                time_updated INTEGER,
                time_deleted INTEGER
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                time_created INTEGER,
                data TEXT,
                sequence INTEGER
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                message_id TEXT,
                session_id TEXT,
                time_created INTEGER,
                data TEXT,
                sequence INTEGER
            );",
        )
        .unwrap();

        let repo_dir = tmp.path.join("my-zcode-app");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_dir_str = repo_dir.to_string_lossy().to_string();

        conn.execute(
            "INSERT INTO session (id, parent_id, directory, path, owner_project_path, time_created, time_updated, time_deleted)
             VALUES (?1, NULL, ?2, ?2, ?2, ?3, ?4, NULL)",
            params!["sess_demo_1", &repo_dir_str, now_ms - 10_000, now_ms - 1_000],
        )
        .unwrap();

        // Internal model-only user message (must be ignored even if containing correction keywords)
        conn.execute(
            "INSERT INTO message VALUES ('m0','sess_demo_1',?1,?2,0)",
            params![
                now_ms - 9_000,
                json!({"role":"user","metadata":{"visibility":"model-only","runtimeMessage":{"source":"skills_listing"}}}).to_string()
            ],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p0','m0','sess_demo_1',?1,?2,0)",
            params![now_ms - 9_000, json!({"type":"text","text":"不对，这是内部注入消息","synthetic":true}).to_string()],
        ).unwrap();

        // Real user message + 2 tool errors + recovery + assistant summary
        conn.execute(
            "INSERT INTO message VALUES ('m1','sess_demo_1',?1,?2,1)",
            params![now_ms - 8_000, json!({"role":"user","metadata":{"inputIntent":"chat"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p1','m1','sess_demo_1',?1,?2,0)",
            params![now_ms - 8_000, json!({"type":"text","text":"不对，不要用 fetch 直接请求后端，应该走 preload 代理 src/preload/api.ts"}).to_string()],
        ).unwrap();

        conn.execute(
            "INSERT INTO message VALUES ('m2','sess_demo_1',?1,?2,2)",
            params![now_ms - 7_000, json!({"role":"assistant"}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p2','m2','sess_demo_1',?1,?2,0)",
            params![now_ms - 7_000, json!({"type":"tool","tool":"Bash","state":{"status":"error","error":"ERR_CONNECTION_REFUSED on direct fetch"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p3','m2','sess_demo_1',?1,?2,1)",
            params![now_ms - 6_500, json!({"type":"tool","tool":"Bash","state":{"status":"error","error":"CORS blocked"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p4','m2','sess_demo_1',?1,?2,2)",
            params![now_ms - 6_000, json!({"type":"tool","tool":"Bash","state":{"status":"completed","output":"ok"}}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p5','m2','sess_demo_1',?1,?2,3)",
            params![now_ms - 5_500, json!({"type":"text","text":"已改为通过 src/preload/api.ts 走 IPC 代理请求，彻底解决跨域报错。"}).to_string()],
        ).unwrap();
        drop(conn);

        // ZCode project memory cards + MEMORY.md index (index must be skipped)
        let mem_dir = zcode_root
            .join("cli")
            .join("memories")
            .join("projects")
            .join("my-zcode-app-14501dd5ef6eebf6")
            .join("memory");
        fs::create_dir_all(&mem_dir).unwrap();
        fs::write(
            mem_dir.join("MEMORY.md"),
            "- [代理规则](proxy-rule.md) — 索引项\n",
        )
        .unwrap();
        fs::write(
            mem_dir.join("proxy-rule.md"),
            "---\nname: proxy-rule\ndescription: 前端代理规范\nmetadata:\n  type: project\n  originSessionId: sess_demo_1\n---\n\n## 背景\n\n渲染进程直连会触发 CORS 拦截。\n\n## 根因\n\nElectron 默认启用同源策略校验。\n\n## 命令\n\n所有接口请求统一通过 `src/preload/api.ts` 转发，禁止在渲染进程裸调 fetch。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        let roots = CollectorRoots {
            zcode_root: Some(zcode_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["zcode".to_string(), "zcode_memory".to_string()]),
            now_ms,
        )
        .expect("zcode scan");

        let zcode_stat = res.sources.iter().find(|s| s.source == "zcode").unwrap();
        let zmem_stat = res.sources.iter().find(|s| s.source == "zcode_memory").unwrap();
        assert!(zcode_stat.added_clues >= 1, "zcode_stat={:?}", zcode_stat);
        assert_eq!(zmem_stat.added_clues, 1, "zmem_stat={:?}", zmem_stat);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert!(clues.iter().all(|c| !c.title.contains("内部注入消息")));
        assert!(clues.iter().any(|c| c.source == "zcode" && c.project == "my-zcode-app"));
        let zmem_clues: Vec<_> = clues
            .iter()
            .filter(|c| c.source == "zcode_memory")
            .collect();
        assert_eq!(zmem_clues.len(), 1);
        assert_eq!(zmem_clues[0].project, "my-zcode-app");
        assert!(zmem_clues[0].snippet.contains("## 背景"));
        assert!(zmem_clues[0].snippet.contains("## 根因"));
        assert!(zmem_clues[0].snippet.contains("## 命令"));
    }

    fn make_raw_zstd_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::with_capacity(payload.len() + 9);
        // RFC 8878 Zstd magic number
        frame.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
        // Frame_Header_Descriptor = 0x00 (Single_Segment=0, no checksum, no dict, no FCS)
        frame.push(0x00);
        // Window_Descriptor = 0x00 (1 KB window)
        frame.push(0x00);
        // Block_Header (24-bit LE): Last_Block=1, Block_Type=0 (Raw), Block_Size=payload.len()
        let block_hdr: u32 = ((payload.len() as u32) << 3) | 1;
        frame.push((block_hdr & 0xFF) as u8);
        frame.push(((block_hdr >> 8) & 0xFF) as u8);
        frame.push(((block_hdr >> 16) & 0xFF) as u8);
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn test_dsh_multiframe_zstd_session_collection_and_filtering() {
        let tmp = TestTempDir::new("dsh-e2e");
        let data_dir = tmp.path.join("sevo-data");
        let dsh_root = tmp.path.join(".dsh");
        let repo_dir = tmp.path.join("my-dsh-app");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_dir_str = repo_dir.to_string_lossy().to_string();

        let sess_dir = dsh_root
            .join("sessions")
            .join("encoded-cwd")
            .join("019d0000-0000-7000-8000-000000000001");
        fs::create_dir_all(&sess_dir).unwrap();
        let sess_file = sess_dir.join("session.v4.jsonl.zstd");

        // Frame 1: session header + injected non-user messages (must be filtered) + real user correction
        let frame1_lines = [
            json!({
                "type": "session",
                "id": "019d0000-0000-7000-8000-000000000001",
                "cwd": &repo_dir_str,
                "createdAt": 1_796_369_990_000_i64,
                "version": 4,
                "agentPreset": "default"
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "agent-instructions" },
                    "content": [{ "type": "text", "text": "不对，不要用这个，这是系统注入的指令" }]
                }
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "skill-catalog" },
                    "content": [{ "type": "text", "text": "错了，这是技能目录注入" }]
                }
            })
            .to_string(),
            json!({
                "type": "user/message",
                "data": {
                    "role": "user",
                    "source": { "kind": "user" },
                    "content": [{ "type": "text", "text": "不对，不要用 npm install，这个项目统一用 pnpm install 管理 src/App.tsx 依赖" }]
                }
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";

        // Frame 2: 2 consecutive tool errors + recovery + assistant fix summary
        let frame2_lines = [
            json!({
                "type": "tool/call",
                "data": { "callId": "call_1", "name": "shell", "arguments": "{\"cmd\":\"cargo test\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_1",
                        "isError": true,
                        "content": [{ "type": "text", "text": "error[E0433]: failed to resolve in src/lib.rs" }]
                    },
                    "error": { "name": "ShellError", "code": "EXIT_1" }
                }
            })
            .to_string(),
            json!({
                "type": "tool/call",
                "data": { "callId": "call_2", "name": "shell", "arguments": "{\"cmd\":\"cargo test\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_2",
                        "isError": true,
                        "content": [{ "type": "text", "text": "missing feature flag in Cargo.toml" }]
                    }
                }
            })
            .to_string(),
            json!({
                "type": "tool/call",
                "data": { "callId": "call_3", "name": "shell", "arguments": "{\"cmd\":\"cargo test --all-features\"}" }
            })
            .to_string(),
            json!({
                "type": "tool/result",
                "data": {
                    "message": {
                        "role": "tool",
                        "toolCallId": "call_3",
                        "isError": false,
                        "content": [{ "type": "text", "text": "test result: ok. 12 passed" }]
                    }
                }
            })
            .to_string(),
            json!({
                "type": "assistant/message",
                "data": {
                    "message": {
                        "role": "assistant",
                        "content": [
                            { "type": "reasoning", "text": "internal thought" },
                            { "type": "text", "text": "已修复 Cargo.toml 特性开关问题，补充 --all-features 后全部测试通过。" }
                        ]
                    }
                }
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";

        let mut multi_frame = make_raw_zstd_frame(frame1_lines.as_bytes());
        multi_frame.extend_from_slice(&make_raw_zstd_frame(frame2_lines.as_bytes()));
        fs::write(&sess_file, &multi_frame).unwrap();

        let (file_mtime_ms, _) = file_mtime_and_size(&sess_file).unwrap();
        let now_ms = file_mtime_ms + 5_000;

        let store = SevoStore::open(data_dir).unwrap();
        let roots = CollectorRoots {
            dsh_root: Some(dsh_root),
            ..Default::default()
        };

        let res = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["dsh".to_string()]),
            now_ms,
        )
        .expect("dsh scan");
        let dsh_stat = res.sources.iter().find(|s| s.source == "dsh").unwrap();
        assert_eq!(dsh_stat.scanned_files, 1);
        assert_eq!(dsh_stat.added_clues, 2, "dsh_stat={:?}", dsh_stat);

        let clues = store.list_clues(Some("pending")).unwrap();
        assert!(clues.iter().all(|c| !c.title.contains("系统注入")));
        assert!(clues.iter().all(|c| !c.title.contains("技能目录")));
        assert!(clues.iter().any(|c| c.source == "dsh" && c.project == "my-dsh-app" && c.signal_kind == "用户纠正"));
        assert!(clues.iter().any(|c| c.source == "dsh" && c.project == "my-dsh-app" && c.signal_kind == "踩坑排障"));

        // Second scan without file change must be a no-op (incremental cursor hit)
        let res2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["dsh".to_string()]),
            now_ms + 1_000,
        )
        .expect("dsh rescan");
        assert_eq!(res2.total_added, 0);
        assert_eq!(res2.sources[0].scanned_files, 0);
    }

    #[test]
    fn test_decode_file_uri_and_wrapper_stripping_and_noise_filters() {
        // 1. decode_file_uri preserves leading '/' on macOS/Linux while stripping leading '/' before Windows drive
        assert_eq!(
            decode_file_uri("file:///Users/foo/repo/src/a.ts").as_deref(),
            Some(if cfg!(windows) {
                "\\Users\\foo\\repo\\src\\a.ts"
            } else {
                "/Users/foo/repo/src/a.ts"
            })
        );
        assert_eq!(
            decode_file_uri("file:///C:/work/repo/a.ts").as_deref(),
            Some(if cfg!(windows) {
                "C:\\work\\repo\\a.ts"
            } else {
                "C:/work/repo/a.ts"
            })
        );
        assert_eq!(
            decode_file_uri("file:///e%3A/workspace/work/sevo").as_deref(),
            Some(if cfg!(windows) {
                "e:\\workspace\\work\\sevo"
            } else {
                "e:/workspace/work/sevo"
            })
        );

        // 2. clean_user_message strips <USER_REQUEST> shell & <ADDITIONAL_METADATA> block while preserving real user content
        let wrapped_req = "<USER_REQUEST>\n<tspace-mode v=\"1\">可视化回复已开启</tspace-mode>不对，不要再把 iOS 仓库前缀丢掉了\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-05T00:08:40+08:00.\n</ADDITIONAL_METADATA>";
        let cleaned_req = clean_user_message(wrapped_req).expect("should keep real user request");
        assert_eq!(cleaned_req, "不对，不要再把 iOS 仓库前缀丢掉了");
        assert!(is_high_signal_user_directive(&cleaned_req));
        assert!(!cleaned_req.contains("<USER_REQUEST>"));
        assert!(!cleaned_req.contains("ADDITIONAL_METADATA"));

        // 3. Routine probe miss errors must NOT enter error_cluster
        let probe_turns = vec![
            TurnEvent::ToolError {
                tool: "read_file".to_string(),
                detail: "open /repo/missing.rs: No such file or directory".to_string(),
            },
            TurnEvent::ToolError {
                tool: "edit_file".to_string(),
                detail: "Failed to find target content in file".to_string(),
            },
            TurnEvent::ToolError {
                tool: "read_file".to_string(),
                detail: "Target content not found".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已定位正确文件路径，修复完成并验证通过。".to_string(),
            },
        ];
        let probe_signals = extract_signals_from_turns(&probe_turns);
        assert!(
            probe_signals.iter().all(|s| s.signal_kind != "踩坑排障"),
            "routine probe misses should not emit troubleshooting signal: {probe_signals:?}"
        );

        // 4. Unfinished progress replies must NOT emit troubleshooting signal prematurely
        let unfinished_turns = vec![
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "cargo test failed: lifetime mismatch".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "cargo check failed: borrowed value does not live long enough".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已初步定位问题，正在跑 cargo test 等待结果，稍后汇报。".to_string(),
            },
        ];
        let unfinished_signals = extract_signals_from_turns(&unfinished_turns);
        assert!(
            unfinished_signals.iter().all(|s| s.signal_kind != "踩坑排障"),
            "unfinished progress reply should not emit troubleshooting signal: {unfinished_signals:?}"
        );

        // Once the real root-cause resolution reply arrives, it DOES emit
        let mut resolved_turns = unfinished_turns;
        resolved_turns.push(TurnEvent::Assistant {
            text: "已修复生命周期问题，根因是 MutexGuard 跨越了 await 边界，改为提前 drop 锁后全部测试通过。".to_string(),
        });
        let resolved_signals = extract_signals_from_turns(&resolved_turns);
        assert!(
            resolved_signals.iter().any(|s| s.signal_kind == "踩坑排障"),
            "final resolved reply should emit troubleshooting signal"
        );
    }

    #[test]
    fn test_v060_idle_gate_high_signal_directive_and_session_capping() {
        let tmp = TestTempDir::new("v060-collector");
        let data_dir = tmp.path.join("sevo-data");
        let ts_root = tmp.path.join("tspace");
        let store = SevoStore::open(data_dir.clone()).expect("open store");

        // 1. High-signal user directive expansion + short pure question filter
        assert!(is_high_signal_user_directive("以后统一使用 pnpm，严禁再跑 npm install"));
        assert!(is_high_signal_user_directive("默认优先走本地缓存，避免重复查询"));
        assert!(is_high_signal_user_directive("这个弹窗文案看不懂，操作太不方便了"));
        assert!(is_high_signal_user_directive("Always prefer early return instead of deep nesting"));
        assert!(is_high_signal_user_directive("Never use unwrap in production handlers; must not panic"));
        assert!(is_high_signal_user_directive("为什么禁止使用 npm？"));
        assert!(!is_high_signal_user_directive("这个接口怎么调用？"));
        assert!(!is_high_signal_user_directive("现在跑完测试了吗"));
        assert!(!is_high_signal_user_directive("这是什么原因呢"));
        assert!(!is_high_signal_user_directive("where is config?"));

        // 2. Troubleshooting machine: 2-error without anchored root cause is skipped;
        //    multiple clusters in one session are capped at <= 2 troubleshooting signals
        let routine_2_err_turns = vec![
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 1".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 2".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "改好了，重新编译已通过。".to_string(),
            },
        ];
        let routine_sigs = extract_signals_from_turns(&routine_2_err_turns);
        assert!(
            routine_sigs.is_empty(),
            "routine 2-try error without anchored root cause must not emit clue: {routine_sigs:?}"
        );

        let distinct_cases = [
            (
                "排查 redis 连接池耗尽超时",
                "src/cache/redis_pool.rs connection exhausted",
                "已修复 `src/cache/redis_pool.rs` 阻塞问题，根因是长事务未提前归还 Redis 连接，调整池上限后压测通过。",
            ),
            (
                "排查 tauri 发布签名失败",
                "src-tauri/tauri.conf.json missing signing key",
                "已修复 `src-tauri/tauri.conf.json` 发版签名失败，根因是 TAURI_SIGNING_PRIVATE_KEY 环境变量未注入构建流程。",
            ),
            (
                "排查 sqlite wal 锁冲突",
                "src-tauri/src/store.rs database is locked",
                "已修复 `src-tauri/src/store.rs` 并发锁冲突，根因是跨线程长连接未设置 busy_timeout，补充 WAL 参数后全部通过。",
            ),
            (
                "排查 vite 前端打包内存溢出",
                "vite.config.ts heap out of memory",
                "已修复 `vite.config.ts` 生产构建 OOM，根因是未拆分图标与 markdown chunk，配置 manualChunks 后构建通过。",
            ),
        ];
        let mut noisy_session_turns = Vec::new();
        for (user_msg, err_detail, reply_msg) in distinct_cases {
            noisy_session_turns.push(TurnEvent::User {
                text: user_msg.to_string(),
            });
            for err_i in 1..=3 {
                noisy_session_turns.push(TurnEvent::ToolError {
                    tool: "run_command".to_string(),
                    detail: format!("{err_detail} (attempt {err_i})"),
                });
            }
            noisy_session_turns.push(TurnEvent::ToolOk);
            noisy_session_turns.push(TurnEvent::Assistant {
                text: reply_msg.to_string(),
            });
        }
        let capped_sigs = extract_signals_from_turns(&noisy_session_turns);
        let trouble_count = capped_sigs
            .iter()
            .filter(|s| s.signal_kind == "踩坑排障")
            .count();
        assert_eq!(
            trouble_count, 2,
            "session troubleshooting signals must be capped at 2, got {trouble_count}"
        );

        // 3. 15-minute idle session gate skips active sessions without advancing source_cursors,
        //    then processes them completely once idle window has elapsed
        fs::create_dir_all(ts_root.join("sessions")).unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join("chat-idle-test")).unwrap();
        let repo_dir = tmp.path.join("demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::write(
            ts_root.join("sessions").join("chat-idle-test.json"),
            serde_json::json!({
                "name": "chat-idle-test",
                "external_id": "conv-idle-1",
                "cwd": repo_dir.to_string_lossy()
            })
            .to_string(),
        )
        .unwrap();
        let snap_path = ts_root
            .join("agent_threads")
            .join("chat-idle-test")
            .join("snapshot.json");
        fs::write(
            &snap_path,
            r#"{"seq":3,"thread_id":"conv-idle-1","items":[
                {"type":"userMessage","text":"以后统一禁止在 `src/store.rs` 里裸写文件路径拼接","status":"completed"},
                {"type":"agentMessage","text":"已收到，统一走 `resolve_safe_data_path`。","status":"completed"}
            ]}"#,
        )
        .unwrap();

        let (file_mtime_ms, _) = file_mtime_and_size(&snap_path).unwrap();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };

        // Active session: 120s since last modification (< 900s) -> deferred, cursor NOT created
        let active_scan = scan_sessions_with_roots_and_options(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            file_mtime_ms + 120_000,
            DEFAULT_SESSION_IDLE_SECS,
        )
        .expect("active scan");
        assert_eq!(active_scan.total_added, 0);
        assert_eq!(store.count_source_cursors("tspace").unwrap(), 0);
        assert!(store.list_clues(Some("pending")).unwrap().is_empty());

        // Idle session: 950s since last modification (>= 900s) -> digested & cursor written
        let idle_scan = scan_sessions_with_roots_and_options(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            file_mtime_ms + 950_000,
            DEFAULT_SESSION_IDLE_SECS,
        )
        .expect("idle scan");
        assert_eq!(idle_scan.total_added, 1);
        assert_eq!(store.count_source_cursors("tspace").unwrap(), 1);
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 1);
    }

    #[test]
    fn test_topic_card_whole_file_ingestion_and_cold_start_window() {
        let tmp = TestTempDir::new("topic-card-whole");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_sys = std::time::SystemTime::now();
        let now_ms = Local::now().timestamp_millis();

        let claude_root = tmp.path.join("claude");
        let zcode_root = tmp.path.join("zcode");
        let claude_mem = claude_root.join("projects").join("demo-proj").join("memory");
        let zcode_mem = zcode_root
            .join("cli")
            .join("memories")
            .join("projects")
            .join("demo-proj-0123456789abcdef")
            .join("memory");
        fs::create_dir_all(&claude_mem).unwrap();
        fs::create_dir_all(&zcode_mem).unwrap();

        // MEMORY.md index in Claude project memory dir must be skipped
        fs::write(
            claude_mem.join("MEMORY.md"),
            "- [调试卡片](debug-card.md) — 索引\n",
        )
        .unwrap();

        // Recent topic card with 3 H2 sections -> must produce strictly 1 whole clue
        let claude_card = claude_mem.join("debug-card.md");
        fs::write(
            &claude_card,
            "---\ntitle: 构建缓存排障\ndescription: Cargo 编译缓存失效定位\n---\n\n## 背景\n\n增量构建频繁全量重编。\n\n## 根因\n\nCARGO_HOME 路径在不同终端不一致。\n\n## 命令\n\n`export CARGO_HOME=/Users/demo/.cargo`\n",
        )
        .unwrap();

        let zcode_card = zcode_mem.join("release-flow.md");
        fs::write(
            &zcode_card,
            "# 发版提速流程\n\n## 背景\n\n旧版 4 小时巡检过慢。\n\n## 根因\n\n冷启动缺少主动检查。\n\n## 命令\n\n`cargo test --lib`\n",
        )
        .unwrap();

        // 20-day-old topic card -> must be cold-skipped on initial regular scan (0 clues)
        let old_card = claude_mem.join("stale-card.md");
        fs::write(
            &old_card,
            "---\nname: stale-card\n---\n\n## 背景\n\n这是一张 20 天前的历史卡片。\n\n## 根因\n\n超过 14 天冷启动窗口。\n\n## 命令\n\n`echo stale`\n",
        )
        .unwrap();
        let twenty_days_ago = now_sys - std::time::Duration::from_secs(20 * 24 * 3600);
        fs::OpenOptions::new()
            .write(true)
            .open(&old_card)
            .unwrap()
            .set_modified(twenty_days_ago)
            .unwrap();

        let roots = CollectorRoots {
            claude_root: Some(claude_root),
            zcode_root: Some(zcode_root),
            ..Default::default()
        };

        // 1. Initial regular scan (sources = None): 1 claude card + 1 zcode card = 2 clues; stale 20d card skipped
        let scan1 = scan_sessions_with_roots(&store, &roots, None, now_ms).expect("scan1");
        assert_eq!(scan1.total_added, 2, "stats: {:?}", scan1.sources);
        let clues1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues1.len(), 2);
        let c_clue = clues1
            .iter()
            .find(|c| c.source == "claude_memory")
            .expect("claude_memory clue");
        assert!(c_clue.title.contains("构建缓存排障"));
        assert!(c_clue.snippet.contains("## 背景"));
        assert!(c_clue.snippet.contains("## 根因"));
        assert!(c_clue.snippet.contains("## 命令"));
        let z_clue = clues1
            .iter()
            .find(|c| c.source == "zcode_memory")
            .expect("zcode_memory clue");
        assert!(z_clue.title.contains("发版提速流程"));
        assert!(z_clue.snippet.contains("## 背景"));
        assert!(z_clue.snippet.contains("## 根因"));
        assert!(z_clue.snippet.contains("## 命令"));

        // Verify cold-skip cursor exists for stale-card.md
        let old_locator = normalize_dir_path(&fs::canonicalize(&old_card).unwrap().to_string_lossy());
        let old_cursor = store
            .get_source_cursor("claude_memory", &old_locator)
            .unwrap()
            .expect("cold-skip cursor for 20d old card");
        assert!(old_cursor.extra_json.contains("\"coldSkipped\":true"));

        // 2. Subsequent regular scan without edits -> 0 clues
        let scan2 =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 5_000).expect("scan2");
        assert_eq!(scan2.total_added, 0);

        // 3. Edit claude_card body -> generates exactly 1 updated clue
        fs::write(
            &claude_card,
            "---\ntitle: 构建缓存排障\ndescription: Cargo 编译缓存失效定位\n---\n\n## 背景\n\n增量构建频繁全量重编。\n\n## 根因\n\nCARGO_HOME 与 RUSTUP_HOME 未固定。\n\n## 命令\n\n`export CARGO_HOME=/Users/demo/.cargo RUSTUP_HOME=/Users/demo/.rustup`\n",
        )
        .unwrap();
        let scan3 =
            scan_sessions_with_roots(&store, &roots, None, now_ms + 10_000).expect("scan3");
        assert_eq!(scan3.total_added, 1);
        let clues3 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues3.len(), 2);
        let updated = &clues3[0];
        assert_eq!(updated.source, "claude_memory");
        assert!(updated.title.contains("更新"));
        assert!(updated.snippet.contains("[内容哈希变更]"));
        assert!(updated.snippet.contains("[本次新增/变更条目]"));
        assert!(updated.snippet.contains("RUSTUP_HOME"));
        let dismissed3 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed3.len(), 1);
        assert_eq!(dismissed3[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // 4. Fresh store with only 20d old card: regular scan skips it (0 clues),
        //    explicit single-source scan (allow_zero_backfill = true, 30d window) backfills it (1 clue)
        let store_backfill = SevoStore::open(tmp.path.join("sevo-backfill")).expect("open backfill");
        let claude_only_root = tmp.path.join("claude-old-only");
        let claude_only_mem = claude_only_root
            .join("projects")
            .join("legacy-proj")
            .join("memory");
        fs::create_dir_all(&claude_only_mem).unwrap();
        let backfill_card = claude_only_mem.join("legacy-topic.md");
        fs::write(
            &backfill_card,
            "## 背景\n\n老项目经验卡片。\n\n## 根因\n\n20 天前写入。\n\n## 命令\n\n`pnpm build`\n",
        )
        .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&backfill_card)
            .unwrap()
            .set_modified(twenty_days_ago)
            .unwrap();
        let backfill_roots = CollectorRoots {
            claude_root: Some(claude_only_root),
            ..Default::default()
        };
        let regular_old =
            scan_sessions_with_roots(&store_backfill, &backfill_roots, None, now_ms)
                .expect("regular scan on 20d old card");
        assert_eq!(regular_old.total_added, 0);

        let manual_backfill = scan_sessions_with_roots(
            &store_backfill,
            &backfill_roots,
            Some(&["claude_memory".to_string()]),
            now_ms + 5_000,
        )
        .expect("single-source 30d backfill");
        assert_eq!(manual_backfill.total_added, 1);
        let backfilled_clues = store_backfill.list_clues(Some("pending")).unwrap();
        assert_eq!(backfilled_clues.len(), 1);
        assert!(backfilled_clues[0].title.contains("legacy-topic"));
    }

    #[test]
    fn test_task_delegation_and_spec_prompts_are_not_extracted_as_user_corrections() {
        assert!(!is_high_signal_user_directive(
            "任务：将 iOS 版本号抬至 0.7.1、对齐发版 SOP 文档，并为每次构建递增 build 号"
        ));

        let spec_prompt = "# 个人主页接入博客 RSS 自动同步规格说明\n\
            请在构建阶段拉取 RSS 源并生成静态 JSON 索引，注意不要破坏现有路由结构，严禁硬编码站点域名，确保首页和归档页保持兼容并补充对应的构建校验脚本与失败重试逻辑，同时在本地预览和 CI 发布流水线中输出摘要日志以便排查异常条目与格式变更。";
        assert!(spec_prompt.chars().count() > 120);
        assert!(!is_high_signal_user_directive(spec_prompt));

        assert!(!is_high_signal_user_directive(
            "【选择】接下来怎么推进？：一起改完合并发版"
        ));
        assert!(!is_high_signal_user_directive(
            "# Sevo v0.6.8 Part 2 Spec: 4-Knife Funnel Separation\n不要改动版本号"
        ));
        assert!(!is_high_signal_user_directive(
            "请按以下要求执行：\n## Verification Commands\ncargo test"
        ));

        assert!(is_high_signal_user_directive(
            "以后统一不要再用 Vercel 部署整点官网，全部走 1Panel"
        ));
        assert!(!is_high_signal_user_directive(
            "## 任务目标\n升级采集引擎并修准信号"
        ));
        assert!(!is_high_signal_user_directive(
            "# 返工修改意见\n请补齐单测"
        ));
        assert!(!is_high_signal_user_directive(
            "**任务目标**\n1. 改造 collector.rs"
        ));
        assert!(!is_high_signal_user_directive(
            "请修复第 3 轮独立复审指出的 P0 问题，仅改动 `src-tauri/src/collector.rs`"
        ));
    }

    #[test]
    fn test_v069_end_of_turn_root_cause_and_status_report_rejection() {
        // 1. Mid-turn progress reply + ToolOk followed by end-of-turn root cause -> picks LAST root cause
        let turns_with_mid_progress = vec![
            TurnEvent::User {
                text: "帮我排查这个锁边界报错".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "error[E0597]: `guard` in `src-tauri/src/lib.rs` does not live long enough"
                    .to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "error[E0716]: temporary value dropped while borrowed in `src-tauri/src/lib.rs`"
                    .to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已启动全量测试，等待执行完成。".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "已修复 `src-tauri/src/lib.rs` 锁跨 await 报错，根因是 MutexGuard 跨越了异步挂起点，改为先 clone 数据并 drop 锁后再 await。".to_string(),
            },
        ];
        let sigs = extract_signals_from_turns(&turns_with_mid_progress);
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].signal_kind, "踩坑排障");
        assert!(sigs[0].snippet.contains("MutexGuard 跨越了异步挂起点"));
        assert!(!sigs[0].snippet.contains("等待执行完成"));

        // 2. >= 3 errors followed ONLY by pure test-pass/git-commit status report -> must NOT emit
        let pure_report_turns = vec![
            TurnEvent::User {
                text: "跑一下测试然后提交".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 1".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 2".to_string(),
            },
            TurnEvent::ToolError {
                tool: "run_command".to_string(),
                detail: "compile error 3".to_string(),
            },
            TurnEvent::ToolOk,
            TurnEvent::Assistant {
                text: "cargo test 133 项测试全部通过，tsc --noEmit passed cleanly，已在 worktree 分支 feat/v069 提交 commit a1b2c3d。".to_string(),
            },
        ];
        let report_sigs = extract_signals_from_turns(&pure_report_turns);
        assert!(
            report_sigs.is_empty(),
            "pure test/commit status report must not emit troubleshooting clue: {report_sigs:?}"
        );

        // 3. User directive picks last non-unfinished assistant reply instead of initial ack
        let directive_turns = vec![
            TurnEvent::User {
                text: "以后统一不要在 `src-tauri/src/collector.rs` 里提前清空 error_cluster".to_string(),
            },
            TurnEvent::Assistant {
                text: "收到，我先查看 `collector.rs` 相关实现，正在运行检查。".to_string(),
            },
            TurnEvent::Assistant {
                text: "已改为按回合分段并在段末从后往前挑选真根因结论，不再在第一条过渡回复上提前清空。".to_string(),
            },
        ];
        let dir_sigs = extract_signals_from_turns(&directive_turns);
        assert_eq!(dir_sigs.len(), 1);
        assert_eq!(dir_sigs[0].signal_kind, "用户纠正");
        assert!(dir_sigs[0].summary.contains("按回合分段"));
        assert!(!dir_sigs[0].summary.contains("收到，我先查看"));
    }

    #[test]
    fn test_v069_tspace_delegated_worker_and_bot_work_session_filtering() {
        let tmp = TestTempDir::new("v069-delegation");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let ts_root = tmp.path.join("tspace");
        let repo_dir = tmp.path.join("demo-worker-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().to_string();

        // Delegated worker session without sessions/<name>.json, only delegations/<name>/closed.json
        let worker_session = "chat-worker-01";
        fs::create_dir_all(ts_root.join("delegations").join(worker_session)).unwrap();
        fs::write(
            ts_root
                .join("delegations")
                .join(worker_session)
                .join("closed.json"),
            json!({
                "principal": "owner",
                "parent_session": "chat-coordinator-01",
                "delegation": {
                    "version": 1,
                    "isolation": "worktree",
                    "kind": "implement",
                    "worktree": repo_str
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join(worker_session)).unwrap();
        fs::write(
            ts_root
                .join("agent_threads")
                .join(worker_session)
                .join("snapshot.json"),
            json!({
                "seq": 8,
                "thread_id": "worker-thread-1",
                "items": [
                    {
                        "type": "userMessage",
                        "text": "## 任务目标\n请修复第 3 轮独立复审指出的 P0 问题，严禁跨文件修改",
                        "status": "completed"
                    },
                    {
                        "type": "userMessage",
                        "text": "不对，不要修改无关文件，必须严格遵守范围约束",
                        "status": "completed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "cargo test failed: missing cursor_id in `src/export.rs`",
                        "error": true,
                        "status": "failed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "cargo test failed: pagination infinite loop in `src/export.rs`",
                        "error": true,
                        "status": "failed"
                    },
                    {
                        "type": "mcpToolCall",
                        "tool": "run_command",
                        "result": "test result: ok. 18 passed",
                        "error": false,
                        "status": "completed"
                    },
                    {
                        "type": "agentMessage",
                        "text": "已修复 `src/export.rs` 分页死循环，根因是游标变量未按末条 ID 推进，改为递增 cursor_id 后测试通过。",
                        "status": "completed"
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        // Bot work_session in bots/bots.json
        let bot_work_sess = "chat-bot-cron-01";
        fs::create_dir_all(ts_root.join("bots")).unwrap();
        fs::write(
            ts_root.join("bots").join("bots.json"),
            json!({
                "version": 1,
                "bots": [
                    {
                        "id": "bot-worker",
                        "name": "值守助手",
                        "cwd": repo_dir.to_string_lossy(),
                        "work_session": bot_work_sess
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::create_dir_all(ts_root.join("agent_threads").join(bot_work_sess)).unwrap();
        fs::write(
            ts_root
                .join("agent_threads")
                .join(bot_work_sess)
                .join("snapshot.json"),
            json!({
                "seq": 2,
                "thread_id": "bot-work-1",
                "items": [
                    {
                        "type": "userMessage",
                        "text": "定时唤醒：不要遗漏异常检查，统一输出巡检摘要",
                        "status": "completed"
                    },
                    {
                        "type": "agentMessage",
                        "text": "巡检完成，一切正常。",
                        "status": "completed"
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let now_ms = Local::now().timestamp_millis();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };
        let scan = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace".to_string()]),
            now_ms + 5_000,
        )
        .expect("scan tspace");
        assert_eq!(scan.total_added, 1, "only worker troubleshooting signal should emit");

        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 1);
        assert_eq!(clues[0].signal_kind, "踩坑排障");
        assert_eq!(clues[0].project, "demo-worker-repo");
        assert_eq!(
            clues[0].project_path.as_deref(),
            Some(repo_str.as_str())
        );
    }

    #[test]
    fn test_v069_tspace_memory_delta_retire_skip_in_progress_and_bot_project() {
        let tmp = TestTempDir::new("v069-tspace-mem");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let ts_root = tmp.path.join("tspace");
        let bots_dir = ts_root.join("bots");
        fs::create_dir_all(&bots_dir).unwrap();
        let bots_json = bots_dir.join("bots.json");

        let write_bots = |pokemon_core: &str| {
            fs::write(
                &bots_json,
                json!({
                    "version": 1,
                    "bots": [
                        {
                            "id": "bot-pokemon",
                            "name": "宝可梦代肝",
                            "workspace_id": "__bot__",
                            "cwd": "",
                            "memory": format!(
                                "## 进行中\n第 4 轮代肝执行中\n\n\
                                 ## 当前进行中\n等待战斗结束\n\n\
                                 ## 最近的运行\n上一轮耗时 12s\n\n\
                                 ## 核心机制\n{pokemon_core}"
                            )
                        },
                        {
                            "id": "bot-generic",
                            "name": "助手",
                            "workspace_id": "__bot__",
                            "cwd": "",
                            "memory": "## 沟通偏好\n- 回答简洁直接\n"
                        }
                    ]
                })
                .to_string(),
            )
            .unwrap();
        };

        // 1. Initial scan: transient headings skipped; independent bot routed to "宝可梦代肝", generic bot stays "通用"
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-01）\n\
             - 体力低于 20% 自动回精灵中心补血（2026-12-01）\n",
        );
        let now_ms = Local::now().timestamp_millis();
        let roots = CollectorRoots {
            tspace_root: Some(ts_root),
            ..Default::default()
        };
        let scan1 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms,
        )
        .expect("scan1");
        assert_eq!(scan1.total_added, 2);

        let pending1 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending1.len(), 2);
        assert!(pending1.iter().all(|c| {
            !c.title.contains("进行中") && !c.title.contains("最近的运行")
        }));
        let pokemon_clue1 = pending1
            .iter()
            .find(|c| c.title.contains("宝可梦代肝"))
            .expect("pokemon clue");
        assert_eq!(pokemon_clue1.project, "宝可梦代肝");
        let generic_clue = pending1
            .iter()
            .find(|c| c.title.contains("沟通偏好"))
            .expect("generic clue");
        assert_eq!(generic_clue.project, "通用");

        // 2. Update 核心机制: append a new line + refresh old date suffix -> retires old pending clue, focuses delta
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-05）\n\
             - 体力低于 20% 自动回精灵中心补血（2026-12-01）\n\
             - 修复 `src/pokemon/battle_loop.ts` 技能冷却判定失误（2026-12-05）\n",
        );
        let scan2 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms + 5_000,
        )
        .expect("scan2");
        assert_eq!(scan2.total_added, 1);

        let pending2 = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending2.len(), 2);
        let updated_pokemon = pending2
            .iter()
            .find(|c| c.title.contains("宝可梦代肝"))
            .expect("updated pokemon clue");
        assert!(updated_pokemon.summary.contains("battle_loop.ts"));
        assert!(!updated_pokemon.summary.contains("legacy_gym.rs"));
        assert!(updated_pokemon
            .anchors
            .iter()
            .any(|a| a.contains("battle_loop.ts")));
        assert!(!updated_pokemon
            .anchors
            .iter()
            .any(|a| a.contains("legacy_gym.rs")));
        assert!(updated_pokemon.snippet.contains("[本次新增/变更条目]"));
        assert!(updated_pokemon.snippet.contains("[所属章节完整上下文]"));

        let dismissed2 = store.list_clues(Some("dismissed")).unwrap();
        assert_eq!(dismissed2.len(), 1);
        assert_eq!(dismissed2[0].id, pokemon_clue1.id);
        assert_eq!(dismissed2[0].triage_status, "dismissed");
        assert_eq!(dismissed2[0].triage_reason, "已被同章节最新记忆更新覆盖");

        // 3. Pure deletion + timestamp-only edit -> 0 new clues added!
        write_bots(
            "- 优先使用地面系技能应对电系道馆 `src/old/legacy_gym.rs`（2026-12-06）\n\
             - 修复 `src/pokemon/battle_loop.ts` 技能冷却判定失误（2026-12-06）\n",
        );
        let scan3 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["tspace_memory".to_string()]),
            now_ms + 10_000,
        )
        .expect("scan3");
        assert_eq!(scan3.total_added, 0, "deletion/date-only edit must not emit clue");
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 2);
    }

    #[test]
    fn test_cold_start_budget_exhaustion_prevents_old_session_backfill_and_scans_asc() {
        let tmp = TestTempDir::new("cold-start-budget-asc");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let codex_root = tmp.path.join("codex");
        let sess_dir = codex_root.join("sessions").join("2026").join("12");
        fs::create_dir_all(&sess_dir).unwrap();

        let now_sys = std::time::SystemTime::now();
        let now_ms = Local::now().timestamp_millis();

        let write_rollout = |name: &str, days_ago: u64, msg: &str| -> (PathBuf, i64) {
            let p = sess_dir.join(format!("rollout-{name}.jsonl"));
            let line1 = json!({
                "timestamp": "2026-12-01T10:00:00Z",
                "ordinal": 0,
                "type": "session_meta",
                "payload": { "session_id": name, "cwd": "/tmp/demo-proj" }
            });
            let line2 = json!({
                "timestamp": "2026-12-01T10:00:01Z",
                "ordinal": 1,
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": msg }]
                }
            });
            let line3 = json!({
                "timestamp": "2026-12-01T10:00:02Z",
                "ordinal": 2,
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "已核实并按新约定处理完毕。" }]
                }
            });
            fs::write(&p, format!("{line1}\n{line2}\n{line3}\n")).unwrap();
            let target_time = now_sys - std::time::Duration::from_secs(days_ago * 24 * 3600);
            fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(target_time)
                .unwrap();
            let (mtime_ms, _) = file_mtime_and_size(&p).unwrap();
            (p, mtime_ms)
        };

        let (old_25d_path, _) = write_rollout(
            "old-25d",
            25,
            "不对，25天前的陈年历史会话，请修改 src/legacy_25d.ts 为旧方案",
        );
        let (old_20d_path, _) = write_rollout(
            "old-20d",
            20,
            "不对，20天前的陈年历史会话，请修改 src/legacy_20d.ts 为旧方案",
        );
        let (_, mtime_5d) = write_rollout(
            "win-5d",
            5,
            "不对，5天前窗口内较旧会话：禁止用 localStorage 存 token，统一走 src/auth/vault.ts",
        );
        let (_, mtime_2d) = write_rollout(
            "win-2d",
            2,
            "不对，2天前窗口内较新会话：请把超时重试次数改为 3 次，路径 src/net/retry.ts",
        );

        // Round 1: budget = 2 (fully exhausted by the 2 in-window sessions)
        let mut budget1 = 2usize;
        let stat1 = super::sessions_cli::scan_codex(
            &store,
            &[],
            Some(&codex_root),
            now_ms,
            false,
            0,
            &mut budget1,
        );
        assert_eq!(stat1.added_clues, 2);
        assert_eq!(budget1, 0);

        // Both >14d sessions MUST be marked cold_skipped in Round 1 despite budget exhaustion
        for old_p in [&old_25d_path, &old_20d_path] {
            let loc = old_p.to_string_lossy().to_string();
            let cur = store
                .get_source_cursor("codex", &loc)
                .unwrap()
                .expect("cold_skipped cursor must exist");
            assert!(
                cur.extra_json.contains("\"cold_skipped\":true"),
                "expected cold_skipped cursor for {loc}, got {}",
                cur.extra_json
            );
        }

        // Round 2: even with ample budget, >14d sessions must NOT leak in
        let mut budget2 = 30usize;
        let stat2 = super::sessions_cli::scan_codex(
            &store,
            &[],
            Some(&codex_root),
            now_ms + 5_000,
            false,
            0,
            &mut budget2,
        );
        assert_eq!(stat2.added_clues, 0);

        // Verify chronological ASC ingestion order and real occurred_at
        let mut clues = store.list_clues(Some("pending")).unwrap();
        // list_clues returns newest rowid DESC; reverse to check insertion order (ASC)
        clues.reverse();
        assert_eq!(clues.len(), 2);
        assert_eq!(clues[0].canonical_thread_id.as_deref(), Some("win-5d"));
        assert_eq!(clues[1].canonical_thread_id.as_deref(), Some("win-2d"));
        assert_eq!(
            clues[0].occurred_at,
            crate::store::format_ms_as_local_datetime(mtime_5d)
        );
        assert_eq!(
            clues[1].occurred_at,
            crate::store::format_ms_as_local_datetime(mtime_2d)
        );

        // Companion check on topic card memory collector (mtime ASC across projects + cold_skip before budget)
        let claude_root = tmp.path.join("claude");
        let mem_b = claude_root.join("projects").join("proj-b").join("memory");
        let mem_a = claude_root.join("projects").join("proj-a").join("memory");
        fs::create_dir_all(&mem_b).unwrap();
        fs::create_dir_all(&mem_a).unwrap();

        let write_card = |dir: &Path, fname: &str, days_ago: u64, body: &str| -> (PathBuf, i64) {
            let p = dir.join(fname);
            fs::write(&p, body).unwrap();
            let target_time = now_sys - std::time::Duration::from_secs(days_ago * 24 * 3600);
            fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(target_time)
                .unwrap();
            let (ms, _) = file_mtime_and_size(&p).unwrap();
            (p, ms)
        };

        let (old_card_p, _) = write_card(
            &mem_a,
            "a-stale-20d.md",
            20,
            "# 陈旧记忆\n\n## 背景\n\n20 天前的记忆卡片应被冷跳过。\n",
        );
        let (_, card_5d_ms) = write_card(
            &mem_b,
            "z-older-5d.md",
            5,
            "# 较旧记忆\n\n## 规则\n\n5 天前在 proj-b 写入的卡片应先于 1 天前卡片入库。\n",
        );
        let (_, card_1d_ms) = write_card(
            &mem_a,
            "a-newer-1d.md",
            1,
            "# 较新记忆\n\n## 规则\n\n1 天前在 proj-a 写入的卡片应在第二轮按正序入库。\n",
        );

        let mut dedup = CrossSourceDedup::load(&store);
        let mut mem_budget1 = 1usize;
        let mstat1 = super::memory_sources::scan_claude_memory(
            &store,
            &[],
            Some(&claude_root),
            now_ms,
            false,
            &mut mem_budget1,
            &mut dedup,
        );
        assert_eq!(mstat1.added_clues, 1);
        assert_eq!(mem_budget1, 0);

        let old_card_loc = normalize_dir_path(&fs::canonicalize(&old_card_p).unwrap().to_string_lossy());
        let old_card_cur = store
            .get_source_cursor("claude_memory", &old_card_loc)
            .unwrap()
            .expect("stale topic card must have coldSkipped cursor");
        assert!(old_card_cur.extra_json.contains("\"coldSkipped\":true"));

        let mut mem_budget2 = 10usize;
        let mstat2 = super::memory_sources::scan_claude_memory(
            &store,
            &[],
            Some(&claude_root),
            now_ms + 5_000,
            false,
            &mut mem_budget2,
            &mut dedup,
        );
        assert_eq!(mstat2.added_clues, 1);

        let mut mem_clues: Vec<_> = store
            .list_clues(Some("pending"))
            .unwrap()
            .into_iter()
            .filter(|c| c.source == "claude_memory")
            .collect();
        mem_clues.reverse();
        assert_eq!(mem_clues.len(), 2);
        assert!(mem_clues[0].title.contains("较旧记忆"));
        assert!(mem_clues[1].title.contains("较新记忆"));
        assert_eq!(
            mem_clues[0].occurred_at,
            crate::store::format_ms_as_local_datetime(card_5d_ms)
        );
        assert_eq!(
            mem_clues[1].occurred_at,
            crate::store::format_ms_as_local_datetime(card_1d_ms)
        );
    }

    #[test]
    fn test_sqlite_cursor_and_zcode_asc_resume_after_budget_truncation() {
        let tmp = TestTempDir::new("sqlite-asc-resume");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now_ms: i64 = 1_796_370_000_000;

        // ---------- 1. Cursor SQLite ASC + budget truncation resume ----------
        let cursor_root = tmp.path.join("cursor");
        fs::create_dir_all(cursor_root.join("globalStorage")).unwrap();
        let cursor_db = cursor_root.join("globalStorage").join("state.vscdb");
        let c_t_old = now_ms - 20 * 24 * 3600 * 1000;
        let c_t1 = now_ms - 6 * 24 * 3600 * 1000;
        let c_t2 = now_ms - 4 * 24 * 3600 * 1000;
        let c_t3 = now_ms - 2 * 24 * 3600 * 1000;
        {
            let conn = Connection::open(&cursor_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE composerHeaders (
                    composerId TEXT PRIMARY KEY,
                    workspaceId TEXT,
                    createdAt INTEGER,
                    lastUpdatedAt INTEGER,
                    isArchived INTEGER,
                    isSubagent INTEGER,
                    value TEXT
                );
                CREATE TABLE cursorDiskKV (
                    key TEXT UNIQUE ON CONFLICT REPLACE,
                    value BLOB
                );",
            )
            .unwrap();
            for (cid, ts, text) in [
                ("comp-old", c_t_old, "不对，20天前的旧会话不应被扫描，路径 src/old.ts"),
                ("comp-1", c_t1, "不对，第1轮应先扫最旧窗口内会话 src/step1.ts"),
                ("comp-2", c_t2, "不对，第2轮应续扫中间会话 src/step2.ts"),
                ("comp-3", c_t3, "不对，第3轮应续扫最新会话 src/step3.ts"),
            ] {
                conn.execute(
                    "INSERT INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isArchived, isSubagent, value)
                     VALUES (?1, '', ?2, ?2, 0, 0, '{\"workspaceIdentifier\":{\"uri\":{\"fsPath\":\"/tmp/cursor-app\"}}}')",
                    params![cid, ts],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    params![
                        format!("bubbleId:{cid}:b1"),
                        json!({"type":1,"bubbleId":"b1","startedAtMs":ts - 2_000,"text":text}).to_string()
                    ],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    params![
                        format!("bubbleId:{cid}:b2"),
                        json!({"type":2,"bubbleId":"b2","startedAtMs":ts - 1_000,"text":"已按规范修正对应实现路径。"}).to_string()
                    ],
                )
                .unwrap();
            }
        }

        // Round 1: budget = 1 -> scans comp-1 only, stops before comp-2
        let mut c_budget1 = 1usize;
        let c_stat1 = super::sessions_ide::scan_cursor(
            &store,
            &[],
            Some(&cursor_root),
            now_ms,
            false,
            0,
            &mut c_budget1,
        );
        assert_eq!(c_stat1.added_clues, 1);
        assert_eq!(c_budget1, 0);
        let gc1 = store
            .get_source_cursor("cursor", "__global__")
            .unwrap()
            .expect("global cursor after round 1");
        assert!(
            gc1.last_seq < c_t2,
            "watermark must not jump past unprocessed comp-2 ({c_t2}), got {}",
            gc1.last_seq
        );
        assert_eq!(gc1.mtime_ms, 0, "global mtime_ms must stay 0 while truncated");

        // Round 2 (DB mtime unchanged!): budget = 1 -> resumes at comp-2
        let mut c_budget2 = 1usize;
        let c_stat2 = super::sessions_ide::scan_cursor(
            &store,
            &[],
            Some(&cursor_root),
            now_ms + 5_000,
            false,
            0,
            &mut c_budget2,
        );
        assert_eq!(c_stat2.added_clues, 1);

        // Round 3 (DB mtime still unchanged!): budget = 10 -> resumes at comp-3 and completes
        let mut c_budget3 = 10usize;
        let c_stat3 = super::sessions_ide::scan_cursor(
            &store,
            &[],
            Some(&cursor_root),
            now_ms + 10_000,
            false,
            0,
            &mut c_budget3,
        );
        assert_eq!(c_stat3.added_clues, 1);
        let gc3 = store
            .get_source_cursor("cursor", "__global__")
            .unwrap()
            .expect("global cursor after round 3");
        assert_eq!(gc3.last_seq, c_t3);

        // Round 4: idempotent (0 new clues)
        let mut c_budget4 = 10usize;
        let c_stat4 = super::sessions_ide::scan_cursor(
            &store,
            &[],
            Some(&cursor_root),
            now_ms + 15_000,
            false,
            0,
            &mut c_budget4,
        );
        assert_eq!(c_stat4.added_clues, 0);

        let mut cursor_clues: Vec<_> = store
            .list_clues(Some("pending"))
            .unwrap()
            .into_iter()
            .filter(|c| c.source == "cursor")
            .collect();
        cursor_clues.reverse();
        assert_eq!(cursor_clues.len(), 3);
        assert_eq!(cursor_clues[0].canonical_thread_id.as_deref(), Some("comp-1"));
        assert_eq!(cursor_clues[1].canonical_thread_id.as_deref(), Some("comp-2"));
        assert_eq!(cursor_clues[2].canonical_thread_id.as_deref(), Some("comp-3"));
        assert_eq!(
            cursor_clues[0].occurred_at,
            crate::store::format_ms_as_local_datetime(c_t1)
        );
        assert_eq!(
            cursor_clues[2].occurred_at,
            crate::store::format_ms_as_local_datetime(c_t3)
        );

        // ---------- 2. ZCode SQLite ASC + budget truncation resume ----------
        let zcode_root = tmp.path.join("zcode");
        let z_db = zcode_root.join("cli").join("db").join("db.sqlite");
        fs::create_dir_all(z_db.parent().unwrap()).unwrap();
        {
            let conn = Connection::open(&z_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE session (
                    id TEXT PRIMARY KEY,
                    parent_id TEXT,
                    directory TEXT,
                    path TEXT,
                    owner_project_path TEXT,
                    time_created INTEGER,
                    time_updated INTEGER,
                    time_deleted INTEGER
                );
                CREATE TABLE message (
                    id TEXT PRIMARY KEY,
                    session_id TEXT,
                    time_created INTEGER,
                    data TEXT,
                    sequence INTEGER
                );
                CREATE TABLE part (
                    id TEXT PRIMARY KEY,
                    message_id TEXT,
                    session_id TEXT,
                    time_created INTEGER,
                    data TEXT,
                    sequence INTEGER
                );",
            )
            .unwrap();
            for (sid, ts, text) in [
                ("z-old", c_t_old, "不对，20天前 ZCode 旧会话不应被扫，路径 src/z_old.ts"),
                ("z-1", c_t1, "不对，Redis 缓存过期时间不要写死 60 秒，统一从 config/redis.ts 读取"),
                ("z-2", c_t2, "不对，PostgreSQL 连接池最大连接数超过 50 会打爆副本，改回 db/pool.ts"),
                ("z-3", c_t3, "不对，Vite 生产打包不要把 wasm 打包进主 chunk，请在 vite.config.ts 拆分"),
            ] {
                conn.execute(
                    "INSERT INTO session (id, parent_id, directory, path, owner_project_path, time_created, time_updated, time_deleted)
                     VALUES (?1, NULL, '/tmp/zcode-app', '/tmp/zcode-app', '/tmp/zcode-app', ?2, ?2, NULL)",
                    params![sid, ts],
                )
                .unwrap();
                let mid_u = format!("mu-{sid}");
                let mid_a = format!("ma-{sid}");
                conn.execute(
                    "INSERT INTO message VALUES (?1, ?2, ?3, ?4, 1)",
                    params![mid_u, sid, ts - 2_000, json!({"role":"user"}).to_string()],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO part VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                    params![
                        format!("pu-{sid}"),
                        mid_u,
                        sid,
                        ts - 2_000,
                        json!({"type":"text","text":text}).to_string()
                    ],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO message VALUES (?1, ?2, ?3, ?4, 2)",
                    params![mid_a, sid, ts - 1_000, json!({"role":"assistant"}).to_string()],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO part VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                    params![
                        format!("pa-{sid}"),
                        mid_a,
                        sid,
                        ts - 1_000,
                        json!({"type":"text","text":"确认已在对应模块按新约定修改完毕。"}).to_string()
                    ],
                )
                .unwrap();
            }
        }

        let mut z_budget1 = 1usize;
        let z_stat1 = super::sessions_ide::scan_zcode(
            &store,
            &[],
            Some(&zcode_root),
            now_ms,
            false,
            0,
            &mut z_budget1,
        );
        assert_eq!(z_stat1.added_clues, 1);
        let z_gc1 = store
            .get_source_cursor("zcode", "__global__")
            .unwrap()
            .expect("zcode global cursor after round 1");
        assert!(z_gc1.last_seq < c_t2);
        assert_eq!(z_gc1.mtime_ms, 0);

        let mut z_budget2 = 1usize;
        let z_stat2 = super::sessions_ide::scan_zcode(
            &store,
            &[],
            Some(&zcode_root),
            now_ms + 5_000,
            false,
            0,
            &mut z_budget2,
        );
        assert_eq!(z_stat2.added_clues, 1);

        let mut z_budget3 = 10usize;
        let z_stat3 = super::sessions_ide::scan_zcode(
            &store,
            &[],
            Some(&zcode_root),
            now_ms + 10_000,
            false,
            0,
            &mut z_budget3,
        );
        assert_eq!(z_stat3.added_clues, 1);

        let mut z_budget4 = 10usize;
        let z_stat4 = super::sessions_ide::scan_zcode(
            &store,
            &[],
            Some(&zcode_root),
            now_ms + 15_000,
            false,
            0,
            &mut z_budget4,
        );
        assert_eq!(z_stat4.added_clues, 0);

        let mut zcode_clues: Vec<_> = store
            .list_clues(Some("pending"))
            .unwrap()
            .into_iter()
            .filter(|c| c.source == "zcode")
            .collect();
        zcode_clues.reverse();
        assert_eq!(zcode_clues.len(), 3);
        assert_eq!(zcode_clues[0].canonical_thread_id.as_deref(), Some("z-1"));
        assert_eq!(zcode_clues[1].canonical_thread_id.as_deref(), Some("z-2"));
        assert_eq!(zcode_clues[2].canonical_thread_id.as_deref(), Some("z-3"));
        assert_eq!(
            zcode_clues[0].occurred_at,
            crate::store::format_ms_as_local_datetime(c_t1)
        );
        assert_eq!(
            zcode_clues[2].occurred_at,
            crate::store::format_ms_as_local_datetime(c_t3)
        );
    }

    #[test]
    fn test_zcode_offline_evidence_reconcile_claim_direct_read_and_observation_advance() {
        let tmp = TestTempDir::new("zcode-evidence-e2e");
        let data_dir = tmp.path.join("sevo-data");
        let zcode_root = tmp.path.join(".zcode");
        let db_path = zcode_root.join("cli").join("db").join("db.sqlite");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();

        let repo_dir = tmp.path.join("sevo-demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_cwd = repo_dir.to_string_lossy().to_string();

        let store = SevoStore::open(data_dir).expect("open store");
        store
            .add_project_path("sevo-demo", &repo_cwd)
            .expect("bind repo");
        let note_claim = store
            .create_note(
                "sevo-demo",
                "MCP 认领测试笔记",
                "# MCP 认领测试笔记\n\n初始规则内容。\n",
            )
            .expect("create note_claim");
        let note_direct = store
            .create_note(
                "sevo-demo",
                "直接读盘回补与观察期笔记",
                "# 直接读盘回补与观察期笔记\n\n旧版本内容。\n",
            )
            .expect("create note_direct");

        // Prepare an auto-applied observing proposal on `note_direct` so we can verify observed_sessions advances
        let prop = store
            .submit_change(crate::models::SubmitChangeInput {
                project: "sevo-demo".to_string(),
                kind: "修正".to_string(),
                title: "补充新规则并进入观察期".to_string(),
                scene: "自动采纳进入观察期".to_string(),
                note_id: Some(note_direct.id.clone()),
                before_text: Some("旧版本内容。".to_string()),
                after_text: "新版本内容。".to_string(),
                force_draft: Some(true),
                ..Default::default()
            })
            .expect("submit proposal")
            .proposal;
        let _ = store
            .approve_proposal_internal(&prop.id, true)
            .expect("auto approve proposal");
        let prop_before = store.get_proposal(&prop.id).unwrap();
        assert_eq!(prop_before.observation_status, "observing");
        assert_eq!(prop_before.observed_sessions, 0);

        // 1. Real-time MCP sevo_read records hit_count = 1 under synthetic `mcp-123`
        assert!(store
            .record_session_note_read("mcp-123", &repo_cwd, &note_claim.id)
            .unwrap());
        assert_eq!(store.read_note(&note_claim.id).unwrap().hit_count, 1);

        // Build ZCode db.sqlite with two POSITIVE sessions (zero errors / zero user corrections):
        // - sess_real: calls mcp__sevo__sevo_read(note_claim.id)
        // - sess_direct_read: directly calls Read(file_path = note_direct.file_path)
        let now_ms = chrono::Local::now().timestamp_millis();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                parent_id TEXT,
                directory TEXT,
                path TEXT,
                owner_project_path TEXT,
                time_created INTEGER,
                time_updated INTEGER,
                time_deleted INTEGER
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                sequence INTEGER,
                time_created INTEGER,
                data TEXT
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                message_id TEXT,
                sequence INTEGER,
                time_created INTEGER,
                data TEXT
            );",
        )
        .unwrap();

        // Session 1: sess_real calling mcp__sevo__sevo_read
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, path, owner_project_path, time_created, time_updated, time_deleted)
             VALUES (?1, NULL, ?2, ?2, ?2, ?3, ?4, NULL)",
            params!["sess_real", &repo_cwd, now_ms - 60_000, now_ms - 10_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["m1", "sess_real", now_ms - 50_000, r#"{"role":"user"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part (id, message_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["p1", "m1", now_ms - 50_000, r#"{"type":"text","text":"帮我按规范改下代码"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, sequence, time_created, data) VALUES (?1, ?2, 2, ?3, ?4)",
            params!["m2", "sess_real", now_ms - 20_000, r#"{"role":"assistant"}"#],
        )
        .unwrap();
        let mcp_read_part = json!({
            "type": "tool",
            "tool": "mcp__sevo__sevo_read",
            "state": {
                "status": "completed",
                "input": { "note_id": note_claim.id },
                "output": "{}"
            }
        })
        .to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["p2", "m2", now_ms - 20_000, mcp_read_part],
        )
        .unwrap();

        // Session 2: sess_direct_read directly using Read tool on note_direct.file_path (no clues!)
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, path, owner_project_path, time_created, time_updated, time_deleted)
             VALUES (?1, NULL, ?2, ?2, ?2, ?3, ?4, NULL)",
            params!["sess_direct_read", &repo_cwd, now_ms - 40_000, now_ms - 5_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["m3", "sess_direct_read", now_ms - 35_000, r#"{"role":"user"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part (id, message_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["p3", "m3", now_ms - 35_000, r#"{"type":"text","text":"读一下项目笔记"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, sequence, time_created, data) VALUES (?1, ?2, 2, ?3, ?4)",
            params!["m4", "sess_direct_read", now_ms - 10_000, r#"{"role":"assistant"}"#],
        )
        .unwrap();
        let direct_read_part = json!({
            "type": "tool",
            "tool": "Read",
            "state": {
                "status": "completed",
                "input": { "file_path": note_direct.file_path },
                "output": "# 直接读盘回补与观察期笔记\n\n新版本内容。\n"
            }
        })
        .to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, sequence, time_created, data) VALUES (?1, ?2, 1, ?3, ?4)",
            params!["p4", "m4", now_ms - 10_000, direct_read_part],
        )
        .unwrap();
        drop(conn);

        let roots = CollectorRoots {
            zcode_root: Some(zcode_root.clone()),
            ..Default::default()
        };

        // Run scan_zcode round 1
        let res1 = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["zcode".to_string()]),
            now_ms,
        )
        .expect("zcode scan 1");
        let zstat1 = res1.sources.iter().find(|s| s.source == "zcode").unwrap();
        assert_eq!(zstat1.added_clues, 0, "positive sessions produce 0 clues");

        // Verify Test 1: hit_count for note_claim MUST still be 1, and mcp-123 claimed into sess_real
        assert_eq!(
            store.read_note(&note_claim.id).unwrap().hit_count,
            1,
            "claiming mcp-123 must NEVER double-increment hit_count"
        );
        let sess_real_contacts =
            store.lookup_session_note_contacts(Some("sess_real"), Some(&repo_cwd));
        assert!(sess_real_contacts.read_ids.contains(&note_claim.id));
        let mcp_contacts = store.lookup_session_note_contacts(Some("mcp-123"), None);
        assert!(
            !mcp_contacts.read_ids.contains(&note_claim.id),
            "mcp-123 row must have been claimed in-place into sess_real"
        );

        // Verify Test 3: direct Read of local .md note backfilled hit_count = 1 under sess_direct_read
        assert_eq!(store.read_note(&note_direct.id).unwrap().hit_count, 1);
        let direct_contacts =
            store.lookup_session_note_contacts(Some("sess_direct_read"), Some(&repo_cwd));
        assert!(direct_contacts.read_ids.contains(&note_direct.id));

        // Verify Test 2: re-scanning (even with updated mtime) is strictly idempotent
        let conn2 = Connection::open(&db_path).unwrap();
        conn2
            .execute(
                "UPDATE session SET time_updated = ?1 WHERE id = 'sess_real'",
                params![now_ms + 5_000],
            )
            .unwrap();
        drop(conn2);
        let _ = scan_sessions_with_roots(
            &store,
            &roots,
            Some(&["zcode".to_string()]),
            now_ms + 10_000,
        )
        .expect("zcode scan 2");
        assert_eq!(store.read_note(&note_claim.id).unwrap().hit_count, 1);
        assert_eq!(store.read_note(&note_direct.id).unwrap().hit_count, 1);

        // Verify Test 4: observing proposal advances observed_sessions from 0 to 1
        let (obs_summary, candidates) = store
            .refresh_proposal_observations()
            .expect("refresh observations");
        assert!(candidates.is_empty());
        assert_eq!(obs_summary.active_observing_count, 1);
        let prop_after = store.get_proposal(&prop.id).unwrap();
        assert_eq!(prop_after.observation_status, "observing");
        assert_eq!(
            prop_after.observed_sessions, 1,
            "ZCode direct-read session must advance observed_sessions"
        );
    }
