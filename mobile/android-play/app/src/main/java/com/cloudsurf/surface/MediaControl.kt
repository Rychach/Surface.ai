package com.cloudsurf.surface

import android.content.ComponentName
import android.content.Context
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.SystemClock
import android.view.KeyEvent
import org.json.JSONObject

/**
 * Whatever music or podcast app is playing on the phone: what it is playing,
 * and pause, play, next and previous.
 *
 * Seeing other apps' players needs notification access. Without it the app
 * can still press the phone's media keys, which the playing app obeys, but it
 * cannot say what is playing.
 */
object MediaControl {
    private fun player(context: Context): MediaController? {
        if (!SurfaceNotificationListener.hasAccess(context)) return null
        val sessions = try {
            context.getSystemService(MediaSessionManager::class.java)
                .getActiveSessions(ComponentName(context, SurfaceNotificationListener::class.java))
        } catch (_: SecurityException) {
            return null
        }
        // Not this app's own conversation, which Android also counts as a player.
        val others = sessions.filter { it.packageName != context.packageName }
        return others.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PLAYING } ?: others.firstOrNull()
    }

    fun nowPlaying(context: Context): JSONObject {
        if (!SurfaceNotificationListener.hasAccess(context)) return JSONObject().put("status", "no_access")
        val player = player(context)
        val about = player?.metadata
        val title = about?.getString(MediaMetadata.METADATA_KEY_TITLE) ?: about?.getString(MediaMetadata.METADATA_KEY_DISPLAY_TITLE)
        if (player == null || title.isNullOrBlank()) return JSONObject().put("status", "nothing")
        return JSONObject()
            .put("status", "ok")
            .put("title", title)
            .put("artist", about?.getString(MediaMetadata.METADATA_KEY_ARTIST) ?: about?.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST) ?: "")
            .put("album", about?.getString(MediaMetadata.METADATA_KEY_ALBUM) ?: "")
            .put("app", Apps.name(context, player.packageName))
            .put("playing", player.playbackState?.state == PlaybackState.STATE_PLAYING)
    }

    fun control(context: Context, action: String): JSONObject {
        val key = when (action) {
            "play" -> KeyEvent.KEYCODE_MEDIA_PLAY
            "pause" -> KeyEvent.KEYCODE_MEDIA_PAUSE
            "next" -> KeyEvent.KEYCODE_MEDIA_NEXT
            "previous" -> KeyEvent.KEYCODE_MEDIA_PREVIOUS
            else -> return JSONObject().put("status", "unavailable")
        }
        val player = player(context)
        if (player != null) {
            when (action) {
                "play" -> player.transportControls.play()
                "pause" -> player.transportControls.pause()
                "next" -> player.transportControls.skipToNext()
                else -> player.transportControls.skipToPrevious()
            }
            return JSONObject().put("status", "ok").put("app", Apps.name(context, player.packageName))
        }
        val audio = context.getSystemService(AudioManager::class.java)
        // Nothing has played since the phone started: a key press would go nowhere.
        if (SurfaceNotificationListener.hasAccess(context) || (!audio.isMusicActive && action != "play")) {
            return JSONObject().put("status", "no_player")
        }
        val now = SystemClock.uptimeMillis()
        audio.dispatchMediaKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, key, 0))
        audio.dispatchMediaKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP, key, 0))
        return JSONObject().put("status", "sent_key").put("app", "")
    }
}

/** App names as the rider knows them ("Messages", not "com.google.android.apps.messaging"). */
object Apps {
    fun name(context: Context, packageName: String): String = try {
        val manager = context.packageManager
        manager.getApplicationLabel(manager.getApplicationInfo(packageName, 0)).toString()
    } catch (_: Exception) {
        packageName.substringAfterLast('.').replaceFirstChar { it.uppercase() }
    }
}
