package com.ziagent.mobile.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import com.ziagent.mobile.MainActivity
import com.ziagent.mobile.R
import com.ziagent.mobile.net.ZiNetBridge
import com.ziagent.mobile.receiver.NotificationActionReceiver
import com.ziagent.mobile.vault.CredentialVault
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * 极轻后台常驻服务（无 Headless FlutterEngine，仅 Kotlin + libziagent_net.so，后台内存 ~12–20 MB）：
 * - 维护 iroh 1.6 QUIC 长连接并监听网络切换；
 * - 独占消费 Rust Slot 0 事件队列，UI 退后台时直推原生通知与 RemoteInput 快速回复。
 */
class ZiLinkService : Service() {
    private val running = AtomicBoolean(false)
    private var pollThread: Thread? = null
    private var netCallback: ConnectivityManager.NetworkCallback? = null
    private var physicalNetCallback: ConnectivityManager.NetworkCallback? = null
    private val netExecutor = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
        Thread(r, "zi-net-evt").apply { isDaemon = true }
    }
    private val networkHandler = Handler(Looper.getMainLooper())
    private val notifyNetwork = Runnable {
        if (running.get() && ZiNetBridge.isLoaded) {
            netExecutor.execute { ZiNetBridge.nativeNetworkChanged() }
        }
    }
    @Volatile
    private var lastConfiguredJson: String? = null
    private var cpuWakeLock: PowerManager.WakeLock? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    @Volatile
    private var screenOn = true
    private var screenReceiver: BroadcastReceiver? = null
    private var lastStatusPathType: String = ""
    private var lastStatusLabel: String = ""
    private var lastStatusNotifMs: Long = 0L
    private val islandSignatures = ConcurrentHashMap<String, String>()
    private val islandTitles = ConcurrentHashMap<String, String>()
    private val busySessions = ConcurrentHashMap<String, Boolean>()
    @Volatile private var islandOwner = ""
    @Volatile private var islandMode = 0 // 1 任务中 2 等待确认

    override fun onCreate() {
        super.onCreate()
        if (ZiNetBridge.ensureInitialized(applicationContext)) {
            ZiNetBridge.nativeSetUiActive(uiForeground.get())
        }
        ensureChannels(this)
        registerScreenReceiver()
    }

    /**
     * 熄屏保活对账：Doze 下 CPU 休眠会让 QUIC keepalive（10s）与应用层 Ping 无法发出，
     * NAT 映射随之过期，回前台即重连风暴。熄屏且服务运行时持有带超时的 PARTIAL_WAKE_LOCK，
     * 亮屏立即释放。与 OpenUU 安卓端的 screen-off WakeLock 模式一致。
     */
    private fun registerScreenReceiver() {
        if (screenReceiver != null) return
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
        screenOn = pm?.isInteractive ?: true
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                when (intent?.action) {
                    Intent.ACTION_SCREEN_OFF -> {
                        screenOn = false
                        reconcileWakeLock()
                    }
                    Intent.ACTION_SCREEN_ON -> {
                        screenOn = true
                        releaseWakeLock()
                    }
                }
            }
        }
        screenReceiver = receiver
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_SCREEN_ON)
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                registerReceiver(receiver, filter, RECEIVER_NOT_EXPORTED)
            } else {
                @Suppress("UnspecifiedRegisterReceiverFlag")
                registerReceiver(receiver, filter)
            }
        } catch (_: Throwable) {}
    }

    private fun reconcileWakeLock() {
        if (screenOn || !running.get()) {
            releaseWakeLock()
            return
        }
        try {
            val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
            var wl = cpuWakeLock
            if (wl == null) {
                wl = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "ziagent:link-screen-off")
                wl.setReferenceCounted(false)
                cpuWakeLock = wl
            }
            if (!wl.isHeld) wl.acquire(WAKE_LOCK_TIMEOUT_MS)
        } catch (_: Throwable) {}
    }

    private fun releaseWakeLock() {
        try {
            cpuWakeLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {}
    }

    /**
     * 局域网广播/组播接收锁：Android Wi-Fi 固件默认过滤 UDP 广播与组播包（尤其息屏或国产 ROM 省电态），
     * 持有 MulticastLock 后手机端 `ZI_LAN_BEACON_PORT` 可稳定收到 PC 局域网直连信标。
     */
    private fun acquireMulticastLock() {
        try {
            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager ?: return
            var ml = multicastLock
            if (ml == null) {
                ml = wm.createMulticastLock("ziagent:lan-beacon")
                ml.setReferenceCounted(false)
                multicastLock = ml
            }
            if (!ml.isHeld) ml.acquire()
        } catch (_: Throwable) {}
    }

    private fun releaseMulticastLock() {
        try {
            multicastLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {}
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelfCleanly()
            return START_NOT_STICKY
        }

        val configJson = intent?.getStringExtra(EXTRA_CONFIG_JSON) ?: CredentialVault.load(this)
        if (running.get() && configJson == lastConfiguredJson) return START_STICKY
        ZiNetBridge.ensureInitialized(applicationContext)
        serviceAlive.set(true)
        val notif = buildStatusNotification("正在维持与 PC 工作站的加密连接")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_STATUS_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIF_STATUS_ID, notif)
        }

        if (!configJson.isNullOrBlank() && ZiNetBridge.isLoaded && configJson != lastConfiguredJson) {
            lastConfiguredJson = configJson
            netExecutor.execute {
                if (ZiNetBridge.nativeConfigure(configJson) != 0 && lastConfiguredJson == configJson) {
                    lastConfiguredJson = null
                }
            }
        }

        acquireMulticastLock()
        registerNetworkObserver()
        startEventLoop()
        return START_STICKY
    }

    private fun stopSelfCleanly() {
        running.set(false)
        serviceAlive.set(false)
        lastConfiguredJson = null
        releaseWakeLock()
        releaseMulticastLock()
        unregisterNetworkObserver()
        if (ZiNetBridge.isLoaded) {
            ZiNetBridge.nativeDisconnect()
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun notifyNetworkChangedDebounced() {
        // 合并 lost → available → addresses，待新链路就绪再刷新一次。
        networkHandler.removeCallbacks(notifyNetwork)
        networkHandler.postDelayed(notifyNetwork, 850L)
    }

    private fun registerNetworkObserver() {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        if (netCallback == null) {
            val cb = object : ConnectivityManager.NetworkCallback() {
                private var hasBaseline = false
                private var lastNetHandle: Long = -1L
                private var lastCapsMask: Int = -1

                private fun capabilityMask(caps: NetworkCapabilities): Int {
                    var m = 0
                    if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) m = m or 1
                    if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) m = m or 2
                    if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) m = m or 4
                    if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) m = m or 8
                    return m
                }

                override fun onAvailable(network: Network) {
                    val handle = network.networkHandle
                    if (!hasBaseline) {
                        hasBaseline = true
                        lastNetHandle = handle
                        return
                    }
                    if (handle != lastNetHandle) {
                        lastNetHandle = handle
                        lastCapsMask = -1
                        notifyNetworkChangedDebounced()
                    }
                }

                override fun onLost(network: Network) {
                    if (hasBaseline && network.networkHandle == lastNetHandle) {
                        lastNetHandle = -1L
                        lastCapsMask = -1
                        notifyNetworkChangedDebounced()
                    }
                }

                override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                    val handle = network.networkHandle
                    val mask = capabilityMask(caps)
                    if (!hasBaseline || (handle == lastNetHandle && lastCapsMask == -1)) {
                        hasBaseline = true
                        lastNetHandle = handle
                        lastCapsMask = mask
                        return
                    }
                    if (handle != lastNetHandle || mask != lastCapsMask) {
                        lastNetHandle = handle
                        lastCapsMask = mask
                        notifyNetworkChangedDebounced()
                    }
                }
            }
            netCallback = cb
            try {
                cm.registerDefaultNetworkCallback(cb)
            } catch (_: Throwable) {}
        }

        if (physicalNetCallback == null) {
            val regAtMs = System.currentTimeMillis()
            val physMap = ConcurrentHashMap<Long, String>()
            val physCb = object : ConnectivityManager.NetworkCallback() {
                private fun ready(): Boolean = (System.currentTimeMillis() - regAtMs) > 500L

                override fun onAvailable(network: Network) {
                    val h = network.networkHandle
                    val prev = physMap.putIfAbsent(h, "")
                    if (prev == null && ready()) {
                        notifyNetworkChangedDebounced()
                    }
                }

                private fun pushPhysicalIpsToNative() {
                    if (!ZiNetBridge.isLoaded) return
                    val merged = physMap.values
                        .filter { it.isNotBlank() }
                        .joinToString(",")
                    netExecutor.execute {
                        try {
                            ZiNetBridge.nativeConfigure("zi-phys-ips:$merged")
                        } catch (_: Throwable) {}
                    }
                }

                override fun onLost(network: Network) {
                    if (physMap.remove(network.networkHandle) != null) {
                        pushPhysicalIpsToNative()
                        if (ready()) {
                            notifyNetworkChangedDebounced()
                        }
                    }
                }

                override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) {
                    val h = network.networkHandle
                    val addrs = lp.linkAddresses
                        .mapNotNull { it.address?.hostAddress }
                        .sorted()
                        .joinToString(",")
                    val prev = physMap.put(h, addrs)
                    if (prev != addrs) {
                        pushPhysicalIpsToNative()
                        if (prev != null && ready()) {
                            notifyNetworkChangedDebounced()
                        }
                    }
                }
            }
            physicalNetCallback = physCb
            try {
                val req = NetworkRequest.Builder()
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    .build()
                cm.registerNetworkCallback(req, physCb)
            } catch (_: Throwable) {}
        }
    }

    private fun unregisterNetworkObserver() {
        networkHandler.removeCallbacks(notifyNetwork)
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        netCallback?.let { cb ->
            netCallback = null
            try { cm.unregisterNetworkCallback(cb) } catch (_: Throwable) {}
        }
        physicalNetCallback?.let { cb ->
            physicalNetCallback = null
            try { cm.unregisterNetworkCallback(cb) } catch (_: Throwable) {}
        }
    }

    private fun startEventLoop() {
        if (!running.compareAndSet(false, true)) return
        val t = Thread {
            while (running.get()) {
                if (!ZiNetBridge.isLoaded) {
                    Thread.sleep(3000)
                    continue
                }
                val raw = try {
                    ZiNetBridge.nativePollEvent(0, 5000)
                } catch (_: Throwable) {
                    null
                } ?: continue
                handleSlot0Frame(raw)
            }
        }
        t.name = "zi-net-notify"
        t.isDaemon = true
        pollThread = t
        t.start()
        reconcileWakeLock()
    }

    private fun handleSlot0Frame(raw: String) {
        val obj = try {
            JSONObject(raw)
        } catch (_: Throwable) {
            return
        }
        when (obj.optString("type")) {
            "telemetry" -> {
                val t = obj.optJSONObject("telemetry") ?: return
                val host = t.optString("host_name").ifBlank { "PC 工作站" }
                val pathType = t.optString("path_type")
                val rtt = if (t.isNull("rtt_ms")) "" else " · ${t.optInt("rtt_ms")} ms"
                val jitter = t.optInt("jitter_ms", 0)
                val rttText = if (jitter > 0 && rtt.isNotEmpty()) "$rtt ±$jitter" else rtt
                val label = when (pathType) {
                    "lan" -> "$host · 局域网直连$rttText"
                    "direct" -> "$host · 跨网直连$rttText"
                    "relay" -> "$host · 直连加密保活$rttText"
                    else -> "$host · 自动重连中"
                }
                val now = System.currentTimeMillis()
                val pathChanged = pathType != lastStatusPathType
                val textChanged = label != lastStatusLabel
                if (pathChanged || (textChanged && (now - lastStatusNotifMs) >= 15_000L)) {
                    lastStatusPathType = pathType
                    lastStatusLabel = label
                    lastStatusNotifMs = now
                    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                    nm?.notify(NOTIF_STATUS_ID, buildStatusNotification(label))
                }
            }
            "personal_event" -> {
                if (uiForeground.get()) return
                val ev = obj.optJSONObject("event") ?: return
                when (ev.optString("kind")) {
                    "moment_replied" -> {
                        val postId = ev.optString("post_id")
                        val rep = ev.optJSONObject("reply") ?: return
                        val author = rep.optString("author_name").ifBlank { "个人智能" }
                        val text = rep.optString("text")
                        if (rep.optString("author_kind") == "ai" && text.isNotBlank()) {
                            postMomentReplyNotification(postId, author, text)
                        }
                    }
                    "delegation_updated" -> {
                        val rec = ev.optJSONObject("delegation") ?: return
                        val status = rec.optString("status")
                        if (status == "done" || status == "failed") {
                            val title = rec.optString("title").ifBlank { "后台委派任务" }
                            val bot = rec.optString("bot_display_name").ifBlank { "Bot" }
                            val body = rec.optString("summary").ifBlank {
                                if (status == "done") "$bot 已完成任务" else "$bot 执行中断"
                            }
                            val shown = ZiIslandNotifier.show(
                                this, "", 3, "[$bot] $title", body,
                                if (status == "done") "已完成" else "已失败", true,
                            )
                            if (!shown) {
                                postSimpleNotification(
                                    CH_DELEGATIONS,
                                    "[$bot] $title",
                                    body,
                                    tab = "bot",
                                )
                            }
                        }
                    }
                }
            }
            "session" -> {
                val view = obj.optJSONObject("view") ?: return
                if (uiForeground.get()) { clearIsland(); return }
                handleSessionSignal(obj.optString("session_id"), view)
            }
            "delta" -> {
                val delta = obj.optJSONObject("delta") ?: return
                if (uiForeground.get()) { clearIsland(); return }
                handleSessionSignal(obj.optString("session_id"), delta)
            }
        }
    }

    private fun clearIsland() {
        if (islandOwner.isBlank() && islandMode == 0) return
        islandOwner = ""
        islandMode = 0
        islandSignatures.clear()
        ZiIslandNotifier.cancel(this)
    }

    /**
     * 超级岛触发状态机（小米端侧渲染见 ZiIslandNotifier）：
     * 等待确认 > 任务进行中；任务结束闪一次后下岛；回前台立即清岛；
     * 纯连接遥测与流式增量永不触发，任务中只按分钟桶节流更新。
     */
    private fun handleSessionSignal(sessionId: String, node: JSONObject) {
        if (sessionId.isBlank()) return
        val busy = if (node.has("busy")) node.optBoolean("busy") else null
        val wasBusy = busySessions[sessionId] == true
        if (busy != null) busySessions[sessionId] = busy
        val freshTitle = node.optString("task_title").ifBlank { node.optString("session_title") }
        if (freshTitle.isNotBlank()) islandTitles[sessionId] = freshTitle
        val title = islandTitles[sessionId] ?: "桌面任务"
        val elapsed = node.optInt("task_elapsed_secs", 0)
        val elapsedText = when {
            elapsed < 60 -> "刚刚开始"
            elapsed < 3600 -> "已跑 ${elapsed / 60} 分钟"
            else -> "已跑 ${elapsed / 3600} 小时"
        }
        val pending = node.optJSONObject("pending_question")
        if (pending != null) {
            val qText = pending.optJSONObject("question")?.optString("question").orEmpty()
            if (qText.isBlank()) return
            val sig = "w|" + qText.hashCode()
            val first = islandOwner != sessionId || islandSignatures[sessionId] != sig
            islandOwner = sessionId; islandMode = 2; islandSignatures[sessionId] = sig
            val shown = ZiIslandNotifier.show(this, sessionId, 2, title, qText, "等你确认", first)
            if (!shown && first) {
                postSimpleNotification(CH_AGENT, "PC 会话等待你的确认", qText, tab = "sessions", sessionId = sessionId)
            }
            return
        }
        if (busy == true) {
            if (islandMode == 2 && islandOwner.isNotBlank() && islandOwner != sessionId) return
            if (islandMode == 2 && islandOwner == sessionId) { islandMode = 0; islandOwner = "" }
            val sig = "r|" + elapsed / 60
            if (islandOwner == sessionId && islandMode == 1 && islandSignatures[sessionId] == sig) return
            val first = islandOwner != sessionId || islandMode != 1
            val activity = node.optJSONObject("activity")?.optString("label").orEmpty()
            islandOwner = sessionId; islandMode = 1; islandSignatures[sessionId] = sig
            ZiIslandNotifier.show(this, sessionId, 1, title, activity.ifBlank { elapsedText }, "任务中", first)
            return
        }
        if (busy == false && islandOwner == sessionId) {
            islandOwner = ""; islandMode = 0; islandSignatures.remove(sessionId)
            if (wasBusy) {
                ZiIslandNotifier.show(this, sessionId, 3, title, elapsedText, "已完成", true)
            } else {
                ZiIslandNotifier.cancel(this)
            }
        }
    }

    private fun buildStatusNotification(text: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pi = PendingIntent.getActivity(
            this,
            100,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CH_STATUS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("ZiAgent Mobile 已连接")
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(pi)
            .build()
    }

    private fun postMomentReplyNotification(postId: String, author: String, text: String) {
        val notifId = notifSeq.incrementAndGet()
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra("zi_tab", "moments")
            putExtra("zi_moment_id", postId)
        }
        val openPi = PendingIntent.getActivity(
            this,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val remoteInput = RemoteInput.Builder(NotificationActionReceiver.KEY_REPLY_TEXT)
            .setLabel("回复 $author…")
            .build()
        val replyIntent = Intent(this, NotificationActionReceiver::class.java).apply {
            action = NotificationActionReceiver.ACTION_QUICK_REPLY
            putExtra(NotificationActionReceiver.EXTRA_POST_ID, postId)
            putExtra(NotificationActionReceiver.EXTRA_NOTIF_ID, notifId)
        }
        val replyFlags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }
        val replyPi = PendingIntent.getBroadcast(this, notifId, replyIntent, replyFlags)
        val replyAction = Notification.Action.Builder(
            R.mipmap.ic_launcher,
            "直接回复",
            replyPi,
        ).addRemoteInput(remoteInput).build()

        val n = Notification.Builder(this, CH_REPLIES)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("$author 评论了你的动态")
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .setContentIntent(openPi)
            .addAction(replyAction)
            .build()
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
        nm?.notify(notifId, n)
    }

    private fun postSimpleNotification(
        channelId: String,
        title: String,
        body: String,
        tab: String,
        sessionId: String? = null,
    ) {
        val notifId = notifSeq.incrementAndGet()
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra("zi_tab", tab)
            if (!sessionId.isNullOrBlank()) putExtra("zi_session_id", sessionId)
        }
        val pi = PendingIntent.getActivity(
            this,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val n = Notification.Builder(this, channelId)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setAutoCancel(true)
            .setContentIntent(pi)
            .build()
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
        nm?.notify(notifId, n)
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        running.set(false)
        serviceAlive.set(false)
        lastConfiguredJson = null
        releaseWakeLock()
        releaseMulticastLock()
        screenReceiver?.let {
            try { unregisterReceiver(it) } catch (_: Throwable) {}
            screenReceiver = null
        }
        unregisterNetworkObserver()
        netExecutor.shutdownNow()
        super.onDestroy()
    }

    /**
     * Android 15+（API 35）dataSync 前台服务运行时配额到期回调：先优雅停服
     * （释放 WakeLock/原生连接并保留配置于 CredentialVault），延迟 1.5s 后尝试重启；
     * 若系统因后台启动限制拒绝，前台 UI 恢复时由 MainActivity.onResume 再次拉起。
     */
    override fun onTimeout(startId: Int, fgsType: Int) {
        try {
            stopSelfCleanly()
            Handler(Looper.getMainLooper()).postDelayed({
                if (!serviceAlive.get()) CredentialVault.load(this)?.let { start(this, it) }
            }, 1500L)
        } catch (_: Throwable) {}
        try { super.onTimeout(startId, fgsType) } catch (_: Throwable) {}
    }

    companion object {
        const val EXTRA_CONFIG_JSON = "config_json"
        const val ACTION_STOP = "com.ziagent.mobile.ACTION_STOP_LINK"
        const val CH_STATUS = "zi_link_status"
        const val CH_REPLIES = "zi_companion_replies"
        const val CH_DELEGATIONS = "zi_task_delegations"
        const val CH_AGENT = "zi_agent_progress"
        const val CH_ISLAND = "zi_island_task"
        private const val NOTIF_STATUS_ID = 1001
        private const val WAKE_LOCK_TIMEOUT_MS = 10 * 60 * 1000L
        private val notifSeq = AtomicInteger(2000)
        val uiForeground = AtomicBoolean(false)
        val serviceAlive = AtomicBoolean(false)

        fun ensureChannels(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                ?: return
            nm.createNotificationChannels(
                listOf(
                    NotificationChannel(CH_STATUS, "加密长连接保活", NotificationManager.IMPORTANCE_MIN),
                    NotificationChannel(CH_REPLIES, "个人智能动态回复", NotificationManager.IMPORTANCE_HIGH),
                    NotificationChannel(CH_DELEGATIONS, "后台委派与 Bot 进展", NotificationManager.IMPORTANCE_DEFAULT),
                    NotificationChannel(CH_AGENT, "桌面会话与交互确认", NotificationManager.IMPORTANCE_DEFAULT),
                    NotificationChannel(CH_ISLAND, "桌面任务灵动岛", NotificationManager.IMPORTANCE_HIGH),
                ),
            )
        }

        fun start(context: Context, configJson: String? = null) {
            val intent = Intent(context, ZiLinkService::class.java).apply {
                if (!configJson.isNullOrBlank()) putExtra(EXTRA_CONFIG_JSON, configJson)
            }
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (_: Throwable) {
                // Android 15–17 未授予电池白名单时 BOOT_COMPLETED 启动前台服务可能受限，静默跳过等下次拉起
            }
        }

        fun stop(context: Context) {
            val intent = Intent(context, ZiLinkService::class.java).apply {
                action = ACTION_STOP
            }
            context.startService(intent)
        }
    }
}
