# ziagent-tools 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)、[低上下文维护指南](../../docs/governance/maintenance-guide.md)（场景 D）与[工具合同](../../docs/governance/tools.md)。

## 职责与依赖边界

`crates/ziagent-tools` 提供文件系统与进程执行的原生底层实现（仅依赖 `ziagent-core`，不包含 Agent 编排或模型调用）。
- 负责 `read`（含 PDF/Office 解析）、`search`（并行 Grep + 结构化索引）、`write`、`edit`（精确替换/宽松补丁）及 `bash`（跨平台 Shell 探测、`try_direct_command`、`WarmShell` 复用、ConPTY 与后台 `Job`）。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/shell.rs` | Shell 探测、Store `pwsh` 2s 活体探针、PS 5.1 退出码/UTF-8 前缀与 `try_direct_command` |
| `src/process.rs`、`src/process/windows.rs` | 进程派生、凭据环境变量过滤、`Scope` 与 Windows `ProcessJob`（`KILL_ON_JOB_CLOSE`） |
| `src/terminal/{mod,tool,exec}.rs`、`src/terminal_output.rs` | `TerminalHub`、`WarmShell` 长驻复用、ConPTY、后台 `Job` 账本与输出分页 |
| `src/read.rs`、`src/edit.rs`、`src/write.rs`、`src/fs.rs`、`src/workspace.rs` | BOM/CRLF 保持、`\\?\` UNC 清理、原子快速写入（`write_atomic_fast`）与版本校验 |
| `src/search.rs`、`src/search/{index,rank,structure}.rs`、`src/documents.rs` | `WalkParallel` 搜索、增量索引、符号排序与 PDF/DOCX/PPTX/XLSX 纯 Rust 提取 |

## 修改红线与最小验证

- 所有外部子进程/ConPTY 必须绑定 Windows `ProcessJob`；`WarmShell` 须先释放 `stdin` 再丢弃 `Process`，确保 `shrink_idle`/`shutdown`/`Drop` 后残留 `powershell.exe == 0`。
- 严禁破坏 Store `pwsh` 的 `os error 5` 安全回退、PS 5.1 `curl`/`wget` 别名清除及 UTF-8 BOM/CRLF/`\\?\` 守卫。
- 最小验证：`cargo check --offline -p ziagent-tools`（文件系统隔离或进程回收变更时补跑 `cargo test --offline -p ziagent-tools --lib`）
