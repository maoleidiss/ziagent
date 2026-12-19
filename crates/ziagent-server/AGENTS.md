# ziagent-server 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)（场景 C）。

## 职责与依赖边界

`crates/ziagent-server` 是统一后端守护进程、跨端协议边界与本地/远程传输层（依赖 `ziagent-harness`/`ziagent-provider`，严禁依赖任何 UI 渲染库）。
- 为原生桌面端（`apps/desktop`）、原生手机端（`apps/mobile`）与 IM 网关暴露同一 Runtime 会话服务，不另建工具执行器或 Agent 循环。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/protocol.rs`、`src/worker.rs`、`src/session.rs` | 共享 DTO（`ClientKind`/`ClientProfile`）、单会话 Actor `Worker`（33ms 节流）与目录扫描 |
| `src/daemon.rs`、`src/bin/ziagent_daemon.rs` | `SessionManager`、`define_session_delta!`、`diff_view()` 与守护进程入口（`mimalloc` + 2 worker/16 blocking） |
| `src/ipc/{mod,protocol,dispatch}.rs`、`src/ipc_transport.rs`、`src/msgpack.rs` | 本地桌面端纯 `AF_UNIX` / UDS（无 TCP 回退）+ `8B ZIMP + MessagePack` 通道、异步 RPC 与推送 |
| `src/pairing.rs`、`src/iroh_remote.rs`、`src/http{,_personal,_sessions}.rs` | 局域网优选/v2 iroh 二维码/`zidev_` 令牌、单栈 `iroh 1.6` E2EE QUIC（`0x01` RPC + `0x02` PUSH）与进程内 `/v1/*` 路由 |
| `src/personal_space/{mod,storage,reactions,companion_bridge}.rs`、`src/peer_mesh.rs` | 双端动态/笔记增量游标同步、256 KiB 分片媒体存储与跨机 Peer Mesh |
| `src/gateway/{mod,channels,codec,qr}.rs` | 闲置零内存 `GatewayHub`、`ActiveRemoteApi` 自动停监听及 QQ/微信/飞书/企微/Discord/Telegram 网关 |
| `src/group_orchestrator/{mod,tools,runtime}.rs`、`src/group_store.rs`、`src/agent_bus.rs` | 多 Bot 群内协作、跨群路由与群持久化 |
| `src/scheduler/{mod,cron,runner}.rs`、`src/preview_host.rs` | 无数据库后台定时任务与漏跑补跑（`ScheduleHub`）、ConPTY 终端/文档预览宿主 |

## 修改红线与最小验证

- 手机端独占单栈 `iroh 1.6` QUIC（直连优先、免费 n0 中继已移除 + pkarr/DNS 身份发现（`presets::N0DisableRelay`），`iroh_remote.rs` + `pairing.rs` + `zidev_`），严禁将本地无设备鉴权的 `ipc/` 暴露到非回环网卡。
- 修改 `Command`/`IpcRequest`/`IpcPush`/`SessionDelta`/HTTP 路由后，跑 `python -X utf8 scripts/maint-map.py contract-diff` 与 `audit --strict` 校验全栈 6 链协议同步。
- 最小验证：`cargo check --offline -p ziagent-server --features serve`（改传输/鉴权/差分时补跑 `cargo test --offline -p ziagent-server --features serve --lib -- --test-threads=1`）。
