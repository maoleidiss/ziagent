# ziagent-provider 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)、[低上下文维护指南](../../docs/governance/maintenance-guide.md)与[模型参数合同](../../docs/governance/model-parameters.md)。

## 职责与依赖边界

`crates/ziagent-provider` 是 ZiAgent 唯一模型配置、能力目录、参数校验与四协议网络适配层（仅依赖 `ziagent-core` 与 HTTP/序列化库，严禁反向依赖上层 crate）。
- 负责 `ModelConfig`（含可选 `PricingConfig`）、`Catalog`、`ParamResolver` 四层优先级解析与精确原生载荷生成；
- 负责 Gemini、Anthropic、OpenAI Chat Completions、OpenAI Responses 四协议请求/SSE 流、`ToolCallComplete` 预分派发射、KV Cache 断点、原生思考签名、用量映射及 HTTP 连接池。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/config.rs`、`src/catalog.rs`、`src/params.rs` | 配置文件读取、多模型目录、`PricingConfig` 与四层 `ParamResolver` |
| `src/bridge.rs` | 对接 `ziagent-core::Connector`，流式事件桥接、同模型历史自愈与 `ToolCallComplete` 派发 |
| `src/adapter/adapters/{anthropic,gemini,openai,openai_resp}/` | 四协议请求装配（`adapter_*.rs`）、SSE 流解析（`streamer.rs`）与缓存策略 |
| `src/webc/{web_client,web_stream,event_source_stream}.rs` | HTTP 连接池（`pool_max_idle_per_host`）、TTFB（`model.headers`）与 SSE 传输 |

## 修改红线与最小验证

- 禁止模型 ID 后缀推断或改写；`effort` 由用户四层配置驱动，ultra/max 在 bridge 闸门向下收敛到模型已声明最高档（未声明时官方端点沿用既有回退、非官方直传），未配置保持省略（详见 model-parameters 合同）；原生思考签名保留 `"ziagent_sdk_part"` 兼容键，跨模型不伪造私有签名；凭据严禁落盘源码或日志。
- 最小验证：`cargo check --offline -p ziagent-provider`（协议流解析或参数规则变更时补跑 `cargo test --offline -p ziagent-provider --lib`）
