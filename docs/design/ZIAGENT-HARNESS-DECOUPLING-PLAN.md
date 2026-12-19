# ZiAgent Harness 解耦与状态总线计划（2026-12-11 · 审计后立项）

> 来源：v13 能力审计 + 2026-12-11 第三批侦察（三路只读子代理全量测绘）。本文是待办设计稿，未落地部分不冒充已完成。

## 现状 ownership 链

```
ziagent-daemon (bin)
 └─ SessionManager (daemon.rs:424) ──schedules── ScheduleHub (OnceLock)
 │                                 └─gateway_hub (OnceLock, 2026-12-11 已绑定)
 ├─ LocalIpcServer (ipc/mod.rs:53) ──owns── GatewayHub (gateway/mod.rs:258)
 └─ Worker (worker.rs:205 spawn) ──owns── CommandService (command_service.rs:339)
                                          └─owns── LiveSession (live/mod.rs:482)
                                                   └─owns── Harness { rt: Runtime }
```

- 工具在 `LiveSession` 存在之前就注册进 `Runtime`（`HarnessBuilder` lib.rs:145-221）；handler 只有 `&mut Runtime + Entity`，无回溯引用。
- 全仓无 `Entity → LiveSession` 注册表；会话状态一律经 `rt.store` 组件读取（evolve/probe 的现行模式）。
- Worker `drive()` 只有 `CommandPort` 与 wake 两个输入；`Command::SetDynamicPrompt`（2026-12-11 新增）是第一个服务端→活会话的动态段命令。

## 目标架构（分阶段，每步可独立上线）

### 阶段 1（已完成）：存在性查询与动态段通道
- `SessionManager::live_session_ids()` 公开枚举活会话。
- `Command::SetDynamicPrompt{tag,text}` → `LiveSession::set_dynamic_prompt`（order 18 动态段）。
- gateway 绑定：`LocalIpcServer::bind` 调 `manager.bind_gateway(hub)`，订阅任务 diff 快照后向全部活会话分发 `ziagent.gateway_presence` 段。

### 阶段 2：SessionHost trait（server 内部解耦，不动协议）
在 `ziagent-server` 内定义（不进 core，避免协议面扩大）：

```rust
#[async_trait]
pub trait SessionHost: Send + Sync {
    async fn dispatch(&self, session_id: &str, origin: Option<EntrypointProfile>, req: CommandRequest)
        -> Result<Result<Reply, Failure>, String>;
    async fn live_session_ids(&self) -> Vec<String>;
    async fn open_isolated(&self, launch: SessionLaunchLite) -> Result<String, String>;
}
```

- `SessionManager` 实现之；scheduler runner 与 gateway 的 `ChannelRuntime` 改依赖 `Arc<dyn SessionHost>`，不再绑具体 `SessionManager`。
- 收益：轻量档装配点收敛到 trait 实现一处；测试可注入 fake host。

### 阶段 3：轻量档真工具限制
- `SessionLaunch` 增 `tool_tier: Option<ToolTier>`（protocol.rs）→ worker.rs 在 `drive()` 前按 tier 播种 `FrozenOfferedTools{read,search,todo,bash,write,edit}` + 空 `LoadedTools`。
- 同步门禁：`tool_search(call)` 激活路径（capabilities.rs:722-738）与 PTC `available()`（runtime/tools.rs:404-416）必须同样尊重 tier，否则限制只是建议。
- PersistentBot 目标不适用轻量档（共享长活会话），runner 侧显式拒绝或忽略并记注。

### 阶段 4：presence 事件总线（送达回执）
- gateway `set_state` 当前只发 unit 事件——消费者必须 re-snapshot + 自 diff（B5）。升级为带 payload 的 `GatewayDelta{platform, from, to}` 广播，订阅者免全量快照。
- IM 发送路径（media_out）回执回写同一总线：已送达/已失败 → 会话动态段更新为"附件已送达 QQ"或失败原因。
- 移动端设备列表从 pairing/devices 派生同样进总线（snapshot 已合成 mobile_pairing）。

## 四协议适配器收尾审计（2026-12-11 实测规模）

| 模块 | 行数 | 备注 |
|---|---|---|
| anthropic adapter_shared | 726 | 最大 shared |
| openai adapter_shared | 556 | + cache_policy 95（独有缓存策略文件） |
| gemini adapter_impl（单文件） | 880 | 无 shared 拆分，是四家最重 |
| openai_resp adapter_impl | 574 | + resp_types 三小文件 |
| 四家 streamer | 283 / 341 / 338 / 337 | SSE 解析重复高度疑似，本轮未逐行 diff，立项专项收敛（先写共享 SSE 行解析器 + 四家各留协议状态机） |
| adapters/support.rs | 385 | 已有共享层，收敛应进此文件 |

结论：cache 拒绝策略已在 core `CacheSupport::refusal`（spec.rs）统一，是正例；streamer 是下一个该收敛的重复面，但必须逐行 diff 后再动手，不盲重构。

## RPC 管线审计结论（2026-12-11 大纲级）

- `ipc_transport.rs`：AF_UNIX 传输工具层（bind/connect、Windows overlapped socket、稳定 socket 路径与权限），职责单一。
- `msgpack.rs`（531 行）：framed 编码（magic + max_bytes 上限），`to_framed_vec` 是桌面/守护进程的线格式入口。
- 未发现显式心跳函数；连接健康靠请求往返。大规模流式事件（进度行）走既有事件通道，批处理在投影层摘要化而非传输层。
- 待办（专项）：长会话高频小事件下测帧开销与延迟分布，再决定是否在 transport 层加 coalescing；先测后改。

## core 合同审计结论

- `Pricing`（catalog/spec.rs:70，费率）与 `Cost`（completion/request.rs:436，金额）是互补而非重复：`Pricing::cost()` 产出 `Cost`。已在两处补文档注释钉死分工，不合并。
- `CachePoint`（request.rs:587）与 `cache_points: Vec<CachePoint>` 是缓存断点的一等公民，适配器只消费声明，策略在 core 层统一（正例）。

## 第三批收尾状态（2026-12-12）

| 项 | 状态 | 说明 |
|---|---|---|
| ScheduleHost trait 解耦 | ✅ `ce42157` | runner 只依赖 trait，默认 run_prompt 在 host.rs，SessionManager 实现之 |
| 真工具限制 tier | ✅ `ce42157` | ToolTierLimit 独立组件（与 FrozenOfferedTools 前缀冻结分离，契约测试抓到混淆后修正），tool_search 与 PTC 双门禁 |
| 事件载荷升级 | ✅ `3b0550b` | GatewayDelta{platform,state} 覆盖 hub/渠道状态/配对门/iroh 到期；presence 订阅 delta 优先、快照 diff 回退；订阅端 try_recv 排空即应用层 coalescing |
| 附件送达回执 | ✅ `1697ef2` | tg/discord/feishu/qq flush 返回 DeliveryOutcome，回执以 ziagent.delivery_receipt 注入会话；微信只列名不发媒体，未改 |
| streamer 收敛 | ◐ 部分 | 传输（SseStreamer）、流错误提取、用量 token 判定已入 support；四家协议状态机（Anthropic thinking blocks / Gemini partial-arg JSON 路径累加 / OpenAI tool-call slots / Responses 类型化事件）语义不同，强行统一风险大于收益，保留分离，新增第五家协议时再评估 |
| RPC coalescing | ◐ 应用层已做 | 传输层合并待高频负载下先测帧开销与延迟分布（沿用上节先测后改），当前无开销问题证据 |
| 双跑验收（前缀变更） | ◐ 离线门禁已跑 | scripts/check-prefix-contract.ps1 实跑 PASS（含 v21→v22 预算）；真实 cached_tokens/TTFT A/B 需真实供应商调用花费，留操作者步骤：双隔离 ZIAGENT_HOME、同一极小提示词、对比会话 usage 中的 cached_tokens 与首字延迟；不在会话内擅自花费 |
| 模型侧上下文长度可见面 | ✅ `3b0550b` + `e048c29` | 注入行、状态字段、探针章节、工具摘要后缀、60%/75% 水位提醒全部删除（用户指令：模型不应感知实时长度）；界面 /context 与内部压缩估算保留 |
