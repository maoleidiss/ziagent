package com.ziagent.mobile.receiver

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.ziagent.mobile.service.ZiLinkService
import com.ziagent.mobile.vault.CredentialVault

/**
 * 开机/系统解锁/应用覆盖更新自启接收器：仅当本地保管库存在已配对凭据时拉起轻量 ZiLinkService。
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val act = intent?.action ?: return
        if (act == Intent.ACTION_BOOT_COMPLETED ||
            act == Intent.ACTION_LOCKED_BOOT_COMPLETED ||
            act == Intent.ACTION_MY_PACKAGE_REPLACED
        ) {
            val creds = try {
                CredentialVault.load(context)
            } catch (_: Throwable) {
                null
            }
            if (!creds.isNullOrBlank()) {
                ZiLinkService.start(context, creds)
            }
        }
    }
}
