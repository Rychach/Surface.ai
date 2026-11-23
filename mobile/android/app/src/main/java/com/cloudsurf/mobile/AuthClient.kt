package com.cloudsurf.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.util.concurrent.TimeUnit

class AuthClientException(message: String) : Exception(message)

/** Talks to the Rust backend's mandatory-MFA account endpoints. */
class AuthClient(private val baseUrl: String) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val client = OkHttpClient.Builder()
        .connectTimeout(8, TimeUnit.SECONDS)
        .readTimeout(8, TimeUnit.SECONDS)
        .build()

    suspend fun register(name: String, email: String, password: String): RegisterResponse =
        post("api/auth/register", RegisterRequest(name, email, password))

    suspend fun confirmEnrollment(pendingToken: String, code: String): EnrollmentCompleteResponse =
        post("api/auth/mfa/enroll/confirm", ConfirmEnrollmentRequest(pendingToken, code))

    suspend fun login(email: String, password: String): LoginChallengeResponse =
        post("api/auth/login", LoginRequest(email, password))

    suspend fun verifyMfa(pendingToken: String, code: String): AuthResponse =
        post("api/auth/mfa/verify", VerifyMfaRequest(pendingToken, code))

    suspend fun logout(token: String) = withContext(Dispatchers.IO) {
        try {
            val request = Request.Builder()
                .url("${baseUrl.trimEnd('/')}/api/auth/logout")
                .post("".toRequestBody())
                .addHeader("Authorization", "Bearer $token")
                .build()
            client.newCall(request).execute().close()
        } catch (_: Exception) {
            // Best-effort; local session is cleared regardless.
        }
    }

    private suspend inline fun <reified Body, reified Response> post(path: String, body: Body): Response =
        withContext(Dispatchers.IO) {
            val requestBody = json.encodeToString(body).toRequestBody("application/json".toMediaType())
            val request = Request.Builder().url("${baseUrl.trimEnd('/')}/$path").post(requestBody).build()
            val response = try {
                client.newCall(request).execute()
            } catch (error: Exception) {
                throw AuthClientException("Could not reach the server: ${error.message}")
            }
            response.use {
                val text = it.body?.string().orEmpty()
                if (!it.isSuccessful) {
                    val message = try {
                        json.decodeFromString<AuthErrorBody>(text).error
                    } catch (_: Exception) {
                        "Request failed with status ${it.code}."
                    }
                    throw AuthClientException(message)
                }
                json.decodeFromString(text)
            }
        }
}
