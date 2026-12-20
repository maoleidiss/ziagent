<p align="center">
  <img src="docs/design/assets/female-bc-v2/c2-sui.png" alt="ZiAgent" width="150">
</p>

# ZiAgent

**说出你的愿望，ZiAgent 动手把它做完。**

ZiAgent 是运行在你自己电脑上的 Rust Harness：你用一句话交代目标，它就在你划定的工作区里读文件、改代码、跑命令、开窗口把结果给你看；电脑跑长任务时，手机随时扫码接上看进度、续上话。它会自己总结经验：做错过、卡住过、被你纠正过的地方，会被提炼成可复用的技能，下次少走弯路。

> **状态：Beta（内测版，正在快速迭代中）**
> 这是早期版本，功能在持续打磨，使用中遇到问题很正常。欢迎提交 [Issue](https://github.com/maoleidiss/ziagent/issues)（请附版本号、系统和日志）或直接提 PR——维护者会认真看、尽量修复和回复。

简体中文 | [English](README.en.md)

## 快速开始

1. 从 [Release v0.44.7](https://github.com/maoleidiss/ziagent/releases/tag/v0.44.7) 下载 `ZiAgent-Setup-0.44.7-windows-x64.exe`，双击安装（默认装到 `%LOCALAPPDATA%\Programs\ZiAgent`，界面里可改目录）。也可以下载免安装的便携 ZIP `ZiAgent-0.44.7-windows-x64-portable.zip` 解压即用。
2. 打开 ZiAgent，在「设置 → 模型」保存供应商名称、API 地址和密钥。获取并添加一个模型（或填写模型 ID），选为默认模型，再回到对话选择工作目录。当前源码版首次空配置启动会直接显示这张表单；可跳过，之后从设置返回。不要把密钥发到聊天里。也可用 `ZIAGENT_API_KEY` 等环境变量，详见下方“从源码构建”。会话与配置保存在 `~/.ziagent`，和安装目录分开。
3. 手机端：安装 [Release 里的 arm64-v8a 版 APK](https://github.com/maoleidiss/ziagent/releases/download/v0.44.7/ZiAgent-Mobile-1.22.0-android-arm64-v8a.apk)（按手机架构选包：arm64-v8a 是主流，另有 armeabi-v7a 32 位版和 x86_64 模拟器版在同一个 Release 页），在电脑端打开“连接”扫码配对。

> Windows 安装包暂未做代码签名，首次运行可能出现 SmartScreen 提示，请先核对 Release 页上的 SHA256。

## 为什么值得试试

### 轻得起，后台几乎不占地方

ZiAgent 的后台守护进程是原生 Rust 程序，空闲时只有十几 MB（2026-12-19 用公开版便携包里的同一二进制隔离启动实测约 12.8 MB，测量脚本见 `scripts/memory_budget.py`，含预算门）；桌面端是 Flutter 写的，日常使用约 80 MB 左右。对比 Codex、Hermes 这类常驻约 1 GB 的方案，ZiAgent 的内存占用缩小了 10 倍以上——占用小，干活却不慢：大批量活儿用脚本一次跑完只带回结论，相同任务它通常更快交活。输入栏底部状态行随时能看到缓存命中、生成速率和运行耗时；不活跃的会话会自动休眠并回收内存。

### 会越用越顺手的 Harness RSI

别的工具每次都从零开始，ZiAgent 的 Harness 会“吃一堑长一智”：任务中遇到的摩擦和你的反馈会被记录成技能草案，先过离线评测，能稳定复用才晋升为正式技能；验证不好的会被淘汰，改坏了可以回滚。它不是背台词，是把你项目里真正管用的做法沉淀下来。

### 省 Token，而不是烧 Token

- 常驻工具前缀固定、缓存断点锁定，重复请求尽量命中服务商缓存。
- 大批量的活儿（全仓搜索、批量读档、汇总统计）用一段脚本一次跑完，只把结论带回来，不把几百个文件塞进上下文。
- 长对话自动压缩并保留最近上下文，任务跑到几百轮也不用从头再来。

### 一条时间线，把工作摊开看

聊天之外，ZiAgent 提供一种新的工作视图：**Timeline（时间线）**。你发的每句话都成为时间线上的一个节点，整段工作按发生顺序竖排下来——几点发的、当前是工作中、已失败、已停止还是已纠偏，一眼看清；点开节点，里面的步骤、工具调用和子代理的进展逐个展开，点任意一步就能定位到当时的输入和结果。任务跑长了、或者你中途插了一句纠正，顺着这条线往回捋，就能看清它在每个时刻基于什么做了什么。Timeline 和传统对话视图共用同一份数据，在界面侧栏一键切换，选择会被记住。

### 电脑干活，手机接力

长任务在电脑上跑，手机扫个码就能看进度、补一句要求、接着聊——手机端是我们自研的 App，不是套壳网页。不在电脑前也没关系：扫码绑定后，在 QQ、微信、Telegram 里直接发消息就能使唤它。连接全程加密，不经过任何第三方中继服务器。

### 蜂群模式和定时任务

一句话目标可以拆成多个子任务并行干（默认上限 16 个子代理），用共享任务板协调、根会话汇总验收；也可以把重复活儿挂成定时任务，到点自动开工。

## 手机连接说明（请先看这一条）

为了不让你的数据绕道别人服务器，ZiAgent **没有使用免费中继**，手机和电脑之间只走直连。请按你的网络三选一：

- **同一个局域网**（家里/办公室 Wi-Fi）：直接扫码连接，最稳。
- **两边网络都有独立公网 IPv6**：跨网直连。
- **可打洞或已做端口映射的网络**：优先尝试直连。

如果电脑和手机都只有普通公网 IPv4、又打不通直连，目前无法建立连接，请先切到同网或 IPv6 环境。

## 未来展望

- 团队会逐步适配原生 Linux 发行版（不止是 WSL 后端）。
- 之后适配并发布 macOS 电脑端和 iOS 手机端。

## 参与和联系

- 反馈问题或建议：请开 [Issue](https://github.com/maoleidiss/ziagent/issues)，附版本号、系统和相关日志（请先删掉其中的密钥和私人路径）。能直接修的欢迎提 PR，贡献方式见 [CONTRIBUTING](.github/CONTRIBUTING.md)。
- 安全问题请走 [SECURITY](.github/SECURITY.md) 私下报告，不要发公开 Issue。
- 联系邮箱：<nagi314872505@163.com>

## 从源码构建

环境要求：Rust `1.97.1`（见 `rust-toolchain.toml`）、Windows MSVC Build Tools（或 macOS Xcode）、Flutter SDK `3.x`、Python `3.11+`。

```powershell
# 一键编译并安装/热重启桌面端与守护进程（默认原子部署至 ~/.ziagent/desktop/current/）
powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch

# 构建图形安装器与便携 ZIP（产物在 artifacts/setup/）
powershell -NoProfile -File scripts/package-setup.ps1

# 离线诊断工作区与已有会话目录（不发起模型请求）
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- doctor
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- session .ziagent/sessions/local

# 分层测试与全仓治理审计
python -X utf8 scripts/maint-map.py test fast
python -X utf8 scripts/maint-map.py audit --strict
```

模型与运行配置默认保存在 `~/.ziagent/config.json`（参见根目录模板 [`config.example.json`](config.example.json) 与 [`.env.example`](.env.example)，均支持 `ZIAGENT_HOME` / `ZIAGENT_CONFIG` / `ZIAGENT_BASE_URL` / `ZIAGENT_MODEL` / `ZIAGENT_PROTOCOL` / `ZIAGENT_CONTEXT_WINDOW` / `ZIAGENT_API_KEY`），不纳入 Git 跟踪。完整运维脚本见[脚本说明](scripts/README.md)。

<details>
<summary>技术细节（架构速览）</summary>

- **纯异步 Rust 运行时与统一守护进程**（`crates/ziagent-*`）：`ziagent-core` 领域合同、`ziagent-memory` 无数据库 JSONL 会话日志与内容寻址产物、`ziagent-provider` 四协议模型适配与缓存断点、`ziagent-tools` 流式工具与子进程托管、`ziagent-runtime` 无锁因果 DAG 调度、`ziagent-harness` 分层工具/脚本编排/四层压缩/自进化、`ziagent-server` 统一守护进程。
- **原生双端**：桌面端 Flutter Desktop + Skia（`apps/desktop`，非 WebView、高分屏 PerMonitorV2）；移动端 Android（`apps/mobile`），单栈 iroh 1.6 E2EE QUIC。
- **共享包**：`packages/ziagent_protocol` 双端 DTO 与传输抽象；`packages/ziagent_ui_core` 双端共享 UI 组件。

模块索引见 [docs/modules/index.md](docs/modules/index.md)，机器生成的实时总览见 [REPO-ATLAS.md](docs/generated/REPO-ATLAS.md)。
</details>

## 许可证

代码以 [Sustainable Use License 1.0](LICENSE.md) 发布（版权人：maolei）：允许个人与非商业使用、允许修改，禁止未经许可把软件本身或修改版作为商业服务转售或托管；第三方组件沿用各自原始许可，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。订阅式或定制的商业开发请通过上方邮箱联系。
