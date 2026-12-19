# packages/ziagent_ui_core 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)。

## 职责与依赖边界

`packages/ziagent_ui_core` 是桌面端与手机/平板端共享的纯 Flutter UI 核（仅依赖 `flutter` 与 `ziagent_protocol`，严禁引入平台通道、原生 FFI 或端侧私有状态库）。
- 提供主题解耦的 `ZiUiPalette`、`ZiBotAvatar`、`ZiTraceTimeline`、`ZiEffortSparkleSlider`、`ZiRichMarkdown`（含 `ZiLatexView` 与 `ziTrimMarkdownCache`）、`ZiQuestionCard`、`ZiDiffSummaryCard`、`ZiPendingInputBubble`、`ZiStarOrbitTrack`、`ZiDelegationCard` 与 `ZiHopNumber`。
- **单一真源铁律**：新增跨端复用的展示/交互控件必须先沉淀于本包并通过 `ZiUiPalette` + 回调注入端侧图标/外链/焦点框；端侧禁止另起第二套完整实现（同名桥接文件严格 ≤140 行）。
- 严禁在列表外层包裹 `SelectionArea`，严禁引入 WebView 或 Material 冗余字体依赖。
