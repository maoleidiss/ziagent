//! Android JNI 桥接（仅 `target_os = "android"` 编译）：供 Kotlin `ZiLinkService` 在无 FlutterEngine 时后台保活与发原生通知。
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::{Once, OnceLock};

use jni_sys::{
    JNI_VERSION_1_6, JNIEnv, JavaVM, jboolean, jbyteArray, jclass, jint, jobject, jsize, jstring,
};

use crate::ffi;

static JAVA_VM_PTR: OnceLock<usize> = OnceLock::new();
static ANDROID_CTX_ONCE: Once = Once::new();

/// JVM 加载 `libziagent_net.so` 时自动记录 `JavaVM` 指针。
#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(vm: *mut JavaVM, _reserved: *mut c_void) -> jint {
    if !vm.is_null() {
        let _ = JAVA_VM_PTR.set(vm as usize);
    }
    JNI_VERSION_1_6
}

/// 幂等注入进程级 `JavaVM` 与 `ApplicationContext`（供 `iroh::dns`、`n0-dns-resolver` 与 `netdev` 读取系统 DNS/网卡）。
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeInitContext(
    env: *mut JNIEnv,
    _cls: jclass,
    app_context: jobject,
) -> jint {
    if env.is_null() || app_context.is_null() {
        return -1;
    }
    let res = catch_unwind(AssertUnwindSafe(|| {
        let mut vm: *mut JavaVM = ptr::null_mut();
        // SAFETY: Valid JNIEnv passed from ART.
        let rc = unsafe { ((**env).v1_1.GetJavaVM)(env, &mut vm) };
        if rc != 0 || vm.is_null() {
            if let Some(cached) = JAVA_VM_PTR.get() {
                vm = *cached as *mut JavaVM;
            }
        } else {
            let _ = JAVA_VM_PTR.set(vm as usize);
        }
        if vm.is_null() {
            return -1;
        }
        ANDROID_CTX_ONCE.call_once(|| unsafe {
            let global_ctx = ((**env).v1_1.NewGlobalRef)(env, app_context);
            if !global_ctx.is_null() {
                // Intentional process-lifetime global ref required by `ndk-context` / `iroh::dns`.
                iroh::dns::install_android_jni_context(
                    vm as *mut c_void,
                    global_ctx as *mut c_void,
                );
            }
        });
        0
    }));
    res.unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeSetDataDir(
    env: *mut JNIEnv,
    _cls: jclass,
    path: jstring,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { read_jstring(env, path) };
        ffi::set_data_dir_sync(&raw);
        0
    }))
    .unwrap_or(-1)
}

unsafe fn read_jstring(env: *mut JNIEnv, s: jstring) -> String {
    if env.is_null() || s.is_null() {
        return String::new();
    }
    // SAFETY: Valid JNIEnv and non-null jstring from JVM call.
    unsafe {
        let get = (**env).v1_1.GetStringUTFChars;
        let rel = (**env).v1_1.ReleaseStringUTFChars;
        let cptr = get(env, s, ptr::null_mut());
        if cptr.is_null() {
            return String::new();
        }
        let out = CStr::from_ptr(cptr).to_string_lossy().into_owned();
        rel(env, s, cptr);
        out
    }
}

unsafe fn make_jstring(env: *mut JNIEnv, text: &str) -> jstring {
    if env.is_null() {
        return ptr::null_mut();
    }
    let clean = text.replace('\0', "");
    let Ok(cs) = CString::new(clean) else {
        return ptr::null_mut();
    };
    // SAFETY: Valid JNIEnv and NUL-terminated UTF-8 string.
    unsafe { ((**env).v1_1.NewStringUTF)(env, cs.as_ptr() as *const c_char) }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeConfigure(
    env: *mut JNIEnv,
    _cls: jclass,
    config_json: jstring,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { read_jstring(env, config_json) };
        if ffi::configure_json(&raw).is_ok() {
            0
        } else {
            -1
        }
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeDisconnect(
    _env: *mut JNIEnv,
    _cls: jclass,
) {
    let _ = catch_unwind(AssertUnwindSafe(ffi::disconnect_sync));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeNetworkChanged(
    _env: *mut JNIEnv,
    _cls: jclass,
) {
    let _ = catch_unwind(AssertUnwindSafe(ffi::network_changed_sync));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeSetUiActive(
    _env: *mut JNIEnv,
    _cls: jclass,
    active: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        ffi::set_ui_active_sync(active);
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeTelemetryJson(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    let out = catch_unwind(AssertUnwindSafe(ffi::telemetry_json_sync))
        .unwrap_or_else(|_| "{}".to_owned());
    unsafe { make_jstring(env, &out) }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativePollEvent(
    env: *mut JNIEnv,
    _cls: jclass,
    slot: jint,
    timeout_ms: jint,
) -> jstring {
    let s = slot.max(0) as usize;
    let ms = timeout_ms.max(0) as u64;
    let ev = catch_unwind(AssertUnwindSafe(|| ffi::poll_event_sync(s, ms)))
        .ok()
        .flatten();
    match ev {
        Some(ev) => unsafe { make_jstring(env, &ev) },
        None => ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ziagent_mobile_net_ZiNetBridge_nativeRpc(
    env: *mut JNIEnv,
    _cls: jclass,
    method: jstring,
    path: jstring,
    headers_json: jstring,
    body_arr: jbyteArray,
) -> jbyteArray {
    if env.is_null() {
        return ptr::null_mut();
    }
    let resp = catch_unwind(AssertUnwindSafe(|| {
        let m = unsafe { read_jstring(env, method) };
        let p = unsafe { read_jstring(env, path) };
        let h = unsafe { read_jstring(env, headers_json) };
        let body = unsafe {
            if body_arr.is_null() {
                Vec::new()
            } else {
                let len = ((**env).v1_1.GetArrayLength)(env, body_arr as _);
                if len <= 0 {
                    Vec::new()
                } else {
                    let ptr_b = ((**env).v1_1.GetByteArrayElements)(env, body_arr, ptr::null_mut());
                    if ptr_b.is_null() {
                        Vec::new()
                    } else {
                        let slice = std::slice::from_raw_parts(ptr_b as *const u8, len as usize);
                        let copied = slice.to_vec();
                        ((**env).v1_1.ReleaseByteArrayElements)(env, body_arr, ptr_b, 2); // JNI_ABORT
                        copied
                    }
                }
            }
        };
        ffi::rpc_sync(None, &m, &p, &h, &body)
    }))
    .unwrap_or_else(|_| crate::RpcResponse {
        status: 0,
        content_type: "text/plain".into(),
        body: b"JNI panic".to_vec(),
    });
    let ct = resp.content_type.as_bytes();
    let mut framed = Vec::with_capacity(6 + ct.len() + resp.body.len());
    framed.extend_from_slice(&resp.status.to_be_bytes());
    framed.extend_from_slice(&(ct.len() as u32).to_be_bytes());
    framed.extend_from_slice(ct);
    framed.extend_from_slice(&resp.body);
    unsafe {
        let arr = ((**env).v1_1.NewByteArray)(env, framed.len() as jsize);
        if arr.is_null() {
            return ptr::null_mut();
        }
        ((**env).v1_1.SetByteArrayRegion)(
            env,
            arr,
            0,
            framed.len() as jsize,
            framed.as_ptr() as *const i8,
        );
        arr
    }
}
