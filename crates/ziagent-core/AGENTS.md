# ziagent-core 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)。

## 职责与依赖边界

`crates/ziagent-core` 是全工程最底层的公共领域合同层，**严禁依赖任何上层 `ziagent-*` crate**。
- 负责消息/历史/补全合同、工具输入输出/Schema/校验/Footprint、效果与执行关联（`ExecutionRef`/`RunSnapshot`/`Failure`/`ArtifactRef`）、配对修复及统一错误重试分类。
- 不负责网络请求、具体工具实现、持久化 IO 或 Agent 调度循环。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/completion/{message,history,request,options}.rs` | 模型消息模型、历史回放、请求装配与参数选项（含 `Effort`） |
| `src/conversation/{mod,pairing,aside,turn}.rs` | 对话状态机、工具调用/结果配对修复与 Turn 语义 |
| `src/effect/mod.rs`、`src/execution.rs`、`src/operation.rs` | Effect/Operation 标识、`ExecutionRef` 与运行快照 |
| `src/tool/{context,facts,footprint,output,result,validate}.rs` | 工具上下文、资源声明（`Touches`/`Scope`）、校验与结果载体 |
| `src/error.rs`、`src/error/retry.rs`、`src/streaming/event.rs` | 稳定错误码、重试策略与流式事件合同 |

## 修改红线与最小验证

- 变更任何公开字段或序列化标签前，先跑 `python -X utf8 scripts/maint-map.py impact <symbol>` 同步全链消费者；保持旧历史会话 JSONL 兼容读取。
- 最小验证：`cargo check --offline -p ziagent-core`（核心配对/回退变更时补跑 `cargo test --offline -p ziagent-core --lib`）
