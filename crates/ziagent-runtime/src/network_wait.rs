//! 断网挂起与网络恢复探测（支持进程级 Windows IP 接口变更秒级唤醒与 TCP 连通探针）。
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::Notify;

fn network_change_notify() -> &'static Arc<Notify> {
    static NOTIFY: LazyLock<Arc<Notify>> = LazyLock::new(|| {
        let notify = Arc::new(Notify::new());
        #[cfg(windows)]
        register_windows_net_notify(&notify);
        notify
    });
    &NOTIFY
}

#[cfg(windows)]
fn register_windows_net_notify(notify: &Arc<Notify>) {
    use core::ffi::c_void;
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn NotifyIpInterfaceChange(
            family: u16,
            callback: unsafe extern "system" fn(*const c_void, *const c_void, i32),
            caller_context: *const c_void,
            initial_notification: u8,
            handle: *mut isize,
        ) -> u32;
    }
    unsafe extern "system" fn on_change(ctx: *const c_void, _row: *const c_void, _kind: i32) {
        if !ctx.is_null() {
            // SAFETY: `ctx` 指向进程全局 `LazyLock<Arc<Notify>>` 的内部 `Notify`，永不释放。
            let n = unsafe { &*(ctx as *const Notify) };
            n.notify_waiters();
        }
    }
    let ptr: *const Notify = Arc::as_ptr(notify);
    let mut handle: isize = 0;
    // SAFETY: `AF_UNSPEC = 0`, 回调永不释放 `ptr` 指向的静态单例 `Notify`。
    unsafe {
        let _ = NotifyIpInterfaceChange(0, on_change, ptr.cast(), 0, &raw mut handle);
    }
}

pub(crate) fn parse_host_port(raw: &str, default_https: bool) -> Option<(String, u16, bool)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else if trimmed.contains("://") {
        return None;
    } else {
        (default_https, trimmed)
    };
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (h, tail) = inner.split_once(']')?;
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(if https { 443 } else { 80 });
        (h.to_owned(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>()
    {
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), if https { 443 } else { 80 })
    };
    if host.is_empty() {
        return None;
    }
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
    Some((host, port, is_loopback))
}

fn resolve_probe_target(base_url: Option<&str>) -> Option<(String, u16, bool)> {
    let target = parse_host_port(base_url?, true)?;
    if !target.2 {
        for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
            if let Ok(val) = std::env::var(key)
                && let Some(proxy) = parse_host_port(&val, false)
            {
                return Some(proxy);
            }
        }
    }
    Some(target)
}

async fn tcp_reachable(host: &str, port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect((host, port)),
        )
        .await,
        Ok(Ok(_))
    )
}

/// 在网络断开时挂起等待直到 OS 网卡恢复且目标/代理 TCP 可达（若无 URL 目标则仅按退避睡眠）。
pub(crate) async fn wait_until_probe_ready(base_url: Option<&str>, delay: Duration) {
    let notify = network_change_notify();
    let Some((host, port, is_loopback)) = resolve_probe_target(base_url) else {
        tokio::time::sleep(delay).await;
        return;
    };
    let wait_or_net_change = |dur: Duration| async move {
        tokio::select! {
            _ = tokio::time::sleep(dur) => false,
            _ = notify.notified() => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                true
            }
        }
    };
    // 对本地环回代理（如 http://127.0.0.1:<port>）保留退避窗口防止上游断网时紧循环；若 OS 网卡恢复则提前探测。
    let _ = wait_or_net_change(delay).await;
    if is_loopback && tcp_reachable(&host, port).await {
        return;
    }
    while !tcp_reachable(&host, port).await {
        let _ = wait_or_net_change(Duration::from_secs(10)).await;
    }
}
