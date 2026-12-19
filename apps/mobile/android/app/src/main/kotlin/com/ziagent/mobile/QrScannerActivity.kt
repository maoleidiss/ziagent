package com.ziagent.mobile

import android.Manifest
import android.animation.ValueAnimator
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.Image
import android.media.ImageReader
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.WindowInsets
import android.view.animation.LinearInterpolator
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.EnumMap
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

class QrScannerActivity : Activity() {
    companion object {
        const val EXTRA_QR_PAYLOAD = "qr_payload"
        const val EXTRA_ERROR_MESSAGE = "error_message"
        const val RESULT_PASTE = Activity.RESULT_FIRST_USER + 1
        const val RESULT_ERROR = Activity.RESULT_FIRST_USER + 2
    }

    private lateinit var textureView: TextureView
    private lateinit var overlayView: ScannerOverlayView
    private lateinit var topBar: LinearLayout
    private lateinit var bottomBar: LinearLayout
    private lateinit var torchBtn: TextView

    private var cameraId: String? = null
    private var sensorOrientation = 90
    private var hasFlash = false
    private var torchEnabled = false
    private var previewSize = Size(1280, 720)
    private var analysisSize = Size(960, 720)
    private var continuousAfSupported = false

    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var previewRequestBuilder: CaptureRequest.Builder? = null
    private var imageReader: ImageReader? = null

    private var bgThread: HandlerThread? = null
    private var bgHandler: Handler? = null

    private val handled = AtomicBoolean(false)
    private val decoding = AtomicBoolean(false)
    private val cameraLock = Any()
    @Volatile
    private var isClosing = false
    private var lastAnalyzeNs = 0L
    private var frameCounter = 0

    private val qrReader = QRCodeReader()
    private val decodeHints: Map<DecodeHintType, Any> = EnumMap<DecodeHintType, Any>(DecodeHintType::class.java).apply {
        put(DecodeHintType.POSSIBLE_FORMATS, listOf(BarcodeFormat.QR_CODE))
        put(DecodeHintType.TRY_HARDER, true)
        put(DecodeHintType.CHARACTER_SET, "UTF-8")
    }

    private var backInvokedCallback: OnBackInvokedCallback? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            finishWithError("未获得相机权限")
            return
        }

        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
        }

        textureView = TextureView(this).apply {
            surfaceTextureListener = surfaceListener
        }
        root.addView(
            textureView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            ),
        )

        overlayView = ScannerOverlayView(this)
        root.addView(
            overlayView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            ),
        )

        val closeBtn = makePillButton("返回") {
            cancelAndFinish()
        }
        torchBtn = makePillButton("手电筒") {
            toggleTorch()
        }.apply {
            visibility = View.GONE
        }

        topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(closeBtn)
            addView(
                View(this@QrScannerActivity),
                LinearLayout.LayoutParams(0, 1, 1f),
            )
            addView(torchBtn)
        }
        root.addView(
            topBar,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            ),
        )

        val hintLabel = TextView(this).apply {
            text = "将 PC 端配对二维码置于框内"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            gravity = Gravity.CENTER
        }
        val pasteBtn = makePillButton("改用粘贴载荷") {
            if (handled.compareAndSet(false, true)) {
                setResult(RESULT_PASTE)
                finish()
            }
        }
        bottomBar = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            addView(hintLabel)
            addView(
                pasteBtn,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                ).apply {
                    topMargin = dp(14)
                },
            )
        }
        root.addView(
            bottomBar,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM,
            ),
        )

        root.setOnApplyWindowInsetsListener { _, insets ->
            val topInset: Int
            val bottomInset: Int
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val sys = insets.getInsetsIgnoringVisibility(
                    WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
                )
                topInset = sys.top
                bottomInset = sys.bottom
            } else {
                @Suppress("DEPRECATION")
                topInset = insets.systemWindowInsetTop
                @Suppress("DEPRECATION")
                bottomInset = insets.systemWindowInsetBottom
            }
            topBar.setPadding(dp(18), topInset + dp(14), dp(18), dp(12))
            bottomBar.setPadding(dp(24), dp(12), dp(24), bottomInset + dp(30))
            insets
        }

        setContentView(root)
        root.requestApplyInsets()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val cb = OnBackInvokedCallback { cancelAndFinish() }
            backInvokedCallback = cb
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                cb,
            )
        }

        startBackgroundThread()
        selectCamera()
    }

    override fun onResume() {
        super.onResume()
        isClosing = false
        startBackgroundThread()
        if (::overlayView.isInitialized) {
            overlayView.startBeam()
        }
        if (::textureView.isInitialized) {
            if (textureView.isAvailable) {
                configureTransform(textureView.width, textureView.height)
                openCameraIfReady()
            } else {
                textureView.surfaceTextureListener = surfaceListener
            }
        }
    }

    override fun onPause() {
        isClosing = true
        if (::overlayView.isInitialized) {
            overlayView.stopBeam()
        }
        closeCamera()
        stopBackgroundThread()
        super.onPause()
    }

    override fun onDestroy() {
        isClosing = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backInvokedCallback?.let {
                try {
                    onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it)
                } catch (_: Throwable) {}
            }
            backInvokedCallback = null
        }
        if (::overlayView.isInitialized) {
            overlayView.stopBeam()
        }
        closeCamera()
        stopBackgroundThread()
        super.onDestroy()
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        cancelAndFinish()
    }

    private fun cancelAndFinish() {
        if (handled.compareAndSet(false, true)) {
            setResult(Activity.RESULT_CANCELED)
            finish()
        }
    }

    private fun finishWithError(message: String) {
        if (handled.compareAndSet(false, true)) {
            setResult(
                RESULT_ERROR,
                Intent().putExtra(EXTRA_ERROR_MESSAGE, message),
            )
            finish()
        }
    }

    private fun makePillButton(label: String, onClick: () -> Unit): TextView {
        val bg = GradientDrawable().apply {
            setColor(0x8814151A.toInt())
            cornerRadius = dp(999).toFloat()
            setStroke(dp(1), 0x44FFFFFF)
        }
        return TextView(this).apply {
            text = label
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            background = bg
            setPadding(dp(16), dp(9), dp(16), dp(9))
            setOnClickListener { onClick() }
        }
    }

    private fun dp(v: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            v.toFloat(),
            resources.displayMetrics,
        ).toInt()

    private fun startBackgroundThread() {
        if (bgThread != null) return
        bgThread = HandlerThread("zi_qr_cam").apply { start() }
        bgHandler = Handler(bgThread!!.looper)
    }

    private fun stopBackgroundThread() {
        bgThread?.quitSafely()
        try {
            bgThread?.join(400)
        } catch (_: InterruptedException) {}
        bgThread = null
        bgHandler = null
    }

    private fun selectCamera() {
        val mgr = getSystemService(Context.CAMERA_SERVICE) as? CameraManager
        if (mgr == null) {
            finishWithError("无法访问系统相机服务")
            return
        }
        try {
            var chosenId: String? = null
            var chosenChars: CameraCharacteristics? = null
            for (id in mgr.cameraIdList) {
                val chars = mgr.getCameraCharacteristics(id)
                val facing = chars.get(CameraCharacteristics.LENS_FACING)
                if (facing == CameraCharacteristics.LENS_FACING_BACK) {
                    chosenId = id
                    chosenChars = chars
                    break
                }
                if (chosenId == null) {
                    chosenId = id
                    chosenChars = chars
                }
            }
            if (chosenId == null || chosenChars == null) {
                finishWithError("未检测到可用摄像头")
                return
            }
            cameraId = chosenId
            sensorOrientation = chosenChars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            hasFlash = chosenChars.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true
            val afModes = chosenChars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES)
            continuousAfSupported = afModes?.any {
                it == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
            } == true

            val map = chosenChars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            if (map != null) {
                val previewChoices = map.getOutputSizes(SurfaceTexture::class.java)
                if (!previewChoices.isNullOrEmpty()) {
                    previewSize = pickBestSize(previewChoices, targetW = 1280, targetH = 720, maxW = 1920)
                }
                val yuvChoices = map.getOutputSizes(android.graphics.ImageFormat.YUV_420_888)
                if (!yuvChoices.isNullOrEmpty()) {
                    analysisSize = pickBestSize(yuvChoices, targetW = 960, targetH = 720, maxW = 1280)
                }
            }
            torchBtn.visibility = if (hasFlash) View.VISIBLE else View.GONE
        } catch (t: Throwable) {
            finishWithError(t.message ?: "初始化相机参数失败")
        }
    }

    private fun pickBestSize(choices: Array<Size>, targetW: Int, targetH: Int, maxW: Int): Size {
        val filtered = choices.filter { max(it.width, it.height) <= maxW && min(it.width, it.height) >= 480 }
        val pool = if (filtered.isNotEmpty()) filtered else choices.toList()
        return pool.minByOrNull { s ->
            abs(s.width - targetW) + abs(s.height - targetH)
        } ?: choices.first()
    }

    private fun openCameraIfReady() {
        val id = cameraId ?: return
        if (isClosing || isFinishing || isDestroyed || handled.get()) return
        synchronized(cameraLock) {
            if (cameraDevice != null || isClosing) return
            if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
                finishWithError("缺少相机权限")
                return
            }
            val mgr = getSystemService(Context.CAMERA_SERVICE) as? CameraManager ?: return
            try {
                mgr.openCamera(
                    id,
                    object : CameraDevice.StateCallback() {
                        override fun onOpened(camera: CameraDevice) {
                            synchronized(cameraLock) {
                                if (isClosing || isFinishing || isDestroyed || handled.get()) {
                                    try {
                                        camera.close()
                                    } catch (_: Throwable) {}
                                    return
                                }
                                cameraDevice = camera
                                createCameraSession(camera)
                            }
                        }

                        override fun onDisconnected(camera: CameraDevice) {
                            synchronized(cameraLock) {
                                try {
                                    camera.close()
                                } catch (_: Throwable) {}
                                if (cameraDevice === camera) cameraDevice = null
                            }
                        }

                        override fun onError(camera: CameraDevice, error: Int) {
                            synchronized(cameraLock) {
                                try {
                                    camera.close()
                                } catch (_: Throwable) {}
                                if (cameraDevice === camera) cameraDevice = null
                            }
                            if (!isClosing) {
                                finishWithError("相机打开失败 ($error)")
                            }
                        }
                    },
                    bgHandler,
                )
            } catch (t: Throwable) {
                finishWithError(t.message ?: "无法打开相机")
            }
        }
    }

    private fun createCameraSession(camera: CameraDevice) {
        if (isClosing || isFinishing || isDestroyed) return
        val st = if (::textureView.isInitialized) textureView.surfaceTexture else null
        if (st == null) return
        st.setDefaultBufferSize(previewSize.width, previewSize.height)
        val previewSurface = Surface(st)

        try {
            imageReader?.close()
        } catch (_: Throwable) {}
        val reader = ImageReader.newInstance(
            analysisSize.width,
            analysisSize.height,
            android.graphics.ImageFormat.YUV_420_888,
            2,
        )
        reader.setOnImageAvailableListener({ r ->
            val img = try {
                r.acquireLatestImage()
            } catch (_: Throwable) {
                null
            } ?: return@setOnImageAvailableListener
            processImage(img)
        }, bgHandler)
        imageReader = reader

        val reqBuilder = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            addTarget(previewSurface)
            addTarget(reader.surface)
            if (continuousAfSupported) {
                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
            }
            set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
            set(
                CaptureRequest.FLASH_MODE,
                if (torchEnabled && hasFlash) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF,
            )
        }
        previewRequestBuilder = reqBuilder

        val stateCallback = object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                synchronized(cameraLock) {
                    if (cameraDevice !== camera || isClosing || isFinishing || isDestroyed) {
                        try {
                            session.close()
                        } catch (_: Throwable) {}
                        return
                    }
                    captureSession = session
                    try {
                        session.setRepeatingRequest(reqBuilder.build(), null, bgHandler)
                    } catch (_: Throwable) {}
                }
            }

            override fun onConfigureFailed(session: CameraCaptureSession) {
                if (!isClosing) {
                    finishWithError("相机会话配置失败")
                }
            }
        }

        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                val executor = Executor { cmd ->
                    val h = bgHandler
                    if (h != null) h.post(cmd) else cmd.run()
                }
                val config = SessionConfiguration(
                    SessionConfiguration.SESSION_REGULAR,
                    listOf(
                        OutputConfiguration(previewSurface),
                        OutputConfiguration(reader.surface),
                    ),
                    executor,
                    stateCallback,
                )
                camera.createCaptureSession(config)
            } else {
                @Suppress("DEPRECATION")
                camera.createCaptureSession(
                    listOf(previewSurface, reader.surface),
                    stateCallback,
                    bgHandler,
                )
            }
        } catch (t: Throwable) {
            if (!isClosing) {
                finishWithError(t.message ?: "启动相机预览失败")
            }
        }
    }

    private fun toggleTorch() {
        if (!hasFlash) return
        val session = captureSession ?: return
        val builder = previewRequestBuilder ?: return
        torchEnabled = !torchEnabled
        torchBtn.text = if (torchEnabled) "关闭手电" else "手电筒"
        try {
            builder.set(
                CaptureRequest.FLASH_MODE,
                if (torchEnabled) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF,
            )
            session.setRepeatingRequest(builder.build(), null, bgHandler)
        } catch (_: Throwable) {}
    }

    private fun closeCamera() {
        synchronized(cameraLock) {
            try {
                captureSession?.close()
            } catch (_: Throwable) {}
            captureSession = null
            try {
                cameraDevice?.close()
            } catch (_: Throwable) {}
            cameraDevice = null
            try {
                imageReader?.close()
            } catch (_: Throwable) {}
            imageReader = null
            previewRequestBuilder = null
        }
    }

    private fun processImage(image: Image) {
        if (handled.get() || isClosing) {
            try {
                image.close()
            } catch (_: Throwable) {}
            return
        }
        val nowNs = System.nanoTime()
        if (nowNs - lastAnalyzeNs < 90_000_000L || !decoding.compareAndSet(false, true)) {
            try {
                image.close()
            } catch (_: Throwable) {}
            return
        }
        lastAnalyzeNs = nowNs

        var width = 0
        var height = 0
        var yBytes: ByteArray? = null
        try {
            width = image.width
            height = image.height
            yBytes = extractTightYPlane(image)
        } catch (_: Throwable) {
            yBytes = null
        } finally {
            try {
                image.close()
            } catch (_: Throwable) {}
        }

        try {
            val bytes = yBytes ?: return
            if (width <= 0 || height <= 0) return
            val step = frameCounter++
            val useFullFrame = (step % 3) == 2
            val cropSide = (min(width, height) * 0.78f).toInt().coerceAtLeast(120)
            val left = if (useFullFrame) 0 else ((width - cropSide) / 2).coerceAtLeast(0)
            val top = if (useFullFrame) 0 else ((height - cropSide) / 2).coerceAtLeast(0)
            val dataW = if (useFullFrame) width else min(cropSide, width - left)
            val dataH = if (useFullFrame) height else min(cropSide, height - top)
            val source = PlanarYUVLuminanceSource(
                bytes,
                width,
                height,
                left,
                top,
                dataW,
                dataH,
                false,
            )

            val text = tryDecodeSource(source)
                ?: if ((step and 1) == 1) tryDecodeSource(source.invert()) else null

            if (!text.isNullOrBlank() && handled.compareAndSet(false, true)) {
                runOnUiThread {
                    window.decorView.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    setResult(
                        Activity.RESULT_OK,
                        Intent().putExtra(EXTRA_QR_PAYLOAD, text),
                    )
                    finish()
                }
            }
        } catch (_: Throwable) {
        } finally {
            decoding.set(false)
        }
    }

    private fun extractTightYPlane(image: Image): ByteArray? {
        val plane = image.planes.firstOrNull() ?: return null
        val buffer = plane.buffer
        val w = image.width
        val h = image.height
        val rowStride = plane.rowStride
        val pixelStride = plane.pixelStride
        val out = ByteArray(w * h)
        if (pixelStride == 1 && rowStride == w) {
            buffer.rewind()
            buffer.get(out, 0, min(out.size, buffer.remaining()))
            return out
        }
        val rowBuf = ByteArray(rowStride)
        buffer.rewind()
        for (row in 0 until h) {
            val remaining = buffer.remaining()
            if (remaining <= 0) break
            val readLen = if (row == h - 1) min(rowStride, remaining) else min(rowStride, remaining)
            buffer.get(rowBuf, 0, readLen)
            val dstOffset = row * w
            if (pixelStride == 1) {
                System.arraycopy(rowBuf, 0, out, dstOffset, min(w, readLen))
            } else {
                var col = 0
                var srcIdx = 0
                while (col < w && srcIdx < readLen) {
                    out[dstOffset + col] = rowBuf[srcIdx]
                    col++
                    srcIdx += pixelStride
                }
            }
        }
        return out
    }

    private fun tryDecodeSource(source: com.google.zxing.LuminanceSource): String? {
        val primary = BinaryBitmap(HybridBinarizer(source))
        try {
            return qrReader.decode(primary, decodeHints).text
        } catch (_: ReaderException) {
        } finally {
            qrReader.reset()
        }
        val fallback = BinaryBitmap(GlobalHistogramBinarizer(source))
        return try {
            qrReader.decode(fallback, decodeHints).text
        } catch (_: ReaderException) {
            null
        } finally {
            qrReader.reset()
        }
    }

    private fun currentDisplayRotation(): Int {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display?.rotation ?: Surface.ROTATION_0
        } else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay?.rotation ?: Surface.ROTATION_0
        }
    }

    private fun configureTransform(viewWidth: Int, viewHeight: Int) {
        if (viewWidth <= 0 || viewHeight <= 0) return
        val rotation = currentDisplayRotation()
        val matrix = Matrix()
        val vw = viewWidth.toFloat()
        val vh = viewHeight.toFloat()
        val cx = vw / 2f
        val cy = vh / 2f

        if (rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270) {
            val viewRect = RectF(0f, 0f, vw, vh)
            val bufferRect = RectF(0f, 0f, previewSize.height.toFloat(), previewSize.width.toFloat())
            bufferRect.offset(cx - bufferRect.centerX(), cy - bufferRect.centerY())
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)
            val scale = max(
                vh / previewSize.height.toFloat(),
                vw / previewSize.width.toFloat(),
            )
            matrix.postScale(scale, scale, cx, cy)
            matrix.postRotate((90 * (rotation - 2)).toFloat(), cx, cy)
        } else {
            val swap = sensorOrientation == 90 || sensorOrientation == 270
            val visW = (if (swap) previewSize.height else previewSize.width).toFloat()
            val visH = (if (swap) previewSize.width else previewSize.height).toFloat()
            val coverScale = max(vw / visW, vh / visH)
            matrix.setScale((visW * coverScale) / vw, (visH * coverScale) / vh, cx, cy)
            if (rotation == Surface.ROTATION_180) {
                matrix.postRotate(180f, cx, cy)
            }
        }
        textureView.setTransform(matrix)
    }

    private val surfaceListener = object : TextureView.SurfaceTextureListener {
        override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
            configureTransform(width, height)
            openCameraIfReady()
        }

        override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
            configureTransform(width, height)
        }

        override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean = true

        override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {}
    }

    private class ScannerOverlayView(context: Context) : View(context) {
        private val maskPaint = Paint().apply { color = 0x8A000000.toInt() }
        private val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }
        private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = dpF(1.2f)
            color = 0x55FFFFFF
        }
        private val cornerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = dpF(3.2f)
            strokeCap = Paint.Cap.ROUND
            color = 0xFF60A5FA.toInt()
        }
        private val beamPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = dpF(2.2f)
            color = 0xCC60A5FA.toInt()
        }
        private var beamFrac = 0f
        private var animator: ValueAnimator? = null

        init {
            setLayerType(LAYER_TYPE_HARDWARE, null)
        }

        fun startBeam() {
            if (animator != null) return
            animator = ValueAnimator.ofFloat(0f, 1f).apply {
                duration = 1850L
                repeatMode = ValueAnimator.REVERSE
                repeatCount = ValueAnimator.INFINITE
                interpolator = LinearInterpolator()
                addUpdateListener {
                    beamFrac = it.animatedValue as Float
                    invalidate()
                }
                start()
            }
        }

        fun stopBeam() {
            animator?.cancel()
            animator = null
        }

        private fun dpF(v: Float): Float =
            TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP,
                v,
                resources.displayMetrics,
            )

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val w = width.toFloat()
            val h = height.toFloat()
            if (w <= 0f || h <= 0f) return

            val side = (min(w, h) * 0.66f).coerceIn(dpF(210f), dpF(320f))
            val left = (w - side) / 2f
            val top = (h - side) / 2f - dpF(20f)
            val rect = RectF(left, top, left + side, top + side)
            val radius = dpF(20f)

            canvas.drawRect(0f, 0f, w, h, maskPaint)
            canvas.drawRoundRect(rect, radius, radius, clearPaint)
            canvas.drawRoundRect(rect, radius, radius, borderPaint)

            val cl = dpF(22f)
            val cr = rect.right
            val cb = rect.bottom
            val ct = rect.top
            val clx = rect.left
            // Top-left
            canvas.drawLine(clx, ct + cl, clx, ct + radius * 0.45f, cornerPaint)
            canvas.drawLine(clx + radius * 0.45f, ct, clx + cl, ct, cornerPaint)
            // Top-right
            canvas.drawLine(cr - cl, ct, cr - radius * 0.45f, ct, cornerPaint)
            canvas.drawLine(cr, ct + radius * 0.45f, cr, ct + cl, cornerPaint)
            // Bottom-left
            canvas.drawLine(clx, cb - cl, clx, cb - radius * 0.45f, cornerPaint)
            canvas.drawLine(clx + radius * 0.45f, cb, clx + cl, cb, cornerPaint)
            // Bottom-right
            canvas.drawLine(cr - cl, cb, cr - radius * 0.45f, cb, cornerPaint)
            canvas.drawLine(cr, cb - radius * 0.45f, cr, cb - cl, cornerPaint)

            val pad = dpF(18f)
            val y = rect.top + pad + (side - pad * 2f) * beamFrac
            canvas.drawLine(rect.left + pad, y, rect.right - pad, y, beamPaint)
        }
    }
}
