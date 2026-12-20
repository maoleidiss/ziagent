# 内置提示词与模型请求装配合同

`ziagent.base.v34`（2026-12-20 当前）：分批搜索与读取，写后再验证；未结束的委托不按失败重发，零测试不是通过。压缩请求将固定用户约束独立于模型摘要传入，不修改常驻工具次序。

`ziagent.base.v33`（2026-12-20 历史）：根负责整合复验，执行者只更新分配步骤；精简常驻批处理规则和模式叠加。批量启动仅回传编号、ID、句柄、模型和状态；等待不展开对话历史，详情仍用单个 `status`。工具集保存名称，按当前注册表取共享定义。

`ziagent.base.v32`（2026-12-20 历史）：根与工作提示复用批处理准则，按任务形状选择原生批次、脚本或委托。批量派发允许部分成功：只等待已启动的 ID；`completed` 包含所有已结算分片，检查 `unsuccessful` 和各自状态，不要把超时当成失败或重跑整个批次。PTC `mapSettled` 依输入顺序保留逐项失败；写入、排队和代理自报均不是验证成功。

`ziagent.base.v31`（2026-12-19 历史）：/plan 提示词优化——方案段只写将执行的方案（去掉备选段）；拍板强制选择题排版，每项含标题行、为什么必须选、A/B/C 详细说明（做什么、用户最终看到什么、优缺点与风险）并标推荐，禁止纯文字描述决策；Plan 提示词收紧——最终拍板硬上限 5 项（目标 3–4 项）、选项仅 A/B/C 无 D、每项须讲清为何要用户选与优缺点并标推荐，其余由模型以推荐默认值记为假设自行决定；探查立证据门槛（承重结论须有路径+行号/符号+主张证据、证实问题真实存在并记录反证与未知）；最终报告固定六段结构（目标与成功标准/探查与证据/范围/方案/风险与规避/未定细节与假设）后接拍板项；`plan_commit` 校验同步收紧（拍板超 5 拒收、证据须主张与定位、步骤须验收与验证），报告渲染补齐证据/拍板/风险/成功标准与步骤细节。

`ziagent.base.v29`（2026-12-16 历史）：动态代理单一真源——全局提示中的委派判断基线、集群 overlay、最高档 ultra 说明段与 `agent` 工具描述全部引用同一份 `DELEGATION_DOCTRINE` 准则（准则中明确模型自主选择执行者：临时子代理、缓存分叉、已有/新建常驻 Bot、Bot 团队与晋升成熟分片，不再各表面自写一份）；Plan 阶段提示删掉自带派发预算条文改为指向统一准则，派发机制不变（深度≤3、按角色默认预算、写作用域互斥、全局并发上限统一走派发准入）。桌面与移动端输入栏的常驻代理模式行与代理胶囊同时移除，代理触发回归 Plan 默认开启、最高档说明与模型按全局准则自主判断。

`ziagent.base.v28`（2026-12-16 历史）：动态代理全局统一——普通模式全局提示新增委派判断基线（小/顺序/单文件/密上下文直干，独立并行、上下文隔离、专家命中或独立验证才拆；枚举扇出先 ptc、并行写声明互斥 `write_scope`、已有常驻 Bot 优先于同类临时分片、一次性任务不建常驻 Bot），子代理工人提示同步嵌套委派纪律；`agent` 描述同步合同先行/分叉复用/复用常驻 Bot 与运行时深度≤3 物理剥离、按角色默认预算（未给预算不再无限）；集群开关文案在原积极委派基础上补 ptc 先行、增量集成与复用常驻 Bot（最高档 ultra 段不变）；进入 Plan（含一次性）默认开启集群代理。

`ziagent.base.v27`（2026-12-15 历史）：把「1–12 个调用绝不用 ptc」写成硬规则（3 个读取、3 条命令、8 个搜索都是同一轮原生并发，包一层只会多一道层、把结果留在 JS 内存并丢掉行号）；质量层删掉两条反向推回 ptc 的旧提示（「同工具直调 ≥8 次就改用 ptc 模板」「read_spin 用 ptc 批处理」），只保留「同轮原生并发」的正面提醒；修复展示层把 6 万字节脚本结果头尾裁剪到 16 KiB 后整段 JSON 失效、导致「调用 1 个工具」误显（现从截断尾部按括号配对单独解析 `tool_calls` 计数表，真实 11 读 + 22 搜显示为 33）。

`ziagent.base.v26`（2026-12-15 历史）：PTC 路由恢复「计数 + 形状」双门槛——约 ≤10–12 个独立且需把结果读进上下文的调用直接用原生工具同轮并发（示例：4 搜索 + 4 读 = 同一轮 8 个原生调用，不包 ptc），仅当超过十来个目标枚举扇出、需要在程序内过滤/聚合/计算、或多阶段依赖流水线时才用 `ptc`；同时说明 `ptc` 内部结果只留在 JS 内存（只有 `text()`/`notify()`/`image()`/`return` 进上下文），批量精读用 `tools.read` 带行号摘抄并 `text()` 回显，`tools.readRaw` 仅用于 JS 侧扫描；`ptc` 描述与 `read`/`capabilities` 示例同步改写；运行时遥测新增 `ptc` 内部真实子调用计数（`record_ptc_subcalls`），质量层新增小批量 PTC 包装提醒与延迟工具单调用点名，显示名归一（`readRaw`/`readJson`→`read`、`bashSafe`→`bash`）；`ptc` 溢写阈值与脚本输出预算对齐并按 `max(48 KiB, 预算+16 KiB)` 内联。

`ziagent.base.v25`（2026-12-15 历史）：PTC 2.5 自省与工具面文档同步。

`ziagent.base.v24`（2026-12-14 当前）：PTC 形状路由——按任务形状（扇出过滤 vs 逐条理解）而非计数选直调/PTC，理解型任务两段式（PTC 定位摘抄→直调精读）；脚本回三档设计结果（扫描摘抄/精读原文/执行分账），emit 超限头尾裁剪并落盘兜底，Read 回显免单工具预算；保留参数名（`fn`/`event`/`args`/`tool`）禁令沿用，质量提醒改 ≥8 且按形状触发。

`ziagent.base.v23`（2026-12-12 历史）：ptc-first 阶梯提示——base v23、质量提示阈值与 ptc 模板（`0eae3e7`）；补记 v23 文档条目（`fe961b7`）。

`ziagent.base.v22`（2026-12-12 历史）：探针工具、在线状态增量、定时轻量档、PNG 裁剪与命令服务拆分（`55a3318`），下一步错误提示、召回/记忆卫生与摩擦回执（`9979d27`）。

`ziagent.base.v21`（2026-12-11 历史）：基础提示词瘦身至 v21，模型可见模式/上下文摘要，取消计划硬写禁令（`59a2e6a`）。

`ziagent.base.v20`（2026-12-11 历史）：新增延迟工具 `desktop_screenshot`（经 `agent-desktop` CLI 截图并内嵌对话，供模型自查桌面/预览渲染状态），系统提示发现清单同步登记。

`ziagent.base.v19`（2026-12-11 历史）：基础工具描述准确率升级——`read`/`write`/`edit`/`search`/`bash` 补调用示例、返回形状与关键约束（先读后写/edit 先读、regex 字面量出路、PTY 以 `\r` 结尾），报错对齐 `edit` 金标准（期望 vs 实际 + 改法）；修复 `read(blob:)` 会话工件路径缺少 `files/` 段导致的直读必失败（`extensions.rs` 的 `blobs_dir`）。前缀仍以 `CachePoint::ToolsThrough` 计数锁定、版本号为唯一缓存边界。

`ziagent.base.v18`（2026-12-11 历史）：升级为分级版本化前缀契约（Tier-0 常驻工具经 `CachePoint::ToolsThrough` 锁定，扩展能力经 `tool_search` 列出完整 `tools` 并按需加载）；`read` 原生支持 `blob:` 产物引用直读与 56 KiB inline 阈值防双截断，`memory` 新增 `scope="session"` 无损会话回溯，`schedules` 统一名称并保留 `manage_schedules` 兼容别名，`vcs` 支持 `cwd`，`agent` 新增 `self_bot` 与完善 `bot_delete`，Schema 描述自动保留 serde 默认值，`worker_system_prompt` 补全共享看板协作指引；同步新增上下文 60%/75% 轻量水位提醒与 Explore 模式 `read_spin` 阈值自适应。

`ziagent.base.v13`（2026-12-04 历史）：在 `v12` 基础上强化意图分诊（清晰问答直答、低风险明确任务即刻行动、多步工程用 `todo` 分阶段追踪、模糊/高风险先简明对齐）、`ptc` 内置 HarnessMM 守卫执行图 `chain(steps)`（公共回执守卫、失败自动回退模型与 `harnessmm.ccs` 审计）、`tool_search` 延迟能力索引（`web_search`/`web_fetch`/`arxiv_search`/`code_nav`/`vcs`/`memory`/Skills，已彻底清理历史 MCP 字样）以及源码/配置变更先核验后宣称完成的实证原则；首轮上下文快照（`ProjectContextSnapshot`）注入有界 `<file path="ziagent://workspace-pulse">` 与 `<file path="ziagent://memory-anchor">`（用户 `HardRule` + 项目活跃记忆）。可通过 `cargo run --offline -p ziagent-harness --example agent_contract` 离线同源导出。

`ziagent.base.v12`（2026-12-01 历史）：在 `v11` 精简英文前缀与 9 常驻工具基础上强化单轮并发批处理（独立 `read`/`search`/非冲突 `edit`/`write` 同轮齐发）、3+ 文件/多步编排优先 `ptc`（`Promise.all` / `setTimeout` / `clearTimeout` / `tool_search` 动态同步 `ALL_TOOLS` / 32 KiB 产物溢写 / 默认 `max_inflight = 16`）与 `agent`（`batch_tasks` + `@handle` + SharedBoard）并行协作引导；`verify` 支持 `file_hash` 省略 `expected_hash` 返回实时观测哈希；`read`/`edit`/`bash` 补齐 BOM+CRLF、补丁尾空白容错、`\\?\` 清理与 PS 5.1 `curl`/`wget` 别名清除。

`ziagent.base.v11`（2026-11-30 历史）：模型侧系统前缀、工具描述、Schema、动态尾部 overlay 与工具返回错误全部统一为精简英文（同时要求模型使用用户消息语言回复；CLI 与桌面前端保持中文首发）。9 个常驻正交工具（`read`/`search`/`write`/`edit`/`bash`/`ptc`/`todo`/`tool_search`/`agent`）构成稳定缓存前缀；`todo` 移除串行强制限制，支持 `parallel_group`/`depends_on` 与 `parallel_ready_ids`；`bash` 跳过不可用的 Windows Store `WindowsApps\pwsh.exe` 并改用 UTF-16LE `-EncodedCommand`；`ptc`/`verify`/`context_ctl`/`tool_search`/`edit` 对齐实测容错与精简 JSON 输出。

`ziagent.base.v10`（2026-11-29 历史）：延续极简静态系统前缀，固定 9 个常驻工具（`read`/`search`/`write`/`edit`/`bash`/`ptc`/`todo`/`tool_search`/`agent`）构成稳定缓存前缀；提示 `tool_search` 可按需加载扩展能力（`web_search`/`web_fetch`/`arxiv_search`/`code_nav`/`verify`/`artifact`/`memory` 与 `skill:desktop`/`skill:components` 等 `Skill`）；移除人工预设工具禁令/只读角色裁剪静态提示。

`ziagent.base.v7`（2026-11-28 历史）：延续极简纯静态系统前缀，工具命名统一为 `read`/`search`/`write`/`edit`/`bash`/`ptc`/`agent`/`tool_search`（已彻底移除 `terminal`/`run_code` 兼容别名），`ziagent.worker` 提示词移出静态前缀改为请求尾部动态注入，`WorldState` 随 Git HEAD 变更向尾部注入差分，`ProjectContextSnapshot` 修复 UTF-8 安全前缀截断与跨压缩持久 `sent_hashes`。四协议（Anthropic/OpenAI Responses/OpenAI Chat/Gemini）统一对齐 KV Cache 断点、推理能力门控与 Responses `instructions`。

`ziagent.base.v6`（2026-11-22）：参考 Pi 极简提示词范式，去除冗余防御性禁令与每轮工具前强迫输出的 `ziagent.terminal_progress` overlay（TUI 保留 `DefaultRunPolicy` 默认预算，由 `activity::project()` 直接从在途与已结算工具投影实时状态），仅保留工作目录、八正交工具职责、同轮 N 工具并发优先、`run_code`（`Promise.all`）程序化批处理、按需 `tool_search` 与实证交付边界。仍严格保持纯静态可缓存系统前缀，不向 system 注入动态信息。

`ziagent.base.v5`/`ziagent.base.v4`（历史）：早期结构化工程约束版本（已由极简 `ziagent.base.v6` 替代）。

TASK-036（2026-11-21）：真实 TUI 挂载根代理的 `ziagent.terminal_progress` 请求尾部，要求公开的一行会话名及进度。合法记录由同一历史投影解析，正文可独立流式与恢复。原公共正文和工具前缀保持原版本，标题和进度不触发附加模型请求。UI 只展示协议明确可公开的摘要。（2026-11-22 起仅保留 `read_note` 历史日志兼容，不再每轮追加进展催促 overlay。）

TASK-032（2026-11-21）公共正文 `ziagent.base.v3`。优先执行已授权工作，按影响重用实际上下文，遇阻先核实并自主恢复，最终验证真实结果。正文和模型可见工具说明仍走同源导出。与 v2 的真实任务和成本对照另行验收。

TASK-029 M6（2026-11-20）· 审批卡片、Slash 与 API 命令调用同一宿主服务，Plan 暂停和续行由 Runtime 调度。公共正文、静态前缀及尾部装配继续取自同一实现。思考折叠仅呈现 Provider 公开摘要。

TASK-029 M5（2026-11-20）：组合策略只加入对应活动模式的尾部 overlay。Plan 与 Explore 的 Schema、摘要合同和实际工具定义均从 Runtime 导出。Goal 语义验收是独立短请求，确定性检查仍使用执行器结果。

TASK-029 M4（2026-11-20）：摘要经独立ModelRequest/SideCall，tools为空，不装主SystemPrompt/PromptSection；只含极简专用摘要指令和折叠项目/Skill正文后的真实会话/previous-summary，去私有推理。六槽位严格校验，Rust另保路径/产物/Job引用。专用指令与Schema由compaction::contract同源导出；主base.v2及缓存前缀不变。


TASK-029 M3（2026-11-20 当前）：公共版本`ziagent.base.v2`，正文仍唯一来自prompts.rs。常驻八工具的Schema和静态system构成稳定前缀；动态工具按加载后追加，运行策略/任务等PromptSection::overlay只加在当前请求末尾的user消息，不写入system或持久历史。角色readonly约束在调用时强制，不删常驻Schema以改变缓存前缀。Anthropic三个断点为静态工具尾、静态system、overlay前历史尾；实际命中统计来自Provider用量，不能将字节断言当服务端命中。

项目入口在原SessionLog保存ProjectContextSnapshot，最多16KiB正文/单入口4KiB，记忆先给路径；只含现有根至工作目录入口，重复兼容入口省略。重开复用，文件变化不自动替换；`/context refresh`空闲时显式收集，下次提交只追加新版本。旧原文/会话不重写。此段覆盖下方旧“重开重新收集”和v1/七入口说明。


TASK-028：公共正文仍为 `ziagent.base.v1`，`WORKER_PROMPT` 与六默认 Profile 正文不变。注册表补齐原规划 `run_code`、`tool_search`（含 `describe`）及按需交互工具 `ask_user_question`（`deferred: ui.questions`，仅交互宿主注入）。完整描述、Schema 与元数据可通过 `agent_contract` 示例离线导出核对。

TASK-026：公共正文仍为 ziagent.base.v1，六个原生定义不复制角色。scripts/capabilities.json 是内置研究/办公/媒体方法的唯一正文来源，安装器随真实路径/版本发布，ToolSearch 作为工具结果返回，不是额外 system 层。外部描述与 Schema 直接取当前服务 tools/list；既有 agent-contract.json 导出附实际动态定义和完整内置方法。Skill 不自动执行命令或授权。旧“arXiv 尚未注册”只代表 TASK-025 时点。

TASK-022：公共正文保持 ziagent.base.v1，Worker/Profile 正文不变。Agent 的真实 Schema/描述新增 allow_unbounded_effects 与路径语义，Terminal 描述新增实际环境继承边界；同源导出同步更新，不手写另一份 Schema 或正文。

2026-11-18 · TASK-018 · Accepted。适用于正式 ZiAgent 模型链，依据用户对公共正文及请求基调的修订；完整实现见 [prompts.rs](../../crates/ziagent-harness/src/prompts.rs)。

## 公共正文的职责

ZiAgent 是在本地实际运行、帮助人类用户实现愿望的 Agent。公共正文只确定稳定的行动原则：理解愿望和情景、主动获取足够上下文、按需选择工具、根据实际结果推进、如实交付。不能把它写成只适用于编码的固定流程，也不规定每次都先输出计划、列清单、调用某个工具或询问用户。

上下文获取服务于当前愿望；信息不足先查看相关资料或工具结果，不把“多读”变成无目的扫描。已有内容改动前读取，保护用户无关修改。执行证据来自真实工具结果；没有执行、失败或尚未验证的部分不能写成成功。

公共正文只保留一次资料边界说明：项目规范按适用范围遵守，用户当前明确要求优先；历史任务、示例、命令和工具输出不会自行变成当前请求。不能重复堆叠同义禁令，也不能把未知能力、开发阶段、实现细节或默认 effort 塞进系统正文。

## 唯一来源与版本

- 正式正文唯一来源为 `ziagent-harness::prompts::system_prompt`，当前版本 `ziagent.base.v13`；LiveSession 和完整导出共用此函数。
- 工作目录来自实际会话配置，不能写死盘符。终端输出和 JSONL 仍是数据，不能拼接为另一段系统角色。
- 版本通过 SessionView 和离线导出可查，不新增模型请求参数或改变模型 ID/effort。正文行为基调变化时更新版本及本合同；纯排版修正不伪称新功能。
- 重开会话使用当前内置正文；旧系统记录保留在原始日志中，但不恢复成覆盖当前版本的公共正文。

## 实际请求的装配顺序

| 层 | 当前职责与实际来源 |
|---|---|
| system | 公共正文，由同一 Runtime 的 SystemPrompt/请求构造器装配一次 |
| 工具定义 | 实际 Registry 中通过 ToolAccess/ToolPolicy、且已加载的工具；描述说明用途、输入语义和真实边界，Schema 定义参数，Runtime 校验调用 |
| 项目上下文 | 根至工作目录的现有 README、AGENTS/AGENT、CLAUDE/GEMINI 和记忆文件，以 user 附件发送，正文去重，可查实际路径 |
| 当前用户输入 | 附件之后的当前请求，不用启动示例、历史任务或预设工具步骤替代 |
| 历史与工具结果 | 同一 Conversation 中的实际消息、调用 ID、结果和 Provider 原生续接资料，保留角色与配对 |
| 协议适配 | rust-genai 映射各协议容器，不能另外加一套角色正文、工具规划或默认 effort |

项目附件不是一份完整产品记忆服务，也不会一次自动读入整个仓库。模型随后按任务继续获取上下文。已发送的相同附件不重复追加；新会话首次收集，重开复用冻结快照，显式刷新后追加。

## 工具提示与后续分层

工具描述只讲模型作决定时需要的语义：何时使用、关键参数、错误/版本条件和能力限制。类型、必填、枚举和数值边界尽量交给 Schema；参数合法性、权限、资源与取消由 Runtime 实施，不能只靠提示词。

TASK-019/020 默认入口共用上述正文；Agent 的 WORKER_PROMPT 和默认 Profile 从 agents.rs 注入角色 PromptSection，任务合同单独传入，子代理不复制父会话。用户/项目 .ziagent/agents/<name>.md 可按 YAML tools/disallowed_tools/read_only 与正文覆盖角色。正文、Worker/Profile、Schema 和注册元数据统一由 `agent_contract` 同源导出，CLI/桌面端不另加角色。后续 Profile、任务、能力和摘要提示各有单独职责与来源，不能复制公共正文或将角色覆盖规则散落各客户端。

## 必要验证

只检查本次变化相关的路径：真实请求只有当前正文、附件不混入 system 且去重、只提供获准的工具、重开旧会话仍用当前正文，并选一条实际工具往返。编译检查覆盖改名消费者，不以大规模模型矩阵或提示词字数作为验收。
