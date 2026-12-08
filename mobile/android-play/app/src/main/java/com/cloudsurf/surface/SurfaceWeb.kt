package com.cloudsurf.surface

import android.annotation.SuppressLint
import android.net.Uri
import android.webkit.WebSettings
import android.webkit.WebView

/**
 * The one site this app shows, and the one rule for what counts as that site.
 * Everything the app can do for a page (the microphone, location, the message
 * channel) is offered to this origin only.
 */
object SurfaceWeb {
    val origin: String = BuildConfig.SURFACE_ORIGIN
    val startPage = "$origin/marie/"
    /** The page that holds the conversation with Marie; it has no controls of its own. */
    val callPage = "$origin/marie/call"

    private val home: Uri = Uri.parse(origin)

    /** Whether an address is this site itself (scheme, host and port all match). */
    fun isSurfaceOrigin(uri: Uri?): Boolean =
        uri != null && uri.scheme == home.scheme && uri.host == home.host && uri.port == home.port

    /** The platforms whose own embeds the Community page may show in a frame (`src/web/embeds.js`). */
    private val embedHosts = setOf("www.youtube-nocookie.com", "www.tiktok.com", "platform.twitter.com")

    /** Whether an address is one of those embeds. It may load in a frame, never as the page itself. */
    fun isEmbedFrame(uri: Uri?): Boolean = uri != null && uri.scheme == "https" && uri.host in embedHosts

    /** Whether an address is one of the app's own pages, which may load inside it. */
    fun isSurfacePage(uri: Uri?): Boolean {
        val path = uri?.path ?: return false
        return isSurfaceOrigin(uri) && (path == "/marie" || path.startsWith("/marie/"))
    }

    @SuppressLint("SetJavaScriptEnabled")
    fun configure(view: WebView) {
        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            // Marie answers out loud without a tap each time.
            mediaPlaybackRequiresUserGesture = false
            // The pages are a website: they get nothing from the phone's files.
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            setGeolocationEnabled(true)
            setSupportMultipleWindows(false)
            userAgentString = "$userAgentString SurfaceAndroid/${BuildConfig.VERSION_NAME}"
        }
    }
}
