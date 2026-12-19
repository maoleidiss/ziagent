# packages/ziagent_protocol 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[模块索引](../../docs/modules/index.md)。

## 职责与依赖边界

`packages/ziagent_protocol` 是桌面端（`apps/desktop`）与手机端（`apps/mobile`）共享的纯 Dart 协议包，**严禁引入 Flutter UI 依赖或平台原生通道**。
- `lib/src/{models,domain_models,model_admin_models,personal_models,turn_grouping}.dart`：与 `crates/ziagent-server/src/daemon.rs` `define_session_delta!` 及个人空间同步严格对齐的双端共享 DTO。
- `lib/src/transport_client.dart`：跨端统一 `ZiTransportClient` 抽象接口（桌面端 ZIMP UDS 实现与手机端单栈 `iroh` QUIC 实现解耦）。

## 修改红线与最小验证

- 任何 `Command` / `SessionDelta` / 个人空间字段变更先跑 `python -X utf8 scripts/maint-map.py contract-diff` 看精准线格式差异，同步更新本包后跑 `maint-map.py audit --strict`。
- 最小验证：`dart analyze packages/ziagent_protocol` 与 `packages/ziagent_protocol` `dart test`（字段变更时再跑 `maint-map.py audit --strict`）。
