package com.cloudsurf.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Inventory2
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material.icons.filled.Place
import androidx.compose.material.icons.filled.Route
import androidx.compose.material.icons.filled.Language
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.WbSunny
import androidx.compose.material.icons.filled.Map
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.OpenInNew
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayCircle
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.VolumeOff
import androidx.compose.material.icons.filled.VolumeUp
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private data class ExampleGroup(val title: String, val phrases: List<String>)

private val exampleGroups = listOf(
    ExampleGroup(
        "Your profile",
        listOf("What's my email address?", "Who is my emergency contact?", "What name is on my account?")
    ),
    ExampleGroup(
        "Your garage",
        listOf("What bikes are in my garage?", "How many motorcycles do I have?")
    ),
    ExampleGroup(
        "Control the app",
        listOf(
            "Open my garage.",
            "Show my profile.",
            "Switch my speed unit to miles per hour.",
            "Use Waze for navigation.",
            "Turn off camera alerts."
        )
    ),
    ExampleGroup(
        "Navigation",
        listOf(
            "Take me to the Eiffel Tower in Paris.",
            "Avoid highways on that route.",
            "Add a stop at Gare du Nord.",
            "Find a gas station near me.",
            "Where am I right now?",
            "Save my home as 1 Main Street, London."
        )
    ),
    ExampleGroup(
        "From the internet",
        listOf("What's the weather in Lisbon right now?", "Search the web for the latest Formula One results.", "Will it rain on my ride today?")
    ),
    ExampleGroup(
        "On the road",
        listOf("What's my current speed?", "Report oil on the road.", "Mute safety alerts.")
    )
)

private fun iconFor(tool: String): ImageVector = when (tool) {
    "get_profile" -> Icons.Filled.Person
    "get_garage" -> Icons.Filled.Inventory2
    "get_device_settings" -> Icons.Filled.Settings
    "get_ride_status" -> Icons.Filled.Speed
    "open_screen" -> Icons.Filled.OpenInNew
    "set_navigation_provider" -> Icons.Filled.Map
    "set_speed_unit" -> Icons.Filled.Speed
    "set_camera_alerts", "set_overspeed_alerts" -> Icons.Filled.Notifications
    "call_emergency_contact" -> Icons.Filled.Call
    "start_navigation" -> Icons.Filled.LocationOn
    "change_route" -> Icons.Filled.Route
    "search_in_maps" -> Icons.Filled.Map
    "save_place" -> Icons.Filled.Place
    "get_my_location" -> Icons.Filled.MyLocation
    "get_current_route" -> Icons.Filled.Route
    "web_search" -> Icons.Filled.Search
    "read_webpage" -> Icons.Filled.Language
    "get_weather" -> Icons.Filled.WbSunny
    "report_road_hazard" -> Icons.Filled.Warning
    "mute_safety_alerts" -> Icons.Filled.VolumeOff
    "unmute_safety_alerts" -> Icons.Filled.VolumeUp
    else -> Icons.Filled.AutoAwesome
}

/**
 * A guided place to try the voice assistant: start/stop, tap-to-try example
 * phrases (which work even without speaking), and a live feed of what the
 * assistant heard, said, and actually did in the app.
 */
@Composable
fun VoiceDemoScreen(voice: VoiceAssistantClient, onStart: () -> Unit) {
    val isIdle = voice.state == VoiceAssistantState.IDLE || voice.state == VoiceAssistantState.ERROR
    val isActive = voice.state == VoiceAssistantState.LISTENING || voice.state == VoiceAssistantState.SPEAKING
    val waitingForWake = voice.handsFree && !voice.isAwake

    fun run(phrase: String) {
        if (isIdle) onStart()
        voice.say(phrase)
    }

    SurfaceScreen(
        title = "Voice assistant",
        eyebrow = "Try it out",
        content = listOf(
            {
                SurfaceCard {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                        Box(
                            modifier = Modifier
                                .size(68.dp)
                                .clip(CircleShape)
                                .background(if (isIdle) SurfaceTheme.accent else SurfaceTheme.elevated)
                                .clickable { if (isIdle) onStart() else voice.stop() },
                            contentAlignment = Alignment.Center
                        ) {
                            if (voice.state == VoiceAssistantState.CONNECTING) {
                                CircularProgressIndicator(modifier = Modifier.size(26.dp), color = Color.White, strokeWidth = 2.dp)
                            } else {
                                Icon(
                                    imageVector = if (isIdle) Icons.Filled.Mic else Icons.Filled.Stop,
                                    contentDescription = if (isIdle) "Start voice assistant" else "Stop voice assistant",
                                    tint = Color.White,
                                    modifier = Modifier.size(30.dp)
                                )
                            }
                        }
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                when (voice.state) {
                                    VoiceAssistantState.IDLE -> "Tap the mic to start"
                                    VoiceAssistantState.CONNECTING -> "Connecting\u2026"
                                    VoiceAssistantState.LISTENING -> if (waitingForWake) "Waiting for \u201CHey Surface\u201D" else "Listening"
                                    VoiceAssistantState.SPEAKING -> "Speaking"
                                    VoiceAssistantState.ERROR -> "Couldn't connect"
                                },
                                color = Color.White,
                                fontWeight = FontWeight.SemiBold,
                                fontSize = 17.sp
                            )
                            Text(
                                when (voice.state) {
                                    VoiceAssistantState.IDLE -> "Then just talk, or tap any example below."
                                    VoiceAssistantState.CONNECTING -> "Opening a secure voice session."
                                    VoiceAssistantState.LISTENING -> if (waitingForWake) "Say \u201CHey Surface\u201D, then ask or give a command." else "Ask a question or give a command."
                                    VoiceAssistantState.SPEAKING -> "Your assistant is answering."
                                    VoiceAssistantState.ERROR -> voice.statusMessage
                                },
                                color = if (voice.state == VoiceAssistantState.ERROR) Color(0xFFFFA626) else SurfaceTheme.muted,
                                fontSize = 12.sp
                            )
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Switch(
                                    checked = voice.handsFree,
                                    onCheckedChange = { voice.updateHandsFree(it) },
                                    colors = SwitchDefaults.colors(checkedTrackColor = SurfaceTheme.accent)
                                )
                                Text("Hands-free: say \u201CHey Surface\u201D", color = SurfaceTheme.muted, fontSize = 12.sp)
                            }
                            if (voice.handsFree) {
                                Text(
                                    if (voice.wakeOnDevice) "\u201CHey Surface\u201D is detected on your phone. Nothing is sent while it waits."
                                    else "\u201CHey Surface\u201D is detected in the cloud because on-device recognition isn't available here.",
                                    color = if (voice.wakeOnDevice) Color(0xFF40D17A) else Color(0xFFFFA626),
                                    fontSize = 11.sp
                                )
                            }
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Switch(
                                    checked = voice.wakeChimeEnabled,
                                    onCheckedChange = { voice.updateWakeChime(it) },
                                    colors = SwitchDefaults.colors(checkedTrackColor = SurfaceTheme.accent)
                                )
                                Text("Chime when it wakes up", color = SurfaceTheme.muted, fontSize = 12.sp)
                            }
                            if (isActive && voice.signedInAs.isNotEmpty()) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Icon(Icons.Filled.CheckCircle, contentDescription = null, tint = Color(0xFF40D17A), modifier = Modifier.size(12.dp))
                                    Text(voice.signedInAs, color = Color(0xFF40D17A), fontSize = 11.sp)
                                }
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        Text("Try saying", color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                        Text(
                            if (isIdle) "Tapping an example starts the assistant and asks it for you." else "Tap an example, or say it out loud.",
                            color = SurfaceTheme.muted,
                            fontSize = 12.sp
                        )
                        exampleGroups.forEach { group ->
                            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(group.title.uppercase(), color = SurfaceTheme.accent, fontWeight = FontWeight.Bold, fontSize = 11.sp)
                                group.phrases.forEach { phrase ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clip(RoundedCornerShape(14.dp))
                                            .background(SurfaceTheme.elevated)
                                            .clickable { run(phrase) }
                                            .padding(horizontal = 14.dp, vertical = 11.dp),
                                        verticalAlignment = Alignment.CenterVertically
                                    ) {
                                        Text("\u201C$phrase\u201D", color = Color.White, fontSize = 14.sp, modifier = Modifier.weight(1f))
                                        Spacer(Modifier.width(8.dp))
                                        Icon(Icons.Filled.PlayCircle, contentDescription = "Try it", tint = SurfaceTheme.accent)
                                    }
                                }
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                "Conversation and actions",
                                color = Color.White,
                                fontWeight = FontWeight.SemiBold,
                                fontSize = 17.sp,
                                modifier = Modifier.weight(1f)
                            )
                            if (voice.activity.isNotEmpty()) {
                                TextButton(onClick = { voice.clearActivity() }) { Text("Clear", color = SurfaceTheme.accent) }
                            }
                        }
                        if (voice.activity.isEmpty()) {
                            Text(
                                "What you say, what the assistant answers, and every action it takes in the app will show up here.",
                                color = SurfaceTheme.muted,
                                fontSize = 12.sp
                            )
                        } else {
                            val scroll = rememberScrollState()
                            LaunchedEffect(voice.activity.size, voice.activity.lastOrNull()?.title) {
                                scroll.animateScrollTo(scroll.maxValue)
                            }
                            Column(
                                modifier = Modifier.fillMaxWidth().height(320.dp).verticalScroll(scroll),
                                verticalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                voice.activity.forEach { item -> ActivityRow(item) }
                            }
                        }
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text("What it can do", color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                        Capability(Icons.Filled.Person, "Answer questions", "Your account, rider profile, emergency contact, garage, and app settings.")
                        Capability(Icons.Filled.Build, "Run the app for you", "Open screens, change speed unit and navigation app, toggle alerts, call your emergency contact.")
                        Capability(Icons.Filled.LocationOn, "Work with your maps app", "Start directions, avoid highways, add stops, search nearby, and take you to saved places like home.")
                        Capability(Icons.Filled.Language, "Look things up anywhere", "Search the internet, read a web page, and check the weather for any place in the world.")
                        Capability(Icons.Filled.Warning, "Look out for you", "Report road hazards, mute or unmute spoken alerts, and check your speed against the limit.")
                        Text(
                            "Changes are only made when you ask. The assistant tells you when it can't do something.",
                            color = SurfaceTheme.muted,
                            fontSize = 11.sp
                        )
                    }
                }
            }
        )
    )
}

@Composable
private fun ActivityRow(item: VoiceActivity) {
    when (item.kind) {
        VoiceActivityKind.USER -> Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            Text(
                item.title,
                color = Color.White,
                fontSize = 14.sp,
                modifier = Modifier
                    .padding(start = 40.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(SurfaceTheme.accent.copy(alpha = 0.28f))
                    .padding(horizontal = 12.dp, vertical = 8.dp)
            )
        }
        VoiceActivityKind.ASSISTANT -> Row(modifier = Modifier.fillMaxWidth()) {
            Text(
                item.title,
                color = Color.White,
                fontSize = 14.sp,
                modifier = Modifier
                    .padding(end = 40.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(SurfaceTheme.elevated)
                    .padding(horizontal = 12.dp, vertical = 8.dp)
            )
        }
        VoiceActivityKind.ACTION, VoiceActivityKind.PROBLEM -> {
            val tint = if (item.kind == VoiceActivityKind.PROBLEM) Color(0xFFFFA626) else Color(0xFF40D17A)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(
                    modifier = Modifier.size(30.dp).clip(CircleShape).background(tint.copy(alpha = 0.16f)),
                    contentAlignment = Alignment.Center
                ) {
                    Icon(
                        imageVector = if (item.kind == VoiceActivityKind.PROBLEM) Icons.Filled.Warning else iconFor(item.tool),
                        contentDescription = null,
                        tint = tint,
                        modifier = Modifier.size(16.dp)
                    )
                }
                Column {
                    Text(item.title, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                    if (item.detail.isNotEmpty()) Text(item.detail, color = SurfaceTheme.muted, fontSize = 11.sp)
                }
            }
        }
    }
}

@Composable
private fun Capability(icon: ImageVector, title: String, detail: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(icon, contentDescription = null, tint = SurfaceTheme.accent, modifier = Modifier.size(22.dp))
        Column {
            Text(title, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
            Text(detail, color = SurfaceTheme.muted, fontSize = 12.sp)
        }
    }
}

/**
 * A voice assistant button that floats over every screen, so the assistant is
 * one tap away anywhere in the app.
 */
@Composable
fun VoiceFloatingButton(voice: VoiceAssistantClient, onStart: () -> Unit) {
    val isIdle = voice.state == VoiceAssistantState.IDLE || voice.state == VoiceAssistantState.ERROR
    val caption = when (voice.state) {
        VoiceAssistantState.IDLE -> null
        VoiceAssistantState.CONNECTING -> "Connecting\u2026"
        VoiceAssistantState.SPEAKING -> "Speaking\u2026"
        VoiceAssistantState.ERROR -> "Tap to retry"
        VoiceAssistantState.LISTENING -> if (voice.handsFree && !voice.isAwake) "Say \u201CHey Surface\u201D" else "Listening"
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (caption != null) {
            Text(
                caption,
                color = Color.White,
                fontWeight = FontWeight.SemiBold,
                fontSize = 12.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(50))
                    .background(SurfaceTheme.panel)
                    .padding(horizontal = 12.dp, vertical = 7.dp)
            )
        }
        Box(
            modifier = Modifier
                .size(56.dp)
                .clip(CircleShape)
                .background(if (isIdle) SurfaceTheme.accent else SurfaceTheme.elevated)
                .clickable { if (isIdle) onStart() else voice.stop() },
            contentAlignment = Alignment.Center
        ) {
            Icon(
                imageVector = if (isIdle) Icons.Filled.Mic else Icons.Filled.GraphicEq,
                contentDescription = if (isIdle) "Start voice assistant" else "Stop voice assistant",
                tint = Color.White,
                modifier = Modifier.size(26.dp)
            )
        }
    }
}
