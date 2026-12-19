package com.ziagent.mobile.net

import android.content.Context

/**
 * 单栈 `iroh 1.6` QUIC Rust 库 (`libziagent_net.so`) JNI 桥接。
 * 与 `crates/ziagent-mobile-net/src/jni_android.rs` 签名严格一一对应。
 */
object ZiNetBridge {
    @Volatile
    var isLoaded: Boolean = false
        private set

    @Volatile
    private var contextInitialized: Boolean = false

    init {
        try {
            System.loadLibrary("ziagent_net")
            isLoaded = true
        } catch (_: UnsatisfiedLinkError) {
            isLoaded = false
        }
    }

    @Synchronized
    fun ensureInitialized(context: Context): Boolean {
        if (!isLoaded) return false
        if (contextInitialized) return true
        return try {
            val appCtx = context.applicationContext ?: context
            if (nativeInitContext(appCtx) == 0) {
                try { nativeSetDataDir(appCtx.filesDir.absolutePath) } catch (_: Throwable) {}
                contextInitialized = true
                true
            } else {
                false
            }
        } catch (_: Throwable) {
            false
        }
    }

    @JvmStatic
    external fun nativeInitContext(appContext: Context): Int

    @JvmStatic
    external fun nativeSetDataDir(path: String): Int

    @JvmStatic
    external fun nativeConfigure(configJson: String): Int

    @JvmStatic
    external fun nativeDisconnect()

    @JvmStatic
    external fun nativeNetworkChanged()

    @JvmStatic
    external fun nativeSetUiActive(active: Boolean)

    @JvmStatic
    external fun nativeTelemetryJson(): String

    @JvmStatic
    external fun nativePollEvent(slot: Int, timeoutMs: Int): String?

    @JvmStatic
    external fun nativeRpc(
        method: String,
        path: String,
        headersJson: String,
        body: ByteArray?,
    ): ByteArray?
}
