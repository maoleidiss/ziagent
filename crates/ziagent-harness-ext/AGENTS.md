# crates/ziagent-harness-ext 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)。

## 职责与依赖边界

`crates/ziagent-harness-ext` 是 L2 纯领域扩展与离线引擎层（仅依赖 `ziagent-core`、`ziagent-memory`、`ziagent-provider`、`ziagent-tools`，**严禁依赖 `ziagent-runtime`、`ziagent-harness` 或 `ziagent-server`**）。
- 承载 `html_markdown`、`web_tools`（SSRF 抓取/搜索/arXiv）、`rich_results`、`session_meta`、`usage`（增量用量/单价/日历）、`trace`（离线轨迹诊断）与 `evolution`（三层自进化效用账本/DoppelVet/Skill++/REM）。
- `ziagent-harness`（L3）统一重导出公共入口并注入运行时钩子（如 QuickJS 语法检查、工具注册与观察者）。

## 修改红线与最小验证

- 严禁引入 `ziagent-runtime` 或反向依赖 `ziagent-harness`；保持单向 DAG（L2 → L1/L0）。
- 最小验证：`cargo check --offline -p ziagent-harness-ext`（或改前缀/核心契约时补跑 `cargo test --offline -p ziagent-harness --lib -- prefix_contract_tests`）。
