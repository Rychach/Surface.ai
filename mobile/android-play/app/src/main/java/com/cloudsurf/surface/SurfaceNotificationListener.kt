package com.cloudsurf.surface

import android.app.KeyguardManager
import android.app.Notification
import android.content.ComponentName
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONArray
import org.json.JSONObject

/**
 * The phone's waiting notifications, read only at the moment Marie is asked
 * for them. Nothing is copied or kept: each call looks at what is on the
 * phone right now and returns it.
 *
 * Left out: this app's own, ongoing ones (navigation, downloads), players,
 * group headers, anything an app marked secret, and anything the rider set to
 * hide on the lock screen. Those are counted as "hidden", never read.
 */
class SurfaceNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() { connected = this }
    override fun onListenerDisconnected() { if (connected === this) connected = null }
    override fun onDestroy() { if (connected === this) connected = null; super.onDestroy() }

    companion object {
        @Volatile private var connected: SurfaceNotificationListener? = null
        private const val TEXT_LIMIT = 300

        /** Whether the rider has switched on notification access for Surface. */
        fun hasAccess(context: Context): Boolean {
            val enabled = Settings.Secure.getString(context.contentResolver, "enabled_notification_listeners") ?: return false
            val mine = ComponentName(context, SurfaceNotificationListener::class.java)
            return enabled.split(':').any { ComponentName.unflattenFromString(it) == mine }
        }

        /** A locked phone with no headset keeps messages to itself: anyone nearby could ask. */
        private fun keptPrivate(context: Context): Boolean {
            if (!context.getSystemService(KeyguardManager::class.java).isDeviceLocked) return false
            val personal = setOf(
                AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET,
                AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET,
                AudioDeviceInfo.TYPE_HEARING_AID,
            )
            return context.getSystemService(AudioManager::class.java).getDevices(AudioManager.GET_DEVICES_OUTPUTS).none { it.type in personal }
        }

        fun read(context: Context, limit: Int, app: String): JSONObject {
            val listener = connected
            if (!hasAccess(context) || listener == null) return JSONObject().put("status", "no_access")
            if (keptPrivate(context)) return JSONObject().put("status", "locked")
            val posted = try { listener.activeNotifications ?: emptyArray() } catch (_: SecurityException) { emptyArray<StatusBarNotification>() }
            val ranking = try { listener.currentRanking } catch (_: Exception) { null }
            val now = System.currentTimeMillis()
            var hidden = 0
            val shown = ArrayList<JSONObject>()
            for (entry in posted.sortedByDescending { it.postTime }) {
                val notification = entry.notification
                if (entry.packageName == context.packageName || entry.isOngoing) continue
                if (notification.flags and Notification.FLAG_GROUP_SUMMARY != 0) continue
                if (notification.category == Notification.CATEGORY_TRANSPORT || notification.extras.containsKey(Notification.EXTRA_MEDIA_SESSION)) continue
                val rank = Ranking()
                val onLockScreen = if (ranking != null && ranking.getRanking(entry.key, rank)) rank.lockscreenVisibilityOverride else Ranking.VISIBILITY_NO_OVERRIDE
                if (notification.visibility == Notification.VISIBILITY_SECRET || onLockScreen == Notification.VISIBILITY_SECRET || onLockScreen == Notification.VISIBILITY_PRIVATE) {
                    hidden++
                    continue
                }
                val name = Apps.name(context, entry.packageName)
                if (app.isNotBlank() && !name.contains(app.trim(), ignoreCase = true)) continue
                val extras = notification.extras
                val title = (extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE) ?: extras.getCharSequence(Notification.EXTRA_TITLE))?.toString().orEmpty()
                val text = (extras.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: extras.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty()
                if (title.isBlank() && text.isBlank()) continue
                if (shown.size >= limit) continue
                shown += JSONObject()
                    .put("app", name)
                    .put("title", title.take(120))
                    .put("text", withoutCodes(text).take(TEXT_LIMIT))
                    .put("age_s", ((now - entry.postTime) / 1000).coerceAtLeast(0))
            }
            return JSONObject().put("status", "ok").put("notifications", JSONArray(shown)).put("hidden", hidden)
        }

        private val codeWords = Regex("(?i)\\b(code|otp|passcode|password|verification|verify|pin|2fa|one[- ]time)\\b")
        private val digits = Regex("\\b\\d[\\d -]{2,9}\\d\\b")

        /** Sign-in codes stay on the phone: the digits are taken out before anything is read. */
        fun withoutCodes(text: String): String = if (codeWords.containsMatchIn(text)) digits.replace(text, "(a code, not read out)") else text
    }
}
