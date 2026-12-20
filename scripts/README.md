# ZiAgent 工程与运维脚本说明

## 1. 低上下文导航、全栈契约与审计（`scripts/maint-map.py`）

纯开发辅助脚本，不计入 `scripts/source-budget.py` 生产源码预算（0 行开销），按源码指纹自动 `<1s` 增量刷新本地图谱，配合[低上下文精确维护指南](../docs/governance/maintenance-guide.md)使用：

```powershell
# 一键生成 ≤100 行任务胶囊（落点 + 多行符号精确行号 + 红线 + 最小验证）
python -X utf8 scripts/maint-map.py brief mobile "设置页"

# 双端中文界面文案/页面/控件精准反查（自动标注 packages/ziagent_ui_core 共享联动）
python -X utf8 scripts/maint-map.py ui "触感振动反馈"

# 仓库实时脉搏（分支/版本/脏文件分组/近期提交/6 链协议健康度）
python -X utf8 scripts/maint-map.py pulse

# 输出维护域切入点（feature / desktop / mobile / protocol / remote / tools / harness / runtime / provider / arch）
python -X utf8 scripts/maint-map.py scope mobile

# 提取 .rs / .dart / .kt / .frag（含多行签名）符号起止行号与按符号切片
python -X utf8 scripts/maint-map.py outline apps/mobile/lib/widgets/view_settings.dart
python -X utf8 scripts/maint-map.py slice apps/mobile/lib/widgets/view_home.dart resolveCompanionStatusLabel

# 全栈 6 链跨端协议表面快照与后端改动 → 端侧适配工单
python -X utf8 scripts/maint-map.py contract --sync
python -X utf8 scripts/maint-map.py contract-diff

# 跨全仓架构层追踪某个字段或符号的精确引用位置
python -X utf8 scripts/maint-map.py impact auto_compact

# 精简核心测试套件（core / rust / dart）
python -X utf8 scripts/maint-map.py test core

# 代理主动维护：同步图谱、模块索引和协议文档，再严格复核（不暂存）
python -X utf8 scripts/maint-map.py audit --sync

# 只读严格审计：DAG、6 链协议与快照、生成图谱漂移与维护文档链接
python -X utf8 scripts/maint-map.py audit --strict
```

> 可选 Hook：启用 `.githooks` 后，提交后只刷新被忽略的本地图谱缓存，不会暂存文件。代理在源码变更后运行 `python -X utf8 scripts/maint-map.py graph --format sync`，检查生成的 Markdown 差异；用 `audit --strict` 验证再提交。

### 公开源码快照

发布前运行 `python -X utf8 scripts/public_snapshot.py --export <新空目录名>`。只读 Git 暂存树，排除本地预览样例、拒绝运行态目录、密钥形态、设备标记、链接与非空默认配置；旧版会话回归夹具按对象 ID 固定。输出不含 Git 历史。禁止将开发仓库的提交链直接推至公开仓库。单独克隆公开主分支，核对上游基线、审查导出差异、仅暂存审核文件，在公开副本运行 `python -X utf8 scripts/public_snapshot.py --public` 与统一验证，最后只做快进推送。门禁不是任意敏感信息的证明，仍须人工判断新文件与二进制来源。

### 测试与新电脑验收

- 日常测试按风险分层，长期规则见 [测试标准](../docs/governance/testing-standard.md)；可用 `python -X utf8 scripts/maint-map.py test hygiene` 盘点测试体量和命名，不以数量代替有效性。
- 新电脑安装验证使用临时用户目录和独立安装目录，运行 `powershell -NoProfile -File scripts/setup/test-setup.ps1` 验证安装、升级、碰撞保护、清单校验、链接点防护与卸载保留用户文件。
- 发布包必须经过 `scripts/package-setup.ps1` 的白名单与个人路径扫描；配置、会话、日志和密钥不进入安装包。GPU/网页预览实机验证另行记录，不用编译成功冒充硬件稳定性。
- 双端使用仓库构建脚本，不直接发布裸 Flutter 构建。`flutter-release.ps1` 在正式编译期间为生成的插件注册表添加临时包地址，避免编译器写入绝对文件路径；构建完成或失败后恢复原包映射，不改签名后的二进制。同一端不要并发执行构建、测试或依赖刷新。进程被强杀或检测到外部更新时，确认无并行构建后在该端重新运行 `flutter pub get --offline`。安卓包逐项解压检查，桌面打包复查所有载荷。

## 2. 桌面端构建、隔离热跑与零中断部署

- **隔离热开发（`scripts/dev-ziagent.ps1`）**：
  ```powershell
  # 隔离启动 Flutter UI 热重载（r 热重载 / R 热重启，不碰宿主机 ~/.ziagent/desktop/current 与 ~/.ziagent/local）
  pwsh -NoProfile -File scripts/dev-ziagent.ps1 -Mode hot -Instance dev -Offline
  # 仅隔离运行 Rust daemon 或清理沙盒实例
  pwsh -NoProfile -File scripts/dev-ziagent.ps1 -Mode daemon -Instance dev -Offline
  pwsh -NoProfile -File scripts/dev-ziagent.ps1 -Mode stop -Instance dev
  ```
- **热更新 UI / 暂存后端待重启生效（`scripts/install-ziagent.ps1`）**：
  ```powershell
  # 仅热更新桌面 UI（不杀宿主机 ziagent-daemon）
  powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -DesktopOnly -Offline -Relaunch
  # Rust 后端修改：编译并暂存至 ~/.ziagent/desktop/pending/，不打断当前运行，下次重启自动生效最新版
  powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Stage
  ```
  支持 `-DesktopOnly`、`-Stage`（或宿主目录被占锁且未传 `-Relaunch` 时自动暂存至 `pending/`）、`-Instance <name>`、`-SkipDesktopBuild`、`-DesktopWorkspace <path>`、`-NoDesktopShortcut`；全量强制更新时加 `-Relaunch`（自举场景通过脱离 `ProcessJob` 的 `self-update.ps1` 完成替换重启）。

## 3. 移动端构建与设计同步

- **Android 正式构建（`scripts/build_mobile_android.ps1`）**：校验移动端设计令牌，调用 `cargo-ndk` 编译 `libziagent_net.so`（默认 `arm64-v8a`），再构建 Flutter APK。
- **设计令牌同步（`sync_open_design.py` / `sync_mobile_design.py` / `sync_app_icons.py`）**：
  - `python -X utf8 scripts/sync_open_design.py [--check]`：同步桌面端三套主题令牌、69 枚 SVG 图标路径与双语文案至 `apps/desktop/lib/{theme,l10n}/*.g.dart`。
  - `python -X utf8 scripts/sync_mobile_design.py [--check]`：同步移动端主题令牌、54 枚 SVG 图标路径与 `shaders/zi_portrait.frag`。

## 4. 按需本地 Python 能力安装器（`scripts/install-capabilities.py`）

```powershell
python -X utf8 scripts/install-capabilities.py office media
```

需要本机已安装 Python 3.11+ 与 `uv`，在 `~/.ziagent/capabilities`（或 `--home` / `ZIAGENT_CAPABILITIES_HOME`）下创建独立虚拟环境并校验 `capabilities.json` 清单，原子更新 `active.json`（保留 `previous.json` 可回退），同时扫描本机 `git`/`rg`/`ffmpeg`/`soffice`/`pwsh` 等组件而不修改全局 Python 环境。

## 5. 模型与守护进程配置说明

默认配置位于 `~/.ziagent/config.json`（可参考仓库根目录 `config.example.json` 与 `.env.example`），支持多供应商、多模型与独立单价元数据；亦可通过 `.env` 或进程环境变量配置 `ZIAGENT_HOME`、`ZIAGENT_LOCAL_DIR`、`ZIAGENT_LOGS_DIR`、`ZIAGENT_CONFIG`、`ZIAGENT_BASE_URL`、`ZIAGENT_MODEL`、`ZIAGENT_PROTOCOL`（`openai_chat` / `openai_responses` / `anthropic` / `gemini`）、`ZIAGENT_CONTEXT_WINDOW`（默认 `700_000`）与 `ZIAGENT_API_KEY`。配置与会话数据均不入 Git。

## 6. Linux 守护进程基线构建与安装（`scripts/install-linux-daemon.sh`）

同一二进制覆盖 Ubuntu 22.04（glibc 2.35）起的全部主流系统（24.04 / 26.04、Debian 12+、Fedora 39+），不逐版本构建：按最老基线链接并用门禁断言符号上限，详见[Linux 兼容与桌面移植规划](../docs/design/ZIAGENT-LINUX-COMPAT-AND-DESKTOP-PORT-PLAN-2026.md)。

```bash
# 按 glibc 2.35 基线交叉构建（zigbuild，工具一次性缓存）+ 门禁校验（不安装）
scripts/install-linux-daemon.sh
# 构建并安装到 ~/.ziagent/bin（自动备份旧二进制），可选 systemd 用户服务
scripts/install-linux-daemon.sh --install --with-systemd
# WSL 内首次部署：缺配置时从 Windows 侧拷入一模一样的 config 与供应商密钥（不覆盖已有）
scripts/install-linux-daemon.sh --install --copy-windows-config
# 仅校验已有二进制的 glibc 基线（默认上限 2.35）
scripts/linux/check-glibc-baseline.sh <path-to-ziagent-daemon> 2.35
```

`--mode docker` 走 `scripts/linux/Dockerfile.ubuntu22-build` 的 Ubuntu 22.04 容器参考路线（适合 CI）；`--mode native` 用宿主工具链直构并过同一门禁，宿主高于基线时门禁会拒绝安装。

### 6.1 WSL 一键部署发行包（按需下达，不内置安装包）

Windows 桌面端「设置 → 运行后端」可把 Linux 守护进程一键部署进选定的 WSL 发行版（仅部署匹配架构的守护进程，不复制本机配置或密钥）。发行包不打进 Windows 安装包，由维护者构建后发布到对应版本的 GitHub Release，桌面端首次需要时按索引下载并校验 sha256，之后走本地缓存：

```powershell
# 借道默认 WSL 发行版交叉构建 x86_64 + aarch64（glibc 2.35 基线、双产物过门禁）并打包
scripts/build-wsl-backend.ps1             # 产物：dist\wsl-backend\{index.json, ziagent-wsl-backend-<版本>-<架构>.zip}
scripts/build-wsl-backend.ps1 -SkipBuild  # 只打包 dist\wsl-backend\<arch>\ziagent-daemon 现成产物
```

默认从 `https://github.com/maoleidiss/ziagent/releases/download/v<桌面版本>/index.json` 获取同版索引。发布时上传索引及两个架构的 ZIP，不要上传本机构建目录。可用 `ZIAGENT_WSL_BACKEND_DIR` 手动指定本地目录，或用 `ZIAGENT_WSL_BACKEND_URL` 指定 HTTPS 镜像。

## 7. 内部模块与门禁脚本（非独立入口）

以下文件无独立命令行入口，由 `maint-map.py` 或其他脚本导入/分发，属在用部件勿删：

- **`memory_ledger.py`**：被 `maint-map.py` import 并调用（审计子命令）；当前实现已退化为校验桩，名实不符但入口不可删。
- **`protocol_contract.py`**：被 `maint-map.py` import，生成并审计 `docs/generated/PROTOCOL-*` 合同快照。
- **`repo_atlas.py`**：图谱生成真源，被 `maint-map.py graph --format sync` 调用，同时供 `.githooks/post-commit` 的 `ensure_fresh_atlas` 使用；同步目标含 `docs/generated/*` 与 `docs/modules/index.md`。
- **`memory_budget.py`**：经 `maint-map.py` 的 `memory-budget` 子命令分发。
- **`check-prefix-contract.ps1`**：提示词前缀硬门禁（`agent_contract` 导出 + `prefix_contract_tests`），改 `prompts.rs` 或常驻工具定义后必跑。
- **`linux/ziagent-daemon.service`**：systemd 用户单元模板，由 `install-linux-daemon.sh --with-systemd` 安装引用。
- **`sync_models_dev.py`**：模型目录离线同步脚本，与服务端 `POST /v1/models-dev/sync` 功能重复且优先级已漂移；在确认离线再生路径前保留，日常同步优先走服务端路由。
