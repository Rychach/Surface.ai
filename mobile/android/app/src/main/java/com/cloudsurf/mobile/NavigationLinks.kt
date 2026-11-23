package com.cloudsurf.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject

/** Whether the app has a visible screen, kept up to date by [MainActivity]. */
object AppForeground {
    @Volatile var visible = false
}

/**
 * The only links the phone opens on the assistant's say-so: https links to the
 * three maps services. The server applies the same rule before it sends one.
 */
object NavigationLinkPolicy {
    fun allows(uri: Uri): Boolean {
        if (uri.scheme != "https" || uri.userInfo != null || uri.port != -1) return false
        val path = uri.path.orEmpty()
        return when (uri.host) {
            "www.google.com" -> path.startsWith("/maps")
            "maps.apple.com" -> true
            "waze.com", "www.waze.com" -> path.startsWith("/ul")
            else -> false
        }
    }
}

/** Named places the rider has saved by voice ("save my home as ..."). */
object SavedPlaces {
    private const val KEY = "places"

    private fun prefs(context: Context) = context.getSharedPreferences("surface.voice", Context.MODE_PRIVATE)

    fun all(context: Context): JSONObject =
        try { JSONObject(prefs(context).getString(KEY, "{}").orEmpty()) } catch (_: Exception) { JSONObject() }

    fun save(context: Context, name: String, address: String) {
        val cleanName = name.trim().lowercase()
        val cleanAddress = address.trim()
        if (cleanName.isEmpty() || cleanAddress.isEmpty() || cleanName.length > 30 || cleanAddress.length > 200) return
        val places = all(context).put(cleanName, cleanAddress)
        prefs(context).edit().putString(KEY, places.toString()).apply()
    }
}

/**
 * Opens a maps link right away when the app is on screen. Android does not
 * let a background app start another app, and hands-free mode usually runs
 * while the maps app is in front, so then it posts a notification to tap.
 */
object NavigationLinkOpener {
    private const val CHANNEL_ID = "surface_navigation"
    private var nextId = 5000

    @SuppressLint("MissingPermission")
    fun open(context: Context, link: String, label: String) {
        val uri = Uri.parse(link)
        if (!NavigationLinkPolicy.allows(uri)) return
        val app = context.applicationContext
        val intent = Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (AppForeground.visible) {
            try { app.startActivity(intent) } catch (_: Exception) { /* no app can open it */ }
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(app, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = app.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL_ID) == null) {
                manager.createNotificationChannel(NotificationChannel(CHANNEL_ID, "Directions", NotificationManager.IMPORTANCE_HIGH))
            }
        }
        val tap = PendingIntent.getActivity(app, nextId, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val notification = NotificationCompat.Builder(app, CHANNEL_ID)
            .setContentTitle("Tap to open directions")
            .setContentText(label)
            .setSmallIcon(android.R.drawable.ic_dialog_map)
            .setContentIntent(tap)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .build()
        NotificationManagerCompat.from(app).notify(nextId++, notification)
    }
}
