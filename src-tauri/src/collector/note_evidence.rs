use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::store::{
    normalize_dir_path, path_matches_prefix, SessionNoteEvidenceInput,
};

/// 轻量确定性工具调用证据提取器：
/// 从已成功执行的工具调用中提取 `sevo_read`、`sevo_bootstrap`/`sevo_recall` 曝光，
/// 以及直接读盘 `.sevo/.../*.md` 的本地文件路径，供离线回补与实时 `mcp-*` 原地认领。
#[derive(Debug, Default)]
pub(super) struct SessionNoteEvidenceCollector {
    exposed_via_mcp_ids: Vec<String>,
    exposed_seen: HashSet<String>,
    read_via_mcp_ids: Vec<String>,
    read_mcp_seen: HashSet<String>,
    read_file_paths: Vec<String>,
    read_path_seen: HashSet<String>,
    data_dir_low: Option<String>,
}

impl SessionNoteEvidenceCollector {
    pub(super) fn new(data_dir: Option<&Path>) -> Self {
        let data_dir_low = data_dir
            .map(|p| normalize_dir_path(&p.to_string_lossy()).to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        Self {
            data_dir_low,
            ..Default::default()
        }
    }

    pub(super) fn clear(&mut self) {
        self.exposed_via_mcp_ids.clear();
        self.exposed_seen.clear();
        self.read_via_mcp_ids.clear();
        self.read_mcp_seen.clear();
        self.read_file_paths.clear();
        self.read_path_seen.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.exposed_via_mcp_ids.is_empty()
            && self.read_via_mcp_ids.is_empty()
            && self.read_file_paths.is_empty()
    }

    pub(super) fn into_input(self) -> SessionNoteEvidenceInput {
        SessionNoteEvidenceInput {
            exposed_via_mcp_ids: self.exposed_via_mcp_ids,
            read_via_mcp_ids: self.read_via_mcp_ids,
            read_file_paths: self.read_file_paths,
        }
    }

    pub(super) fn observe_tool_call(
        &mut self,
        tool_name: &str,
        input: Option<&Value>,
        output: Option<&str>,
        ok: bool,
    ) {
        if !ok {
            return;
        }
        let tool_lower = tool_name.trim().to_ascii_lowercase();
        if tool_lower.is_empty() {
            return;
        }

        // 兼容 Antigravity 等延迟 MCP 调用包装（call_mcp_tool { ToolName, Arguments }）
        if tool_lower == "call_mcp_tool" || tool_lower.ends_with(":call_mcp_tool") {
            let parsed_input = parse_input_object(input);
            if let Some(obj) = parsed_input.as_ref().and_then(|v| v.as_object()) {
                if let Some(inner_name) = obj
                    .get("ToolName")
                    .or_else(|| obj.get("tool_name"))
                    .or_else(|| obj.get("toolName"))
                    .and_then(|v| v.as_str())
                {
                    let inner_args = obj
                        .get("Arguments")
                        .or_else(|| obj.get("arguments"))
                        .or_else(|| obj.get("args"));
                    self.observe_tool_call(inner_name, inner_args, output, ok);
                    return;
                }
            }
        }

        if matches_mcp_tool(&tool_lower, "sevo_read") {
            let parsed_input = parse_input_object(input);
            let mut extracted = false;
            if let Some(nid) = parsed_input
                .as_ref()
                .and_then(|v| v.as_object())
                .and_then(|obj| {
                    obj.get("note_id")
                        .or_else(|| obj.get("noteId"))
                        .and_then(|v| v.as_str())
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                self.push_read_mcp_id(nid);
                extracted = true;
            }
            if !extracted {
                if let Some(out_str) = output {
                    if let Some(val) = unwrap_mcp_json_output(out_str) {
                        if val.get("filePath").is_some() || val.get("content").is_some() {
                            if let Some(nid) = val
                                .get("id")
                                .or_else(|| val.get("noteId"))
                                .or_else(|| val.get("note_id"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                self.push_read_mcp_id(nid);
                            }
                        }
                    }
                }
            }
            return;
        }

        if matches_mcp_tool(&tool_lower, "sevo_bootstrap")
            || matches_mcp_tool(&tool_lower, "sevo_recall")
        {
            if let Some(out_str) = output {
                if let Some(val) = unwrap_mcp_json_output(out_str) {
                    self.extract_exposed_ids_from_json(&val);
                }
            }
            return;
        }

        if is_file_read_tool(&tool_lower) {
            let parsed_input = parse_input_object(input);
            if let Some(obj) = parsed_input.as_ref().and_then(|v| v.as_object()) {
                for key in [
                    "file_path",
                    "filePath",
                    "path",
                    "Path",
                    "AbsolutePath",
                    "absolute_path",
                    "target_file",
                    "targetFile",
                ] {
                    if let Some(raw_path) = obj
                        .get(key)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if self.is_sevo_note_path(raw_path) {
                            self.push_read_file_path(raw_path);
                        }
                    }
                }
            }
        }
    }

    fn push_read_mcp_id(&mut self, note_id: &str) {
        if self.read_mcp_seen.insert(note_id.to_string()) {
            self.read_via_mcp_ids.push(note_id.to_string());
        }
    }

    fn push_exposed_mcp_id(&mut self, note_id: &str) {
        if self.exposed_seen.insert(note_id.to_string()) {
            self.exposed_via_mcp_ids.push(note_id.to_string());
        }
    }

    fn push_read_file_path(&mut self, raw_path: &str) {
        let key = normalize_dir_path(raw_path).to_ascii_lowercase();
        if !key.is_empty() && self.read_path_seen.insert(key) {
            self.read_file_paths.push(raw_path.to_string());
        }
    }

    fn extract_exposed_ids_from_json(&mut self, val: &Value) {
        if let Some(note_map) = val.get("noteMap").and_then(|v| v.as_array()) {
            for item in note_map {
                let pinned = item.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
                if pinned {
                    continue;
                }
                if let Some(nid) = item
                    .get("noteId")
                    .or_else(|| item.get("note_id"))
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.push_exposed_mcp_id(nid);
                }
            }
        }
        if let Some(items) = val.get("items").and_then(|v| v.as_array()) {
            for item in items {
                let pinned = item.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
                if pinned {
                    continue;
                }
                if let Some(nid) = item
                    .get("noteId")
                    .or_else(|| item.get("note_id"))
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.push_exposed_mcp_id(nid);
                }
            }
        }
    }

    fn is_sevo_note_path(&self, raw_path: &str) -> bool {
        let norm_low = normalize_dir_path(raw_path).to_ascii_lowercase();
        if !norm_low.ends_with(".md") {
            return false;
        }
        if norm_low.contains("/.sevo/")
            || norm_low.starts_with("~/.sevo/")
            || norm_low.starts_with(".sevo/")
        {
            return true;
        }
        self.data_dir_low
            .as_deref()
            .is_some_and(|dd| path_matches_prefix(&norm_low, dd))
    }
}

fn matches_mcp_tool(tool_lower: &str, base: &str) -> bool {
    if tool_lower == base {
        return true;
    }
    let Some(prefix) = tool_lower.strip_suffix(base) else {
        return false;
    };
    prefix.ends_with("__")
        || prefix.ends_with('_')
        || prefix.ends_with('.')
        || prefix.ends_with('/')
        || prefix.ends_with(':')
}

fn is_file_read_tool(tool_lower: &str) -> bool {
    matches!(
        tool_lower,
        "read" | "read_file" | "view_file" | "open_file" | "file_read" | "get_file"
    ) || tool_lower.contains("read")
        || tool_lower.contains("view")
}

fn parse_input_object(input: Option<&Value>) -> Option<Value> {
    let v = input?;
    match v {
        Value::Object(_) => Some(v.clone()),
        Value::String(s) => serde_json::from_str::<Value>(s.trim()).ok(),
        _ => None,
    }
}

fn unwrap_mcp_json_output(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = serde_json::from_str::<Value>(trimmed).ok()?;
    if parsed.is_object() {
        if parsed.get("noteMap").is_some()
            || parsed.get("items").is_some()
            || parsed.get("filePath").is_some()
            || parsed.get("content").and_then(|v| v.as_str()).is_some()
        {
            return Some(parsed);
        }
        // MCP content wrapper: { "content": [{ "type": "text", "text": "{...}" }] }
        if let Some(arr) = parsed.get("content").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                    if let Ok(inner) = serde_json::from_str::<Value>(text.trim()) {
                        if inner.is_object() {
                            return Some(inner);
                        }
                    }
                }
            }
        }
        return Some(parsed);
    }
    if let Some(arr) = parsed.as_array() {
        for item in arr {
            if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                if let Ok(inner) = serde_json::from_str::<Value>(text.trim()) {
                    if inner.is_object() {
                        return Some(inner);
                    }
                }
            }
        }
    }
    None
}
