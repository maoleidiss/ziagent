# ZiAgent AI 工作入口（L0 热态总控）

本文件是项目内所有开发者与 AI 的统一入口。项目根目录为包含本文件与 `.git` 的目录（子目录启动先用 `git rev-parse --show-toplevel` 定位）；所有文档路径均按相对路径解析，不写死盘符或用户名。

## 1. 三级冷热加载（≤ 300 行掌握全局，防上下文溢出）

- **L0 必读（每次开工只读核心入口）**：本文件 + 机器真源总览 [docs/generated/REPO-ATLAS.md](docs/generated/REPO-ATLAS.md)（零手写统计，实时反映各模块行数/依赖/巨文件）+ 当前迭代路线图与问题台账 [docs/design/ZIAGENT-OPTIMIZATION-ROADMAP-2026.md](docs/design/ZIAGENT-OPTIMIZATION-ROADMAP-2026.md)。
- **L1 按需加载（只读本次任务对应胶囊）**：目标模块 `AGENTS.md`（≤ 50 行）+ [低上下文精确维护指南](docs/governance/maintenance-guide.md) 对应章节；涉及具体合同时再读 [工具合同](docs/governance/tools.md)、[提示词合同](docs/governance/prompts.md)、[模型参数合同](docs/governance/model-parameters.md)、[版本号规范](docs/governance/versioning.md)、[Git 规范](docs/governance/git-workflow.md)；测试治理任务再读[测试标准](docs/governance/testing-standard.md)。
- **L2 设计与决策记录**：`docs/adr/*`、`docs/design/*`（现行台账为 [优化路线图与问题台账](docs/design/ZIAGENT-OPTIMIZATION-ROADMAP-2026.md)；[V7 优化计划](docs/design/ZIAGENT-V7-OPTIMIZATION-PLAN.md) 已自标被取代、仅作历史设计稿；新立项 [Harness 解耦计划](docs/design/ZIAGENT-HARNESS-DECOUPLING-PLAN.md)、[Linux 兼容与桌面移植计划](docs/design/ZIAGENT-LINUX-COMPAT-AND-DESKTOP-PORT-PLAN-2026.md) 一并具名）。

## 2. 精准导航、实时契约与低上下文工作法（纯开发辅助，占 0 行生产预算）

1. **禁止盲读 >400 行文件，侦察与修改隔离**：先用离线脚本精准落点，再按起止行号局部切片 `read`（单任务源码读量控制在 ≤ 1,500 行）；跨 ≥ 3 个模块的复杂排查先跑 `brief` / `contract-diff` 或派发 `explore` 子代理隔离侦察、只带回精确行号与结论，避免主上下文被探索噪声撑爆。
2. **核心导航命令（自动按源码指纹 <1s 增量刷新，永远实时）**：
   - `python -X utf8 scripts/maint-map.py brief <domain> "<词>"`：一键生成 ≤100 行任务上下文胶囊（落点 + 多行符号行号 + 红线 + 最小验证）；
   - `python -X utf8 scripts/maint-map.py ui "<中文文案|页面|控件>"`：反查桌面 `strings.g.dart`、手机端 5 页视图与共享 `ziagent_ui_core`；
   - `python -X utf8 scripts/maint-map.py pulse`：30 行实时脉搏（分支/双端版本/脏文件分组/近期提交/6 链协议健康度）；
   - `python -X utf8 scripts/maint-map.py route <关键词|RPC|HTTP|iroh|/命令|视图|FFI>` 与 `scope <feature|desktop|mobile|protocol|remote|tools|harness|runtime|provider|arch>`；
   - `python -X utf8 scripts/maint-map.py outline <file>` / `slice <file> <symbol>`：全栈支持 `.rs`/`.dart`/`.kt`/`.frag`（含多行签名）；`impact <symbol>` 跨层追踪全部引用；
   - `python -X utf8 scripts/maint-map.py contract --sync` / `contract-diff [ref]`：仅在协议接口变动时生成 6 链适配工单；
   - `python -X utf8 scripts/maint-map.py test [fast|core|rust|dart|hygiene]`：按影响范围选层；不要并发重复跑同一个桌面套件。分阶段记录基线、真实退出码和未测项。测试卫生报告只盘点，不自动删测试。
   - 完成源码修改后由代理运行 `python -X utf8 scripts/maint-map.py audit --sync` 自动更新图谱、模块索引和协议说明并严格复核；检查生成差异、同步行为说明再交付。只读验收用 `audit --strict`，不自动改写或暂存。

## 3. 六大维护域防踩坑红线（详规见 [maintenance-guide.md](docs/governance/maintenance-guide.md)）

| 维护域 | 首选命令 | 不可妥协红线 |
|---|---|---|
| **功能修改 / Bug** | `maint-map.py brief feature "<词>"` + `pulse` | 先核查 `pulse` / `git status --short` 保护工作区并行改动；`server` 环境监听测试加 `-- --test-threads=1` |
| **桌面端 (`apps/desktop`)** | `maint-map.py brief desktop "<词>"` / `ui` | 纯 UI 改动不读无关 Rust；禁手改 `*.g.dart`（走 `sync_open_design.py`）；默认 `cpu_low_mem`(SwiftShader)，禁 WebView2/`liveBlur` 默认开启；共享组件走 `ui_core`、禁全状态 `ref.watch`、禁 `state→widgets`；`ZiSelectableArea` 禁包外层列表 |
| **手机端 (`apps/mobile`)** | `maint-map.py brief mobile "<词>"` / `scope mobile` | 区分 UI 5页 / State / iroh FFI / Android Kotlin 子链；单栈 `iroh 1.6` QUIC 零 HTTP 回退；直连优先（局域网/IPv6/打洞+端口映射）、免费 n0 中继已移除（`presets::N0DisableRelay` 仅保留 pkarr/DNS 身份发现；自定义中继可选）；禁手改 `mobile_*.g.dart`/`zi_portrait.frag`；三处对话流共走 `mobile_chat_shared.dart` 且流式尾独立 `Consumer`+`RepaintBoundary`；后台驻留 Kotlin+Rust `.so` 禁无头 FlutterEngine |
| **协议同步 & 后端→端侧适配** | `maint-map.py contract-diff` + `scope protocol` | 后端改动后先对齐共享 `packages/ziagent_protocol`，再对齐桌面 `ipc_client`/手机 `iroh_transport_client` |
| **后端 Runtime / 进程 / 工具** | `maint-map.py scope <runtime\|harness\|tools>` | 子进程/ConPTY 必绑 `ProcessJob` 零残留；保留 Store `pwsh` 2s 探针与 PS 5.1 退出码修复；Tier-0 常驻前缀由 `CachePoint::ToolsThrough` 锁定，改 Schema/提示词必导出契约；禁 `tokio["full"]` |
| **架构层级** | `maint-map.py scope arch` | 严守单向 DAG（禁止环/反向依赖）；保持清晰分层 |

## 4. 全项目硬约束与精简交付闭环

- **规则优先级**：用户明确需求 → 已批准 ADR 与模块合同 → 历史资料。
- **固定底座与契约**：唯一纯异步 Rust Runtime（`ziagent-runtime`）+ 唯一四协议模型适配层（`ziagent-provider`）+ `ziagent-server` 守护进程 + 原生 Flutter Desktop；主界面不依赖网页容器，已有 Windows 网页预览仅按需启动并保留系统浏览器退路；已移除独立 CLI/TUI 前端，不引入 MCP 或新的网页容器依赖；`ZiAgent` 品牌中文首发、代码/协议英文；`effort` 永久由用户四层配置驱动（未配省略，ultra/max 按模型已声明最高档向下收敛，**明文禁止任何动态 `effort` 或 Reasoning Sandwich 自动升降档**）；分层工具前缀（Tier-0 常驻工具 + Native/PTC 同核 + 按需 `tool_search`）；会话正文 JSONL 无数据库（日志为唯一真源、删之即丢），会话目录索引允许使用内嵌 SQLite 目录库（仅存可由日志重建的目录行，见 `crates/ziagent-server/src/session_index_db.rs`），**永久不做 OS 级沙盒、永久不做工具调用审批或调用权限拦截**（严禁新增审批流/权限门禁阻断工具执行）；网络下载遵循标准代理环境变量或 `--proxy`。
- **共享工作区与零中断热更新闭环**：不默认建 Worktree；**日常修改优先走单包静态检查（`cargo check --offline -p <crate>` / `dart analyze <target>`），仅在涉及核心契约或跨层逻辑时跑 `maint-map.py test fast`（<15s）；不再跑冗余集成测试或繁琐审计仪式**；**改 Flutter 桌面端**优先走 `scripts/dev-ziagent.ps1 -Mode hot -Instance dev -Offline` 热重载或 `scripts/install-ziagent.ps1 -Desktop -DesktopOnly -Offline -Relaunch` 仅热更新 UI；**改 Rust 后端**须隔离核验（`cargo check`/`test` + `--instance dev`）并执行 `install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch`，构建完成后**直接替换并重启到最新版**（脚本自更新脱离分支路径处理占用中的旧进程，见第 4 节第 ④ 步）；不得只以 `-Stage` 暂存 pending 作为交付终点。
- **架构与稳定性硬指标**：生产源码预算上限 **`270,000` 行**（`scripts/source-budget.py`），持续清理死代码、重复造轮子与冗余结构；**999 轮超长任务零崩溃 + 7 天持续稳定运行**（冷换出/水合、有界缓存、零句柄与子进程泄漏）为不可妥协红线。
- **全自动提交、自动推送、版本递增与带 Git 号更新日志（零脏工作区）**：每个验证通过的切片一律**自动完成 Git 提交并自动推送**（无需人工手动干预或停下询问，保持工作区干净零污染）：① 先自动提交代码改动获得真实短哈希 `<sha>`；② 紧接着按 [版本号规范](docs/governance/versioning.md) 递增对应端版本号，并在 `CHANGELOG.md`（及桌面更新说明）写清该版本**具体更新内容、对应 Git 号 `<sha>`、修改的问题**后自动提交版本元信息；③ 已配置远端时每次提交后一律自动 `git push` 至对应远端分支；尚未绑定网络远端时自动改走本地裸仓 remote `local`（仅本地备份，不等于 GitHub 同步）做本地自动推送，保持离线可达的自动推送闭环（当前默认即本地自动推送）；④ **每次升版后必须构建并直接替换重启验证**：运行 `scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch` 构建最新版（纯 UI 改动可用 `-DesktopOnly`），构建完成后脚本直接替换运行中版本并重启到最新版（在旧版进程内执行时走自更新脱离分支，旧会话/UI 会被重启接管；发起重启前先把阶段汇报发完或用延迟脚本触发，避免当前回复被吞）；核验 `current` 中 `ziagent_desktop.exe` 的 FileVersion 与 `pubspec.yaml` 版本一致、快捷方式指向 `current`，且重启后的进程确为新版；**严禁只暂存 pending 不替换重启就宣告更新完成**（历史教训：v0.42.37 已提交缓存保留修复但未真正替换安装，用户端仍是 v0.42.36 并继续复现 400）；**源码提交与改版本号不等于用户已更新**；**绝不自动强推（`--force`）、擅自合并或破坏性清理**。
