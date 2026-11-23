package com.cloudsurf.mobile

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

@Serializable
data class RiderProfileData(
    val name: String = "",
    val phone: String = "",
    val email: String = "",
    val emergencyName: String = "",
    val emergencyPhone: String = ""
)

/** Mirrors the iOS `RiderProfileStore`. */
class RiderProfileStore(context: Context) {
    private val prefs = context.getSharedPreferences("surface.rider_profile", Context.MODE_PRIVATE)
    private val json = Json { ignoreUnknownKeys = true }

    var profile: RiderProfileData by mutableStateOf(load())

    fun save() {
        prefs.edit().putString(KEY, json.encodeToString(profile)).apply()
    }

    private fun load(): RiderProfileData {
        val raw = prefs.getString(KEY, null) ?: return RiderProfileData()
        return try {
            json.decodeFromString(raw)
        } catch (error: Exception) {
            RiderProfileData()
        }
    }

    companion object {
        private const val KEY = "profile"
    }
}

object RiderProfileValidation {
    fun isValidEmail(value: String): Boolean {
        val trimmed = value.trim()
        if (trimmed.isEmpty()) return true
        val atIndex = trimmed.indexOf('@')
        if (atIndex < 0) return false
        val domain = trimmed.substring(atIndex + 1)
        return domain.contains('.') && domain.length > 2
    }

    fun isValidPhone(value: String): Boolean {
        val trimmed = value.trim()
        if (trimmed.isEmpty()) return true
        return trimmed.count { it.isDigit() } >= 7
    }
}
