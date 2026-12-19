# ZiAgent 零错误文件夹与架构关系图谱（自动生成 · 严禁手改）

> **单一真源承诺**：本文件 100% 由 `scripts/repo_atlas.py` 从 `Cargo.toml`、`pubspec.yaml`、Rust `use crate::`、Dart `import/part` 与跨端协议定义自动提取。任何手动修改都会被下次生成覆盖；架构漂移将由 `python -X utf8 scripts/maint-map.py audit --strict` 直接拦截。

- **生产源码总量**：`269,182 / 270,000` 行（剩余 `818` 行）
- **架构违规与环检测**：0 违规（严格单向 DAG）
- **跨端接口索引**：IPC Req `94` · IPC Push `14` · HTTP `88` · iroh `45` · Slash `68` · Tools `30` · 桌面视图 `89` · 手机视图 `37` · 共享 UI `31` · FFI/JNI `25`

## 1. 全仓模块单向依赖 DAG（自动解析自 `Cargo.toml` + 跨进程协议）

```mermaid
flowchart TB
    subgraph L0["L0 领域合同底座"]
        ziagent_core["ziagent-core<br/>12,336L · 52 files"]
        ziagent_iroh_wire["ziagent-iroh-wire<br/>1,615L · 2 files"]
    end
    subgraph L1["L1 基础设施层"]
        ziagent_memory["ziagent-memory<br/>8,665L · 21 files"]
        ziagent_mobile_net["ziagent-mobile-net<br/>3,519L · 4 files"]
        ziagent_provider["ziagent-provider<br/>14,453L · 75 files"]
        ziagent_tools["ziagent-tools<br/>17,032L · 27 files"]
    end
    subgraph L2["L2 纯异步执行内核"]
        ziagent_harness_ext["ziagent-harness-ext<br/>7,717L · 12 files"]
        ziagent_runtime["ziagent-runtime<br/>10,910L · 18 files"]
    end
    subgraph L3["L3 Agent 业务编排层"]
        ziagent_harness["ziagent-harness<br/>43,913L · 65 files"]
        ziagent_protocol["ziagent-protocol<br/>4,654L · 10 files"]
    end
    subgraph L4["L4 统一守护进程与传输层"]
        ziagent_server["ziagent-server<br/>38,413L · 48 files"]
        ziagent_ui_core["ziagent-ui-core<br/>14,987L · 24 files"]
    end
    subgraph L5["L5 纯呈现客户端层"]
        ziagent_desktop["ziagent-desktop<br/>62,291L · 79 files"]
        ziagent_mobile["ziagent-mobile<br/>27,943L · 47 files"]
    end
    ziagent_memory --> ziagent_core
    ziagent_mobile_net --> ziagent_iroh_wire
    ziagent_provider --> ziagent_core
    ziagent_tools --> ziagent_core
    ziagent_harness_ext --> ziagent_core
    ziagent_harness_ext --> ziagent_memory
    ziagent_harness_ext --> ziagent_provider
    ziagent_harness_ext --> ziagent_tools
    ziagent_runtime --> ziagent_core
    ziagent_runtime --> ziagent_memory
    ziagent_harness --> ziagent_core
    ziagent_harness --> ziagent_harness_ext
    ziagent_harness --> ziagent_memory
    ziagent_harness --> ziagent_provider
    ziagent_harness --> ziagent_runtime
    ziagent_harness --> ziagent_tools
    ziagent_server --> ziagent_core
    ziagent_server --> ziagent_harness
    ziagent_server --> ziagent_iroh_wire
    ziagent_server --> ziagent_provider
    ziagent_server --> ziagent_tools
    ziagent_ui_core --> ziagent_protocol
    ziagent_desktop -. "AF_UNIX + 8B ZIMP/MsgPack" .-> ziagent_server
    ziagent_desktop --> ziagent_protocol
    ziagent_desktop --> ziagent_ui_core
    ziagent_mobile -. "iroh 1.6 E2EE QUIC" .-> ziagent_server
    ziagent_mobile --> ziagent_mobile_net
    ziagent_mobile --> ziagent_protocol
    ziagent_mobile --> ziagent_ui_core
```

## 2. 双端 Flutter 文件夹真实依赖关系（自动解析自 Dart `import`/`part`）

### 2.1 桌面端 `apps/desktop/lib/`

```mermaid
flowchart LR
    desk__root_["(root)/<br/>229L · 1 files"]
    desk_l10n["l10n/<br/>1,501L · 1 files"]
    desk_platform["platform/<br/>1,028L · 1 files"]
    desk_protocol["protocol/<br/>2,471L · 3 files"]
    desk_services["services/<br/>261L · 1 files"]
    desk_state["state/<br/>11,248L · 7 files"]
    desk_theme["theme/<br/>2,764L · 4 files"]
    desk_widgets["widgets/<br/>42,680L · 61 files"]
    desk__root_ -- "1" --> desk_l10n
    desk__root_ -- "1" --> desk_platform
    desk__root_ -- "1" --> desk_services
    desk__root_ -- "1" --> desk_state
    desk__root_ -- "2" --> desk_theme
    desk__root_ -- "2" --> desk_widgets
    desk_platform -- "1" --> desk_services
    desk_protocol -- "2" --> desk_services
    desk_state -- "1" --> desk_l10n
    desk_state -- "1" --> desk_platform
    desk_state -- "3" --> desk_protocol
    desk_state -- "1" --> desk_services
    desk_state -- "1" --> desk_theme
    desk_state -- "1" --> desk_widgets
    desk_theme -- "1" --> desk_platform
    desk_theme -- "1" --> desk_services
    desk_widgets -- "1" --> desk__root_
    desk_widgets -- "17" --> desk_l10n
    desk_widgets -- "13" --> desk_platform
    desk_widgets -- "36" --> desk_protocol
    desk_widgets -- "4" --> desk_services
    desk_widgets -- "33" --> desk_state
    desk_widgets -- "122" --> desk_theme
```

### 2.2 手机端 `apps/mobile/lib/`

```mermaid
flowchart LR
    mob__root_["(root)/<br/>317L · 1 files"]
    mob_net["net/<br/>2,336L · 3 files"]
    mob_state["state/<br/>5,208L · 6 files"]
    mob_theme["theme/<br/>651L · 4 files"]
    mob_widgets["widgets/<br/>16,953L · 25 files"]
    mob__root_ -- "1" --> mob_net
    mob__root_ -- "1" --> mob_state
    mob__root_ -- "1" --> mob_theme
    mob__root_ -- "6" --> mob_widgets
    mob_state -- "5" --> mob_net
    mob_state -- "2" --> mob_theme
    mob_widgets -- "5" --> mob_net
    mob_widgets -- "10" --> mob_state
    mob_widgets -- "20" --> mob_theme
```

## 3. 核心 Rust 模块内部文件夹/子模块高频耦合图（自动解析自 `use crate::`）

### `ziagent-harness`（内部子模块引用 Top 22）

```mermaid
flowchart LR
    ziagent_harness_activity["activity<br/>725L"]
    ziagent_harness_agent_comms["agent_comms<br/>699L"]
    ziagent_harness_agents["agents<br/>5,210L"]
    ziagent_harness_capabilities["capabilities<br/>1,770L"]
    ziagent_harness_command_service["command_service<br/>1,738L"]
    ziagent_harness_compaction["compaction<br/>3,484L"]
    ziagent_harness_entrypoint["entrypoint<br/>361L"]
    ziagent_harness_evidence["evidence<br/>1,370L"]
    ziagent_harness_evolution["evolution<br/>110L"]
    ziagent_harness_extensions["extensions<br/>280L"]
    ziagent_harness_live["live<br/>5,196L"]
    ziagent_harness_personal_companion["personal_companion<br/>1,077L"]
    ziagent_harness_plan["plan<br/>1,248L"]
    ziagent_harness_project_memory["project_memory<br/>1,082L"]
    ziagent_harness_quality["quality<br/>1,699L"]
    ziagent_harness_strategies["strategies<br/>2,887L"]
    ziagent_harness_todo["todo<br/>934L"]
    ziagent_harness_live -- "41" --> ziagent_harness_agents
    ziagent_harness_agents -- "37" --> ziagent_harness_agent_comms
    ziagent_harness_live -- "29" --> ziagent_harness_strategies
    ziagent_harness_live -- "28" --> ziagent_harness_compaction
    ziagent_harness_live -- "24" --> ziagent_harness_quality
    ziagent_harness_project_memory -- "21" --> ziagent_harness_agents
    ziagent_harness_strategies -- "18" --> ziagent_harness_plan
    ziagent_harness_live -- "17" --> ziagent_harness_command_service
    ziagent_harness_command_service -- "13" --> ziagent_harness_entrypoint
    ziagent_harness_agents -- "10" --> ziagent_harness_evidence
    ziagent_harness_agents -- "10" --> ziagent_harness_compaction
    ziagent_harness_live -- "10" --> ziagent_harness_personal_companion
    ziagent_harness_live -- "9" --> ziagent_harness_extensions
    ziagent_harness_live -- "9" --> ziagent_harness_todo
    ziagent_harness_live -- "9" --> ziagent_harness_entrypoint
    ziagent_harness_agents -- "7" --> ziagent_harness_live
    ziagent_harness_live -- "7" --> ziagent_harness_capabilities
    ziagent_harness_live -- "7" --> ziagent_harness_activity
    ziagent_harness_capabilities -- "6" --> ziagent_harness_evolution
    ziagent_harness_compaction -- "6" --> ziagent_harness_quality
    ziagent_harness_compaction -- "6" --> ziagent_harness_agents
    ziagent_harness_agent_comms -- "5" --> ziagent_harness_agents
```

### `ziagent-server`（内部子模块引用 Top 22）

```mermaid
flowchart LR
    ziagent_server_agent_bus["agent_bus<br/>311L"]
    ziagent_server_daemon["daemon<br/>3,175L"]
    ziagent_server_daemon_catalog["daemon_catalog<br/>941L"]
    ziagent_server_daemon_ops["daemon_ops<br/>1,715L"]
    ziagent_server_gateway["gateway<br/>8,069L"]
    ziagent_server_group_orchestrator["group_orchestrator<br/>2,716L"]
    ziagent_server_http["http<br/>1,552L"]
    ziagent_server_http_personal["http_personal<br/>444L"]
    ziagent_server_ipc["ipc<br/>2,835L"]
    ziagent_server_iroh_remote["iroh_remote<br/>2,235L"]
    ziagent_server_model_admin["model_admin<br/>1,118L"]
    ziagent_server_pairing["pairing<br/>723L"]
    ziagent_server_personal_space["personal_space<br/>3,686L"]
    ziagent_server_preview_host["preview_host<br/>766L"]
    ziagent_server_protocol["protocol<br/>202L"]
    ziagent_server_scheduler["scheduler<br/>1,710L"]
    ziagent_server_session_index_db["session_index_db<br/>311L"]
    ziagent_server_worker["worker<br/>861L"]
    ziagent_server_ipc -- "16" --> ziagent_server_gateway
    ziagent_server_http -- "15" --> ziagent_server_protocol
    ziagent_server_daemon -- "13" --> ziagent_server_protocol
    ziagent_server_daemon -- "13" --> ziagent_server_session_index_db
    ziagent_server_http_personal -- "13" --> ziagent_server_personal_space
    ziagent_server_daemon_ops -- "12" --> ziagent_server_protocol
    ziagent_server_ipc -- "12" --> ziagent_server_preview_host
    ziagent_server_iroh_remote -- "11" --> ziagent_server_worker
    ziagent_server_worker -- "10" --> ziagent_server_protocol
    ziagent_server_daemon -- "9" --> ziagent_server_scheduler
    ziagent_server_daemon -- "9" --> ziagent_server_agent_bus
    ziagent_server_daemon_ops -- "9" --> ziagent_server_daemon_catalog
    ziagent_server_ipc -- "9" --> ziagent_server_protocol
    ziagent_server_daemon -- "8" --> ziagent_server_personal_space
    ziagent_server_gateway -- "8" --> ziagent_server_protocol
    ziagent_server_iroh_remote -- "7" --> ziagent_server_ipc
    ziagent_server_iroh_remote -- "7" --> ziagent_server_group_orchestrator
    ziagent_server_gateway -- "6" --> ziagent_server_model_admin
    ziagent_server_ipc -- "6" --> ziagent_server_model_admin
    ziagent_server_daemon -- "5" --> ziagent_server_daemon_catalog
    ziagent_server_http -- "5" --> ziagent_server_pairing
    ziagent_server_http -- "5" --> ziagent_server_model_admin
```

### `ziagent-core`（内部子模块引用 Top 19）

```mermaid
flowchart LR
    ziagent_core_catalog["catalog<br/>599L"]
    ziagent_core_completion["completion<br/>3,681L"]
    ziagent_core_conversation["conversation<br/>2,391L"]
    ziagent_core_effect["effect<br/>346L"]
    ziagent_core_error["error<br/>694L"]
    ziagent_core_json_utils["json_utils<br/>277L"]
    ziagent_core_naming["naming<br/>34L"]
    ziagent_core_operation["operation<br/>29L"]
    ziagent_core_paths["paths<br/>92L"]
    ziagent_core_provider_response["provider_response<br/>304L"]
    ziagent_core_providers["providers<br/>176L"]
    ziagent_core_serve["serve<br/>439L"]
    ziagent_core_streaming["streaming<br/>265L"]
    ziagent_core_tool["tool<br/>2,675L"]
    ziagent_core_serve -- "13" --> ziagent_core_tool
    ziagent_core_serve -- "6" --> ziagent_core_effect
    ziagent_core_tool -- "6" --> ziagent_core_effect
    ziagent_core_catalog -- "4" --> ziagent_core_providers
    ziagent_core_tool -- "4" --> ziagent_core_serve
    ziagent_core_completion -- "3" --> ziagent_core_conversation
    ziagent_core_error -- "3" --> ziagent_core_provider_response
    ziagent_core_serve -- "3" --> ziagent_core_operation
    ziagent_core_tool -- "3" --> ziagent_core_naming
    ziagent_core_tool -- "3" --> ziagent_core_streaming
    ziagent_core_catalog -- "2" --> ziagent_core_completion
    ziagent_core_completion -- "2" --> ziagent_core_tool
    ziagent_core_completion -- "2" --> ziagent_core_json_utils
    ziagent_core_conversation -- "2" --> ziagent_core_naming
    ziagent_core_conversation -- "2" --> ziagent_core_tool
    ziagent_core_provider_response -- "2" --> ziagent_core_error
    ziagent_core_serve -- "2" --> ziagent_core_completion
    ziagent_core_streaming -- "2" --> ziagent_core_completion
    ziagent_core_tool -- "2" --> ziagent_core_paths
```

### `ziagent-runtime`（内部子模块引用 Top 10）

```mermaid
flowchart LR
    ziagent_runtime_agent["agent<br/>983L"]
    ziagent_runtime_cold_offload["cold_offload<br/>783L"]
    ziagent_runtime_concurrency["concurrency<br/>831L"]
    ziagent_runtime_engine["engine<br/>4,495L"]
    ziagent_runtime_execution["execution<br/>942L"]
    ziagent_runtime_hooks["hooks<br/>333L"]
    ziagent_runtime_retry["retry<br/>216L"]
    ziagent_runtime_steer["steer<br/>484L"]
    ziagent_runtime_store["store<br/>412L"]
    ziagent_runtime_tool_events["tool_events<br/>159L"]
    ziagent_runtime_tools["tools<br/>430L"]
    ziagent_runtime_engine -- "6" --> ziagent_runtime_tools
    ziagent_runtime_engine -- "5" --> ziagent_runtime_cold_offload
    ziagent_runtime_steer -- "4" --> ziagent_runtime_hooks
    ziagent_runtime_steer -- "3" --> ziagent_runtime_execution
    ziagent_runtime_engine -- "2" --> ziagent_runtime_concurrency
    ziagent_runtime_engine -- "2" --> ziagent_runtime_retry
    ziagent_runtime_engine -- "2" --> ziagent_runtime_store
    ziagent_runtime_engine -- "2" --> ziagent_runtime_tool_events
    ziagent_runtime_execution -- "2" --> ziagent_runtime_agent
    ziagent_runtime_steer -- "2" --> ziagent_runtime_agent
```

## 4. 端到端数据流与跨层文件落点（桌面端 + 手机端 + Rust Runtime）

```mermaid
flowchart LR
    UD["桌面端 UI"] --> C1["apps/desktop/lib/widgets/composer_bar.dart"]
    C1 --> S1["apps/desktop/lib/state/workbench_state.dart"]
    S1 --> P1["apps/desktop/lib/protocol/ipc_client.dart"]
    P1 -. "AF_UNIX ZIMP" .-> IPC["crates/ziagent-server/src/ipc/"]
    UM["手机端 UI / Kotlin"] --> M1["apps/mobile/lib/state/mobile_state.dart"]
    M1 --> M2["apps/mobile/lib/net/iroh_transport_client.dart"]
    M2 --> MN["crates/ziagent-mobile-net/src/{lib,ffi,jni_android}.rs"]
    MN -. "iroh 1.6 E2EE QUIC" .-> IR["crates/ziagent-server/src/iroh_remote.rs"]
    IR --> HTTP["crates/ziagent-server/src/http{,_personal}.rs"]
    IPC --> D["crates/ziagent-server/src/daemon.rs"]
    HTTP --> D
    D --> W["crates/ziagent-server/src/worker.rs"]
    W --> H["crates/ziagent-harness/src/live/"]
    H --> RT["crates/ziagent-runtime/src/engine/"]
    RT --> PR["crates/ziagent-provider/src/bridge.rs"]
    RT --> TL["crates/ziagent-tools/src/terminal/"]
    RT --> MEM["crates/ziagent-memory/src/writer.rs"]
```

## 5. 超 1,500 行巨型生产文件监控榜单（当前 33 个）

| 行数 | 模块 | 路径 | 建议定位命令 |
|---:|---|---|---|
| 3,175 | `ziagent-server` | `crates/ziagent-server/src/daemon.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/daemon.rs` |
| 2,836 | `ziagent-ui-core` | `packages/ziagent_ui_core/lib/src/rich_markdown.dart` | `python -X utf8 scripts/maint-map.py outline packages/ziagent_ui_core/lib/src/rich_markdown.dart` |
| 2,674 | `ziagent-desktop` | `apps/desktop/lib/state/workbench_state.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/state/workbench_state.dart` |
| 2,460 | `ziagent-server` | `crates/ziagent-server/src/gateway/mod.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/gateway/mod.rs` |
| 2,364 | `ziagent-desktop` | `apps/desktop/lib/widgets/split_workspace.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/split_workspace.dart` |
| 2,266 | `ziagent-mobile-net` | `crates/ziagent-mobile-net/src/lib.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-mobile-net/src/lib.rs` |
| 2,235 | `ziagent-server` | `crates/ziagent-server/src/iroh_remote.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/iroh_remote.rs` |
| 2,197 | `ziagent-provider` | `crates/ziagent-provider/src/bridge.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-provider/src/bridge.rs` |
| 2,164 | `ziagent-server` | `crates/ziagent-server/src/gateway/channels.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/gateway/channels.rs` |
| 2,094 | `ziagent-harness` | `crates/ziagent-harness/src/scripts.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-harness/src/scripts.rs` |
| 2,080 | `ziagent-desktop` | `apps/desktop/lib/protocol/ipc_client.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/protocol/ipc_client.dart` |
| 2,049 | `ziagent-desktop` | `apps/desktop/lib/state/workbench_state_commands.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/state/workbench_state_commands.dart` |
| 1,968 | `ziagent-desktop` | `apps/desktop/lib/widgets/composer_bar.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/composer_bar.dart` |
| 1,884 | `ziagent-desktop` | `apps/desktop/lib/state/workbench_state_models.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/state/workbench_state_models.dart` |
| 1,867 | `ziagent-desktop` | `apps/desktop/lib/widgets/preview_terminal_view.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/preview_terminal_view.dart` |
| 1,856 | `ziagent-desktop` | `apps/desktop/lib/widgets/conversation_pane.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/conversation_pane.dart` |
| 1,847 | `ziagent-protocol` | `packages/ziagent_protocol/lib/src/models.dart` | `python -X utf8 scripts/maint-map.py outline packages/ziagent_protocol/lib/src/models.dart` |
| 1,795 | `ziagent-mobile` | `apps/mobile/lib/state/mobile_state.dart` | `python -X utf8 scripts/maint-map.py outline apps/mobile/lib/state/mobile_state.dart` |
| 1,770 | `ziagent-harness` | `crates/ziagent-harness/src/capabilities.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-harness/src/capabilities.rs` |
| 1,715 | `ziagent-server` | `crates/ziagent-server/src/daemon_ops.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/daemon_ops.rs` |
| 1,699 | `ziagent-harness` | `crates/ziagent-harness/src/quality.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-harness/src/quality.rs` |
| 1,692 | `ziagent-desktop` | `apps/desktop/lib/widgets/sidebar.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/sidebar.dart` |
| 1,662 | `ziagent-desktop` | `apps/desktop/lib/theme/zi_theme.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/theme/zi_theme.dart` |
| 1,660 | `ziagent-desktop` | `apps/desktop/lib/widgets/schedules_view.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/schedules_view.dart` |
| 1,625 | `ziagent-ui-core` | `packages/ziagent_ui_core/lib/src/mermaid_diagram.dart` | `python -X utf8 scripts/maint-map.py outline packages/ziagent_ui_core/lib/src/mermaid_diagram.dart` |
| 1,600 | `ziagent-desktop` | `apps/desktop/lib/state/workbench_ops.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/state/workbench_ops.dart` |
| 1,583 | `ziagent-desktop` | `apps/desktop/lib/state/workbench_recovery.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/state/workbench_recovery.dart` |
| 1,566 | `ziagent-tools` | `crates/ziagent-tools/src/documents.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-tools/src/documents.rs` |
| 1,565 | `ziagent-desktop` | `apps/desktop/lib/widgets/model_providers_view.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/model_providers_view.dart` |
| 1,552 | `ziagent-server` | `crates/ziagent-server/src/http.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-server/src/http.rs` |
| 1,529 | `ziagent-harness` | `crates/ziagent-harness/src/agents/bot_store.rs` | `python -X utf8 scripts/maint-map.py outline crates/ziagent-harness/src/agents/bot_store.rs` |
| 1,524 | `ziagent-desktop` | `apps/desktop/lib/widgets/preview_views.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/widgets/preview_views.dart` |
| 1,501 | `ziagent-desktop` | `apps/desktop/lib/l10n/strings.g.dart` | `python -X utf8 scripts/maint-map.py outline apps/desktop/lib/l10n/strings.g.dart` |
