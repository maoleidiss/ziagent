"""同步 Open Design 最新视觉令牌（三套主题、6 档流光渐变、5 球极光参数）、全部 SVG 图标路径、Home 字标路径与双语文案到 Flutter 桌面端（只读外部设计目录）。"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import shutil

ROOT = Path(__file__).resolve().parent.parent
DESKTOP_DIR = ROOT / "apps" / "desktop"

ASSET_FILES = (
    "ziagent-app.png",
    "c2.webp",
)

# 已彻底移除 MCP 与独立 CLI 前端支持、深思（ultrathink）策略模式，及旧原型 v0.4.x 版本日志；同步时剔除相关图标与词条。
EXCLUDED_I18N_KEYS = {
    "composer.addMode.ultrathink",
    "composer.cmd.ultrathink",
    "composer.cmd.ultrathinkDesc",
    "composer.slashHintUltrathink",
    "composer.addMode.explore",
    "composer.cmd.explore",
    "composer.cmd.exploreDesc",
    "composer.slashHintExplore",
    "composer.addMcp",
    "composer.attachMcpMeta",
    "theme.preset.dark.name",
    "theme.preset.dark.desc",
    "theme.preset.dark.tag",
    "updates.syncCli.label",
    "updates.syncCli.desc",
    "updates.note.v040.title",
    "updates.note.v040.date",
    "updates.note.v040.items",
    "updates.note.v041.title",
    "updates.note.v041.date",
    "updates.note.v041.items",
    "updates.note.v042.title",
    "updates.note.v042.date",
    "updates.note.v042.items",
}
EXCLUDED_ICONS = {"mcp", "mode-ultrathink"}

EXTRA_I18N = {
    "zh-CN": {
        "settings.general.shellTitle": "命令执行环境（Shell）",
        "settings.general.shellDesc": "自动探测系统环境并透明显示；可按需固定默认 Shell",
        "settings.general.shellAuto": "自动探测",
        "general.asyncInput.label": "运行中发送行为",
        "general.asyncInput.desc": "直接插话会把阻塞命令平稳转入后台并让模型立刻响应新消息；排队则等待当前回合结束后再发",
        "general.asyncInput.steer": "直接插话",
        "general.asyncInput.queue": "排队等待",
        "general.outputStyle.label": "输出节奏风格",
        "general.outputStyle.desc": "控制多步骤任务执行时的文字说明频率（推荐「默认模式」；悬停各选项查看详细说明）",
        "general.outputStyle.explanatory": "分步说明",
        "general.outputStyle.explanatoryTip": "按阶段推进时先简要说明思路，再成批执行工具；比静默模式稍多一些节点解释，不会每一步都打断",
        "general.outputStyle.milestone": "默认模式",
        "general.outputStyle.milestoneTip": "偏低频安静执行（默认推荐）：简单任务直出结果；多步骤长任务仅在关键转折处给 1–2 句简短进度提示",
        "general.outputStyle.silent": "全程静默",
        "general.outputStyle.silentTip": "任务执行期间零过程文字，全部工作完成后一次性给出最终答复",
        "general.contentStyle.label": "输出风格",
        "general.contentStyle.desc": "控制回复内容面向（默认「按产品」纯文字讲解；悬停各选项查看详细说明）",
        "general.contentStyle.product": "按产品",
        "general.contentStyle.productTip": "面向不了解技术细节的读者：以纯文字逻辑讲清采用的方案、遇到的问题与解决方法，可辅以无代码味的文字流程，尽量少用代码与术语",
        "general.contentStyle.technical": "按技术",
        "general.contentStyle.technicalTip": "面向专业人士：给出具体项目、文件与实现方法、行号与验证命令等技术细节",
        "composer.placeholderSteer": "运行中可直接插话补充或纠偏…",
        "composer.placeholderQueue": "运行中发送将自动排队等待…",
        "thread.pending.steer": "即将插入",
        "thread.pending.queue": "排队中",
        "thread.pending.recall": "撤回编辑",
        "thread.pending.promote": "立即插话",
        "telemetry.shellTip": "当前命令执行环境",
        "context.cat.conversation": "对话上下文",
        "context.compactingBtn": "正在压缩...",
        "context.autoNoticeOnPct": "上下文将在 {pct}% 时自动压缩。",
        "general.workspace.change": "更改路径",
        "general.workspace.reset": "恢复按日默认",
        "general.workspace.dailyDesc": "默认按日期分目录。打开项目或新建会话不会更改这里的设置。",
        "models.default.pickerTitle": "选择默认模型",
        "models.default.pickerHint": "点击或右键展开供应商与模型",
        "models.default.noModels": "该供应商暂无已映射模型",
        "models.image.label": "生图模型（1 对 1 路由）",
        "models.image.desc": "专用于生成或编辑图片的独立模型（未配置时不占用默认对话模型）",
        "models.image.unset": "未配置",
        "models.image.pickerTitle": "选择生图模型",
        "models.image.clear": "清除",
        "models.image.savedToast": "已设置生图模型：{model}",
        "models.image.clearedToast": "已清除独立生图模型",
        "models.provider.protocolLabel": "接口协议",
        "models.provider.protocolAuto": "自动匹配",
        "models.provider.protocolAutoMatching": "匹配中...",
        "models.provider.protocolAutoHint": "可自动实测上游支持的协议（多协议默认选用 OpenAI Chat）",
        "models.provider.protocolAutoMatchedSingle": "自动匹配：支持 {proto}",
        "models.provider.protocolAutoMatchedMulti": "自动匹配：支持 {all}（已默认 {picked}）",
        "models.provider.protocolAutoNeedUrl": "请先填写服务地址，再自动匹配协议",
        "models.provider.protocolAutoToast": "已自动匹配协议：{proto}",
        "models.provider.protocolSuggested": "已按链接自动推荐协议，可随时手动切换",
        "models.provider.apiKeyStoredHint": "已配置密钥（{hint}），留空保存将保留原密钥",
        "models.provider.apiKeyEnvHint": "使用环境变量凭据（{hint}），填入新密钥可覆写为本机私有密钥",
        "models.provider.unconfiguredNotice": "尚未配置模型供应商，请点击左侧「+」添加并拉取可用模型。",
        "models.provider.enableLabel": "启用该供应商",
        "models.provider.enableHint": "启用后，该供应商的模型会出现在模型选择器中。",
        "models.provider.disableHint": "已停用：该供应商的模型已从选择器隐藏，配置与密钥保留，可随时重新启用。",
        "models.provider.enabledTag": "已启用",
        "models.provider.disabledTag": "已停用",
        "models.item.invalidNumber": "上下文长度与输出上限须为大于 0 的整数（支持 200K / 1M）",
        "models.item.followsGlobal": "沿用全局 ({limit})",
        "models.item.perModelTag": "独立",
        "models.compact.groupTitle": "上下文与压缩策略",
        "models.compact.savedToast": "全局压缩策略已保存（{summary}% / 保留 {keep}%）",
        "models.compact.summaryLabel": "自动摘要压缩阈值",
        "models.compact.summaryDesc": "上下文用量达到窗口的这个比例时，自动摘要较早的对话（60%–100%）",
        "models.compact.keepLabel": "保留最近上下文比例",
        "models.compact.keepDesc": "摘要后给模型保留近期原文的目标窗口占比（1%–40%）。越高保留越多，也越快再次压缩；不删除本地历史。",
        "models.contextLimit.globalLabel": "全局默认上下文窗口",
        "models.contextLimit.globalDescDefault": "当前全局默认：{limit}（作为兜底默认值；若在下方供应商中为单模型独立配置了上下文长度，则以单模型配置为准）",
        "models.contextLimit.globalDescModel": "当前全局默认：{limit} · 当前模型「{model}」已独立配置为 {modelLimit}（单模型优先级更高）",
        "models.contextLimit.globalDescSession": "当前全局默认：{limit} · 当前会话已通过 /context limit 单独覆写为 {overrideLimit}",
        "general.enterAction.label": "Enter 键行为",
        "general.enterAction.descSend": "当前按 Enter 直接发送；Ctrl+Enter、Shift+Enter、Ctrl+Shift+Enter 均换行",
        "general.enterAction.descNewline": "当前按 Enter 插入换行（同时 Shift+Enter / Ctrl+Enter 均可换行）",
        "general.enterAction.send": "直接发送",
        "general.enterAction.newline": "换行",
        "general.send.ctrlShiftEnter": "Ctrl + Shift + Enter",
        "general.send.descEnter": "Enter 直接发送；Ctrl+Enter、Shift+Enter、Ctrl+Shift+Enter 均执行换行",
        "general.send.descCtrlEnter": "Ctrl + Enter 发送；Enter、Shift+Enter、Ctrl+Shift+Enter 执行换行",
        "general.send.descCtrlShiftEnter": "Ctrl + Shift + Enter 发送；Enter、Shift+Enter、Ctrl+Enter 执行换行",
        "models.contextLimit.clearSessionOverride": "清除会话覆写",
        "models.contextLimit.savedToast": "全局默认上下文窗口已保存为 {limit}",
        "models.contextLimit.placeholder": "输入 token 数",
        "models.contextLimit.apply": "应用",
        "models.contextLimit.invalid": "请输入大于 0 的整数 token 上限（如 256000）",
        "sidebar.newProject": "创建新项目",
        "sidebar.groupByTimeProject": "按时间项目分组",
        "sidebar.groupByProjectTime": "按项目和时间分组",
        "sidebar.section.time": "按时间",
        "sidebar.section.project": "按项目",
        "sidebar.section.noProjects": "暂无项目会话 · 点击上方 + 新建",
        "sidebar.menu.branch": "创建分支",
        "sidebar.menu.pin": "置顶",
        "sidebar.menu.unpin": "取消置顶",
        "sidebar.group.pinned": "置顶",
        "sidebar.branchedToast": "已创建分支「{title}」",
        "sidebar.bottom.settings": "设置",
        "sidebar.bottom.usage": "模型用量",
        "sidebar.bottom.schedules": "定时任务",
        "sidebar.bottom.connections": "连接状态",
        "sidebar.newSessionInProject": "在此项目中新建会话",
        "project.modal.titleCreate": "新建或打开本地项目",
        "project.modal.subtitle": "快速初始化本地工作区或打开已有代码目录，并自动切换进入项目",
        "project.modal.tabCreate": "新建本地项目",
        "project.modal.tabOpen": "打开已有文件夹",
        "project.modal.nameLabel": "项目名称",
        "project.modal.namePlaceholder": "例如：my-ai-app",
        "project.modal.parentLabel": "存放位置",
        "project.modal.browse": "浏览...",
        "project.modal.pathPreview": "项目完整路径",
        "project.modal.existsWarn": "目标目录已存在，将直接打开并复用该目录",
        "project.modal.readyNew": "将自动创建新目录",
        "project.modal.optionsLabel": "初始化选项",
        "project.modal.initGit": "初始化 Git 仓库 (git init)",
        "project.modal.initAgentsMd": "生成 AGENTS.md 工程规范模板",
        "project.modal.folderLabel": "本地项目文件夹",
        "project.modal.folderPlaceholder": "输入或选择已有本地目录路径",
        "project.modal.recentTitle": "最近项目",
        "project.modal.probeTitle": "目录环境探测",
        "project.modal.probeMissing": "目录不存在，请检查路径",
        "project.modal.probeSessions": "含 {n} 条本地历史会话",
        "project.modal.probeGit": "Git 仓库",
        "project.modal.submitCreate": "创建并进入项目",
        "project.modal.submitOpen": "打开并进入项目",
        "project.modal.cancel": "取消",
        "project.modal.invalidName": "项目名称不能为空，且不能包含 \\ / : * ? \" < > |",
        "composer.slashCombineHint": "可连续叠加多个 /命令（如 /goal /plan /swarm）",
        "composer.cmd.goal": "目标驱动",
        "composer.cmd.goalDesc": "/goal",
        "composer.slashHintGoal": "设定长期目标并自动推进与证据验收（支持 max:N 与多轮续跑）",
        "composer.cmd.planMode": "只读计划",
        "composer.cmd.planModeDesc": "/plan",
        "composer.slashHintPlanMode": "先调研并直接输出 Markdown 方案（只读，禁止修改项目文件）",
        "composer.cmd.swarm": "代理",
        "composer.addMode.swarm": "代理",
        "composer.cmd.swarmDesc": "/swarm",
        "composer.slashHintSwarm": "开启团队式多代理委派与共享任务板（支持 on/off）",
        "composer.cmd.normal": "普通模式",
        "composer.cmd.normalDesc": "/normal",
        "composer.slashHintNormal": "清除策略叠加，恢复正常自主执行",
        "composer.cmd.todo": "分阶段清单",
        "composer.cmd.todoDesc": "/todo",
        "composer.slashHintTodo": "先制定分阶段 To-Do List 再执行（支持 show/require/off/clear）",
        "composer.cmd.effort": "思考强度",
        "composer.cmd.effortDesc": "/effort",
        "composer.slashHintEffort": "查看或设定思考强度（如 low/high/max/unset/budget:N）",
        "composer.cmd.model": "切换模型",
        "composer.cmd.modelDesc": "/model",
        "composer.slashHintModel": "查看目录、切换模型或 /model probe 探测模型 ID",
        "composer.cmd.compact": "上下文压缩",
        "composer.cmd.compactDesc": "/compact",
        "composer.slashHintCompact": "触发摘要压缩或设置自动压缩策略（auto on/off · threshold）",
        "composer.cmd.uncompact": "撤销压缩",
        "composer.cmd.uncompactDesc": "/uncompact",
        "composer.slashHintUncompact": "恢复最近一次上下文压缩前的对话视图",
        "composer.cmd.context": "上下文诊断",
        "composer.cmd.contextDesc": "/context",
        "composer.slashHintContext": "查看上下文快照、tree 历史树、refresh 或 limit 200K",
        "composer.cmd.agents": "子代理状态",
        "composer.cmd.agentsDesc": "/agents",
        "composer.slashHintAgents": "查看活动/归档子代理或 /agents limit N 设置并发上限",
        "composer.cmd.bots": "持久 Bot",
        "composer.cmd.botsDesc": "/bots",
        "composer.slashHintBots": "查看项目与全局持久化 Bot 配置",
        "composer.cmd.evolve": "自进化账本",
        "composer.cmd.evolveDesc": "/evolve",
        "composer.slashHintEvolve": "查看经验账本（status）、先规划进化（plan）或跑 20 题评测（bench）",
        "composer.cmd.memory": "项目知识",
        "composer.cmd.memoryDesc": "/memory",
        "composer.slashHintMemory": "检索、待审、批准或撤回跨会话项目知识",
        "composer.cmd.help": "命令帮助",
        "composer.cmd.helpDesc": "/help",
        "composer.slashHintHelp": "查看所有斜杠命令与可组合示例",
        "composer.addMode.plan": "计划",
        "composer.addMode.goal": "目标",
        "theme.preset.pureWhite.name": "极简纯白",
        "theme.preset.pureWhite.desc": "纯净零暖调雪白画布与中性石纹发丝线，克制通透、聚焦阅读与编码",
        "theme.preset.pureWhite.tag": "极简浅色",
        "theme.preset.deepBlue.name": "极客深蓝",
        "theme.preset.deepBlue.desc": "纯粹冷调深蓝黑曜磨砂玻璃与银白、冰蓝微高光点缀，无暖色杂质，深邃干练",
        "theme.preset.deepBlue.tag": "极客暗黑",
        "theme.preset.pureBlack.name": "纯粹曜黑",
        "theme.preset.pureBlack.desc": "零蓝偏纯正无彩色深黑墨砚与冷银高光，极简沉浸、夜间零眩光",
        "theme.preset.pureBlack.tag": "纯黑无偏",
        "settings.nav.usage": "模型用量",
        "settings.nav.schedules": "定时任务",
        "theme.frost.desktopBackdrop.label": "壁纸透映强度",
        "theme.frost.desktopBackdrop.desc": "仅控制左侧边栏与顶部栏叠加真实 Windows 壁纸投影的强度（默认 0% 关闭且不抓取壁纸，零额外开销）",
        "theme.desktopReflection.group": "桌面透映",
        "theme.desktopReflection.desc": "把当前桌面壁纸以低清投影叠到左侧边栏与顶部栏下方，营造窗外有景的通透感（与背板高斯模糊相互独立）",

    },
    "en": {
        "settings.general.shellTitle": "Command Shell Environment",
        "settings.general.shellDesc": "Auto-detected from host environment; override default shell anytime",
        "settings.general.shellAuto": "Auto Detect",
        "general.asyncInput.label": "When Sending While Busy",
        "general.asyncInput.desc": "Direct insert backgrounds blocking commands and yields smoothly so the model replies right away; Queue waits for the current turn to finish",
        "general.asyncInput.steer": "Direct insert",
        "general.asyncInput.queue": "Queue",
        "general.outputStyle.label": "Output Rhythm Style",
        "general.outputStyle.desc": "Controls how often the model narrates progress during multi-step tasks (Default recommended; hover each option for details)",
        "general.outputStyle.explanatory": "Step-by-step",
        "general.outputStyle.explanatoryTip": "Briefly explains your plan between tool batches without interrupting every individual call",
        "general.outputStyle.milestone": "Default",
        "general.outputStyle.milestoneTip": "Mostly quiet (recommended): replies directly on short tasks and gives only 1–2 brief progress cues at major turning points",
        "general.outputStyle.silent": "Silent",
        "general.outputStyle.silentTip": "No mid-turn updates at all — delivers only the final answer once all work is done",
        "general.contentStyle.label": "Output Style",
        "general.contentStyle.desc": "Controls who the reply content is written for (Product plain-prose default; hover each option for details)",
        "general.contentStyle.product": "Product",
        "general.contentStyle.productTip": "For non-technical readers: plain-prose logic covering the chosen approach, problems hit and how they were solved, with optional word-only step flows and minimal code/jargon",
        "general.contentStyle.technical": "Technical",
        "general.contentStyle.technicalTip": "For professionals: concrete project/files, implementation method, line numbers and verification commands",
        "composer.placeholderSteer": "Send anytime to steer or clarify mid-run…",
        "composer.placeholderQueue": "Send to queue for the next turn…",
        "thread.pending.steer": "Inserting",
        "thread.pending.queue": "Queued",
        "thread.pending.recall": "Recall",
        "thread.pending.promote": "Insert now",
        "telemetry.shellTip": "Active command shell environment",
        "context.cat.conversation": "Conversation",
        "context.compactingBtn": "Compacting...",
        "context.autoNoticeOnPct": "Context auto-compacts at {pct}%.",
        "general.workspace.change": "Change path",
        "general.workspace.reset": "Reset daily default",
        "general.workspace.dailyDesc": "The default uses a dated folder. Opening a project does not change it.",
        "models.default.pickerTitle": "Select Default Model",
        "models.default.pickerHint": "Click or right-click to choose provider & model",
        "models.default.noModels": "No mapped models for this provider",
        "models.image.label": "Image Generation Model",
        "models.image.desc": "Dedicated 1-to-1 model for image generation and editing",
        "models.image.unset": "Not configured",
        "models.image.pickerTitle": "Select Image Model",
        "models.image.clear": "Clear",
        "models.image.savedToast": "Image model set to {model}",
        "models.image.clearedToast": "Cleared dedicated image model",
        "models.provider.protocolLabel": "Protocol",
        "models.provider.protocolAuto": "Auto Match",
        "models.provider.protocolAutoMatching": "Matching...",
        "models.provider.protocolAutoHint": "Auto-detects supported upstream protocols (defaults to OpenAI Chat)",
        "models.provider.protocolAutoMatchedSingle": "Auto-matched: {proto}",
        "models.provider.protocolAutoMatchedMulti": "Auto-matched: {all} (defaulted to {picked})",
        "models.provider.protocolAutoNeedUrl": "Enter a Base URL before auto-matching",
        "models.provider.protocolAutoToast": "Matched protocol: {proto}",
        "models.provider.protocolSuggested": "Protocol suggested from URL; switch anytime",
        "models.provider.apiKeyStoredHint": "Key stored ({hint}); leave blank to preserve",
        "models.provider.apiKeyEnvHint": "Using env credential ({hint}); enter a key to override",
        "models.provider.unconfiguredNotice": "No model provider configured yet. Click \"+\" on the left to add one.",
        "models.provider.enableLabel": "Enable provider",
        "models.provider.enableHint": "When enabled, this provider's models appear in the model picker.",
        "models.provider.disableHint": "Disabled: its models are hidden from the picker; config and keys are kept and you can re-enable anytime.",
        "models.provider.enabledTag": "Enabled",
        "models.provider.disabledTag": "Disabled",
        "models.item.invalidNumber": "Context length and max output must be positive integers (e.g. 200K / 1M)",
        "models.item.followsGlobal": "Global ({limit})",
        "models.item.perModelTag": "Custom",
        "models.compact.groupTitle": "Context & Compaction",
        "models.compact.savedToast": "Saved global compaction policy ({summary}% / keep {keep}%)",
        "models.compact.summaryLabel": "Auto-Summary Threshold",
        "models.compact.summaryDesc": "Summarize older turns when context usage reaches this share of the window (60%–100%).",
        "models.compact.keepLabel": "Recent Context Retained",
        "models.compact.keepDesc": "Target share for recent verbatim turns after summarizing (1%–40%). Higher keeps more but fills the window sooner. Local history is unchanged.",
        "models.contextLimit.globalLabel": "Global Default Context Window",
        "models.contextLimit.globalDescDefault": "Global default: {limit} (fallback; per-model Context Length in Model Providers takes higher priority)",
        "models.contextLimit.globalDescModel": "Global default: {limit} · Active model \"{model}\" overrides with {modelLimit} (per-model priority)",
        "models.contextLimit.globalDescSession": "Global default: {limit} · Active session overrides via /context limit: {overrideLimit}",
        "general.enterAction.label": "Enter Key Behavior",
        "general.enterAction.descSend": "Enter sends directly; Ctrl+Enter, Shift+Enter, and Ctrl+Shift+Enter insert a new line",
        "general.enterAction.descNewline": "Enter inserts a new line (alongside Shift+Enter / Ctrl+Enter)",
        "general.enterAction.send": "Send",
        "general.enterAction.newline": "New line",
        "general.send.ctrlShiftEnter": "Ctrl + Shift + Enter",
        "general.send.descEnter": "Enter sends; Ctrl+Enter, Shift+Enter, and Ctrl+Shift+Enter insert a new line",
        "general.send.descCtrlEnter": "Ctrl + Enter sends; Enter, Shift+Enter, and Ctrl+Shift+Enter insert a new line",
        "general.send.descCtrlShiftEnter": "Ctrl + Shift + Enter sends; Enter, Shift+Enter, and Ctrl+Enter insert a new line",
        "models.contextLimit.clearSessionOverride": "Clear Override",
        "models.contextLimit.savedToast": "Saved global default context window: {limit}",
        "models.contextLimit.placeholder": "Token count",
        "models.contextLimit.apply": "Apply",
        "models.contextLimit.invalid": "Enter a positive integer token limit (e.g. 256000)",
        "sidebar.newProject": "Create New Project",
        "sidebar.groupByTimeProject": "Time then project",
        "sidebar.groupByProjectTime": "Project then time",
        "sidebar.section.time": "By Time",
        "sidebar.section.project": "By Project",
        "sidebar.section.noProjects": "No project sessions · Click + above",
        "sidebar.menu.branch": "Branch Session",
        "sidebar.menu.pin": "Pin",
        "sidebar.menu.unpin": "Unpin",
        "sidebar.group.pinned": "Pinned",
        "sidebar.branchedToast": "Created branch \"{title}\"",
        "sidebar.bottom.settings": "Settings",
        "sidebar.bottom.usage": "Model Usage",
        "sidebar.bottom.schedules": "Schedules",
        "sidebar.bottom.connections": "Connections",
        "sidebar.newSessionInProject": "New session in this project",
        "project.modal.titleCreate": "New or Open Local Project",
        "project.modal.subtitle": "Create a local workspace or open an existing folder and switch right in",
        "project.modal.tabCreate": "New Local Project",
        "project.modal.tabOpen": "Open Existing Folder",
        "project.modal.nameLabel": "Project Name",
        "project.modal.namePlaceholder": "e.g. my-ai-app",
        "project.modal.parentLabel": "Location",
        "project.modal.browse": "Browse...",
        "project.modal.pathPreview": "Target Path",
        "project.modal.existsWarn": "Directory already exists; it will be opened directly",
        "project.modal.readyNew": "New directory will be created",
        "project.modal.optionsLabel": "Initialization",
        "project.modal.initGit": "Initialize Git repository (git init)",
        "project.modal.initAgentsMd": "Create starter AGENTS.md",
        "project.modal.folderLabel": "Project Folder",
        "project.modal.folderPlaceholder": "Enter or pick an existing directory",
        "project.modal.recentTitle": "Recent Workspaces",
        "project.modal.probeTitle": "Workspace Inspection",
        "project.modal.probeMissing": "Directory does not exist",
        "project.modal.probeSessions": "{n} saved session(s)",
        "project.modal.probeGit": "Git Repo",
        "project.modal.submitCreate": "Create & Open",
        "project.modal.submitOpen": "Open Project",
        "project.modal.cancel": "Cancel",
        "project.modal.invalidName": "Project name cannot be empty or contain \\ / : * ? \" < > |",
        "composer.slashCombineHint": "Stack multiple /commands together (e.g. /goal /plan /swarm)",
        "composer.cmd.goal": "Goal loop",
        "composer.cmd.goalDesc": "/goal",
        "composer.slashHintGoal": "Set a long-horizon goal with automated evidence verification (max:N)",
        "composer.cmd.planMode": "Plan mode",
        "composer.cmd.planModeDesc": "/plan",
        "composer.slashHintPlanMode": "Read-only research & stream an actionable Markdown plan directly without editing files",
        "composer.cmd.swarm": "Agents",
        "composer.addMode.swarm": "Agents",
        "composer.cmd.swarmDesc": "/swarm",
        "composer.slashHintSwarm": "Team-style parallel delegation with shared task board (on/off)",
        "composer.cmd.normal": "Normal mode",
        "composer.cmd.normalDesc": "/normal",
        "composer.slashHintNormal": "Clear stacked strategies and return to default execution",
        "composer.cmd.todo": "Phased To-Do List",
        "composer.cmd.todoDesc": "/todo",
        "composer.slashHintTodo": "Draft phased To-Do List before editing (show/require/off/clear)",
        "composer.cmd.effort": "Reasoning effort",
        "composer.cmd.effortDesc": "/effort",
        "composer.slashHintEffort": "View or set effort level (low/high/max/unset/budget:N, combinable with modes)",
        "composer.cmd.model": "Switch model",
        "composer.cmd.modelDesc": "/model",
        "composer.slashHintModel": "View catalog, switch model, or /model probe",
        "composer.cmd.compact": "Compact context",
        "composer.cmd.compactDesc": "/compact",
        "composer.slashHintCompact": "Summarize history or configure auto-compaction (auto on/off · threshold)",
        "composer.cmd.uncompact": "Undo compaction",
        "composer.cmd.uncompactDesc": "/uncompact",
        "composer.slashHintUncompact": "Restore conversation before the latest compaction",
        "composer.cmd.context": "Context info",
        "composer.cmd.contextDesc": "/context",
        "composer.slashHintContext": "View context summary, tree, refresh, or limit 200K",
        "composer.cmd.agents": "Subagents",
        "composer.cmd.agentsDesc": "/agents",
        "composer.slashHintAgents": "Inspect active/archived subagents or /agents limit N",
        "composer.cmd.bots": "Persistent Bots",
        "composer.cmd.botsDesc": "/bots",
        "composer.slashHintBots": "List project & global persistent Bots",
        "composer.cmd.evolve": "Self-evolution",
        "composer.cmd.evolveDesc": "/evolve",
        "composer.slashHintEvolve": "Inspect experience ledger (status), plan evolution, or run bench",
        "composer.cmd.memory": "Project memory",
        "composer.cmd.memoryDesc": "/memory",
        "composer.slashHintMemory": "Search, review pending, approve, or revoke cross-session memory",
        "composer.cmd.help": "Command help",
        "composer.cmd.helpDesc": "/help",
        "composer.slashHintHelp": "Show all slash commands and combinable examples",
        "composer.addMode.plan": "Plan",
        "composer.addMode.goal": "Goal",
        "theme.preset.pureWhite.name": "Pure White",
        "theme.preset.pureWhite.desc": "Crisp snow-white canvas with neutral stone hairlines and zero warm cast for focused reading",
        "theme.preset.pureWhite.tag": "Pure Light",
        "theme.preset.deepBlue.name": "Deep Blue",
        "theme.preset.deepBlue.desc": "Cool obsidian slate frosted glass accented with silver-white and ice-blue micro-highlights",
        "theme.preset.deepBlue.tag": "Cool Dark",
        "theme.preset.pureBlack.name": "Pure Obsidian",
        "theme.preset.pureBlack.desc": "Zero-blue-cast true achromatic obsidian surfaces with crisp monochrome silver highlights",
        "theme.preset.pureBlack.tag": "Pure Black",
        "settings.nav.usage": "Usage",
        "settings.nav.schedules": "Schedules",
        "theme.frost.desktopBackdrop.label": "Wallpaper reflection strength",
        "theme.frost.desktopBackdrop.desc": "Only controls how strongly the real Windows wallpaper is projected behind the sidebar and top bar (0% off, no capture, zero overhead)",
        "theme.desktopReflection.group": "Desktop reflection",
        "theme.desktopReflection.desc": "Projects the current wallpaper at low resolution behind the sidebar and top bar (independent of backdrop blur)",

    },
}

OVERRIDE_I18N = {
    "zh-CN": {
        "context.compactBtn": "立即压缩上下文",
        "general.send.modifier": "Ctrl + Enter",
        "general.trace.label": "模型思考内容默认显示",
        "general.trace.desc": "默认在思考结束后自动收纳（进行中或完成后均可手动点击展开）；可选始终展开",
        "general.trace.collapse": "自动收纳",
        "general.trace.expand": "始终展开",
        "general.steps.label": "步骤视图偏好",
        "general.steps.desc": "精简模式下，在模型输出结论或任务完成后自动将调用步骤收纳为单行摘要；可选始终展开",
        "general.steps.compact": "精简分段",
        "general.steps.expand": "默认展开",
        "general.group.bars": "界面状态栏与布局",
        "general.bars.sidebarTitle": "左下角快捷状态",
        "general.bars.sidebarDesc": "开关显示项，并可在此或左下角直接拖拽调整图标顺序",
        "general.bars.bottomTitle": "输入栏底部状态行",
        "general.bars.bottomDesc": "控制工作目录、压缩次数、总Token、缓存命中、生成速率、运行耗时与本次会话费用；可拖到左/右区并在区内排序。点击工作目录选择新对话的开启目录。",
        "general.bars.item.workdir": "工作目录",
        "general.bars.item.compactions": "压缩次数",
        "general.bars.item.tokens": "总Token",
        "general.bars.item.cache": "缓存命中",
        "general.bars.item.speed": "生成速率",
        "general.bars.item.elapsed": "运行耗时",
        "general.bars.item.cost": "本次会话费用",
        "general.bars.leftZone": "左区",
        "general.bars.rightZone": "右区",
        "general.bars.elapsedAlways": "运行耗时一直显示",
        "general.bars.elapsedAlwaysDesc": "不忙时也保留显示最近一次运行耗时；关闭时仅在运行中显示",
        "telemetry.workdirTooltip": "工作目录：{dir}（点击在所选目录新建对话）",
        "telemetry.workdirPicked": "已设为新对话工作目录：{dir}",
        "general.bars.reset": "恢复默认",
        "theme.subtitle": "提供「晨曦晕彩」「清霜冰蓝」「极简纯白」「极客深蓝」「纯粹曜黑」五套主题预设，覆盖明暗场景一键切换。",
        "theme.group.frost": "应用玻璃与背板",
        "theme.frost.desc": "玻璃填充决定面板磨砂层的透光程度；背板高斯模糊与饱和度作用于全窗极光背景，拖动滑条即时预览。",
        "theme.frost.opacity.label": "玻璃填充不透明度",
        "theme.frost.opacity.desc": "面板磨砂填充的不透明度：越低越通透、越能看到背板色彩",
        "theme.frost.blur.label": "背板高斯模糊",
        "theme.frost.blur.desc": "全窗极光背板的真实高斯模糊半径，同时作用于侧栏与顶栏的壁纸投影",
        "theme.frost.saturation.label": "背板饱和度",
        "theme.frost.saturation.desc": "全窗极光背板的色彩鲜活度：80% 近灰、200% 最鲜活",
        "general.notify.label": "任务完成时系统通知",
        "general.notify.desc": "窗口位于后台或最小化时通过系统通知提醒任务结束",
        "sidebar.menu.copyIds": "复制会话 ID",
        "sidebar.copiedIdsToast": "已复制会话 ID：{ids}",
        "preview.action.diff": "行级对比视图",
        "preview.action.preview": "高保真预览",
        "preview.action.edit": "编辑源码",
        "preview.action.runHtml": "运行网页",
        "preview.action.revealFolder": "打开文件所在位置",
        "preview.action.reload": "从磁盘重载",
        "preview.action.copy": "复制全部内容",
        "preview.action.save": "保存 (Ctrl+S)",
        "preview.action.prevPage": "上一页",
        "preview.action.nextPage": "下一页",
        "preview.action.pdfText": "提取文本视图",
        "preview.action.pdfPage": "页面图像视图",
        "preview.action.openExternal": "使用默认应用打开",
        "preview.action.openHtml": "打开本地 HTML",
        "preview.action.openBrowser": "在系统默认浏览器中打开",
        "updates.subtitle": "管理桌面客户端版本与更新通道。",
        "theme.preset.ice.name": "青霜冰蓝",
        "updates.note.v0447.title": "v0.44.7 · 会话历史与压缩回看 (Git: 8b5abbe)",
        "updates.note.v0447.date": "2026-12-19",
        "updates.note.v0447.items": "清理空会话，修复跨工作区历史丢失与重启后压缩记录无法展开的问题。",
        "updates.note.v0444.title": "v0.44.4 · 子代理和预览 (Git: dbfe094)",
        "updates.note.v0444.date": "2026-12-19",
        "updates.note.v0444.items": "子代理独立呈现，并改进预览稳定性。",
        "guide.welcome": "欢迎使用 ZiAgent · 接入第一个模型",
        "guide.connect": "1  填写供应商名称、接口地址和 API 密钥，然后保存。请使用服务商提供的 API 地址，不是聊天网页。",
        "guide.choose": "2  获取模型列表并添加一个模型，或手动填写模型 ID。然后在下方选择默认模型。",
        "guide.task": "3  回到对话，选择工作目录，试着说“只读查看这个项目，告诉我如何启动”。以后可在设置 → 模型中修改。",
        "guide.skip": "跳过，稍后配置",
        "guide.start": "开始对话",
        "updates.note.v0470.title": "v0.47.0 · 长会话历史与任务续接 (Git: 1f80f2b)",
        "updates.note.v0470.date": "2026-12-20",
        "updates.note.v0470.items": "长会话上翻不再被流式刷新截断；反复压缩后仍能回看早期输入和回复，长消息可打开全文。|分开设置摘要触发与原文保留比例，更新策略后清理旧预摘要。|历史会话点击立即选中，减少重复索引写入，完善新电脑安装提示。",
        "updates.note.v0460.title": "v0.46.0 · 模型接入与稳定性 (Git: 2f748a4)",
        "updates.note.v0460.date": "2026-12-20",
        "updates.note.v0460.items": "首次启动可直接配置模型，也可跳过。安装和卸载保留工作区。|修复并行任务覆盖计划、连续断流重试和多窗口过期订阅。|网页预览超时可改用浏览器，手机返回前台补齐当前会话。",
        "updates.note.v0450.title": "v0.45.0 · 委托、流式响应与重连 (Git: 37600e5)",
        "updates.note.v0450.date": "2026-12-20",
        "updates.note.v0450.items": "分片单独报告失败，保留成功结果；修复跨块流式解析和缓存参数兼容。|手机重连恢复订阅，桌面大图预览限制解码尺寸。",
        "updates.note.v0446.title": "v0.44.6 · 连发「继续」也能保留具体要求 (Git: 6a165cd)",
        "updates.note.v0446.date": "2026-12-19",
        "updates.note.v0446.items": "长对话压缩时，连发的纯「继续」只占一个摘录位置，给具体要求留出空间。取消、改口和新增限制仍单独记录。|旧摘录如果只剩三条续跑短语，下次压缩时会核对原消息，尝试找回同一分支的要求。不会改写聊天记录。",
        "updates.note.v0445.title": "v0.44.5 · 关掉的独立窗口不再重启复活 (Git: 4e54277)",
        "updates.note.v0445.date": "2026-12-19",
        "updates.note.v0445.items": "独立窗口点叉现在会先注销恢复登记并保存再关闭，重启不再把已关掉的窗口整排拉回来。|恢复时会自动清理失效的旧登记；独立窗口里的预览实时保存，重启打开的就是关窗那一刻的样子。",
        "updates.note.v0443.title": "v0.44.3 · 发送超时与关标签复活修复 (Git: 6556057)",
        "updates.note.v0443.date": "2026-12-19",
        "updates.note.v0443.items": "修复终端预览重开时守护进程崩溃拖死整条通道：所有会话发送与切换模型集体 25 秒超时。慢路径改为不阻塞发送，命令任务异常结束会立刻回话不再干等。|会话进行中也可切换模型与思考强度，下一次模型请求生效；关掉的标签和网页在重启后不再复活，恢复以关闭瞬间快照为准；粘贴大段文字时输入框立即长高；点右上角叉直接退出并先保存布局。",
        "updates.note.v0442.title": "v0.44.2 · 显式缓存的历史断点不再丢失 (Git: be43bdd)",
        "updates.note.v0442.date": "2026-12-19",
        "updates.note.v0442.items": "修复经本地代理使用新一代模型时长会话缓存命中率极低：滚动缓存锚点落在纯工具调用消息上被静默丢弃，助手消息还在两种写法间翻转。|锚点现在回退到最近可写的那条消息，两种协议写法统一；稳定前缀下命中率持续塌陷会被连续计数并告警，不再闷声按全价运行。",
        "updates.note.v0441.title": "v0.44.1 · 右侧网页预览不再白屏 (Git: c2ce99f)",
        "updates.note.v0441.date": "2026-12-19",
        "updates.note.v0441.items": "修复主窗口软件绘制方式与网页预览不兼容：页面已加载却显示空白。|仍使用系统软件绘制，不占用物理显卡；浏览器、HTML、文本和图片预览继续在当前窗口最右侧打开。",
        "updates.note.v0440.title": "v0.44.0 · 重连只补变化，多窗口共享草稿 (Git: 95ace31)",
        "updates.note.v0440.date": "2026-12-19",
        "updates.note.v0440.items": "配合手机 v1.22.0：首次保存可见历史后，重连批量核对版本，只补新增、变化或未完成的记录。|同一会话的窗口同步输入和附件增删。历史列表按需绘制，改名立即显示，保存失败自动回退。|稍向上滚动即可返回底部。预览默认放在当前窗口最右侧，多个窗口不再分别打开同一条指令。|长任务中的代理可以自动压缩上下文，完成的会话代理可继续复用。",
        "updates.buildMac": "v0.47.0 · Build 2026.12.20 · macOS arm64",
        "updates.buildWin": "v0.47.0 · Build 2026.12.20 · Windows x64",
        "updates.availableBadge": "发现补丁版本 v0.28.1",
        "updates.readyDesc": "v0.28.1 补丁更新包已校验完成，重启后将保留当前打开的所有会话与草稿。",
        "updates.restartedToast": "已模拟完成更新并载入 v0.28.1",
    },
    "en": {
        "context.compactBtn": "Compact context now",
        "general.send.modifier": "Ctrl + Enter",
        "general.trace.label": "Default thinking display",
        "general.trace.desc": "Auto-collapse thinking once finished (click anytime to inspect); or always expand",
        "general.trace.collapse": "Auto-collapse",
        "general.trace.expand": "Always expand",
        "general.steps.label": "Step view preference",
        "general.steps.desc": "In compact mode, collapse settled tool steps into a single summary line once output or completion settles",
        "general.steps.compact": "Compact",
        "general.steps.expand": "Expanded",
        "general.group.bars": "Status Bars & Layout",
        "general.bars.sidebarTitle": "Bottom-left quick status",
        "general.bars.sidebarDesc": "Toggle visible items and drag chips here or in the sidebar to reorder",
        "general.bars.bottomTitle": "Composer bottom status row",
        "general.bars.bottomDesc": "Toggle workdir, compactions, total tokens, cache, speed, elapsed and session cost; drag across left/right zones to reorder. Clicking the workdir picks where the next new chat starts.",
        "general.bars.item.workdir": "Workdir",
        "general.bars.item.compactions": "Compactions",
        "general.bars.item.tokens": "Total tokens",
        "general.bars.item.cache": "Cache hit",
        "general.bars.item.speed": "Generation rate",
        "general.bars.item.elapsed": "Elapsed",
        "general.bars.item.cost": "Session cost",
        "general.bars.leftZone": "Left zone",
        "general.bars.rightZone": "Right zone",
        "general.bars.elapsedAlways": "Always show elapsed",
        "general.bars.elapsedAlwaysDesc": "Keep showing the last run's elapsed time while idle; off means show only while running",
        "telemetry.workdirTooltip": "Working directory: {dir} (click to start a chat in another folder)",
        "telemetry.workdirPicked": "Next new chat workspace set to: {dir}",
        "general.bars.reset": "Reset",
        "general.notify.label": "Notify on task completion",
        "general.notify.desc": "Show a system notification when a turn finishes while the window is in the background or minimized",
        "theme.subtitle": "Five curated light and dark glass presets (Morning Glow, Ice Frost, Pure White, Deep Blue, Pure Obsidian).",
        "theme.group.frost": "App glass & backdrop",
        "theme.frost.desc": "Glass fill sets how translucent panels feel; backdrop blur and saturation apply to the full-window aurora, previewed live while dragging.",
        "theme.frost.opacity.label": "Glass fill opacity",
        "theme.frost.opacity.desc": "Opacity of the frosted panel fill: lower means more see-through to the backdrop",
        "theme.frost.blur.label": "Backdrop gaussian blur",
        "theme.frost.blur.desc": "Real gaussian blur radius of the full-window aurora backdrop, also softening the wallpaper reflection",
        "theme.frost.saturation.label": "Backdrop saturation",
        "theme.frost.saturation.desc": "Color vividness of the full-window aurora backdrop: 80% near-gray, 200% most vivid",
        "sidebar.menu.copyIds": "Copy Session ID",
        "sidebar.copiedIdsToast": "Copied Session ID: {ids}",
        "preview.action.diff": "Line Diff",
        "preview.action.preview": "Rendered Preview",
        "preview.action.edit": "Edit Source",
        "preview.action.runHtml": "Run HTML",
        "preview.action.revealFolder": "Reveal in Folder",
        "preview.action.reload": "Reload from Disk",
        "preview.action.copy": "Copy All",
        "preview.action.save": "Save (Ctrl+S)",
        "preview.action.prevPage": "Previous Page",
        "preview.action.nextPage": "Next Page",
        "preview.action.pdfText": "Extracted Text View",
        "preview.action.pdfPage": "Page Image View",
        "preview.action.openExternal": "Open with Default App",
        "preview.action.openHtml": "Open Local HTML",
        "preview.action.openBrowser": "Open in Default Browser",
        "updates.subtitle": "Manage the desktop version and update channel.",
        "updates.note.v0447.title": "v0.44.7 · Conversation history (Git: 8b5abbe)",
        "updates.note.v0447.date": "2026-12-19",
        "updates.note.v0447.items": "Empty conversations no longer clutter history. Restored cross-project history and expandable summaries after restart.",
        "updates.note.v0444.title": "v0.44.4 · Subagents and previews (Git: dbfe094)",
        "updates.note.v0444.date": "2026-12-19",
        "updates.note.v0444.items": "Subagents appear separately and previews are more stable.",
        "guide.welcome": "Welcome to ZiAgent · Connect your first model",
        "guide.connect": "1  Save a provider name, API endpoint and key. Use the API address from your provider, not its chat website.",
        "guide.choose": "2  Fetch and add a model or enter its ID manually. Choose a default model below.",
        "guide.task": "3  Return to chat, choose a workspace and try “Read this project without changing it. How do I run it?” You can change this later in Settings → Models.",
        "guide.skip": "Skip for now",
        "guide.start": "Start chatting",
        "updates.note.v0470.title": "v0.47.0 · History and task continuity (Git: 1f80f2b)",
        "updates.note.v0470.date": "2026-12-20",
        "updates.note.v0470.items": "Keep paged history during streaming, recover earlier turns after repeated compaction and open full messages.|Separate trigger and retention settings; discard stale speculative summaries.|Select history tabs immediately, skip redundant index writes and improve setup diagnostics.",
        "updates.note.v0460.title": "v0.46.0 · Model setup and reliability (Git: 2f748a4)",
        "updates.note.v0460.date": "2026-12-20",
        "updates.note.v0460.items": "Connect a model on first launch or skip. Setup and uninstall keep workspaces intact.|Fix workers replacing plans, repeated stream interruptions and stale subscriptions across windows.|Open a stalled preview in your browser. Mobile catches up on resume.",
        "updates.note.v0450.title": "v0.45.0 · Delegation, streaming and reconnection (Git: 37600e5)",
        "updates.note.v0450.date": "2026-12-20",
        "updates.note.v0450.items": "Keep successful workers and report failures. Fix split stream frames and cache parameter compatibility.|Restore mobile subscriptions and bound desktop preview decoding.",
        "updates.note.v0446.title": "v0.44.6 · Keep the request behind repeated “continue” messages (Git: 6a165cd)",
        "updates.note.v0446.date": "2026-12-19",
        "updates.note.v0446.items": "Consecutive requests to continue share one excerpt slot during compaction. Cancellations, revisions and new limits still get their own entries.|If an old checkpoint has only three resume prompts, the next compaction checks the original messages for requests on the same branch. Chat history stays untouched.",
        "updates.note.v0445.title": "v0.44.5 · Closed pop-out windows stay closed (Git: 4e54277)",
        "updates.note.v0445.date": "2026-12-19",
        "updates.note.v0445.items": "Closing a pop-out window now unregisters its restore entry before shutting, so restart no longer resurrects windows you already closed.|Stale restore entries are cleaned up automatically, and pop-out previews save live, so a restored window shows exactly what you left behind.",
        "updates.note.v0443.title": "v0.44.3 · Sends no longer time out and closed tabs stay closed (Git: 6556057)",
        "updates.note.v0443.date": "2026-12-19",
        "updates.note.v0443.items": "Fixed a daemon crash when reopening a terminal preview that froze every session's send and model switch behind 25s timeouts.|Model and effort can now switch mid-run (effective on the next request); closed tabs and previews no longer resurrect after restart; large pastes grow the composer immediately; the window close button now exits after saving.",
        "updates.note.v0442.title": "v0.44.2 · Explicit-cache history breakpoints no longer dropped (Git: be43bdd)",
        "updates.note.v0442.date": "2026-12-19",
        "updates.note.v0442.items": "Fixed near-zero cache hits through a local proxy on newer models: rolling anchors landed on tool-call-only messages and were silently dropped, and assistant messages flipped between string and block-array forms.|Anchors now roll back to the nearest writable message, both protocols use one canonical shape, and a hit-ratio collapse with a stable prefix is counted and reported instead of silently running uncached.",
        "updates.note.v0441.title": "v0.44.1 · Right-side web previews no longer blank (Git: c2ce99f)",
        "updates.note.v0441.date": "2026-12-19",
        "updates.note.v0441.items": "Fixed main-window software rendering incompatibility that left loaded pages blank.|Still uses system software rendering without the physical GPU. Browser, HTML, text and image previews keep opening at the far right.",
        "updates.note.v0440.title": "v0.44.0 · Faster reconnects and shared drafts (Git: 95ace31)",
        "updates.note.v0440.date": "2026-12-19",
        "updates.note.v0440.items": "Pair with Mobile v1.22.0. After the first history sync, reconnection checks versions in batches and fetches only new, changed or incomplete sessions.|Windows on the same session share text and attachment edits. History renders on demand, and renames appear immediately with rollback on failure.|Scroll up slightly to reveal the jump button. Previews open at the far right, with one window handling each request.|Agents can compact context during long tasks. Session agents can continue after handing off a result.",
        "updates.buildMac": "v0.47.0 · Build 2026.12.20 · macOS arm64",
        "updates.buildWin": "v0.47.0 · Build 2026.12.20 · Windows x64",
        "updates.availableBadge": "v0.28.1 patch available",
        "updates.readyDesc": "v0.28.1 patch verified and staged. All open tabs and unsent drafts will be restored on restart.",
        "updates.restartedToast": "Simulated restart complete — now on v0.28.1",
    },
}

PURE_WHITE_CSS_OVERRIDES = {
    "paper": "#FFFFFF",
    "surface": "#FFFFFF",
    "shell": "#F6F6F7",
    "sidebar-bg": "#F4F4F6",
    "line": "rgba(17,18,20,0.09)",
    "seam-core": "rgba(17,18,20,0.14)",
    "seam-soft": "rgba(17,18,20,0.06)",
    "ink": "#111214",
    "muted": "#63666E",
    "brand": "#18191D",
    "brand-on": "#FFFFFF",
    "brand-soft": "rgba(24,25,29,0.08)",
    "brand-ring": "rgba(24,25,29,0.26)",
    "wordmark-color": "#111214",
    "home-title-color": "#18191D",
    "send-bg": "#18191D",
    "send-fg": "#FFFFFF",
    "send-hover": "#2E3138",
    "hover": "rgba(17,18,20,0.05)",
    "tab-idle": "rgba(255,255,255,0.72)",
    "bubble": "rgba(244,244,247,0.94)",
    "selected": "rgba(255,255,255,0.98)",
    "desk": "#F9F9FB",
    "glass-specular": "rgba(255,255,255,0.98)",
    "glass-border": "rgba(17,18,20,0.09)",
    "pane-border": "rgba(17,18,20,0.085)",
    "composer-border": "rgba(17,18,20,0.11)",
    "liquid-glass-border": "rgba(255,255,255,0.92)",
    "effort-fill-low": "#A1A1AA",
    "effort-text-high": "#27272A",
    "effort-text-shigh": "#18181B",
    "effort-glow-high": "rgba(24,24,27,0.18)",
    "effort-glow-shigh": "rgba(24,24,27,0.26)",
    "effort-glow-max": "rgba(24,24,27,0.34)",
    "effort-glow-ultra": "rgba(17,18,20,0.42)",
    "effort-fill-med": "linear-gradient(90deg, #52525B, #18181B)",
    "effort-fill-high": "linear-gradient(90deg, #52525B, #18181B, #E4E4E7, #52525B, #18181B, #E4E4E7, #52525B)",
    "effort-fill-shigh": "linear-gradient(90deg, #3F3F46, #18181B, #FFFFFF, #D4D4D8, #3F3F46, #18181B, #FFFFFF, #D4D4D8, #3F3F46)",
    "effort-fill-max": "linear-gradient(90deg, #27272A, #18181B, #F4F4F5, #FFFFFF, #D4D4D8, #52525B, #27272A, #18181B, #F4F4F5, #FFFFFF, #D4D4D8, #52525B, #27272A)",
    "effort-fill-ultra": "linear-gradient(90deg, #18181B, #52525B, #FFFFFF, #52525B, #18181B, #52525B, #FFFFFF, #52525B, #18181B, #52525B, #FFFFFF, #52525B, #18181B, #52525B, #FFFFFF, #52525B, #18181B)",
    "effort-text-max": "linear-gradient(90deg, #3F3F46, #18181B, #52525B, #18181B, #3F3F46)",
    "effort-text-ultra": "linear-gradient(90deg, #18181B, #3F3F46, #71717A, #18181B, #3F3F46, #18181B)",
}

PURE_WHITE_AURORA_OVERRIDE = {
    "base": ["0xFFFFFFFF", "0xFFFAFAFC", "0xFFF4F4F7"],
    "conic": [
        (0.00, "0x18FFFFFF"),
        (0.18, "0x14E4E4E7"),
        (0.36, "0x22FFFFFF"),
        (0.54, "0x12F4F4F5"),
        (0.74, "0x14E5E7EB"),
        (1.00, "0x18FFFFFF"),
    ],
    "orbs": [
        {"cx": 0.14, "cy": 0.22, "ax": 0.09, "ay": 0.10, "r": 0.54, "sx": 1.0, "sy": 1.15, "sp": 0.50, "ph": 0.0, "stops": [(0.0, "0x32E4E4E7"), (0.48, "0x14F4F4F5")]},
        {"cx": 0.20, "cy": 0.82, "ax": 0.11, "ay": 0.09, "r": 0.54, "sx": 1.05, "sy": 1.12, "sp": 0.44, "ph": 1.8, "stops": [(0.0, "0x28FFFFFF"), (0.48, "0x12E4E4E7")]},
        {"cx": 0.54, "cy": 0.30, "ax": 0.12, "ay": 0.10, "r": 0.52, "sx": 1.2, "sy": 0.92, "sp": 0.41, "ph": 3.2, "stops": [(0.0, "0x2AE5E7EB"), (0.48, "0x10F4F4F5")]},
        {"cx": 0.84, "cy": 0.24, "ax": 0.10, "ay": 0.11, "r": 0.50, "sx": 1.0, "sy": 1.08, "sp": 0.38, "ph": 4.6, "stops": [(0.0, "0x24D4D4D8"), (0.50, "0x10F4F4F5")]},
        {"cx": 0.78, "cy": 0.84, "ax": 0.11, "ay": 0.09, "r": 0.50, "sx": 1.18, "sy": 0.95, "sp": 0.46, "ph": 2.4, "stops": [(0.0, "0x26E4E4E7"), (0.48, "0x10FFFFFF")]},
    ],
}

PURE_BLACK_CSS_OVERRIDES = {
    "paper": "#090909",
    "surface": "#121212",
    "shell": "#0C0C0C",
    "sidebar-bg": "#070707",
    "line": "rgba(255,255,255,0.10)",
    "seam-core": "rgba(255,255,255,0.16)",
    "seam-soft": "rgba(255,255,255,0.07)",
    "ink": "#F5F5F5",
    "muted": "#9A9A9A",
    "brand": "#E5E5E5",
    "brand-on": "#080808",
    "brand-soft": "rgba(255,255,255,0.12)",
    "brand-ring": "rgba(255,255,255,0.34)",
    "wordmark-color": "#EDEDED",
    "home-title-color": "#F5F5F5",
    "send-bg": "#F4F4F4",
    "send-fg": "#080808",
    "send-hover": "#FFFFFF",
    "hover": "rgba(255,255,255,0.08)",
    "tab-idle": "rgba(255,255,255,0.05)",
    "bubble": "rgba(255,255,255,0.08)",
    "selected": "rgba(255,255,255,0.14)",
    "desk": "#040404",
    "glass-specular": "rgba(255,255,255,0.22)",
    "glass-border": "rgba(255,255,255,0.15)",
    "pane-border": "rgba(255,255,255,0.13)",
    "composer-border": "rgba(255,255,255,0.18)",
    "liquid-glass-border": "rgba(255,255,255,0.22)",
    "effort-fill-low": "#525252",
    "effort-text-high": "#D4D4D4",
    "effort-text-shigh": "#F5F5F5",
    "effort-glow-high": "rgba(255,255,255,0.22)",
    "effort-glow-shigh": "rgba(255,255,255,0.30)",
    "effort-glow-max": "rgba(255,255,255,0.38)",
    "effort-glow-ultra": "rgba(255,255,255,0.46)",
    "effort-fill-med": "linear-gradient(90deg, #737373, #D4D4D4)",
    "effort-fill-high": "linear-gradient(90deg, #737373, #D4D4D4, #FFFFFF, #737373, #D4D4D4, #FFFFFF, #737373)",
    "effort-fill-shigh": "linear-gradient(90deg, #A3A3A3, #E5E5E5, #FFFFFF, #D4D4D4, #A3A3A3, #E5E5E5, #FFFFFF, #D4D4D4, #A3A3A3)",
    "effort-fill-max": "linear-gradient(90deg, #737373, #E5E5E5, #FFFFFF, #F5F5F5, #D4D4D4, #A3A3A3, #737373, #E5E5E5, #FFFFFF, #F5F5F5, #D4D4D4, #A3A3A3, #737373)",
    "effort-fill-ultra": "linear-gradient(90deg, #A3A3A3, #E5E5E5, #FFFFFF, #E5E5E5, #A3A3A3, #E5E5E5, #FFFFFF, #E5E5E5, #A3A3A3, #E5E5E5, #FFFFFF, #E5E5E5, #A3A3A3, #E5E5E5, #FFFFFF, #E5E5E5, #A3A3A3)",
    "effort-text-max": "linear-gradient(90deg, #A3A3A3, #E5E5E5, #FFFFFF, #E5E5E5, #A3A3A3)",
    "effort-text-ultra": "linear-gradient(90deg, #D4D4D4, #F5F5F5, #FFFFFF, #E5E5E5, #F5F5F5, #D4D4D4)",
}

PURE_BLACK_AURORA_OVERRIDE = {
    "base": ["0xFF040404", "0xFF0A0A0A", "0xFF030303"],
    "conic": [
        (0.00, "0x18FFFFFF"),
        (0.18, "0x12A3A3A3"),
        (0.36, "0x16D4D4D4"),
        (0.54, "0x10737373"),
        (0.74, "0x14E5E5E5"),
        (1.00, "0x18FFFFFF"),
    ],
    "orbs": [
        {"cx": 0.14, "cy": 0.22, "ax": 0.09, "ay": 0.10, "r": 0.54, "sx": 1.0, "sy": 1.15, "sp": 0.52, "ph": 0.0, "stops": [(0.0, "0x24D4D4D4"), (0.48, "0x0E525252")]},
        {"cx": 0.20, "cy": 0.82, "ax": 0.11, "ay": 0.09, "r": 0.54, "sx": 1.05, "sy": 1.12, "sp": 0.46, "ph": 1.8, "stops": [(0.0, "0x1EFFFFFF"), (0.48, "0x0C737373")]},
        {"cx": 0.54, "cy": 0.30, "ax": 0.12, "ay": 0.10, "r": 0.52, "sx": 1.2, "sy": 0.92, "sp": 0.43, "ph": 3.2, "stops": [(0.0, "0x20E5E5E5"), (0.48, "0x0D666666")]},
        {"cx": 0.84, "cy": 0.24, "ax": 0.10, "ay": 0.11, "r": 0.50, "sx": 1.0, "sy": 1.08, "sp": 0.39, "ph": 4.6, "stops": [(0.0, "0x1AA3A3A3"), (0.50, "0x0A525252")]},
        {"cx": 0.78, "cy": 0.84, "ax": 0.11, "ay": 0.09, "r": 0.50, "sx": 1.18, "sy": 0.95, "sp": 0.48, "ph": 2.4, "stops": [(0.0, "0x1CD4D4D4"), (0.48, "0x0C525252")]},
    ],
}

DARK_CSS_OVERRIDES = {
    "paper": "#0A0D14",
    "surface": "#121722",
    "shell": "#0D1119",
    "sidebar-bg": "#090C12",
    "line": "rgba(255,255,255,0.10)",
    "seam-core": "rgba(148,163,184,0.18)",
    "seam-soft": "rgba(148,163,184,0.08)",
    "ink": "#F4F7FB",
    "muted": "#94A3B8",
    "brand": "#38BDF8",
    "brand-on": "#06101B",
    "brand-soft": "rgba(56,189,248,0.16)",
    "brand-ring": "rgba(56,189,248,0.40)",
    "wordmark-color": "#E2E8F0",
    "home-title-color": "#F1F5F9",
    "send-bg": "#38BDF8",
    "send-fg": "#06101B",
    "send-hover": "#7DD3FC",
    "hover": "rgba(255,255,255,0.08)",
    "tab-idle": "rgba(255,255,255,0.05)",
    "bubble": "rgba(255,255,255,0.08)",
    "selected": "rgba(255,255,255,0.14)",
    "desk": "#05070B",
    "glass-specular": "rgba(255,255,255,0.22)",
    "glass-border": "rgba(255,255,255,0.15)",
    "pane-border": "rgba(255,255,255,0.13)",
    "composer-border": "rgba(255,255,255,0.18)",
    "liquid-glass-border": "rgba(255,255,255,0.22)",
    "effort-fill-low": "#475569",
    "effort-text-high": "#7DD3FC",
    "effort-text-shigh": "#BAE6FD",
    "effort-glow-high": "rgba(56,189,248,0.32)",
    "effort-glow-shigh": "rgba(56,189,248,0.44)",
    "effort-glow-max": "rgba(125,211,252,0.52)",
    "effort-glow-ultra": "rgba(226,232,240,0.48)",
    "effort-fill-med": "linear-gradient(90deg, #0284C7, #38BDF8)",
    "effort-fill-high": "linear-gradient(90deg, #0284C7, #38BDF8, #E0F2FE, #0284C7, #38BDF8, #E0F2FE, #0284C7)",
    "effort-fill-shigh": "linear-gradient(90deg, #2563EB, #38BDF8, #FFFFFF, #BAE6FD, #2563EB, #38BDF8, #FFFFFF, #BAE6FD, #2563EB)",
    "effort-fill-max": "linear-gradient(90deg, #1D4ED8, #38BDF8, #E0F2FE, #FFFFFF, #BAE6FD, #60A5FA, #1D4ED8, #38BDF8, #E0F2FE, #FFFFFF, #BAE6FD, #60A5FA, #1D4ED8)",
    "effort-fill-ultra": "linear-gradient(90deg, #0EA5E9, #7DD3FC, #FFFFFF, #7DD3FC, #0EA5E9, #7DD3FC, #FFFFFF, #7DD3FC, #0EA5E9, #7DD3FC, #FFFFFF, #7DD3FC, #0EA5E9, #7DD3FC, #FFFFFF, #7DD3FC, #0EA5E9)",
    "effort-text-max": "linear-gradient(90deg, #60A5FA, #BAE6FD, #FFFFFF, #BAE6FD, #60A5FA)",
    "effort-text-ultra": "linear-gradient(90deg, #38BDF8, #BAE6FD, #FFFFFF, #E0F2FE, #BAE6FD, #38BDF8)",
}

DARK_AURORA_OVERRIDE = {
    "base": ["0xFF05070B", "0xFF090D16", "0xFF04060A"],
    "conic": [
        (0.00, "0x1E38BDF8"),
        (0.18, "0x1660A5FA"),
        (0.36, "0x14E2E8F0"),
        (0.54, "0x160EA5E9"),
        (0.74, "0x18818CF8"),
        (1.00, "0x1E38BDF8"),
    ],
    "orbs": [
        {"cx": 0.14, "cy": 0.22, "ax": 0.09, "ay": 0.10, "r": 0.54, "sx": 1.0, "sy": 1.15, "sp": 0.52, "ph": 0.0, "stops": [(0.0, "0x420EA5E9"), (0.48, "0x1C0284C7")]},
        {"cx": 0.20, "cy": 0.82, "ax": 0.11, "ay": 0.09, "r": 0.54, "sx": 1.05, "sy": 1.12, "sp": 0.46, "ph": 1.8, "stops": [(0.0, "0x22E2E8F0"), (0.48, "0x1094A3B8")]},
        {"cx": 0.54, "cy": 0.30, "ax": 0.12, "ay": 0.10, "r": 0.52, "sx": 1.2, "sy": 0.92, "sp": 0.43, "ph": 3.2, "stops": [(0.0, "0x3438BDF8"), (0.48, "0x1860A5FA")]},
        {"cx": 0.84, "cy": 0.24, "ax": 0.10, "ay": 0.11, "r": 0.50, "sx": 1.0, "sy": 1.08, "sp": 0.39, "ph": 4.6, "stops": [(0.0, "0x2C6366F1"), (0.50, "0x1438BDF8")]},
        {"cx": 0.78, "cy": 0.84, "ax": 0.11, "ay": 0.09, "r": 0.50, "sx": 1.18, "sy": 0.95, "sp": 0.48, "ph": 2.4, "stops": [(0.0, "0x2A7DD3FC"), (0.48, "0x140EA5E9")]},
    ],
}


def resolve_source() -> Path | None:
    for key in ("OPEN_DESIGN_PROJECT_DIR", "ZIAGENT_DESIGN_DIR"):
        raw = os.environ.get(key, "").strip()
        if raw:
            p = Path(raw).expanduser()
            if (p / "ziagent-desktop-review" / "workbench.css").is_file():
                return p
    return None


def resolve_css_vars(raw: str, vars_map: dict[str, str], depth: int = 0) -> str:
    if not raw or depth > 6 or "var(" not in raw:
        return raw

    def repl(m: re.Match[str]) -> str:
        name = m.group(1)
        fallback = m.group(2)
        val = vars_map.get(name)
        if val is not None:
            return resolve_css_vars(val, vars_map, depth + 1)
        return fallback.strip() if fallback else m.group(0)

    return re.sub(r"var\(\s*--([a-zA-Z0-9_-]+)(?:\s*,\s*([^)]+))?\)", repl, raw)


def parse_css_color(raw: str) -> str | None:
    val = raw.strip().rstrip(";")
    if val.startswith("#"):
        h = val[1:]
        if len(h) == 3:
            h = "".join(c * 2 for c in h)
        if len(h) == 6:
            return f"0xFF{h.upper()}"
        if len(h) == 8:
            return f"0x{h[6:8].upper()}{h[0:6].upper()}"
    m = re.match(r"rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([0-9.]+))?\s*\)", val)
    if m:
        r, g, b = int(m.group(1)), int(m.group(2)), int(m.group(3))
        a = float(m.group(4)) if m.group(4) is not None else 1.0
        ai = max(0, min(255, round(a * 255)))
        return f"0x{ai:02X}{r:02X}{g:02X}{b:02X}"
    return None


def parse_gradient_colors(raw: str, vars_map: dict[str, str], fallback: list[str]) -> list[str]:
    if not raw:
        return fallback
    expanded = resolve_css_vars(raw, vars_map)
    single = parse_css_color(expanded)
    if single:
        return [single, single]
    colors: list[str] = []
    for m in re.finditer(r"#[0-9a-fA-F]{3,8}|rgba?\([^)]+\)", expanded):
        c = parse_css_color(m.group(0))
        if c:
            colors.append(c)
    return colors if len(colors) >= 2 else fallback


def parse_float_var(raw: str | None, fallback: float) -> float:
    if not raw:
        return fallback
    m = re.search(r"([0-9]+(?:\.[0-9]+)?)", raw)
    return float(m.group(1)) if m else fallback


def extract_css_vars(css_text: str, selector_pattern: str) -> dict[str, str]:
    m = re.search(selector_pattern + r"\s*\{([^}]*)\}", css_text, re.DOTALL)
    if not m:
        return {}
    block = m.group(1)
    out: dict[str, str] = {}
    for dm in re.finditer(r"--([a-zA-Z0-9_-]+)\s*:\s*([^;]+);", block):
        out[dm.group(1)] = re.sub(r"\s+", " ", dm.group(2)).strip()
    return out


def extract_home_wordmark_paths(text: str) -> list[str]:
    m = re.search(r'<div class="home-wordmark"[^>]*>.*?<svg[^>]*>(.*?)</svg>', text, re.DOTALL)
    if not m:
        return []
    return re.findall(r'<path\s+d="([^"]+)"', m.group(1))


def extract_js_svg_map(js_text: str, const_name: str) -> dict[str, str]:
    m = re.search(rf"const\s+{const_name}\s*=\s*\{{(.*?)\n\s*\}};", js_text, re.DOTALL)
    if not m:
        return {}
    body = m.group(1)
    out: dict[str, str] = {}
    for entry in re.finditer(r'(?:"([^"]+)"|([a-zA-Z0-9_-]+))\s*:\s*\'([^\']+)\'', body):
        key = entry.group(1) or entry.group(2)
        out[key] = entry.group(3)
    return out


def extract_aurora_themes(core_js: str) -> dict[str, dict]:
    """解析 core.js 中的 AURORA_THEMES（base / conic / 5 orbs）。"""
    m = re.search(r"const\s+AURORA_THEMES\s*=\s*\{(.*?)\n\s*\};", core_js, re.DOTALL)
    if not m:
        return {}
    body = m.group(1)
    themes: dict[str, dict] = {}
    for key in ("orange", "ice", "dark"):
        tm = re.search(rf"{key}\s*:\s*\{{(.*?)\n\s*\}},", body, re.DOTALL)
        if not tm:
            continue
        tblock = tm.group(1)
        bm = re.search(r"base\s*:\s*\[([^\]]+)\]", tblock)
        base_cols = [parse_css_color(x.strip().strip('"\'')) for x in bm.group(1).split(",")] if bm else []
        base_cols = [c for c in base_cols if c]

        cm = re.search(r"conic\s*:\s*\[(.*?)\],", tblock, re.DOTALL)
        conic: list[tuple[float, str]] = []
        if cm:
            for pair in re.finditer(r"\[\s*([0-9.]+)\s*,\s*\"([^\"]+)\"\s*\]", cm.group(1)):
                c = parse_css_color(pair.group(2))
                if c:
                    conic.append((float(pair.group(1)), c))

        orbs: list[dict] = []
        om = re.search(r"orbs\s*:\s*\[(.*?)\n\s*\],", tblock, re.DOTALL)
        if om:
            for line in om.group(1).splitlines():
                if "cx:" not in line:
                    continue
                nums = {k: float(v) for k, v in re.findall(r"\b(cx|cy|ax|ay|r|sx|sy|sp|ph)\s*:\s*([0-9.]+)", line)}
                stops: list[tuple[float, str]] = []
                for sm in re.finditer(r"\[\s*([0-9.]+)\s*,\s*\"([^\"]+)\"\s*\]", line):
                    c = parse_css_color(sm.group(2))
                    if c:
                        stops.append((float(sm.group(1)), c))
                if len(nums) == 9 and len(stops) >= 2:
                    orbs.append({**nums, "stops": stops})
        themes[key] = {"base": base_cols, "conic": conic, "orbs": orbs}
    return themes


def extract_i18n_dict(i18n_js: str) -> dict[str, dict[str, str]]:
    result: dict[str, dict[str, str]] = {"zh-CN": {}, "en": {}}
    for lang in ("zh-CN", "en"):
        marker = f'"{lang}": {{' if lang == "zh-CN" else "en: {"
        idx = i18n_js.find(marker)
        if idx < 0:
            continue
        start = i18n_js.find("{", idx)
        depth = 0
        end = start
        in_str = False
        esc = False
        for i in range(start, len(i18n_js)):
            ch = i18n_js[i]
            if in_str:
                if esc:
                    esc = False
                elif ch == "\\":
                    esc = True
                elif ch == '"':
                    in_str = False
                continue
            if ch == '"':
                in_str = True
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    end = i + 1
                    break
        block = i18n_js[start:end]
        for km in re.finditer(r'"([^"]+)"\s*:\s*"((?:\\.|[^"\\])*)"', block):
            key = km.group(1)
            if key in EXCLUDED_I18N_KEYS:
                continue
            val = json.loads(f'"{km.group(2)}"')
            result[lang][key] = val
    for lang, extras in EXTRA_I18N.items():
        for k, v in extras.items():
            result[lang].setdefault(k, v)
    for lang, overrides in OVERRIDE_I18N.items():
        for k, v in overrides.items():
            result[lang][k] = v
    return result


def dart_escape(s: str) -> str:
    return (
        s.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("$", "\\$")
        .replace("\n", "\\n")
    )


def render_design_tokens_dart(
    light_vars: dict[str, str],
    ice_vars: dict[str, str],
    dark_vars: dict[str, str],
    shadcn_vars: dict[str, str],
    aurora_themes: dict[str, dict],
    wordmark_paths: list[str],
    source_label: str,
) -> str:
    ice_merged = {**light_vars, **ice_vars}
    pure_white_merged = {**light_vars, **PURE_WHITE_CSS_OVERRIDES}
    deep_blue_merged = {**light_vars, **dark_vars, **DARK_CSS_OVERRIDES}
    pure_black_merged = {**light_vars, **dark_vars, **PURE_BLACK_CSS_OVERRIDES}
    aurora_themes = {
        **aurora_themes,
        "pureWhite": PURE_WHITE_AURORA_OVERRIDE,
        "deepBlue": DARK_AURORA_OVERRIDE,
        "pureBlack": PURE_BLACK_AURORA_OVERRIDE,
    }
    token_keys = [
        ("paper", "paper", "0xFFFFFFFF"),
        ("surface", "surface", "0xFFFFFFFF"),
        ("shell", "shell", "0xFFFCF7F2"),
        ("sidebarBg", "sidebar-bg", "0xFFFAF4EE"),
        ("line", "line", "0x16221812"),
        ("seamCore", "seam-core", "0x24B45C2A"),
        ("seamSoft", "seam-soft", "0x0EB45C2A"),
        ("ink", "ink", "0xFF1A1412"),
        ("muted", "muted", "0xFF5A4C45"),
        ("brand", "brand", "0xFFF26422"),
        ("brandOn", "brand-on", "0xFFFFFFFF"),
        ("brandSoft", "brand-soft", "0x1FF26422"),
        ("brandRing", "brand-ring", "0x57F26422"),
        ("wordmarkColor", "wordmark-color", "0xFFEA580C"),
        ("homeTitleColor", "home-title-color", "0xFFD95216"),
        ("sendBg", "send-bg", "0xFFF26422"),
        ("sendFg", "send-fg", "0xFFFFFFFF"),
        ("sendHover", "send-hover", "0xFFEA580C"),
        ("hover", "hover", "0x13F26422"),
        ("tabIdle", "tab-idle", "0x61FFFFFF"),
        ("bubble", "bubble", "0xB8FFF5EC"),
        ("selected", "selected", "0xDBFFFFFF"),
        ("desk", "desk", "0xFFFCF8F3"),
        ("glassSpecular", "glass-specular", "0xF0FFFFFF"),
        ("glassBorder", "glass-border", "0xB8FFFFFF"),
        ("paneBorder", "pane-border", "0x11221812"),
        ("composerBorder", "composer-border", "0x17221812"),
        ("liquidGlassBorder", "liquid-glass-border", "0xCCFFFFFF"),
        ("effortLow", "effort-fill-low", "0xFFCBB9AD"),
        ("effortTextHigh", "effort-text-high", "0xFFEA580C"),
        ("effortTextSuperHigh", "effort-text-shigh", "0xFFE05212"),
        ("effortGlowHigh", "effort-glow-high", "0x4DF26422"),
        ("effortGlowSuperHigh", "effort-glow-shigh", "0x6BF97316"),
        ("effortGlowMax", "effort-glow-max", "0x8AF97316"),
        ("effortGlowUltra", "effort-glow-ultra", "0x9EEA580C"),
    ]
    success_hex = parse_css_color(shadcn_vars.get("success", "#16a34a")) or "0xFF16A34A"
    warn_hex = parse_css_color(shadcn_vars.get("warn", "#d97706")) or "0xFFD97706"
    danger_hex = parse_css_color(shadcn_vars.get("danger", "#dc2626")) or "0xFFDC2626"

    frost_opacity = parse_float_var(light_vars.get("frost-opacity"), 0.58)
    frost_blur = parse_float_var(light_vars.get("frost-blur"), 24.0)
    frost_saturation = parse_float_var(light_vars.get("frost-saturation"), 1.40)

    def emit_palette(
        const_name: str,
        preset_id: str,
        is_dark: bool,
        src_vars: dict[str, str],
        succ: str,
        wrn: str,
        dng: str,
    ) -> list[str]:
        aur = aurora_themes.get(preset_id, {})
        orbs = aur.get("orbs", [])
        glow_a = orbs[0]["stops"][0][1] if len(orbs) > 0 else "0x66F69056"
        glow_b = orbs[1]["stops"][0][1] if len(orbs) > 1 else "0x57FCBE8A"
        glow_c = orbs[4]["stops"][0][1] if len(orbs) > 4 else "0x42FBA6A0"
        app_base = aur.get("base") or parse_gradient_colors(
            src_vars.get("app-base-bg", ""), src_vars, ["0xFFFFFDFB", "0xFFFFF4EA", "0xFFFDE3CB"]
        )
        while len(app_base) < 3:
            app_base.append(app_base[-1])
        conic_pairs = aur.get("conic") or [
            (0.0, "0x30F8985C"), (0.18, "0x2BFCC284"), (0.36, "0x3DFFF8EE"),
            (0.54, "0x24FCA8AE"), (0.74, "0x2EFCB886"), (1.0, "0x30F8985C"),
        ]

        out = [
            f"  static const {const_name} = ZiDesignPalette(",
            f"    presetId: '{preset_id}',",
            f"    isDark: {'true' if is_dark else 'false'},",
        ]
        for dart_name, css_name, fallback in token_keys:
            expanded = resolve_css_vars(src_vars.get(css_name, ""), src_vars)
            c = parse_css_color(expanded) or fallback
            out.append(f"    {dart_name}: Color({c}),")
        out.append(f"    deskGlowA: Color({glow_a}),")
        out.append(f"    deskGlowB: Color({glow_b}),")
        out.append(f"    deskGlowC: Color({glow_c}),")
        out.append(f"    appBaseColors: [{', '.join(f'Color({c})' for c in app_base[:3])}],")
        out.append(f"    auroraConicColors: [{', '.join(f'Color({c})' for _, c in conic_pairs)}],")
        out.append(f"    auroraConicStops: [{', '.join(f'{s:.2f}' for s, _ in conic_pairs)}],")
        out.append("    auroraOrbs: [")
        for orb in orbs:
            c0 = orb["stops"][0][1]
            c1 = orb["stops"][1][1] if len(orb["stops"]) > 1 else c0
            mid_stop = orb["stops"][1][0] if len(orb["stops"]) > 1 else 0.48
            out.append(
                f"      ZiAuroraOrbSpec(cx: {orb['cx']}, cy: {orb['cy']}, ax: {orb['ax']}, ay: {orb['ay']}, "
                f"r: {orb['r']}, sx: {orb['sx']}, sy: {orb['sy']}, sp: {orb['sp']}, ph: {orb['ph']}, "
                f"midStop: {mid_stop}, inner: Color({c0}), mid: Color({c1})),"
            )
        out.append("    ],")
        grad_keys = [
            ("effort-fill-low", ["0xFFCBB9AD", "0xFFCBB9AD"]),
            ("effort-fill-med", ["0xFFEA580C", "0xFFFB923C"]),
            ("effort-fill-high", ["0xFFEA580C", "0xFFFB923C", "0xFFFFF4EB", "0xFFEA580C"]),
            ("effort-fill-shigh", ["0xFFEA580C", "0xFFFB923C", "0xFFFFFFFF", "0xFFFDBA74", "0xFFEA580C"]),
            ("effort-fill-max", ["0xFFE04E10", "0xFFFB923C", "0xFFFFFFFF", "0xFFF97316", "0xFFE04E10"]),
            ("effort-fill-ultra", ["0xFFEA580C", "0xFFFF8A3D", "0xFFFFFFFF", "0xFFFF8A3D", "0xFFEA580C"]),
        ]
        out.append("    effortGradients: [")
        for gkey, gfallback in grad_keys:
            cols = parse_gradient_colors(src_vars.get(gkey, ""), src_vars, gfallback)
            joined = ", ".join(f"Color({c})" for c in cols)
            out.append(f"      [{joined}],")
        out.append("    ],")
        text_max_cols = parse_gradient_colors(
            src_vars.get("effort-text-max", ""), src_vars, ["0xFFB83B0A", "0xFFEA580C", "0xFFF59E0B", "0xFFEA580C", "0xFFB83B0A"]
        )
        text_ultra_cols = parse_gradient_colors(
            src_vars.get("effort-text-ultra", ""), src_vars, ["0xFF9A3412", "0xFFEA580C", "0xFFFB923C", "0xFFFED7AA", "0xFFFB923C", "0xFFEA580C", "0xFF9A3412"]
        )
        out.append(f"    effortTextMaxGradient: [{', '.join(f'Color({c})' for c in text_max_cols)}],")
        out.append(f"    effortTextUltraGradient: [{', '.join(f'Color({c})' for c in text_ultra_cols)}],")
        out.extend([
            f"    success: Color({succ}),",
            f"    warn: Color({wrn}),",
            f"    danger: Color({dng}),",
            "  );",
        ])
        return out

    lines = [
        "// GENERATED BY scripts/sync_open_design.py — DO NOT EDIT MANUALLY.",
        f"// Source: {source_label}",
        "import 'package:flutter/painting.dart';",
        "",
        "class ZiAuroraOrbSpec {",
        "  const ZiAuroraOrbSpec({",
        "    required this.cx,",
        "    required this.cy,",
        "    required this.ax,",
        "    required this.ay,",
        "    required this.r,",
        "    required this.sx,",
        "    required this.sy,",
        "    required this.sp,",
        "    required this.ph,",
        "    required this.midStop,",
        "    required this.inner,",
        "    required this.mid,",
        "  });",
        "  final double cx;",
        "  final double cy;",
        "  final double ax;",
        "  final double ay;",
        "  final double r;",
        "  final double sx;",
        "  final double sy;",
        "  final double sp;",
        "  final double ph;",
        "  final double midStop;",
        "  final Color inner;",
        "  final Color mid;",
        "}",
        "",
        "class ZiDesignPalette {",
        "  const ZiDesignPalette({",
        "    required this.presetId,",
        "    required this.isDark,",
    ]
    for dart_name, _, _ in token_keys:
        lines.append(f"    required this.{dart_name},")
    lines.extend([
        "    required this.deskGlowA,",
        "    required this.deskGlowB,",
        "    required this.deskGlowC,",
        "    required this.appBaseColors,",
        "    required this.auroraConicColors,",
        "    required this.auroraConicStops,",
        "    required this.auroraOrbs,",
        "    required this.effortGradients,",
        "    required this.effortTextMaxGradient,",
        "    required this.effortTextUltraGradient,",
        "    required this.success,",
        "    required this.warn,",
        "    required this.danger,",
        "  });",
        "",
        "  final String presetId;",
        "  final bool isDark;",
    ])
    for dart_name, _, _ in token_keys:
        lines.append(f"  final Color {dart_name};")
    lines.extend([
        "  final Color deskGlowA;",
        "  final Color deskGlowB;",
        "  final Color deskGlowC;",
        "  final List<Color> appBaseColors;",
        "  final List<Color> auroraConicColors;",
        "  final List<double> auroraConicStops;",
        "  final List<ZiAuroraOrbSpec> auroraOrbs;",
        "  final List<List<Color>> effortGradients;",
        "  final List<Color> effortTextMaxGradient;",
        "  final List<Color> effortTextUltraGradient;",
        "  final Color success;",
        "  final Color warn;",
        "  final Color danger;",
        "",
    ])
    lines.extend(emit_palette("light", "orange", False, light_vars, success_hex, warn_hex, danger_hex))
    lines.append("")
    lines.extend(emit_palette("ice", "ice", False, ice_merged, success_hex, warn_hex, danger_hex))
    lines.append("")
    lines.extend(emit_palette("pureWhite", "pureWhite", False, pure_white_merged, success_hex, warn_hex, danger_hex))
    lines.append("")
    lines.extend(emit_palette("deepBlue", "deepBlue", True, deep_blue_merged, "0xFF4ADE80", "0xFFFBBF24", "0xFFF87171"))
    lines.append("")
    lines.extend(emit_palette("pureBlack", "pureBlack", True, pure_black_merged, "0xFF4ADE80", "0xFFFBBF24", "0xFFF87171"))
    lines.extend([
        "",
        "  static const dark = deepBlue;",
        "",
        "  static ZiDesignPalette byPresetId(String id) => switch (id) {",
        "        'ice' => ice,",
        "        'pureWhite' => pureWhite,",
        "        'deepBlue' || 'dark' => deepBlue,",
        "        'pureBlack' => pureBlack,",
        "        _ => light,",
        "      };",
        "}",
        "",
        "class ZiDesignMetrics {",
        "  const ZiDesignMetrics._();",
        "  static const double paneRadius = 12.0;",
        "  static const double frameGap = 0.0;",
        "  static const double captionHeight = 38.0;",
        "  static const double sidebarDefaultWidth = 232.0;",
        "  static const double sidebarMinWidth = 216.0;",
        "  static const double sidebarMaxWidth = 336.0;",
        "  static const double previewDefaultFraction = 0.32;",
        f"  static const double defaultFrostOpacity = {frost_opacity:.2f};",
        f"  static const double defaultFrostBlur = {frost_blur:.1f};",
        f"  static const double defaultFrostSaturation = {frost_saturation:.2f};",
        "  static const List<String> homeWordmarkPaths = [",
    ])
    for p in wordmark_paths:
        lines.append(f'    "{dart_escape(p)}",')
    lines.extend([
        "  ];",
        "}",
        "",
    ])
    return "\n".join(lines)


def render_icons_dart(icon_map: dict[str, str], source_label: str) -> str:
    lines = [
        "// GENERATED BY scripts/sync_open_design.py — DO NOT EDIT MANUALLY.",
        f"// Source: {source_label}",
        "import 'package:flutter/widgets.dart';",
        "import 'package:flutter_svg/flutter_svg.dart';",
        "",
        "class ZiIconPaths {",
        "  const ZiIconPaths._();",
        "  static const Map<String, String> svgBodies = {",
    ]
    for k in sorted(icon_map.keys()):
        lines.append(f'    "{dart_escape(k)}": "{dart_escape(icon_map[k])}",')
    lines.extend([
        "  };",
        "}",
        "",
        "class ZiIcon extends StatelessWidget {",
        "  const ZiIcon(",
        "    this.name,",
        "    {",
        "    super.key,",
        "    this.size = 15,",
        "    this.color,",
        "    this.strokeWidth = 1.65,",
        "  });",
        "",
        "  final String name;",
        "  final double size;",
        "  final Color? color;",
        "  final double strokeWidth;",
        "",
        "  static final Map<String, SvgStringLoader> _loaderCache = {};",
        "",
        "  static SvgStringLoader _loaderFor(String keyName, double strokeWidth) {",
        "    final cacheKey = '$keyName|${strokeWidth.toStringAsFixed(2)}';",
        "    return _loaderCache.putIfAbsent(cacheKey, () {",
        "      final body = ZiIconPaths.svgBodies[keyName] ?? ZiIconPaths.svgBodies['spark'] ?? '';",
        "      final rendered = body",
        "          .replaceAll('var(--paper)', 'none')",
        "          .replaceAll('currentColor', '#FFFFFF');",
        "      final svg = '<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" '",
        "          'fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"$strokeWidth\" '",
        "          'stroke-linecap=\"round\" stroke-linejoin=\"round\" color=\"#FFFFFF\">$rendered</svg>';",
        "      return SvgStringLoader(svg);",
        "    });",
        "  }",
        "",
        "  @override",
        "  Widget build(BuildContext context) {",
        "    final resolved = ZiIconPaths.svgBodies.containsKey(name) ? name : 'spark';",
        "    final c = color ?? DefaultTextStyle.of(context).style.color ?? const Color(0xFF1A1412);",
        "    return SvgPicture(",
        "      _loaderFor(resolved, strokeWidth),",
        "      width: size,",
        "      height: size,",
        "      colorFilter: ColorFilter.mode(c, BlendMode.srcIn),",
        "    );",
        "  }",
        "}",
        "",
    ])
    return "\n".join(lines)


DYNAMIC_I18N_PREFIXES = ("settings.nav.", "theme.preset.", "updates.note.v", "composer.addMode.", "composer.cmd.", "composer.slashHint")


def prune_unused_i18n(dicts: dict[str, dict[str, str]]) -> tuple[dict[str, dict[str, str]], int]:
    """按实际源码与测试引用做确定性裁剪，剔除 Open Design 原型未使用的冗余词条。"""
    corpus_parts = [
        p
        for sub in ("lib", "test")
        if (DESKTOP_DIR / sub).is_dir()
        for p in (DESKTOP_DIR / sub).rglob("*.dart")
        if not p.name.endswith(".g.dart")
    ]
    # 共享包内的动态键（如斜杠命令注册表在 ziagent_protocol 中）桌面端源码里看不见，须一并纳入扫描，否则会被误删。
    for pkg in ("ziagent_protocol", "ziagent_ui_core"):
        corpus_parts += [p for p in (ROOT / "packages" / pkg / "lib").rglob("*.dart") if not p.name.endswith(".g.dart")]
    corpus = "\n".join(p.read_text(encoding="utf-8", errors="ignore") for p in corpus_parts)
    pruned: dict[str, dict[str, str]] = {"zh-CN": {}, "en": {}}
    removed = 0
    for k, zh_v in dicts["zh-CN"].items():
        if k in corpus or any(k.startswith(pref) for pref in DYNAMIC_I18N_PREFIXES):
            pruned["zh-CN"][k] = zh_v
            if k in dicts["en"]:
                pruned["en"][k] = dicts["en"][k]
        else:
            removed += 1
    for k, en_v in dicts["en"].items():
        if k not in pruned["en"] and (k in corpus or any(k.startswith(pref) for pref in DYNAMIC_I18N_PREFIXES)):
            pruned["en"][k] = en_v
    return pruned, removed


def render_strings_dart(dicts: dict[str, dict[str, str]]) -> str:
    lines = [
        "// GENERATED BY scripts/sync_open_design.py — DO NOT EDIT MANUALLY.",
        "class ZiStrings {",
        "  const ZiStrings._();",
        "  static const Map<String, String> zhCn = {",
    ]
    for k, v in dicts["zh-CN"].items():
        lines.append(f'    "{dart_escape(k)}": "{dart_escape(v)}",')
    lines.extend([
        "  };",
        "  static const Map<String, String> en = {",
    ])
    for k, v in dicts["en"].items():
        lines.append(f'    "{dart_escape(k)}": "{dart_escape(v)}",')
    lines.extend([
        "  };",
        "",
        "  static String tr(String lang, String key, [Map<String, Object?> vars = const {}]) {",
        "    final table = lang == 'en' ? en : zhCn;",
        "    var text = table[key] ?? zhCn[key] ?? key;",
        "    vars.forEach((k, v) { text = text.replaceAll('{$k}', '${v ?? ''}'); });",
        "    return text;",
        "  }",
        "}",
        "",
    ])
    return "\n".join(lines)


def write_or_check(path: Path, content: str, check_only: bool) -> bool:
    if check_only:
        return path.is_file() and path.read_text(encoding="utf-8") == content
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8", newline="\n")
    return True


def parse_existing_strings_dart(path: Path) -> dict[str, dict[str, str]]:
    text = path.read_text(encoding="utf-8")
    result: dict[str, dict[str, str]] = {"zh-CN": {}, "en": {}}
    for lang, marker in (("zh-CN", "zhCn = {"), ("en", "en = {")):
        idx = text.find(marker)
        if idx < 0:
            raise RuntimeError(f"cannot find {marker} in {path}")
        end = text.find("\n  };", idx)
        if end < 0:
            raise RuntimeError(f"cannot find closing brace for {marker} in {path}")
        block = text[idx:end]
        for km in re.finditer(r'"([^"]+)"\s*:\s*"((?:\\.|[^"\\])*)"', block):
            key = km.group(1)
            if key in EXCLUDED_I18N_KEYS:
                continue
            raw_val = km.group(2).replace(r"\$", "$")
            result[lang][key] = json.loads(f'"{raw_val}"')
    for lang, extras in EXTRA_I18N.items():
        for k, v in extras.items():
            result[lang][k] = v
    for lang, overrides in OVERRIDE_I18N.items():
        for k, v in overrides.items():
            result[lang][k] = v
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="只检查是否与当前设计同步")
    parser.add_argument("--strings-only", action="store_true", help="无外部 Open Design 目录时仅同步 EXTRA_I18N / OVERRIDE_I18N 到 strings.g.dart")
    parser.add_argument("--source", type=Path, default=None, help="自定义 Open Design 目录")
    args = parser.parse_args()

    if args.strings_only:
        strings_path = DESKTOP_DIR / "lib" / "l10n" / "strings.g.dart"
        dicts, _ = prune_unused_i18n(parse_existing_strings_dart(strings_path))
        strings_dart = render_strings_dart(dicts)
        ok = write_or_check(strings_path, strings_dart, args.check)
        if args.check and not ok:
            print("Strings sync mismatch! Run: python -X utf8 scripts/sync_open_design.py --strings-only")
            return 1
        print(f"Synced strings.g.dart ({len(dicts['zh-CN'])} zh-CN / {len(dicts['en'])} en strings).")
        return 0

    src = args.source or resolve_source()
    if src is None:
        if args.check:
            print("Design sync skipped: external Open Design directory not found.")
            return 0
        raise SystemExit("Open Design directory not configured. Pass --source <dir> or set OPEN_DESIGN_PROJECT_DIR.")
    review_dir = src / "ziagent-desktop-review"
    template_path = review_dir / "shell-template.js"
    html_path = src / "ziagent-windows-review.html"
    if not html_path.is_file():
        html_path = src / "index.html"

    shadcn_css = (review_dir / "shadcn-tokens.css").read_text(encoding="utf-8")
    workbench_css = (review_dir / "workbench.css").read_text(encoding="utf-8")
    i18n_js = (review_dir / "i18n.js").read_text(encoding="utf-8")
    core_js = (review_dir / "core.js").read_text(encoding="utf-8")
    wordmark_src = template_path.read_text(encoding="utf-8") if template_path.is_file() else html_path.read_text(encoding="utf-8")

    shadcn_vars = extract_css_vars(shadcn_css, r":root")
    light_vars = extract_css_vars(workbench_css, r":root")
    ice_vars = extract_css_vars(workbench_css, r':root\[data-theme-preset="ice"\]')
    dark_vars = extract_css_vars(workbench_css, r':root\[data-theme="dark"\]')
    aurora_themes = extract_aurora_themes(core_js)
    wordmark_paths = extract_home_wordmark_paths(wordmark_src)
    dicts, _ = prune_unused_i18n(extract_i18n_dict(i18n_js))

    icon_map: dict[str, str] = {}
    icon_map.update(extract_js_svg_map(core_js, "PATHS"))
    wb_js_path = review_dir / "workbench.js"
    if wb_js_path.is_file():
        for k, v in extract_js_svg_map(wb_js_path.read_text(encoding="utf-8"), "paths").items():
            icon_map.setdefault(k, v)
    tp_js_path = review_dir / "trace-preview.js"
    if tp_js_path.is_file():
        for k, v in extract_js_svg_map(tp_js_path.read_text(encoding="utf-8"), "svgs").items():
            icon_map.setdefault(k, v)
    for ex in EXCLUDED_ICONS:
        icon_map.pop(ex, None)

    icon_map.setdefault("chevron", icon_map.get("right", '<path d="m9 18 6-6-6-6"/>'))
    icon_map.setdefault("up", '<path d="m18 15-6-6-6 6"/>')
    icon_map.setdefault("more", icon_map.get("more-vertical", icon_map.get("more-vert", '<circle cx="12" cy="5.5" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="18.5" r="1.4" fill="currentColor" stroke="none"/>')))
    icon_map.setdefault("pencil", icon_map.get("edit", '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>'))
    icon_map.setdefault("collapse", icon_map.get("restore", '<rect x="5" y="8" width="11" height="11" rx=".5"/><path d="M8 8V5h11v11h-3"/>'))
    icon_map.setdefault("calendar", '<rect x="3" y="4.5" width="18" height="16.5" rx="2"/><path d="M8 2.5v4M16 2.5v4M3 9.5h18"/>')
    icon_map.setdefault("bar-chart", '<path d="M4 20h16M7 20v-7M12 20V5M17 20v-11"/>')
    icon_map.setdefault("git-branch", '<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="8" r="2.5"/><circle cx="6" cy="18" r="2.5"/><path d="M6 8.5v7M18 10.5a5 5 0 0 1-5 5H8.5"/>')
    icon_map.setdefault("eye", '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>')
    icon_map.setdefault("save", '<path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2Z"/><path d="M17 21v-8H7v8M7 3v5h8"/>')
    icon_map.setdefault("folder-locate", '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/><circle cx="12" cy="13" r="2.2"/><path d="m13.6 14.6 1.9 1.9"/>')
    icon_map.setdefault("file-diff", '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9Z"/><path d="M14 3v6h6M9 13h6M12 10v6M9 18h6"/>')
    icon_map.setdefault("scissors", '<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4 8.12 15.88M14.47 14.48 20 20M8.12 8.12 12 12"/>')
    icon_map.setdefault("paste", '<path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><rect x="8" y="2" width="8" height="4" rx="1"/>')
    icon_map.setdefault("select-all", '<rect x="5" y="5" width="14" height="14" rx="2" stroke-dasharray="3 2"/><path d="M9 9h6M9 12h6M9 15h4"/>')
    icon_map.setdefault("zoom-in", '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 5 5M10.5 7.5v6M7.5 10.5h6"/>')
    icon_map.setdefault("zoom-out", '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 5 5M7.5 10.5h6"/>')
    icon_map.setdefault("split-pane", '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M12 4v16"/>')
    icon_map.setdefault("table", '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18M9 10v10M15 10v10"/>')
    icon_map.setdefault("grid-bg", '<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M9 3v18M15 3v18M3 9h18M3 15h18"/>')
    icon_map.setdefault("pin", '<path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1Z"/>')
    icon_map.setdefault("bookmark", '<path d="M6 4a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v17l-6-4-6 4Z"/>')
    icon_map.setdefault("binary", '<rect x="4.5" y="4.5" width="5" height="6.5" rx="1"/><path d="M15.5 4.5v6.5m-1.5-6.5h1.5m-1.5 6.5h3M6.5 13.5V20M5 13.5h1.5M5 20h3M12 13.5h6V20h-6Z"/>')
    icon_map["mode-plan"] = '<rect x="3.5" y="4" width="6" height="5" rx="1.3"/><rect x="14.5" y="4" width="6" height="5" rx="1.3"/><rect x="14.5" y="15" width="6" height="5" rx="1.3"/><path d="M9.5 6.5h5M6.5 9v8.5h8"/>'
    icon_map["mode-goal"] = '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="4.5"/><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none"/><path d="M12 2.2v2.4M12 19.4v2.4M2.2 12h2.4M19.4 12h2.4"/>'

    tokens_dart = render_design_tokens_dart(
        light_vars, ice_vars, dark_vars, shadcn_vars, aurora_themes, wordmark_paths, src.name
    )
    icons_dart = render_icons_dart(icon_map, src.name)
    strings_dart = render_strings_dart(dicts)

    ok = True
    ok &= write_or_check(DESKTOP_DIR / "lib" / "theme" / "design_tokens.g.dart", tokens_dart, args.check)
    ok &= write_or_check(DESKTOP_DIR / "lib" / "theme" / "icons.g.dart", icons_dart, args.check)
    ok &= write_or_check(DESKTOP_DIR / "lib" / "l10n" / "strings.g.dart", strings_dart, args.check)

    assets_dst = DESKTOP_DIR / "assets" / "images"
    if not args.check:
        assets_dst.mkdir(parents=True, exist_ok=True)
    for asset in ASSET_FILES:
        s_file = review_dir / asset
        d_file = assets_dst / asset
        if not s_file.is_file():
            continue
        if args.check:
            if not d_file.is_file():
                ok = False
            elif hashlib.sha256(s_file.read_bytes()).digest() != hashlib.sha256(d_file.read_bytes()).digest():
                ok = False
        else:
            shutil.copy2(s_file, d_file)

    if args.check:
        if not ok:
            print("Design sync mismatch! Run: python scripts/sync_open_design.py")
            return 1
        print(
            f"Design sync OK ({len(wordmark_paths)} wordmark paths, "
            f"{len(icon_map)} icons, {len(aurora_themes)} aurora themes, "
            f"{len(dicts['zh-CN'])} zh-CN / {len(dicts['en'])} en strings)."
        )
        return 0
    print(
        f"Synced from {src}: {len(wordmark_paths)} wordmark paths, "
        f"{len(icon_map)} icons, {len(aurora_themes)} aurora themes, "
        f"{len(dicts['zh-CN'])} zh-CN / {len(dicts['en'])} en strings."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
