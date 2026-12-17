# Sevo

Sevo 是我自己在日常开发中使用的本地优先 AI 编程工具，也是我对递归自我改进（Recursive Self-Improvement，RSI）的一次实践。

我经常在 Claude Code、Codex 等编程工具之间切换。上一个会话里刚纠正过的问题，换个工具或开个新会话，又得从头解释。比如每次发版前，我都得提醒 AI 这个项目有哪些检查不能漏。我做 Sevo，就是想少重复这些话。

> **欢迎下载体验，也欢迎反馈。Sevo 还不是成熟软件。** 我会根据自己的实际需要持续调整功能和工作流程。初次使用时，建议先选一个熟悉的项目，选择「先经我确认」，看看 Sevo 会保留和修改哪些内容。

[下载 macOS 或 Windows 版本](https://github.com/zkl2333/sevo/releases/latest) · [更新日志](./CHANGELOG.md) · [反馈问题](https://github.com/zkl2333/sevo/issues)

## 我想用 Sevo 验证什么

**如果同一个问题再次出现，工具能不能找出上次的经验为什么没起作用，再改进它？**

以发版前漏做检查为例，Sevo 可以从纠正记录中整理出一条笔记，在下一次准备发版时供 AI 查阅。如果笔记出现在目录里却没人读，可能需要写清楚什么时候该看。如果 AI 读过仍然漏做，就值得把检查步骤整理成可复用的 Skill。

这里的 RSI 发生在编程工作流里。Sevo 调整的是笔记、Skills 和提供经验的方式，不涉及训练底层模型。我关心的是后续同类任务里还要不要反复提醒。让这套过程逐渐减少对人工维护的依赖，是我还在探索的目标。

## Sevo 现在能做什么

- 从本机已接入的编程工具（Harness）中读取会话记录，整理可复用的项目约定和排障经验。
- 在会话开始时提供少量常用规则和笔记目录。AI 可以通过 `sevo_read` 或 `sevo_recall` 按需查阅详情。
- 按会话记录笔记是否出现在目录中、是否被查阅，结合后续纠正记录评估改动，支持撤回和自动回滚。
- 集中管理多个 Harness 使用的 Skills，通过加密直连 (E2EE) 在自己的设备间同步。

## 开发说明

Sevo 基于 Tauri 2、Rust、React 19、TypeScript 和 Tailwind CSS v4 构建。工程与架构约定见 [AGENTS.md](./AGENTS.md)。

### 目录结构

- `src/` 包含桌面端界面。
- `src-tauri/` 包含 Rust 后端、SQLite FTS5 索引、会话采集与整理逻辑、集成测试和独立的 MCP 程序 `sevo-mcp`。
- `site/` 包含项目介绍和下载页面。

本地数据默认保存在 `~/.sevo`，可通过 `SEVO_DATA_DIR` 指定其他目录。其中 `personal/` 保存个人笔记，`team/` 保存项目共享只读副本，`sevo.db` 保存索引与运行状态。

### 本地开发与校验

请先安装 Node.js、pnpm 和 Rust 工具链。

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
