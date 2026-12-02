package com.cloudsurf.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.content.pm.PackageManager
import android.os.Looper
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.google.android.gms.location.LocationCallback
import com.google.android.gms.location.LocationRequest
import com.google.android.gms.location.LocationResult
import com.google.android.gms.location.LocationServices
import com.google.android.gms.location.Priority
import kotlinx.coroutines.launch
@SuppressLint("MissingPermission")
@Composable
fun RideScreen(
    settings: SurfaceSettingsStore,
    voiceAssistant: VoiceAssistantClient,
    onStartVoice: () -> Unit,
    onReachabilityChanged: (Boolean) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val tokenStore = remember { SessionTokenStore(context) }
    val hudClient = remember(settings.serverUrl) { HudClient(settings.serverUrl) { tokenStore.token } }

    var isRunning by remember { mutableStateOf(false) }
    var statusText by remember { mutableStateOf("Ready to ride") }
    var packet by remember { mutableStateOf<HudFramePacket?>(null) }
    var hasLocationPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_FINE_LOCATION) ==
                PackageManager.PERMISSION_GRANTED
        )
    }

    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        hasLocationPermission = granted
        if (!granted) statusText = "Location permission is required to start a ride."
    }

    val fusedLocationClient = remember { LocationServices.getFusedLocationProviderClient(context) }

    DisposableEffect(isRunning, hasLocationPermission) {
        if (!isRunning || !hasLocationPermission) {
            return@DisposableEffect onDispose { }
        }

        val request = LocationRequest.Builder(Priority.PRIORITY_HIGH_ACCURACY, 2_000L).build()
        val callback = object : LocationCallback() {
            override fun onLocationResult(result: LocationResult) {
                val location = result.lastLocation ?: return
                val telemetry = HudTelemetry(
                    timestampUnix = System.currentTimeMillis() / 1000,
                    gps = GpsFix(
                        latitude = location.latitude,
                        longitude = location.longitude,
                        speedKmh = (location.speed.takeIf { it >= 0f } ?: 0f) * 3.6,
                        accuracyM = location.accuracy.toDouble(),
                        ageSeconds = 0.0,
                        headingDeg = if (location.hasBearing()) location.bearing.toDouble() else null
                    ),
                    road = RoadContext(speedLimitKmh = null, jurisdiction = "unknown", source = "android-no-road-law-provider"),
                    navigationProvider = settings.navigationProvider.rawValue
                )
                scope.launch {
                    when (val result = hudClient.postFrame(telemetry)) {
                        is HudClient.Result.Success -> {
                            packet = result.value
                            onReachabilityChanged(true)
                            statusText = "Connected \u00b7 ${settings.navigationProvider.label}"
                        }
                        is HudClient.Result.Failure -> {
                            onReachabilityChanged(false)
                            statusText = result.message
                        }
                    }
                }
            }
        }
        fusedLocationClient.requestLocationUpdates(request, callback, Looper.getMainLooper())
        onDispose { fusedLocationClient.removeLocationUpdates(callback) }
    }

    val frame = packet?.frame

    SurfaceScreen(
        title = "Ride",
        eyebrow = "Live telemetry",
        content = listOf(
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text(statusText, color = SurfaceTheme.muted, fontSize = 13.sp)
                        Button(
                            onClick = {
                                if (!hasLocationPermission) {
                                    permissionLauncher.launch(Manifest.permission.ACCESS_FINE_LOCATION)
                                    return@Button
                                }
                                isRunning = !isRunning
                                statusText = if (isRunning) "Starting\u2026" else "Ready to ride"
                            },
                            modifier = Modifier.fillMaxWidth(),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (isRunning) SurfaceTheme.elevated else SurfaceTheme.accent
                            )
                        ) { Text(if (isRunning) "Stop ride" else "Start ride") }
                    }
                }
            },
            {
                SurfaceCard {
                    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Talk to Marie", color = Color.White, fontWeight = FontWeight.SemiBold)
                            Text(voiceAssistant.statusMessage, color = SurfaceTheme.muted, fontSize = 12.sp)
                        }
                        Button(
                            onClick = {
                                if (voiceAssistant.state == VoiceAssistantState.IDLE || voiceAssistant.state == VoiceAssistantState.ERROR) {
                                    onStartVoice()
                                } else {
                                    voiceAssistant.stop()
                                }
                            },
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (voiceAssistant.state == VoiceAssistantState.IDLE || voiceAssistant.state == VoiceAssistantState.ERROR) SurfaceTheme.accent else SurfaceTheme.elevated
                            )
                        ) {
                            Text(if (voiceAssistant.state == VoiceAssistantState.IDLE || voiceAssistant.state == VoiceAssistantState.ERROR) "Talk" else "Stop")
                        }
                    }
                }
            },
            {
                frame?.speedKmh?.let { speed ->
                    SurfaceCard {
                        Row(horizontalArrangement = Arrangement.SpaceBetween, modifier = Modifier.fillMaxWidth()) {
                            Text("${speed.toInt()} km/h", color = Color.White, fontWeight = FontWeight.Bold, fontSize = 22.sp)
                            frame.speedLimitKmh?.let { limit -> Text("Limit ${limit.toInt()} km/h", color = SurfaceTheme.muted, fontSize = 13.sp) }
                        }
                    }
                } ?: SurfaceEmptyState("No telemetry yet", "Start a ride to stream live speed and safety alerts.")
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Nearby road hazards", color = Color.White, fontWeight = FontWeight.SemiBold)
                        val hazards = frame?.nearbyHazards.orEmpty()
                        if (hazards.isEmpty()) {
                            Text("None nearby", color = SurfaceTheme.muted, fontSize = 13.sp)
                        } else {
                            hazards.forEach { hazard ->
                                Text(hazard.message, color = SurfaceTheme.warning, fontSize = 13.sp)
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Vehicle proximity", color = Color.White, fontWeight = FontWeight.SemiBold)
                        val proximity = frame?.proximityAlert
                        if (proximity == null) {
                            Text("Clear", color = SurfaceTheme.muted, fontSize = 13.sp)
                        } else {
                            Text(
                                proximity.message,
                                color = if (proximity.severity == "critical") SurfaceTheme.accent else SurfaceTheme.warning,
                                fontSize = 13.sp
                            )
                        }
                    }
                }
            }
        )
    )
}
