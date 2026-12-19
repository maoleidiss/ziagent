package com.ziagent.mobile.receiver

import android.app.Notification
import android.app.NotificationManager
import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.ziagent.mobile.R
import com.ziagent.mobile.net.ZiNetBridge
import com.ziagent.mobile.service.ZiLinkService
import org.json.JSONObject

/**
 * 通知栏直接回复（RemoteInput）后台动作处理器：无需唤醒 FlutterEngine，通过 iroh RPC 直发 PC。
 */
class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != ACTION_QUICK_REPLY) return
        val results = RemoteInput.getResultsFromIntent(intent) ?: return
        val replyText = results.getCharSequence(KEY_REPLY_TEXT)?.toString()?.trim() ?: return
        val postId = intent.getStringExtra(EXTRA_POST_ID)?.trim() ?: return
        val notifId = intent.getIntExtra(EXTRA_NOTIF_ID, -1)
        if (replyText.isEmpty() || postId.isEmpty() || !ZiNetBridge.ensureInitialized(context)) return

        val pending = goAsync()
        Thread {
            try {
                val payload = JSONObject().put("text", replyText).toString()
                ZiNetBridge.nativeRpc(
                    "POST",
                    "/v1/personal/moments/$postId/replies",
                    "{}",
                    payload.toByteArray(Charsets.UTF_8),
                )
                if (notifId > 0) {
                    val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                    val ack = Notification.Builder(context, ZiLinkService.CH_REPLIES)
                        .setSmallIcon(R.mipmap.ic_launcher)
                        .setContentTitle("已发送回复")
                        .setContentText(replyText)
                        .setAutoCancel(true)
                        .build()
                    nm?.notify(notifId, ack)
                }
            } finally {
                pending.finish()
            }
        }.apply {
            name = "zi-notif-reply"
            isDaemon = true
            start()
        }
    }

    companion object {
        const val ACTION_QUICK_REPLY = "com.ziagent.mobile.ACTION_QUICK_REPLY"
        const val KEY_REPLY_TEXT = "key_reply_text"
        const val EXTRA_POST_ID = "post_id"
        const val EXTRA_NOTIF_ID = "notif_id"
    }
}
