# Sevo

本地优先的 AI 经验采集、总编提炼与只读知识工作台（Tauri 2 + Rust + React 19 + TypeScript + Tailwind CSS v4）。

## 核心能力

- **多源线索采集**：增量扫描 Antigravity、Codex、Cursor、TSpace 本地会话，提取用户纠正与踩坑排障信号，支持跨端 UUID 去重与防自吞机制。
- **总编提炼与自检**：调用本机 ACP / CLI（`agy` / `codex` / `claude`）在只读沙盒中将原始线索整理为结构化知识提案，自动执行篇幅与个人整理习惯回归检查。
- **项目目录归并**：支持多 Git 仓归并到同一逻辑项目、非 Git 目录前缀匹配及 Git worktree 主仓自动识别。
- **本地 Markdown + SQLite FTS5**：笔记以标准 Markdown 同步落盘，搭配 SQLite FTS5 全文检索与版本快照回滚。
- **标准 Stdio MCP Server（`sevo-mcp`）**：为 AI 编码助手提供 `sevo_search`、`sevo_read`、`sevo_prepare_change`、`sevo_submit_change`、`sevo_drop_clue`、`sevo_scan_sessions` 等工具。

## 目录结构

- `src/`：桌面端前端界面（总览与 RSI 体检、待处理提案与线索、个人/项目共享知识库、采集与接入、分发与同步）
- `src-tauri/`：Rust 后端、SQLite FTS5 存储与采集/提炼引擎，以及独立 MCP 可执行文件 `sevo-mcp`
- 本地数据目录：默认位于 `~/.sevo`（可通过 `SEVO_DATA_DIR` 覆盖）：
  - `personal/<project>/<slug>.md`：个人可编辑 Markdown 笔记
  - `team/<project>/<slug>.md`：项目共享只读副本
  - `sevo.db`：SQLite 数据库（笔记索引、历史版本、线索、提案、整理习惯、项目映射与同步状态）

## 环境准备

需要已安装 Node.js、pnpm 以及 Rust 工具链（`rustup` / `cargo`）。

## 本地开发与校验

```powershell
pnpm install
pnpm tauri dev
```

```powershell
# 前端类型检查与生产构建
pnpm exec tsc --noEmit
pnpm build

# Rust 后端单元测试与二进制编译检查
cargo test --manifest-path src-tauri/Cargo.toml
cargo check --bins --manifest-path src-tauri/Cargo.toml

# 完整打包（编译 sevo-mcp 与桌面端安装包）
pnpm tauri:build
```
