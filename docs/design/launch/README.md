# ZiAgent 发布素材

「说出你的愿望」沿用原生工作台的输入提示。官网负责把产品愿景、真实交付和工程实现讲清楚。宣传片把同一条线索剪成六段，用产品画面、短字幕和器乐配乐推进。

- 官网项目入口为 [site/index.html](site/index.html)。三个演示步骤对应原生工作台的任务提交、工具执行和文件交付。首页和官网宣传片播放器都能在 OpenDesign 预览。
- 宣传片项目入口为 [film/index.html](film/index.html)。时间轴支持逐段查看分镜。43 秒、1920 × 1080、30 fps 的成片文件名为 `ZiAgent-Launch.mp4`。官网播放器读取同一份成片，文件名为 `site/launch.mp4`。

## 素材与依据

- 品牌色来自 Windows 隔离实例的奶油白背景和橙色品牌字标。标志和 Bot 肖像直接取自现有 ZiAgent 素材。Core 的金属 Z 采用内建 ImageGen 制作，设计简报为「黑钛金属微距、折线 Z 沿槽发出橙暖光、左侧为留字区域」。
- 桌面画面来自本机隔离运行的 ZiAgent。示例模型接口返回可控的固定响应，ZiAgent 通过实际运行时和原生工具读取 `notes.md`、写入 `launch-checklist.md`。画面裁去底部的本机路径。日志用真实会话的顺序号及输入、`read`、`write`、回复四条记录，发布时仅保留所示字段。
- 纯异步 Rust 运行时、四协议模型适配、9 个常驻工具以及 JSONL 会话日志见[项目介绍](../../../README.md)和[仓库总览](../../generated/REPO-ATLAS.md)。2026 年 12 月 11 日运行 `scripts/source-budget.py` 得到 234,046 行，24 万行是生产源码预算。Windows 隔离运行的发行版守护进程在单次本地读写任务结束后，5 次 `PrivateMemorySize64` 采样中位数为 62.2 MiB。冷换出、按需恢复、四层上下文压缩、Bot 记忆与 AutoDream 的依据和 999 轮 / 7 天的设计目标见[优化路线图](../ZIAGENT-OPTIMIZATION-ROADMAP-2026.md)。
- 首屏用工作台直接展示产品，参考 [Winc](https://winc.si/zh-cn/)、[Zed](https://zed.dev/) 和 [Linear](https://linear.app/)。把原生工具能力放进具体动作，参考 [Raycast](https://www.raycast.com/)、[Warp](https://www.warp.dev/) 和 [OpenBot](https://openbot.run/zh)。
- 用产品材质区分技术章节，用品牌主命题贯穿片头与片尾，参考 [Apple MacBook Pro](https://www.apple.com/macbook-pro/)、[Lusion](https://lusion.co/) 和 [KPR](https://kprverse.com/)。另看了 [Granola](https://www.granola.ai/) 将能力压缩成使用场景的方式。你提供的 DWO 链接在本次访问中无法加载。

## 导出宣传片

安装或准备 Node.js 22+、Python 3、Chromium 或 Chrome 和 FFmpeg。在 `film` 目录运行以下命令，把 Chromium 路径换成本机的实际路径。

```powershell
$score = Join-Path $env:TEMP 'ziagent-launch-score.wav'
python score.py $score
node render.mjs 'C:/path/to/chrome.exe' ZiAgent-Launch.mp4 $score
Copy-Item ZiAgent-Launch.mp4 ../site/launch.mp4
```

成片可独立投放。HTML、CSS、分镜时间轴、器乐合成脚本和网页素材一起保留在 Git。
