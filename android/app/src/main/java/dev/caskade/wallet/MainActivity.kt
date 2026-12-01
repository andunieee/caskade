package dev.caskade.wallet

import android.Manifest
import android.app.NativeActivity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Build
import android.os.Bundle
import android.util.Size
import android.view.ViewGroup
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

private const val APP_BACKGROUND = 0xFF0D0D10.toInt()
private const val CAMERA_REQUEST = 1
private const val PICK_IMAGE_REQUEST = 2
/** The most bytes of a picked image sent to Rust, which refuses larger ones anyway. */
private const val MAX_IMAGE_BYTES = 32 * 1024 * 1024

/** The activity's lifecycle, for CameraX: a NativeActivity has none of its own. */
private class CameraLifecycle : LifecycleOwner {
    private val registry = LifecycleRegistry(this)
    override val lifecycle: Lifecycle get() = registry

    fun moveTo(state: Lifecycle.State) {
        registry.currentState = state
    }
}

class MainActivity : NativeActivity() {
    private val cameraLifecycle = CameraLifecycle()
    private lateinit var cameraThread: ExecutorService
    private var cameraProvider: ProcessCameraProvider? = null
    /** Whether the app wants the camera on: it can be asked to stop before it has started. */
    private var cameraWanted = false
    private lateinit var textInput: TextInputView

    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        cameraLifecycle.moveTo(Lifecycle.State.CREATED)
        cameraThread = Executors.newSingleThreadExecutor()

        // NativeActivity loads the library with dlopen, which the JVM does not
        // know about. Register it so `nativeSetInsets` can be resolved.
        System.loadLibrary("caskade")

        // Edge-to-edge. NativeActivity hands the native window the whole
        // surface, so the insets are sent to Rust and applied as UI padding.
        window.setBackgroundDrawable(ColorDrawable(APP_BACKGROUND))
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }

        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { _, insets ->
            val density = resources.displayMetrics.density
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or
                    WindowInsetsCompat.Type.displayCutout()
            )
            // The keyboard is reported apart: it covers the dock instead of pushing it up. Its
            // inset can linger once it is gone, so only a visible one counts.
            val ime = if (insets.isVisible(WindowInsetsCompat.Type.ime())) {
                insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
            } else {
                0
            }
            nativeSetInsets(
                bars.left / density,
                bars.top / density,
                bars.right / density,
                bars.bottom / density,
                ime / density,
            )
            insets
        }

        // Touches go straight to Rust, so the view keeps the focus and the keyboard types in it.
        textInput = TextInputView(this)
        addContentView(textInput, ViewGroup.LayoutParams(1, 1))
        textInput.requestFocus()

        // Not when Android brings back a destroyed activity: its link was opened already.
        if (savedInstanceState == null) openLink(intent)
    }

    /** A `cop://` link tapped while the app runs comes in a new intent to this activity. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openLink(intent)
    }

    /** Hands the `cop://` link `intent` opens, if any, to Rust. */
    private fun openLink(intent: Intent?) {
        if (intent?.action != Intent.ACTION_VIEW) return
        val link = intent.dataString ?: return
        if (link.startsWith("cop:", ignoreCase = true)) nativeOnOpenLink(link)
    }

    private external fun nativeOnOpenLink(link: String)

    /** Gives the keyboard an empty text, for an input that just got the focus. Called from Rust. */
    fun restartTextInput() = textInput.restart()

    private external fun nativeSetInsets(
        left: Float,
        top: Float,
        right: Float,
        bottom: Float,
        keyboard: Float,
    )

    override fun onResume() {
        super.onResume()
        cameraLifecycle.moveTo(Lifecycle.State.RESUMED)
    }

    override fun onPause() {
        cameraLifecycle.moveTo(Lifecycle.State.CREATED)
        super.onPause()
    }

    override fun onDestroy() {
        cameraLifecycle.moveTo(Lifecycle.State.DESTROYED)
        cameraThread.shutdown()
        super.onDestroy()
        // winit builds one event loop per process and never tears it down when Android
        // destroys the Activity. If the process survives, the next launch fails to build
        // the loop (RecreationAttempt) and the Activity closes right after opening. End
        // the process so the next launch starts clean. Configuration changes are handled
        // by the manifest, so this only runs when the Activity is really going away.
        if (!isChangingConfigurations) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }

    /** Starts sending camera frames to Rust, asking for the camera first if needed. Called from Rust. */
    fun startCamera() = runOnUiThread {
        cameraWanted = true
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            bindCamera()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_REQUEST)
        }
    }

    /** Stops the camera. Called from Rust. */
    fun stopCamera() = runOnUiThread {
        cameraWanted = false
        cameraProvider?.unbindAll()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != CAMERA_REQUEST || !cameraWanted) return
        if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
            bindCamera()
        } else {
            nativeOnCameraError("Caskade needs the camera to scan. Allow it in the app's settings.")
        }
    }

    private fun bindCamera() {
        val future = ProcessCameraProvider.getInstance(this)
        future.addListener({
            if (!cameraWanted) return@addListener
            val provider = try {
                future.get()
            } catch (e: Exception) {
                nativeOnCameraError("The camera could not be opened.")
                return@addListener
            }
            cameraProvider = provider

            // Small frames: they are copied to Rust, shown in a small square and decoded.
            val resolution = ResolutionSelector.Builder()
                .setResolutionStrategy(
                    ResolutionStrategy(
                        Size(640, 480),
                        ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                    )
                )
                .build()
            val analysis = ImageAnalysis.Builder()
                .setResolutionSelector(resolution)
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_RGBA_8888)
                .build()
            analysis.setAnalyzer(cameraThread) { image ->
                image.use {
                    val plane = it.planes[0]
                    nativeOnCameraFrame(
                        plane.buffer,
                        it.width,
                        it.height,
                        plane.rowStride,
                        it.imageInfo.rotationDegrees,
                    )
                }
            }

            provider.unbindAll()
            try {
                provider.bindToLifecycle(cameraLifecycle, CameraSelector.DEFAULT_BACK_CAMERA, analysis)
            } catch (e: Exception) {
                nativeOnCameraError("This device has no camera to scan with.")
            }
        }, ContextCompat.getMainExecutor(this))
    }

    private external fun nativeOnCameraFrame(
        buffer: java.nio.ByteBuffer,
        width: Int,
        height: Int,
        rowStride: Int,
        rotation: Int,
    )

    private external fun nativeOnCameraError(message: String)

    /** Opens the system's picker for an image. Called from Rust. */
    @Suppress("DEPRECATION")
    fun pickImage() = runOnUiThread {
        val intent = Intent(Intent.ACTION_GET_CONTENT)
            .setType("image/*")
            .addCategory(Intent.CATEGORY_OPENABLE)
        try {
            startActivityForResult(intent, PICK_IMAGE_REQUEST)
        } catch (e: Exception) {
            nativeOnImagePicked(ByteArray(0))
        }
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != PICK_IMAGE_REQUEST) return
        val uri = data?.data.takeIf { resultCode == RESULT_OK }
        if (uri == null) {
            nativeOnImagePicked(ByteArray(0))
            return
        }
        // Off the UI thread: the file can be large, or come from the network.
        cameraThread.execute {
            val bytes = try {
                contentResolver.openInputStream(uri)?.use { stream ->
                    val out = java.io.ByteArrayOutputStream()
                    val buffer = ByteArray(64 * 1024)
                    while (out.size() <= MAX_IMAGE_BYTES) {
                        val n = stream.read(buffer)
                        if (n < 0) break
                        out.write(buffer, 0, n)
                    }
                    if (out.size() > MAX_IMAGE_BYTES) null else out.toByteArray()
                }
            } catch (e: Exception) {
                null
            }
            nativeOnImagePicked(bytes ?: ByteArray(0))
        }
    }

    private external fun nativeOnImagePicked(bytes: ByteArray)
}
