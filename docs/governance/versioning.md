# ZiAgent 项目版本号规范与发布递增规则

本规范定义 ZiAgent **桌面端** 与 **手机端** 的唯一版本号约定及 Git 提交联动铁律。自基线初始化起，所有后续功能迭代、体验优化、Bug 修复与发布均须同步递增对应端版本号并规范提交 Git。

## 1. 桌面端版本号规则（`apps/desktop` · `ZiAgent Desktop`）

- **初始版本号**：**`0.10.0`**
- **结构形式**：**两个小数点、共四位数字**（格式记为 `A.BC.D`）：

| 位序 | 对应数字（以 `0.10.0` 为例） | 触发变动条件 | 递增示例 |
|---|---|---|---|
| **第 1 位**（第一个 `.` 前） | `0` | **超级大版本更新**（产品代际跨越、核心架构或交互范式重构） | `0.10.0` → `1.00.0` |
| **第 2 位**（第一个 `.` 后十位） | `1` | **常规大更新**（成体系的重大功能模块上线） | `0.10.0` → `0.20.0` |
| **第 3 位**（第一个 `.` 后个位，`0–9`） | `0` | **小更新、新增功能、体验优化** | `0.10.0` → `0.11.0` |
| **第 4 位**（第二个 `.` 后） | `0` | **修复 Bug、打补丁** | `0.10.0` → `0.10.1` |

- **同步位置**：
  1. `apps/desktop/pubspec.yaml`：`version: <A>.<BC>.<D>+<build>`（如初始 `0.10.0+1`，随发布递增 `+build`）。
  2. `apps/desktop/windows/runner/Runner.rc`：兜底 `VERSION_AS_NUMBER` 与 `VERSION_AS_STRING` 与当前版本保持一致（构建时由 Flutter `FLUTTER_VERSION` 宏自动注入）。
  3. `scripts/sync_open_design.py`（`OVERRIDE_I18N` / `EXTRA_I18N` 中的 `updates.buildWin` / `updates.buildMac` / `updates.note.*`）并运行 `python -X utf8 scripts/sync_open_design.py` 同步生成 `apps/desktop/lib/l10n/strings.g.dart`。

## 2. 手机端版本号规则（`apps/mobile` · `ZiAgent Mobile`）

- **初始版本号**：**`1.0.0`**
- **结构形式**：**三段式 `X.Y.Z`**（两个小数点、三组数字）：

| 位序 | 对应数字（以 `1.0.0` 为例） | 触发变动条件 | 递增示例 |
|---|---|---|---|
| **第 1 位**（`X`） | `1` | **手机端体验的超级大更新**（整体交互形态或核心体验跨代升级） | `1.0.0` → `2.0.0` |
| **第 2 位**（`Y`） | `0` | **功能添加、体验优化等** | `1.0.0` → `1.1.0` |
| **第 3 位**（`Z`） | `0` | **修复 Bug、打补丁等** | `1.0.0` → `1.0.1` |

- **同步位置**：
  1. `apps/mobile/pubspec.yaml`：`version: <X>.<Y>.<Z>+<build>`（如初始 `1.0.0+1`，同步驱动 `apps/mobile/android/app/build.gradle.kts` 的 `flutter.versionName` 与递增 `flutter.versionCode`）。
  2. `apps/mobile/lib/widgets/view_settings.dart`：设置页「保活与关于」内展示的当前版本标签。

## 3. 每次改动与 Git 提交推送铁律（全自动两步闭环 · 带真实 Git 号更新日志）

1. **先判级再改版本号**：若改动仅影响桌面端（含桌面专属 Rust 后端变更），按四位数规则递增桌面端版本号；若改动影响手机端（含 `ziagent-mobile-net` 或共用协议/服务端移动端接口），同步递增手机端版本号；纯内部文档/维护脚本改动可不强行升版（或归入当次综合版本）。
2. **禁止跳过与手动降级**：严禁在已发布版本上回退版本号；大一位更新时，其右侧低位原则上归零。
3. **自动提交 + 升版 + 自动推送（两步法）**：
   - **步骤 A（代码自动提交）**：验证通过后直接自动提交功能/修复改动（无需等待人工手动提交，避免污染工作区），获取真实提交短哈希 `<sha>`。
   - **步骤 B（升版 + 带 Git 号更新日志自动提交并自动推送）**：紧接着递增对应端版本号（`apps/desktop/pubspec.yaml`、`Runner.rc`、`scripts/sync_open_design.py` + `--strings-only`、`settings_overlay.dart`；涉及移动端同步更新 `apps/mobile/pubspec.yaml` 与 `view_settings.dart`），在 `CHANGELOG.md` 顶部追加结构化版本日志——**必须包含：版本号、日期、对应 Git 短哈希 `<sha>`、具体更新内容、修改的问题清单**——随后自动生成提交 `chore(release): Desktop vX.XX.X (+Mobile vX.Y.Z) [<sha>]`。
   - **步骤 C（自动本地推送）**：提交后一律自动执行 `git push` 推送当前分支——已配置网络远端时推远端；尚未绑定网络远端时推本地裸仓 remote `local`（`Z:\ziagent-local-remote.git`，仓库根同盘同级目录），实现本地自动推送闭环；**绝不自动强推（`--force`）、擅自合并或破坏性清理**。
   - **步骤 D（构建、直接替换重启验证，用户更新闭环）**：升版提交后必须真正构建并**直接替换重启到最新版**：运行 `scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch`（纯 UI 改动可用 `-DesktopOnly`；脚本自更新脱离分支会停止占用中的旧进程、替换 `current` 并自动重启到新版）。核验 `~/.ziagent/desktop/current/` 中 `ziagent_desktop.exe` 的 FileVersion 与 `pubspec.yaml` 版本完全一致、桌面与开始菜单快捷方式均指向 `current`，并确认重启后的进程确为新版。**不得只用 `-Stage` 暂存 pending 就宣告完成；确需先暂存时，构建完成后必须立即执行 pending 的替换重启（或重跑 `-Relaunch`），不得留给用户手动退出**（历史教训：多次只提交不构建、或只暂存不替换，导致用户端仍是旧版并复现已修问题）。**只改源码与版本号、未替换重启到新版，不算完成更新。**
