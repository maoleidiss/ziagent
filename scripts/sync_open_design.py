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
        "general.workspace.dailyDesc": "默认按天隔离在 ~/ziagent/YYYY-MM-DD（可点击更改路径自定义目录）",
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
        "models.compact.summaryDesc": "自动压缩默认强制开启；达到该比例时合并摘要较早对话（60%–120%）",
        "models.compact.keepLabel": "保留最近上下文比例",
        "models.compact.keepDesc": "摘要后保留最近对话的窗口占比（1%–40%）",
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

        "updates.note.v0427.title": "v0.42.7 · 单模型上下文实时生效：会话忙碌时也刷新规格，回执与用量按单模型值（Git: aefe5ea）",
        "updates.note.v0427.date": "2026-12-12",
        "updates.note.v0427.items": "修复在设置中单独给某个模型设置上下文上限（如全局默认 500K、单模型 700K）后不实时生效的问题：保存本身没有问题（配置已正确落盘），故障在运行期——会话忙碌时模型目录重载会跳过连接规格刷新，该会话一直沿用旧规格（即旧的全局值），且之后没有任何补刷；现在忙碌会话在同一模型下也会同步刷新规格，下一轮对话即按新上限（在途轮次不受影响）。同时修复两处兜底显示：会话视图在没有连接时改为按当前模型解析单模型上限（不再直接取全局默认），/new 开场回执在缺少会话上限时也先按所选模型的单独设置解析，解析不到才回退全局默认。",
        "updates.note.v0425.title": "v0.42.5 · Bot 侧栏收拾：删会话数徽标、悬停不位移、话题行与会话行同款、点击在右区打开（Git: 0500709）",
        "updates.note.v0425.date": "2026-12-12",
        "updates.note.v0425.items": "左侧 Bot 列表每行右上角的会话数数字徽标已删除，展开只留纯箭头；悬停时新建话题/更多操作改为固定槽位淡入，不再挤压标题产生位移，去掉箭头的白色药丸底。Bot 展开后的话题行与会话区按时间/项目分组的会话行统一风格：相同的内边距、字号字重、状态图标尺寸与悬停参数，行尾时间与更多按钮不再互相替换跳动；「新建话题会话」行不再是蓝色填充块，改为与普通行一致的悬停底色。点击 Bot 或任一话题会话现在在右侧内容区打开对话（与会话行同一路径），左侧只保留导航目录，不再在侧边栏内嵌打开 Bot 对话，右键菜单的打开单聊/开启新话题同样进右区。输入栏底部的工作目录不再被固定上限截断：只要不挤压右侧缓存命中率与生成速度等状态项，目录会占满剩余空间完整显示。",
        "updates.note.v0421.title": "v0.42.1 · 分屏扩到 4×3：顶栏内嵌首窗格标签、「一键平分」单图标、图片居中（Git: 9dad764）",
        "updates.note.v0421.date": "2026-12-12",
        "updates.note.v0421.items": "分屏网格从 3×2 扩到 4 列×3 行共 12 窗格：列插入、行插入、拖拽落点改为三段、列宽行高权重均按新网格泛化，旧布局数据自动补齐到新尺寸。分屏模式删除顶栏左侧提示徽章，首窗格（左上）标签栏直接放进窗口顶栏，与最小化/最大化/关闭按钮同行融合，顶部不再空置一行；「一键平分」改为单图标按钮（悬停仍有说明）。聊天区模型图片（Markdown 图与附件图）默认居中呈现。删除分屏选中窗格的品牌色描边、观感与单屏一致；首窗格标签栏只构建一份、每个窗格继续独立重绘边界，进一步降低多窗格内存与绘制开销。",
        "updates.note.v0420.title": "v0.42.0 · 远程与本地统一：分组菜单同基座、设置瘦身、模型弹窗获取与密钥回显（Git: 6cc4303）",
        "updates.note.v0420.date": "2026-12-12",
        "updates.note.v0420.items": "左侧栏远程渠道会话并入与本地会话同一套分组、置顶与右键菜单（纯时间模式同桶、项目模式按渠道成组），预览文件标签与会话标签共用一套右键菜单，远程预览读取与本地共用单管线。设置页删除各分类同名说明行；通用页合并「Enter 键行为」与「发送快捷键」为一行、执行类选项收纳进可展开组，并新增「开机自启」（升级后注册路径自动对账）。主题页主区只留背板模糊与饱和度滑条，填充、高光与壁纸透映收进「高级质感」，滑条改为拇指在轨道内的样式。模型页只保留「获取模型列表」按钮，点开居中大弹窗勾选添加，添加后在下方逐项调节；已保存的 API 密钥在本机设置中可回显查看，远程通道仍只给掩码片段。",
        "updates.note.v04040.title": "v0.40.40 · 远程 /new 回执焕新：新会话状态一目了然（Git: 90d025b）",
        "updates.note.v04040.date": "2026-12-12",
        "updates.note.v04040.items": "远程聊天发送 /new 时，回执改成结构化清单：首行确认新会话已开启，随后逐项列出会话序号、新会话实际使用的模型、供应商与端点、上下文上限（如 400K tokens 的短格式）与思考强度，下方给出下一步（直接发消息开始新对话、/sessions 查看、/resume 编号切回）。状态按新会话本身解析，不再沿用旧会话里临时切换的模型；取不到的项直接省略、不编造。旧会话还有任务在进行时回执会明确提醒它会在旧会话继续完成、互不影响；空闲时不再提这句噪音。",
        "updates.note.v04046.title": "v0.40.46 · 附件送达回执进会话：模型知道每个渠道的发送成败（Git: 1697ef2）",
        "updates.note.v04046.date": "2026-12-12",
        "updates.note.v04046.items": "四个渠道的附件发送函数（Telegram/Discord/飞书/QQ）改为返回投递结果：成功计数与失败标题；发送完成后回执以动态段注入对应会话，模型下一轮即可知道「成功 N 个；失败：某文件」，不再靠猜测。用户侧的失败说明文本保持不变；微信渠道本就只在文本中列出附件名、不实际发媒体，未改动；新增按名查会话 ID 的接口供回执定位。",
        "updates.note.v04045.title": "v0.40.45 · 上下文水位提醒也删除：模型侧不再出现任何长度数字（Git: e048c29）",
        "updates.note.v04045.date": "2026-12-12",
        "updates.note.v04045.items": "承接上一版的长度不可见：删除质量层在利用率过 60%/75% 时往模型叠加层塞入的「~75% used（已用/上限 tokens）」水位提醒——那是最后一个主动把实时长度送到模型眼前的通道。至此模型侧的每轮注入行、状态字段、探针章节、工具摘要后缀与水位提醒全部清除；长度只存在于界面 /context 与内部压缩估算。",
        "updates.note.v04044.title": "v0.40.44 · 模型不再被上下文百分比催促，网关事件带载荷（Git: 3b0550b）",
        "updates.note.v04044.date": "2026-12-12",
        "updates.note.v04044.items": "模型侧彻底删除实时上下文长度可见面：进化状态与摘要不再带已用/上限/百分比/累计token，探针删除 context 与 usage 两节，工具摘要去掉 ctx 后缀，契约测试改为断言长度字段缺席；界面侧 /context 与内部压缩估算不受影响。网关事件广播升级为带载荷增量（平台+状态）：hub 通知、渠道状态变更、配对门通知、iroh 到期都发结构化 delta，presence 订阅端优先消费 delta、聚合/滞后时回退快照 diff，IPC 推送消费者同步适配。",
        "updates.note.v04042.title": "v0.40.42 · 调度解耦与真工具限制：轻量档硬门禁、适配器共用件收敛（Git: ce42157）",
        "updates.note.v04042.date": "2026-12-12",
        "updates.note.v04042.items": "调度执行面解耦：新增 ScheduleHost trait，runner 不再直接依赖具体会话管理器，默认执行逻辑（预算/模型指令、提交、等待收尾）收进 trait；轻量档从兜底预算升级为真限制——新增 ToolTierLimit 组件，light 会话只允许常驻核心工具，tool_search 激活与 PTC 调用两道门禁都拦截越界工具（与 HTTP 前缀冻结是两个独立机制，契约测试曾抓到混淆并已修正）；适配器错误提取与用量判定收敛到 support 共用层；删除每轮上下文占比注入行（模型会把百分比当截止线而赶工，改为需要时用探针/status 自查）。",
        "updates.note.v04043.title": "v0.40.43 · 内存大瘦身：浏览器预览后台休眠、守护进程空闲归还内存（Git: 80eb42c）",
        "updates.note.v04043.date": "2026-12-12",
        "updates.note.v04043.items": "本轮实测进程内存：桌面端本体私有工作集约 167MB、守护进程约 56MB，但网页预览的 WebView2 进程树在浏览器标签不活跃时仍常驻约 304MB 工作集，是占用最大头。本次改造：预览窗格把「当前是否激活标签」真实告知网页预览（此前只反映菜单是否打开），非激活标签 2 秒后销毁 WebView2、窗口不可见 5 秒后销毁、失焦 60 秒后销毁，回到前台自动重建（页面重载一次，换取后台近零驻留），重建路径加隐藏守卫防后台回潮；守护端休眠回收器在全部会话空闲满 5 分钟时做一次深度内存修剪（强制回收分配器囤积页并收紧工作集），忙时不触发。",
        "updates.note.v04041.title": "v0.40.41 · 截图能对准预览标签：按标签裁图，守护进程真正更新（Git: 013a8b8）",
        "updates.note.v04041.date": "2026-12-12",
        "updates.note.v04041.items": "定向截图第二阶段：桌面端预览窗格每帧后量取内容区坐标并随回执上报（仅当前可见标签有坐标），截图工具新增 tab_id 参数按上报坐标×显示缩放裁图并在回执带 tab_bounds。工具注册改能读预览状态的形态。另修复安装脚本防呆：-DesktopOnly 与 -Serve 同给时明确警告守护进程构建会被跳过（此前桌面更新了、守护进程仍是旧版的真实事故）。",
        "updates.note.v04039.title": "v0.40.39 · 模型能自查状态、渠道变化会推送：新增 probe 探针、定向截图裁剪、定时轻量档（Git: 55a3318）",
        "updates.note.v04039.date": "2026-12-11",
        "updates.note.v04039.items": "第二批剩余与第三批首波：新增模型侧只读 probe 工具（当前模式、上下文用量与状态、子代理与 Bot 列表、最近事件尾，纯状态读取不触发命令）；网关渠道状态变化经动态段推送到全部活会话，模型下一轮能看到哪个渠道上线/离线；定时任务新增 light 轻量档（isolated 会话默认 low effort + 小预算兜底，工具到桥到调度全链路透传）；截图工具支持 rect/relative 后裁剪（PNG 解码裁剪在工具库实现并有单测），回执带 crop_applied；命令服务巨型文件拆为 root/apply/slash 三个子模块；Pricing 与 Cost 分工文档钉死；新增前缀契约门禁脚本与变更预算说明；harness 解耦与事件总线计划落盘 docs/design。",
        "updates.note.v04038.title": "v0.40.38 · 模式切换会通知、bench 多一层语法实检（Git: 9254a72）",
        "updates.note.v04038.date": "2026-12-11",
        "updates.note.v04038.items": "模式进入/退出与切回 normal 时，运行时会推送一条通知，模型下一轮明确知道自己换了模式（此前只有 overlay 文本可倒推）。evolve bench 对 compiled_ptc_skill 追加一层真实语法编译检查（rquickjs new Function 求值），语法不过则 bench 不通过，并回 syntax_check 字段。",
        "updates.note.v04037.title": "v0.40.37 · 报错会指路、记忆不重复、回滚退得干净：PTC 失败留摘要，终端输出先净化（Git: 9979d27 / 92e7aa2）",
        "updates.note.v04037.date": "2026-12-11",
        "updates.note.v04037.items": "第一批收尾：报错统一给下一步（edit 附最接近文本、搜索无结果建议放宽、artifacts 假引用指路列表、verify observed 语义、SSRF 拦截提示本地服务走终端）；会话召回排除本次查询自身、摘要默认只回最相关 3 条；记忆召回加时近衰减、新记忆与旧条目高度相似时回 similar_existing 提醒合并，session 作用域标记为废弃别名建议改走 artifact 无损召回；待办注入只显示未完成步；进化淘汰（prune）逐个返回退役理由，摩擦上报与技能转正都会在下一轮以系统提醒回执。联网搜索结果按规范化 URL 去重、图片只回计数。前缀系统提示升至 v22。第二批核心：Bot 快照纳入记忆文件，回滚逐项回 restored/not_restored 且回执写明（如旧快照未捕获记忆会明说未退），update_self 描述与实际边界对齐；PTC 脚本句柄化失败分账（bashSafe 已捕获失败不再污染 failed_calls），失败脚本顶层回 partial_results 成功摘要免工件考古；bash 输出剥离行首 CLIXML 残片并标记 stream_trusted，技能转正与淘汰下一轮提醒回执。",
        "updates.note.v04035.title": "v0.40.35 · 状态可见与提示瘦身：知道当前模式与上下文占用，Plan 不再硬拦写文件（Git: 59a2e6a）",
        "updates.note.v04035.date": "2026-12-11",
        "updates.note.v04035.items": "修复模型对自己状态无感知的问题：运行上下文新增当前模式（plan/explore/ultrathink/swarm 组合）与用户轮次标签，进化状态新增一句话摘要（模式、上下文占比、摩擦与草案计数、最近摩擦、自动整合时间），模型不必再翻全量台账。Plan 模式删除对 write/edit 的运行时硬拦截（此前只拦直连工具、bash 照样能写，是堵不住又碍事的假门），改软性引导。系统提示升至 v21 并瘦身，删通用说教条文，只留本工具链特有机制；技能路由检查不再拿技能跟自己比对重叠。",
        "updates.note.v04036.title": "v0.40.36 · 会话置顶：左栏置顶组与标签置顶/取消置顶（Git: 5062b2d, 37978ac）",
        "updates.note.v04036.date": "2026-12-11",
        "updates.note.v04036.items": "新增会话置顶：左栏会话行右键菜单新增置顶/取消置顶，置顶会话在任意分组模式下单独成组排在最上方（可折叠）并带图钉标记；顶栏与分屏窗格的会话标签右键菜单同步置顶/取消置顶，置顶标签带图钉排到最前，取消后落到其余置顶之后。置顶按后端分别持久化，重启不丢。",
        "updates.note.v04034.title": "v0.40.34 · 图片缓存回收后不再空白：历史图片补齐内容引用并可回源（Git: 0ea6bf1）",
        "updates.note.v04034.date": "2026-12-11",
        "updates.note.v04034.items": "修复用户图片在对话里过一段时间变成空白、点击侧边栏提示不可预览的问题：历史中的用户图片以 blob 内容引用形式保存、没有随附读取引用，内存缓存被空闲回收后无从回源。服务端投影时按引用从会话存储补齐带真实大小的内容引用（读取会校验长度与哈希），前端再加本地 blob 文件兜底读取，纯字节的图片预览标签隐藏时不再被回收字节。取图返回为空时现在会写日志便于定位。",
        "updates.note.v04033.title": "v0.40.33 · 终端输入修复：字母数字不再无回显（Git: fe69d26）",
        "updates.note.v04033.date": "2026-12-11",
        "updates.note.v04033.items": "修复侧边终端完全无法打字的问题：回车/方向键走键盘直达通道所以有反应，字母数字走系统输入法通道，此前只转发已提交文本且不回写确认状态，Windows 输入法下每个字符都停留在预编辑状态被丢弃。现在预编辑字符立即转发进终端（删改时自动退格对账），并向平台回写确认后的编辑状态（带去重防回环），中文拼音选字替换同样对账。",
        "updates.note.v04032.title": "v0.40.32 · 写作预览统一升级：AI 改稿实时同步、自动保存、Word 正文可编辑（Git: 3ffbc42）",
        "updates.note.v04032.date": "2026-12-11",
        "updates.note.v04032.items": "对照成熟编辑器的三态模型（源码/预览/分栏）与本仓缺口一次性补齐：TXT/Markdown/代码/JSON 预览新增本地文件变更轮询—左侧 AI 改稿或外部程序改文件时，未编辑的右侧正文静默自动重载，正在手敲时绝不覆盖、只弹冲突横幅让用户选重载或覆盖；新增自动保存开关（散文类 TXT/Markdown 默认开，代码/JSON 默认关需手动开，防误触改行为），写作模式（TXT/Markdown 正文宽行距、无行号、大字号排版），状态栏行列/字数/字符/行数/保存状态，JSON 一键格式化。Word 预览从纯阅读升级为三态：阅读/分栏/编辑正文共用同一正文缓冲，标题、列表、粗体、表格可手敲修改并回写为新 docx（首次保存自动备份 .bak，复杂样式与图片简化），带查找、外部变更自动重载、冲突保护与字数统计；PPT/EPUB 保持阅读并支持一键重载跟随外部修改。",
        "updates.note.v04031.title": "v0.40.31 · PTC 同文件调用自动串行与修改批次守则（Git: 5660d3a）",
        "updates.note.v04031.date": "2026-12-11",
        "updates.note.v04031.items": "修复 PTC 混合顺序与并行修改的隐患：直连批量有按文件足迹的因果排序保护，PTC 内部调用此前没有——同文件平行编辑是真并发执行，可能互相覆盖丢更新。现宿主在脚本提交层按路径串行化：与在途调用路径冲突的文件操作（编辑/写入/读取）自动挂起、按提交顺序在冲突解除后执行，不同文件仍全速并行。同步写入模型守则：修改批次只跨不同文件并行，同文件多处改动用一次多 edits 调用或逐个 await 顺序执行，批次用 allSettled 收集逐文件结果并回读验证（中途失败时先前的编辑已生效，无事务回滚）。",
        "updates.note.v04030.title": "v0.40.30 · 批量阈值调高与 PTC 内编辑改动归集（Git: 4690567）",
        "updates.note.v04030.date": "2026-12-11",
        "updates.note.v04030.items": "按反馈调高批量门槛：直连工具一轮并行以 5–8 个以上为目标，PTC 一次编排以十几个起步、常规大批量是几十到几百个调用（mapLimit/批量循环），系统提示、工具说明与自动效率提示三处同步。PTC 内编辑统计补齐：编辑/写入按真实执行次数计入活动行「修改 N」；此前内部编辑的改动文件数据在宿主回收时被丢弃、只在回合末尾单独出现，现按路径合并后归集到 PTC 那一行呈现，计数与明细同源。",
        "updates.note.v04028.title": "v0.40.28 · PTC 编排计数改真实执行次数并纠正单次调用误导（Git: 6a75ee0）",
        "updates.note.v04028.date": "2026-12-11",
        "updates.note.v04028.items": "修复桌面活动行“PTC 一次编排共调用 1 个工具”的误导显示：此前步数按脚本文本里写了几次调用静态计数，循环或 mapLimit 里真实跑了几十次只显示 1 次；现宿主按真实执行逐工具累加次数，结算时活动行按真实次数呈现。同步纠正给模型的提示：工具说明、内置示例与自动效率提示原来在教“每个读取包一次 PTC”，现统一为一次编排批量 4 个以上调用（Promise.all/mapLimit），单个调用直接用直连工具、禁止单调用包 PTC。",
        "updates.note.v04026.title": "v0.40.26 · 远程斜杠命令全渠道上线：切模型/新会话/压缩/停止（Git: f81e60e）",
        "updates.note.v04026.date": "2026-12-11",
        "updates.note.v04026.items": "在 QQ、Telegram、Discord、飞书、微信、企业微信的远程聊天里，现在可以直接用斜杠命令控制当前会话，无需回桌面端：/status 查看模型与上下文状态；/model 查看模型列表并用编号或名称片段切换模型（仅当前远程会话，正忙时明确提示）；/effort 查看或设置思考强度；/new 开启新会话、/sessions 查看列表、/resume 编号切回、/history 看聊天记录；/compact 压缩上下文（完成后回执释放的 tokens 与新用量）、/uncompact 撤销压缩、/context 看上下文用量、/stop 停止当前任务；/help 查看全部指令。命令由网关直接执行不经过模型，失败都会说明原因；带正文的斜杠（如以 /swarm 开头交办任务）不受影响照常交给模型。QQ 原有的会话列表/切换/历史能力已泛化到全部渠道，旧会话与指针保持兼容。",
        "updates.note.v04025.title": "v0.40.25 · WSL 后端会话历史隔离、桥接握手放宽（Git: 6cee154）",
        "updates.note.v04025.date": "2026-12-11",
        "updates.note.v04025.items": "修复 Windows / WSL2 双后端切换的数据隔离：WSL 守护进程会扫到同一块盘上的 Windows 工作区（/mnt/<盘符>/…，如仓库 .ziagent/sessions 里由 Windows 端创建的会话），此前这些历史会话会混进 WSL 后端的左侧列表；现桌面端在接收会话目录时按后端归属过滤——WSL 后端只看 Linux 原生路径（/home/…）会话，本机后端只看 Windows 路径会话，当前打开的会话不受影响。另修复 WSL 桥接握手 3 秒超时太紧：冷启动时守护进程扫目录回包可能超过 3 秒，首次切换必超时并落到断开态（模型目录为空、看似未配置模型）；桥接通道握手现放宽到 15 秒。WSL 端模型配置（~/.ziagent/config.json 与 local/provider_secrets.json）与 Windows 端保持一模一样，Go 供应商 muse-ember-1.1-free 已实测连通。",
        "updates.note.v04024.title": "v0.40.24 · 网关全渠道富媒体收发与过程信息聚合（Git: 6c978df）",
        "updates.note.v04024.date": "2026-12-11",
        "updates.note.v04024.items": "全面检查并修复 QQ、Telegram、Discord、飞书、微信（iLink/企业微信）等远程网关的富媒体收发：此前除 QQ 外其余渠道的图片/文件/语音入站被静默丢弃、出站只发文本，工具生成的截图与图片也因只取最后一段答复而丢失，本地产物附件无法定位。现统一收集全轮附件并解析本地产物，Telegram/Discord/飞书默认支持图片、视频、语音与任意文件收发，发送失败与入站下载失败都会回执说明（含原因），不再静默；微信（含企业微信）因加密下载协议限制，媒体来信会形成注记回复、出站附件会明确提示无法发送。模型也可在最终答复中用 [附加 file: 本机绝对路径] 一行把任意文件（如 HTML 报告）发到当前聊天。过程信息改为聚合呈现：工具状态合并为一句话小结（短任务不发、长任务限频），阶段性语句直接发出，草稿渠道状态并入同一条消息滚动更新，不再逐条刷屏。",
        "updates.note.v04023.title": "v0.40.23 · 待办星轨换黑灰星空色、悬停卡片稳定不闪退（Git: fc88b44）",
        "updates.note.v04023.date": "2026-12-11",
        "updates.note.v04023.items": "待办星轨视觉与交互优化：轨道节点与卡片中的星由绿色/品牌色改为黑灰深邃星空色系——已完成银白实星、进行中亮白星带柔光、待执行暗灰空心星，阻塞保留语义红；轨道扫光与星光粒子本就是银白灰阶，与新星色浑然一体。悬停展开逻辑修正：离开箭头按钮到卡片之间约 25px 的空隙此前只有 140ms 宽限，移动稍慢就在半路消失、动画期间站位变化时还时灵时不灵；现宽限放宽到 500ms 且进入卡片即接管悬停状态（离开箭头或返回箭头都会重置计时），缓缓移动到卡片也能稳定呈现，真正离开后才收起",
        "updates.note.v04022.title": "v0.40.22 · 按 Esc 直接停止正在运行的会话（分屏停焦点窗格、弹窗打开不误停）（Git: c477b5c）",
        "updates.note.v04022.date": "2026-12-11",
        "updates.note.v04022.items": "停止运行新增键盘快捷键：运行中直接按 Esc 即可停止当前会话，无需再移鼠标点停止按钮（输入框里有草稿字时也能停，不与发送抢按钮）。分屏时停的是焦点窗格的会话，该窗格没在运行时回退到全局活动会话；新建弹窗打开或设置页打开时 Esc 不会误停后台运行，群聊窗格按 Esc 不误停成员；没有运行时按 Esc 无任何副作用",
        "updates.note.v04021.title": "v0.40.21 · 拖拽文件按窗格落位：鼠标在哪窗格就附加到哪窗格（Git: 7cdfdf6）",
        "updates.note.v04021.date": "2026-12-11",
        "updates.note.v04021.items": "外部文件拖放按窗格承接根治：旧实现是整窗一个拖放区，悬停提示笼统写着添加到当前对话，分屏下根本不知道文件会落到哪个对话，且拖到右侧区域还会被猜测成预览打开。现改为每个窗格独立承接——鼠标悬停哪个窗格，哪个窗格就亮起边框并提示释放以添加到此对话；松手后文件（图片、文档、任意文件与文件夹）直接附加到该窗格对话的输入区附件并自动聚焦该窗格；拖到预览窗格才在预览中打开；拖到群聊窗格会明确提示暂不支持附件请拖到普通对话。单屏与停靠预览布局同样按窗格落位",
        "updates.note.v04017.title": "v0.40.17 · PTC 活动行直写「一次编排共调用 N 个工具（分类明细）」：总数与每类次数在过程里一眼可见（Git: c3d55f9）",
        "updates.note.v04017.date": "2026-12-11",
        "updates.note.v04017.items": "活动组件文案按用户反馈再改：步骤头由「并行调用」改为「PTC 一次编排 · 共调用 N 个工具（读取 8 · 搜索 4 · 命令 5）」，回合汇总头同步改为「PTC 一次编排共调用 M 个工具（分类明细）」，运行中提示改为「正在用 PTC 批量调用工具」——PTC 关键词、一次性编排的工具总数与各类别次数在活动过程中直接可见，不再需要展开猜测",
        "updates.note.v04016.title": "v0.40.16 · 分屏拖拽不再一按就触发、选中标签去掉描边融于窗口（Git: 8fd09e3）",
        "updates.note.v04016.date": "2026-12-11",
        "updates.note.v04016.items": "分屏拖拽触发收紧：整窗拖拽的启动门槛由移动 8 像素提高到 20 像素，普普通通的点击或按住标签栏空白不再误触，只有按住并明确拖动才会进入拖拽；拖拽跟随快照去掉放大弹入动画（原 1.08 倍缩放弹出像放大镜），改为稳定大小跟随鼠标；预览窗格顶栏的整窗拖拽同步收紧|选中标签描边去除：顶部窗口标签栏的选中标签不再有主题色边框与顶部高光描边，只靠更亮的玻璃底色与加粗文字区分，底部与下方窗格无缝衔接，自然融于窗口",
        "updates.note.v04014.title": "v0.40.14 · 右键菜单跟随鼠标与顶栏空白菜单、预览标签收敛、目录树可点击渲染（Git: d3959da）",
        "updates.note.v04014.date": "2026-12-11",
        "updates.note.v04014.items": "弹窗跟随鼠标根治：输入框与内容区右键菜单此前按选区/光标位置弹出（在输入框空白处右键会飞到光标处、甚至屏幕中央），现捕获真实右键按下位置紧贴鼠标弹出；全局排查其余弹窗（标签/侧栏/窗格/预览/终端右键菜单均已按指针落点或控件锚点正确弹出，拖选浮条按选区弹出属预期）|顶栏标签空白区右键菜单：新建对话、终端/浏览器标签、当前标签在新窗口打开、打开空白新窗口、关闭当前/其他/全部标签，全部紧贴鼠标出现|预览标签收敛：分屏与预览的加号菜单只保留新建对话、终端、浏览器——代码/文档/图片/群任务/子代理标签不再提供空创建入口，改为点击对话中的文件/交付物或 AI 自动产出时自适应出现并呈现真实内容|目录树渲染：结构化输出中的目录树（树形符号或缩进路径清单）渲染为层级分明的可点击目录，点文件在预览中定位打开、点目录直接跳转，右键支持打开预览、用默认应用打开、跳转到目录、复制路径",
        "updates.note.v04013.title": "v0.40.13 · 活动行与回合汇总补全 PTC 分类明细（读取/搜索/命令/修改各多少次一目了然）（Git: 81840c3）",
        "updates.note.v04013.date": "2026-12-11",
        "updates.note.v04013.items": "活动内呈现再进一步：回合汇总头由只有总数改为「批量并行调用 M 次工具（读取 8 · 搜索 4 · 命令 5）」分类明细齐全，步骤头并行调用构成展示全部分类计数（不再只前三类），展开详情仍可看每个工具名与次数；用户无需展开即可从汇总与步骤行直接读出总共调用多少次、各类型各是多少",
        "updates.note.v04012.title": "v0.40.12 · PTC 呈现收回活动过程内部（通俗类别词、计数不再被截断）与侧边栏标题层级调匀（Git: fc539fe）",
        "updates.note.v04012.date": "2026-12-11",
        "updates.note.v04012.items": "PTC 只在 Agent 活动过程中呈现：撤掉回合改动总览卡片里的 PTC 摘要行，活动步骤头改为通俗说法「并行调用 · 共 N 次（读取 8 · 搜索 4）」、汇总头改为「批量并行调用 M 次工具」，展开详情保留工具名芯片与各自次数；修复计数失真——结算时不再从被截断的展示参数重提取（保留开始时从完整脚本提取的构成，仅更新状态），括号写法 tools['x']( 同样计入，数十次并行调用如实计数|侧边栏标题层级调匀：按时间/按项目分区标题字号与对比度提升，时间桶标题提级到与项目标题更协调的尺寸与粗细，整体层级分明不割裂",
        "updates.note.v04011.title": "v0.40.11 · 已保存渠道后端启动自动连接：QQ/微信等不再重启后休眠（Git: 8771269）",
        "updates.note.v04011.date": "2026-12-11",
        "updates.note.v04011.items": "远程连接自动重连：已保存凭据且未被主动断开的消息平台（QQ、微信/企业微信、飞书、Telegram、Discord）在后端启动时自动建立连接，无需再打开设置逐个点击连接；旧存量档案默认视为启用、平滑兼容。新增启用意愿持久化：点击断开并休眠会记住该选择、重启保持休眠（凭据保留、可一键重连），点击连接则重新启用为自动连接；从未配置的渠道依然零启动成本完全休眠",
        "updates.note.v04020.title": "v0.40.20 · 停止按钮换装灰点粒子地球（Git: c3af733）",
        "updates.note.v04020.date": "2026-12-11",
        "updates.note.v04020.items": "停止按钮由线条地球改为粒子球体：190 个灰点按球面均匀分布、倾斜自转，点的大小与透明度按纵深分层，呈现立体旋转的灰点球面；仍在淡色玻璃钮底上，中央小方块保留停止语义，仅忙碌时转动，空闲与窗口隐藏零动画开销。",
        "updates.note.v04018.title": "v0.40.18 · 集群命名全仓统一与 Swarm 注入强化为强制委派（Git: 416ffbf）",
        "updates.note.v04018.date": "2026-12-11",
        "updates.note.v04018.items": "此前同一模式在菜单里叫「集群」、标签里叫「蜂群」、斜杠行里叫「多代理协作」，现用户可见名称全仓统一为「集群 / Swarm」：共享命令注册表、桌面斜杠行、手机端模式菜单与标签、后端帮助说明同步对齐。实测开启集群后模型仍单干的根因不在链路——前端开关、发送前缀、后端同轮应用模式与提示刷新经核查全部畅通，问题出在注入文本只有一句许可式表述且没点名工具。现强化为强制令：先拆分独立子任务、用 agent 批量并行委派（上限默认 16）、经共享看板与任务板协调、根会话汇总后作答，仅琐碎或严格串行部分允许单干；新增后端单元测试钉住该注入文本。",
        "updates.note.v04015.title": "v0.40.15 · 斜杠命令恢复人话、加号菜单补集群、浅色淡染与旋转地球停止按钮（Git: 1784d24）",
        "updates.note.v04015.date": "2026-12-11",
        "updates.note.v04015.items": "斜杠命令面板此前满屏 composer.cmd.* 内部键名：根因是文案同步裁剪未把共享包里的命令注册表纳入引用扫描而误删词条，现已把斜杠命令两组前缀加入动态白名单并扩大扫描到共享包，17 条命令中英文全部恢复人话且行内改成人话名领头；加号菜单新增「集群」模式行（与 /swarm 同一开关、可叠加）；方案丙浅色调：橙/冰主题背板烘焙时往品牌色淡染一档（仍以白为主）、输入框浅色渐变掺品牌晕、Todo 状态改语义色（完成绿/进行中品牌色/受阻红）、底栏数字加深、缓存与速率图标改品牌色、上下文占用率低档改品牌色；停止按钮由红色实心圆换成淡色玻璃球（白黑灰配色），忙碌时球内地球经线缓慢旋转、中央小方块保留停止语义，空闲零动画开销",
        "updates.note.v04010.title": "v0.40.10 · 飞书扫码改版修复：待授权响应不再误杀轮询，Telegram/Discord 网关韧性加固（Git: 5d3f7c6）",
        "updates.note.v04010.date": "2026-12-11",
        "updates.note.v04010.items": "飞书/Lark 扫码创建机器人修复：设备流轮询的 authorization_pending 以 HTTP 400 返回属协议内正常响应，旧代码按状态码判失败导致二维码还没扫就报异常终止——现按任意状态解析错误体分类（待授权继续轮询、slow_down 自动退避、拒绝/过期明确提示），瞬时网络错误退避后续轮询不再整单作废；Telegram 长轮询：getUpdates 返回 409 冲突/429 限流或传输失败时旧代码无等待紧循环，现按错误码退避重试，401 鉴权失效明确报错；Discord 网关：收到 READY 后才标记已连接（不再假连接），4014 意图权限与 4004 Token 失效给出可操作提示，网关 op 7 重连要求走既有退避重连|桌面端玻璃模糊根治（Git: 8fa0530）：设置里的高斯模糊强度旧实现只在壁纸透映开启时以 0.72–1.0 倍系数间接动透明度，默认拖满也毫无变化；玻璃透明度曲线被 clamp 到几乎不动、透光饱和度被着色器衰减 72%。现极光背板改为烘焙时真实高斯模糊（低清离屏加缓存键，静置零开销）、饱和混合由 0.28 提升到 0.8、六层面板透明度曲线全部拉宽并删除从未生效的死参数，壁纸透映与背板模糊彻底解耦更名，设置拆为应用玻璃与桌面透映两组，滑条去重与保存去抖消除拖拽重复重建与每 tick 写盘",
        "updates.note.v0409.title": "v0.40.9 · 手机端远程体验大修：STUN 打洞与局域网发现直连、熄屏保活、中继健康级联与会话抽屉四模式对齐（Git: caa55fb / 9f129bb / d26544d / ce55cd3 / 30dc79d / 82648a5 / c80c17d / 78b8af4）",
        "updates.note.v0409.date": "2026-12-11",
        "updates.note.v0409.items": "手机端连接提速（Mobile v1.18.0，共用服务端移动接口）：双端 STUN 预探同端口复用打开锥形 NAT 直连、零依赖局域网广播发现使同 Wi-Fi 免二维码地址过期并可从中继自动升级直连、QUIC 交互档（Cubic 512KiB 初始窗/4MiB 连接窗/3s 心跳）与双路竞速连接去掉注册等待的截断浪费、自定义中继多地址并发探活全部不可达时自动回退免费 n0（无需自建服务器）、移动端 QUIC 身份持久化；熄屏 PARTIAL_WAKE_LOCK 保活与 Android 15+ 前台服务配额自愈解决退后台后连接时好时坏；回前台同步分级（目录 epoch 短路、个人同步与会话预热延后）消除首屏卡顿；设置页心电图改用真实 Ping/Pong RTT 与抖动并新增链路诊断与一键复制报告|会话抽屉对齐桌面端：按时间/按项目/时间→项目/项目→时间四种分组且模式与展开态持久化、抽屉内会话/Bot 页签、底部归档（含计数）与连接快捷入口、会话行相对时间与待答角标",
        "updates.note.v0408.title": "v0.40.8 · PTC 子调用在活动组件直观呈现（步骤头/汇总/子步芯片/回合总览常驻）与侧边栏分组超过 6 条改为无提示滑轮收纳视口（Git: 398c550）",
        "updates.note.v0408.date": "2026-12-11",
        "updates.note.v0408.items": "PTC 编排呈现升级：后端子步提取由仅 chain() 扩围到 tools.*/skills.* 调用点并按名聚合计数，步骤头由「执行脚本」改为「PTC 编排 + 子调用构成（如 readRaw×3 · search×2）」，汇总头显示「PTC 编排 N 次脚本 · 子调用 M 个工具」，展开详情的子步芯片按名称聚合计数（失败优先、上限 12 类），回合改动总览新增 PTC 摘要常驻行——纯读取型 PTC 无文件改动时卡片同样在回合收尾后呈现调用构成|侧边栏分组收纳：按时间/按项目等分组超过 6 条时改为固定高度内层视口（仅约 6 行），余项随鼠标滑轮在组内自然向下滑动滑出、向上滑回，滚至组内顶/底时余量交接外层主列表，无任何展开提示行；活动会话在组内靠后时视口初始偏移直达其所在页，内层 builder 仅构建可视区行",
        "updates.note.v0407.title": "v0.40.7 · 侧边栏预览灰雾根治（移除拖拽幽灵不透明层）与每个预览文件独立标签统一至窗口标签栏（Git: 7170b94）",
        "updates.note.v0407.date": "2026-12-11",
        "updates.note.v0407.items": "灰雾根治：分屏槽位拖拽时源窗格曾以22%不透明幽灵层罩住整窗，任一拖拽结束/取消回调遗漏（松手窗外、识别器仲裁取消、拖拽中途开预览重建）都会让拖拽态永久残留、预览等窗格一直灰雾且不可点击（v0.40.5补取消回调后仍复现）——现彻底移除该呈现：源窗格拖拽中始终完全不透明可交互、仅保留品牌描边，拖拽反馈由跟随快照承担；停靠预览淡入由TweenAnimationBuilder中间透明度改必然收敛的AnimatedOpacity/AnimatedContainer|预览标签统一：分屏预览窗格不再豁免窗口标签栏，每个预览文件/diff/终端/文档/图片/浏览器都展开为独立标签常驻栏内、各自带常驻×关闭按钮，选中/关闭/关其他/新窗/分屏均与普通会话标签同构直达预览存储；停靠预览的标签pill同样常驻关闭按钮；+新建菜单补齐文档/图片/群任务/子代理，展开/还原宽度的动作迁入窗格标签栏尾部",
        "updates.note.v0406.title": "v0.40.6 · 回滚侧栏顶部至原样：删除品牌行三分段导航与顶部渐变带，恢复会话/Bot标题标签（Git: 359a1d7）",
        "updates.note.v0406.date": "2026-12-11",
        "updates.note.v0406.items": "撤销 v0.40.2 引入的侧栏顶部改动并恢复原绘画：删除品牌行右侧新增的会话/Bot/预览三分段导航（挤压截断 ZiAgent 字标、蓝色胶囊突兀），标题行恢复原「会话|Bot」文字标签样式，删除覆盖品牌行与列表顶部的渐变带与朦胧遮罩（遮挡Logo、发灰发雾），预览的标签页只保留在右侧预览窗自身的顶栏操作；侧栏导航模式仅保留 sessions/bots 并继续持久化、存量 preview 值自动归一回 sessions。Bot话题内嵌对话、拖拽取消灰雾修复、预览关闭语义与复制修复保持不变",
        "updates.note.v0405.title": "v0.40.5 · 灰雾彻底根治（拖拽取消未清除22%幽灵槽位）与双分屏开预览改右列展开（Git: f9410e2）",
        "updates.note.v0405.date": "2026-12-11",
        "updates.note.v0405.items": "灰雾真凶定位：分屏槽位拖拽时源窗格按设计渲染为22%不透明幽灵态，但拖拽取消（松手窗外/系统取消）走 Flutter 的 onDraggableCanceled 而非 onDragEnd，原代码只接了onDragEnd，取消后 _draggingSlot 永久残留，预览等窗格就一直罩着灰雾且不可点击——两处槽位拖拽入口（分屏标签栏与预览顶栏拖拽区）补上取消回调，并加20秒兜底卫兵强制清除卡死拖拽态，dispose一并取消|双分屏开预览落位修正：此前顺序为右下(BR)优先导致预览挤进右下角新行；且 paneContentFor 会把停靠预览合成到右上槽位造成误判已展开。改为按原始槽位判断，优先级为右上(TR)新列→中列(TC)新开三分屏→右下(BR)，双分屏下预览直接在右侧展开成三栏",
        "updates.note.v0404.title": "v0.40.4 · 预览标签页关闭语义统一（只关当前标签）、划词复制确定性与右键菜单定位根治、自动本地推送（Git: 8a302f1）",
        "updates.note.v0404.date": "2026-12-11",
        "updates.note.v0404.items": "预览关闭不再误删分屏：预览pane右上角×由关闭整个分屏槽位改为只关闭当前活动标签（与标签pill×同语义），关完最后一个标签时停靠预览自动隐藏、分屏仅移除该预览槽位；_compactGrid 不再把中列搬到右列，关闭右列后其余窗格保持原槽位不再跳槽；标签pill关闭钮命中区放大（20px）便于点中|复制确定性：ZiSelectableArea 划词时显式抢回选区焦点并注册Ctrl+C/Ctrl+A显式快捷键（直接写入系统剪贴板），解决焦点停在输入框时Ctrl+C复制空选区导致时好时坏的问题|右键菜单定位根治：上下文菜单锚点改按最近Overlay坐标系换算（此前一律按根Overlay换算，菜单挂在局部Overlay时被原点偏移平移飞走），划词菜单与输入框右键菜单均回到鼠标附近|自动本地推送：新建本地裸仓remote local（Z:\\ziagent-local-remote.git）并写入AGENTS/版本规范/Git规范——无网络远端时每次提交自动推本地裸仓，绝不强推",
        "updates.note.v0402.title": "v0.40.2 · 侧边栏灰雾卡顿根治（根层 LayoutBuilder 命中洪泛）、Winc 式可关闭视图分段标签、预览导航面板与 Bot 内嵌同款对话（Git: c8cd9a1）",
        "updates.note.v0402.date": "2026-12-11",
        "updates.note.v0402.items": "灰雾根治：工作台根层 LayoutBuilder 在侧栏 AnimatedSize 动画期间被指针命中测试先于布局触达未布局子树（_RenderLayoutBuilder.hitTestChildren 自今晨起洪泛上千条），错误逐条同步写日志阻塞主 isolate，动画冻在半透明帧呈现灰蒙蒙残影——根层改为 MediaQuery 宽度判定并对重复异常 3 秒去重；Aurora 桌面透映雾面改为纵向渐隐（62% 高度归零）且反射上限下调，侧栏列表区不再被整层白雾罩住|侧栏视图标签对齐 Winc view_tabs：品牌行右端新增分段控件（会话/Bot/预览），与侧栏开关垂直对齐、右对齐于栏内，段宽 28 选中展开 44 并露出 ×（如会话标签栏），关闭任意非默认视图回落会话、关闭会话视图即收起侧栏；当前视图模式持久化到 ui_state.json 重启保留；预览视图集中列出本会话全部预览（文件/文档PDF/图片/网页HTML/终端/子代理）并可定位到主区或逐个关闭，顶部 × 一键关闭本会话全部预览|Bot 侧栏对话与主窗口同款：点开 Bot 话题后在侧边栏内直接以话题标签栏（可切换、可逐个关闭、返回箭头回列表）呈现完整对话流与底部输入栏（复用 ZiConversationPane），不再只能跳去主窗口看；群聊仍在主区打开",
        "updates.note.v0401.title": "v0.40.1 · 左侧目录展开态全局单真源持久化、分屏恢复防目录对账误删与侧栏顶部实色朦胧带（Git: 78aa931）",
        "updates.note.v0401.date": "2026-12-11",
        "updates.note.v0401.items": "左侧目录收纳状态统一：按项目/按时间/两种组合视图共用同一份 sidebarGroupExpanded 单真源（proj:/time: 键全局保留），切换视图模式不再重置已收纳分组；模式切换改为同步原子落盘，后端切换以内存态兜底合并而非整表清空，大分组折叠动画残留状态在切换视图时清除|分屏与标签页重启全量恢复：守护进程目录对账不再摘除被分屏引用的会话（迟到/落后快照不得连带清除窗格），标签恢复期间跳过目录对账，空窗格保存的对话一并持久化到 tabs.json，六分屏布局（含预览窗格、焦点与列/行权重）在进程重启后完整复原、不再要求逐个手动重开|侧栏顶部朦胧实化：品牌行与会话/Bot 标签行下方铺设由实到透的纵向毛玻璃渐变带（头部保持实色通透），会话列表顶部增加 24px 朦胧遮罩，首行滑入固定头部下方时柔和淡出衔接（纯渐变实现，零 BackdropFilter/GPU 模糊开销）",
        "updates.note.v0400.title": "v0.40.0 · V9 全链路内核重构：分层版本化前缀 v18、PTC/PDF 数据完整性、RSI 闭环、子代理防重与双向工作台升级（Git: a802af5）",
        "updates.note.v0400.date": "2026-12-12",
        "updates.note.v0400.items": "数据完整性与输入管线（Slice 1 · 4a46967）：PTC tools.readRaw/readJson 上限提升至完整 256 KiB（解除 200 行截断），修复 QuickJS 报错定位、OOM 空错归一化与 Proxy 自省；GrepMem 正则召回居中截取匹配行；read 提升至 56 KiB inline 阈值防双截断并在 404 返回附近候选文件；新增 PDF 内容流 + ToUnicode CMap 兜底抽取攻克 LaTeX/arXiv PDF；edit 补齐 8 位 SHA-256，bash 默认 NO_COLOR 与去 \\\\?\\ 路径噪声|RSI 自进化与工具闭环（Slice 2 · 35e1295）：evolve(feedback) 校验并规范化 skill_id（杜绝幽灵条目），create_skill(auto_promote=false)+promote_draft 完整保持 bot/project/global 作用域对称，PTC skills.<name>() 自动归因 exposures，rollback 补齐对称 ziagent.self_update_ack，bench 支持 bot 域定向校验；修复 memory 版本冲突误报“无法打开工作目录”；vcs 新增可选 cwd 支持跨仓查询|分层版本化前缀 v18 与工具去重统一（Slice 3 · 2eece18）：全面移除全仓过时“9 常驻”教条，确立 CachePoint::ToolsThrough 锁定的分级版本化前缀契约（保留 todo 常驻）；tool_search(search) 完整列出未加载能力 tools；read 原生直读 blob: 产物，memory 新增 scope=\"session\" 会话召回，schedules 统一命名并兼容 manage_schedules，agent 新增 self_bot；Schema 自动保留 serde 默认值，新增 60%/75% 上下文轻量水位提醒并放宽 Explore 模式 read_spin 阈值|子代理与四协议防缓存击穿（Slice 4–5 · 7aa49b7 / 1b376d6）：根除 temporary/fork 子代理结束后被后台 bash 二次唤醒与 wait 已消费 handoff 重复投递；同模型批量子代理共享 worker 前缀缓存键，status/wait 实时投影 pre_dispatched 与运行中 bash 槽位及 phase；修复 OpenAI Chat/Responses 显式缓存滚动断点翻转型态击穿缓存的隐患，并补充 Gemini 缓存命中诊断|双向桌面工作台升级（Slice 6 · a802af5）：desktop_preview 新增 action=\"focus\"/\"close\"、tab_id、terminal job_id/cwd 与真实 pane/image 种类回报；read(png) 附件保留真实文件名替代 generated_1.png；优化 worker.rs 无事件在途轮询降频减少无效 View 克隆",
        "updates.note.v0390.title": "v0.39.0 · 全工具确定性 tool_summary 两段式会话召回、桌面常驻解码 Isolate 流畅度升级与 V7 全量修复（Git: 08b19d7）",
        "updates.note.v0390.date": "2026-12-11",
        "updates.note.v0390.items": "全工具确定性 tool_summary 与两段式 session recall（V7-1）：新增零模型开销的全工具微摘要器（自动解包 tool_search 内层调用），升级 L1/L2 ClearToolOutputs 归档占位符保留 Summary 语义摘要；升级 artifact(action=\"recall\") 过滤自身调用噪声，默认以 summary/timeline 模式进行双语 BM25 摘要优先召回（支持 mode=\"raw\" 无损回退）|桌面端流畅度与双向预览修复（V7-5/V7-6）：将 ipc_client.dart 高频大帧解码从每帧 Isolate.run 现起现毁重构为单常驻 Worker Isolate + TransferableTypedData 零拷贝传递，显著降低流式与大产物渲染 CPU/GC 抖动；修复 workbench_state.dart 在提交 nextPreviews 前同步触发 openPreviewDirective 导致 html/image 标签被覆写丢弃的竞态，并清理 desktop_preview 已确认指令队列|工具契约与误报消除（V7-2/V7-3/V7-4）：修复 native_tools.rs 硬编码只读元数据与 StuckDetector(read_spin) 误报，同步 prompts.rs/entrypoint.rs 延迟能力清单，verify(file_hash) 支持 8–64 位哈希前缀与路径清理，ptc 正常完成以 sub_artifacts_count 降噪，修复 search(filenames) 严格遵循 max_results|RSI 卫生度与联网增强（V7-7/V7-8/V7-9/V7-10）：过滤空壳 <bot_skill> 注入、promote_draft 返回精确 ptc_call、update_self 热重载注入新正文摘要、扩充双语同义词库并统一 scope=\"all\" 分数与 memory_count 口径；web_fetch 补全 X/Twitter 登录墙识别，web_search 兜底 DDG 附降级提示，execution.rs 统一英文领域报错",
        "updates.note.v0381.title": "v0.38.1 · Q-CLEAN 路径清洗单真源统一、死代码瘦身与全量稳态收口（Git: 98178a9）",
        "updates.note.v0381.date": "2026-12-10",
        "updates.note.v0381.items": "统一 Windows verbatim 路径清洗单真源（Q-CLEAN）：将散落于 core/tools/runtime/harness/harness-ext/server 的 12 处手写 \\\\?\\ 与 strip_win_verbatim 逻辑全部收拢至 ziagent_core::paths::{clean_path_str, strip_win_verbatim_path}|死代码瘦身与零告警校验：清理 daemon_catalog::sanitize_instance_name 无调用包装，全仓 cargo check --all-targets 0 告警、dart analyze 0 问题、6 链跨端协议审计 OK、生产源码 234,040/240,000 行|完成 2026 全面优化路线图 Batch 0–Batch 5（F1–F12、S1–S4、Q-CLEAN）全部交付与 -Stage 热更新暂存闭环",
        "updates.note.v0380.title": "v0.38.0 · 真·RSI 单轨自进化飞轮、跨语可撤销记忆与 Goal 策略切换守卫（Git: f7ecd9c）",
        "updates.note.v0380.date": "2026-12-10",
        "updates.note.v0380.items": "打通 RSI 单轨闭环（F10）：evolve 新增 list_drafts/inspect_draft/promote_draft/reject_draft/bench 5 个治理与离线评测动作，update_self 修改 SOUL.md/role_prompt 立即发出当轮动态确认（ziagent.self_update_ack），status 同步展示 AutoDream 整合摘要|升级可治理跨语记忆（F10）：ziagent-memory 双语分词内置 16 组研发/运维中英双向同义词锚点（纯中文检索命中纯英文规则）；memory 新增 update 与 revoke（三域软撤销），Bot 记忆完整保留 key/source/version/tags 并按 key 幂等升级|AutoDream 摩擦聚类闭环（F10）：AutoDream 整合时自动聚类重复摩擦记录（>=2 次）生成结构化 harness_adapter 候选草案并落盘 autodream_digest.json 供主 Bot 审阅转正|Goal 连续同错策略切换守卫（F11）：Goal 连续 2 次遭遇相同失败原因时自动注入 Strategy-Switch Guard 防止盲目死循环，并在 evolve(status).runtime_context 暴露验收标准与失败连击数",
        "updates.note.v0370.title": "v0.37.0 · 强韧全域联网（PDF 直读/风控诊断）与桌面双向预览神经工作台（Git: 6330088）",
        "updates.note.v0370.date": "2026-12-10",
        "updates.note.v0370.items": "强韧全域联网（F12）：web_fetch 新增同域 <meta http-equiv=\"refresh\"> 自动跟随（最多 2 跳）、远程 application/pdf（<=15MB）原生文本抽取分页、登录墙/软 404/反爬壳结构化诊断（blocked_reason + suggested_fallback）、自然段落/句子边界分页、细粒度网络错误分类（DNS/TLS/代理/超时/连接重置），并修复 extract_html_images 误抽 og:image:width/height 假图与 max_chars Schema 漂移|桌面双向预览工作台（F8）：desktop_preview 新增路径存在性预校验、移除大段内联内容回显改返 content_bytes 紧凑回执、支持 action=\"state\" 查询打开标签与渲染回执；跨 6 链新增 preview_ack 与 preview_interaction 命令，桌面端打开预览立即回传真实渲染结果并在右侧保存代码文件后通知后端失效缓存与下轮感知；同步升级并去重 DESKTOP_SIDEBAR_NOTICE 引导文案",
        "updates.note.v0360.title": "v0.36.0 · 契约单真源、PTC 2.5、工具手感、Agent/Bot 身份与运行时自省（Git: 7db11cc）",
        "updates.note.v0360.date": "2026-12-10",
        "updates.note.v0360.items": "全量对齐 tool_search 延迟工具 return_shape/effects 与 artifact Schema 上限（128000），render_ts_signature 支持 oneOf/anyOf/const 联合类型渲染，并剥离 verify Windows \\\\?\\ 路径前缀（F5）|PTC 2.5 升级：为 skills Proxy 补齐 ownKeys/has/getOwnPropertyDescriptor 支持 Object.keys(skills)，新增 tools.readArtifactText 语法糖、QuickJS 报错源码片段定位与 cancel 150ms 状态确认（F6）|修复 Pre-edit check 延迟马后炮误弹，write 输出补充行数/字节/sha256 短哈希，read 404 提供父目录近邻候选，search 区分用户 max_results 与内部上限并修正 Windows 二进制检索提示（F7）|修复子代理 status elapsed_secs 恒为 0 并新增运行中终端尾部输出 active_tool_tail，去重 agent(wait) 三倍重复报告，常规/定时会话默认绑定 global:default 修复 self_bot: null 与 bot_list 活跃态/统计（F9）|在 evolve(status) 新增只读 runtime_context 仪表盘（模型/effort/上下文水位/压缩阈值/Goal 摘要）（F11）",
        "updates.note.v0351.title": "v0.35.1 · P0 运行时止血固基与 999 轮/7 天长稳加固（Git: 944310f）",
        "updates.note.v0351.date": "2026-12-10",
        "updates.note.v0351.items": "封装唯一冷卸载水合入口 hydrated_request_view/hydrated_prefix_view 并细化 provider bridge 不透明块诊断，彻底消除长会话冷换出漏水合崩溃（F1）|重构 read 缓存提交时机：改为产出 ReadViewDelivered 事实并在结果提交模型历史后写入 Seen::views，彻底根治流式 pre_dispatch 撤销污染导致首次读文件误返 [FILE_UNCHANGED_STUB]（F2）|修复重开会话与中断自动重试时跳过刷新已绑定 Bot 的人设/私有技能/动态记忆而误注入 Cleared. 的状态一致性缺陷（F3）|DAG 并发调度穿透 tool_search(action=\"call\") 推导内层工具真实 footprint，并为 verify/memory 补齐精确读写边界，杜绝同批 edit+verify 读写竞态（F4）|加固 999 轮/7 天稳态边界：为 Seen::hashes、ColdOffloadIndex 失活/退役 Agent 回收与 Runtime::notices 增加有界淘汰（S1-S4）",
        "updates.note.v0350.title": "v0.35.0 · 底部平台切换胶囊、完整历史直呈、预览/子代理分屏拖拽与不透明块容错修复",
        "updates.note.v0350.date": "2026-12-10",
        "updates.note.v0350.items": "将 Windows / WSL2 运行平台切换移至左下角 1+3+1 扩展快捷胶囊并配备矢量平台图标与悬停状态面板|取消历史会话默认尾部 80 条自动折叠/截断与活跃轮裁剪，完整直呈全部历史消息；同时修复冷卸载 AssistantContent::Opaque 未水合及跨模型重放导致「会话包含尚未支持的内容」重试报错的根因|统一右侧预览栏（含 PDF/文档/代码/图片/终端/网页/子代理）标签拖拽、分屏拆出与新窗口打开体验，支持跨窗格拖拽与右键「向右/向下分屏」「在新窗口中打开」并完整还原标签上下文|修复桌面端可见窗口失焦或启动竞态导致思考/执行旋转动画（ZiSteppedClock）静止不动的问题",
        "updates.note.v0340.title": "v0.34.0 · 原生桌面级 ConPTY Skia 终端与全格式预览窗升级",
        "updates.note.v0340.date": "2026-12-10",
        "updates.note.v0340.items": "重构右侧交互终端为纯 Skia 网格画布：彻底移除底部假输入框，支持点击直敲按键、Ctrl+C/Ctrl+D/Tab/方向键/Alt 组合键直传、OS 输入法原位组字（IME）、全角 CJK 宽字符、回滚缓冲区（10,000 行）与 SGR 鼠标协议上报|补齐原生终端交互细节：双击选词/三击选行、拖动自动滚屏选区、括号粘贴与剪贴板文件路径回退、右键菜单、Ctrl+F 终端内查找高亮、Ctrl+滚轮/快捷键缩放以及工作区原生 Shell（PowerShell 7 / Git Bash / CMD）切换与退出重启|同步强化右侧多格式预览能力：支持 PDF 分页/大纲目录视图、Excel/CSV 虚拟化表格、SVG/图片缩放网格底纹、纯 Skia Mermaid 流程图、EPUB/DOCX 文档提取、Hex 十六进制视图与全文查找条",
        "updates.note.v0330.title": "v0.33.0 · 全栈深度性能突破：TTFT 首字加速、冷载荷磁盘换出、视口分页与 SwiftShader 瘦身",
        "updates.note.v0330.date": "2026-12-10",
        "updates.note.v0330.items": "大幅压缩首字响应延迟（TTFT）：SSE 流自动禁用代理压缩缓冲（Accept-Encoding: identity / Cache-Control: no-cache）、连接池 180s 长保活与输入/切模型零 Token TLS 预建连、移除首轮 ChatRequest 全量深拷贝、延迟首轮标题扫描与 side-call 并于首帧直推 0ms 渲染|深挖桌面端与多开并发内存底噪：Rust 后端按需惰性化 ScheduleHub、models_dev 改紧凑二分切片索引、较早回合大 ToolResult/图片自动纯内存冷换出至会话 blobs/ 并按需透明还原、O(1) ASCII 裁剪与尾部思考摘要直截；客户端历史采用尾部 80 条视口窗口化按需分页加载及 >=96 KiB Isolate 后台解码|同步优化 SwiftShader 软光栅流畅度：流式 Markdown 已稳态前缀块通过 RepaintBoundary 隔离复用合成层仅重绘尾块，并将高频列表与卡片大面积模糊投影收敛为锐利轻边框",
        "updates.note.v0321.title": "v0.32.1 · 侧栏/顶栏桌面透映模糊改为自定义滑条并恢复默认清爽质感",
        "updates.note.v0321.date": "2026-12-10",
        "updates.note.v0321.items": "在「外观 → 液态玻璃质感」新增「侧栏与顶栏桌面透映模糊」自定义滑条（0%–100%），默认设为 0% 完全恢复旧版清爽锐利外观|当滑条为 0% 时，C++ 原生层与 Dart 渲染层均跳过壁纸读取、WIC 模糊解码与窗口移动坐标同步，实现零额外内存与 CPU 开销，同时恢复极光底图原分辨率",
        "updates.note.v0320.title": "v0.32.0 · 多分屏/多开并发内存大优化、移除 GPU 模式与侧栏顶栏桌面轻透模糊",
        "updates.note.v0320.date": "2026-12-09",
        "updates.note.v0320.items": "彻底移除 GPU 高性能渲染模式与全屏重负载 liveBlur，强制锁定低内存 SwiftShader 渲染，并为左侧边栏与顶部栏新增零重负载原生桌面壁纸实时裁剪淡模糊透明映射|大幅收紧多开/分屏前端缓存与动画功耗（主/副窗口差异化 Skia/ImageCache/附件缓存预算、90 秒活跃期温和裁剪、12.5 FPS 焦点门控旋转动画、去重分屏 RepaintBoundary 与流式逐块合成层、副窗口延迟加载设置页目录），并新增完全隐藏空闲标签页 60 秒自动退订休眠与无感唤醒|全面重构 Rust 后端多开并发内存开销（历史投影改为单份 Arc<Vec<DisplayItem>> 零副本、展示层 16 KB 头尾截断保真、Arc 共享模型目录 O(1) 指针比对、多会话并发 33ms/60ms 自适应推流、全局共享 WebClient 与上限 3 的跨会话 WarmShell 池、并发构建自动注入 CARGO_BUILD_JOBS 温和上限与 90s 休眠回收）",
        "updates.note.v0313.title": "v0.31.3 · 右上角胶囊同款样式、分屏一键平分与项目分组去默认日期目录",
        "updates.note.v0313.date": "2026-12-09",
        "updates.note.v0313.items": "统一顶栏右上角预览/收纳胶囊背景与描边样式为左下角功能栏同款半透明微胶囊|在多窗格分屏模式的顶栏右侧新增「一键平分」按钮，一键将全部活跃分屏恢复为紧凑且等比例平分的均衡位置与大小|左侧会话栏切换为「按项目分组」时自动过滤 `~/ziagent/YYYY-MM-DD` 本地默认按日工作区，仅展示真实项目分组",
        "updates.note.v0312.title": "v0.31.2 · 彻底清理 Plan 审批废工具、修复草稿发送复活与输入栏紧凑化",
        "updates.note.v0312.date": "2026-12-09",
        "updates.note.v0312.items": "彻底移除废弃的 `plan_phase`、`plan_submit`、`approve_plan`、`PlanPhase`/`PlanContract`/`PlanView` 与 `pending_plan` 全端契约（保留历史会话反序列化兼容），并将单轮 `/plan <提示>` 改为轮末自动复位、同步收紧输入栏单/多行留白及发送钮尺寸|根治桌面端已发送草稿在焦点切换或重启后复活的问题（提交清空即刻同步删盘并按写入 epoch 序列化防竞态，修复 `_restoreDraftIntoState` 时间戳门禁并分离 `hasLocalUnsentDraft` 与 `optimisticInputs` 清理），并使输入栏内联指令胶囊不再将后端会话模式或运行中 Goal 回填进输入框（同步升级移动端至 v1.16.2+28）",
        "updates.note.v0311.title": "v0.31.1 · 修复桌面快捷方式点击无响应与待生效更新自动同步",
        "updates.note.v0311.date": "2026-12-09",
        "updates.note.v0311.items": "修复 `main.cpp` `TryApplyPendingOnStartup` 传入 `DETACHED_PROCESS` 导致 `powershell.exe` 无控制台直接静默退出、点击桌面快捷方式无响应的缺陷，改为纯 `CREATE_NO_WINDOW` 并增加启动早退检测回退与互斥锁防连点|完善 `install-ziagent.ps1` 与 `apply-pending.ps1`：每次安装、`-Stage` 暂存及重启晋升 `pending/` 后均自动同步 `Desktop\\ZiAgent.lnk`、开始菜单快捷方式与 `active-desktop.json`，确保桌面入口始终指向最新版本并正常启动",
        "updates.note.v0310.title": "v0.31.0 · 首页标识稳态修复、输入栏 /指令统一内联标签、只读流式 Plan 与精确自适应高度",
        "updates.note.v0310.date": "2026-12-09",
        "updates.note.v0310.items": "修复首页 `ZIAGENT` 字标在输入文字后因隐式透明/位移/缩放动画导致的重采样变淡与抖动，保持首字输入前后字体与字重完全一致|统一全部 `/指令` 呈现至输入栏内部：移除输入栏上方 `/goal` 独立浮条，将 `/plan`、`/goal`、`/explore`、`/swarm`、`/ultrathink`、`/todo` 及各类斜杠指令统一收敛为输入栏行内高雅图标+中文标签（悬停轻底高亮与关闭，Backspace 快捷回退，点击 `/goal` 可展开核验详情）|重构 Plan 模式为 OpenCode 风格只读流式规划：移除独立计划审批框卡片与阻塞暂停状态，直接通过流式 Markdown 对话输出可执行方案并在计划期内硬拦截 `write`/`edit` 等项目修改操作|修复多行输入栏自适应高度瞬间顶高至 148px 的布局缺陷：为 `Align` 补充 `heightFactor: 1.0` 并下调多行基础高度与单行换行阈值，随输入行数逐行平滑增高",
        "updates.note.v0301.title": "v0.30.1 · 零中断热更新与后端 Pending 暂存重启自动生效",
        "updates.note.v0301.date": "2026-12-09",
        "updates.note.v0301.items": "`install-ziagent.ps1` 新增 `-Stage` 与占锁自动暂存至 `~/.ziagent/desktop/pending/`（零中断保留宿主机运行），并修复 `-DesktopOnly` 守护进程 SHA 记录|桌面端 `main.cpp` 启动前与 `ZiWindowBridge.promotePendingDaemonIfPresent` 重启守护进程前自动原子晋升 `pending/` 至 `current/`，实现“前端热更新 + 后端隔离测试、下次重启自动生效最新版”",
        "updates.note.v0300.title": "v0.30.0 · 多实例隔离热跑开发、脱离 Job 自升级、断网挂起恢复与重启主动续跑",
        "updates.note.v0300.date": "2026-12-07",
        "updates.note.v0300.items": "多实例开发自举隔离与 UI 热重启：Rust daemon/Win32 启动器/Dart 客户端全面支持 `--instance` 与 `ZIAGENT_LOCAL_DIR` 隔离互斥量、套接字与状态；`install-ziagent.ps1` 支持按安装目录精确停进程、`-DesktopOnly` 仅替换桌面 UI 不杀 daemon 与祖先自更新脱离 ProcessJob 升级器，新增 `scripts/dev-ziagent.ps1` 支持隔离热跑与 `flutter run` UI 热重载|异常崩溃/更新重启全链路自动续跑：`TurnEnd::Answered` 自动归零 `RestartCount`，`shutdown_for_restart` 保留 `StopCause::Restarted`，Daemon 实时追踪活跃任务并在启动时主动恢复续跑；修复桌面端 `subscribe` 前 `_eligibleAutoRetrySids` 竞态与 `_autoRetryingSids` 重复重试，并将断线重连窗口延长至 ~14s|断网挂起与联网秒级自动恢复：`ziagent-core`/`ziagent-provider` 精确识别断网/DNS/超时/本地代理不可达错误，新增 `Verdict::WaitForNetwork` 挂起态（Windows `NotifyIpInterfaceChange` 网卡变更秒级唤醒 + TCP 探测，随时可被 Stop/Steer 打断）与语义活动提示",
        "updates.note.v0290.title": "v0.29.0 · 全端性能与内存深度优化、跨端共享 UI 核扩容及移动端 v1.16.0 全功能齐平",
        "updates.note.v0290.date": "2026-12-07",
        "updates.note.v0290.items": "全端四包（ziagent_protocol / ziagent_ui_core / desktop / mobile）深度瘦身与 P0 性能/内存修复：SessionStateView 缓存 activeJobs/subagents、LCS Diff 延迟与 64 项 LRU Markdown 行内/语法高亮缓存、O(tail) 思维链跳表、全仓 TextPainter 泄漏清零、桌面异步防抖草稿落盘、移动端 FFI worker 上限 2 / 零拷贝读取 / 30fps 静息 3D 渲染 / 单飞媒体下载 / 抽屉虚拟化列表，生产总行数压降至 197.6K / 200K|抽取跨端单一真源共享组件至 ziagent_ui_core（ZiPlanApprovalCard、ZiContextRingPainter、ZiContextBreakdownPanel、ZiDeliverableListCard、ZiSubagentDetailBody）并升级桌面端群聊成员实况行接入 ZiTraceTimeline + 排队徽标|升级移动端至 v1.16.0+26 并新增服务端 `/v1/sessions/archived{,/restore,/delete}` 路由，补齐全部桌面级能力：方案审批/探索重置/多题问答进度/产出物与子代理详情/To-Do 折叠同步/后台作业全量日志与自定义 stdin/纯文本代码产物预览、输入栏上下文圆环与分解面板/斜杠命令建议/策略胶囊与上传进度/按会话隔离草稿/停止撤回保稿/用户消息内联编辑重发、设置归档管理与全局模型策略、Bot 检索及群任务板与跨群转发",
        "updates.note.v0280.title": "v0.28.0 · 独立生图模型与内联预览、会话草稿/断线自动恢复及移动端 v1.15.0 全面对齐",
        "updates.note.v0280.date": "2026-12-06",
        "updates.note.v0280.items": "新增独立生图模型 1 对 1 路由（`generate_image` 与模型策略配置）及全端消息/Markdown 内嵌图片画廊与大图预览标签页；桌面端补充未发送草稿/附件/打开标签本地持久化与断线异常自动恢复|升级移动端至 v1.15.0+25 并同步优化后端/FFI 热路径：新增 `POST /v1/sessions/fork`、配置与目录视图 `OnceLock` 缓存、`zi_net_poll_batch` 二进制批量帧与流式 delta 合并、16ms 调度节流及 Markdown 流式前缀增量缓存|移动端全面对齐桌面体验：溢出表格/代码块/公式横向滑动隔离、TextPainter 自适应多行输入展开、新建会话乐观秒开与三端乐观气泡/群聊发送、抽屉分支/状态动画与「回到底部」胶囊/失败重试横幅、完整 Bot 高级字段编辑器及 `swarm` 策略模式",
        "updates.note.v0270.title": "v0.27.0 · 桌面端与共享交互全量升级：多标签预览区、全页划词与输入框右键菜单、图表优化与统一耗时格式",
        "updates.note.v0270.date": "2026-12-06",
        "updates.note.v0270.items": "升级右侧预览区为真多标签页顶栏（支持横向滚屏标签、中键/按钮关闭与 `+` 菜单新建终端、轻量化浏览器或文件代码预览，切换标签保活运行中的 ConPTY 终端）；收敛 To-Do 完成收起微胶囊移除绿点仅保留纯净上下箭头，并将行级 Diff 行号栏合并为单列对齐，同步升级移动端至 v1.14.0+24|重做桌面全端文本选区与输入框交互：提升 5 套主题选区高亮对比度，支持正文字段/思考全文/Diff 代码划词拖选自动弹出「复制 | 全选」浮条及右键菜单，统一全部输入区为完整鼠标拖选、双击选词与主题自适应「剪切/复制/粘贴/全选」右键菜单（保留剪贴板截图/文件粘贴回退）|升级全端长耗时格式为无前缀零小写组合（`45s` / `5m23s` / `1h2m3s`）并修复 `ZiHopNumber` 分钟单位滚动方向判定；优化模型用量热力图（右侧竖向「少→多」图例、补齐周日「七」标签、支持近 1 个月 / 半年 / 一年切换与正方形格尺寸自适应）及模型 Token 趋势图窄窗自适应可见天数与饱满柱宽",
        "updates.note.v0262.title": "v0.26.2 · Core 深度瘦身零拷贝重构、跨 Crate 去重修 Bug 与单向 DAG 双包拆分",
        "updates.note.v0262.date": "2026-12-06",
        "updates.note.v0262.items": "彻底瘦身优化 ziagent-core（净减 4,545 行、零外部死依赖）：移除 RecordBuffer/Recorder、33 厂商静态表、wasm_compat/wire/prelude 与无用扩展参数，history::adapt 与 remap_cache_points 改为零深拷贝 &[Arc<Message>]，ErrorReport/ProviderError 装箱瘦身（304B→~112B）且 Fingerprint/content_hash/SystemPrompt/diagnostic::enabled() 全线零冗余分配|跨 Crate 清理与缺陷修复：修复个人空间 companion_bridge 漏 .await 的 send_bus_envelope 静默丢包与 terminal_checks 同秒压测概率淘汰；IpcPush::Patch 装箱将单条推送由 3,200B 降至 ~408B，Meta::Event 与 SchedulePushEvent 装箱瘦身、ScheduleHub::drop 清理协程，统一 Runtime 工具前置校验与 model_admin 配置变更并清理 270 行未用 RL 轨迹导出|抽出 L0 单栈线协议真源 ziagent-iroh-wire（消除 mobile-net/iroh_remote/peer_mesh 三份重复，同步升级移动端至 v1.13.1+23）与 L2 零 Runtime 耦合扩展引擎 ziagent-harness-ext（迁出 html_markdown/web_tools/usage/trace/evolution ~6.7K 行并移除 harness 对 reqwest/memchr 依赖），全仓预算压降至 193.6K/200K 行",
        "updates.note.v0261.title": "v0.26.1 · 全仓测试体系刀刃式瘦身、移除生产内置 E2E 探针与 ZIMP 帧解析加固",
        "updates.note.v0261.date": "2026-12-06",
        "updates.note.v0261.items": "彻底移除打包进桌面端生产构建的 e2e_probe.dart、--e2e-probe 启动钩子、Win32 setWindowSize 死桥接与假 LLM 多窗 E2E 脚本，回收 575 行生产源码预算|清零全部脆弱 UI testWidgets 文本/颜色/像素测试与低价值 Rust 凑数用例，将全仓测试由 38 份 / 256 用例 / 23.1K 行大幅精简至 25 份 / 91 个高信号防 Bug 核心测试 / 7.1K 行（降幅 70%），并补齐桌面 ZiIpcClient ZIMP 8B 帧分包/粘包/异常头纯内存单测|同步清理 Rust 工作区零引用测试依赖与死 #[cfg(test)] 钩子，收紧 maint-map.py 强门禁永久拦截测试膨胀与假 E2E",
        "updates.note.v0260.title": "v0.26.0 · iroh 防断连/多图断点直传/自定义中继、个人智能去 AI 味重构与移动端输入体验升级",
        "updates.note.v0260.date": "2026-12-06",
        "updates.note.v0260.items": "彻底根治移动端 iroh 约 5 秒周期断连与多图发送 connection lost：push 流改为独立 reader_task + mpsc::channel(64) 取消安全架构与整帧 write_all 写包，Rust/Kotlin 双端网络变化防抖，打通 portmapper + 全球 IPv6 直连探测与自定义 TLS Relay（qr_hint 秒级兜底），并将移动端多图发送统一走 256 KiB 断点分片 blob_sha256 上传与后端 materialize_command_attachments 物化|个人智能伴侣与动态评论区借鉴 Meta Muse / GrokBot / 养鱼项目去 AI 味重塑（支持自定义伴侣昵称、性格预设与 Soul 人设配置、动态回复轻量化上下文隔离与开头去同质化校验，实时同步桌面与移动端）|同步升级移动端至 v1.13.0+22（待发图片真实缩略图预览、+ 菜单中文化模式图标、↙↗ 展开钮置于发送正上方、4 行起折输入栏及 LayerLink 防遮挡浮层）",
        "updates.note.v0250.title": "v0.25.0 · 行级红绿 Diff 折叠视图、会话精确请求时间分组与高保真预览工具栏升级",
        "updates.note.v0250.date": "2026-12-06",
        "updates.note.v0250.items": "全端实装精确行级红/绿可折叠 Diff 对比视图：桌面右侧预览窗、桌面与移动端展开的 edit/write 工具步骤详情（自动隐藏冗余原始 JSON 参数/结果）及移动端改动文件弹窗统一接入共享 ZiLineDiffView（删除/修改前标红、新增/修改后标绿，支持 @@ 代码块折叠与局部滚动）|彻底修复会话按时间分组（今天 / 昨天 / 最近 7 天 / 更早）在点击打开、切换或重命名旧会话时误跳回「今天」的缺陷：后端透传真实 last_request_ms 与日志用户请求时间戳扫描，双端对齐仅由真实新请求驱动活跃时间|升级桌面端右侧预览窗工具栏与默认模式：全部操作收束为统一 SVG 线性图标按钮与悬停提示，将「打开文件」替换为 Win32 原生「打开文件所在位置」，.md / .txt / .docx / .pptx / .xlsx 与代码文件默认直出高保真排版与语法高亮渲染预览，仅点击显式「编辑源码」图标时进入源码编辑|同步升级移动端至 v1.12.0+21：接入行级 Diff 弹窗与精确请求时间戳分组",
        "updates.note.v0240.title": "v0.24.0 · 消息上方附件真图预览与全文件适配、侧栏 1+3 轻胶囊及输出节奏体验升级",
        "updates.note.v0240.date": "2026-12-06",
        "updates.note.v0240.items": "重构桌面与移动端（同步升级至 v1.11.0+20）用户消息附件展示：彻底清除 [2 张图片附件]、<attached_file> 与 [附加 ...] 文本泄漏，图片通过会话 Artifact 持久化与 LRU 内存缓存直接以真实缩略图呈现在用户消息上方，TXT/PDF/Office/代码/音视频/文件夹均在消息上方展示专属徽章卡片并支持点击预览或打开|主界面侧栏左下角四个功能按钮新增轻盈淡色 1+3 分组胶囊背景（独立「设置」+「用量 / 定时 / 连接」三联组），适配全部五套明暗主题并保留悬停详览卡片|重塑通用设置与 Bot 编辑器的「输出节奏风格」交互：按从左到右「分步说明 / 默认模式（居中默认）/ 全程静默」排列并配备逐项悬停说明提示框，同时收紧默认模式动态尾部引导为低频安静节奏（零 KV Cache 击穿）",
        "updates.note.v0230.title": "v0.23.0 · 跨端会话实时同步对齐、移动本地优先秒开缓存与单栈 iroh 防断连优化",
        "updates.note.v0230.date": "2026-12-06",
        "updates.note.v0230.items": "桌面端接入 ZIMP DeleteSession/DeleteSavedSession RPC 与 _syncCatalogOpenTabs 实时同步，消除桌面与移动端新建/删除会话不同步问题；后端引入 catalog_epoch 缓存合并与 5 秒工作区缓存、按活跃时间倒序排列open会话，并修复 Unknown 请求头覆写手机形态问题|新增 POST /v1/sessions/open、/v1/bots/*/open、/v1/personal/open 的 ?include_view=1 1-RTT 合并返回与 Push 槽位 known_rev 零冗余跳过|同步升级移动端至 v1.10.0+19：扩展本地 HostCacheStore 至 48 条持久会话/16 条启动预加载/12 条内存热缓存及后台静默预取，隔离 QUIC 单流异常与主推流断连并优化 Android 守护防抖，断网冷启动秒开本地历史、切回/新建零延迟",
        "updates.note.v0221.title": "v0.22.1 · To-Do 后端自动收起同步修复、移动端抽屉菜单对齐与全链路回归测试补全",
        "updates.note.v0221.date": "2026-12-06",
        "updates.note.v0221.items": "修复桌面端 _ComposerSlot 细粒度选择器遗漏 todo.collapsed 与 pinnedConstraints.length 变更监听导致后端 To-Do 自动收起不同步的问题|对齐移动端抽屉菜单项顺序（将「归档会话」置于「删除会话」正上方）并清理服务端编译告警|补全空新会话离开自动清理保护、To-Do 后端自动收起/手动展开指令、时间分组折叠与自动展开、Ctrl+Shift+B 分叉及侧栏左下 4 按钮浮层全链路回归测试",
        "updates.note.v0220.title": "v0.22.0 · 后端零死传输瘦身、四协议统一 SSE 驱动、全栈热路径去重与移动端 v1.9.0",
        "updates.note.v0220.date": "2026-12-06",
        "updates.note.v0220.items": "彻底移除服务端已停用的传统 TCP/WebSocket 监听（http_ws.rs / LocalApi / axum ws），统一为桌面纯 AF_UNIX ZIMP 与手机单栈 iroh QUIC 双推送通道，并将服务端集成测试切至零端口进程内 Router 驱动|在 ziagent-provider 建立泛型 SseStreamer<H: SseHandler> 统一驱动 Anthropic/Gemini/OpenAI Chat/OpenAI Responses 四协议 SSE 流，并完成 Runtime 原生/PTC 统一工具结算、Tools 搜索与 Shell 路径去重、Harness 能力刷新/投影/effort 收敛与 Memory 清理子模块拆分|同步升级移动端至 v1.9.0+17：抽取 ZiMobileChatPageMixin 统一三处对话页输入/附件/返回栈/无损发送回滚，并收束动态笔记、Bot 编辑器、浮层菜单与目录状态刷新路径；桌面端统一供应商模型参数编辑与项目路径选择器，生产源码压降至 195.7K/200K 行",
        "updates.note.v0210.title": "v0.21.0 · 全栈跨端统一收敛、细粒度流式响应加速与永久防重造门禁",
        "updates.note.v0210.date": "2026-12-06",
        "updates.note.v0210.items": "将思考深度滑块、Markdown+原生LaTeX+语法高亮、提问卡与改动文件摘要统一收束至共享 packages/ziagent_ui_core（桌面瘦身为 ≤115 行薄桥，移动端同步获得原生公式与语法高亮）并消除全部 8 处桌面全状态 watch 与 State→Widgets 反向边|重构移动端 v1.8.0+16：抽取统一聊天引擎 mobile_chat_shared.dart 并将流式尾隔离在独立 Consumer+RepaintBoundary（消除逐 token 整页重建）、收紧 ziagent-mobile-net 单 worker 栈内存，桌面端与移动端模型滑块交互完全一致|全栈 Rust 后端去重与体积/内存瘦身（清理 dead 依赖、收紧 Tokio 特性、启用 Release fat LTO + release_max_level_info，抽离 Runtime/Provider/Harness/Server 共用调度与技能扫描路径），并在 maint-map.py audit --strict 新增第 9 项永久跨端防重造与状态卫生门禁",
        "updates.note.v0200.title": "v0.20.0 · 会话统一 ID 与分叉、时间折叠分组、自动清理空会话、To-Do 自动收起及左下功能栏",
        "updates.note.v0200.date": "2026-12-06",
        "updates.note.v0200.items": "统一新建会话目录 UUID、SessionIdentity 与根 KV Cache Key，全端简化为单一会话 ID 复制并调整菜单将「归档会话」紧贴「删除会话」之上|新增会话分叉（菜单「创建分支」+ 全局 Ctrl+Shift+B，继承父缓存路由）与未使用空白新会话离开自动清理关闭（保护草稿、附件、斜杠胶囊、Bot 与分屏）|时间分组升级为可折叠文件夹（今天/昨天默认展开，最近7天/更早默认收起并支持搜索或活跃会话自动展开），To-Do 全部完成后由后端自动收起且不覆盖手动展开，侧栏左下扩充为设置/模型用量/定时任务/连接状态 4 按钮与悬停详览卡片",
        "updates.note.v0190.title": "v0.19.0 · 输入框光标与焦点环增强、供应商分级模型菜单及用量图表精修",
        "updates.note.v0190.date": "2026-12-05",
        "updates.note.v0190.items": "修复 Win32 托盘唤醒与窗口焦点同步并覆盖全编辑区点击/光标反馈，实时高亮输入框焦点外框|将思考深度「X High」统一规范为「XHigh」，重构桌面与移动端模型选择器为一级供应商→二级模型折叠层级且支持同名模型按 ID 精确区分与实时同步|协调顶栏左右折叠按钮比例，优化模型用量热力图方块占比、趋势柱状宽度与按会话相对总量比例条；移动端同步升至 v1.7.1+14",
        "updates.note.v0181.title": "v0.18.1 · 设置全域真联动、全局思考滑块修复、里程碑自主节奏与通用定时工具",
        "updates.note.v0181.date": "2026-12-05",
        "updates.note.v0181.items": "彻底修复设置→模型→全局思考强度滑块截断、常驻满槽、右端回弹与持续循环动效，打通 global_effort 持久化与全会话继承|实装输出节奏同步、默认模型空闲标签同步、后台完成系统托盘通知、运行期防休眠、服务端持久归档与自动归档清扫，并简化 To-Do 气泡、补齐侧栏双向滑动与移除主题页冗余副标题|重构 OutputStyle::Milestone 动态尾注由模型在关键节点自主结合 tool_calls 节制播报（零 KV Cache 击穿），并面向全部通用/Bot 会话开放延迟原生 manage_schedules 与守护进程即启调度器",
        "updates.note.v0180.title": "v0.18.0 · 全栈附件与多模态兼容、真机实拍与图片/文件严格匹配",
        "updates.note.v0180.date": "2026-12-05",
        "updates.note.v0180.items": "桌面端拆分「添加图片 / 添加文件 / 添加文件夹」三栏入口，原生支持 UTF-16 BOM 与 GB18030 文本、JSON、音视频、PDF/Office 与 ICO 等全格式预览及发送|后端打通四协议媒体自适应与 HTTP 400 无损自动降级重试（图片/音频/视频/PDF），结合 blobs 落盘实现跨模型无崩溃切换|协同移动端升级至 v1.7.0+13（真机 FileProvider 实拍与 EXIF 方向矫正、32 KiB 流式选图选文件与 256 KiB 分片上传，彻底分离照片与通用文件匹配）",
        "updates.note.v0176.title": "v0.17.6 · 全栈 KV Cache 命中率修复与底栏两位小数精准显示",
        "updates.note.v0176.date": "2026-12-05",
        "updates.note.v0176.items": "打通全协议 X-Session-Id / X-Parent-Session-Id 会话路由、冻结首轮后 HTTP 工具列表并隔离非 fork 子代理缓存键，消除多代理与跨入口切换导致的 KV Cache 击穿|投机预压缩接入主轮串行互斥守卫并限制热缓存期不触发原地 L1.5 改写，修复 System 消息前缀哈希校验与瞬态提示墓碑残余|桌面输入栏底部 Prompt 缓存命中率升级为两位小数精确显示（XX.XX%）",
        "updates.note.v0175.title": "v0.17.5 · 开源合规与代码卫生清理、动态守护进程探测及工作区去硬编码",
        "updates.note.v0175.date": "2026-12-05",
        "updates.note.v0175.items": "新增根目录 THIRD_PARTY_NOTICES.md 规范致谢（rust-genai / shadcn/ui）并清理 Rust 核心源码注释与私有别名中的内部对比词，同步重写 README.md 与 scripts/README.md 并清除废弃早期探针/提示词快照|桌面端本地守护进程改用跨平台向上探测工作区 target/ 目录，移除硬编码本地仓库路径并规范 macOS Bundle ID（com.ziagent.desktop）与移动端新建项目示例占位文案",
        "updates.note.v0174.title": "v0.17.4 · 桌面丝滑交互响应重构与压缩阈值实时策略升级",
        "updates.note.v0174.date": "2026-12-05",
        "updates.note.v0174.items": "重构侧栏悬停滑轨与三点菜单：消除逐像素径向着色重绘与行间 3px 死区、常驻轻量化菜单命中区，并引入 8px 抗误触零延迟 ZiDraggable，彻底解决切换对话/点击三点失灵与顶栏标签拖动卡顿误触，同时通过局部 ValueNotifier 分屏投递遮罩实现拖拽零整屏重绘|升级上下文压缩全链路默认策略与实时同步：移除冗余恢复默认按钮，调整自动摘要触发阈值至 60%–120%（默认 90%）、保留最近上下文比例至 1%–40%（默认 5%），修复 worker 重载顺序与模型未变更时的 ContextStale 锚点擦除，实现设置即时生效与 >100% 滞后冷却兼容",
        "updates.note.v0173.title": "v0.17.3 · 全链路图片转码（BMP→PNG）与发送失败无损保稿",
        "updates.note.v0173.date": "2026-12-05",
        "updates.note.v0173.items": "修复 Windows 剪贴板截图/本地 BMP 上传报 unsupported image format: image/bmp：端侧自动读取原生 PNG 剪贴板并归一化转码为标准 PNG，后端 ziagent-tools/harness 内置纯 Rust BMP→PNG 转码与魔数校验兜底|彻底根治发送失败吞输入/吞附件：桌面端输入栏、群聊与移动端第1页发送异常/未连接时完整保留原文、斜杠胶囊与全部图片/文件附件；同步放宽远程命令体上限至 16 MiB 并支持拖拽目录附件",
        "updates.note.v0172.title": "v0.17.2 · 移动端输入法保活/删字与群聊时间线全对齐、笔记同步自动记忆提炼与版本徽标优化",
        "updates.note.v0172.date": "2026-12-05",
        "updates.note.v0172.items": "桌面设置「更新」顶部新增显式版本号徽标，并修复个人空间同步通道中移动端上传笔记未触发后台记忆自动提炼的缺口（带去重幂等）|跨端共享核 ZiQuestionCard 自定义回答升级为完整 TextSelectionGestureDetectorBuilder 输入与唤键手势|协同移动端升级至 v1.6.1+10（GlobalKey 锁定输入胶囊展开/清空态 IME 不掉线、全输入框阻断壳体横滑、群聊实时成员接入 ZiTraceTimeline、消除模型面板双曲线与落定模糊顿挫）",
        "updates.note.v0171.title": "v0.17.1 · 自动记忆提炼引擎、跨端时间线共享核对齐与移动 v1.6.0 协同",
        "updates.note.v0171.date": "2026-12-05",
        "updates.note.v0171.items": "个人空间新增自动背景记忆提炼与语义去重/覆写更新（personal_space/memory_auto.rs），对话与笔记结束后自动沉淀偏好/习惯/日程并按上下文上限精准召回|升级跨端共享 UI 核 ZiTraceTimeline 与流式思考块，统一移动端与桌面端推理/工具/Diff 展示|协同移动端升级至 v1.6.0+9（统一 Bot/群聊输入栏、修复 IME 删字稳定性、5 套独立主题「纯粹曜黑」与弹窗防卡顿优化）",
        "updates.note.v0170.title": "v0.17.0 · PTC 2.0 高吞吐并发、全局 Bot 自主自进化与零锁共享工作区协同",
        "updates.note.v0170.date": "2026-12-05",
        "updates.note.v0170.items": "PTC 2.0 破除 128 调用墙并新增 mapLimit/batch、256KiB 内联、零 1s 结束竞态与 WarmShell 并发池，OpenAI 全栈直传 parallel_tool_calls 与 ziagent.base.v14 全面提升单轮并行工具调用率|打通全局统一 Bot 自进化引擎（普通对话默认视为 global:default Bot），新增 evolve 工具支持 SOUL/提示词/约束/记忆快照热更新与一键回滚，可执行 CompiledPtcSkill 直接挂入 ptc skills.<name>()，补齐 MemClaw 矛盾覆写与墓碑防复生|升级零 Worktree、零工具锁多 Bot 共享工作区协同（<0.1ms CAS + 无重叠 edit 自动 rebase + 群共享 workspace + Coordinator 完工屏障 + 5 模式 StuckDetector + 0-RAM 闲置休眠 + iroh 0x02 PUSH 跨机事件唤醒）",
        "updates.note.v0161.title": "v0.16.1 · 跨端会话治理接口、Bot 实时状态广播、多模态动态与 iroh 端口直连加速",
        "updates.note.v0161.date": "2026-12-05",
        "updates.note.v0161.items": "后端守护进程新增会话归档、Markdown 导出、安全删除、项目工作区创建（/v1/workspaces*）与 Bot 活跃/忙碌/异常实时事件推送|个人空间升级多模态图片直传评论、即时催促回应（react-now）、记忆检索遗忘与 LLM 智能分类打标；iroh 持久化 UDP 端口与局域网 IPv4 提示显著降低跨端建连延迟|协同移动端升级至 v1.5.0+8，对齐项目抽屉、Bot 实况详情与第 3/4 页个人智能交互闭环",
        "updates.note.v0160.title": "v0.16.0 · 四分屏圆角与1:1跟手拖拽、标签增宽、主题/策略去冗及发送键扩展",
        "updates.note.v0160.date": "2026-12-04",
        "updates.note.v0160.items": "统一四分屏全部窗格四角圆角裁剪与单一聚焦描边，将四向及十字间隙收紧至 4px，并重构分隔线为无阈值 1:1 绝对跟手拖拽|标签栏最小宽度在约四字基础上增宽 ~20%（96px / 分屏 80px），视觉比例更舒展协调|移除主题设置「明暗切换」栏与模型全局上下文「恢复 700K」按钮；扩展通用设置 Enter 键行为与发送快捷键（支持 Enter / Ctrl+Enter / Ctrl+Shift+Enter）及默认全组合显式换行",
        "updates.note.v0150.title": "v0.15.0 · 五大主题体系、全域交互丝滑动画、精简输入栏菜单与探索模式内核修复",
        "updates.note.v0150.date": "2026-12-04",
        "updates.note.v0150.items": "新增「极简纯白」与零蓝偏「纯粹曜黑」主题并将原深色更名为「极客深蓝」，修复主题卡片青色底溢并支持系统明暗双偏好独立记忆|重构侧栏项目分组平滑折叠动画与全应用弹窗/弹层/选项卡/面板点击过渡；精简输入栏「+」四模式菜单（重绘 4 枚专属图标、收窄弹层并迁入栏内常驻状态胶囊）|精简模型用量页并将单价配置统一归口至「模型」设置页；同步修复 /explore 跨压缩问题锚定、五阶段引导与子代理状态门禁",
        "updates.note.v0141.title": "v0.14.1 · 跨端实时推送全打通、增量修订同步与历史会话挂载",
        "updates.note.v0141.date": "2026-12-04",
        "updates.note.v0141.items": "后端 iroh 推送流修复目录订阅空事件并新增模型/Bot/群聊实时推送与最多 4 并发会话热槽|新增 GET /v1/sessions/{id}?known_rev= 条件跳过与 session_dir 历史恢复接口，移动端切换即显本地缓存并自动增量对齐|同步优化移动端第 1 页顶栏 44px 居中与第 4 页动态/笔记 Open Design 1:1 交互规范",
        "updates.note.v0140.title": "v0.14.0 · 项目创建工作流、全局模型策略持久化与极客黑曜暗黑重构",
        "updates.note.v0140.date": "2026-12-04",
        "updates.note.v0140.items": "侧栏项目分组新增「+ 创建新项目」双模式本地项目初始化弹窗、强化项目文件夹大层级标题与右侧快捷新建会话按钮|打通全局默认上下文窗口与自动压缩策略配置持久化（单模型配置优先于全局默认），支持无界比例保留并实时生效于全会话自动压缩|通用设置默认 Shell 升级为下拉菜单选择器，并彻底将 Dark 模式重构为无暖色杂质的纯粹冷调极客黑（银白 + 冰蓝高光）",
        "updates.note.v0131.title": "v0.13.1 · 持久化代码同步回退、实况工具事件流与无阻塞全自动铁律",
        "updates.note.v0131.date": "2026-12-04",
        "updates.note.v0131.items": "彻底移除工具调用审批与权限阻断门禁，将「永久不做 OS 沙盒、永久不做工具调用审批/权限拦截」写入全项目生效铁律|写前文件检查点升级为会话产物持久化（重启守护进程不丢），桌面端编辑重发新增「同步回滚文件改动」可选开关|打通 ToolEventEmitter 零 Tokio 实况流（覆盖预派发与 Windows WarmShell 实时 OutputChunk）及 /trace 结构化工具事件输出",
        "updates.note.v0130.title": "v0.13.0 · 统一工具事件总线、原生 vcs 与执行内核大升级",
        "updates.note.v0130.date": "2026-12-04",
        "updates.note.v0130.items": "统一 ToolEventEnvelope 生命周期事件总线与 MachineValue/UiMetadata 多视图结果分离，并新增后台 bash wake_on_exit 事件唤醒与原生只读 vcs 延迟工具|强化执行与协议内核：Anthropic eager_input_streaming 自动降级、Prefix Hash 漂移守卫、Vertex partialArgs、read 重复读零冗余占位、L1.5 批边界零成本掩码、edit 五层容错及 PTC 返回形状 + BM25 检索 + GrepMem 正则回溯|全仓超 1,500 行巨文件彻底清零（2 → 0）",
        "updates.note.v0120.title": "v0.12.0 · 无框 Diff 计数、纸面微底色行内代码与线性文件状态",
        "updates.note.v0120.date": "2026-12-04",
        "updates.note.v0120.items": "移除工具调用与改动文件列表右侧 Diff 计数（+N / -M）的红绿底色及圆框，直接以语义色呈现滚动数字|Markdown 正文与表格行内代码改用无边框超微透纸面底色原生 TextSpan，消除灰框割裂感并支持折行与顺滑划词复制|改动文件列表左侧 A/M 方框替换为纯线性微图标（+ 新建 / ✎ 修改 / 🗑 删除），保留右侧精简增删比例条",
        "updates.note.v0110.title": "v0.11.0 · 滚动数字动效与思维链计时升级",
        "updates.note.v0110.date": "2026-12-04",
        "updates.note.v0110.items": "重构 ZiHopNumber 为 30 格竖向滚动数字条（600ms 曲线、上下 18% 渐隐遮罩、前导 0 宽度缓动与静息无跳变收口）|「正在思考」实时计时器收敛为整秒跳变（0s/1s），彻底消除十分位小数闪烁|全局接入滚动数字：输入栏底部缓存命中率与 Token/s、用量统计 KPI/供应商/会话列表、定时筛选、二维码倒计时与共享 UI 核",
        "updates.note.v0100.title": "v0.10.0 · 初始基线版本",
        "updates.note.v0100.date": "2026-12-04",
        "updates.note.v0100.items": "完成纯异步 Rust Runtime + AF_UNIX 守护进程与原生桌面工作台全闭环|新增 PC↔PC 单栈 iroh 1.6 网状协同互联、多源个人空间向量同步与移动/平板端接入|确立桌面端 0.10.0（两小数点四位数）版本号规则：第1位超级大版本 / 第2位常规大更新 / 第3位小更新与优化 / 第4位修Bug补丁",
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
        "general.workspace.dailyDesc": "Defaults to ~/ziagent/YYYY-MM-DD per day (click Change path to customize)",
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
        "models.compact.summaryDesc": "Always-on auto-compaction summarizes older turns at this usage (60%–120%)",
        "models.compact.keepLabel": "Recent Context Retained",
        "models.compact.keepDesc": "Percentage of context window kept verbatim after compaction (1%–40%)",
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

        "updates.note.v0427.title": "v0.42.7 · Per-model context limits now apply live: busy sessions refresh specs, receipts resolve per-model values (Git: aefe5ea)",
        "updates.note.v0427.date": "2026-12-12",
        "updates.note.v0427.items": "Fixes per-model context limits in Settings (e.g. global default 500K with a single model set to 700K) not taking effect live. Saving was never the problem (the config already persisted correctly); the fault was at runtime: when a session was busy, model-catalog reloads skipped refreshing its connection spec, so the session kept the old (global) value forever with no later catch-up. Busy sessions on the same model now refresh their spec too, so the new limit applies from the next turn without disturbing the in-flight one. Two fallbacks are fixed as well: the session view without a connection now resolves the own limit of the current model instead of the global default, and the /new opening receipt resolves the selected model configured limit first and only falls back to the global default when none is set.",
        "updates.note.v0425.title": "v0.42.5 · Bot sidebar cleanup: no count badges, no hover shift, topic rows match session rows, chats open in the main area (Git: 0500709)",
        "updates.note.v0425.date": "2026-12-12",
        "updates.note.v0425.items": "The session-count badge at the top-right of every Bot row in the left Bot list is gone; expand now shows a plain chevron only. Hover actions (new topic / more) now fade in within fixed slots instead of pushing the title around, and the chevron white pill background is removed. Topic rows under an expanded Bot now match the session rows in the time/project groupings: same padding, type size/weight, status glyph size and hover parameters, and the trailing time and more button no longer swap and jitter; the New Topic Chat row is no longer a blue filled block but uses the same hover tint as ordinary rows. Clicking a Bot or any of its topics now opens the conversation in the right content area (the same path as session rows); the left side is navigation only and no longer embeds Bot chats in the sidebar, and the context menu Open Direct Chat / New Topic entries also go to the main area. The working directory at the bottom of the composer is no longer truncated by a fixed cap: as long as it does not squeeze the cache-hit and speed stats on the right, the directory takes the remaining space and shows in full.",
        "updates.note.v0421.title": "v0.42.1 · Split grid grows to 4x3: first-pane tabs move into the caption bar, icon-only Equalize, centered images (Git: 9dad764)",
        "updates.note.v0421.date": "2026-12-12",
        "updates.note.v0421.items": "The split grid grows from 3x2 to 4 columns by 3 rows (12 panes): column insertion, row insertion, three-way drop targets and column/row weights all generalize to the new grid, and saved layouts pad out to the new size automatically. In split mode the caption-bar hint badge is gone and the first (top-left) pane tab bar now lives in the window caption row alongside the minimize/maximize/close buttons, so the top strip is no longer wasted; Equalize becomes a single icon button (tooltip retained). Images emitted by the model in chat (Markdown images and attachments) are now centered by default. The focused-pane brand ring is removed to match single-pane mode, the first pane tab bar is built only once, and every pane keeps its own repaint boundary, keeping multi-pane memory and paint cost down.",
        "updates.note.v0420.title": "v0.42.0 · Remote and local unified: one grouping/menu base, slimmer settings, model fetch dialog and key echo (Git: 6cc4303)",
        "updates.note.v0420.date": "2026-12-12",
        "updates.note.v0420.items": "Remote-channel sessions in the sidebar now share the same grouping, pinning and context-menu base as local sessions (same time buckets in time mode, per-channel groups in project mode), preview file tabs and session tabs share one context menu, and remote preview reads share a single pipeline with local files. Settings page subtitles are removed everywhere; on the General page the Enter-behaviour and send-shortcut rows merge into one, execution options collapse into an expandable group, and a new Auto-start toggle appears (Windows Run key, path re-synced after upgrades). On the Theme page only backdrop blur and saturation stay primary, while fill, highlight and wallpaper reflection move into Advanced finish, and sliders restyle so the thumb sits inside the track. The Models page keeps a single Fetch model list button that opens a centered dialog to pick models; per-model detail stays below, and a saved API key can be revealed locally while remote channels still only receive the masked hint.",
        "updates.note.v04040.title": "v0.40.40 · Remote /new reply redesigned: new-session state at a glance (Git: 90d025b)",
        "updates.note.v04040.date": "2026-12-12",
        "updates.note.v04040.items": "Sending /new in a remote chat now returns a structured receipt: a first line confirms the new session, then one line each for the session number, the model the new session actually uses, its provider and endpoint, the context limit in short form (e.g. 400K tokens), and reasoning effort when set, followed by next steps (just send a message to start, /sessions to list, /resume <n> to switch back). State is resolved for the new session itself rather than inherited from a temporary model switch in the old one, and anything unavailable is omitted instead of invented. When the old session still has work running, the receipt says so explicitly and that it finishes there untouched; when idle, that line is dropped.",
        "updates.note.v04046.title": "v0.40.46 · Attachment delivery receipts reach the session: the model learns per-channel outcomes (Git: 1697ef2)",
        "updates.note.v04046.date": "2026-12-12",
        "updates.note.v04046.items": "The four channel flush functions (Telegram/Discord/Feishu/QQ) now return delivery outcomes: sent counts and failed titles. After sending, a receipt is injected into the owning session as a dynamic section, so the model knows 'sent N; failed: file' instead of guessing. User-facing failure notes are unchanged; WeChat only lists attachment names in text and never sends media, so it is untouched. A session-id-by-name lookup was added for receipt routing.",
        "updates.note.v04045.title": "v0.40.45 · Context watermark reminder removed too: no length numbers on the model side (Git: e048c29)",
        "updates.note.v04045.date": "2026-12-12",
        "updates.note.v04045.items": "Following the previous release's invisibility pass: the quality layer's watermark overlay that pushed '~75% used (used/limit tokens)' into the model view past 60%/75% utilization is deleted — it was the last proactive channel carrying live length to the model. The per-turn injection line, status fields, probe sections, tool-summary suffix and watermark are now all gone from the model side; length exists only in the user-facing context view and internal compaction estimation.",
        "updates.note.v04044.title": "v0.40.44 · No more context-percentage nagging for the model; gateway events carry payloads (Git: 3b0550b)",
        "updates.note.v04044.date": "2026-12-12",
        "updates.note.v04044.items": "Live context length is removed from every model-visible surface: evolution status/summary drop used/limit/pct/cumulative tokens, the probe tool loses its context and usage sections, tool summaries drop the ctx= suffix, and contract tests now assert the absence of those fields. User-side /context and internal compaction estimation are untouched. Gateway broadcasts now carry structured deltas (platform + state) from hub notifications, channel state changes, the pairing gate, and iroh expiry; the presence subscriber consumes deltas directly with snapshot-diff fallback for aggregate/lagged events, and IPC push consumers are adapted.",
        "updates.note.v04042.title": "v0.40.42 · Scheduler decoupling & hard tool tiers: light means limited tools now (Git: ce42157)",
        "updates.note.v04042.date": "2026-12-12",
        "updates.note.v04042.items": "The scheduler runner now depends on a new ScheduleHost trait instead of the concrete session manager, with the default prompt-running logic moved into the trait. Light tier becomes a hard gate: a new ToolTierLimit component restricts light sessions to the resident core tools, enforced both at tool_search activation and PTC dispatch (kept distinct from the HTTP prefix freeze after contract tests caught the conflation). Adapter stream-error extraction and usage detection converge into the shared support layer. The per-turn context-percentage injection line is removed on purpose — the model treated it as a deadline and rushed; status/probe remain pull-based self-checks.",
        "updates.note.v04043.title": "v0.40.43 · Big memory diet: browser preview sleeps in the background, daemon returns idle memory (Git: 80eb42c)",
        "updates.note.v04043.date": "2026-12-12",
        "updates.note.v04043.items": "Measured live footprints this round: the desktop itself holds about 167MB of private working set and the daemon about 56MB, but the WebView2 process tree behind web previews keeps roughly 304MB resident even when its browser tab is inactive — the single biggest chunk. The preview pane now tells the web preview whether its tab is actually active (previously the flag only reflected an open menu): inactive tabs dispose WebView2 after 2s, a hidden window after 5s, and a long-unfocused window after 60s, recreating automatically on return (one page reload in exchange for near-zero background residency), with a hidden guard so background rebuilds cannot resurrect it. On the daemon side, the dormant reaper deep-trims memory once every session has been idle for five minutes, never while busy.",
        "updates.note.v04041.title": "v0.40.41 · Screenshots can aim at a preview tab; daemon updates really land (Git: 013a8b8)",
        "updates.note.v04041.date": "2026-12-12",
        "updates.note.v04041.items": "Directed screenshots phase two: the desktop preview pane measures its body rect after each frame and reports bounds in preview acks (visible tab only); the screenshot tool gains tab_id and crops to those bounds times the display scale factor, echoing tab_bounds in the receipt. The tool registration now runs statefully so it can read preview state at call time. Also: install script warns when -DesktopOnly silently disables the daemon build (the cause of desktops updating while the daemon stayed stale).",
        "updates.note.v04039.title": "v0.40.39 · Model self-probe, presence push, directed crops, light schedules (Git: 55a3318)",
        "updates.note.v04039.date": "2026-12-11",
        "updates.note.v04039.items": "Batch-2 remainder plus batch-3 first wave: a model-side read-only probe tool reports current mode, context usage/status, usage totals, subagent and bot views, and recent session events without triggering anything. Gateway channel transitions now fan out to every live session as a dynamic prompt section (ziagent.gateway_presence), so the model sees which remote channel came up or went down. Schedules gain a light tier for isolated sessions (low-effort default plus a tight default run budget, plumbed tool -> bridge -> hub -> runner). Screenshots can be cropped after capture via rect (frame pixels) or relative (fractions), using a new offline PNG decode/crop in ziagent-tools with unit tests, and the receipt echoes crop_applied. The command service is physically split into root/apply/slash submodules. Pricing vs Cost roles are documented as complementary. A prefix-contract gate script and change-budget policy land, plus the harness decoupling/event-bus plan doc with adapter and RPC audit conclusions.",
        "updates.note.v04038.title": "v0.40.38 · Mode switches now notify; bench gains a real JS syntax gate (Git: 9254a72)",
        "updates.note.v04038.date": "2026-12-11",
        "updates.note.v04038.items": "Entering or leaving a mode (and returning to normal) now pushes a runtime notice, so the model explicitly learns about the switch next turn instead of inferring it from overlay text. Evolve bench for compiled_ptc_skill skills adds a real syntax compile check via rquickjs (new Function evaluation): syntax failures fail the bench and are reported in the new syntax_check field.",
        "updates.note.v04037.title": "v0.40.37 · Errors point the way, memories dedup, rollback is honest: PTC failures keep summaries, terminal output is cleaned first (Git: 9979d27 / 92e7aa2)",
        "updates.note.v04037.date": "2026-12-11",
        "updates.note.v04037.items": "Batch-1 remainder: every error now says what to do next (edit shows closest text, empty search suggests broadening, unknown artifact refs point at list, verify documents observed-vs-pass, SSRF blocks suggest local curl). Session recall drops the in-flight call itself and summary mode pages the top 3 by default. Memory recall gains recency decay; saving a near-duplicate project memory returns similar_existing keys for merging; the session scope is marked a deprecated alias toward lossless artifact recall. Todo injection hides finished steps. Prune returns a reason per retired skill, and friction reports plus skill promotions post a next-turn ack. Web search dedups by canonical URL and reports image counts instead of image bodies; web fetch flags navigation-heavy heads. Base prompt moves to v22. Batch-2 core: bot snapshots now capture the memory store, so rollback restores memories too and reports restored/not_restored honestly (pre-capture snapshots say so). PTC separates handled bashSafe failures from unhandled ones and surfaces partial_results summaries on failed scripts instead of requiring artifact spelunking. Bash output strips leading CLIXML fragments and flags stream_trusted=false.",
        "updates.note.v04035.title": "v0.40.35 · Self-state visibility & prompt diet: know the current mode and context usage; Plan no longer hard-blocks writes (Git: 59a2e6a)",
        "updates.note.v04035.date": "2026-12-11",
        "updates.note.v04035.items": "Fixed the model being blind to its own state: runtime context now carries the current mode combination (plan/explore/ultrathink/swarm) and a user_turns label, and evolution status gains a one-glance summary (mode, context usage, friction/draft counts, recent friction, last AutoDream consolidation) so the full ledger no longer needs scanning. Plan mode drops its runtime write/edit refusal (it only ever blocked direct tool calls while bash could still write — a porous gate that only caused collisions), replaced with soft guidance. The base system prompt moves to v21 and is slimmed: generic virtue boilerplate removed, harness-specific mechanics kept. Skill routing checks no longer compare a skill against itself.",
        "updates.note.v04036.title": "v0.40.36 · Session pinning: sidebar pinned group + tab pin/unpin (Git: 5062b2d, 37978ac)",
        "updates.note.v04036.date": "2026-12-11",
        "updates.note.v04036.items": "Sessions can now be pinned individually: the sidebar row context menu gains Pin/Unpin, pinned sessions form their own collapsible group at the top in every grouping mode (with a pin glyph on the row), and session tabs in the top bar and split panes get the same Pin/Unpin entries—pinned tabs show a pin glyph and move to the front, unpinning settles right after the remaining pinned block. Pins persist per backend across restarts.",
        "updates.note.v04034.title": "v0.40.34 · Images survive cache trimming: blob refs resolve again (Git: 0ea6bf1)",
        "updates.note.v04034.date": "2026-12-11",
        "updates.note.v04034.items": "Fixed user images turning blank in chat after a while and showing as unpreviewable in the sidebar: history stores user images as blob: references without a read artifact reference, so once the in-memory caches were trimmed there was nothing to reload from. The server projection now resolves the reference against the session store into a proper artifact reference with the real byte length (reads are length+hash validated), the client adds a local blob-file fallback, and byte-only image preview tabs keep their bytes when hidden. Empty artifact reads now log a warning for diagnosis.",
        "updates.note.v04033.title": "v0.40.33 · Terminal input fix: letters and digits echo again (Git: fe69d26)",
        "updates.note.v04033.date": "2026-12-11",
        "updates.note.v04033.items": "Fixed the side terminal accepting no typing at all: Enter/arrows travel the direct key-event path (which is why Enter showed a new prompt), while letters/digits travel the OS text-input (IME) channel. The client only forwarded committed text and never echoed the accepted editing state back, so under Windows TSF every keystroke stayed in the composing range and was dropped. Composing characters are now forwarded immediately with sent-text reconciliation (backspaces on replacement), and the accepted state is echoed back with a dedupe guard; pinyin candidate replacement reconciles the same way.",
        "updates.note.v04032.title": "v0.40.32 · Unified writing preview: live AI-edit sync, autosave, editable Word body (Git: 3ffbc42)",
        "updates.note.v04032.date": "2026-12-11",
        "updates.note.v04032.items": "Closed the gaps against a mature editor's source/preview/split model in one pass. TXT/Markdown/code/JSON previews gain a local-file watcher: when AI in the left session or another app rewrites the file, an untouched right pane reloads silently; a pane with unsaved hand edits is never overwritten—it surfaces the conflict banner instead. Added an autosave toggle (on by default for prose TXT/Markdown, opt-in for code/JSON), a writing mode for TXT/Markdown (wide measure, generous leading, no gutter), a status bar (line/col, word/char/line counts, save state), and one-click JSON formatting. Word preview moves from read-only to three modes—read, split, and edit-body—sharing one buffer: headings, lists, bold text and tables can be typed and written back as a regenerated .docx (first save keeps a .bak; images and complex styles are simplified), with find, silent reload on external change, conflict protection, and word counts. PPT/EPUB stay read-only but gain one-click reload to follow external edits.",
        "updates.note.v04031.title": "v0.40.31 · Same-path PTC calls auto-serialized with mutation-batch rules (Git: 5660d3a)",
        "updates.note.v04031.date": "2026-12-11",
        "updates.note.v04031.items": "Fixed a hazard in mixed sequential/parallel PTC mutations: direct turn batches get footprint-based causal ordering, but in-script programmatic calls previously ran with no such protection — parallel same-file edits executed truly concurrently and could silently overwrite each other. The script host now serializes by path at submission: a file operation (edit/write/read) conflicting with an in-flight call is held and submitted in submission order once the conflict settles, while different files stay fully parallel. Model guidance now states the rules: parallelize edits only across different files, keep same-file edits sequential (or one multi-edit call), collect mutation batches with allSettled, and re-read to verify — a mid-batch failure leaves earlier edits applied (no transaction rollback).",
        "updates.note.v04030.title": "v0.40.30 · Higher batching bars and PTC-internal edits rolled into the PTC row (Git: 4690567)",
        "updates.note.v04030.date": "2026-12-11",
        "updates.note.v04030.items": "Batching bars raised per feedback: direct parallel calls now aim for 5-8+ per turn, and one PTC invocation should batch a dozen or more calls, routinely dozens to hundreds for bulk file work (mapLimit/batch loops) — system prompt, tool description, and the automatic efficiency hint updated in lockstep. PTC-internal edit statistics completed: edit/write executions count toward the activity line's modification total by real executions, and the changed files from inner edits — previously discarded at host drain time and surfacing only at turn end — are now merged by path and settled onto the PTC row so counts and file list share one source.",
        "updates.note.v04028.title": "v0.40.28 · PTC counts now show real executions; single-call wrapping corrected (Git: 6a75ee0)",
        "updates.note.v04028.date": "2026-12-11",
        "updates.note.v04028.items": "Fixed the misleading desktop activity line that showed “PTC orchestration called 1 tool”: step counts were extracted statically from call sites in the script text, so a loop or mapLimit really running dozens of reads displayed as 1. The host now accumulates per-tool runtime execution counts and the settled activity line presents those real numbers. Model-facing guidance was corrected at the same time: the tool description, built-in examples, and the automatic batching hint previously taught wrapping each single read in its own ptc call; they now uniformly require one invocation batching 4+ calls (Promise.all/mapLimit) and direct tool use for single calls.",
        "updates.note.v04026.title": "v0.40.26 · Remote slash commands on every channel: model switch, new session, compact, stop (Git: f81e60e)",
        "updates.note.v04026.date": "2026-12-11",
        "updates.note.v04026.items": "Remote chats on QQ, Telegram, Discord, Feishu, WeChat, and WeCom can now be driven with slash commands without returning to the desktop: /status shows model and context state; /model lists models and switches by number or name fragment (current remote session only, with a clear busy notice); /effort shows or sets reasoning effort; /new starts a new session, /sessions lists them, /resume <n> switches back, /history shows recent chat; /compact compresses context and reports freed tokens and new usage when done, /uncompact undoes it; /context shows usage; /stop halts the current task; /help lists everything. Commands are executed by the gateway directly (no model turn consumed) and failures always explain why; slash-prefixed requests with body text (e.g. /swarm <task>) still reach the model untouched. QQ's existing session list/switch/history machinery is now shared by all channels with legacy pointers honored.",
        "updates.note.v04025.title": "v0.40.25 · WSL backend history isolation and a relaxed bridge handshake (Git: 6cee154)",
        "updates.note.v04025.date": "2026-12-11",
        "updates.note.v04025.items": "Fixed Windows / WSL2 backend-switching data isolation: the WSL daemon scans Windows-side workspaces on the shared drive (/mnt/<drive>/…, e.g. repo sessions under .ziagent/sessions created by the Windows daemon), and those sessions used to leak into the WSL backend history list. The desktop now scopes the session catalog by backend on receipt — the WSL backend only shows Linux-native (/home/…) sessions and the local backend only Windows-path sessions; currently open sessions are unaffected. Also fixed the WSL bridge handshake: its 3-second timeout was too tight for a cold start (the daemon scans directories before replying), so the first switch always timed out into a disconnected state with an empty model catalog that looked unconfigured; the bridge handshake now allows 15 seconds. The WSL-side model config (~/.ziagent/config.json plus local/provider_secrets.json)Now mirrors the Windows side exactly, and the Go provider muse-ember-1.1-free was verified reachable end to end.",
        "updates.note.v04024.title": "v0.40.24 · Rich media across every gateway channel and aggregated progress (Git: 6c978df)",
        "updates.note.v04024.date": "2026-12-11",
        "updates.note.v04024.items": "Audited and fixed rich-media send/receive across QQ, Telegram, Discord, Feishu, and WeChat (iLink/WeCom) gateways: previously every channel except QQ silently dropped inbound images/files/voice, outbound was text-only, tool-generated screenshots were lost because only the last text segment was collected, and local artifact attachments could not be resolved. Turn attachments are now collected from all segments plus tool results with blob artifacts resolved to local paths; Telegram, Discord, and Feishu send and receive images, video, voice, and arbitrary files by default, and both inbound download failures and outbound failures are reported with reasons instead of vanishing. WeChat/WeCom media inbound becomes an explicit note and outbound attachments get a clear cannot-send notice (their encrypted-media download protocol isn't implemented here). The model can also send a specific local file (e.g. an HTML report) via an [附加 file: path] line in its final reply. Progress presentation is now aggregated: tool status merges into one summary line (silent for short tasks, rate-limited for long ones), stage statements are sent directly, and draft channels roll status into the same message instead of spamming separate messages.",
        "updates.note.v04023.title": "v0.40.23 · Todo orbit goes deep starry grayscale and its hover card no longer flickers away (Git: fc88b44)",
        "updates.note.v04023.date": "2026-12-11",
        "updates.note.v04023.items": "Todo orbit visuals and hover stability: node stars and card stars switch from green/brand hues to a deep black-gray starry palette — silvery solid stars for completed, bright white for running, dim gray hollow for pending, with blocked keeping its semantic red — blending seamlessly with the orbit's silver sweep and sparkle particles. The hover grace period between leaving the chevron button and reaching the card widens from 140ms to 500ms, and entering the card now takes over the hover state so the card position animates cleanly under a stationary pointer; slow deliberate movement no longer loses the card halfway, while genuinely leaving still dismisses it promptly",
        "updates.note.v04022.title": "v0.40.22 · Press Esc to stop the running session (focused pane in splits, never on modal misfires) (Git: c477b5c)",
        "updates.note.v04022.date": "2026-12-11",
        "updates.note.v04022.items": "Stopping a run gains a keyboard shortcut: press Esc while a session is running to stop it immediately, no mouse trip to the stop button needed (works even with a draft typed, where the round button switches to Send). In split layouts Esc stops the focused pane's session, falling back to the active session when that pane is idle; Esc never stops anything while a modal dialog or Settings is open, never mis-stops group members from a group pane, and does nothing at all when nothing is running",
        "updates.note.v04021.title": "v0.40.21 · File drops land per-pane: whichever pane you hover receives the attachment (Git: 7cdfdf6)",
        "updates.note.v04021.date": "2026-12-11",
        "updates.note.v04021.items": "External file drops are now handled per pane: the old single full-window drop zone showed a generic 'add to the current chat' hint, so in split layouts there was no way to tell which chat a file would land in — and dropping on the right half often guessed 'open in preview' instead of attaching. Now each pane accepts drops itself: hover a pane and only that pane lights up with a 'Release to attach to this chat' prompt; releasing attaches the files (images, documents, any file or folder) to that pane's composer and focuses the pane. Dropping onto a preview pane still opens them in preview, and dropping onto a group pane explains attachments are not supported there yet. Single-pane and docked-preview layouts follow the same per-pane rule",
        "updates.note.v04017.title": "v0.40.17 · PTC activity rows now read 'one-shot orchestration: N tools called (category breakdown)' — total and per-type counts visible in-stream (Git: c3d55f9)",
        "updates.note.v04017.date": "2026-12-11",
        "updates.note.v04017.items": "Activity wording revised per feedback: step headers now read 'PTC one-shot orchestration · called N tools (Read 8 · Search 4 · Command 5)', the turn summary header matches ('PTC one-shot orchestration called M tools (breakdown)'), and the running hint reads 'Calling tools in bulk via PTC' — the PTC keyword, the one-shot tool total and per-category counts are visible directly in the activity stream without expanding anything",
        "updates.note.v04016.title": "v0.40.16 · Pane drags no longer fire on a mere press; selected tab outline removed to fuse with the window (Git: 8fd09e3)",
        "updates.note.v04016.date": "2026-12-11",
        "updates.note.v04016.items": "Deliberate pane dragging only: the whole-pane drag threshold rises from 8px to 20px of movement, so a plain click or press on the tab-bar blank area no longer triggers it — only press-and-drag does. The drag-follow snapshot also loses its zoom-pop entrance (the 1.08x scale-in that looked like a magnifier) and now tracks the pointer at a stable size; the preview pane's whole-pane drag is tightened the same way|Borderless selected tab: the active window tab no longer carries a themed outline or top rim highlight — it is distinguished only by its lighter glass fill and semibold text, best-fused with the window and seamless into the pane below",
        "updates.note.v04014.title": "v0.40.14 · Context menus follow the pointer, tab-bar blank menu, slimmer preview tabs, clickable directory trees (Git: d3959da)",
        "updates.note.v04014.date": "2026-12-11",
        "updates.note.v04014.items": "Context menus now follow the mouse: the composer and content right-click menus previously anchored to the selection/caret (right-clicking empty composer space sent the menu to the caret — even mid-screen); they now anchor to the actual pointer press. A global audit confirmed the remaining popups (tab/sidebar/pane/preview/terminal menus) already anchor to the pointer or their control, and the drag-selection bar intentionally follows the selection|Tab-bar blank-area right-click menu: New Chat, Terminal/Browser tabs, open current tab in a new window, open a blank new window, and Close Current/Other/All Tabs — all hugging the pointer|Preview tabs slimmed down: the pane and preview '+' menus now offer only New Chat, Terminal, and Browser — Code/Document/Image/Group/Agent tabs no longer have empty manual creation entries and instead appear adaptively when you click a file or deliverable in the conversation, or when the AI produces one, always with real content|Directory trees: structured output containing a directory tree (box-drawing glyphs or an indented path list) now renders as a clickable hierarchy — click a file to open it located in preview, click a folder to jump straight to it, and right-click for Open Preview, Open with Default App, Reveal in Folder, or Copy Path",
        "updates.note.v04013.title": "v0.40.13 · Activity rows and turn summary now show the full PTC category breakdown (reads/searches/commands/edits at a glance) (Git: 81840c3)",
        "updates.note.v04013.date": "2026-12-11",
        "updates.note.v04013.items": "Activity presentation completed: the turn summary header now reads 'Batch parallel calls: M tools (Read 8 · Search 4 · Command 5)' with the full category breakdown instead of a bare total, step headers list every category present (no longer capped at three), and expanded details still show each tool name with its count — the total and per-type counts are readable at a glance without expanding anything",
        "updates.note.v04012.title": "v0.40.12 · PTC presentation kept inside the activity stream only (plain category wording, counts no longer truncated) & sidebar heading hierarchy harmonized (Git: fc539fe)",
        "updates.note.v04012.date": "2026-12-11",
        "updates.note.v04012.items": "PTC is now presented only inside the agent activity stream: the PTC summary line was removed from the final change-overview card; the step header now reads in plain words ('Parallel calls · N total (Read 8 · Search 4)'), the summary header reads 'Batch parallel calls: M tools', and expanded chips keep tool names with counts; counts are no longer lost at settle time (the start-of-run extraction from the full script is kept and only statuses are updated instead of re-extracting from truncated display arguments), and bracket notation tools['x']( is counted too, so dozens of parallel calls tally accurately|Sidebar heading hierarchy harmonized: section headings (By time / By project) get larger, clearer type, and time-bucket headings are raised closer to project headings in size and weight for a coherent hierarchy",
        "updates.note.v04011.title": "v0.40.11 · Saved channels auto-connect on backend startup: QQ/WeChat and others no longer stay dormant after restart (Git: 8771269)",
        "updates.note.v04011.date": "2026-12-11",
        "updates.note.v04011.items": "Remote connections now resume automatically: messaging platforms with saved credentials that were not explicitly disconnected (QQ, WeChat/WeCom, Feishu, Telegram, Discord) connect on their own when the backend starts — no need to reopen Settings and click Connect for each one. Legacy saved profiles default to enabled for a smooth upgrade. A persisted enabled preference records your intent: choosing Disconnect keeps that channel dormant across restarts (credentials retained for one-click reconnect), while Connect re-enables auto-connect. Channels that were never configured still cost nothing at startup",
        "updates.note.v04020.title": "v0.40.20 · Stop button gets a rotating particle sphere (Git: c3af733)",
        "updates.note.v04020.date": "2026-12-11",
        "updates.note.v04020.items": "The stop button's line-drawn globe is replaced by 190 gray dots distributed over a fibonacci sphere, self-rotating with a tilt and depth-sorted dot size/alpha for a tangible 3D feel, still on the pale glass orb with a halo-backed center square stop glyph; it rotates only while busy with zero idle cost.",
        "updates.note.v04018.title": "v0.40.18 · Swarm naming unified and injection strengthened to mandated delegation (Git: 416ffbf)",
        "updates.note.v04018.date": "2026-12-11",
        "updates.note.v04018.items": "The swarm mode was named inconsistently across surfaces (Swarm here, literal equivalents elsewhere); user-facing names are now unified to Swarm across the shared command registry, desktop slash rows, mobile menus and chips, and backend help text. Enabling swarm still produced solo work: the full chain (add-menu toggle, wire prefix, same-turn backend mode application and prompt refresh, default concurrency 16) verified intact, but the injected guidance was a single permissive sentence that never named the delegation tool. It now mandates decompose-first parallel delegation via agent batch_tasks with board/task coordination and root synthesis, solo only for trivial or sequential remainders, pinned by a new backend unit test.",
        "updates.note.v04015.title": "v0.40.15 · Slash commands humanized, Swarm added to the add-menu, light theme tint and rotating-globe stop button (Git: 1784d24)",
        "updates.note.v04015.date": "2026-12-11",
        "updates.note.v04015.items": "The slash popover previously showed raw composer.cmd.* keys: sync pruning missed keys referenced only from the shared protocol package, so they were deleted as unused. The composer.cmd. and composer.slashHint prefixes are now dynamic-allowlisted and pruning scans the shared packages too; all 17 commands resolve in both languages with the human label leading the row. The add-menu gains the missing Swarm mode row (same toggle as /swarm, stackable). Scheme-C light tint: orange/ice aurora is baked slightly toward brand (still white-dominant), the composer light gradient picks up a brand wash, todo statuses use semantic hues (green/brand/red), telemetry values are deepened with brand icons, and low context usage now reads in brand color. The red stop disc becomes a pale glass orb whose meridian globe rotates only while busy, keeping a center square stop glyph and zero idle animation cost",
        "updates.note.v04010.title": "v0.40.10 · Feishu QR pairing fixed: authorization_pending no longer aborts polling, Telegram/Discord gateway resilience hardened (Git: 5d3f7c6)",
        "updates.note.v04010.date": "2026-12-11",
        "updates.note.v04010.items": "Feishu/Lark QR bot creation fix: device-flow polling answers authorization_pending with HTTP 400 as a normal protocol response, but the old status check treated it as fatal and killed pairing before any scan — polling now parses error bodies regardless of status and classifies them (pending keeps polling, slow_down backs off, denied/expired surface clearly), and transient network errors back off and resume instead of voiding the pairing; Telegram long-poll errors (409 conflict / 429 rate-limit / transport failures) previously spun in a tight loop — they now back off per error code with 401 surfaced as an auth failure; Discord gateway only marks Connected after READY (no more false-connected), close codes 4014 (missing privileged MESSAGE_CONTENT intent) and 4004 (invalid token) show actionable messages, and gateway reconnect requests (op 7) flow into the existing backoff reconnect|Desktop glass frost fix (Git: 8fa0530): the Gaussian blur slider previously only nudged reflection alpha by a 0.72-1.0 factor (zero effect with reflection off, the default), glass opacity curves were clamped nearly flat, and saturation was damped 72% in the shader. The aurora backdrop now bakes a real gaussian blur (low-res offscreen pass, cache-keyed, zero idle cost), saturation mix is 0.8, all six panel opacity curves are widened and dead panel params removed, wallpaper reflection is decoupled from blur and honestly renamed, settings are regrouped into App glass and Desktop reflection, and slider dedupe plus debounced saving ends per-tick rebuilds and disk writes",
        "updates.note.v0409.title": "v0.40.9 · Mobile remote experience overhaul: STUN hole-punching & LAN discovery direct links, screen-off keepalive, relay health cascade and session-drawer four-mode parity (Git: caa55fb / 9f129bb / d26544d / ce55cd3 / 30dc79d / 82648a5 / c80c17d / 78b8af4)",
        "updates.note.v0409.date": "2026-12-11",
        "updates.note.v0409.items": "Mobile connection speed-up (Mobile v1.18.0, shared server mobile surface): both-end STUN pre-probe with same-port reuse opens cone-NAT direct paths, zero-dependency LAN broadcast discovery ends stale QR addresses on the same Wi-Fi and upgrades relay paths to direct, an interactive QUIC profile (Cubic 512KiB initial window / 4MiB connection window / 3s keepalive) plus dual-lane connect racing removes truncated registration waits, custom relays support multiple addresses with concurrent health probes and automatic fallback to the free n0 relay when all are unreachable (no self-hosted server needed), and the mobile QUIC identity is now persistent; screen-off PARTIAL_WAKE_LOCK keepalive with Android 15+ foreground-service quota self-healing fixes flaky background connections; tiered foreground sync (catalog epoch short-circuit, deferred personal reconcile and session warm-cache) removes first-frame stalls; the settings ECG now renders real measured Ping/Pong RTT and jitter with a link-diagnostics card and one-tap report copy|Session drawer attains desktop parity: four group modes (by time / by project / time-then-project / project-then-time) with persisted mode and expansion state, in-drawer Sessions/Bot tabs, archive (with count) and connection footer shortcuts, and relative timestamps plus pending-question dots on session rows",
        "updates.note.v0408.title": "v0.40.8 · PTC subcalls surfaced in the activity view (step header, summary, sub-step chips, persistent turn overview) & sidebar groups over 6 items become a prompt-free wheel-scroll containment viewport (Git: 398c550)",
        "updates.note.v0408.date": "2026-12-11",
        "updates.note.v0408.items": "PTC orchestration presentation: backend sub-step extraction widens from chain()-only to tools.*/skills.* call sites aggregated by name with counts; the step header changes from 'Run script' to 'PTC orchestration + subcall makeup (e.g. readRaw×3 · search×2)'; the summary header shows 'PTC orchestration N scripts · M subcalls'; expanded sub-step chips aggregate by name+status with counts (failures first, capped at 12 kinds); and the turn change overview gains a persistent PTC summary line so read-only PTC turns still show their subcall makeup after the turn ends|Sidebar group containment: groups (by time / by project) with more than 6 items now render a fixed-height inner viewport (about 6 rows) — remaining items scroll naturally in/out with the mouse wheel inside the group, excess at the inner top/bottom hands off to the outer sidebar list, and there is no 'show more' prompt row; when the active session sits deep in a group the viewport starts offset to its page, and the inner builder only builds visible rows",
        "updates.note.v0407.title": "v0.40.7 · Preview-pane gray fog cured (drag-ghost opacity layer removed) & every preview file gets its own tab in the unified pane tab bar (Git: 7170b94)",
        "updates.note.v0407.date": "2026-12-11",
        "updates.note.v0407.items": "Gray-fog cure: dragging a split pane used to veil the live pane in a 22%-opacity ghost layer, so any missed drag-end/cancel callback (release outside the window, recognizer arena cancellation, a preview auto-opening mid-drag) left the drag state stuck forever — the preview pane stayed fogged and unclickable even after the v0.40.5 cancel-callback fix. The ghost layer is now removed entirely: the source pane stays fully opaque and interactive during drags (brand outline only) while the drag snapshot carries the feedback; the docked preview fade-in also moved from a TweenAnimationBuilder intermediate opacity to guaranteed-settling AnimatedOpacity/AnimatedContainer|Unified preview tabs: split preview panes no longer skip the pane tab bar — every preview file/diff/terminal/document/image/browser now expands into its own tab in the standard pane tab bar with a permanent close button, and select/close/close-others/new-window/split all route to the preview store exactly like session tabs; docked preview pills also keep a permanent close button; the + menu gains Document/Image/Group/Agent entries and the expand/restore-width action moved into the pane tab bar trailing actions",
        "updates.note.v0406.title": "v0.40.6 · Sidebar top restored to original painting: view segments & top gradient band removed, Sessions/Bot heading tabs back (Git: 359a1d7)",
        "updates.note.v0406.date": "2026-12-11",
        "updates.note.v0406.items": "Rolls back the v0.40.2 sidebar-top changes to the original painting: the Sessions/Bot/Preview segmented control added beside the brand mark (which squeezed/truncated the ZiAgent wordmark into a blue blob) is deleted, the heading row returns to the original text tabs, and the gradient band + list-top haze overlay covering the brand row are removed (they hid the logo and washed the sidebar in fog). Preview tabs live only in the preview pane's own top bar on the right. Sidebar nav mode keeps sessions/bots (persisted; any stored 'preview' value normalizes back to sessions). Embedded Bot chat, the drag-cancel fog fix, preview close semantics and copy fixes are unchanged",
        "updates.note.v0405.title": "v0.40.5 · Gray-fog ghost pane cured (drag-cancel left the 22% ghost slot stuck) & dual-pane previews now expand the right column (Git: f9410e2)",
        "updates.note.v0405.date": "2026-12-11",
        "updates.note.v0405.items": "Gray-fog root cause: while dragging a split pane its source renders as a 22%-opacity ghost by design, but drag cancellation (release outside the window / system cancel) fires Flutter's onDraggableCanceled instead of onDragEnd — which was never wired, leaving _draggingSlot stuck forever so the preview pane stayed fogged and unclickable. Both slot-drag entry points (split tab bar and preview-pane drag area) now wire the cancel callback, plus a 20s failsafe guard force-clears any stuck drag state (also cancelled on dispose)|Dual-pane preview placement fixed: previews previously preferred the bottom-right (BR) slot, squeezing into a new row at the bottom-right corner, and paneContentFor synthesized the docked preview into the top-right slot causing false 'already placed' hits. Placement now inspects raw slots and prefers top-right (TR) new column -> middle column (TC) for a three-column layout -> bottom-right fallback, so opening a preview in a dual-pane layout expands directly on the right",
        "updates.note.v0404.title": "v0.40.4 · Preview tab-close semantics unified (active tab only), deterministic copy & context-menu anchoring, automatic local push (Git: 8a302f1)",
        "updates.note.v0404.date": "2026-12-11",
        "updates.note.v0404.items": "Preview close no longer nukes sibling panes: the preview pane's top-right × now closes only the active preview tab (same semantics as the tab pill ×) instead of the whole split slot; closing the last tab hides a docked preview or removes only that preview slot, and _compactGrid no longer moves the middle column into the right column so sibling panes keep their slots instead of jumping; tab-pill close targets enlarged to 20px|Deterministic copy: ZiSelectableArea now explicitly grabs region focus on mouse-down selection and registers explicit Ctrl+C/Ctrl+A shortcuts writing straight to the system clipboard, fixing intermittent failures when focus sat in the composer|Context-menu anchoring cured: menu anchors are now converted in the nearest Overlay's coordinate space (previously always the root Overlay, so menus on local overlays were shifted by the overlay origin and flew away) — both selection and text-field menus land at the cursor|Automatic local push: a local bare remote `local` (Z:\\ziagent-local-remote.git) now backs every commit when no network remote exists, codified in AGENTS/versioning/git-workflow docs; never force-pushed",
        "updates.note.v0402.title": "v0.40.2 · Sidebar gray-fog stall cured (root LayoutBuilder hit-test flood), Winc-style closable view tabs, preview nav panel & embedded Bot chat (Git: c8cd9a1)",
        "updates.note.v0402.date": "2026-12-11",
        "updates.note.v0402.items": "Gray-fog cure: the root LayoutBuilder was hit-tested before layout during sidebar AnimatedSize animations (thousands of _RenderLayoutBuilder.hitTestChildren errors since this morning), each synchronously logging to disk and stalling the main isolate mid-fade — frames froze half-transparent as gray haze. Root now uses MediaQuery width and repeated errors are deduped for 3s; the Aurora desktop-reflection veil now fades vertically to zero by 62% height with a lower reflection cap, so the sidebar list is no longer blanketed in white fog|Sidebar view tabs aligned with Winc view_tabs: a segmented control (Sessions/Bot/Preview) sits at the brand-row right, vertically aligned with the sidebar toggle; segments are 28 wide, expand to 44 when active and reveal a close × (like session tabs) — closing a non-default view falls back to Sessions, closing Sessions hides the sidebar; the active view persists in ui_state.json across restarts. The Preview view lists every preview of this session (files/documents/PDF/images/web/terminals/subagents) with jump-to-pane and per-item close, plus a header × to close them all|Bot sidebar chat now matches the main window: opening a Bot topic shows it inline in the sidebar with a topic tab bar (switchable, individually closable, back arrow to the list), the full message flow and the bottom composer (ZiConversationPane) — no more jumping to the main window; group chats still open in the main area",
        "updates.note.v0401.title": "v0.40.1 · Unified sidebar collapse persistence, split-safe catalog reconciliation & a solid frosted sidebar header (Git: 78aa931)",
        "updates.note.v0401.date": "2026-12-11",
        "updates.note.v0401.items": "Unified sidebar collapse state: project/time/both combo modes share one sidebarGroupExpanded source of truth (proj:/time: keys persist globally) — switching views never resets collapsed groups; mode switches flush synchronously, backend switches merge instead of wiping expansion state, and stale large-group collapse animation state is cleared on view switch|Full split & tab restore after process restart: catalog reconciliation no longer detaches split-referenced sessions (lagging daemon snapshots cannot prune panes), is skipped while tabs restore, and saved chats of empty panes persist to tabs.json — six-pane layouts (incl. preview panes, focus and column/row weights) now survive restart intact without manual reopening|Solid frosted sidebar top: a solid-to-clear vertical glass gradient band backs the brand and Sessions/Bot tab rows while keeping the header crisp, plus a 24px haze mask over the list top so rows fade softly under the header (pure gradients, zero BackdropFilter/GPU blur cost)",
        "updates.note.v0400.title": "v0.40.0 · V9 Full-Stack Harness Refactor: Versioned Prefix v18, PTC/PDF Integrity, RSI Closure, Subagent Fixes & Bidirectional Workbench (Git: a802af5)",
        "updates.note.v0400.date": "2026-12-12",
        "updates.note.v0400.items": "Data integrity & input pipelines (Slice 1 · 4a46967): lifted PTC tools.readRaw/readJson to full 256 KiB (removing 200-line truncation), fixed QuickJS source excerpts, OOM normalization & Proxy introspection; centered GrepMem regex recall around actual match offsets; raised read inline threshold to 56 KiB with clean line-boundary spill & 404 sibling suggestions; added PDF content-stream + ToUnicode CMap fallback for LaTeX/arXiv PDFs; added 8-hex sha256 to edit & NO_COLOR/path cleanup in bash|RSI closure & tool polish (Slice 2 · 35e1295): validated and normalized evolve(feedback) skill IDs (no phantom ledger rows), preserved target_scope across auto_promote=false + promote_draft, auto-recorded PTC skills.<name>() exposures, emitted symmetric ziagent.self_update_ack on rollback, extended bench to bot-scoped skills; fixed misleading memory version-conflict error wrapper; added optional cwd to vcs|Tiered versioned prefix v18 & unified tools (Slice 3 · 2eece18): retired rigid 9-resident dogma repo-wide in favor of CachePoint::ToolsThrough versioned Tier-0 prefix (keeping todo resident); populated tool_search(search) tools list; enabled read(path=\"blob:...\"), memory(scope=\"session\"), unified schedules with manage_schedules alias, agent(action=\"self_bot\"), serde default preservation in schemas, 60%/75% context watermarks, and higher Explore read_spin tolerance|Subagent & 4-protocol cache convergence (Slices 4–5 · 7aa49b7 / 1b376d6): eliminated post-completion background-job double-wake and duplicate handoff delivery on subagents, added shared worker cache prefix keys and live active_tools/phase reporting (including pre-dispatched tools); fixed OpenAI Chat/Responses explicit-cache string/array shape flipping and added Gemini cache hit diagnostics|Bidirectional Desktop workbench (Slice 6 · a802af5): added desktop_preview focus/close actions, terminal job_id/cwd, real pane/image reporting, real filenames on read(png) DisplayAttachments, and reduced idle-busy View cloning in worker.rs",
        "updates.note.v0390.title": "v0.39.0 · Deterministic tool_summary & Two-Stage Session Recall, Persistent Desktop Decode Isolate & V7 Fixes (Git: 08b19d7)",
        "updates.note.v0390.date": "2026-12-11",
        "updates.note.v0390.items": "Deterministic tool_summary & two-stage session recall (V7-1): added zero-LLM per-tool-call summarizer (unwrapping tool_search calls), upgraded L1/L2 ClearToolOutputs placeholders to preserve concise Summary lines, and upgraded artifact(action=\"recall\") to filter self-calls and rank summary/timeline hits via bilingual BM25 (with lossless raw fallback)|Desktop smoothness & preview tab race fix (V7-5/V7-6): replaced per-frame Isolate.run msgpack decoding in ipc_client.dart with a persistent background Worker Isolate + TransferableTypedData zero-copy transfer; fixed workbench_state.dart overwriting sync html/image preview tabs before state commit and pruned acked directives in desktop_preview.rs|Tool metadata, prompt sync & noise reduction (V7-2/V7-3/V7-4): derived real read/write metadata in native_tools.rs and unwrapped tool_search in StuckDetector(read_spin), synced prompts.rs & entrypoint.rs, enabled 8–64 hex prefix matching + clean paths in verify(file_hash), compacted normal ptc sub_artifacts output, and enforced max_results on search(filenames)|RSI hygiene, memory & web improvements (V7-7/V7-8/V7-9/V7-10): filtered empty <bot_skill> tags, returned exact ptc_call on promote_draft, injected updated persona/SOUL excerpts on update_self, expanded bilingual synonyms & normalized scope=all memory ranking/counts, added X/Twitter login-wall detection in web_fetch & DDG fallback note in web_search, and normalized English domain errors in ziagent-core",
        "updates.note.v0381.title": "v0.38.1 · Q-CLEAN Single-Source Path Cleaning, Dead-Code Pruning & Full Verification (Git: 98178a9)",
        "updates.note.v0381.date": "2026-12-10",
        "updates.note.v0381.items": "Unified Windows verbatim path stripping (Q-CLEAN): consolidated 12 scattered \\\\?\\ and strip_win_verbatim copies across core/tools/runtime/harness/harness-ext/server into ziagent_core::paths::{clean_path_str, strip_win_verbatim_path}|Dead-code pruning & zero-warning verification: removed unused daemon_catalog::sanitize_instance_name wrapper; verified cargo check --all-targets (0 warnings), maint-map test fast (18/18), dart analyze (0 issues), and 6-chain protocol audit OK (234,040/240,000 lines)|Completed the entire 2026 Optimization Roadmap (Batch 0–Batch 5: F1–F12, S1–S4, Q-CLEAN) and staged latest Desktop & daemon binaries",
        "updates.note.v0380.title": "v0.38.0 · Single-Track RSI Evolution Flywheel, Cross-Lang Revocable Memory & Goal Pivot Guard (Git: f7ecd9c)",
        "updates.note.v0380.date": "2026-12-10",
        "updates.note.v0380.items": "Single-track RSI governance (F10): added list_drafts, inspect_draft, promote_draft, reject_draft, and bench actions to evolve, immediate in-turn ziagent.self_update_ack on update_self, and AutoDream digest summary in evolve(status)|Cross-language revocable memory (F10): added 16 bilingual engineering synonym groups to tokenize_bilingual so Chinese queries recall English rules with zero external dependencies; added memory update/revoke across project/user/bot and keyed versioned Bot memories|AutoDream friction clustering (F10): AutoDream now clusters recurring friction records (>=2) into structured harness_adapter drafts for model review and promotion|Goal Strategy-Switch Guard (F11): detects 2+ repeated identical Goal failures and injects pivot guidance while exposing goal criteria and failure streaks in runtime_context",
        "updates.note.v0370.title": "v0.37.0 · Resilient Web Fetch (PDF/Meta-Refresh/Soft-Block) & Bidirectional Desktop Preview (Git: 6330088)",
        "updates.note.v0370.date": "2026-12-10",
        "updates.note.v0370.items": "Resilient web_fetch (F12): added same-host <meta http-equiv=\"refresh\"> following (up to 2 hops), remote application/pdf (<=15 MB) text extraction & pagination, structured login-wall/anti-bot/soft-404 diagnostics (blocked_reason + suggested_fallback), natural paragraph-boundary pagination, classified network errors (DNS/TLS/proxy/timeout/reset), exact og:image meta parsing, and aligned max_chars schema (200,000)|Bidirectional Desktop Preview Workbench (F8): desktop_preview now validates local paths upfront, drops large inline content echoes in favor of compact content_bytes acks, and supports action=\"state\" to inspect open tabs & render acks; wired preview_ack and preview_interaction across the 6-chain protocol so Desktop reports real render outcomes and file saves back to the agent, plus upgraded & deduplicated DESKTOP_SIDEBAR_NOTICE",
        "updates.note.v0360.title": "v0.36.0 · Contract Single-Source, PTC 2.5, Tool UX, Agent/Bot Identity & Introspection (Git: 7db11cc)",
        "updates.note.v0360.date": "2026-12-10",
        "updates.note.v0360.items": "Aligned tool_search builtin_return_shape, memory mixed effects, and artifact max limit (128000), expanded render_ts_signature for oneOf/anyOf/const unions, and stripped Windows \\\\?\\ prefixes in verify output (F5)|Upgraded PTC 2.5 with skills Proxy introspection (Object.keys/in), tools.readArtifactText helper, QuickJS error source excerpts, and 150ms cancel confirmation (F6)|Fixed late Pre-edit check firing after edits, enriched write confirmations with lines/bytes/sha256, added parent-dir fuzzy suggestions on read 404, and refined Windows search hints and max_results footers (F7)|Fixed subagent elapsed_secs fallback and added active_tool_tail live terminal snippets, deduplicated 3x repeated agent(wait) reports, and bound regular/scheduled sessions to global:default with live bot_list busy status & stats (F9)|Added read-only runtime_context telemetry to evolve(status) exposing model, effort, context usage, compaction threshold, and active goal summary (F11)",
        "updates.note.v0351.title": "v0.35.1 · P0 Runtime Stability Hardening & 999-Turn/7-Day Resilience (Git: 944310f)",
        "updates.note.v0351.date": "2026-12-10",
        "updates.note.v0351.items": "Centralized cold-offload hydration via hydrated_request_view/hydrated_prefix_view and added explicit provider bridge diagnostics for unhandled blocks (F1)|Deferred Seen::views recording to post-commit on_review_outcome via ReadViewDelivered facts, eliminating false [FILE_UNCHANGED_STUB] responses after cancelled speculative pre_dispatch reads (F2)|Fixed reopened sessions and interrupted auto-retries skipping bound Bot persona/skills/memories refresh and spuriously emitting Cleared. overlays (F3)|Extended DAG concurrency scheduling to unwrap tool_search(action=\"call\") inner tool footprints and tightened verify/memory read-write scopes to prevent same-batch edit+verify races (F4)|Added bounded eviction for Seen::hashes, ColdOffloadIndex stale/retired agent pruning, and Runtime::notices caps for 999-turn/7-day stability (S1-S4)",
        "updates.note.v0350.title": "v0.35.0 · Bottom Platform Switcher, Full Uncollapsed History, Unified Preview Tab Splits & Spinner Fix",
        "updates.note.v0350.date": "2026-12-10",
        "updates.note.v0350.items": "Moved Windows / WSL2 runtime platform switching into the bottom-left quick-action capsule with custom platform logo icon and status popover|Removed default tail-80 session history truncation and periodic active trimming so full session history renders directly; fixed cold-offloaded AssistantContent::Opaque hydration gaps and non-replay/cross-model bridge handling behind the recurring unsupported-content retry error|Unified preview & subagent sidebar tab behavior with main tabs: drag tabs directly into split panes or tear off into new windows with full PDF/document/code/image/terminal/browser restoration and right-click split/new-window actions|Fixed frozen thinking & tool spinner animations (ZiSteppedClock) when visible windows lose focus or during startup visibility sync",
        "updates.note.v0340.title": "v0.34.0 · Native ConPTY Skia Terminal & Multi-Format Preview Upgrade",
        "updates.note.v0340.date": "2026-12-10",
        "updates.note.v0340.items": "Replaced the fake terminal input bar with a pure Skia VT100/ConPTY grid canvas featuring direct keyboard & control-sequence forwarding (Ctrl+C/Tab/Arrows/Alt), in-place OS IME composition, CJK wide-cell rendering, 10,000-line scrollback, and SGR mouse reporting|Added native terminal interactions: double-click word / triple-click line & auto-scrolling drag selection, bracketed paste with file-path fallback, themed context menu, Ctrl+F in-terminal find, zoom shortcuts, and workspace-aware shell switching (PowerShell 7 / Git Bash / CMD)|Upgraded multi-format preview views across PDF pages & outline TOC, virtualized Excel/CSV tables, zoomable image/SVG grids, pure Skia Mermaid diagrams, EPUB/DOCX readers, Hex binary view, and unified find bar",
        "updates.note.v0330.title": "v0.33.0 · Full-Stack Performance Breakthrough: Faster TTFT, Cold Payload Offloading, Windowed History & SwiftShader Slimming",
        "updates.note.v0330.date": "2026-12-10",
        "updates.note.v0330.items": "Slashed Time-To-First-Token (TTFT): disabled proxy gzip buffering on SSE streams (Accept-Encoding: identity / Cache-Control: no-cache), extended 180s keepalive with zero-token TLS preconnect on typing & model switch, eliminated first-attempt ChatRequest::clone, deferred initial session title scans, and bypassed worker cadence on first token for 0ms delivery|Cut backend & multi-window resident RAM: lazy ScheduleHub bootstrap, compact sorted binary-search models_dev index, pure-memory cold offloading of aged >=10 KiB tool results & >=16 KiB images into session blobs/ with KV-identical hydration, plus tail-80 windowed IPC history pagination and >=96 KiB Isolate decoding|Boosted SwiftShader UI fluidity: isolated settled streaming Markdown prefix blocks inside RepaintBoundary layers so only the live tail repaints, and slimmed heavy list/card blur shadows",
        "updates.note.v0321.title": "v0.32.1 · Custom Desktop Reflection Slider & Crisp Original Default Look",
        "updates.note.v0321.date": "2026-12-10",
        "updates.note.v0321.items": "Added a custom 0%–100% slider for sidebar & top-bar blurred desktop reflection in Appearance settings, defaulting to 0% to restore the crisp original look|Skips native Windows wallpaper capture, WIC blur decode, and window-rect IPC completely when set to 0%, and restores original aurora backdrop crispness",
        "updates.note.v0320.title": "v0.32.0 · Multi-Split & Multi-Session Memory Overhaul, SwiftShader-Only Lock & Subtle Chrome Backdrop Reflection",
        "updates.note.v0320.date": "2026-12-09",
        "updates.note.v0320.items": "Removed GPU render mode and heavy full-pane liveBlur completely, locking Windows to low-memory SwiftShader while adding zero-cost WIC-blurred real-time Windows desktop reflection on the left sidebar and top caption bar|Tightened multi-split and secondary-window frontend budgets (differentiated primary/secondary Skia, ImageCache & attachment budgets, 90s active gentle trim, 12.5 FPS focus-gated spinners, deduplicated split/streaming RepaintBoundaries, lazy secondary-window admin refreshes) plus automatic 60s unsubscribe/hibernation strictly for completely hidden idle tabs with seamless flicker-free wake|Overhauled Rust backend multi-session memory & concurrency (single Arc<Vec<DisplayItem>> zero-duplicate history projection, 16 KB head+tail UI display truncation, Arc-shared model catalogs with O(1) ptr_eq, adaptive 33ms/60ms multi-worker streaming, global shared WebClient & bounded 3-shell cross-session WarmShell pool, concurrent CARGO_BUILD_JOBS cap, and 90s dormant eviction)",
        "updates.note.v0313.title": "v0.31.3 · Unified Top-Right Pill Chrome, Split Pane Equalizer & Clean Project Grouping",
        "updates.note.v0313.date": "2026-12-09",
        "updates.note.v0313.items": "Unified the top-right panel/collapse button backdrop with the bottom-left capsule pill style|Added an Equalize Panes button to the top bar during split mode to restore balanced equal column/row proportions and compact pane positions in one click|Filtered local default daily YYYY-MM-DD folders out of the Project-grouped sidebar view so only real projects appear",
        "updates.note.v0312.title": "v0.31.2 · Legacy Plan Gate Removal, Draft Resurrection Fix & Compact Composer",
        "updates.note.v0312.date": "2026-12-09",
        "updates.note.v0312.items": "Removed obsolete `plan_phase`, `plan_submit`, `approve_plan`, `PlanPhase`/`PlanContract`/`PlanView`, and `pending_plan` plumbing (preserving legacy StrategyState JSON compatibility), added automatic post-turn reset for one-shot `/plan <prompt>`, and tightened single/multiline composer padding and send button size|Fixed sent drafts resurrecting on focus-gain or restart via immediate disk cleanup on submit with write-epoch guards and unconditional timestamp checks, separated `hasLocalUnsentDraft` from pending inputs, and decoupled composer inline tags from sticky session modes/running Goal (Mobile bumped to v1.16.2+28)",
        "updates.note.v0311.title": "v0.31.1 · Desktop Shortcut Launch & Staged Update Sync Fix",
        "updates.note.v0311.date": "2026-12-09",
        "updates.note.v0311.items": "Fixed `TryApplyPendingOnStartup` in `main.cpp` passing `DETACHED_PROCESS` to `powershell.exe` (which caused ConsoleHost to exit 0 silently without running `apply-pending.ps1` or opening the window), switching to `CREATE_NO_WINDOW` with premature-exit fallback and pending-apply mutex guard|Updated `install-ziagent.ps1` and `apply-pending.ps1` to always keep `Desktop\\ZiAgent.lnk`, Start Menu shortcuts, and `active-desktop.json` synced to the latest `current\\ziagent_desktop.exe` across direct installs, `-Stage`, and pending promotions",
        "updates.note.v0310.title": "v0.31.0 · Stable Home Wordmark, Unified Inline /Command Tags, Read-Only Streaming Plan & Adaptive Height Fix",
        "updates.note.v0310.date": "2026-12-09",
        "updates.note.v0310.items": "Fixed home `ZIAGENT` wordmark dimming/resampling after entering draft text by removing implicit opacity/slide/scale animations on input state transitions|Unified all `/commands` inside the composer input bar as inline icon + label tags (removing the floating `/goal` dock pill above the bar, with hover highlight/close, Backspace removal, and anchored Goal detail popover)|Switched Plan mode to OpenCode-style read-only streaming Markdown output: removed separate plan approval cards and blocking pause holds, and enforced read-only write/edit tool gates while Plan mode is active|Fixed multiline composer height jumping straight to 148px maxHeight by adding `heightFactor: 1.0` to `Align` and tightening multiline height/threshold measurements",
        "updates.note.v0301.title": "v0.30.1 · Zero-Downtime UI Hot-Update & Staged Pending Auto-Apply on Restart",
        "updates.note.v0301.date": "2026-12-09",
        "updates.note.v0301.items": "Added `-Stage` and locked-host auto-staging to `~/.ziagent/desktop/pending/` in `install-ziagent.ps1` (preserving live host processes) and fixed `-DesktopOnly` daemon SHA manifest tracking|Added pre-launch `pending/` atomic swap in `main.cpp` plus `ZiWindowBridge.promotePendingDaemonIfPresent` on daemon restart, ensuring isolated backend builds take effect automatically on next restart",
        "updates.note.v0300.title": "v0.30.0 · Isolated Dev Hot-Reload, Breakaway Self-Update, Network-Wait Suspend & Restart Recovery",
        "updates.note.v0300.date": "2026-12-07",
        "updates.note.v0300.items": "Host-sandbox isolation & decoupled updates: `--instance` / `ZIAGENT_LOCAL_DIR` isolates daemon sockets, Win32 mutexes/windows, and desktop drafts/logs; `install-ziagent.ps1` scopes process stops by install directory, enables `-DesktopOnly` UI-only relaunch without stopping daemon, and uses a breakaway self-updater outside ProcessJob, paired with `scripts/dev-ziagent.ps1` for `flutter run` hot reload|End-to-end crash/restart recovery: resets `RestartCount` on `TurnEnd::Answered`, marks `StopCause::Restarted` via `shutdown_for_restart`, persists active busy sessions for proactive daemon boot recovery, and fixes the desktop `subscribe` `_eligibleAutoRetrySids` race while extending reconnect backoff to ~14s|Network outage suspend & auto-resume: classifies offline/DNS/timeout/proxy failures in `ziagent-core`/`ziagent-provider` and enters interruptible `Verdict::WaitForNetwork` with Windows `NotifyIpInterfaceChange` instant wakeup + TCP reachability probing",
        "updates.note.v0290.title": "v0.29.0 · Cross-End Performance & Memory Overhaul, Shared UI Core Expansion & Mobile v1.16.0 Full Parity",
        "updates.note.v0290.date": "2026-12-07",
        "updates.note.v0290.items": "Deep slimming and P0 performance/memory fixes across ziagent_protocol, ziagent_ui_core, desktop, and mobile: memoized SessionStateView activeJobs/subagents, deferred cached LCS diffs, 64-entry LRU Markdown inline/highlight caches, O(tail) thought ticker, zero TextPainter leaks, async debounced desktop draft writes, mobile FFI worker cap/zero-copy reads/30fps idle 3D portrait/single-flight media downloads/virtualized drawer lists — cutting total production code to 197.6K / 200K lines|Extracted single-source cross-end widgets into ziagent_ui_core (ZiPlanApprovalCard, ZiContextRingPainter, ZiContextBreakdownPanel, ZiDeliverableListCard, ZiSubagentDetailBody) and upgraded Desktop group chat live member rows to ZiTraceTimeline + queued badges|Upgraded Mobile to v1.16.0+26 with new `/v1/sessions/archived{,/restore,/delete}` server routes for full Desktop parity: plan approval, explore reset, multi-question progress, deliverables & subagent inspection, To-Do collapse sync, full job logs + custom stdin, text/code artifact previews, composer context ring & breakdown + `/compact`, slash suggestions, active modes/upload progress, per-session drafts + lossless stop/recall recovery, user message inline edit/rewind, Settings archive & model policy, Bot roster search, and Group task board + cross-group relay",
        "updates.note.v0280.title": "v0.28.0 · Dedicated Image Generation & Inline Previews, Draft/Recovery Persistence & Mobile v1.15.0 Parity",
        "updates.note.v0280.date": "2026-12-06",
        "updates.note.v0280.items": "Added 1-to-1 image generation model routing (`generate_image`), shared inline image galleries & Markdown image previews across Desktop/Mobile, plus desktop unsent draft/attachment/tab persistence and auto-retry recovery|Upgraded Mobile to v1.15.0+25 alongside backend & FFI streaming optimizations: `POST /v1/sessions/fork`, `OnceLock`/catalog-view open caches, `zi_net_poll_batch` binary batching with Isolate delta coalescing, 16ms worker throttle, and incremental Markdown streaming prefix cache|Full Mobile UX parity: horizontal swipe isolation inside overflowing Markdown blocks, TextPainter multiline composer expansion, optimistic new-session & group/chat sending, drawer fork/status glyphs, Jump-to-Bottom + error retry, full Bot advanced fields, and `swarm` mode",
        "updates.note.v0270.title": "v0.27.0 · Tabbed Preview Workspace, Full Text Selection & Context Menus, Usage Charts Upgrade & Compact Durations",
        "updates.note.v0270.date": "2026-12-06",
        "updates.note.v0270.items": "Upgraded the desktop right preview pane to a multi-tab bar with `+` new-tab menu (Terminal, Lightweight Browser, File & Code, Documents, Images, Group & Agent tabs) preserving active ConPTY shells across tab switches; removed the completed To-Do green dot from the collapsed pill (`[ ^ ]`) and merged diff line numbers into a single-column gutter alongside Mobile v1.14.0+24|Rebuilt desktop text selection and editable-input interactions across all 5 themes: boosted selection highlight contrast, added drag-release Copy/Select-All popups and themed right-click menus across messages, expanded thinking blocks, and diff code, and unified all inputs with mouse drag/word selection and themed Cut/Copy/Paste/Select-All menus (preserving clipboard media paste fallback)|Standardized duration formatting across Desktop, Mobile, and shared UI core to compact lowercase `45s` / `5m23s` / `1h2m3s` with fixed minute direction detection in `ZiHopNumber`; added vertical top-less/bottom-more heatmap legend, Sunday row `S`, `1M / 6M / 1Y` heatmap range selector with adaptive square cell sizing, and narrow-window responsive bar windowing in Model Token Usage Trend",
        "updates.note.v0262.title": "v0.26.2 · Lean Zero-Copy ziagent-core, Cross-Crate Dedup/Fixes & Unidirectional DAG Splits",
        "updates.note.v0262.date": "2026-12-06",
        "updates.note.v0262.items": "Deeply slimmed and optimized ziagent-core (-4,545 lines, dropped unused bytes/url/web-time): removed RecordBuffer/Recorder, 33-vendor static tables, wasm_compat/wire/prelude, and unreachable options; refactored history::adapt and remap_cache_points to zero-copy &[Arc<Message>]; boxed ErrorReport/ProviderError (304B->~112B) and eliminated hot-path allocations in Fingerprint/content_hash/SystemPrompt/diagnostic::enabled()|Cross-crate fixes & memory wins: fixed missing .await on companion_bridge send_bus_envelope and same-second terminal_checks retention flake; boxed IpcPush::Patch (3,200B->~408B), Meta::Event, and SchedulePushEvent; added ScheduleHub::drop task cleanup; deduplicated Runtime tool pre-dispatch checks and model_admin mutations while removing 270L of dead RL export code|Extracted L0 single-source iroh wire crate ziagent-iroh-wire (deduplicating mobile-net/iroh_remote/peer_mesh, syncing Mobile to v1.13.1+23) and L2 runtime-free ziagent-harness-ext (~6.7K lines of html_markdown/web_tools/usage/trace/evolution, removing reqwest/memchr from ziagent-harness), lowering production budget to 193.6K/200K lines",
        "updates.note.v0261.title": "v0.26.1 · Ruthless Core Test Pruning, Production E2E Probe Removal & ZIMP Framing Unit Coverage",
        "updates.note.v0261.date": "2026-12-06",
        "updates.note.v0261.items": "Removed production-bundled e2e_probe.dart, --e2e-probe hook, dead Win32 setWindowSize bridge, and synthetic 3-window E2E script, reclaiming 575 production source lines|Eliminated all brittle UI testWidgets and low-value boilerplate tests, cutting the suite from 38 files / 256 tests / 23.1K lines to 25 files / 91 high-signal bug-catching tests / 7.1K lines (-70%) while adding pure-memory ZiIpcClient ZIMP 8B framing split/coalesce/malformed tests|Cleaned unused Rust test dev-dependencies and dead #[cfg(test)] hooks, and tightened maint-map.py strict audit gates to permanently block test bloat and brittle widget tests",
        "updates.note.v0260.title": "v0.26.0 · iroh Anti-Drop/Chunked Image Upload/Custom Relay, Anti-Slop Companion & Mobile Composer Upgrade",
        "updates.note.v0260.date": "2026-12-06",
        "updates.note.v0260.items": "Eliminated ~5s iroh reconnect loops and multi-image connection lost errors via cancel-safe reader_task + mpsc::channel(64) push framing, coalesced write_all, Rust/Kotlin network callback debouncing, portmapper + IPv6 discovery, custom TLS relay support, and chunked 256 KiB blob_sha256 command attachment uploads|Overhauled Personal Companion and Moments using Meta Muse / GrokBot patterns to strip robotic AI phrasing, isolate lightweight Moment reactions, prevent opener repetition, and sync customizable companion identity/style/soul across Desktop & Mobile|Synced Mobile to v1.13.0+22 with real pending image thumbnails, desktop-aligned localized + mode items/icons, expand button stacked above send, 4-line collapsed height, and LayerLink-anchored popovers",
        "updates.note.v0250.title": "v0.25.0 · Line-Level Red/Green Collapsible Diffs, Request-Time Session Grouping & Rich Preview Toolbar",
        "updates.note.v0250.date": "2026-12-06",
        "updates.note.v0250.items": "Added shared line-level red/green collapsible Diff views across Desktop preview pane, Desktop/Mobile expanded edit/write tool steps (replacing raw JSON args/output), and the Mobile diff sheet via ZiLineDiffView|Fixed historical sessions jumping to Today on open, click, or rename across Rust daemon, Desktop, and Mobile by projecting and sorting strictly on real last_request_ms timestamps|Upgraded Desktop right preview pane to sleek SVG icon buttons with tooltips, replaced Open File with native Reveal in Folder, and defaulted .md / .txt / .docx / .pptx / .xlsx & code previews to high-fidelity rendered mode with an explicit Edit Source icon toggle|Synced Mobile to v1.12.0+21 with line-level diff inspection and accurate request-time session buckets",
        "updates.note.v0240.title": "v0.24.0 · Above-Bubble Image & All-File Attachment Previews, 1+3 Sidebar Capsules & Refined Output Rhythm",
        "updates.note.v0240.date": "2026-12-06",
        "updates.note.v0240.items": "Rebuilt user message attachments across Desktop and Mobile (upgraded to v1.11.0+20): eliminated [2 张图片附件], <attached_file>, and [附加 ...] text leaks across settled, queued, and optimistic messages; user images persist via session artifacts + LRU cache and render as real thumbnails above user messages, while TXT/PDF/Office/code/audio/video/folders render typed badge cards with click-to-preview|Added subtle adaptive 1+3 grouped pill capsules to the sidebar bottom-left bar ([Settings] + [Usage, Schedules, Connections]) across all 5 light and dark themes while keeping hover summary popovers|Redesigned Output Rhythm Style in General & Bot Settings into left-to-right Step-by-step / Default (centered default) / Silent segments with per-option hover tooltips and calmer low-frequency Default narration guidance (zero KV Cache breaks)",
        "updates.note.v0230.title": "v0.23.0 · Cross-Device Session Sync Parity, Mobile Local-First Cache & iroh QUIC Hardening",
        "updates.note.v0230.date": "2026-12-06",
        "updates.note.v0230.items": "Added ZIMP DeleteSession/DeleteSavedSession RPCs and _syncCatalogOpenTabs on Desktop for instant cross-device session create/delete parity; added daemon catalog_epoch coalescing + 5s workspace TTL cache, recency-sorted open catalog, and FormFactor preservation on Unknown headers|Added 1-RTT ?include_view=1 support on session/bot/companion open routes and known_rev skip on iroh push session slots|Upgraded Mobile to v1.10.0+19 with 48-session persistent HostCacheStore (16 startup preload, 12 RAM hot LRU, silent background prefetch), RPC stream isolation from push teardown, non-blocking push loop boot, and Android service deduplication",
        "updates.note.v0221.title": "v0.22.1 · To-Do Auto-Collapse Selector Fix, Mobile Menu Alignment & Full Regression Coverage",
        "updates.note.v0221.date": "2026-12-06",
        "updates.note.v0221.items": "Fixed _ComposerSlot fine-grained selector missing todo.collapsed and pinnedConstraints.length updates so backend-driven To-Do auto-collapse syncs immediately|Aligned Mobile drawer session menu order (placing Archive directly above Delete) and cleaned up Rust workspace compiler warnings|Added full state and widget regression coverage for unused empty-session auto-dispose guards, runtime TodoList.collapsed sync, collapsible time folders, Ctrl+Shift+B branching, and the 4-button sidebar bottom bar popovers",
        "updates.note.v0220.title": "v0.22.0 · Dead Transport Removal, Unified 4-Protocol SSE Driver, Full-Stack Hot-Path Dedup & Mobile v1.9.0",
        "updates.note.v0220.date": "2026-12-06",
        "updates.note.v0220.items": "Removed legacy unused TCP/WebSocket server layer (http_ws.rs, LocalApi, axum ws feature), converged server push onto the real 2-channel Desktop ZIMP / Mobile iroh architecture, and migrated HTTP integration tests to zero-port in-process Router dispatch|Unified all 4 model protocol SSE streamers (Anthropic, Gemini, OpenAI Chat, OpenAI Responses) onto a single generic SseStreamer<H: SseHandler> in ziagent-provider, and deduplicated Runtime Native/PTC tool settlement, Tools search/shell paths, Harness capability/projection/effort paths, Server cron/bridge paths, and Memory output-clearing|Upgraded Mobile to v1.9.0+17 with ZiMobileChatPageMixin unifying all 3 chat tabs plus consolidated Moments/Notes/Bot sheets & session catalog helpers, and tightened Desktop model-provider/project modals — bringing total production code down to 195.7K / 200K lines",
        "updates.note.v0210.title": "v0.21.0 · Full-Stack Cross-Platform Unification, Fine-Grained Streaming Isolation & Anti-Duplication Guardrails",
        "updates.note.v0210.date": "2026-12-06",
        "updates.note.v0210.items": "Converged Effort Sparkle Slider, Rich Markdown + native LaTeX + syntax highlighting, Question Card, and Diff Summary Card into packages/ziagent_ui_core (shrinking Desktop adapters to ≤115L thin bridges while bringing native LaTeX/highlighting to Mobile) and eliminated all 8 whole-state Desktop watches and State→Widgets back-edges|Upgraded Mobile to v1.8.0+16 with unified mobile_chat_shared.dart, RepaintBoundary-isolated streaming live tails (zero full-page rebuilds per token), and leaner single-worker ziagent-mobile-net Tokio threads|Deduplicated Rust Runtime/Provider/Harness/Server hot paths, removed dead Cargo dependencies, tightened Tokio feature sets, enabled release fat LTO + release_max_level_info, and enforced permanent Gate #9 in maint-map.py audit --strict",
        "updates.note.v0200.title": "v0.20.0 · Unified Session ID & Branching, Collapsible Time Groups, Empty-Session Cleanup, Auto-Fold To-Do & Sidebar Quick Bar",
        "updates.note.v0200.date": "2026-12-06",
        "updates.note.v0200.items": "Unified new session directory UUID, SessionIdentity, and root KV Cache Key; simplified copy action to a single session ID and placed Archive directly above Delete|Added session branching (menu action + Ctrl+Shift+B preserving parent KV Cache routing) and automatic close/delete when leaving unused empty new sessions (protecting drafts, attachments, slash pills, Bot sessions, and split panes)|Made time-grouped folders collapsible (Today/Yesterday expanded, Last 7 Days/Older collapsed by default with auto-expand on search or active session), wired backend-driven To-Do auto-collapse on completion, and expanded the bottom-left bar to 4 buttons with hover summaries",
        "updates.note.v0190.title": "v0.19.0 · Composer Caret & Focus Feedback, Provider-Grouped Model Picker & Usage Charts Polish",
        "updates.note.v0190.date": "2026-12-05",
        "updates.note.v0190.items": "Fixed Win32 focus/tray-restore state sync, full-area text cursor hit target, crisp 2px caret painting & focused composer rim highlight|Normalized effort label to XHigh and rebuilt Desktop/Mobile model pickers into collapsible Provider → Model hierarchies with exact ID disambiguation & live sync|Balanced top-bar left/right collapse icons and upgraded usage heatmap square sizing, trend bar widths & proportional By-Session token bars alongside Mobile v1.7.1+14",
        "updates.note.v0181.title": "v0.18.1 · Live Settings Wiring, Global Effort Slider Fix, Autonomous Milestone Rhythm & Universal Schedules",
        "updates.note.v0181.date": "2026-12-05",
        "updates.note.v0181.items": "Fixed Settings → Models → Global Thinking Effort slider truncation, full-fill clamp, right-edge snap-back & idle ticker loop while persisting global_effort across daemon & open sessions|Wired outputStyle tab sync, idle defaultModel sync, background finish tray notifications, active-run sleep prevention, persistent daemon archiving + auto-archive sweep, compact To-Do popover, bidirectional sidebar slide & cleaner Theme header|Upgraded OutputStyle::Milestone dynamic tail guidance for restrained autonomous key-node updates alongside tool_calls (zero KV Cache breaks) and exposed deferred native manage_schedules + eager ScheduleHub boot to all sessions",
        "updates.note.v0180.title": "v0.18.0 · Full-Stack Multimodal & Attachment Compatibility, On-Device Camera & Strict Media Matching",
        "updates.note.v0180.date": "2026-12-05",
        "updates.note.v0180.items": "Split desktop attach menu into Images, Files & Folder with native UTF-16 BOM / GB18030 text, JSON, audio/video, PDF/Office & ICO support|Added cross-provider multimodal policy adaptation, blob offloading & automatic HTTP 400 media downgrade retries across all 4 model protocols|Shipped Mobile v1.7.0+13 with native FileProvider camera capture + EXIF baking, 32 KiB streaming pickers, 256 KiB chunked uploads & strict photo-vs-file matching",
        "updates.note.v0176.title": "v0.17.6 · End-to-End KV Cache Hit-Rate Fixes & Two-Decimal Telemetry",
        "updates.note.v0176.date": "2026-12-05",
        "updates.note.v0176.items": "Wired X-Session-Id / X-Parent-Session-Id headers for proxy routing, froze offered HTTP tools after turn 1, and isolated non-fork subagent cache keys across entrypoints|Serialized speculative pre-compaction against active main turns, skipped destructive warm-cache L1.5 rewrites, hashed ChatRole::System prefixes, and removed transient strategy Cleared. tombstones|Formatted bottom telemetry Prompt Cache Hit Rate to two decimal places (XX.XX%)",
        "updates.note.v0175.title": "v0.17.5 · Third-Party Attribution, Codebase Hygiene & Portable Daemon Discovery",
        "updates.note.v0175.date": "2026-12-05",
        "updates.note.v0175.items": "Added root THIRD_PARTY_NOTICES.md (rust-genai / shadcn/ui), cleaned internal comparison comments across Rust crates, refreshed README.md & scripts/README.md, and removed obsolete early probe scripts|Replaced hardcoded local daemon fallback path with portable workspace ancestor target/ discovery, normalized macOS Bundle ID (com.ziagent.desktop), and neutralized mobile project path placeholder",
        "updates.note.v0174.title": "v0.17.4 · Crisp Desktop Pointer/Drag UX & Real-Time Compaction Policy Upgrade",
        "updates.note.v0174.date": "2026-12-05",
        "updates.note.v0174.items": "Rebuilt sidebar hover tracking and session menu button (removed per-pixel radial shader repaints, 3px row gaps, and dynamic IgnorePointer swaps) and introduced zero-delay 8px-slop ZiDraggable with ValueNotifier split drop overlays to eliminate click cancellations, tab misfires, and drag stalls|Updated Context & Compaction ranges and defaults (summary threshold 60%–120% default 90%, retained tail 1%–40% default 5%), removed the redundant reset button, and fixed worker reload ordering + LastUsage anchor preservation so threshold updates apply live without blocking speculative compaction",
        "updates.note.v0173.title": "v0.17.3 · End-to-End Image Normalization (BMP→PNG) & Lossless Draft/Attachment Preservation",
        "updates.note.v0173.date": "2026-12-05",
        "updates.note.v0173.items": "Fixed unsupported image format: image/bmp on Windows clipboard paste and local BMP uploads via shared PNG normalization, magic-byte sniffing, and pure-Rust backend BMP→PNG transcoding|Eliminated swallowed text and attachments on send failure across Desktop composer/group chat and Mobile Page 1; raised command payload limit to 16 MiB and enabled directory drag-and-drop",
        "updates.note.v0172.title": "v0.17.2 · Full IME/Backspace Stability, Group Timeline Parity, Synced-Note Auto-Memory & Version Badge",
        "updates.note.v0172.date": "2026-12-05",
        "updates.note.v0172.items": "Added an explicit version badge in Desktop Settings → Updates and bridged synced mobile notes into background automatic memory distillation with idempotent dedup|Upgraded shared ZiQuestionCard custom-reply input with full TextSelectionGestureDetectorBuilder keyboard & selection handling|Synced alongside Mobile v1.6.1+10 (GlobalKey preservation across pill expand/empty transitions, shell-swipe blocking across all fields, ZiTraceTimeline in group live members, and zero-hitch model/effort sheet curves)",
        "updates.note.v0171.title": "v0.17.1 · Auto-Memory Distillation, Shared Timeline Core & Mobile v1.6.0 Sync",
        "updates.note.v0171.date": "2026-12-05",
        "updates.note.v0171.items": "Added automatic background memory distillation and semantic upsert/supersede/recall (personal_space/memory_auto.rs) after companion turns and note writes|Upgraded shared ziagent_ui_core ZiTraceTimeline & streaming thought blocks to unify mobile and desktop agent-activity presentation|Synced alongside Mobile v1.6.0+9 (unified Bot/group pill composer, IME survival across glass transitions, 5 independent themes with Pure Obsidian, and smooth model/effort sheet)",
        "updates.note.v0170.title": "v0.17.0 · PTC 2.0 High-Throughput Parallelism, Autonomous Bot Self-Evolution & Zero-Lock Collab",
        "updates.note.v0170.date": "2026-12-05",
        "updates.note.v0170.items": "PTC 2.0 lifts the 128-call ceiling with mapLimit/batch, 256KiB inline payloads, 0ms completion wake, and WarmShell pooling; wires parallel_tool_calls and ziagent.base.v14 to maximize same-turn parallel tool calls|Unified autonomous Bot self-evolution (including global:default for regular chats) with evolve tool for snapshot+rollback hot-reloaded SOUL/prompts/constraints/memories, executable CompiledPtcSkill via ptc skills.<name>(), MemClaw supersede-before-dedup, and tombstone pruning|Zero-worktree, zero-lock multi-Bot shared-workspace collaboration (<0.1ms CAS + non-overlapping edit auto-rebase + shared group workspace + Coordinator barrier + 5-mode StuckDetector + 0-RAM dormant eviction + iroh 0x02 PUSH peer wake)",
        "updates.note.v0161.title": "v0.16.1 · Cross-Device Session Ops, Live Bot Status, Multimodal Moments & Faster iroh Links",
        "updates.note.v0161.date": "2026-12-05",
        "updates.note.v0161.items": "Added daemon session archive, Markdown export, checked delete, project workspace creation (/v1/workspaces*), and real-time Bot busy/activity/error status pushes|Upgraded personal space with multimodal Moment reactions, instant react-now triggers, life-memory CRUD, and LLM tagging/classification plus persistent iroh UDP port & LAN hints|Synced alongside Mobile v1.5.0+8 covering project drawer, live Bot 1:1 TraceTimeline, and Pages 3/4 companion upgrades",
        "updates.note.v0160.title": "v0.16.0 · Rounded Split Grid & 1:1 Dragging, Wider Tabs, Cleaner Settings & Flexible Send Hotkeys",
        "updates.note.v0160.date": "2026-12-04",
        "updates.note.v0160.items": "Unified rounded corner clipping and single focus border across all 4 split panes, tightened gaps to 4px, and rebuilt resize seams for zero-slop 1:1 cursor tracking|Increased minimum tab width by ~20% (96px top / 80px split) for cleaner proportions on short titles|Removed redundant Color mode row in Theme and Reset 700K button in Models; added customizable Enter behavior and Send shortcut (Enter / Ctrl+Enter / Ctrl+Shift+Enter) with explicit multi-combo newlines",
        "updates.note.v0150.title": "v0.15.0 · 5-Theme System, Smooth Global Transitions, Compact Mode Menu & Explore Fixes",
        "updates.note.v0150.date": "2026-12-04",
        "updates.note.v0150.items": "Added Pure White & zero-blue-cast Pure Obsidian themes alongside Deep Blue (renamed from Geek Obsidian), fixed selected theme-card cyan fill bleed, and added dual light/dark preference memory|Added smooth animated project-group collapse in sidebar plus click transitions across dialogs, modals, tabs, and detail views; compacted composer '+' menu with 4 bespoke mode SVG icons and in-bar mode pills|Removed provider supply card from Usage with pricing management unified under Models; fixed backend /explore compaction anchoring, 5-phase progression guidance & phase-gate bypasses",
        "updates.note.v0141.title": "v0.14.1 · Cross-Device Real-Time Push, Incremental Revision Sync & Saved Session Mount",
        "updates.note.v0141.date": "2026-12-04",
        "updates.note.v0141.items": "Fixed iroh catalog push broadcast and added real-time models, bot_event, and group_event push streams with up to 4 concurrent hot session slots|Added ?known_rev= conditional skip on GET /v1/sessions/{id} and session_dir resume support paired with mobile per-host local cache|Aligned mobile v1.4.0 Sessions topbar alignment and Open Design 1:1 Moments/Notes parity",
        "updates.note.v0140.title": "v0.14.0 · Project Workflow, Global Context Persistence & Cool Obsidian Dark Mode",
        "updates.note.v0140.date": "2026-12-04",
        "updates.note.v0140.items": "Added local-first Create/Open Project modal from the project-grouped sidebar (+), enlarged project header hierarchy, and replaced project session counts with quick new-chat buttons|Persisted global default context window and auto-compaction thresholds to ~/.ziagent/config.json (per-model length takes higher priority) and fixed proportional keep-token scaling across live compaction|Converted Settings -> General Shell selector into a compact dropdown popover and rebuilt Dark mode in pure cool-toned geek black with silver-white and ice-blue accents",
        "updates.note.v0131.title": "v0.13.1 · Persistent Code Rewind, Live Tool OutputChunks & Approval-Free Policy",
        "updates.note.v0131.date": "2026-12-04",
        "updates.note.v0131.items": "Removed all tool-call approval and permission-blocking gates, codifying permanent no-OS-sandbox and no-tool-approval rules in project governance|Persisted pre-write file checkpoints into session artifacts across daemon restarts and added an optional synced-file-rollback toggle in desktop prompt edit-and-resubmit|Wired zero-Tokio ToolEventEmitter across pre-dispatch and Windows WarmShell for live bash OutputChunk streaming into ToolEventBus and /trace",
        "updates.note.v0130.title": "v0.13.0 · Unified Tool Event Bus, Native vcs & Core Execution Upgrade",
        "updates.note.v0130.date": "2026-12-04",
        "updates.note.v0130.items": "Added ToolEventEnvelope lifecycle bus with bounded replay, MachineValue/UiMetadata result views, bash wake_on_exit event wake, and native read-only deferred vcs tool|Hardened runtime & adapters: Anthropic eager_input_streaming with 400 fallback, Prefix Hash Guard, Vertex partialArgs, read unchanged stub + L1.5 batch masking, 5-layer edit fallbacks, PTC Return-Shape, BM25 tool_search, and regex GrepMem recall|Eliminated all >1,500-line giant source files across the repository (2 -> 0)",
        "updates.note.v0120.title": "v0.12.0 · Borderless Diff Counters, Paper-Wash Inline Code & Linear Diff Icons",
        "updates.note.v0120.date": "2026-12-04",
        "updates.note.v0120.items": "Removed tinted pill backgrounds and borders from tool and diff-summary +N / -M rolling counters for cleaner scanning|Switched Markdown inline code in prose and tables to borderless native TextSpan with ultra-light paper tint for seamless wrapping and text selection|Replaced A/M letter boxes in changed-files cards with clean 13px linear icons while retaining the compact proportion bar",
        "updates.note.v0110.title": "v0.11.0 · Rolling Number & Whole-Second Thinking Timer",
        "updates.note.v0110.date": "2026-12-04",
        "updates.note.v0110.items": "Rebuilt ZiHopNumber with OpenCode-style 30-cell rolling digit strip (600ms cubic roll, 18% vertical edge mask, 560ms width easing & jump-free static settle)|Removed fractional decimals from live thinking timer to display steady whole seconds (0s, 1s)|Applied rolling numbers globally across composer telemetry (cache %, tok/s), Usage analytics, Schedules, QR countdown & shared UI core",
        "updates.note.v0100.title": "v0.10.0 · Initial Release",
        "updates.note.v0100.date": "2026-12-04",
        "updates.note.v0100.items": "Completed pure-async Rust Runtime + AF_UNIX daemon and native Flutter Desktop workbench|Added PC-to-PC iroh 1.6 mesh collaboration, multi-source Personal Space sync & mobile companion|Initialized desktop 4-digit version 0.10.0 (major . big . feature . patch)",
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
        "telemetry.workdirTooltip": "工作目录：{dir}（点击选择新对话工作目录）",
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
        "updates.note.v0430.title": "v0.43.0 · 手机直连恢复，历史可离线翻阅 (Git: 1762595)",
        "updates.note.v0430.date": "2026-12-19",
        "updates.note.v0430.items": "请同时更新手机至 v1.21.0。修复直连后目录能看到、会话却一直加载的问题，网络连接和历史同步进度分开显示。|手机首次连接会在后台分批保存可见历史，重连只补有变化的分块。打开时先读本地，加载失败可重试。桌面历史按小页预取，未变目录不再重复写入。",
        "updates.note.v042161.title": "v0.42.161 · 时间线按实际发生顺序显示，点哪一步就看哪一步 (Git: 159734e)",
        "updates.note.v042161.date": "2026-12-18",
        "updates.note.v042161.items": "用户头像左边显示发送时刻，点头像查看问题与附件。阶段说明、思考摘要、工具和回复同级排列，活动过多时在左栏单独滚动。|点工具只显示本次调用的命令、结果或差异；点文件横跨左中两栏查看，关闭后回到原步骤。长摘要和工具输出按需读取，轮内压缩不再多算一次提问。",
        "updates.buildMac": "v0.45.0 · Build 2026.12.20 · macOS arm64",
        "updates.buildWin": "v0.45.0 · Build 2026.12.20 · Windows x64",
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
        "telemetry.workdirTooltip": "Working directory: {dir} (click to pick where the next new chat starts)",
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
        "updates.note.v0430.title": "v0.43.0 · Mobile direct connections and offline history (Git: 1762595)",
        "updates.note.v0430.date": "2026-12-19",
        "updates.note.v0430.items": "Update Mobile to v1.21.0 too. Fixed a stall where a connected phone could list sessions but not read them. Connection status and sync progress are now separate.|Visible history downloads in the background. Reconnects only transfer changed chunks. Sessions open from local storage first, with retry on failure. Desktop prefetches smaller pages and skips unchanged index writes.",
        "updates.note.v042161.title": "v0.42.161 · Timeline: inspect one activity at a time (Git: 159734e)",
        "updates.note.v042161.date": "2026-12-18",
        "updates.note.v042161.items": "Sent times appear next to the avatar. Click the avatar for the original message and attachments. Progress, summaries, tools and replies share one scrollable list.|Select a call to see just its command and output. File diffs span two columns and return to the previous step when closed. Long text loads on demand. In-turn compaction no longer starts another request.",
        "updates.buildMac": "v0.45.0 · Build 2026.12.20 · macOS arm64",
        "updates.buildWin": "v0.45.0 · Build 2026.12.20 · Windows x64",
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


DYNAMIC_I18N_PREFIXES = ("settings.nav.", "theme.preset.", "updates.note.", "composer.addMode.", "composer.cmd.", "composer.slashHint")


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
