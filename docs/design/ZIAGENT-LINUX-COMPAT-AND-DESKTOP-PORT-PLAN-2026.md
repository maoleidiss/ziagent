# ZiAgent Linux 兼容策略与桌面端移植规划（2026-12-11）

> 结论先行：**Linux 守护进程只按最老基线构建一次**（glibc 2.35 = Ubuntu 22.04），同一二进制覆盖 Ubuntu 22.04 / 24.04 / 26.04 与 Debian 12+ 等全部较新系统，不逐版本下载、不逐版本构建。桌面端移植 Linux 走 Flutter 官方 Linux 平台路线，分四阶段，先在 WSL 无头环境（Xvfb 虚拟屏）验证，不接管用户桌面。

## 一、为什么“一次基线、处处运行”成立

- glibc 用符号版本化保证向后兼容：基于 glibc 2.35 头文件/存根链接的二进制，只要求系统提供 ≤2.35 的符号；2.36 / 2.39 / 2.4x 的新系统全部满足，加载器正常绑定。
- 反之，在 Ubuntu 24.04（glibc 2.39）上直接编译的二进制会带上 GLIBC_2.39 引用，拿到 22.04 上启动即失败。已实测：现有 24.04 构建在 Ubuntu 22.04 容器里报错 `version 'GLIBC_2.39' not found` 无法启动；其唯一超基线引用是 Rust 标准库发行的 `pidfd_spawnp` / `pidfd_getpid` 两个弱引用——弱引用也救不了，版本需求本身在加载期就是硬失败。
- 因此兼容策略不是“每版系统各构建一份”，而是**把链接基线钉在最低目标版本（2.35）+ 加载前用门禁脚本断言 max(GLIBC) ≤ 基线**。新系统（24/26）不需要再下载、再构建、再测试镜像。

## 二、支持矩阵（守护进程）

| 系统 | glibc | 本二进制（2.35 基线） | 说明 |
|---|---|---|---|
| Ubuntu 22.04 LTS | 2.35 | ✅ 基线目标 | 构建基线本身 |
| Ubuntu 24.04 LTS | 2.39 | ✅ | 向后兼容直接运行 |
| Ubuntu 26.04 LTS（2026） | ≥2.39 | ✅ | 同上；无需为 26 单独构建/下载 |
| Debian 12 | 2.36 | ✅ | 2.36 ≥ 2.35 |
| Fedora 39+ | 2.38+ | ✅ | |
| RHEL 9 / Debian 11 / Ubuntu 20.04 | 2.34 / 2.31 / 2.31 | ❌ 基线外 | 需要 2.34 更老基线时，只改一个构建参数（`--baseline 2.34`）重编一份即可，仍是“一份二进制覆盖其全部更新版” |
| Alpine（musl） | —（非 glibc） | ❌ | 需单独 musl 静态版（见下「可选第二产物」） |

架构：当前产物为 x86_64。ARM64 服务器按同一方法用 `--target aarch64-unknown-linux-gnu.2.35` 多产一份即可，基线策略不变。

## 三、构建路线（已固化到脚本）

入口：`scripts/install-linux-daemon.sh`，门禁：`scripts/linux/check-glibc-baseline.sh`，参考构建环境：`scripts/linux/Dockerfile.ubuntu22-build`。

1. **首选 zigbuild 交叉构建（开发机，一次性工具）**：`cargo zigbuild --target x86_64-unknown-linux-gnu.2.35`。Zig 自带各版本 glibc 头文件与存根库，做的是“按指定 glibc 版本链接”，不需要宿主机是 22.04、不需要逐版本系统镜像。Zig 本体约 45MB 一次性下载到 `~/.local` 缓存复用；`cargo-zigbuild` 由 cargo 安装缓存。脚本的 `--install-tools` 行为即自动补齐这两样（带重试续传）。
2. **Docker Ubuntu 22.04 构建（CI/干净机器参考路线）**：在 22.04 容器里用真实的基线系统库编译，产物天然 ≤2.35。需要镜像仓库与 apt 可达，适合有网络的 CI；离线开发机优先路线 1。
3. **宿主原生构建（仅当宿主本身就是最低基线时）**：脚本保留 `--mode native`，但会过门禁：宿主高于基线时门禁直接拒绝安装，避免把 2.39 二进制误发给 22.04 用户。

构建后强制门禁：`check-glibc-baseline.sh <binary> 2.35` 用 `objdump -T` 枚举全部 GLIBC 版本引用并取最大值，任一超基线即失败（弱引用不豁免，理由见上）。安装脚本默认备份旧二进制为 `.bak-<时间戳>`、安装后跑 `--help` 冒烟；WSL 场景下可用 `--copy-windows-config` 在缺失时从 Windows 侧拷入一模一样的 `config.json` 与供应商密钥文件（权限 600，从不覆盖已有文件）；原生 Linux 可用 `--with-systemd` 安装用户级服务单元（`scripts/linux/ziagent-daemon.service`，守护进程本身是前台常驻模型，与 systemd 的托管方式天然契合）。

可选第二产物（暂不默认发）：musl 静态版（`x86_64-unknown-linux-musl`）可覆盖 Alpine 与超老系统，但 musl 的 DNS 解析、证书根存储路径与 glibc 有别，iroh/QUIC 与 TLS 栈需单独实测；等真有 Alpine/老系统用户再立项，不为假想需求预先维护双产物。

本机验证记录（2026-12-11）：宿主 24.04 旧二进制在 22.04 容器实测启动失败（GLIBC_2.39 缺失）；基线版构建后过门禁（最大需求 = 2.35）、在宿主 24.04 实跑完整会话（含 Go 供应商 muse-1.1 免费模型真实对话）、并在 Ubuntu 22.04 容器内完成握手与目录读取冒烟。22/24/26 共用同一文件，26 无需任何额外下载或构建。

## 四、运行时兼容性审计结论（守护进程）

- 动态依赖极简：仅 libc / libm / libgcc_s（`ldd` 实测），无发行版专属库，跨主流发行版无障碍。
- 路径与数据：全部走用户主目录（`$HOME/.ziagent`）与用户 id 维度的 `/tmp` 套接字目录，无写系统目录需求；WSL 与原生 Linux 同一套路径逻辑。
- Shell：守护进程的终端能力走 bash 探测，主流发行版均有；无 PowerShell/Windows 进程模型依赖（`cfg(windows)` 代码路径在 Linux 上不编译）。
- 网络与证书：reqwest 标准代理环境变量生效，系统 CA 根证书走发行版标准路径；iroh 单栈 QUIC 不依赖系统服务。
- 进程治理：Linux 下走进程组回收，systemd 托管时 cgroup 级联清理（见服务单元 `KillMode=control-group`）。

## 五、桌面端移植 Linux 规划（Flutter Desktop for Linux）

现状审计（2026-12-11）：桌面端已有较好的跨平台基础——窗口桥接（`platform/window_bridge.dart`）在非 Windows 上全部安全降级，守护进程二进制名已分支（`ziagent-daemon` / `.exe`），后端探测在非 Windows 直接只报本机后端，平台切换胶囊在原生 Linux 上自动隐藏，IPC 客户端的本机 AF_UNIX 直连路径与 Windows 完全共用、且不依赖桥接。依赖（riverpod、svg、msgpack、file_selector、url_launcher、desktop_drop）均有官方 Linux 实现。缺失的是 Linux 平台工程本身与少量原生对话框/字体/更新器适配。

### 阶段 1：平台工程生成与最小点亮（1 个迭代）

- 在有 Flutter SDK 的环境执行 `flutter create --platforms=linux .`（桌面端目录），生成并提交 `linux/`（CMake + GTK 入口）。构建机基线同样钉在 Ubuntu 22.04 容器/Runner，保证 bundle 的 glibc 需求 ≤2.35，与守护进程同一兼容基线。
- 系统依赖（`flutter doctor` 与官方 Linux 要求）：`clang cmake ninja-build pkg-config libgtk-3-dev libglib2.0-dev`（file_selector/url_launcher 的 Linux 实现另需 GTK/GLib 开发包，均由 `libgtk-3-dev` 传递），CI 镜像里一次装齐并缓存。
- 点亮标准：`flutter build linux --release` 产物能在无头虚拟屏（Xvfb，仅 WSL 内验证、不占用宿主桌面）里启动、截图可见主界面、且能连上同机守护进程（本机 AF_UNIX 直连路径，默认工作区与模型目录正常）。

### 阶段 2：平台适配收尾（1 个迭代）

- 窗口装饰：v1 使用系统窗口边框（现行自定义标题栏按钮在非 Windows 已自动不渲染），拖拽/置顶等 Win32 专属手势降级为系统能力；不引入新的窗口控制插件，避免依赖膨胀。
- PDF 预览：核查现实现是否依赖 Windows 专属渲染库；Linux 版以文本层/图片提取的降级视图先行，完整渲染待验证后单列。
- 字体：Linux 默认字体回退为空（现代码仅 Windows/macOS 指定字体族）；打包时捆绑或引导安装思源黑体/Noto CJK，避免中文缺字形。
- 更新器：v1 只做手动/脚本更新（替换 bundle 目录并重启），不做 Windows 式自替换；设置页版本文案补 Linux 构建串。

### 阶段 3：打包分发（与阶段 2 并行）

- 产物 v1：免安装 tar 包（含可执行与资源、.desktop 文件、图标多尺寸）+ `.deb` 包（`dpkg-deb` 脚本生成，依赖声明 gtk3 等）。AppImage 待 tar/deb 路径稳定后再评估。
- 安装布局与守护进程同一套 `~/.ziagent/` 家目录约定：桌面端与守护进程放同一 bundle 或并列安装，桌面端启动时按既有逻辑找同目录守护进程；用户也可只装守护进程跑后端服务（systemd 单元已备）。
- 版本号同步：Linux runner 的 CMake 版本与 pubspec 同步，设置页补 `updates.buildLinux` 文案。

### 阶段 4：真实机验证矩阵

- 构建基线：Ubuntu 22.04 容器产出，glibc 门禁同守护进程共用。
- 运行验证：22.04 / 24.04 容器或虚拟机 + Xvfb 截图冒烟（启动、连守护进程、新建会话、模型对话、文件预览、终端打开）；26.04 按同一二进制原则免测、仅门禁兜底。
- 验收线：三档发行版中至少 22.04 与 24.04 各完成一次“启动→新建会话→真实模型回复→切工作区”闭环；Wayland 与 X11 各一次冒烟（Flutter Linux 走 GTK/XWayland 路径）。

### 风险与取舍

| 风险 | 等级 | 对策 |
|---|---|---|
| pro_mpack / desktop_drop 等插件的 Linux 维护成熟度不一 | 中 | 阶段 1 先验证点亮与消息收发；不行的插件降级为纯 Dart 实现或系统库替代 |
| 自定义窗口体验在 Linux 上缺失（无边框标题栏/托盘） | 低 | v1 用系统装饰；托盘走后续独立插件评估，不阻塞主线 |
| PDF 高保真渲染的跨平台库成本 | 中 | v1 降级视图，完整渲染单独立项 |
| 发行版打包碎片化（deb/rpm/AppImage） | 低 | v1 只做 tar + deb，rpm/AppImage 后置 |

## 六、落地顺序

1. ✅ 守护进程：基线构建 + 门禁 + 安装脚本 + systemd 单元 + 三档兼容实测（本轮完成）。
2. ⏭ 桌面端按本规划阶段 1–4 推进；每阶段独立提交、独立验证，阶段 1 点亮前不承诺发布时间表。
3. 26.04 与更新的发行版：永不单独构建，只靠基线门禁兜底；若未来 glibc 废弃 2.35 符号（无此计划），再上调基线并全量重编一次。
