# ZiAgent 现行需求索引

2026-11-28 工具命名统一与 Windows 工作台导入 · Z-F001/007/010/019/032。彻底移除 `terminal`/`run_code` 别名并统一为 `bash`/`ptc`；单进程（单会话窗口）内存门禁收紧至 `< 20 MB`（十进制 MB）；将 Open Design Windows 工作台界面导入 `crates/ziagent-server/web/` 并接入 `--serve` 静态托管与 `Sec-WebSocket-Protocol` 浏览器鉴权。`Z-F019` 由原型阶段推进至 `implementing`（本地 Web 服务与静态前端已托管，原生桌面宿主壳及移动端远程访问尚待后续实施与实测）。

2026-11-21 TASK-036 · Z-F007/009/025。原生字符标志与悬停动效、会话标题与可滚动头部、公开摘要收纳和活动进度接入同一会话视图。真实终端缺省预算复用 Run 准入及到期链路，显式会话预算优先。

2026-11-21 TASK-035 · Z-F007。正式 CLI 按空会话与交互会话切换布局，小尺寸终端宠物使用半块字符，本地时间与任务用时采用高对比数字，状态栏按窗口宽度排版。

2026-11-21 TASK-033 · Z-F004/005/007/009/010/014/025/028/032/036。正式 `/test` 用临时项目驱动 18 项真实离线核心执行与持久恢复检查。联网/桌面/办公媒体与真实模型组合、共享宿主并发和内存门禁分别验收。

2026-11-21 TASK-032 · Z-F007/009/015/025/028/032/034/036。Bot 配置可被独立宿主同时使用；自测与会话范围接口已接。Web 检索和抓取采用专门的模型调用定义，继续经能力目录和原执行内核。以本批报告记录具体证据，暂不提升整项状态。

2026-11-20 TASK-031 · Z-F007/009。Windows 正式命令、二进制与显示统一为 ziagent/ZiAgent.exe/ZiAgent。应用采用定稿 C2 图标，Terminal 配置和开始菜单接同一安装版。

2026-11-20 TASK-030 · Z-F004/007/009 的终端会话切片。默认新建、显式恢复、同工作区多开和 /new 已接原 Harness/Store。主日志更新驱动本机列表，同一记录保留单写所有权。

2026-11-20 TASK-029 M6 · Z-F007/009/032 已接统一 CommandService、正式 Slash 与同源批处理/REST/WS。回环鉴权、断线游标、持久命令回执经实际本机服务验证。Z-F008/027 进入 implementing，模型切换和持续 Goal 已接原会话，真实跨 Provider 续接及更多恢复场景留待对应验收。

2026-11-20 TASK-029 M5：Plan、Explore、Swarm、Ultrathink、Goal 与三类子代理生命周期已接原 Runtime。定向验证覆盖审批门控、查询限制、实际 Job 证据、重新打开和 Bot 锁兼容。真实模型后端与 REST/WS 的组合验收进入 M6，相关整项保持 implementing。

2026-11-20 TASK-029 M4：上下文压缩与两级可验证撤销/重开已实现并经确定性集成验证；摘要隔离/增量/失败不替换/原文保留/有限溢出自愈接同一Runtime。真实Provider/性能验收留M6，M5/M6未完成，不宣称全部G1/G2。


2026-11-20 TASK-029 M3：已实现八工具正交、base.v2、稳定缓存前缀/项目快照与真实用量投影，并完成相关确定性验证；M4压缩、M5策略/Bot v2、M6统一服务/完整TUI/Release性能未完成，不等于G1/G2全验收。Rust后端体量预算检查由 `scripts/source-budget.py` 维护。


TASK-029 / M1–M2（2026-11-19）：Z-F001/002/003/007/013/025/026/029 相关片段已接入事件驱动、有界资源、本地四协议源码、多模型Catalog和四层参数；CLI模型/effort切换及恢复、图片/签名/缓存载荷有离线证据。模型能力由配置/实际探测证据区分，真实全部档位/缓存/长会话/外部进程内存仍待最终验收，不把M1/M2提升为完整阶段Verified。

TASK-028（2026-11-19）：Z-F007/010/015/025/036 相关切片补齐原规划七常驻入口（含 `run_code`/PTC、`tool_search` `describe`）与按需 `ask_user_question`（仅交互宿主加载），接入统一 Registry/权限/预算/Stage/Store/Artifact 与 CLI 问答/进度呈现。Z-F010 进入 `implementing`（Native/PTC 同核、预算/冲突/权限拒绝与不重放恢复已测；长会话、GUI 复杂流和 REST/WS 仍待后续验收），其余需求整项状态不冒进。

TASK-027（2026-11-19）：Z-F001/007相关切片修复真实终端入口和MSIX路径，优化成品/线程池，保持原模型、提示词和六入口。新增用户性能约束为实际后台内存≤50MB；当前基础TUI真实Read任务峰值37.319MB，外部进程/长会话等仍待验收，不将整项提升Verified。Windows安装与配置使用用户.ziagent，旧配置保留兼容。

TASK-026（2026-11-19）：Z-F007/012/015/024/033/036/037 的第二批相关切片已接入：真实按需arXiv/web/Desktop、办公媒体方法包、组件发现、MCP通知/回收及附件/产物投影。Z-F012/015/024/037进入implementing，仅指本批切片；其余整体状态不冒进。原生仍六入口；PTC/REST/WS/完整参数、全平台更新、Office版面/重算等保留未完成。

TASK-025（2026-11-19）：Z-F001/004/005/007/025/029 增加根 Run 与真实模型/批次关联、共享准入预算、Failure、原 SessionLog 事件游标、Store/blobs 产物引用及完整性读取；必要切片检查通过，整项仍 implementing。Z-F032 统一 REST/WS、完整 Z-F003 等基础缺口先继续收口，再推进工具。新增 arXiv 研究能力归 Z-F015/036 与既有科研定位，已调研成品、尚未接入，不据此升状态或伪造新增常驻工具。

TASK-022 补齐 Z-F004/005/014/025/028/029/030/031/034 相关可靠性与权限边界：子任务无界授权、Terminal/Process 失败可见、Worker 关闭和真实 Handoff 验收。这不代表完整 Goal/Bot/记忆等需求全部完成。

最近整理：2026-11-19。入口：[AGENTS.md](../../AGENTS.md)。本索引承接 Z-F001—Z-F037 需求矩阵与阶段追踪。

## 状态与证据

`proposed / approved / implementing / implemented / verified / shipped / deferred / blocked` 是需求状态。Approved 只表示目标已纳入设计基线，不表示批准立即实现该阶段。P 项保持 Proposed，具体范围在对应阶段确认。

TASK-004 已开始产品底座实现，部分需求标为 implementing；仅首批切片回归通过，完整需求和 G1 尚未验收。开发记忆不代表 Z-F015 产品记忆服务已经完成。Z-F035 是资料项，其 Verified 仅指本地资料存在与校验通过。

`M` 必须目标，`P` 计划候选，`M/P` 表示按平台/范围分阶段。G0—G8 是验收阶段，非交付日期。每次实现后将实际任务、测试、commit/PR 或用户验收证据写入相应模块记忆/报告并链接到本索引；无证据不能升为 Verified。

语言交付顺序是全产品约束：中文首发、英文随后、其他语言以后安排。适用于用户界面、帮助、错误说明和使用文档，稳定代码/协议标识保持英文；见 [ADR-002](../adr/ADR-002-chinese-first-localization.md)。这是相关需求的验收细化，不新增第二套编号，也不表示界面已实现。

TASK-017 最新实现：获准模板已接正式 CLI，数字改轻微色阶淡入；模型名/无标签容量比例/当前任务计量来自同一 Runtime，500K 不是默认值。已接真实 rust-genai、四工具、默认项目上下文、权限/取消与 zi 安装。受影响构建、两个定向检查及一条真实模型 Read 任务通过；完整 effort、可靠实时速度、持久 Terminal、Agent/ToolSearch/run_code、REST/WS 和专用工具 UI 仍缺。仅记录切片进展，不将整项升为 Verified。

TASK-019：六入口和扩展装配、PTY/Job、补丁、Agent 协调/任务板、MCP/Skill/通用能力来源已实施。真实模型链路加载完整 67 个 Desktop 定义，权限/资源/取消/恢复做必要验证；PTC 后续，长期生命周期/插件分发尚未完整验收，不将整项升为 Verified。见[工具合同](../governance/tools.md)。

TASK-020：Z-F004/028/030/031 增加持久 Handoff/幂等收件、任务板字段合并、Bot 快照预校验/可见失败/显式 checkpoint；仍为 implementing，不将单切片升为整项 Verified。

## 需求矩阵

| ID | 需求 | 优先 | 阶段 | 状态 | 最小验收 |
|---|---|---|---|---|---|
| Z-F001 | Rust 单一运行核心，直接裁剪移植并深改 Rig 源码 | M | G1 | implementing | 继承必要运行内核与基础能力、保留相关回归测试；模型—工具—结果闭环且没有第二套 Agent Loop；见[采用决定](../adr/ADR-003-rig-source-adoption.md) |
| Z-F002 | rust-genai 唯一模型链路 | M | G1 | implementing | 至少两类协议的文本、工具、流式状态可回放，无重复 Provider 链路 |
| Z-F003 | 用户可配置的完整 effort 兼容与原生参数映射 | M | G1/G2 | implementing | 四层优先级、未配省略、原生档位/预算、UI/API 一致、不支持值反馈及实际参数可诊断；见[合同](../governance/model-parameters.md) |
| Z-F004 | Session/Run/Turn/Batch/Job 等统一执行身份 | M | G1 | implementing | 正常、失败、中断和恢复可追溯，不盲目重复写入 |
| Z-F005 | 原生工具批次、依赖与资源冲突 | M | G1/G3 | implementing | 逐操作结算、尊重模型计划、冲突被阻止，成功结果不因部分失败丢失 |
| Z-F006 | 本地上下文投影、压缩和缓存友好装配 | M | G1/G4 | implementing | 原始历史保留；90/20 设计可配置，工具配对合法，缓存成本可测 |
| Z-F007 | CometixCode TUI 基础与统一事件呈现 | M | G2 | implementing | 中文首发、ZiAgent/ziagent、应用 C2/终端宠物、模型名/无标签容量比例/任务计量、数字动效及专用工具视图；按切片检查 CMD/PowerShell 启动、中文输入、流式与取消等必要路径；英文随后 |
| Z-F008 | 同一 Session 切换模型 | M | G2 | implementing | 至少两类 Provider 合法续接，私有签名不跨 Provider 伪造，effort 重新校验 |
| Z-F009 | 极简 Slash 与自然语言基础操作 | M | G2/G3 | implementing | 不依赖记忆大量命令即可搜索、编辑、验证与管理会话 |
| Z-F010 | Native/PTC 共用工具执行内核 | M | G3 | implementing | 同一注册、权限、调度和账本，PTC 越权和超预算被拒绝 |
| Z-F011 | 完整 Coding 工作流 | M | G3 | implementing | 在真实仓库完成诊断、修改、测试与交付 |
| Z-F012 | Office/专业文件能力与产物验收 | P | G3/G4 | implementing | 可编辑结果实际打开、渲染、计算或播放；按格式检验 |
| Z-F013 | Goal/Plan/Explore/Swarm/Ultrathink 可组合策略 | M | G3 | approved | 对 Prompt、预算、调度的真实影响可见，尊重用户显式 effort |
| Z-F014 | 动态子代理、隔离任务与权限预算 | M | G3/G4 | implementing | 独立目标、上下文、范围和子预算，取消与结果可追溯 |
| Z-F015 | 产品全局/项目记忆及 Skill/Extension/MCP | M | G4 | implementing | 经验在新会话可检索并用于真实任务；本批 Markdown 开发记忆不算产品实现 |
| Z-F016 | 稳定 Supervisor 与版本化 Worker | M | G1 设计/G4 实现 | approved | 构建候选时 Stable 继续服务，失败可保持/回到旧版 |
| Z-F017 | 自开发与自部署 RSI 工作流 | M | G4/G7 | approved | 自身修改、验证、候选、切换、回退有证据和授权 |
| Z-F018 | ZiAgent 自身 Git、开源发布与 PR 工作流 | M | 全程/G5 开源 | approved | 小提交、必要 CI/审查与发布验收；声明材料由用户另行负责，不要求上游历史恢复 |
| Z-F019 | 独立 Desktop 客户端 | P | G6 | implementing | 与 CLI 访问同一 Session，可靠重连；已导入 Windows Web 工作台并接本机 REST/WS 服务，原生桌面壳待选 |
| Z-F020 | 消息 Gateway | P | G6 | proposed | 至少一个渠道真实验证身份绑定、权限隔离和去重 |
| Z-F021 | 固定模型/预算 Benchmark 与消融 | M | G4/G7 | approved | 可重跑任务、全部成功成本、质量与尾延迟、失败分类和 holdout |
| Z-F022 | 分阶段平台兼容 | M/P | G1/G7 | implementing | Win11 先验收，Linux 次之，macOS 后续；支持范围如实列明 |
| Z-F023 | 持久 Bot 与原生手机控制 | P | G8 | proposed | 本地 Runtime 为执行事实源，多入口与断线恢复，Bot 空闲不持续请求 |
| Z-F024 | 统一更新管理 | P | G4/G7 | implementing | 核心/内置 CLI/Skill/配置版本化，用户自定义内容受保护，失败可回退 |
| Z-F025 | 风险导向的最小必要验证 | M | 全程 | implementing | 按改动选择有价值的继承/新增检查，通过后无新问题即收口，不默认全量/极限回归；关键行为与相关失败边界有真实证据 |
| Z-F026 | 版本化设计、开发记忆与可接手交付 | M | 全程 | implementing | 规范/ADR/需求/阶段与自身 Git 一致；资料边界明确，不要求全量参考源码台账 |
| Z-F027 | `/goal` Session 完成条件与持续执行 | M | G2/G3 | implementing | 正常初始请求、确定性验收、续轮/预算/clear/恢复，不额外默认每轮评估 |
| Z-F028 | Temporary/Session Agent/Bot 生命周期 | M | G3/G4 | implementing | 临时归档、会话身份可恢复、长期 Bot 空闲休眠 |
| Z-F029 | 共用 Harness、独立上下文与预算 | M | G3 | implementing | 共用 Provider/Registry/Permission/Event Store，历史不串线，参数由用户配置 |
| Z-F030 | Agent 消息、共享任务板与 Handoff | M | G3/G4 | implementing | 安全轮次投递、结构化证据、失败/取消/恢复；消息不能替代用户授权 |
| Z-F031 | 共享工作区、文件所有权与版本检查 | M | G3/G4 | implementing | 不同文件可并行，同文件冲突与过期补丁被阻止，不默认 Worktree |
| Z-F032 | 统一 REST + WebSocket 客户端协议 | M | G1/G2 | implementing | 同一业务服务，鉴权、断线重连、序号补发和重复命令处理 |
| Z-F033 | 工具快速路径与分段计时 | M | G1/G4 | implementing | 缓存注册/Schema，内部不经 HTTP 或额外模型重规划，分别计量分派/启动/执行/结算 |
| Z-F034 | Agent Profile 与分层提示词 | M | G3 | implementing | 稳定公共前缀、按需角色/任务上下文、Runtime 强制权限 |
| Z-F035 | 论文资料与设计映射 | M | 设计阶段 | verified | 本地研究索引与映射校验通过 |
| Z-F036 | 精简常驻工具和延迟能力加载 | M | G1/G3 | implementing | 未加载 Schema 不进入模型请求，Agent Desktop 完整能力按需加载 |
| Z-F037 | ast-grep 与内置 CLI 统一更新 | M | G3/G4 | implementing | Win11 启动/功能 smoke、来源校验、候选切换和旧版回退 |

## 本批证据及下一步

TASK-001 建立 Z-F003 的现行参数合同、Z-F025 的治理验证要求与自身 Git 基线。

TASK-002 的语言顺序继续有效。TASK-003 固定 CometixCode/rust-genai/Rig 路线；TASK-004 已在此基础上实施首批切片。

TASK-004 已落地实际 ECS 内核、六个 Coding 工具、同步会话与薄宿主。793 项测试通过，CLI 与模块规范同步。Z-F001/003/004/005/006/011/022/025/026/033 仅记录实施进展。

TASK-005 通过独立 HTTP 6 项、rust-genai 两种协议共 6 项预检；六次 SDK 请求保持模型 ID 不变且未配置时省略 effort。

TASK-007：Gemini、Chat Completions、Responses、Anthropic 各普通/流式往返，共 8 条链路、16 次请求通过，详见[工具合同](../governance/tools.md)。

TASK-008：ZiAgent 设计稿包含三版字符 Logo、启动/工具/模型调用 PNG；名称与 zi 目标入口已确认。

TASK-009：原生终端重设计，独立 UI 原型已编译、运行并截图验证紧凑呈现及必要交互。

后续每次任务以本表编号引用需求；新增需求先检查是否为现有项的验收细化，避免重复编号。P0 数据损坏、越权或密钥泄露阻塞产品发布；性能门槛和实验预算须在具体实验中确认，未测不填 PASS。

TASK-023（2026-11-18）基础切片：Z-F004/014/025/028/029/030/031 相关初始化、会话身份、执行/Job 关联和保存失败路径已收口，必要定向检查通过。
