# ZiAgent 机器真源总览（L0 自动生成 · 严禁手改）

> 生成命令：`python -X utf8 scripts/maint-map.py graph --format sync` · 预算：**`269,062 / 270,000` 行（余 938 行）** · 超 1,500 行文件：**31** 个 · 分层违规：**0** 项

| 层级 | 模块 | 路径 | 生产行数 | 文件数 | 上游依赖 | 职责摘要 |
|---|---|---|---:|---:|---|---|
| L0 | `ziagent-core` | `crates/ziagent-core` | 12,336 | 52 | *(底座)* | 底层领域合同：消息/历史/工具 Schema/错误码/流事件/ExecutionRef |
| L0 | `ziagent-iroh-wire` | `crates/ziagent-iroh-wire` | 1,615 | 2 | *(底座)* | 单栈 iroh 1.6 E2EE QUIC 线协议与帧编解码真源：ALPN/RPC/PUSH/QrRootV2/低内存流控 |
| L1 | `ziagent-memory` | `crates/ziagent-memory` | 8,665 | 21 | `core` | 轻量无库持久化：JSONL 会话日志/EventIndex/blobs 产物/压缩基础/双语画像 |
| L1 | `ziagent-mobile-net` | `crates/ziagent-mobile-net` | 3,474 | 4 | `iroh-wire` | 移动端单栈 iroh 1.6 E2EE QUIC 客户端内核：C-ABI/JNI 双游标服务 Kotlin 与 Flutter |
| L1 | `ziagent-provider` | `crates/ziagent-provider` | 14,497 | 75 | `core` | 唯一模型适配层：Catalog/ParamResolver/四协议请求与 SSE 流/KV Cache |
| L1 | `ziagent-tools` | `crates/ziagent-tools` | 17,032 | 27 | `core` | 原生执行工具：流式 Read/并行 Search/Write/Edit/Shell/ConPTY/ProcessJob |
| L2 | `ziagent-harness-ext` | `crates/ziagent-harness-ext` | 7,717 | 12 | `core`, `memory`, `provider`, `tools` | 零 Runtime 耦合领域扩展引擎：HTML→MD/SSRF 联网与 arXiv/用量单价/离线轨迹/自进化账本 |
| L2 | `ziagent-runtime` | `crates/ziagent-runtime` | 10,941 | 18 | `core`, `memory` | 纯异步执行内核：EntityStore/无锁因果DAG/工具调度/Steer/Hooks/SideCall |
| L3 | `ziagent-harness` | `crates/ziagent-harness` | 43,910 | 65 | `core`, `harness-ext`, `memory`, `provider`, `runtime`, `tools` | 业务编排层：分层工具/PTC/子代理/Bot/四层压缩/个人智能伴侣/质量门禁 |
| L3 | `ziagent-protocol` | `packages/ziagent_protocol` | 4,659 | 10 | *(底座)* | 跨端纯 Dart 协议包：SessionStateView/Delta/Bot/群聊/个人空间 DTO 与 ZiTransportClient |
| L4 | `ziagent-server` | `crates/ziagent-server` | 38,433 | 48 | `core`, `harness`, `iroh-wire`, `provider`, `tools` | 统一后端守护进程：Daemon/ZIMP/HTTP/个人空间同步/iroh E2EE QUIC/IM 网关/群聊/定时 |
| L4 | `ziagent-ui-core` | `packages/ziagent_ui_core` | 14,987 | 24 | `protocol` | 跨端共享纯 Flutter UI 核：Bot 头像/思维链/Markdown/二维码/思考滑块/委派卡片 |
| L5 | `ziagent-desktop` | `apps/desktop` | 61,882 | 82 | `server`, `protocol`, `ui-core` | 原生桌面工作台：Flutter Desktop + Skia/纯 AF_UNIX IPC/多窗与分屏/设置与预览 |
| L5 | `ziagent-mobile` | `apps/mobile` | 28,180 | 48 | `server`, `mobile-net`, `protocol`, `ui-core` | Android 17 首发移动/平板客户端：5 页视图/3D GLSL 肖像/双端动态笔记/单栈 iroh QUIC |

完整依赖图见 [ARCHITECTURE-MAP.md](ARCHITECTURE-MAP.md)。交互看板由同步命令在本机生成，见 [维护流程](../governance/atlas.md)。
