# apps/desktop 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)（场景 B）。

## 职责与依赖边界

`apps/desktop`（`ziagent_desktop`）是非 WebView 原生桌面工作台（Flutter Desktop AOT + 纯 Skia 软件合成器，Windows 主力、macOS 次之）。
- 仅通过 `lib/protocol/ipc_client.dart` 经纯 `AF_UNIX` / UDS（`RawSocket`，无 TCP 回退）+ `8B ZIMP + MessagePack` 与本机 `ziagent-daemon` 通信。
- 明确不负责：模型配置解析/LLM 请求、工具执行、权限审批、会话 JSONL 落盘或上下文压缩。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位，严禁全文读取）

| 文件 | 职责 |
|---|---|
| `lib/state/workbench_state.dart` | 全局工作台状态（配套 `workbench_state_{models,commands}.dart`、`workbench_{ops,split_panes,model_admin}.dart`） |
| `lib/protocol/ipc_client.dart` | `ZIMP` 二进制通道客户端（共享 DTO 见 `packages/ziagent_protocol/lib/src/`） |
| `lib/widgets/{workbench_shell,caption_bar,sidebar,conversation_pane,trace_timeline}.dart` | 窗体骨架、标签栏、侧栏（仅 `会话 \| Bot`）、主对话流与思维链 |
| `lib/widgets/{composer_bar,composer_dock,effort_slider,todo_orbit_arc,preview_views}.dart` | 输入区、悬浮 Dock、6 档全解禁思考滑块、星轨 To-Do 与六类型预览 |
| `lib/widgets/{settings_overlay,usage_settings_view,schedules_view,bots_settings_view,connections_settings,qr_code_view}.dart` | 设置总控、用量统计、定时甘特图、Bot 管理、连接配置与纯 Skia 二维码 |
| `lib/theme/zi_theme.dart`、`lib/platform/window_bridge.dart`、`windows/runner/flutter_window.cpp` | 五主题色板、Win32 无边框与焦点/内存回收桥 |

## 修改红线与最小验证

- **严禁手改生成文件**：`lib/theme/{design_tokens,icons}.g.dart`、`lib/l10n/strings.g.dart` 必须通过 `scripts/sync_open_design.py`（双语 `EXTRA_I18N`）同步生成。
- **版本号递增铁律**：桌面端遵循 `0.10.0` 起步（两小数点四位数）规则，每次改动按 [versioning.md](../../docs/governance/versioning.md) 同步 `pubspec.yaml`、`Runner.rc` 与 `sync_open_design.py`。
- **守住低内存与静置 `0% CPU`**：Windows 强制锁定 Skia + SwiftShader（已彻底移除 GPU 模式与重负载 `liveBlur` / `BackdropFilter`；左侧栏与顶栏通过 WIC 缩略模糊桌面壁纸映射到 `ZiAuroraBackdrop` 实现零开销轻透玻璃感；禁 WebView2 / `flutter_acrylic`）；动态数字用 `ZiHopNumber`；光标与旋转动画走窗口焦点/可见门控；`ZiSelectableArea` 严禁包在列表外层。
- **防重造与细粒度状态铁律**：严禁全状态 `ref.watch(workbenchProvider)`（必用 `.select(...)`）与 `state/*.dart` 反向导入 `widgets/`；与 `ziagent_ui_core` 同名的适配桥严格 ≤140 行，新增跨端能力优先扩展 `packages/ziagent_ui_core`。
- **纯 UI 定位免读后端**：改桌面 UI 先跑 `maint-map.py ui "<中文文案>"` 或 `brief desktop "<词>"`；改 `packages/ziagent_ui_core` 共享组件时同步核对 `apps/mobile`；后端上行变动先看 `maint-map.py contract-diff`。
- 最小验证：`apps/desktop` 内 `dart analyze lib`（按需补跑 `flutter test --no-pub test/desktop_core_test.dart` 与 `sync_open_design.py --check`）。
