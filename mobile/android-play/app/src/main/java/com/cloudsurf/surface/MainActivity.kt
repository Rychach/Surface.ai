package com.cloudsurf.surface

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.net.http.SslError
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.SslErrorHandler
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

/**
 * The screen: the Surface pages in a web view that will show nothing but the
 * Surface site. Links to anywhere else open in the app that handles them
 * (a maps app, the browser).
 *
 * It supplies what the pages would get from a browser: the microphone and
 * location prompts, picking or recording a video, the phone's voice for
 * directions, and keeping the screen on while navigating.
 */
class MainActivity : ComponentActivity() {
    private lateinit var web: WebView
    private lateinit var bridge: NativeBridge
    lateinit var speech: Speech
        private set
    private val main = Handler(Looper.getMainLooper())

    private var afterPermissions: ((Boolean) -> Unit)? = null
    private val askPermissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { answers ->
        afterPermissions?.invoke(answers.values.all { it })
        afterPermissions = null
    }
    private var chosenFile: ValueCallback<Array<Uri>>? = null
    private val pickFile = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        chosenFile?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data))
        chosenFile = null
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WebView.setWebContentsDebuggingEnabled(BuildConfig.DEBUG)
        val background = Color.parseColor("#0B0B0F")
        web = WebView(this).apply { setBackgroundColor(background) }
        val root = FrameLayout(this).apply {
            setBackgroundColor(background)
            addView(web, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        }
        setContentView(root)
        // The pages sit between the status bar and the navigation bar, and above the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }

        SurfaceWeb.configure(web)
        web.webViewClient = Pages()
        web.webChromeClient = Prompts()
        bridge = NativeBridge(this, NativeBridge.Role.PAGES)
        bridge.attach(web)
        speech = Speech(this) { id -> bridge.event("tts.done", org.json.JSONObject().put("id", id)) }
        Hub.activity = this
        Hub.pages = bridge

        onBackPressedDispatcher.addCallback(this) { if (web.canGoBack()) web.goBack() else moveTaskToBack(true) }
        web.loadUrl(surfaceLink(intent) ?: SurfaceWeb.startPage)

        // Hands-free was left on: pick it up again now that the app is on screen.
        if (Hub.handsFree(this) && has(Manifest.permission.RECORD_AUDIO)) main.post { startService() }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        surfaceLink(intent)?.let(web::loadUrl)
    }

    private fun surfaceLink(intent: Intent?): String? = intent?.data?.takeIf(SurfaceWeb::isSurfacePage)?.toString()

    override fun onDestroy() {
        if (Hub.activity === this) { Hub.activity = null; Hub.pages = null }
        speech.shutdown()
        web.destroy()
        super.onDestroy()
    }

    // ---- What the pages can ask for ------------------------------------------------

    fun keepScreenOn(on: Boolean) = runOnUiThread {
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    /** Saves text the rider asked to download (a copy of their data) into the phone's Downloads. */
    fun saveFile(name: String, mime: String, text: String): Boolean = try {
        val safeName = name.replace(Regex("[^A-Za-z0-9._-]"), "_").take(80).ifBlank { "surface.txt" }
        val entry = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, safeName)
            put(MediaStore.Downloads.MIME_TYPE, mime.ifBlank { "text/plain" })
        }
        val where = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, entry)
        where?.let { contentResolver.openOutputStream(it)?.use { out -> out.write(text.toByteArray()) } } != null
    } catch (_: Exception) {
        false
    }

    fun setHandsFree(enabled: Boolean, done: () -> Unit) = runOnUiThread {
        if (!enabled) {
            Hub.setHandsFree(this, false)
            Hub.service?.refresh()
            return@runOnUiThread done()
        }
        withPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS) { granted ->
            if (granted || has(Manifest.permission.RECORD_AUDIO)) {
                Hub.setHandsFree(this, true)
                startService()
            }
            done()
        }
    }

    /** Starts the hidden page that holds the conversation and reports when it can be talked to. */
    fun ensureCallHost(done: (Boolean) -> Unit) = runOnUiThread {
        withPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS) {
            if (!has(Manifest.permission.RECORD_AUDIO)) return@withPermissions done(false)
            startService()
            var answered = false
            val answer = { ready: Boolean -> if (!answered) { answered = true; done(ready) } }
            // The service takes a moment to exist, and its page a moment more to load.
            fun wait(tries: Int) {
                val service = Hub.service
                if (service != null) service.whenHostReady { answer(true) }
                else if (tries > 0) main.postDelayed({ wait(tries - 1) }, 100)
                else answer(false)
            }
            wait(50)
            main.postDelayed({ answer(false) }, 10_000)
        }
    }

    private fun startService() {
        try { HandsFreeService.start(this) } catch (_: Exception) {}
        Hub.service?.refresh()
    }

    private fun has(permission: String) = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun withPermissions(vararg names: String, then: (Boolean) -> Unit) {
        val missing = names.filter { !has(it) && (it != Manifest.permission.POST_NOTIFICATIONS || Build.VERSION.SDK_INT >= 33) }
        if (missing.isEmpty()) return then(true)
        if (afterPermissions != null) return then(false)   // one question at a time
        afterPermissions = then
        askPermissions.launch(missing.toTypedArray())
    }

    // ---- Which addresses load here -------------------------------------------------

    private inner class Pages : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (SurfaceWeb.isSurfacePage(request.url)) return false
            // A shared video or post playing inside the Community page, from the platform's own embed address.
            if (!request.isForMainFrame && SurfaceWeb.isEmbedFrame(request.url)) return false
            if (request.isForMainFrame) openElsewhere(request.url)
            return true
        }

        // A certificate problem is never clicked through.
        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) = handler.cancel()

        // The page's process was killed (low memory): start the screen afresh instead of showing a blank one.
        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            recreate()
            return true
        }
    }

    private fun openElsewhere(uri: Uri) {
        val allowed = setOf("https", "http", "geo", "google.navigation", "waze", "otpauth", "mailto", "tel")
        if (uri.scheme !in allowed) return
        try { startActivity(Intent(Intent.ACTION_VIEW, uri)) } catch (_: ActivityNotFoundException) {}
    }

    // ---- Prompts a browser would show ----------------------------------------------

    private inner class Prompts : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) = runOnUiThread {
            val microphone = request.resources.contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE)
            if (!SurfaceWeb.isSurfaceOrigin(request.origin) || !microphone) return@runOnUiThread request.deny()
            withPermissions(Manifest.permission.RECORD_AUDIO) { granted ->
                if (granted) request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE)) else request.deny()
            }
        }

        override fun onGeolocationPermissionsShowPrompt(origin: String, callback: GeolocationPermissions.Callback) {
            if (!SurfaceWeb.isSurfaceOrigin(Uri.parse(origin))) return callback.invoke(origin, false, false)
            withPermissions(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION) {
                callback.invoke(origin, has(Manifest.permission.ACCESS_FINE_LOCATION) || has(Manifest.permission.ACCESS_COARSE_LOCATION), false)
            }
        }

        override fun onShowFileChooser(view: WebView, callback: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
            chosenFile?.onReceiveValue(null)
            chosenFile = callback
            val pick = params.createIntent()
            // The Garage asks for a video of the bike: offer the camera as well as the phone's files.
            val wantsVideo = params.acceptTypes.any { it.startsWith("video/") }
            val chooser = Intent.createChooser(pick, null)
            if (wantsVideo) chooser.putExtra(Intent.EXTRA_INITIAL_INTENTS, arrayOf(Intent(MediaStore.ACTION_VIDEO_CAPTURE)))
            return try {
                pickFile.launch(chooser)
                true
            } catch (_: ActivityNotFoundException) {
                chosenFile = null
                false
            }
        }
    }
}
