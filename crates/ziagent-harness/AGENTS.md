# ziagent-harness 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)、[低上下文维护指南](../../docs/governance/maintenance-guide.md)、[工具合同](../../docs/governance/tools.md)与[提示词合同](../../docs/governance/prompts.md)。

## 职责与依赖边界

`crates/ziagent-harness` 是唯一 Agent 业务装配层（依赖 `core`/`memory`/`runtime`/`tools`/`provider`/`harness-ext`，严禁依赖 `server` 或任何 UI crate）。已彻底移除 MCP 与 `rmcp`，统一采用原生 `Skill + CLI/API + tool_search + ptc`。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位，严禁全文读取）

| 文件 | 职责 |
|---|---|
| `src/live/{mod,config,actions,projection}.rs`、`src/command_service.rs` | `LiveSession`、`SessionView`、`DisplayItem`、统一 Slash/API `CommandService` |
| `src/prompts.rs`、`src/native_tools.rs`、`src/capabilities.rs`、`src/builtin_capabilities.rs` | `ziagent.base.v20` 公共正文、Tier-0 常驻工具与按需延迟能力目录（`tool_search`） |
| `src/agents/{mod,spawn,wait_handoff,lifecycle,bot_store}.rs`、`src/agent_comms.rs`、`src/group_collab.rs` | 子代理 `spawn`/`fork`/`batch_tasks`、任务板/Handoff、Bot v3 持久化与群聊协作 |
| `src/compaction/{mod,engine,context_ctl}.rs`、`src/strategies/{mod,research,goal,eval}.rs`、`src/todo.rs`、`src/quality.rs` | 四层上下文压缩/溢出自愈、`/plan`/`/explore`/`/swarm`/`/goal`、`/todo` 与质量门禁 |
| `src/scripts.rs`、`src/script_engine.rs`、`src/script_guest.js` | 嵌入式 `rquickjs` `ptc` 执行器与 HarnessMM `chain(steps)` 守卫图 |
| `src/{web_tools,evolution,code_nav}.rs` + `crates/ziagent-harness-ext` | 联网/自进化运行时桥接、LSP 导航及 L2 扩展引擎（`usage`/`trace`/`html_markdown`/`rich_results`/`web_tools`/`evolution`） |

## 修改红线与最小验证

- Tier-0 常驻工具经 `CachePoint::ToolsThrough` 构成稳定版本化 KV Cache 前缀；扩展/长尾能力一律 `deferred` 按需通过 `tool_search` 加载。
- 凡修改 `prompts.rs` 或常驻工具定义，**必须运行**：`cargo run --offline -p ziagent-harness --example agent_contract -- . <temp_session_dir>` 核验导出合同与前缀测试。
- 最小验证：`cargo check --offline -p ziagent-harness`（改提示词/常驻工具再跑 `cargo test --offline -p ziagent-harness --lib -- prefix_contract_tests`）。
