pub struct SeedNote {
    pub id: &'static str,
    pub scope: &'static str,
    pub project: &'static str,
    pub slug: &'static str,
    pub title: &'static str,
    pub content: &'static str,
    pub version: u32,
}

pub struct SeedProposal {
    pub id: &'static str,
    pub kind: &'static str,
    pub title: &'static str,
    pub project: &'static str,
    pub target_note_id: &'static str,
    pub source_context: &'static str,
    pub before_text: &'static str,
    pub after_text: &'static str,
    pub compact_after_text: &'static str,
}

pub fn seed_notes() -> Vec<SeedNote> {
    vec![
        SeedNote {
            id: "personal-desktop-client-client-identity",
            scope: "personal",
            project: "桌面客户端",
            slug: "client-identity",
            title: "客户端上报标识说明",
            content: "# 客户端上报标识说明\n\n排查掉线和登录异常时，先核对日志里的上报字段：\n\n- 统一使用 `client_id` 区分终端来源\n- 旧字段 `device_tag` 已废弃，不再用于新版本统计\n- 核对日志索引：`gateway-client-*`\n",
            version: 1,
        },
        SeedNote {
            id: "personal-cloud-console-elk-domains",
            scope: "personal",
            project: "云端控制台",
            slug: "elk-domains",
            title: "常用日志查询入口",
            content: "# 常用日志查询入口\n\n排查多区域与异步订单问题时，按环境选择对应入口：\n\n- 主集群正式环境：`logs.internal.example`\n- 旧版备用入口：`legacy-logs.internal.example`（历史兼容说明，遇到超时可切换）\n- 华东集群环境：`logs-east.internal.example`\n- 华西集群环境：`logs-west.internal.example`\n",
            version: 1,
        },
        SeedNote {
            id: "personal-mobile-app-gray-release-check",
            scope: "personal",
            project: "移动端 App",
            slug: "gray-release-check",
            title: "灰度上线核查步骤",
            content: "# 灰度上线核查步骤\n\n每次发版后需人工打开后台逐项核对以下指标：\n\n1. 进入日志平台筛选 `app_version`\n2. 手动对比近 30 分钟错误率与崩溃率\n3. 确认无批量 `401` 掉线告警后通知群里放量\n",
            version: 1,
        },
        SeedNote {
            id: "personal-desktop-client-reconnect-guide",
            scope: "personal",
            project: "桌面客户端",
            slug: "reconnect-guide",
            title: "断线重连排查要点",
            content: "# 断线重连排查要点\n\n- 先确认本地网络与代理端口是否被占用\n- 检查心跳间隔日志 `ws_heartbeat_timeout`\n- 若连续 3 次握手失败，引导用户导出最近 15 分钟客户端日志\n",
            version: 1,
        },
        SeedNote {
            id: "team-desktop-client-ws-error-codes",
            scope: "team",
            project: "桌面客户端",
            slug: "ws-error-codes",
            title: "WebSocket 常见错误码对照",
            content: "# WebSocket 常见错误码对照\n\n- `4001`：登录态过期，需重新扫码\n- `4003`：同一账号在其他设备抢占登录\n- `4008`：心跳超时，检查本地代理或休眠策略\n",
            version: 14,
        },
        SeedNote {
            id: "team-cloud-console-order-sync-latency",
            scope: "team",
            project: "云端控制台",
            slug: "order-sync-latency",
            title: "订单同步延迟排查清单",
            content: "# 订单同步延迟排查清单\n\n- 先看租户授权凭证是否在有效期内\n- 再查任务队列积压情况，确认是否触发平台限流\n- 补单完成后核对回传时间与平台回调记录\n",
            version: 14,
        },
    ]
}

pub fn seed_proposals() -> Vec<SeedProposal> {
    vec![
        SeedProposal {
            id: "prop-client-identity",
            kind: "修正",
            title: "桌面客户端与移动端上报标识分开写",
            project: "桌面客户端",
            target_note_id: "personal-desktop-client-client-identity",
            source_context: "排查移动端掉线工单时，按笔记里的 client_id 未查到记录；核对源码后确认 PC 端用 pc_client_id，移动端用 mobile_device_id。",
            before_text: "- 统一使用 `client_id` 区分终端来源",
            after_text: "- PC 端日志请筛选 `pc_client_id`（对应前端采集模块中的 PC 上报逻辑，详见 `src/main/telemetry.ts`）\n- 移动端日志请筛选 `mobile_device_id`（移动端使用独立上报通道，排查时请勿与 PC 字段混查）",
            compact_after_text: "- PC 端：`pc_client_id`（`src/main/telemetry.ts`）\n- 移动端：`mobile_device_id`（独立通道，勿混查）",
        },
        SeedProposal {
            id: "prop-remove-old-domain",
            kind: "清理",
            title: "移除已停用的旧域名排查说明",
            project: "云端控制台",
            target_note_id: "personal-cloud-console-elk-domains",
            source_context: "同事按笔记访问 legacy-logs.internal.example 持续超时；运维确认该旧域名上月已下线，移除避免误导。",
            before_text: "- 旧版备用入口：`legacy-logs.internal.example`（历史兼容说明，遇到超时可切换）",
            after_text: "",
            compact_after_text: "",
        },
        SeedProposal {
            id: "prop-gray-script",
            kind: "转脚本",
            title: "灰度上线核查查询固化为命令",
            project: "移动端 App",
            target_note_id: "personal-mobile-app-gray-release-check",
            source_context: "本周连续 3 次发版都在手工筛选 app_version 并统计 401；将固定查询固化为单条核查命令。",
            before_text: "1. 进入日志平台筛选 `app_version`\n2. 手动对比近 30 分钟错误率与崩溃率\n3. 确认无批量 `401` 掉线告警后通知群里放量",
            after_text: "发版后执行一键核查脚本检查最近 30 分钟的错误率、崩溃率与 401 告警情况：\n```bash\npnpm check:gray --version <版本号> --window 30m\n```\n当脚本返回错误率低于 0.5% 且无批量 401 掉线记录时，即可通知群内继续放量。",
            compact_after_text: "执行核查命令（`scripts/check_gray_release.py`）：\n```bash\npnpm check:gray --version <版本号> --window 30m\n```\n错误率 `< 0.5%` 且无批量 `401` 即放量。",
        },
    ]
}

pub fn seed_habits() -> Vec<(&'static str, &'static str)> {
    vec![
        ("结论直接给字段名或命令，不写铺垫废话", "初始习惯"),
        ("涉及多端差异时，PC 与移动端分点写清", "初始习惯"),
    ]
}
