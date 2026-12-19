# crates/ziagent-mobile-net 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)。

## 职责与依赖边界

`crates/ziagent-mobile-net` 是移动端/平板端（Android 17 / API 37 首期，iOS 就绪）唯一单栈 `iroh 1.6` E2EE QUIC 客户端内核（编出 `libziagent_net.so`）。
- 零依赖 `ziagent-server`/`ziagent-harness`，仅通过进程内 C-ABI 与 Android JNI 同时服务 Kotlin 常驻前台服务（`ZiLinkService`）与 Flutter UI（`dart:ffi`）。
- 双独立事件游标（Slot 0 给 Kotlin 后台原生通知，Slot 1 给 Flutter 前台 UI），彻底免除后台无头 FlutterEngine 内存开销。
