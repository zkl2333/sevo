    use super::*;
    use crate::collector;
    use crate::models::{
        DropClueInput, ImportFileInput, PersonalSyncNote, PersonalSyncSnapshot,
        PersonalSyncTombstone, Proposal, SubmitChangeInput, SyncProjectIdentity,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "sevo-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self { path: dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn test_init_creates_clean_empty_store() {
        let tmp = TempDirGuard::new("init-clean");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        assert!(tmp.path.join("sevo.db").exists());
        assert!(tmp.path.join("personal").is_dir());
        assert!(tmp.path.join("team").is_dir());

        let overview = store.get_overview().expect("overview");
        assert_eq!(overview.pending_count, 0);
        assert_eq!(overview.personal_note_count, 0);
        assert_eq!(overview.team_note_count, 0);
        assert_eq!(overview.last_synced_at.len(), 5);
        assert_eq!(overview.last_synced_at.as_bytes()[2], b':');
        assert_eq!(store.get_setting("team_version", "0").unwrap(), "0");
        assert!(store.list_proposals().unwrap().is_empty());
        assert!(store.search_notes(None, None, None).unwrap().is_empty());
        assert!(store.get_team_state().unwrap().inbox.is_empty());
    }

    #[test]
    fn test_seed_demo_data_writes_markdown_files_and_db() {
        let tmp = TempDirGuard::new("init");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        assert!(tmp.path.join("sevo.db").exists());
        assert!(tmp
            .path
            .join("personal/桌面客户端/client-identity.md")
            .exists());
        assert!(tmp
            .path
            .join("personal/云端控制台/elk-domains.md")
            .exists());
        assert!(tmp
            .path
            .join("team/桌面客户端/ws-error-codes.md")
            .exists());

        let overview = store.get_overview().expect("overview");
        assert_eq!(overview.pending_count, 3);
        assert_eq!(overview.personal_note_count, 4);
        assert_eq!(overview.team_note_count, 2);
        assert_eq!(overview.last_synced_at.len(), 5);
        assert_eq!(overview.last_synced_at.as_bytes()[2], b':');
        assert_eq!(store.get_setting("team_version", "0").unwrap(), "14");
    }

    #[test]
    fn test_fts5_search_chinese_and_english() {
        let tmp = TempDirGuard::new("fts5");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let zh_hits = store
            .search_notes(Some("上报"), Some("personal"), None)
            .expect("search zh");
        assert!(!zh_hits.is_empty());
        assert_eq!(zh_hits[0].id, "personal-desktop-client-client-identity");

        let en_hits = store
            .search_notes(Some("ws_heartbeat_timeout"), None, None)
            .expect("search en");
        assert_eq!(en_hits.len(), 1);
        assert_eq!(en_hits[0].id, "personal-desktop-client-reconnect-guide");

        let team_hits = store
            .search_notes(Some("抢占"), Some("team"), Some("桌面客户端"))
            .expect("search team");
        assert_eq!(team_hits.len(), 1);
        assert_eq!(team_hits[0].id, "team-desktop-client-ws-error-codes");
    }

    #[test]
    fn test_self_check_clean_passes() {
        let tmp = TempDirGuard::new("selfcheck");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let clean = store
            .run_self_check("prop-client-identity")
            .expect("clean self check");
        assert!(clean.all_passed, "expected clean check to pass: {:?}", clean.items);
        assert_eq!(clean.items.len(), 2);

        // 端隔离硬编码检查已移除：跨平台标记不再被自检拦截
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "移动端 App".to_string(),
                kind: "新增".to_string(),
                title: "移动端同步排查".to_string(),
                scene: "排查移动端同步失败".to_string(),
                note_id: None,
                target_slug: Some("mobile-sync-check".to_string()),
                before_text: None,
                after_text: "- 先检查 HKEY_LOCAL_MACHINE 注册表与 DesktopClient.exe 进程".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("platform markers no longer blocked");
        assert_eq!(submitted.proposal.status, "pending");
    }

    #[test]
    fn test_approve_proposal_updates_disk_revision_and_fts() {
        let tmp = TempDirGuard::new("approve");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let res = store
            .approve_proposal("prop-client-identity")
            .expect("approve");
        assert_eq!(res.proposal.status, "approved");
        assert_eq!(res.updated_note.version, 2);

        let disk_text = fs::read_to_string(&res.updated_note.file_path).expect("read disk");
        assert!(disk_text.contains("pc_client_id"));
        assert!(!disk_text.contains("统一使用 `client_id`"));

        let revs = store
            .list_revisions("personal-desktop-client-client-identity")
            .expect("revisions");
        assert_eq!(revs.len(), 2);
        assert_eq!(revs[0].version, 2);

        let hits = store
            .search_notes(Some("pc_client_id"), Some("personal"), None)
            .expect("fts after approve");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "personal-desktop-client-client-identity");
    }

    #[test]
    fn test_create_save_and_rollback_note() {
        let tmp = TempDirGuard::new("rollback");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let created = store
            .create_note("云端控制台", "打印队列卡顿排查", "# 打印队列卡顿排查\n\n- 初始版本内容\n")
            .expect("create");
        assert_eq!(created.version, 1);
        assert!(Path::new(&created.file_path).exists());

        let saved = store
            .save_note(
                &created.id,
                "打印队列卡顿排查",
                "# 打印队列卡顿排查\n\n- 第二版补充内容\n",
                Some("补充队列积压阈值"),
            )
            .expect("save");
        assert_eq!(saved.version, 2);

        let revs = store.list_revisions(&created.id).expect("revs");
        assert_eq!(revs.len(), 2);
        let v1_id = revs.last().unwrap().id;

        let rolled = store.rollback_note(&created.id, v1_id).expect("rollback");
        assert_eq!(rolled.version, 3);
        assert!(rolled.content.contains("初始版本内容"));
        let disk_text = fs::read_to_string(&rolled.file_path).unwrap();
        assert!(disk_text.contains("初始版本内容"));
    }

    #[test]
    fn test_project_spaces_review_peer_modes_and_scoped_publish() {
        let tmp = TempDirGuard::new("team");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // Configure two independent project spaces: one in review mode, one in peer mode
        let state = store
            .upsert_project_space("桌面客户端", "review", "maintainer")
            .expect("create review space");
        assert_eq!(state.spaces.len(), 1);
        assert_eq!(state.spaces[0].project, "桌面客户端");
        assert_eq!(state.spaces[0].mode, "review");
        assert_eq!(state.spaces[0].local_role, "maintainer");
        assert_eq!(state.team_note_count, 2);

        store
            .set_setting("last_synced_at", "08:00")
            .expect("seed old sync time");
        let synced = store.check_team_sync().expect("check sync");
        assert_eq!(synced.last_synced_at, now_hhmm());

        // Review mode: promote queues into inbox, scoped publish releases only that project
        let item = store
            .promote_to_team(
                "personal-desktop-client-reconnect-guide",
                Some("共享断线重连排查要点"),
            )
            .expect("promote");
        assert_eq!(item.status, "queued");

        store
            .set_setting("last_synced_at", "08:05")
            .expect("seed stale sync time before publish");
        let published = store
            .publish_team_release(Some("桌面客户端"))
            .expect("publish scoped project");
        assert_eq!(published.released_count, 1);
        assert_eq!(published.team_state.team_note_count, 3);
        assert!(published.team_state.inbox.is_empty());
        assert_eq!(published.team_state.last_synced_at, now_hhmm());
        assert!(tmp
            .path
            .join("team/桌面客户端/reconnect-guide.md")
            .exists());

        let team_notes = store
            .search_notes(Some("ws_heartbeat_timeout"), Some("team"), None)
            .expect("search published team note");
        assert_eq!(team_notes.len(), 1);

        // Peer (mutual-trust) mode: promote publishes immediately without waiting in review inbox
        store
            .upsert_project_space("副业小队", "peer", "maintainer")
            .expect("create peer space");
        let peer_src = store
            .create_note("副业小队", "部署清单", "# 部署清单\n\n- 蓝绿切换前先检查健康探针\n")
            .expect("create peer note");
        let promoted = store
            .promote_to_team(&peer_src.id, Some("平等互信直接发布"))
            .expect("peer promote");
        assert_eq!(promoted.status, "published");
        assert!(store.get_team_state().unwrap().inbox.is_empty());
        assert_eq!(
            store
                .search_notes(Some("健康探针"), Some("team"), Some("副业小队"))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_rsi_hit_telemetry_dismissal_feedback_and_health_report() {
        let tmp = TempDirGuard::new("rsi-telemetry");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 1. 命中遥测：存在的笔记累加命中，不存在的 ID 忽略
        let updated = store
            .record_note_hits(&[
                "personal-desktop-client-client-identity".to_string(),
                "note-not-exist".to_string(),
            ])
            .expect("record hits");
        assert_eq!(updated, 1);
        let detail = store
            .read_note("personal-desktop-client-client-identity")
            .expect("read note");
        assert_eq!(detail.hit_count, 1);
        assert!(!detail.last_hit_at.is_empty());

        // 2. 自动化设置：持久化 + 边界夹取
        store
            .save_automation_settings(&AutomationSettings {
                mode: "full_pipeline".to_string(),
                scan_interval_mins: 1,
                auto_sync_enabled: true,
                auto_sync_interval_mins: 999_999,
                ..AutomationSettings::default()
            })
            .expect("save automation settings");
        let loaded = store.get_automation_settings().expect("load settings");
        assert_eq!(loaded.mode, "full_pipeline");
        assert_eq!(loaded.scan_interval_mins, 5);
        assert!(loaded.auto_sync_enabled);
        assert_eq!(loaded.auto_sync_interval_mins, 24 * 60);

        // 3. 忽略反馈：忽略提案时自动沉淀偏好
        store
            .dismiss_proposal("prop-client-identity")
            .expect("dismiss proposal");
        let feedback = store.list_dismissal_feedback(10).expect("list feedback");
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0].kind, "提案·修正");
        assert_eq!(feedback[0].title, "桌面客户端与移动端上报标识分开写");

        // 4. 体检报告：基于目录曝光阈值的沉睡条目判定（替代 14 天自然日历）
        // ① 即使 updated_at 是 30+ 天前，只要 exposed_count < 25（冷门未活跃项目）绝不误报进 dormant_notes
        store
            .toggle_note_pin("personal-desktop-client-client-identity", true)
            .expect("pin note for exposure guard test");
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2020-01-01 00:00:00' WHERE id = 'personal-desktop-client-reconnect-guide'",
                [],
            )
            .expect("backdate note");
        for _ in 0..3 {
            store
                .record_note_exposures(&[
                    "personal-desktop-client-reconnect-guide".to_string(),
                    "personal-desktop-client-client-identity".to_string(),
                ])
                .expect("record partial exposures");
        }
        let unpinned_partial = store
            .read_note("personal-desktop-client-reconnect-guide")
            .expect("read partial exposed note");
        assert_eq!(unpinned_partial.exposed_count, 3);
        let pinned_after_exposure = store
            .read_note("personal-desktop-client-client-identity")
            .expect("read pinned note");
        assert_eq!(
            pinned_after_exposure.exposed_count, 0,
            "pinned notes must never accumulate exposed_count"
        );

        let report = store.get_rsi_health_report().expect("rsi report");
        assert_eq!(report.total_hits, 1);
        assert_eq!(report.dismissal_feedback_count, 1);
        assert!(
            !report
                .dormant_notes
                .iter()
                .any(|n| n.note_id == "personal-desktop-client-reconnect-guide"),
            "old note with <25 exposures must NOT be flagged dormant: {:?}",
            report.dormant_notes
        );

        // ② 当目录曝光累计达到 >= 25 次且 hit_count == 0 时进入待休眠计数，转入 dormant 状态后进入 dormant_notes
        for _ in 3..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("accumulate exposures to threshold");
        }
        let report_pending_dormant = store.get_rsi_health_report().expect("rsi pending dormant report");
        assert_eq!(report_pending_dormant.funnel.pending_dormant_count, 1);
        assert!(
            !report_pending_dormant
                .dormant_notes
                .iter()
                .any(|n| n.note_id == "personal-desktop-client-reconnect-guide"),
            "active note awaiting dormancy must not appear in dormant_notes yet"
        );
        store
            .set_note_status("personal-desktop-client-reconnect-guide", "dormant")
            .expect("mark dormant");
        let report_dormant = store.get_rsi_health_report().expect("rsi dormant report");
        assert_eq!(report_dormant.funnel.dormant_note_count, 1);
        let dormant_item = report_dormant
            .dormant_notes
            .iter()
            .find(|n| n.note_id == "personal-desktop-client-reconnect-guide")
            .expect("dormant note should enter dormant_notes");
        assert_eq!(dormant_item.exposed_count, DORMANT_EXPOSURE_THRESHOLD);
        assert_eq!(dormant_item.status, "dormant");

        // 恢复活跃后清零曝光并移出 dormant_notes
        let restored = store
            .set_note_status("personal-desktop-client-reconnect-guide", "active")
            .expect("restore active");
        assert_eq!(restored.status, "active");
        assert_eq!(restored.exposed_count, 0);

        // 被命中过的笔记即使曝光 >= 25 且时间很老也不应列为待休眠或沉睡
        store
            .toggle_note_pin("personal-desktop-client-client-identity", false)
            .expect("unpin for hit exclusion test");
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-client-identity".to_string()])
                .expect("expose hit note");
        }
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2020-01-01 00:00:00' WHERE id = 'personal-desktop-client-client-identity'",
                [],
            )
            .expect("backdate hit note");
        let report2 = store.get_rsi_health_report().expect("rsi report 2");
        assert!(!report2
            .dormant_notes
            .iter()
            .any(|n| n.note_id == "personal-desktop-client-client-identity"));
        assert!(store
            .list_pending_dormancy_candidates(10)
            .unwrap()
            .is_empty());

        // ③ 修改 trigger_hint 后 exposed_count 归零并保持活跃
        let after_trigger = store
            .update_note_trigger(
                "personal-desktop-client-reconnect-guide",
                "排查 ws_heartbeat_timeout 与重连策略时查阅",
            )
            .expect("update trigger resets exposure");
        assert_eq!(after_trigger.exposed_count, 0);
        let report_after_trigger = store.get_rsi_health_report().expect("rsi report after trigger");
        assert!(!report_after_trigger
            .dormant_notes
            .iter()
            .any(|n| n.note_id == "personal-desktop-client-reconnect-guide"));

        // save_note 同样重置 exposed_count 为 0
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("re-expose note");
        }
        assert_eq!(
            store
                .read_note("personal-desktop-client-reconnect-guide")
                .unwrap()
                .exposed_count,
            DORMANT_EXPOSURE_THRESHOLD
        );
        let after_save = store
            .save_note(
                "personal-desktop-client-reconnect-guide",
                &after_trigger.title,
                &format!("{}\n- 补充：检查代理心跳保持\n", after_trigger.content.trim_end()),
                Some("测试保存重置曝光"),
            )
            .expect("save_note resets exposure");
        assert_eq!(after_save.exposed_count, 0);

        // approve_proposal（修正）同样重置 exposed_count 为 0
        for _ in 0..DORMANT_EXPOSURE_THRESHOLD {
            store
                .record_note_exposures(&["personal-desktop-client-reconnect-guide".to_string()])
                .expect("expose before approve_proposal");
        }
        let fix_sub = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "修正".to_string(),
                title: "补充重连代理心跳检查细节".to_string(),
                scene: "重连异常排查".to_string(),
                note_id: Some("personal-desktop-client-reconnect-guide".to_string()),
                target_slug: None,
                before_text: Some("- 补充：检查代理心跳保持".to_string()),
                after_text: "- 补充：检查代理心跳保持与超时重试上限".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit fix proposal");
        let approved_fix = store
            .approve_proposal(&fix_sub.proposal.id)
            .expect("approve fix proposal");
        assert_eq!(approved_fix.updated_note.exposed_count, 0);
    }

    #[test]
    fn test_submit_new_note_proposal_self_check_and_approve_creates_file_and_fts() {
        let tmp = TempDirGuard::new("mcp-new-note");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "新增".to_string(),
                title: "本地端口占用排查指南".to_string(),
                scene: "用户启动客户端提示 7340 端口冲突".to_string(),
                note_id: None,
                target_slug: Some("port-conflict-guide".to_string()),
                before_text: None,
                after_text: "- 使用 `netstat -ano | findstr 7340` 定位占用进程\n- 确认无代理残留后重启 PC 客户端".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit clean new note proposal");

        assert!(submitted.self_check.all_passed);
        assert_eq!(submitted.proposal.kind, "新增");
        assert_eq!(submitted.proposal.status, "pending");
        assert!(submitted.proposal.target_note_id.is_empty());

        let check = store
            .run_self_check(&submitted.proposal.id)
            .expect("run self check on new note proposal");
        assert!(check.all_passed);

        let approved = store
            .approve_proposal(&submitted.proposal.id)
            .expect("approve new note proposal");
        assert_eq!(approved.proposal.status, "approved");
        assert_eq!(
            approved.updated_note.id,
            "personal-桌面客户端-port-conflict-guide"
        );
        assert_eq!(
            approved.proposal.target_note_id,
            approved.updated_note.id
        );

        let expected_path = tmp
            .path
            .join("personal/桌面客户端/port-conflict-guide.md");
        assert!(expected_path.exists());
        let disk_text = fs::read_to_string(&expected_path).expect("read created md");
        assert!(disk_text.contains("netstat -ano"));

        let hits = store
            .search_notes(Some("端口占用"), Some("personal"), Some("桌面客户端"))
            .expect("fts search newly approved note");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "personal-桌面客户端-port-conflict-guide");
    }

    #[test]
    fn test_submit_change_allows_config_examples() {
        let tmp = TempDirGuard::new("mcp-block");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        let before_count = store.list_proposals().unwrap().len();

        // Config examples (Bearer / secret= / 11-digit order no.) are no longer falsely blocked
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "云端控制台".to_string(),
                kind: "新增".to_string(),
                title: "接口鉴权与单号排查示例".to_string(),
                scene: "记录测试单号与鉴权头示例".to_string(),
                note_id: None,
                target_slug: Some("auth-order-example".to_string()),
                before_text: None,
                after_text: "- 请求头 `Authorization: Bearer demo_token`，配置 `secret=demo`，测试单号 `13800138000`".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("config example should not be blocked by redaction rules");
        assert!(submitted.self_check.all_passed);
        assert_eq!(submitted.self_check.items.len(), 2);
        assert_eq!(store.list_proposals().unwrap().len(), before_count + 1);
    }

    #[test]
    fn test_prepare_change_and_resubmit_rejected_with_concurrent_connections() {
        let tmp = TempDirGuard::new("mcp-concurrent");
        let store_desktop = SevoStore::open(tmp.path.clone()).expect("open desktop store");
        store_desktop.seed_demo_data().expect("seed demo data");
        let store_mcp = SevoStore::open(tmp.path.clone()).expect("open mcp store");

        let mode: String = store_mcp
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("query journal mode");
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        let timeout: i64 = store_mcp
            .conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("query busy_timeout");
        assert_eq!(timeout, 5000);

        // Mark proposal as needs_rewrite to verify MCP prepare_change & resubmit_rejected flow
        store_desktop
            .conn
            .execute(
                "UPDATE proposals SET reject_reason = '篇幅过长请精简', needs_rewrite = 1, revision_count = 1 WHERE id = 'prop-client-identity'",
                [],
            )
            .expect("mark needs_rewrite");

        // MCP prepare_change sees existing notes and the rejected proposal
        let prep = store_mcp
            .prepare_change("桌面客户端", Some("上报"))
            .expect("prepare change");
        assert!(!prep.existing_notes.is_empty());
        assert!(prep
            .rejected_proposals
            .iter()
            .any(|r| r.proposal_id == "prop-client-identity" && r.reject_reason == "篇幅过长请精简"));

        // Resubmit exceeding length limit must fail self-check
        let too_long = "- 补充过长说明：请务必区分多端标识字段并完整记录各端通道。".repeat(25);
        let err_too_long = store_mcp
            .resubmit_rejected("prop-client-identity", &too_long, None)
            .expect_err("overlong rewrite should fail self-check");
        assert!(err_too_long.contains("篇幅检查"));

        // Resubmit with source ref succeeds and clears needs_rewrite
        let resubmitted = store_mcp
            .resubmit_rejected(
                "prop-client-identity",
                "- PC 端：`pc_client_id`（`src/main/telemetry.ts`）\n- 移动端：`mobile_device_id`（移动端独立通道）",
                None,
            )
            .expect("resubmit valid rewrite");
        assert!(resubmitted.self_check.all_passed);
        assert_eq!(resubmitted.proposal.revision_count, 2);

        let prep_after = store_mcp
            .prepare_change("桌面客户端", None)
            .expect("prepare change after resubmit");
        assert!(!prep_after
            .rejected_proposals
            .iter()
            .any(|r| r.proposal_id == "prop-client-identity"));
    }

    #[test]
    fn test_list_projects_sorted_by_count_desc_then_name_asc() {
        let tmp = TempDirGuard::new("list-projects");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        assert!(store.list_projects().unwrap().is_empty());

        store.create_note("B项目", "B1", "# B1\n\n内容").unwrap();
        store.create_note("A项目", "A1", "# A1\n\n内容").unwrap();
        store.create_note("C项目", "C1", "# C1\n\n内容").unwrap();
        store.create_note("C项目", "C2", "# C2\n\n内容").unwrap();
        store.create_note("C项目", "C3", "# C3\n\n内容").unwrap();
        store.create_note("B项目", "B2", "# B2\n\n内容").unwrap();

        let projects = store.list_projects().expect("list projects");
        assert_eq!(projects, vec!["C项目", "B项目", "A项目"]);

        // 再加一篇 A项目，与 B项目同为 2 篇，应按名称升序 A项目 在 B项目 之前
        store.create_note("A项目", "A2", "# A2\n\n内容").unwrap();
        let projects = store.list_projects().expect("list projects tie break");
        assert_eq!(projects, vec!["C项目", "A项目", "B项目"]);
    }

    #[test]
    fn test_delete_note_cleans_disk_db_fts_revisions_inbox_and_blocks_team() {
        let tmp = TempDirGuard::new("delete-note");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 1. 协作中的只读副本禁止删除；退出项目协作后可删本地副本
        store
            .upsert_project_space("桌面客户端", "review", "maintainer")
            .expect("upsert space");
        let team_err = store
            .delete_note("team-desktop-client-ws-error-codes")
            .expect_err("team note in active space must not be deleted");
        assert!(team_err.contains("退出共享"));
        assert!(store.read_note("team-desktop-client-ws-error-codes").is_ok());

        // 2. 退出项目协作后，本地副本可删除（源不受影响）
        store.remove_project_space("桌面客户端").expect("remove space");
        store
            .delete_note("team-desktop-client-ws-error-codes")
            .expect("team note deletable after exiting space");
        assert!(!tmp
            .path
            .join("team/桌面客户端/ws-error-codes.md")
            .exists());

        // 2. 删除个人笔记：先推送到 team_inbox，确认同步清理磁盘、notes、revisions、FTS、team_inbox
        let personal_id = "personal-desktop-client-reconnect-guide";
        let note = store.read_note(personal_id).expect("read personal note");
        assert!(Path::new(&note.file_path).exists());
        store
            .promote_to_team(personal_id, Some("待删测试队列"))
            .expect("promote");
        assert_eq!(store.get_team_state().unwrap().inbox.len(), 1);

        store.delete_note(personal_id).expect("delete personal note");

        assert!(!Path::new(&note.file_path).exists());
        assert!(store.read_note(personal_id).is_err());
        assert!(store.list_revisions(personal_id).unwrap().is_empty());
        assert!(store.get_team_state().unwrap().inbox.is_empty());
        assert!(store
            .search_notes(Some("ws_heartbeat_timeout"), Some("personal"), None)
            .unwrap()
            .is_empty());
        let backup_dir = tmp.path.join("backups").join("deleted-notes");
        let backup_entries: Vec<_> = fs::read_dir(&backup_dir)
            .expect("read deleted-notes backup dir")
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            backup_entries.iter().any(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("reconnect-guide-")
                    && name.ends_with(".md")
                    && fs::read_to_string(e.path()).unwrap_or_default() == note.content
            }),
            "delete_note must archive personal note markdown into backups/deleted-notes"
        );

        // 3. 磁盘文件预先缺失时删除个人笔记不应报错
        let created = store
            .create_note("云端控制台", "缺文件删除测试", "# 缺文件删除测试\n\n正文")
            .expect("create");
        fs::remove_file(&created.file_path).expect("remove disk file manually");
        store
            .delete_note(&created.id)
            .expect("delete note when disk file already missing");
        assert!(store.read_note(&created.id).is_err());
    }

    #[test]
    fn test_move_note_project_moves_file_handles_collision_and_records_revision() {
        let tmp = TempDirGuard::new("move-project");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        // 禁止移动共享只读副本
        let team_err = store
            .move_note_project("team-desktop-client-ws-error-codes", "云端控制台")
            .expect_err("team note cannot be moved");
        assert!(team_err.contains("共享只读副本"));

        // 禁止空分类
        let empty_err = store
            .move_note_project("personal-cloud-console-elk-domains", "   ")
            .expect_err("empty project must fail");
        assert!(empty_err.contains("不能为空"));

        // 预先在目标目录制造同名文件/slug 冲突
        let blocker = store
            .create_note_internal(
                "桌面客户端",
                "已有同名日志入口",
                "# 已有同名日志入口\n\n占坑内容\n",
                Some("elk-domains"),
                "新建笔记",
                None,
            )
            .expect("create blocker");
        assert_eq!(blocker.slug, "elk-domains");

        let before = store
            .read_note("personal-cloud-console-elk-domains")
            .expect("read source");
        let old_path = PathBuf::from(&before.file_path);
        assert!(old_path.exists());

        let moved = store
            .move_note_project("personal-cloud-console-elk-domains", "桌面客户端")
            .expect("move project");

        assert_eq!(moved.id, before.id);
        assert_eq!(moved.project, "桌面客户端");
        assert_eq!(moved.slug, "elk-domains-2");
        assert_eq!(moved.version, before.version + 1);
        assert!(!old_path.exists());
        assert!(Path::new(&moved.file_path).exists());
        assert!(moved.file_path.contains("桌面客户端"));
        // 确认占坑文件未被覆盖
        let blocker_disk = fs::read_to_string(&blocker.file_path).unwrap();
        assert!(blocker_disk.contains("占坑内容"));

        // 校验版本快照摘要
        let revs = store.list_revisions(&moved.id).expect("revisions");
        assert_eq!(revs[0].version, moved.version);
        assert_eq!(revs[0].summary, "调整分类至「桌面客户端」");

        // 校验 FTS 新分类命中、旧分类不命中
        let new_hits = store
            .search_notes(Some("legacy"), Some("personal"), Some("桌面客户端"))
            .expect("fts new project");
        assert!(new_hits.iter().any(|n| n.id == moved.id));
        let old_hits = store
            .search_notes(Some("legacy"), Some("personal"), Some("云端控制台"))
            .expect("fts old project");
        assert!(old_hits.iter().all(|n| n.id != moved.id));
    }

    #[test]
    fn test_import_markdown_files_extracts_titles_skips_empty_and_indexes_fts() {
        let tmp = TempDirGuard::new("import-md");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // 空分类校验
        assert!(store
            .import_markdown_files(
                "  ",
                vec![ImportFileInput {
                    filename: "a.md".to_string(),
                    content: "# A\n\nbody".to_string(),
                }],
            )
            .is_err());

        // 空文件列表校验
        assert!(store.import_markdown_files("云端控制台", vec![]).is_err());

        // 全空内容校验
        assert!(store
            .import_markdown_files(
                "云端控制台",
                vec![ImportFileInput {
                    filename: "empty.md".to_string(),
                    content: "   \n\t  ".to_string(),
                }],
            )
            .is_err());

        let imported = store
            .import_markdown_files(
                "工单服务",
                vec![
                    ImportFileInput {
                        filename: "ignored-empty.md".to_string(),
                        content: "   ".to_string(),
                    },
                    ImportFileInput {
                        filename: "dir/ws_reconnect.md".to_string(),
                        content: "# WebSocket 断线排查清单  \n\n- 检查 `heartbeat_ack` 延迟\n".to_string(),
                    },
                    ImportFileInput {
                        filename: "订单导出超时.markdown".to_string(),
                        content: "## 二级标题不算一级标题\n\n直接记录导出超时的排查命令。\n".to_string(),
                    },
                    ImportFileInput {
                        filename: "打印机队列备注.TXT".to_string(),
                        content: "重启 spooler 服务即可恢复。".to_string(),
                    },
                ],
            )
            .expect("import markdown files");

        assert_eq!(imported.len(), 3);
        assert_eq!(imported[0].title, "WebSocket 断线排查清单");
        assert_eq!(imported[0].project, "工单服务");
        assert!(Path::new(&imported[0].file_path).exists());

        assert_eq!(imported[1].title, "订单导出超时");
        assert_eq!(imported[2].title, "打印机队列备注");

        let revs = store.list_revisions(&imported[0].id).expect("revisions");
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0].summary, "本地导入 Markdown");

        let hits = store
            .search_notes(Some("heartbeat_ack"), Some("personal"), Some("工单服务"))
            .expect("fts imported note");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, imported[0].id);
    }

    #[test]
    fn test_resolve_safe_data_path_enforces_data_dir_boundary() {
        let tmp = TempDirGuard::new("safe-path");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        let created = store
            .create_note("云端控制台", "边界测试", "# 边界测试\n\n内容")
            .expect("create");

        assert!(store.resolve_safe_data_path(&created.file_path).is_ok());
        assert!(store
            .resolve_safe_data_path(&tmp.path.to_string_lossy())
            .is_ok());

        // 越界目录（父级临时目录）必须拒绝
        let outside = std::env::temp_dir();
        let err = store
            .resolve_safe_data_path(&outside.to_string_lossy())
            .expect_err("outside path must be rejected");
        assert!(err.contains("安全校验"));

        // 相对路径穿越必须拒绝
        let traversal = store
            .resolve_safe_data_path("..")
            .expect_err("parent traversal must be rejected");
        assert!(traversal.contains("安全校验"));

        // 不存在路径必须报错
        assert!(store.resolve_safe_data_path("personal/nonexistent.md").is_err());
    }

    #[test]
    fn test_dismiss_and_clear_approved_proposals() {
        let tmp = TempDirGuard::new("proposal-cleanup");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");
        store.seed_demo_data().expect("seed demo data");

        let note_before = store
            .read_note("personal-cloud-console-elk-domains")
            .unwrap()
            .content;

        // 1. 忽略不存在的建议返回错误
        let missing_err = store
            .dismiss_proposal("prop-not-exist")
            .expect_err("missing proposal must fail");
        assert!(missing_err.contains("未找到"));

        // 2. 忽略待处理建议：删除提案，不改笔记
        store
            .dismiss_proposal("prop-remove-old-domain")
            .expect("dismiss proposal");
        assert_eq!(
            store
                .read_note("personal-cloud-console-elk-domains")
                .unwrap()
                .content,
            note_before
        );
        assert!(store
            .list_proposals()
            .unwrap()
            .iter()
            .all(|p| p.id != "prop-remove-old-domain"));

        // 3. 采纳 1 条建议后清理已采纳记录，应删除 1 条并保留其余 pending
        store
            .approve_proposal("prop-client-identity")
            .expect("approve one");
        let cleared = store
            .clear_approved_proposals()
            .expect("clear approved proposals");
        assert_eq!(cleared, 1);

        let remaining = store.list_proposals().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "prop-gray-script");
        assert_eq!(remaining[0].status, "pending");

        // 再次清理返回 0
        assert_eq!(store.clear_approved_proposals().unwrap(), 0);
    }

    #[test]
    fn test_drop_clue_anchor_verification_dedup_and_curate_link() {
        let tmp = TempDirGuard::new("clues-lifecycle");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // Create a real source file inside a fake repo dir
        let repo_dir = tmp.path.join("fake-repo");
        fs::create_dir_all(repo_dir.join("src")).unwrap();
        let real_file = repo_dir.join("src").join("telemetry.ts");
        fs::write(&real_file, "export const PC_KEY = 'pc_client_id';\n").unwrap();

        // 1. Fabricated absolute path must be rejected
        let fake_abs = repo_dir.join("src").join("hallucinated.ts");
        let err_abs = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: None,
                signal_kind: Some("主动上报".to_string()),
                title: "瞎编路径测试".to_string(),
                summary: "测试拦截不存在的绝对路径".to_string(),
                anchors: vec![fake_abs.to_string_lossy().to_string()],
                snippet: None,
                ..Default::default()
            })
            .expect_err("fabricated absolute path must fail");
        assert!(err_abs.contains("锚点路径核验未通过：本地未找到"));

        // 2. Fabricated relative path with existing project_path must be rejected
        let err_rel = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: None,
                title: "相对瞎编路径测试".to_string(),
                summary: "测试拦截不存在的相对路径".to_string(),
                anchors: vec!["src/not_exists.ts".to_string()],
                snippet: None,
                ..Default::default()
            })
            .expect_err("fabricated relative path must fail");
        assert!(err_rel.contains("锚点路径核验未通过：本地未找到 src/not_exists.ts"));

        // 3. Valid relative path with :line suffix succeeds (including config examples like Bearer / 11-digit number)
        let clue1 = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("用户纠正".to_string()),
                title: "PC 上报字段使用 pc_client_id".to_string(),
                summary: "核对 telemetry.ts 确认 PC 端上报字段是 pc_client_id，示例单号 13912345678".to_string(),
                anchors: vec!["src/telemetry.ts:1".to_string(), "gateway-client-*".to_string()],
                snippet: Some("Authorization: Bearer demo_tok; export const PC_KEY = 'pc_client_id';".to_string()),
                ..Default::default()
            })
            .expect("valid relative anchor should pass");
        assert_eq!(clue1.status, "pending");
        assert_eq!(clue1.source, "mcp");
        assert!(clue1.summary.contains("13912345678"));
        assert!(clue1.snippet.contains("Bearer demo_tok"));
        assert_eq!(store.get_overview().unwrap().clue_count, 1);

        // 4. Fingerprint dedup returns existing clue without duplicate row
        let dup = store
            .drop_clue(DropClueInput {
                project: "桌面客户端".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("用户纠正".to_string()),
                title: "PC 上报字段使用 pc_client_id".to_string(),
                summary: "重复摘要".to_string(),
                anchors: vec!["src/telemetry.ts".to_string()],
                snippet: None,
                ..Default::default()
            })
            .expect("dedup should return existing");
        assert_eq!(dup.id, clue1.id);
        assert_eq!(store.list_clues(None).unwrap().len(), 1);

        // 5. Submit proposal with source_clue_ids marks clue curated and links proposal_id
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "桌面客户端".to_string(),
                kind: "新增".to_string(),
                title: "PC 上报标识说明".to_string(),
                scene: "根据用户纠正线索整理".to_string(),
                note_id: None,
                target_slug: Some("pc-identity".to_string()),
                before_text: None,
                after_text: "- PC 端上报字段为 `pc_client_id`（来源：`src/telemetry.ts`）".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: Some(vec![clue1.id.clone()]),
                summary_points: None,
                ..Default::default()
            })
            .expect("submit linked proposal");

        let updated_clue = store.get_clue(&clue1.id).unwrap();
        assert_eq!(updated_clue.status, "curated");
        assert_eq!(updated_clue.proposal_id.as_deref(), Some(submitted.proposal.id.as_str()));
        assert_eq!(store.get_overview().unwrap().clue_count, 0);

        // 6. Add a second clue (non-path anchor), dismiss it, then clear processed clues
        let clue2 = store
            .drop_clue(DropClueInput {
                project: "云端控制台".to_string(),
                project_path: None,
                signal_kind: None,
                title: "排查命令记录".to_string(),
                summary: "日志索引排查命令锚点".to_string(),
                anchors: vec!["gateway-client-*".to_string()],
                snippet: None,
                ..Default::default()
            })
            .expect("non-path anchor should pass");
        store.dismiss_clue(&clue2.id).expect("dismiss clue2");
        assert_eq!(store.get_clue(&clue2.id).unwrap().status, "dismissed");

        let cleared = store.clear_processed_clues().expect("clear processed");
        assert_eq!(cleared, 2);
        assert!(store.list_clues(None).unwrap().is_empty());
    }

    #[test]
    fn test_project_mappings_multi_git_merge_discovery_and_list_projects() {
        let tmp = TempDirGuard::new("multi-git-merge");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let ws = tmp.path.join("workspace");
        let repo_web = ws.join("acme-web");
        let repo_api = ws.join("acme-api");
        let repo_other = ws.join("standalone-cli");
        let nested_ignored = ws.join("node_modules").join("fake-repo");
        fs::create_dir_all(repo_web.join(".git")).unwrap();
        fs::create_dir_all(repo_web.join("src")).unwrap();
        fs::write(repo_web.join("src").join("index.ts"), "export {}").unwrap();
        fs::create_dir_all(repo_api.join(".git")).unwrap();
        fs::create_dir_all(repo_api.join("cmd")).unwrap();
        fs::write(repo_api.join("cmd").join("main.go"), "package main").unwrap();
        fs::create_dir_all(repo_other.join(".git")).unwrap();
        fs::create_dir_all(nested_ignored.join(".git")).unwrap();

        // Bind two separate Git repos into one logical project
        let g1 = store
            .add_project_path("Acme 平台", &repo_web.to_string_lossy())
            .expect("bind repo_web");
        assert_eq!(g1.project, "Acme 平台");
        assert_eq!(g1.paths.len(), 1);
        assert!(g1.paths[0].is_git);
        assert!(g1.paths[0].exists);

        let g2 = store
            .add_project_path("Acme 平台", &repo_api.to_string_lossy())
            .expect("bind repo_api");
        assert_eq!(g2.paths.len(), 2);

        // Even with 0 notes, list_projects must include mapped project
        let projects = store.list_projects().expect("list projects");
        assert!(projects.contains(&"Acme 平台".to_string()));

        // Both repos and nested files resolve to the same merged logical project
        let mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[repo_web.join("src").join("index.ts").to_string_lossy().to_string()]
            ),
            "Acme 平台"
        );
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[repo_api.join("cmd").join("main.go").to_string_lossy().to_string()]
            ),
            "Acme 平台"
        );
        // Unmapped repo falls back to its Git repo directory name
        assert_eq!(
            resolve_project_for_paths(&mappings, &[repo_other.to_string_lossy().to_string()]),
            "standalone-cli"
        );

        // discover_git_repos skips node_modules and marks mappedProject
        let discovered = store
            .discover_git_repos(Some(&ws.to_string_lossy()), 3)
            .expect("discover repos");
        let names: Vec<&str> = discovered.iter().map(|r| r.repo_name.as_str()).collect();
        assert_eq!(names, vec!["acme-api", "acme-web", "standalone-cli"]);
        assert_eq!(
            discovered
                .iter()
                .find(|r| r.repo_name == "acme-web")
                .unwrap()
                .mapped_project
                .as_deref(),
            Some("Acme 平台")
        );
        assert_eq!(
            discovered
                .iter()
                .find(|r| r.repo_name == "standalone-cli")
                .unwrap()
                .mapped_project,
            None
        );

        // Remove one binding and verify it falls back to git repo name
        let web_id = g2
            .paths
            .iter()
            .find(|p| p.dir_path.ends_with("acme-web"))
            .unwrap()
            .id;
        store.remove_project_path(web_id).expect("remove web path");
        let after_mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(&after_mappings, &[repo_web.to_string_lossy().to_string()]),
            "acme-web"
        );
        assert_eq!(
            resolve_project_for_paths(&after_mappings, &[repo_api.to_string_lossy().to_string()]),
            "Acme 平台"
        );
    }

    #[test]
    fn test_non_git_mapping_and_longest_prefix_boundary_resolution() {
        let tmp = TempDirGuard::new("non-git-lpm");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let docs_root = tmp.path.join("docs");
        let docs_sub = docs_root.join("ops-handbook");
        let docs_sibling = tmp.path.join("docs2");
        fs::create_dir_all(&docs_sub).unwrap();
        fs::create_dir_all(&docs_sibling).unwrap();
        fs::write(docs_sub.join("deploy.md"), "# deploy").unwrap();
        fs::write(docs_root.join("overview.md"), "# overview").unwrap();
        fs::write(docs_sibling.join("other.md"), "# other").unwrap();

        let grp_root = store
            .add_project_path("文档总库", &docs_root.to_string_lossy())
            .expect("bind docs_root");
        assert!(!grp_root.paths[0].is_git);

        store
            .add_project_path("运维手册", &docs_sub.to_string_lossy())
            .expect("bind docs_sub");

        let mappings = store.list_project_mapping_records().unwrap();

        // Longest-prefix match: nested path picks the more specific child mapping
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[docs_sub.join("deploy.md").to_string_lossy().to_string()]
            ),
            "运维手册"
        );
        // Parent path picks parent mapping
        assert_eq!(
            resolve_project_for_paths(
                &mappings,
                &[docs_root.join("overview.md").to_string_lossy().to_string()]
            ),
            "文档总库"
        );
        // Boundary check: `/docs` must NEVER match `/docs2`
        assert_eq!(
            resolve_project_for_paths(&mappings, &[docs_sibling.to_string_lossy().to_string()]),
            "docs2"
        );

        // Windows case-insensitive path matching & slash normalization
        assert!(path_matches_prefix(
            &normalize_path_for_compare(r"e:\foo\bar\baz.txt"),
            &normalize_path_for_compare(r"E:/Foo/Bar/")
        ));
        assert!(!path_matches_prefix(
            &normalize_path_for_compare(r"E:/Foo/Bar2/baz.txt"),
            &normalize_path_for_compare(r"E:/Foo/Bar")
        ));
    }

    #[test]
    fn test_git_auto_discovery_and_worktree_main_repo_resolution() {
        let tmp = TempDirGuard::new("git-worktree");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // Main repo with .git/worktrees/wt-feature-a
        let main_repo = tmp.path.join("core-engine");
        let wt_git_meta = main_repo.join(".git").join("worktrees").join("wt-feature-a");
        fs::create_dir_all(&wt_git_meta).unwrap();
        let nested_src = main_repo.join("crates").join("parser").join("src");
        fs::create_dir_all(&nested_src).unwrap();
        let nested_file = nested_src.join("lib.rs");
        fs::write(&nested_file, "pub fn parse() {}").unwrap();

        // Separate worktree directory with `.git` file pointing to main repo's worktrees dir
        let wt_dir = tmp.path.join("wt-temp-branch-999");
        fs::create_dir_all(wt_dir.join("src")).unwrap();
        let wt_file = wt_dir.join("src").join("app.rs");
        fs::write(&wt_file, "fn main() {}").unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", normalize_dir_path(&wt_git_meta.to_string_lossy())),
        )
        .unwrap();

        // 1. Without explicit mapping: nested file finds main repo, worktree resolves back to main repo!
        assert_eq!(
            resolve_project_for_paths(&[], &[nested_file.to_string_lossy().to_string()]),
            "core-engine"
        );
        assert_eq!(
            resolve_project_for_paths(&[], &[wt_file.to_string_lossy().to_string()]),
            "core-engine"
        );
        assert_eq!(
            resolve_project_for_paths(&[], &[wt_dir.to_string_lossy().to_string()]),
            "core-engine"
        );

        // 2. When main repo is explicitly mapped, worktree also inherits the mapped project name!
        store
            .add_project_path("核心引擎组", &main_repo.to_string_lossy())
            .expect("bind main repo");
        let mappings = store.list_project_mapping_records().unwrap();
        assert_eq!(
            resolve_project_for_paths(&mappings, &[wt_file.to_string_lossy().to_string()]),
            "核心引擎组"
        );

        // 3. Relative gitdir inside worktree `.git` file also works
        let wt_rel = tmp.path.join("wt-relative");
        fs::create_dir_all(&wt_rel).unwrap();
        fs::write(
            wt_rel.join(".git"),
            "gitdir: ../core-engine/.git/worktrees/wt-feature-a\n",
        )
        .unwrap();
        assert_eq!(
            resolve_project_for_paths(&mappings, &[wt_rel.to_string_lossy().to_string()]),
            "核心引擎组"
        );
    }

    #[test]
    fn test_rename_project_syncs_mappings_notes_disk_fts_proposals_clues_and_inbox() {
        let tmp = TempDirGuard::new("rename-project");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let repo_dir = tmp.path.join("alpha-repo");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();

        // Seed mapping, note, team_inbox, proposal, clue under old project name
        store
            .add_project_path("旧项目甲", &repo_dir.to_string_lossy())
            .expect("add mapping");
        let note = store
            .create_note(
                "旧项目甲",
                "连接池排查",
                "# 连接池排查\n\n核对 `max_idle_conns` 与超时阈值。\n",
            )
            .expect("create note");
        let old_disk_path = PathBuf::from(&note.file_path);
        assert!(old_disk_path.exists());

        store
            .promote_to_team(&note.id, Some("同步给团队"))
            .expect("promote");
        let prop = store
            .submit_change(SubmitChangeInput {
                project: "旧项目甲".to_string(),
                kind: "新增".to_string(),
                title: "重命名联动提案".to_string(),
                scene: "测试重命名".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: "- 验证 rename_project 同步更新提案项目名".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit proposal");
        let clue = store
            .drop_clue(DropClueInput {
                project: "旧项目甲".to_string(),
                project_path: None,
                signal_kind: None,
                title: "重命名联动线索".to_string(),
                summary: "验证线索项目名同步更新".to_string(),
                anchors: vec!["max_idle_conns".to_string()],
                snippet: None,
                ..Default::default()
            })
            .expect("drop clue");

        // Execute rename_project
        store
            .rename_project("旧项目甲", "新项目乙")
            .expect("rename project");

        // 1. Mappings updated
        let groups = store.list_project_mappings().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].project, "新项目乙");
        assert_eq!(groups[0].note_count, 1);
        assert_eq!(groups[0].clue_count, 1);

        // 2. Note moved on disk & FTS rebuilt
        let moved_note = store.read_note(&note.id).expect("read moved note");
        assert_eq!(moved_note.project, "新项目乙");
        assert!(!old_disk_path.exists());
        assert!(Path::new(&moved_note.file_path).exists());
        assert!(moved_note.file_path.contains("新项目乙"));

        let fts_new = store
            .search_notes(Some("max_idle_conns"), Some("personal"), Some("新项目乙"))
            .unwrap();
        assert_eq!(fts_new.len(), 1);
        let fts_old = store
            .search_notes(Some("max_idle_conns"), Some("personal"), Some("旧项目甲"))
            .unwrap();
        assert!(fts_old.is_empty());

        // 3. Proposal, clue, and team_inbox updated
        let proposals = store.list_proposals().unwrap();
        assert_eq!(
            proposals
                .iter()
                .find(|p| p.id == prop.proposal.id)
                .unwrap()
                .project,
            "新项目乙"
        );
        assert_eq!(store.get_clue(&clue.id).unwrap().project, "新项目乙");
        assert_eq!(store.get_team_state().unwrap().inbox[0].project, "新项目乙");
    }

    #[test]
    fn test_legacy_db_column_migration_and_default_trigger_hint_fallback() {
        let tmp = TempDirGuard::new("legacy-migration");
        fs::create_dir_all(tmp.path.join("personal/legacy-proj")).unwrap();
        let legacy_md = tmp.path.join("personal/legacy-proj/old-note.md");
        let legacy_content = "# 老版本排障笔记\n\n- 修改 WebSocket 重连超时参数前必须确认 `heartbeat_interval` 与网关一致\n";
        fs::write(&legacy_md, legacy_content).unwrap();

        // Manually build an old-schema sevo.db WITHOUT trigger_hint/pinned on notes and WITHOUT trigger_hint on proposals
        {
            let conn = Connection::open(tmp.path.join("sevo.db")).expect("open raw legacy db");
            conn.execute_batch(
                "
                CREATE TABLE notes (
                    id TEXT PRIMARY KEY,
                    scope TEXT NOT NULL,
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    content TEXT NOT NULL,
                    file_path TEXT NOT NULL,
                    version INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL,
                    UNIQUE(scope, project, slug)
                );
                CREATE TABLE proposals (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    project TEXT NOT NULL,
                    target_note_id TEXT NOT NULL,
                    source_context TEXT NOT NULL,
                    before_text TEXT NOT NULL,
                    after_text TEXT NOT NULL,
                    compact_after_text TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'pending',
                    reject_reason TEXT,
                    revision_count INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                ",
            )
            .expect("create legacy tables");

            conn.execute(
                "INSERT INTO notes (id, scope, project, slug, title, content, file_path, version, updated_at)
                 VALUES ('personal-legacy-old', 'personal', 'legacy-proj', 'old-note', '老版本排障笔记', ?1, ?2, 1, '2026-01-01 10:00:00')",
                params![legacy_content, legacy_md.to_string_lossy().to_string()],
            )
            .expect("insert legacy note");

            conn.execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, source_context, before_text, after_text, compact_after_text, status, revision_count, created_at)
                 VALUES ('prop-legacy-1', '修正', '老提案', 'legacy-proj', 'personal-legacy-old', '老背景', '旧片段', '新片段', '', 'pending', 0, '2026-01-01 10:00:00')",
                [],
            )
            .expect("insert legacy proposal");
        }

        // Opening via SevoStore must smoothly migrate columns without data loss
        let store = SevoStore::open(tmp.path.clone()).expect("open and migrate legacy db");
        let note = store
            .read_note("personal-legacy-old")
            .expect("read migrated note");
        assert!(!note.pinned);
        assert!(!note.trigger_hint.is_empty());
        assert!(note.trigger_hint.chars().count() <= 60);
        assert!(note.trigger_hint.contains("老版本排障笔记"));

        let proposals = store.list_proposals().expect("list migrated proposals");
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].id, "prop-legacy-1");
        assert_eq!(proposals[0].trigger_hint, "");

        // Verify derive_default_trigger_hint strictly caps length at <= 60 chars even for very long content
        let long_hint = derive_default_trigger_hint(
            "超长标题测试场景验证跨端重连与断网重试策略以及日志字段核对",
            "# 超长标题\n\n- 这是一段非常非常非常非常非常非常非常非常非常非常非常非常非常非常长的首条排查要点说明，用来验证截断不超过六十个字符",
        );
        assert!(!long_hint.is_empty());
        assert!(long_hint.chars().count() <= 60);
    }

    #[test]
    fn test_pin_sorting_trigger_update_and_proposal_trigger_propagation() {
        let tmp = TempDirGuard::new("pin-and-trigger");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let n1 = store
            .create_note(
                "核心后端",
                "第一篇普通笔记",
                "# 第一篇普通笔记\n\n- 涉及 `ws_token` 校验逻辑\n",
            )
            .expect("create n1");
        // Make n2 have a strictly newer updated_at than n1
        let n2 = store
            .create_note(
                "核心后端",
                "第二篇较新笔记",
                "# 第二篇较新笔记\n\n- 涉及 `ws_token` 刷新逻辑\n",
            )
            .expect("create n2");
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-12-01 08:00:00' WHERE id = ?1",
                params![n1.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-12-02 12:00:00' WHERE id = ?1",
                params![n2.id],
            )
            .unwrap();

        // Before pinning: n2 (newer) comes before n1
        let before = store
            .search_notes(None, None, Some("核心后端"))
            .expect("list before pin");
        assert_eq!(before[0].id, n2.id);
        assert_eq!(before[1].id, n1.id);

        // Pin n1 -> n1 must jump ahead of newer n2 in both list and FTS search!
        let pinned_n1 = store.toggle_note_pin(&n1.id, true).expect("pin n1");
        assert!(pinned_n1.pinned);

        let after_list = store
            .search_notes(None, None, Some("核心后端"))
            .expect("list after pin");
        assert_eq!(after_list[0].id, n1.id);
        assert!(after_list[0].pinned);
        assert_eq!(after_list[1].id, n2.id);

        let after_fts = store
            .search_notes(Some("ws_token"), None, Some("核心后端"))
            .expect("fts after pin");
        assert_eq!(after_fts.len(), 2);
        assert_eq!(after_fts[0].id, n1.id);

        // Update custom trigger_hint and verify persistence + FTS match
        let updated_trigger = store
            .update_note_trigger(&n1.id, "修改鉴权中间件或排查 401 拒绝访问时必读")
            .expect("update trigger");
        assert_eq!(
            updated_trigger.trigger_hint,
            "修改鉴权中间件或排查 401 拒绝访问时必读"
        );
        let trigger_fts = store
            .search_notes(Some("鉴权中间件"), None, Some("核心后端"))
            .expect("fts matches trigger_hint");
        assert!(trigger_fts.iter().any(|n| n.id == n1.id));

        // Proposal trigger_hint propagates into target note on approve_proposal (both new & update)
        let sub_new = store
            .submit_change(SubmitChangeInput {
                project: "核心后端".to_string(),
                kind: "新增".to_string(),
                title: "数据库死锁避坑".to_string(),
                scene: "线上事务并发死锁".to_string(),
                note_id: None,
                target_slug: Some("db-deadlock".to_string()),
                before_text: None,
                after_text: "- 批量更新必须先按主键升序排序再加锁".to_string(),
                trigger_hint: Some("编写批量更新 SQL 或排查事务死锁时阅读".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit new proposal with trigger");
        assert_eq!(
            sub_new.proposal.trigger_hint,
            "编写批量更新 SQL 或排查事务死锁时阅读"
        );
        let approved_new = store
            .approve_proposal(&sub_new.proposal.id)
            .expect("approve new");
        assert_eq!(
            approved_new.updated_note.trigger_hint,
            "编写批量更新 SQL 或排查事务死锁时阅读"
        );

        let sub_edit = store
            .submit_change(SubmitChangeInput {
                project: "核心后端".to_string(),
                kind: "修正".to_string(),
                title: "补充死锁超时配置".to_string(),
                scene: "补充锁等待超时说明".to_string(),
                note_id: Some(approved_new.updated_note.id.clone()),
                target_slug: None,
                before_text: Some("- 批量更新必须先按主键升序排序再加锁".to_string()),
                after_text: "- 批量更新必须先按主键升序排序再加锁，并设置 `lock_wait_timeout <= 5s`"
                    .to_string(),
                trigger_hint: Some("修改批量 SQL 或调整锁等待超时阈值时必读".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit edit proposal with new trigger");
        let approved_edit = store
            .approve_proposal(&sub_edit.proposal.id)
            .expect("approve edit");
        assert_eq!(
            approved_edit.updated_note.trigger_hint,
            "修改批量 SQL 或调整锁等待超时阈值时必读"
        );
    }

    #[test]
    fn test_bootstrap_project_resolves_mapped_subpath_git_root_and_overview() {
        let tmp = TempDirGuard::new("bootstrap-project");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let mapped_repo = tmp.path.join("suite-backend");
        let mapped_sub = mapped_repo.join("src").join("handlers");
        let git_only_repo = tmp.path.join("solo-worker");
        let git_only_sub = git_only_repo.join("cmd");
        fs::create_dir_all(mapped_repo.join(".git")).unwrap();
        fs::create_dir_all(&mapped_sub).unwrap();
        fs::create_dir_all(git_only_repo.join(".git")).unwrap();
        fs::create_dir_all(&git_only_sub).unwrap();

        store
            .add_project_path("统一交易平台", &mapped_repo.to_string_lossy())
            .expect("bind mapped_repo");

        let pinned_note = store
            .create_note(
                "统一交易平台",
                "回调幂等键规范",
                "# 回调幂等键规范\n\n- 严禁使用自增 ID 作为外部回调幂等键，必须使用 `biz_order_no + channel`\n",
            )
            .expect("create pinned");
        store
            .update_note_trigger(&pinned_note.id, "开发支付或订单回调接口时查阅")
            .expect("set trigger");
        store
            .toggle_note_pin(&pinned_note.id, true)
            .expect("pin note");
        store
            .create_note(
                "统一交易平台",
                "慢查询排查",
                "# 慢查询排查\n\n- 检查 `idx_created_at` 索引命中情况\n",
            )
            .expect("create normal");

        store
            .create_note(
                "solo-worker",
                "队列消费重试",
                "# 队列消费重试\n\n- 死信队列最大重试 3 次\n",
            )
            .expect("create git-only note");

        // 1. Subdirectory of mapped repo resolves via mapped_path
        let pack_mapped = store
            .bootstrap_project(None, Some(&mapped_sub.to_string_lossy()))
            .expect("bootstrap mapped");
        assert_eq!(pack_mapped.resolved_project, "统一交易平台");
        assert_eq!(pack_mapped.matched_by, "mapped_path");
        assert_eq!(pack_mapped.pinned_rules.len(), 1);
        assert_eq!(pack_mapped.pinned_rules[0].note_id, pinned_note.id);
        assert!(pack_mapped.pinned_rules[0].digest.contains("biz_order_no"));
        assert!(pack_mapped.pinned_rules[0].digest.chars().count() <= 280);
        assert_eq!(pack_mapped.note_map.len(), 2);
        assert!(pack_mapped.note_map[0].pinned);
        assert!(pack_mapped.all_projects.contains(&"统一交易平台".to_string()));
        assert!(pack_mapped.all_projects.contains(&"solo-worker".to_string()));

        // 2. Unmapped git repo subdirectory resolves via git_root
        let pack_git = store
            .bootstrap_project(None, Some(&git_only_sub.to_string_lossy()))
            .expect("bootstrap git");
        assert_eq!(pack_git.resolved_project, "solo-worker");
        assert_eq!(pack_git.matched_by, "git_root");
        assert_eq!(pack_git.pinned_rules.len(), 0);
        assert_eq!(pack_git.note_map.len(), 1);
        assert_eq!(pack_git.note_map[0].title, "队列消费重试");

        // 3. Empty args return overview with allProjects list
        let pack_overview = store
            .bootstrap_project(None, None)
            .expect("bootstrap overview");
        assert_eq!(pack_overview.resolved_project, "");
        assert_eq!(pack_overview.matched_by, "overview");
        assert!(pack_overview.note_map.is_empty());
        assert_eq!(pack_overview.all_projects.len(), 2);
    }

    #[test]
    fn test_skill_sync_generates_cleans_managed_dirs_and_never_touches_third_party_skills() {
        let tmp = TempDirGuard::new("skill-sync");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        let skills_dir = store.resolve_skills_dir();
        assert_eq!(skills_dir, data_dir.join("generated_skills"));

        // Seed unmanaged third-party skill directories (including one starting with `sevo-` WITHOUT marker!)
        let third_party_commit = skills_dir.join("commit");
        let third_party_triage = skills_dir.join("ticket-triage");
        let unmanaged_sevo_prefix = skills_dir.join("sevo-custom-manual");
        fs::create_dir_all(&third_party_commit).unwrap();
        fs::create_dir_all(&third_party_triage).unwrap();
        fs::create_dir_all(&unmanaged_sevo_prefix).unwrap();
        fs::write(third_party_commit.join("SKILL.md"), "# Third-party commit").unwrap();
        fs::write(third_party_triage.join("SKILL.md"), "# Third-party triage").unwrap();
        fs::write(
            unmanaged_sevo_prefix.join("SKILL.md"),
            "# User manual sevo-custom skill",
        )
        .unwrap();

        // Bind a repo and create notes -> auto-sync generates SKILL.md + .sevo-managed.json
        let repo_a = tmp.path.join("alpha-api");
        fs::create_dir_all(repo_a.join(".git")).unwrap();
        store
            .add_project_path("AlphaProj", &repo_a.to_string_lossy())
            .expect("bind repo");
        let n1 = store
            .create_note(
                "AlphaProj",
                "连接池参数上限",
                "# 连接池参数上限\n\n- 连接池最大连接数不得超过 32\n",
            )
            .expect("create n1");
        store
            .update_note_trigger(&n1.id, "修改数据库连接池参数时查阅")
            .expect("set trigger");
        store.toggle_note_pin(&n1.id, true).expect("pin n1");

        let state = store.get_skill_sync_state().expect("get state");
        assert!(state.enabled);
        assert_eq!(state.synced_count, 1);
        assert_eq!(state.items[0].project, "AlphaProj");
        assert_eq!(state.items[0].skill_name, "sevo-alphaproj");
        assert_eq!(state.items[0].note_count, 1);
        assert_eq!(state.items[0].pinned_count, 1);

        let skill_md_path = PathBuf::from(&state.items[0].skill_file_path);
        assert!(skill_md_path.is_file());
        let skill_md = fs::read_to_string(&skill_md_path).expect("read generated SKILL.md");
        assert!(skill_md.starts_with("---\nname: sevo-alphaproj\n"));
        assert!(skill_md.contains("关联目录：alpha-api"));
        assert!(skill_md.contains("## 一、置顶重点"));
        assert!(skill_md.contains("连接池最大连接数不得超过 32"));
        assert!(skill_md.contains("## 二、按需查阅目录"));
        assert!(skill_md.contains("修改数据库连接池参数时查阅"));
        assert!(skill_md.contains(&n1.id));
        assert!(skill_md.contains("sevo_read"));
        assert!(!skill_md.contains("或直接只读查看本地文件"));
        assert!(!skill_md.contains(&n1.file_path));

        let marker_path = skill_md_path
            .parent()
            .unwrap()
            .join(crate::skill_sync::MANAGED_MARKER_FILE);
        assert!(marker_path.is_file());
        let marker_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&marker_path).unwrap()).unwrap();
        assert_eq!(marker_json["managedBy"], "sevo");
        assert_eq!(marker_json["project"], "AlphaProj");

        // Rename project -> old sevo-alphaproj cleaned up, new sevo-betaproj created
        store
            .rename_project("AlphaProj", "BetaProj")
            .expect("rename project");
        assert!(!skills_dir.join("sevo-alphaproj").exists());
        assert!(skills_dir.join("sevo-betaproj").join("SKILL.md").is_file());

        // Delete the only note -> sevo-betaproj becomes empty and gets cleaned up
        store.delete_note(&n1.id).expect("delete last note");
        assert!(!skills_dir.join("sevo-betaproj").exists());
        assert_eq!(store.get_skill_sync_state().unwrap().synced_count, 0);

        // Verify ALL unmanaged third-party skill directories are 100% untouched!
        assert_eq!(
            fs::read_to_string(third_party_commit.join("SKILL.md")).unwrap(),
            "# Third-party commit"
        );
        assert_eq!(
            fs::read_to_string(third_party_triage.join("SKILL.md")).unwrap(),
            "# Third-party triage"
        );
        assert_eq!(
            fs::read_to_string(unmanaged_sevo_prefix.join("SKILL.md")).unwrap(),
            "# User manual sevo-custom skill"
        );

        // Verify toggle_skill_sync(false) disables auto-sync and toggle_skill_sync(true) re-syncs
        let disabled = store.toggle_skill_sync(false).expect("disable sync");
        assert!(!disabled.enabled);
        store
            .create_note("GammaProj", "测试开关", "# 测试开关\n\n- 禁用时不自动生成\n")
            .expect("create while disabled");
        assert!(!skills_dir.join("sevo-gammaproj").exists());

        let reenabled = store.toggle_skill_sync(true).expect("enable sync");
        assert!(reenabled.enabled);
        assert_eq!(reenabled.synced_count, 1);
        assert!(skills_dir.join("sevo-gammaproj").join("SKILL.md").is_file());
    }

    #[test]
    fn test_team_inbox_single_item_publish_and_existing_diff_hydration() {
        let tmp = TempDirGuard::new("team-review-single");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .upsert_project_space("Alpha", "review", "maintainer")
            .expect("create review space");

        let n1 = store
            .create_note("Alpha", "部署规范", "# 部署规范\n\n- 使用 Node 24\n")
            .expect("create n1");
        let n2 = store
            .create_note("Alpha", "排障手册", "# 排障手册\n\n- 先看日志\n")
            .expect("create n2");

        let i1 = store
            .promote_to_team(&n1.id, Some("新增部署规范"))
            .expect("promote n1");
        let i2 = store
            .promote_to_team(&n2.id, Some("新增排障手册"))
            .expect("promote n2");

        let state_before = store.get_team_state().expect("get state before");
        assert_eq!(state_before.inbox.len(), 2);
        assert!(state_before.inbox.iter().all(|x| x.existing_content.is_none()));

        // Publish ONLY i1 -> i2 must remain queued
        let res1 = store
            .publish_team_inbox_item(&i1.id)
            .expect("publish single item");
        assert_eq!(res1.released_count, 1);
        assert_eq!(res1.team_state.inbox.len(), 1);
        assert_eq!(res1.team_state.inbox[0].id, i2.id);

        // Update n1 and promote again -> get_team_state should hydrate existing_content & version
        store
            .save_note(
                &n1.id,
                "部署规范",
                "# 部署规范\n\n- 使用 Node 24\n- 禁用全局安装\n",
                Some("补充禁用全局安装"),
            )
            .expect("save updated n1");
        let i1_v2 = store
            .promote_to_team(&n1.id, Some("更新部署规范"))
            .expect("promote updated n1");

        let state_after = store.get_team_state().expect("get state after");
        let hydrated = state_after
            .inbox
            .iter()
            .find(|x| x.id == i1_v2.id)
            .expect("find v2 inbox item");
        assert_eq!(hydrated.existing_title.as_deref(), Some("部署规范"));
        assert!(hydrated
            .existing_content
            .as_deref()
            .unwrap_or("")
            .contains("使用 Node 24"));
        assert!(hydrated.existing_version.unwrap_or(0) >= 1);
    }

    #[test]
    fn test_rsi_v2_sanitize_global_injection_and_post_hit_recurrence() {
        let tmp = TempDirGuard::new("rsi-v2-closed-loop");
        let repo_dir = tmp.path.join("my-rust-app");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir repo");
        fs::write(repo_dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").expect("write Cargo.toml");
        fs::write(repo_dir.join("src/config.rs"), "pub const FOO: u32 = 1;\n").expect("write config.rs");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("my-rust-app", &repo_dir.to_string_lossy())
            .expect("bind repo");

        // 1. Create a Rust-specific global note, a Python-specific global note, and a universal workflow note
        let g_rust = store
            .create_note("通用", "Rust 锁粒度规范", "# Rust 锁粒度\n\n- 避免在 Mutex 锁内 await\n")
            .expect("create rust global");
        store
            .update_note_trigger(&g_rust.id, "编写 Rust 异步代码时查阅")
            .expect("trigger rust");
        store.toggle_note_pin(&g_rust.id, true).expect("pin rust global");

        let g_py = store
            .create_note("通用", "Python 虚拟环境规范", "# Python venv\n\n- 使用 uv 管理环境\n")
            .expect("create py global");
        store
            .update_note_trigger(&g_py.id, "配置 Python 项目依赖时查阅")
            .expect("trigger py");

        let g_any = store
            .create_note("通用", "Context7 最新文档查询规则", "# Context7\n\n- 先查最新文档再写配置\n")
            .expect("create any global");
        store
            .update_note_trigger(&g_any.id, "查询第三方库文档或迁移版本时查阅")
            .expect("trigger any");

        // Create a project note with a clean anchor and an exclusive symbol anchor
        let p_note = store
            .create_note(
                "my-rust-app",
                "配置加载规范",
                "# 配置加载规范\n\n- 核心配置在 `src/config.rs`，重载间隔使用 `CONFIG_RELOAD_INTERVAL`\n",
            )
            .expect("create proj note");

        // 2. Verify bootstrap_project injects Rust + universal global notes, and skips Python-only note!
        let pack = store
            .bootstrap_project(Some("my-rust-app"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap");
        assert!(pack.detected_tech_tags.contains(&"rust".to_string()));
        assert_eq!(pack.global_injected_count, 2);
        assert!(pack.pinned_rules.iter().any(|r| r.note_id == g_rust.id && r.from_global));
        assert!(pack.note_map.iter().any(|n| n.note_id == g_any.id && n.from_global));
        assert!(!pack.note_map.iter().any(|n| n.note_id == g_py.id));

        // 3. Insert dirty pending clues (dirty markdown link + deleted worktree + UUID project name)
        let _ = store.conn.execute(
            "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
             VALUES (?1, 'tspace', 'th-1', ?2, 'fix-bad-wt', '用户纠正', '配置还是写死了', '之前修改过 src/config.rs', ?3, '', 'pending', NULL, '2099-01-01 00:00:00')",
            params![
                "clue-dirty-1",
                "/tmp/my-rust-app.worktrees/fix-bad-wt",
                r#"["config.rs](file:///tmp/my-rust-app.worktrees/fix-bad-wt/src/config.rs#L1-L5)","CONFIG_RELOAD_INTERVAL","src/","Game\\?\\.shard|typeof"]"#,
            ],
        );
        let _ = store.conn.execute(
            "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
             VALUES (?1, 'tspace', 'th-2', '/tmp/acd0a035-117c-435e-9978-2c4d93d23b86', 'acd0a035-117c-435e-9978-2c4d93d23b86', '排障排错', '临时目录测试', '测试 UUID', '[\"source:tspace\"]', '', 'pending', NULL, '2026-12-03 10:00:00')",
            params!["clue-uuid-2"],
        );

        // Before hit: refresh_rsi_diagnostics silently sanitizes dirty clues (dirty_clue_count == 0)
        // and detects recurrence via symbol anchor as recall_miss
        let r1 = store.refresh_rsi_diagnostics().expect("rsi report 1");
        assert_eq!(r1.dirty_clue_count, 0);
        let rec1 = r1
            .recurring_pitfalls
            .iter()
            .find(|x| x.clue_id == "clue-dirty-1" && x.note_id == p_note.id)
            .expect("must detect recurrence via symbol anchor even with dirty markdown anchor & worktree");
        assert_eq!(rec1.recurrence_kind, "recall_miss");

        // Expose p_note in session "th-1" (without read/pin) -> must detect exposed_unread!
        store
            .record_session_note_exposures("th-1", "", &[p_note.id.clone()])
            .expect("record session expose");
        let r_exposed = store.refresh_rsi_diagnostics().expect("rsi report exposed");
        let rec_exposed = r_exposed
            .recurring_pitfalls
            .iter()
            .find(|x| x.clue_id == "clue-dirty-1" && x.note_id == p_note.id)
            .expect("must detect exposed_unread when note appeared in catalog without read");
        assert_eq!(rec_exposed.recurrence_kind, "exposed_unread");

        // Record a read on p_note in session "th-1" -> must flip to post_hit_recurrence!
        store
            .record_session_note_read("th-1", "", &p_note.id)
            .expect("record session read");
        let r2 = store.refresh_rsi_diagnostics().expect("rsi report 2");
        assert_eq!(r2.dirty_clue_count, 0);
        let rec2 = r2
            .recurring_pitfalls
            .iter()
            .find(|x| x.clue_id == "clue-dirty-1" && x.note_id == p_note.id)
            .expect("must detect post-hit recurrence");
        assert_eq!(rec2.recurrence_kind, "post_hit_recurrence");
        assert_eq!(rec2.note_hit_count, 1);

        // Verify silent sanitization already normalized clues in SQLite
        let clues_after = store.list_clues(Some("pending")).expect("list clues after");
        let c1 = clues_after.iter().find(|c| c.id == "clue-dirty-1").unwrap();
        assert_eq!(c1.project, "my-rust-app");
        assert_eq!(
            c1.anchors,
            vec![
                "src/config.rs".to_string(),
                "CONFIG_RELOAD_INTERVAL".to_string()
            ]
        );
        let c2 = clues_after.iter().find(|c| c.id == "clue-uuid-2").unwrap();
        assert_eq!(c2.project, "通用");
        assert!(c2.anchors.is_empty());

        // Subsequent sanitize_existing_clues should report 0 changes
        let san = store.sanitize_existing_clues().expect("sanitize");
        assert_eq!(san.cleaned_anchors_count, 0);
        assert_eq!(san.reclassified_projects_count, 0);
    }

    #[test]
    fn test_rsi_stale_anchor_dismiss_and_note_update_restore() {
        let tmp = TempDirGuard::new("rsi-stale-anchor-dismiss");
        let repo_dir = tmp.path.join("demo-bot");
        fs::create_dir_all(repo_dir.join("src/utils/pathing")).expect("mkdir repo");
        fs::write(
            repo_dir.join("src/utils/pathing/cost-matrix.ts"),
            "export const costMatrix = 1;\n",
        )
        .expect("write cost-matrix");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-bot", &repo_dir.to_string_lossy())
            .expect("bind local repo");

        // Record 2 distinct repo identities for demo-bot with only 1 bound local dir -> multi_repo_project = true for sibling sub-repo note
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO project_identities (repo_identity, project, manual, updated_at)
                 VALUES (?1, 'demo-bot', 1, '2026-12-05 10:00:00'), (?2, 'demo-bot', 1, '2026-12-05 10:00:00')",
                params!["github.com/user/demo-bot", "github.com/user/demo-engine"],
            )
            .expect("insert project identities");

        let note_missing = store
            .create_note(
                "demo-bot",
                "寻路工具迁移记录",
                "# 寻路工具迁移记录\n\n- 保留 `src/utils/pathing/cost-matrix.ts`，清理旧 `src/utils/utilities.ts`。\n",
            )
            .expect("create missing note");
        let _note_engine = store
            .create_note(
                "demo-bot",
                "官方引擎 demo-engine tick 调度",
                "# 官方引擎 demo-engine tick 调度\n\n- 参考 `demo-engine` 仓 `controllers/tick.js`。\n",
            )
            .expect("create engine note");
        let _note_remote = store
            .create_note(
                "demo-bot",
                "飞牛 NAS 看板部署",
                "# 飞牛 NAS 看板部署\n\n- 通过 `ssh fnos` 更新 `dashboards-src/build_dashboards.py`。\n",
            )
            .expect("create remote note");

        let report1 = store.get_rsi_health_report().expect("report 1");
        assert_eq!(report1.stale_anchors.len(), 1);
        assert_eq!(report1.stale_anchors[0].note_id, note_missing.id);
        assert_eq!(
            report1.stale_anchors[0].missing_anchors,
            vec!["src/utils/utilities.ts".to_string()]
        );

        // Dismiss stale_anchor for note_missing -> must suppress alert
        store
            .dismiss_rsi_recurrence("stale_anchor", &note_missing.id)
            .expect("dismiss stale_anchor");
        let report2 = store.get_rsi_health_report().expect("report 2");
        assert!(
            report2.stale_anchors.is_empty(),
            "dismissed stale_anchor must not reappear: {:?}",
            report2.stale_anchors
        );

        // Updating note content via save_note clears stale_anchor dismissal and restores detection upon refresh
        store
            .save_note(
                &note_missing.id,
                "寻路工具迁移记录",
                "# 寻路工具迁移记录\n\n- 现已改用 `src/utils/new-missing.ts`。\n",
                Some("更新引用路径"),
            )
            .expect("save note");
        let report3 = store.refresh_rsi_diagnostics().expect("report 3");
        assert_eq!(report3.stale_anchors.len(), 1);
        assert_eq!(
            report3.stale_anchors[0].missing_anchors,
            vec!["src/utils/new-missing.ts".to_string()]
        );

        // Dismiss again, then approve a revision proposal -> must also clear dismissal and restore detection upon refresh
        store
            .dismiss_rsi_recurrence("stale_anchor", &note_missing.id)
            .expect("dismiss stale_anchor again");
        assert!(store.get_rsi_health_report().expect("report 4").stale_anchors.is_empty());

        let submit = store
            .submit_change(SubmitChangeInput {
                project: "demo-bot".to_string(),
                kind: "修正".to_string(),
                title: "更新寻路路径".to_string(),
                scene: "测试批准提案恢复检测".to_string(),
                note_id: Some(note_missing.id.clone()),
                target_slug: None,
                before_text: Some("src/utils/new-missing.ts".to_string()),
                after_text: "src/utils/another-missing.ts".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit proposal");
        store
            .approve_proposal(&submit.proposal.id)
            .expect("approve proposal");
        let report5 = store.refresh_rsi_diagnostics().expect("report 5");
        assert_eq!(report5.stale_anchors.len(), 1);
        assert_eq!(
            report5.stale_anchors[0].missing_anchors,
            vec!["src/utils/another-missing.ts".to_string()]
        );
    }

    #[test]
    fn test_rsi_recurrence_respects_triage_and_dismiss_pair() {
        let tmp = TempDirGuard::new("rsi-triage-dismiss");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let note = store
            .create_note(
                "sevo-app",
                "主入口生命周期规范",
                "# 主入口生命周期规范\n\n- 修改 `src/main.ts` 需保留初始化顺序\n- 若涉及 `ROUTE_GARRISON_WAVE` 须校验波次上限\n",
            )
            .expect("create note");
        store
            .update_note_trigger(&note.id, "调整应用启动或主入口初始化时查阅")
            .expect("update trigger");

        // Create a managed skill so post_use_correction filtering is also verified
        let skill_dir = tmp.path.join("skills").join("pool-guard");
        fs::create_dir_all(&skill_dir).expect("mkdir skill");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: pool-guard\ndescription: \"连接池边界检查\"\n---\n# Pool Guard\n",
        )
        .expect("write skill");

        // 1. Triaged clue with empty related_note_id sharing src/main.ts (and even symbol anchor) must NEVER fall back
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES (?1, 'tspace', 'th-t1', '', 'sevo-app', '踩坑排障', '修改主入口构建脚本', '只是同文件改动', '[\"src/main.ts\",\"ROUTE_GARRISON_WAVE\"]', '', 'pending', NULL, '2026-12-04 10:00:00', 'keep', 3, '无关旧笔记', '', '')",
                params!["clue-triaged-no-rel"],
            )
            .expect("insert clue-triaged-no-rel");

        // 2. Untriaged clue sharing only file path src/main.ts must NOT false-positive either
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES (?1, 'tspace', 'th-t2', '', 'sevo-app', '踩坑排障', '仅共享入口文件', '修改 src/main.ts 样式', '[\"src/main.ts\"]', '', 'pending', NULL, '2026-12-04 10:05:00')",
                params!["clue-untriaged-path"],
            )
            .expect("insert clue-untriaged-path");

        // 3. Triaged clue with explicit related_note_id and related_skill_slug
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES (?1, 'tspace', 'th-t3', '', 'sevo-app', '用户纠正', '启动初始化顺序被破坏', '新逻辑在挂载前读取了配置，导致初始化竞态', '[\"src/main.ts\",\"ROUTE_GARRISON_WAVE\",\"src/boot.ts\"]', '', 'pending', NULL, '2026-12-04 10:10:00', 'keep', 4, '同一启动顺序竞态机制', ?2, 'pool-guard')",
                params!["clue-triaged-hit", note.id],
            )
            .expect("insert clue-triaged-hit");

        let report1 = store.get_rsi_health_report().expect("report 1");
        assert!(
            !report1
                .recurring_pitfalls
                .iter()
                .any(|r| r.clue_id == "clue-triaged-no-rel" || r.clue_id == "clue-untriaged-path"),
            "triaged empty-related and path-only clues must not trigger recurrence: {:?}",
            report1.recurring_pitfalls
        );
        let hit = report1
            .recurring_pitfalls
            .iter()
            .find(|r| r.clue_id == "clue-triaged-hit" && r.note_id == note.id)
            .expect("must include triaged related_note_id recurrence");
        assert_eq!(hit.reason, "快模型识别：同一启动顺序竞态机制");
        assert_eq!(hit.clue_summary, "新逻辑在挂载前读取了配置，导致初始化竞态");
        assert_eq!(hit.clue_signal_kind, "用户纠正");
        assert_eq!(hit.clue_priority, 4);
        assert_eq!(hit.clue_created_at, "2026-12-04 10:10:00");
        assert_eq!(
            hit.clue_anchors,
            vec!["ROUTE_GARRISON_WAVE".to_string(), "src/boot.ts".to_string()]
        );
        assert_eq!(hit.note_trigger_hint, "调整应用启动或主入口初始化时查阅");
        assert!(hit.note_excerpt.contains("ROUTE_GARRISON_WAVE"));

        assert!(
            report1
                .skill_issues
                .iter()
                .any(|s| s.slug == "pool-guard"
                    && s.issue_kind == "post_use_correction"
                    && s.related_clue_id == "clue-triaged-hit"),
            "skill post_use_correction should appear before dismiss"
        );

        // Dismiss note recurrence pair & skill recurrence pair
        store
            .dismiss_rsi_recurrence("clue-triaged-hit", &note.id)
            .expect("dismiss note recurrence");
        store
            .dismiss_rsi_recurrence("clue-triaged-hit", "pool-guard")
            .expect("dismiss skill recurrence");

        let clue_after = store.get_clue("clue-triaged-hit").expect("get clue after");
        assert_eq!(clue_after.related_note_id, "");
        assert_eq!(clue_after.related_skill_slug, "");

        let report2 = store.get_rsi_health_report().expect("report 2");
        assert!(
            !report2
                .recurring_pitfalls
                .iter()
                .any(|r| r.clue_id == "clue-triaged-hit" && r.note_id == note.id),
            "dismissed note recurrence must not reappear"
        );
        assert!(
            !report2
                .skill_issues
                .iter()
                .any(|s| s.slug == "pool-guard"
                    && s.issue_kind == "post_use_correction"
                    && s.related_clue_id == "clue-triaged-hit"),
            "dismissed skill post_use_correction must not reappear"
        );
    }

    #[test]
    fn test_normalize_git_remote_url_and_worktree_config() {
        assert_eq!(
            normalize_git_remote_url("git@github.com:zkl2333/sevo.git"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("https://github.com/ZKL2333/Sevo.git/"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("https://x-access-token:ghp_secret@github.com/zkl2333/sevo"),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("ssh://git@gitlab.corp.com:2222/team/sub/KnowHub.git"),
            Some("gitlab.corp.com/team/sub/knowhub".to_string())
        );
        assert_eq!(
            normalize_git_remote_url("git://github.com/org/repo.git"),
            Some("github.com/org/repo".to_string())
        );
        // Pure local paths must be rejected
        assert_eq!(normalize_git_remote_url("/Users/zkl2333/workspace/sevo"), None);
        assert_eq!(normalize_git_remote_url("E:\\workspace\\work\\knowhub"), None);
        assert_eq!(normalize_git_remote_url("file:///Users/zkl2333/workspace/sevo"), None);

        // Regular .git/config prefers origin over upstream, and worktree resolves main repo config
        let tmp = std::env::temp_dir().join(format!(
            "sevo-git-remote-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let main_repo = tmp.join("sevo");
        let wt_repo = tmp.join("sevo.worktrees").join("feat-x");
        fs::create_dir_all(main_repo.join(".git/worktrees/feat-x")).unwrap();
        fs::create_dir_all(&wt_repo).unwrap();
        fs::write(
            main_repo.join(".git/config"),
            "[remote \"upstream\"]\n\turl = https://github.com/other/sevo.git\n[remote \"origin\"]\n\turl = git@github.com:zkl2333/sevo.git\n",
        )
        .unwrap();
        fs::write(
            wt_repo.join(".git"),
            format!(
                "gitdir: {}\n",
                normalize_dir_path(&main_repo.join(".git/worktrees/feat-x").to_string_lossy())
            ),
        )
        .unwrap();

        assert_eq!(
            read_git_remote_identity(&main_repo),
            Some("github.com/zkl2333/sevo".to_string())
        );
        assert_eq!(
            read_git_remote_identity(&wt_repo),
            Some("github.com/zkl2333/sevo".to_string())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_cross_machine_git_remote_identity_sync_and_resolution() {
        let base = std::env::temp_dir().join(format!(
            "sevo-cross-machine-id-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mac_data = base.join("mac-data");
        let win_data = base.join("win-data");
        let mac_sevo = base.join("mac-ws/sevo");
        let mac_danmaku = base.join("mac-ws/danmaku-web");
        let win_knowhub = base.join("win-ws/knowhub");
        let win_danmaku = base.join("win-ws/dmbushou-fe");

        for (dir, remote) in [
            (&mac_sevo, "git@github.com:zkl2333/sevo.git"),
            (&mac_danmaku, "https://gitlab.example.com/live/danmaku-web.git"),
            (&win_knowhub, "https://github.com/ZKL2333/Sevo.git"),
            (&win_danmaku, "git@gitlab.example.com:live/danmaku-web.git"),
        ] {
            fs::create_dir_all(dir.join(".git")).unwrap();
            fs::write(
                dir.join(".git/config"),
                format!("[remote \"origin\"]\n\turl = {remote}\n"),
            )
            .unwrap();
        }

        let mac_store = SevoStore::open(mac_data).expect("open mac store");
        let win_store = SevoStore::open(win_data).expect("open win store");

        // Mac binds both repos (one matching folder name `sevo`, one custom Chinese name `弹幕捕手`)
        mac_store
            .add_project_path("sevo", &mac_sevo.to_string_lossy())
            .expect("bind mac sevo");
        mac_store
            .add_project_path("弹幕捕手", &mac_danmaku.to_string_lossy())
            .expect("bind mac danmaku");
        mac_store
            .create_note("sevo", "Sevo 跨端规范", "# Sevo 跨端规范\n\n统一使用 E2EE 文案。")
            .expect("create mac note");

        // Suppose Windows previously auto-inferred `knowhub` (manual = false) and collected a pending clue under `knowhub`
        win_store
            .insert_collected_clue(
                "codex",
                Some("th-win-1"),
                Some(&win_knowhub.to_string_lossy()),
                "knowhub",
                "踩坑排障",
                "Windows 端构建排查",
                "之前在 knowhub 目录下采集的线索",
                &["src/App.tsx".to_string()],
                "",
                None,
            )
            .expect("insert win clue");
        let win_ids_before = win_store.list_project_identities().unwrap();
        assert_eq!(win_ids_before.len(), 1);
        assert_eq!(win_ids_before[0].project, "knowhub");
        assert!(!win_ids_before[0].manual);

        // Personal sync from Mac -> Windows: local paths must NOT leak, but Git remote identities MUST sync & override auto `knowhub`!
        let snapshot = mac_store.export_personal_sync_snapshot().expect("export mac snapshot");
        assert_eq!(snapshot.project_identities.len(), 2);
        win_store
            .apply_personal_sync_snapshot("MacBook Pro", &snapshot)
            .expect("apply snapshot on win");
        assert!(
            win_store.list_project_mapping_records().unwrap().is_empty(),
            "local project_mappings must never sync across machines"
        );

        // 1. Bootstrap on Windows using `win-ws/knowhub` -> resolves to `sevo` via `git_remote`!
        let pack = win_store
            .bootstrap_project(None, Some(&win_knowhub.to_string_lossy()))
            .expect("win bootstrap");
        assert_eq!(pack.resolved_project, "sevo");
        assert_eq!(pack.matched_by, "git_remote");
        assert!(pack.note_map.iter().any(|n| n.title == "Sevo 跨端规范"));

        // 2. MCP context & collector classification on Windows resolve renamed folders to canonical projects!
        assert_eq!(
            win_store.resolve_project_with_optional_path(
                None,
                Some(&win_knowhub.to_string_lossy()),
                &[]
            ),
            "sevo"
        );
        let win_identities = win_store.list_project_identities().unwrap();
        assert_eq!(
            collector::classify_project_with_context(
                &[],
                &win_identities,
                &[],
                Some(&win_danmaku.to_string_lossy())
            ),
            "弹幕捕手"
        );

        // 3. discover_git_repos on Windows marks `knowhub` & `dmbushou-fe` as auto-matched via remote identity!
        let discovered = win_store
            .discover_git_repos(Some(&base.join("win-ws").to_string_lossy()), 2)
            .expect("discover win repos");
        let disc_knowhub = discovered.iter().find(|r| r.repo_name == "knowhub").unwrap();
        assert_eq!(disc_knowhub.mapped_project.as_deref(), Some("sevo"));
        assert!(disc_knowhub.matched_by_remote);
        assert_eq!(
            disc_knowhub.remote_identity.as_deref(),
            Some("github.com/zkl2333/sevo")
        );

        // 4. sanitize_existing_clues rescues earlier `knowhub` pending clue into `sevo`!
        let san = win_store.sanitize_existing_clues().expect("sanitize win clues");
        assert_eq!(san.reclassified_projects_count, 1);
        let win_clues = win_store.list_clues(Some("pending")).unwrap();
        assert_eq!(win_clues[0].project, "sevo");

        // 5. Project-sharing scoping: exporting/applying identities for ["sevo"] must NEVER leak "弹幕捕手"!
        let scoped_export = mac_store
            .list_project_identities_for_projects(&["sevo".to_string()])
            .unwrap();
        assert_eq!(scoped_export.len(), 1);
        assert_eq!(scoped_export[0].project, "sevo");

        let peer_store = SevoStore::open(base.join("peer-data")).expect("open peer store");
        let applied = peer_store
            .apply_synced_project_identities(&snapshot.project_identities, Some(&["sevo".to_string()]))
            .unwrap();
        assert_eq!(applied, 1);
        let peer_ids = peer_store.list_project_identities().unwrap();
        assert_eq!(peer_ids.len(), 1);
        assert_eq!(peer_ids[0].project, "sevo");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_clue_triage_priority_restore_and_dual_model_automation_settings() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-triage-store-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let store = SevoStore::open(dir.clone()).expect("open test store");

        let c1 = store
            .insert_collected_clue(
                "codex",
                Some("th-1"),
                None,
                "sevo",
                "踩坑排障",
                "正在运行单元测试",
                "中间过程态播报",
                &[],
                "",
                None,
            )
            .unwrap()
            .unwrap();
        let c2 = store
            .insert_collected_clue(
                "tspace",
                Some("th-2"),
                None,
                "sevo",
                "用户纠正",
                "统一使用加密直连文案",
                "面向用户界面禁止出现 P2P",
                &[],
                "",
                None,
            )
            .unwrap()
            .unwrap();
        let c3 = store
            .insert_collected_clue(
                "codex",
                Some("th-3"),
                None,
                "sevo",
                "踩坑排障",
                "SQLite WAL 锁超时排查",
                "需要设置 busy_timeout",
                &[],
                "",
                None,
            )
            .unwrap()
            .unwrap();

        assert!(store.apply_clue_triage(&c1.id, false, 0, "过程态播报").unwrap());
        assert!(store.apply_clue_triage(&c2.id, true, 5, "持久文案规范").unwrap());
        assert!(store.apply_clue_triage(&c3.id, true, 3, "数据库锁经验").unwrap());

        let pending = store.list_clues(Some("pending")).unwrap();
        assert_eq!(pending.len(), 2);
        // Priority 5 must sort ahead of priority 3
        assert_eq!(pending[0].id, c2.id);
        assert_eq!(pending[0].triage_status, "keep");
        assert_eq!(pending[0].triage_priority, 5);
        assert_eq!(pending[0].triage_reason, "持久文案规范");
        assert_eq!(pending[1].id, c3.id);

        // Dismissed clue can be restored in one click
        let restored = store.restore_clue(&c1.id).expect("restore dismissed clue");
        assert_eq!(restored.status, "pending");
        assert_eq!(restored.triage_status, "keep");
        assert_eq!(store.list_clues(Some("pending")).unwrap().len(), 3);

        // Dual-model automation settings roundtrip & clamping
        let mut settings = store.get_automation_settings().unwrap();
        settings.mode = "full_pipeline".to_string();
        settings.quality_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "codex".to_string(),
            model: "gpt-5.4".to_string(),
            reasoning_effort: "medium".to_string(),
        }];
        settings.fast_slots = vec![crate::models::ModelSlotTarget {
            engine_id: "antigravity".to_string(),
            model: "gemini-2.5-flash".to_string(),
            reasoning_effort: "low".to_string(),
        }];
        settings.max_triage_batches_per_run = 6;
        settings.min_clues_to_curate = 4;
        settings.max_curate_batches_per_run = 3;
        settings.max_pending_proposals = 12;
        store.save_automation_settings(&settings).unwrap();

        let reloaded = store.get_automation_settings().unwrap();
        assert_eq!(reloaded.mode, "full_pipeline");
        assert_eq!(reloaded.quality_slots.len(), 1);
        assert_eq!(reloaded.quality_slots[0].engine_id, "codex");
        assert_eq!(reloaded.quality_slots[0].model, "gpt-5.4");
        assert_eq!(reloaded.quality_slots[0].reasoning_effort, "medium");
        assert_eq!(reloaded.fast_slots.len(), 1);
        assert_eq!(reloaded.fast_slots[0].engine_id, "antigravity");
        assert_eq!(reloaded.fast_slots[0].model, "gemini-2.5-flash");
        assert_eq!(reloaded.fast_slots[0].reasoning_effort, "low");
        assert_eq!(reloaded.max_triage_batches_per_run, 6);
        assert_eq!(reloaded.min_clues_to_curate, 4);
        assert_eq!(reloaded.max_curate_batches_per_run, 3);
        assert_eq!(reloaded.max_pending_proposals, 12);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_natural_language_recall_memories_ranking_and_noise_floor() {
        let tmp = TempDirGuard::new("recall-engine");
        let store = SevoStore::open(tmp.path.join("sevo-data")).unwrap();

        let n_pay = store
            .create_note(
                "支付中心",
                "回调幂等锁红线",
                "# 回调幂等锁红线\n\n处理支付回调必须先按 trade_no 加分布式锁，严禁覆盖 PAID 终态。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_pay.id, true).unwrap();
        store
            .create_note(
                "前端工具",
                "样式构建说明",
                "# 样式构建说明\n\n使用 Tailwind CSS v4 构建组件样式。\n",
            )
            .unwrap();

        // 1. Natural language conversational query with filler words still hits high-signal note
        let res = store
            .recall_memories(
                "帮我看一下支付中心回调里 trade_no 幂等锁为什么报错了",
                Some("支付中心"),
                None,
                None,
                5,
                true,
            )
            .unwrap();
        assert!(!res.items.is_empty());
        assert_eq!(res.items[0].id, n_pay.id);
        assert!(res.items[0].score >= 0.5);

        // Hit counter incremented
        let after_read = store.read_note(&n_pay.id).unwrap();
        assert_eq!(after_read.hit_count, 1);

        // 2. Unrelated short chatter returns empty (noise floor)
        let res_noise = store
            .recall_memories("好的谢谢继续", None, None, None, 5, false)
            .unwrap();
        assert!(res_noise.items.is_empty());

        // 4. Consecutive identical background error logs fold into a single entry with repeat count
        let mk_err_log = |id: &str, trigger: &str, finished_at: &str| AutomationRunLog {
            id: id.to_string(),
            started_at: "2026-12-04 20:00:00".to_string(),
            finished_at: finished_at.to_string(),
            trigger: trigger.to_string(),
            ok: false,
            summary: "快模型初筛失败：连接超时".to_string(),
            scanned_added: 0,
            triaged_kept: 0,
            triaged_dismissed: 0,
            proposals_created: 0,
            auto_applied_count: 0,
            gate_held_count: 0,
            fast_engine_used: String::new(),
            quality_engine_used: String::new(),
            error: "快模型初筛失败：连接超时".to_string(),
            steps: Vec::new(),
        };
        store.append_automation_run_log(mk_err_log("r1", "auto", "2026-12-04 20:00:05")).unwrap();
        store.append_automation_run_log(mk_err_log("r2", "auto", "2026-12-04 20:15:05")).unwrap();
        let folded = store
            .append_automation_run_log(mk_err_log("r3", "auto", "2026-12-04 20:30:05"))
            .unwrap();
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].finished_at, "2026-12-04 20:30:05");
        assert!(folded[0].error.contains("连续 3 次"));

        // Manual run always appends a distinct entry
        let after_manual = store
            .append_automation_run_log(mk_err_log("r4", "manual", "2026-12-04 20:31:00"))
            .unwrap();
        assert_eq!(after_manual.len(), 2);
    }

    #[test]
    fn test_trigger_hint_protection_anchor_warnings_and_sandbox_home_backtrack() {
        let tmp = TempDirGuard::new("v050-store");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. trigger_hint protection when appending (before_text empty) vs rewriting (before_text non-empty)
        let note = store
            .create_note(
                "ModelDial",
                "模型调用与计费规范",
                "# 模型调用与计费规范\n\n- 请求头必须携带 X-Dial-Key\n",
            )
            .unwrap();
        store
            .update_note_trigger(&note.id, "开发或排查 ModelDial 模型调用与计费问题时查阅")
            .unwrap();

        let append_prop = store
            .submit_change(SubmitChangeInput {
                project: "ModelDial".to_string(),
                kind: "修正".to_string(),
                title: "补充单行日志字段".to_string(),
                scene: "局部追加".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "- 计费回调记录 trace_id".to_string(),
                trigger_hint: Some("排查计费回调 trace_id 时".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap();
        let approved_append = store.approve_proposal(&append_prop.proposal.id).unwrap();
        assert_eq!(
            approved_append.updated_note.trigger_hint,
            "开发或排查 ModelDial 模型调用与计费问题时查阅",
            "local append must NOT narrow existing custom trigger_hint"
        );

        let rewrite_prop = store
            .submit_change(SubmitChangeInput {
                project: "ModelDial".to_string(),
                kind: "修正".to_string(),
                title: "重构模型调用与计费规范".to_string(),
                scene: "整段重构".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 请求头必须携带 X-Dial-Key".to_string()),
                after_text: "- 请求头携带 X-Dial-Key 并校验配额".to_string(),
                trigger_hint: Some("开发 ModelDial 模型调用、配额与计费回调时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap();
        let approved_rewrite = store.approve_proposal(&rewrite_prop.proposal.id).unwrap();
        assert_eq!(
            approved_rewrite.updated_note.trigger_hint,
            "开发 ModelDial 模型调用、配额与计费回调时查阅"
        );

        // 2. evaluate_self_check warns on missing source path anchor without failing all_passed
        let repo_dir = tmp.path.join("zhengdian-repo");
        fs::create_dir_all(repo_dir.join("ios/Sources")).unwrap();
        fs::write(repo_dir.join("ios/Sources/Foo.swift"), "struct Foo {}").unwrap();
        store
            .add_project_path("zhengdian", &repo_dir.to_string_lossy())
            .unwrap();

        let bad_anchor_sub = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "新增".to_string(),
                title: "iOS 视图生命周期规范".to_string(),
                scene: "验证锚点前缀提示".to_string(),
                note_id: None,
                target_slug: Some("ios-lifecycle".to_string()),
                before_text: None,
                after_text: "- 页面状态重置位于 `Sources/Foo.swift`，请勿直接修改".to_string(),
                trigger_hint: Some("修改 zhengdian iOS 视图状态时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap();
        assert!(bad_anchor_sub.self_check.all_passed);
        assert!(
            !bad_anchor_sub.self_check.warnings.is_empty()
                && bad_anchor_sub.self_check.warnings[0].contains("Sources/Foo.swift"),
            "expected warning for missing anchor prefix, got: {:?}",
            bad_anchor_sub.self_check.warnings
        );

        // Correct prefixed path produces zero warnings
        let good_anchor_sub = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "新增".to_string(),
                title: "iOS 视图规范完整路径".to_string(),
                scene: "验证完整路径无告警".to_string(),
                note_id: None,
                target_slug: Some("ios-lifecycle-ok".to_string()),
                before_text: None,
                after_text: "- 页面状态重置位于 `ios/Sources/Foo.swift`，请勿直接修改".to_string(),
                trigger_hint: Some("修改 zhengdian iOS 视图状态时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap();
        assert!(good_anchor_sub.self_check.warnings.is_empty());

        // 3. Isolated sandbox HOME backtracks to real user ~/.sevo when sandbox db is absent
        let agy_sandbox_home =
            Path::new("/Users/alice/.canvas-dev/data/agent-accounts/antigravity/acct_1/home");
        assert_eq!(
            extract_real_user_home_candidate(agy_sandbox_home),
            Some(PathBuf::from("/Users/alice"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new("/home/bob/.sandbox/home")),
            Some(PathBuf::from("/home/bob"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new(r"C:\Users\carol\.canvas-dev\home")),
            Some(PathBuf::from("C:/Users/carol"))
        );
        assert_eq!(
            extract_real_user_home_candidate(Path::new("/Users/alice")),
            None
        );

        let resolved_backtrack = resolve_data_dir_from_home_with(agy_sandbox_home, |db| {
            db == Path::new("/Users/alice/.sevo/sevo.db")
        });
        assert_eq!(resolved_backtrack, PathBuf::from("/Users/alice/.sevo"));

        // If sandbox itself has sevo.db, use sandbox directly
        let resolved_direct = resolve_data_dir_from_home_with(agy_sandbox_home, |db| {
            db == agy_sandbox_home.join(".sevo/sevo.db")
                || db == Path::new("/Users/alice/.sevo/sevo.db")
        });
        assert_eq!(resolved_direct, agy_sandbox_home.join(".sevo"));
    }

    #[test]
    fn test_v060_whole_note_delete_proposal_dismiss_feedback_and_causal_recurrence() {
        let tmp = TempDirGuard::new("v060-store");
        let data_dir = tmp.path.join("sevo-data");
        let repo_dir = tmp.path.join("sevo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let store = SevoStore::open(data_dir.clone()).expect("open store");
        store
            .add_project_path("sevo", &repo_dir.to_string_lossy())
            .unwrap();

        // 1. Whole-note DELETE proposal (`kind == "清理"`, empty `after_text`) passes self-check,
        //    records revision backup, deletes disk file + notes + FTS, and returns placeholder
        let obsolete = store
            .create_note(
                "sevo",
                "已废弃旧同步方案",
                "# 已废弃旧同步方案\n\n- 旧方案已由 v0.6.0 新机制取代\n",
            )
            .unwrap();
        let obsolete_path = PathBuf::from(&obsolete.file_path);
        assert!(obsolete_path.is_file());

        let del_sub = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理已废弃旧同步方案".to_string(),
                scene: "新机制已完全替代旧同步方案".to_string(),
                note_id: Some(obsolete.id.clone()),
                target_slug: None,
                before_text: Some(obsolete.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("delete cleanup proposal should pass self-check");
        assert!(del_sub.self_check.all_passed);

        let approved_del = store
            .approve_proposal(&del_sub.proposal.id)
            .expect("approve delete cleanup");
        assert_eq!(approved_del.proposal.status, "approved");
        assert!(!obsolete_path.exists(), "disk markdown must be deleted");
        assert!(store.read_note(&obsolete.id).is_err(), "notes row must be deleted");
        assert!(store
            .search_notes(Some("已废弃旧同步方案"), Some("personal"), Some("sevo"))
            .unwrap()
            .is_empty());
        // Revision backup preserved
        let rev_count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM revisions WHERE note_id = ?1",
                params![obsolete.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(rev_count >= 2, "backup revision must be recorded before deletion");
        // Idempotent re-approve succeeds cleanly with placeholder
        let re_approved = store.approve_proposal(&del_sub.proposal.id).unwrap();
        assert!(re_approved.updated_note.content.contains("已清理移除过时笔记"));

        // 2. dismiss_proposal persists into dismissal_feedback without duplicating identical entries
        let noisy_prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "单次测试日志噪音".to_string(),
                scene: "临时单次调试日志".to_string(),
                note_id: None,
                target_slug: Some("temp-noise-note".to_string()),
                before_text: None,
                after_text: "- 临时调试日志输出".to_string(),
                trigger_hint: None,
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap();
        store.dismiss_proposal(&noisy_prop.proposal.id).unwrap();
        let feedback = store.list_dismissal_feedback(10).unwrap();
        assert!(feedback
            .iter()
            .any(|f| f.title == "单次测试日志噪音" && f.kind == "提案·新增"));

        // 3. Causal ledger marks clue sharing core anchor with session-injected note as post_hit_recurrence
        let live_note = store
            .create_note(
                "sevo",
                "构建脚本路径规范",
                "# 构建脚本路径规范\n\n- 严禁遗漏 `src-tauri/src/build_checks.rs` 的特性校验。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&live_note.id, "修改 Rust 构建配置时查阅")
            .unwrap();
        // Also ensure pinned/hit_count alone isn't required when session ledger recorded injection
        assert_eq!(store.read_note(&live_note.id).unwrap().hit_count, 0);

        let clue = store
            .insert_collected_clue(
                "claude",
                Some("conv-causal-99"),
                Some(&repo_dir.to_string_lossy()),
                "sevo",
                "用户纠正",
                "用户纠正：不要漏掉 src-tauri/src/build_checks.rs 特性检查",
                "本场虽然提醒过构建规范但仍踩坑",
                &["src-tauri/src/build_checks.rs".to_string()],
                "用户：不要漏掉 src-tauri/src/build_checks.rs",
                None,
            )
            .unwrap()
            .unwrap();
        store
            .record_clue_injected_notes(&clue.id, &[live_note.id.clone()])
            .unwrap();

        let report = store.get_rsi_health_report().expect("rsi health report");
        let rec = report
            .recurring_pitfalls
            .iter()
            .find(|r| r.clue_id == clue.id && r.note_id == live_note.id)
            .expect("causal recurrence must be detected");
        assert_eq!(rec.recurrence_kind, "post_hit_recurrence");
        assert!(rec.reason.contains("本场会话已注入该笔记"));
    }

    #[test]
    fn test_personal_sync_tombstones_block_resurrection_and_propagate_deletion() {
        let tmp_a = TempDirGuard::new("tombstone-node-a");
        let tmp_b = TempDirGuard::new("tombstone-node-b");
        let store_a = SevoStore::open(tmp_a.path.clone()).expect("open node a");
        let store_b = SevoStore::open(tmp_b.path.clone()).expect("open node b");

        let note_keep = store_a
            .create_note(
                "zhengdian",
                "架构约定",
                "# 架构约定\n\n- 模块边界保持清晰。\n",
            )
            .expect("create note_keep");
        let note_del = store_a
            .create_note(
                "zhengdian",
                "旧同步方案",
                "# 旧同步方案\n\n- 待删除旧笔记。\n",
            )
            .expect("create note_del");

        // Initial sync A -> B
        let snap_init = store_a.export_personal_sync_snapshot().expect("export init");
        let rep_init = store_b
            .apply_personal_sync_snapshot("NodeA", &snap_init)
            .expect("apply init on B");
        assert_eq!(rep_init.added_notes, 2);

        // 1. Node A deletes `note_del` and renames `zhengdian` -> `整点`
        store_a.delete_note(&note_del.id).expect("delete note_del on A");
        store_a
            .rename_project("zhengdian", "整点")
            .expect("rename project on A");

        // Ensure old un-upgraded snapshot from Node B (deleted_notes: vec![]) cannot resurrect old notes on Node A
        let mut legacy_snap_b = store_b.export_personal_sync_snapshot().expect("export B");
        legacy_snap_b.deleted_notes.clear();
        let rep_legacy = store_a
            .apply_personal_sync_snapshot("LegacyNodeB", &legacy_snap_b)
            .expect("apply legacy B on A");
        assert_eq!(rep_legacy.added_notes, 0, "legacy snapshot must not resurrect deleted/renamed notes");
        assert!(
            store_a
                .search_notes(None, Some("personal"), Some("zhengdian"))
                .unwrap()
                .is_empty(),
            "zhengdian notes must remain absent on A"
        );

        // 2. Export Node A snapshot with tombstones and apply to Node B -> B backs up and deletes stale notes
        let snap_a_tomb = store_a.export_personal_sync_snapshot().expect("export A tombstones");
        assert!(
            snap_a_tomb
                .deleted_notes
                .iter()
                .any(|t| t.project == "zhengdian" && t.slug == note_del.slug),
            "deleted note tombstone must be exported"
        );
        assert!(
            snap_a_tomb
                .deleted_notes
                .iter()
                .any(|t| t.project == "zhengdian" && t.slug == note_keep.slug),
            "renamed note old key tombstone must be exported"
        );

        let rep_b = store_b
            .apply_personal_sync_snapshot("NodeA", &snap_a_tomb)
            .expect("apply tombstones on B");
        assert_eq!(rep_b.deleted_notes, 2, "B must delete both stale zhengdian notes");
        assert_eq!(rep_b.added_notes, 1, "B must receive renamed note under 整点");
        assert!(
            store_b
                .search_notes(None, Some("personal"), Some("zhengdian"))
                .unwrap()
                .is_empty(),
            "B must have no lingering zhengdian notes"
        );
        let b_整点 = store_b
            .search_notes(None, Some("personal"), Some("整点"))
            .unwrap();
        assert_eq!(b_整点.len(), 1);
        assert_eq!(b_整点[0].title, "架构约定");

        let backup_dir_b = tmp_b.path.join("backups").join("deleted-notes");
        assert!(
            fs::read_dir(&backup_dir_b)
                .map(|rd| rd.filter_map(|e| e.ok()).count() >= 2)
                .unwrap_or(false),
            "Node B must archive deleted notes into backups/deleted-notes"
        );

        // 3. Re-creating or saving a note clears tombstone, and strictly newer remote edit overrides older tombstone
        store_a
            .record_personal_note_tombstone("整点", "reborn-note", "old-hash", "2020-01-01 00:00:00")
            .expect("record old tombstone");
        let newer_remote_snap = PersonalSyncSnapshot {
            device_name: "NodeB".to_string(),
            notes: vec![PersonalSyncNote {
                project: "整点".to_string(),
                slug: "reborn-note".to_string(),
                title: "重生笔记".to_string(),
                content: "# 重生笔记\n\n- 删后远程有更新。\n".to_string(),
                content_hash: content_hash("# 重生笔记\n\n- 删后远程有更新。\n"),
                trigger_hint: "测试".to_string(),
                pinned: false,
                version: 2,
                updated_at: "2099-01-01 00:00:00".to_string(),
                revision_hashes: vec![],
                lifecycle: "long_term".to_string(),
                status: "active".to_string(),
            }],
            project_identities: vec![],
            deleted_notes: vec![],
        };
        let rep_reborn = store_a
            .apply_personal_sync_snapshot("NodeB", &newer_remote_snap)
            .expect("apply newer remote note");
        assert_eq!(rep_reborn.added_notes, 1);

        // 4. Local note newer than incoming remote tombstone with different content is preserved
        let stale_remote_tomb_snap = PersonalSyncSnapshot {
            device_name: "NodeB".to_string(),
            notes: vec![],
            project_identities: vec![],
            deleted_notes: vec![PersonalSyncTombstone {
                project: "整点".to_string(),
                slug: "reborn-note".to_string(),
                deleted_at: "2020-01-01 00:00:00".to_string(),
                content_hash: "different-old-hash".to_string(),
            }],
        };
        let rep_keep_local = store_a
            .apply_personal_sync_snapshot("NodeB", &stale_remote_tomb_snap)
            .expect("apply stale remote tombstone");
        assert_eq!(rep_keep_local.deleted_notes, 0);
        assert!(
            !store_a
                .search_notes(Some("重生笔记"), Some("personal"), Some("整点"))
                .unwrap()
                .is_empty(),
            "newer local note must survive older remote tombstone"
        );
    }

    #[test]
    fn test_deleted_worktree_recovery_and_canonicalize_project_alias() {
        let tmp = TempDirGuard::new("wt-alias-canon");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let main_repo = tmp.path.join("zhengdian");
        fs::create_dir_all(&main_repo).unwrap();

        // 1. Path mapping `/tmp/.../zhengdian -> 整点` resolves deleted worktree & explicit alias
        store
            .add_project_path("整点", &main_repo.to_string_lossy())
            .expect("bind zhengdian to 整点");
        let deleted_wt = tmp
            .path
            .join("zhengdian.worktrees")
            .join("feat-tf")
            .to_string_lossy()
            .to_string();
        assert!(!Path::new(&deleted_wt).exists());

        let mappings = store.list_project_mapping_records().unwrap();
        let identities = store.list_project_identities().unwrap();
        assert_eq!(
            resolve_project_for_paths_with_identities(&mappings, &identities, &[deleted_wt.clone()]),
            "整点"
        );
        assert_eq!(
            store.resolve_project_with_optional_path(None, Some(&deleted_wt), &[]),
            "整点"
        );
        assert_eq!(
            store.resolve_project_with_optional_path(Some("zhengdian"), None, &[]),
            "整点"
        );
        assert_eq!(store.resolve_project_for_cwd(Some(&deleted_wt)), "整点");
        assert_eq!(
            store
                .bootstrap_project(Some("zhengdian"), None)
                .unwrap()
                .resolved_project,
            "整点"
        );
        assert_eq!(
            store
                .bootstrap_project(None, Some(&deleted_wt))
                .unwrap()
                .resolved_project,
            "整点"
        );

        // 2. Synced Git remote identity `github.com/zkl2333/zhengdian -> 整点` canonicalizes without local path mapping
        let remote_only_identities = vec![SyncProjectIdentity {
            repo_identity: "github.com/zkl2333/zhengdian".to_string(),
            project: "整点".to_string(),
            manual: true,
            updated_at: "2026-12-05 12:00:00".to_string(),
        }];
        assert_eq!(
            canonicalize_project_alias("zhengdian", &[], &remote_only_identities),
            "整点"
        );
        assert_eq!(
            canonicalize_project_alias("ZHENGDIAN", &[], &remote_only_identities),
            "整点"
        );
        assert_eq!(
            resolve_project_for_paths_with_identities(
                &[],
                &remote_only_identities,
                &["/nonexistent/ws/zhengdian.worktrees/fix-1".to_string()]
            ),
            "整点"
        );

        // 3. Generic names & short (<4 chars) names must NOT be falsely merged via remote leaf
        let generic_identities = vec![
            SyncProjectIdentity {
                repo_identity: "github.com/org/core".to_string(),
                project: "核心引擎".to_string(),
                manual: true,
                updated_at: "2026-12-05 12:00:00".to_string(),
            },
            SyncProjectIdentity {
                repo_identity: "github.com/org/api".to_string(),
                project: "网关".to_string(),
                manual: true,
                updated_at: "2026-12-05 12:00:00".to_string(),
            },
        ];
        assert_eq!(
            canonicalize_project_alias("core", &[], &generic_identities),
            "core"
        );
        assert_eq!(
            canonicalize_project_alias("api", &[], &generic_identities),
            "api"
        );
        assert_eq!(
            canonicalize_project_alias("通用", &mappings, &remote_only_identities),
            "通用"
        );
        assert_eq!(
            canonicalize_project_alias("", &mappings, &remote_only_identities),
            ""
        );
    }

    #[test]
    fn test_submit_change_supersedes_existing_pending_proposal_for_same_note() {
        let tmp = TempDirGuard::new("submit-supersede-same-note");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let note = store
            .create_note(
                "sevo",
                "共享状态规范",
                "# 共享状态规范\n\n- 旧片段：使用 `src/old.rs` 处理状态。\n",
            )
            .expect("create note");

        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at)
                 VALUES
                 ('clue-sup-1', 'mcp', 'th-1', 'sevo', '踩坑排障', '线索1', 'summary1', '[\"src/old.rs\"]', '', 'pending', NULL, '2026-12-01 00:00:00'),
                 ('clue-sup-2', 'mcp', 'th-2', 'sevo', '用户纠正', '线索2', 'summary2', '[\"src/new.rs\"]', '', 'pending', NULL, '2026-12-02 00:00:00')",
                [],
            )
            .unwrap();

        let first = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "第一版修订".to_string(),
                scene: "首次发现路径变化".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 旧片段：使用 `src/old.rs` 处理状态。".to_string()),
                after_text: "- 新片段：使用 `src/mid.rs` 处理状态。".to_string(),
                trigger_hint: Some("排查状态同步时查阅".to_string()),
                force_draft: None,
                source_clue_ids: Some(vec!["clue-sup-1".to_string()]),
                summary_points: None,
                ..Default::default()
            })
            .expect("first submit_change");
        assert_eq!(first.proposal.revision_count, 0);

        let second = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "第二版清理".to_string(),
                scene: "确认整篇机制已废弃".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: String::new(),
                trigger_hint: None,
                force_draft: None,
                source_clue_ids: Some(vec!["clue-sup-2".to_string()]),
                summary_points: None,
                ..Default::default()
            })
            .expect("second submit_change supersedes in-place");

        assert_eq!(second.proposal.id, first.proposal.id);
        assert_eq!(second.self_check.proposal_id, first.proposal.id);
        assert_eq!(second.proposal.revision_count, 1);
        assert_eq!(second.proposal.kind, "清理");
        assert_eq!(second.proposal.title, "第二版清理");

        let pending: Vec<Proposal> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .collect();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, first.proposal.id);

        assert_eq!(
            store.get_clue("clue-sup-1").unwrap().proposal_id.as_deref(),
            Some(first.proposal.id.as_str())
        );
        assert_eq!(
            store.get_clue("clue-sup-2").unwrap().proposal_id.as_deref(),
            Some(first.proposal.id.as_str())
        );
    }

    #[test]
    fn test_approve_proposal_retires_stale_sibling_drafts() {
        let tmp = TempDirGuard::new("approve-retire-siblings");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir).expect("open store");

        let note1 = store
            .create_note(
                "sevo",
                "笔记一",
                "# 笔记一\n\n第一段旧内容 alpha。\n第二段保留内容 beta。\n",
            )
            .expect("create note1");

        // Two pending 修正 proposals targeting note1
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES
                 ('prop-legacy-a', '修正', '提案A', 'sevo', ?1, '', 'ctxA', '第一段旧内容 alpha。', '第一段新内容 alpha2。', '', '', 'pending', '2026-12-01 00:00:00'),
                 ('prop-legacy-b', '修正', '提案B', 'sevo', ?1, '', 'ctxB', '第一段旧内容 alpha。', '第一段新内容 alpha3。', '', '', 'pending', '2026-12-01 00:01:00')",
                params![note1.id],
            )
            .unwrap();

        store
            .approve_proposal("prop-legacy-a")
            .expect("approve prop-legacy-a");

        // Sibling prop-legacy-b relied on old before_text that no longer matches -> auto-deleted
        let remaining_after_approve: Vec<Proposal> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .collect();
        assert!(remaining_after_approve.is_empty());
    }

    #[test]
    fn test_rsi_health_report_hides_items_with_pending_proposals() {
        let tmp = TempDirGuard::new("rsi-hide-pending");
        let repo_dir = tmp.path.join("demo-repo");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir repo");
        fs::write(repo_dir.join("src/existing.rs"), "pub fn ok() {}\n").expect("write existing");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-repo", &repo_dir.to_string_lossy())
            .expect("bind repo");

        let note = store
            .create_note(
                "demo-repo",
                "锚点失效笔记",
                "# 锚点失效笔记\n\n- 请参考 `src/missing_module.rs` 与 `src/existing.rs`。\n",
            )
            .expect("create note");

        let report_before = store.get_rsi_health_report().expect("report before");
        assert!(
            report_before
                .stale_anchors
                .iter()
                .any(|item| item.note_id == note.id),
            "stale anchor should appear before pending proposal exists"
        );

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "demo-repo".to_string(),
                kind: "修正".to_string(),
                title: "更新失效路径".to_string(),
                scene: "修复引用路径".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 请参考 `src/missing_module.rs` 与 `src/existing.rs`。".to_string()),
                after_text: "- 请参考 `src/existing.rs`。".to_string(),
                trigger_hint: None,
                force_draft: None,
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit pending proposal");

        let report_while_pending = store.get_rsi_health_report().expect("report while pending");
        assert!(
            !report_while_pending
                .stale_anchors
                .iter()
                .any(|item| item.note_id == note.id),
            "stale anchor must be hidden while pending proposal targets the note"
        );

        store
            .dismiss_proposal(&submitted.proposal.id)
            .expect("dismiss pending proposal");
        let report_after_dismiss = store.get_rsi_health_report().expect("report after dismiss");
        assert!(report_after_dismiss
            .stale_anchors
            .iter()
            .any(|item| item.note_id == note.id),
            "stale anchor must reappear after pending proposal is dismissed"
        );
    }

    #[test]
    fn test_whole_note_rewrite_approve_sync_h1_title() {
        let tmp = TempDirGuard::new("sync-h1-title");
        let data_dir = tmp.path.join("sevo-data");
        let store = SevoStore::open(data_dir).expect("open store");

        let note = store
            .create_note(
                "zhengdian",
                "整点 Vercel 旧部署说明",
                "# 整点 Vercel 旧部署说明\n\n- 旧配置在 `web/vercel.json`。\n",
            )
            .expect("create note");

        let rewrite_after = "# 整点公开站 1Panel 部署与 R2 下载\n\n- 改为 OpenResty 与 1Panel 部署。\n";
        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "zhengdian".to_string(),
                kind: "修正".to_string(),
                title: "整点公开站 1Panel 部署与 R2 下载".to_string(),
                scene: "整篇迁移为 1Panel 与 R2 部署文档".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some(note.content.clone()),
                after_text: rewrite_after.to_string(),
                trigger_hint: Some("部署整点公开站时查阅".to_string()),
                force_draft: None,
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit whole-note rewrite");

        let approved = store
            .approve_proposal(&submitted.proposal.id)
            .expect("approve whole-note rewrite");
        assert_eq!(approved.updated_note.title, "整点公开站 1Panel 部署与 R2 下载");

        let hits = store
            .search_notes(Some("1Panel 部署"), Some("personal"), Some("zhengdian"))
            .expect("search updated title in fts");
        assert!(
            hits.iter().any(|h| h.id == note.id && h.title == "整点公开站 1Panel 部署与 R2 下载"),
            "FTS and note title should reflect new H1 heading after whole-note rewrite"
        );
    }

    #[test]
    fn test_proposal_summary_points_and_source_clue_provenance_hydration() {
        let tmp = TempDirGuard::new("v067-proposal-provenance");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        let repo_dir = tmp.path.join("sevo-repo");
        fs::create_dir_all(repo_dir.join("src")).expect("create repo src");
        fs::write(repo_dir.join("src/store.rs"), "// store\n").expect("write store.rs");

        let clue = store
            .drop_clue(DropClueInput {
                project: "sevo".to_string(),
                project_path: Some(repo_dir.to_string_lossy().to_string()),
                signal_kind: Some("踩坑排障".to_string()),
                title: "两阶段子路径构建导致 expiresAt 丢失".to_string(),
                summary: "构建后未回传 expiresAt 导致前端校验失败".to_string(),
                anchors: vec!["src/store.rs".to_string()],
                snippet: Some("expiresAt missing after subpath build".to_string()),
                ..Default::default()
            })
            .expect("drop clue");

        let submitted = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "两阶段子路径构建规范".to_string(),
                scene: "修复构建后 expiresAt 未回传问题".to_string(),
                note_id: None,
                target_slug: Some("subpath-build-guide".to_string()),
                before_text: None,
                after_text: "# 两阶段子路径构建规范\n\n- 第一步构建子路径产物\n- 第二步校验 expiresAt 回传字段\n".to_string(),
                trigger_hint: Some("执行子路径构建或排查 expiresAt 校验失败时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: Some(vec![clue.id.clone()]),
                summary_points: Some(vec![
                    "新增两阶段子路径构建步骤".to_string(),
                    "补充 expiresAt 回传校验".to_string(),
                ]),
                ..Default::default()
            })
            .expect("submit explicit summary proposal");

        let fallback_submitted = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "防错核查补充".to_string(),
                scene: "补充发布前防错清单".to_string(),
                note_id: None,
                target_slug: Some("error-proof-checklist".to_string()),
                before_text: None,
                after_text: "# 防错核查补充\n\n## 防错清单\n- 确认产物签名与版本号一致\n".to_string(),
                trigger_hint: Some("执行发布前核查时查阅".to_string()),
                force_draft: Some(false),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit fallback summary proposal");

        let proposals = store.list_proposals().expect("list proposals");
        let hydrated = proposals
            .iter()
            .find(|p| p.id == submitted.proposal.id)
            .expect("hydrated proposal");
        assert_eq!(
            hydrated.summary_points,
            vec![
                "新增两阶段子路径构建步骤".to_string(),
                "补充 expiresAt 回传校验".to_string()
            ]
        );
        assert_eq!(hydrated.origin_label, "Harness 主动上报");
        assert_eq!(hydrated.source_clues.len(), 1);
        assert_eq!(hydrated.source_clues[0].id, clue.id);
        assert_eq!(hydrated.source_clues[0].title, clue.title);
        assert_eq!(hydrated.source_clues[0].source_label, "Harness 主动上报");

        let fallback_hydrated = proposals
            .iter()
            .find(|p| p.id == fallback_submitted.proposal.id)
            .expect("fallback hydrated proposal");
        assert!(
            !fallback_hydrated.summary_points.is_empty(),
            "fallback summary_points should be populated"
        );
        assert!(
            fallback_hydrated
                .summary_points
                .iter()
                .any(|s| s.contains("防错清单")),
            "fallback summary_points should mention new section: {:?}",
            fallback_hydrated.summary_points
        );
    }

    #[test]
    fn test_passive_collected_clue_yields_to_recent_mcp_clue() {
        let tmp = TempDirGuard::new("mcp-suppress-passive");
        let repo_dir = tmp.path.join("sevo");
        fs::create_dir_all(repo_dir.join("scripts")).expect("create scripts dir");
        fs::write(repo_dir.join("scripts/deploy_web.sh"), "#!/bin/sh\necho ok\n")
            .expect("write deploy_web.sh");

        let store = SevoStore::open(tmp.path.join("data")).expect("open store");
        let repo_str = repo_dir.to_string_lossy().to_string();

        // 1. Active MCP drop_clue followed by passive tspace clue sharing anchor yields Ok(None)
        let mcp_clue = store
            .drop_clue(DropClueInput {
                project: "sevo".to_string(),
                project_path: Some(repo_str.clone()),
                signal_kind: Some("踩坑排障".to_string()),
                title: "官网构建脚本需要显式注入环境变量".to_string(),
                summary: "未注入 DEPLOY_ENV 会导致静态资源校验失败".to_string(),
                anchors: vec!["scripts/deploy_web.sh".to_string()],
                snippet: Some("DEPLOY_ENV=prod ./scripts/deploy_web.sh".to_string()),
                ..Default::default()
            })
            .expect("drop mcp clue");
        assert_eq!(mcp_clue.source, "mcp");

        let passive_echo = store
            .insert_collected_clue(
                "tspace",
                Some("sess-echo-1"),
                Some(&repo_str),
                "sevo",
                "踩坑排障",
                "排查发布脚本报错问题",
                "会话中执行部署脚本遇到校验异常并修正参数",
                &[repo_dir.join("scripts/deploy_web.sh").to_string_lossy().to_string()],
                "echo script fixed",
                None,
            )
            .expect("insert passive clue");
        assert!(
            passive_echo.is_none(),
            "passive clue overlapping recent same-project MCP anchor must yield Ok(None), got {:?}",
            passive_echo
        );

        // Generic basename like package.json must NOT suppress unrelated passive clue
        let unrelated = store
            .insert_collected_clue(
                "tspace",
                Some("sess-unrelated-1"),
                Some(&repo_str),
                "sevo",
                "用户纠正",
                "以后统一禁止在前端直接调用原生 alert",
                "弹窗一律使用项目封装的确认组件，不要用 window.alert",
                &["package.json".to_string(), "src/components/Modal.tsx".to_string()],
                "use Modal component",
                None,
            )
            .expect("insert unrelated passive clue");
        assert!(
            unrelated.is_some(),
            "unrelated passive clue must not be suppressed"
        );
    }

    #[test]
    fn test_automation_settings_normalizes_triage_only_to_autonomous() {
        let tmp = TempDirGuard::new("normalize-triage-only");
        let store = SevoStore::open(tmp.path.join("data")).expect("open store");
        assert_eq!(
            store.get_automation_settings().expect("fresh settings").mode,
            "autonomous"
        );

        let legacy_json = serde_json::json!({
            "mode": "triage_only",
            "scanIntervalMins": 15
        })
        .to_string();
        store
            .set_setting("automation_settings", &legacy_json)
            .expect("write legacy raw json");
        assert_eq!(
            store.get_automation_settings().expect("normalized read").mode,
            "autonomous"
        );

        store
            .save_automation_settings(&AutomationSettings {
                mode: "triage_only".to_string(),
                ..AutomationSettings::default()
            })
            .expect("save triage_only");
        assert_eq!(
            store.get_automation_settings().expect("read after save").mode,
            "autonomous"
        );
    }

    #[test]
    fn test_autonomous_gate_admission_and_batch_processing() {
        let tmp = TempDirGuard::new("v070-autonomous-gate");
        let home = tmp.path.join("home");
        let store =
            SevoStore::open_with_home(tmp.path.join("data"), home).expect("open store with home");

        // Prepare existing notes
        let long_body = format!(
            "# 正常修订目标\n\n{}\n",
            "这是一段包含完整排障根因与参数约束的稳定经验正文，确保总字数超过二百字以便测试正文缩水安全阈值拦截。".repeat(4)
        );
        let note_ok = store
            .create_note("sevo", "正常修订目标", &long_body)
            .expect("create note_ok");
        let note_shrink = store
            .create_note("sevo", "高风险缩水目标", &long_body.replace("正常修订目标", "高风险缩水目标"))
            .expect("create note_shrink");
        let note_clean = store
            .create_note("sevo", "可自动清理沉睡笔记", "# 可自动清理沉睡笔记\n\n- 旧脚本说明\n")
            .expect("create note_clean");
        let note_pinned = store
            .create_note("sevo", "置顶受保护笔记", "# 置顶受保护笔记\n\n- 核心规范\n")
            .expect("create note_pinned");
        store
            .toggle_note_pin(&note_pinned.id, true)
            .expect("pin note");

        // Prepare existing managed Skill (>= 20 lines) for shrink test
        let long_skill_lines: Vec<String> = (1..=22)
            .map(|i| format!("{i}. 执行第 {i} 步校验并检查退出码"))
            .collect();
        let long_skill_md = format!(
            "---\nname: deploy-check\ndescription: \"构建与发布前的标准核查流程\"\n---\n\n# 发布核查\n\n{}\n",
            long_skill_lines.join("\n")
        );
        let init_skill = store
            .submit_skill_proposal(
                "deploy-check",
                "新增",
                "初始化发布核查 Skill",
                "工作流Skill",
                "沉淀标准发布检查",
                "",
                &long_skill_md,
                "构建与发布前的标准核查流程",
                None,
                None,
            )
            .expect("submit init skill");
        store
            .approve_proposal(&init_skill.id)
            .expect("approve init skill");

        // 1. Safe proposals: new note, valid patch, non-pinned cleanup, compliant skill
        let prop_new = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "合规新增经验".to_string(),
                scene: "会话中总结可复用构建规范".to_string(),
                note_id: None,
                target_slug: Some("compliant-new-note".to_string()),
                before_text: None,
                after_text: "# 合规新增经验\n\n- 统一使用 `pnpm build` 验证类型与产物。\n"
                    .to_string(),
                trigger_hint: Some("构建前端产物前核查".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit prop_new")
            .proposal;

        let updated_ok_text = format!("{long_body}\n- 追加一条安全验证规范\n");
        let prop_edit_ok = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "合规修订目标".to_string(),
                scene: "补充一条安全验证规范".to_string(),
                note_id: Some(note_ok.id.clone()),
                target_slug: None,
                before_text: Some(long_body.clone()),
                after_text: updated_ok_text,
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit prop_edit_ok")
            .proposal;

        let prop_clean_ok = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理沉睡笔记：《可自动清理沉睡笔记》".to_string(),
                scene: "曝光满 25 场仍零命中".to_string(),
                note_id: Some(note_clean.id.clone()),
                target_slug: None,
                before_text: Some(note_clean.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit prop_clean_ok")
            .proposal;

        let prop_skill_ok = store
            .submit_skill_proposal(
                "release-guide",
                "新增",
                "工作流 · 发布指南",
                "工作流Skill",
                "沉淀标准发布步骤",
                "",
                "---\nname: release-guide\ndescription: \"发版前运行校验并生成更新日志\"\n---\n\n# 发布步骤\n\n1. 更新版本号\n2. 运行全量测试\n",
                "发版前运行校验并生成更新日志",
                None,
                None,
            )
            .expect("submit prop_skill_ok");

        // 2. High-risk proposals: shrink note > 45%, shrink skill > 25%, bad skill frontmatter, pinned cleanup, sync conflict
        let prop_shrink_note = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "大幅缩水修订".to_string(),
                scene: "模拟正文被意外截断".to_string(),
                note_id: Some(note_shrink.id.clone()),
                target_slug: None,
                before_text: Some(note_shrink.content.clone()),
                after_text: "# 高风险缩水目标\n\n仅剩一句极短内容。\n".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit prop_shrink_note")
            .proposal;

        let prop_shrink_skill = store
            .submit_skill_proposal(
                "deploy-check",
                "修正",
                "精简发布核查 Skill",
                "工作流Skill",
                "模拟 Skill 篇幅大幅缩水",
                &long_skill_md,
                "---\nname: deploy-check\ndescription: \"构建与发布前的标准核查流程\"\n---\n\n# 发布核查\n\n1. 仅剩一行\n",
                "构建与发布前的标准核查流程",
                None,
                None,
            )
            .expect("submit prop_shrink_skill");

        let prop_bad_skill_fm = store
            .submit_skill_proposal(
                "broken-skill",
                "新增",
                "缺少元数据的 Skill",
                "工作流Skill",
                "缺少合法 Frontmatter",
                "",
                "# Broken Skill\n\n1. No frontmatter here\n",
                "",
                None,
                None,
            )
            .expect("submit prop_bad_skill_fm");

        let prop_pinned_clean = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理置顶笔记".to_string(),
                scene: "尝试清理置顶笔记".to_string(),
                note_id: Some(note_pinned.id.clone()),
                target_slug: None,
                before_text: Some(note_pinned.content.clone()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit prop_pinned_clean")
            .proposal;

        store
            .conn
            .execute(
                "INSERT INTO proposals (
                    id, kind, title, project, target_note_id, target_slug,
                    source_context, before_text, after_text, compact_after_text,
                    trigger_hint, status, needs_rewrite, revision_count, created_at
                 ) VALUES (
                    'prop-sync-conflict-1', '修正', '同步冲突合并：正常修订目标', 'sevo', ?1, 'normal',
                    '来自设备的并发修改', ?2, ?2, ?2, '', 'pending', 0, 0, '2026-12-05 12:00:00'
                 )",
                params![note_ok.id, long_body],
            )
            .expect("insert prop-sync");

        let (applied, held) = store
            .process_autonomous_proposals()
            .expect("process autonomous proposals");
        assert_eq!(applied, 4, "4 safe proposals must be auto-applied");
        assert_eq!(held, 5, "5 high-risk proposals must be held by gate");

        let list = store.list_proposals().expect("list proposals");
        let find = |id: &str| list.iter().find(|p| p.id == id).cloned().expect("proposal found");

        for safe_id in [
            prop_new.id.as_str(),
            prop_edit_ok.id.as_str(),
            prop_clean_ok.id.as_str(),
            prop_skill_ok.id.as_str(),
        ] {
            let p = find(safe_id);
            assert_eq!(p.status, "approved");
            assert!(p.auto_applied, "safe proposal {safe_id} must mark auto_applied");
            assert!(!p.applied_at.is_empty());
            assert!(p.gate_hold_reason.is_empty());
        }

        let h_shrink_note = find(&prop_shrink_note.id);
        assert_eq!(h_shrink_note.status, "pending");
        assert!(h_shrink_note.gate_hold_reason.contains("笔记正文缩减超过安全阈值"));

        let h_shrink_skill = find(&prop_shrink_skill.id);
        assert_eq!(h_shrink_skill.status, "pending");
        assert!(h_shrink_skill.gate_hold_reason.contains("Skill 篇幅缩减超过安全阈值"));

        let h_bad_fm = find(&prop_bad_skill_fm.id);
        assert_eq!(h_bad_fm.status, "pending");
        assert!(h_bad_fm.gate_hold_reason.contains("Skill 缺少合法的头部元数据"));

        let h_pinned = find(&prop_pinned_clean.id);
        assert_eq!(h_pinned.status, "pending");
        assert!(h_pinned.gate_hold_reason.contains("置顶笔记受保护"));

        let h_sync = find("prop-sync-conflict-1");
        assert_eq!(h_sync.status, "pending");
        assert!(h_sync.gate_hold_reason.contains("并发修改冲突"));
    }

    #[test]
    fn test_undo_proposal_all_four_categories_atomic_rollback() {
        let tmp = TempDirGuard::new("v070-undo-all");
        let home = tmp.path.join("home");
        let store =
            SevoStore::open_with_home(tmp.path.join("data"), home).expect("open store with home");

        // 1. Undo 新增 note
        let prop_new = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "新建待撤回笔记".to_string(),
                scene: "测试新增撤回".to_string(),
                note_id: None,
                target_slug: Some("undo-new-note".to_string()),
                before_text: None,
                after_text: "# 新建待撤回笔记\n\n- 这是一条待撤回的新建笔记。\n".to_string(),
                trigger_hint: Some("排查新建撤回场景".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit new note")
            .proposal;
        let approved_new = store
            .approve_proposal_internal(&prop_new.id, true)
            .expect("approve new note");
        let new_note_path = PathBuf::from(&approved_new.updated_note.file_path);
        assert!(new_note_path.is_file());

        let undone_new = store.undo_proposal(&prop_new.id).expect("undo new note");
        assert_eq!(undone_new.status, "undone");
        assert!(!undone_new.undone_at.is_empty());
        assert!(!new_note_path.exists(), "new note markdown must be deleted on undo");
        assert!(store.read_note(&approved_new.updated_note.id).is_err());

        // 2. Undo 修正 note -> exact pre_apply_text & revision history
        let orig_content = "# 原有修订笔记\n\n- 原始条目 A\n- 原始条目 B\n";
        let edit_note = store
            .create_note("sevo", "原有修订笔记", orig_content)
            .expect("create edit_note");
        let new_content = "# 原有修订笔记\n\n- 原始条目 A\n- 修订后条目 C\n";
        let prop_edit = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "修改条目 B".to_string(),
                scene: "测试修正撤回".to_string(),
                note_id: Some(edit_note.id.clone()),
                target_slug: None,
                before_text: Some(orig_content.to_string()),
                after_text: new_content.to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit edit")
            .proposal;
        store
            .approve_proposal_internal(&prop_edit.id, true)
            .expect("approve edit");
        assert_eq!(
            fs::read_to_string(&edit_note.file_path).expect("read edited disk"),
            new_content
        );

        let undone_edit = store.undo_proposal(&prop_edit.id).expect("undo edit");
        assert_eq!(undone_edit.status, "undone");
        let restored_edit = store.read_note(&edit_note.id).expect("read restored edit note");
        assert_eq!(restored_edit.content, orig_content);
        assert_eq!(
            fs::read_to_string(&edit_note.file_path).expect("read restored disk"),
            orig_content
        );
        let revs = store.list_revisions(&edit_note.id).expect("list revisions");
        assert!(revs
            .iter()
            .any(|r| r.summary == "撤回演进修订并恢复上一版本"));

        // 3. Undo 清理 note -> resurrect disk file, remove tombstone, write dormant:<id> guard
        let clean_content = "# 沉睡待恢复笔记\n\n- 保留的历史构建技巧\n";
        let clean_note = store
            .create_note("sevo", "沉睡待恢复笔记", clean_content)
            .expect("create clean_note");
        let prop_clean = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理沉睡笔记：《沉睡待恢复笔记》".to_string(),
                scene: "测试清理撤回".to_string(),
                note_id: Some(clean_note.id.clone()),
                target_slug: None,
                before_text: Some(clean_content.to_string()),
                after_text: String::new(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit clean")
            .proposal;
        store
            .approve_proposal_internal(&prop_clean.id, true)
            .expect("approve clean");
        assert!(!Path::new(&clean_note.file_path).exists());
        assert!(store.read_note(&clean_note.id).is_err());

        let undone_clean = store.undo_proposal(&prop_clean.id).expect("undo clean");
        assert_eq!(undone_clean.status, "undone");
        assert!(Path::new(&clean_note.file_path).is_file());
        let resurrected = store.read_note(&clean_note.id).expect("read resurrected note");
        assert_eq!(resurrected.content, clean_content);

        // Even if exposed_count >= 25, dormant:<id> prevents immediate re-cleanup
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 30 WHERE id = ?1",
                params![clean_note.id],
            )
            .expect("bump exposed_count");
        let health = store.get_rsi_health_report().expect("health report");
        assert!(
            !health.dormant_notes.iter().any(|d| d.note_id == clean_note.id),
            "undone cleanup note must be excluded from dormant_notes via dormant:<id> guard"
        );

        // 4. Undo Skill upgrade -> restores SKILL.md exact previous content
        let skill_v1 = "---\nname: build-release\ndescription: \"构建并发布客户端安装包\"\n---\n\n# 构建步骤\n\n1. 执行类型检查\n2. 执行打包\n";
        let skill_v2 = "---\nname: build-release\ndescription: \"构建并发布客户端安装包\"\n---\n\n# 构建步骤\n\n1. 执行类型检查\n2. 执行打包\n3. 校验签名产物\n";
        let p_skill_v1 = store
            .submit_skill_proposal(
                "build-release",
                "新增",
                "新建构建发布 Skill",
                "工作流Skill",
                "初始化 Skill",
                "",
                skill_v1,
                "构建并发布客户端安装包",
                None,
                None,
            )
            .expect("submit skill v1");
        store
            .approve_proposal_internal(&p_skill_v1.id, false)
            .expect("approve skill v1");

        let clue_skill = store
            .insert_collected_clue(
                "tspace",
                Some("sess-skill-undo"),
                None,
                "sevo",
                "用户纠正",
                "构建发布流程补充签名核查",
                "需要核查签名产物",
                &[],
                "check signature",
                None,
            )
            .expect("insert clue")
            .expect("clue created");

        let p_skill_v2 = store
            .submit_skill_proposal(
                "build-release",
                "修正",
                "升级构建发布 Skill",
                "工作流Skill",
                "补充签名核查步骤",
                skill_v1,
                skill_v2,
                "构建并发布客户端安装包",
                Some(&[clue_skill.id.clone()]),
                None,
            )
            .expect("submit skill v2");
        let approved_skill_v2 = store
            .approve_proposal_internal(&p_skill_v2.id, true)
            .expect("approve skill v2");
        let skill_md_path = PathBuf::from(&approved_skill_v2.updated_note.file_path);
        assert!(fs::read_to_string(&skill_md_path)
            .expect("read v2 skill")
            .contains("校验签名产物"));

        let undone_skill = store.undo_proposal(&p_skill_v2.id).expect("undo skill v2");
        assert_eq!(undone_skill.status, "undone");
        let restored_skill = fs::read_to_string(&skill_md_path).expect("read restored v1 skill");
        assert_eq!(restored_skill, skill_v1);
        assert_eq!(
            store.get_clue(&clue_skill.id).expect("get linked clue").status,
            "dismissed"
        );
        let feedback = store.list_dismissal_feedback(20).expect("list dismissal feedback");
        assert!(feedback.iter().any(|f| f.kind.starts_with("撤回·")));
    }

    #[test]
    fn test_overview_extended_metrics_v071() {
        let tmp = TempDirGuard::new("overview-v071");
        let store = SevoStore::open(tmp.path.clone()).expect("open store");

        // 1. 插入 2 条 source_cursors
        store
            .conn
            .execute(
                "INSERT INTO source_cursors (source, locator, mtime_ms, byte_offset, last_seq, extra_json, updated_at)
                 VALUES ('codex', 'sess-1', 100, 50, 1, '{}', '2026-12-06 00:00:00'),
                        ('claude', 'sess-2', 200, 80, 2, '{}', '2026-12-06 00:01:00')",
                [],
            )
            .expect("insert cursors");

        // 2. 插入 3 条线索（1 pending, 1 dismissed, 1 curated）
        let c_pending = store
            .drop_clue(DropClueInput {
                project: "alpha".to_string(),
                project_path: None,
                signal_kind: Some("踩坑排障".to_string()),
                title: "c1".to_string(),
                summary: "s1".to_string(),
                anchors: vec!["src/a1.rs".to_string()],
                snippet: None,
                ..Default::default()
            })
            .unwrap();
        let c_dismiss = store
            .drop_clue(DropClueInput {
                project: "alpha".to_string(),
                project_path: None,
                signal_kind: Some("踩坑排障".to_string()),
                title: "c2".to_string(),
                summary: "s2".to_string(),
                anchors: vec!["src/a2.rs".to_string()],
                snippet: None,
                ..Default::default()
            })
            .unwrap();
        let c_curated = store
            .drop_clue(DropClueInput {
                project: "beta".to_string(),
                project_path: None,
                signal_kind: Some("用户纠正".to_string()),
                title: "c3".to_string(),
                summary: "s3".to_string(),
                anchors: vec!["src/b1.rs".to_string()],
                snippet: None,
                ..Default::default()
            })
            .unwrap();
        store.dismiss_clue(&c_dismiss.id).unwrap();
        store
            .conn
            .execute(
                "UPDATE clues SET status = 'curated' WHERE id = ?1",
                params![c_curated.id],
            )
            .unwrap();

        // 3. 导入两篇笔记并为 alpha 笔记增加命中次数
        let n_alpha = store
            .import_markdown_files(
                "alpha",
                vec![ImportFileInput {
                    filename: "a1.md".to_string(),
                    content: "# A1\n\n- 规则 1\n".to_string(),
                }],
            )
            .unwrap();
        let n_beta = store
            .import_markdown_files(
                "beta",
                vec![ImportFileInput {
                    filename: "b1.md".to_string(),
                    content: "# B1\n\n- 规则 2\n".to_string(),
                }],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET hit_count = 7 WHERE id = ?1",
                params![n_alpha[0].id],
            )
            .unwrap();

        // 4. 创建 1 个工作流 Skill
        let skill_dir = tmp.path.join("skills").join("wf-deploy");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("SKILL.md"), "---\nname: wf-deploy\n---\n# Deploy\n").unwrap();

        // 5. 生成并批准 1 条新增、1 条修正提案
        let p_add = store
            .submit_change(SubmitChangeInput {
                project: "alpha".to_string(),
                kind: "新增".to_string(),
                title: "新增 alpha 笔记".to_string(),
                scene: "新增场景".to_string(),
                note_id: None,
                target_slug: Some("a2".to_string()),
                before_text: None,
                after_text: "# A2\n\n- 新规则\n".to_string(),
                trigger_hint: Some("构建时".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![c_pending.id.clone()]),
                summary_points: None,
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&p_add.id, true).unwrap();

        let p_fix = store
            .submit_change(SubmitChangeInput {
                project: "beta".to_string(),
                kind: "修正".to_string(),
                title: "修正 beta 笔记".to_string(),
                scene: "修正场景".to_string(),
                note_id: Some(n_beta[0].id.clone()),
                target_slug: None,
                before_text: Some("# B1\n\n- 规则 2\n".to_string()),
                after_text: "# B1\n\n- 规则 2 更新\n".to_string(),
                trigger_hint: Some("排查时".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&p_fix.id, true).unwrap();

        let ov = store.get_overview().expect("get overview");
        assert_eq!(ov.source_cursor_count, 2);
        assert_eq!(ov.total_clue_count, 3);
        assert_eq!(ov.dismissed_clue_count, 1);
        assert_eq!(ov.active_hit_note_count, 1);
        assert_eq!(ov.total_hit_count, 7);
        assert_eq!(ov.workflow_skill_count, 1);
        assert_eq!(ov.approved_proposal_count, 2);
        assert_eq!(ov.maintenance_count, 1);
        assert_eq!(ov.project_hit_counts.get("alpha").copied(), Some(7));
        assert_eq!(ov.project_hit_counts.get("beta").copied(), Some(0));
    }

    #[test]
    fn test_v072_fts5_weighted_bm25_tech_tag_hard_filter_and_noise_gate() {
        let tmp = TempDirGuard::new("v072-bm25-filter");
        let repo_rust_ts = tmp.path.join("sevo-repo");
        fs::create_dir_all(repo_rust_ts.join("src-tauri")).unwrap();
        fs::write(repo_rust_ts.join("src-tauri/Cargo.toml"), "[package]\nname = \"sevo\"\n").unwrap();
        fs::write(repo_rust_ts.join("tsconfig.json"), "{}").unwrap();
        fs::write(
            repo_rust_ts.join("package.json"),
            r#"{"dependencies":{"react":"^19.0.0","@tauri-apps/api":"2.0.0"}}"#,
        )
        .unwrap();

        let store = SevoStore::open(tmp.path.join("data")).expect("open store");
        store
            .add_project_path("sevo", &repo_rust_ts.to_string_lossy())
            .expect("bind rust/ts repo");

        // 1. iOS JSContext note in 通用 containing common words "日志" and "运行" in body
        let ios_note = store
            .create_note(
                "通用",
                "JSContext 跨异步 Timer 回调须保持强引用",
                "# JSContext 跨异步 Timer 回调须保持强引用\n\n在 iOS Swift Xcode 运行测试时，注意查看运行日志避免回调提前释放。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&ios_note.id, "排查 iOS JSContext 异步回调未执行时查阅")
            .unwrap();

        // 2. Two notes containing "校验" to test title weight > body weight
        let body_only = store
            .create_note(
                "sevo",
                "构建产物目录说明",
                "# 构建产物目录说明\n\n- 输出前进行 签名密钥 校验 与归档。\n",
            )
            .unwrap();
        let title_hit = store
            .create_note(
                "sevo",
                "签名密钥校验规范",
                "# 签名密钥校验规范\n\n- 严格校验发版密钥。\n",
            )
            .unwrap();
        // Extra unrelated notes so corpus N >= 3 for real FTS5 IDF calculation
        store
            .create_note("sevo", "数据库备份指引", "# 数据库备份指引\n\n- 每日定时导出 sqlite 备份。\n")
            .unwrap();
        store
            .create_note("other-proj", "跨项目无关条目", "# 跨项目无关条目\n\n- 运行日志与签名密钥说明。\n")
            .unwrap();

        // Conversational noise query "看日志 运行合理吗" must NOT recall iOS JSContext note
        let noise_res = store
            .recall_memories(
                "看日志 运行合理吗",
                None,
                Some(&repo_rust_ts.to_string_lossy()),
                None,
                5,
                false,
            )
            .unwrap();
        assert!(
            noise_res.items.is_empty(),
            "conversational noise must not recall iOS/unrelated notes, got: {:?}",
            noise_res.items
        );

        // Multi-column weighted BM25: title_tokens weight (6.0) ranks title_hit ahead of body_only,
        // and project isolation excludes other-proj
        let ranked = store
            .recall_memories(
                "签名密钥校验",
                None,
                Some(&repo_rust_ts.to_string_lossy()),
                None,
                5,
                false,
            )
            .unwrap();
        assert!(!ranked.items.is_empty());
        assert_eq!(ranked.items[0].id, title_hit.id);
        assert!(ranked.items.iter().all(|i| i.project != "other-proj"));
        if let Some(body_pos) = ranked.items.iter().position(|i| i.id == body_only.id) {
            assert!(body_pos > 0);
        }
    }

    #[test]
    fn test_session_usage_dedup_per_session() {
        let tmp = TempDirGuard::new("session-usage-dedup");
        let data_dir = tmp.path.join("data");
        let store = SevoStore::open(data_dir).expect("open store");

        let pinned = store
            .create_note("sevo", "置顶规范", "# 置顶规范\n\n- 始终生效\n")
            .unwrap();
        store.toggle_note_pin(&pinned.id, true).unwrap();
        let normal = store
            .create_note("sevo", "普通条目", "# 普通条目\n\n- 按需点阅\n")
            .unwrap();

        // Session usage accounting: pinned never bumps hit/exposed; read bumps hit once per session
        store
            .record_session_note_pinned("s1", "/tmp/sevo", &[pinned.id.clone()])
            .unwrap();
        store
            .record_session_note_exposures("s1", "/tmp/sevo", &[normal.id.clone(), pinned.id.clone()])
            .unwrap();
        store
            .record_session_note_exposures("s1", "/tmp/sevo", &[normal.id.clone()])
            .unwrap();
        assert_eq!(store.read_note(&pinned.id).unwrap().hit_count, 0);
        assert_eq!(store.read_note(&pinned.id).unwrap().exposed_count, 0);
        assert_eq!(store.read_note(&normal.id).unwrap().exposed_count, 1);

        assert!(store.record_session_note_read("s1", "/tmp/sevo", &normal.id).unwrap());
        assert!(!store.record_session_note_read("s1", "/tmp/sevo", &normal.id).unwrap());
        assert!(store.record_session_note_read("s2", "/tmp/sevo", &normal.id).unwrap());
        assert_eq!(store.read_note(&normal.id).unwrap().hit_count, 2);

        let active = store.lookup_active_notes_for_session(Some("s1"), Some("/tmp/sevo"));
        assert!(active.contains(&pinned.id));
        assert!(active.contains(&normal.id));
    }

    #[test]
    fn test_v075_strict_admission_slim_refinement_and_bootstrap_isolation_ranking() {
        let tmp = TempDirGuard::new("v075-admission-bootstrap");
        let repo_dir = tmp.path.join("demo-app");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        fs::write(
            repo_dir.join("src/live.ts"),
            "export const activeRunnerHook = () => 1;\n",
        )
        .expect("write live.ts");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-app", &repo_dir.to_string_lossy())
            .expect("bind repo");

        // 1. New note > 750 chars must be rejected by evaluate_autonomous_admission, while 680 chars is allowed
        let allowed_new = format!("# 适度精炼新增笔记\n\n{}\n", "这是一段真实高密度避坑说明与路径记录。".repeat(36));
        let allowed_new_len = allowed_new.chars().count();
        assert!((600..=750).contains(&allowed_new_len), "allowed_new_len={allowed_new_len}");
        let prop_allowed_new = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "新增".to_string(),
                title: "适度精炼新增笔记".to_string(),
                scene: "测试 750 上限内新增放行".to_string(),
                note_id: None,
                target_slug: Some("allowed-new".to_string()),
                before_text: None,
                after_text: allowed_new,
                trigger_hint: Some("测试新增放行".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit allowed new")
            .proposal;
        store
            .evaluate_autonomous_admission(&prop_allowed_new)
            .expect("new note <= 750 chars must pass autonomous admission");
        store.dismiss_proposal(&prop_allowed_new.id).unwrap();

        let overlong_new = format!("# 超长新增笔记\n\n{}\n", "这是一段凑字数的冗长背景描述。".repeat(55));
        assert!(overlong_new.chars().count() > 750);
        let prop_overlong = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "新增".to_string(),
                title: "超长新增笔记".to_string(),
                scene: "测试新增字数闸门".to_string(),
                note_id: None,
                target_slug: Some("overlong-new".to_string()),
                before_text: None,
                after_text: overlong_new,
                trigger_hint: Some("测试新增闸门".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit overlong new")
            .proposal;
        let err_new = store
            .evaluate_autonomous_admission(&prop_overlong)
            .expect_err("new note > 750 chars must be rejected");
        assert!(err_new.contains("750"), "err_new={err_new}");

        // 2. 1200-char bloated note compacted to 240-char structured refinement must PASS admission
        let bloated_body = format!(
            "# 臃肿历史笔记\n\n{}\n",
            "这是冗长且重复的旧版本过程记录和无效日志摘录，需要自动脱水瘦身为精炼卡片。".repeat(32)
        );
        assert!(bloated_body.chars().count() > 1100);
        let bloated_note = store
            .create_note("demo-app", "臃肿历史笔记", &bloated_body)
            .expect("create bloated note");
        let compact_body = format!(
            "# 臃肿历史笔记\n\n- 核心边界：高密度规则约束与真实源码路径校验保持一致，避免跨模块重复定义与过期参数残留。\n- 验证门禁：提交前运行 `cargo test` 与 `pnpm build` 检查。\n- 交付要求：仅保留跨会话真实暗坑与路径锚点，不抄录源码签名。\n"
        );
        let compact_len = compact_body.chars().count();
        assert!(
            (120..=300).contains(&compact_len),
            "compact_len={compact_len}"
        );
        let prop_compact = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "修正".to_string(),
                title: "脱水瘦身《臃肿历史笔记》".to_string(),
                scene: "自动精简超长笔记".to_string(),
                note_id: Some(bloated_note.id.clone()),
                target_slug: None,
                before_text: Some(bloated_body),
                after_text: compact_body,
                trigger_hint: Some("精简超长规则时查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit compact")
            .proposal;
        store
            .evaluate_autonomous_admission(&prop_compact)
            .expect("structured slim refinement >= 120 chars must pass autonomous admission");

        // 2b. Normal note growing > 850 chars must be rejected, while <= 850 chars (e.g. 780) is allowed
        let small_note = store
            .create_note(
                "demo-app",
                "普通短笔记",
                "# 普通短笔记\n\n- 原始简短条目一\n- 原始简短条目二\n",
            )
            .expect("create small note");
        let within_850 = format!("# 普通短笔记\n\n{}\n", "补充真实排障边界，控制在八百五十字以内。".repeat(38));
        let within_850_len = within_850.chars().count();
        assert!((700..=850).contains(&within_850_len), "within_850_len={within_850_len}");
        let prop_within_850 = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "修正".to_string(),
                title: "适度扩写".to_string(),
                scene: "测试修订上限放行".to_string(),
                note_id: Some(small_note.id.clone()),
                target_slug: None,
                before_text: Some(small_note.content.clone()),
                after_text: within_850,
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit within 850")
            .proposal;
        store
            .evaluate_autonomous_admission(&prop_within_850)
            .expect("edit <= 850 chars must pass autonomous admission");
        store.dismiss_proposal(&prop_within_850.id).unwrap();

        let over_850 = format!("# 普通短笔记\n\n{}\n", "扩展内容超出八百五十字限制。".repeat(65));
        assert!(over_850.chars().count() > 850);
        let prop_over_850 = store
            .submit_change(SubmitChangeInput {
                project: "demo-app".to_string(),
                kind: "修正".to_string(),
                title: "扩写超限".to_string(),
                scene: "测试修订上限".to_string(),
                note_id: Some(small_note.id.clone()),
                target_slug: None,
                before_text: Some(small_note.content.clone()),
                after_text: over_850,
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit over 850")
            .proposal;
        let err_850 = store
            .evaluate_autonomous_admission(&prop_over_850)
            .expect_err("edit growing past 850 chars must be rejected");
        assert!(err_850.contains("850"), "err_850={err_850}");

        // 3. bootstrap_project isolates non-pinned notes with missing path or missing symbol,
        //    keeps pinned notes, and ranks hit notes ahead of dormant zero-hit notes
        let n_stale_path = store
            .create_note(
                "demo-app",
                "失效路径笔记",
                "# 失效路径笔记\n\n- 修改 `src/removed_file.ts` 前先核对。\n",
            )
            .expect("create stale path note");
        let n_stale_sym = store
            .create_note(
                "demo-app",
                "消亡符号笔记",
                "# 消亡符号笔记\n\n- 调用 `shareCardStyleKey` 和 `cupStickerBuilder`。\n",
            )
            .expect("create stale sym note");
        let n_pinned_stale = store
            .create_note(
                "demo-app",
                "置顶保留笔记",
                "# 置顶保留笔记\n\n- 旧脚本 `src/legacy_only.ts` 保留提醒。\n",
            )
            .expect("create pinned stale note");
        store
            .toggle_note_pin(&n_pinned_stale.id, true)
            .expect("pin note");

        let n_dormant_newer = store
            .create_note(
                "demo-app",
                "长期曝光零点阅笔记",
                "# 长期曝光零点阅笔记\n\n- `activeRunnerHook` 基础说明。\n",
            )
            .expect("create dormant note");
        let n_useful = store
            .create_note(
                "demo-app",
                "高频实效笔记",
                "# 高频实效笔记\n\n- 调用 `activeRunnerHook` 时必须校验超时。\n",
            )
            .expect("create useful note");

        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 20, hit_count = 0, updated_at = '2099-01-02 00:00:00' WHERE id = ?1",
                params![n_dormant_newer.id],
            )
            .expect("set dormant stats");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 10, hit_count = 5, updated_at = '2026-01-01 00:00:00' WHERE id = ?1",
                params![n_useful.id],
            )
            .expect("set useful stats");

        let pack = store
            .bootstrap_project(Some("demo-app"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap demo-app");
        let map_ids: Vec<&str> = pack.note_map.iter().map(|n| n.note_id.as_str()).collect();
        assert!(!map_ids.contains(&n_stale_path.id.as_str()));
        assert!(!map_ids.contains(&n_stale_sym.id.as_str()));
        assert!(map_ids.contains(&n_pinned_stale.id.as_str()));
        assert!(map_ids.contains(&n_useful.id.as_str()));
        assert!(map_ids.contains(&n_dormant_newer.id.as_str()));

        let pos_pinned = map_ids
            .iter()
            .position(|id| *id == n_pinned_stale.id)
            .unwrap();
        let pos_useful = map_ids.iter().position(|id| *id == n_useful.id).unwrap();
        let pos_dormant = map_ids
            .iter()
            .position(|id| *id == n_dormant_newer.id)
            .unwrap();
        assert!(pos_pinned < pos_useful);
        assert!(
            pos_useful < pos_dormant,
            "high hit_count note must rank before dormant zero-hit note: {map_ids:?}"
        );
    }

    #[test]
    fn test_v075_historical_reference_repos_do_not_suppress_primary_repo_detection() {
        let tmp = TempDirGuard::new("v075-multi-repo-ref-guard");
        let repo_dir = tmp.path.join("demo-bot");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        fs::write(
            repo_dir.join("src/main.ts"),
            "export const activeLoop = () => 1;\n",
        )
        .expect("write main.ts");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("demo-bot", &repo_dir.to_string_lossy())
            .expect("bind primary repo");

        // Primary repo + external reference repos + same-owner sibling sub-repos
        for rid in [
            "github.com/org/demo-bot",
            "github.com/thirdparty/ref-framework",
            "github.com/thirdparty/engine",
            "github.com/org/demo-adapter",
            "github.com/org/demo-assistant",
        ] {
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO project_identities (repo_identity, project, manual, updated_at)
                     VALUES (?1, 'demo-bot', 0, '2026-12-06 10:00:00')",
                    params![rid],
                )
                .expect("insert repo identity");
        }

        // 1. Primary repo note with missing unprefixed path & dead symbol MUST be isolated by bootstrap and path flagged in UI stale_anchors
        let n_dead = store
            .create_note(
                "demo-bot",
                "废弃 `legacyBackoffHandler` 调度",
                "# 废弃 `legacyBackoffHandler` 调度\n\n- 原实现在 `roles/legacy-worker.ts` 中调用 `legacyBackoffHandler`。\n",
            )
            .expect("create dead primary note");

        // 2. Sibling sub-repo notes mentioning demo-adapter or demo-assistant MUST remain exempted
        let n_adapter = store
            .create_note(
                "demo-bot",
                "demo-adapter 私有兼容",
                "# demo-adapter 私有兼容\n\n- 仅 `demo-adapter` 引擎加载 `mods/compat.js` 与 `adapterCustomHook`。\n",
            )
            .expect("create demo-adapter note");
        let n_sib = store
            .create_note(
                "demo-bot",
                "demo-assistant 联动脚本",
                "# demo-assistant 联动脚本\n\n- 辅助仓 `demo-assistant` 入口 `cli/sync.ts`。\n",
            )
            .expect("create sibling note");

        let report = store.get_rsi_health_report().expect("rsi report");
        let stale_dead = report
            .stale_anchors
            .iter()
            .find(|s| s.note_id == n_dead.id)
            .expect("primary note with dead path must appear in stale_anchors");
        // UI diagnostics only report deterministic missing relative paths (not unverified symbols)
        assert_eq!(
            stale_dead.missing_anchors,
            vec!["roles/legacy-worker.ts".to_string()],
            "expected missing relative path in {:?}",
            stale_dead.missing_anchors
        );
        assert!(
            !report.stale_anchors.iter().any(|s| s.note_id == n_adapter.id),
            "demo-adapter sibling sub-repo note must remain exempted"
        );
        assert!(
            !report.stale_anchors.iter().any(|s| s.note_id == n_sib.id),
            "sibling sub-repo note must remain exempted"
        );

        let pack = store
            .bootstrap_project(Some("demo-bot"), Some(&repo_dir.to_string_lossy()))
            .expect("bootstrap demo-bot");
        let map_ids: Vec<&str> = pack.note_map.iter().map(|n| n.note_id.as_str()).collect();
        assert!(
            !map_ids.contains(&n_dead.id.as_str()),
            "primary stale note must be isolated from bootstrap note_map"
        );
        assert!(map_ids.contains(&n_adapter.id.as_str()));
        assert!(map_ids.contains(&n_sib.id.as_str()));
    }

    #[test]
    fn test_rsi_diagnostics_persistence_o1_read_and_dynamic_invalidation() {
        let tmp = TempDirGuard::new("rsi-diagnostics-o1");
        let repo_dir = tmp.path.join("diag-app");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        let target_file = repo_dir.join("src/live_mod.ts");
        fs::write(&target_file, "export const liveMod = () => 1;\n").expect("write live_mod.ts");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("diag-app", &repo_dir.to_string_lossy())
            .expect("bind repo");

        let note = store
            .create_note(
                "diag-app",
                "核心模块约定",
                "# 核心模块约定\n\n- 入口位于 `src/live_mod.ts`，并且勿直接调用 `ghostSymOnlyInBackticks`。\n",
            )
            .expect("create note");

        // 1. First read initializes rsi_last_checked_at via refresh_rsi_diagnostics
        assert_eq!(store.get_setting("rsi_last_checked_at", "").unwrap(), "");
        let r0 = store.get_rsi_health_report().expect("initial health report");
        assert!(r0.stale_anchors.is_empty());
        assert!(!store.get_setting("rsi_last_checked_at", "").unwrap().is_empty());

        // 2. Delete file on disk AFTER snapshot -> immediate O(1) read still returns clean snapshot without scanning disk
        fs::remove_file(&target_file).expect("remove live_mod.ts");
        let r_cached = store.get_rsi_health_report().expect("cached O(1) read");
        assert!(
            r_cached.stale_anchors.is_empty(),
            "get_rsi_health_report must read persisted diagnostics in O(1) without rescanning disk"
        );

        // 3. Explicit incremental refresh detects the missing file (and never reports unverified backtick symbol!)
        let r_refreshed = store.refresh_rsi_diagnostics().expect("refresh diagnostics");
        assert_eq!(r_refreshed.stale_anchors.len(), 1);
        assert_eq!(
            r_refreshed.stale_anchors[0].missing_anchors,
            vec!["src/live_mod.ts".to_string()]
        );

        // 4. Pending proposal dynamically hides row in O(1) read; dismissing restores it in O(1) read
        let prop = store
            .submit_change(SubmitChangeInput {
                project: "diag-app".to_string(),
                kind: "修正".to_string(),
                title: "修复路径".to_string(),
                scene: "移除失效路径".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: Some("- 入口位于 `src/live_mod.ts`".to_string()),
                after_text: "- 入口已迁移".to_string(),
                trigger_hint: None,
                force_draft: None,
                source_clue_ids: None,
                summary_points: None,
                ..Default::default()
            })
            .expect("submit pending proposal")
            .proposal;
        assert!(store.get_rsi_health_report().unwrap().stale_anchors.is_empty());

        store.dismiss_proposal(&prop.id).expect("dismiss pending");
        assert_eq!(store.get_rsi_health_report().unwrap().stale_anchors.len(), 1);

        // 5. Updating note version dynamically invalidates stale diagnostic row on O(1) read
        store
            .save_note(
                &note.id,
                "核心模块约定",
                "# 核心模块约定\n\n- 已改用 `src/new_missing.ts`。\n",
                None,
            )
            .expect("save note bumps version");
        assert!(
            store.get_rsi_health_report().unwrap().stale_anchors.is_empty(),
            "version mismatch must invalidate old diagnostic row during O(1) read"
        );
        let r_rechecked = store.refresh_rsi_diagnostics().expect("recheck after note update");
        assert_eq!(r_rechecked.stale_anchors.len(), 1);
        assert_eq!(
            r_rechecked.stale_anchors[0].missing_anchors,
            vec!["src/new_missing.ts".to_string()]
        );
    }

    #[test]
    fn test_step2_reversible_proposal_mutations_pin_migrate_split_and_undo() {
        let base = std::env::temp_dir().join(format!(
            "sevo-store-step2-mutations-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let store = SevoStore::open(base.clone()).unwrap();

        // 1. Seed 4 pinned notes in "mut-app" (below < 5 autonomous pin cap)
        for idx in 1..=4 {
            let n = store
                .create_note(
                    "mut-app",
                    &format!("既有置顶{idx}"),
                    &format!("# 既有置顶{idx}\n\n- 核心底线 {idx}。\n"),
                )
                .unwrap();
            store.toggle_note_pin(&n.id, true).unwrap();
        }

        let target_pin_note = store
            .create_note(
                "mut-app",
                "环境变量前置检查",
                "# 环境变量前置检查\n\n- 本地构建前先核对 `SEVO_ENV`。\n",
            )
            .unwrap();
        assert!(!target_pin_note.pinned);

        // target_pinned == Some(true) with compact <= 420 body passes autonomous admission when < 5 pinned
        let pin_prop = store
            .submit_change(SubmitChangeInput {
                project: "mut-app".to_string(),
                kind: "修正".to_string(),
                title: "晋升置顶：环境变量前置检查".to_string(),
                scene: "目录已展示未点阅，升为置顶底线".to_string(),
                note_id: Some(target_pin_note.id.clone()),
                target_slug: None,
                before_text: Some(target_pin_note.content.clone()),
                after_text: "# 环境变量前置检查\n\n- 构建前务必先导出 `SEVO_ENV=local`。\n"
                    .to_string(),
                trigger_hint: Some("".to_string()),
                force_draft: Some(true),
                target_pinned: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        assert_eq!(pin_prop.target_pinned, Some(true));
        store
            .evaluate_autonomous_admission(&pin_prop)
            .expect("4 existing pinned + <= 420 chars must pass autonomous pin gate");

        store.approve_proposal(&pin_prop.id).unwrap();
        let pinned_after = store.read_note(&target_pin_note.id).unwrap();
        assert!(pinned_after.pinned);
        assert!(pinned_after.content.contains("SEVO_ENV=local"));

        // Overlong body (> 420 chars) for pinned promotion must be rejected by autonomous gate
        let mut overlong_pin = pin_prop.clone();
        overlong_pin.after_text = format!("# 超长置顶\n\n{}", "字".repeat(430));
        assert!(store.evaluate_autonomous_admission(&overlong_pin).is_err());

        // Undo pin proposal -> restores pinned = false and previous content
        store.undo_proposal(&pin_prop.id).unwrap();
        let pinned_undone = store.read_note(&target_pin_note.id).unwrap();
        assert!(!pinned_undone.pinned);
        assert!(pinned_undone.content.contains("核对 `SEVO_ENV`"));

        // Exceeding >= 5 pinned notes blocks another autonomous pin promotion
        let n5 = store
            .create_note("mut-app", "第五条置顶", "# 第五条置顶\n\n- 占位。\n")
            .unwrap();
        store.toggle_note_pin(&n5.id, true).unwrap();
        assert!(
            store.evaluate_autonomous_admission(&pin_prop).is_err(),
            "5 existing pinned notes must block autonomous target_pinned promotion"
        );

        // 2. Project migration (target_project: "通用" -> "mut-app") + lossless undo
        let migrate_note = store
            .create_note(
                "通用",
                "单项目误放规范",
                "# 单项目误放规范\n\n- 发布 mut-app 时先跑 check。\n",
            )
            .unwrap();
        store
            .update_note_trigger(&migrate_note.id, "任意开发时查阅")
            .unwrap();
        let old_path = store.read_note(&migrate_note.id).unwrap().file_path;

        let migrate_prop = store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "归位至 mut-app：单项目误放规范".to_string(),
                scene: "该规范仅适用 mut-app".to_string(),
                note_id: Some(migrate_note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "# 单项目误放规范\n\n- 修改 mut-app 发布配置前先跑校验。\n"
                    .to_string(),
                trigger_hint: Some("修改 mut-app 发布脚本前查阅".to_string()),
                force_draft: Some(true),
                target_project: Some("mut-app".to_string()),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        assert_eq!(migrate_prop.target_project, "mut-app");
        store.approve_proposal(&migrate_prop.id).unwrap();

        let moved_note = store.read_note(&migrate_note.id).unwrap();
        assert_eq!(moved_note.project, "mut-app");
        assert_eq!(moved_note.trigger_hint, "修改 mut-app 发布脚本前查阅");
        assert_ne!(moved_note.file_path, old_path);
        assert!(!std::path::Path::new(&old_path).exists());

        store.undo_proposal(&migrate_prop.id).unwrap();
        let restored_note = store.read_note(&migrate_note.id).unwrap();
        assert_eq!(restored_note.project, "通用");
        assert_eq!(restored_note.trigger_hint, "任意开发时查阅");
        assert!(restored_note.content.contains("发布 mut-app 时先跑 check"));
        assert!(std::path::Path::new(&restored_note.file_path).exists());

        // 3. Split polluted [通用] note -> create new project note -> undo deletes created split note
        let polluted_content = format!(
            "# 通用提交与部署规范\n\n- 通用：提交代码前确保无敏感密钥残留。\n- mut-app 专属：发布 mut-app 前必须执行 {}\n",
            "端到端测试校验".repeat(12)
        );
        let polluted = store
            .create_note("通用", "通用提交与部署规范", &polluted_content)
            .unwrap();
        let split_prop = store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "拆分污染：通用提交与部署规范".to_string(),
                scene: "将 mut-app 专属部署条款拆出通用层".to_string(),
                note_id: Some(polluted.id.clone()),
                target_slug: None,
                before_text: Some(polluted_content.clone()),
                after_text: "# 通用提交与部署规范\n\n- 提交代码前确保无敏感密钥残留。\n"
                    .to_string(),
                trigger_hint: Some("准备提交 Git 代码前查阅".to_string()),
                force_draft: Some(true),
                split_note: Some(crate::models::SplitNotePayload {
                    project: "mut-app".to_string(),
                    title: "mut-app 发布端到端门禁".to_string(),
                    trigger_hint: "发布 mut-app 版本前查阅".to_string(),
                    content: "# mut-app 发布端到端门禁\n\n- 发布 mut-app 前必须执行端到端测试校验。\n"
                        .to_string(),
                }),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        assert_eq!(split_prop.split_target_project, "mut-app");
        assert_eq!(split_prop.split_target_title, "mut-app 发布端到端门禁");

        store
            .evaluate_autonomous_admission(&split_prop)
            .expect("compact split proposal should pass autonomous gate");

        store.approve_proposal(&split_prop.id).unwrap();
        let cleaned_global = store.read_note(&polluted.id).unwrap();
        assert!(!cleaned_global.content.contains("端到端测试校验"));

        let notes_after_split = store
            .search_notes(None, Some("personal"), Some("mut-app"))
            .unwrap();
        let split_created = notes_after_split
            .iter()
            .find(|n| n.title == "mut-app 发布端到端门禁")
            .expect("split note must be created in target project");

        store.undo_proposal(&split_prop.id).unwrap();
        let reverted_global = store.read_note(&polluted.id).unwrap();
        assert_eq!(reverted_global.content, polluted_content);
        assert!(
            store.read_note(&split_created.id).is_err(),
            "undoing a split creation proposal must delete the newly created split note"
        );

        // Verify autonomous admission rejects overlong (> 750 chars) split payload
        let overlong_split_prop = store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "超长拆分待测".to_string(),
                scene: "测试超长拆分拦截".to_string(),
                note_id: Some(polluted.id.clone()),
                target_slug: None,
                before_text: Some(polluted_content.clone()),
                after_text: "# 通用提交与部署规范\n\n- 提交代码前确保无敏感密钥残留。\n"
                    .to_string(),
                trigger_hint: Some("准备提交 Git 代码前查阅".to_string()),
                force_draft: Some(true),
                split_note: Some(crate::models::SplitNotePayload {
                    project: "mut-app".to_string(),
                    title: "超长拆分目标".to_string(),
                    trigger_hint: "测试".to_string(),
                    content: format!("# 超长拆分目标\n\n{}", "超".repeat(760)),
                }),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        let err_split = store
            .evaluate_autonomous_admission(&overlong_split_prop)
            .expect_err("split payload > 750 chars must be rejected by autonomous gate");
        assert!(err_split.contains("750"), "err_split={err_split}");
        store.dismiss_proposal(&overlong_split_prop.id).unwrap();

        // 4. Split merge into EXISTING same-title note -> undo reverts merged note instead of deleting
        let existing_target = store
            .create_note(
                "mut-app",
                "mut-app 发布端到端门禁",
                "# mut-app 发布端到端门禁\n\n- 既有发版规则：核对版本号。\n",
            )
            .unwrap();
        let split_merge_prop = store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "合并拆分：通用提交与部署规范".to_string(),
                scene: "将新增部署规则并入同名既有笔记".to_string(),
                note_id: Some(polluted.id.clone()),
                target_slug: None,
                before_text: Some(polluted_content.clone()),
                after_text: "# 通用提交与部署规范\n\n- 提交代码前确保无敏感密钥残留。\n"
                    .to_string(),
                trigger_hint: Some("准备提交 Git 代码前查阅".to_string()),
                force_draft: Some(true),
                split_note: Some(crate::models::SplitNotePayload {
                    project: "mut-app".to_string(),
                    title: "mut-app 发布端到端门禁".to_string(),
                    trigger_hint: "发布 mut-app 版本前查阅".to_string(),
                    content: "# mut-app 发布端到端门禁\n\n- 补充规则：执行集成校验。\n".to_string(),
                }),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal(&split_merge_prop.id).unwrap();
        let merged_after = store.read_note(&existing_target.id).unwrap();
        assert!(merged_after.content.contains("既有发版规则"));
        assert!(merged_after.content.contains("执行集成校验"));

        store.undo_proposal(&split_merge_prop.id).unwrap();
        let reverted_target = store.read_note(&existing_target.id).unwrap();
        assert!(!reverted_target.content.contains("执行集成校验"));
        assert!(reverted_target.content.contains("既有发版规则"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_observation_window_promotion_after_three_sessions_with_watermarks() {
        let tmp = TempDirGuard::new("obs-window-promote");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let note = store
            .create_note(
                "sevo",
                "异步锁边界规范",
                "# 异步锁边界规范\n\n- 禁止跨 await 持锁。\n",
            )
            .unwrap();

        // Pre-apply session usage before proposal is applied must NOT count toward post-apply observation
        store
            .record_session_note_read("pre-session-1", "/repo/sevo", &note.id)
            .unwrap();
        store
            .record_session_note_pinned("pre-session-2", "/repo/sevo", &[note.id.clone()])
            .unwrap();

        // 1. Auto-applied proposal starts in `observing` with observed_sessions == 0
        let prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "补充异步锁超时约束".to_string(),
                scene: "实战踩坑补充".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "- 使用 try_lock 或作用域块提前释放锁。".to_string(),
                trigger_hint: Some("编写异步锁逻辑前查阅".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&prop.id, true).unwrap();

        let observing = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop.id)
            .unwrap();
        assert_eq!(observing.observation_status, "observing");
        assert_eq!(observing.observed_sessions, 0);

        // `expose` alone must NOT advance observed_sessions
        store
            .record_session_note_exposures("obs-expose-only", "/repo/sevo", &[note.id.clone()])
            .unwrap();
        let (sum0, cands0) = store.refresh_proposal_observations().unwrap();
        assert_eq!(sum0.verified_count, 0);
        assert_eq!(sum0.active_observing_count, 1);
        assert!(cands0.is_empty());

        // Session 1: both pinned and read in same session still count as 1 session
        store
            .record_session_note_pinned("obs-sess-1", "/repo/sevo", &[note.id.clone()])
            .unwrap();
        store
            .record_session_note_read("obs-sess-1", "/repo/sevo", &note.id)
            .unwrap();
        // Session 2: read
        store
            .record_session_note_read("obs-sess-2", "/repo/sevo", &note.id)
            .unwrap();
        let (sum2, _) = store.refresh_proposal_observations().unwrap();
        assert_eq!(sum2.verified_count, 0);
        assert_eq!(sum2.active_observing_count, 1);
        let p2 = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop.id)
            .unwrap();
        assert_eq!(p2.observation_status, "observing");
        assert_eq!(p2.observed_sessions, 2);

        // Session 3: pinned -> reaches OBSERVATION_TARGET_SESSIONS (3) -> promotes to `verified`
        store
            .record_session_note_pinned("obs-sess-3", "/repo/sevo", &[note.id.clone()])
            .unwrap();
        let (sum3, _) = store.refresh_proposal_observations().unwrap();
        assert_eq!(sum3.verified_count, 1);
        assert_eq!(sum3.active_observing_count, 0);
        let p3 = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop.id)
            .unwrap();
        assert_eq!(p3.observation_status, "verified");
        assert_eq!(p3.observed_sessions, 3);

        // 2. Manual approval leaves observation_status empty
        let manual_prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "手动采纳新增笔记".to_string(),
                scene: "测试人工采纳".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: "# 手动采纳新增笔记\n\n- 测试内容。\n".to_string(),
                trigger_hint: Some("测试场景前查阅".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal(&manual_prop.id).unwrap();
        let m_after = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == manual_prop.id)
            .unwrap();
        assert_eq!(m_after.observation_status, "");
    }

    #[test]
    fn test_observation_manual_edit_lock_prevents_overwrite_and_marks_superseded() {
        let tmp = TempDirGuard::new("obs-manual-lock");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. Note version lock: manual edit via save_note marks proposal superseded and refuses auto_rollback
        let note = store
            .create_note(
                "sevo",
                "版本锁测试笔记",
                "# 版本锁测试笔记\n\n- 原始基线。\n",
            )
            .unwrap();
        let prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "自动补丁".to_string(),
                scene: "自动修订测试".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "- 自动新增的条目。".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&prop.id, true).unwrap();

        let user_content = "# 版本锁测试笔记\n\n- 用户手动改写后的最终结论。\n";
        store
            .save_note(&note.id, "版本锁测试笔记", user_content, Some("人工手改"))
            .unwrap();

        // auto_rollback_proposal must refuse and mark superseded
        let rollback_err = store
            .auto_rollback_proposal(&prop.id, "尝试回退已手改笔记", None)
            .expect_err("manual edit must block auto rollback");
        assert!(rollback_err.contains("superseded"));
        let current_note = store.read_note(&note.id).unwrap();
        assert_eq!(current_note.content, user_content);
        let p_after = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop.id)
            .unwrap();
        assert_eq!(p_after.status, "approved");
        assert_eq!(p_after.observation_status, "superseded");

        // refresh_proposal_observations also transitions observing -> superseded on manual edit
        let note2 = store
            .create_note("sevo", "刷新锁测试", "# 刷新锁测试\n\n- 初始内容。\n")
            .unwrap();
        let prop2 = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "自动补丁2".to_string(),
                scene: "测试 refresh superseded".to_string(),
                note_id: Some(note2.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "- 自动条目2。".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&prop2.id, true).unwrap();
        store
            .save_note(
                &note2.id,
                "刷新锁测试",
                "# 刷新锁测试\n\n- 人工修改。\n",
                Some("人工编辑"),
            )
            .unwrap();
        let (sum, cands) = store.refresh_proposal_observations().unwrap();
        assert_eq!(sum.superseded_count, 1);
        assert!(cands.is_empty());
        let p2_after = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == prop2.id)
            .unwrap();
        assert_eq!(p2_after.observation_status, "superseded");

        // 2. Skill content hash lock: manual edit to SKILL.md marks superseded and blocks auto rollback
        let skill_prop = store
            .submit_skill_proposal(
                "obs-hash-lock-skill",
                "新增",
                "哈希锁测试 Skill",
                "工作流Skill",
                "测试 Skill 内容哈希锁",
                "",
                "---\nname: obs-hash-lock-skill\ndescription: \"测试 Skill 哈希锁\"\n---\n# Test\n\n1. Step one\n",
                "测试前运行",
                None,
                None,
            )
            .unwrap();
        store.approve_proposal_internal(&skill_prop.id, true).unwrap();
        let skill_md = tmp
            .path
            .join("sevo-data")
            .join("skills")
            .join("obs-hash-lock-skill")
            .join("SKILL.md");
        fs::write(
            &skill_md,
            "---\nname: obs-hash-lock-skill\ndescription: \"测试 Skill 哈希锁\"\n---\n# Test\n\n1. 人工修改步骤\n",
        )
        .unwrap();
        let skill_err = store
            .auto_rollback_proposal(&skill_prop.id, "尝试回退手改 Skill", None)
            .expect_err("manual SKILL.md edit must block auto rollback");
        assert!(skill_err.contains("superseded"));
        assert!(fs::read_to_string(&skill_md)
            .unwrap()
            .contains("人工修改步骤"));

        // 3. Split derivative note edited manually is preserved when rolling back primary note
        let polluted = store
            .create_note(
                "通用",
                "拆分衍生锁测试",
                "# 拆分衍生锁测试\n\n- 通用条款。\n- sevo 专属。\n",
            )
            .unwrap();
        let split_prop = store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "拆分衍生锁".to_string(),
                scene: "测试衍生笔记防误删".to_string(),
                note_id: Some(polluted.id.clone()),
                target_slug: None,
                before_text: Some("# 拆分衍生锁测试\n\n- 通用条款。\n- sevo 专属。\n".to_string()),
                after_text: "# 拆分衍生锁测试\n\n- 通用条款。\n".to_string(),
                trigger_hint: Some("准备开发前查阅".to_string()),
                force_draft: Some(true),
                split_note: Some(crate::models::SplitNotePayload {
                    project: "sevo".to_string(),
                    title: "sevo 衍生锁子笔记".to_string(),
                    trigger_hint: "开发 sevo 前查阅".to_string(),
                    content: "# sevo 衍生锁子笔记\n\n- sevo 专属。\n".to_string(),
                }),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store.approve_proposal_internal(&split_prop.id, true).unwrap();
        let split_note = store
            .search_notes(None, Some("personal"), Some("sevo"))
            .unwrap()
            .into_iter()
            .find(|n| n.title == "sevo 衍生锁子笔记")
            .unwrap();
        store
            .save_note(
                &split_note.id,
                "sevo 衍生锁子笔记",
                "# sevo 衍生锁子笔记\n\n- 用户手动扩写了该子笔记。\n",
                Some("用户编辑衍生笔记"),
            )
            .unwrap();
        let rolled = store
            .auto_rollback_proposal(&split_prop.id, "通用主笔记回退（含括号）", None)
            .unwrap();
        assert_eq!(rolled.observation_status, "auto_rolled_back");
        assert_eq!(rolled.rollback_reason, "通用主笔记回退 含括号");
        assert!(
            store.read_note(&split_note.id).is_ok(),
            "manually edited split derivative note must NOT be deleted on auto-rollback"
        );
    }

    #[test]
    fn test_auto_heal_fingerprint_retention_and_800_ring_cap() {
        let tmp = TempDirGuard::new("fp-retention-cap");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. 环形缓存上限提升至 800
        for idx in 0..805 {
            store.record_auto_heal_fingerprint(&format!("ring-fp-{idx}"));
        }
        assert!(!store.has_auto_heal_fingerprint("ring-fp-0"));
        assert!(!store.has_auto_heal_fingerprint("ring-fp-4"));
        assert!(store.has_auto_heal_fingerprint("ring-fp-5"));
        assert!(store.has_auto_heal_fingerprint("ring-fp-804"));

        // 2. 无关联线索的自愈提案生效后：保留 dupsrc、清理 stale/rec、顺延 global_scope/compact 版本指纹
        let note = store
            .create_note(
                "通用",
                "指纹顺延边界测试",
                "# 指纹顺延边界测试\n\n- 原始版本内容需要足够长以通过安全阈值校验。\n- 保留既有约束条款。\n",
            )
            .unwrap();
        assert_eq!(note.version, 1);

        let fp_dupsrc = format!("dupsrc:{}:1111:2222", note.id);
        let fp_stale = format!("stale:{}:src/missing.rs", note.id);
        let fp_rec = format!("rec:{}:clue-old", note.id);
        let fp_global_v1 = format!("global_scope:{}:v1", note.id);
        let fp_compact_v1 = format!("compact:{}:v1", note.id);
        for fp in [
            &fp_dupsrc,
            &fp_stale,
            &fp_rec,
            &fp_global_v1,
            &fp_compact_v1,
        ] {
            store.record_auto_heal_fingerprint(fp);
        }

        store
            .submit_change(SubmitChangeInput {
                project: "通用".to_string(),
                kind: "修正".to_string(),
                title: "自愈微调笔记".to_string(),
                scene: "无关联线索自愈更新".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some(note.content.clone()),
                after_text: "# 指纹顺延边界测试\n\n- 更新后版本内容保留既有约束条款并完成精炼。\n- 补充通用核对边界。\n".to_string(),
                trigger_hint: Some("核查通用约束边界时查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                ..Default::default()
            })
            .unwrap();

        let (applied, held) = store.process_autonomous_proposals().unwrap();
        assert_eq!((applied, held), (1, 0));
        let updated = store.read_note(&note.id).unwrap();
        assert_eq!(updated.version, 2);

        assert!(store.has_auto_heal_fingerprint(&fp_dupsrc));
        assert!(!store.has_auto_heal_fingerprint(&fp_stale));
        assert!(!store.has_auto_heal_fingerprint(&fp_rec));
        assert!(store.has_auto_heal_fingerprint(&format!("global_scope:{}:v2", note.id)));
        assert!(store.has_auto_heal_fingerprint(&format!("compact:{}:v2", note.id)));

        // 3. 人工 save_note 必须清理所有指纹
        store
            .save_note(&note.id, &updated.title, &updated.content, Some("人工保存"))
            .unwrap();
        assert!(!store.has_auto_heal_fingerprint(&fp_dupsrc));
        assert!(!store.has_auto_heal_fingerprint(&format!("global_scope:{}:v2", note.id)));
        assert!(!store.has_auto_heal_fingerprint(&format!("compact:{}:v2", note.id)));
    }

    #[test]
    fn test_automation_settings_legacy_scalar_migration_and_slot_sanitization() {
        let tmp = TempDirGuard::new("legacy-slot-migration");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. Legacy JSON with qualityEngineId / fastModel (same-engine lighter override)
        let legacy_json = serde_json::json!({
            "mode": "full_pipeline",
            "scanIntervalMins": 20,
            "autoSyncEnabled": true,
            "autoSyncIntervalMins": 15,
            "qualityEngineId": "kimi",
            "qualityModel": "kimi-k2",
            "qualityReasoningEffort": "high",
            "fastEngineId": "",
            "fastModel": "kimi-flash",
            "fastReasoningEffort": "low",
            "maxTriageBatchesPerRun": 4,
            "minCluesToCurate": 3,
            "maxCurateBatchesPerRun": 2,
            "maxPendingProposals": 10
        })
        .to_string();
        store
            .set_setting("automation_settings", &legacy_json)
            .expect("write legacy json");

        let migrated = store.get_automation_settings().expect("read migrated");
        assert_eq!(migrated.quality_slots.len(), 1);
        assert_eq!(migrated.quality_slots[0].engine_id, "kimi");
        assert_eq!(migrated.quality_slots[0].model, "kimi-k2");
        assert_eq!(migrated.quality_slots[0].reasoning_effort, "high");

        assert_eq!(migrated.fast_slots.len(), 1);
        assert_eq!(migrated.fast_slots[0].engine_id, "kimi");
        assert_eq!(migrated.fast_slots[0].model, "kimi-flash");
        assert_eq!(migrated.fast_slots[0].reasoning_effort, "low");

        // 2. Save normalizes, dedups, and caps to 3 slots without writing legacy scalar keys
        let mut to_save = migrated.clone();
        to_save.quality_slots = vec![
            crate::models::ModelSlotTarget {
                engine_id: " kimi ".to_string(),
                model: " kimi-k2 ".to_string(),
                reasoning_effort: "high".to_string(),
            },
            crate::models::ModelSlotTarget {
                engine_id: "".to_string(),
                model: "ignored".to_string(),
                reasoning_effort: String::new(),
            },
            crate::models::ModelSlotTarget {
                engine_id: "KIMI".to_string(),
                model: "kimi-k2".to_string(),
                reasoning_effort: "low".to_string(),
            },
            crate::models::ModelSlotTarget {
                engine_id: "deepseek".to_string(),
                model: "deepseek-chat".to_string(),
                reasoning_effort: "none".to_string(),
            },
            crate::models::ModelSlotTarget {
                engine_id: "ollama".to_string(),
                model: "qwen2.5".to_string(),
                reasoning_effort: String::new(),
            },
            crate::models::ModelSlotTarget {
                engine_id: "extra-4th".to_string(),
                model: "m4".to_string(),
                reasoning_effort: String::new(),
            },
        ];
        store.save_automation_settings(&to_save).unwrap();
        let raw_saved = store.get_setting("automation_settings", "").unwrap();
        assert!(!raw_saved.contains("qualityEngineId"));
        assert!(!raw_saved.contains("fastEngineId"));

        let reloaded = store.get_automation_settings().unwrap();
        assert_eq!(reloaded.quality_slots.len(), 3);
        assert_eq!(reloaded.quality_slots[0].engine_id, "kimi");
        assert_eq!(reloaded.quality_slots[1].engine_id, "deepseek");
        assert_eq!(reloaded.quality_slots[1].reasoning_effort, "off");
        assert_eq!(reloaded.quality_slots[2].engine_id, "ollama");

        // 3. set_default_curator_engine updates quality_slots[0].engine_id
        store.set_default_curator_engine("codex").unwrap();
        let after_default = store.get_automation_settings().unwrap();
        assert_eq!(after_default.quality_slots[0].engine_id, "codex");
        assert_eq!(after_default.quality_slots.len(), 3);
    }

    #[test]
    fn test_upsert_project_identity_skips_noop_update() {
        let tmp = TempDirGuard::new("identity-noop-skip");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let inserted = store
            .upsert_project_identity(
                "github.com/acme/sevo-demo",
                "sevo-demo",
                true,
                Some("2025-01-01 00:00:00"),
            )
            .expect("initial insert");
        assert!(inserted);

        let before_ts: String = store
            .conn
            .query_row(
                "SELECT updated_at FROM project_identities WHERE repo_identity = 'github.com/acme/sevo-demo'",
                [],
                |row| row.get(0),
            )
            .expect("query initial updated_at");
        assert_eq!(before_ts, "2025-01-01 00:00:00");

        // Re-upserting identical (repo_identity, project, manual) with updated_at = None
        // uses now_str() > before_ts, yet must NOT perform a pointless WAL write.
        let changed = store
            .upsert_project_identity("github.com/acme/sevo-demo", "sevo-demo", true, None)
            .expect("second identical upsert");
        assert!(!changed);

        let after_ts: String = store
            .conn
            .query_row(
                "SELECT updated_at FROM project_identities WHERE repo_identity = 'github.com/acme/sevo-demo'",
                [],
                |row| row.get(0),
            )
            .expect("query after updated_at");
        assert_eq!(after_ts, "2025-01-01 00:00:00");

        // Changing project or manual with newer timestamp still updates normally
        let updated = store
            .upsert_project_identity("github.com/acme/sevo-demo", "sevo-renamed", true, None)
            .expect("project rename upsert");
        assert!(updated);
        let renamed_proj: String = store
            .conn
            .query_row(
                "SELECT project FROM project_identities WHERE repo_identity = 'github.com/acme/sevo-demo'",
                [],
                |row| row.get(0),
            )
            .expect("query renamed project");
        assert_eq!(renamed_proj, "sevo-renamed");
    }

    #[test]
    fn test_sevo_store_open_idempotent_and_rebuilds_after_db_delete() {
        let tmp = TempDirGuard::new("store-open-idempotent");
        let data_dir = tmp.path.join("sevo-data");

        let store1 = SevoStore::open(data_dir.clone()).expect("first open");
        let note = store1
            .create_note("sevo", "幂等打开测试", "# 幂等打开测试\n\n- 验证多次打开与删库重建。\n")
            .expect("create note");
        drop(store1);

        // Second open on same path skips full schema re-init and still reads/writes cleanly
        let store2 = SevoStore::open(data_dir.clone()).expect("second open");
        let loaded = store2.read_note(&note.id).expect("read note after reopen");
        assert_eq!(loaded.title, "幂等打开测试");
        drop(store2);

        // Delete sevo.db (and WAL/SHM sidecars if any) and reopen: must recreate schema & tables
        let db_path = data_dir.join("sevo.db");
        let _ = fs::remove_file(&db_path);
        let _ = fs::remove_file(data_dir.join("sevo.db-wal"));
        let _ = fs::remove_file(data_dir.join("sevo.db-shm"));
        assert!(!db_path.exists());

        let store3 = SevoStore::open(data_dir.clone()).expect("reopen after db delete");
        let tables_count: i64 = store3
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'notes'",
                [],
                |row| row.get(0),
            )
            .expect("check notes table exists");
        assert_eq!(tables_count, 1);
        let ov = store3.get_overview().expect("overview on rebuilt db");
        assert_eq!(ov.personal_note_count, 0);
    }

    #[test]
    fn test_evaluate_autonomous_admission_chronological_freshness_guards() {
        let tmp = TempDirGuard::new("admission-freshness-guards");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let now = Local::now();

        let target_note = store
            .create_note(
                "sevo",
                "部署校验规范",
                "# 部署校验规范\n\n- 现行规则：统一执行 pnpm build 与 cargo test。\n",
            )
            .expect("create target note");

        // 1. Guardrail A: source clue occurred 1 day earlier than note.updated_at -> intercepted!
        let old_clue_ts = (now - chrono::Duration::days(1))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_clue = store
            .insert_collected_clue(
                "codex",
                Some("sess-old-1"),
                None,
                "sevo",
                "踩坑排障",
                "旧版部署命令",
                "旧历史会话建议回退到旧脚本",
                &["scripts/deploy.sh".to_string()],
                "old deploy command",
                Some(&old_clue_ts),
            )
            .unwrap()
            .unwrap();
        assert_eq!(old_clue.occurred_at, old_clue_ts);

        let prop_old_overwrite = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "用旧线索修改部署校验规范".to_string(),
                scene: "测试旧线索覆盖新笔记拦截".to_string(),
                note_id: Some(target_note.id.clone()),
                target_slug: None,
                before_text: Some(target_note.content.clone()),
                after_text: "# 部署校验规范\n\n- 旧规则：跳过测试直接构建。\n".to_string(),
                trigger_hint: Some("修改部署流程前查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![old_clue.id.clone()]),
                ..Default::default()
            })
            .expect("submit old overwrite proposal")
            .proposal;

        let err_a = store
            .evaluate_autonomous_admission(&prop_old_overwrite)
            .expect_err("older clue must NOT overwrite newer note automatically");
        assert!(err_a.contains("来源线索发生时间早于目标笔记更新时间"), "err_a={err_a}");

        // 2. Guardrail B: all source clues are >= 14 days old external memory (zcode_memory) -> intercepted!
        let stale_mem_ts = (now - chrono::Duration::days(15))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let stale_mem_clue = store
            .insert_memory_clue(
                "zcode_memory",
                "memhash:stale-15d-demo",
                None,
                "sevo",
                "外部记忆",
                "ZCode 记忆：陈年打包约定",
                "15 天前写入的外部记忆卡片",
                &["package.json".to_string()],
                "15d old zcode memory",
                Some(&stale_mem_ts),
            )
            .unwrap()
            .unwrap();
        assert_eq!(stale_mem_clue.occurred_at, stale_mem_ts);

        let prop_stale_mem = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "陈年外部记忆沉淀".to_string(),
                scene: "测试超过 14 天外部记忆拦截".to_string(),
                note_id: None,
                target_slug: Some("stale-mem-note".to_string()),
                before_text: None,
                after_text: "# 陈年外部记忆\n\n- 15 天前记录的临时配置。\n".to_string(),
                trigger_hint: Some("读取旧外部记忆时查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![stale_mem_clue.id.clone()]),
                ..Default::default()
            })
            .expect("submit stale memory proposal")
            .proposal;

        let err_b = store
            .evaluate_autonomous_admission(&prop_stale_mem)
            .expect_err("15d old zcode_memory clue must be held for manual review");
        assert!(err_b.contains("超过 14 天的历史外部记忆"), "err_b={err_b}");

        // 3. Normal fresh clue (occurred_at newer than note.updated_at) -> allowed!
        let fresh_clue_ts = (now + chrono::Duration::minutes(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let fresh_clue = store
            .insert_collected_clue(
                "claude",
                Some("sess-fresh-1"),
                None,
                "sevo",
                "用户纠正",
                "补充发布校验步骤",
                "新增 cargo check --bins 校验要求",
                &["src-tauri/Cargo.toml".to_string()],
                "cargo check --bins",
                Some(&fresh_clue_ts),
            )
            .unwrap()
            .unwrap();

        let prop_fresh = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "补充最新校验步骤".to_string(),
                scene: "新线索正常修订应放行".to_string(),
                note_id: Some(target_note.id.clone()),
                target_slug: None,
                before_text: Some(target_note.content.clone()),
                after_text: "# 部署校验规范\n\n- 现行规则：统一执行 pnpm build、cargo check --bins 与 cargo test。\n".to_string(),
                trigger_hint: Some("发版前校验时查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: Some(vec![fresh_clue.id.clone()]),
                ..Default::default()
            })
            .expect("submit fresh proposal")
            .proposal;

        store
            .evaluate_autonomous_admission(&prop_fresh)
            .expect("fresh clue revision must pass autonomous admission");
    }

    #[test]
    fn test_apply_text_patch_normalization_and_uniqueness_guard() {
        // 1. Windows \r\n content matches \n before_text
        let win_content = "# 标题\r\n\r\n第一行 alpha\r\n第二行 beta\r\n";
        let unix_before = "第一行 alpha\n第二行 beta\n";
        let unix_after = "第一行 alpha-new\n第二行 beta-new\n";
        assert!(can_apply_text_patch(win_content, unix_before));
        let patched_win = apply_text_patch(win_content, unix_before, unix_after)
            .expect("CRLF content should match LF before_text");
        assert_eq!(
            patched_win,
            "# 标题\n\n第一行 alpha-new\n第二行 beta-new\n"
        );

        // 2. Trailing whitespace difference with unique consecutive line match succeeds
        let ws_content = "# 标题\n\n- 条目一   \n- 条目二\t \n- 条目三\n";
        let clean_before = "- 条目一\n- 条目二\n";
        let clean_after = "- 条目一已修订\n- 条目二已修订\n";
        assert!(can_apply_text_patch(ws_content, clean_before));
        let patched_ws = apply_text_patch(ws_content, clean_before, clean_after)
            .expect("trailing whitespace difference should match uniquely");
        assert_eq!(
            patched_ws,
            "# 标题\n\n- 条目一已修订\n- 条目二已修订\n- 条目三\n"
        );

        // 3. Multiple matches after trailing whitespace normalization -> reject with ERR_PATCH_TARGET_DRIFT
        let dup_content = "# 标题\n\n- 重复条目   \n中间间隔\n- 重复条目\t\n";
        let dup_before = "- 重复条目\n";
        let dup_err = apply_text_patch(dup_content, dup_before, "- 新条目\n")
            .expect_err("non-unique trailing-ws match must be rejected");
        assert_eq!(dup_err, ERR_PATCH_TARGET_DRIFT);
        assert!(!can_apply_text_patch(dup_content, dup_before));

        // 4. Genuine content drift -> ERR_PATCH_TARGET_DRIFT
        let drift_err = apply_text_patch("# 标题\n\n全新内容\n", "已不存在的旧片段", "新片段")
            .expect_err("drifted content must return ERR_PATCH_TARGET_DRIFT");
        assert_eq!(drift_err, ERR_PATCH_TARGET_DRIFT);
        assert!(!can_apply_text_patch("# 标题\n\n全新内容\n", "已不存在的旧片段"));
        assert!(can_apply_text_patch("# 标题\n\n全新内容\n", ""));
    }

    #[test]
    fn test_approve_proposal_requeues_stale_sibling_clues_and_keeps_append() {
        let tmp = TempDirGuard::new("approve-requeue-clues");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let note = store
            .create_note(
                "sevo",
                "线索回炉测试",
                "# 线索回炉测试\n\n旧规则 alpha。\n保留段落 beta。\n",
            )
            .expect("create note");

        let clue = store
            .insert_collected_clue(
                "claude",
                Some("sess-requeue-1"),
                None,
                "sevo",
                "用户纠正",
                "待回炉的高价值线索",
                "总结 alpha2 的新细节",
                &[],
                "alpha",
                None,
            )
            .unwrap()
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE clues SET triage_status = 'keep', triage_priority = 9 WHERE id = ?1",
                params![clue.id],
            )
            .unwrap();

        let prop_a = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "提案A".to_string(),
                scene: "先采纳提案A".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some("旧规则 alpha。".to_string()),
                after_text: "新规则 alphaA。".to_string(),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;

        // Insert sibling pending proposals targeting the same note (e.g. legacy drafts)
        let prop_b_id = "prop-sibling-clue".to_string();
        let prop_append_id = "prop-sibling-append".to_string();
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES
                 (?1, '修正', '提案B（关联线索）', 'sevo', ?3, '', '同样修改旧规则 alpha', '旧规则 alpha。', '新规则 alphaB。', '', '', 'pending', '2026-12-08 09:01:00'),
                 (?2, '修正', '纯追加提案C', 'sevo', ?3, '', '末尾追加条目', '', '- 新增尾部条目 gamma。', '', '', 'pending', '2026-12-08 09:02:00')",
                params![prop_b_id, prop_append_id, note.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE clues SET status = 'curated', proposal_id = ?1 WHERE id = ?2",
                params![prop_b_id, clue.id],
            )
            .unwrap();

        store.approve_proposal(&prop_a.id).expect("approve prop_a");

        // prop_b is deleted, and its linked clue is requeued with triage metadata preserved
        let pending_ids: Vec<String> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .map(|p| p.id)
            .collect();
        assert!(!pending_ids.contains(&prop_b_id));
        assert!(
            pending_ids.contains(&prop_append_id),
            "pure-append sibling proposal must remain pending"
        );

        let requeued_clue = store.get_clue(&clue.id).expect("get clue");
        assert_eq!(requeued_clue.status, "pending");
        assert_eq!(requeued_clue.proposal_id, None);
        assert_eq!(requeued_clue.triage_status, "keep");
        assert_eq!(requeued_clue.triage_priority, 9);
    }

    #[test]
    fn test_reconcile_drifted_proposals_on_sync_save_and_autonomous_hold() {
        let tmp = TempDirGuard::new("reconcile-sync-save-auto");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. apply_personal_sync_snapshot fast-forward requeues clue-linked drifted proposal,
        //    and keeps unlinked drifted proposal for user-side model merge.
        let note_sync = store
            .create_note("sevo", "同步测试笔记", "# 同步测试笔记\n\n旧版本内容 v1。\n")
            .expect("create sync note");
        let clue_sync = store
            .insert_collected_clue(
                "claude",
                Some("sess-sync-requeue"),
                None,
                "sevo",
                "非显然根因",
                "同步前线索",
                "同步前摘要",
                &[],
                "v1",
                None,
            )
            .unwrap()
            .unwrap();
        let prop_sync_linked = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "有关联线索的旧提案".to_string(),
                scene: "同步前提出".to_string(),
                note_id: Some(note_sync.id.clone()),
                before_text: Some("旧版本内容 v1。".to_string()),
                after_text: "旧提案改写 v1b。".to_string(),
                force_draft: Some(true),
                source_clue_ids: Some(vec![clue_sync.id.clone()]),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        let prop_sync_unlinked_id = "prop-sync-unlinked-test".to_string();
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, trigger_hint, status, created_at)
                 VALUES (?1, '修正', '无线索的旧提案', 'sevo', ?2, '', '同步前手工提出', '旧版本内容 v1。', '无线索改写 v1c。', '', '', 'pending', '2026-12-08 09:50:00')",
                params![prop_sync_unlinked_id, note_sync.id],
            )
            .unwrap();

        let remote_content = "# 同步测试笔记\n\n远端快进内容 v2。\n";
        let snap = PersonalSyncSnapshot {
            device_name: "PeerMac".to_string(),
            notes: vec![PersonalSyncNote {
                project: note_sync.project.clone(),
                slug: note_sync.slug.clone(),
                title: note_sync.title.clone(),
                content: remote_content.to_string(),
                content_hash: content_hash(remote_content),
                trigger_hint: note_sync.trigger_hint.clone(),
                pinned: note_sync.pinned,
                version: note_sync.version + 1,
                updated_at: "2026-12-08 10:00:00".to_string(),
                revision_hashes: vec![content_hash(&note_sync.content)],
                lifecycle: "long_term".to_string(),
                status: "active".to_string(),
            }],
            deleted_notes: vec![],
            project_identities: vec![],
        };
        store
            .apply_personal_sync_snapshot("PeerMac", &snap)
            .expect("apply sync fast-forward");

        let clue_sync_after = store.get_clue(&clue_sync.id).unwrap();
        assert_eq!(clue_sync_after.status, "pending");
        assert_eq!(clue_sync_after.proposal_id, None);
        let pending_after_sync: Vec<String> = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == "pending")
            .map(|p| p.id)
            .collect();
        assert!(!pending_after_sync.contains(&prop_sync_linked.id));
        assert!(pending_after_sync.contains(&prop_sync_unlinked_id));

        // 2. save_note requeues clue-linked drifted proposal
        let note_save = store
            .create_note("sevo", "手改测试笔记", "# 手改测试笔记\n\n初始片段 old_seg。\n")
            .expect("create save note");
        let clue_save = store
            .insert_collected_clue(
                "claude",
                Some("sess-save-requeue"),
                None,
                "sevo",
                "用户纠正",
                "手改前线索",
                "手改前摘要",
                &[],
                "old_seg",
                None,
            )
            .unwrap()
            .unwrap();
        let prop_save_linked = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "手改前提案".to_string(),
                scene: "手改前提出".to_string(),
                note_id: Some(note_save.id.clone()),
                before_text: Some("初始片段 old_seg。".to_string()),
                after_text: "提案片段 new_seg。".to_string(),
                force_draft: Some(true),
                source_clue_ids: Some(vec![clue_save.id.clone()]),
                ..Default::default()
            })
            .unwrap()
            .proposal;
        store
            .save_note(
                &note_save.id,
                &note_save.title,
                "# 手改测试笔记\n\n已被人工重写为 manual_seg。\n",
                Some("人工重写"),
            )
            .expect("save_note");
        let clue_save_after = store.get_clue(&clue_save.id).unwrap();
        assert_eq!(clue_save_after.status, "pending");
        assert_eq!(clue_save_after.proposal_id, None);
        assert!(store.get_proposal(&prop_save_linked.id).is_err());

        // 3. process_autonomous_proposals encountering patch drift on clue-linked proposal
        //    requeues clue and deletes stale proposal instead of holding gate_hold_reason
        let note_auto = store
            .create_note("sevo", "全自动回炉笔记", "# 全自动回炉笔记\n\n现行片段 cur_seg。\n")
            .expect("create auto note");
        let clue_auto = store
            .insert_collected_clue(
                "claude",
                Some("sess-auto-requeue"),
                None,
                "sevo",
                "用户纠正",
                "全自动回炉线索",
                "全自动回炉摘要",
                &[],
                "cur_seg",
                None,
            )
            .unwrap()
            .unwrap();
        let prop_auto_drifted = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "全自动漂移提案".to_string(),
                scene: "直接注入漂移旧片段".to_string(),
                note_id: Some(note_auto.id.clone()),
                before_text: Some("早就过时的片段 missing_seg。".to_string()),
                after_text: "新片段 auto_seg。".to_string(),
                force_draft: Some(true),
                source_clue_ids: Some(vec![clue_auto.id.clone()]),
                ..Default::default()
            })
            .unwrap()
            .proposal;

        // Clear unlinked prop_sync_unlinked_id before counting autonomous result
        let _ = store.dismiss_proposal(&prop_sync_unlinked_id);
        let (applied, held) = store
            .process_autonomous_proposals()
            .expect("process_autonomous_proposals");
        assert_eq!((applied, held), (0, 0), "drifted clue-linked proposal must requeue, not hold");
        assert!(store.get_proposal(&prop_auto_drifted.id).is_err());
        let clue_auto_after = store.get_clue(&clue_auto.id).unwrap();
        assert_eq!(clue_auto_after.status, "pending");
        assert_eq!(clue_auto_after.proposal_id, None);
    }

    #[test]
    fn test_rebase_and_approve_proposal_and_undo_and_concurrency_guard() {
        let tmp = TempDirGuard::new("rebase-approve-undo");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let note = store
            .create_note(
                "sevo",
                "融合采纳测试",
                "# 融合采纳测试\n\n- 原始条目 A：使用 cargo test。\n",
            )
            .expect("create note");

        let prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "补充 cargo check --bins".to_string(),
                scene: "基于原始条目 A 补充门禁".to_string(),
                note_id: Some(note.id.clone()),
                before_text: Some("- 原始条目 A：使用 cargo test。".to_string()),
                after_text: "- 原始条目 A：使用 cargo test 与 cargo check --bins。".to_string(),
                force_draft: Some(true),
                ..Default::default()
            })
            .unwrap()
            .proposal;

        // Note gets edited concurrently so prop's before_text drifts
        let latest_content = "# 融合采纳测试\n\n- 最新条目 A：使用 pnpm build 与 cargo test。\n";
        store
            .save_note(&note.id, &note.title, latest_content, Some("先行更新"))
            .expect("update note");

        let err = store
            .approve_proposal(&prop.id)
            .expect_err("direct approve should fail with ERR_PATCH_TARGET_DRIFT");
        assert_eq!(err, ERR_PATCH_TARGET_DRIFT);

        // Concurrency guard rejects stale expected_latest_content
        let merged_content = "# 融合采纳测试\n\n- 最新条目 A：使用 pnpm build、cargo test 与 cargo check --bins。\n";
        let concurrency_err = store
            .rebase_and_approve_proposal(&prop.id, "# 融合采纳测试\n\n已过期快照\n", merged_content)
            .expect_err("stale expected_latest_content must be rejected");
        assert!(concurrency_err.contains("再次变化"), "err={concurrency_err}");

        // Valid expected_latest_content succeeds and sets rebased_with_model = true
        let approved = store
            .rebase_and_approve_proposal(&prop.id, latest_content, merged_content)
            .expect("rebase_and_approve_proposal should succeed");
        assert!(approved.rebased_with_model);
        assert_eq!(approved.proposal.status, "approved");
        assert_eq!(approved.updated_note.content, merged_content);

        // Undo restores accurately to latest_content (before merge, not pre-drift v1)
        store.undo_proposal(&prop.id).expect("undo rebased proposal");
        let restored = store.read_note(&note.id).expect("read restored note");
        assert_eq!(restored.content, latest_content);
    }

    #[test]
    fn test_purge_ephemeral_probe_usage_on_open_idempotent_and_preserves_hit_count() {
        let tmp = TempDirGuard::new("purge-probe-usage");
        let data_dir = tmp.path.join("sevo-data");

        let (unpinned_id, pinned_id) = {
            let store = SevoStore::open(data_dir.clone()).expect("open store");
            let unpinned = store
                .create_note("通用", "探针自净测试笔记", "# 探针自净测试笔记\n\n正文内容。\n")
                .expect("create unpinned");
            let pinned = store
                .create_note("通用", "置顶测试笔记", "# 置顶测试笔记\n\n置顶正文。\n")
                .expect("create pinned");
            store
                .toggle_note_pin(&pinned.id, true)
                .expect("pin note");

            // 1 real exposure + 2 real reads
            assert_eq!(
                store
                    .record_session_note_exposures(
                        "real-sess-1",
                        "/ws/real-project",
                        &[unpinned.id.clone()]
                    )
                    .unwrap(),
                1
            );
            assert!(store
                .record_session_note_read("real-sess-1", "/ws/real-project", &unpinned.id)
                .unwrap());
            assert!(store
                .record_session_note_read("real-sess-2", "/ws/real-project", &unpinned.id)
                .unwrap());
            assert!(store
                .record_session_note_read("real-sess-1", "/ws/real-project", &pinned.id)
                .unwrap());

            // Simulate historical dirty probe rows bypassing the new guard (before upgrade)
            let now = now_str();
            store
                .conn
                .execute(
                    "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'expose', ?3, ?4)",
                    params![
                        "probe-win-1",
                        &unpinned.id,
                        r"C:\Users\zkl23\AppData\Local\Temp\tspace-quota-rx2les2x",
                        &now
                    ],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'expose', ?3, ?4)",
                    params![
                        "probe-mac-2",
                        &unpinned.id,
                        "/tmp/tspace-quota-xyz123",
                        &now
                    ],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'pinned', ?3, ?4)",
                    params![
                        "probe-win-1",
                        &pinned.id,
                        r"C:\Users\zkl23\AppData\Local\Temp\tspace-quota-rx2les2x",
                        &now
                    ],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                     VALUES (?1, ?2, 'read', ?3, ?4)",
                    params![
                        "probe-win-read",
                        &unpinned.id,
                        "/tmp/tspace-quota-read",
                        &now
                    ],
                )
                .unwrap();
            // Inflate exposed_count by 2 to match the 2 dirty expose rows (1 + 2 = 3)
            store
                .conn
                .execute(
                    "UPDATE notes SET exposed_count = exposed_count + 2 WHERE id = ?1",
                    params![&unpinned.id],
                )
                .unwrap();
            assert_eq!(store.read_note(&unpinned.id).unwrap().exposed_count, 3);
            assert_eq!(store.read_note(&unpinned.id).unwrap().hit_count, 2);

            (unpinned.id, pinned.id)
        };

        // Re-open store: purge_ephemeral_probe_usage must run automatically
        let reopened = SevoStore::open(data_dir.clone()).expect("reopen store");
        let u_after = reopened.read_note(&unpinned_id).unwrap();
        let p_after = reopened.read_note(&pinned_id).unwrap();
        assert_eq!(u_after.exposed_count, 1, "2 dirty probe exposures must be deducted");
        assert_eq!(u_after.hit_count, 2, "hit_count must NEVER be altered by probe purge");
        assert_eq!(p_after.hit_count, 1, "pinned hit_count must remain untouched");

        let remaining_probe_rows: i64 = reopened
            .conn
            .query_row(
                "SELECT COUNT(*) FROM note_session_usage WHERE LOWER(REPLACE(cwd, '\\', '/')) LIKE '%tspace-quota-%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_probe_rows, 0);
        let remaining_real_rows: i64 = reopened
            .conn
            .query_row(
                "SELECT COUNT(*) FROM note_session_usage WHERE session_id LIKE 'real-sess-%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_real_rows, 4);

        // Second open is strictly idempotent (zero changes)
        drop(reopened);
        let reopened2 = SevoStore::open(data_dir).expect("reopen store 2nd time");
        assert_eq!(reopened2.purge_ephemeral_probe_usage().unwrap(), 0);
        assert_eq!(reopened2.read_note(&unpinned_id).unwrap().exposed_count, 1);
        assert_eq!(reopened2.read_note(&unpinned_id).unwrap().hit_count, 2);
    }

    #[test]
    fn test_reconcile_session_note_evidence_claim_and_backfill_exposures_and_reads() {
        let tmp = TempDirGuard::new("reconcile-evidence");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let cwd = "/ws/sevo-reconcile";
        let n_read = store
            .create_note("sevo", "点阅认领测试", "# 点阅认领测试\n\n内容 A。\n")
            .expect("create n_read");
        let n_expose = store
            .create_note("sevo", "曝光认领测试", "# 曝光认领测试\n\n内容 B。\n")
            .expect("create n_expose");
        let n_pinned = store
            .create_note("sevo", "置顶不计曝光", "# 置顶不计曝光\n\n内容 C。\n")
            .expect("create n_pinned");
        store
            .toggle_note_pin(&n_pinned.id, true)
            .expect("pin");

        // Real-time MCP records under synthetic mcp-* session
        assert!(store
            .record_session_note_read("mcp-999", cwd, &n_read.id)
            .unwrap());
        assert_eq!(
            store
                .record_session_note_exposures("mcp-999", cwd, &[n_expose.id.clone()])
                .unwrap(),
            1
        );
        assert_eq!(store.read_note(&n_read.id).unwrap().hit_count, 1);
        assert_eq!(store.read_note(&n_expose.id).unwrap().exposed_count, 1);

        let now_ms = Local::now().timestamp_millis();
        let stat = store
            .reconcile_session_note_evidence(
                "real-session-42",
                cwd,
                &SessionNoteEvidenceInput {
                    exposed_via_mcp_ids: vec![n_expose.id.clone(), n_pinned.id.clone()],
                    read_via_mcp_ids: vec![n_read.id.clone()],
                    // Same note also read directly from disk in same session must NOT double-count
                    read_file_paths: vec![n_read.file_path.clone()],
                },
                Some(now_ms),
            )
            .expect("reconcile");
        assert_eq!(stat.claimed_mcp_reads, 1);
        assert_eq!(stat.backfilled_reads, 0);
        assert_eq!(stat.claimed_mcp_exposures, 1);
        assert_eq!(stat.backfilled_exposures, 0);
        assert_eq!(store.read_note(&n_read.id).unwrap().hit_count, 1);
        assert_eq!(store.read_note(&n_expose.id).unwrap().exposed_count, 1);
        assert_eq!(store.read_note(&n_pinned.id).unwrap().exposed_count, 0);

        // Verify ownership moved from mcp-999 to real-session-42
        let mcp_left: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM note_session_usage WHERE session_id = 'mcp-999'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mcp_left, 0);
        let contacts = store.lookup_session_note_contacts(Some("real-session-42"), Some(cwd));
        assert!(contacts.read_ids.contains(&n_read.id));
        assert!(contacts.exposed_unread_ids.contains(&n_expose.id));
    }

    #[test]
    fn test_automation_run_log_steps_persistence_and_compaction() {
        let tmp = TempDirGuard::new("run-log-steps-compact");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let long_cjk_title = "中文标题测试🚀".repeat(20); // > 80 chars, multi-byte UTF-8
        let long_cjk_detail = "排障根因详细说明🔥".repeat(30); // > 160 chars
        let long_cjk_project = "超长项目名称边界🧪".repeat(10); // > 40 chars
        let long_hint = "参考既有笔记与上下文摘要💡".repeat(15); // > 100 chars

        let many_items: Vec<RunStepItem> = (0..25)
            .map(|idx| RunStepItem {
                action: "保留".to_string(),
                tone: "good".to_string(),
                title: format!("{idx}-{long_cjk_title}"),
                detail: long_cjk_detail.clone(),
                project: long_cjk_project.clone(),
            })
            .collect();
        let many_hints: Vec<String> = (0..9)
            .map(|idx| format!("hint-{idx}-{long_hint}"))
            .collect();

        let rich_step = RunPipelineStep {
            stage: "curate".to_string(),
            title: "主力模型提炼与合并".to_string(),
            status: "ok".to_string(),
            duration_ms: 2345,
            engine_used: "claude (sonnet-4)".to_string(),
            switched_from: "codex (gpt-5)".to_string(),
            summary: "提炼 8 条线索 · 产出 3 项变更".to_string(),
            context_hints: many_hints,
            items: many_items,
        };

        let make_log = |id: &str, step: RunPipelineStep| AutomationRunLog {
            id: id.to_string(),
            started_at: "2026-12-09 10:00:00".to_string(),
            finished_at: "2026-12-09 10:00:05".to_string(),
            trigger: "auto".to_string(),
            ok: true,
            summary: "自主生效 2 项".to_string(),
            scanned_added: 3,
            triaged_kept: 2,
            triaged_dismissed: 1,
            proposals_created: 2,
            auto_applied_count: 2,
            gate_held_count: 0,
            fast_engine_used: "codex (mini)".to_string(),
            quality_engine_used: "claude (sonnet-4)".to_string(),
            error: String::new(),
            steps: vec![step],
        };

        // 1. Persist roundtrip + UTF-8 safe truncation + >20 items fold into 21st summary item
        store
            .append_automation_run_log(make_log("run-rich", rich_step.clone()))
            .expect("append rich log");
        let loaded = store.list_automation_run_logs().expect("list logs");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].steps.len(), 1);
        let step = &loaded[0].steps[0];
        assert_eq!(step.stage, "curate");
        assert_eq!(step.duration_ms, 2345);
        assert_eq!(step.switched_from, "codex (gpt-5)");
        assert_eq!(step.context_hints.len(), 6);
        for h in &step.context_hints {
            assert!(h.chars().count() <= 100);
            assert!(h.ends_with('…'));
        }
        assert_eq!(step.items.len(), 21);
        for item in &step.items[..20] {
            assert!(item.title.chars().count() <= 80);
            assert!(item.detail.chars().count() <= 160);
            assert!(item.project.chars().count() <= 40);
            assert!(item.title.ends_with('…'));
        }
        assert_eq!(step.items[20].action, "汇总");
        assert_eq!(step.items[20].tone, "neutral");
        assert_eq!(step.items[20].title, "另有 5 项已折叠");

        // 2. Old logs beyond top 30 have steps cleared; list capped at 100
        let mut logs: Vec<AutomationRunLog> = (0..105)
            .map(|i| make_log(&format!("run-{i:03}"), rich_step.clone()))
            .collect();
        compact_automation_run_logs(&mut logs);
        assert_eq!(logs.len(), 100);
        for (idx, log) in logs.iter().enumerate() {
            if idx < 30 {
                assert_eq!(log.steps.len(), 1, "top 30 log {idx} should retain steps");
            } else {
                assert!(log.steps.is_empty(), "log {idx} beyond 30 must clear steps");
            }
        }
    }

    #[test]
    fn test_process_autonomous_proposals_detailed_reports_applied_held_and_requeued() {
        let tmp = TempDirGuard::new("autonomous-gate-detailed");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // 1. Valid new note proposal -> auto applied ("生效")
        store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "正常自动生效笔记".to_string(),
                scene: "短小精炼的新笔记".to_string(),
                after_text: "# 正常自动生效笔记\n\n- 明确边界与验证命令。\n".to_string(),
                trigger_hint: Some("修改构建脚本前查阅".to_string()),
                ..Default::default()
            })
            .expect("submit valid proposal");

        // 2. Oversized new note proposal (> AUTO_ADMIT_NEW_NOTE_MAX_CHARS = 750) -> held by gate ("挂起")
        let huge_body = format!("# 超长门禁挂起笔记\n\n{}", "详细规则说明内容。".repeat(100));
        store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "超长门禁挂起笔记".to_string(),
                scene: "超出精炼字数上限".to_string(),
                after_text: huge_body,
                trigger_hint: Some("发布前核对".to_string()),
                force_draft: Some(true),
                ..Default::default()
            })
            .expect("submit oversized proposal");

        // 3. Drifted clue-linked edit proposal -> requeued ("重排")
        let target_note = store
            .create_note("sevo", "漂移重排目标笔记", "# 漂移重排目标笔记\n\n当前正文内容。\n")
            .expect("create target note");
        let linked_clue = store
            .insert_collected_clue(
                "claude",
                Some("sess-gate-requeue"),
                None,
                "sevo",
                "用户纠正",
                "漂移重排测试线索",
                "线索摘要",
                &[],
                "当前正文内容",
                None,
            )
            .unwrap()
            .unwrap();
        store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "漂移重排提案".to_string(),
                scene: "目标原文已变动".to_string(),
                note_id: Some(target_note.id.clone()),
                before_text: Some("不存在的旧片段".to_string()),
                after_text: "替换后的新片段".to_string(),
                force_draft: Some(true),
                source_clue_ids: Some(vec![linked_clue.id.clone()]),
                ..Default::default()
            })
            .expect("submit drifted proposal");

        let report = store
            .process_autonomous_proposals_detailed()
            .expect("process autonomous detailed");
        assert_eq!(report.applied, 1);
        assert_eq!(report.held, 1);
        assert_eq!(report.requeued, 1);
        assert_eq!(report.items.len(), 3);

        let applied_item = report
            .items
            .iter()
            .find(|i| i.title == "正常自动生效笔记")
            .expect("applied item");
        assert_eq!(applied_item.action, "生效");
        assert_eq!(applied_item.tone, "good");
        assert_eq!(applied_item.project, "sevo");

        let held_item = report
            .items
            .iter()
            .find(|i| i.title == "超长门禁挂起笔记")
            .expect("held item");
        assert_eq!(held_item.action, "挂起");
        assert_eq!(held_item.tone, "warn");
        assert!(!held_item.detail.is_empty());

        let requeued_item = report
            .items
            .iter()
            .find(|i| i.title == "漂移重排提案")
            .expect("requeued item");
        assert_eq!(requeued_item.action, "重排");
        assert_eq!(requeued_item.tone, "info");
        assert!(requeued_item.detail.contains("待提炼队列"));
    }

    #[test]
    fn test_refresh_rsi_diagnostics_captures_recent_kept_non_pending_recurrences_with_causal_gates() {
        let tmp = TempDirGuard::new("rsi-non-pending-recurrence");
        let data_dir = tmp.path.join("sevo-data");
        let home_dir = tmp.path.join("home");
        fs::create_dir_all(&home_dir).expect("mkdir home");
        let store = SevoStore::open_with_home(data_dir.clone(), home_dir).expect("open store");

        let note = store
            .create_note(
                "sevo",
                "异步锁释放顺序规范",
                "# 异步锁释放顺序规范\n\n- 禁止跨 await 持有 `MutexGuard`。\n",
            )
            .expect("create note");
        let other_note = store
            .create_note(
                "sevo",
                "其他笔记",
                "# 其他笔记\n\n- 仅作对照组。\n",
            )
            .expect("create other note");

        let days_ago = |d: i64| {
            (Local::now() - chrono::Duration::days(d))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        };
        let ts_3d = days_ago(3);
        let ts_1d = days_ago(1);
        let ts_5d = days_ago(5);
        let ts_20d = days_ago(20);

        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = ?1 WHERE id = ?2",
                params![ts_3d, note.id],
            )
            .expect("set note updated_at");

        // Prepare a managed workflow skill whose updated_at is 3 days ago
        let skill_dir = data_dir.join("skills").join("deploy-check");
        fs::create_dir_all(&skill_dir).expect("mkdir skill");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: deploy-check\ndescription: \"发布前检查流程\"\n---\n# deploy-check\n",
        )
        .expect("write skill");
        fs::write(
            data_dir.join("skill_hub_meta.json"),
            serde_json::json!({
                "workflowSkills": {
                    "deploy-check": {
                        "enabled": true,
                        "updatedAt": ts_3d
                    }
                }
            })
            .to_string(),
        )
        .expect("write skill meta");

        // Proposals:
        // - prop-source-note targets `note.id` (must exclude its source clue)
        // - prop-other-note targets `other_note.id` (clue curated into another note still counts as recurrence on `note.id`)
        // - prop-source-skill targets `deploy-check` skill (must exclude its source clue)
        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, target_type, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, status, created_at)
                 VALUES
                   ('prop-source-note', '修正', 'note', '源提案', 'sevo', ?1, '', '', '', '', '', 'approved', ?2),
                   ('prop-other-note', '修正', 'note', '他笔记提案', 'sevo', ?3, '', '', '', '', '', 'approved', ?2),
                   ('prop-source-skill', '修正', 'skill', '源 Skill 提案', 'sevo', '', 'deploy-check', '', '', '', '', 'approved', ?2)",
                params![note.id, ts_1d, other_note.id],
            )
            .expect("insert proposals");

        // 1. Curated (keep) 1d ago -> after note.updated_at (3d), proposal targets OTHER note -> MUST detect
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-curated-hit', 'tspace', 's-1', '', 'sevo', '踩坑排障', '再次跨 await 持锁死锁', '异步锁问题复发', '[\"src/lock.rs\"]', '', 'curated', 'prop-other-note', ?1, ?1, 'keep', 4, '同一异步锁死锁机制', ?2, '')",
                params![ts_1d, note.id],
            )
            .expect("insert clue-curated-hit");

        // 2. Dismissed (keep) 1d ago -> after note.updated_at (3d) -> MUST detect
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-dismissed-keep-hit', 'tspace', 's-2', '', 'sevo', '用户纠正', '锁释放顺序再次被纠正', '再次触发同类纠偏', '[\"src/lock.rs\"]', '', 'dismissed', NULL, ?1, ?1, 'keep', 4, '同类锁释放顺序复发', ?2, '')",
                params![ts_1d, note.id],
            )
            .expect("insert clue-dismissed-keep-hit");

        // 3. Curated (keep) 1d ago BUT proposal_id targets `note.id` itself (source clue) -> MUST exclude
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-source-excluded', 'tspace', 's-3', '', 'sevo', '用户纠正', '产出原笔记的源线索', '本身就是该笔记来源', '[\"src/lock.rs\"]', '', 'curated', 'prop-source-note', ?1, ?1, 'keep', 4, '源线索', ?2, '')",
                params![ts_1d, note.id],
            )
            .expect("insert clue-source-excluded");

        // 4. Curated (keep) 5d ago -> BEFORE note.updated_at (3d) -> MUST exclude
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-older-than-note', 'tspace', 's-4', '', 'sevo', '踩坑排障', '笔记更新前的旧坑', '已修订过不应再告警', '[\"src/lock.rs\"]', '', 'curated', NULL, ?1, ?1, 'keep', 4, '旧坑', ?2, '')",
                params![ts_5d, note.id],
            )
            .expect("insert clue-older-than-note");

        // 5. Dismissed (keep) 20d ago -> outside 14-day window -> MUST exclude
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-outside-window', 'tspace', 's-5', '', 'sevo', '踩坑排障', '20天前的超窗旧线索', '超过14天窗口', '[\"src/lock.rs\"]', '', 'dismissed', NULL, ?1, ?1, 'keep', 4, '超窗', ?2, '')",
                params![ts_20d, note.id],
            )
            .expect("insert clue-outside-window");

        // 6. Dismissed (triage_status = 'dismissed') 1d ago -> noise -> MUST exclude
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-triage-dismissed', 'tspace', 's-6', '', 'sevo', '踩坑排障', '初筛已忽略杂音', '杂音', '[\"src/lock.rs\"]', '', 'dismissed', NULL, ?1, ?1, 'dismissed', 0, '杂音', ?2, '')",
                params![ts_1d, note.id],
            )
            .expect("insert clue-triage-dismissed");

        // 7. Curated (keep) 1d ago targeting skill `deploy-check` (source proposal -> MUST exclude)
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-skill-source', 'tspace', 's-7', '', 'sevo', '用户纠正', 'deploy-check 源线索', '产出该 Skill 修订的线索', '[]', '', 'curated', 'prop-source-skill', ?1, ?1, 'keep', 4, '源线索', '', 'deploy-check')",
                params![ts_1d],
            )
            .expect("insert clue-skill-source");

        // 8. Dismissed (keep) 1d ago targeting skill `deploy-check` (after skill.updated_at -> MUST detect)
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('clue-skill-recur', 'tspace', 's-8', '', 'sevo', '用户纠正', 'deploy-check 再次遗漏校验', '流程复发', '[]', '', 'dismissed', NULL, ?1, ?1, 'keep', 4, '流程再次缺步', '', 'deploy-check')",
                params![ts_1d],
            )
            .expect("insert clue-skill-recur");

        // Even with ZERO pending clues, refresh_rsi_diagnostics must find the 2 valid note recurrences and 1 valid skill recurrence
        assert!(store.list_clues(Some("pending")).unwrap().is_empty());
        let report = store.refresh_rsi_diagnostics().expect("refresh rsi");
        let rec_ids: Vec<&str> = report
            .recurring_pitfalls
            .iter()
            .map(|r| r.clue_id.as_str())
            .collect();
        assert!(rec_ids.contains(&"clue-curated-hit"), "got: {:?}", rec_ids);
        assert!(
            rec_ids.contains(&"clue-dismissed-keep-hit"),
            "got: {:?}",
            rec_ids
        );
        assert!(
            !rec_ids.contains(&"clue-source-excluded"),
            "source clue must be excluded: {:?}",
            rec_ids
        );
        assert!(
            !rec_ids.contains(&"clue-older-than-note"),
            "clue older than note.updated_at must be excluded: {:?}",
            rec_ids
        );
        assert!(
            !rec_ids.contains(&"clue-outside-window"),
            "clue older than 14d must be excluded: {:?}",
            rec_ids
        );
        assert!(
            !rec_ids.contains(&"clue-triage-dismissed"),
            "triage dismissed clue must be excluded: {:?}",
            rec_ids
        );

        let skill_clue_ids: Vec<&str> = report
            .skill_issues
            .iter()
            .filter(|s| s.issue_kind == "post_use_correction" && s.slug == "deploy-check")
            .map(|s| s.related_clue_id.as_str())
            .collect();
        assert_eq!(skill_clue_ids, vec!["clue-skill-recur"]);

        // O(1) cached read must preserve the non-pending recurrences
        let cached = store.get_rsi_health_report().expect("cached read");
        assert_eq!(cached.recurring_pitfalls.len(), 2);

        // Once the target note is updated (new version & updated_at = now > 1d ago),
        // both O(1) read and refreshed diagnostics must clear those recurrences.
        store
            .save_note(
                &note.id,
                "异步锁释放顺序规范",
                "# 异步锁释放顺序规范\n\n- 禁止跨 await 持有 `MutexGuard`，需在进入异步前显式 drop。\n",
                None,
            )
            .expect("update note");
        assert!(store.get_rsi_health_report().unwrap().recurring_pitfalls.is_empty());
        assert!(store.refresh_rsi_diagnostics().unwrap().recurring_pitfalls.is_empty());
    }

    #[test]
    fn test_low_read_rescue_candidate_selection_and_single_shot_fingerprint_then_dormant() {
        let tmp = TempDirGuard::new("low-read-rescue-selection");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let note_low = store
            .create_note("sevo", "刚达标候选", "# 刚达标候选\n\n- 经验 A。\n")
            .expect("create note_low");
        let note_high = store
            .create_note("sevo", "高曝光沉睡候选", "# 高曝光沉睡候选\n\n- 经验 B。\n")
            .expect("create note_high");
        let note_pinned = store
            .create_note("sevo", "置顶笔记", "# 置顶笔记\n\n- 置顶规则。\n")
            .expect("create note_pinned");
        store.toggle_note_pin(&note_pinned.id, true).expect("pin");

        // Set exposures: note_low = 11 (below 12), note_high = 25 (dormant threshold), note_pinned = 20
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 11 WHERE id = ?1",
                params![note_low.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = ?1 WHERE id = ?2",
                params![DORMANT_EXPOSURE_THRESHOLD, note_high.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 20 WHERE id = ?1",
                params![note_pinned.id],
            )
            .unwrap();

        let cands1 = store.list_low_read_rescue_candidates(10).expect("list cands 1");
        assert_eq!(cands1.len(), 1);
        assert_eq!(cands1[0].note_id, note_high.id);

        // Raise note_low to 12 (= LOW_READ_RESCUE_EXPOSURE_THRESHOLD) -> both appear, high first
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = ?1 WHERE id = ?2",
                params![LOW_READ_RESCUE_EXPOSURE_THRESHOLD, note_low.id],
            )
            .unwrap();
        let cands2 = store.list_low_read_rescue_candidates(10).expect("list cands 2");
        assert_eq!(cands2.len(), 2);
        assert_eq!(cands2[0].note_id, note_high.id);
        assert_eq!(cands2[1].note_id, note_low.id);

        // Consuming single-shot fingerprint `trigger_rescue:<id>` removes note_high from rescue queue permanently
        // (even after clear_note_auto_heal_fingerprints!), while note_high remains in dormant_notes.
        store.record_auto_heal_fingerprint(&format!("trigger_rescue:{}", note_high.id));
        store.clear_note_auto_heal_fingerprints(&note_high.id);
        let cands3 = store.list_low_read_rescue_candidates(10).expect("list cands 3");
        assert_eq!(cands3.len(), 1);
        assert_eq!(cands3[0].note_id, note_low.id);

        let report = store.refresh_rsi_diagnostics().expect("refresh rsi");
        assert_eq!(report.funnel.low_read_rescue_count, 1);
        assert_eq!(report.funnel.pending_dormant_count, 1);
        let pending_dormancy = store.list_pending_dormancy_candidates(10).unwrap();
        assert!(
            pending_dormancy.iter().any(|d| d.note_id == note_high.id),
            "note_high (>=25 exposures, already rescued once) must enter pending dormancy queue"
        );

        // Dismissing low_read_rescue:<id> excludes note_low
        store
            .record_dismissed_rsi_pair(&format!("low_read_rescue:{}", note_low.id.to_ascii_lowercase()))
            .expect("dismiss rescue");
        assert!(store.list_low_read_rescue_candidates(10).unwrap().is_empty());
        let report_after = store.get_rsi_health_report().expect("report after dismiss");
        assert_eq!(report_after.funnel.low_read_rescue_count, 0);
    }

    #[test]
    fn test_rsi_health_report_funnel_metrics_and_weakest_stage_priority() {
        let tmp = TempDirGuard::new("rsi-funnel-metrics");
        let repo_dir = tmp.path.join("funnel-repo");
        fs::create_dir_all(repo_dir.join("src")).expect("mkdir src");
        let live_file = repo_dir.join("src/mod.rs");
        fs::write(&live_file, "pub fn ok() {}\n").expect("write mod.rs");

        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        store
            .add_project_path("funnel-repo", &repo_dir.to_string_lossy())
            .expect("bind repo");

        let note = store
            .create_note(
                "funnel-repo",
                "接口重试规则",
                "# 接口重试规则\n\n- 入口位于 `src/mod.rs`。\n",
            )
            .expect("create note");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 10, hit_count = 4 WHERE id = ?1",
                params![note.id],
            )
            .unwrap();

        let recent_ts = (Local::now() - chrono::Duration::days(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let old_ts = (Local::now() - chrono::Duration::days(20))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        store
            .conn
            .execute(
                "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                 VALUES
                   ('s1', ?1, 'expose', '', ?2),
                   ('s2', ?1, 'expose', '', ?2),
                   ('s3', ?1, 'expose', '', ?2),
                   ('s1', ?1, 'read', '', ?2),
                   ('s-old', ?1, 'expose', '', ?3),
                   ('s-old', ?1, 'read', '', ?3)",
                params![note.id, recent_ts, old_ts],
            )
            .expect("insert usage rows");

        store
            .conn
            .execute(
                "INSERT INTO proposals (id, kind, target_type, title, project, target_note_id, target_slug, source_context, before_text, after_text, compact_after_text, status, created_at, observation_status)
                 VALUES
                   ('p-ver-1', '修正', 'note', '已验证1', 'funnel-repo', ?1, '', '', '', '', '', 'approved', ?2, 'verified'),
                   ('p-ver-2', '修正', 'note', '已验证2', 'funnel-repo', ?1, '', '', '', '', '', 'approved', ?2, 'verified'),
                   ('p-rb-1', '修正', 'note', '自动回退1', 'funnel-repo', ?1, '', '', '', '', '', 'undone', ?2, 'auto_rolled_back'),
                   ('p-obs-1', '修正', 'note', '观察中1', 'funnel-repo', ?1, '', '', '', '', '', 'approved', ?2, 'observing')",
                params![note.id, recent_ts],
            )
            .expect("insert observation proposals");

        // 1. Healthy baseline
        let r_healthy = store.refresh_rsi_diagnostics().expect("healthy report");
        assert_eq!(r_healthy.funnel.total_exposed, 10);
        assert_eq!(r_healthy.funnel.total_reads, 4);
        assert_eq!(r_healthy.funnel.recent_window_days, 14);
        assert_eq!(r_healthy.funnel.recent_exposed, 3);
        assert_eq!(r_healthy.funnel.recent_reads, 1);
        assert_eq!(r_healthy.funnel.observation_verified_count, 2);
        assert_eq!(r_healthy.funnel.observation_rolled_back_count, 1);
        assert_eq!(r_healthy.funnel.observation_pending_count, 1);
        assert_eq!(r_healthy.funnel.weakest_stage, "healthy");

        // 2. Stale anchor -> weakest_stage = "stale_anchors"
        fs::remove_file(&live_file).expect("remove mod.rs");
        let r_stale = store.refresh_rsi_diagnostics().expect("stale report");
        assert_eq!(r_stale.funnel.weakest_stage, "stale_anchors");

        // 3. Add a low_read_rescue candidate -> overrides stale_anchors -> "low_read_rate"
        let note_low = store
            .create_note("funnel-repo", "零点阅笔记", "# 零点阅笔记\n\n- 待优化触发词。\n")
            .expect("create note_low");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 14, hit_count = 0 WHERE id = ?1",
                params![note_low.id],
            )
            .unwrap();
        let r_low = store.get_rsi_health_report().expect("low read report");
        assert_eq!(r_low.funnel.low_read_rescue_count, 1);
        assert_eq!(r_low.funnel.weakest_stage, "low_read_rate");

        // 4. Add exposed_unread recurrence -> overrides low_read_rate -> "exposed_unread"
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('c-eu', 'tspace', 'sess-eu', '', 'funnel-repo', '踩坑排障', '未点阅复发', '摘要', '[]', '', 'pending', NULL, ?1, ?1, 'keep', 4, '目录已展示未点阅', ?2, '')",
                params![recent_ts, note.id],
            )
            .unwrap();
        store
            .record_clue_session_contacts(
                "c-eu",
                &SessionNoteContacts {
                    pinned_ids: vec![],
                    read_ids: vec![],
                    exposed_unread_ids: vec![note.id.clone()],
                },
            )
            .unwrap();
        let r_eu = store.refresh_rsi_diagnostics().expect("exposed unread report");
        assert_eq!(r_eu.funnel.exposed_unread_recurrence_count, 1);
        assert_eq!(r_eu.funnel.weakest_stage, "exposed_unread");

        // 5. Add post_hit_recurrence -> highest priority -> "post_hit_recurrence"
        store
            .conn
            .execute(
                "INSERT INTO clues (id, source, canonical_thread_id, project_path, project, signal_kind, title, summary, anchors_json, snippet, status, proposal_id, created_at, occurred_at, triage_status, triage_priority, triage_reason, related_note_id, related_skill_slug)
                 VALUES ('c-ph', 'tspace', 'sess-ph', '', 'funnel-repo', '用户纠正', '读过仍复发', '摘要', '[]', '', 'pending', NULL, ?1, ?1, 'keep', 5, '已读仍复发', ?2, '')",
                params![recent_ts, note.id],
            )
            .unwrap();
        store
            .record_clue_session_contacts(
                "c-ph",
                &SessionNoteContacts {
                    pinned_ids: vec![],
                    read_ids: vec![note.id.clone()],
                    exposed_unread_ids: vec![],
                },
            )
            .unwrap();
        let r_ph = store.refresh_rsi_diagnostics().expect("post hit report");
        assert_eq!(r_ph.funnel.post_hit_recurrence_count, 1);
        assert_eq!(r_ph.funnel.weakest_stage, "post_hit_recurrence");
    }

    #[test]
    fn test_note_session_usage_max_rows_constant_preserves_history_beyond_old_cap() {
        assert_eq!(NOTE_SESSION_USAGE_MAX_ROWS, 50_000);
        let tmp = TempDirGuard::new("usage-max-rows");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let note = store
            .create_note("sevo", "高频笔记", "# 高频笔记\n\n- 正文。\n")
            .expect("create note");

        let now = now_str();
        {
            let tx = store.conn.unchecked_transaction().expect("begin tx");
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO note_session_usage (session_id, note_id, event_kind, cwd, created_at)
                         VALUES (?1, ?2, 'expose', '', ?3)",
                    )
                    .expect("prepare");
                for idx in 0..6100 {
                    stmt.execute(params![format!("sess-{idx}"), note.id, now])
                        .expect("insert usage");
                }
            }
            tx.commit().expect("commit");
        }

        // Trigger trim via a new exposure -> 6101 rows is well under 50,000, none must be dropped
        let added = store
            .record_session_note_exposures("sess-6100", "", std::slice::from_ref(&note.id))
            .expect("record exposure");
        assert_eq!(added, 1);
        let count: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM note_session_usage", [], |r| r.get(0))
            .expect("count usage");
        assert_eq!(count, 6101);
    }

    #[test]
    fn test_note_lifecycle_migration_normalization_and_sync_roundtrip() {
        let tmp = TempDirGuard::new("lifecycle-migration-sync");
        let data_dir = tmp.path.join("sevo-data");
        fs::create_dir_all(&data_dir).expect("mkdir sevo-data");
        let db_path = data_dir.join("sevo.db");

        // Pre-populate legacy schema without lifecycle/status columns
        {
            let conn = rusqlite::Connection::open(&db_path).expect("open legacy sqlite");
            conn.execute_batch(
                "CREATE TABLE notes (
                    id TEXT PRIMARY KEY,
                    scope TEXT NOT NULL,
                    project TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    file_path TEXT NOT NULL,
                    content TEXT NOT NULL,
                    trigger_hint TEXT NOT NULL DEFAULT '',
                    pinned INTEGER NOT NULL DEFAULT 0,
                    version INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL,
                    hit_count INTEGER NOT NULL DEFAULT 0,
                    last_hit_at TEXT NOT NULL DEFAULT '',
                    exposed_count INTEGER NOT NULL DEFAULT 0,
                    deleted_at TEXT
                );
                INSERT INTO notes (id, scope, project, slug, title, file_path, content, trigger_hint, pinned, version, updated_at, hit_count, last_hit_at, exposed_count, deleted_at)
                VALUES ('legacy-note-1', 'personal', 'sevo', 'legacy-note', '旧版迁移笔记', '.sevo/personal/sevo/legacy-note.md', '# 旧版迁移笔记\n\n- 旧内容。\n', '启动前查阅', 0, 1, '2026-10-01 10:00:00', 0, '', 0, NULL);
                CREATE TABLE proposals (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    project TEXT NOT NULL,
                    target_note_id TEXT NOT NULL,
                    target_file_path TEXT NOT NULL,
                    source_context TEXT NOT NULL,
                    before_text TEXT NOT NULL,
                    after_text TEXT NOT NULL,
                    trigger_hint TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL,
                    reject_reason TEXT,
                    revision_count INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );"
            )
            .expect("create legacy schema");
        }

        let store = SevoStore::open(data_dir).expect("migrate store");
        let legacy = store.read_note("legacy-note-1").expect("read migrated note");
        assert_eq!(legacy.lifecycle, "long_term");
        assert_eq!(legacy.status, "active");

        // Verify normalization on invalid inputs
        let updated_life = store
            .set_note_lifecycle("legacy-note-1", "unknown_value")
            .expect("normalize invalid lifecycle");
        assert_eq!(updated_life.lifecycle, "long_term");
        let updated_short = store
            .set_note_lifecycle("legacy-note-1", "short_term")
            .expect("set short_term");
        assert_eq!(updated_short.lifecycle, "short_term");
        let updated_dormant = store
            .set_note_status("legacy-note-1", "dormant")
            .expect("set dormant");
        assert_eq!(updated_dormant.status, "dormant");

        // Verify PersonalSyncSnapshot preserves lifecycle & status and defaults missing fields cleanly
        let snap = store.export_personal_sync_snapshot().expect("export sync");
        let exported = snap
            .notes
            .iter()
            .find(|n| n.slug == "legacy-note")
            .expect("exported legacy note");
        assert_eq!(exported.lifecycle, "short_term");
        assert_eq!(exported.status, "dormant");

        let legacy_json_note: PersonalSyncNote = serde_json::from_str(
            r##"{
                "project": "sevo",
                "slug": "remote-compat",
                "title": "远端兼容笔记",
                "content": "# 远端兼容笔记\n\n- 兼容默认值。\n",
                "contentHash": "hash-1",
                "triggerHint": "",
                "pinned": false,
                "version": 1,
                "updatedAt": "2026-12-01 10:00:00",
                "revisionHashes": []
            }"##,
        )
        .expect("deserialize legacy PersonalSyncNote JSON");
        assert_eq!(legacy_json_note.lifecycle, "long_term");
        assert_eq!(legacy_json_note.status, "active");

        let tmp2 = TempDirGuard::new("lifecycle-sync-target");
        let store2 = SevoStore::open(tmp2.path.join("sevo-data")).expect("open target store");
        store2
            .apply_personal_sync_snapshot("NodeA", &snap)
            .expect("apply sync snapshot");
        let synced = store2
            .search_notes(Some("旧版迁移笔记"), Some("personal"), Some("sevo"))
            .expect("search synced")
            .into_iter()
            .find(|n| n.slug == "legacy-note")
            .expect("synced note present");
        assert_eq!(synced.lifecycle, "short_term");
        assert_eq!(synced.status, "dormant");
    }

    #[test]
    fn test_dormant_note_bootstrap_isolation_search_recall_and_read_wakeup() {
        let tmp = TempDirGuard::new("dormant-isolation-wakeup");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        let dormant_note = store
            .create_note(
                "sevo",
                "打包签名密钥检查",
                "# 打包签名密钥检查\n\n- 遇到 `signtool` 证书缓存问题时清理临时凭证。\n",
            )
            .expect("create dormant note");
        let active_note = store
            .create_note(
                "sevo",
                "签名证书轮换与 signtool 脚本",
                "# 签名证书轮换与 signtool 脚本\n\n- 统一使用 `signtool` 校验时间戳。\n",
            )
            .expect("create active note");
        let global_note = store
            .create_note("通用", "全局构建约定", "# 全局构建约定\n\n- 保持产物可复现。\n")
            .expect("create global note");
        for i in 0..4 {
            let _ = store
                .create_note(
                    "sevo",
                    &format!("无关填充规范 {i}"),
                    &format!("# 无关填充规范 {i}\n\n- 常规检查项 {i}。\n"),
                )
                .expect("create filler note");
        }

        store
            .set_note_lifecycle(&dormant_note.id, "short_term")
            .expect("set short_term");
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 26, updated_at = '2026-11-01 08:00:00' WHERE id = ?1",
                params![dormant_note.id],
            )
            .unwrap();
        let pre_dormant_version = store.read_note(&dormant_note.id).unwrap().version;
        let dormant_before_boot = store
            .set_note_status(&dormant_note.id, "dormant")
            .expect("set note dormant");
        assert_eq!(dormant_before_boot.status, "dormant");
        assert!(dormant_before_boot.version > pre_dormant_version);
        // Reset updated_at to historical baseline to verify `read_note` does not touch it
        // while `record_session_note_read` advances both updated_at & version on wakeup.
        store
            .conn
            .execute(
                "UPDATE notes SET updated_at = '2026-11-01 08:00:00' WHERE id = ?1",
                params![dormant_note.id],
            )
            .unwrap();
        let dormant_ver_before_read = store.read_note(&dormant_note.id).unwrap().version;

        // 1. bootstrap_project must skip dormant notes
        let boot = store
            .bootstrap_project(Some("sevo"), None)
            .expect("bootstrap sevo");
        assert!(
            !boot.note_map.iter().any(|n| n.note_id == dormant_note.id),
            "dormant note must not appear in bootstrap note_map: {:?}",
            boot.note_map
        );
        assert!(boot.note_map.iter().any(|n| n.note_id == active_note.id));
        assert!(boot.note_map.iter().any(|n| n.note_id == global_note.id));

        // 2. search_notes & recall still find dormant notes, with active sorted ahead when similar
        let search_hits = store
            .search_notes(Some("signtool"), Some("personal"), Some("sevo"))
            .expect("search_notes");
        assert!(
            search_hits
                .iter()
                .any(|n| n.id == dormant_note.id && n.status == "dormant" && n.lifecycle == "short_term"),
            "search_notes must retain dormant notes with status & lifecycle"
        );
        let active_pos = search_hits
            .iter()
            .position(|n| n.id == active_note.id)
            .expect("active hit");
        let dormant_pos = search_hits
            .iter()
            .position(|n| n.id == dormant_note.id)
            .expect("dormant hit");
        assert!(active_pos < dormant_pos, "active note should rank ahead of dormant note");

        let recalled = store
            .recall_memories("signtool", Some("sevo"), None, None, 10, false)
            .expect("recall memories");
        let recalled_dormant = recalled
            .items
            .iter()
            .find(|i| i.id == dormant_note.id)
            .expect("dormant note must be recoverable via recall");
        assert_eq!(recalled_dormant.status, "dormant");
        assert_eq!(recalled_dormant.lifecycle, "short_term");

        // 3. Dormant notes must NEVER accumulate exposed_count
        let added = store
            .record_session_note_exposures("sess-recall-dormant", "", std::slice::from_ref(&dormant_note.id))
            .expect("record exposures");
        assert_eq!(added, 0);
        assert_eq!(
            store.read_note(&dormant_note.id).unwrap().exposed_count,
            26
        );

        // 4. UI pure read (`read_note`) MUST NOT wake dormant note
        let ui_read = store.read_note(&dormant_note.id).expect("ui read_note");
        assert_eq!(ui_read.status, "dormant");
        assert_eq!(ui_read.exposed_count, 26);
        assert_eq!(ui_read.version, dormant_ver_before_read);
        assert_eq!(ui_read.updated_at, "2026-11-01 08:00:00");

        // 5. Real session read (`record_session_note_read`) wakes dormant -> active, resets exposed_count = 0, and advances updated_at/version for sync
        let counted = store
            .record_session_note_read("sess-wake-dormant", "", &dormant_note.id)
            .expect("session read wakes dormant");
        assert!(counted);
        let woken = store.read_note(&dormant_note.id).expect("read woken note");
        assert_eq!(woken.status, "active");
        assert_eq!(woken.exposed_count, 0);
        assert_eq!(woken.hit_count, 1);
        assert!(woken.version > dormant_ver_before_read);
        assert!(woken.updated_at.as_str() > "2026-11-01 08:00:00");

        let boot_after = store
            .bootstrap_project(Some("sevo"), None)
            .expect("bootstrap after wakeup");
        assert!(boot_after.note_map.iter().any(|n| n.note_id == dormant_note.id));
    }

    #[test]
    fn test_preference_lifecycle_immunity_and_submit_proposal_persistence() {
        let tmp = TempDirGuard::new("preference-immunity");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");

        // Submit & approve a `preference` note (non-pinned)
        let sub = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "新增".to_string(),
                title: "回复风格保持克制中文".to_string(),
                scene: "用户明确纠正长期偏好".to_string(),
                note_id: None,
                target_slug: None,
                before_text: None,
                after_text: "# 回复风格保持克制中文\n\n- 禁止使用说明性全角括号。\n".to_string(),
                trigger_hint: Some("撰写界面文案或用户可见回复前查阅".to_string()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: Some(vec!["沉淀长期偏好".to_string()]),
                lifecycle: Some("preference".to_string()),
                ..Default::default()
            })
            .expect("submit preference proposal");
        assert_eq!(sub.proposal.lifecycle, "preference");

        let approved = store
            .approve_proposal(&sub.proposal.id)
            .expect("approve preference proposal");
        assert_eq!(approved.updated_note.lifecycle, "preference");
        assert_eq!(approved.updated_note.status, "active");
        assert!(!approved.updated_note.pinned);

        // Even with 30 unread exposures and pinned = 0, preference note is immune to low_read_rescue and dormancy
        store
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 30, hit_count = 0 WHERE id = ?1",
                params![approved.updated_note.id],
            )
            .unwrap();
        assert!(store.list_low_read_rescue_candidates(10).unwrap().is_empty());
        assert!(store.list_pending_dormancy_candidates(10).unwrap().is_empty());

        let report = store.refresh_rsi_diagnostics().expect("refresh rsi");
        assert_eq!(report.funnel.low_read_rescue_count, 0);
        assert_eq!(report.funnel.pending_dormant_count, 0);
    }

    #[test]
    fn test_pure_lifecycle_proposal_autonomous_admission_and_apply() {
        let tmp = TempDirGuard::new("pure-lifecycle-admission");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let orig_content = "# 界面交互基线\n\n- 保持界面文案克制直白。\n";
        let note = store
            .create_note("sevo", "界面交互基线", orig_content)
            .expect("create note");
        assert_eq!(note.lifecycle, "long_term");

        // Pure metadata-only proposal updating only `lifecycle` (with empty after_text) must pass autonomous admission
        let sub = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "界面交互基线升级为长期偏好".to_string(),
                scene: "用户明确将其确认为长期偏好规范".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: Some(vec!["将经验分级升级为 preference".to_string()]),
                lifecycle: Some("preference".to_string()),
                ..Default::default()
            })
            .expect("submit pure lifecycle proposal");
        assert_eq!(sub.proposal.lifecycle, "preference");

        let gate = store
            .process_autonomous_proposals_detailed()
            .expect("process autonomous proposals");
        assert_eq!(gate.applied, 1);
        assert_eq!(gate.held, 0);

        let updated = store.read_note(&note.id).expect("read updated note");
        assert_eq!(updated.lifecycle, "preference");
        assert_eq!(updated.content, orig_content);

        // No-op metadata proposal with empty after_text must still be held (not appended blank lines)
        let empty_prop = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "修正".to_string(),
                title: "空变更拦截检查".to_string(),
                scene: "校验空变更不得通过自动准入".to_string(),
                note_id: Some(note.id.clone()),
                target_slug: None,
                before_text: None,
                after_text: "   ".to_string(),
                trigger_hint: None,
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: None,
                target_project: Some("sevo".to_string()),
                ..Default::default()
            })
            .expect("submit empty proposal");
        let gate2 = store
            .process_autonomous_proposals_detailed()
            .expect("process noop proposal");
        assert_eq!(gate2.applied, 0);
        assert_eq!(gate2.held, 1);
        let held = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.id == empty_prop.proposal.id)
            .expect("held proposal listed");
        assert_eq!(held.status, "pending");
        assert!(!held.gate_hold_reason.is_empty());
    }

    #[test]
    fn test_status_lifecycle_and_wakeup_propagate_via_personal_sync() {
        let tmp = TempDirGuard::new("sync-status-lifecycle");
        let store_a = SevoStore::open(tmp.path.join("node-a")).expect("open node A");
        let store_b = SevoStore::open(tmp.path.join("node-b")).expect("open node B");

        let note_a = store_a
            .create_note("sevo", "同步生命周期验证", "# 同步生命周期验证\n\n- 原文保持不变。\n")
            .expect("create note A");
        let snap_init = store_a
            .export_personal_sync_snapshot()
            .expect("export init snapshot");
        let rep1 = store_b
            .apply_personal_sync_snapshot("NodeA", &snap_init)
            .expect("apply init snapshot on B");
        assert_eq!(rep1.added_notes, 1);

        let note_b = store_b
            .search_notes(Some("同步生命周期验证"), Some("personal"), Some("sevo"))
            .expect("find note B")
            .into_iter()
            .next()
            .expect("note B exists");
        assert_eq!(note_b.lifecycle, "long_term");
        assert_eq!(note_b.status, "active");

        // Node A changes lifecycle -> short_term and status -> dormant without modifying markdown body
        let after_lc = store_a
            .set_note_lifecycle(&note_a.id, "short_term")
            .expect("set short_term on A");
        assert!(after_lc.version > note_a.version);
        let after_dormant = store_a
            .set_note_status(&note_a.id, "dormant")
            .expect("set dormant on A");
        assert!(after_dormant.version > after_lc.version);

        // Give Node B high exposed_count first so we also verify dormant->active sync clears it
        store_b
            .conn
            .execute(
                "UPDATE notes SET exposed_count = 26 WHERE id = ?1",
                params![note_b.id],
            )
            .unwrap();

        let snap_dormant = store_a
            .export_personal_sync_snapshot()
            .expect("export dormant snapshot");
        store_b
            .apply_personal_sync_snapshot("NodeA", &snap_dormant)
            .expect("apply dormant meta on B");
        let synced_b = store_b.read_note(&note_b.id).expect("read B after dormant sync");
        assert_eq!(synced_b.lifecycle, "short_term");
        assert_eq!(synced_b.status, "dormant");
        assert_eq!(synced_b.version, after_dormant.version);

        // Node B wakes the dormant note via real session read (`sevo_read`) -> status active + version bump
        assert!(store_b
            .record_session_note_read("sess-node-b-wake", "", &note_b.id)
            .expect("wake on Node B"));
        let woken_b = store_b.read_note(&note_b.id).expect("read woken B");
        assert_eq!(woken_b.status, "active");
        assert_eq!(woken_b.exposed_count, 0);
        assert!(woken_b.version > after_dormant.version);

        // Sync Node B back to Node A -> Node A must wake up too and preserve metadata cleanly
        let snap_woken = store_b
            .export_personal_sync_snapshot()
            .expect("export woken snapshot");
        store_a
            .apply_personal_sync_snapshot("NodeB", &snap_woken)
            .expect("apply wakeup on Node A");
        let synced_a = store_a.read_note(&note_a.id).expect("read A after wakeup sync");
        assert_eq!(synced_a.lifecycle, "short_term");
        assert_eq!(synced_a.status, "active");
        assert_eq!(synced_a.exposed_count, 0);
        assert_eq!(synced_a.version, woken_b.version);
    }

    #[test]
    fn test_cleanup_proposal_undo_preserves_original_lifecycle() {
        let tmp = TempDirGuard::new("cleanup-undo-lifecycle");
        let store = SevoStore::open(tmp.path.join("sevo-data")).expect("open store");
        let note = store
            .create_note(
                "sevo",
                "阶段性迁移开关清理说明",
                "# 阶段性迁移开关清理说明\n\n- 仅 v0.9 迁移期保留。\n",
            )
            .expect("create short_term note");
        let short_note = store
            .set_note_lifecycle(&note.id, "short_term")
            .expect("set short_term");
        assert_eq!(short_note.lifecycle, "short_term");

        let sub = store
            .submit_change(SubmitChangeInput {
                project: "sevo".to_string(),
                kind: "清理".to_string(),
                title: "清理过时笔记：《阶段性迁移开关清理说明》".to_string(),
                scene: "临时迁移开关已移除".to_string(),
                note_id: Some(short_note.id.clone()),
                target_slug: Some(short_note.slug.clone()),
                before_text: Some(short_note.content.clone()),
                after_text: "".to_string(),
                trigger_hint: Some(short_note.trigger_hint.clone()),
                force_draft: Some(true),
                source_clue_ids: None,
                summary_points: Some(vec!["删除已过期的短期经验".to_string()]),
                ..Default::default()
            })
            .expect("submit cleanup proposal");

        store
            .approve_proposal(&sub.proposal.id)
            .expect("approve cleanup proposal");
        assert!(store.read_note(&short_note.id).is_err());

        let undone = store
            .undo_proposal(&sub.proposal.id)
            .expect("undo cleanup proposal");
        assert_eq!(undone.status, "undone");

        let restored = store
            .read_note(&short_note.id)
            .expect("restored note exists");
        assert_eq!(restored.lifecycle, "short_term");
        assert_eq!(restored.status, "active");
        assert_eq!(restored.content, short_note.content);
    }
