# ziagent-memory 模块规范（L1 精准路标）

遵循[根入口](../../AGENTS.md)与[低上下文维护指南](../../docs/governance/maintenance-guide.md)。

## 职责与依赖边界

`crates/ziagent-memory` 是无数据库的轻量持久化、会话日志、产物存储与上下文压缩底层（仅依赖 `ziagent-core`）。
- 负责同步 `Store`/`DirStore`、JSONL `SessionLog` 读写与增量 `EventIndex`、内容寻址 `blobs/<sha256>` 产物存储、四层压缩算法基础及双语 BM25 用户画像存储。
- 严禁引入 SQLite/外部数据库或在此建立第二套 Agent 状态真相。

## 核心文件速查（>400 行先用 `scripts/maint-map.py outline` 定位）

| 文件 | 职责 |
|---|---|
| `src/store.rs`、`src/dir.rs`、`src/format.rs` | 同步 `Store`、`DirStore`、Windows 并发安全重命名与 `blobs/` 去重免锁快路径 |
| `src/writer.rs`、`src/events.rs`、`src/session.rs` | 会话日志写入、`memchr` 事件预过滤、`(seq, offset)` 增量 `EventIndex` 与会话恢复 |
| `src/compaction.rs`、`src/clear_outputs.rs`、`src/tokens.rs`、`src/rewrite.rs` | 上下文压缩切分/摘要、工具输出清理计划、CJK 加权 Token 估算与可逆重写 |
| `src/blobs.rs`、`src/artifacts.rs`、`src/user_profile.rs` | 哈希校验产物、长期用户画像（双语 2-gram + BM25 + 贝叶斯效用） |

## 修改红线与最小验证

- 已知保存格式读取/序列化失败必须显式停止并保留原文件，严禁用默认值静默覆盖；未知插件数据原样保留。
- 保持 `open_log_at` 字节偏移 Seek 与 `EventIndex.receipts`（4096）有界裁剪，避免长会话回退为全文件扫描。
- 最小验证：`cargo check --offline -p ziagent-memory --all-features`（日志落盘格式变更时补跑 `cargo test --offline -p ziagent-memory --all-features --lib`）
