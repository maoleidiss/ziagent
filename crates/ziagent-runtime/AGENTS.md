# ziagent-runtime 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)。

## 职责与依赖边界

`crates/ziagent-runtime` 是纯异步 Agent 执行内核（无外部 ECS 依赖，仅依赖 `ziagent-core` 与 `ziagent-memory`）。
- 负责纯异步 `EntityStore`、单次模型请求与流式结算、工具注册/预分派（`can_pre_dispatch`）、`ConcurrencyGate` 并发调度与资源冲突协调、`SessionLog` 事实落盘、`Hooks` 及后台 `SideCall`。
- 严禁在内核按工具名称硬编码白名单或恢复 `bevy_*` 依赖；Native 与 PTC 必须共用同一调度/权限/事件路径。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/engine/{mod,lifecycle,model_dispatch,tools_settle}.rs`、`src/steer.rs` | 核心异步驱动循环、`Wake::notify_host`、流式节拍、工具批次原子守卫与 Steer 软收口 |
| `src/execution.rs`、`src/concurrency.rs` | 工具派发/结算、大结果产物溢写（`spill_if_large`）、`ConcurrencyGate` 与 `AttemptGuard` |
| `src/agent.rs`、`src/tools.rs`、`src/hooks.rs` | Agent 实体组件、工具注册表与生命周期钩子 |
| `src/session_log.rs`、`src/store.rs`、`src/effects.rs`、`src/retry.rs` | 日志桥接（`record_settled_with_model`）、状态存取、可开关 `RecordBuffer` 与重试策略 |

## 修改红线与最小验证

- 修改 `engine/` 前必须先跑 `python -X utf8 scripts/maint-map.py outline crates/ziagent-runtime/src/engine/<子模块>.rs`；保持单文件 < 1,500 行。
- `Wake::notify_host()` 唤醒、80ms 流式节拍与 `Effects` 默认关闭录制不得破坏；`ProgrammaticCall` 子调用须继承 `ExecutionRef` 并防死锁。
- 最小验证：`cargo check --offline -p ziagent-runtime`（调度/中断/结算契约变更时补跑 `cargo test --offline -p ziagent-runtime --lib`）
