# ZiAgent 项目 Git 工作流

Git 管理 ZiAgent 自身。根目录是包含 [AGENTS.md](../../AGENTS.md) 的唯一产品 Git 根目录；正式模块共用仓库，不另建 `.git`。本规范不要求恢复参考项目历史或维护上游同步。

## 初始治理基线

首次在根目录执行 `git init -b main`，精确加入本批新建治理文件，经差异检查后提交 `docs(governance): establish ZiAgent governance and memory baseline`。初始提交之后创建并切换到 `dev/bootstrap-governance`，作为下一次治理迭代的工作分支。

用户提供的参考资料目录、构建与依赖缓存、密钥、运行数据和临时日志由根 `.gitignore` 排除。原始资料保持原样；初始提交不纳入参考源码。后续采用的代码放入实际产品目录，与有效测试和规范一起提交；许可与版权声明由用户另行负责，不作为 AI 提取切片的提交门槛。

## 分支与提交

| 分支 | 用途 |
|---|---|
| `main` | 已集成的稳定源码基线；正式产品发布前不宣称已有 Stable 程序 |
| `dev/<topic>` | 功能/治理开发 |
| `fix/<topic>` | 缺陷修复 |
| `exp/<topic>` | 明确假设和预算的实验 |
| `release/<version>`、`hotfix/<version>` | 进入相应发布阶段后使用 |

一般任务先检查当前分支与用户改动，再选择对应任务分支。若当前已有未提交工作，先识别归属，不能为了换分支自动丢弃或搬移用户修改。大型项目默认共享一份工作区，不按代理创建 Worktree。

每个独立且完成必要验证的切片**全部自动生成 Git 提交并在已配置远端时自动推送（用户已永久授权全自动提交与推送，不需要人工手动操作，保持工作区干净无污染）**。Conventional Commits 使用 `feat(runtime): ...`、`fix(model): ...`、`docs(memory): ...` 等格式；正文可用中文说明目标、关联需求/任务、验证和必要风险。每次代码提交完成后，紧接着按 [版本号规范](versioning.md) 递增版本号并在 `CHANGELOG.md` 记录**对应 Git 短哈希、具体更新内容与修复的问题**后自动提交 `chore(release): ...`，并自动 `git push`（若仓库已绑定远端）。

## 提交前清单

1. 确认本次修改范围、已有用户改动和最新验证对应的文件状态；若存在已定稿的设计资产/报告等有效未跟踪文件，一并查明并规范纳管提交，保持工作区干净不留大量脏文件。
2. 精确暂存并自动提交本次代码改动（`git add -- <files>` + `git commit`），记录真实短哈希 `<sha>`。
3. 紧接着按 [版本号规范](versioning.md) 更新桌面端（`A.BC.D+build`）与/或手机端（`X.Y.Z+build`）版本号，在 `CHANGELOG.md` 与桌面更新说明中写清**更新内容、对应 Git 短哈希 `<sha>`、修改的问题**，然后自动提交 `chore(release): ...`。
4. 检查 `git diff --cached --stat` 与 `git status --short`，确认无密钥、运行数据、无关临时文件，确保提交完成后工作区干净。
5. 提交完成后一律自动执行 `git push` 推送对应分支：已配置网络远端时推远端，尚未绑定网络远端时推本地裸仓 remote `local`（`Z:\ziagent-local-remote.git`）做本地自动推送；绝不自动强推（`--force`）或破坏性清理；若确有未完成的其他任务文件，明确说明归属。
6. 升版后构建并直接替换重启验证（用户更新闭环）：运行 `scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch` 构建最新版，构建完成后直接替换 `current` 并重启到最新版；核验 `current` 中 `ziagent_desktop.exe` 的 FileVersion 与 `pubspec.yaml` 一致、快捷方式指向 `current`，且重启后进程确为新版。不得只暂存 pending 不替换重启；未替换重启到新版不算更新完成。

提交由主代理/集成负责人统一操作，子代理默认只交付 patch 或文件范围内改动。代码提交与版本/更新日志提交采用两步式提交（代码提交 `<sha>` → 版本与 CHANGELOG 引用 `<sha>`），确保每个版本的 Git 号 100% 真实可追溯且不产生哈希自引用死循环。

## 本地、远端与运行版本

- 默认本地自动推送：尚未绑定网络远端时以本地裸仓 remote `local`（`Z:\ziagent-local-remote.git`）承载自动推送，提交仅存于本地分支的时代结束；绑定网络远端后每次提交自动 `git push` 同步远端（不做自动合并、PR 或强推）。
- 开源后通过 PR 和必要 CI 集成；GitHub 分支保护/Rulesets 在远端建立时配置，不能声称本地分支已经拥有服务器保护。
- 禁止擅自 force push、覆盖用户工作、`reset --hard`、`clean -fdx` 或绕过检查。回退已提交任务优先生成可审阅的 revert，不删除历史或自动撤销用户文件副作用。
- 后续产品版本区分源码 commit、构建产物和 Running Instance。源码提交不会自动替换 Stable。
- 采用参考代码后由 ZiAgent 自行维护；无需把原始项目完整搬入仓库或保留其 Git 历史。采用代码的标记清理按命名规范执行，声明材料由用户另行处理。

## 检查忽略规则

初始验收使用 `git check-ignore` 验证原始资料、密钥、运行数据和构建目录确实被排除，同时确认 `AGENTS.md`、规范和示例配置没有被误排除。
