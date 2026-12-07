package com.cloudsurf.surface

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.webkit.WebView
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONException
import org.json.JSONObject

/**
 * The message channel between the app and the Surface pages.
 *
 * Android puts a `SurfaceNative` object only into pages of the Surface site
 * (never into frames from anywhere else), and each message is checked again
 * here. A page sends `{id, method, params}` and gets `{id, ok, result}` back;
 * the app tells pages things with `{event, data}`. See `src/web/native.js`.
 *
 * There are two of these. The pages the rider sees get the everyday requests
 * (speak this, keep the screen on, switch hands-free on). Only the hidden page
 * that holds the conversation with Marie may read notifications or control
 * music, and that page never shows anything but itself. Neither is ever given
 * the rider's sign-in.
 */
class NativeBridge(private val context: Context, private val role: Role) : WebViewCompat.WebMessageListener {
    enum class Role { PAGES, CALL }

    private val main = Handler(Looper.getMainLooper())
    private var page: JavaScriptReplyProxy? = null

    /** `false` when this phone's web view is too old to offer the channel safely. */
    fun attach(view: WebView): Boolean {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return false
        WebViewCompat.addWebMessageListener(view, "SurfaceNative", setOf(SurfaceWeb.origin), this)
        return true
    }

    fun event(name: String, data: JSONObject = JSONObject()) = post(JSONObject().put("event", name).put("data", data))

    private fun post(message: JSONObject) {
        main.post { try { page?.postMessage(message.toString()) } catch (_: Exception) {} }
    }

    override fun onPostMessage(view: WebView, message: WebMessageCompat, sourceOrigin: Uri, isMainFrame: Boolean, replyProxy: JavaScriptReplyProxy) {
        if (!isMainFrame || !SurfaceWeb.isSurfaceOrigin(sourceOrigin)) return
        page = replyProxy
        val request = try { JSONObject(message.data ?: return) } catch (_: JSONException) { return }
        val id = request.optString("id")
        val params = request.optJSONObject("params") ?: JSONObject()
        val reply = { result: JSONObject -> post(JSONObject().put("id", id).put("ok", true).put("result", result)) }
        val handled = when (role) {
            Role.PAGES -> fromPages(request.optString("method"), params, reply)
            Role.CALL -> fromCall(request.optString("method"), params, reply)
        }
        if (!handled) post(JSONObject().put("id", id).put("ok", false).put("error", "unknown"))
    }

    private fun fromPages(method: String, params: JSONObject, reply: (JSONObject) -> Unit): Boolean {
        val activity = Hub.activity
        when (method) {
            "hello" -> reply(Hub.status(context))
            "handsfree.set" -> activity?.setHandsFree(params.optBoolean("enabled")) { reply(Hub.status(context)) } ?: reply(Hub.status(context))
            // Start the hidden page that holds the conversation, so the page can talk to it.
            "call.ensure" -> activity?.ensureCallHost { ready -> reply(JSONObject().put("ready", ready)) } ?: reply(JSONObject().put("ready", false))
            "notifications.openAccessSettings" -> {
                context.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                reply(JSONObject())
            }
            "tts.speak" -> { activity?.speech?.speak(params.optString("id"), params.optString("text")); reply(JSONObject()) }
            "tts.cancel" -> { activity?.speech?.cancel(); reply(JSONObject()) }
            "screen.keepOn" -> { activity?.keepScreenOn(params.optBoolean("on")); reply(JSONObject()) }
            "file.save" -> reply(JSONObject().put("saved", activity?.saveFile(params.optString("name"), params.optString("mime"), params.optString("text")) ?: false))
            "media.nowPlaying" -> reply(MediaControl.nowPlaying(context))
            else -> return false
        }
        return true
    }

    private fun fromCall(method: String, params: JSONObject, reply: (JSONObject) -> Unit): Boolean {
        when (method) {
            "hello" -> { Hub.service?.hostIsReady(); reply(Hub.status(context)) }
            "call.state" -> { Hub.service?.onCallState(params.optString("state")); reply(JSONObject()) }
            "media.nowPlaying" -> reply(MediaControl.nowPlaying(context))
            "media.control" -> reply(MediaControl.control(context, params.optString("action")))
            "notifications.read" -> reply(SurfaceNotificationListener.read(context, params.optInt("limit", 10).coerceIn(1, 10), params.optString("app")))
            else -> return false
        }
        return true
    }
}

/** What the app's parts share: who is running, and what the rider has switched on. */
object Hub {
    @Volatile var activity: MainActivity? = null
    @Volatile var service: HandsFreeService? = null
    @Volatile var pages: NativeBridge? = null

    private const val PREFS = "surface"
    private const val HANDS_FREE = "hands_free"

    fun handsFree(context: Context): Boolean = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(HANDS_FREE, false)

    fun setHandsFree(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(HANDS_FREE, enabled).apply()
        pages?.event("handsfree.changed", status(context))
    }

    /** What a page needs to draw its settings: what this app can do and what is on. */
    fun status(context: Context): JSONObject {
        val wake = WakeListener.canRunOnDevice(context)
        return JSONObject()
            .put("app_version", BuildConfig.VERSION_NAME)
            .put("hands_free", JSONObject()
                .put("available", wake)
                .put("enabled", handsFree(context))
                .put("listening", service?.listening == true))
            .put("notification_access", SurfaceNotificationListener.hasAccess(context))
            .put("call", service?.callState ?: "idle")
    }
}
