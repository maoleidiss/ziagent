//! 会话目录索引库（内嵌 SQLite）：会话正文仍以 JSONL 日志为唯一真源，
//! 本库只存可由日志重建的目录行（标识/目录/工作区/标题/最后活跃时间/日志指纹），
//! 供重启后 O(1) 定位与目录构建直达。所有变更为单行增量更新（事务），
//! 库文件损坏时上层从日志对账重建，绝不触碰会话日志本身。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct SessionIndexRow {
    pub session_id: String,
    pub directory: String,
    pub workspace: String,
    pub name: String,
    pub title: String,
    pub updated_ms: u64,
    pub source: String,
    pub log_len: u64,
    pub log_mtime_ms: u64,
}

/// 会话主日志的 (长度, 修改时间毫秒) 指纹，读不到时为 0。
pub fn stat_log(dir: &Path) -> (u64, u64) {
    match std::fs::metadata(dir.join("logs").join("session.jsonl")) {
        Ok(meta) => {
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            (meta.len(), mtime_ms)
        }
        Err(_) => (0, 0),
    }
}

/// 由会话目录反推 (工作区, 目录名)：形如 `<ws>/.ziagent/sessions/<name>`
/// （含 `~/.ziagent/sessions/<name>`，此时工作区为家目录）；不合形时以父父目录兜底。
pub fn workspace_of_dir(dir: &Path) -> (PathBuf, String) {
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    let derived = dir.parent().and_then(|sessions_root| {
        let dot = sessions_root.parent()?;
        let is_sessions = sessions_root
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s == "sessions");
        let is_dot_ziagent = dot
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s == ".ziagent");
        (is_sessions && is_dot_ziagent)
            .then(|| dot.parent().map(|p| p.to_path_buf()))
            .flatten()
    });
    let fallback = dir
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    (derived.unwrap_or(fallback), name)
}

pub struct SessionIndexDb {
    conn: Mutex<Connection>,
}

impl SessionIndexDb {
    pub fn open(local_root: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(local_root)
            .map_err(|e| format!("创建会话目录库目录失败 {}：{e}", local_root.display()))?;
        let path = local_root.join("session-index.sqlite3");
        let conn = Connection::open(&path)
            .map_err(|e| format!("打开会话目录库 {} 失败：{e}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;\n\
             PRAGMA busy_timeout=5000;\n\
             PRAGMA synchronous=NORMAL;\n\
             PRAGMA wal_autocheckpoint=512; PRAGMA journal_size_limit=4194304;\n\
             CREATE TABLE IF NOT EXISTS sessions(\n\
               session_id TEXT PRIMARY KEY,\n\
               directory TEXT NOT NULL UNIQUE,\n\
               workspace TEXT NOT NULL DEFAULT '',\n\
               name TEXT NOT NULL DEFAULT '',\n\
               title TEXT NOT NULL DEFAULT '',\n\
               updated_ms INTEGER NOT NULL DEFAULT 0,\n\
               source TEXT NOT NULL DEFAULT '',\n\
               log_len INTEGER NOT NULL DEFAULT 0,\n\
               log_mtime_ms INTEGER NOT NULL DEFAULT 0\n\
             );\n\
             CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_ms DESC);\
             CREATE TABLE IF NOT EXISTS session_docs(\
               session_id TEXT PRIMARY KEY,\
               title TEXT NOT NULL DEFAULT '',\
               summary TEXT NOT NULL DEFAULT '',\
               updated_ms INTEGER NOT NULL DEFAULT 0\
             );",
        )
        .map_err(|e| format!("初始化会话目录库失败：{e}"))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn count(&self) -> usize {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            .max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM sessions)", [], |r| r.get(0))
            .unwrap_or(true)
    }

    /// 按会话标识取目录行。
    pub fn get(&self, session_id: &str) -> Option<SessionIndexRow> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare_cached(
                "SELECT session_id, directory, workspace, name, title, updated_ms, source, log_len, log_mtime_ms \
                 FROM sessions WHERE session_id = ?1",
            )
            .ok()?;
        stmt.query_row(params![session_id], row_from_sqlite)
            .optional()
            .ok()
            .flatten()
    }

    /// 全部目录行（启动灌入内存索引/元数据缓存时用）。
    pub fn load_all(&self) -> Vec<SessionIndexRow> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT session_id, directory, workspace, name, title, updated_ms, source, log_len, log_mtime_ms \
             FROM sessions ORDER BY updated_ms DESC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], row_from_sqlite) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    /// 以目录为键的元数据元组（与旧 session-meta-cache.json 同构：修改时间/活跃时间/标题/会话标识）。
    pub fn load_meta_tuples(&self) -> HashMap<PathBuf, (u64, u64, String, Option<String>)> {
        self.load_all()
            .into_iter()
            .map(|row| {
                (
                    PathBuf::from(&row.directory),
                    (
                        row.log_mtime_ms,
                        row.updated_ms,
                        row.title.clone(),
                        Some(row.session_id.clone()),
                    ),
                )
            })
            .collect()
    }

    /// 增量写入多行（同一会话重复写只更新该行；目录冲突时先删旧行再写）。
    pub fn upsert_many(&self, rows: &[SessionIndexRow]) {
        if rows.is_empty() {
            return;
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(tx) = conn.transaction() else {
            return;
        };
        // 复用编译后的语句；相同目录换 ID 时替换旧行，内容没变时不产生 WAL 写入。
        let Ok(mut stmt) = tx.prepare_cached(
            "INSERT OR REPLACE INTO sessions(session_id,directory,workspace,name,title,updated_ms,source,log_len,log_mtime_ms) \
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9 WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE \
             session_id=?1 AND directory=?2 AND workspace=?3 AND name=?4 AND title=?5 AND updated_ms=?6 AND \
             source=?7 AND log_len=?8 AND log_mtime_ms=?9)"
        ) else { return };
        for row in rows {
            if row.session_id.trim().is_empty() || row.directory.trim().is_empty() {
                continue;
            }
            if stmt.execute(params![row.session_id, row.directory, row.workspace, row.name, row.title,
                row.updated_ms as i64, row.source, row.log_len as i64, row.log_mtime_ms as i64]).is_err() {
                return;
            }
        }
        drop(stmt);
        let _ = tx.commit();
    }

    pub fn upsert(&self, row: &SessionIndexRow) {
        self.upsert_many(std::slice::from_ref(row));
    }

    /// 搜索旁路文档行：标题与首问摘要（正文全文仍只存会话日志，本表不存正文，只存可检索摘要）。
    pub fn upsert_doc(&self, session_id: &str, title: &str, summary: &str, updated_ms: u64) {
        if session_id.trim().is_empty() {
            return;
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut stmt) = conn.prepare_cached(
            "INSERT INTO session_docs(session_id, title, summary, updated_ms) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(session_id) DO UPDATE SET title=excluded.title, summary=excluded.summary, updated_ms=excluded.updated_ms \
             WHERE title<>excluded.title OR summary<>excluded.summary OR updated_ms<>excluded.updated_ms",
        ) else { return };
        let _ = stmt.execute(params![session_id, title, summary, updated_ms as i64]);
    }

    pub fn load_doc_summaries(&self) -> HashMap<String, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut stmt) = conn.prepare("SELECT session_id, summary FROM session_docs WHERE summary != ''") else {
            return HashMap::new();
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else {
            return HashMap::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    /// 按目录删行（会话被删除时）。
    pub fn delete_by_directory(&self, directory: &Path) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = conn.execute(
            "DELETE FROM sessions WHERE directory = ?1",
            params![directory.to_string_lossy().as_ref()],
        );
    }
}

fn row_from_sqlite(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionIndexRow> {
    Ok(SessionIndexRow {
        session_id: row.get(0)?,
        directory: row.get(1)?,
        workspace: row.get(2)?,
        name: row.get(3)?,
        title: row.get(4)?,
        updated_ms: row.get::<_, i64>(5)?.max(0) as u64,
        source: row.get(6)?,
        log_len: row.get::<_, i64>(7)?.max(0) as u64,
        log_mtime_ms: row.get::<_, i64>(8)?.max(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(sid: &str, dir: &str, title: &str) -> SessionIndexRow {
        SessionIndexRow {
            session_id: sid.to_owned(),
            directory: dir.to_owned(),
            workspace: "/ws".to_owned(),
            name: "name-1".to_owned(),
            title: title.to_owned(),
            updated_ms: 42,
            source: String::new(),
            log_len: 7,
            log_mtime_ms: 9,
        }
    }

    #[test]
    fn upsert_updates_in_place_and_delete_by_directory() {
        let root = std::env::temp_dir().join(format!(
            "ziagent-session-index-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let db = SessionIndexDb::open(&root).expect("open db");
        assert!(db.is_empty());
        db.upsert(&row("sid-1", "/ws/.ziagent/sessions/name-1", "旧标题"));
        db.upsert(&row("sid-1", "/ws/.ziagent/sessions/name-1", "新标题"));
        assert_eq!(db.count(), 1, "同会话重复写只应更新同一行");
        let before = db.conn.lock().unwrap().total_changes();
        db.upsert(&row("sid-1", "/ws/.ziagent/sessions/name-1", "新标题"));
        assert_eq!(db.conn.lock().unwrap().total_changes(), before);
        db.upsert_doc("sid-1", "新标题", "摘要", 42);
        let before = db.conn.lock().unwrap().total_changes();
        db.upsert_doc("sid-1", "新标题", "摘要", 42);
        assert_eq!(db.conn.lock().unwrap().total_changes(), before);
        db.upsert_doc("sid-1", "新标题", "新摘要", 42);
        assert_eq!(db.load_doc_summaries()["sid-1"], "新摘要");
        let got = db.get("sid-1").expect("row by sid");
        assert_eq!(got.title, "新标题");
        assert_eq!(got.log_mtime_ms, 9);
        let tuples = db.load_meta_tuples();
        assert_eq!(tuples.len(), 1);
        let (_mod_ms, req_ms, title, sid) = tuples
            .values()
            .next()
            .expect("meta tuple")
            .clone();
        assert_eq!((req_ms, title.as_str(), sid.as_deref()), (42, "新标题", Some("sid-1")));
        db.delete_by_directory(Path::new("/ws/.ziagent/sessions/name-1"));
        assert!(db.is_empty());
        drop(db);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_of_dir_derives_workspace_and_name() {
        let (ws, name) = workspace_of_dir(Path::new("/home/u/proj/.ziagent/sessions/abc-1"));
        assert_eq!(ws, PathBuf::from("/home/u/proj"));
        assert_eq!(name, "abc-1");
        let (ws, name) = workspace_of_dir(Path::new("/home/u/.ziagent/sessions/xyz"));
        assert_eq!(ws, PathBuf::from("/home/u"));
        assert_eq!(name, "xyz");
    }
}
