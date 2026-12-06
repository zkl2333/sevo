# Sevo

本地优先的 AI 经验采集、总编提炼与只读知识工作台（Tauri 2 + Rust + React 19 + TypeScript + Tailwind CSS v4）。

## 核心能力

- **多源线索采集**：增量扫描 Antigravity、Codex、Claude Code、Cursor、TSpace 等本地 Harness 会话，提取用户纠正与踩坑排障信号，支持跨端 UUID 去重与防自吞机制。
- **双模型分层提炼与体检**：支持 OpenAI / Anthropic 兼容 HTTP API 与本机 ACP / CLI（`agy` / `codex` / `claude`），由快模型初筛去噪、总编模型整篇归并提案，并自动执行知识健康体检与回归校验。
- **项目目录归并**：支持多 Git 仓归并到同一逻辑项目、非 Git 目录前缀匹配及 Git worktree 主仓自动识别。
- **本地 Markdown + SQLite FTS5**：笔记以标准 Markdown 同步落盘，搭配 SQLite FTS5 全文检索与版本快照回滚。
- **标准 Stdio MCP Server（`sevo-mcp`）**：提供 `sevo_bootstrap`、`sevo_recall`、`sevo_search`、`sevo_read`、`sevo_prepare_change`、`sevo_submit_change`、`sevo_drop_clue`、`sevo_scan_sessions` 等工具。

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
