package com.cloudsurf.surface

import android.Manifest
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.ToneGenerator
import android.net.http.SslError
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.webkit.PermissionRequest
import android.webkit.SslErrorHandler
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import org.json.JSONObject

/**
 * Holds the conversation with Marie and, when hands-free is on, listens for
 * "Hey Marie".
 *
 * The conversation runs in a web view of its own that shows one page,
 * `/marie/call`, and belongs to this service and not to the screen. That is
 * what lets it carry on when the rider changes page, turns the screen off or
 * puts the phone in a pocket. Android requires a visible notification for as
 * long as the microphone may be used this way; it says what the app is doing
 * and has a button to stop.
 *
 * The microphone has one user at a time: while the service listens for the
 * phrase the conversation is closed, and when the phrase is heard the listener
 * lets go before the conversation opens.
 */
class HandsFreeService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var web: WebView
    private lateinit var bridge: NativeBridge
    private var wake: WakeListener? = null
    private var awake: PowerManager.WakeLock? = null
    private var hostReady = false
    private val whenReady = ArrayList<() -> Unit>()

    /** "idle", "connecting" or "live", as the call page last reported. */
    var callState = "idle"
        private set
    var listening = false
        private set

    private val debugWake = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = onWake(intent.getStringExtra("said").orEmpty())
    }

    override fun onBind(intent: Intent?): IBinder? = null

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    override fun onCreate() {
        super.onCreate()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.channel_name), NotificationManager.IMPORTANCE_LOW).apply { description = getString(R.string.channel_about) }
        )
        startForeground(NOTICE, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        Hub.service = this
        // Listening and talking both need the phone's processor awake with the screen off.
        awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "surface:marie").apply { acquire() }

        web = WebView(applicationContext)
        SurfaceWeb.configure(web)
        web.webViewClient = object : WebViewClient() {
            // This view shows the call page and nothing else, whatever the page asks for.
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = request.url.toString() != SurfaceWeb.callPage
            override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) = handler.cancel()
        }
        web.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(request: PermissionRequest) {
                val microphone = request.resources.contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE)
                val allowed = SurfaceWeb.isSurfaceOrigin(request.origin) && microphone && checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
                if (allowed) request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE)) else request.deny()
            }
        }
        bridge = NativeBridge(this, NativeBridge.Role.CALL)
        bridge.attach(web)
        web.loadUrl(SurfaceWeb.callPage)

        if (BuildConfig.DEBUG) {
            // Development only: `adb shell am broadcast -a com.cloudsurf.surface.debug.WAKE` stands in for the phrase.
            registerReceiver(debugWake, IntentFilter(DEBUG_WAKE), RECEIVER_EXPORTED)
        }
        refresh()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP_LISTENING -> { Hub.setHandsFree(this, false); refresh() }
            ACTION_END_CALL -> bridge.event("call.end")
            else -> refresh()
        }
        // If Android stops the service it stays stopped until the rider opens the app:
        // the microphone may not be taken up again from the background.
        return START_NOT_STICKY
    }

    /** The call page has loaded and said hello: requests waiting for it can go. */
    fun hostIsReady() {
        hostReady = true
        whenReady.forEach { it() }
        whenReady.clear()
    }

    fun whenHostReady(run: () -> Unit) {
        if (hostReady) run() else whenReady += run
    }

    fun onCallState(state: String) {
        callState = if (state in setOf("connecting", "live")) state else "idle"
        refresh()
    }

    /** Listen when hands-free is on and nobody is talking; stop the service when there is nothing left to do. */
    fun refresh() {
        main.removeCallbacks(stopIfIdle)
        val wanted = Hub.handsFree(this) && callState == "idle" && WakeListener.canRunOnDevice(this)
        if (wanted && !listening) {
            wake = WakeListener(this, ::onWake).also { it.start() }
            listening = true
        } else if (!wanted && listening) {
            wake?.stop(); wake = null
            listening = false
        }
        getSystemService(NotificationManager::class.java).notify(NOTICE, notice())
        Hub.pages?.event("handsfree.changed", Hub.status(this))
        // With hands-free off the service exists only for a conversation; give a
        // just-ended one a moment (the rider may tap again) and then go.
        if (!Hub.handsFree(this) && callState == "idle") main.postDelayed(stopIfIdle, 30_000)
    }

    private val stopIfIdle = Runnable { if (!Hub.handsFree(this) && callState == "idle") stopSelf() }

    private fun onWake(said: String) {
        if (callState != "idle") return
        wake?.stop(); wake = null
        listening = false
        try { ToneGenerator(AudioManager.STREAM_MUSIC, 70).startTone(ToneGenerator.TONE_PROP_ACK, 160) } catch (_: Exception) {}
        whenHostReady { bridge.event("wake", JSONObject().put("said", said)) }
        // If no conversation starts (no network, signed out), go back to listening.
        main.postDelayed({ if (callState == "idle") refresh() }, 8_000)
    }

    private fun notice(): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val service = { action: String -> PendingIntent.getService(this, action.hashCode(), Intent(this, HandsFreeService::class.java).setAction(action), PendingIntent.FLAG_IMMUTABLE) }
        val builder = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setContentIntent(open)
            .setOngoing(true)
            .setContentTitle(when {
                callState != "idle" -> "Talking with Marie"
                listening -> "Listening for “Hey Marie”"
                else -> "Marie is ready"
            })
        if (callState != "idle") builder.addAction(Notification.Action.Builder(null, "End conversation", service(ACTION_END_CALL)).build())
        if (Hub.handsFree(this)) builder.addAction(Notification.Action.Builder(null, "Stop listening", service(ACTION_STOP_LISTENING)).build())
        return builder.build()
    }

    override fun onDestroy() {
        main.removeCallbacksAndMessages(null)
        wake?.stop()
        if (BuildConfig.DEBUG) try { unregisterReceiver(debugWake) } catch (_: Exception) {}
        web.destroy()
        awake?.let { if (it.isHeld) it.release() }
        listening = false
        callState = "idle"
        if (Hub.service === this) Hub.service = null
        Hub.pages?.event("handsfree.changed", Hub.status(this))
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "surface_marie"
        private const val NOTICE = 4107
        private const val ACTION_STOP_LISTENING = "com.cloudsurf.surface.STOP_LISTENING"
        private const val ACTION_END_CALL = "com.cloudsurf.surface.END_CALL"
        private const val DEBUG_WAKE = "com.cloudsurf.surface.debug.WAKE"

        /** Must be called while the app is on screen: Android refuses a microphone service started from the background. */
        fun start(context: Context) {
            context.startForegroundService(Intent(context, HandsFreeService::class.java))
        }
    }
}
