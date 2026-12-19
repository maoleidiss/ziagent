# ADR-004 · 采用执行内核与首批 Harness 边界

日期：2026-11-17。状态：Accepted，限 TASK-004 授权内的首批实现选择。关联 Z-F001、Z-F003、Z-F004、Z-F005、Z-F006、Z-F011、Z-F022、Z-F025、Z-F026、Z-F033。

## 来源与约束

用户确认授权实施讨论中的第一批底座。沿 [ADR-003](ADR-003-rig-source-adoption.md) 的固定路线，直接采用所给源码的 Coding Agent 路径。不恢复参考历史，不重建已有基础循环。

## 决定

- 采用 `rig-ecs` 的实际执行内核为 `ziagent-runtime`，保留 Stage、Effect、工具冲突、取消、重试、日志与恢复；不额外叠加 Classic Agent Loop。
- 沿实际依赖建立 `ziagent-core`、`ziagent-io`、`ziagent-derive`、`ziagent-runtime`、`ziagent-memory`、`ziagent-tools`；新增 `ziagent-harness` 仅装配内核、六个 Coding 工具和存储。目录详见[模块索引](../modules/index.md)。
- 会话先用采用的同步 Store/DirStore、JSONL 及投影/恢复。SQLite AsyncStore 不能原样接同步入口，本批不采用，不另建 SQLx 存储。
- 原具体 Provider、默认联网连接、原 TUI/launcher、远程执行、剪贴板、整套附件界面、删除工具、Overlay 与文件监视不进入首批。只保留 read/write 实际依赖的图片读取助手；无 RAG 数据库、语音/图片生成 Provider。
- Connector 必须显式注册适配器。内置 Catalog 是原输入的能力快照，存在模型记录不意味着已经接入模型；不会回落到原 Provider。真实链路后续只接 rust-genai。
- Windows Shell 使用系统 PowerShell、UTF-8 输出和非交互调用；复用 `process-wrap` 的 Job Object 支持，为采用的 Scope/取消入口补齐进程树回收。Unix 路径保留，尚未跨平台验收。
- effort 未配时保持 None；切换或继承不擅自更换其值，不支持时阻止发送。四层配置解析与原生预算映射随模型接入实施。

## 取舍与后果

没有采用整个原宿主和默认插件包：其中界面、reload、身份入口以及独立 CLI 子进程辅助 Agent 不适合本批目标。现成的内核和 Coding 基础保留；完整审批、预算、子代理策略、PTC、REST/WS、CometixCode 后续接同一底座，不因此启动第二套执行器。

中文 CLI 帮助、诊断入口和六个工具说明先落地；采用内核中的部分技术诊断仍为英文。完整产品中文错误映射在模型/客户端接入时继续完成，不能将本批视为中文产品首发。

首批 TASK-004 曾把文件工具限制在工作目录；该限制已由 [ADR-008](ADR-008-live-runtime-cli.md) 的后续用户决定覆盖。当前 Root.confine=false，工作区是默认目录；工具权限、任务资源范围、版本检查和取消仍由 Runtime 执行。Shell 的 cwd 校验不构成操作系统隔离。本记录不宣称已完成完整权限产品、文件租约、发布切换、断电一致性或性能验收。

## 验证与回退

保留采用的有效回归，补充工具闭环、会话重开、权限、参数拒绝、日志和 Windows 进程行为检查。

代码与本记录随本批本地提交保存；回退采用本地 Git revert，不清理用户运行数据，不修改原始两份输入目录。本批没有推送、合并和发布。

进程管理适配参考：[Windows Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)、[process-wrap 源码与 API](https://github.com/watchexec/process-wrap)。具体采用版本固定在 Cargo.lock。
