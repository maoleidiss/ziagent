# ZiAgent Desktop (`ziagent_desktop`)

非 WebView 跨平台原生桌面客户端（Flutter Desktop AOT + GLSL 着色器），通过本机 `AF_UNIX` / `TCP_NODELAY` 与 `8B ("ZIMP" + u32_le) + MessagePack` 增量协议连接后端多会话 `ziagent-daemon`。

## 构建与运行

```bash
# 1. 构建 Rust 多会话守护进程
cargo build --offline --release -p ziagent-server --features serve --bin ziagent-daemon

# 2. 同步 Open Design 视觉令牌与多语言文案（只读源）
python scripts/sync_open_design.py --check

# 3. 静态检查、IPC 基准与桌面端构建（Windows 默认锁定 Skia，可传 --enable-impeller 切换）
cd apps/desktop
flutter analyze
flutter test
flutter build windows --release
```
