use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

const VALID_ANCHOR_EXTS: &[&str] = &[
    ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go", ".java", ".kt", ".kts",
    ".swift", ".dart", ".vue", ".svelte", ".css", ".scss", ".json", ".toml", ".yaml", ".yml",
    ".md", ".sh", ".ps1", ".sql", ".html", ".xml", ".gradle", ".plist", ".xcconfig",
];

const GENERIC_BASENAMES: &[&str] = &[
    "index.ts",
    "index.tsx",
    "index.js",
    "index.jsx",
    "index.html",
    "index.css",
    "main.rs",
    "main.ts",
    "main.tsx",
    "lib.rs",
    "mod.rs",
    "app.tsx",
    "app.ts",
    "package.json",
    "tsconfig.json",
    "cargo.toml",
    "readme.md",
];

const REPO_ROOT_MARKERS: &[&str] = &[
    "/src-tauri/",
    "/src/",
    "/packages/",
    "/apps/",
    "/scripts/",
    "/.github/",
    "/ios/",
    "/android/",
    "/tests/",
    "/test/",
    "/lib/",
    "/cmd/",
    "/internal/",
];

const INTERNAL_NOISE_PATH_MARKERS: &[&str] = &[
    "/.gemini/",
    "/.canvas-dev/",
    "/.sevo/",
    "/.codex/",
    "/.claude/",
    "/delegation_artifacts/",
    "/node_modules/",
    "/target/debug/",
    "/target/release/",
];

const HISTORICAL_REMOVED_MARKERS: &[&str] = &[
    "已删除",
    "已清理",
    "已移除",
    "已不存在",
    "不再存在",
    "已废弃",
    "已弃用",
    "已下线",
    "已迁出",
    "已迁移至",
    "已合并至",
    "已合并入",
    "已拆分为",
    "已重命名",
    "不再使用",
    "勿恢复",
    "不要恢复",
    "切勿恢复",
];

/// 从路径中识别 `<repo>.worktrees/<branch>` 并提取主仓库名（即使该 worktree 目录已删除）
pub fn extract_repo_from_worktree_path(raw: &str) -> Option<String> {
    let norm = raw.trim().replace('\\', "/");
    for seg in norm.split('/') {
        let s = seg.trim();
        if let Some(repo) = s.strip_suffix(".worktrees") {
            let clean = repo.trim();
            if !clean.is_empty() && !is_ephemeral_or_bogus_project_name(clean) {
                return Some(clean.to_string());
            }
        }
    }
    None
}

/// 判断目录名是否为会话 UUID、Bot ID、临时 worktree 名或系统噪音名（不应作为逻辑项目名）
pub fn is_ephemeral_or_bogus_project_name(name: &str) -> bool {
    let clean = name.trim();
    if clean.is_empty() || clean.starts_with('.') {
        return true;
    }
    let lower = clean.to_ascii_lowercase();

    // 常见系统/临时/非项目字面量
    if matches!(
        lower.as_str(),
        "null"
            | "undefined"
            | "none"
            | "scratch"
            | "bin"
            | "sbin"
            | "etc"
            | "opt"
            | "var"
            | "usr"
            | "dev"
            | "private"
            | "volumes"
            | "system"
            | "local"
            | "homebrew"
            | "javavirtualmachines"
            | "worktrees"
            | "tmp"
            | "temp"
            | "cache"
            | "logs"
            | "artifacts"
            | "brain"
            | "sessions"
            | "desktop"
            | "downloads"
            | "documents"
            | "library"
            | "applications"
            | "users"
            | "home"
            | "root"
    ) {
        return true;
    }

    // 标准 UUID: 8-4-4-4-12 十六进制
    if clean.len() == 36 {
        let parts: Vec<&str> = clean.split('-').collect();
        if parts.len() == 5
            && parts[0].len() == 8
            && parts[1].len() == 4
            && parts[2].len() == 4
            && parts[3].len() == 4
            && parts[4].len() == 12
            && parts
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return true;
        }
    }

    // TSpace Bot / Chat / Session ID
    if let Some(hex) = lower.strip_prefix("bot-") {
        if hex.len() >= 8 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return true;
        }
    }
    if lower.starts_with("chat-") {
        if let Some(tail) = lower.rsplit('-').next() {
            if tail.len() >= 8 && tail.chars().all(|c| c.is_ascii_hexdigit()) {
                return true;
            }
        }
    }
    if lower.starts_with("s_") {
        let parts: Vec<&str> = lower.split('_').collect();
        if parts.len() >= 3
            && parts[1].len() >= 6
            && parts[2].len() >= 12
            && parts[1..].iter().all(|p| p.chars().all(|c| c.is_ascii_alphanumeric()))
        {
            return true;
        }
    }

    // 自动生成的临时 worktree 目录名：wt-1201-131623
    if let Some(rest) = lower.strip_prefix("wt-") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '-') {
            return true;
        }
    }

    false
}

/// 清洗并归一化线索锚点（处理 Markdown 链接、file:/// URI、行号后缀、worktree 绝对路径与噪音过滤）
pub fn clean_clue_anchor(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return None;
    }

    // 1. 拆解 Markdown 链接：`[label](target)` 或被拆断的 `label](target)`
    if let Some(idx) = s.find("](") {
        let after = &s[idx + 2..];
        let target = if let Some(close) = after.find(')') {
            &after[..close]
        } else {
            after
        };
        s = target.trim().to_string();
    }

    // 2. 去除首尾包裹符号与 Python 原始/格式化字符串前缀（如 r'C:/...'）
    for prefix in ["r'", "r\"", "f'", "f\"", "b'", "b\"", "u'", "u\""] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
            break;
        }
    }
    s = s
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '`' | '\'' | '"' | '(' | ')' | '[' | ']' | ',' | ';' | ':' | '。' | '，' | '；'
            )
        })
        .to_string();

    if s.is_empty() || s.len() > 220 {
        return None;
    }

    // 3. 过滤 URL、协议相对链接（//domain/...）、变量、带中文标点/空格的整句伪路径
    let lower_init = s.to_ascii_lowercase();
    if lower_init.starts_with("http://")
        || lower_init.starts_with("https://")
        || lower_init.starts_with("//")
        || lower_init.starts_with("source:")
        || s.starts_with('$')
        || s.starts_with('~')
        || s.contains(['）', '（', '：', '，', '。', '、', '！', '？'])
    {
        return None;
    }
    let cjk_count = s.chars().filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c)).count();
    if cjk_count >= 4 && !s.ends_with(".md") && !s.ends_with(".mdc") {
        return None;
    }
    if let Some(rest) = s.strip_prefix("file:///") {
        s = format!("/{}", percent_decode_simple(rest));
        // 兼容 Windows file:///C:/...
        if s.len() >= 3
            && s.starts_with('/')
            && s.as_bytes()[1].is_ascii_alphabetic()
            && s.as_bytes()[2] == b':'
        {
            s = s[1..].to_string();
        }
    } else if let Some(rest) = s.strip_prefix("file://") {
        s = percent_decode_simple(rest);
    }

    // 4. 拒绝代码表达式、正则碎片、Markdown 富文本、空白/换行、中文标点
    if s.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | '{' | '}' | '|' | '?' | '*' | '<' | '>' | '=' | '`' | '（' | '）' | '「' | '」' | '【' | '】'
            )
    }) || s.contains("**")
        || s.contains("\\n")
        || s.contains("..")
    {
        return None;
    }

    // 若包含非 ASCII 字符且不是正常路径（如夹杂中文句段），直接过滤
    if !s.is_ascii() {
        return None;
    }

    // 5. 统一斜杠，去掉 #L10-L20 / :123-145 行号后缀
    s = s.replace('\\', "/");
    if let Some(idx) = s.find('#') {
        s.truncate(idx);
    }
    if let Some(idx) = s.rfind(':') {
        let suffix = &s[idx + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit() || c == '-') {
            s.truncate(idx);
        }
    }
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }

    // 拒绝纯目录名（尾部为 `/`）
    if s.is_empty() || s.ends_with('/') {
        return None;
    }

    let lower = s.to_ascii_lowercase();
    for noise in INTERNAL_NOISE_PATH_MARKERS {
        if lower.contains(noise) {
            return None;
        }
    }
    for placeholder in ["path/to/", "foo/bar", "your/", "example/"] {
        if lower.contains(placeholder) {
            return None;
        }
    }

    // 6. 路径类锚点：若为绝对路径或含 worktree，尽量收敛成干净的仓库相对路径
    if s.contains('/') {
        if !VALID_ANCHOR_EXTS.iter().any(|ext| lower.ends_with(ext)) {
            return None;
        }
        // 去除 `<repo>.worktrees/<branch>/` 前缀
        if let Some(wt_pos) = lower.find(".worktrees/") {
            let after_wt = &s[wt_pos + ".worktrees/".len()..];
            if let Some(slash) = after_wt.find('/') {
                let rel = after_wt[slash + 1..].trim_start_matches('/');
                if !rel.is_empty() {
                    return Some(rel.to_string());
                }
            }
        }
        // 绝对路径收敛到常见仓库根标记（`/src/`, `/src-tauri/`, `/.github/` 等）
        let is_abs = s.starts_with('/')
            || (s.len() >= 2 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic());
        if is_abs {
            for marker in REPO_ROOT_MARKERS {
                if let Some(pos) = lower.rfind(marker) {
                    let rel = s[pos + 1..].trim_start_matches('/');
                    if !rel.is_empty() {
                        return Some(rel.to_string());
                    }
                }
            }
            // 其他绝对路径若无法收敛为相对源码路径，仅保留其文件名（避开裸系统路径污染）
            if let Some(leaf) = s.rsplit('/').next().filter(|l| !l.is_empty()) {
                return Some(leaf.to_string());
            }
            return None;
        }
        return Some(s);
    }

    // 7. 单文件名（如 `room-intel.ts`, `Cargo.toml`）
    if VALID_ANCHOR_EXTS.iter().any(|ext| lower.ends_with(ext)) && s.len() >= 4 {
        return Some(s);
    }

    // 8. 独立代码标识符 / 常量 / 错误码（含下划线，纯 ASCII 标识符，长度 5..80）
    if s.len() >= 5
        && s.len() <= 80
        && s.contains('_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && s.chars().any(|c| c.is_ascii_alphabetic())
    {
        return Some(s);
    }

    None
}

fn percent_decode_simple(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 批量清洗并去重线索锚点列表
pub fn clean_clue_anchors(raw_anchors: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in raw_anchors {
        if let Some(clean) = clean_clue_anchor(raw) {
            if seen.insert(clean.to_ascii_lowercase()) {
                out.push(clean);
                if out.len() >= 10 {
                    break;
                }
            }
        }
    }
    out
}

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
            tags.insert("javascript".to_string());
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
        if root.join("Package.swift").is_file() || root.join("ios").is_dir() {
            tags.insert("swift".to_string());
            tags.insert("ios".to_string());
        }
        if root.join("android").is_dir()
            || root.join("AndroidManifest.xml").is_file()
            || root.join("app/src/main/AndroidManifest.xml").is_file()
        {
            tags.insert("android".to_string());
            tags.insert("kotlin".to_string());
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
            tags.insert("javascript".to_string());
            if let Ok(bytes) = fs::read(&pkg_path) {
                let slice = &bytes[..bytes.len().min(32 * 1024)];
                let lower = String::from_utf8_lossy(slice).to_ascii_lowercase();
                for (needle, tag) in [
                    ("\"react\"", "react"),
                    ("\"vue\"", "vue"),
                    ("\"next\"", "next"),
                    ("\"svelte\"", "svelte"),
                    ("\"vite\"", "vite"),
                    ("\"typescript\"", "typescript"),
                    ("\"tailwindcss\"", "tailwind"),
                    ("\"electron\"", "electron"),
                    ("\"@tauri-apps/", "tauri"),
                    ("\"@base-ui/", "ui"),
                    ("\"screeps", "screeps"),
                    ("\"@types/screeps\"", "screeps"),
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

/// 识别一篇「通用」笔记显式绑定的技术栈集合（若为空，代表该笔记是语言/框架无关的普适经验）
fn detect_note_mentioned_tech_tags(title: &str, trigger_hint: &str, content: &str) -> Vec<&'static str> {
    let content_head: String = content.chars().take(400).collect();
    let combined_lower = format!("{title}\n{trigger_hint}\n{content_head}").to_ascii_lowercase();
    let mut mentioned: Vec<&'static str> = Vec::new();
    const RULES: &[(&[&str], &str)] = &[
        (&["rust", "cargo", "rustc"], "rust"),
        (&["tauri"], "tauri"),
        (&["typescript", "ts"], "typescript"),
        (&["javascript", "js", "node", "nodejs", "npm", "pnpm"], "javascript"),
        (&["react", "jsx", "tsx"], "react"),
        (&["vue"], "vue"),
        (&["svelte"], "svelte"),
        (&["next", "nextjs"], "next"),
        (&["tailwind", "tailwindcss"], "tailwind"),
        (&["electron"], "electron"),
        (&["python", "pytest", "pip"], "python"),
        (&["go", "golang", "goroutine"], "go"),
        (&["java", "gradle", "maven"], "java"),
        (&["kotlin"], "kotlin"),
        (&["android"], "android"),
        (&["swift", "xcode", "ios", "testflight"], "ios"),
        (&["flutter", "dart"], "flutter"),
        (&["docker", "dockerfile"], "docker"),
        (&["screeps"], "screeps"),
    ];
    for (needles, canonical) in RULES {
        if needles
            .iter()
            .any(|needle| contains_ascii_word(&combined_lower, needle))
        {
            mentioned.push(*canonical);
        }
    }
    mentioned
}

/// 判断一篇「通用」笔记是否命中当前项目的技术栈标签
/// - 显式写明「通用/所有项目/全局」→ 直接命中
/// - 若笔记绑定了特定技术栈（如 JS/TS、Rust、Go、iOS）→ 仅当目标仓库具备对应技术栈标签时命中
/// - 若笔记不依赖特定语言/框架（普适工作流规范，如 Context7 查文档、核实维护状态）→ 对所有项目命中
pub fn note_matches_tech_tags(title: &str, trigger_hint: &str, content: &str, tags: &[String]) -> bool {
    let hint = trigger_hint.trim();
    if hint.contains("通用") || hint.contains("所有项目") || hint.contains("全局") {
        return true;
    }
    let mentioned = detect_note_mentioned_tech_tags(title, trigger_hint, content);
    if mentioned.is_empty() {
        return true;
    }
    if tags.is_empty() {
        return false;
    }
    let repo_tags_lower: HashSet<String> = tags
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    mentioned.iter().any(|t| repo_tags_lower.contains(*t))
}

fn normalize_candidate_anchor(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '`' | '\''
                    | '"'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | ','
                    | ';'
                    | ':'
                    | '。'
                    | '，'
                    | '；'
                    | '：'
                    | '、'
                    | '（'
                    | '）'
                    | '「'
                    | '」'
                    | '【'
                    | '】'
            )
        })
        .replace('\\', "/");

    if s.is_empty()
        || !s.is_ascii()
        || s.contains("://")
        || s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with('$')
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

fn extract_anchors_from_fragment<F>(fragment: &str, mut push_anchor: F) -> bool
where
    F: FnMut(String) -> bool,
{
    let mut parts = fragment.split('`');
    let mut inside = false;
    for seg in &mut parts {
        if inside {
            for token in seg.split_whitespace() {
                if let Some(anchor) = normalize_candidate_anchor(token) {
                    if push_anchor(anchor) {
                        return true;
                    }
                }
            }
        } else {
            // 扫描 Markdown 链接 `[label](target)` 中的本地相对/文件链接
            let mut rest = seg;
            while let Some(pos) = rest.find("](") {
                let after = &rest[pos + 2..];
                if let Some(close) = after.find(')') {
                    let target = after[..close].trim();
                    if let Some(clean) = clean_clue_anchor(target) {
                        if clean.contains('/') && push_anchor(clean) {
                            return true;
                        }
                    }
                    rest = &after[close + 1..];
                } else {
                    break;
                }
            }

            // 扫描正文中的裸相对源码路径（如 `src/config/profiles/official.ts`）
            for token in seg.split(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '（' | '）'
                            | '，'
                            | '。'
                            | '、'
                            | '；'
                            | '：'
                            | '「'
                            | '」'
                            | '【'
                            | '】'
                            | '('
                            | ')'
                            | ','
                            | ';'
                    )
            }) {
                if !token.contains('/') {
                    continue;
                }
                if let Some(anchor) = normalize_candidate_anchor(token) {
                    if push_anchor(anchor) {
                        return true;
                    }
                }
            }
        }
        inside = !inside;
    }
    false
}

fn contains_historical_removed_marker(text: &str, include_ascii: bool) -> bool {
    if HISTORICAL_REMOVED_MARKERS.iter().any(|m| text.contains(m)) {
        return true;
    }
    if include_ascii {
        let lower = text.to_ascii_lowercase();
        if contains_ascii_word(&lower, "removed")
            || contains_ascii_word(&lower, "deleted")
            || contains_ascii_word(&lower, "deprecated")
        {
            return true;
        }
    }
    false
}

fn subclause_marks_legacy_path(subclause: &str) -> bool {
    ["原 ", "原`", "旧 ", "旧`", "废弃", "移除", "清理", "删除"]
        .iter()
        .any(|m| subclause.contains(m))
}

fn strip_negative_parenthetical_spans(line: &str) -> String {
    let mut negative_ranges: Vec<(usize, usize)> = Vec::new();
    let mut stack: Vec<(usize, bool)> = Vec::new();
    let mut in_backtick = false;
    let mut prev_char: Option<char> = None;

    for (idx, ch) in line.char_indices() {
        if ch == '`' {
            in_backtick = !in_backtick;
            prev_char = Some(ch);
            continue;
        }
        if !in_backtick {
            if ch == '（' || ch == '(' {
                let is_md_link = ch == '(' && prev_char == Some(']');
                stack.push((idx, is_md_link));
            } else if ch == '）' || ch == ')' {
                if let Some((start, is_md_link)) = stack.pop() {
                    if !is_md_link {
                        let end = idx + ch.len_utf8();
                        if contains_historical_removed_marker(&line[start..end], true) {
                            negative_ranges.push((start, end));
                        }
                    }
                }
            }
        }
        prev_char = Some(ch);
    }

    if negative_ranges.is_empty() {
        return line.to_string();
    }

    negative_ranges.sort_by_key(|(start, _)| *start);
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in negative_ranges {
        if let Some((_, prev_end)) = merged.last_mut() {
            if start <= *prev_end {
                if end > *prev_end {
                    *prev_end = end;
                }
                continue;
            }
        }
        merged.push((start, end));
    }

    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    for (start, end) in merged {
        if start > cursor {
            out.push_str(&line[cursor..start]);
        }
        out.push(' ');
        cursor = end;
    }
    if cursor < line.len() {
        out.push_str(&line[cursor..]);
    }
    out
}

/// 从 Markdown 笔记正文中提取相对源码路径锚点（支持行内反引号、Markdown 链接与正文裸路径）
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
        let stopped = extract_anchors_from_fragment(line, |anchor| {
            if seen.insert(anchor.to_ascii_lowercase()) {
                out.push(anchor);
            }
            out.len() >= 24
        });
        if stopped {
            return out;
        }
    }
    out
}

/// 从 Markdown 笔记正文中提取当前活跃的相对源码路径锚点（自动跳过明确标注为已删除/已清理/已废弃的历史路径说明）
pub fn extract_active_code_anchors(markdown: &str) -> Vec<String> {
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

        let outer_line = strip_negative_parenthetical_spans(line);
        for sentence in outer_line.split(['。', '；', ';']) {
            let sentence_has_removed = contains_historical_removed_marker(sentence, false);
            for subclause in sentence.split(['，', ',']) {
                if contains_historical_removed_marker(subclause, false)
                    || (sentence_has_removed && subclause_marks_legacy_path(subclause))
                {
                    continue;
                }
                let stopped = extract_anchors_from_fragment(subclause, |anchor| {
                    if seen.insert(anchor.to_ascii_lowercase()) {
                        out.push(anchor);
                    }
                    out.len() >= 24
                });
                if stopped {
                    return out;
                }
            }
        }
    }
    out
}

fn anchor_exists_in_roots(anchor: &str, existing_roots: &[&Path]) -> bool {
    existing_roots.iter().any(|root| {
        if root.join(anchor).exists() {
            return true;
        }
        // 兼容形如 `role/transporter.ts` 省略了 `src/` 前缀的简写路径
        if !anchor.starts_with("src/") && root.join("src").join(anchor).exists() {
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
    })
}

fn contains_non_local_ipv4(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || prev == b'.' || prev == b'_' {
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                continue;
            }
        }
        let mut end = i;
        while end < len && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
            end += 1;
        }
        if end < len && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'_') {
            i = end;
            continue;
        }
        let candidate = &text[i..end];
        let parts: Vec<&str> = candidate.split('.').collect();
        if parts.len() == 4
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
        {
            let octets: [u8; 4] = [
                parts[0].parse().unwrap_or(0),
                parts[1].parse().unwrap_or(0),
                parts[2].parse().unwrap_or(0),
                parts[3].parse().unwrap_or(0),
            ];
            if octets != [127, 0, 0, 1] && octets != [0, 0, 0, 0] {
                return true;
            }
        }
        i = end;
    }
    false
}

fn detect_remote_host_marker(markdown: &str) -> bool {
    let lower = markdown.to_ascii_lowercase();
    if lower.contains("ssh ")
        || lower.contains("scp ")
        || lower.contains("/vol1/")
        || lower.contains("/etc/systemd/")
        || lower.contains("/var/www/")
    {
        return true;
    }
    contains_non_local_ipv4(markdown) && (markdown.contains('/') || markdown.contains(":/"))
}

fn anchor_prefix_exists_in_roots(anchor: &str, existing_roots: &[&Path]) -> bool {
    let Some(first_seg) = anchor.split('/').next().filter(|_| anchor.contains('/')) else {
        return false;
    };
    let parent_rel = Path::new(anchor).parent();
    existing_roots.iter().any(|root| {
        if root.join(first_seg).is_dir()
            || (!anchor.starts_with("src/") && root.join("src").join(first_seg).is_dir())
        {
            return true;
        }
        if let Some(parent) = parent_rel.filter(|p| !p.as_os_str().is_empty()) {
            if root.join(parent).is_dir()
                || (!anchor.starts_with("src/") && root.join("src").join(parent).is_dir())
            {
                return true;
            }
        }
        if let Some(root_name) = root.file_name().and_then(|n| n.to_str()) {
            if let Some(stripped) = anchor
                .strip_prefix(root_name)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                if let Some(stripped_first) =
                    stripped.split('/').next().filter(|_| stripped.contains('/'))
                {
                    if root.join(stripped_first).is_dir() {
                        return true;
                    }
                }
            }
        }
        false
    })
}

/// 检查笔记中的相对源码锚点在项目绑定的本地目录中是否已失效（支持多仓库归并及远端宿主机上下文防误报）
pub fn find_missing_anchors_scoped(
    markdown: &str,
    repo_roots: &[String],
    multi_repo_project: bool,
) -> Vec<String> {
    let existing_roots: Vec<&Path> = repo_roots
        .iter()
        .map(|s| Path::new(s.trim()))
        .filter(|p| p.is_dir())
        .collect();
    if existing_roots.is_empty() {
        return Vec::new();
    }

    let anchors = extract_active_code_anchors(markdown);
    if anchors.is_empty() {
        return Vec::new();
    }

    let has_any_local_hit = anchors
        .iter()
        .any(|anchor| anchor_exists_in_roots(anchor, &existing_roots));
    let has_remote_host_marker = detect_remote_host_marker(markdown);

    let mut missing = Vec::new();
    for anchor in anchors {
        if anchor_exists_in_roots(&anchor, &existing_roots) {
            continue;
        }
        if !has_any_local_hit && (multi_repo_project || has_remote_host_marker) {
            if !anchor.contains('/') && has_remote_host_marker {
                continue;
            }
            if anchor.contains('/') && !anchor_prefix_exists_in_roots(&anchor, &existing_roots) {
                continue;
            }
        }
        missing.push(anchor);
    }
    missing
}

/// 检查笔记中的相对源码锚点在项目绑定的本地目录中是否已失效（删除或改名）
pub fn find_missing_anchors(markdown: &str, repo_roots: &[String]) -> Vec<String> {
    find_missing_anchors_scoped(markdown, repo_roots, false)
}

const EXTERNAL_SYMBOL_WHITELIST: &[&str] = &[
    "javascriptcore",
    "jscontext",
    "userdefaults",
    "cloudflare",
    "testflight",
    "tailwind",
    "tailwindcss",
    "typescript",
    "javascript",
    "antigravity",
    "opencode",
    "modeldial",
    "costmatrix",
    "pathfinder",
    "roomposition",
    "rawmemory",
    "powercreep",
    "structuretower",
    "structurespawn",
    "structureextension",
    "structurelink",
    "structurestorage",
    "structureterminal",
    "structurelab",
    "structurefactory",
    "structurenuker",
    "structureobserver",
    "structurepowerspawn",
    "structurecontroller",
    "structurerampart",
    "structurewall",
    "structureroad",
    "structurecontainer",
    "structureextractor",
    "constructionsite",
    "intershardmemory",
    "roomvisual",
    "roomterrain",
    "roomobject",
    "postgresql",
    "websocket",
    "localstorage",
    "sessionstorage",
    "indexeddb",
    "notificationcenter",
    "dispatchqueue",
    "urlsession",
    "wkwebview",
    "appstore",
    "storekit",
    "cloudkit",
    "coredata",
    "swiftui",
    "playwright",
    "puppeteer",
    "created_at",
    "updated_at",
    "deleted_at",
    "content_type",
    "access_token",
    "refresh_token",
    "user_agent",
    "scrollviewreader",
    "geometryreader",
    "navigationstack",
    "navigationview",
    "tabview",
    "lazyvstack",
    "lazyhstack",
    "onscrollgeometrychange",
    "scenephase",
    "xcuielement",
    "xcuiapplication",
    "xctestcase",
    "swipeleft",
    "swiperight",
    "pincompletetick",
    "userpowercreeps",
    "roomobjects",
    "_applydamage",
    "_healtoapply",
    "hasaccesstoallbuilds",
    "betabuildlocalizations",
];

fn subclause_marks_legacy_symbol(subclause: &str) -> bool {
    ["原 ", "原`", "旧 ", "旧`", "废弃", "移除", "删除"]
        .iter()
        .any(|m| subclause.contains(m))
}

fn is_high_signal_code_symbol(ident: &str) -> bool {
    let len = ident.len();
    if !(8..=64).contains(&len) {
        return false;
    }
    let mut chars = ident.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !ident
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }

    let has_lower = ident.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = ident.bytes().any(|b| b.is_ascii_uppercase());
    let alpha_count = ident.bytes().filter(|b| b.is_ascii_alphabetic()).count();
    if alpha_count < 5 {
        return false;
    }

    // 严格排除全大写环境变量（如 MATCH_PASSWORD、TAURI_SIGNING_PRIVATE_KEY）
    if !has_lower {
        return false;
    }

    let is_camel_or_pascal = has_lower && has_upper;
    let is_snake_case = has_lower && ident.contains('_') && len >= 10;
    if !is_camel_or_pascal && !is_snake_case {
        return false;
    }

    let lower = ident.to_ascii_lowercase();
    !EXTERNAL_SYMBOL_WHITELIST.contains(&lower.as_str())
}

/// 从 Markdown 非代码块、非否定历史子句的行内反引号中提取高区分度专有代码符号
pub fn extract_active_code_symbols(markdown: &str) -> Vec<String> {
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

        let outer_line = strip_negative_parenthetical_spans(line);
        for sentence in outer_line.split(['。', '；', ';']) {
            let sentence_has_removed = contains_historical_removed_marker(sentence, true);
            for subclause in sentence.split(['，', ',']) {
                if contains_historical_removed_marker(subclause, true)
                    || subclause_marks_legacy_symbol(subclause)
                    || (sentence_has_removed && subclause_marks_legacy_path(subclause))
                {
                    continue;
                }
                let mut inside = false;
                for seg in subclause.split('`') {
                    if inside {
                        let clean = seg.trim();
                        let ident = clean.strip_suffix("()").unwrap_or(clean).trim();
                        if is_high_signal_code_symbol(ident)
                            && seen.insert(ident.to_ascii_lowercase())
                        {
                            out.push(ident.to_string());
                            if out.len() >= 24 {
                                return out;
                            }
                        }
                    }
                    inside = !inside;
                }
            }
        }
    }

    out
}

/// 轻量仓库源码文本缓存（跳过产物与工作树目录，过滤二进制与 >512KB 文件）
#[derive(Debug, Default)]
pub struct RepoSourceCorpus {
    pub file_count: usize,
    files: Vec<String>,
}

impl RepoSourceCorpus {
    pub fn from_repo_dirs(repo_dirs: &[String]) -> Self {
        const SKIP_DIRS: &[&str] = &[
            ".git",
            "node_modules",
            "target",
            "dist",
            "build",
            ".next",
            ".worktrees",
            ".venv",
            "venv",
            "__pycache__",
            ".turbo",
            ".cache",
            "coverage",
            "pods",
        ];
        const SKIP_EXTS: &[&str] = &[
            "md", "markdown", "log", "lock", "svg", "png", "jpg", "jpeg", "gif", "ico", "icns",
            "woff", "woff2", "ttf", "pdf", "zip", "db", "sqlite", "sqlite3",
        ];
        const MAX_FILE_BYTES: u64 = 512 * 1024;
        const MAX_FILES_SCANNED: usize = 4000;

        let existing_roots: Vec<&Path> = repo_dirs
            .iter()
            .map(|s| Path::new(s.trim()))
            .filter(|p| p.is_dir())
            .collect();
        if existing_roots.is_empty() {
            return Self::default();
        }

        let mut corpus = Self::default();
        let mut seen_files: HashSet<std::path::PathBuf> = HashSet::new();

        for root in existing_roots {
            let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
            while let Some((dir, depth)) = stack.pop() {
                if corpus.file_count >= MAX_FILES_SCANNED {
                    break;
                }
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                let mut children: Vec<std::path::PathBuf> =
                    entries.flatten().map(|e| e.path()).collect();
                children.sort();
                for path in children {
                    if corpus.file_count >= MAX_FILES_SCANNED {
                        break;
                    }
                    if path.is_dir() {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if depth < 10
                            && !SKIP_DIRS.contains(&name.as_str())
                            && !name.ends_with(".worktrees")
                            && !name.starts_with('.')
                        {
                            stack.push((path, depth + 1));
                        }
                        continue;
                    }
                    if !path.is_file() {
                        continue;
                    }
                    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                        if SKIP_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
                            continue;
                        }
                    }
                    let Ok(meta) = fs::metadata(&path) else {
                        continue;
                    };
                    if meta.len() == 0 || meta.len() >= MAX_FILE_BYTES {
                        continue;
                    }
                    let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if !seen_files.insert(canonical) {
                        continue;
                    }
                    let Ok(bytes) = fs::read(&path) else {
                        continue;
                    };
                    let probe = &bytes[..bytes.len().min(512)];
                    if probe.contains(&0) {
                        continue;
                    }
                    corpus.files.push(String::from_utf8_lossy(&bytes).into_owned());
                    corpus.file_count += 1;
                }
            }
            if corpus.file_count >= MAX_FILES_SCANNED {
                break;
            }
        }

        corpus
    }

    pub fn contains_symbol(&self, ident: &str) -> bool {
        if ident.is_empty() {
            return false;
        }
        self.files
            .iter()
            .any(|text| contains_ascii_ident(text, ident))
    }
}

fn contains_ascii_ident(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let before_ok =
            abs == 0 || (!bytes[abs - 1].is_ascii_alphanumeric() && bytes[abs - 1] != b'_');
        let after_idx = abs + nlen;
        let after_ok = after_idx >= bytes.len()
            || (!bytes[after_idx].is_ascii_alphanumeric() && bytes[after_idx] != b'_');
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn is_specific_test_symbol(ident: &str) -> bool {
    let bytes = ident.as_bytes();
    bytes.len() >= 11
        && bytes.starts_with(b"test")
        && bytes[4].is_ascii_uppercase()
        && bytes[5..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn extract_leading_backtick_subject_symbol(markdown: &str) -> Option<String> {
    let first_body_line = markdown
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let rest = first_body_line.strip_prefix('`')?;
    let seg = rest.split('`').next()?.trim();
    let ident = seg.strip_suffix("()").unwrap_or(seg).trim();
    if is_high_signal_code_symbol(ident) {
        Some(ident.to_string())
    } else {
        None
    }
}

/// 基于已构建的源码语料缓存检测笔记中已消亡的专有代码符号（返回格式如 `symbol:shareCardStyleKey`）
pub fn find_missing_code_symbols_with_corpus(
    title: &str,
    markdown: &str,
    corpus: &RepoSourceCorpus,
) -> Vec<String> {
    if corpus.file_count == 0 || detect_remote_host_marker(markdown) {
        return Vec::new();
    }

    let first_heading = markdown
        .lines()
        .find(|l| !l.trim().is_empty())
        .filter(|l| l.trim_start().starts_with("# "))
        .unwrap_or("");
    let mut title_symbols = extract_active_code_symbols(title);
    for h_sym in extract_active_code_symbols(first_heading) {
        if !title_symbols
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&h_sym))
        {
            title_symbols.push(h_sym);
        }
    }
    let body_symbols = extract_active_code_symbols(markdown);
    if title_symbols.is_empty() && body_symbols.is_empty() {
        return Vec::new();
    }

    let mut missing = Vec::new();
    let mut seen_missing = HashSet::new();
    let mut push_missing = |sym: &str| -> bool {
        let key = sym.to_ascii_lowercase();
        if seen_missing.insert(key) {
            missing.push(format!("symbol:{sym}"));
        }
        missing.len() >= 6
    };

    // 1. 标题中出现的代码符号在仓库中 0 命中
    for sym in &title_symbols {
        if !corpus.contains_symbol(sym) && push_missing(sym) {
            return missing;
        }
    }

    // 2. 正文第一个非标题非空行以反引号符号开头作为主语且在仓库中 0 命中
    if let Some(subj) = extract_leading_backtick_subject_symbol(markdown) {
        if body_symbols.iter().any(|s| s == &subj)
            && !corpus.contains_symbol(&subj)
            && push_missing(&subj)
        {
            return missing;
        }
    }

    // 3. 正文中形如 `test[A-Z][A-Za-z0-9_]{6,}` 的具体测试函数符号在仓库中 0 命中
    for sym in &body_symbols {
        if is_specific_test_symbol(sym)
            && !corpus.contains_symbol(sym)
            && push_missing(sym)
        {
            return missing;
        }
    }

    // 4. 正文符号全部 0 命中
    if !body_symbols.is_empty() {
        let missing_body: Vec<&String> = body_symbols
            .iter()
            .filter(|sym| !corpus.contains_symbol(sym))
            .collect();
        if missing_body.len() == body_symbols.len() {
            for sym in missing_body {
                if push_missing(sym) {
                    break;
                }
            }
        }
    }

    missing
}

/// 检测笔记中已从绑定本地仓库彻底消亡的反引号专有代码符号
pub fn find_missing_code_symbols(
    title: &str,
    markdown: &str,
    repo_dirs: &[String],
) -> Vec<String> {
    let existing_roots: Vec<&Path> = repo_dirs
        .iter()
        .map(|s| Path::new(s.trim()))
        .filter(|p| p.is_dir())
        .collect();
    if existing_roots.is_empty() || detect_remote_host_marker(markdown) {
        return Vec::new();
    }
    let corpus = RepoSourceCorpus::from_repo_dirs(repo_dirs);
    find_missing_code_symbols_with_corpus(title, markdown, &corpus)
}

fn is_generic_anchor_leaf(anchor: &str) -> bool {
    let leaf = anchor.rsplit('/').next().unwrap_or(anchor).to_ascii_lowercase();
    GENERIC_BASENAMES.contains(&leaf.as_str())
}

/// 过滤掉通用入口文件名（无论是否包含 `/` 路径前缀），供审阅卡片展示核心锚点（最多保留 4 个）
pub fn filter_display_clue_anchors(anchors: &[String]) -> Vec<String> {
    clean_clue_anchors(anchors)
        .into_iter()
        .filter(|a| !is_generic_anchor_leaf(a))
        .take(4)
        .collect()
}

/// 确定性专属符号锚点回退检测（零文件路径盲猜与零滑窗猜词，语义级复发统一由快模型初筛关联 `related_note_id`）：
/// `notes`: `(note_id, title, trigger_hint, content)`
/// 返回 `(note_id, note_title, reason, matched_by_anchor)`
pub fn detect_clue_note_recurrence(
    _clue_title: &str,
    _clue_summary: &str,
    clue_anchors: &[String],
    notes: &[(String, String, String, String)],
) -> Option<(String, String, String, bool)> {
    // 兼容历史脏锚点：实时归一化清洗
    let normalized_clue_anchors: Vec<String> = clean_clue_anchors(clue_anchors)
        .into_iter()
        .map(|a| a.to_ascii_lowercase())
        .collect();

    if normalized_clue_anchors.is_empty() {
        return None;
    }

    // 仅保留 1b：非通用独立代码符号/常量锚点（长度 >= 8 且含下划线）在笔记正文中按词边界精确命中
    let symbol_anchors: Vec<&String> = normalized_clue_anchors
        .iter()
        .filter(|a| !a.contains('/') && !a.contains('.') && a.contains('_') && a.len() >= 8)
        .collect();
    if !symbol_anchors.is_empty() {
        for (note_id, title, _hint, content) in notes {
            let content_lower = content.to_ascii_lowercase();
            for sym in &symbol_anchors {
                if contains_ascii_word(&content_lower, sym) {
                    return Some((
                        note_id.clone(),
                        title.clone(),
                        format!("命中专属符号 {sym}"),
                        true,
                    ));
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_clue_anchor_handles_markdown_links_worktrees_and_noise() {
        assert_eq!(
            clean_clue_anchor(
                "official.ts](file:///Users/zkl2333/workspace/game/screepsWorld/screeps-bot.worktrees/antigravity-2/src/config/profiles/official.ts#L9-L20)"
            ),
            Some("src/config/profiles/official.ts".to_string())
        );
        assert_eq!(
            clean_clue_anchor("src/room-intel.ts:419"),
            Some("src/room-intel.ts".to_string())
        );
        assert_eq!(
            clean_clue_anchor("SK_MINERAL_CONTEST_MEMORY_TICKS"),
            Some("SK_MINERAL_CONTEST_MEMORY_TICKS".to_string())
        );
        // Noise must be filtered
        assert_eq!(clean_clue_anchor("src/config/"), None);
        assert_eq!(clean_clue_anchor("Game\\?\\.shard|typeof"), None);
        assert_eq!(clean_clue_anchor("source:antigravity"), None);
        assert_eq!(
            clean_clue_anchor("file:///Users/zkl2333/.gemini/antigravity-cli/brain/a.md"),
            None
        );
        assert_eq!(
            clean_clue_anchor("JSON.parse(require('fs').readFileSync('/tmp/a.json'))"),
            None
        );
    }

    #[test]
    fn test_ephemeral_project_names_and_worktree_recovery() {
        assert!(is_ephemeral_or_bogus_project_name(
            "acd0a035-117c-435e-9978-2c4d93d23b86"
        ));
        assert!(is_ephemeral_or_bogus_project_name("bot-1c498fb31524"));
        assert!(is_ephemeral_or_bogus_project_name("chat-pi-753faf4a2734"));
        assert!(is_ephemeral_or_bogus_project_name(
            "s_d7jf3m6h_01m8n0q2bg4ncp9fyccm5x7jjy"
        ));
        assert!(is_ephemeral_or_bogus_project_name("wt-1201-131623"));
        assert!(is_ephemeral_or_bogus_project_name("null"));
        assert!(!is_ephemeral_or_bogus_project_name("screeps-bot"));
        assert!(!is_ephemeral_or_bogus_project_name("sevo"));
        assert!(!is_ephemeral_or_bogus_project_name("弹幕捕手"));

        assert_eq!(
            extract_repo_from_worktree_path(
                "/Users/zkl2333/workspace/game/screepsWorld/screeps-bot.worktrees/fix-sk-mineral-and-economics"
            ),
            Some("screeps-bot".to_string())
        );
    }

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

        // Word-boundary check: "go" must NOT match "good" or "mongo", and Rust/React repo shouldn't get Go-specific note
        let go_tags = vec!["go".to_string()];
        assert!(!note_matches_tech_tags(
            "Rust 异步锁规范",
            "排查 Cargo 编译死锁",
            "tokio",
            &go_tags
        ));
        assert!(note_matches_tech_tags(
            "Go 并发取消规范",
            "排查 goroutine 泄漏",
            "",
            &go_tags
        ));
        // Tech-agnostic universal workflow note matches any repo
        assert!(note_matches_tech_tags(
            "Context7 最新文档查询规则",
            "查询第三方库文档或处理版本迁移时查阅",
            "",
            &go_tags
        ));
        assert!(note_matches_tech_tags("任意标题", "所有项目通用", "", &[]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_and_find_missing_anchors() {
        let dir = std::env::temp_dir().join(format!("sevo-rsi-anchors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/App.tsx"), "export default function App() {}").unwrap();

        let md = "改动涉及 `src/App.tsx#L10-L20` 和 `src/DeletedOld.tsx`，不应在 src/config/profiles/official.ts 硬编码（参考 DeploymentProfile（src/config/profile.ts）），忽略 `https://example.com/a.ts` 与 `path/to/demo.ts`。";
        let anchors = extract_code_anchors(md);
        assert_eq!(
            anchors,
            vec![
                "src/App.tsx",
                "src/DeletedOld.tsx",
                "src/config/profiles/official.ts",
                "src/config/profile.ts"
            ]
        );

        let missing = find_missing_anchors(md, &[dir.to_string_lossy().to_string()]);
        assert_eq!(
            missing,
            vec![
                "src/DeletedOld.tsx",
                "src/config/profiles/official.ts",
                "src/config/profile.ts"
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_clue_note_recurrence_by_dirty_anchor_and_keywords() {
        let notes = vec![(
            "note-1".to_string(),
            "按 shard 覆盖配置避免硬编码 shard 判断".to_string(),
            "修改 shard 配置时查阅".to_string(),
            "核心配置在 `src/config/profiles/official.ts` 与 `src/main.ts`".to_string(),
        )];

        // Shared file paths (even non-generic paths like src/config/profiles/official.ts or generic src/main.ts)
        // must NOT trigger false-positive recurrence in Rust fallback layer.
        let path_only_1 = detect_clue_note_recurrence(
            "用户纠正：不应该是是个配置吗？",
            "之前直接改了配置文件",
            &[
                "official.ts](file:///Users/zkl2333/workspace/game/screepsWorld/screeps-bot.worktrees/antigravity-2/src/config/profiles/official.ts#L9-L20)"
                    .to_string(),
                "src/main.ts".to_string(),
            ],
            &notes,
        );
        assert!(
            path_only_1.is_none(),
            "file-path-only overlap must not false-positive as pitfall recurrence: {path_only_1:?}"
        );

        // Exact symbol anchor hit (>= 8 chars with underscore)
        let notes2 = vec![(
            "note-2".to_string(),
            "驻防集结波次阈值规范".to_string(),
            "调整驻防放行逻辑时查阅".to_string(),
            "必须遵守 `ROUTE_GARRISON_WAVE` 常量上限".to_string(),
        )];
        let hit2 = detect_clue_note_recurrence(
            "排障修复：分波次放行异常",
            "修正波次计数",
            &["ROUTE_GARRISON_WAVE".to_string()],
            &notes2,
        )
        .expect("must match exact symbol anchor");
        assert_eq!(hit2.0, "note-2");
        assert!(hit2.2.contains("route_garrison_wave"));
        assert!(hit2.3);

        // Pure text bigram overlap without deterministic code/symbol anchors must NOT false-positive in Rust layer
        let no_hit = detect_clue_note_recurrence(
            "Tauri macOS 打包重复编译完成更新运行",
            "只是普通文字重合，无代码路径或符号锚点",
            &[],
            &notes2,
        );
        assert!(
            no_hit.is_none(),
            "pseudo-semantic bigram overlap must not match in Rust layer"
        );

        // filter_display_clue_anchors must strip generic entry basenames even with path prefixes and cap at 4
        let filtered = filter_display_clue_anchors(&[
            "src/main.ts".to_string(),
            "src/index.ts".to_string(),
            "src-tauri/src/lib.rs".to_string(),
            "src/App.tsx".to_string(),
            "package.json".to_string(),
            "ROUTE_GARRISON_WAVE".to_string(),
            "src/config/profiles/official.ts".to_string(),
            "src/store.rs".to_string(),
            "src/rsi.rs".to_string(),
            "EXTRA_IGNORED_SYM".to_string(),
        ]);
        assert_eq!(
            filtered,
            vec![
                "ROUTE_GARRISON_WAVE",
                "src/config/profiles/official.ts",
                "src/store.rs",
                "src/rsi.rs",
            ]
        );
    }

    #[test]
    fn test_find_missing_anchors_scoped_multi_repo_and_remote_host() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-rsi-scoped-anchors-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/utils/pathing")).unwrap();
        fs::write(
            dir.join("src/utils/pathing/cost-matrix.ts"),
            "export const costMatrix = 1;",
        )
        .unwrap();
        let roots = vec![dir.to_string_lossy().to_string()];

        // 1. 同篇含有效本地锚点时，即使开启多仓归并仍精准检出失效的 src/utils/utilities.ts
        let mixed_md = "复用 `src/utils/pathing/cost-matrix.ts`，不要直接修改 `src/utils/utilities.ts`。";
        assert_eq!(
            find_missing_anchors_scoped(mixed_md, &roots, true),
            vec!["src/utils/utilities.ts"]
        );

        // 2. 单仓项目默认检测（未开启多仓归并且无远端运维特征）正常检出 src/utils/utilities.ts 与 controllers/tick.js
        let single_repo_md = "参考 `src/utils/utilities.ts` 与 `controllers/tick.js`。";
        assert_eq!(
            find_missing_anchors_scoped(single_repo_md, &roots, false),
            vec!["src/utils/utilities.ts", "controllers/tick.js"]
        );

        // 3. 多仓归并项目：无本地命中且首段目录 controllers/ 在本机仓不存在 -> 零误报
        let multi_repo_external_md = "官方引擎仓在 `controllers/tick.js` 中调度房间循环。";
        assert!(
            find_missing_anchors_scoped(multi_repo_external_md, &roots, true).is_empty(),
            "external repo path controllers/tick.js must not false-positive under multi_repo_project"
        );

        // 4. 多仓归并项目：首段目录 src/ 存在于本机仓 -> 仍精准检出失效路径
        let multi_repo_local_missing_md = "清理旧工具函数 `src/utils/utilities.ts`。";
        assert_eq!(
            find_missing_anchors_scoped(multi_repo_local_missing_md, &roots, true),
            vec!["src/utils/utilities.ts"]
        );

        // 5. 含 ssh fnos 远端宿主机特征的笔记：dashboards-src/build_dashboards.py 零误报
        let remote_ssh_md = "登录 `ssh fnos` 后修改 `/vol1/1000/dashboards-src/build_dashboards.py` 或 `dashboards-src/build_dashboards.py`。";
        assert!(
            find_missing_anchors_scoped(remote_ssh_md, &roots, false).is_empty(),
            "remote host script under ssh fnos must not false-positive"
        );

        // 6. 含内网 IPv4 + 路径描述的远端运维笔记：零误报
        let remote_ip_md = "节点 192.168.10.20 部署脚本 `dashboards-src/build_dashboards.py` 负责生成面板。";
        assert!(
            find_missing_anchors_scoped(remote_ip_md, &roots, false).is_empty(),
            "remote IPv4 note must not false-positive"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_find_missing_anchors_skips_historical_deleted_mentions() {
        let dir = std::env::temp_dir().join(format!(
            "sevo-rsi-historical-deleted-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/utils")).unwrap();
        fs::write(
            dir.join("src/utils/cost-matrix.ts"),
            "export const costMatrix = 1;",
        )
        .unwrap();
        let roots = vec![dir.to_string_lossy().to_string()];

        let case_a = "云端 Vercel zhengdian 项目已删除；原 `web/vercel.json` 及发版脚本、工作流、文档和 Swift 注释中的 Vercel 耦合已清理。";
        assert_eq!(
            find_missing_anchors_scoped(case_a, &roots, false),
            Vec::<String>::new()
        );

        let case_b = "当前入口是 `src/utils/cost-matrix.ts`（`src/utils/utilities.ts` 已不存在），排查时还应检查 `src/utils/missing-active.ts`。";
        assert_eq!(
            find_missing_anchors_scoped(case_b, &roots, false),
            vec!["src/utils/missing-active.ts"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_active_code_symbols_and_missing_detection() {
        let md = concat!(
            "# 分享卡样式 `shareCardStyleKey` 迁移\n\n",
            "- 现用 `originPlannerPending` 与 `_rampartBackoff` 与 `lab_reaction_policy`。\n",
            "- 环境变量 `MATCH_PASSWORD` 与 `TAURI_SIGNING_PRIVATE_KEY` 不可入库。\n",
            "- 外部类型 `JSContext`、`JavaScriptCore`、`UserDefaults`、`ModelDial`、`StructureTower` 不应误报。\n",
            "- 已删除旧函数 `legacyRemovedHelper` 不应提取（原 `formerDeadMethod` 也应跳过）。\n",
            "```ts\n",
            "const codeFenceOnlySymbol = 1;\n",
            "```\n"
        );
        let symbols = extract_active_code_symbols(md);
        assert!(symbols.contains(&"shareCardStyleKey".to_string()));
        assert!(symbols.contains(&"originPlannerPending".to_string()));
        assert!(symbols.contains(&"_rampartBackoff".to_string()));
        assert!(symbols.contains(&"lab_reaction_policy".to_string()));
        assert!(!symbols.iter().any(|s| s == "MATCH_PASSWORD"));
        assert!(!symbols.iter().any(|s| s == "TAURI_SIGNING_PRIVATE_KEY"));
        assert!(!symbols.iter().any(|s| s == "JSContext"));
        assert!(!symbols.iter().any(|s| s == "JavaScriptCore"));
        assert!(!symbols.iter().any(|s| s == "UserDefaults"));
        assert!(!symbols.iter().any(|s| s == "ModelDial"));
        assert!(!symbols.iter().any(|s| s == "StructureTower"));
        assert!(!symbols.iter().any(|s| s == "legacyRemovedHelper"));
        assert!(!symbols.iter().any(|s| s == "formerDeadMethod"));
        assert!(!symbols.iter().any(|s| s == "codeFenceOnlySymbol"));

        let dir = std::env::temp_dir().join(format!(
            "sevo-rsi-missing-symbols-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("src/live.ts"),
            "export const activeSymbolName = 1;\nexport const lab_reaction_policy = {};\n",
        )
        .unwrap();
        // Also ensure deleted symbol appearing only in CHANGELOG.md does NOT keep it alive
        fs::write(
            dir.join("CHANGELOG.md"),
            "- removed `shareCardStyleKey` in v0.2\n",
        )
        .unwrap();
        let roots = vec![dir.to_string_lossy().to_string()];

        // 1. Deleted title symbol & deleted multi-body symbols trigger `symbol:<ident>`
        let missing = find_missing_code_symbols(
            "修复 `shareCardStyleKey` 读取",
            "# 修复 `shareCardStyleKey` 读取\n\n- 调用 `testListTabSwipeDeletes` 和 `CupStickerExtractor`\n",
            &roots,
        );
        assert!(missing.contains(&"symbol:shareCardStyleKey".to_string()));
        assert!(missing.contains(&"symbol:testListTabSwipeDeletes".to_string()));
        assert!(missing.contains(&"symbol:CupStickerExtractor".to_string()));

        // 2. Live symbol in repo does NOT trigger false positive
        let live_missing = find_missing_code_symbols(
            "保留策略",
            "# 保留策略\n\n- 现行规则依赖 `activeSymbolName` 与 `lab_reaction_policy`。\n",
            &roots,
        );
        assert!(live_missing.is_empty(), "unexpected missing: {live_missing:?}");

        // 3. Env var / system & SwiftUI & Screeps whitelist does NOT trigger false positive even when absent from repo
        let whitelist_only = find_missing_code_symbols(
            "签名与桥接规范",
            "# 签名与桥接规范\n\n- 依赖 `MATCH_PASSWORD`、`JSContext`、`UserDefaults`、`StructureTower`、`ScrollViewReader`、`NavigationStack`、`XCUIElement`、`onScrollGeometryChange`、`pIncompleteTick`、`_applyDamage`、`hasAccessToAllBuilds`。\n",
            &roots,
        );
        assert!(whitelist_only.is_empty(), "whitelist triggered: {whitelist_only:?}");

        // 4. First body line subject backtick symbol & specific test[A-Z]... symbol trigger even when other live symbols exist
        let mixed_subject_and_test = find_missing_code_symbols(
            "分享页样式与滑动删除测试",
            "# 分享页样式与滑动删除测试\n\n`shareCardStyleKey` 仅在分享页读取 `activeSymbolName`，单测覆盖 `testListTabSwipeDeletes`。\n",
            &roots,
        );
        assert!(mixed_subject_and_test.contains(&"symbol:shareCardStyleKey".to_string()));
        assert!(mixed_subject_and_test.contains(&"symbol:testListTabSwipeDeletes".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }
}
