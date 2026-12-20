# ZiAgent 工具合同

## 当前工具面（2026-12-20 · `ziagent.base.v33`）

- 批次 `spawned` 每项含 `shard`、`agent_id`、`handle`、`model` 和 `status`，不回显任务或聊天内容。只等待已启动 ID；`wait` 已结算不等于成功，检查 `task.status`、摘要与实际产物。需要完整详情再对单个 ID 调用 `status`。
- `todo` 是共享计划，不是执行者的私有清单。根负责整体替换、重命名和移除；执行者先读取再更新所分配步骤。工具加载对后续间接调用生效，无关文件读取可并行。

- 历史（2026-12-16）：`ziagent.base.v29` 为动态代理单一真源统一（全局基线、集群与最高档 overlay、Plan 阶段提示、`agent` 描述共用同一委派准则常量，执行者自主选择含常驻 Bot 创建/复用、Bot 团队与晋升）并移除双端输入栏常驻代理开关与代理胶囊（后端机制保留）；`ziagent.base.v28`：工具面已随 `ziagent.base.v28` 更新（动态代理统一：全局委派判断基线、`agent` 合同新增 `write_scope` 互斥检查与描述同步、运行时深度≤3 与按角色默认预算、Plan 默认开启集群代理；详见 [提示词合同](prompts.md) 的 `ziagent.base.v28` 条目）；`ziagent.base.v27` 为「1–12 个调用绝不用 ptc」写成硬规则、质量层删掉两条把模型推回 ptc 的旧提示、截断展示下按尾部计数表还原真实子调用数；详见 [提示词合同](prompts.md) 的 `ziagent.base.v27` 条目）；`ziagent.base.v26` 为 PTC 路由改回「计数 + 形状」双门槛、`ptc` 描述与 `read`/`capabilities` 示例改写、`ptc` 溢写阈值与输出预算对齐、显示名归一 `readRaw/readJson→read` / `bashSafe→bash`，详见 [提示词合同](prompts.md) 的 `ziagent.base.v26` 条目）；`ziagent.base.v24` 为 PTC 形状路由（PTC 形状路由等，详见 [提示词合同](prompts.md) 的 `ziagent.base.v24` 条目）；v23 为 ptc-first 阶梯提示（`0eae3e7`），v22 为探针工具与命令服务拆分、错误提示与记忆卫生（`55a3318`、`9979d27`）。下方历史段落仍只作演进记录。
- **Tier-0 常驻工具（9 个，具名名单）**：`read` / `search` / `write` / `edit` / `bash` / `tool_search` / `agent` / `todo` / `ptc`。名单与顺序的唯一真源是 `crates/ziagent-harness/src/prefix_contract_tests.rs` 的冻结测试，前缀经 `CachePoint::ToolsThrough` 按计数锁定；版本号（`prompts.rs` 的 `BASE_PROMPT_VERSION`）是唯一缓存边界，改描述/参数须升版并跑 `agent_contract` 导出核验。禁止再出现“9 不可破/不可增删”一类口号：增删常驻工具须改名单、升版、双跑对比 `cached_tokens`/TTFT。
- **按需延迟能力**：`artifact`/`verify`/`memory`/`evolve`/`probe`/`web_search`/`web_fetch`/`arxiv_search`/`code_nav`/`vcs`/`schedules`/`self_wake`/`generate_image`/`bot_group`/`peer_node`/`desktop_preview`/`desktop_screenshot`/`research_update` 等由 `tool_search` 发现并经 `call` 或 `ptc` 调用，不在会话中途扩写冻结的 HTTP 工具前缀。
- **前缀变更预算与双跑验收（2026-12-11）**：版本号是唯一缓存边界；每版至多一次整表前缀失效（工具增删/顺序改动），描述级微调随版递增即可。验收方法：同会话同任务各跑一次新旧前缀，对比 `cached_input_tokens` 与 TTFT 并把数字记入变更说明；`scripts/check-prefix-contract.ps1`（agent_contract 导出 + prefix_contract_tests）为本地硬门禁，改 `prompts.rs` 或常驻定义后必跑。
- **命令面分层**：用户斜杠命令以 `command_service.rs` 的 `slash_help_payload` 为准（combinable + controls 两组，约 21 个语义入口）；`Command` 枚举的协议变体（Submit/Cancel/PreviewAck/Events 等）是桌面/手机客户端与守护进程的管线零件，模型侧不可主动调用、只消费系统提醒回执，不要把协议变体数当用户命令数。
- 下方“八入口/七常驻”等段落均为带日期的历史演进记录，不再代表当前口径。

## 永久不做 OS 沙盒与工具调用审批/权限拦截（2026-12-04 · `DEC-no-db-no-sandbox`）

- **永久不做 OS 级沙盒**：不新增 `ziagent-sandbox` crate，不引入 macOS Seatbelt（`sandbox-exec`）、Linux `bwrap`/Landlock、Windows Restricted Token/ACL 或容器/microVM 等操作系统沙盒封装。
- **永久不做工具调用审批与调用权限拦截**：坚决不新增阻断式工具权限门禁、工具调用审批账本（`ApprovalLedger`）、`/policy` / `/approve` / `/deny` 或桌面/移动端工具审批弹窗。工具执行遵循全自动信任原则，仅保留只读观测遥测（`ToolEventBus`）、凭据环境变量脱敏、路径规范化并发锁与无阻塞的写前文件检查点（支撑 `/rewind <id> --files` 同步回滚，且重启不丢）。

## 结构化计划模式（2026-12-16 · PlanArtifact / plan_commit）

- **软语义不变**：Plan 是建议只读的研讨状态，不新增任何工具拒绝、审批或沙盒（沿用上方 DEC）；唯一保留的写门仍是 `todo require_before_execute`。计划期误写只经既有检查点回滚与偏差通知处理。
- **状态与制品**：`PlanSession{phase: discover|clarify|draft|review|done, entered_turn, sticky_reminded_turn}` 与类型化 `PlanArtifact`（goal/scope/evidence{path,symbol,line,hash}/boundaries{editable,inspect_only,protected,required}/assumptions(ASM-n)/decisions(DEC-n)/steps{depends_on,acceptance_criteria,verification}/risks）持久化为会话组件；Markdown 只是渲染投影，执行待办从制品派生（`TodoList.origin_plan_revision` 记录来源修订）。
- **`plan_commit`（deferred 策略工具）**：仅 Plan 模式经 `LoadedTools` 解锁（同 `research_update` 先例），不进 Tier-0 前缀；`commit` 做输入校验（步图无环/依赖存在、边界不自相矛盾、证据文件存在并计算 ≤2MiB 内容哈希）、生成修订与规范哈希、派生执行待办；`status` 只读报告。校验失败是普通工具输入错误；证据哈希漂移与边界越界只发通知建议，不拒绝执行。
- **生命周期**：进入/退出 Plan（含一次性自动清算）均发对称模式通知（退出显式宣告进入执行并给出已确认修订）；粘性模式每 25 轮软提醒一次；`PlanView` 投影与 `view.modes` 同口径；压缩时 plan 状态进入 tracked/pinned 区。
- **探索账本内化（2026-12-16）**：`/explore` 独立模式已删除（双端开关、共享斜杠注册表与文案词条同步移除）；输入 `/explore` 回墓碑提示引导 `/plan`，仅保留 `/explore status` 只读账本摘要。`research_update` 瘦身为常驻账本四动作（`note_hypothesis` / `log_evidence`（极性 supports/refutes/context + 目标假设）/ `query` / `archive_branch` 踏脚石归档），删阶段机、整表快照与正负实验重复台账、死字段与手动冲突声明（冲突由同目标正反证据自动判定）；计划/目标模式自动解锁，重复查询防循环全模式生效；旧存档字段兼容读取一期。
- **通用创新搜索（2026-12-16）**：`PlanStep.kind`（implementation/exploration/verification）；探索步须 ≥2 条语义分支（机制摘要互异校验、至少一条换表示层）；`PlanArtifact.attractors` 为默认吸引子地图，`candidates` 为候选档案（novelty/soundness/usefulness/correctness 分开记分，frontier/selected 须附证据引用，stepping_stone 保留失败机制诊断）；派生待办按分支展开并受总步数上限约束。视觉渲染仅为验证通道之一（其余为测试/基准、盲评、证据引用）。不按阶段改温度/effort/模型（DEC-effort-user-driven）。评测夹具与消融协议见 [creative-eval.md](creative-eval.md)。

## 原生 Web / arXiv / Desktop 能力、并发解禁与实时可配压缩（2026-11-29 当前）

- **解除全部人工工具禁令与只读路径锁**：保留 `ToolMetadata.read_only` 仅用于 `RegisteredTool::can_pre_dispatch()` 与 `ConcurrencyGate` 并行调度，保留 `ask_user_question` 根交互门控、禁止 `ptc` 递归自调用以及 `todo.rs` `require_before_execute` 门控；移除探索/子代理/Fork 只读禁用与作用域路径拦截，工具错误全路径采用通用 3 次相同失败 `AttemptGuard` 止损。
- **纯 Rust 原生联网与论文检索按需能力（`web_tools.rs`、`html_markdown.rs`）**：通过 `native_tools` 注册为 `deferred` 能力并经 `tool_search` 按需加载（不污染常驻工具 KV 前缀）：
  - `web_search`：支持 `ZIAGENT_WEB_SEARCH_URL`、`TAVILY_API_KEY`、`EXA_API_KEY` 与免密钥 DuckDuckGo HTML / Tavily 降级，支持 `allowed_domains`/`blocked_domains` 与私网链接过滤；
  - `web_fetch`：内置 IPv4/IPv6/IPv4-mapped/云元数据/DNS SSRF 守卫、手动重定向核验循环、流式有界读取、`offset_chars`/`max_chars` 分页及零依赖纯 Rust HTML→Markdown/纯文本转换；
  - `arxiv_search`：直接解析官方 arXiv Atom XML API，支持字段前缀检索、`id_list`、`sort_by`/`sort_order` 与分页。
- **内置技能补充（`builtin_capabilities.rs`、`scripts/capabilities.json`）**：`skill:components` 始终注册并在缺失/过期 `active.json` 时异步从 `PATH` 实时探测 `git`/`rg`/`ast-grep`/`python`/`ffmpeg`/`ffprobe`/`7z`/`pwsh`/`soffice`/`agent-desktop`；`skill:desktop` 注册并异步核验本机 `agent-desktop` CLI（`ZIAGENT_AGENT_DESKTOP` 或 `PATH`）。
- **子代理并发与实时压缩（`engine.rs`、`agents.rs`、`compaction.rs`）**：Tokio 定时器驱动 `PendingAgentWaits`/`wait(agent_ids)` 多目标等待、同 tick 合并 `<agent_msg>`（按 `delivery_id` 去重）、`BoardTask` CAS `revision`、存档重水化完整 `resume_meta` 保留；新增 `Runtime::start_background_side_call` 与任务完成后后台自动压缩评估（`maybe_compact_after_completion`），支持运行时热修改 `auto_compact`、`context_limit` 与 `clear`/`summary`/`keep` 阈值（手动 `/compact` 与 L1–L4 `Verdict::Overflow` 自愈始终可用）。

## 彻底移除 MCP，统一转向原生 `Skill + CLI/API + tool_search + ptc`（2026-11-29 前序）

- **移除全部 MCP 协议与 `rmcp` 依赖**：删除 `ziagent-harness/src/mcp/` 及相关配置发现、Bot `mcp.json` 加载、MCP 脚本与桌面端 MCP 菜单入口；`arxiv`、`web`、`office`、`media`、`components` 统一通过 `Skill`（`scripts/capabilities.json`）+ `bash`/`ptc` 直接调用原生 CLI/API 完成。
- **保留核心能力扩展机制**：常驻工具（`read`/`search`/`write`/`edit`/`bash`/`ptc`/`agent`/`tool_search`/`todo` 及交互宿主按需 `ask_user_question`）、原生 `CapabilityProvider`、`tool_search`（`search`/`load`/`unload`/`refresh`/`describe`）、嵌入式 `rquickjs` `ptc`、Skill 与 `code_nav` 全部保持完整可用。

## 工具命名彻底统一（2026-11-28 前序）

- **移除旧别名兼容**：常驻八入口统一为 `read`/`search`/`write`/`edit`/`bash`/`ptc`/`agent`/`tool_search`（交互宿主按需注入 `ask_user_question`），移除 `terminal`→`bash` 与 `run_code`→`ptc` 运行时别名及 UI/测试兼容分支，`plan_phase`/`plan_submit`/`research_update` 保持按需延迟工具。

## Phase 3–4 工具重塑与四层压缩编辑（2026-11-28 前序）

- **常驻八入口升级与别名兼容**：正式工具集为 `read`/`search`/`write`/`edit`/`bash`/`ptc`/`agent`/`tool_search`（保留 `terminal`→`bash`、`run_code`→`ptc` 运行时别名与权限映射），`plan_phase`/`plan_submit`/`research_update` 与 `ask_user_question` 迁入按需延迟工具。
- **`read` / `search` / `bash` / `ptc` / `agent` 核心强化**：`read` 默认 1000 / 上限 2000 行、80 KiB 封顶、O(1) 流式范围读取、跨重开 `SavedSeen` 基线、分页目录及 PDF/DOCX/PPTX/XLSX 纯 Rust 提取；`search` 改为 `WalkParallel` + `memchr` 并行搜索与 `filenames=true` 文件名检索；`bash` 新增跨平台 Shell 自动探测、Windows ConPTY `ProcessJob` 树清理、`wait_ms` 自动转后台与 `page()` 去重；`ptc` 新增 `// @script:`/`// @options:`/`// @input:` heredoc、`ALL_TOOLS`、`store`/`load` 持久 KV、`exit()` 与死锁检测、> 16 KiB 条件溢写及 `ptc_signature`；`agent` 支持 `fork`（呼应平衡前缀复用 KV Cache）、空闲回收与 `<agent_msg>` 交接。
- **四层上下文压缩与会话树**：支持 CJK 加权与 `LastUsage` 增量估算、图片滞回清理、热缓存投机后台预压缩、Split-Turn 切分摘要、四级渐进式溢出自愈（L1→L4）以及 `context_tree`/`rewind_to`（`/context tree`、`/rewind`）可逆编辑与撤销。

## 全栈演进（2026-11-21）

- **正交八入口精炼与基线隔离**：常驻仍为 `read`/`search`/`write`/`edit`/`terminal`/`agent`/`tool_search`/`run_code`，`ask_user_question` 仅交互宿主注入；`read` 为文本输出右对齐行号并收敛目录为单层概览，`search` 采用流式单文件与 4 MiB 上限并支持 `case_insensitive`/`context_lines`（不向 `SessionLog` 写入全量扫描清单）；`Seen` 按 Agent `scope` 隔离并发读取基线；`code_nav` 超时或取消时发送 `$/cancelRequest` 保留热 `rust-analyzer` 进程；`EffectRecord`/`operation.settled` 记录 `ToolTiming { dispatch_ms, execution_ms, settle_ms }`。
- **Bot v2 与 Explore 双回路**：`BotProfile` v2 保持 `profile.json` 只读、统计（`stats.json`）与受控记忆（`memory.json`）分离，删除后重建自动清墓碑，`global` 写权限受 `allow_unbounded_effects` 与 `write_scope` 守卫，支持 `promote` 与 `bot_update`；`Explore` 具备结构化假说/实验、`Synthesize` 反例门禁、3 次负结果概念重构触发、`reset_explore`、Goal `mtime+size` 缓存与 JSON 容错重试，以及 `approve_plan` 反馈携带。
- **自测与事后审计**：`/test` 与 CLI `--test [offline|perf|live]` 支持流式逐项推送、`ToolMisuseBench` 对抗矩阵、`ToolTiming` 与进程工作集实测及真实模型冒烟；`operation.settled` 保留 `first_item_ms`（TTFT）、`tool` 名与 Completion 元数据（`model`/`protocol`/`finish_reason`/`usage`/`tool_calls`）；`/trace` 与 `--inspect-session` 修正 `ziagent.session_identity` 键读取，汇总并逐轮展示 API 耗时/TTFT/缓存命中与工具执行时间线；`ziagent-provider` 启用共享 HTTP 长连接池（`tcp_nodelay`/`tcp_keepalive`/连接复用）并在 `EventSourceStream` 基于真实响应头到达测量 TTFB（`model.headers`）。

## TASK-032 · 按真实能力验收

内置 Web 包明确为 `web_search`（题名、真实 URL 与摘要）和 `web_fetch`（给定公开 URL 的可分页 Markdown 正文）。模型沿现有 ToolSearch 加载，按返回的完整工具名调用。错误进入真实工具失败；私人网络地址拒绝访问。Agent 的 Bot 名称指向共享配置，每次激活独立保存，不持有配置租约。

TASK-029 M6（2026-11-20）· Plan 提交保存后暂停模型调用，用户批准具体版本后在原 Run 执行。Bot 创建、快照和删除受无界写管控；删除关闭可恢复入口并保留原日志，v2 保存精确 ToolAccess，恢复时与当前父级权限相交。模型可用动作、参数与投影由 `agent_contract` 同源导出核对。

TASK-029 M5（2026-11-20）：Agent 增加 plan_phase、plan_submit、research_update。Plan 用户审批使用会话版本，拒绝无批准的写入及批准范围外副作用。Swarm 同 Run 消息绑定共享 task_id 或真实 artifact_ref，任务认领不可覆盖其他代理在途认领。Bot 支持 bot_scope 为 project/global，独占锁、v2 快照、原历史与 v1 读兼容。临时 Agent 在真实回执后回收，原日志可查。

## TASK-029 M3 · 八个正交入口（2026-11-20 当前）

常驻 `read/search/write/edit/terminal/agent/tool_search/run_code`；`read` 含目录/文本/图，目录默认深度1；`search`为纯Rust文件/正则检索。`edit`两种写法均先read并校验版本。独立list/shell/think不再是实现或候选入口；Terminal统一原Launcher/Process/PTY/Job，继承首尾与错误摘要、完整日志和Spill。Agent按action tagged enum暴露完整Schema，状态查询与任务板写入分Footprint；readonly角色不能改任务板/删除Bot。Bot v2待M5。

常驻Schema按注册顺序保持稳定前缀，readonly约束在调用时执行；动态能力按获准工具子集加载并追加，excluded_tools说明被排除项，不能因同包有写工具就拒绝全部只读能力。交互问题只给根Agent，跳过返回状态/原因并继续；不改变权限。run_code的sleep(ms)在同一JS线程等待最近期限，默认最多128个计时等待、最长一小时，受脚本总时限/取消约束。

历史TASK-028及更早规则按本节和根最新授权覆盖；当前同源JSON/完整定义由agent_contract导出，不能手写另一套Schema。


## TASK-028 · 补齐原规划七常驻入口与按需交互问答（当前）

默认常驻模型面现为原规划全部 7 个入口：`read`、`write`、`edit`、`terminal`、`agent`、`tool_search`、`run_code`，外加按需宿主能力 `ask_user_question`（`deferred: ui.questions`，仅交互宿主 `QuestionHost.enabled == true` 时注入模型请求；批处理 `--prompt` 不注入）。完整 Schema、描述与注册元数据可通过 `cargo run --offline -p ziagent-harness --example agent_contract` 同源导出。

- **`run_code`（PTC）**：支持 `execute`（默认）、`status`、`wait`、`cancel`；顶层 `await`、`return`、`tools.<name>(args)`、`text()`/`notify()`/`image()`/`console.*` 与 `inputs`。`ziagent-js` 线程运行嵌入式 `rquickjs`（默认 4 MiB / 上限 8 MiB 堆、256 KiB JS 栈、最多 2 个并发脚本、在途 128 调用 / 1 MiB 待发参数 / 64 KiB 单参，背压通道 256）；无 Node 文件/网络 API、无 OS 沙盒。每次 `tools.<name>` 只触发原 Registry/Stage/Effect 的普通 `ToolRequest`（标记 `ProgrammaticCall` 并继承父 `ExecutionRef`），与 Native 工具共享权限、`ToolPolicy`、`RunBudget`、`wait_in_order`（仅跳过自身父 `run_code` 避免死锁）、`SessionLog` 事件与 `ArtifactRef`。工具错误与权限/预算拒绝均记入 `failed_calls` 并拒绝 JS Promise；仅显式 `text`/`notify`/`image`/`return` 进入模型上下文。`background=true` 立即返回 `script_id`，未主动 `wait` 且未停止时后台完成后经 `Deliver`/`Incoming`（`delivery_id` 幂等）唤醒空闲会话；进程重开仅恢复记录/产物并标 `interrupted`，不自动重放。禁止脚本内递归 `execute run_code`。
- **`tool_search.describe`**：除 `search`/`load`/`unload`/`refresh` 外，支持按精确 `name` 查询已注册且未禁用工具的真实定义与 JSON Schema，供脚本调用前核对参数。
- **`ask_user_question`**：一次 1–4 题（稳定 `id`、正文、最多 8 个选项、单选/多选与自由/自定义输入）；由交互 TUI 实时回答后返回真实选择结果，用户取消或宿主中断记为失败/中断，不视为同意且不改变工具权限；重开标记 `interrupted`，不重放。

## TASK-026 · 第二批按需能力（当前）

用户授权推进设计第二批，默认模型面仍为六个原生入口。MCP/方法包经原 CapabilityProvider/Registry/Gate/Effect 运行。arxiv 本次实际17项，web 实际3项（search/fetch_content/expand_link），desktop 加载完整上游集合，本次版本67项；数量取自 tools/list，不是常量。semantic_search/reindex 未安装重型依赖，不注册。

方法包为 skill:arxiv/skill:web/skill:office/skill:media/skill:components，正文来自 scripts/capabilities.json，经 ToolSearch 返回。办公使用 python-docx/openpyxl/python-pptx/pypdf/PyMuPDF/ReportLab，图片用 Pillow，音视频用已发现的 FFmpeg/ffprobe，均由 Terminal 执行，不增重复常驻工具。openpyxl 不计算公式；无 Office/LibreOffice 时不声称已重算或渲染 DOCX/PPTX。

scripts/install-capabilities.py 按需沿用系统代理环境变量或 `--proxy`，核对固定源码归档 SHA-256，建立独立 Python 环境、记录依赖版本、检查入口后原子更新用户 .ziagent/capabilities/active.json，previous.json 可回退目录。Runtime 不自动安装；用户/项目 Skill 同名项优先，不被安装器覆盖。未安装项标为不可用，load 返回指引。Desktop 专用状态根不改原 ~/.agent-desktop。

流式返回保留结构化结果与图像/音频/资源及未知块一起保留，媒体结果附完整 JSON 产物引用。CLI 只读附件/URI/产物摘要，不声称已有终端位图/播放器。

## TASK-025 · 基础门禁与分批实现

最新设计约束优先完善基础 Runtime，再补工具。原 Stage 的根 Run 预算、执行引用、Failure、事件及 Artifact 已接入统一运行时内核。

基础门禁后先完善 read/write/edit/terminal/agent/tool_search 和必要的按需问答，再分组加载研究/桌面/办公媒体；任务板属于 Agent，普通 Git/搜索/批处理经 Terminal，不重复常驻 Schema。run_code/PTC 后续，原 Native 统一执行路径不变。工具元数据/Schema 来自实际服务或正式注册，不手写假的外部定义。

用户新增内置全面 arXiv 需求：已调研 blazickjp/arxiv-mcp-server 等成品，当前为采用建议，未安装/注册/调用。拟经 ToolSearch → MCP Provider 按需加载真实定义，Skill 承载工作方法；先锁版本及必要检索/全文验收。语义向量索引、定时监测和引文第三方服务分别判断实际依赖，不因为服务有对应工具就声称 ZiAgent 已实现后台唤醒。会话报告全量静态展开，不使用需点击才能阅读的可视化。

## TASK-022 · 当前任务范围与进程合同

- read_scope=[] 不限制读取；write_scope=[] 不允许路径写入，["**"] 仅表示工作区全路径。未知有限读资源不能满足有限 read_scope/forbidden_scope。
- 无界写副作用（含 Terminal、不能声明有限资源的外部工具）另需 task.allow_unbounded_effects=true、read_scope=[]、write_scope=["**"]、forbidden_scope=[]；每级祖先都校验。只读 Profile 清空写范围和该授权。旧任务缺字段按 false 读取；如需执行，重新委派明确合同。没有 OS 沙盒，资源声明不是操作系统隔离。
- Terminal 的 completed 不能只依据退出码：最终输出、stdin、reader、停止或状态持久化失败均可使 Job 失败；持久化失败同时显示 persistence_error。IO/句柄锁损坏显式失败，状态锁停止任务，身份映射可诊断恢复。关闭只表示请求停止，真实 Job 终态仍须查询；三次停止失败显示未确认，不无限静默重试。
- 进程继承 PATH/SystemRoot/HOME/USERPROFILE/TEMP 等运行环境；默认移除 API_KEY/TOKEN/SECRET/PASSWORD/CREDENTIALS/ACCESS_KEY/PAT/PRIVATE_KEY/CONNECTION_STRING 等常见凭据名。Terminal 的 env_delta、MCP 的 spec.env 可显式提供第三方变量，ZiAgent 自身三项密钥名始终移除。过滤不承诺识别任意命名秘密，命令仍可访问当前用户可见的文件和服务。
- 可选 ZIAGENT_DIAGNOSTICS 只保存关联 ID、阶段状态和时间；不将 SDK 的本地 Start 当 HTTP 响应，不把验证脚本整体时限当单次网络请求失败。默认不启用。

扩展决定续记 [ADR-008](../adr/ADR-008-live-runtime-cli.md)。

## 已确定的原则

- 常驻模型入口精简，运行时能力按需加载。能由成熟系统命令/脚本完成的普通文件系统、Git、搜索和批处理，不重复暴露成大量专用 Schema。
- `list/search` 是 TASK-004 的临时采用项，TASK-010/017 已退出常驻注册，内部实现保留复用。普通文件列举/搜索经 Terminal，PTC 尚未实现。
- Terminal 包含同一个模型入口下的 Direct Exec、持久 PTY 与后台 Job。当前 PTY/Job 跨工具调用存活，退出 Runtime 结束托管进程，重开只恢复状态/日志，不声称可重连旧进程。
- Native/PTC 共用注册、权限、资源协调、执行、结果和事件；完整合法调用才能触发副作用。逐操作结算、保留成功结果，按批次续接模型。
- ToolSearch 检索能力与加载 Schema；未加载的完整 Schema 不进模型请求。Agent Desktop 按需加载完整上游 MCP 工具集；ast-grep 等以可执行组件经 Terminal/PTC 调用。
- Read/Write/Edit 的可靠读取、原子写入、版本检查等底层实现可复用；对外参数、事件、输出预算和权限按 ZiAgent 合同组织。

## 原规划中的常驻候选

原文明确以下是 **7 个候选入口，最终 Schema 未冻结**，不是固定工具总数上限：

| 候选 | 职责 | 当前对照 |
|---|---|---|
| Terminal | Direct Exec、持久交互、后台进程 | 已有 exec/open/write/read/status/resize/close/list；env_delta/stdin、超时、取消、输出游标和日志引用 |
| Read | 文件/范围、行号、类型与输出预算 | read 有可复用基础 |
| Write | 原子创建/完整写入 | write 有可复用基础 |
| Edit | 精确替换/结构化补丁/版本校验 | 替换或 unified diff 二选一，已有读取/哈希检查，发布前条件写入；真实 FilesChanged 供 UI 呈现 |
| Agent | spawn/message/status/resume/stop | 已有这些入口及 wait/checkpoint/task_list/task_update；独立上下文、Profile、预算、消息与 Handoff，Session 身份可恢复 |
| ToolSearch | 能力发现及 Schema 延迟加载 | 已有 search/load/unload/refresh/describe；MCP stdio/HTTP、Skill 和通用 Provider，完整 Schema 按 Agent 加载 |
| run_code | 经受限桥访问同一工具库的 PTC | 已实现 execute/status/wait/cancel；嵌入式 rquickjs 隔离计算线程，共用同一 Registry/权限/预算/Stage/Store，支持增量输出、image()、后台唤醒与不重放恢复 |

AskUserQuestion 已作为按需宿主工具 `ask_user_question`（`deferred: ui.questions`）接入交互式 CLI/LiveSession，非交互宿主不注入。候选最终字段按各阶段持续核对；不以大小写更名代替语义改造。

## 元数据与输出

注册表通过 ToolDef、ToolMetadata、DeferredTool 表达 `name/description/input_schema/read_only/side_effect_scope/resource_claims/concurrency_safe/permission/idempotency/timeout/output_budget/cancellation/backgrounding/deferred/platforms/version`，另记来源 source。元数据不是额外系统提示词；timeout/output_budget 等由相应工具落实，不能把声明当成统一硬预算服务。当前完整正文、默认 Profile、Schema 和元数据可通过 `agent_contract` 从实际注册表导出。

结果保留状态、退出码、调用/Operation 关联、截断与完整输出引用；进度来自实际执行。持久终端生命周期独立于单次模型调用，取消、后台 Job 与恢复使用同一事实源。CLI/TUI 只呈现后端事件，不另建执行循环。

## Runtime 中的扩展边界

```mermaid
flowchart LR
  Native[原生 Bevy Plugin] --> Registry[同一 Runtime Registry]
  Search[ToolSearch] --> Providers[CapabilityProvider]
  Providers --> MCP[MCP 适配器]
  Providers --> Skill[Skill 适配器]
  Providers --> Other[后续能力来源]
  MCP --> Registry
  Skill --> Content[原文作为工具结果]
  Other --> Registry
  Registry --> Gate[Schema / ToolAccess / ToolPolicy / Footprint]
  Gate --> Execute[原 Stage / Effect 执行与结算]
  Execute --> Facts[会话事实与扩展投影]
  Facts --> CLI[CLI 与后续传输层]
```

- `HarnessBuilder::plugin/configure` 复用现有 Bevy Plugin；默认 CodingToolsPlugin、CapabilityPlugin、AgentCoordinationPlugin 只是产品组合，核心可不装或替换它们。
- 原生工具经 AppToolsExt/WorldToolsExt 注册，工具自己提供 Schema、处理器、元数据及每次调用的 Footprint。注册、禁用发布 revision/事件；分派按索引查找，不按工具名写执行 switch。已绑定调用不会静默换成另一版本处理器。
- 新能力来源实现 `CapabilityProvider` 返回 `CapabilityPackage`，经 `Capabilities::register` 加入目录，不修改 ToolSearch 的来源分支。包可含工具、说明内容和生命周期探针；MCP/Skill 已按此接入。
- ToolAccess 是权限，LoadedTools 是已加载工具，LoadedCapabilities 是能力包选择，ToolPolicy 是角色约束；各自独立保存。加载不升权。模型请求与实际执行同时检查，子代理不能扩大父级权限；只读角色通过元数据判断，不能靠工具名称白名单。
- MCP 服务从用户/项目 `.ziagent/mcp.json` 发现，项目同名配置覆盖用户配置，disabled 可关闭。只有 load/refresh 才连接；完整 Schema 在下一次请求进入，unload 只移除当前 Agent 的定义；无引用且无在途调用时按空闲期释放。refresh 显式更新整个包，冲突或失败保留旧包，在途调用期间不替换。
- MCP 配置文件在打开 Runtime 时读取；运行中修改文件需重开加载目录。新原生代码目前按 Rust Plugin 编译接入；动态外部服务经 MCP，不宣称已有任意二进制插件 ABI。
- 扩展可注册只读投影和后台唤醒条件。CLI 专用组件和通用工具组件读取同一事实，不持有执行计划或第二份任务板；未知工具仍可显示真实名称、参数和结果。

## Agent 恢复与交接（TASK-020）

- task_update 只修改显式提供的字段；省略保留既有 status/title/depends_on/evidence/owner，[] 显式清空数组。先合并，再验证依赖存在/无环/已完成和 completed 的非空证据；失败不覆盖原任务。证据引用仍由代理给出，不是独立产物验收器。
- 子轮次结束后，AgentTask 保存带稳定 delivery_id、父级、轮次、内容和投递状态的 Handoff。下一帧通过同一 Deliver/Incoming 进入收件箱，沿现有日志保存 pending/delivered 回执；Handoff 来源 request 亦携带相同 ID，正文先于回执落盘时仍可对账。delivery_id 在同一接收 Agent 内必须唯一，不能用同一个业务请求 ID 标记多条不同消息。
- 重开时核对接收方实际记录，缺失则补投消息，不重跑产生结果的工具。父级缺失保留 waiting_parent。新增字段默认空；前序已报告、没有发件记录的历史任务不批量补发。原始日志仍须可读取，不能承诺损坏/丢失日志后还原未保存信息。
- Worker/CLI 的当前工作包括原 ActiveTurn、待接收消息、结束但未整理的 Agent 轮次和 pending/queued 交接；与普通后台 Job/MCP 空闲生命周期区分，避免过早退出或后台无限请求。
- Bot 快照完整解析和版本/身份检查先于 spawn。新写 schema_version=1，前序省略版本按 v1 读。保存失败保留报告，在 AgentTask.bot_checkpoint_error 与 Handoff.bot_checkpoint 暴露错误；成功轮次可查 bot_checkpoint_turn。空闲时 Agent 的 checkpoint 显式重试，执行中拒绝；不无限自动重试，也不声称已有跨进程常驻监督。

## 本批边界

任务读写范围约束工具声明的资源；有限路径按真实路径/平台规则检查。同路径写冲突在原调度器跨 Agent 协调。任意进程、外部服务和后台程序不能伪装成目录沙盒；受限子任务不能用未声明有限写范围的工具绕过范围。没有新增 OS 沙盒。

Agent 的预算在请求/工具准入时检查，Token 只用真实 usage，未知且设有 Token 上限时阻止继续。Bot 有本地身份/历史保存基础，尚无完整常驻监督与自动唤醒。任务板完成状态由代理更新并附 evidence 引用，不等于 Goal 的独立验收器。AskUserQuestion 专用交互、PTC、REST/WS、完整插件安装/分发与自动 MCP Schema 通知同步后续实施。

权限操作：`--tools read,terminal` 或 `/permissions read,terminal` 指定精确范围；`--tools all` 或 `/permissions all` 恢复全部工具权限（包含后续加载），仍需显式加载延迟 Schema。

## TASK-023：基础 Runtime 优先

工具数量早期批次保持六入口。会话租约和身份由 Harness/Runtime 统一初始化，模型、工具结果 facts 与 Terminal Job 共享 ExecutionRef；非 Runtime 的直接工具调用可以没有该引用，不得伪造。工具桥必须进入现有 Registry、权限、资源协调与 Effect。
