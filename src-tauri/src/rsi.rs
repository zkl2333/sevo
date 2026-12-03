use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

/// 根据项目绑定的本地目录探测技术栈标签（用于自动匹配「通用」跨项目经验）
pub fn detect_repo_tech_tags(dir_paths: &[String]) -> Vec<String> {
    let mut tags: BTreeSet<String> = BTreeSet::new();

    #[cfg(target_os = "macos")]
    tags.insert("macos".to_string());
    #[cfg(target_os = "windows")]
    tags.insert("windows".to_string());
    #[cfg(target_os = "linux")]
    tags.insert("linux".to_string());

    for raw in dir_paths {
        let root = Path::new(raw.trim());
        if !root.is_dir() {
            continue;
        }
        if root.join("Cargo.toml").is_file() || root.join("src-tauri/Cargo.toml").is_file() {
            tags.insert("rust".to_string());
        }
        if root.join("src-tauri/tauri.conf.json").is_file() || root.join("tauri.conf.json").is_file()
        {
            tags.insert("tauri".to_string());
            tags.insert("rust".to_string());
        }
        if root.join("tsconfig.json").is_file() {
            tags.insert("typescript".to_string());
        }
        if root.join("pyproject.toml").is_file() || root.join("requirements.txt").is_file() {
            tags.insert("python".to_string());
        }
        if root.join("go.mod").is_file() {
            tags.insert("go".to_string());
        }
        if root.join("Dockerfile").is_file()
            || root.join("docker-compose.yml").is_file()
            || root.join("docker-compose.yaml").is_file()
        {
            tags.insert("docker".to_string());
        }
        if root.join("pubspec.yaml").is_file() {
            tags.insert("flutter".to_string());
        }
        if root.join("pom.xml").is_file()
            || root.join("build.gradle").is_file()
            || root.join("build.gradle.kts").is_file()
        {
            tags.insert("java".to_string());
        }
        let pkg_path = root.join("package.json");
        if pkg_path.is_file() {
            tags.insert("node".to_string());
            if let Ok(bytes) = fs::read(&pkg_path) {
                let slice = &bytes[..bytes.len().min(32 * 1024)];
                let lower = String::from_utf8_lossy(slice).to_ascii_lowercase();
                for (needle, tag) in [
                    ("\"react\"", "react"),
                    ("\"vue\"", "vue"),
                    ("\"next\"", "next"),
                    ("\"vite\"", "vite"),
                    ("\"typescript\"", "typescript"),
                    ("\"tailwindcss\"", "tailwind"),
                    ("\"electron\"", "electron"),
                    ("\"@tauri-apps/", "tauri"),
                ] {
                    if lower.contains(needle) {
                        tags.insert(tag.to_string());
                    }
                }
            }
        }
    }

    tags.into_iter().collect()
}

fn contains_ascii_word(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let nlen = needle_lower.len();
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(needle_lower) {
        let abs = start + pos;
        let before_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let after_idx = abs + nlen;
        let after_ok = after_idx >= bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// 判断一篇「通用」笔记是否命中当前项目的技术栈标签
pub fn note_matches_tech_tags(title: &str, trigger_hint: &str, content: &str, tags: &[String]) -> bool {
    let hint = trigger_hint.trim();
    if hint.contains("通用") || hint.contains("所有项目") || hint.contains("全局") {
        return true;
    }
    if tags.is_empty() {
        return false;
    }
    let content_head: String = content.chars().take(400).collect();
    let combined_lower = format!("{title}\n{trigger_hint}\n{content_head}").to_ascii_lowercase();
    for tag in tags {
        let clean = tag.trim().to_ascii_lowercase();
        if clean.is_empty() {
            continue;
        }
        if contains_ascii_word(&combined_lower, &clean) {
            return true;
        }
    }
    false
}

const VALID_ANCHOR_EXTS: &[&str] = &[
    ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go", ".java", ".kt", ".swift",
    ".dart", ".vue", ".svelte", ".css", ".scss", ".json", ".toml", ".yaml", ".yml", ".md", ".sh",
    ".sql", ".html", ".xml", ".gradle",
];

fn normalize_candidate_anchor(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '`' | '\'' | '"' | '(' | ')' | '[' | ']' | ',' | ';'))
        .replace('\\', "/");

    if s.is_empty()
        || s.contains("://")
        || s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("$")
        || s.contains('*')
        || s.contains('?')
        || s.contains(' ')
    {
        return None;
    }
    // 排除 Windows 绝对盘符路径（如 C:/...）
    if s.len() >= 2 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    // 去除 #L10-L20 或 :123 尾缀
    if let Some(idx) = s.find('#') {
        s.truncate(idx);
    }
    if let Some(idx) = s.rfind(':') {
        let suffix = &s[idx + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit() || c == '-') {
            s.truncate(idx);
        }
    }
    if !s.contains('/') || s.contains("..") {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for placeholder in ["path/to/", "foo/bar", "your/", "example/", "<"] {
        if lower.contains(placeholder) {
            return None;
        }
    }
    if !VALID_ANCHOR_EXTS.iter().any(|ext| lower.ends_with(ext)) {
        return None;
    }
    Some(s)
}

/// 从 Markdown 笔记正文中提取相对源码路径锚点（优先行内反引号与 Markdown 链接）
pub fn extract_code_anchors(markdown: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut in_fence = false;

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // 提取反引号片段 `...`
        let mut parts = line.split('`');
        let _ = parts.next();
        let mut inside = true;
        for seg in parts {
            if inside {
                for token in seg.split_whitespace() {
                    if let Some(anchor) = normalize_candidate_anchor(token) {
                        if seen.insert(anchor.to_ascii_lowercase()) {
                            out.push(anchor);
                            if out.len() >= 20 {
                                return out;
                            }
                        }
                    }
                }
            }
            inside = !inside;
        }
    }
    out
}

/// 检查笔记中的相对源码锚点在项目绑定的本地目录中是否已失效（删除或改名）
pub fn find_missing_anchors(markdown: &str, repo_roots: &[String]) -> Vec<String> {
    let existing_roots: Vec<&Path> = repo_roots
        .iter()
        .map(|s| Path::new(s.trim()))
        .filter(|p| p.is_dir())
        .collect();
    if existing_roots.is_empty() {
        return Vec::new();
    }

    let anchors = extract_code_anchors(markdown);
    let mut missing = Vec::new();
    for anchor in anchors {
        let found = existing_roots.iter().any(|root| {
            if root.join(&anchor).exists() {
                return true;
            }
            // 兼容形如 `repo-name/src/App.tsx` 带了一层仓库目录名前缀的写法
            if let Some(root_name) = root.file_name().and_then(|n| n.to_str()) {
                if let Some(stripped) = anchor
                    .strip_prefix(root_name)
                    .and_then(|rest| rest.strip_prefix('/'))
                {
                    if root.join(stripped).exists() {
                        return true;
                    }
                }
            }
            false
        });
        if !found {
            missing.push(anchor);
        }
    }
    missing
}

fn tokenize_for_overlap(text: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let lower = text.to_ascii_lowercase();

    // 1. ASCII 词元（长度 >= 3）
    let mut ascii_buf = String::new();
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            ascii_buf.push(ch);
        } else {
            if ascii_buf.len() >= 3 && !is_ascii_stopword(&ascii_buf) {
                tokens.insert(ascii_buf.clone());
            }
            ascii_buf.clear();
        }
    }
    if ascii_buf.len() >= 3 && !is_ascii_stopword(&ascii_buf) {
        tokens.insert(ascii_buf);
    }

    // 2. 中文双字切片（过滤常见虚词）
    let cjk: Vec<char> = text
        .chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        .collect();
    for win in cjk.windows(2) {
        let bigram: String = win.iter().collect();
        if !is_cjk_stopword(&bigram) {
            tokens.insert(bigram);
        }
    }
    tokens
}

fn is_ascii_stopword(word: &str) -> bool {
    matches!(
        word,
        "the" | "and" | "for" | "with" | "from" | "this" | "that" | "into" | "not" | "error" | "fix"
    )
}

fn is_cjk_stopword(bigram: &str) -> bool {
    matches!(
        bigram,
        "问题" | "处理" | "需要" | "进行" | "使用" | "修改" | "不要" | "可以" | "没有" | "已经" | "当前" | "项目"
    )
}

/// 检测新采集线索是否命中已有笔记（同类踩坑复发）
/// `notes`: `(note_id, title, trigger_hint, content)`
pub fn detect_clue_note_recurrence(
    clue_title: &str,
    clue_summary: &str,
    clue_anchors: &[String],
    notes: &[(String, String, String, String)],
) -> Option<(String, String, String)> {
    let normalized_clue_anchors: Vec<String> = clue_anchors
        .iter()
        .filter_map(|a| {
            let clean = a.trim().replace('\\', "/");
            if clean.is_empty() {
                None
            } else {
                Some(clean.to_ascii_lowercase())
            }
        })
        .collect();

    // 1. 优先按源码锚点重合判定（最高置信度）
    if !normalized_clue_anchors.is_empty() {
        for (note_id, title, _hint, content) in notes {
            let note_anchors = extract_code_anchors(content);
            for na in note_anchors {
                let na_lower = na.to_ascii_lowercase();
                if normalized_clue_anchors
                    .iter()
                    .any(|ca| ca == &na_lower || ca.ends_with(&format!("/{na_lower}")))
                {
                    return Some((
                        note_id.clone(),
                        title.clone(),
                        format!("再次命中已记录源码锚点 {na}"),
                    ));
                }
            }
        }
    }

    // 2. 退回标题与适用场景的词元重合度判定
    let clue_tokens = tokenize_for_overlap(&format!("{clue_title} {clue_summary}"));
    if clue_tokens.len() < 3 {
        return None;
    }

    let mut best: Option<(usize, f64, String, String, Vec<String>)> = None;
    for (note_id, title, trigger_hint, _content) in notes {
        let note_tokens = tokenize_for_overlap(&format!("{title} {trigger_hint}"));
        if note_tokens.is_empty() {
            continue;
        }
        let mut shared: Vec<String> = clue_tokens.intersection(&note_tokens).cloned().collect();
        if shared.len() < 3 {
            continue;
        }
        let min_len = clue_tokens.len().min(note_tokens.len()) as f64;
        let ratio = (shared.len() as f64) / min_len.max(1.0);
        if ratio >= 0.35 {
            shared.sort();
            let replace = match &best {
                None => true,
                Some((best_cnt, best_ratio, _, _, _)) => {
                    shared.len() > *best_cnt || (shared.len() == *best_cnt && ratio > *best_ratio)
                }
            };
            if replace {
                best = Some((shared.len(), ratio, note_id.clone(), title.clone(), shared));
            }
        }
    }

    best.map(|(_, _, note_id, title, shared)| {
        let preview = shared.into_iter().take(4).collect::<Vec<_>>().join(" / ");
        (note_id, title, format!("与已有笔记主题重合（{preview}）"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_repo_tech_tags_and_word_boundary_matching() {
        let dir = std::env::temp_dir().join(format!("sevo-rsi-tags-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src-tauri")).unwrap();
        fs::write(dir.join("src-tauri/Cargo.toml"), "[package]\nname=\"demo\"").unwrap();
        fs::write(dir.join("src-tauri/tauri.conf.json"), "{}").unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"dependencies":{"react":"19.0.0","tailwindcss":"4.0.0"}}"#,
        )
        .unwrap();

        let tags = detect_repo_tech_tags(&[dir.to_string_lossy().to_string()]);
        assert!(tags.contains(&"rust".to_string()));
        assert!(tags.contains(&"tauri".to_string()));
        assert!(tags.contains(&"react".to_string()));
        assert!(tags.contains(&"tailwind".to_string()));

        // Word-boundary check: "go" must NOT match "good" or "mongo"
        let go_tags = vec!["go".to_string()];
        assert!(!note_matches_tech_tags("MongoDB 索引优化", "good practice", "use mongo", &go_tags));
        assert!(note_matches_tech_tags("Go 并发取消规范", "排查 goroutine 泄漏", "", &go_tags));
        assert!(note_matches_tech_tags("任意标题", "所有项目通用", "", &[]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_and_find_missing_anchors() {
        let dir = std::env::temp_dir().join(format!("sevo-rsi-anchors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/App.tsx"), "export default function App() {}").unwrap();

        let md = "改动涉及 `src/App.tsx#L10-L20` 和 `src/DeletedOld.tsx`，忽略 `https://example.com/a.ts` 与 `path/to/demo.ts`。";
        let anchors = extract_code_anchors(md);
        assert_eq!(anchors, vec!["src/App.tsx", "src/DeletedOld.tsx"]);

        let missing = find_missing_anchors(md, &[dir.to_string_lossy().to_string()]);
        assert_eq!(missing, vec!["src/DeletedOld.tsx"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_clue_note_recurrence_by_anchor_and_keywords() {
        let notes = vec![(
            "note-1".to_string(),
            "Tauri macOS 打包缓存失效".to_string(),
            "排查 MACOSX_DEPLOYMENT_TARGET 重复编译时查阅".to_string(),
            "核心配置在 `src-tauri/tauri.conf.json` 与 `.github/workflows/release.yml`".to_string(),
        )];

        // Anchor hit
        let hit1 = detect_clue_note_recurrence(
            "CI 构建很慢",
            "重复编译了两次",
            &["/repo/.github/workflows/release.yml".to_string()],
            &notes,
        )
        .expect("must match by anchor");
        assert_eq!(hit1.0, "note-1");

        // Keyword hit without anchors
        let hit2 = detect_clue_note_recurrence(
            "Tauri macOS 打包重复编译",
            "MACOSX_DEPLOYMENT_TARGET 导致缓存失效",
            &[],
            &notes,
        )
        .expect("must match by keyword overlap");
        assert_eq!(hit2.0, "note-1");
    }
}
