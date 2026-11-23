package com.cloudsurf.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private data class DemoHazard(val material: String, val distanceM: Int)
private data class DemoProximityAlert(
    val direction: String,
    val distanceM: Int,
    val closingSpeedKmh: Int,
    val severity: String,
    val message: String
)

private data class SafetyDemoStep(
    val title: String,
    val narrative: String,
    val priority: String,
    val speedKmh: Int,
    val speedLimitKmh: Int,
    val hazards: List<DemoHazard>,
    val proximityAlert: DemoProximityAlert?
)

/** Mirrors the iOS `RiderSafetyDemoView`: the same scripted replay of the
 * backend safety-alert algorithm, available without a network connection. */
private val safetyDemoSteps = listOf(
    SafetyDemoStep(
        "Baseline ride",
        "Rider heading north at 40 km/h. No hazards or vehicle threats nearby.",
        "normal", 40, 50, emptyList(), null
    ),
    SafetyDemoStep(
        "Water detected ahead",
        "Front sensor spots water on the road 50 m ahead.",
        "surface_hazard", 35, 50, listOf(DemoHazard("water", 50)), null
    ),
    SafetyDemoStep(
        "Hazard stays relevant",
        "The rider has moved closer. The hazard stays tracked even without a fresh sensor hit, now 33 m ahead.",
        "surface_hazard", 30, 50, listOf(DemoHazard("water", 33)), null
    ),
    SafetyDemoStep(
        "Vehicle closing fast from behind",
        "A car closes to 9 m behind, 28 km/h faster than the rider. Critical alert.",
        "vehicle_threat_critical", 30, 50, listOf(DemoHazard("water", 33)),
        DemoProximityAlert("rear", 9, 28, "critical", "Vehicle closing fast behind you: 9 m, 28 km/h faster than you")
    ),
    SafetyDemoStep(
        "Vehicle drifting close on the left",
        "A car approaches on the left at 25 m, closing moderately. Warning alert.",
        "vehicle_threat_warning", 30, 50, listOf(DemoHazard("water", 33)),
        DemoProximityAlert("left", 25, 14, "warning", "Vehicle approaching on your left: 25 m away")
    ),
    SafetyDemoStep(
        "Clear",
        "The rider has passed the hazard and no vehicle threat remains.",
        "normal", 32, 50, emptyList(), null
    )
)

@Composable
fun SafetyDemoScreen() {
    var stepIndex by remember { mutableIntStateOf(0) }
    val step = safetyDemoSteps[stepIndex]

    val priorityLabel = when (step.priority) {
        "vehicle_threat_critical" -> "Vehicle threat"
        "vehicle_threat_warning" -> "Vehicle warning"
        "surface_hazard" -> "Surface hazard"
        else -> "Normal"
    }
    val priorityColor = when (step.priority) {
        "vehicle_threat_critical" -> SurfaceTheme.accent
        "vehicle_threat_warning" -> SurfaceTheme.warning
        "surface_hazard" -> SurfaceTheme.warning
        else -> SurfaceTheme.success
    }
    val proximityColor = when (step.proximityAlert?.severity) {
        "critical" -> SurfaceTheme.accent
        "warning" -> SurfaceTheme.warning
        else -> SurfaceTheme.success
    }

    SurfaceScreen(
        title = "Rider Safety Demo",
        eyebrow = "Live alert simulation",
        content = listOf(
            {
                Text(
                    "This replays the same backend algorithm as demo_hazards.sh: route-relevant road hazards and fast-approaching vehicle alerts, running locally in the app.",
                    color = SurfaceTheme.muted,
                    fontSize = 13.sp
                )
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            "STEP ${stepIndex + 1} OF ${safetyDemoSteps.size}",
                            color = SurfaceTheme.accent,
                            fontWeight = FontWeight.Bold,
                            fontSize = 11.sp
                        )
                        Text(step.title, color = Color.White, fontWeight = FontWeight.Bold, fontSize = 18.sp)
                        Text(step.narrative, color = SurfaceTheme.muted, fontSize = 13.sp)
                        Row(horizontalArrangement = Arrangement.SpaceBetween, modifier = Modifier.fillMaxWidth()) {
                            Text("${step.speedKmh} km/h", color = SurfaceTheme.muted, fontSize = 12.sp)
                            Text("Limit ${step.speedLimitKmh} km/h", color = SurfaceTheme.muted, fontSize = 12.sp)
                        }
                    }
                }
            },
            {
                SurfaceStatusBadge(text = priorityLabel, color = priorityColor)
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Nearby road hazards", color = Color.White, fontWeight = FontWeight.SemiBold)
                        if (step.hazards.isEmpty()) {
                            Text("None nearby", color = SurfaceTheme.muted, fontSize = 13.sp)
                        } else {
                            step.hazards.forEach { hazard ->
                                Row(horizontalArrangement = Arrangement.SpaceBetween, modifier = Modifier.fillMaxWidth()) {
                                    Text(hazard.material.replaceFirstChar { it.uppercase() }, color = Color.White, fontSize = 14.sp)
                                    Text("${hazard.distanceM} m ahead", color = SurfaceTheme.muted, fontSize = 13.sp)
                                }
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Vehicle proximity", color = Color.White, fontWeight = FontWeight.SemiBold)
                        val alert = step.proximityAlert
                        if (alert == null) {
                            Text("Clear", color = SurfaceTheme.muted, fontSize = 13.sp)
                        } else {
                            Text(alert.message, color = Color.White, fontSize = 14.sp)
                            Text(
                                "${alert.severity.replaceFirstChar { it.uppercase() }} \u00b7 ${alert.closingSpeedKmh} km/h closing",
                                color = proximityColor,
                                fontSize = 12.sp
                            )
                        }
                    }
                }
            },
            {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
                    Button(
                        onClick = { if (stepIndex > 0) stepIndex-- },
                        enabled = stepIndex > 0,
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.elevated)
                    ) { Text("Back") }
                    Button(
                        onClick = { if (stepIndex < safetyDemoSteps.size - 1) stepIndex++ },
                        enabled = stepIndex < safetyDemoSteps.size - 1,
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent)
                    ) { Text("Next") }
                }
            },
            {
                Button(
                    onClick = { stepIndex = 0 },
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.elevated)
                ) { Text("Restart demo") }
            }
        )
    )
}
