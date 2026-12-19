# ZiAgent

**ZiAgent** 是一个本地优先、跨端协同的纯异步 AI Agent 与个人智能工作台：后端由纯异步 Rust 运行时与统一守护进程驱动（`crates/ziagent-*`），桌面端为基于 Flutter Desktop + Skia 的非 WebView 原生工作台（`apps/desktop`），移动端提供基于单栈 `iroh 1.6` E2EE QUIC 的 Android 伴生端（`apps/mobile`）。

## 核心架构

- **纯异步 Rust 引擎与统一守护进程**：
  - `ziagent-core`：消息/历史、工具 Schema、错误重试分类与流式事件领域合同
  - `ziagent-memory`：无数据库 JSONL 会话日志、增量 `EventIndex`、内容寻址 `blobs/<sha256>` 产物与压缩基础
  - `ziagent-provider`：OpenAI Chat / OpenAI Responses / Anthropic / Gemini 四协议请求装配、SSE 流、KV Cache 断点与四层用户配置 `effort` 解析
  - `ziagent-tools`：流式 `read`（含 PDF/Office 解析）、并行 `search`、`write`、`edit`（精确替换 / V4A 补丁）与 `bash`（跨平台 Shell 探测、`WarmShell` 池、ConPTY 与 `ProcessJob`）
  - `ziagent-runtime`：单共享 Tokio 纯异步双循环内核、无锁因果 DAG 工具并发调度、`Steer` 无损软收口与大产物溢写
  - `ziagent-harness`：分层工具体系（Tier-0 常驻正交工具经 `CachePoint::ToolsThrough` 锁定前缀，扩展能力按需经 `tool_search` 加载）、嵌入式 `rquickjs` `ptc` 编排、四层压缩、Bot 自进化、个人智能伴侣与群聊协作
  - `ziagent-server`：统一 `ziagent-daemon` 守护进程，面向本地桌面提供纯 `AF_UNIX` + `8B ZIMP + MessagePack`，面向移动端与跨机 Mesh 提供单栈 `iroh 1.6` E2EE QUIC、配对票据、定时任务与 IM 网关
  - `ziagent-mobile-net`：移动端单栈 `iroh 1.6` C-ABI / JNI 客户端内核
- **原生双端与共享包**：
  - `packages/ziagent_protocol`：双端共享状态 DTO 与传输抽象
  - `packages/ziagent_ui_core`：双端共享原生 UI 组件核（思维链、Markdown、Bot 头像、二维码、思考滑块）
  - `apps/desktop`：Windows / macOS 原生桌面工作台（默认 `cpu_low_mem` Skia SwiftShader，零 WebView）
  - `apps/mobile`：Android 17+ 首发原生客户端（5 页舞台、3D 肖像、双端动态与笔记增量同步、Kotlin 轻量后台保活）

## 本地构建、安装与验证

环境要求：Rust `1.97.1`（见 `rust-toolchain.toml`）、Windows MSVC Build Tools（或 macOS Xcode）、Flutter SDK `3.x` 与 Python `3.11+`。

```powershell
# 一键编译并安装/热重启桌面端与守护进程（默认原子部署至 ~/.ziagent/desktop/current/）
powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch

# 离线诊断工作区与已有会话目录（不发起模型请求）
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- doctor
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- session .ziagent/sessions/local

# 分层测试与全仓治理审计
python -X utf8 scripts/maint-map.py test fast
python -X utf8 scripts/maint-map.py audit --strict
```

模型与运行配置默认保存在 `~/.ziagent/config.json`（参见根目录模板 [`config.example.json`](config.example.json) 与 [`.env.example`](.env.example)，均支持 `ZIAGENT_HOME` / `ZIAGENT_CONFIG` / `ZIAGENT_BASE_URL` / `ZIAGENT_MODEL` / `ZIAGENT_PROTOCOL` / `ZIAGENT_CONTEXT_WINDOW` / `ZIAGENT_API_KEY`），不纳入 Git 跟踪。完整运维脚本见[脚本说明](scripts/README.md)。

## 工程文档与治理入口

- **开发与维护总控**：[AGENTS.md](AGENTS.md) · [低上下文精确维护指南](docs/governance/maintenance-guide.md)
- **架构与协议真源**：[模块与子项目索引](docs/modules/index.md) · [REPO-ATLAS.md](docs/generated/REPO-ATLAS.md) · [ARCHITECTURE-MAP.md](docs/generated/ARCHITECTURE-MAP.md) · [PROTOCOL-SURFACE.md](docs/generated/PROTOCOL-SURFACE.md)
- **核心规范合同**：[工具合同](docs/governance/tools.md) · [提示词合同](docs/governance/prompts.md) · [模型参数合同](docs/governance/model-parameters.md) · [版本号规范](docs/governance/versioning.md) · [Git 规范](docs/governance/git-workflow.md)
- **开源许可与第三方致谢**：[LICENSE.md](LICENSE.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
