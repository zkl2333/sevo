use std::io::{self, BufRead, BufWriter, Write};
use std::sync::OnceLock;

use serde_json::{json, Value};

use sevo_lib::collector;
use sevo_lib::models::{DropClueInput, SubmitChangeInput};
use sevo_lib::store::{resolve_data_dir, SevoStore};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
static MCP_SESSION_ID: OnceLock<String> = OnceLock::new();

fn resolve_mcp_session_id() -> String {
    for key in [
        "CANVAS_SESSION_NAME",
        "CLAUDE_SESSION_ID",
        "CODEX_THREAD_ID",
        "ANTIGRAVITY_CONVERSATION_ID",
    ] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    let startup_millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("mcp-{}-{}", std::process::id(), startup_millis)
}

fn default_mcp_session_id() -> &'static str {
    MCP_SESSION_ID.get_or_init(resolve_mcp_session_id).as_str()
}

fn current_process_cwd() -> String {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn write_json_line(out: &mut impl Write, payload: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, payload).map_err(io::Error::other)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        },
    })
}

fn tool_ok(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "isError": false,
    })
}

fn tool_err(message: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": message.into(),
            }
        ],
        "isError": true,
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "sevo_bootstrap",
            "description": "进入仓库开始任务前的首轮上下文读取工具：传入当前工作目录 project_path（或显式 project 名），自动按项目映射与 Git/Worktree 规则对齐规范项目，快速返回该项目的「置顶重点」与「按需查阅目录」（仅几百 Token），以及用户整理习惯与全库项目概览。开始开发或排查问题前建议先调用一次，遇到匹配适用场景的条目再用 sevo_read 阅读全文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "可选，显式指定项目名称；若已传 project_path 可留空由 Sevo 自动识别"
                    },
                    "project_path": {
                        "type": "string",
                        "description": "推荐，当前工作目录或代码仓库路径（cwd）；Sevo 会通过项目映射与 Git/Worktree 规则自动识别规范项目"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_recall",
            "description": "按自然语言问题或当前任务意图做多列权重 BM25 精准召回（仅当前项目与适配技术栈的通用经验），返回精简摘要与匹配的用户协作习惯。选中相关条目后请调用 sevo_read(note_id) 读取全文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "当前用户问题、任务描述或排障上下文（支持中英文自然语言）"
                    },
                    "project": {
                        "type": "string",
                        "description": "可选，显式指定当前项目名称用于相关性加权"
                    },
                    "project_path": {
                        "type": "string",
                        "description": "可选，当前工作目录路径；传入后自动解析规范项目名并提升该项目经验权重"
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["personal", "team"],
                        "description": "可选，限定 personal 或 team 范围"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "description": "返回条目上限，默认 5"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_search",
            "description": "搜索 Sevo 本地个人与项目共享笔记，返回命中笔记的 id、title、project、scope、excerpt 与 filePath。开始排障或写文档前优先检索。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "检索关键词（支持中文词组与英文标识符，留空则按项目/范围列出笔记）"
                    },
                    "project": {
                        "type": "string",
                        "description": "按项目过滤，例如：my-app、backend-api、frontend-web"
                    },
                    "project_path": {
                        "type": "string",
                        "description": "可选，本地工作目录或仓库路径；传入后会自动按 Sevo 项目映射或 Git 仓库归属对齐规范项目名"
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["personal", "team"],
                        "description": "笔记范围：personal（个人笔记）或 team（项目共享只读副本），不传则搜全部"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_read",
            "description": "按 note_id 读取 Sevo 笔记的完整 Markdown 正文与元信息，供排查或修改前核对原文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": {
                        "type": "string",
                        "description": "笔记唯一 ID（由 sevo_search 或 sevo_prepare_change 返回）"
                    }
                },
                "required": ["note_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_prepare_change",
            "description": "自进化前置上下文拉取：在踩坑、发现旧知识有误或被用户纠正时先调用此工具。一次性返回该项目现有个人笔记片段（便于决定修正/新增/清理，避免重复新建），以及界面被打回待重写的提案与打回原因。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "所属项目名称，例如：my-app、backend-api、frontend-web（若已传 project_path 可留空自动解析）"
                    },
                    "project_path": {
                        "type": "string",
                        "description": "可选，本地目录或 Git 仓库路径；传入后自动通过项目映射与 Git/Worktree 规则对齐规范项目名"
                    },
                    "query": {
                        "type": "string",
                        "description": "可选检索关键词，用于优先匹配相关现有笔记"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_submit_change",
            "description": "提交知识库变更提案（修正/新增/清理）。入库前会执行硬自检（篇幅与原文命中校验）；自检不通过将直接拦截并返回具体原因，需修正后再提交。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "项目名称，例如：my-app、backend-api、frontend-web"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["修正", "新增", "清理"],
                        "description": "变更类型：修正、新增、清理"
                    },
                    "title": {
                        "type": "string",
                        "description": "提案或新笔记标题"
                    },
                    "scene": {
                        "type": "string",
                        "description": "触发此次沉淀的现场原因/排障背景"
                    },
                    "note_id": {
                        "type": "string",
                        "description": "已有个人笔记 ID；为空且 kind 为「新增」时，采纳后自动创建新 .md 笔记"
                    },
                    "target_slug": {
                        "type": "string",
                        "description": "新建笔记时的期望文件名 slug（仅 note_id 为空时生效，可选）"
                    },
                    "before_text": {
                        "type": "string",
                        "description": "修改或清理已有笔记时的待替换原文精确片段"
                    },
                    "after_text": {
                        "type": "string",
                        "description": "替换后的新内容或新增笔记正文（清理类型可传空字符串）"
                    },
                    "trigger_hint": {
                        "type": "string",
                        "description": "可选，一句话说明适用场景（后续 AI 助手在什么具体开发或排查场景下需要查阅此笔记，建议 ≤50 字）"
                    },
                    "force_draft": {
                        "type": "boolean",
                        "description": "是否强制暂存草稿（默认 false；仅在特殊情况下显式设为 true 才跳过拦截）"
                    },
                    "source_clue_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选，该提案提炼自哪些待处理线索 ID；提交成功后会自动将对应线索标记为 curated 并关联本提案"
                    },
                    "summary_points": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选，2~4 条简明中文改动要点（每条 ≤42 字），直白说明本次新增、修订或清理的核心内容"
                    },
                    "lifecycle": {
                        "type": "string",
                        "enum": ["short_term", "long_term", "preference"],
                        "description": "可选，经验生命周期分级：short_term（特定版本临时绕过/迁移过渡/临时补丁）、long_term（默认，长期架构约束/发布流程/排障根因）、preference（用户明确拍板的长期偏好）"
                    }
                },
                "required": ["project", "kind", "title", "scene", "after_text"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_resubmit_rejected",
            "description": "重写被打回的待处理建议：在读取用户打回原因后，提交重新精炼后的 after_text 并执行自检。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "proposal_id": {
                        "type": "string",
                        "description": "被打回的待处理建议 ID"
                    },
                    "after_text": {
                        "type": "string",
                        "description": "按打回原因和整理习惯重写后的正文内容"
                    },
                    "title": {
                        "type": "string",
                        "description": "可选，同步更新后的提案标题"
                    }
                },
                "required": ["proposal_id", "after_text"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_drop_clue",
            "description": "一线 Agent 轻量投递踩坑/纠偏原始线索至 Sevo 线索池（会执行本地文件路径确定性验真）。一线干活模型请优先使用本工具留存带真实文件路径/日志锚点的客观线索，除非用户要求直接起草完整笔记提案，否则不要直接调用 sevo_submit_change。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "可选，项目名称（若已传 project_path 可留空，Sevo 会自动按显式目录映射或 Git/Worktree 规则解析并对齐规范项目名）"
                    },
                    "project_path": {
                        "type": "string",
                        "description": "可选，本地仓库或工作目录路径，用于自动解析项目归属并核验相对路径锚点是否存在"
                    },
                    "signal_kind": {
                        "type": "string",
                        "enum": ["主动上报", "用户纠正", "踩坑排障"],
                        "description": "线索类型，默认「主动上报」"
                    },
                    "title": {
                        "type": "string",
                        "description": "简短客观的线索标题"
                    },
                    "summary": {
                        "type": "string",
                        "description": "核心现象、纠偏要点或根因结论摘要"
                    },
                    "anchors": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "至少 1 项真实证据锚点（真实文件路径、函数符号、日志索引或排查命令）"
                    },
                    "snippet": {
                        "type": "string",
                        "description": "可选，关键上下文摘录（自动截断在 1200 字以内）"
                    }
                },
                "required": ["title", "summary", "anchors"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_list_clues",
            "description": "总编 Agent 拉取待提炼线索列表，便于核对源码后调用 sevo_submit_change(source_clue_ids) 生成正式提案或用 sevo_dismiss_clue 丢弃噪音。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["pending", "curated", "dismissed", "all"],
                        "description": "按线索状态过滤，默认 pending"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_dismiss_clue",
            "description": "总编 Agent 将无复用价值或一次性琐事线索标记为 dismissed（已丢弃）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clue_id": {
                        "type": "string",
                        "description": "待丢弃的线索 ID"
                    }
                },
                "required": ["clue_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "sevo_scan_sessions",
            "description": "触发一次本机四大会话源（TSpace / Antigravity / Codex / Cursor）只读增量采集，筛出用户纠正与反复报错修通的高价值片段入库线索池，并返回新增统计。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sources": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["tspace", "antigravity", "codex", "cursor"]
                        },
                        "description": "可选，指定要扫描的会话源列表；不传则扫描全部四源"
                    }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("缺少必填字符串参数: {key}"))
}

fn optional_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn optional_str_vec(args: &Value, key: &str) -> Option<Vec<String>> {
    args.get(key).and_then(|v| v.as_array()).map(|arr| {
        arr.iter()
            .filter_map(|item| item.as_str().map(|s| s.to_string()))
            .collect()
    })
}

fn handle_tool_call_with_session(
    store: &SevoStore,
    session_id: &str,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "sevo_bootstrap" => {
            let project = optional_str(args, "project");
            let project_path = optional_str(args, "project_path");
            match store.bootstrap_project(project.as_deref(), project_path.as_deref()) {
                Ok(pack) => {
                    let cwd = project_path.as_deref().unwrap_or("");
                    let pinned_ids: Vec<String> = pack
                        .pinned_rules
                        .iter()
                        .map(|item| item.note_id.clone())
                        .collect();
                    let _ = store.record_session_note_pinned(session_id, cwd, &pinned_ids);
                    let exposed_ids: Vec<String> = pack
                        .note_map
                        .iter()
                        .filter(|item| !item.pinned)
                        .take(30)
                        .map(|item| item.note_id.clone())
                        .collect();
                    let _ = store.record_session_note_exposures(session_id, cwd, &exposed_ids);
                    Ok(tool_ok(json!(pack)))
                }
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_recall" => {
            let query = match required_str(args, "query") {
                Ok(v) => v,
                Err(e) => return Ok(tool_err(e)),
            };
            let project = optional_str(args, "project");
            let project_path = optional_str(args, "project_path");
            let scope = optional_str(args, "scope");
            if let Some(ref s) = scope {
                if !s.is_empty() && s != "personal" && s != "team" {
                    return Ok(tool_err("scope 参数只支持 personal 或 team"));
                }
            }
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(5);
            match store.recall_memories(
                query,
                project.as_deref(),
                project_path.as_deref(),
                scope.as_deref(),
                limit,
                false,
            ) {
                Ok(res) => {
                    let cwd_for_recall = project_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .unwrap_or_else(current_process_cwd);
                    let recalled_ids: Vec<String> = res
                        .items
                        .iter()
                        .filter(|item| !item.pinned && item.status != "dormant")
                        .map(|item| item.id.clone())
                        .collect();
                    if !recalled_ids.is_empty() {
                        let _ = store.record_session_note_exposures(
                            session_id,
                            &cwd_for_recall,
                            &recalled_ids,
                        );
                    }
                    Ok(tool_ok(json!({
                        "query": res.query,
                        "resolvedProject": res.resolved_project,
                        "items": res.items,
                        "hint": "以上为精简摘要；选中真正相关的条目后，请调用 sevo_read(note_id) 读取全文。",
                    })))
                }
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_search" => {
            let query = optional_str(args, "query");
            let project_raw = optional_str(args, "project");
            let project_path = optional_str(args, "project_path");
            let resolved = store.resolve_project_with_optional_path(
                project_raw.as_deref(),
                project_path.as_deref(),
                &[],
            );
            let project = if resolved.trim().is_empty() {
                None
            } else {
                Some(resolved)
            };
            let scope = optional_str(args, "scope");
            if let Some(ref s) = scope {
                if !s.is_empty() && s != "personal" && s != "team" {
                    return Ok(tool_err("scope 参数只支持 personal 或 team"));
                }
            }
            match store.search_notes(query.as_deref(), scope.as_deref(), project.as_deref()) {
                Ok(items) => {
                    let notes: Vec<Value> = items
                        .into_iter()
                        .map(|n| {
                            json!({
                                "id": n.id,
                                "title": n.title,
                                "project": n.project,
                                "scope": n.scope,
                                "excerpt": n.excerpt,
                                "triggerHint": n.trigger_hint,
                                "pinned": n.pinned,
                                "lifecycle": n.lifecycle,
                                "status": n.status,
                                "filePath": n.file_path,
                                "version": n.version,
                                "updatedAt": n.updated_at,
                            })
                        })
                        .collect();
                    Ok(tool_ok(json!({
                        "count": notes.len(),
                        "notes": notes,
                    })))
                }
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_read" => {
            let note_id = match required_str(args, "note_id") {
                Ok(v) => v,
                Err(e) => return Ok(tool_err(e)),
            };
            match store.read_note(note_id) {
                Ok(note) => {
                    let fallback_cwd = current_process_cwd();
                    let recorded = store
                        .record_session_note_read(session_id, &fallback_cwd, &note.id)
                        .unwrap_or(false);
                    let final_note = if recorded || note.status == "dormant" {
                        store.read_note(&note.id).unwrap_or(note)
                    } else {
                        note
                    };
                    Ok(tool_ok(json!(final_note)))
                }
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_prepare_change" => {
            let project = optional_str(args, "project");
            let project_path = optional_str(args, "project_path");
            if project
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
                && project_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                return Ok(tool_err("缺少必填参数：请提供 project 或 project_path"));
            }
            let query = optional_str(args, "query");
            match store.prepare_change_with_path(
                project.as_deref(),
                project_path.as_deref(),
                query.as_deref(),
            ) {
                Ok(res) => Ok(tool_ok(json!(res))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_submit_change" => {
            let project = match required_str(args, "project") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let kind = match required_str(args, "kind") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let title = match required_str(args, "title") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let scene = match required_str(args, "scene") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let after_text = match required_str(args, "after_text") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let input = SubmitChangeInput {
                project,
                kind,
                title,
                scene,
                note_id: optional_str(args, "note_id"),
                target_slug: optional_str(args, "target_slug"),
                before_text: optional_str(args, "before_text"),
                after_text,
                trigger_hint: optional_str(args, "trigger_hint"),
                force_draft: args.get("force_draft").and_then(|v| v.as_bool()),
                source_clue_ids: optional_str_vec(args, "source_clue_ids"),
                summary_points: optional_str_vec(args, "summary_points"),
                lifecycle: optional_str(args, "lifecycle"),
                ..Default::default()
            };
            match store.submit_change(input) {
                Ok(res) => Ok(tool_ok(json!(res))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_resubmit_rejected" => {
            let proposal_id = match required_str(args, "proposal_id") {
                Ok(v) => v,
                Err(e) => return Ok(tool_err(e)),
            };
            let after_text = match required_str(args, "after_text") {
                Ok(v) => v,
                Err(e) => return Ok(tool_err(e)),
            };
            let title = optional_str(args, "title");
            match store.resubmit_rejected(proposal_id, after_text, title.as_deref()) {
                Ok(res) => Ok(tool_ok(json!(res))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_drop_clue" => {
            let project = optional_str(args, "project").unwrap_or_default();
            let fallback_cwd = current_process_cwd();
            let project_path = optional_str(args, "project_path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let trimmed = fallback_cwd.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                });
            if project.trim().is_empty()
                && project_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                return Ok(tool_err("缺少必填参数：请提供 project 或 project_path"));
            }
            let title = match required_str(args, "title") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let summary = match required_str(args, "summary") {
                Ok(v) => v.to_string(),
                Err(e) => return Ok(tool_err(e)),
            };
            let anchors = match optional_str_vec(args, "anchors") {
                Some(v) => v,
                None => return Ok(tool_err("缺少必填数组参数: anchors")),
            };
            let input = DropClueInput {
                project,
                project_path,
                signal_kind: optional_str(args, "signal_kind"),
                title,
                summary,
                anchors,
                snippet: optional_str(args, "snippet"),
                session_id: Some(session_id.to_string()),
            };
            match store.drop_clue(input) {
                Ok(clue) => Ok(tool_ok(json!(clue))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_list_clues" => {
            let status = optional_str(args, "status").unwrap_or_else(|| "pending".to_string());
            let clues = match store.list_clues(Some(status.as_str())) {
                Ok(list) => list,
                Err(err) => return Ok(tool_err(err)),
            };
            Ok(tool_ok(json!({
                "status": status,
                "count": clues.len(),
                "clues": clues,
            })))
        }
        "sevo_dismiss_clue" => {
            let clue_id = match required_str(args, "clue_id") {
                Ok(v) => v,
                Err(e) => return Ok(tool_err(e)),
            };
            match store.dismiss_clue(clue_id) {
                Ok(()) => Ok(tool_ok(json!({
                    "clueId": clue_id,
                    "status": "dismissed"
                }))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        "sevo_scan_sessions" => {
            let sources = optional_str_vec(args, "sources");
            match collector::scan_sessions(store.data_dir(), sources.as_deref()) {
                Ok(res) => Ok(tool_ok(json!(res))),
                Err(err) => Ok(tool_err(err)),
            }
        }
        _ => Err(format!("未知工具: {name}")),
    }
}

fn negotiate_protocol_version(params: Option<&Value>) -> &'static str {
    if let Some(requested) = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(|v| v.as_str())
    {
        for &supported in SUPPORTED_PROTOCOL_VERSIONS {
            if supported == requested {
                return supported;
            }
        }
    }
    DEFAULT_PROTOCOL_VERSION
}

#[cfg(test)]
fn process_request(store: &SevoStore, req: &Value) -> Option<Value> {
    process_request_with_session(store, default_mcp_session_id(), req)
}

fn process_request_with_session(store: &SevoStore, session_id: &str, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = match req.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            return id.map(|req_id| jsonrpc_error(req_id, -32600, "Invalid Request: missing method"));
        }
    };

    // Notifications do not have an id and must not receive a response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }

    let req_id = id.unwrap();
    let params = req.get("params");

    let response = match method {
        "initialize" => {
            let version = negotiate_protocol_version(params);
            jsonrpc_result(
                req_id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "sevo-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Sevo 本地知识库与自进化协作工具集。进入任意仓库开始开发或排查问题前，首轮先调用 sevo_bootstrap(project_path) 读取该项目的置顶重点与笔记索引，遇到匹配适用场景的条目再用 sevo_read 阅读全文（需要关键词深搜时用 sevo_search）；一线协作中发现问题或被用户纠正时，优先调用 sevo_drop_clue 记录带真实路径/日志锚点的原始线索（除非用户明确要求，否则不要直接调用 sevo_submit_change）；整理模式可调用 sevo_scan_sessions 增量采集本机四源会话，并用 sevo_list_clues + sevo_prepare_change 核对源码后调用 sevo_submit_change(source_clue_ids, trigger_hint) 或 sevo_dismiss_clue；被打回项请用 sevo_resubmit_rejected 重写提交。"
                }),
            )
        }
        "ping" => jsonrpc_result(req_id, json!({})),
        "tools/list" => jsonrpc_result(
            req_id,
            json!({
                "tools": tool_definitions()
            }),
        ),
        "tools/call" => {
            let tool_name = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if tool_name.is_empty() {
                jsonrpc_error(req_id, -32602, "Invalid params: missing tool name")
            } else {
                let empty_args = json!({});
                let args = params
                    .and_then(|p| p.get("arguments"))
                    .unwrap_or(&empty_args);
                match handle_tool_call_with_session(store, session_id, tool_name, args) {
                    Ok(result) => jsonrpc_result(req_id, result),
                    Err(msg) => jsonrpc_error(req_id, -32602, msg),
                }
            }
        }
        _ => jsonrpc_error(req_id, -32601, format!("Method not found: {method}")),
    };

    Some(response)
}

fn validate_schema_value(schema: &Value, val: &Value, path: &str) -> Result<(), String> {
    let matches_single_type = |expected: &str| match expected {
        "object" => val.is_object(),
        "array" => val.is_array(),
        "string" => val.is_string(),
        "integer" => val.as_i64().is_some() || val.as_u64().is_some(),
        "number" => val.is_number(),
        "boolean" => val.is_boolean(),
        "null" => val.is_null(),
        _ => true,
    };
    if let Some(expected_type) = schema.get("type").and_then(Value::as_str) {
        if !matches_single_type(expected_type) {
            return Err(format!("字段 `{path}` 类型错误，期望 {expected_type}"));
        }
    } else if let Some(expected_types) = schema.get("type").and_then(Value::as_array) {
        let allowed: Vec<&str> = expected_types.iter().filter_map(Value::as_str).collect();
        if !allowed.is_empty() && !allowed.iter().any(|t| matches_single_type(t)) {
            return Err(format!("字段 `{path}` 类型错误，期望 {allowed:?}"));
        }
    }

    if let Some(enums) = schema.get("enum").and_then(Value::as_array) {
        if !enums.iter().any(|item| item == val) {
            return Err(format!("字段 `{path}` 取值不在允许枚举范围内: {enums:?}"));
        }
    }

    if let Some(obj) = val.as_object() {
        if let Some(req_arr) = schema.get("required").and_then(Value::as_array) {
            for req_key in req_arr.iter().filter_map(Value::as_str) {
                if !obj.contains_key(req_key) {
                    return Err(format!("缺少必填字段 `{path}.{req_key}`"));
                }
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(prop_schema) = props.get(k) {
                    let child_path = if path == "$" {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    validate_schema_value(prop_schema, v, &child_path)?;
                }
            }
        }
    }

    if let Some(arr) = val.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                validate_schema_value(item_schema, item, &format!("{path}[{idx}]"))?;
            }
        }
    }

    Ok(())
}

fn run_submit_sink_server(schema_path: &str, output_path: &str) {
    let schema_val: Value = std::fs::read_to_string(schema_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "type": "object" }));

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();
        let Some(method) = req.get("method").and_then(Value::as_str) else {
            if let Some(req_id) = id {
                let _ = write_json_line(&mut out, &jsonrpc_error(req_id, -32600, "Missing method"));
            }
            continue;
        };
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let req_id = id.unwrap();
        let params = req.get("params");

        let resp = match method {
            "initialize" => {
                let version = negotiate_protocol_version(params);
                jsonrpc_result(
                    req_id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "sevo_submit",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            "ping" => jsonrpc_result(req_id, json!({})),
            "tools/list" => jsonrpc_result(
                req_id,
                json!({
                    "tools": [{
                        "name": "submit_result",
                        "description": "提交最终结构化 JSON 结果。必须严格按照 inputSchema 提供完整合法的字段，提交成功后直接结束本轮回复。",
                        "inputSchema": schema_val
                    }]
                }),
            ),
            "tools/call" => {
                let name = params
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if name != "submit_result" {
                    jsonrpc_result(req_id, tool_err(format!("未知工具 `{name}`，请调用 `submit_result`")))
                } else {
                    let empty_obj = json!({});
                    let args = params
                        .and_then(|p| p.get("arguments"))
                        .unwrap_or(&empty_obj);
                    match validate_schema_value(&schema_val, args, "$") {
                        Ok(()) => match serde_json::to_string(args)
                            .map_err(|e| e.to_string())
                            .and_then(|s| std::fs::write(output_path, s).map_err(|e| e.to_string()))
                        {
                            Ok(()) => jsonrpc_result(
                                req_id,
                                tool_ok(json!({
                                    "ok": true,
                                    "message": "结构化结果已通过校验并保存，请直接简短结束本轮，不要再重复输出 JSON。"
                                })),
                            ),
                            Err(err) => jsonrpc_result(req_id, tool_err(format!("写入结果失败: {err}"))),
                        },
                        Err(validation_err) => jsonrpc_result(
                            req_id,
                            tool_err(format!("结构化字段校验未通过，请修正后重新调用 submit_result：{validation_err}")),
                        ),
                    }
                }
            }
            _ => jsonrpc_error(req_id, -32601, format!("Method not found: {method}")),
        };
        let _ = write_json_line(&mut out, &resp);
    }
}

fn parse_cli_args(args: &[String]) -> (Option<std::path::PathBuf>, Vec<String>) {
    let mut explicit_data_dir: Option<std::path::PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--data-dir" {
            if let Some(val) = args.get(i + 1) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    explicit_data_dir = Some(std::path::PathBuf::from(trimmed));
                }
                i += 2;
                continue;
            }
        } else if let Some(val) = a.strip_prefix("--data-dir=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                explicit_data_dir = Some(std::path::PathBuf::from(trimmed));
            }
            i += 1;
            continue;
        }
        positional.push(args[i].clone());
        i += 1;
    }
    (explicit_data_dir, positional)
}

fn main() {
    sevo_lib::updater::cleanup_stale_windows_mcp_backups();
    let mcp_session_id = default_mcp_session_id();
    let raw_args: Vec<String> = std::env::args().collect();
    let (explicit_data_dir, args) = parse_cli_args(&raw_args);

    if args.first().map(|s| s.as_str()) == Some("submit-sink") {
        let schema_path = args.get(1).map(|s| s.as_str()).unwrap_or("");
        let output_path = args.get(2).map(|s| s.as_str()).unwrap_or("");
        if !schema_path.is_empty() && !output_path.is_empty() {
            run_submit_sink_server(schema_path, output_path);
        }
        return;
    }

    let data_dir = explicit_data_dir.unwrap_or_else(resolve_data_dir);

    if args.first().map(|s| s.as_str()) == Some("hook") {
        let agent = args.get(1).map(|s| s.as_str()).unwrap_or("claude");
        let event = args.get(2).map(|s| s.as_str()).unwrap_or("stop");
        let mut stdin_buf = String::new();
        let _ = io::Read::read_to_string(&mut io::stdin(), &mut stdin_buf);
        let out_val = sevo_lib::agent_hub::run_hook_command(&data_dir, agent, event, &stdin_buf);
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let _ = write_json_line(&mut out, &out_val);
        return;
    }

    if args.first().map(|s| s.as_str()) == Some("call") {
        let tool_name = args.get(1).map(|s| s.as_str()).unwrap_or("");
        let mut stdin_buf = String::new();
        let _ = io::Read::read_to_string(&mut io::stdin(), &mut stdin_buf);
        let call_args: Value = if stdin_buf.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(stdin_buf.trim()).unwrap_or_else(|_| json!({}))
        };
        let out_val = match SevoStore::open(data_dir) {
            Ok(store) => match handle_tool_call_with_session(&store, mcp_session_id, tool_name, &call_args) {
                Ok(result) => json!({ "ok": true, "result": result }),
                Err(err) => json!({ "ok": false, "error": err }),
            },
            Err(err) => json!({ "ok": false, "error": err }),
        };
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let _ = write_json_line(&mut out, &out_val);
        return;
    }

    let store = match SevoStore::open(data_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("[sevo-mcp] 初始化存储失败: {err}");
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => {
                eprintln!("[sevo-mcp] 读取 stdin 失败: {err}");
                break;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = jsonrpc_error(Value::Null, -32700, format!("Parse error: {err}"));
                if let Err(werr) = write_json_line(&mut out, &resp) {
                    eprintln!("[sevo-mcp] 写入 stdout 失败: {werr}");
                    break;
                }
                continue;
            }
        };

        if let Some(resp) = process_request_with_session(&store, mcp_session_id, &req) {
            if let Err(werr) = write_json_line(&mut out, &resp) {
                eprintln!("[sevo-mcp] 写入 stdout 失败: {werr}");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static MCP_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let id = MCP_TEST_SEQ.fetch_add(1, Ordering::SeqCst);
            let p = std::env::temp_dir().join(format!(
                "sevo-mcp-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn open_test_store(dir: &std::path::Path) -> SevoStore {
        SevoStore::open_with_skills_dir(dir.to_path_buf(), dir.join("generated_skills"))
            .expect("open isolated test store")
    }

    #[test]
    fn test_mcp_tools_list_and_clue_to_proposal_workflow() {
        let tmp = TempDirGuard::new("clues-mcp");
        let store = open_test_store(&tmp.0);

        // 1. tools/list exposes all 10 tools
        let list_resp = process_request(
            &store,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names.len(), 11);
        for expected in [
            "sevo_bootstrap",
            "sevo_recall",
            "sevo_search",
            "sevo_read",
            "sevo_prepare_change",
            "sevo_submit_change",
            "sevo_resubmit_rejected",
            "sevo_drop_clue",
            "sevo_list_clues",
            "sevo_dismiss_clue",
            "sevo_scan_sessions",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }

        // 2. sevo_drop_clue -> sevo_list_clues -> sevo_submit_change(source_clue_ids)
        let drop_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "sevo_drop_clue",
                    "arguments": {
                        "project": "Sevo",
                        "title": "MCP 线索流转验证",
                        "summary": "验证一线投递线索后总编可拉取并转为提案",
                        "anchors": ["gateway-client-*"]
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(drop_resp["result"]["isError"], false);
        let clue_val: Value =
            serde_json::from_str(drop_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let clue_id = clue_val["id"].as_str().unwrap().to_string();

        let clues_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "sevo_list_clues",
                    "arguments": { "status": "pending" }
                }
            }),
        )
        .unwrap();
        let clues_payload: Value =
            serde_json::from_str(clues_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(clues_payload["count"], 1);

        let submit_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "sevo_submit_change",
                    "arguments": {
                        "project": "Sevo",
                        "kind": "新增",
                        "title": "MCP 线索闭环说明",
                        "scene": "由线索提炼",
                        "after_text": "- 先用 sevo_drop_clue 上报锚点线索，再由总编提炼提案",
                        "source_clue_ids": [clue_id]
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(submit_resp["result"]["isError"], false);

        let updated = store.get_clue(&clue_id).unwrap();
        assert_eq!(updated.status, "curated");
        assert!(updated.proposal_id.is_some());
    }

    #[test]
    fn test_mcp_project_path_auto_resolves_mapped_and_git_projects() {
        let tmp = TempDirGuard::new("mcp-project-path");
        let store = open_test_store(&tmp.0.join("sevo-data"));

        let repo_web = tmp.0.join("suite-web");
        let repo_api = tmp.0.join("suite-api");
        let repo_unmapped = tmp.0.join("solo-tool");
        fs::create_dir_all(repo_web.join(".git")).unwrap();
        fs::create_dir_all(repo_web.join("src")).unwrap();
        fs::write(repo_web.join("src").join("app.ts"), "export {}").unwrap();
        fs::create_dir_all(repo_api.join(".git")).unwrap();
        fs::create_dir_all(repo_unmapped.join(".git")).unwrap();

        // Merge suite-web & suite-api into one canonical project name
        store
            .add_project_path("统一业务套件", &repo_web.to_string_lossy())
            .expect("bind suite-web");
        store
            .add_project_path("统一业务套件", &repo_api.to_string_lossy())
            .expect("bind suite-api");
        store
            .create_note(
                "统一业务套件",
                "接口鉴权说明",
                "# 接口鉴权说明\n\n请求头必须携带 `X-Suite-Token`。\n",
            )
            .expect("create note");

        // 1. sevo_drop_clue passing only directory name + project_path -> aligned to mapped project
        let drop_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "sevo_drop_clue",
                    "arguments": {
                        "project": "suite-web",
                        "project_path": repo_web.to_string_lossy(),
                        "title": "自动对齐合并项目",
                        "summary": "验证传入子仓目录名也能对齐到映射的逻辑项目",
                        "anchors": ["src/app.ts"]
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(drop_resp["result"]["isError"], false);
        let clue_val: Value =
            serde_json::from_str(drop_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(clue_val["project"], "统一业务套件");

        // 2. sevo_prepare_change omitting `project` and passing `project_path` of second repo -> fetches merged project's notes!
        let prep_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "sevo_prepare_change",
                    "arguments": {
                        "project_path": repo_api.to_string_lossy(),
                        "query": "X-Suite-Token"
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(prep_resp["result"]["isError"], false);
        let prep_val: Value =
            serde_json::from_str(prep_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(prep_val["project"], "统一业务套件");
        assert_eq!(prep_val["existingNotes"].as_array().unwrap().len(), 1);

        // 3. Unmapped Git repo with omitted `project` resolves to its Git repo directory name
        let prep_unmapped = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "sevo_prepare_change",
                    "arguments": {
                        "project_path": repo_unmapped.to_string_lossy()
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(prep_unmapped["result"]["isError"], false);
        let prep_unmapped_val: Value = serde_json::from_str(
            prep_unmapped["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(prep_unmapped_val["project"], "solo-tool");
    }

    #[test]
    fn test_mcp_sevo_bootstrap_and_trigger_hint_submission() {
        let tmp = TempDirGuard::new("mcp-bootstrap");
        let store = open_test_store(&tmp.0.join("sevo-data"));

        let repo_dir = tmp.0.join("order-service");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();
        fs::create_dir_all(repo_dir.join("src")).unwrap();

        store
            .add_project_path("订单中心", &repo_dir.to_string_lossy())
            .expect("bind repo");

        // Submit proposal with trigger_hint via MCP and approve it
        let submit_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {
                    "name": "sevo_submit_change",
                    "arguments": {
                        "project": "订单中心",
                        "kind": "新增",
                        "title": "订单状态机约束",
                        "scene": "修复重复支付回调",
                        "after_text": "- 所有支付回调必须先校验 `trade_no` 幂等键\n- 禁止直接覆盖终态 `PAID`",
                        "trigger_hint": "修改支付回调或订单状态流转逻辑时必读"
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(submit_resp["result"]["isError"], false);
        let submit_val: Value =
            serde_json::from_str(submit_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let prop_id = submit_val["proposal"]["id"].as_str().unwrap().to_string();
        assert_eq!(
            submit_val["proposal"]["triggerHint"].as_str().unwrap(),
            "修改支付回调或订单状态流转逻辑时必读"
        );

        let approved = store.approve_proposal(&prop_id).expect("approve proposal");
        store
            .toggle_note_pin(&approved.updated_note.id, true)
            .expect("pin rule");
        store
            .create_note(
                "订单中心",
                "导出超时排查",
                "# 导出超时排查\n\n- 必须带上 7 天时间窗口过滤\n",
            )
            .expect("create second note");

        // 1. Call sevo_bootstrap with nested subdirectory under mapped repo
        let boot_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {
                    "name": "sevo_bootstrap",
                    "arguments": {
                        "project_path": repo_dir.join("src").to_string_lossy()
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(boot_resp["result"]["isError"], false);
        let pack: Value =
            serde_json::from_str(boot_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(pack["resolvedProject"], "订单中心");
        assert_eq!(pack["matchedBy"], "mapped_path");
        assert_eq!(pack["pinnedRules"].as_array().unwrap().len(), 1);
        assert_eq!(pack["pinnedRules"][0]["title"], "订单状态机约束");
        assert_eq!(
            pack["pinnedRules"][0]["triggerHint"],
            "修改支付回调或订单状态流转逻辑时必读"
        );
        assert!(pack["pinnedRules"][0]["digest"]
            .as_str()
            .unwrap()
            .contains("trade_no"));
        assert_eq!(pack["noteMap"].as_array().unwrap().len(), 2);
        assert_eq!(pack["noteMap"][0]["pinned"], true);
        assert_eq!(pack["noteMap"][1]["pinned"], false);
        assert!(!pack["noteMap"][1]["triggerHint"].as_str().unwrap().is_empty());
        assert_eq!(
            store.read_note(&approved.updated_note.id).unwrap().exposed_count,
            0,
            "pinned rule must not accumulate exposed_count on sevo_bootstrap"
        );
        let unpinned_id = pack["noteMap"][1]["noteId"].as_str().unwrap();
        assert_eq!(
            store.read_note(unpinned_id).unwrap().exposed_count,
            1,
            "unpinned note in noteMap must record 1 exposure on sevo_bootstrap"
        );
        assert!(pack["allProjects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "订单中心"));

        // 2. Call sevo_bootstrap with no args -> overview with allProjects
        let overview_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": {
                    "name": "sevo_bootstrap",
                    "arguments": {}
                }
            }),
        )
        .unwrap();
        assert_eq!(overview_resp["result"]["isError"], false);
        let ov_pack: Value =
            serde_json::from_str(overview_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(ov_pack["resolvedProject"], "");
        assert_eq!(ov_pack["matchedBy"], "overview");
        assert!(ov_pack["noteMap"].as_array().unwrap().is_empty());
        assert!(ov_pack["allProjects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "订单中心"));

        // 3. Call sevo_recall with natural language prompt
        let recall_resp = process_request(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 23,
                "method": "tools/call",
                "params": {
                    "name": "sevo_recall",
                    "arguments": {
                        "query": "帮我排查订单支付回调里 trade_no 重复的问题",
                        "project_path": repo_dir.to_string_lossy(),
                        "limit": 3
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(recall_resp["result"]["isError"], false);
        let recall_val: Value = serde_json::from_str(
            recall_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(recall_val["resolvedProject"], "订单中心");
        let items = recall_val["items"].as_array().unwrap();
        assert!(!items.is_empty());
        assert_eq!(items[0]["title"], "订单状态机约束");
    }

    #[test]
    fn test_submit_sink_schema_validation_catches_invalid_enum_and_missing_fields() {
        let schema = json!({
            "type": "object",
            "properties": {
                "decisions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "clue_id": { "type": "string" },
                            "verdict": { "type": "string", "enum": ["keep", "dismiss"] },
                            "priority": { "type": "integer" },
                            "reason": { "type": "string" }
                        },
                        "required": ["clue_id", "verdict", "priority", "reason"]
                    }
                }
            },
            "required": ["decisions"]
        });

        let ok_val = json!({
            "decisions": [{
                "clue_id": "c-1",
                "verdict": "keep",
                "priority": 5,
                "reason": "明确架构约束"
            }]
        });
        assert!(validate_schema_value(&schema, &ok_val, "$").is_ok());

        let bad_enum = json!({
            "decisions": [{
                "clue_id": "c-1",
                "verdict": "maybe",
                "priority": 5,
                "reason": "非法枚举"
            }]
        });
        let err = validate_schema_value(&schema, &bad_enum, "$").unwrap_err();
        assert!(err.contains("verdict"));

        let missing_req = json!({
            "decisions": [{
                "clue_id": "c-1",
                "verdict": "keep"
            }]
        });
        let err2 = validate_schema_value(&schema, &missing_req, "$").unwrap_err();
        assert!(err2.contains("priority") || err2.contains("reason"));
    }

    #[test]
    fn test_parse_cli_args_supports_optional_data_dir() {
        // Default MCP server without args
        let (d0, p0) = parse_cli_args(&["sevo-mcp".to_string()]);
        assert!(d0.is_none());
        assert!(p0.is_empty());

        // MCP server with --data-dir
        let (d1, p1) = parse_cli_args(&[
            "sevo-mcp".to_string(),
            "--data-dir".to_string(),
            "/Users/alice/.sevo".to_string(),
        ]);
        assert_eq!(d1, Some(std::path::PathBuf::from("/Users/alice/.sevo")));
        assert!(p1.is_empty());

        // Hook subcommand with --data-dir
        let (d2, p2) = parse_cli_args(&[
            "sevo-mcp".to_string(),
            "--data-dir".to_string(),
            "/Users/alice/.sevo".to_string(),
            "hook".to_string(),
            "antigravity".to_string(),
            "prompt".to_string(),
        ]);
        assert_eq!(d2, Some(std::path::PathBuf::from("/Users/alice/.sevo")));
        assert_eq!(p2, vec!["hook", "antigravity", "prompt"]);

        // submit-sink with --data-dir= syntax
        let (d3, p3) = parse_cli_args(&[
            "sevo-mcp".to_string(),
            "--data-dir=/tmp/sevo".to_string(),
            "submit-sink".to_string(),
            "schema.json".to_string(),
            "out.json".to_string(),
        ]);
        assert_eq!(d3, Some(std::path::PathBuf::from("/tmp/sevo")));
        assert_eq!(p3, vec!["submit-sink", "schema.json", "out.json"]);
    }

    #[test]
    fn test_v072_mcp_session_dedup_bootstrap_recall_and_read() {
        let tmp = TempDirGuard::new("v072-mcp-session");
        let store = open_test_store(&tmp.0.join("sevo-data"));
        let repo_dir = tmp.0.join("demo-repo");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();

        store
            .add_project_path("Demo", &repo_dir.to_string_lossy())
            .unwrap();
        let pinned_note = store
            .create_note("Demo", "置顶规则", "# 置顶规则\n\n- 必守规则\n")
            .unwrap();
        store.toggle_note_pin(&pinned_note.id, true).unwrap();
        let normal_note = store
            .create_note(
                "Demo",
                "部署密钥检查",
                "# 部署密钥检查\n\n- 校验 DEPLOY_KEY 环境变量。\n",
            )
            .unwrap();
        let extra_note = store
            .create_note("Demo", "构建日志规范", "# 构建日志规范\n\n- 保留构建日志。\n")
            .unwrap();

        // 1. sevo_bootstrap records pinned without hit_count, exposes unpinned once per session
        for req_id in [1, 2] {
            let resp = process_request_with_session(
                &store,
                "mcp-sess-A",
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "tools/call",
                    "params": {
                        "name": "sevo_bootstrap",
                        "arguments": { "project_path": repo_dir.to_string_lossy() }
                    }
                }),
            )
            .unwrap();
            assert_eq!(resp["result"]["isError"], false);
        }
        assert_eq!(store.read_note(&pinned_note.id).unwrap().hit_count, 0);
        assert_eq!(store.read_note(&pinned_note.id).unwrap().exposed_count, 0);
        assert_eq!(store.read_note(&normal_note.id).unwrap().exposed_count, 1);
        assert_eq!(store.read_note(&extra_note.id).unwrap().exposed_count, 1);

        // 2. sevo_recall returns hint to call sevo_read and does NOT increment hit_count
        let recall_resp = process_request_with_session(
            &store,
            "mcp-sess-A",
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "sevo_recall",
                    "arguments": {
                        "query": "DEPLOY_KEY 部署密钥检查",
                        "project_path": repo_dir.to_string_lossy(),
                        "limit": 3
                    }
                }
            }),
        )
        .unwrap();
        assert_eq!(recall_resp["result"]["isError"], false);
        let recall_val: Value = serde_json::from_str(
            recall_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(recall_val["hint"]
            .as_str()
            .unwrap_or("")
            .contains("sevo_read"));
        assert_eq!(store.read_note(&normal_note.id).unwrap().hit_count, 0);

        // 3. sevo_read increments hit_count once in mcp-sess-A even when called twice,
        //    and increments again in mcp-sess-B
        for (req_id, sess) in [(4, "mcp-sess-A"), (5, "mcp-sess-A"), (6, "mcp-sess-B")] {
            let read_resp = process_request_with_session(
                &store,
                sess,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "tools/call",
                    "params": {
                        "name": "sevo_read",
                        "arguments": { "note_id": normal_note.id }
                    }
                }),
            )
            .unwrap();
            assert_eq!(read_resp["result"]["isError"], false);
        }
        assert_eq!(store.read_note(&normal_note.id).unwrap().hit_count, 2);
    }

    #[test]
    fn test_submit_sink_accepts_dismiss_with_not_applicable_kind_and_no_empty_enums() {
        fn assert_no_empty_enums(v: &Value, path: &str) {
            match v {
                Value::Object(map) => {
                    if let Some(arr) = map.get("enum").and_then(Value::as_array) {
                        assert!(
                            arr.iter()
                                .all(|item| item.as_str().map(|s| !s.is_empty()).unwrap_or(true)),
                            "empty enum string found at {path}: {arr:?}"
                        );
                    }
                    for (k, child) in map {
                        assert_no_empty_enums(child, &format!("{path}.{k}"));
                    }
                }
                Value::Array(arr) => {
                    for (idx, child) in arr.iter().enumerate() {
                        assert_no_empty_enums(child, &format!("{path}[{idx}]"));
                    }
                }
                _ => {}
            }
        }

        let schema = sevo_lib::curator::build_curator_json_schema();
        assert_no_empty_enums(&schema, "$");

        let payload = json!({
            "actions": [{
                "decision": "dismiss",
                "source_clue_ids": ["clue-1"],
                "reason": "已被现有笔记覆盖",
                "kind": "不适用",
                "project": "",
                "title": "",
                "scene": "",
                "target_note_id": "",
                "target_slug": "",
                "before_text": "",
                "after_text": "",
                "trigger_hint": "",
                "summary_points": []
            }]
        });
        assert!(validate_schema_value(&schema, &payload, "$").is_ok());

        let legacy_empty_kind = json!({
            "actions": [{
                "decision": "dismiss",
                "source_clue_ids": ["clue-1"],
                "reason": "旧枚举测试",
                "kind": "",
                "project": "",
                "title": "",
                "scene": "",
                "target_note_id": "",
                "target_slug": "",
                "before_text": "",
                "after_text": "",
                "trigger_hint": ""
            }]
        });
        assert!(validate_schema_value(&schema, &legacy_empty_kind, "$").is_err());
    }

    #[test]
    fn test_step2_mcp_causal_ledger_cwd_and_three_tier_recurrence() {
        let base = std::env::temp_dir().join(format!(
            "sevo-mcp-step2-ledger-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let store = SevoStore::open(base.clone()).unwrap();

        let proc_cwd = current_process_cwd();
        assert!(!proc_cwd.is_empty());
        store.add_project_path("sevo", &proc_cwd).unwrap();

        let n_pinned = store
            .create_note(
                "sevo",
                "置顶心跳超时规则",
                "# 置顶心跳超时规则\n\n- 修改 `src/rsi.rs` 时必须设置重连退避。\n",
            )
            .unwrap();
        store.toggle_note_pin(&n_pinned.id, true).unwrap();

        let n_exposed = store
            .create_note(
                "sevo",
                "按需暴露但未读规则",
                "# 按需暴露但未读规则\n\n- 导出模块 `src/acp.rs` 必须加时间分片过滤。\n",
            )
            .unwrap();

        let n_read = store
            .create_note(
                "sevo",
                "按需点阅后仍踩坑规则",
                "# 按需点阅后仍踩坑规则\n\n- 调用 `src/skill_hub.rs` 时严禁并发重入。\n",
            )
            .unwrap();

        let extract_payload = |val: Value| -> Value {
            let text = val["content"][0]["text"]
                .as_str()
                .expect("tool_ok JSON text payload");
            assert!(
                !val["isError"].as_bool().unwrap_or(false),
                "unexpected MCP tool_err: {text}"
            );
            serde_json::from_str(text).unwrap_or_else(|e| panic!("parse MCP JSON failed ({e}): {text}"))
        };

        // Step 1: sevo_bootstrap binds startup session events (pinned + exposed) for session-ledger-1
        let boot = extract_payload(
            handle_tool_call_with_session(
                &store,
                "session-ledger-1",
                "sevo_bootstrap",
                &json!({ "project_path": proc_cwd }),
            )
            .expect("sevo_bootstrap"),
        );
        assert_eq!(boot["resolvedProject"], "sevo");

        // Step 2: sevo_read records read event with process cwd
        let read_res = extract_payload(
            handle_tool_call_with_session(
                &store,
                "session-ledger-1",
                "sevo_read",
                &json!({ "note_id": n_read.id }),
            )
            .expect("sevo_read"),
        );
        assert_eq!(read_res["id"], n_read.id);

        // Step 3: create unexposed note AFTER bootstrap so it is genuinely missing from session exposure
        let n_unexposed = store
            .create_note(
                "sevo",
                "开局目录未覆盖规则",
                "# 开局目录未覆盖规则\n\n- 迁移 `src/agent_catalog.rs` 时先核对 `UNEXPOSED_CATALOG_GATE` 校验。\n",
            )
            .unwrap();

        // Step 4: sevo_drop_clue omits project_path -> resolves via current_process_cwd() and saves session snapshot
        for (title, anchors) in [
            ("修改 rsi 仍报错", vec!["src/rsi.rs"]),
            ("修改 acp 漏分片", vec!["src/acp.rs"]),
            ("调用 skill_hub 仍并发踩坑", vec!["src/skill_hub.rs"]),
            (
                "迁移 agent_catalog 未触发规则",
                vec!["src/agent_catalog.rs", "UNEXPOSED_CATALOG_GATE"],
            ),
        ] {
            let dropped = extract_payload(
                handle_tool_call_with_session(
                    &store,
                    "session-ledger-1",
                    "sevo_drop_clue",
                    &json!({
                        "title": title,
                        "summary": format!("在 {:?} 排查过程中再次踩坑", anchors),
                        "anchors": anchors,
                        "signal_kind": "踩坑排障"
                    }),
                )
                .expect("sevo_drop_clue"),
            );
            assert_eq!(dropped["project"], "sevo");
        }

        let contacts = store.lookup_session_note_contacts(Some("session-ledger-1"), Some(&proc_cwd));
        assert!(contacts.pinned_ids.contains(&n_pinned.id));
        assert!(contacts.read_ids.contains(&n_read.id));
        assert!(contacts.exposed_unread_ids.contains(&n_exposed.id));
        assert!(!contacts.exposed_unread_ids.contains(&n_read.id));
        assert!(!contacts.exposed_unread_ids.contains(&n_pinned.id));

        let clues = store.list_clues(Some("pending")).unwrap();
        assert_eq!(clues.len(), 4);
        assert!(clues
            .iter()
            .all(|c| c.canonical_thread_id.as_deref() == Some("session-ledger-1")));

        let snap_map = store.load_all_clue_session_contacts();
        for clue in &clues {
            let snap = snap_map.get(&clue.id).expect("clue session snapshot persisted");
            assert!(snap.pinned_ids.contains(&n_pinned.id));
            assert!(snap.read_ids.contains(&n_read.id));
            assert!(snap.exposed_unread_ids.contains(&n_exposed.id));
        }

        let report = store.refresh_rsi_diagnostics().expect("refresh rsi diagnostics");
        let kind_for = |nid: &str| -> String {
            report
                .recurring_pitfalls
                .iter()
                .find(|r| r.note_id == nid)
                .unwrap_or_else(|| panic!("missing recurring item for {nid}"))
                .recurrence_kind
                .clone()
        };
        assert_eq!(kind_for(&n_pinned.id), "post_hit_recurrence");
        assert_eq!(kind_for(&n_read.id), "post_hit_recurrence");
        assert_eq!(kind_for(&n_exposed.id), "exposed_unread");
        assert_eq!(kind_for(&n_unexposed.id), "recall_miss");

        // Verify priority sort: post_hit_recurrence < exposed_unread < recall_miss
        let ranks: Vec<u8> = report
            .recurring_pitfalls
            .iter()
            .map(|r| match r.recurrence_kind.as_str() {
                "post_hit_recurrence" => 0,
                "exposed_unread" => 1,
                _ => 2,
            })
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "unsorted ranks: {ranks:?}");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_sevo_recall_records_unpinned_exposures_without_incrementing_hit_count() {
        let tmp = TempDirGuard::new("mcp-recall-expose");
        let repo_dir = tmp.0.join("recall-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let store = open_test_store(&tmp.0.join("data"));
        store
            .add_project_path("recall-proj", &repo_dir.to_string_lossy())
            .unwrap();

        let pinned = store
            .create_note(
                "recall-proj",
                "置顶部署规范",
                "# 置顶部署规范\n\n检查 DEPLOY_TOKEN_ALPHA 环境变量。\n",
            )
            .unwrap();
        store.toggle_note_pin(&pinned.id, true).unwrap();

        let normal = store
            .create_note(
                "recall-proj",
                "按需部署排障",
                "# 按需部署排障\n\n检查 DEPLOY_TOKEN_ALPHA 与发布脚本权限。\n",
            )
            .unwrap();

        // Call sevo_recall twice in the same MCP session (without prior sevo_bootstrap)
        for req_id in [1, 2] {
            let resp = process_request_with_session(
                &store,
                "mcp-recall-only-1",
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "tools/call",
                    "params": {
                        "name": "sevo_recall",
                        "arguments": {
                            "query": "DEPLOY_TOKEN_ALPHA 部署",
                            "project_path": repo_dir.to_string_lossy(),
                            "limit": 5
                        }
                    }
                }),
            )
            .unwrap();
            assert_eq!(resp["result"]["isError"], false);
        }

        let pinned_after = store.read_note(&pinned.id).unwrap();
        let normal_after = store.read_note(&normal.id).unwrap();
        assert_eq!(pinned_after.exposed_count, 0, "pinned note must not increment exposed_count");
        assert_eq!(pinned_after.hit_count, 0);
        assert_eq!(normal_after.exposed_count, 1, "sevo_recall must record unpinned exposure once per session");
        assert_eq!(normal_after.hit_count, 0, "sevo_recall must never increment hit_count");
    }
}
