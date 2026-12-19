# apps/mobile 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)。

## 职责与依赖边界

`apps/mobile`（`ziagent_mobile`）是面向 Android 17（API 37）首发、兼容平板/折叠屏/自由小窗与未来 iOS 的原生客户端。
- 复用 `packages/ziagent_protocol` 与 `packages/ziagent_ui_core`，严禁另起第二套协议模型或第二套后端。
- 网络传输独占单栈 `iroh 1.6`（经 `crates/ziagent-mobile-net` 编译的 `libziagent_net.so`），零 HTTP 回退。
- 后台保活与原生通知完全驻留 Kotlin `ZiLinkService` + Rust `.so` 进程内单例，禁止后台创建无头 `FlutterEngine`。

## 四条子链速查（先 `maint-map.py brief mobile <词>` / `ui <词>` / `outline` 精准切片）

| 子域 | 核心文件 |
|---|---|
| **5 页视图与舞台** | `lib/widgets/{nav_dock_and_stage,nav_dock_pill,session_drawer}.dart`（舞台/导航/3D 抽屉）；`view_sessions.dart`（第1页会话）、`view_bot.dart`+`bot_editor_sheets.dart`（第2页 Bot/群聊）、`view_home.dart`+`portrait_3d.dart`+`mobile_composer.dart`（第3页个人智能）、`view_moments.dart`+`moments_post_card.dart`+`moments_overlays.dart`（第4页动态笔记）、`view_settings.dart`+`settings_ecg_card.dart`（第5页设置） |
| **交互/配对/主题** | `lib/widgets/{mobile_glass_motion,model_effort_sheet,qr_pair_sheet,mobile_icon}.dart`、`lib/theme/mobile_theme.dart`、`shaders/zi_portrait.frag` |
| **状态与本地存储** | `lib/state/{mobile_state,mobile_state_models,mobile_state_actions,personal_store}.dart`、`lib/main.dart` |
| **单栈 iroh 与原生壳** | `lib/net/{iroh_transport_client,zi_net_ffi,android_shell_channel}.dart`、`android/app/src/main/kotlin/com/ziagent/mobile/{MainActivity,QrScannerActivity,service/ZiLinkService,net/ZiNetBridge,vault/CredentialVault,receiver/*}.kt` |

## 修改红线与最小验证

- 严禁手改 `lib/theme/mobile_design_tokens.g.dart`、`lib/theme/mobile_icons.g.dart` 与 `shaders/zi_portrait.frag`（走 `scripts/sync_mobile_design.py`）。
- 改动 `packages/ziagent_ui_core` 共享组件时须同步核对桌面端编译与样式；改动 FFI/JNI 时再校验 `maint-map.py audit --strict`。
- **单线对话与流式隔离铁律**：第 1 页会话、第 2 页 Bot 单聊与第 3 页伴侣对话统一复用 `lib/widgets/mobile_chat_shared.dart`（`ZiMobileSessionThread` + `ziBuildMobileComposerOverlays`）；严禁全状态 `ref.watch(mobileProvider)`，高频流式尾与 3D 渲染必须隔离在独立 `Consumer` + `RepaintBoundary` 内，严禁 `state/*.dart` 反向导入 `widgets/`。
- 版本号遵循 `1.0.0` 起步三段式规则，按 [versioning.md](../../docs/governance/versioning.md) 同步 `pubspec.yaml` 与 `view_settings.dart` 关于页展示。
- 最小验证：`apps/mobile` 内 `dart analyze lib`（按需补跑 `flutter test --no-pub test/mobile_core_test.dart` 与 `sync_mobile_design.py --check`；涉及 `.rs`/`.kt` 时再执行 `scripts/build_mobile_android.ps1`）。

## 打包与推送（铁律）

- 正式包一律走官方脚本 `scripts/build_mobile_android.ps1`（release、仅 arm64、混淆 + 资源裁剪，产物约 28 MB）；严禁用 `flutter build apk --debug` 代替正式包（调试包体积与运行性能都不对）。
- **打包完成后自动推送 QQ**：构建成功并核对体积与版本（`aapt dump badging` 应为当前 `pubspec` 版本）后，执行端（AI）必须立即经 `im_send` 把正式 APK 作为附件发到用户的 QQ（目标取 `list_targets` 中的 QQ 聊天，或直接地址 `users:<openid>`；QQ 渠道内仅有一个已有聊天时可省略 target），无需等用户提醒；同时在桌面保留一份并清理旧版本包。推送失败时明确报告原因与待办，不得静默跳过。
- 推送依赖守护进程的远程通道直接发送能力（Desktop v0.42.32+）；若 `list_targets` 为空且直接发送不可用，先提示用户重启 ZiAgent 桌面端使暂存更新生效，再重试推送。
