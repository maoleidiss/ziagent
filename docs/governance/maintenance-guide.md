# ZiAgent 大型工程低上下文精确维护指南（永久规范）

> **适用范围**：本仓库全量 12 个模块（Rust 8 Crates + `packages/ziagent_protocol` + `packages/ziagent_ui_core` + `apps/desktop` + `apps/mobile`）及所有参与开发/维护的工程师与 AI 编码代理。
>
> **状态**：Accepted（精简高效执行规范：已取消 200K 预算与繁琐审计门禁，验证目标 < 1 分钟）
>
> **设计目标**：在 18 万–20 万行生产源码规模下，杜绝全量上下文盲载与 Token 浪费，保证**小问题定位、桌面端 UI、手机端优化、协议同步、后端上行→端侧适配、后端 Runtime/工具与架构治理**六大场景 100% 精确修改与零回归踩坑。

---

## 1. 上下文预算铁律、实时增量导航与侦察隔离

### 1.1 文档三级冷热分层

| 层级 | 文件范围 | 加载策略 | 体积硬门禁 |
|---|---|---|---|
| **L0 热态总控** | 根 `AGENTS.md` + 自动生成 `docs/generated/REPO-ATLAS.md` | **每次开工必读** | 根 `AGENTS.md` ≤ 100 行；`REPO-ATLAS.md` ≤ 80 行 |
| **L1 场景与模块胶囊** | 目标模块 `AGENTS.md` + `docs/generated/PROTOCOL-SURFACE.md`（涉协议时） | **按任务域精准加载** | 模块 `AGENTS.md` ≤ 50 行 |
| **L2 架构决策与设计** | `docs/adr/*`、`docs/design/*` | **按需查阅** | 核对底层合同与原型设计 |

### 1.2 源码局部切片与实时动态导航（禁止盲读 >400 行文件）

严禁在文档中手写易过期文件行数（实时数据见 `docs/generated/ARCHITECTURE-MAP.md` 与 `docs/generated/atlas.html`）。`maint-map.py` 内置源码指纹增量刷新（缓存于 `.cache/ziagent-atlas-fingerprint`），每次查询自动 <1s 对齐当前源码，同时支持启用可选 `.githooks/post-commit`（`git config core.hooksPath .githooks`）。

严格遵守 **「先脉搏/胶囊、再大纲、后切片、侦察隔离」四步法**：

```powershell
# 0) 30 行掌握仓库最新动态：分支/双端版本/脏文件分组/近期提交/6 链协议健康度
python -X utf8 scripts/maint-map.py pulse

# 1) 一键输出 ≤100 行任务上下文胶囊（落点 + 多行符号精确行号 + 红线 + 最小验证）
python -X utf8 scripts/maint-map.py brief mobile "设置页"
python -X utf8 scripts/maint-map.py brief desktop "思考滑块"

# 2) 按中文界面文案/页面区域/控件名反查桌面、手机与共享 UI 核（自动提示双端联动）
python -X utf8 scripts/maint-map.py ui "触感振动反馈"

# 3) 按功能词/RPC/HTTP/iroh/Slash/工具/双端视图/FFI 精确直达
python -X utf8 scripts/maint-map.py route SetOutputStyle

# 4) 按维护域输出实时动态切入点与红线（含独立 mobile / protocol 域）
python -X utf8 scripts/maint-map.py scope mobile
python -X utf8 scripts/maint-map.py scope protocol

# 5) 提取 .rs / .dart / .kt / .frag（含多行签名）起止行号与按符号切片
python -X utf8 scripts/maint-map.py outline apps/mobile/lib/widgets/view_settings.dart
python -X utf8 scripts/maint-map.py slice apps/mobile/lib/widgets/view_home.dart resolveCompanionStatusLabel

# 6) 跨架构层（含 Kotlin/GLSL）追踪字段或符号全部引用
python -X utf8 scripts/maint-map.py impact auto_compact

# 7) 全栈 6 链协议快照与《后端改动→桌面/手机适配工单》（前端适配免读 Rust 实现）
python -X utf8 scripts/maint-map.py contract --sync
python -X utf8 scripts/maint-map.py contract-diff

# 8) 快速验证（仅测受影响模块，<1 分钟完成）
python -X utf8 scripts/maint-map.py test fast
```

**防上下文溢出双守则**：
1. **单任务直接源码精读控制在 ≤ 1,500 行**：先 `brief` / `ui` / `outline` 拿到精确起止行，再 `read(path, offset=行号-10, limit<=200)` 只读目标函数及直接调用方。
2. **大跨度探索走隔离侦察**：同一会话处理跨多模块或全栈需求时，先用 `brief` / `contract-diff` 或派发 `explore` 子代理在隔离窗口消化探索开销、只带回「精确文件:行号 + 关键接口」摘要，主上下文始终只读待修改切片；测试优先走 `maint-map.py test` 或定向单测，避免把数千行测试输出倾倒进主上下文。

---

## 2. 六大核心维护场景 SOP 与精确防踩坑清单

### 场景 A：叙述并定位小问题 / 日常 Bug 修复（`maint-map.py brief feature "<词>"`）

1. **前置检查**：执行 `maint-map.py pulse` 或 `git status --short`，识别工作区已有并行改动（严禁 `git checkout --` / `reset --hard` 覆盖他人或并行会话工作）。
2. **精准定位**：
   - UI/文案线索先跑 `maint-map.py ui "<中文文案或页面名>"`；
   - 逻辑/报错/协议线索先跑 `maint-map.py brief <domain> "<关键词>"` 或 `route <词>` → `outline` → 局部切片 `read`。
3. **跨层核对**：若改动涉及公开结构体/枚举/命令字段，先运行 `maint-map.py impact <symbol>` 或 `contract-diff`，逐层勾销全部消费者。
4. **定向验证**：仅跑受影响的单个 crate / 测试名；含环境变量修改或本地端口监听的测试（`ziagent-server`、`ziagent-harness`）必加 `-- --test-threads=1`。

---

### 场景 B：修改桌面端 UI 与交互（`apps/desktop`）（`maint-map.py scope desktop`）

> **隔离边界**：纯桌面端 UI / 样式 / 交互改动**禁止读取无关 Rust 后端文件**；命中 `packages/ziagent_ui_core` 时同步核对对手机端的影响。

#### 最小必读切片
| 修改意图 | 精确切入文件 |
|---|---|
| 主画布 / 消息流 / 思维链 / 预览 / 侧栏 | `apps/desktop/lib/widgets/{conversation_pane,conversation_cards,trace_timeline,preview_views,sidebar,caption_bar,workbench_shell}.dart` |
| 输入栏 / 悬浮 Dock / 思考滑块 / 星轨 To-Do | `apps/desktop/lib/widgets/{composer_bar,composer_dock,composer_popovers,composer_widgets,effort_slider,todo_orbit_arc}.dart` |
| 设置页 / 模型供应商 / 用量 / 定时 / Bot 与群聊 | `apps/desktop/lib/widgets/{settings_overlay,model_providers_view,usage_settings_view,schedules_view,bots_settings_view,bot_panel,group_chat_view}.dart` |
| 桌面端连接、二维码配对与 Peer Mesh | `apps/desktop/lib/widgets/{connections_settings,connections_qr_modal,connections_peer_mesh,qr_code_view}.dart` |
| 状态流转、上行命令与模型管理 | `apps/desktop/lib/state/{workbench_state,workbench_state_commands,workbench_state_models,workbench_ops,workbench_model_admin}.dart` |
| ZIMP 通道与跨端共享协议/UI 核 | `apps/desktop/lib/protocol/ipc_client.dart`、`packages/ziagent_protocol/lib/src/`、`packages/ziagent_ui_core/lib/src/` |
| 三主题色板 / 动效 / 窗口桥 / 文案生成 | `apps/desktop/lib/theme/zi_theme.dart`、`apps/desktop/lib/platform/window_bridge.dart`、`scripts/sync_open_design.py` |

#### 桌面端四大红线
1. **严禁手改生成文件**：`lib/theme/{design_tokens,icons}.g.dart`、`lib/l10n/strings.g.dart` 由 `scripts/sync_open_design.py` 维护。新增文案须双语写入 `EXTRA_I18N` 并重生成 + `--check`。
2. **严守内存 `< 60 MB` 与静置 `0% CPU`**：Windows 锁定 Skia SwiftShader（禁 WebView2 / `flutter_acrylic` / 默认 `liveBlur=true`）；跳变数字用 `ZiHopNumber`；输入光标由 `_windowFocused` 门控。
3. **选区与滚动禁区**：`ZiSelectableArea` 只包非滚动叶子文本，严禁包在 `SuperListView` / `ListView` / `SingleChildScrollView` 外层。
4. **客户端零业务真相**：不直接读 `~/.ziagent/config.json` 调模型或写会话 JSONL；思考档位直传后端。

#### 最小验证命令
```powershell
python -X utf8 scripts/sync_open_design.py --check
cd apps/desktop
dart analyze lib test
flutter test --no-pub test/desktop_core_test.dart
```

---

### 场景 C：优化手机/平板端体验（`apps/mobile`）（`maint-map.py scope mobile`）

> **防爆窗关键**：`apps/mobile` 分为 **4 条独立子链**，开工前先用 `maint-map.py brief mobile "<关键词>"` 或 `ui "<中文词>" --side mobile` 锁死子链，**绝不把 5 个千行视图和 Rust/Kotlin 一次性全读入上下文**。

| 子链 | 精确切入文件（均支持多行 `outline`/`slice`） |
|---|---|
| **① 5 页视图 / 动效 / 手势** | `apps/mobile/lib/widgets/{nav_dock_and_stage,nav_dock_pill,session_drawer,mobile_glass_motion,model_effort_sheet,qr_pair_sheet}.dart`；第1页 `view_sessions.dart`、第2页 `view_bot.dart`+`bot_editor_sheets.dart`、第3页 `view_home.dart`+`portrait_3d.dart`+`mobile_composer.dart`、第4页 `view_moments.dart`+`moments_post_card.dart`+`moments_overlays.dart`、第5页 `view_settings.dart`+`settings_ecg_card.dart`；共享核 `packages/ziagent_ui_core/lib/src/` |
| **② 状态与离线动态存储** | `apps/mobile/lib/state/{mobile_state,mobile_state_models,mobile_state_actions,personal_store}.dart`、`apps/mobile/lib/main.dart` |
| **③ 单栈 iroh QUIC 与 FFI** | `apps/mobile/lib/net/{iroh_transport_client,zi_net_ffi}.dart`、`crates/ziagent-mobile-net/src/{lib,ffi,jni_android}.rs` |
| **④ Android 17 原生壳** | `apps/mobile/android/app/src/main/kotlin/com/ziagent/mobile/{MainActivity,QrScannerActivity,service/ZiLinkService,net/ZiNetBridge,vault/CredentialVault,receiver/*}.kt`、`apps/mobile/lib/net/android_shell_channel.dart` |

#### 手机端四大红线
1. **严禁手改生成资产**：`lib/theme/mobile_design_tokens.g.dart`、`lib/theme/mobile_icons.g.dart`、`shaders/zi_portrait.frag` 由 `scripts/sync_mobile_design.py` 维护。
2. **单栈 `iroh 1.6` QUIC 零 HTTP 回退**：手机端与 `ziagent-server` 通信独占 `crates/ziagent-mobile-net` ↔ `crates/ziagent-server/src/iroh_remote.rs`（`0x01` RPC + `0x02` PUSH + `zidev_` 令牌）。
3. **后台保活零无头 `FlutterEngine`**：后台通知、切网重连、快捷回复完全驻留 Kotlin `ZiLinkService` + Rust `.so` Slot 0 队列。
4. **共享核联动校验**：改 `packages/ziagent_ui_core` 时须同步验证 `apps/desktop` `dart analyze`；改 FFI/JNI 必跑 `maint-map.py audit --strict` 验证双端导出名 100% 对齐。

#### 最小验证命令
```powershell
python -X utf8 scripts/sync_mobile_design.py --check
cd apps/mobile
dart analyze lib test
flutter test --no-pub
# 仅在修改 crates/ziagent-mobile-net 或 Android Kotlin/原生配置时打包验证 APK：
# powershell -NoProfile -File scripts/build_mobile_android.ps1
# 打包完成后自动经 QQ 通道推送正式 APK 给用户（im_send：list_targets 取 QQ 聊天或直接地址 users:<openid>），无需等用户提醒；细节见 apps/mobile/AGENTS.md「打包与推送」。
```

---

### 场景 D：协议接口更新同步 & 后端上行优化 → 桌面/手机适配（`maint-map.py scope protocol`）

`scripts/protocol_contract.py` 将全栈协议归纳为 **6 条机器可审契约链**，并在 `docs/generated/PROTOCOL-SURFACE.md` 维护 ≤180 行精简表面快照：
1. **① 上行 `Command`**：`crates/ziagent-harness/src/command_service.rs` ↔ Desktop `workbench_state_commands.dart` / Mobile `mobile_state_actions.dart`
2. **② `SessionView` / `SessionDelta`**：`live/mod.rs` + `daemon.rs` (`define_session_delta!`) ↔ `packages/ziagent_protocol/lib/src/models.dart`
3. **③ Desktop ZIMP IPC**：`ipc/protocol.rs` (`IpcRequest`/`RpcBody`/`IpcPush`) ↔ `apps/desktop/lib/protocol/ipc_client.dart`
4. **④ 远程/手机 HTTP & iroh 路由**：`http.rs` + `http_personal.rs` + `iroh_remote.rs` ↔ `apps/mobile/lib/net/iroh_transport_client.dart`
5. **⑤ 双通道事件推送矩阵**：`ipc/mod.rs` vs `iroh_remote.rs`
6. **⑥ Mobile FFI & JNI 桥**：`crates/ziagent-mobile-net/src/{ffi,jni_android}.rs` ↔ `zi_net_ffi.dart` + `ZiNetBridge.kt`

#### 后端优化上行后，桌面端（及手机端）标准适配四步法
1. **后端改完立刻生成《适配工单》**：
   ```powershell
   python -X utf8 scripts/maint-map.py contract-diff
   ```
   工具直接对比基线与当前源码，输出 ≤60 行精确线格式差异（新增/变更的 `Command`、`IpcRequest`、`SessionDelta`、HTTP/iroh 路由及 FFI/JNI 符号）。**端侧适配只需看工单与 `PROTOCOL-SURFACE.md`，无需回读 Rust 业务实现！**
2. **先对齐共享协议包 `packages/ziagent_protocol`**：更新 `models.dart` / `domain_models.dart` / `personal_models.dart` / `transport_client.dart`，让双端共享 DTO 与编译期类型先对齐。
3. **再对齐桌面端（与按需手机端）**：
   - 桌面端：`apps/desktop/lib/protocol/ipc_client.dart` → `lib/state/workbench_state_commands.dart` → 目标 UI 切片，按需在 `desktop_core_test.dart` 补纯 Dart 协议/状态不变量；
   - 手机端：若需同步该能力，对齐 `apps/mobile/lib/net/iroh_transport_client.dart` → `lib/state/mobile_state_actions.dart` → 目标页面切片。
4. **6 链机审闭环**：
   ```powershell
   python -X utf8 scripts/maint-map.py contract --sync
   python -X utf8 scripts/maint-map.py audit --strict
   ```

---

### 场景 E：调整后端 Runtime、Harness、进程与工具链（`scope runtime` / `harness` / `tools`）

#### 最小必读切片
| 职责 | 精确文件 |
|---|---|
| 纯异步执行引擎、流式节拍与 Steer | `crates/ziagent-runtime/src/{engine/{mod,lifecycle,model_dispatch,tools_settle},steer,execution,concurrency,hooks}.rs` |
| 业务编排、LiveSession、四层压缩与策略 | `crates/ziagent-harness/src/{live/,command_service.rs,agents/,compaction/,strategies/,quality.rs,todo.rs}` |
| Shell 探测、Store `pwsh` 探针、PS 5.1 退出码 | `crates/ziagent-tools/src/shell.rs` |
| 进程派生、凭据过滤与 Windows `ProcessJob` | `crates/ziagent-tools/src/{process.rs,process/windows.rs,blocking.rs}` |
| `WarmShell` 复用、ConPTY 与后台 `Job` | `crates/ziagent-tools/src/{terminal/,terminal_output.rs}` |
| 文件读写、BOM/CRLF、模糊补丁与并行搜索 | `crates/ziagent-tools/src/{read.rs,write.rs,edit.rs,fs.rs,workspace.rs,search.rs}` |
| Tier-0 常驻工具与按需能力/PTC/Web | `crates/ziagent-harness/src/{prompts.rs,native_tools.rs,capabilities.rs,builtin_capabilities.rs,scripts.rs,script_guest.js,web_tools/}` |

#### 后端五大铁律
1. **零残留进程铁律**：所有外部进程与 ConPTY 必绑 Windows `ProcessJob`（`KILL_ON_JOB_CLOSE`）；`WarmShell` 保持 `stdin` 先于 `Process` 丢弃，验证残留 `powershell.exe == 0`。
2. **Windows Shell 三大守卫**：保留 Store `pwsh.exe` 2 秒活体探针与 PS 5.1 回退；保留 `UTF8_PS_PREFIX` 与 `WINDOWS_PS51_EXIT_SUFFIX`；`try_direct_command` 禁放行管道/重定向/内建命令。
3. **Tier-0 常驻工具静态缓存前缀版本化演进**：改 `prompts.rs` 或常驻工具 Schema 必跑：
   ```powershell
   cargo test --offline -p ziagent-harness --lib -- prefix_contract_tests
   ```
4. **原生/PTC 同核原则**：`ptc`（`rquickjs`）所有嵌套调用经同一 `Runtime` Registry/ConcurrencyGate/SessionLog/Artifact；永久不做 OS 沙盒与工具调用审批/权限拦截。
5. **BOM / CRLF / UNC 守卫**：保留 UTF-8 BOM、CRLF 行尾保持与 Windows `\\?\` UNC 前缀剥离。

---

### 场景 F：工程架构与精简收尾闭环（`maint-map.py scope arch`）

1. **单向依赖红线**（禁止底层反向依赖高层或环形依赖）：
   ```text
   L0: ziagent-core
   L1: ziagent-memory / ziagent-provider / ziagent-tools / ziagent-mobile-net
   L2: ziagent-runtime
   L3: ziagent-harness / ziagent-protocol
   L4: ziagent-server / ziagent-ui-core
   L5: ziagent-desktop (AF_UNIX ZIMP) / ziagent-mobile (iroh 1.6 E2EE QUIC)
   ```
2. **240,000 行生产预算与持续代码瘦身**：生产源码预算上限为 **240,000 行**（`scripts/source-budget.py`），每次迭代在避免繁琐形式主义的同时须持续清理死代码、重复造轮子与高冗余结构；999 轮超长任务与 7 天持续运行稳定性为不可妥协红线（冷换出/水合、有界缓存、零句柄与子进程泄漏）。
3. **跨端复用**：通用 UI 组件优先抽至 `packages/ziagent_ui_core`，避免在端侧重复实现并优先使用 `.select(...)`。
4. **生产代码交付零中断更新闭环**：仅改纯文档/维护脚本无需重编；仅改桌面 UI 走 `-DesktopOnly -Offline -Relaunch` 热重启前端而不杀宿主机 `ziagent-daemon`；改 Rust 后端在隔离沙盒验证后执行 `-Stage` 暂存最新版至 `~/.ziagent/desktop/pending/`（下次重启自动生效），确保正在运行的 ZiAgent 零中断：
   ```powershell
   powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Stage
   ```
   （若仅前端 UI 热更新则加 `-DesktopOnly -Relaunch`；仅显式全量重部署时用 `-Relaunch`。）

---

## 3. 快速上手检查表（< 1 分钟精简闭环）

1. **进场**：跑 `git status --short` 摸清工作区并行脏文件，按需 `brief` / `outline` 切片读取目标代码。
2. **修改与验证**：局部精准编辑 → 跑受影响定向测试（`python -X utf8 scripts/maint-map.py test fast`，耗时控制在 1 分钟内）；仅改了桌面设计资产/文案或常驻工具/提示词时才按需运行对应同步脚本。
3. **全自动规范收尾（零脏工作区）**：验证通过后按两步法自动落盘并推送，无需手动介入——① 精确 `git add --` 自动提交功能/修复改动并记录真实短哈希 `<sha>`；② 同步递增对应端版本号并在 `CHANGELOG.md`（及桌面更新说明）写清更新内容、对应 Git 短哈希 `<sha>` 与修改的问题，自动提交版本元信息并按需部署热更新（`-DesktopOnly` 或 `-Stage`）；③ 若仓库已配置远端则自动 `git push`；严禁自动强推（`--force`）或破坏性清理。
