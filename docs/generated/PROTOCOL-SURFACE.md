# ZiAgent 全栈跨端协议表面快照（自动生成 · 严禁手改）

> 生成命令：`python -X utf8 scripts/maint-map.py contract --sync` · 覆盖 6 条跨端协议链 · 前端适配优先读本文件与 `maint-map.py contract-diff`，无需通读 Rust 业务实现。

## 1. 概览统计

| 协议链 | 上游真源 | 规模 | 下游消费者 |
|---|---|---:|---|
| ① 上行 `Command` | `crates/ziagent-harness/src/command_service.rs` | 49 个 | Desktop(`23`) / Mobile(`19`) |
| ② `SessionDelta` | `crates/ziagent-server/src/daemon.rs` | 57 字段 | `ziagent_protocol/models.dart`（已同步 `46` / 登记忽略 `11`） |
| ③ Desktop ZIMP | `crates/ziagent-server/src/ipc/protocol.rs` | Req `94` / Push `14` | `apps/desktop/lib/protocol/ipc_client.dart` |
| ④ HTTP / iroh | `crates/ziagent-server/src/http{,_personal}.rs` | 86 路由 | `apps/mobile/lib/net/iroh_transport_client.dart`（调用 `49`） |
| ⑤ 双通道 Push | `ipc/mod.rs` / `iroh_remote.rs` | 9 类事件 | Desktop ZIMP / Mobile iroh |
| ⑥ Mobile FFI/JNI | `crates/ziagent-mobile-net/src/{ffi,jni_android}.rs` | C-ABI `15` / JNI `9` | `zi_net_ffi.dart` + `ZiNetBridge.kt` |

## 2. 上行 `Command` 线格式（`type` snake_case）

| `type` | 参数签名 | 桌面 | 手机 |
|---|---|:---:|:---:|
| `submit` | `text: String`, `images?: Vec<ImageInput>`, `attachments?: Vec<AttachmentInput>`, `mode?: InputMode`, `effort?: Option<String>` | ✓ | ✓ |
| `agent_message` | `agent_id: String`, `text: String`, `mode?: InputMode` | ✓ | · |
| `slash` | `input: String`, `images?: Vec<ImageInput>`, `attachments?: Vec<AttachmentInput>`, `mode?: InputMode`, `effort?: Option<String>` | ✓ | ✓ |
| `cancel` | — | ✓ | ✓ |
| `cancel_run` | `expected_run_id: String` | · | ✓ |
| `retry_interrupted` | — | · | · |
| `recall_pending_input` | `id: String` | · | ✓ |
| `promote_pending_input` | `id: String` | · | ✓ |
| `yield_active_tool` | — | ✓ | ✓ |
| `set_output_style` | `style: String` | ✓ | ✓ |
| `set_content_style` | `style: String` | ✓ | ✓ |
| `pin_constraint` | `text: String` | · | · |
| `remove_constraint` | `index: usize` | · | · |
| `model` | `name: String` | ✓ | ✓ |
| `effort` | `value: String` | ✓ | ✓ |
| `probe_models` | — | ✓ | · |
| `mode` | `mode: StrategyMode`, `enabled: bool` | ✓ | ✓ |
| `agent_limit` | `limit: usize` | · | · |
| `budget` | `budget: RunBudget` | · | · |
| `reset_explore` | — | ✓ | · |
| `goal` | `condition: String`, `criteria?: Vec<GoalCriterion>`, `max_continuations?: u32` | · | · |
| `clear_goal` | — | ✓ | ✓ |
| `compact` | `focus?: String` | ✓ | ✓ |
| `uncompact` | — | · | · |
| `set_compaction` | `auto_compact?: Option<bool>`, `clear_percent?: Option<u8>`, `summary_percent?: Option<u8>`, `keep_percent?: Option<u8>` | ✓ | · |
| `set_context_limit` | `limit?: Option<u64>` | ✓ | · |
| `context_tree` | — | · | · |
| `rewind` | `message_id: String`, `before?: bool`, `restore_files?: bool` | ✓ | ✓ |
| `refresh_context` | — | · | · |
| `answer` | `batch: String`, `question: String`, `text: String`, `custom?: bool` | ✓ | ✓ |
| `skip_question` | `batch: String`, `reason: String` | ✓ | ✓ |
| `session` | — | ✓ | · |
| `set_dynamic_prompt` | `tag: String`, `text: String` | · | · |
| `set_tool_tier` | `tier: String` | · | · |
| `set_entrypoint` | `profile: crate::entrypoint::EntrypointProfile` | · | · |
| `preview_ack` | `seq: u64`, `tab_id?: Option<String>`, `ok: bool`, `error?: Option<String>`, `open_tabs?: Vec<crate::desktop_preview::PreviewTabSummary>` | · | · |
| `preview_interaction` | `kind: String`, `tab_id?: Option<String>`, `path?: Option<String>`, `summary?: Option<String>` | · | · |
| `rename_session` | `title: String` | ✓ | ✓ |
| `set_shell` | `shell?: Option<String>` | ✓ | · |
| `agents` | — | · | · |
| `bots` | — | · | · |
| `trace` | — | · | · |
| `usage` | — | · | · |
| `todo` | `operation: TodoCommand` | ✓ | ✓ |
| `evolve` | `operation: EvolveCommand` | · | · |
| `memory` | `operation: MemoryCommand` | · | · |
| `events` | `after?: Option<u64>`, `limit?: usize` | · | · |
| `artifact` | `reference: ArtifactRef` | · | · |
| `shutdown` | — | · | · |

## 3. 双通道下行事件推送对称矩阵

| 逻辑事件 | Desktop ZIMP | Mobile iroh |
|---|:---:|:---:|
| `session_patch_or_delta` | ✓ | — |
| `session_full` | — | — |
| `catalog_changed` | ✓ | — |
| `model_catalog_changed` | ✓ | — |
| `group_event` | ✓ | — |
| `schedule_event` | ✓ | — |
| `personal_event` | — | — |
| `gateway_event` | ✓ | — |
| `pty_stream` | ✓ | — |

## 4. `SessionDelta` 与 FFI/JNI 快速索引

- **已同步至 `ziagent_protocol`（46）**：`active_tools`, `activity`, `agents`, `busy`, `cache_hit_percent`, `capabilities`, `compaction`, `compaction_keep_percent`, `compaction_summary_percent`, `content_style`, `context_breakdown`, `context_limit`, `context_limit_override`, `context_tokens`, `effort`, `error`, `event_revision`, `explore_phase`, `goal`, `items_offset`, `jobs`, `last_request_ms`, `model`, `model_reference`, `modes`, `outcome`, `output_style`, `partial_reasoning_summary`, `partial_text`, `pending_inputs`, `pending_question`, `pinned_constraints`, `planning_tools`, `preview_directive`, `preview_directives`, `quality`, `run`, `run_item_start`, `session_title`, `session_tokens`, `shell_env`, `task_elapsed_secs`, `task_tokens`, `todo`, `tokens_per_second`, `total_items`
- **已知内部/省略字段（11）**：`auto_compact`, `board`, `closed`, `effort_source`, `entrypoint`, `failure`, `integrity`, `notice`, `scripts`, `tasks`, `ttft_ms`
- **Desktop ZIMP `IpcPush`（14）**：`hello_ack`, `pong`, `response`, `patch`, `catalog_changed`, `model_catalog_changed`, `group_event`, `bot_event`, `schedule_event`, `gateway_event`, `pty_output`, `pty_screen`, `pty_exit`, `error`
- **Mobile C-ABI（15）**：`zi_net_configure`, `zi_net_set_data_dir`, `zi_net_disconnect`, `zi_net_network_changed`, `zi_net_pair_qr`, `zi_net_switch_host`, `zi_net_rpc`, `zi_net_rpc_host`, `zi_net_subscribe_session`, `zi_net_telemetry_json`, `zi_net_poll_event`, `zi_net_poll_batch`, `zi_net_set_ui_active`, `zi_net_free_str`, `zi_net_free_bytes`
- **Mobile JNI（9）**：`nativeInitContext`, `nativeSetDataDir`, `nativeConfigure`, `nativeDisconnect`, `nativeNetworkChanged`, `nativeSetUiActive`, `nativeTelemetryJson`, `nativePollEvent`, `nativeRpc`

完整字段/路由/参数明细见机器真源 `docs/generated/PROTOCOL-CONTRACT.json`；查看后端改动引起的端侧适配清单请运行 `python -X utf8 scripts/maint-map.py contract-diff`。
