package com.cloudsurf.mobile

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Mirrors the iOS `CloudSurfAppModel` persisted settings. */
class SurfaceSettingsStore(context: Context) {
    private val prefs: SharedPreferences =
        context.getSharedPreferences("surface.settings", Context.MODE_PRIVATE)

    var serverUrl: String by mutableStateOf(
        prefs.getString(KEY_SERVER_URL, null) ?: "http://localhost:8787"
    )
    var navigationProvider: NavigationProvider by mutableStateOf(
        NavigationProvider.fromRawValue(prefs.getString(KEY_NAV_PROVIDER, null) ?: "apple_maps")
    )
    /** The one-screen voice app. Turn off to use the full app with all its tabs. */
    var simpleMode: Boolean by mutableStateOf(prefs.getBoolean(KEY_SIMPLE_MODE, true))
    var speedUnit: String by mutableStateOf(prefs.getString(KEY_SPEED_UNIT, null) ?: "km/h")
    var cameraAlertsEnabled: Boolean by mutableStateOf(prefs.getBoolean(KEY_CAMERA_ALERTS, true))
    var overspeedAlertsEnabled: Boolean by mutableStateOf(prefs.getBoolean(KEY_OVERSPEED_ALERTS, true))

    fun save() {
        prefs.edit()
            .putString(KEY_SERVER_URL, serverUrl)
            .putString(KEY_NAV_PROVIDER, navigationProvider.rawValue)
            .putString(KEY_SPEED_UNIT, speedUnit)
            .putBoolean(KEY_SIMPLE_MODE, simpleMode)
            .putBoolean(KEY_CAMERA_ALERTS, cameraAlertsEnabled)
            .putBoolean(KEY_OVERSPEED_ALERTS, overspeedAlertsEnabled)
            .apply()
    }

    companion object {
        private const val KEY_SERVER_URL = "server_url"
        private const val KEY_NAV_PROVIDER = "navigation_provider"
        private const val KEY_SPEED_UNIT = "speed_unit"
        private const val KEY_SIMPLE_MODE = "simple_mode"
        private const val KEY_CAMERA_ALERTS = "camera_alerts"
        private const val KEY_OVERSPEED_ALERTS = "overspeed_alerts"
    }
}
