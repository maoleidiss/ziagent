//! 显式启用的阶段诊断。调用点只传身份、计数和状态，不传请求正文、凭据或环境。
use serde_json::{Value, json};
use std::io::Write;
use std::sync::{Mutex, OnceLock};

static OUTPUT: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();

fn output_file() -> Option<&'static Mutex<std::fs::File>> {
    OUTPUT
        .get_or_init(|| {
            let path = env_value("ZIAGENT_DIAGNOSTICS")?;
            match std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                Ok(file) => Some(Mutex::new(file)),
                Err(error) => {
                    eprintln!("ZiAgent：无法打开诊断日志：{error}");
                    None
                }
            }
        })
        .as_ref()
}

/// 读取诊断开关：优先进程环境，其次 `~/.ziagent/.env` 文件。
/// 桌面端自我重启的子进程不一定继承启动方环境变量，落盘开关靠 .env 文件
/// 才能在任意启动路径下生效（值不会进日志）。
#[doc(hidden)]
pub fn env_value(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        if !v.is_empty() {
            return Some(v);
        }
    }
    static DOTENV: OnceLock<std::collections::BTreeMap<String, String>> = OnceLock::new();
    let map = DOTENV.get_or_init(|| {
        let mut m = std::collections::BTreeMap::new();
        if let Some(home) = crate::paths::ziagent_home_dir()
            && let Ok(text) = std::fs::read_to_string(home.join(".env"))
        {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    m.insert(k.trim().to_string(), v.to_string());
                }
            }
        }
        m
    });
    map.get(name).cloned().filter(|v| !v.is_empty())
}

pub fn enabled() -> bool {
    output_file().is_some()
}

pub fn event(stage: &str, state: Value) {
    let Some(output) = output_file() else {
        return;
    };
    // 完整行先在锁外生成；锁只保护追加，无业务状态可被部分更新。
    let mut line = json!({"at_ms":crate::now_ms(),"stage":stage,"state":state}).to_string();
    line.push('\n');
    let mut file = output
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Err(error) = file.write_all(line.as_bytes()).and_then(|_| file.flush()) {
        eprintln!("ZiAgent：诊断日志写入失败：{error}");
    }
}
