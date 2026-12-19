# ADR-008 · 真实 Runtime 与本地 CLI 接线

## 2026-11-20 · TASK-030 · 显式恢复与多终端会话

默认启动与 `/new` 均在当前工作区分配独立会话目录。命名进入与恢复显式选择目录，继续由 Harness 取得同一会话租约。启动错误在进入全屏之前返回。会话清单读取原 Store 日志元数据。`/new` 通过 Worker 检查在途工作并保存旧会话，同一终端完成交接后启动新 Worker。本机 API 随该窗口关闭旧连接，下一会话使用新的发现文件与凭据。

## 2026-11-20 · TASK-029 M6 · 本机命令与事件合同

CLI、TUI 与可选 REST/WS 共用进程内强类型 CommandService 和一个 LiveSession。默认构建关闭 `serve`，显式启用后只监听回环，凭据通过当前用户专用权限的发现文件交付。网络变更命令必须提供 request_id。同一会话内在原 SessionLog 持久追加命令指纹、登记及完成回执。重复请求返回原回执，异参或未完成回执要求按游标核对。WS 与离线 NDJSON 都消费原事件序号；内存中的实时进度是可合并投影。

输入、审批、权限、取消和副作用的业务规则仍在同一个 Runtime。Plan 提交后在下一次模型请求前保存并暂停，审批必须匹配版本，继续原 Run。并行工具、研究更新与 Bot 的写范围由同一 Gate 强制。

2026-11-20 TASK-029 M5：Plan、Explore、Swarm、Ultrathink、Goal 挂载同一 Stage、尾部 overlay 和 SessionLog；三种子代理分别按交接、会话唤醒和 Bot 锁管理。方案对比与执行解耦参考 [Plan-and-Act](https://arxiv.org/abs/2503.09572)，有界尝试吸收 [LATS](https://arxiv.org/abs/2310.04406) 的环境反馈，点对点引用参考 [Substrate-Centric Coordination](https://arxiv.org/abs/2610.16120)。仅采用与现有合同相符的机制，原论文算法与基准另行验证。

2026-11-20 TASK-029 M4：两级压缩沿原SideCall/Stage/Holds/Store与Run账本，原文和blobs保留，按校验引用撤销，不建压缩模型循环或第二数据库。


2026-11-20 TASK-029 M3：八正交工具采用同一注册/执行路径，去旧Shell/List/Think与未使用回调；静态工具/system、历史、尾部动态overlay分层，项目入口有界冻结，Anthropic三断点，子代理共享CacheKey。后端完整能力不因少于10万行预算而删减；源码上界、体积和性能分开验证。M4–M6仍待完成。


## 2026-11-19 · TASK-029 完整后端计划（Accepted，立项时）

按用户最新批准的 M1–M6 计划推进同一 Runtime：先完成事件驱动、线程与资源收口，再实现本地精简 rust-genai、参数/模型 Catalog、八入口工具、base.v2/稳定前缀、无损压缩、策略/生命周期和统一 CommandService/TUI。旧正文/工具数量及暂缓决定由新计划覆盖。每片独立验证/提交，不将批准的方向当已实现。

M1 的 Bevy ECS/任务池关闭 multi_threaded；原 Running/Stage 生命周期保留，通过包装 Future 的 Waker 把 I/O 唤醒送入宿主 Notify，由同一 AgentPass 轮询本地池，不新增执行器或 Agent 循环。Worker 使用 2 个 Tokio I/O 线程、最多 12 个阻塞线程、1 MiB 栈、10s 阻塞空闲回收。流式视图 33ms 合并，空闲静态能力零定时轮询；运行中时限、Job、MCP 仍需有界维护时钟。save_in_pass 是收集而非每次同步磁盘刷盘，保留副作用前保存屏障；不以删屏障冒充优化。

## 2026-11-19 · TASK-028 全规划工具收口与 run_code/PTC、按需问答（Accepted）

用户授权补齐原规划全部工具并明确纳入 `run_code`/PTC，覆盖此前“PTC 后续再做”的次序安排。常驻默认工具面收口为七入口（`read`、`write`、`edit`、`terminal`、`agent`、`tool_search`、`run_code`），加按需交互宿主工具 `ask_user_question`（`DeferredTool { capability: "ui.questions" }`，仅交互宿主 `QuestionHost.enabled == true` 自动注入 `LoadedTools`，批处理 `--prompt` 不暴露也不等待人工输入）。公共正文 `ziagent.base.v1`、Worker/Profile 正文与用户模型/effort 配置沿用。

`run_code` 通过独立 `ziagent-js` 计算线程上的 `rquickjs` (`0.14.0`) 执行，默认内存预算 4 MiB（上限 8 MiB）、JS 最大栈 256 KiB、最多 2 个同时运行脚本，且在途工具调用限 128 个 / 单参 64 KiB / 累计待发送 1 MiB。JS 不持有第二套执行器、Registry、文件系统或网络接口；`tools.<name>(args)` 只向宿主发送请求事件，由原 `scripts::poll` 生成真实 `ToolRequest`（附 `ProgrammaticCall` 与继承 `ExecutionRef`），进入同一 `Admit`、`Gate`、`wait_in_order`（跳过自身父 `run_code` 以避免无界写死锁，同时保持同路径/并发子调用顺序协调）、`RunBudget`、权限策略与 `SessionLog`/`ArtifactRef`。拒绝（`Refused`）与执行错误同记 `failed_calls` 并拒绝 Promise；`image()` 兼容标准 MIME 与 `ToolResultContent::Image` 输出为真实图像内容块，不向模型上下文泄露未显式输出/返回的中间数据。

`ScriptLedger` 与 `QuestionLedger` 均标记 `Saved(Never)` 不随 Agent fork 复制，并在 `Shutdown` 区分用户取消与宿主退出中断；进程重开仅恢复记录与产物，将遗留 `running` / `pending` 标记为 `interrupted`，绝不自动重放脚本、子调用或未确认问答。`tool_search` 补齐 `describe` 动作以供 PTC 或模型查询已注册且未禁用的真实定义与 Schema。CLI 新增 `QuestionPrompt` 交互问答面板与 `Work` 中的实时 `run_code` 进度投影。

保持无 OS 沙盒、禁止自动批准与独立 Session/Registry；REST/WS、完整四层参数与 `/goal` 仍未完成。验证与安装数据见当前报告 TASK-028。

## 2026-11-19 · TASK-027 安装与内存（Accepted，性能按实测范围）

用户报告普通CMD无法启动并要求实际后台内存≤50MB。成品/新配置使用用户.ziagent，旧AppData配置兼容，迁移保留用户配置文件；全局/根zi入口指向同一成品。默认安装release优化构建，开发版显式选择；成品检查后原子发布受管入口，避免MSIX虚拟化和debug旁路。

沿已有Tokio/Bevy执行器限制线程数，能力复用宿主，纯同步宿主首次加载才建1线程后备。单一Rig/Stage/Effect/Store、权限与工具集不变，无沙盒/新循环。实际TUI和模型 Read任务的工作集峰值37.319MB、私有17.895MB；该证据不代表所有长会话/外部工具进程合计均≤50MB，完整目标保留未验收。工作集/私有内存、文件/开发缓存分别记录；不得通过修剪工作集或隐藏子进程伪称达标。

## 2026-11-19 · TASK-026 第二批能力（Accepted）

用户直接要求实施设计第二批，覆盖旧等待次序，REST/WS/完整参数/Goal 缺口不因此变成完成。继续原 Rig/Stage/Effect/Store、六入口与 CapabilityProvider；arXiv/web 锁源码提交和归档哈希、独立 Python 依赖环境，办公/媒体调用成熟库/命令，不新建执行器或 PTC。

受管目录为用户 .ziagent/capabilities，避开 Windows MSIX AppData 虚拟化。入口检查成功才原子写 active.json，保留 previous.json；在用连接仍持有原版本目录，重开读取新目录。用户/项目同名配置优先，安装器不覆盖用户 MCP/Skill。这是本地受管安装基础，不冒充全平台自动更新器。

清单通知复用原连接读取定义，Registry 无在途调用才更新；失败保留旧包并反馈。权限不允许更新后完整集合的 Agent 移除对应选择。回收同时移除处理器释放子进程，stderr 独立有界收集。structuredContent 不替代同次图像/资源；媒体完整结果经原 Artifact 保存，客户端只投影文本/附件/URI/引用。位图预览、GUI 写动作及 Office 重算/版面验收分别标记真实状态。

## 2026-11-19 · TASK-025 基础执行合同（Accepted，限本批）

来源：用户最新直接要求“先完成最基础 Runtime，再逐步完善工具”，以及 r005 的统一身份/预算/事件/产物不变量。沿现有 AgentPass/Stage/Effect 扩充 RunState/RunPolicy 与准入，不建新 Agent Loop。一个顶层任务一个 Run；主/子请求共用根 Run 预算，子任务原限制继续执行。用户显式预算保存为会话后续 Run 配置，每个新任务重新计数；Token 只用真实 usage 在下一请求前判断，不作为计费硬上限。

ExecutionRef 以 Session/RuntimeInstance/Operation 定位，增补 run_id、model_turn_id（一次实际请求）、batch_id（一次完整回复的调用组）。Rig 原 turn_index 保持原会话轮次含义，不能借更名冒充产品 Turn。RunState 在派发前保存；恢复未结束 Run 为 interrupted，后续持久交接请求续接原 Run ID 和累计消耗，仅用户新任务重置。RunState 不随 Agent fork 复制；Run 结束等待现有 Handoff/收件工作，普通后台 Job 不强迫 Run 永远活跃。

公共 Failure 与原生报告 code 分开；同一 Writer 在原 SessionLog 追加 schema_version=1 EventEnvelope，sequence 使用原全局 n、允许空隙、after 为独占游标。恢复已结算工具保留原 facts，发 operation.reconciled，不伪装为新执行。ArtifactRef 复用 Store/Files/blobs，按内容哈希去重并在读取时校验；大工具结果附引用，本批不改变模型的原结果正文。CLI 删除私有任务账，读取同一 RunSnapshot。

兼容：旧记录缺可选引用字段继续可读；新 event 记录不保证旧二进制读取。容器沿用当前 v4，新增事件自身版本化；回退以升级前会话副本或新会话配套旧二进制，保留新日志，不通过删除事件伪造兼容。新字段、格式分支和真实消费者一起验证；正式传输版本握手留给下一基础切片。

该决定不声称 REST/WS/CommandService 传输、完整参数/上下文/Goal/监督器已完成，不注册新工具/PTC，不改变公共提示词。下一基础切片先接同一服务的命令幂等、订阅补发与 CLI，再按门禁进入核心工具和 arXiv 等按需能力。

## 2026-11-18 · TASK-022 工程审查整改（Accepted）

沿既有 Registry/Stage/Effect/Inbox 修复可靠性，不新增执行器或沙盒。TaskContract 增加 allow_unbounded_effects（默认 false）；write_scope=["**"] 仅表示工作区路径。无界写副作用还需显式 true、read_scope=[]、write_scope=["**"] 且 forbidden_scope=[]，每级祖先均校验。有限读范围/禁止范围拒绝无法声明有限读资源的工具；read_scope=[] 仍不限制读取，write_scope=[] 仍不允许路径写入。旧任务省略新字段按 false 读取，旧会话不重写；旧任务需无界执行时重新委派明确合同，不能以无沙盒自动升权。

Terminal 最终状态发布与落盘尝试共用锁/完成信号；输出、stdin、reader、停止和持久化错误进入 Job.error，保存失败另有 persistence_error。状态锁损坏停止并失败，IO/句柄锁损坏不继续使用；身份 map 可诊断恢复，损坏句柄只销毁。停止失败最多三次有界尝试，未确认不能报告取消成功。

Terminal/MCP 保留系统运行环境，默认过滤常见凭据变量名；第三方凭据分别经 env_delta/spec.env 显式传入，ZiAgent 自身密钥始终移除。名称过滤不是 OS 隔离，也不覆盖任意命名秘密、用户可读文件或服务。公共/Worker/Profile 正文不变；仅同步真实 Schema/工具描述。

ZIAGENT_DIAGNOSTICS 显式启用本地阶段日志，记录身份、状态和时间，不记录正文/原生帧内容/认证值。SDK Start 是本地事件，不当作收到响应；first_frame 才证明原生帧到达。Worker panic、返回错误、通道失联与正常结束分别呈现。

## 2026-11-18 · TASK-019 扩展边界补充（Accepted，覆盖下文旧工具现状）

用户明确工具优先、PTC 后续，按原 Runtime 架构解耦工具/MCP/插件加载。保持 Rig 的唯一 Stage/Effect/Inbox/Spawner。原生模块复用 Bevy Plugin，HarnessBuilder 组合依赖；新来源实现 CapabilityProvider，MCP/Skill 是适配器。注册、模型可见 Schema、权限/角色、资源协调、执行、结果和会话事实共用，CLI 只读扩展投影。

原注册 API 增加元数据/来源/版本、索引及变化事件；LoadedTools/LoadedCapabilities 与权限分开。每次调用的 Footprint 服务于跨 Agent 原调度和任务范围，不按工具名逐个特判。控制工具的等待不持有文件写资源。动态包显式刷新保护在途调用/名称冲突及旧包。effort 未配置仍省略。

本批沿文件/Launcher/Process 增加 portable-pty/vt100、diffy；采用 Rig-rmcp 必要工具/连接/内容映射和 rmcp，移除未用 Retrieval；按 CometixCode TaskListV2 状态/排序/折叠规则接真实任务板。没有专用展示执行循环。

默认六入口 Read/Write/Edit/Terminal/ToolSearch/Agent，不注册 run_code。完整当前 Schema/Worker/Profile 从实现导出。退出 Runtime 结束终端，重开恢复日志；原生插件当前编译接入，MCP 运行中按需加载，没有任意二进制插件 ABI、自动 Schema 通知或完整 Bot 监督。沿用无沙盒、不新建 MD、不跑全量/四协议、无远端。

以下保留 TASK-010/017 的决定时点，旧四工具/未完成持久终端不代表当前状态。

日期：2026-11-17。状态：Accepted（用户授权内的本批接线）；TASK-017 已获准先实施 v4 模板，数字动效弱化。关联 Z-F001、Z-F002、Z-F003、Z-F004、Z-F005、Z-F007、Z-F026。

## 问题与来源

用户指出 TASK-009 只有固定工具和模型场景，要求实际发消息、由模型决定工具并看到真实结果，明确要求重新检查后端。这覆盖此前“设计选定后才接线”的等待条件，不代表批准某个 Logo。

## 决定

- 在已采用的 Rig ECS/Harness 上显式注册 rust-genai 适配器；模型负责计划，原有 Stage/Effect/工具/会话/取消负责执行。不在客户端或模型适配器再建 Agent 决策循环。
- rust-genai 作为固定版本的必要库依赖；桥接层只映射已有消息、流、工具 ID、原生续接信息和用量。地址、模型、协议与凭据从配置读取，不以模型 ID 后缀猜协议或 effort。
- 新增本地 Session 服务，读取同一 Runtime 的会话、运行中效果和结果供界面展示。CLI 复用 CometixCode 同源输入/布局，移除固定演示场景。UI 不执行工具，不生成成功结果。
- 本批本地 CLI 直接调用同一 Rust Session 服务，优先让用户实际测试。REST/WS 是该服务后续的传输层，尚未实现；不宣称本批已有网络客户端合同。
- 活跃工具面先提供 Read/Write/Edit 的现有可靠原语及 Terminal 的一次性 Direct Exec/Shell；list/search 不再作为聊天常驻入口。持久终端、后台 Job、Agent、ToolSearch、run_code 保持未实现。
- 未配置 effort 时省略；没有确切能力映射的显式值在发送前拒绝，不能静默丢弃或近似映射。本批不以单个所选测试模型外推全档位兼容。
- 配置与会话为本地运行数据；密钥不写入项目、共享报告或命令参数。已采用的旧包/存储标识本批保持兼容，新增产品入口使用 zi/ZiAgent，不盲改历史会话格式。
- 用户最新补充：不再交付另起的固定演示；默认载入项目 README/AGENTS/AGENT/CLAUDE 等现有上下文，可追溯实际路径。无需沙盒，工作区只是默认目录；注册、工具权限和进程取消仍由同一 Runtime 执行。

## 验证与限制

只运行适配/接线相关检查和代表性真实任务，记录实际证据，不重跑底座全量矩阵。必须区分 UI 渲染、真实请求、工具效果、结果续接和会话恢复。回退通过本地 Git revert，运行数据单独保留。本批不推送或发布。

## 2026-11-18 补充：任务结果恢复与幂等交接（TASK-020，Accepted）

用户要求继续下一步。沿现有工具系统补齐恢复可靠性，关联 Z-F004/028/030/031；不改变 Rig/rust-genai/CometixCode 路线，不新增 Agent Loop、消息数据库、沙盒或 MD。

采用保存于 AgentTask 的 Handoff 发件记录、稳定 delivery_id 及原 Incoming/Conversation 收件回执。Handoff 的消息来源带相同 ID，正文/回执分步落盘可核对；只有真实接收记录才算 delivered，丢失接收记录可补投消息，不能重放原工具。父级缺失保留 waiting_parent；旧版已报告记录不批量补发。CLI 的 busy 包含待接收/未整理结束轮次/待交接，避免模型已经返回但协调器尚未运行时提前退出。

任务板按字段合并再校验依赖和完成证据。Bot 快照先解码后 spawn，保存失败保留结果并显式展示，通过空闲 checkpoint 重试，不无限重试；新快照 v1 兼容省略版本的前序格式。没有完整 Bot 监督、跨进程活句柄恢复或独立 Goal 验收器；公共提示正文不变。

## 2026-11-18 补充：统一初始化与执行关联（TASK-023，Accepted）

依据用户最新授权，继续沿已采用 Rig 内核修补：会话独占租约归 HarnessBuilder，先锁/校验主会话，再初始化扩展和恢复 ECS；旧 CLI 锁名保留兼容，客户端删除私有锁。SessionIdentity 用原 SessionLog 保存；ExecutionRef 关联 Session/RuntimeInstance/Agent/Turn/Effect/父 Effect，传给模型、工具、Job 和结果 facts，不新增执行状态机。EffectId 为实例局部，不能单独用来跨重开定位操作。已知保存类型损坏或序列化失败停止并保留原值，未知插件状态原样保留。

Run/Batch/根预算、业务错误码、对外事件服务和 Artifact 统一合同仍未完整实现，本批不造空类型充数。PTC 输入仅评估与最小帧检查，后续 worker 必须桥接现有注册/权限/调度/结果路径；不采用实验第二套 Session、Registry、自动批准或桩结果。保持无沙盒、不新建 MD/依赖、不扩大模型回归或远端操作。
