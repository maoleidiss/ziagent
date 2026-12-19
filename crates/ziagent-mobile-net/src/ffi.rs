//! 跨端 C-ABI 单例接口：供 Flutter `dart:ffi` 与 `jni_android.rs` 共同驱动同一个进程内 `MobileNetClient`。

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::{Arc, OnceLock};

use serde_json::json;

use crate::{LinkConfig, MobileNetClient, MultiLinkConfig, RpcResponse};

pub(crate) struct MobileNetSingleton {
    rt: tokio::runtime::Runtime,
    client: Arc<MobileNetClient>,
}

static SINGLETON: OnceLock<MobileNetSingleton> = OnceLock::new();

pub(crate) fn singleton() -> &'static MobileNetSingleton {
    SINGLETON.get_or_init(|| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_stack_size(1024 * 1024)
            .thread_keep_alive(std::time::Duration::from_secs(10))
            .enable_all()
            .build()
            .expect("mobile-net tokio runtime");
        MobileNetSingleton {
            rt,
            client: Arc::new(MobileNetClient::new()),
        }
    })
}

pub(crate) fn configure_json(raw: &str) -> Result<(), String> {
    if let Some(csv) = raw.trim().strip_prefix("zi-phys-ips:") {
        ziagent_iroh_wire::set_platform_physical_ips_csv(csv);
        return Ok(());
    }
    if raw.trim() == "zi-forget-identity:" {
        crate::clear_mobile_identity_file();
        return Ok(());
    }
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("配置 JSON 无效：{e}"))?;
    let s = singleton();
    if val.get("hosts").is_some_and(serde_json::Value::is_array) {
        let multi: MultiLinkConfig =
            serde_json::from_value(val).map_err(|e| format!("多主机配置格式无效：{e}"))?;
        s.rt.block_on(s.client.configure_multi_and_start(multi))
    } else {
        let cfg: LinkConfig =
            serde_json::from_value(val).map_err(|e| format!("主机配置格式无效：{e}"))?;
        s.rt.block_on(s.client.configure_and_start(cfg))
    }
}

pub(crate) fn switch_host_sync(host_id: &str, session_id: Option<String>) -> Result<(), String> {
    let s = singleton();
    s.rt.block_on(s.client.switch_host(host_id, session_id))
}

pub(crate) fn disconnect_sync() {
    let s = singleton();
    s.rt.block_on(s.client.disconnect());
}

pub(crate) fn network_changed_sync() {
    let s = singleton();
    s.rt.block_on(s.client.network_changed());
}

pub(crate) fn pair_qr_sync(qr_json: &str, device_name: &str) -> String {
    let s = singleton();
    match s.rt.block_on(s.client.pair_with_qr(qr_json, device_name)) {
        Ok(res) => json!({ "ok": true, "result": res }).to_string(),
        Err(err) => json!({ "ok": false, "error": err }).to_string(),
    }
}

pub(crate) fn rpc_sync(
    host_id: Option<&str>,
    method: &str,
    path: &str,
    headers_json: &str,
    body: &[u8],
) -> RpcResponse {
    let headers: HashMap<String, String> = if headers_json.trim().is_empty() {
        HashMap::new()
    } else {
        serde_json::from_str(headers_json).unwrap_or_default()
    };
    let s = singleton();
    match s
        .rt
        .block_on(s.client.rpc_to_host(host_id, method, path, headers, body))
    {
        Ok(resp) => resp,
        Err(err) => RpcResponse {
            status: 0,
            content_type: "text/plain".into(),
            body: err.into_bytes(),
        },
    }
}

pub(crate) fn subscribe_session_sync(session_id: Option<String>) {
    let s = singleton();
    if let Some(raw) = session_id.as_deref()
        && raw.starts_with('{')
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(raw)
    {
        s.rt.block_on(s.client.apply_push_control(val));
        return;
    }
    s.rt.block_on(s.client.subscribe_session(session_id));
}

pub(crate) fn telemetry_json_sync() -> String {
    serde_json::to_string(&singleton().client.telemetry()).unwrap_or_else(|_| "{}".into())
}

pub(crate) fn poll_event_sync(slot: usize, timeout_ms: u64) -> Option<String> {
    singleton().client.poll_event(slot, timeout_ms)
}

pub(crate) fn poll_batch_sync(slot: usize, timeout_ms: u64, max_items: usize) -> Vec<String> {
    singleton().client.poll_batch(slot, timeout_ms, max_items)
}

pub(crate) fn set_ui_active_sync(active: bool) {
    singleton().client.set_ui_active(active);
}

unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        return "";
    }
    // SAFETY: Caller passes valid NUL-terminated UTF-8 C string or NULL.
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("")
}

fn into_c_string(s: String) -> *mut c_char {
    let clean = s.replace('\0', "");
    CString::new(clean)
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

/// # Safety
/// `config_json` must be NULL or a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_configure(config_json: *const c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { cstr_to_str(config_json) };
        if configure_json(raw).is_ok() { 0 } else { -1 }
    }))
    .unwrap_or(-1)
}

pub(crate) fn set_data_dir_sync(path: &str) {
    crate::set_mobile_data_dir(path);
}

/// # Safety
/// `path` must be NULL or a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_set_data_dir(path: *const c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { cstr_to_str(path) };
        set_data_dir_sync(raw);
        0
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn zi_net_disconnect() -> i32 {
    let _ = catch_unwind(AssertUnwindSafe(disconnect_sync));
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn zi_net_network_changed() -> i32 {
    let _ = catch_unwind(AssertUnwindSafe(network_changed_sync));
    0
}

/// # Safety
/// `qr_json` and `device_name` must be NULL or valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_pair_qr(
    qr_json: *const c_char,
    device_name: *const c_char,
) -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(|| {
        let qr = unsafe { cstr_to_str(qr_json) };
        let name = unsafe { cstr_to_str(device_name) };
        pair_qr_sync(qr, name)
    }))
    .unwrap_or_else(|_| json!({ "ok": false, "error": "底层网络初始化异常，请重试" }).to_string());
    into_c_string(out)
}

fn encode_rpc_response(resp: RpcResponse, out_len: *mut usize) -> *mut u8 {
    let ct_bytes = resp.content_type.as_bytes();
    let total = 6 + ct_bytes.len() + resp.body.len();
    let mut framed = Vec::with_capacity(total);
    framed.extend_from_slice(&resp.status.to_be_bytes());
    framed.extend_from_slice(&(ct_bytes.len() as u32).to_be_bytes());
    framed.extend_from_slice(ct_bytes);
    framed.extend_from_slice(&resp.body);
    let mut boxed = framed.into_boxed_slice();
    let ptr_out = boxed.as_mut_ptr();
    let len_out = boxed.len();
    std::mem::forget(boxed);
    if !out_len.is_null() {
        // SAFETY: Caller passed writable `out_len` pointer.
        unsafe { *out_len = len_out };
    }
    ptr_out
}

/// # Safety
/// `host_id` and `session_id` must be NULL or valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_switch_host(
    host_id: *const c_char,
    session_id: *const c_char,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let host = unsafe { cstr_to_str(host_id) }.trim();
        let raw_sid = unsafe { cstr_to_str(session_id) }.trim();
        let sid = if raw_sid.is_empty() {
            None
        } else {
            Some(raw_sid.to_owned())
        };
        if switch_host_sync(host, sid).is_ok() { 0 } else { -1 }
    }))
    .unwrap_or(-1)
}

/// # Safety
/// String and buffer pointers must follow the `zi_net_rpc_host` contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_rpc(
    method: *const c_char,
    path: *const c_char,
    headers_json: *const c_char,
    body_ptr: *const u8,
    body_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    unsafe {
        zi_net_rpc_host(
            ptr::null(),
            method,
            path,
            headers_json,
            body_ptr,
            body_len,
            out_len,
        )
    }
}

/// # Safety
/// C strings must be NULL or valid NUL-terminated UTF-8, `body_ptr` readable for `body_len` bytes when non-null, and `out_len` NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_rpc_host(
    host_id: *const c_char,
    method: *const c_char,
    path: *const c_char,
    headers_json: *const c_char,
    body_ptr: *const u8,
    body_len: usize,
    out_len: *mut usize,
) -> *mut u8 {
    let resp = catch_unwind(AssertUnwindSafe(|| {
        let h_id = unsafe { cstr_to_str(host_id) }.trim();
        let target = if h_id.is_empty() { None } else { Some(h_id) };
        let m = unsafe { cstr_to_str(method) };
        let p = unsafe { cstr_to_str(path) };
        let h = unsafe { cstr_to_str(headers_json) };
        let body = if body_ptr.is_null() || body_len == 0 {
            &[][..]
        } else {
            // SAFETY: Caller supplies readable slice of `body_len` bytes.
            unsafe { std::slice::from_raw_parts(body_ptr, body_len) }
        };
        rpc_sync(target, m, p, h, body)
    }))
    .unwrap_or_else(|_| RpcResponse {
        status: 0,
        content_type: "text/plain".into(),
        body: b"RPC panic".to_vec(),
    });
    encode_rpc_response(resp, out_len)
}

/// # Safety
/// `session_id` must be NULL or a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_subscribe_session(session_id: *const c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { cstr_to_str(session_id) }.trim();
        let sid = if raw.is_empty() {
            None
        } else {
            Some(raw.to_owned())
        };
        subscribe_session_sync(sid);
        0
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn zi_net_telemetry_json() -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(telemetry_json_sync)).unwrap_or_else(|_| "{}".into());
    into_c_string(out)
}

#[unsafe(no_mangle)]
pub extern "C" fn zi_net_poll_event(slot: u32, timeout_ms: u32) -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(|| {
        poll_event_sync(slot as usize, timeout_ms as u64)
    }))
    .ok()
    .flatten();
    match out {
        Some(ev) => into_c_string(ev),
        None => ptr::null_mut(),
    }
}

/// # Safety
/// `out_len` must be NULL or a writable pointer to `usize`.
/// Returned buffer contains `[u32_be len][utf8 bytes]...` and must be freed via `zi_net_free_bytes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_poll_batch(
    slot: u32,
    timeout_ms: u32,
    max_items: u32,
    out_len: *mut usize,
) -> *mut u8 {
    let items = catch_unwind(AssertUnwindSafe(|| {
        poll_batch_sync(slot as usize, timeout_ms as u64, max_items as usize)
    }))
    .unwrap_or_default();
    if items.is_empty() {
        if !out_len.is_null() {
            // SAFETY: Caller passed writable `out_len` pointer.
            unsafe { *out_len = 0 };
        }
        return ptr::null_mut();
    }
    let total: usize = items.iter().map(|s| 4 + s.len()).sum();
    let mut framed = Vec::with_capacity(total);
    for s in items {
        let b = s.as_bytes();
        framed.extend_from_slice(&(b.len() as u32).to_be_bytes());
        framed.extend_from_slice(b);
    }
    let mut boxed = framed.into_boxed_slice();
    let ptr_out = boxed.as_mut_ptr();
    let len_out = boxed.len();
    std::mem::forget(boxed);
    if !out_len.is_null() {
        // SAFETY: Caller passed writable `out_len` pointer.
        unsafe { *out_len = len_out };
    }
    ptr_out
}

#[unsafe(no_mangle)]
pub extern "C" fn zi_net_set_ui_active(active: i32) -> i32 {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        set_ui_active_sync(active != 0);
    }));
    0
}

/// # Safety
/// `ptr` must be NULL or have been returned by `CString::into_raw` from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_free_str(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` was created by `CString::into_raw`.
    unsafe {
        drop(CString::from_raw(ptr));
    }
}

/// # Safety
/// `ptr` and `len` must match a buffer returned by `zi_net_rpc` / `zi_net_rpc_host`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zi_net_free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    // SAFETY: `ptr` and `len` came from `Box<[u8]>` in `zi_net_rpc`.
    unsafe {
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(ptr, len)));
    }
}
