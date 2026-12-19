# 架构与治理决策记录

根规则：[AGENTS.md](../../AGENTS.md)。ADR 记录有实际影响的架构决策，不为每个微小编辑建立记录。

## 索引

| ID | 决策 | 状态 | 日期 |
|---|---|---|---|
| ADR-001 | [用户配置驱动的 effort 与项目治理基线](ADR-001-user-controlled-effort-and-governance.md) | Accepted | 2026-11-16 |
| ADR-002 | [中文首发与后续语言边界](ADR-002-chinese-first-localization.md) | Accepted | 2026-11-17 |
| ADR-003 | [固定三项源码路线与 Rig 底座采用](ADR-003-rig-source-adoption.md) | Accepted | 2026-11-17 |
| ADR-004 | [采用执行内核与首批 Harness 边界](ADR-004-adopted-harness-foundation.md) | Accepted（限首批） | 2026-11-17 |
| ADR-005 | [CLI/TUI 橙色视觉方向](ADR-005-orange-cli-visual-direction.md) | Accepted（总体方向） | 2026-11-17 |
| ADR-006 | [必要验证与 ZiAgent 工具合同收口](ADR-006-minimal-validation-and-tool-alignment.md) | Accepted（重申既有原则） | 2026-11-17 |
| ADR-007 | [ZiAgent 更名与 CLI 设计优先](ADR-007-ziagent-name-and-cli-design.md) | Accepted（名称/命令/最新模板） | 2026-11-17 |
| ADR-008 | [真实 Runtime 与本地 CLI 接线](ADR-008-live-runtime-cli.md) | Accepted（本批范围） | 2026-11-17 |
| ADR-009 | [ZiAgent 统一命名与公共提示合同](ADR-009-unified-name-and-prompt-contract.md) | Accepted | 2026-11-18 |
| ADR-010 | [远程渠道会话收纳目录与双向收发链路](ADR-010-remote-channel-directory-and-bidirectional-link.md) | Accepted | 2026-12-11 |

下一个可用编号为 ADR-011。本目录只登记实际生效的架构决策记录。

## 状态与内容

状态为 Proposed、Accepted、Rejected、Superseded。只有用户已确认的决定或现有授权内的明确实施选择才能标为 Accepted；不能根据“文档写好了”自行宣布争议架构获批。

新记录至少包含：主题/日期/状态、相关需求、决定来源、背景及约束、备选与取舍、最终决定、影响范围、验证与回退、尚未验证事项。替代旧决定时说明替代关系，并同步规范、长期记忆、需求与相关模块。

性能和可用性结论另需实际环境、任务/模型/预算、证据与限制；ADR 中的设计不等于测试结果。当前选型未知项保留在根记忆中，等到授权对应实验时建立 Proposed 记录。
