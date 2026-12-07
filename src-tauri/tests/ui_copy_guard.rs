use std::fs;
use std::path::{Path, PathBuf};

const BANNED_JARGON: &[&str] = &[
    "自主演进态势",
    "演进态势",
    "免疫雷达",
    "神经矩阵",
    "演进账本",
    "飞轮",
    "代谢",
    "因果账本",
    "因果链",
    "自动闭环",
];

const DEPRECATED_TERMS: &[&str] = &[
    "Agent 接入",
    "本机 Agent",
    "自定义 Agent",
    "多 Agent",
    "跨 Agent",
    "多团队隔离",
    "物理隔离",
    "永不越界",
    "团队协作",
    "项目协作",
];

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../src")
}

fn collect_tsx_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| {
        panic!("无法读取目录 {}: {e}", dir.display());
    });
    for entry in entries {
        let entry = entry.expect("读取目录项失败");
        let path = entry.path();
        if path.is_dir() {
            collect_tsx_recursive(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("tsx") {
            out.push(path);
        }
    }
}

fn collect_ui_tsx_files() -> Vec<(String, PathBuf)> {
    let root = src_root();
    let app_tsx = root.join("App.tsx");
    assert!(app_tsx.is_file(), "缺少文件: {}", app_tsx.display());

    let components_dir = root.join("components");
    assert!(
        components_dir.is_dir(),
        "缺少目录: {}",
        components_dir.display()
    );

    let mut files = vec![app_tsx];
    collect_tsx_recursive(&components_dir, &mut files);
    files.sort();

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    files
        .into_iter()
        .map(|abs| {
            let rel = abs
                .strip_prefix(&repo_root)
                .unwrap_or(&abs)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, abs)
        })
        .collect()
}

/// 剥离 TSX 中的 `//` 行注释与 `/* ... */`（含 `{/* ... */}`）块注释，同时保留换行符以维持原始行号。
fn strip_tsx_comments(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(source.len());

    let mut i = 0;
    let mut in_block_comment = false;
    let mut in_line_comment = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    while i < len {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if in_block_comment {
            if ch == '*' && next == Some('/') {
                out.push(' ');
                out.push(' ');
                in_block_comment = false;
                i += 2;
            } else {
                out.push(if ch == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }

        if in_line_comment {
            if ch == '\n' {
                out.push('\n');
                in_line_comment = false;
            }
            i += 1;
            continue;
        }

        if let Some(q) = quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q || (q != '`' && ch == '\n') {
                quote = None;
            }
            i += 1;
            continue;
        }

        if ch == '/' && next == Some('*') {
            out.push(' ');
            out.push(' ');
            in_block_comment = true;
            i += 2;
            continue;
        }

        if ch == '/' && next == Some('/') {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            // 保留 URL（http:// / https://）以及正则转义斜杠（\/）
            if prev != Some(':') && prev != Some('\\') {
                in_line_comment = true;
                i += 2;
                continue;
            }
        }

        if ch == '\'' || ch == '"' || ch == '`' {
            quote = Some(ch);
            escaped = false;
        }

        out.push(ch);
        i += 1;
    }

    out
}

fn strip_quoted_attr_value(line: &str, attr_prefix: &str) -> String {
    let mut result = line.to_string();
    for quote in ['"', '\''] {
        let needle = format!("{attr_prefix}={quote}");
        while let Some(start) = result.find(&needle) {
            let value_start = start + needle.len();
            if let Some(rel_end) = result[value_start..].find(quote) {
                let end = value_start + rel_end + 1;
                result.replace_range(start..end, "");
            } else {
                // 属性值跨行或未闭合时剥离当前行该属性片段
                result.truncate(start);
                break;
            }
        }
    }
    result
}

/// 剥离非视觉无障碍属性（`aria-label=` / `ariaLabel=`），保留同行的其他可见文案。
fn strip_non_visual_a11y_attrs(line: &str) -> String {
    let trimmed = line.trim_start();
    if trimmed.starts_with("aria-label=") || trimmed.starts_with("ariaLabel=") {
        return String::new();
    }
    let without_kebab = strip_quoted_attr_value(line, "aria-label");
    strip_quoted_attr_value(&without_kebab, "ariaLabel")
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
            | '「'
            | '」'
            | '『'
            | '』'
            | '，'
            | '。'
            | '：'
            | '；'
            | '！'
            | '？'
            | '、'
    )
}

fn is_ascii_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// 检测面向用户的中文文案或 JSX 标签文本中暴露的裸 `"P2P"`，
/// 同时放行 `P2pState`、`p2p`、`onOpenP2p`、`'p2p'`、`P2P_PORT` 等代码标识符。
fn contains_user_facing_p2p(line: &str) -> bool {
    let has_cjk = line.chars().any(is_cjk);
    let bytes = line.as_bytes();
    let needle = b"P2P";
    let mut pos = 0;

    while let Some(rel) = line[pos..].find("P2P") {
        let idx = pos + rel;
        let before = line[..idx].chars().next_back();
        let after = line[idx + needle.len()..].chars().next();

        let standalone = !before.is_some_and(is_ascii_ident_char)
            && !after.is_some_and(is_ascii_ident_char);

        if standalone {
            let inside_jsx_tag_text =
                line[..idx].rfind('>') > line[..idx].rfind('<') && line[idx + 3..].contains('<');
            let quoted_literal = matches!((before, after), (Some('「'), Some('」')) | (Some('『'), Some('』')));
            if has_cjk || inside_jsx_tag_text || quoted_literal {
                return true;
            }
        }

        pos = idx + needle.len();
        if pos >= bytes.len() {
            break;
        }
    }

    false
}

#[test]
fn test_ui_has_no_banned_jargon() {
    let files = collect_ui_tsx_files();
    let mut violations = Vec::new();

    for (rel, path) in files {
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()));
        let stripped = strip_tsx_comments(&content);

        for (idx, line) in stripped.lines().enumerate() {
            for &word in BANNED_JARGON {
                if line.contains(word) {
                    violations.push(format!("{rel}:{}: 命中禁词 {word}", idx + 1));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "发现前端 UI 禁用装腔黑话:\n{}",
        violations.join("\n")
    );
}

#[test]
fn test_ui_uses_unified_terminology() {
    let files = collect_ui_tsx_files();
    let mut violations = Vec::new();

    for (rel, path) in files {
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()));
        let stripped = strip_tsx_comments(&content);

        for (idx, line) in stripped.lines().enumerate() {
            for &term in DEPRECATED_TERMS {
                if line.contains(term) {
                    violations.push(format!("{rel}:{}: 命中已废弃术语 {term}", idx + 1));
                }
            }
            if contains_user_facing_p2p(line) {
                violations.push(format!(
                    "{rel}:{}: 用户可见文案暴露裸 \"P2P\"（请改用「加密直连」或「我的设备」）",
                    idx + 1
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "发现前端 UI 术语红线违规:\n{}",
        violations.join("\n")
    );
}

#[test]
fn test_ui_has_no_explanatory_fullwidth_parentheses() {
    let files = collect_ui_tsx_files();
    let mut violations = Vec::new();

    for (rel, path) in files {
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()));
        let stripped = strip_tsx_comments(&content);

        for (idx, line) in stripped.lines().enumerate() {
            let cleaned = strip_non_visual_a11y_attrs(line);
            if cleaned.contains('（') || cleaned.contains('）') {
                violations.push(format!(
                    "{rel}:{}: 命中说明性全角括号: {}",
                    idx + 1,
                    cleaned.trim()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "发现前端 UI 说明性全角括号文案:\n{}",
        violations.join("\n")
    );
}
