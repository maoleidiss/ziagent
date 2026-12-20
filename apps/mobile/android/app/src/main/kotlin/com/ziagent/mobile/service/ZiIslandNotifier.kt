package com.ziagent.mobile.service

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import com.ziagent.mobile.MainActivity
import com.ziagent.mobile.R
import org.json.JSONObject

/**
 * 小米澎湃 OS 超级岛端侧发送器：本地通知 extras 挂 miui.focus.param（模板2：
 * 大岛图文组件 + 文本组件，小岛图标组件），依据小米官方开发指南与 GitHub
 * 演示工程的已验证格式。非小米或系统不支持时返回 false 由调用方降级。
 */
object ZiIslandNotifier {
    const val NOTIF_ISLAND_ID = 3001
    private const val KEY = "miui.focus.param"
    private val flashHandler = Handler(Looper.getMainLooper())

    fun isXiaomi(): Boolean {
        val brand = ((Build.BRAND ?: "") + " " + (Build.MANUFACTURER ?: "")).lowercase()
        return brand.contains("xiaomi") || brand.contains("redmi") || brand.contains("poco")
    }

    /** 官方查询接口：1=OS1 焦点，2=OS2 焦点，3=OS3 超级岛。 */
    fun focusProtocol(ctx: Context): Int = try {
        Settings.System.getInt(ctx.contentResolver, "notification_focus_protocol", 0)
    } catch (_: Throwable) {
        0
    }

    /** 官方查询接口：应用焦点通知权限是否开启；查询失败时放行由系统裁决。 */
    fun hasFocusPermission(ctx: Context): Boolean = try {
        val extras = Bundle().apply { putString("package", ctx.packageName) }
        val bundle = ctx.contentResolver.call(
            Uri.parse("content://miui.statusbar.notification.public"),
            "canShowFocus",
            null,
            extras,
        )
        bundle?.getBoolean("canShowFocus", true) ?: true
    } catch (_: Throwable) {
        true
    }

    fun supported(ctx: Context): Boolean = isXiaomi() && focusProtocol(ctx) >= 3

    /**
     * mode: 1 任务中（常驻更新） 2 等待确认（高优展开） 3 结束闪现（短暂展开后下岛）。
     * 锁屏文案只给状态不给任务标题；点击直达对应会话。
     */
    fun show(
        ctx: Context,
        sessionId: String,
        mode: Int,
        title: String,
        content: String,
        sideText: String,
        firstFloat: Boolean,
    ): Boolean {
        if (!supported(ctx)) return false
        val shortTitle = title.take(12)
        val shortContent = content.take(28)
        val islandText = "$sideText：$shortTitle".take(20)
        val param = JSONObject().apply {
            put("protocol", 1)
            put("business", "ziagent_task")
            put("timeout", if (mode == 3) 2 else 720)
            put("updatable", true)
            put("reopen", "reopen")
            put("islandFirstFloat", firstFloat)
            put("enableFloat", mode != 1)
            put("filterWhenNoPermission", false)
            put("ticker", islandText)
            put(
                "aodTitle",
                when (mode) {
                    2 -> "等你确认"
                    3 -> "ZiAgent 任务已结束"
                    else -> "ZiAgent 任务中"
                },
            )
            put("param_island", JSONObject().apply {
                put("islandProperty", 1)
                put("islandTimeout", if (mode == 3) 8 else 3600)
                put("bigIslandArea", JSONObject().apply {
                    put("imageTextInfoLeft", JSONObject().apply {
                        put("type", 1)
                        put("picInfo", JSONObject().apply { put("type", 1) })
                        put("textInfo", JSONObject().apply {
                            put("title", shortTitle)
                            put("content", shortContent)
                            put("showHighlightColor", mode != 1)
                        })
                    })
                    put("textInfo", JSONObject().apply {
                        put("title", islandText)
                        put("useHighLight", false)
                    })
                })
                put("smallIslandArea", JSONObject().apply {
                    put("picInfo", JSONObject().apply { put("type", 1) })
                })
            })
            put("iconTextInfo", JSONObject().apply {
                put("title", shortTitle)
                put("content", shortContent)
            })
        }
        val json = JSONObject().put("param_v2", param).toString()
        if (json.toByteArray(Charsets.UTF_8).size > 3072) return false
        return try {
            val openIntent = Intent(ctx, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                putExtra("zi_tab", "sessions")
                if (sessionId.isNotBlank()) putExtra("zi_session_id", sessionId)
            }
            val pi = PendingIntent.getActivity(
                ctx,
                NOTIF_ISLAND_ID,
                openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            val n = Notification.Builder(ctx, ZiLinkService.CH_ISLAND)
                .setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle(shortTitle)
                .setContentText(shortContent)
                .setStyle(Notification.BigTextStyle().bigText(shortContent))
                .setOngoing(mode != 3)
                .setOnlyAlertOnce(true)
                .setAutoCancel(mode == 3)
                .setContentIntent(pi)
                .build()
            n.extras.putString(KEY, json)
            val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            nm?.notify(NOTIF_ISLAND_ID, n)
            if (mode == 3) {
                flashHandler.postDelayed({ cancel(ctx) }, 9000L)
            }
            true
        } catch (_: Throwable) {
            false
        }
    }

    fun cancel(ctx: Context) {
        try {
            val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            nm?.cancel(NOTIF_ISLAND_ID)
        } catch (_: Throwable) {
        }
    }
}
