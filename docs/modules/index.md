# 模块与子项目索引（机器真源同步 · 禁止手填过时统计）

> 按源码生成，运行 `graph --format check` 校验 · 生产预算：**`269,176 / 270,000` 行** · 完整可视化图谱见 [ARCHITECTURE-MAP.md](../generated/ARCHITECTURE-MAP.md) 与 [维护流程](../governance/atlas.md)。

## 正式模块清单（按单向架构层 L0 → L5 排列）

| 层级 | 模块 | 实时行数 | 文件数 | 规则入口 | 依赖上游 | 职责 |
|---|---|---:|---:|---|---|---|
| 根治理 | 根目录与 `docs/` | — | — | [AGENTS.md](../../AGENTS.md)、[低上下文指南](../governance/maintenance-guide.md) | — | 治理规范、低上下文导航与图谱同步 |
| L0 | `ziagent-core` | 12,336 | 52 | [规则](../../crates/ziagent-core/AGENTS.md) | *(无)* | 底层领域合同：消息/历史/工具 Schema/错误码/流事件/ExecutionRef |
| L0 | `ziagent-iroh-wire` | 1,615 | 2 | [规则](../../crates/ziagent-iroh-wire/AGENTS.md) | *(无)* | 单栈 iroh 1.6 E2EE QUIC 线协议与帧编解码真源：ALPN/RPC/PUSH/QrRootV2/低内存流控 |
| L1 | `ziagent-memory` | 8,665 | 21 | [规则](../../crates/ziagent-memory/AGENTS.md) | `core` | 轻量无库持久化：JSONL 会话日志/EventIndex/blobs 产物/压缩基础/双语画像 |
| L1 | `ziagent-mobile-net` | 3,519 | 4 | [规则](../../crates/ziagent-mobile-net/AGENTS.md) | `iroh-wire` | 移动端单栈 iroh 1.6 E2EE QUIC 客户端内核：C-ABI/JNI 双游标服务 Kotlin 与 Flutter |
| L1 | `ziagent-provider` | 14,453 | 75 | [规则](../../crates/ziagent-provider/AGENTS.md) | `core` | 唯一模型适配层：Catalog/ParamResolver/四协议请求与 SSE 流/KV Cache |
| L1 | `ziagent-tools` | 17,032 | 27 | [规则](../../crates/ziagent-tools/AGENTS.md) | `core` | 原生执行工具：流式 Read/并行 Search/Write/Edit/Shell/ConPTY/ProcessJob |
| L2 | `ziagent-harness-ext` | 7,717 | 12 | [规则](../../crates/ziagent-harness-ext/AGENTS.md) | `core`, `memory`, `provider`, `tools` | 零 Runtime 耦合领域扩展引擎：HTML→MD/SSRF 联网与 arXiv/用量单价/离线轨迹/自进化账本 |
| L2 | `ziagent-runtime` | 10,910 | 18 | [规则](../../crates/ziagent-runtime/AGENTS.md) | `core`, `memory` | 纯异步执行内核：EntityStore/无锁因果DAG/工具调度/Steer/Hooks/SideCall |
| L3 | `ziagent-harness` | 43,913 | 65 | [规则](../../crates/ziagent-harness/AGENTS.md) | `core`, `harness-ext`, `memory`, `provider`, `runtime`, `tools` | 业务编排层：分层工具/PTC/子代理/Bot/四层压缩/个人智能伴侣/质量门禁 |
| L3 | `ziagent-protocol` | 4,654 | 10 | [规则](../../packages/ziagent_protocol/AGENTS.md) | *(无)* | 跨端纯 Dart 协议包：SessionStateView/Delta/Bot/群聊/个人空间 DTO 与 ZiTransportClient |
| L4 | `ziagent-server` | 38,413 | 48 | [规则](../../crates/ziagent-server/AGENTS.md) | `core`, `harness`, `iroh-wire`, `provider`, `tools` | 统一后端守护进程：Daemon/ZIMP/HTTP/个人空间同步/iroh E2EE QUIC/IM 网关/群聊/定时 |
| L4 | `ziagent-ui-core` | 14,987 | 24 | [规则](../../packages/ziagent_ui_core/AGENTS.md) | `protocol` | 跨端共享纯 Flutter UI 核：Bot 头像/思维链/Markdown/二维码/思考滑块/委派卡片 |
| L5 | `ziagent-desktop` | 62,285 | 79 | [规则](../../apps/desktop/AGENTS.md) | `server`, `protocol`, `ui-core` | 原生桌面工作台：Flutter Desktop + Skia/纯 AF_UNIX IPC/多窗与分屏/设置与预览 |
| L5 | `ziagent-mobile` | 27,943 | 47 | [规则](../../apps/mobile/AGENTS.md) | `server`, `mobile-net`, `protocol`, `ui-core` | Android 17 首发移动/平板客户端：5 页视图/3D GLSL 肖像/双端动态笔记/单栈 iroh QUIC |

## 新建模块同步标准

1. 新建正式模块必须同时建立 `AGENTS.md`（≤ 50 行）、`CLAUDE.md`（`@AGENTS.md`）、`GEMINI.md`（`@AGENTS.md`），并在 `scripts/repo_atlas.py` 登记层级与职责。
2. 每次结构调整后可执行 `python -X utf8 scripts/maint-map.py graph --format sync` 与 `audit --strict`，自动同步架构图谱与本索引，避免跨文档数据漂移。
