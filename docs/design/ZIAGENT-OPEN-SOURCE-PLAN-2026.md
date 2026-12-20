# ZiAgent 开源计划（2026）

> 状态：首版计划，随发布流程执行并回填。本文件是开源工作的唯一入口，具体执行脚本与清单链接到对应文件。

## 1. 目标与边界

- **目标**：以可持续的方式公开 ZiAgent 源码与安装包，接受外部贡献，同时保留团队对项目的商业定制开发能力。
- **边界**：开源不等于放弃商业权利。代码以「可持续使用许可」发布（允许个人与非商业使用、允许修改，禁止未经许可的商业转售或托管服务）；团队保留以商业许可方式提供定制开发、企业支持与二次授权的权利。

## 2. 许可选型

| 方案 | 说明 | 是否采用 |
|---|---|---|
| Sustainable Use License 1.0（n8n 同款） | 非商业/内部业务可用，可修改，禁止把软件本身或修改版作为商业服务对外提供；保留版权声明；贡献者授权可再许可 | **采用** |
| GPL-3.0（winc 同款） | 强 copyleft，衍生作品必须同样开源，包含 SaaS 场景外的分发要求；不适合保留商业定制独占 | 不采用 |
| Apache-2.0 / MIT | 宽松许可，任何人可闭源商用，无法保护商业定制 | 不采用 |

- 根目录 `LICENSE.md` 为 Sustainable Use License 1.0 全文（非 main 分支内容不授权；第三方组件沿用各自原始许可）。
- 旧 `LICENSE`（MIT）在开源前清理，避免双许可并存造成歧义；保留期间的历史版本按当时声明执行。
- 第三方致谢保留在 `THIRD_PARTY_NOTICES.md`。

## 3. 贡献者授权与治理（参考 winc 的做法）

| 措施 | winc 的做法 | ZiAgent 采用 |
|---|---|---|
| 贡献者许可协议 | `.github/CLA.md`，首次 PR 由机器人提示签署，贡献者保留版权，维护者可再许可 | 采用，见 `.github/CLA.md`（含专利授权、再许可与商业许可条款） |
| 签署方式 | CLA Assistant 机器人评论签署，记录 GitHub 账号与日期 | 采用 CLA Assistant（GitHub 插件），未接入前由维护者在首次 PR 回复签署指引 |
| 贡献指南 | `.github/CONTRIBUTING.md`：先开 issue、分支模型、本地检查、提交信息格式 | 采用，见 `.github/CONTRIBUTING.md` |
| 行为准则 | `.github/CODE_OF_CONDUCT.md` | 简版条款并入 CONTRIBUTING；单独文件在公开仓库时补充 |
| 安全问题 | `.github/SECURITY.md`：私下报告，不走公开 issue | 采用，见 `.github/SECURITY.md` |
| 分支模型 | `dev` 开发、`main` 发版；只有维护者合并到 `main` | ZiAgent 用 `main` 为默认分支与发版分支，特性分支自 `main` 切出；合并与打标由维护者执行 |
| 提交规范 | `type: subject`，如 `fix:`、`feat:`、`docs:` | 沿用 ZiAgent 既有提交规范（与 winc 同型的 `type:` 前缀） |
| 版本与发布 | 版本变更合并进 `main` 触发发布，带 Release notes | 沿用 `docs/governance/versioning.md`：升版 + CHANGELOG + 构建 + 安装包 + 标签发布 |
| 安装包渠道 | Windows NSIS/MSI/ZIP/winget/Scoop，macOS 磁盘映像/Homebrew，Linux AppImage/deb/rpm | 先出 Windows 自助安装程序（`Setup.exe`）与便携 ZIP；渠道分发（winget 等）在首个公开版本后评估 |
| 签名 | SignPath 提供 Windows 代码签名 | 待接入代码签名证书后启用；未签名版本在发布说明中明确提示 |

## 4. 仓库开源前检查清单

| 项目 | 说明 | 状态 |
|---|---|---|
| 许可文件 | `LICENSE.md` 就位并替换旧 `LICENSE`；README 许可徽标与链接指向它 | 本版完成 |
| 贡献材料 | `.github/CLA.md`、`.github/CONTRIBUTING.md`、`.github/SECURITY.md` | 本版完成 |
| 仓库忽略规则 | `.gitignore` 排除 `.env`/密钥/本地会话目录/构建产物；`config.example.json`、`.env.example` 只留占位符 | 已具备，发布前复核 |
| 敏感信息扫描 | 发布前对源码与安装包做扫描：个人用户名/路径、API 密钥、内部地址、私钥文件 | 打包脚本内置校验 |
| 个人参考目录 | `.workbuddy-ai/`、`.zcode/`、`优质harness参考/` 等本地资料不进入公开仓库 | 发布前由维护者决定保留或移出跟踪 |
| 内部文档 | 维护脚本与治理文档可公开；含个人路径的本地快照不提交 | 发布前复核 |
| 历史提交 | 若历史中包含密钥或个人路径，采用新仓库首次提交或清理历史的方式发布 | 发布前由维护者决定 |
| 安装包洁净 | Setup 只打包白名单构建产物，剔除旧版备份、个人配置、模型配置、请求数据、历史会话，并在构建时校验 | 本版完成，见下 |

## 5. 安装与发布流程（Setup point-to-one）

- **一键安装**：`scripts/package-setup.ps1` 调用 `scripts/install-ziagent.ps1` 完成桌面端与守护进程构建，再生成带图形界面的 `ZiAgent-Setup-<version>.exe`。用户双击后选安装目录、确认后自动复制文件并创建桌面与开始菜单快捷方式，结束时可直接启动。
- **默认安装路径**：默认 `%LOCALAPPDATA%\Programs\ZiAgent`，也可在界面中改为任意目录（支持静默参数指定）。程序运行数据仍放在 `%USERPROFILE%\.ziagent`，与安装目录分开，升级或卸载不会带走用户会话与配置。
- **安装包洁净**：打包脚本只收录白名单内的发布产物（桌面可执行文件、守护进程、运行库、资源与许可文件），并按黑名单规则校验压缩包，出现以下任一项即失败：
  1. 个人路径、用户名或本机目录痕迹；
  2. 模型配置、密钥或环境变量文件（`config.json`、`.env`、`provider_secrets.json` 等）；
  3. 会话与请求数据（`sessions/`、`logs/`、`*.jsonl`、`blobs/` 等）；
  4. 历史记录与旧版备份（`.prev.exe`、`.bak`、`.old` 等）。
- **发布步骤**：升版并写 CHANGELOG → `package-setup.ps1` 生成安装包并过洁净校验 → 在干净机器或临时目录双击安装验证 → 附校验值上传 Release → GitHub Release 写更新说明。
- **仓库内维护脚本**：开发者的日常安装仍走 `scripts/install-ziagent.ps1`（更新开发机 `current/` 并热重启）；面向外部用户的安装包统一由 `package-setup.ps1` 产出，两者共用同一套构建产物。

## 6. 落地顺序

1. 本版：许可、贡献材料、安装包脚本与一键 Setup（Windows）。
2. 首个公开版本前：敏感信息扫描复核、决定历史提交发布方式、创建公开仓库并配置分支保护与 CLA 机器人、打首个标签发布安装包与校验值。
3. 首个公开版本后：接入代码签名、补充 winget 等渠道、评估 macOS/Linux 安装包格式。

## 7. 本机审计实测（2026-12-19）与公开导出流程

对当前仓库（813 个已跟踪文件）与本机数据做了实测扫描，结论如下：

| 检查面 | 实测结果 | 处置 |
|---|---|---|
| 高风险密钥形态（GitHub 令牌、OpenAI/Anthropic 密钥、私钥头、AWS 键） | 仅命中 `crates/ziagent-harness/src/user_hooks/redact.rs:40,45,65` 的检测正则自身，均为模式文本而非真实凭据 | 无需处理；导出树复扫同一口径 |
| 历史文件名 | 全部历史提交中无 `.env`、`config.json`、私钥、keystore 文件名 | 历史本身无密钥文件，但仍不推历史（见下） |
| 邮箱/手机号形态 | 已跟踪文件 0 命中 | 无需处理 |
| 个人用户名 | 仅测试夹具 12 处（`apps/desktop/test/desktop_core_test.dart:259-321`），已替换为通用占位 `devuser`；但历史 18 个提交仍含原用户名 | 公开方式定为新仓首次提交，不推现有历史 |
| 本机绝对路径 | 仅测试夹具中的通用工作区路径；无用户名路径残留 | 导出前再扫一遍 |
| 本地运行数据 | `~/.ziagent/config.json`、`.env` 存在于仓库外目录，`.gitignore` 已覆盖 `.env*`、`*.key/*.pfx/*.p12`、`/.ziagent/`；工作区未跟踪杂物（输出目录、临时补丁）不进导出 | 导出只用 `git archive HEAD`，禁止整目录打包 |
| 安卓签名材料 | `key.properties`、`*.jks`、`*.keystore` 已补入 `.gitignore`；发布证书生成在仓库外 `~/.ziagent/android-signing/` | 证书与口令文件绝不入库；丢失证书将无法覆盖升级已安装用户，须备份到密码管理器 |

安装包洁净门禁实测拦截过一次真实泄漏：第三方 Rust 插件 DLL 内嵌了构建机用户名路径。修复方式是构建桌面端时带 `RUSTFLAGS=--remap-path-prefix=<用户目录>=<home> --remap-path-prefix=<仓库目录>=<workspace>` 重编（守卫进程已有同样做法，见 `scripts/install-ziagent.ps1:82-95`），复扫通过后打包。后续每次打包前必须先带该重映射重编，禁止直接用历史构建目录跳过构建发布。

**公开导出流程（首个公开版本）**：

1. 撤销任何已在聊天、截图或日志中出现过的令牌，重新签发仅限目标仓库的细粒度令牌并设过期时间；令牌只经环境变量或系统凭据管理器使用，绝不写入 remote URL、脚本或仓库文件。
2. `git archive HEAD` 导出到空目录，仅导出已提交文件树；在导出目录新建独立仓库，以该树为首次提交（`v0.44.7`），不带现有开发历史。
3. 在导出树里复扫：密钥形态、用户名、绝对路径、被忽略文件是否误入；全绿后再创建公开仓库并推送首次提交与标签。
4. Release 附件：`ZiAgent-Setup-<version>.exe`（约 32 MB）、便携 ZIP、`payload-manifest.json` 与 SHA256；安卓同时附正式包 APK（发布证书签名）及 `scripts/build_mobile_android.ps1` 构建说明（原生 `.so` 不入库，克隆后由该脚本生成）。
5. Windows 安装包当前未做代码签名，发布说明须提示 SmartScreen 未知发布者提示；接入签名证书后再启用。

**实测产物（本机）**：Windows Setup 0.44.7 洁净门禁 26 个文件全绿，隔离静默安装/卸载验证通过（安装目录不含任何配置/会话文件，用户数据目录未被触碰）；安卓正式 APK（1.22.0）构建通过、验签指纹与仓库外发布证书一致。

**首次公开已落地（2026-12-19）**：公开仓库 `maoleidiss/ziagent` 已按上流程创建（导出树 813 文件复扫：禁用文件名 0、用户名/主机名命中 0、密钥形态仅脱敏检测器正则本身），并推送 `main` 与标签 `v0.44.7`；Release `v0.44.7` 附 Setup、便携 ZIP、清单与安卓 APK 四个附件，状态均为已上传。`LICENSE.md` 已写明 Licensor（maolei）；贡献授权声明已在 `.github/CONTRIBUTING.md` 与 `.github/CLA.md` 中生效，CLA Assistant 机器人待仓库所有者在浏览器里一次性授权安装后启用。
