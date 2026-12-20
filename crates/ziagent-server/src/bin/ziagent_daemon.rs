//! ZiAgent 轻量多会话本机守护进程（供 Flutter Desktop / 外部宿主通过纯 AF_UNIX + MessagePack 接入）。
use std::path::PathBuf;
use std::sync::Arc;

use ziagent_server::daemon::{
    OpenSessionParams, SessionManager, resolve_default_desktop_workspace_in,
    resolve_local_dir_with_instance, resolve_logs_dir_with_instance,
};
use ziagent_server::ipc::LocalIpcServer;
use ziagent_server::ipc_transport::resolve_daemon_socket_path;
use ziagent_server::protocol::{ClientKind, ClientProfile, ModelConfig};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

unsafe extern "C" {
    fn mi_collect(force: bool);
    fn mi_option_set(option: core::ffi::c_int, value: core::ffi::c_long);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    ziagent_provider::ensure_tls_provider();
    // SAFETY: mimalloc C options are configured once before spawning worker threads.
    unsafe {
        mi_option_set(3, 0); // mi_option_eager_commit = 0 (commit pages on demand)
        mi_option_set(4, 0); // mi_option_arena_eager_commit = 0
        mi_option_set(5, 1); // mi_option_purge_decommits
        mi_option_set(15, 0); // mi_option_purge_delay = 0ms
        mi_option_set(24, 1); // mi_option_arena_purge_mult = 1
        mi_option_set(12, 1); // mi_option_abandoned_page_purge: 线程退出立即清尾页
        mi_option_set(21, 100); // mi_option_max_segment_reclaim: 允许全量回收废弃段，压低私有提交
    }
    ziagent_server::set_memory_trim_hook(|| {
        unsafe {
            mi_collect(true);
            #[cfg(windows)]
            {
                unsafe extern "system" {
                    fn GetCurrentProcess() -> isize;
                    fn SetProcessWorkingSetSize(
                        h_process: isize,
                        dw_minimum_working_set_size: usize,
                        dw_maximum_working_set_size: usize,
                    ) -> i32;
                }
                let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
            }
        }
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        // 线程数按内存预算收敛：2 个工作线程 + 6 个阻塞线程足够 2~3 个桌面窗口的
        // IPC/订阅/流式任务（磁盘冷开、目录构建、预览解析走独立阻塞池，AutoDream 已改为
        // 不等待的后台发车，不再占住回收循环）；线程越多分配器分段越碎、私有提交越高。
        // 1MiB 栈经既有深递归路径（解析器/树遍历/JSON·MessagePack）回归后常态使用。
        .worker_threads(2)
        .max_blocking_threads(6)
        .thread_stack_size(1024 * 1024)
        .thread_keep_alive(std::time::Duration::from_secs(3))
        .enable_all()
        .build()?;
    let res = rt.block_on(async_main());
    if let Err(ref err) = res {
        ziagent_server::daemon_log::write("ERROR", &format!("daemon fatal exit: {err}"));
    }
    res
}

async fn async_main() -> Result<(), Box<dyn std::error::Error>> {
    let mut config_path: Option<PathBuf> = None;
    let mut explicit_workspace: Option<PathBuf> = None;
    let mut instance_name: Option<String> = None;
    let mut explicit_local_dir: Option<PathBuf> = None;
    let mut open_initial = false;
    let mut stdio_bridge = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--workspace" => {
                explicit_workspace = Some(PathBuf::from(args.next().ok_or("--workspace 缺少目录")?));
            }
            "--config" => {
                config_path = Some(PathBuf::from(args.next().ok_or("--config 缺少路径")?));
            }
            "--instance" => {
                instance_name = Some(args.next().ok_or("--instance 缺少名称")?);
            }
            "--local-dir" => {
                explicit_local_dir = Some(PathBuf::from(args.next().ok_or("--local-dir 缺少目录")?));
            }
            "--open-initial" => open_initial = true,
            "--stdio-bridge" => stdio_bridge = true,
            "--help" | "-h" => {
                println!(
                    "ziagent-daemon [--workspace 目录] [--config 文件] [--instance 名称] [--local-dir 目录] [--open-initial] [--stdio-bridge]\n\
                     启动 ZiAgent 多会话后端守护进程（纯 AF_UNIX / UDS + MessagePack 增量推送）。"
                );
                return Ok(());
            }
            other => return Err(format!("未知参数：{other}").into()),
        }
    }

    if stdio_bridge {
        return run_stdio_bridge(
            explicit_workspace,
            config_path,
            instance_name,
            explicit_local_dir,
        )
        .await;
    }

    let local_dir = match explicit_local_dir {
        Some(dir) => dir,
        None => resolve_local_dir_with_instance(instance_name.as_deref())?,
    };
    let logs_dir = resolve_logs_dir_with_instance(instance_name.as_deref())?;
    let home = ziagent_server::daemon::user_home_dir().ok();
    ziagent_server::daemon_log::init(logs_dir.join("daemon.log"));
    // 单实例守护：同一 local_dir 只允许一个守护进程持有发现文件。第二个守护
    // （如第二个窗口/二次拉起）必须直接退出并让拉起方连回既有守护，否则多个
    // 守护同时存活会各自持有不同会话的独占锁，新窗口打开老窗口的会话必报
    // 「该会话正在其他进程中运行」、点击历史标签也要等锁。多窗口流式同步的前提
    // 就是所有窗口共享同一个守护、同一会话多点订阅（见 daemon 按目录挂接）。
    let _singleton_guard: Option<std::fs::File> = match acquire_daemon_singleton(&local_dir) {
        Ok(Some(file)) => Some(file),
        Ok(None) => {
            ziagent_server::daemon_log::write(
                "WARN",
                &format!(
                    "another daemon instance already active for local_dir={}, duplicate exiting",
                    local_dir.display()
                ),
            );
            // 桌面端拉起方以就绪行为完成等待并随后按发现文件连回既有守护；
            // 若在此之前退出会被判「提前退出」并反复重拉。
            println!(
                "ZiAgent Daemon ready (pid={}, unix=existing-daemon)",
                std::process::id()
            );
            return Ok(());
        }
        Err(e) => {
            ziagent_server::daemon_log::write(
                "WARN",
                &format!("daemon singleton lock failed, proceeding unlocked: {e}"),
            );
            None
        }
    };
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ziagent_server::daemon_log::write("FATAL", &format!("daemon panic: {info}"));
        default_hook(info);
    }));

    let (workspace, fixed_workspace) = match explicit_workspace {
        Some(ws) => {
            let canon = std::fs::canonicalize(&ws)?;
            let is_bare_home = home
                .as_ref()
                .is_some_and(|h| std::fs::canonicalize(h).unwrap_or_else(|_| h.clone()) == canon);
            if is_bare_home {
                resolve_default_desktop_workspace_in(&local_dir)?
            } else {
                (canon, true)
            }
        }
        None => resolve_default_desktop_workspace_in(&local_dir)?,
    };
    let config = ModelConfig::load_for_daemon(config_path.as_deref())?;
    let exe_str = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    ziagent_server::daemon_log::write(
        "INFO",
        &format!(
            "daemon starting pid={} exe={} local_dir={} workspace={}",
            std::process::id(),
            exe_str,
            local_dir.display(),
            workspace.display()
        ),
    );
    let manager = Arc::new(
        SessionManager::new_with_local_root(config, workspace.clone(), local_dir.clone())
            .with_daily_workspace(!fixed_workspace),
    );
    manager.start_dormant_reaper();
    // 定时任务改为首次使用时懒加载（schedules() 内部 OnceLock），不在启动路径预热。
    // shell 环境同理：工具层 shell_environment() 自带缓存（env_state RwLock +
    // probed_shells OnceLock），首次真实调用（prompt 构建/终端工具/钩子）时才探测，
    // 故删去启动时的 spawn_blocking 预热，结果等价、仅首用时多一次探测成本。
    let pid = std::process::id();
    let sock_path = resolve_daemon_socket_path(&local_dir, pid)?;
    let disc_path = local_dir.join("daemon.json");

    // 先绑端口开放连接：中断续跑与渠道连接全部挪到后台，内容随后补齐，不再挡前端首连（消冷启动红错窗口）。
    let mut server = LocalIpcServer::bind(manager.clone(), sock_path, Some(disc_path)).await?;
    let unix_str = server.unix_socket.display().to_string();
    ziagent_server::daemon_log::write("INFO", &format!("daemon ready pid={pid} unix={unix_str}"));
    println!("ZiAgent Daemon ready (pid={pid}, unix={unix_str})");

    {
        let resume_mgr = manager.clone();
        let initial_ws = workspace.clone();
        tokio::spawn(async move {
            let resumed_count = resume_mgr.resume_interrupted_sessions().await;
            if resumed_count > 0 {
                ziagent_server::daemon_log::write(
                    "INFO",
                    &format!("resumed {resumed_count} interrupted session(s) on boot"),
                );
            }
            if open_initial && resumed_count == 0 {
                if let Err(err) = resume_mgr
                    .open_or_attach(OpenSessionParams {
                        workspace: Some(initial_ws),
                        client: ClientProfile {
                            kind: ClientKind::Desktop,
                            interactive: true,
                            supports_images: true,
                            sidebar_preview: true,
                            visual_components: false,
                            prompt_hint: None,
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .await
                {
                    ziagent_server::daemon_log::write("WARN", &format!("initial session open skipped: {err}"));
                }
            }
        });
    }
    {
        let gw = server.gateway().clone();
        tokio::spawn(async move {
            if let Err(err) = gw.ensure_mobile_iroh_if_paired().await {
                ziagent_server::daemon_log::write(
                    "WARN",
                    &format!("mobile iroh resume skipped: {err}"),
                );
            }
            let started_platforms = gw.ensure_saved_platforms_connected().await;
            if started_platforms > 0 {
                ziagent_server::daemon_log::write(
                    "INFO",
                    &format!("gateway auto-connected {started_platforms} saved platform(s)"),
                );
            }
        });
    }

    wait_shutdown_signal(manager.shutdown_notify()).await;
    ziagent_server::daemon_log::write("INFO", "daemon shutdown signal received");
    server.gateway().shutdown_all().await;
    server.stop();
    manager.shutdown_all().await;
    ziagent_server::daemon_log::write("INFO", "daemon stopped");
    Ok(())
}

/// 尝试取得本 local_dir 的守护单实例文件锁：成功返回持有者（须存活至进程退出），
/// 已有存活守护时返回 None（调用方应退出并让拉起方连回既有守护）。
/// 文件锁随进程退出由操作系统自动释放，崩溃/被杀后不会残留死锁。
fn acquire_daemon_singleton(
    local_dir: &std::path::Path,
) -> Result<Option<std::fs::File>, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(local_dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(local_dir.join("daemon.singleton.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(Box::new(e)),
    }
}

async fn wait_shutdown_signal(rpc_shutdown: Arc<tokio::sync::Notify>) {
    #[cfg(windows)]
    {
        let mut ctrl_break = tokio::signal::windows::ctrl_break().ok();
        let mut ctrl_close = tokio::signal::windows::ctrl_close().ok();
        let mut ctrl_shutdown = tokio::signal::windows::ctrl_shutdown().ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = rpc_shutdown.notified() => {},
            _ = async { if let Some(ref mut s) = ctrl_break { let _ = s.recv().await; } else { std::future::pending::<()>().await; } } => {},
            _ = async { if let Some(ref mut s) = ctrl_close { let _ = s.recv().await; } else { std::future::pending::<()>().await; } } => {},
            _ = async { if let Some(ref mut s) = ctrl_shutdown { let _ = s.recv().await; } else { std::future::pending::<()>().await; } } => {},
        }
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = rpc_shutdown.notified() => {},
            _ = async {
                #[cfg(unix)]
                if let Some(ref mut s) = sigterm {
                    let _ = s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
                #[cfg(not(unix))]
                std::future::pending::<()>().await;
            } => {},
        }
    }
}

#[cfg(unix)]
async fn try_connect_daemon_uds(
    disc_path: &std::path::Path,
) -> Option<(tokio::net::UnixStream, u32, String, String)> {
    let raw = std::fs::read(disc_path).ok()?;
    let meta: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let pid = meta.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let token = meta.get("token").and_then(|v| v.as_str())?.to_owned();
    let unix_socket = meta.get("unix_socket").and_then(|v| v.as_str())?.to_owned();
    if token.is_empty() || unix_socket.is_empty() {
        return None;
    }
    if pid > 0 && !ziagent_server::ipc_transport::process_alive(pid) {
        return None;
    }
    let stream = tokio::net::UnixStream::connect(&unix_socket).await.ok()?;
    Some((stream, pid, token, unix_socket))
}

#[cfg(unix)]
async fn run_stdio_bridge(
    explicit_workspace: Option<PathBuf>,
    config_path: Option<PathBuf>,
    instance_name: Option<String>,
    explicit_local_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let local_dir = match explicit_local_dir.clone() {
        Some(dir) => dir,
        None => resolve_local_dir_with_instance(instance_name.as_deref())?,
    };
    let logs_dir = resolve_logs_dir_with_instance(instance_name.as_deref())?;
    let disc_path = local_dir.join("daemon.json");

    let (stream, pid, token, unix_socket) =
        if let Some(live) = try_connect_daemon_uds(&disc_path).await {
            live
        } else {
            let exe = std::env::current_exe()?;
            let mut cmd = std::process::Command::new(exe);
            if let Some(ref ws) = explicit_workspace {
                cmd.arg("--workspace").arg(ws);
            }
            if let Some(ref cfg) = config_path {
                cmd.arg("--config").arg(cfg);
            }
            if let Some(ref inst) = instance_name {
                cmd.arg("--instance").arg(inst);
            }
            if let Some(ref ld) = explicit_local_dir {
                cmd.arg("--local-dir").arg(ld);
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .env("MIMALLOC_EAGER_COMMIT", "0")
                .env("MIMALLOC_ARENA_EAGER_COMMIT", "0")
                .env("MIMALLOC_PURGE_DECOMMITS", "1")
                .env("MIMALLOC_PURGE_DELAY", "0")
                .process_group(0);
            let mut child = cmd.spawn().map_err(|e| format!("启动后台 ziagent-daemon 失败：{e}"))?;

            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(live) = try_connect_daemon_uds(&disc_path).await {
                    break live;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    let log_tail = std::fs::read_to_string(logs_dir.join("daemon.log"))
                        .ok()
                        .map(|txt| {
                            txt.lines()
                                .rev()
                                .take(6)
                                .collect::<Vec<_>>()
                                .into_iter()
                                .rev()
                                .collect::<Vec<_>>()
                                .join(" | ")
                        })
                        .unwrap_or_default();
                    return Err(format!(
                        "WSL ziagent-daemon 提前退出 ({status}){}",
                        if log_tail.is_empty() {
                            String::new()
                        } else {
                            format!(": {log_tail}")
                        }
                    )
                    .into());
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err("等待 WSL ziagent-daemon UDS 就绪超时".into());
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        };

    let home = ziagent_server::daemon::user_home_dir()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let banner = serde_json::json!({
        "protocol_version": ziagent_server::ipc::PROTOCOL_VERSION,
        "pid": pid,
        "token": token,
        "unix_socket": unix_socket,
        "home": home,
        "platform": std::env::consts::OS,
    });
    {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{banner}")?;
        out.flush()?;
    }

    let (mut unix_rd, mut unix_wr) = stream.into_split();
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();

    let c2s = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match stdin.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = unix_wr.shutdown().await;
                    break;
                }
                Ok(n) => {
                    if unix_wr.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    let _ = unix_wr.flush().await;
                }
            }
        }
    });

    let s2c = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match unix_rd.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = stdout.flush().await;
                    break;
                }
                Ok(n) => {
                    if stdout.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    let _ = stdout.flush().await;
                }
            }
        }
    });

    tokio::select! {
        _ = c2s => {},
        _ = s2c => {},
    }
    Ok(())
}

#[cfg(not(unix))]
async fn run_stdio_bridge(
    _explicit_workspace: Option<PathBuf>,
    _config_path: Option<PathBuf>,
    _instance_name: Option<String>,
    _explicit_local_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    Err("--stdio-bridge 仅支持 Unix/WSL 守护进程".into())
}
