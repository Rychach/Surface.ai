package com.cloudsurf.mobile

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey

/**
 * Stores only the backend session token, encrypted at rest via the Android
 * Keystore. No password or TOTP secret is ever kept on the device after
 * enrollment completes. Account display info (name/email) is not
 * sensitive and is kept in plain SharedPreferences.
 */
class SessionTokenStore(context: Context) {
    private val masterKey = MasterKey.Builder(context).setKeyScheme(MasterKey.KeyScheme.AES256_GCM).build()
    private val encryptedPrefs: SharedPreferences = EncryptedSharedPreferences.create(
        context,
        "surface.session",
        masterKey,
        EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
        EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM
    )
    private val accountPrefs: SharedPreferences = context.getSharedPreferences("surface.account", Context.MODE_PRIVATE)

    var token: String?
        get() = encryptedPrefs.getString(KEY_TOKEN, null)
        set(value) {
            if (value == null) {
                encryptedPrefs.edit().remove(KEY_TOKEN).apply()
            } else {
                encryptedPrefs.edit().putString(KEY_TOKEN, value).apply()
            }
        }

    var accountEmail: String
        get() = accountPrefs.getString(KEY_EMAIL, "") ?: ""
        set(value) = accountPrefs.edit().putString(KEY_EMAIL, value).apply()

    var accountName: String
        get() = accountPrefs.getString(KEY_NAME, "") ?: ""
        set(value) = accountPrefs.edit().putString(KEY_NAME, value).apply()

    fun clear() {
        token = null
        accountPrefs.edit().clear().apply()
    }

    companion object {
        private const val KEY_TOKEN = "session_token"
        private const val KEY_EMAIL = "email"
        private const val KEY_NAME = "name"
    }
}
