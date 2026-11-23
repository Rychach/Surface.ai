package com.cloudsurf.mobile

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Mirrors the Rust `hud::GpsFix` / iOS `GPSFix` JSON schema. */
@Serializable
data class GpsFix(
    val latitude: Double,
    val longitude: Double,
    @SerialName("speed_kmh") val speedKmh: Double,
    @SerialName("accuracy_m") val accuracyM: Double,
    @SerialName("age_seconds") val ageSeconds: Double,
    @SerialName("heading_deg") val headingDeg: Double? = null
)

/** Mirrors the Rust `hud::RoadContext` JSON schema. */
@Serializable
data class RoadContext(
    @SerialName("speed_limit_kmh") val speedLimitKmh: Double? = null,
    val jurisdiction: String,
    val source: String
)

/** Mirrors the Rust `surface::SurfaceHazardObservation` JSON schema. */
@Serializable
data class SurfaceHazardObservation(
    val material: String,
    val confidence: Float,
    @SerialName("distance_m") val distanceM: Float,
    @SerialName("sensor_id") val sensorId: String,
    @SerialName("timestamp_unix") val timestampUnix: Long
)

/** Mirrors the Rust `proximity::ProximityThreatObservation` JSON schema. */
@Serializable
data class ProximityThreatObservation(
    val direction: String,
    @SerialName("distance_m") val distanceM: Float,
    @SerialName("closing_speed_kmh") val closingSpeedKmh: Float,
    val confidence: Float,
    @SerialName("sensor_id") val sensorId: String,
    @SerialName("timestamp_unix") val timestampUnix: Long
)

/** Mirrors the Rust `hud::HudInput` JSON schema posted to `POST /frame`. */
@Serializable
data class HudTelemetry(
    @SerialName("timestamp_unix") val timestampUnix: Long,
    val gps: GpsFix,
    val road: RoadContext,
    @SerialName("navigation_provider") val navigationProvider: String,
    @SerialName("surface_observation") val surfaceObservation: SurfaceHazardObservation? = null,
    @SerialName("proximity_observation") val proximityObservation: ProximityThreatObservation? = null
)

/** Mirrors the Rust `route_safety::RouteHazardAlert` returned in `nearby_hazards`. */
@Serializable
data class RouteHazardAlert(
    val material: String,
    @SerialName("distance_m") val distanceM: Double,
    @SerialName("bearing_deg") val bearingDeg: Double,
    val confidence: Float,
    val message: String
)

/** Mirrors the Rust `proximity::ProximityAlert` returned as `proximity_alert`. */
@Serializable
data class ProximityAlert(
    val direction: String,
    @SerialName("distance_m") val distanceM: Float,
    @SerialName("closing_speed_kmh") val closingSpeedKmh: Float,
    val severity: String,
    val message: String
)

/** Mirrors the Rust `hud::SpeedWarning`. */
@Serializable
data class SpeedWarning(
    @SerialName("over_by_kmh") val overByKmh: Double,
    val message: String
)

/** Mirrors the Rust `hud::HudAlert` (Coyote camera/hazard alert). */
@Serializable
data class CoyoteHudAlert(
    val kind: String,
    @SerialName("distance_m") val distanceM: Double,
    @SerialName("speed_limit_kmh") val speedLimitKmh: Double? = null,
    val message: String
)

/** Mirrors the Rust `hud::Location`. */
@Serializable
data class HudLocation(val latitude: Double, val longitude: Double)

/** Mirrors the Rust `hud::HudFrame` returned inside the `frame` field. */
@Serializable
data class HudFrame(
    @SerialName("timestamp_unix") val timestampUnix: Long,
    @SerialName("speed_kmh") val speedKmh: Double? = null,
    @SerialName("speed_limit_kmh") val speedLimitKmh: Double? = null,
    @SerialName("speed_limit_source") val speedLimitSource: String? = null,
    val jurisdiction: String? = null,
    @SerialName("navigation_provider") val navigationProvider: String? = null,
    @SerialName("surface_hazard") val surfaceHazard: SurfaceHazardObservation? = null,
    @SerialName("nearby_hazards") val nearbyHazards: List<RouteHazardAlert> = emptyList(),
    @SerialName("safety_rating") val safetyRating: Int? = null,
    @SerialName("speed_warning") val speedWarning: SpeedWarning? = null,
    @SerialName("coyote_alert") val coyoteAlert: CoyoteHudAlert? = null,
    @SerialName("proximity_alert") val proximityAlert: ProximityAlert? = null,
    val location: HudLocation? = null
)

/** Mirrors the `hud_transport::encode_phone` response envelope. */
@Serializable
data class HudFramePacket(
    val type: String,
    val priority: String,
    val frame: HudFrame,
    @SerialName("audio_pcm_base64") val audioPcmBase64: String? = null
)

enum class NavigationProvider(val rawValue: String, val label: String) {
    APPLE_MAPS("apple_maps", "Apple Maps"),
    GOOGLE_MAPS("google_maps", "Google Maps"),
    WAZE("waze", "Waze"),
    COYOTE("coyote", "Coyote");

    companion object {
        fun fromRawValue(value: String): NavigationProvider =
            entries.firstOrNull { it.rawValue == value } ?: APPLE_MAPS
    }
}
