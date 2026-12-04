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

/// 从 Markdown 笔记正文中提取相对源码路径锚点（支持行内反引号、Markdown 链接与正文裸路径）
pub fn extract_code_anchors(markdown: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut in_fence = false;

    let mut push_anchor = |anchor: String| -> bool {
        if seen.insert(anchor.to_ascii_lowercase()) {
            out.push(anchor);
        }
        out.len() >= 24
    };

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // 1. 提取反引号片段 `...` 与非反引号文本中的裸相对源码路径 / Markdown 链接
        let mut parts = line.split('`');
        let mut inside = false;
        for seg in &mut parts {
            if inside {
                for token in seg.split_whitespace() {
                    if let Some(anchor) = normalize_candidate_anchor(token) {
                        if push_anchor(anchor) {
                            return out;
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
                                return out;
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
                            return out;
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
            // 兼容形如 `role/transporter.ts` 省略了 `src/` 前缀的简写路径
            if !anchor.starts_with("src/") && root.join("src").join(&anchor).exists() {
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
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "this"
            | "that"
            | "into"
            | "not"
            | "error"
            | "fix"
            | "src"
            | "test"
            | "tests"
            | "file"
            | "true"
            | "false"
    )
}

fn is_cjk_stopword(bigram: &str) -> bool {
    matches!(
        bigram,
        "问题"
            | "处理"
            | "需要"
            | "进行"
            | "使用"
            | "修改"
            | "不要"
            | "可以"
            | "没有"
            | "已经"
            | "当前"
            | "项目"
            | "用户"
            | "纠正"
            | "排障"
            | "修复"
            | "助手"
            | "结论"
            | "查阅"
            | "代码"
            | "文件"
    )
}

fn is_generic_basename(anchor_lower: &str) -> bool {
    let leaf = anchor_lower.rsplit('/').next().unwrap_or(anchor_lower);
    !anchor_lower.contains('/') && GENERIC_BASENAMES.contains(&leaf)
}

/// 检测新采集线索是否命中已有笔记（同类踩坑复发）
/// `notes`: `(note_id, title, trigger_hint, content)`
/// 返回 `(note_id, note_title, reason, matched_by_anchor)`
pub fn detect_clue_note_recurrence(
    clue_title: &str,
    clue_summary: &str,
    clue_anchors: &[String],
    notes: &[(String, String, String, String)],
) -> Option<(String, String, String, bool)> {
    // 兼容历史脏锚点：实时归一化清洗
    let normalized_clue_anchors: Vec<String> = clean_clue_anchors(clue_anchors)
        .into_iter()
        .map(|a| a.to_ascii_lowercase())
        .collect();

    // 1. 优先按源码路径锚点重合判定（最高置信度）
    if !normalized_clue_anchors.is_empty() {
        for (note_id, title, _hint, content) in notes {
            let note_anchors = extract_code_anchors(content);
            for na in note_anchors {
                let na_lower = na.to_ascii_lowercase();
                let na_leaf = na_lower.rsplit('/').next().unwrap_or(&na_lower);
                for ca in &normalized_clue_anchors {
                    if is_generic_basename(ca) {
                        continue;
                    }
                    let matched = if ca.contains('/') {
                        ca == &na_lower
                            || ca.ends_with(&format!("/{na_lower}"))
                            || na_lower.ends_with(&format!("/{ca}"))
                    } else {
                        // 单文件名锚点仅在非通用文件名时匹配笔记锚点的文件名
                        !GENERIC_BASENAMES.contains(&na_leaf) && ca == na_leaf
                    };
                    if matched {
                        return Some((
                            note_id.clone(),
                            title.clone(),
                            format!("再次命中已记录源码锚点 {na}"),
                            true,
                        ));
                    }
                }
            }
        }

        // 1b. 独立代码符号/常量锚点在笔记正文中精确命中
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
                            format!("再次命中已记录符号锚点 {sym}"),
                            true,
                        ));
                    }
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
        (
            note_id,
            title,
            format!("与已有笔记主题重合（{preview}）"),
            false,
        )
    })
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
            "核心配置在 `src/config/profiles/official.ts`".to_string(),
        )];

        // Dirty Markdown link anchor from real TSpace/Antigravity session must still match!
        let hit1 = detect_clue_note_recurrence(
            "用户纠正：不应该是是个配置吗？",
            "之前直接改了配置文件",
            &[
                "official.ts](file:///Users/zkl2333/workspace/game/screepsWorld/screeps-bot.worktrees/antigravity-2/src/config/profiles/official.ts#L9-L20)"
                    .to_string(),
            ],
            &notes,
        )
        .expect("must match dirty markdown link anchor");
        assert_eq!(hit1.0, "note-1");
        assert!(hit1.3);

        // Keyword hit without anchors
        let notes2 = vec![(
            "note-2".to_string(),
            "Tauri macOS 打包缓存失效".to_string(),
            "排查 MACOSX_DEPLOYMENT_TARGET 重复编译时查阅".to_string(),
            "核心配置在 `src-tauri/tauri.conf.json`".to_string(),
        )];
        let hit2 = detect_clue_note_recurrence(
            "Tauri macOS 打包重复编译",
            "MACOSX_DEPLOYMENT_TARGET 导致缓存失效",
            &[],
            &notes2,
        )
        .expect("must match by keyword overlap");
        assert_eq!(hit2.0, "note-2");
        assert!(!hit2.3);
    }
}
