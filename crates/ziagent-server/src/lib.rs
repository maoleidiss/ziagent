//! ZiAgent 统一后端服务与传输边界。
//! Desktop、Mobile、Web 与远程前端均通过本 crate 的 `protocol` 与 `worker`/`http`/`ipc`
//! 接入唯一 Runtime，实现彻底的前后端分离。

pub mod agent_bus;
pub mod autodream;
pub mod daemon;
pub(crate) mod daemon_catalog;
pub(crate) mod daemon_ops;
#[cfg(feature = "serve")]
pub mod gateway;
pub mod group_orchestrator;
pub mod group_store;
#[cfg(feature = "serve")]
pub mod http;
#[cfg(feature = "serve")]
pub mod ipc;
#[cfg(feature = "serve")]
pub mod ipc_transport;
#[cfg(feature = "serve")]
pub mod iroh_remote;
pub mod model_admin;
pub mod msgpack;
#[cfg(feature = "serve")]
pub mod pairing;
#[cfg(feature = "serve")]
pub mod peer_mesh;
pub mod personal_space;
#[cfg(feature = "serve")]
pub mod preview_host;
pub mod protocol;
pub mod scheduler;
pub mod session;
pub(crate) mod session_index_db;
#[cfg(feature = "serve")]
pub(crate) mod uploads;
pub mod worker;

pub mod daemon_log {
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    static LOG_SINK: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

    pub fn init(path: PathBuf) {
        let _ = LOG_SINK.get_or_init(|| {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(meta) = std::fs::metadata(&path)
                && meta.len() > 2 * 1024 * 1024
            {
                let mut rotated = path.as_os_str().to_os_string();
                rotated.push(".1");
                let _ = std::fs::rename(&path, PathBuf::from(rotated));
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap_or_else(|_| {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(if cfg!(windows) { "NUL" } else { "/dev/null" })
                        .expect("open null sink")
                });
            Mutex::new(file)
        });
    }

    pub fn write(level: &str, message: &str) {
        let Some(sink) = LOG_SINK.get() else {
            return;
        };
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let secs = dur.as_secs() as i64;
        let ms = dur.subsec_millis();
        // UTC YYYY-MM-DD HH:MM:SS.mmm (Howard Hinnant civil-from-days)
        let z = secs.div_euclid(86400) + 719468;
        let rem = secs.rem_euclid(86400);
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        let year = y + if m <= 2 { 1 } else { 0 };
        let hh = rem / 3600;
        let mm = (rem % 3600) / 60;
        let ss = rem % 60;
        let line = format!(
            "{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}Z [{level}] {message}\n"
        );
        let mut guard = sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guard.write_all(line.as_bytes());
        let _ = guard.flush();
    }
}

static MEMORY_TRIM_HOOK: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

pub fn set_memory_trim_hook(hook: fn()) {
    let _ = MEMORY_TRIM_HOOK.set(hook);
}

pub fn trim_process_memory() {
    #[cfg(feature = "serve")]
    {
        ziagent_tools::SearchIndex::shared().shrink();
        ziagent_harness::capabilities::clear_skill_desc_cache();
        ziagent_harness::clear_web_fetch_cache();
        // 只清共享 HTTP 客户端池映射表；已借出 Client 由在途请求 Arc 自然存活，不中断在途请求，
        // 池中 Client 连同其 TLS 会话缓存随最后一个引用释放。
        ziagent_provider::clear_http_client_pool();
    }
    if let Some(hook) = MEMORY_TRIM_HOOK.get() {
        hook();
    }
}

/// 进程内存统计（Windows）：(私有工作集, 私有提交字节, 峰值工作集)，仅用于运维自报日志与休眠水位判断，
/// 返回值必须与操作系统口径一致（私有提交即任务管理器 Private Bytes 同源量），改字段映射前先实测核对。
///
/// 尾部三字段布局经 2026-12-17 本机 psapi 探针实测三进程核对：原先按文档尾部顺序读到的
/// `private_bytes` 恒为约 5.4MB 的小值（永不触发 32MB 水位、日志 priv 恒定失真），而同一偏移上一格
/// 实测恒等于 `pagefile_usage`（操作系统私有提交字节），再往前一格的偏移值则恒不大于工作集总量、
/// 与私有工作集量级相符。故第二元改读有文档依据的 `pagefile_usage`，第一元改读该实测偏移并
/// 命名为 `private_working_set_size`，原误读字段改名为 `tail_reserved` 不再使用。
#[cfg(windows)]
pub fn process_memory_stats() -> Option<(usize, usize, usize)> {
    #[repr(C)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_paged_pool_usage: usize,
        quota_peak_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        // 实测恒等于 pagefile_usage(私有提交字节), 非字面"私有工作集", 不再用作第一元。
        tail_private_commit: usize,
        // 实测恒不大于工作集总量、与私有工作集量级相符(本机探针三进程核对), 用作第一元。
        private_working_set_size: usize,
        // 实测恒为与提交无关的小值(守护进程约 5.4MB), 不再使用。
        tail_reserved: usize,
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(
            process: isize,
            counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
    }
    let mut counters: ProcessMemoryCountersEx = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<ProcessMemoryCountersEx>() as u32;
    // SAFETY: counters 缓冲由 cb 声明大小，句柄为当前进程伪句柄，只读统计。
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some((
        counters.private_working_set_size,
        counters.pagefile_usage,
        counters.peak_working_set_size,
    ))
}
#[cfg(not(windows))]
pub fn process_memory_stats() -> Option<(usize, usize, usize)> {
    None
}

pub use agent_bus::{AgentBus, BusDeliveryReport, BusEnvelope, BusSubscriber, BusTarget};
pub use daemon::{OpenSessionParams, SessionCatalog, SessionDelta, SessionManager, SessionSummary, ViewPatch};
pub use group_orchestrator::{GroupOrchestrator, GroupPushEvent};
pub use group_store::{
    BotRef, GroupCreateRequest, GroupCycleState, GroupMessage, GroupRecord, GroupSummary,
    GroupTask, GroupUpdateRequest, GroupView, MemberLiveState,
};
pub use protocol::{ClientKind, ClientProfile, SessionLaunch};
pub use ziagent_harness::usage;
pub use scheduler::{
    MisfirePolicy, ScheduleHub, SchedulePushEvent, ScheduleRunStatus, ScheduleTarget,
    ScheduleTimelineResponse, ScheduleTimelineRow, ScheduleTrigger, ScheduleUpsertRequest,
    ScheduledJob, ScheduledRunRecord, TimelineSlot,
};
pub use worker::{Command, CommandPort, Envelope, View, Worker, closed_view};
