package com.cloudsurf.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun SettingsScreen(settings: SurfaceSettingsStore, isServerReachable: Boolean) {
    SurfaceScreen(title = "Settings", eyebrow = "Connection & preferences", content = listOf<@Composable () -> Unit>(
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text("Navigation provider", color = SurfaceTheme.accentText, fontSize = 12.sp)
                        SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                            NavigationProvider.entries.forEachIndexed { index, provider ->
                                SegmentedButton(
                                    selected = settings.navigationProvider == provider,
                                    onClick = { settings.navigationProvider = provider; settings.save() },
                                    shape = SegmentedButtonDefaults.itemShape(index, NavigationProvider.entries.size)
                                ) { Text(provider.label, fontSize = 11.sp) }
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        Text("Camera alerts", color = Color.White)
                        Switch(
                            checked = settings.cameraAlertsEnabled,
                            onCheckedChange = { settings.cameraAlertsEnabled = it; settings.save() }
                        )
                    }
                }
            },
            {
                SurfaceCard {
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        Text("Overspeed alerts", color = Color.White)
                        Switch(
                            checked = settings.overspeedAlertsEnabled,
                            onCheckedChange = { settings.overspeedAlertsEnabled = it; settings.save() }
                        )
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text("Connection", color = SurfaceTheme.accentText, fontSize = 12.sp)
                        OutlinedTextField(
                            value = settings.serverUrl,
                            onValueChange = { settings.serverUrl = it },
                            label = { Text("HUD server URL") },
                            modifier = Modifier.fillMaxWidth()
                        )
                        Text(
                            "Enter the HUD server's local address, e.g. http://192.168.4.20:8787",
                            color = SurfaceTheme.muted,
                            fontSize = 12.sp
                        )
                        Text(
                            if (isServerReachable) "Telemetry connected" else "Telemetry not connected",
                            color = if (isServerReachable) SurfaceTheme.success else SurfaceTheme.warning,
                            fontSize = 13.sp
                        )
                    }
                }
            },
            {
                Button(
                    onClick = { settings.save() },
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent)
                ) { Text("Save settings") }
            }
        )
    )
}
