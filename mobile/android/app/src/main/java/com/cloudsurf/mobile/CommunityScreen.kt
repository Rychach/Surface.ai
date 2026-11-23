package com.cloudsurf.mobile

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

private data class CommunityGroup(val name: String, val subtitle: String, val url: String, val eventsUrl: String)

private val featuredGroups = listOf(
    CommunityGroup(
        "Motorcycle Riders Group",
        "Facebook motorcycle community",
        "https://www.facebook.com/groups/2355724902/",
        "https://www.facebook.com/groups/2355724902/events/"
    ),
    CommunityGroup(
        "Bay Area Motorcycle Riders",
        "Facebook motorcycle community",
        "https://www.facebook.com/groups/899110030111822/",
        "https://www.facebook.com/groups/899110030111822/events/"
    ),
    CommunityGroup(
        "Bay Area Riders Forum",
        "Bay Area rider discussions",
        "https://www.facebook.com/groups/bayarearidersforum/",
        "https://www.facebook.com/groups/bayarearidersforum/events/"
    ),
    CommunityGroup(
        "East Bay Group Rides",
        "East Bay group rides",
        "https://www.facebook.com/groups/1476084852690265/",
        "https://www.facebook.com/groups/1476084852690265/events/"
    )
)

@Composable
fun CommunityScreen(hudClient: HudClient) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var country by remember { mutableStateOf("US") }
    var radius by remember { mutableStateOf(50f) }
    var isLoading by remember { mutableStateOf(false) }
    var errorMessage by remember { mutableStateOf<String?>(null) }
    var resultSummary by remember { mutableStateOf<String?>(null) }

    val sections = mutableListOf<@Composable () -> Unit>(
        {
            SurfaceCard {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("Discover rides", color = SurfaceTheme.accentText, fontSize = 12.sp)
                    OutlinedTextField(
                        value = country,
                        onValueChange = { country = it },
                        label = { Text("Country code") },
                        modifier = Modifier.fillMaxWidth()
                    )
                    Text("Search radius: ${radius.toInt()} km", color = SurfaceTheme.muted, fontSize = 12.sp)
                    Slider(value = radius, onValueChange = { radius = it }, valueRange = 5f..500f)
                    Button(
                        onClick = {
                            isLoading = true
                            errorMessage = null
                            scope.launch {
                                val result = hudClient.communitySearch(country, radius.toDouble())
                                isLoading = false
                                when (result) {
                                    is HudClient.Result.Success -> resultSummary = result.value
                                    is HudClient.Result.Failure -> errorMessage = result.message
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                        colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent)
                    ) {
                        if (isLoading) {
                            CircularProgressIndicator(modifier = Modifier.size(18.dp), color = Color.White)
                        } else {
                            Text("Find public rides")
                        }
                    }
                    errorMessage?.let { Text(it, color = Color(0xFFFF5A5F), fontSize = 12.sp) }
                    resultSummary?.let { Text(it, color = SurfaceTheme.muted, fontSize = 12.sp) }
                }
            }
        },
        {
            Text("FACEBOOK RIDING GROUPS", color = SurfaceTheme.accentText, fontSize = 12.sp)
        }
    )

    featuredGroups.forEach { group ->
        sections.add {
            SurfaceCard {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(group.name, color = Color.White, fontSize = 15.sp)
                    Text(group.subtitle, color = SurfaceTheme.muted, fontSize = 12.sp)
                    Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                        Text(
                            "Open group",
                            color = SurfaceTheme.information,
                            fontSize = 13.sp,
                            modifier = Modifier.clickable {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(group.url)))
                            }
                        )
                        Text(
                            "View events",
                            color = SurfaceTheme.information,
                            fontSize = 13.sp,
                            modifier = Modifier.clickable {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(group.eventsUrl)))
                            }
                        )
                    }
                }
            }
        }
    }

    SurfaceScreen(title = "Discover", eyebrow = "Surface community", content = sections)
}
