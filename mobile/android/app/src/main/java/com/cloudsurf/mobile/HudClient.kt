package com.cloudsurf.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.util.concurrent.TimeUnit

/** Talks to the same Rust HUD server the iOS app uses. */
class HudClient(private val baseUrl: String) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val client = OkHttpClient.Builder()
        .connectTimeout(4, TimeUnit.SECONDS)
        .readTimeout(4, TimeUnit.SECONDS)
        .build()

    sealed class Result<T> {
        data class Success<T>(val value: T) : Result<T>()
        data class Failure<T>(val message: String) : Result<T>()
    }

    suspend fun postFrame(telemetry: HudTelemetry): Result<HudFramePacket> = withContext(Dispatchers.IO) {
        try {
            val body = json.encodeToString(telemetry).toRequestBody("application/json".toMediaType())
            val request = Request.Builder().url("$baseUrl/frame").post(body).build()
            client.newCall(request).execute().use { response ->
                val text = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext Result.Failure("HUD server returned ${response.code}")
                }
                Result.Success(json.decodeFromString<HudFramePacket>(text))
            }
        } catch (error: IOException) {
            Result.Failure(error.message ?: "Could not reach the HUD server")
        } catch (error: Exception) {
            Result.Failure(error.message ?: "Could not read the HUD server response")
        }
    }

    suspend fun communitySearch(countryCode: String, radiusKm: Double): Result<String> = withContext(Dispatchers.IO) {
        try {
            val payload = """{"country":"$countryCode","latitude":null,"longitude":null,"radius_km":$radiusKm}"""
            val body = payload.toRequestBody("application/json".toMediaType())
            val request = Request.Builder().url("$baseUrl/api/community/search").post(body).build()
            client.newCall(request).execute().use { response ->
                val text = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    return@withContext Result.Failure("HUD server returned ${response.code}")
                }
                Result.Success(text)
            }
        } catch (error: IOException) {
            Result.Failure(error.message ?: "Could not reach the HUD server")
        }
    }
}
