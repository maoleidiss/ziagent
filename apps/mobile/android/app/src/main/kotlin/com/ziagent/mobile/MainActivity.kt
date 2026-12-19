package com.ziagent.mobile

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import androidx.core.content.FileProvider
import com.ziagent.mobile.net.ZiNetBridge
import com.ziagent.mobile.service.ZiLinkService
import com.ziagent.mobile.vault.CredentialVault
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileOutputStream
import kotlin.math.abs

class MainActivity : FlutterActivity() {
    companion object {
        private const val REQ_NOTIF_PERMISSION = 1001
        private const val REQ_CAMERA_PERMISSION = 1002
        private const val REQ_CAPTURE_CAMERA_PERMISSION = 1003
        private const val REQ_QR_SCAN = 2001
        private const val REQ_PHOTO_CAPTURE = 2002
        private const val REQ_PICK_MEDIA = 2003
        private const val PREF_CAM = "zi_cam_state"
    }

    private var pendingAction: Map<String, Any?>? = null
    private var shellChannel: MethodChannel? = null
    private var pendingQrResult: MethodChannel.Result? = null
    private var pendingMediaResult: MethodChannel.Result? = null
    private var pendingCameraPath: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        ZiNetBridge.ensureInitialized(applicationContext)
        super.onCreate(savedInstanceState)
        pendingCameraPath = savedInstanceState?.getString("zi_cam_path")
            ?: getSharedPreferences(PREF_CAM, MODE_PRIVATE).getString("pending_path", null)
        applyMax90HzDisplayMode()
        captureLaunchIntent(intent)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIF_PERMISSION)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        pendingCameraPath?.let { outState.putString("zi_cam_path", it) }
        super.onSaveInstanceState(outState)
    }

    override fun onResume() {
        super.onResume()
        applyMax90HzDisplayMode()
        if (!ZiLinkService.serviceAlive.get()) {
            val cfg = CredentialVault.load(this)
            if (!cfg.isNullOrBlank()) {
                ZiLinkService.start(this, cfg)
            }
        }
    }

    override fun onDestroy() {
        pendingQrResult = null
        pendingMediaResult = null
        ZiLinkService.uiForeground.set(false)
        if (ZiNetBridge.isLoaded) {
            ZiNetBridge.nativeSetUiActive(false)
        }
        super.onDestroy()
    }

    private fun applyMax90HzDisplayMode() {
        val w = window ?: return
        val attrs = w.attributes ?: return
        var changed = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val curDisplay = display
            val curMode = curDisplay?.mode
            if (curDisplay != null && curMode != null) {
                val mode90 = curDisplay.supportedModes
                    .filter {
                        it.physicalWidth == curMode.physicalWidth &&
                            it.physicalHeight == curMode.physicalHeight &&
                            it.refreshRate in 85.0f..92.5f
                    }
                    .minByOrNull { abs(it.refreshRate - 90.0f) }
                if (mode90 != null && attrs.preferredDisplayModeId != mode90.modeId) {
                    attrs.preferredDisplayModeId = mode90.modeId
                    changed = true
                }
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && attrs.preferredRefreshRate != 90.0f) {
            attrs.preferredRefreshRate = 90.0f
            changed = true
        }
        if (changed) {
            w.attributes = attrs
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        captureLaunchIntent(intent)
        val act = pendingAction
        val ch = shellChannel
        if (act != null && ch != null) {
            pendingAction = null
            ch.invokeMethod("onLaunchAction", act)
        }
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val channel = MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "com.ziagent.mobile/shell",
        )
        shellChannel = channel
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "loadCredentials" -> result.success(CredentialVault.load(this))
                "saveCredentials" -> {
                    val json = call.argument<String>("json").orEmpty()
                    if (json.isNotEmpty()) CredentialVault.save(this, json)
                    result.success(null)
                }
                "clearCredentials" -> {
                    CredentialVault.clear(this)
                    try {
                        if (ZiNetBridge.isLoaded) ZiNetBridge.nativeConfigure("zi-forget-identity:")
                    } catch (_: Throwable) {}
                    try {
                        val name = "net_identity.key"
                        listOfNotNull(
                            java.io.File(filesDir, "flutter/$name"),
                            java.io.File(filesDir, name),
                            java.io.File(cacheDir, name),
                        ).forEach { if (it.exists()) it.delete() }
                    } catch (_: Throwable) {}
                    result.success(null)
                }
                "startLinkService" -> {
                    val cfg = call.argument<String>("config")
                    ZiLinkService.start(this, cfg)
                    result.success(null)
                }
                "stopLinkService" -> {
                    ZiLinkService.stop(this)
                    result.success(null)
                }
                "setUiForeground" -> {
                    val fg = call.argument<Boolean>("foreground") ?: false
                    ZiLinkService.uiForeground.set(fg)
                    if (ZiNetBridge.isLoaded) ZiNetBridge.nativeSetUiActive(fg)
                    result.success(null)
                }
                "scanQr" -> handleScanQr(result)
                "capturePhoto" -> handleCapturePhoto(result)
                "pickMedia" -> handlePickMedia(
                    call.argument<String>("mode") ?: "file",
                    call.argument<Boolean>("multiple") ?: false,
                    result,
                )
                "consumeRecoveredPhoto" -> {
                    val sp = getSharedPreferences(PREF_CAM, MODE_PRIVATE)
                    val path = sp.getString("recovered_path", null)
                    sp.edit().remove("recovered_path").apply()
                    val file = path?.let { File(it) }?.takeIf { it.isFile && it.length() > 0 }
                    result.success(file?.let { mapOf("path" to it.absolutePath, "name" to it.name, "mime" to "image/jpeg", "size" to it.length()) })
                }
                "openAppSettings" -> result.success(openAppDetailsSettings())
                "getOemInfo" -> result.success(
                    mapOf(
                        "brand" to (Build.BRAND ?: "Android"),
                        "model" to (Build.MODEL ?: "Device"),
                        "sdk" to Build.VERSION.SDK_INT.toString(),
                    ),
                )
                "openBatteryOptimization" -> result.success(openBatterySettings())
                "openAutoStartSettings" -> result.success(openOemAutoStart())
                "consumeLaunchAction" -> {
                    val act = pendingAction
                    pendingAction = null
                    result.success(act)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun captureLaunchIntent(intent: Intent?) {
        if (intent == null) return
        val action = intent.action
        if (action == Intent.ACTION_SEND || action == Intent.ACTION_SEND_MULTIPLE) {
            val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
            val files = mutableListOf<String>()
            if (action == Intent.ACTION_SEND) {
                val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                }
                if (uri != null) files.add(uri.toString())
            } else {
                val list = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                }
                if (list != null) {
                    for (u in list) files.add(u.toString())
                }
            }
            pendingAction = mapOf(
                "tab" to "moments",
                "compose_moment" to true,
                "shared_text" to sharedText,
                "shared_files" to files,
            )
            return
        }

        val tab = intent.getStringExtra("zi_tab")
        val momentId = intent.getStringExtra("zi_moment_id")
        val sessionId = intent.getStringExtra("zi_session_id")
        val composeMoment = intent.getBooleanExtra("zi_compose_moment", false) ||
            intent.getStringExtra("zi_compose_moment") == "true"
        if (!tab.isNullOrBlank() || !momentId.isNullOrBlank() || !sessionId.isNullOrBlank()) {
            pendingAction = mapOf(
                "tab" to tab,
                "compose_moment" to composeMoment,
                "moment_id" to momentId,
                "session_id" to sessionId,
            )
        }
    }

    private fun handleScanQr(result: MethodChannel.Result) {
        pendingQrResult?.let { prev ->
            try {
                prev.success(mapOf("status" to "cancelled"))
            } catch (_: Throwable) {}
        }
        pendingQrResult = result
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            launchQrScanner()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQ_CAMERA_PERMISSION)
        }
    }

    private fun launchQrScanner() {
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(Intent(this, QrScannerActivity::class.java), REQ_QR_SCAN)
        } catch (t: Throwable) {
            pendingQrResult?.success(
                mapOf("status" to "error", "message" to (t.message ?: "无法启动扫码页面")),
            )
            pendingQrResult = null
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        val granted = grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED
        if (requestCode == REQ_CAMERA_PERMISSION) {
            if (granted) {
                launchQrScanner()
            } else {
                val canAskAgain = shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)
                pendingQrResult?.success(mapOf("status" to if (canAskAgain) "denied" else "permanently_denied"))
                pendingQrResult = null
            }
        } else if (requestCode == REQ_CAPTURE_CAMERA_PERMISSION) {
            if (granted) {
                launchCameraCapture()
            } else {
                val canAskAgain = shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)
                pendingMediaResult?.success(mapOf("status" to if (canAskAgain) "denied" else "permanently_denied"))
                pendingMediaResult = null
            }
        }
    }

    private fun handleCapturePhoto(result: MethodChannel.Result) {
        pendingMediaResult?.let { runCatching { it.success(mapOf("status" to "cancelled")) } }
        pendingMediaResult = result
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            launchCameraCapture()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQ_CAPTURE_CAMERA_PERMISSION)
        }
    }

    private fun pruneCacheDir(dir: File) {
        val cutoff = System.currentTimeMillis() - 2L * 3600_000L
        dir.listFiles()?.forEach { if (it.isFile && it.lastModified() < cutoff) runCatching { it.delete() } }
    }

    private fun launchCameraCapture() {
        try {
            val camDir = File(cacheDir, "zi_camera").apply { mkdirs(); pruneCacheDir(this) }
            val photoFile = File(camDir, "cam_${System.currentTimeMillis()}.jpg")
            val uri = FileProvider.getUriForFile(this, "$packageName.fileprovider", photoFile)
            pendingCameraPath = photoFile.absolutePath
            getSharedPreferences(PREF_CAM, MODE_PRIVATE).edit().putString("pending_path", photoFile.absolutePath).apply()
            val intent = Intent(MediaStore.ACTION_IMAGE_CAPTURE).apply {
                putExtra(MediaStore.EXTRA_OUTPUT, uri)
                clipData = ClipData.newRawUri("", uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            }
            @Suppress("DEPRECATION")
            startActivityForResult(intent, REQ_PHOTO_CAPTURE)
        } catch (t: Throwable) {
            pendingCameraPath = null
            pendingMediaResult?.success(mapOf("status" to "error", "message" to (t.message ?: "无法启动系统相机")))
            pendingMediaResult = null
        }
    }

    private fun handlePickMedia(mode: String, allowMultiple: Boolean, result: MethodChannel.Result) {
        pendingMediaResult?.let { runCatching { it.success(mapOf("status" to "cancelled")) } }
        pendingMediaResult = result
        try {
            val intent = when (mode) {
                "photo" -> Intent(Intent.ACTION_GET_CONTENT).apply { type = "image/*" }
                "video" -> Intent(Intent.ACTION_GET_CONTENT).apply { type = "video/*" }
                "gif" -> Intent(Intent.ACTION_GET_CONTENT).apply { type = "image/gif" }
                else -> Intent(Intent.ACTION_OPEN_DOCUMENT).apply { type = "*/*" }
            }.apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                putExtra(Intent.EXTRA_ALLOW_MULTIPLE, allowMultiple)
            }
            @Suppress("DEPRECATION")
            startActivityForResult(intent, REQ_PICK_MEDIA)
        } catch (t: Throwable) {
            pendingMediaResult?.success(mapOf("status" to "error", "message" to (t.message ?: "无法打开选择器")))
            pendingMediaResult = null
        }
    }

    private fun processCapturedPhoto(file: File): Map<String, Any?> {
        val ori = runCatching { ExifInterface(file.absolutePath).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL) }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.absolutePath, bounds)
        val maxDim = maxOf(bounds.outWidth, bounds.outHeight)
        val needsRotate = ori != ExifInterface.ORIENTATION_NORMAL && ori != ExifInterface.ORIENTATION_UNDEFINED
        if (needsRotate || maxDim > 2560) {
            var sample = 1
            while (maxDim / sample > 2560) sample *= 2
            BitmapFactory.decodeFile(file.absolutePath, BitmapFactory.Options().apply { inSampleSize = sample })?.let { src ->
                val m = Matrix()
                when (ori) {
                    ExifInterface.ORIENTATION_ROTATE_90 -> m.postRotate(90f)
                    ExifInterface.ORIENTATION_ROTATE_180 -> m.postRotate(180f)
                    ExifInterface.ORIENTATION_ROTATE_270 -> m.postRotate(270f)
                    ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> m.postScale(-1f, 1f)
                    ExifInterface.ORIENTATION_FLIP_VERTICAL -> m.postScale(1f, -1f)
                    ExifInterface.ORIENTATION_TRANSPOSE -> { m.postRotate(90f); m.postScale(-1f, 1f) }
                    ExifInterface.ORIENTATION_TRANSVERSE -> { m.postRotate(270f); m.postScale(-1f, 1f) }
                }
                val outBmp = if (!m.isIdentity) Bitmap.createBitmap(src, 0, 0, src.width, src.height, m, true) else src
                try {
                    FileOutputStream(file).use { out -> outBmp.compress(Bitmap.CompressFormat.JPEG, 92, out) }
                } finally {
                    if (outBmp !== src) outBmp.recycle()
                    src.recycle()
                }
            }
        }
        return mapOf("path" to file.absolutePath, "name" to file.name, "mime" to "image/jpeg", "size" to file.length())
    }

    private fun copyPickedUri(uri: Uri, idx: Int, dir: File): Map<String, Any?>? {
        var displayName = uri.lastPathSegment?.substringAfterLast('/')?.trim().orEmpty()
        runCatching {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val col = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (col >= 0) c.getString(col)?.trim()?.takeIf { it.isNotEmpty() }?.let { displayName = it }
                }
            }
        }
        if (displayName.isEmpty()) displayName = "file_$idx"
        val safeName = displayName.replace(Regex("[\\\\/:*?\"<>|\\x00-\\x1F]"), "_")
        val dest = File(dir, "${System.currentTimeMillis()}_${idx}_$safeName")
        val buf = ByteArray(32 * 1024)
        contentResolver.openInputStream(uri)?.use { input ->
            FileOutputStream(dest).use { out ->
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    out.write(buf, 0, n)
                }
            }
        } ?: return null
        val mime = runCatching { contentResolver.getType(uri) }.getOrNull()
        return mapOf("path" to dest.absolutePath, "name" to displayName, "mime" to mime, "size" to dest.length())
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_QR_SCAN) {
            val cb = pendingQrResult
            pendingQrResult = null
            if (cb == null) return
            when (resultCode) {
                Activity.RESULT_OK -> {
                    val payload = data?.getStringExtra(QrScannerActivity.EXTRA_QR_PAYLOAD)?.trim().orEmpty()
                    cb.success(if (payload.isNotEmpty()) mapOf("status" to "scanned", "data" to payload) else mapOf("status" to "cancelled"))
                }
                QrScannerActivity.RESULT_PASTE -> cb.success(mapOf("status" to "paste"))
                QrScannerActivity.RESULT_ERROR -> cb.success(mapOf("status" to "error", "message" to data?.getStringExtra(QrScannerActivity.EXTRA_ERROR_MESSAGE)))
                else -> cb.success(mapOf("status" to "cancelled"))
            }
            return
        }
        if (requestCode == REQ_PHOTO_CAPTURE) {
            val cb = pendingMediaResult
            pendingMediaResult = null
            val path = pendingCameraPath
            pendingCameraPath = null
            getSharedPreferences(PREF_CAM, MODE_PRIVATE).edit().remove("pending_path").apply()
            val file = path?.let { File(it) }
            if (resultCode != Activity.RESULT_OK || file == null || !file.isFile || file.length() <= 0L) {
                runCatching { file?.delete() }
                cb?.success(mapOf("status" to "cancelled"))
                return
            }
            Thread {
                val res = runCatching { processCapturedPhoto(file) }
                runOnUiThread {
                    val item = res.getOrNull()
                    if (cb != null) {
                        cb.success(if (item != null) mapOf("status" to "ok", "files" to listOf(item)) else mapOf("status" to "error", "message" to "处理拍照照片失败"))
                    } else if (item != null) {
                        getSharedPreferences(PREF_CAM, MODE_PRIVATE).edit().putString("recovered_path", file.absolutePath).apply()
                    }
                }
            }.start()
            return
        }
        if (requestCode == REQ_PICK_MEDIA) {
            val cb = pendingMediaResult
            pendingMediaResult = null
            if (cb == null) return
            if (resultCode != Activity.RESULT_OK || data == null) {
                cb.success(mapOf("status" to "cancelled"))
                return
            }
            val uris = mutableListOf<Uri>()
            data.clipData?.let { clip -> for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let(uris::add) }
            if (uris.isEmpty()) data.data?.let(uris::add)
            if (uris.isEmpty()) {
                cb.success(mapOf("status" to "cancelled"))
                return
            }
            Thread {
                val dir = File(cacheDir, "zi_picked").apply { mkdirs(); pruneCacheDir(this) }
                val files = uris.mapIndexedNotNull { idx, uri -> runCatching { copyPickedUri(uri, idx, dir) }.getOrNull() }
                runOnUiThread {
                    cb.success(if (files.isNotEmpty()) mapOf("status" to "ok", "files" to files) else mapOf("status" to "error", "message" to "无法读取所选文件"))
                }
            }.start()
        }
    }

    private fun openAppDetailsSettings(): Boolean {
        return try {
            startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                    data = Uri.parse("package:$packageName")
                },
            )
            true
        } catch (_: Throwable) {
            false
        }
    }

    private fun openBatterySettings(): Boolean {
        return try {
            val i = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                data = Uri.parse("package:$packageName")
            }
            startActivity(i)
            true
        } catch (_: Throwable) {
            try {
                startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                true
            } catch (_: Throwable) {
                false
            }
        }
    }

    private fun openOemAutoStart(): Boolean {
        val candidates = listOf(
            ComponentName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity"),
            ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity"),
            ComponentName("com.hihonor.systemmanager", "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity"),
            ComponentName("com.coloros.safecenter", "com.coloros.safecenter.permission.startup.StartupAppListActivity"),
            ComponentName("com.oplus.safecenter", "com.oplus.safecenter.permission.startup.StartupAppListActivity"),
            ComponentName("com.iqoo.secure", "com.iqoo.secure.ui.phoneoptimize.AddWhiteListActivity"),
            ComponentName("com.vivo.permissionmanager", "com.vivo.permissionmanager.activity.BgStartUpManagerActivity"),
            ComponentName("com.samsung.android.lool", "com.samsung.android.sm.battery.ui.BatteryActivity"),
        )
        for (cn in candidates) {
            try {
                val intent = Intent().setComponent(cn).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                if (intent.resolveActivity(packageManager) != null) {
                    startActivity(intent)
                    return true
                }
            } catch (_: Throwable) {}
        }
        return try {
            startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                    data = Uri.parse("package:$packageName")
                },
            )
            true
        } catch (_: Throwable) {
            false
        }
    }
}
