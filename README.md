# Sevo

本地优先的 **AI 编程自进化系统（Autonomous RSI）**，基于 Tauri 2、Rust、React 19、TypeScript 与 Tailwind CSS v4 构建。

Sevo 连接本机各类编程 Harness（Claude Code、Codex、Antigravity、Cursor、OpenCode 等），在日常开发会话中自动采集踩坑与纠偏信号，对笔记与工作流 `Skills` 执行提炼、去重、效用验证与过时淘汰，通过分层按需注入与负反馈回滚形成零人工值守的经验进化闭环。工程与架构准则见 [AGENTS.md](./AGENTS.md)。

## 核心能力

- **多源会话采集**：增量解析本机各 Harness 会话中的纠偏与排障转折信号，支持跨端去重，并自动隔离内部提炼进程防止循环采集。
- **自主提炼与健康清理**：结合关联仓库的 `AGENTS.md`、`Skills` 与真实代码符号自动归并、精简或清理过时经验；所有自动变更均留存前序快照，支持一键撤回或负反馈回滚。
- **分层按需注入与效用统计**：`SessionStart` 仅注入精简常驻底线与前置动作型按需目录，由模型按需调用 `sevo_read` / `sevo_recall` 读取全文，并按独立会话去重统计曝光与真实点阅。
- **Skills 托管与加密直连同步**：统一托管工作流 `Skills` 并分发至本机各 Harness，支持多设备间端到端加密直连（E2EE）同步。

## 目录结构

- `src/`：桌面端前端界面（总览、记录与待处理、知识库、Skills、Harness 接入、同步与共享、设置）
- `src-tauri/`：Rust 后端、SQLite FTS5 存储、采集与提炼引擎、集成门禁测试及独立 MCP 可执行文件 `sevo-mcp`
- 本地数据目录（默认 `~/.sevo`，可通过 `SEVO_DATA_DIR` 覆盖）：`personal/`（个人笔记）、`team/`（项目共享只读副本）、`sevo.db`（SQLite 索引与状态）

## 环境准备

需要已安装 Node.js、pnpm 以及 Rust 工具链（`rustup` / `cargo`）。

## 本地开发与校验

```sh
pnpm install
pnpm tauri dev

# 前端类型检查与生产构建
pnpm exec tsc --noEmit
pnpm build

# Rust 后端单测、UI 文案门禁与二进制编译检查
cargo test --manifest-path src-tauri/Cargo.toml
cargo check --bins --manifest-path src-tauri/Cargo.toml

# 完整打包（编译 sevo-mcp 与桌面端安装包）
pnpm tauri:build
```

## 许可证

本项目基于 [WTFPL](./LICENSE) 开源。
