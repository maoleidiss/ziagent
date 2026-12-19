# crates/ziagent-iroh-wire 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)。

## 职责与依赖边界

`crates/ziagent-iroh-wire` 是 L0 单栈 `iroh 1.6` E2EE QUIC 线协议与帧编解码单一真源，**零依赖任何内部 `ziagent-*` crate**。
- 统一导出 `ZI_MOBILE_ALPN`、`STREAM_RPC`/`STREAM_PUSH`、长度限制常量、`RpcRequestHeader`/`RpcResponse`/`PushAuthHeader`/`PushControlOp`/`QrRootV2`、`low_mem_quic_config()`、`build_endpoint_addr()` 与 `exchange_rpc_on_conn()`，消除移动端（`ziagent-mobile-net`）与服务端/跨机互联（`ziagent-server`）三份重复定义。

## 修改红线与最小验证

- 任何字段重命名或帧头变更需同步核对 `ziagent-mobile-net` 与 `ziagent-server` 两侧消费者，保持 v2 二维码与 `ziagent/mobile/2` 线协议兼容。
- 最小验证：`cargo check --offline -p ziagent-iroh-wire`（协议变更时补跑 `cargo test --offline -p ziagent-mobile-net --lib`）。
