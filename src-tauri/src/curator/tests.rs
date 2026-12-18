    use super::*;
    use super::engines::*;
    use super::triage_and_curate::*;
    use super::self_heal::*;
    use super::skills_and_projects::*;
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::fs;
    use chrono::Local;
    use serde_json::{json, Value};
    use crate::models::{Clue, CuratorEngineConfigInput, DiscoveredRepo, SubmitChangeInput};
    use crate::store::SevoStore;

    #[test]
    fn test_parse_curator_output_direct_envelope_and_fences() {
        // 1. Direct JSON
        let direct = r#"{"actions":[{"decision":"dismiss","source_clue_ids":["clue-1"],"reason":"琐事","kind":"","project":"","title":"","scene":"","target_note_id":"","target_slug":"","before_text":"","after_text":""}]}"#;
        let parsed = parse_curator_output(direct).expect("parse direct");
        assert_eq!(parsed.actions.len(), 1);
        assert_eq!(parsed.actions[0].decision, "dismiss");

        // 2. Wrapped CLI JSON envelope with markdown code fence inside result string
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"actions\":[{\"decision\":\"propose\",\"source_clue_ids\":[\"clue-2\"],\"reason\":\"\",\"kind\":\"新增\",\"project\":\"Sevo\",\"title\":\"测试提案\",\"scene\":\"排障沉淀\",\"target_note_id\":\"\",\"target_slug\":\"test-slug\",\"before_text\":\"\",\"after_text\":\"- 结论先行\",\"trigger_hint\":\"排查总编解析异常时阅读\"}]}\n```"
        })
        .to_string();
        let parsed2 = parse_curator_output(&wrapped).expect("parse wrapped");
        assert_eq!(parsed2.actions.len(), 1);
        assert_eq!(parsed2.actions[0].decision, "propose");
        assert_eq!(parsed2.actions[0].title, "测试提案");
        assert_eq!(parsed2.actions[0].trigger_hint, "排查总编解析异常时阅读");

        // 3. `dismiss` with `kind: "不适用"` (schema-compliant) also parses cleanly
        let dismiss_na = r#"{"actions":[{"decision":"dismiss","source_clue_ids":["clue-3"],"reason":"重复线索","kind":"不适用","project":"","title":"","scene":"","target_note_id":"","target_slug":"","before_text":"","after_text":"","trigger_hint":"","summary_points":[]}]}"#;
        let parsed3 = parse_curator_output(dismiss_na).expect("parse dismiss 不适用");
        assert_eq!(parsed3.actions.len(), 1);
        assert_eq!(parsed3.actions[0].decision, "dismiss");
        assert_eq!(parsed3.actions[0].kind, "不适用");
    }

    #[test]
    fn test_curator_schema_has_no_empty_enums_and_prompt_matches() {
        fn collect_enums(val: &Value, out: &mut Vec<String>) {
            match val {
                Value::Object(map) => {
                    if let Some(arr) = map.get("enum").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                out.push(s.to_string());
                            }
                        }
                    }
                    for v in map.values() {
                        collect_enums(v, out);
                    }
                }
                Value::Array(arr) => {
                    for v in arr {
                        collect_enums(v, out);
                    }
                }
                _ => {}
            }
        }

        let schema = build_curator_json_schema();
        let mut enum_vals = Vec::new();
        collect_enums(&schema, &mut enum_vals);
        assert!(
            enum_vals.iter().all(|s| !s.is_empty()),
            "schema enum must not contain empty strings: {enum_vals:?}"
        );
        assert!(enum_vals.iter().any(|s| s == "不适用"));

        let prompt = build_curator_prompt_with_rsi_feedback(&[], &[], &[], &[], &[]);
        assert!(prompt.contains("`dismiss` 时 `kind` 填 `\"不适用\"`"));
    }

    #[test]
    fn test_single_flight_guard_blocks_concurrent_and_releases() {
        {
            let _g1 = SingleFlightGuard::acquire_labeled("核查笔记代码").expect("first acquire");
            assert_eq!(
                current_curator_task_label().as_deref(),
                Some("核查笔记代码")
            );
            let err = SingleFlightGuard::acquire()
                .err()
                .expect("second acquire must fail");
            assert!(err.contains("正在提炼线索中"));
            assert!(err.contains("核查笔记代码"));
            assert!(is_busy_conflict_error(&err));
        }
        // Released after drop
        assert_eq!(current_curator_task_label(), None);
        let _g2 = SingleFlightGuard::acquire().expect("re-acquire after drop");
        assert_eq!(current_curator_task_label().as_deref(), Some("提炼任务"));
    }

    #[test]
    fn test_list_curator_engines_presets_and_custom_override() {
        let dir = std::env::temp_dir().join(format!("sevo-curator-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = SevoStore::open(dir.clone()).expect("open test store");

        let engines = list_curator_engines(&store).expect("list presets");
        assert!(engines.len() >= 13);
        assert_eq!(engines[0].id, "antigravity");
        assert_eq!(engines[0].protocol, "acp");
        assert_eq!(
            engines[0].args,
            vec![
                "acp".to_string(),
                "--include-default-customizations=false".to_string()
            ]
        );
        assert!(engines.iter().any(|e| e.id == "gemini" && e.args == vec!["--acp"]));
        assert!(engines.iter().any(|e| e.id == "kimi" && e.args == vec!["acp"]));
        assert!(engines.iter().any(|e| e.id == "opencode" && e.args == vec!["acp"]));
        assert!(engines.iter().any(|e| e.id == "codex" && e.protocol == "cli_codex"));
        let preferred_count = engines.iter().filter(|e| e.preferred).count();
        assert!(preferred_count <= 1);

        // Save custom ACP engine with model and verify persistence + reset/delete
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "my-custom-acp".to_string(),
                label: "自研 ACP 助手".to_string(),
                protocol: "acp".to_string(),
                command: "my-acp-bin".to_string(),
                args: vec!["--acp".to_string(), "--strict".to_string()],
                env: BTreeMap::from([("ACP_MODE".to_string(), "readonly".to_string())]),
                model: "my-model-pro".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: "测试自定义 ACP".to_string(),
            })
            .expect("save custom engine");
        store
            .save_curator_engine_models_cache(
                "my-custom-acp",
                &[crate::models::CuratorModelOption {
                    id: "my-model-pro".to_string(),
                    label: "My Model Pro".to_string(),
                    description: String::new(),
                }],
            )
            .expect("cache models");
        let after_add = list_curator_engines(&store).expect("list after add");
        let added = after_add
            .iter()
            .find(|e| e.id == "my-custom-acp")
            .expect("custom engine present");
        assert!(!added.builtin);
        assert_eq!(added.args, vec!["--acp", "--strict"]);
        assert_eq!(added.env.get("ACP_MODE").map(String::as_str), Some("readonly"));
        assert_eq!(added.model, "my-model-pro");
        assert_eq!(added.available_models.len(), 1);

        store
            .delete_curator_engine_override("my-custom-acp")
            .expect("delete custom engine");
        let after_del = list_curator_engines(&store).expect("list after del");
        assert!(!after_del.iter().any(|e| e.id == "my-custom-acp"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cli_builtin_model_candidates_and_silent_discover_guards() {
        let dir = std::env::temp_dir().join(format!("sevo-cli-models-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data_dir = dir.join("data");
        let home_dir = dir.join("home");
        fs::create_dir_all(home_dir.join(".claude")).expect("create .claude");
        fs::create_dir_all(home_dir.join(".codex")).expect("create .codex");

        let store = SevoStore::open(data_dir.clone()).expect("open test store");
        let engines = list_curator_engines(&store).expect("list presets");

        let claude = engines.iter().find(|e| e.id == "claude").expect("claude preset");
        let claude_ids: Vec<&str> = claude.available_models.iter().map(|m| m.id.as_str()).collect();
        assert!(claude_ids.contains(&"sonnet"));
        assert!(claude_ids.contains(&"opus"));
        assert!(claude_ids.contains(&"haiku"));

        let codex = engines.iter().find(|e| e.id == "codex").expect("codex preset");
        let codex_ids: Vec<&str> = codex.available_models.iter().map(|m| m.id.as_str()).collect();
        assert!(codex_ids.contains(&"gpt-5.4"));
        assert!(codex_ids.contains(&"gpt-5.3-codex"));
        assert!(codex_ids.contains(&"gpt-5.4-mini"));

        // Verify reading custom configured models from ~/.claude/settings.json and ~/.codex/config.toml
        fs::write(
            home_dir.join(".claude").join("settings.json"),
            r#"{"model": "claude-sonnet-4-5"}"#,
        )
        .expect("write claude settings");
        fs::write(
            home_dir.join(".codex").join("config.toml"),
            "model = \"gpt-5.3-codex\"\n",
        )
        .expect("write codex config");

        let claude_with_home = default_cli_models_with_home("claude", "cli_claude", Some(&home_dir));
        assert_eq!(claude_with_home[0].id, "claude-sonnet-4-5");
        assert_eq!(claude_with_home.len(), 4);

        let codex_with_home = default_cli_models_with_home("codex", "cli_codex", Some(&home_dir));
        assert_eq!(codex_with_home[0].id, "gpt-5.3-codex");
        assert_eq!(codex_with_home.len(), 3);

        // Verify remote HTTP API with empty api_key returns empty Ok without making network calls
        assert!(is_local_base_url("http://127.0.0.1:11434/v1"));
        assert!(is_local_base_url("http://localhost:8080/v1"));
        assert!(!is_local_base_url("https://api.deepseek.com/v1"));

        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "remote-no-key".to_string(),
                label: "Remote No Key".to_string(),
                protocol: "openai_api".to_string(),
                command: "http".to_string(),
                args: vec![],
                env: BTreeMap::new(),
                model: String::new(),
                base_url: "https://api.deepseek.com/v1".to_string(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .expect("save remote no key");
        let discovered =
            discover_curator_engine_models(data_dir.clone(), "remote-no-key").expect("silent empty");
        assert!(discovered.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_and_sanitize_project_organize_output() {
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"summary\":\"识别到弹幕工具系列多仓库\",\"suggestions\":[{\"action\":\"bind_repos\",\"target_project\":\"danmaku-catcher\",\"source_projects\":[],\"dir_paths\":[\"/work/danmaku-catcher\",\"/work/danmaku-catcher-mobile\",\"/work/hallucinated-repo\"],\"reason\":\"同属弹幕工具多端仓库\"},{\"action\":\"rename_project\",\"target_project\":\"danmaku-catcher\",\"source_projects\":[\"danmaku-catcher-mobile\",\"danmaku-catcher\",\"non-existent\"],\"dir_paths\":[],\"reason\":\"归并子仓库碎片项目名\"}]}\n```"
        })
        .to_string();

        let parsed = parse_project_organize_output(&wrapped).expect("parse wrapped organize output");
        assert_eq!(parsed.suggestions.len(), 2);

        let repos = vec![
            DiscoveredRepo {
                dir_path: "/work/danmaku-catcher".to_string(),
                repo_name: "danmaku-catcher".to_string(),
                mapped_project: None,
                remote_identity: None,
                matched_by_remote: false,
            },
            DiscoveredRepo {
                dir_path: "/work/danmaku-catcher-mobile".to_string(),
                repo_name: "danmaku-catcher-mobile".to_string(),
                mapped_project: None,
                remote_identity: None,
                matched_by_remote: false,
            },
        ];
        let existing: HashSet<String> = ["danmaku-catcher", "danmaku-catcher-mobile"]
            .into_iter()
            .map(String::from)
            .collect();

        let sanitized = sanitize_project_organize_suggestions(parsed.suggestions, &repos, &existing);
        assert_eq!(sanitized.len(), 2);
        assert_eq!(sanitized[0].action, "bind_repos");
        assert_eq!(
            sanitized[0].dir_paths,
            vec![
                "/work/danmaku-catcher".to_string(),
                "/work/danmaku-catcher-mobile".to_string()
            ]
        );
        assert_eq!(sanitized[1].action, "rename_project");
        assert_eq!(
            sanitized[1].source_projects,
            vec!["danmaku-catcher-mobile".to_string()]
        );
    }

    #[test]
    fn test_parse_triage_output_and_fast_engine_resolution() {
        let wrapped = json!({
            "type": "result",
            "result": "```json\n{\"decisions\":[{\"clue_id\":\"c1\",\"verdict\":\"keep\",\"priority\":5,\"reason\":\"明确用户纠正规范\"},{\"clue_id\":\"c2\",\"verdict\":\"dismiss\",\"priority\":1,\"reason\":\"过程态单测播报\"}]}\n```"
        })
        .to_string();
        let parsed = parse_triage_output(&wrapped).expect("parse triage output");
        assert_eq!(parsed.decisions.len(), 2);
        assert_eq!(parsed.decisions[0].verdict, "keep");
        assert_eq!(parsed.decisions[0].priority, 5);
        assert_eq!(parsed.decisions[1].verdict, "dismiss");

        // Verify noisy prose containing stray `{...}` before and after JSON still parses cleanly
        let noisy = "分析过程：涉及配置对象 `{foo: 1}`，初筛结果如下：\n{\"decisions\":[{\"clue_id\":\"c9\",\"verdict\":\"keep\",\"priority\":4,\"reason\":\"包含真实锚点\"}]}\n备注：已过滤 `{bar}` 噪音。";
        let parsed_noisy = parse_triage_output(noisy).expect("parse noisy triage output");
        assert_eq!(parsed_noisy.decisions.len(), 1);
        assert_eq!(parsed_noisy.decisions[0].clue_id, "c9");

        // Verify resolve_fast_engine supports same-engine lighter model override
        let dir = std::env::temp_dir().join(format!(
            "sevo-fast-engine-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let store = SevoStore::open(dir.clone()).expect("open test store");
        let existing_bin = std::env::current_exe()
            .expect("current exe")
            .to_string_lossy()
            .to_string();
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "primary-test".to_string(),
                label: "主力引擎".to_string(),
                protocol: "acp".to_string(),
                command: existing_bin,
                args: vec!["--acp".to_string()],
                env: BTreeMap::new(),
                model: "claude-opus".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .expect("save primary engine");
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "deepseek-api".to_string(),
                label: "DeepSeek API".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: Vec::new(),
                env: BTreeMap::new(),
                model: "deepseek-chat".to_string(),
                base_url: "https://api.deepseek.com/v1".to_string(),
                api_key: "sk-test".to_string(),
                enabled: true,
                note: "便宜快模型".to_string(),
            })
            .expect("save openai_api engine");

        let mut auto = store.get_automation_settings().unwrap();
        auto.quality_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "primary-test".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            reasoning_effort: String::new(),
        }];
        auto.fast_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "deepseek-api".to_string(),
            model: "deepseek-chat".to_string(),
            reasoning_effort: String::new(),
        }];
        store.save_automation_settings(&auto).expect("save auto");

        let quality = resolve_quality_engine(&store, None).expect("resolve quality engine");
        assert_eq!(quality.id, "primary-test");
        assert_eq!(quality.model, "claude-sonnet-4-5");

        let fast = resolve_fast_engine(&store).expect("resolve fast engine");
        assert_eq!(fast.id, "deepseek-api");
        assert_eq!(fast.protocol, "openai_api");
        assert_eq!(fast.model, "deepseek-chat");
        assert_eq!(fast.base_url, "https://api.deepseek.com/v1");

        // Same-engine lighter model override still works cleanly
        auto.fast_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "primary-test".to_string(),
            model: "gemini-flash-lite".to_string(),
            reasoning_effort: "low".to_string(),
        }];
        store.save_automation_settings(&auto).expect("save same-engine fast");
        let fast2 = resolve_fast_engine(&store).expect("resolve same-engine fast");
        assert_eq!(fast2.id, "primary-test");
        assert_eq!(fast2.model, "gemini-flash-lite");
        assert_eq!(fast2.reasoning_effort, "low");

        // Empty fast_slots automatically follows quality_slots
        auto.fast_slots.clear();
        store.save_automation_settings(&auto).expect("save follow quality");
        let fast3 = resolve_fast_engine(&store).expect("resolve follow quality fast");
        assert_eq!(fast3.id, "primary-test");
        assert_eq!(fast3.model, "claude-sonnet-4-5");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_curator_dynamic_context_selection_and_catalog_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-curator-ctx-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = SevoStore::open(dir.clone()).expect("open test store");

        // Create 16 notes in project "zhengdian" so legacy take(6) would have truncated older notes
        let modeldial_note = store
            .create_note(
                "zhengdian",
                "ModelDial 计费与鉴权契约",
                "# ModelDial 计费与鉴权契约\n\n- 严禁客户端直传计费总额，必须由后端校验 ModelDial token。\n",
            )
            .unwrap();
        let mobbin_note = store
            .create_note(
                "zhengdian",
                "Mobbin 视觉走查基线",
                "# Mobbin 视觉走查基线\n\n- 卡片圆角统一 16pt，参照 Mobbin iOS 基准规范。\n",
            )
            .unwrap();
        for i in 1..=14 {
            store
                .create_note(
                    "zhengdian",
                    &format!("日常常规笔记 {i:02}"),
                    &format!("# 日常常规笔记 {i:02}\n\n- 第 {i} 条占位内容用于模拟超过 6 篇的大库。\n"),
                )
                .unwrap();
        }
        let global_note = store
            .create_note(
                "通用",
                "Swift 并发安全基线",
                "# Swift 并发安全基线\n\n- 主线程 UI 更新统一标注 @MainActor。\n",
            )
            .unwrap();

        let clue = store
            .drop_clue(crate::models::DropClueInput {
                project: "zhengdian".to_string(),
                title: "ModelDial 请求缺少签名校验".to_string(),
                summary: "排查 ModelDial token 扣费异常".to_string(),
                snippet: Some("ModelDial token 必须走服务端验签".to_string()),
                anchors: vec!["ios/Sources/ModelDialClient.swift".to_string()],
                signal_kind: Some("troubleshooting".to_string()),
                project_path: None,
                ..Default::default()
            })
            .unwrap();
        let mut clue_with_link = clue;
        clue_with_link.related_note_id = mobbin_note.id.clone();

        let (existing_notes, other_catalog, valid_ids) =
            collect_curator_context_notes(&store, &[clue_with_link.clone()]);

        // Both the older ModelDial note (recalled via FTS5) and Mobbin note (via related_note_id) must be in full context
        assert!(
            existing_notes.len() <= 14,
            "full notes capped at 14, got {}",
            existing_notes.len()
        );
        assert!(
            existing_notes.iter().any(|(id, _, _, _, _)| id == &modeldial_note.id),
            "FTS5 recall must pull older ModelDial note past legacy take(6)"
        );
        assert!(
            existing_notes.iter().any(|(id, _, _, _, _)| id == &mobbin_note.id),
            "related_note_id must pull Mobbin note into full context"
        );
        // All 17 personal notes across zhengdian + 通用 must be represented in valid_ids and split between full + catalog
        assert!(valid_ids.contains(&global_note.id));
        assert_eq!(existing_notes.len() + other_catalog.len(), 17);

        // Background curator recall must NOT inflate hit_count!
        assert_eq!(store.read_note(&modeldial_note.id).unwrap().hit_count, 0);
        assert_eq!(store.read_note(&mobbin_note.id).unwrap().hit_count, 0);

        let prompt = build_curator_prompt_with_rsi_feedback(
            &[clue_with_link],
            &existing_notes,
            &other_catalog,
            &[],
            &["clue-old-1:note-old-1".to_string()],
        );
        assert!(prompt.contains("整篇归并 + 投递/拆分/升格"));
        assert!(prompt.contains("严禁错归 `通用`"));
        assert!(prompt.contains("整篇完整新版 Markdown"));
        assert!(prompt.contains("同项目与通用其余已有笔记目录"));
        assert!(prompt.contains("clue-old-1:note-old-1"));
        assert!(prompt.contains("函数签名、结构体字段、目录树或配置默认值"));
        assert!(prompt.contains("优先点明根因边界"));

        let triage_prompt = build_triage_prompt(&json!({"clues": []}));
        assert!(triage_prompt.contains("纯复述代码/类型事实与机械规则"));
        assert!(triage_prompt.contains("编译器、类型检查或单测直接拦截"));

        // Verify whole-note auto-fill for UPDATE (before_text = "") and DELETE (after_text = "")
        let target = store
            .create_note(
                "zhengdian",
                "缓存策略契约",
                "# 缓存策略契约\n\n- 旧规则：默认 TTL 60s\n",
            )
            .unwrap();
        let (update_before, update_after) = normalize_whole_note_merge_fields(
            &store,
            "修正",
            &target.id,
            "",
            "# 缓存策略契约\n\n- 新规则：默认 TTL 300s 并校验版本号\n",
        );
        assert_eq!(update_before, target.content);
        assert!(update_after.contains("300s"));

        let (delete_before, delete_after) =
            normalize_whole_note_merge_fields(&store, "清理", &target.id, "", "");
        assert_eq!(delete_before, target.content);
        assert_eq!(delete_after, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_select_priority_curation_batch_prioritizes_recurrence_mcp_and_same_project() {
        let make_clue = |id: &str,
                         project: &str,
                         source: &str,
                         signal_kind: &str,
                         priority: u8,
                         related_note_id: &str,
                         related_skill_slug: &str,
                         created_at: &str| Clue {
            id: id.to_string(),
            source: source.to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: project.to_string(),
            signal_kind: signal_kind.to_string(),
            title: id.to_string(),
            summary: String::new(),
            anchors: vec![],
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: created_at.to_string(),
            occurred_at: created_at.to_string(),
            triage_status: "keep".to_string(),
            triage_priority: priority,
            triage_reason: String::new(),
            related_note_id: related_note_id.to_string(),
            related_skill_slug: related_skill_slug.to_string(),
        };

        let mut clues = Vec::new();
        // 10 low-priority clues in another project with newer timestamps
        for i in 0..10 {
            clues.push(make_clue(
                &format!("low-other-{i:02}"),
                "other-proj",
                "codex",
                "踩坑排障",
                1,
                "",
                "",
                "2026-12-05 12:30:00",
            ));
        }
        // High-scoring clue in other-proj (mcp + user correction = 500 + 300 + 200 = 1000)
        clues.push(make_clue(
            "mcp-other",
            "other-proj",
            "mcp",
            "用户纠正",
            4,
            "",
            "",
            "2026-12-05 11:00:00",
        ));
        // Skill recurrence clue in other-proj (1000 + 150 = 1150)
        clues.push(make_clue(
            "skill-rec-other",
            "other-proj",
            "claude",
            "踩坑排障",
            3,
            "",
            "release-gate",
            "2026-12-05 10:00:00",
        ));

        // Top-scoring recurrence clue in zhengdian (1000 + 300 + 200 = 1500)
        clues.push(make_clue(
            "rec-zhengdian",
            "zhengdian",
            "claude",
            "用户纠正",
            4,
            "personal-zhengdian-boot",
            "",
            "2026-12-05 09:00:00",
        ));
        // MCP clue in zhengdian (500 + 150 = 650)
        clues.push(make_clue(
            "mcp-zhengdian",
            "zhengdian",
            "mcp",
            "外部记忆",
            3,
            "",
            "",
            "2026-12-05 09:05:00",
        ));
        // Lower-priority clue in zhengdian (50), must still cluster into zhengdian batch before other-proj
        clues.push(make_clue(
            "low-zhengdian",
            "zhengdian",
            "codex",
            "踩坑排障",
            1,
            "",
            "",
            "2026-12-05 08:00:00",
        ));

        let batch = select_priority_curation_batch(&clues, 5);
        assert_eq!(
            batch,
            vec![
                "low-zhengdian",
                "rec-zhengdian",
                "mcp-zhengdian",
                "skill-rec-other",
                "mcp-other",
            ]
        );
        assert!(select_priority_curation_batch(&clues, 0).is_empty());
        assert!(select_priority_curation_batch(&[], 8).is_empty());
    }

    #[test]
    fn test_parse_self_heal_output_three_decisions() {
        let valid_update = r##"{"decision":"update","title":"更新路径","trigger_hint":"测试","scene":"重命名","before_text":"","after_text":"# 新版\n内容"}"##;
        assert_eq!(parse_self_heal_output(valid_update).unwrap().decision, "update");

        let empty_update = r#"{"decision":"update","title":"更新路径","trigger_hint":"测试","scene":"重命名","before_text":"","after_text":"   "}"#;
        assert!(parse_self_heal_output(empty_update).is_err());

        let valid_delete = r#"{"decision":"delete","title":"清理过时笔记：《旧方案》","trigger_hint":"","scene":"旧模块已废弃","before_text":"","after_text":""}"#;
        assert_eq!(parse_self_heal_output(valid_delete).unwrap().decision, "delete");

        let wrapped_keep = serde_json::json!({
            "result": r#"{"decision":"keep","title":"","trigger_hint":"","scene":"缺失路径仅系历史备注，核心规则仍吻合现存源码","before_text":"","after_text":""}"#
        })
        .to_string();
        let parsed_keep = parse_self_heal_output(&wrapped_keep).unwrap();
        assert_eq!(parsed_keep.decision, "keep");
        assert!(parsed_keep.after_text.is_empty());
    }

    #[test]
    fn test_gather_stale_anchor_repo_evidence_captures_git_history_dir_and_symbols() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-stale-evidence-{}-{}",
            std::process::id(),
            Local::now().timestamp_millis()
        ));
        let utils_dir = repo_dir.join("src").join("utils");
        fs::create_dir_all(&utils_dir).unwrap();

        let run_git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Sevo Test"]);
        run_git(&["config", "user.email", "sevo-test@example.com"]);

        fs::write(
            utils_dir.join("utilities.ts"),
            "export function groupByKey<T>(items: T[]) { return items; }\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src").join("index.ts"),
            "import { groupByKey } from './utils/utilities';\nexport const run = () => groupByKey([]);\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "feat: add initial utilities helper"]);

        run_git(&["rm", "src/utils/utilities.ts"]);
        fs::create_dir_all(&utils_dir).unwrap();
        fs::write(
            utils_dir.join("collections.ts"),
            "export function groupByKey<T>(items: T[], key: keyof T) {\n  return items;\n}\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src").join("index.ts"),
            "import { groupByKey } from './utils/collections';\nexport const run = () => groupByKey([], 'id' as never);\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "refactor: replace utilities.ts with collections.ts"]);

        let note_content = "# 集合分组工具约定\n\n- 工具函数 `groupByKey` 位于 `src/utils/utilities.ts`，入口文件 `src/index.ts` 直接调用它。\n";
        let evidence = gather_stale_anchor_repo_evidence(
            note_content,
            &["src/utils/utilities.ts".to_string()],
            &[repo_dir.to_string_lossy().to_string()],
        );

        assert!(!evidence.is_empty());
        assert!(
            evidence.chars().count() <= 3600,
            "evidence exceeded 3600 chars: {}",
            evidence.chars().count()
        );
        assert!(
            evidence.contains("utilities.ts") && evidence.contains("add initial utilities helper"),
            "missing git history for utilities.ts:\n{evidence}"
        );
        assert!(
            evidence.contains("collections.ts"),
            "missing existing dir file collections.ts:\n{evidence}"
        );
        assert!(
            evidence.contains("src/index.ts") && evidence.contains("groupByKey"),
            "missing existing anchor snippet or symbol hit:\n{evidence}"
        );

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_is_repo_clean_and_settled_on_default_branch() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-git-gate-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&repo_dir);
        fs::create_dir_all(&repo_dir).unwrap();

        let run_git_env = |args: &[&str], envs: &[(&str, &str)]| {
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(&repo_dir).args(args);
            for (k, v) in envs {
                cmd.env(k, v);
            }
            let output = cmd.output().expect("run git");
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_git_env(&["init", "-b", "main"], &[]);
        run_git_env(&["config", "user.name", "Sevo Test"], &[]);
        run_git_env(&["config", "user.email", "sevo-test@example.com"], &[]);

        fs::write(repo_dir.join("app.rs"), "fn main() {}\n").unwrap();
        run_git_env(&["add", "app.rs"], &[]);
        run_git_env(&["commit", "-m", "feat: fresh commit"], &[]);

        let dirs = vec![repo_dir.to_string_lossy().to_string()];

        // 1. main clean with fresh commit -> false when min_idle_secs = 900
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 900));

        // 2. feature branch feat/wip -> false
        run_git_env(&["checkout", "-b", "feat/wip"], &[]);
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 0));

        // 3. back to main with tracked modification -> false
        run_git_env(&["checkout", "main"], &[]);
        fs::write(repo_dir.join("app.rs"), "fn main() { println!(\"wip\"); }\n").unwrap();
        assert!(!is_repo_clean_and_settled_on_default_branch(&dirs, 0));

        // 4. main clean with commit backdated 20 minutes -> true when min_idle_secs = 900
        run_git_env(&["checkout", "--", "app.rs"], &[]);
        let old_ts = chrono::Utc::now().timestamp() - 1200;
        let old_git_date = format!("@{old_ts} +0000");
        run_git_env(
            &["commit", "--amend", "--no-edit", "--date", &old_git_date],
            &[
                ("GIT_AUTHOR_DATE", &old_git_date),
                ("GIT_COMMITTER_DATE", &old_git_date),
            ],
        );
        assert!(is_repo_clean_and_settled_on_default_branch(&dirs, 900));

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_skill_routed_clue_exclusion_and_note_cooldown_gate() {
        let data_dir = std::env::temp_dir().join(format!(
            "sevo-curator-gate-test-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&data_dir);
        let skill_dir = data_dir.join("skills").join("release-workflow");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: release-workflow\ndescription: \"Release desktop build\"\n---\n# Release\n",
        )
        .unwrap();

        let now = Local::now();
        let recent_ts = (now - chrono::Duration::hours(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_ts = (now - chrono::Duration::hours(8))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let mut note_updated_at_map = HashMap::new();
        note_updated_at_map.insert("note-recent".to_string(), recent_ts);
        note_updated_at_map.insert("note-old".to_string(), old_ts);

        let skill_clue = Clue {
            id: "clue-skill-1".to_string(),
            source: "tspace".to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: "sevo".to_string(),
            signal_kind: "踩坑排障".to_string(),
            title: "release-workflow 缺步".to_string(),
            summary: "需要补齐签名".to_string(),
            anchors: Vec::new(),
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            occurred_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            triage_status: "keep".to_string(),
            triage_priority: 4,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: "release-workflow".to_string(),
        };
        assert!(clue_is_routed_to_managed_skill(&data_dir, &skill_clue));

        let unconfigured_skill_clue = Clue {
            related_skill_slug: "non-existent-skill".to_string(),
            ..skill_clue.clone()
        };
        assert!(!clue_is_routed_to_managed_skill(
            &data_dir,
            &unconfigured_skill_clue
        ));

        let recent_p4_clue = Clue {
            id: "clue-note-p4".to_string(),
            signal_kind: "踩坑排障".to_string(),
            triage_priority: 4,
            related_note_id: "note-recent".to_string(),
            related_skill_slug: String::new(),
            ..skill_clue.clone()
        };
        assert!(clue_is_in_note_micro_edit_cooldown(
            &recent_p4_clue,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let recent_p5_correction = Clue {
            id: "clue-note-p5".to_string(),
            signal_kind: "用户纠正".to_string(),
            triage_priority: 5,
            related_note_id: "note-recent".to_string(),
            related_skill_slug: String::new(),
            ..skill_clue.clone()
        };
        assert!(!clue_is_in_note_micro_edit_cooldown(
            &recent_p5_correction,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let expired_p4_clue = Clue {
            id: "clue-note-old".to_string(),
            related_note_id: "note-old".to_string(),
            ..recent_p4_clue
        };
        assert!(!clue_is_in_note_micro_edit_cooldown(
            &expired_p4_clue,
            &note_updated_at_map,
            now,
            AUTO_NOTE_COOLDOWN_SECS
        ));

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn test_should_flush_kept_clues() {
        let now = Local::now();
        let recent_ts = (now - chrono::Duration::minutes(10))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_ts = (now - chrono::Duration::minutes(35))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();

        let mk_clue = |id: &str, created_at: &str| Clue {
            id: id.to_string(),
            source: "tspace".to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: "sevo".to_string(),
            signal_kind: "踩坑排障".to_string(),
            title: format!("clue-{id}"),
            summary: "summary".to_string(),
            anchors: Vec::new(),
            snippet: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: created_at.to_string(),
            occurred_at: String::new(),
            triage_status: "keep".to_string(),
            triage_priority: 4,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: String::new(),
        };

        // 1. Empty -> false even on manual
        assert!(!should_flush_kept_clues(&[], 3, "manual", now));

        // 2. Manual trigger with 1 tail clue -> immediately true
        let one_recent = vec![mk_clue("c1", &recent_ts)];
        assert!(should_flush_kept_clues(&one_recent, 3, "manual", now));

        // 3. Auto trigger with 1 recent clue (< 3 and < 30 min) -> false (wait for batch)
        assert!(!should_flush_kept_clues(&one_recent, 3, "auto", now));

        // 4. Auto trigger reaching min_clues_to_curate -> true
        let three_recent = vec![
            mk_clue("c1", &recent_ts),
            mk_clue("c2", &recent_ts),
            mk_clue("c3", &recent_ts),
        ];
        assert!(should_flush_kept_clues(&three_recent, 3, "auto", now));

        // 5. Auto trigger with 2 tail clues idle >= 30 min -> true (tail flush)
        let two_old = vec![mk_clue("c1", &old_ts), mk_clue("c2", &old_ts)];
        assert!(should_flush_kept_clues(&two_old, 3, "auto", now));

        // 6. Auto trigger with 1 old + 1 recent (< 30 min since latest) -> false
        let mixed = vec![mk_clue("c1", &old_ts), mk_clue("c2", &recent_ts)];
        assert!(!should_flush_kept_clues(&mixed, 3, "auto", now));
    }

    #[test]
    fn test_collect_repo_agent_docs_and_managed_skills_digest_and_prompts() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-docs-digest-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("repo-alpha");
        fs::create_dir_all(repo_dir.join("src-tauri")).unwrap();
        fs::create_dir_all(repo_dir.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(repo_dir.join(".worktrees/wt-1")).unwrap();
        fs::create_dir_all(repo_dir.join("a/b/c/d")).unwrap();

        fs::write(
            repo_dir.join("AGENTS.md"),
            "# Alpha 架构文档\n\n- 核心状态机由 `src/state.rs` 维护\n- 提交前运行 cargo test\n",
        )
        .unwrap();
        fs::write(
            repo_dir.join("src-tauri/CLAUDE.md"),
            "# Rust 后端约定\n\n- 所有 SQLite 查询走 `store.rs` 连接锁\n",
        )
        .unwrap();
        // Should be skipped
        fs::write(repo_dir.join("node_modules/pkg/AGENTS.md"), "# 忽略依赖文档\n").unwrap();
        fs::write(repo_dir.join(".worktrees/wt-1/AGENTS.md"), "# 忽略工作树\n").unwrap();
        fs::write(repo_dir.join("a/b/c/d/AGENTS.md"), "# 忽略深层文档\n").unwrap();

        let store = SevoStore::open(data_dir.clone()).unwrap();
        store
            .add_project_path("alpha", &repo_dir.to_string_lossy())
            .unwrap();

        let skill_dir = data_dir.join("skills/edgedrop-share");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: edgedrop-share\ndescription: \"使用 EdgeDrop 与 go.vme 生成临时文件短链\"\n---\n\n# EdgeDrop\n",
        )
        .unwrap();

        let docs_digest = collect_repo_agent_docs_digest(&store, &["alpha".to_string()], 2400);
        assert!(docs_digest.contains("AGENTS.md"));
        assert!(docs_digest.contains("src-tauri/CLAUDE.md"));
        assert!(!docs_digest.contains("忽略依赖文档"));
        assert!(!docs_digest.contains("忽略工作树"));
        assert!(!docs_digest.contains("忽略深层文档"));

        let skills_digest = collect_managed_skills_digest(&data_dir, 1000);
        assert!(skills_digest.contains("edgedrop-share"));
        assert!(skills_digest.contains("go.vme"));

        let prompt = build_curator_prompt_with_context(
            &[],
            &[],
            &[],
            &[],
            &[],
            &docs_digest,
            &skills_digest,
        );
        assert!(prompt.contains("AGENTS.md / CLAUDE.md"));
        assert!(prompt.contains("已托管工作流 Skills"));
        assert!(prompt.contains("严禁把仓库自带文档重复抄入笔记库"));

        let triage = build_triage_prompt(&json!({"clues": [], "repo_agent_docs_digest": docs_digest}));
        assert!(triage.contains("repo_agent_docs_digest"));
        assert!(triage.contains("AGENTS.md / CLAUDE.md"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_gather_stale_anchor_repo_evidence_handles_missing_symbol_git_history() {
        let repo_dir = std::env::temp_dir().join(format!(
            "sevo-stale-sym-evidence-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&repo_dir);
        fs::create_dir_all(repo_dir.join("src")).unwrap();

        let run_git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo_dir)
                .args(args)
                .output()
                .expect("run git");
            assert!(output.status.success());
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "Sevo Test"]);
        run_git(&["config", "user.email", "sevo-test@example.com"]);

        fs::write(
            repo_dir.join("src/share.ts"),
            "export const shareCardStyleKey = 'classic';\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "feat: add shareCardStyleKey"]);

        fs::write(
            repo_dir.join("src/share.ts"),
            "export const modernCardTheme = 'glass';\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "refactor: drop shareCardStyleKey"]);

        let evidence = gather_stale_anchor_repo_evidence(
            "# 分享样式\n\n- 读取 `shareCardStyleKey`。\n",
            &["symbol:shareCardStyleKey".to_string()],
            &[repo_dir.to_string_lossy().to_string()],
        );
        assert!(
            evidence.contains("shareCardStyleKey")
                && evidence.contains("drop shareCardStyleKey"),
            "missing git -S symbol history:\n{evidence}"
        );

        let _ = fs::remove_dir_all(&repo_dir);
    }

    #[test]
    fn test_v075_hygiene_probes_repo_skill_dup_duplicate_merge_and_bloat() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-probes-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("my-proj");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::write(
            repo_dir.join("AGENTS.md"),
            "# 支付回调架构\n\n- 回调幂等校验必须使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
        )
        .unwrap();

        let skill_dir = data_dir.join("skills/edgedrop-share");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: edgedrop-share\ndescription: \"EdgeDrop 传输与 go.vme 短链\"\n---\n\n# EdgeDrop\n\n1. 上传至 `go.vme` 并生成 `edgedrop` 短链。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        store
            .add_project_path("my-proj", &repo_dir.to_string_lossy())
            .unwrap();

        // 1. Repo AGENTS.md duplicate note (unpinned)
        let n_repo_dup = store
            .create_note(
                "my-proj",
                "支付回调幂等校验与订单状态流转",
                "# 支付回调幂等校验与订单状态流转\n\n- 回调幂等校验使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
            )
            .unwrap();
        // 2. Managed Skill duplicate note (unpinned)
        let n_skill_dup = store
            .create_note(
                "my-proj",
                "EdgeDrop 短链工具说明",
                "# EdgeDrop 短链工具说明\n\n- 通过 `edgedrop` 上传文件并生成 `go.vme` 临时短链。\n",
            )
            .unwrap();
        // 3. Pinned note matching AGENTS.md must NOT be flagged as repo_or_skill_dup
        let n_pinned_doc = store
            .create_note(
                "my-proj",
                "支付回调幂等校验硬规范",
                "# 支付回调幂等校验硬规范\n\n- 回调幂等校验必须使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_pinned_doc.id, true).unwrap();

        let mut pdirs = HashMap::new();
        pdirs.insert(
            "my-proj".to_string(),
            vec![repo_dir.to_string_lossy().to_string()],
        );
        let dups = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs);
        assert!(
            dups.iter()
                .any(|d| d.note_id == n_repo_dup.id && d.source_ref == "repo:AGENTS.md"),
            "expected repo:AGENTS.md dup: {dups:?}"
        );
        assert!(
            dups.iter()
                .any(|d| d.note_id == n_skill_dup.id && d.source_ref == "skill:edgedrop-share"),
            "expected skill:edgedrop-share dup: {dups:?}"
        );
        assert!(!dups.iter().any(|d| d.note_id == n_pinned_doc.id));

        // 4. Duplicate note pair in same project (proprietary English topic word `modeldial`)
        let n_md_primary = store
            .create_note(
                "my-proj",
                "ModelDial 评分权重与基准接口",
                "# ModelDial 评分权重与基准接口\n\n- 评分权重来自 `modeldial_weights`。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_md_primary.id, true).unwrap();
        store
            .update_note_trigger(&n_md_primary.id, "查询 ModelDial 评分权重与数据接口时查阅")
            .unwrap();
        let n_md_secondary = store
            .create_note(
                "my-proj",
                "ModelDial 评分接口入口",
                "# ModelDial 评分接口入口\n\n- 补充记录 ModelDial 数据接口路径。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_md_secondary.id, "查询 ModelDial 评分数据接口时查阅")
            .unwrap();

        let pairs = find_duplicate_note_pair_candidates(&store);
        assert!(
            pairs
                .iter()
                .any(|p| p.primary_id == n_md_primary.id && p.secondary_id == n_md_secondary.id),
            "expected duplicate pair for modeldial: {pairs:?}"
        );

        // 5. Bloat threshold alignment: pinned > 420 is bloat, non-pinned <= 750 is NOT bloat, non-pinned > 750 IS bloat
        let bloated_text = format!(
            "# 臃肿置顶红线\n\n{}\n",
            "这是一段超长且可进一步脱水精炼的规则细节说明。".repeat(22)
        );
        assert!(bloated_text.chars().count() > 420);
        let n_bloat = store
            .create_note("my-proj", "臃肿置顶红线", &bloated_text)
            .unwrap();
        store.toggle_note_pin(&n_bloat.id, true).unwrap();

        let normal_620 = format!(
            "# 中等篇幅非置顶笔记\n\n{}\n",
            "这是一段六百字左右、允许自动入库的普通避坑笔记。".repeat(26)
        );
        let normal_620_len = normal_620.chars().count();
        assert!((550..=750).contains(&normal_620_len), "len={normal_620_len}");
        let n_normal_620 = store
            .create_note("my-proj", "中等篇幅非置顶笔记", &normal_620)
            .unwrap();

        let bloat_800 = format!(
            "# 超长非置顶笔记\n\n{}\n",
            "这是一段超过七百五十字的非置顶臃肿笔记内容示例。".repeat(36)
        );
        assert!(bloat_800.chars().count() > 750);
        let n_bloat_800 = store
            .create_note("my-proj", "超长非置顶笔记", &bloat_800)
            .unwrap();

        let bloats = find_bloat_note_candidates(&store);
        assert!(
            bloats.iter().any(|b| b.note_id == n_bloat.id && b.char_count > 420),
            "expected bloated pinned note candidate: {bloats:?}"
        );
        assert!(
            !bloats.iter().any(|b| b.note_id == n_normal_620.id),
            "non-pinned note <= 750 chars must NOT be marked bloated: {bloats:?}"
        );
        assert!(
            bloats.iter().any(|b| b.note_id == n_bloat_800.id && b.char_count > 750),
            "non-pinned note > 750 chars must be marked bloated: {bloats:?}"
        );
        assert!(!bloats.iter().any(|b| b.note_id == n_skill_dup.id));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_v075_calibrated_skill_dup_and_project_self_term_exclusion() {
        let base = std::env::temp_dir().join(format!(
            "sevo-v075-calibrated-probes-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");

        // Unrelated skill `douyin-open-cli` sharing generic words like "session/task/cli/open"
        let dy_dir = data_dir.join("skills/douyin-open-cli");
        fs::create_dir_all(&dy_dir).unwrap();
        fs::write(
            dy_dir.join("SKILL.md"),
            "---\nname: douyin-open-cli\ndescription: \"通过 douyin-open-cli 执行抖音开放平台发布与会话任务校验\"\n---\n\n# 抖音 Open CLI\n\n1. 仅允许父任务调度子任务关闭会话状态。\n",
        )
        .unwrap();

        let store = SevoStore::open(data_dir).unwrap();

        // 1. TSpace note must NOT falsely match `skill:douyin-open-cli`
        let n_tspace = store
            .create_note(
                "sevo",
                "TSpace 子任务只能由父会话关闭",
                "# TSpace 子任务只能由父会话关闭\n\n- 仅允许父会话调用管理接口关闭子任务，禁止子任务自闭环或跨任务越权关闭。\n",
            )
            .unwrap();
        let dups = find_repo_doc_or_skill_duplicate_candidates(&store, &HashMap::new());
        assert!(
            !dups.iter().any(|d| d.note_id == n_tspace.id),
            "unrelated note must NOT match douyin-open-cli: {dups:?}"
        );

        // 2. Two unrelated notes under `demo-bot` sharing project name `demo` must NOT pair as duplicates
        let n_grafana = store
            .create_note(
                "demo-bot",
                "飞牛 NAS 看板 Grafana 3030",
                "# 飞牛 NAS 看板 Grafana 3030\n\n- Grafana 看板端口 3030。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_grafana.id, "排查 demo NAS Grafana 看板时查阅")
            .unwrap();
        let n_market = store
            .create_note(
                "demo-bot",
                "demo 市场、疲劳与 Memory",
                "# demo 市场、疲劳与 Memory\n\n- demo 市场订单与任务调度检查。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&n_market.id, "开发 demo 市场订单或 Memory 序列化时查阅")
            .unwrap();

        let pairs = find_duplicate_note_pair_candidates(&store);
        assert!(
            !pairs.iter().any(|p| {
                (p.primary_id == n_grafana.id && p.secondary_id == n_market.id)
                    || (p.primary_id == n_market.id && p.secondary_id == n_grafana.id)
            }),
            "project self-term `demo` must NOT falsely pair unrelated notes: {pairs:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_step2_find_contaminated_global_note_candidates_zero_hardcode() {
        let base = std::env::temp_dir().join(format!(
            "sevo-curator-step2-scope-{}",
            std::process::id()
        ));
        let alpha_repo = base.join("alpha-client");
        let sevo_repo = base.join("sevo");
        let data_dir = base.join("data");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(alpha_repo.join("src")).unwrap();
        fs::create_dir_all(sevo_repo.join("src")).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(alpha_repo.join("src").join("alpha_entry.ts"), "export {};\n").unwrap();
        fs::write(alpha_repo.join("src").join("shared.ts"), "export {};\n").unwrap();
        fs::write(sevo_repo.join("src").join("shared.ts"), "export {};\n").unwrap();

        let store = SevoStore::open(data_dir.clone()).unwrap();
        store
            .add_project_path("alpha-client", &alpha_repo.to_string_lossy())
            .unwrap();
        store
            .add_project_path("sevo", &sevo_repo.to_string_lossy())
            .unwrap();

        let n_clean = store
            .create_note(
                "通用",
                "跨项目编码约定",
                "# 跨项目编码约定\n\n- 调用 `sevo_read` 或检查 `src/shared.ts` 时先核对参数。\n",
            )
            .unwrap();
        let n_mention = store
            .create_note(
                "通用",
                "启动超时排查",
                "# 启动超时排查\n\n- 排查 alpha-client 本地启动阻塞时检查端口。\n",
            )
            .unwrap();
        let n_path = store
            .create_note(
                "通用",
                "入口校验路径",
                "# 入口校验路径\n\n- 修改 `src/alpha_entry.ts` 后必须重新生成。\n",
            )
            .unwrap();

        let candidates = find_contaminated_global_note_candidates(&store);
        assert!(
            !candidates.iter().any(|c| c.note_id == n_clean.id),
            "snake_case `sevo_read` and multi-repo `src/shared.ts` must NOT falsely trigger: {candidates:?}"
        );
        let c_mention = candidates
            .iter()
            .find(|c| c.note_id == n_mention.id)
            .expect("explicit project mention in [通用] must be detected");
        assert!(c_mention
            .matched_projects
            .iter()
            .any(|p| p == "alpha-client"));

        let c_path = candidates
            .iter()
            .find(|c| c.note_id == n_path.id)
            .expect("exclusive repo file path in [通用] must be detected");
        assert!(c_path.matched_projects.iter().any(|p| p == "alpha-client"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_step2_extended_self_heal_and_curator_causal_strategies() {
        // 1. parse_self_heal_output validates re_route, split_scope, promote_skill
        let valid_reroute = r#"{"decision":"re_route","title":"归位至 alpha-client","trigger_hint":"修改 alpha-client 时查阅","scene":"仅适用 alpha-client","target_project":"alpha-client","pinned":true,"before_text":"old","after_text":"new"}"#;
        let parsed_rr = parse_self_heal_output(valid_reroute).unwrap();
        assert_eq!(parsed_rr.decision, "re_route");
        assert_eq!(parsed_rr.target_project, "alpha-client");
        assert_eq!(parsed_rr.pinned, Some(true));

        let invalid_reroute_empty = r#"{"decision":"re_route","title":"缺少目标项目","trigger_hint":"测试","scene":"无效","target_project":"","before_text":"old","after_text":"new"}"#;
        assert!(parse_self_heal_output(invalid_reroute_empty).is_err());

        let valid_split = r#"{"decision":"split_scope","title":"拆分规则","trigger_hint":"提交前","scene":"剥离专属条款","before_text":"old","after_text":"clean","split_note":{"project":"alpha-client","title":"专属构建","trigger_hint":"构建 alpha-client 时查阅","content":"内容"}}"#;
        let parsed_sp = parse_self_heal_output(valid_split).unwrap();
        assert_eq!(parsed_sp.decision, "split_scope");
        assert_eq!(parsed_sp.split_note.as_ref().unwrap().project, "alpha-client");

        let invalid_split_missing = r#"{"decision":"split_scope","title":"缺少 split_note","trigger_hint":"提交前","scene":"缺字段","before_text":"old","after_text":"clean"}"#;
        assert!(parse_self_heal_output(invalid_split_missing).is_err());

        let valid_promote = r#"{"decision":"promote_skill","title":"升格为门禁 Skill","trigger_hint":"发版前","scene":"纯文本三次踩坑失效","before_text":"","after_text":"","skill_draft":{"slug":"release-gate","title":"发版门禁","trigger_hint":"发版前自动检查门禁","skill_markdown":"---\nname: release-gate\ndescription: 发版前自动检查门禁\n---\n\n# 流程\n1. 执行校验\n"}}"#;
        let parsed_sk = parse_self_heal_output(valid_promote).unwrap();
        assert_eq!(parsed_sk.decision, "promote_skill");
        assert_eq!(parsed_sk.skill_draft.as_ref().unwrap().slug, "release-gate");

        // 2. Curator prompt injects causal contact diagnosis labels
        let clue = Clue {
            id: "clue-causal-1".to_string(),
            source: "mcp".to_string(),
            canonical_thread_id: Some("sess-1".to_string()),
            project_path: None,
            project: "alpha-client".to_string(),
            signal_kind: "用户纠正".to_string(),
            title: "反复踩坑纠正".to_string(),
            summary: "摘要".to_string(),
            anchors: vec![],
            snippet: String::new(),
            triage_status: "triaged".to_string(),
            triage_priority: 4,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: String::new(),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: "2026-12-06 10:00:00".to_string(),
            occurred_at: "2026-12-06 10:00:00".to_string(),
        };
        let mut hints = std::collections::HashMap::new();
        hints.insert(
            "clue-causal-1".to_string(),
            "[因果接触：已置顶或已点阅全文仍复发 · 命中笔记=n-1]".to_string(),
        );
        let prompt = super::triage_and_curate::build_curator_prompt_with_causal_context(
            &[clue],
            &[],
            &[],
            &[],
            &[],
            "",
            "",
            &hints,
        );
        assert!(prompt.contains("[因果接触：已置顶或已点阅全文仍复发 · 命中笔记=n-1]"));
        assert!(prompt.contains("promote_skill"));
        assert!(prompt.contains("split_scope"));
    }

    #[test]
    fn test_dupsrc_no_retrigger_after_self_heal_and_retriggers_on_doc_or_clue() {
        let base = std::env::temp_dir().join(format!(
            "sevo-dupsrc-no-retrigger-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("my-proj");
        fs::create_dir_all(&repo_dir).unwrap();
        let agents_path = repo_dir.join("AGENTS.md");
        let agents_v1 = "# 支付回调架构\n\n- 回调幂等校验必须使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n";
        fs::write(&agents_path, agents_v1).unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        store
            .add_project_path("my-proj", &repo_dir.to_string_lossy())
            .unwrap();

        let note_v1_content = "# 支付回调幂等校验与订单状态流转\n\n- 回调幂等校验使用 `biz_order_no + channel` 复合唯一键，禁止自增主键。\n- 订单状态流转集中在 `OrderStateMachine`，超时退款由定时扫描器补偿。\n- 隐式暗坑：回调超时重试窗口内禁止复用旧 `nonce_str`，否则上游网关直接拒签返回 403。\n";
        let note = store
            .create_note("my-proj", "支付回调幂等校验与订单状态流转", note_v1_content)
            .unwrap();
        assert_eq!(note.version, 1);

        let mut pdirs = HashMap::new();
        pdirs.insert(
            "my-proj".to_string(),
            vec![repo_dir.to_string_lossy().to_string()],
        );

        // 1. 首次探针命中 repo:AGENTS.md
        let dups_initial = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs);
        let cand = dups_initial
            .iter()
            .find(|d| d.note_id == note.id && d.source_ref == "repo:AGENTS.md")
            .expect("initial probe must detect repo:AGENTS.md duplicate");
        let fp_v1 =
            build_repo_or_skill_dup_fingerprint(&cand.note_id, &cand.source_ref, &cand.matched_doc);
        store.record_auto_heal_fingerprint(&fp_v1);

        // 2. 模拟自愈提交无关联线索的修正提案（保留相关关键词，验证不会因 v+1 而自重触发）
        let note_v2_content = "# 支付回调与 OrderStateMachine 暗坑\n\n- 修改 `OrderStateMachine` 处理 `biz_order_no` 支付回调重试时，禁止复用旧 `nonce_str`，否则上游网关直接拒签 403。\n- 支付回调重放测试必须重置 `channel` 幂等时间窗并核对验签字段。\n";
        store
            .submit_change(SubmitChangeInput {
                project: "my-proj".to_string(),
                kind: "修正".to_string(),
                title: "剔除与 AGENTS.md 重复的支付回调规则".to_string(),
                scene: "仅保留独立暗坑卡片".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some(note_v1_content.to_string()),
                after_text: note_v2_content.to_string(),
                trigger_hint: Some("修改 OrderStateMachine 支付回调重试逻辑前查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                ..Default::default()
            })
            .unwrap();

        let (applied, held) = store.process_autonomous_proposals().unwrap();
        assert_eq!((applied, held), (1, 0));
        assert_eq!(store.read_note(&note.id).unwrap().version, 2);
        assert!(store.has_auto_heal_fingerprint(&fp_v1));

        // 3. 生效后再次运行探针：因源文档内容哈希未变且无新线索，不得再次命中
        let dups_after_heal = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs);
        assert!(
            !dups_after_heal.iter().any(|d| d.note_id == note.id),
            "dupsrc must NOT re-trigger immediately after self-heal update: {dups_after_heal:?}"
        );

        // 4. 修改仓库 AGENTS.md 内容 -> 文档哈希变化，必须重新命中
        let agents_v2 = format!(
            "{agents_v1}- 新增规范：重试测试需重置 `channel` 幂等时间窗。\n"
        );
        fs::write(&agents_path, &agents_v2).unwrap();
        let dups_after_doc_change = find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs);
        let cand_v2 = dups_after_doc_change
            .iter()
            .find(|d| d.note_id == note.id && d.source_ref == "repo:AGENTS.md")
            .expect("modified AGENTS.md hash must re-trigger dupsrc probe");
        let fp_v2 = build_repo_or_skill_dup_fingerprint(
            &cand_v2.note_id,
            &cand_v2.source_ref,
            &cand_v2.matched_doc,
        );
        assert_ne!(fp_v1, fp_v2);
        store.record_auto_heal_fingerprint(&fp_v2);
        assert!(!find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs)
            .iter()
            .any(|d| d.note_id == note.id));

        // 5. 合入关联真实 Clue 的提案 -> 必须清理 dupsrc 指纹并允许重检
        let clue = store
            .drop_clue(crate::models::DropClueInput {
                project: "my-proj".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("用户纠正".to_string()),
                title: "补充支付回调验签校验要求".to_string(),
                summary: "新增验签字段边界约束".to_string(),
                anchors: vec!["OrderStateMachine".to_string()],
                snippet: None,
                ..Default::default()
            })
            .unwrap();
        let note_v3_content = "# 支付回调与 OrderStateMachine 暗坑\n\n- 修改 `OrderStateMachine` 处理 `biz_order_no` 支付回调重试时，禁止复用旧 `nonce_str`，否则上游网关直接拒签 403。\n- 支付回调重放测试必须重置 `channel` 幂等时间窗并核对全部验签请求头字段。\n";
        store
            .submit_change(SubmitChangeInput {
                project: "my-proj".to_string(),
                kind: "修正".to_string(),
                title: "合入会话线索：补充验签请求头边界".to_string(),
                scene: "新会话线索驱动更新".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some(note_v2_content.to_string()),
                after_text: note_v3_content.to_string(),
                trigger_hint: Some("修改 OrderStateMachine 支付回调重试逻辑前查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![clue.id]),
                ..Default::default()
            })
            .unwrap();

        let (applied2, held2) = store.process_autonomous_proposals().unwrap();
        assert_eq!((applied2, held2), (1, 0));
        assert_eq!(store.read_note(&note.id).unwrap().version, 3);
        assert!(
            !store.has_auto_heal_fingerprint(&fp_v2),
            "clue-linked proposal must clear dupsrc fingerprint"
        );
        assert!(
            find_repo_doc_or_skill_duplicate_candidates(&store, &pdirs)
                .iter()
                .any(|d| d.note_id == note.id),
            "note must be eligible for dupsrc re-check after clue-linked update"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_global_scope_and_bloat_fingerprints_carry_across_unlinked_heal() {
        let base = std::env::temp_dir().join(format!(
            "sevo-carry-scope-bloat-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let repo_dir = base.join("alpha-proj");
        fs::create_dir_all(&repo_dir).unwrap();

        let store = SevoStore::open(data_dir).unwrap();
        store
            .add_project_path("alpha-proj", &repo_dir.to_string_lossy())
            .unwrap();

        // 构造一篇处于 [通用] 且带有 alpha-proj 提及的超长笔记 (>750字)
        let body_v1 = format!(
            "# 跨项目接口排查规范\n\n- 排查 alpha-proj 请求超时前先核对网关超时参数。\n{}\n",
            "补充保留跨项目通用排查细则以避免误判。".repeat(45)
        );
        assert!(body_v1.chars().count() > 750);
        let note = store
            .create_note("通用", "跨项目接口排查规范", &body_v1)
            .unwrap();
        assert_eq!(note.version, 1);

        assert!(find_contaminated_global_note_candidates(&store)
            .iter()
            .any(|c| c.note_id == note.id));
        assert!(find_bloat_note_candidates(&store)
            .iter()
            .any(|c| c.note_id == note.id));

        let fp_scope_v1 = build_global_scope_fingerprint(&note.id, 1);
        let fp_compact_v1 = build_bloat_compact_fingerprint(&note.id, 1);
        store.record_auto_heal_fingerprint(&fp_scope_v1);
        store.record_auto_heal_fingerprint(&fp_compact_v1);

        // 无关联线索的自愈提案生效（例如仍留在 通用 但脱水到 800 字左右以便探针仍覆盖测试不重触发）
        let body_v2 = format!(
            "# 跨项目接口排查规范\n\n- 排查 alpha-proj 与通用网关请求超时前先核对参数。\n{}\n",
            "保留跨项目核心通用排查要点。".repeat(52)
        );
        assert!(body_v2.chars().count() > 750 && body_v2.chars().count() < body_v1.chars().count());
        store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "精简跨项目接口排查规范".to_string(),
                scene: "自愈微调后应顺延版本号指纹".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some(body_v1),
                after_text: body_v2.clone(),
                trigger_hint: Some("排查跨项目接口超时前查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                ..Default::default()
            })
            .unwrap();
        let (applied, held) = store.process_autonomous_proposals().unwrap();
        assert_eq!((applied, held), (1, 0));
        assert_eq!(store.read_note(&note.id).unwrap().version, 2);

        let fp_scope_v2 = build_global_scope_fingerprint(&note.id, 2);
        let fp_compact_v2 = build_bloat_compact_fingerprint(&note.id, 2);
        assert!(store.has_auto_heal_fingerprint(&fp_scope_v2));
        assert!(store.has_auto_heal_fingerprint(&fp_compact_v2));

        // 模拟 run_autonomous_rsi_self_heal_pass 过滤逻辑：v2 指纹已存在，跳过不重触发
        assert!(find_contaminated_global_note_candidates(&store)
            .into_iter()
            .filter(|c| !store.has_auto_heal_fingerprint(&build_global_scope_fingerprint(
                &c.note_id,
                c.note_version,
            )))
            .all(|c| c.note_id != note.id));
        assert!(find_bloat_note_candidates(&store)
            .into_iter()
            .filter(|c| !store.has_auto_heal_fingerprint(&build_bloat_compact_fingerprint(
                &c.note_id,
                c.note_version,
            )))
            .all(|c| c.note_id != note.id));

        // 人工 save_note 编辑后必须清理所有指纹，允许重新触发
        store
            .save_note(&note.id, "跨项目接口排查规范", &body_v2, Some("人工修订"))
            .unwrap();
        assert!(!store.has_auto_heal_fingerprint(&fp_scope_v2));
        assert!(!store.has_auto_heal_fingerprint(&fp_compact_v2));
        assert!(find_contaminated_global_note_candidates(&store)
            .into_iter()
            .any(|c| c.note_id == note.id
                && !store.has_auto_heal_fingerprint(&build_global_scope_fingerprint(
                    &c.note_id,
                    c.note_version,
                ))));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_classify_engine_failure_priority_and_retry_after() {
        // 1. 429 + quota_exhausted -> QuotaExhausted (NOT RateLimited), default 6h
        let c_quota = classify_engine_failure("HTTP 429 Too Many Requests: quota_exhausted for weekly usage");
        assert_eq!(c_quota.kind, EngineFailureKind::QuotaExhausted);
        assert_eq!(c_quota.kind_code, "quota_exhausted");
        assert!(c_quota.should_fallback);
        assert!(c_quota.should_cooldown);
        assert_eq!(c_quota.scope, CooldownScope::Engine);
        assert_eq!(c_quota.cooldown_duration_secs(1), 6 * 3600);

        // 2. token limit / context_length_exceeded -> ContextOverflow (must precede QuotaExhausted)
        for msg in [
            "OpenAI 返回 HTTP 400: context_length_exceeded",
            "prompt is too long: 210000 tokens",
            "maximum context length is 128000",
            "HTTP 413 Payload Too Large",
            "exceeded token limit for this request",
        ] {
            let c = classify_engine_failure(msg);
            assert_eq!(c.kind, EngineFailureKind::ContextOverflow, "failed on: {msg}");
            assert!(!c.should_fallback);
            assert!(!c.should_cooldown);
        }

        // 3. ACP_SILENT_EMPTY -> SilentEmpty with 5m -> 15m -> 60m ladder
        let c_silent = classify_engine_failure(
            "ACP_SILENT_EMPTY: session/prompt 未返回文本或结构化结果 (stopReason=end_turn)",
        );
        assert_eq!(c_silent.kind, EngineFailureKind::SilentEmpty);
        assert!(c_silent.should_fallback);
        assert!(c_silent.should_cooldown);
        assert_eq!(c_silent.cooldown_duration_secs(1), 5 * 60);
        assert_eq!(c_silent.cooldown_duration_secs(2), 15 * 60);
        assert_eq!(c_silent.cooldown_duration_secs(3), 60 * 60);

        // 4. Cancelled -> never fallback, never cooldown
        for msg in [
            "已手动取消本次提炼",
            "ACP session/prompt 被服务端中止 (stopReason=cancelled)",
        ] {
            let c = classify_engine_failure(msg);
            assert_eq!(c.kind, EngineFailureKind::Cancelled);
            assert!(!c.should_fallback);
            assert!(!c.should_cooldown);
        }

        // 5. AuthFailed vs 403 usage limit
        let c_auth = classify_engine_failure("JSON-RPC -32000: authentication failed (401)");
        assert_eq!(c_auth.kind, EngineFailureKind::AuthFailed);
        assert_eq!(c_auth.cooldown_duration_secs(1), 6 * 3600);

        let c_403_quota = classify_engine_failure("HTTP 403 Forbidden: monthly usage limit reached");
        assert_eq!(c_403_quota.kind, EngineFailureKind::QuotaExhausted);

        // 6. Unavailable model 404 (EngineModel scope) vs missing binary (Engine scope)
        let c_404 = classify_engine_failure("OpenAI 兼容 API 返回 HTTP 404: model_not_found");
        assert_eq!(c_404.kind, EngineFailureKind::Unavailable);
        assert_eq!(c_404.scope, CooldownScope::EngineModel);
        assert_eq!(c_404.cooldown_duration_secs(1), 6 * 3600);

        let c_missing = classify_engine_failure("启动本机 CLI 进程失败: No such file or directory");
        assert_eq!(c_missing.kind, EngineFailureKind::Unavailable);
        assert_eq!(c_missing.scope, CooldownScope::Engine);

        // 7. RateLimited without quota
        let c_rl = classify_engine_failure("HTTP 429 Too Many Requests: rate_limit exceeded");
        assert_eq!(c_rl.kind, EngineFailureKind::RateLimited);
        assert_eq!(c_rl.cooldown_duration_secs(1), 5 * 60);

        // 8. Resets in / Retry-After parsing and 12h cap
        assert_eq!(parse_retry_after_secs("⚠ Quota exhausted. Resets in 2h 30m"), Some(2 * 3600 + 30 * 60));
        assert_eq!(parse_retry_after_secs("HTTP 429 [Retry-After: 120]"), Some(120));
        assert_eq!(parse_retry_after_secs("⚠ Resets in 48h"), Some(12 * 3600));

        let c_banner = classify_engine_failure("⚠ Antigravity quota reached. Resets in 2h 30m");
        assert_eq!(c_banner.kind, EngineFailureKind::QuotaExhausted);
        assert_eq!(c_banner.cooldown_duration_secs(1), 2 * 3600 + 30 * 60);

        // 9. ProviderOrNetwork ladder 3m -> 10m -> 30m
        let c_net = classify_engine_failure("OpenAI 兼容 API 返回 HTTP 503: Service Unavailable");
        assert_eq!(c_net.kind, EngineFailureKind::ProviderOrNetwork);
        assert_eq!(c_net.cooldown_duration_secs(1), 3 * 60);
        assert_eq!(c_net.cooldown_duration_secs(2), 10 * 60);
        assert_eq!(c_net.cooldown_duration_secs(3), 30 * 60);

        // 10. FormatParseError & Other do not cooldown
        let c_parse = classify_engine_failure("快模型初筛返回格式解析失败：missing field");
        assert_eq!(c_parse.kind, EngineFailureKind::FormatParseError);
        assert!(!c_parse.should_cooldown);

        let c_other = classify_engine_failure("unexpected internal invariant notice");
        assert_eq!(c_other.kind, EngineFailureKind::Other);
        assert!(!c_other.should_cooldown);
        assert!(c_other.should_fallback);
    }

    #[test]
    fn test_engine_cooldown_store_half_open_all_cooling_and_clear() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-cooldown-store-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = SevoStore::open(dir.clone()).expect("open test store");
        let existing_bin = std::env::current_exe()
            .expect("current exe")
            .to_string_lossy()
            .to_string();

        for (eid, label) in [
            ("eng-a", "引擎 A"),
            ("eng-b", "引擎 B"),
            ("eng-c", "引擎 C"),
        ] {
            store
                .save_curator_engine_override(&CuratorEngineConfigInput {
                    id: eid.to_string(),
                    label: label.to_string(),
                    protocol: "acp".to_string(),
                    command: existing_bin.clone(),
                    args: vec!["--acp".to_string()],
                    env: BTreeMap::new(),
                    model: "m1".to_string(),
                    base_url: String::new(),
                    api_key: String::new(),
                    enabled: true,
                    note: String::new(),
                })
                .unwrap();
        }
        store
            .save_automation_settings(&crate::models::AutomationSettings {
                quality_slots: vec![
                    crate::models::ModelSlotTarget {
                        engine_id: "eng-a".to_string(),
                        model: "m1".to_string(),
                        reasoning_effort: String::new(),
                    },
                    crate::models::ModelSlotTarget {
                        engine_id: "eng-b".to_string(),
                        model: "m1".to_string(),
                        reasoning_effort: String::new(),
                    },
                    crate::models::ModelSlotTarget {
                        engine_id: "eng-c".to_string(),
                        model: "m1".to_string(),
                        reasoning_effort: String::new(),
                    },
                ],
                ..Default::default()
            })
            .unwrap();

        let t0 = chrono::Utc::now().timestamp();
        let rl_class = classify_engine_failure("HTTP 429 rate_limit");
        let quota_class = classify_engine_failure("quota_exhausted");
        let net_class = classify_engine_failure("HTTP 503 service unavailable");

        // 1. Write cooldown for eng-a (5m) and persist check
        let cd_a = EngineCooldownStore::record_failure_at(&store, "eng-a", "m1", &rl_class, t0)
            .expect("record eng-a cooldown");
        assert_eq!(cd_a.consecutive_failures, 1);
        assert_eq!(cd_a.cooldown_until, t0 + 300);

        let active = EngineCooldownStore::list_active_at(&store, t0 + 10);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].engine_id, "eng-a");

        // 2. Before expiry (t0 + 60): eng-a skipped, eng-b selected first
        let chain = resolve_slot_chain(&store, SlotRole::Quality, None).unwrap();
        let (ordered_skip, skipped_reason) =
            super::fallback::order_candidates_for_dispatch(&chain, &active, t0 + 60);
        assert_eq!(ordered_skip[0].id, "eng-b");
        assert!(skipped_reason.is_some());

        // 3. After expiry (t0 + 301): half-open probe keeps entry and prioritizes eng-a again
        let entries_after_expiry = EngineCooldownStore::load_entries_at(&store, t0 + 301);
        assert_eq!(entries_after_expiry.len(), 1);
        let (ordered_probe, skipped_none) =
            super::fallback::order_candidates_for_dispatch(&chain, &entries_after_expiry, t0 + 301);
        assert_eq!(ordered_probe[0].id, "eng-a");
        assert!(skipped_none.is_none());

        // 3a. Half-open probe fails again -> escalates to failure #2 (15m) and falls back in same round
        let cd_a2 =
            EngineCooldownStore::record_failure_at(&store, "eng-a", "m1", &rl_class, t0 + 301)
                .expect("record 2nd failure");
        assert_eq!(cd_a2.consecutive_failures, 2);
        assert_eq!(cd_a2.cooldown_until, t0 + 301 + 900);

        // 4. All cooling fallback: eng-a (t0+1201), eng-b (t0+300+21600), eng-c (t0+305+180)
        // Earliest cooldown_until is eng-c!
        EngineCooldownStore::record_failure_at(&store, "eng-b", "m1", &quota_class, t0 + 300);
        EngineCooldownStore::record_failure_at(&store, "eng-c", "m1", &net_class, t0 + 305);
        let all_entries = EngineCooldownStore::load_entries_at(&store, t0 + 310);
        let (ordered_all_cooling, _) =
            super::fallback::order_candidates_for_dispatch(&chain, &all_entries, t0 + 310);
        assert_eq!(ordered_all_cooling.len(), 1);
        assert_eq!(ordered_all_cooling[0].id, "eng-c");

        // 5. Success clears cooldown; manual clear works too
        EngineCooldownStore::record_success_at(&store, "eng-c", "m1", t0 + 320);
        let after_c_ok = EngineCooldownStore::list_active_at(&store, t0 + 320);
        assert!(!after_c_ok.iter().any(|e| e.engine_id == "eng-c"));

        EngineCooldownStore::clear(&store, Some("eng-a")).unwrap();
        let after_clear_a = EngineCooldownStore::list_active_at(&store, t0 + 320);
        assert_eq!(after_clear_a.len(), 1);
        assert_eq!(after_clear_a[0].engine_id, "eng-b");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_invoke_with_fallback_mock_acp_silent_empty_and_preferred_override() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "sevo-fallback-acp-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let acp_script_path = dir.join("mock-fallback-acp.py");
        let acp_script = r#"#!/usr/bin/env python3
import json, sys

mode = "ok"
for arg in sys.argv[1:]:
    if arg.startswith("--mode="):
        mode = arg.split("=", 1)[1]

while True:
    line = sys.stdin.readline()
    if not line:
        break
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-acp", "version": "1.0.0"},
                "agentCapabilities": {}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"sessionId": "sess-fb-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method in ("session/set_config_option", "session/set_model"):
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"ok": True}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        if mode == "silent":
            # Simulate kimi 429 silent empty end_turn -> ACP_SILENT_EMPTY
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn"}
            }) + "\n")
        else:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"stopReason": "end_turn", "text": "{\"ok\":true,\"from\":\"backup\"}"}
            }) + "\n")
        sys.stdout.flush()
"#;
        fs::write(&acp_script_path, acp_script).unwrap();
        let mut perms = fs::metadata(&acp_script_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&acp_script_path, perms).unwrap();

        let store_dir = dir.join("sevo-data");
        let store = SevoStore::open(store_dir.clone()).unwrap();
        let script_str = acp_script_path.to_string_lossy().to_string();

        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "primary-silent-acp".to_string(),
                label: "主用静默 ACP".to_string(),
                protocol: "acp".to_string(),
                command: script_str.clone(),
                args: vec!["--mode=silent".to_string()],
                env: BTreeMap::new(),
                model: "kimi-k2".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "backup-ok-acp".to_string(),
                label: "备用正常 ACP".to_string(),
                protocol: "acp".to_string(),
                command: script_str,
                args: vec!["--mode=ok".to_string()],
                env: BTreeMap::new(),
                model: "backup-v1".to_string(),
                base_url: String::new(),
                api_key: String::new(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        store
            .save_automation_settings(&crate::models::AutomationSettings {
                fast_slots: vec![
                    crate::models::ModelSlotTarget {
                        engine_id: "primary-silent-acp".to_string(),
                        model: "kimi-k2".to_string(),
                        reasoning_effort: String::new(),
                    },
                    crate::models::ModelSlotTarget {
                        engine_id: "backup-ok-acp".to_string(),
                        model: "backup-v1".to_string(),
                        reasoning_effort: String::new(),
                    },
                ],
                ..Default::default()
            })
            .unwrap();

        let workdir = dir.join("work");
        fs::create_dir_all(&workdir).unwrap();
        let schema_path = workdir.join("schema.json");
        let schema_compact = r#"{"type":"object","properties":{"ok":{"type":"boolean"}}}"#;
        fs::write(&schema_path, schema_compact).unwrap();

        // 1. Auto fallback: primary returns ACP_SILENT_EMPTY -> same-round switch to backup-ok-acp
        let out = super::fallback::invoke_with_fallback(
            &store_dir,
            &store,
            SlotRole::Fast,
            None,
            &workdir,
            &schema_path,
            schema_compact,
            "ping",
            None,
            None,
        )
        .expect("fallback should succeed on backup-ok-acp");
        assert_eq!(out.engine_used.id, "backup-ok-acp");
        assert!(out.raw_stdout.contains("backup"));
        assert!(
            out.switched_from
                .as_deref()
                .unwrap_or("")
                .contains("primary-silent-acp"),
            "unexpected switched_from: {:?}",
            out.switched_from
        );

        let cooldowns = EngineCooldownStore::list_active(&store);
        assert_eq!(cooldowns.len(), 1);
        assert_eq!(cooldowns[0].engine_id, "primary-silent-acp");
        assert_eq!(cooldowns[0].kind, "silent_empty");

        // 2. Explicit preferred_engine disables fallback chain -> errors directly on primary-silent-acp
        let explicit_err = super::fallback::invoke_with_fallback(
            &store_dir,
            &store,
            SlotRole::Fast,
            Some("primary-silent-acp"),
            &workdir,
            &schema_path,
            schema_compact,
            "ping",
            None,
            None,
        )
        .expect_err("explicit preferred engine must not fallback");
        assert!(explicit_err.contains("ACP_SILENT_EMPTY"), "{explicit_err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_classify_silent_deadlock_timeouts_and_slot_idle_timeouts() {
        for msg in [
            "ACP 调用 session/prompt 连续 600 秒无响应，已触发静默死锁保护",
            "ACP 调用 session/prompt 连续 120 秒无响应，已触发静默死锁保护",
            "ACP 调用 session/prompt 连续 120 秒无响应（stderr: hung socket）",
            "本机 CLI 连续 120 秒无任何输出，已触发静默死锁保护",
            "读取 OpenAI 兼容 API 流式响应超时（idle timeout）: operation timed out",
        ] {
            let c = classify_engine_failure(msg);
            assert_eq!(c.kind, EngineFailureKind::ProviderOrNetwork, "failed on: {msg}");
            assert!(c.should_fallback, "failed on: {msg}");
            assert!(c.should_cooldown, "failed on: {msg}");
            assert_eq!(c.cooldown_duration_secs(1), 3 * 60);
        }

        // SilentEmpty must remain unaffected by "无响应" match in ProviderOrNetwork
        let c_silent = classify_engine_failure(
            "ACP_SILENT_EMPTY: session/prompt 未返回文本或结构化结果，服务无响应",
        );
        assert_eq!(c_silent.kind, EngineFailureKind::SilentEmpty);

        // Role-based idle timeout resolution
        assert_eq!(
            super::fallback::idle_timeout_for_role(SlotRole::Fast),
            std::time::Duration::from_secs(120)
        );
        assert_eq!(
            super::fallback::idle_timeout_for_role(SlotRole::Quality),
            std::time::Duration::from_secs(600)
        );
    }

    fn spawn_raw_mock_openai_server<F>(handler: F) -> (String, std::thread::JoinHandle<()>)
    where
        F: Fn(&str) -> (u16, &'static str, Vec<Vec<u8>>) + Send + Sync + 'static,
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock sse server");
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}/v1");
        let handler = Arc::new(handler);

        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(16) {
                let Ok(mut stream) = stream else { break };
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_length = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut chunk) else { return };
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
                    let body = String::from_utf8_lossy(&buf[end..]).to_string();
                    let (status, content_type, chunks) = handler(&body);
                    let status_text = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        _ => "Error",
                    };
                    let head = format!(
                        "HTTP/1.1 {status} {status_text}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
                    );
                    if stream.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    let _ = stream.flush();
                    for part in chunks {
                        if stream.write_all(&part).is_err() {
                            return;
                        }
                        let _ = stream.flush();
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                });
            }
        });

        (base_url, handle)
    }

    fn make_mock_openai_engine(base_url: String) -> crate::models::CuratorEngineInfo {
        crate::models::CuratorEngineInfo {
            id: "mock-openai-sse".to_string(),
            label: "Mock OpenAI SSE".to_string(),
            protocol: "openai_api".to_string(),
            command: String::new(),
            binary_path: String::new(),
            base_url,
            api_key: "sk-mock".to_string(),
            args: vec![],
            env: BTreeMap::new(),
            model: "deepseek-v4-pro".to_string(),
            reasoning_effort: String::new(),
            note: String::new(),
            enabled: true,
            available: true,
            preferred: false,
            builtin: false,
            customized: true,
            available_models: vec![],
        }
    }

    #[test]
    fn test_openai_sse_content_and_reasoning_isolation() {
        let saw_stream_true = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_flag = Arc::clone(&saw_stream_true);

        let (base_url, _handle) = spawn_raw_mock_openai_server(move |body| {
            let parsed: Value = serde_json::from_str(body).expect("valid request json");
            if parsed.get("stream").and_then(Value::as_bool) == Some(true) {
                saw_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            // Split a multi-byte UTF-8 SSE line across chunks to verify UTF-8 boundary safety
            let line_content_1 =
                b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"\xe6\x80\x9d\xe8\x80\x83\xe4\xb8\xad...\"}}]}\n\n"
                    .to_vec();
            let line_reasoning_2 =
                b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"internal thought\"}}]}\n\n"
                    .to_vec();
            let full_content_line =
                b"data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":true,\"}}]}\n\n"
                    .to_vec();
            let split_idx = 44; // mid-JSON / safe split test
            let chunk_a = full_content_line[..split_idx].to_vec();
            let chunk_b = full_content_line[split_idx..].to_vec();
            let line_content_2 =
                "data: {\"choices\":[{\"delta\":{\"content\":\"\\\"msg\\\":\\\"完成\\\"}\"}}]}\n\ndata: [DONE]\n\n"
                    .as_bytes()
                    .to_vec();
            let utf8_pos = line_content_2
                .windows(3)
                .position(|w| w == "完".as_bytes())
                .expect("utf8 bytes present");
            let chunk_2a = line_content_2[..utf8_pos + 1].to_vec();
            let chunk_2b = line_content_2[utf8_pos + 1..].to_vec();
            (
                200,
                "text/event-stream; charset=utf-8",
                vec![line_content_1, line_reasoning_2, chunk_a, chunk_b, chunk_2a, chunk_2b],
            )
        });

        let engine = make_mock_openai_engine(base_url);
        let dir = std::env::temp_dir().join(format!(
            "sevo-sse-content-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let schema_path = dir.join("schema.json");
        fs::write(&schema_path, "{}").unwrap();

        let chunks_seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let chunks_seen_cb = Arc::clone(&chunks_seen);
        let cb: StreamChunkCallback = Arc::new(move |s: &str| {
            chunks_seen_cb.lock().unwrap().push(s.to_string());
        });

        let (out, _) = invoke_curator_cli(
            &engine,
            &dir,
            &schema_path,
            r#"{"type":"object"}"#,
            "return json",
            std::time::Duration::from_secs(15),
            Some(cb),
            None,
        )
        .expect("SSE content stream should succeed");

        assert!(saw_stream_true.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(out, r#"{"ok":true,"msg":"完成"}"#);
        let parsed_out: Value = serde_json::from_str(&out).expect("pure JSON without reasoning");
        assert_eq!(parsed_out["ok"], true);
        assert_eq!(parsed_out["msg"], "完成");

        let recorded = chunks_seen.lock().unwrap();
        assert!(recorded.iter().any(|c| c.contains("思考中")));
        assert!(recorded.iter().any(|c| c.contains("完成")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_openai_sse_tool_calls_multi_fragment_merge() {
        let (base_url, _handle) = spawn_raw_mock_openai_server(move |_body| {
            let e1 = json!({"choices":[{"delta":{"role":"assistant","content":null,"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"submit_result","arguments":"{\"actions\":[{\"decision\":"}}]}}]});
            let e2 = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"dismiss\",\"reason\":\""}}]}}]});
            let e3 = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"测试合并\"}]}"}}]}}]});
            let c1 = format!("data: {e1}\n\n").into_bytes();
            let c2 = format!("data: {e2}\n\n").into_bytes();
            let c3 = format!("data: {e3}\n\n").into_bytes();
            let c4 = b"data: [DONE]\n\n".to_vec();
            (200, "text/event-stream", vec![c1, c2, c3, c4])
        });

        let engine = make_mock_openai_engine(base_url);
        let dir = std::env::temp_dir().join(format!(
            "sevo-sse-tools-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let schema_path = dir.join("schema.json");
        fs::write(&schema_path, "{}").unwrap();

        let (out, _) = invoke_curator_cli(
            &engine,
            &dir,
            &schema_path,
            r#"{"type":"object","properties":{"actions":{"type":"array"}}}"#,
            "submit tool",
            std::time::Duration::from_secs(15),
            None,
            None,
        )
        .expect("SSE tool_calls should succeed");

        let parsed: Value = serde_json::from_str(&out).expect("merged tool_calls arguments JSON");
        assert_eq!(parsed["actions"][0]["decision"], "dismiss");
        assert_eq!(parsed["actions"][0]["reason"], "测试合并");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_openai_sse_midstream_error_event_propagates() {
        let (base_url, _handle) = spawn_raw_mock_openai_server(move |_body| {
            let c1 = b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking...\"}}]}\n\n".to_vec();
            let c2 = b"data: {\"error\":{\"message\":\"upstream rate limit exceeded\",\"type\":\"rate_limit_error\",\"code\":429}}\n\n".to_vec();
            (200, "text/event-stream", vec![c1, c2])
        });

        let engine = make_mock_openai_engine(base_url);
        let dir = std::env::temp_dir().join(format!(
            "sevo-sse-err-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let schema_path = dir.join("schema.json");
        fs::write(&schema_path, "{}").unwrap();

        let err = invoke_curator_cli(
            &engine,
            &dir,
            &schema_path,
            r#"{"type":"object"}"#,
            "prompt",
            std::time::Duration::from_secs(15),
            None,
            None,
        )
        .expect_err("mid-stream SSE error must fail immediately");

        assert!(err.contains("upstream rate limit exceeded"), "err={err}");
        let cls = classify_engine_failure(&err);
        assert_eq!(cls.kind, EngineFailureKind::RateLimited);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_openai_non_streaming_json_and_400_stream_fallback() {
        let stream_true_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stream_false_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t_hits = Arc::clone(&stream_true_hits);
        let f_hits = Arc::clone(&stream_false_hits);

        // Case A: gateway rejects stream: true with HTTP 400 mentioning "stream", then accepts stream: false
        let (base_url_fallback, _h1) = spawn_raw_mock_openai_server(move |body| {
            let parsed: Value = serde_json::from_str(body).unwrap();
            if parsed.get("stream").and_then(Value::as_bool) == Some(true) {
                t_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let err_json =
                    br#"{"error":{"message":"Unsupported parameter: stream=true is not allowed"}}"#
                        .to_vec();
                return (400, "application/json", vec![err_json]);
            }
            f_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let ok_json = br#"{"choices":[{"message":{"role":"assistant","content":"{\"fallback_ok\":true}"}}]}"#.to_vec();
            (200, "application/json", vec![ok_json])
        });

        let dir = std::env::temp_dir().join(format!(
            "sevo-sse-fallback-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let schema_path = dir.join("schema.json");
        fs::write(&schema_path, "{}").unwrap();

        let engine1 = make_mock_openai_engine(base_url_fallback);
        let (out1, _) = invoke_curator_cli(
            &engine1,
            &dir,
            &schema_path,
            r#"{"type":"object"}"#,
            "prompt",
            std::time::Duration::from_secs(15),
            None,
            None,
        )
        .expect("400 stream unsupported should fallback to stream=false");
        assert_eq!(out1, r#"{"fallback_ok":true}"#);
        assert_eq!(stream_true_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(stream_false_hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Case B: gateway ignores stream: true and directly responds with application/json
        let (base_url_ignore, _h2) = spawn_raw_mock_openai_server(move |_body| {
            let ok_json = br#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"function":{"name":"submit_result","arguments":"{\"ignored_stream\":true}"}}]}}]}"#.to_vec();
            (200, "application/json", vec![ok_json])
        });
        let engine2 = make_mock_openai_engine(base_url_ignore);
        let (out2, _) = invoke_curator_cli(
            &engine2,
            &dir,
            &schema_path,
            r#"{"type":"object"}"#,
            "prompt",
            std::time::Duration::from_secs(15),
            None,
            None,
        )
        .expect("application/json response when stream=true sent must succeed seamlessly");
        assert_eq!(out2, r#"{"ignored_stream":true}"#);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_openai_sse_cancel_aborts_immediately() {
        let (base_url, _handle) = spawn_raw_mock_openai_server(move |_body| {
            let c1 = b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"step1\"}}]}\n\n".to_vec();
            (
                200,
                "text/event-stream",
                vec![c1.clone(), c1.clone(), c1.clone(), c1],
            )
        });

        let engine = make_mock_openai_engine(base_url);
        let dir = std::env::temp_dir().join(format!(
            "sevo-sse-cancel-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let schema_path = dir.join("schema.json");
        fs::write(&schema_path, "{}").unwrap();

        let cancel_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_for_cb = Arc::clone(&cancel_flag);
        let cb: StreamChunkCallback = Arc::new(move |_| {
            cancel_for_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        let err = invoke_curator_cli(
            &engine,
            &dir,
            &schema_path,
            r#"{"type":"object"}"#,
            "prompt",
            std::time::Duration::from_secs(15),
            Some(cb),
            Some(cancel_flag),
        )
        .expect_err("cancelled SSE stream must abort");

        assert!(err.contains("已手动取消"), "err={err}");
        let cls = classify_engine_failure(&err);
        assert_eq!(cls.kind, EngineFailureKind::Cancelled);
        assert!(!cls.should_fallback);
        assert!(!cls.should_cooldown);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_chronological_curation_batch_and_prompt_time_context() {
        let mk_clue = |id: &str,
                       project: &str,
                       source: &str,
                       signal_kind: &str,
                       priority: u8,
                       created_at: &str,
                       occurred_at: &str| Clue {
            id: id.to_string(),
            source: source.to_string(),
            canonical_thread_id: None,
            project_path: None,
            project: project.to_string(),
            signal_kind: signal_kind.to_string(),
            title: id.to_string(),
            summary: format!("summary-{id}"),
            anchors: vec![],
            snippet: format!("snippet-{id}"),
            status: "pending".to_string(),
            proposal_id: None,
            created_at: created_at.to_string(),
            occurred_at: occurred_at.to_string(),
            triage_status: "keep".to_string(),
            triage_priority: priority,
            triage_reason: String::new(),
            related_note_id: String::new(),
            related_skill_slug: String::new(),
        };

        // Same project has an older 4-pt clue (occurred last month, scanned today)
        // and a newer 5-pt MCP clue (occurred yesterday): must dequeue last-month clue FIRST!
        let clues = vec![
            mk_clue(
                "today-5pt-mcp",
                "alpha",
                "mcp",
                "用户纠正",
                5,
                "2026-12-05 10:00:00",
                "2026-12-05 10:00:00",
            ),
            mk_clue(
                "last-month-4pt",
                "alpha",
                "codex",
                "踩坑排障",
                4,
                "2026-12-06 10:00:00",
                "2026-11-10 10:00:00",
            ),
            mk_clue(
                "beta-low",
                "beta",
                "codex",
                "踩坑排障",
                2,
                "2026-12-06 09:00:00",
                "2026-11-01 09:00:00",
            ),
        ];

        let batch = select_priority_curation_batch(&clues, 3);
        assert_eq!(batch, vec!["last-month-4pt", "today-5pt-mcp", "beta-low"]);

        let base = std::env::temp_dir().join(format!(
            "sevo-prompt-time-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let store = SevoStore::open(base.clone()).expect("open store");
        let note_main = store
            .create_note("alpha", "主规范", "# 主规范\n\n- 现行规则。\n")
            .unwrap();
        let note_cat = store
            .create_note("alpha", "目录规范", "# 目录规范\n\n- 辅助规则。\n")
            .unwrap();
        store
            .update_note_trigger(&note_cat.id, "修改目录前查阅")
            .unwrap();

        let mut clue_linked = clues[0].clone();
        clue_linked.related_note_id = note_main.id.clone();
        let (existing, catalog, _) =
            collect_curator_context_notes(&store, std::slice::from_ref(&clue_linked));
        assert!(existing.iter().any(|(id, _, _, _, updated)| {
            id == &note_main.id && !updated.trim().is_empty()
        }));

        let prompt = build_curator_prompt_with_causal_context(
            &[clue_linked, clues[1].clone()],
            &existing,
            &catalog,
            &[],
            &[],
            "",
            "",
            &HashMap::new(),
        );
        assert!(prompt.contains("当前时间:"));
        assert!(prompt.contains("时间先后演进原则"));
        assert!(prompt.contains("updated_at: `"));
        assert!(prompt.contains("发生时间: `2026-12-05 10:00:00`"));
        assert!(prompt.contains("发生时间: `2026-11-10 10:00:00`"));
        assert!(prompt.contains("≤550 字"));
        assert!(prompt.contains("≤650 字"));
        assert!(prompt.contains("≤200 字"));

        let triage_prompt = build_triage_prompt(&json!({
            "current_time": "2026-12-07 16:00:00",
            "clues": [{
                "clue_id": "c1",
                "occurred_at": "2026-11-10 10:00:00"
            }],
            "existing_notes_index": [{
                "note_id": note_main.id,
                "updated_at": note_main.updated_at
            }]
        }));
        assert!(triage_prompt.contains("已过时历史记录"));
        assert!(triage_prompt.contains("2026-11-10 10:00:00"));
        assert!(triage_prompt.contains("current_time"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_overlong_note_auto_compress_retry_admits_or_falls_back() {
        let base = std::env::temp_dir().join(format!(
            "sevo-compress-retry-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);

        // 1. Mock OpenAI server returns valid compressed JSON (<= 750 chars) -> auto-admits!
        let compressed_md = "# 精简后的高密度避坑笔记\n\n- 根因边界：修改 `src-tauri/src/store/proposals.rs` 准入字数上限时，须同步对齐 `self_heal.rs` 的臃肿扫描阈值，避免刚入库即触发瘦身。\n- 校验命令：修改后运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证。\n";
        let payload_ok = json!({
            "choices": [{
                "message": {
                    "content": json!({ "content": compressed_md }).to_string()
                }
            }]
        })
        .to_string();
        let (ok_url, _h_ok) = spawn_raw_mock_openai_server(move |_body| {
            (200, "application/json", vec![payload_ok.as_bytes().to_vec()])
        });

        let store = SevoStore::open(base.join("data-ok")).expect("open store");
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "mock-compress-ok".to_string(),
                label: "Mock Compress OK".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: vec![],
                env: BTreeMap::new(),
                model: "mock-model".to_string(),
                base_url: ok_url,
                api_key: "sk-mock".to_string(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        store
            .save_automation_settings(&crate::models::AutomationSettings {
                quality_slots: vec![crate::models::ModelSlotTarget {
                    engine_id: "mock-compress-ok".to_string(),
                    model: "mock-model".to_string(),
                    reasoning_effort: String::new(),
                }],
                ..Default::default()
            })
            .unwrap();

        let overlong_draft = format!(
            "# 精简后的高密度避坑笔记\n\n{}\n",
            "这是一段包含大量背景铺垫和重复说明的超长新增草稿正文。".repeat(32)
        );
        assert!(overlong_draft.chars().count() > 750);

        let mut before_text = String::new();
        let mut after_text = overlong_draft.clone();
        let mut split_opt = None;
        let notices = auto_compress_note_drafts(
            &store,
            Some("mock-compress-ok"),
            "精简后的高密度避坑笔记",
            "新增",
            "",
            None,
            &mut before_text,
            &mut after_text,
            &mut split_opt,
            None,
        );
        assert_eq!(notices.len(), 1, "expected compression notice: {notices:?}");
        assert!(after_text.chars().count() <= 750);
        assert!(after_text.trim_start().starts_with("# "));

        store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "精简后的高密度避坑笔记".to_string(),
                scene: "测试超字数自动一次压缩直接准入".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: after_text.clone(),
                trigger_hint: Some("调整字数上限前查阅".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap();
        let (applied, held) = store.process_autonomous_proposals().unwrap();
        assert_eq!((applied, held), (1, 0), "compressed note must auto-admit");

        // 2. Mock server returns STILL-overlong content -> safely falls back and held by 750 gate
        let still_overlong = format!("# 依然超长\n\n{}\n", "压缩后仍然超长的输出。".repeat(75));
        assert!(still_overlong.chars().count() > 750);
        let payload_over = json!({
            "choices": [{
                "message": {
                    "content": json!({ "content": still_overlong }).to_string()
                }
            }]
        })
        .to_string();
        let (over_url, _h_over) = spawn_raw_mock_openai_server(move |_body| {
            (200, "application/json", vec![payload_over.as_bytes().to_vec()])
        });
        let store_over = SevoStore::open(base.join("data-over")).expect("open store_over");
        store_over
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "mock-compress-over".to_string(),
                label: "Mock Compress Over".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: vec![],
                env: BTreeMap::new(),
                model: "mock-model".to_string(),
                base_url: over_url,
                api_key: "sk-mock".to_string(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        let mut after_over = overlong_draft.clone();
        let notices_over = auto_compress_note_drafts(
            &store_over,
            Some("mock-compress-over"),
            "依然超长",
            "新增",
            "",
            None,
            &mut String::new(),
            &mut after_over,
            &mut None,
            None,
        );
        assert!(notices_over.is_empty());
        assert_eq!(after_over, overlong_draft);
        let prop_over = store_over
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "依然超长".to_string(),
                scene: "测试压缩仍超限兜底挂起".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: after_over,
                trigger_hint: Some("测试兜底".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        let (applied2, held2) = store_over.process_autonomous_proposals().unwrap();
        assert_eq!((applied2, held2), (0, 1));
        let updated_prop_over = store_over
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop_over.id)
            .unwrap();
        assert!(updated_prop_over.gate_hold_reason.contains("750"));

        // 3. Mock server fails (HTTP 500) -> safely falls back and held by 750 gate
        let (err_url, _h_err) = spawn_raw_mock_openai_server(move |_body| {
            (500, "application/json", vec![br#"{"error":"boom"}"#.to_vec()])
        });
        let store_err = SevoStore::open(base.join("data-err")).expect("open store_err");
        store_err
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "mock-compress-err".to_string(),
                label: "Mock Compress Err".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: vec![],
                env: BTreeMap::new(),
                model: "mock-model".to_string(),
                base_url: err_url,
                api_key: "sk-mock".to_string(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        let mut after_err = overlong_draft.clone();
        let notices_err = auto_compress_note_drafts(
            &store_err,
            Some("mock-compress-err"),
            "压缩失败兜底",
            "新增",
            "",
            None,
            &mut String::new(),
            &mut after_err,
            &mut None,
            None,
        );
        assert!(notices_err.is_empty());
        assert_eq!(after_err, overlong_draft);
        store_err
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "压缩失败兜底".to_string(),
                scene: "测试压缩失败兜底挂起".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: after_err,
                trigger_hint: Some("测试兜底".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap();
        let (applied3, held3) = store_err.process_autonomous_proposals().unwrap();
        assert_eq!((applied3, held3), (0, 1));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_drift_merge_prompt_validation_and_mock_merge() {
        use crate::collector::INTERNAL_RUN_MARKER;

        // 1. Pure validation boundary checks
        assert!(validate_merged_note_markdown("").is_err());
        assert!(validate_merged_note_markdown("无标题正文\n第二行内容足够长但是缺少一级标题前缀在这里补充字符").is_err());
        assert!(validate_merged_note_markdown("# 只有一行标题且没有正文").is_err());
        assert!(validate_merged_note_markdown("# 过短\n- 短").is_err());
        let too_long = format!("# 超长\n\n{}", "超长正文".repeat(3200));
        assert!(too_long.chars().count() > 12_000);
        assert!(validate_merged_note_markdown(&too_long).is_err());

        let valid_md = "  # 合并后的笔记\n\n- 保留最新条目的同时补充了构建门禁与测试验证规则。\n- 避免重复创建多余片段。  ";
        let validated = validate_merged_note_markdown(valid_md).expect("valid markdown passes");
        assert!(validated.starts_with("# 合并后的笔记\n"));
        assert!(validated.ends_with('\n'));

        // 2. Prompt builder includes all required context
        let sample_proposal = crate::models::Proposal {
            id: "prop-drift-1".to_string(),
            kind: "修正".to_string(),
            target_type: "note".to_string(),
            target_skill_slug: String::new(),
            title: "补充双端校验命令".to_string(),
            project: "sevo".to_string(),
            target_note_id: "note-1".to_string(),
            target_file_path: String::new(),
            source_context: "发版前需要同时检查 bins".to_string(),
            before_text: "- 旧命令：cargo test".to_string(),
            after_text: "- 新命令：cargo test && cargo check --bins".to_string(),
            trigger_hint: String::new(),
            status: "pending".to_string(),
            reject_reason: None,
            revision_count: 0,
            created_at: "2026-12-08 09:00:00".to_string(),
            auto_applied: false,
            applied_at: String::new(),
            gate_hold_reason: String::new(),
            undone_at: String::new(),
            summary_points: vec!["新增 cargo check --bins 门禁".to_string()],
            origin_label: String::new(),
            source_clues: vec![],
            target_pinned: None,
            target_project: String::new(),
            split_target_project: String::new(),
            split_target_title: String::new(),
            observation_status: String::new(),
            observed_sessions: 0,
            rollback_reason: String::new(),
            lifecycle: String::new(),
        };
        let prompt = build_drift_merge_prompt(
            "校验规范",
            "# 校验规范\n\n- 最新命令：pnpm build && cargo test\n",
            &sample_proposal,
        );
        assert!(prompt.contains(INTERNAL_RUN_MARKER));
        assert!(prompt.contains("校验规范"));
        assert!(prompt.contains("pnpm build && cargo test"));
        assert!(prompt.contains("- 旧命令：cargo test"));
        assert!(prompt.contains("cargo check --bins"));
        assert!(prompt.contains("发版前需要同时检查 bins"));
        assert!(prompt.contains("新增 cargo check --bins 门禁"));

        // 3. End-to-end merge_drifted_proposal_with_latest_note with mock OpenAI server
        let base = std::env::temp_dir().join(format!("sevo-drift-merge-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let store = SevoStore::open(base.join("data")).expect("open store");

        let merged_output = "# 校验规范\n\n- 最新命令：pnpm build、cargo test 与 cargo check --bins。\n- 保留既有流程约束。";
        let payload = json!({
            "choices": [{
                "message": {
                    "content": json!({ "content": merged_output }).to_string()
                }
            }]
        })
        .to_string();
        let (mock_url, _handle) = spawn_raw_mock_openai_server(move |_body| {
            (200, "application/json", vec![payload.as_bytes().to_vec()])
        });
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "mock-drift-merge".to_string(),
                label: "Mock Drift Merge".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: vec![],
                env: BTreeMap::new(),
                model: "mock-model".to_string(),
                base_url: mock_url,
                api_key: "sk-mock".to_string(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();

        let merged = merge_drifted_proposal_with_latest_note(
            &store,
            Some("mock-drift-merge"),
            "校验规范",
            "# 校验规范\n\n- 最新命令：pnpm build && cargo test\n",
            &sample_proposal,
        )
        .expect("merge_drifted_proposal_with_latest_note should succeed");
        assert!(merged.contains("cargo check --bins"));
        assert!(merged.ends_with('\n'));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_low_read_rescue_self_heal_and_autonomous_priority_before_dormant() {
        assert_eq!(
            build_low_read_rescue_fingerprint("note-abc"),
            "trigger_rescue:note-abc"
        );
        // parse_self_heal_output_with_options accepts trigger_hint-only update JSON for low_read_rescue
        let parsed = self_heal::parse_self_heal_output_with_options(
            r#"{"decision":"update","title":"优化触发词","trigger_hint":"修改支付回调重试配置前查阅","scene":"原触发词过于宽泛","before_text":"","after_text":""}"#,
            true,
        )
        .expect("trigger_hint-only update should be valid for low_read_rescue");
        assert_eq!(parsed.decision, "update");
        assert_eq!(parsed.trigger_hint, "修改支付回调重试配置前查阅");

        let base = std::env::temp_dir().join(format!(
            "sevo-curator-low-read-rescue-{}",
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let store = SevoStore::open(base.clone()).unwrap();

        // Create an unpinned note that has ALREADY reached 25 exposures with 0 reads
        let note = store
            .create_note(
                "sevo",
                "日志分片排查说明",
                "# 日志分片排查说明\n\n- 排查跨区导出超时时优先检查华东慢查询分片范围。\n",
            )
            .expect("create note");
        store
            .update_note_trigger(&note.id, "遇导出报错后查阅")
            .expect("set weak trigger");
        for i in 0..crate::store::DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_session_note_exposures(
                    &format!("sess-rescue-{i}"),
                    "",
                    std::slice::from_ref(&note.id),
                )
                .unwrap();
        }
        assert_eq!(
            store.read_note(&note.id).unwrap().exposed_count,
            crate::store::DORMANT_EXPOSURE_THRESHOLD
        );

        let payload = json!({
            "choices": [{
                "message": {
                    "content": json!({
                        "decision": "update",
                        "title": "优化《日志分片排查说明》触发词",
                        "trigger_hint": "修改跨区订单导出或日志分片查询前查阅",
                        "scene": "原触发词为事后报错描述，改为前置动作条件",
                        "summary_points": ["将触发场景改为动手前的前置动作条件"],
                        "before_text": "",
                        "after_text": ""
                    }).to_string()
                }
            }]
        })
        .to_string();
        let (mock_url, _handle) = spawn_raw_mock_openai_server(move |_body| {
            (200, "application/json", vec![payload.as_bytes().to_vec()])
        });
        store
            .save_curator_engine_override(&CuratorEngineConfigInput {
                id: "mock-rescue-engine".to_string(),
                label: "Mock Rescue Engine".to_string(),
                protocol: "openai_api".to_string(),
                command: String::new(),
                args: vec![],
                env: BTreeMap::new(),
                model: "mock-model".to_string(),
                base_url: mock_url,
                api_key: "sk-mock".to_string(),
                enabled: true,
                note: String::new(),
            })
            .unwrap();
        let mut settings = store.get_automation_settings().unwrap();
        settings.mode = "autonomous".to_string();
        settings.quality_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "mock-rescue-engine".to_string(),
            model: "mock-model".to_string(),
            reasoning_effort: String::new(),
        }];
        store.save_automation_settings(&settings).unwrap();

        // Pass 1: >=25 exposure note without `trigger_rescue:<id>` MUST get rescued (NOT deleted by dormant!)
        let pass1 = run_autonomous_rsi_self_heal_pass(base.clone(), 4, 0, None)
            .expect("autonomous self heal pass 1");
        assert_eq!(pass1.proposals_created, 1);
        assert!(
            pass1
                .step_items
                .iter()
                .any(|item| item.action == "优化触发词"),
            "step_items should contain 优化触发词: {:?}",
            pass1.step_items
        );
        assert!(
            store.has_auto_heal_fingerprint(&build_low_read_rescue_fingerprint(&note.id)),
            "single-shot rescue fingerprint must be recorded"
        );
        let props1 = store.list_proposals().unwrap();
        assert_eq!(props1.len(), 1);
        assert_eq!(props1[0].kind, "修正");
        assert_eq!(props1[0].trigger_hint, "修改跨区订单导出或日志分片查询前查阅");

        // Approve rescue proposal -> exposed_count resets to 0
        let approved = store.approve_proposal(&props1[0].id).expect("approve rescue");
        assert_eq!(approved.updated_note.exposed_count, 0);

        // Simulate another 25 exposures with 0 reads -> now `trigger_rescue:<id>` is already consumed,
        // so Pass 2 MUST deterministically transition the note to `dormant` (0 cleanup proposals).
        for i in 0..crate::store::DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_session_note_exposures(
                    &format!("sess-after-rescue-{i}"),
                    "",
                    std::slice::from_ref(&note.id),
                )
                .unwrap();
        }
        let pass2 = run_autonomous_rsi_self_heal_pass(base.clone(), 4, 0, None)
            .expect("autonomous self heal pass 2");
        assert_eq!(pass2.proposals_created, 0);
        assert_eq!(pass2.silent_resolved_count, 1);
        assert!(
            pass2
                .step_items
                .iter()
                .any(|item| item.action == "休眠笔记"),
            "after rescue fingerprint is consumed, 25 exposures must transition note to dormant: {:?}",
            pass2.step_items
        );
        let props2 = store.list_proposals().unwrap();
        assert!(
            !props2
                .iter()
                .any(|p| p.kind == "清理" && p.target_note_id == note.id),
            "must NOT create delete proposal solely for 0-read exposures"
        );
        let dormant_note = store.read_note(&note.id).expect("read dormant note");
        assert_eq!(dormant_note.status, "dormant");

        // Still searchable, skipped in bootstrap
        let search_hits = store
            .search_notes(Some("导出"), Some("personal"), Some("sevo"))
            .expect("search dormant");
        assert!(search_hits.iter().any(|n| n.id == note.id && n.status == "dormant"));
        let boot = store.bootstrap_project(Some("sevo"), None).expect("bootstrap");
        assert!(!boot.note_map.iter().any(|n| n.note_id == note.id));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_preference_note_immune_to_autonomous_low_read_rescue_and_dormancy() {
        let base = std::env::temp_dir().join(format!(
            "sevo-pref-immunity-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = SevoStore::open(base.clone()).expect("open store");
        let note = store
            .create_note(
                "sevo",
                "长期偏好规则",
                "# 长期偏好规则\n\n- 严格禁止自动删除长期偏好。\n",
            )
            .expect("create preference note");
        store
            .set_note_lifecycle(&note.id, "preference")
            .expect("set preference");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 30, hit_count = 0 WHERE id = ?1",
                rusqlite::params![note.id],
            )
            .unwrap();
        let mut settings = store.get_automation_settings().unwrap();
        settings.mode = "autonomous".to_string();
        store.save_automation_settings(&settings).unwrap();

        let pass = run_autonomous_rsi_self_heal_pass(base.clone(), 4, 0, None)
            .expect("run autonomous pass");
        assert_eq!(pass.proposals_created, 0);
        assert_eq!(pass.silent_resolved_count, 0);
        let refreshed = store.read_note(&note.id).expect("read preference note");
        assert_eq!(refreshed.status, "active");
        assert_eq!(refreshed.lifecycle, "preference");

        let _ = fs::remove_dir_all(&base);
    }
