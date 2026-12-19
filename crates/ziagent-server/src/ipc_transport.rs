//! 跨平台纯 `AF_UNIX` / UDS 本地传输层（Windows `afunix.sys` + macOS / Linux UDS）。
//! - 唯一本机 IPC 通道，无任何 TCP 回退；
//! - 三端统一短路径策略与当前用户私密目录权限保护（规避 macOS 103B / Linux・Windows 107B `sun_path` 上限）；
//! - Windows 侧已连接套接字以 `WSA_FLAG_OVERLAPPED | FIONBIO` 直接接入 Tokio IOCP/AFD 异步事件循环，每连接 0 额外阻塞线程。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::atomic::AtomicUsize;

#[cfg(unix)]
pub type UnixIpcStream = tokio::net::UnixStream;
#[cfg(windows)]
pub type UnixIpcStream = tokio::net::TcpStream;

#[cfg(target_os = "macos")]
const MAX_UNIX_PATH_BYTES: usize = 103;
#[cfg(not(target_os = "macos"))]
const MAX_UNIX_PATH_BYTES: usize = 107;

/// 常量时间令牌比对，供 `http` 与 `ipc` 共享防时序侧信道。
pub(crate) fn equal_token(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && std::hint::black_box(left.iter().zip(right).fold(0u8, |v, (a, b)| v | (a ^ b))) == 0
}

/// 跨平台进程存活探针（Windows `OpenProcess`，macOS/Linux `kill(pid, 0)`）。
pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: OpenProcess/GetExitCodeProcess/CloseHandle 仅查询指定 PID 的内核退出码。
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE;
            CloseHandle(handle);
            ok
        }
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const EPERM: i32 = 1;
        // SAFETY: sig=0 仅探测进程是否存在，不发送任何实际信号。
        let rc = unsafe { kill(pid as i32, 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(EPERM)
    }
}

/// 清理指定目录中属于已退出守护进程的过期 `.sock` 文件（兼容 `d-<pid>.sock` 与旧 `daemon-<pid>.sock`）。
pub fn cleanup_stale_sockets(dir: &Path, current_pid: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let pid_str = name
            .strip_prefix("d-")
            .or_else(|| name.strip_prefix("daemon-"))
            .and_then(|s| s.strip_suffix(".sock"));
        let Some(pid_str) = pid_str else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid != current_pid && !process_alive(pid) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// 按三端确定性短路径规则计算守护进程 `AF_UNIX` 套接字路径并准备用户独占目录。
pub fn resolve_daemon_socket_path(local_dir: &Path, pid: u32) -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        let _ = local_dir;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: geteuid 无副作用，返回当前有效用户 ID。
        let uid = unsafe { geteuid() };
        let tmp_root = std::fs::canonicalize("/tmp").unwrap_or_else(|_| PathBuf::from("/tmp"));
        let sock_dir = tmp_root.join(format!("ziagent-{uid}"));
        ensure_private_dir(&sock_dir)?;
        cleanup_stale_sockets(&sock_dir, pid);
        let sock = sock_dir.join(format!("d-{pid}.sock"));
        validate_unix_path_len(&sock)?;
        Ok(sock)
    }
    #[cfg(windows)]
    {
        let preferred = local_dir.join(format!("d-{pid}.sock"));
        if preferred.to_string_lossy().len() <= 100 {
            ensure_private_dir(local_dir)?;
            cleanup_stale_sockets(local_dir, pid);
            return Ok(preferred);
        }
        // 长用户名（如多字节中文用户名）下确定性使用短临时目录，保证永不触发 107B `sun_path` 上限。
        let hash = fnv1a64(local_dir.to_string_lossy().as_bytes()) as u32;
        let short_dir = std::env::temp_dir().join(format!("za-{hash:08x}"));
        ensure_private_dir(&short_dir)?;
        cleanup_stale_sockets(&short_dir, pid);
        let sock = short_dir.join(format!("d-{pid}.sock"));
        validate_unix_path_len(&sock)?;
        Ok(sock)
    }
}

#[cfg(windows)]
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn validate_unix_path_len(path: &Path) -> Result<(), String> {
    let bytes = path.to_string_lossy().len();
    if bytes == 0 || bytes >= MAX_UNIX_PATH_BYTES {
        return Err(format!(
            "AF_UNIX 套接字路径长度超限（{bytes} >= {MAX_UNIX_PATH_BYTES} 字节）：{}",
            path.display()
        ));
    }
    Ok(())
}

/// Windows 侧以 SDDL 字符串构造仅所有者可访问的 `SECURITY_ATTRIBUTES`，并在回调结束后自动释放描述符。
#[cfg(windows)]
pub(crate) fn with_sddl_security_attrs<T>(
    sddl: &str,
    f: impl FnOnce(&windows_sys::Win32::Security::SECURITY_ATTRIBUTES) -> T,
) -> io::Result<T> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: wide_sddl 以 NUL 结尾，descriptor 在回调结束后通过 LocalFree 释放。
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let security = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let out = f(&security);
        LocalFree(descriptor);
        Ok(out)
    }
}

pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        let uid = unsafe { geteuid() };
        match std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("创建私密套接字目录失败（{}）：{e}", dir.display())),
        }
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| format!("读取套接字目录元数据失败：{e}"))?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(format!("套接字目录不可信（非真实目录）：{}", dir.display()));
        }
        if meta.uid() != uid {
            return Err(format!("套接字目录不属于当前用户：{}", dir.display()));
        }
        if meta.mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("收紧套接字目录权限失败：{e}"))?;
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
        };

        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建套接字父目录失败（{}）：{e}", parent.display()))?;
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs != INVALID_FILE_ATTRIBUTES {
            if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(format!("套接字目录不可信（非普通目录）：{}", dir.display()));
            }
            return Ok(());
        }
        let (created, err) = with_sddl_security_attrs("D:P(A;OICI;FA;;;OW)", |security| unsafe {
            let ok = CreateDirectoryW(wide.as_ptr(), security) != 0;
            (ok, io::Error::last_os_error())
        })
        .map_err(|e| format!("构建套接字目录 DACL 失败：{e}"))?;
        if !created && err.kind() != io::ErrorKind::AlreadyExists {
            return Err(format!("创建私密套接字目录失败（{}）：{err}", dir.display()));
        }
        Ok(())
    }
}

pub struct UnixListenerHandle {
    task: tokio::task::JoinHandle<()>,
    #[cfg(windows)]
    raw_listen_sock: Arc<AtomicUsize>,
}

impl UnixListenerHandle {
    pub fn stop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Networking::WinSock::{INVALID_SOCKET, closesocket};
            let raw = self.raw_listen_sock.swap(INVALID_SOCKET, Ordering::AcqRel);
            if raw != INVALID_SOCKET {
                // SAFETY: 原子交换确保只关闭一次监听套接字，唤醒阻塞在 accept 的单一接收线程。
                unsafe {
                    closesocket(raw);
                }
            }
        }
        self.task.abort();
    }
}

#[cfg(unix)]
pub fn bind_unix_listener<F>(
    path: PathBuf,
    stop: Arc<AtomicBool>,
    on_conn: F,
) -> Result<UnixListenerHandle, String>
where
    F: Fn(UnixIpcStream) + Send + Sync + 'static,
{
    use std::os::unix::fs::PermissionsExt;
    validate_unix_path_len(&path)?;
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let _ = std::fs::remove_file(&path);
    let listener =
        tokio::net::UnixListener::bind(&path).map_err(|e| format!("绑定 Unix Socket 失败：{e}"))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let on_conn = Arc::new(on_conn);
    let task = tokio::spawn(async move {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept().await {
                Ok((stream, _)) => on_conn(stream),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    });
    Ok(UnixListenerHandle { task })
}

#[cfg(unix)]
pub async fn connect_unix_stream(path: &Path) -> io::Result<UnixIpcStream> {
    tokio::net::UnixStream::connect(path).await
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::io::FromRawSocket;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::Networking::WinSock::{
        AF_UNIX, FIONBIO, INVALID_SOCKET, SO_RCVBUF, SO_SNDBUF, SOCK_STREAM, SOCKADDR,
        SOCKET_ERROR, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA,
        WSASocketW, WSAStartup, accept, bind, closesocket, connect, ioctlsocket, listen,
        setsockopt,
    };

    #[repr(C)]
    struct SockAddrUn {
        sun_family: u16,
        sun_path: [u8; 108],
    }

    fn ensure_winsock() -> io::Result<()> {
        static WSA_INIT: OnceLock<Result<(), i32>> = OnceLock::new();
        let res = WSA_INIT.get_or_init(|| unsafe {
            let mut data: WSADATA = std::mem::zeroed();
            let rc = WSAStartup(0x0202, &mut data);
            if rc == 0 { Ok(()) } else { Err(rc) }
        });
        match res {
            Ok(()) => Ok(()),
            Err(rc) => Err(io::Error::from_raw_os_error(*rc)),
        }
    }

    fn make_sockaddr(path: &Path) -> io::Result<(SockAddrUn, i32)> {
        let s = path.to_string_lossy();
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.len() >= 108 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("AF_UNIX 路径长度无效（{} B）：{}", bytes.len(), path.display()),
            ));
        }
        let mut addr = SockAddrUn {
            sun_family: AF_UNIX,
            sun_path: [0u8; 108],
        };
        addr.sun_path[..bytes.len()].copy_from_slice(bytes);
        Ok((addr, (2 + bytes.len() + 1) as i32))
    }

    fn create_overlapped_unix_socket() -> io::Result<usize> {
        ensure_winsock()?;
        let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
        let sock = unsafe { WSASocketW(AF_UNIX as i32, SOCK_STREAM, 0, std::ptr::null(), 0, flags) };
        if sock == INVALID_SOCKET {
            return Err(io::Error::last_os_error());
        }
        Ok(sock)
    }

    fn configure_async_stream_socket(sock: usize) -> io::Result<std::net::TcpStream> {
        unsafe {
            let _ = SetHandleInformation(sock as HANDLE, HANDLE_FLAG_INHERIT, 0);
            let buf_size: i32 = 64 * 1024;
            let _ = setsockopt(
                sock,
                SOL_SOCKET,
                SO_RCVBUF,
                (&raw const buf_size).cast(),
                std::mem::size_of::<i32>() as i32,
            );
            let _ = setsockopt(
                sock,
                SOL_SOCKET,
                SO_SNDBUF,
                (&raw const buf_size).cast(),
                std::mem::size_of::<i32>() as i32,
            );
            let mut nonblocking: u32 = 1;
            if ioctlsocket(sock, FIONBIO, &mut nonblocking) != 0 {
                let err = io::Error::last_os_error();
                closesocket(sock);
                return Err(err);
            }
            // SAFETY: sock 是已连接且设为非阻塞 + OVERLAPPED 的有效 WinSock 流式句柄。
            Ok(std::net::TcpStream::from_raw_socket(sock as _))
        }
    }

    pub fn bind_unix_listener<F>(
        path: PathBuf,
        stop: Arc<AtomicBool>,
        on_conn: F,
    ) -> Result<UnixListenerHandle, String>
    where
        F: Fn(UnixIpcStream) + Send + Sync + 'static,
    {
        validate_unix_path_len(&path)?;
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let _ = std::fs::remove_file(&path);
        let (addr, addr_len) = make_sockaddr(&path).map_err(|e| e.to_string())?;
        let listen_sock =
            create_overlapped_unix_socket().map_err(|e| format!("创建 AF_UNIX socket 失败：{e}"))?;
        let bound = unsafe { bind(listen_sock, (&raw const addr).cast::<SOCKADDR>(), addr_len) };
        if bound == SOCKET_ERROR {
            let err = io::Error::last_os_error();
            unsafe { closesocket(listen_sock) };
            return Err(format!("绑定 AF_UNIX {} 失败：{err}", path.display()));
        }
        if unsafe { listen(listen_sock, 128) } == SOCKET_ERROR {
            let err = io::Error::last_os_error();
            unsafe { closesocket(listen_sock) };
            return Err(format!("监听 AF_UNIX 失败：{err}"));
        }

        let rt_handle = tokio::runtime::Handle::current();
        let on_conn = Arc::new(on_conn);
        let shared_listen = Arc::new(AtomicUsize::new(listen_sock));
        let accept_listen = shared_listen.clone();
        std::thread::Builder::new()
            .name("ziagent-ipc-accept".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let client =
                        unsafe { accept(listen_sock, std::ptr::null_mut(), std::ptr::null_mut()) };
                    if client == INVALID_SOCKET {
                        if stop.load(Ordering::Relaxed)
                            || accept_listen.load(Ordering::Acquire) == INVALID_SOCKET
                        {
                            break;
                        }
                        continue;
                    }
                    if stop.load(Ordering::Relaxed) {
                        unsafe { closesocket(client) };
                        break;
                    }
                    let std_stream = match configure_async_stream_socket(client) {
                        Ok(s) => s,
                        Err(err) => {
                            crate::daemon_log::write(
                                "ERROR",
                                &format!("af_unix configure async stream failed: {err}"),
                            );
                            continue;
                        }
                    };
                    let cb = on_conn.clone();
                    rt_handle.spawn(async move {
                        match tokio::net::TcpStream::from_std(std_stream) {
                            Ok(async_stream) => cb(async_stream),
                            Err(err) => {
                                crate::daemon_log::write(
                                    "ERROR",
                                    &format!("af_unix register Tokio IOCP failed: {err}"),
                                );
                            }
                        }
                    });
                }
                let raw = accept_listen.swap(INVALID_SOCKET, Ordering::AcqRel);
                if raw != INVALID_SOCKET {
                    unsafe { closesocket(raw) };
                }
            })
            .map_err(|e| {
                let raw = shared_listen.swap(INVALID_SOCKET, Ordering::AcqRel);
                if raw != INVALID_SOCKET {
                    unsafe { closesocket(raw) };
                }
                format!("启动 AF_UNIX accept 线程失败：{e}")
            })?;

        Ok(UnixListenerHandle {
            task: tokio::spawn(async {}),
            raw_listen_sock: shared_listen,
        })
    }

    pub async fn connect_unix_stream(path: &Path) -> io::Result<UnixIpcStream> {
        let path_owned = path.to_path_buf();
        let std_stream = tokio::task::spawn_blocking(move || -> io::Result<std::net::TcpStream> {
            let (addr, addr_len) = make_sockaddr(&path_owned)?;
            let sock = create_overlapped_unix_socket()?;
            let rc = unsafe { connect(sock, (&raw const addr).cast::<SOCKADDR>(), addr_len) };
            if rc == SOCKET_ERROR {
                let err = io::Error::last_os_error();
                unsafe { closesocket(sock) };
                return Err(err);
            }
            configure_async_stream_socket(sock)
        })
        .await
        .map_err(|e| io::Error::other(e.to_string()))??;
        tokio::net::TcpStream::from_std(std_stream)
    }
}

#[cfg(windows)]
pub use win::{bind_unix_listener, connect_unix_stream};
