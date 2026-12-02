package com.cloudsurf.mobile

import android.annotation.SuppressLint
import android.location.Location
import com.google.android.gms.location.FusedLocationProviderClient
import com.google.android.gms.location.LocationCallback
import com.google.android.gms.location.LocationRequest
import com.google.android.gms.location.LocationResult
import com.google.android.gms.location.Priority
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

@Serializable
data class CoyoteAlert(
    val kind: String,
    @SerialName("distance_m") val distanceM: Double,
    @SerialName("speed_limit_kmh") val speedLimitKmh: Double? = null,
    val confidence: Double
)

@Serializable
data class RoadContext(
    @SerialName("speed_limit_kmh") val speedLimitKmh: Double? = null,
    val jurisdiction: String,
    val source: String
)

@Serializable
data class GpsFix(
    val latitude: Double,
    val longitude: Double,
    @SerialName("speed_kmh") val speedKmh: Double,
    @SerialName("accuracy_m") val accuracyM: Double,
    @SerialName("age_seconds") val ageSeconds: Double
)

@Serializable
data class HudTelemetry(
    @SerialName("timestamp_unix") val timestampUnix: Long,
    val gps: GpsFix,
    val road: RoadContext,
    val coyote: CoyoteAlert? = null
)

interface CoyoteTelemetrySource {
    val latestAlert: CoyoteAlert?
}

interface AuthorizedCoyoteTelemetrySource : CoyoteTelemetrySource {
    fun acceptAuthorizedUpdate(json: String, providerSignature: ByteArray)
}

/** Provider-owned adapter. Verify the signature with the authorized Coyote SDK before calling this method. */
class CoyoteBridge(
    private val verify: (payload: ByteArray, signature: ByteArray) -> Boolean
) : AuthorizedCoyoteTelemetrySource {
    override var latestAlert: CoyoteAlert? = null
        private set

    override fun acceptAuthorizedUpdate(json: String, providerSignature: ByteArray) {
        val payload = json.toByteArray(Charsets.UTF_8)
        require(verify(payload, providerSignature)) { "Invalid Coyote provider signature" }
        val alert = Json.decodeFromString<CoyoteAlert>(json)
        require(alert.distanceM >= 0.0 && alert.confidence in 0.0..1.0) { "Invalid Coyote payload" }
        latestAlert = alert
    }

    fun clear() { latestAlert = null }
}

class CloudSurfLocationService(
    private val locationClient: FusedLocationProviderClient,
    private val serverBaseUrl: String,
    private val coyote: CoyoteTelemetrySource = CoyoteBridge(),
    /** The rider's session token; the server refuses ride frames without one. */
    private val sessionToken: () -> String? = { null }
) {
    private val http = OkHttpClient()
    private val json = Json { ignoreUnknownKeys = true }
    private var speedLimitKmh: Double? = null
    private var jurisdiction: String = "unknown"
    private val callback = object : LocationCallback() {
        override fun onLocationResult(result: LocationResult) {
            result.locations.forEach { post(it) }
        }
    }

    @SuppressLint("MissingPermission")
    fun start() {
        val request = LocationRequest.Builder(Priority.PRIORITY_HIGH_ACCURACY, 1000L)
            .setMinUpdateDistanceMeters(5f)
            .setWaitForAccurateLocation(true)
            .build()
        locationClient.requestLocationUpdates(request, callback, null)
    }

    fun stop() {
        locationClient.removeLocationUpdates(callback)
    }

    fun updateRoad(speedLimitKmh: Double?, jurisdiction: String) {
        this.speedLimitKmh = speedLimitKmh
        this.jurisdiction = jurisdiction
    }

    private fun post(location: Location) {
        val telemetry = HudTelemetry(
            timestampUnix = System.currentTimeMillis() / 1000L,
            gps = GpsFix(
                latitude = location.latitude,
                longitude = location.longitude,
                speedKmh = (location.speed * 3.6f).coerceAtLeast(0f).toDouble(),
                accuracyM = location.accuracy.toDouble(),
                ageSeconds = ((System.currentTimeMillis() - location.time) / 1000.0).coerceAtLeast(0.0)
            ),
            road = RoadContext(speedLimitKmh, jurisdiction, "android-road-law-provider"),
            coyote = coyote.latestAlert
        )
        val body = json.encodeToString(HudTelemetry.serializer(), telemetry)
            .toRequestBody("application/json".toMediaType())
        val request = Request.Builder()
            .url("${serverBaseUrl.trimEnd('/')}/frame")
            .post(body)
            .apply { sessionToken()?.takeIf { it.isNotBlank() }?.let { header("Authorization", "Bearer $it") } }
            .build()
        http.newCall(request).enqueue(object : okhttp3.Callback {
            override fun onFailure(call: okhttp3.Call, e: java.io.IOException) = Unit
            override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) {
                response.close()
            }
        })
    }
}
