# ZiAgent 全面优化路线图与问题台账（2026 · 基于会话 `51993458` 深度实测）

> **持久化真源说明**：本文档沉淀会话 `51993458-d543-4913-b082-e2515165f0e3`（《第一人称能力与自进化实测 v6》）全量复盘结论、已验证的 `path:line` 源码根因、**999 轮超长任务 / 7 天持续稳定运行**专项架构指标、**270,000 行生产预算与代码质量瘦身**要求，以及分阶段可执行 Checklist。每次上下文压缩或新会话接手时，先读本文件即可无损续接。

---

## 一、全局硬指标与工作区治理规则（已落实）

1. **全自动 Git 提交与自动推送**：每个经验证通过的切片一律自动完成 Git 提交并在已配置远端时自动 `git push`，保持工作区干净零污染；严禁自动强推（`--force`）、擅自合并或破坏性清理。
2. **自动提交后联动版本号与结构化 CHANGELOG**：
   - 第一步：自动提交功能/修复改动，获得真实短哈希 `<sha>`；
   - 第二步：按 `docs/governance/versioning.md` 递增桌面端（`A.BC.D+build`）与/或手机端（`X.Y.Z+build`）版本号，并在 `CHANGELOG.md`（及桌面更新日志）写入该版本的**具体更新内容、对应 Git 短哈希 `<sha>`、修改的问题清单**，随后自动提交版本元信息（`chore(release): ...`），确保工作区始终 100% 干净且每版 Git 号真实可查。
3. **生产源码预算调整为 `270,000` 行 + 持续质量瘦身**：
   - `scripts/source-budget.py` 上限设为 `270_000`；
   - 虽然上限放宽，但因近期大改较多，必须同步专项排查与清理**死代码、重复造轮子、冗余 DTO/投影、低价值样板**，追求“更强能力 + 更紧致优雅的源码行数”。
4. **999 轮 / 7 天超长稳定性标准（北极星可靠性红线）**：
   - **999 轮超长会话零崩溃**：冷换出（`cold_offload`）× 动态提醒（`<system-reminder>`）× 四层压缩 × 断线/重启续跑 100% 状态一致；内存占用随轮次收敛在有界平台而非线性增长。
   - **7×24 小时守护进程稳定运行**：`Seen` 视图/文本缓存、Fetch 缓存、`TerminalHub` 完成作业、`PreviewHost` 缓冲、事件/日志队列、连接池、子进程与 ConPTY 全部有界清理与 `ProcessJob` 兜底，零句柄泄漏、零孤儿进程、零无界 `HashMap`/`Vec` 增长。

---

## 二、会话 `51993458` 暴露的 12 项核心问题台账（全部带 `path:line` 证据）

| ID | 优先级 | 问题分类 | 现象摘要 | 已核验源码根因 | 状态 |
|---|---|---|---|---|---|
| **F1** | **P0** | 运行时稳定性 | `session.jsonl` L518/L525/L562/L599 连环崩溃 4 次：`会话包含尚未支持的内容` | `cold_offload.rs:430-449` 将大 `Opaque` 置 `Null`；`model_dispatch.rs` 重建 `request_view()` 漏调 `hydrate_request_view()` | `[x]` 已封装 `hydrated_request_view`/`hydrated_prefix_view` + `bridge.rs` 诊断 + 回归单测 |
| **F2** | **P0** | 运行时稳定性 | `L478 -> L500` 首次读取 3 个源码文件竟误返 `[FILE_UNCHANGED_STUB]` | **投机预派发副作用泄漏**：`pre_dispatch` 抢跑 `read` 提前写入 `seen.views`，撤销重跑命中脏缓存 | `[x]` 已改为 `ReadViewDelivered` 事实由 `on_review_outcome` 提交后写 `seen.views` + 单测 |
| **F3** | **P0** | 状态一致性 | 断线重启后系统注入 `<system-reminder name="ziagent.bot_memories">Cleared.</system-reminder>` | `live/config.rs` 重开会话已有 `BotIdentity` 跳过刷新 `bot_memories`/`bot_skills`/`bot_persona` | `[x]` 已补 `refresh_active_bot_sections`（重开与 `retry_interrupted` 均同步）+ 回归单测 |
| **F4** | **P0** | 并发调度 | 同批 `edit(sample.ts)` + `tool_search(call, verify, sample.ts)` 竞态，`verify` 放行旧哈希造假 `pass` | `concurrency.rs` 未穿透 `tool_search(action="call")` 内层 footprint；`evidence.rs` `verify` 与 `memory` footprint 偏宽/偏窄 | `[x]` 已实现 `effective_tool_footprint` 穿透与 `verify`/`memory` 精确 footprint + 单测 |
| **F5** | **P1** | 契约单真源 | `tool_search(load)` 的 `return_shape`/`ptc_signature` 在 `verify`/`arxiv_search`/`web_fetch`/`memory`/`artifact`/`bot_group` 多处失真 | `capabilities.rs:1319-1430` 手写 `builtin_return_shape` 漂移；`memory` 误标 `read_only`；`artifact` 描述 `128000` vs Schema `32000`；`render_ts_signature` 未展开 `oneOf`；`evidence.rs` 泄漏 Windows `\\?\` 前缀 | `[x]` 已全量修正并扩展 `oneOf`/`anyOf`/`const` 渲染、剥离 `\\?\`、补单测锁死 |
| **F6** | **P1** | PTC 2.5 | `Object.keys(skills)` 为 `[]`、`tools.readArtifact` 返回对象未明示、报错缺源码上下文、`ptc(cancel)` 滞后 | `script_guest.js:384-399` Proxy 缺 `ownKeys`/`getOwnPropertyDescriptor`/`has`；无 `readArtifactText` 语法糖；QuickJS 异常未带行片段；`scripts.rs` `cancel` 未短等确认 | `[x]` 已补齐 `skills` Proxy、`readArtifactText`、异常源码片段、`cancel` 150ms 确认与单测 |
| **F7** | **P1** | 工具手感与门禁 | `Pre-edit check` 在 edit 失败或 write 完成后迟到弹出；`write` 缺哈希/字节；`read` 404 无候选；`search` Windows 提示 Linux `grep -a` | `quality.rs:523-599` 用“历史中已有 edit/write 调用”做触发条件；`write.rs`/`read.rs`/`search.rs` 反馈信息不足或跨平台失准 | `[x]` 已修复 `Pre-edit check` 触发时机、`write` 哈希/字节、`read` 近邻候选与 `search` 平台提示/上限区分 |
| **F8** | **P2** | 桌面双向工作台 | `desktop_preview` 盲回 `opened: true` 还回显大段 HTML、不检路径、无端侧渲染回执与编辑反馈、`DESKTOP_SIDEBAR_NOTICE` 单薄且重复 | `desktop_preview.rs:220-248`、`entrypoint.rs:196-206,291-294`、`apps/desktop/lib/state/workbench_ops.dart:573-660`、`packages/ziagent_protocol` | `[x]` 已实现路径预校验、去原文回显、`action="state"`、`preview_ack`/`preview_interaction` 双向链路与 `DESKTOP_SIDEBAR_NOTICE` 升级去重 |
| **F9** | **P1** | 多 Agent 与 Bot 身份 | 子代理 `status` `elapsed_secs` 恒为 0 且无活跃输出尾；`wait` 报告重复 3 遍；常规会话 `self_bot: null` 且 `default` 统计全 0 | `agents/mod.rs:623-649`、`agents/wait_handoff.rs:115-125`、`daemon.rs:1041,1369`、`scheduler/runner.rs:273`、`agents/bot_store.rs` | `[x]` 已修复 `elapsed_secs` fallback、`active_tool_tail`、`wait` 去重、`self_bot: global:default` 与 `bot_list` 活跃状态/统计 |
| **F10** | **P2** | RSI 自进化闭环 | 模型 `evolve` 缺 `list_drafts`/`promote_draft`/`reject_draft`/`bench`；`update_self` 改 `soul_md` 当轮无感知；`memory(bot)` 丢 `key`/`version`、无 `revoke`、纯中文跨语 BM25 零命中；AutoDream 产物未闭环 | `bot_evolve.rs:35-44, 254-269`、`command_service.rs:644-682`、`project_memory.rs:316-368, 515-545`、`autodream.rs` | `[x]` 已补齐 `evolve` 5 个草案/评测动作 + `update_self` 当轮确认、`memory` Bot 键版本/撤销/跨语同义词 BM25、AutoDream 摩擦聚类自动提案与单测 |
| **F11** | **P1** | 运行时自省与 Goal | `/status` 与 `/bots` 仅人类斜杠可用，模型看不到上下文水位/压缩距离/当前 effort/Goal 进度 | `bot_evolve.rs` (`status` 注入 `runtime_context`)、`strategies/goal.rs` | `[x]` 已注入 `runtime_context` 仪表盘（含 Goal 验收标准与连续失败计数）及 Goal 连续同错策略切换守卫 |
| **F12** | **P2** | 全域联网强韧性 | `web_fetch` 不跟 `<meta refresh>`、`extract_html_images` 误抽 `og:image:width/height`、X/小红书软风控伪装 200、拒收 PDF、网络错黑盒、`max_chars` 劈词且 Schema 漂移 | `crates/ziagent-harness-ext/src/web_tools/mod.rs:577-820` | `[x]` 已实现同域 meta-refresh、远程 PDF 直读抽取、精确 og:image 解析、软风控诊断、段落分页、错误分类与 4 项单测 |

---

## 三、999 轮任务 / 7 天持续稳定运行专项审计点（S-999）

| 审计项 | 风险机制 | 目标加固措施 | 状态 |
|---|---|---|---|
| **S1** | `cold_offload` 漏水合导致长会话崩溃 | 封装唯一水合入口 `hydrated_request_view` / `hydrated_prefix_view`，禁止裸调 `.request_view()`；`bridge.rs` 细化错误；回归测试覆盖 | `[x]` |
| **S2** | `Seen` / `fetch_cache` / `PreviewHost` / `AgentHandoffs` / `ScriptLedger` 999 轮无界膨胀 | 审计全部容器上限：`Seen::hashes`（2048）、`ColdOffloadIndex`（`prune_stale_for_agent` + `retire_agent` 调 `prune_agent`）、`Runtime::notices`（256/64）、`PreviewHost`（24）、`ScriptLedger`（16）、`AgentTask.handoffs`（16）均有界淘汰与空闲回收 | `[x]` |
| **S3** | 7 天运行守护进程资源与会话泄漏 | 核查 `daemon_ops` 空闲会话冷换出与定时清理、`TerminalHub` WarmShell 上限(3)+TTL、`ProcessJob` 兜底、连接池有界保活 | `[x]` |
| **S4** | 跨百轮重复压缩/错误恢复死循环 | 核查 `compaction` 溢出自愈与 `quality.rs` 卡死检测、连续同错策略切换提示、`RestartCount` 复位边界（将在 Batch 4 Goal 协同再加连续同错守卫） | `[x]` |

---

## 四、代码质量与死代码/重复轮子瘦身清单（Q-CLEAN · 已完成）

1. **Rust 侧**：`[x]` 零告警编译扫描（`cargo check --workspace --all-targets` 0 warnings），统一全仓 12 处散落手写 `\\?\` / `strip_win_verbatim` 路径剥离逻辑至 `ziagent_core::paths::{clean_path_str, strip_win_verbatim_path}` 单真源，清理 `daemon_catalog::sanitize_instance_name` 死代码包装，统一 `hydrated_request_view` 水合封装。
2. **Flutter / 协议侧**：`[x]` 核查 `apps/desktop/lib`、`packages/ziagent_protocol/lib`、`packages/ziagent_ui_core/lib` 零孤儿文件、`dart analyze` 0 issues、6 条跨端协议链审计 OK。
3. **脚本与生成物**：`[x]` `scripts/sync_open_design.py` 已支持无外部设计目录的 `--strings-only` 字符串同步；每批次均执行 `maint-map.py graph --format sync`。

---

## 五、按性价比排序的执行批次与实际落地记录

- **Batch 0（治理基线与已有改动规范收口 · Desktop `v0.35.0+44` · `[x]`）**：基线提交 `d8aa987` / `37a4b56` / `2f635a2` / `9fd358a`，更新源码预算为 `240,000` 行，写入本路线图文档。
- **Batch 1（P0 止血固基 + 999 轮/7 天稳定性加固 · Desktop `v0.35.1+45` · `[x]`）**：落地 **F1 / F2 / F3 / F4 + S1–S4**（代码提交 `944310f`，发版提交 `f62958e`）。
- **Batch 2（P1 契约单真源 + PTC 2.5 + 工具手感 + Agent/Bot 统一 + 自省 · Desktop `v0.36.0+46` · `[x]`）**：落地 **F5 / F6 / F7 / F9 / F11**（代码提交 `7db11cc`，发版提交 `120ee78`）。
- **Batch 3（P2 强韧全域联网 + 桌面端双向神经工作台 · Desktop `v0.37.0+47` · `[x]`）**：落地 **F12** 与 **F8** 并同步 6 链协议（代码提交 `6330088`，发版提交 `981922a`）。
- **Batch 4（P3 真·RSI 单轨自进化飞轮 + Goal 策略切换守卫 · Desktop `v0.38.0+48` · `[x]`）**：落地 **F10** 与 **F11 Goal 协同**（代码提交 `f7ecd9c`，发版提交 `aaf4de1`）。
- **Batch 5（Q-CLEAN 死代码/重复轮子瘦身 + 全量校验 + Stage 暂存部署 · Desktop `v0.38.1+49` · `[x]`）**：统一 `\\?\` 路径清理单真源与死代码瘦身、全量校验通过并执行 `-Stage` 暂存最新构建。


## 六、会话 726d7ea1 接续实测（2026-12-20）

- **回溯结论**：主会话 528 个 operation 结算，四个专项子代理均因用量限制失败，只有运行时 `Cargo.toml` 与 `repo_atlas.py` 两处实际写入；工作区另有 58 个并行未提交文件，未回滚或覆盖。
- **本轮已验证改进**：提示词 `ziagent.base.v32`；批次委托保留成功分片并报告失败分片；PTC `mapSettled` 保留逐项失败；质量门禁拒绝陈旧/后台/自报验证；provider SSE 分帧与缓存键兼容；iroh 写入超时与大小封口；移动主机代际/订阅恢复；桌面图片头探测与缓存尺寸上限；AF_UNIX 帧合并、慢写超时和截断帧回归；图谱 `graph --format check`。
- **证据**：修改前 fast 为 provider 16、runtime 21、harness 89、server 72 通过；核心新增回归在旧实现分别暴露分片失败、PTC/缓存/依赖错误，最终核心库测试记录 `harness 95`、`provider 22`、`runtime 22`、`server 75`、`tools 4`、`mobile-net 4`、`iroh-wire 10` 通过；公开基点隔离副本生产源码 269,137 行。
- **上次中断时**：尚未完成 Flutter Windows/Android 发布构建、安装替换重启、公开 GitHub 推送和最终版本日志；外部模型吞吐/缓存命中率、真实 Android 网络切换、GPU 真实硬件长压测仍未实测。

### 续跑验收（2026-12-20）

- 复用原补丁。主仓独立构建目录的库测试由 256 项增至 261 项；公开基点 `f410c22` 隔离集成后 257 项通过。两者不共享 Cargo 目标目录，不把其他并行任务带入公开历史。
- 双端会话上限为八槽，握手本身占一槽。九次订阅回归覆盖旧槽淘汰与订阅先于实时退订；满队列触发重连重放。慢写和截断在传输层处理，不改线协议。
- 桌面测试 86 通过、2 跳过；移动 4 通过。预览测试覆盖图片探测与缩放，不代表实机 GPU 压力验证。真实模型性能、跨网可达性和长稳指标需另测。
- 维护入口：`pulse` 查看当前结构，`graph --format check` 检查文档漂移，`graph --format sync` 重建后复查。以生成总览和源码预算脚本为准，历史批次数字仅作记录。

### 本轮增量与分阶段证据（2026-12-20）

- 基线：工作区十个 Rust 库 261 项通过；桌面 90 通过、2 跳过、4 条静态提示；手机 4 通过。对照使用相同离线库测试（串行）和双端完整 Flutter 测试。一次重复并跑桌面测试遇到临时目录占用；单独复跑 core 和桌面完整套件通过，不以外层进程成功代替子项结算。
- Harness：同一工作目录导出 `agent_contract`，根正文 2,754 → 1,850 字符，执行者正文 962 字符，常驻仍为 9 项；`check-prefix-contract.ps1` 10 项通过。共享待办防覆盖、分片原始序号、同轮多个加载依赖、旧前缀迟到回执、重复调用与 504 回环响应均有回归。测的是字符，不等同于 token、命中率或真实任务完成率。
- 通信：服务端 78 项通过，覆盖等待确认时断开、被新订阅取代和满队列恢复取最新状态。桌面 IPC 专项 5 项，覆盖部分写入、超时撤回未写帧与队列上限。手机原生 10 项、Flutter 5 项，覆盖推送流复用、退后台等待及回前台补快照；不把回环当作跨网真机。
- 桌面：首次教学 3 项、预览 5 项通过。首次只在空配置主窗口自动显示，跳过后仍能在设置接入。窗口主界面保持软件合成，网页初始化与导航均有超时，显式 GPU 选择仅限独立预览。终端模型归入状态层。安装器测试见 `scripts/setup/test-setup.ps1`，使用临时载荷，不触碰真实工作区。
- 发布前实包复查：仅用隔离用户目录、独立实例和新安装目录，不预建当天工作区。实测旧启动参数让后端把尚不存在的每日目录当成显式路径，导致首启失败；改为由后端读取本机偏好或创建每日目录。验收需检查窗口响应、后端连接和引导状态落盘，再升级、卸载核对用户文件。桌面原生插件和手机连接库均须在编译时重映射构建机路径，不能放宽清洁检查。
- 合并复验：Rust 274 项通过，桌面 103 通过、原有 2 跳过，手机 5 通过，双端静态检查无问题。源码变化时 `audit --strict` 实测拦截三份过期图谱，`audit --sync` 修复并复核。后续大迭代重复这套基线和分层检查。真机切网、GPU 压测、外部模型吞吐及七天长稳另行实测。
