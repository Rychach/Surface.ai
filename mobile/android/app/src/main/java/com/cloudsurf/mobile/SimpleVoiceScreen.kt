package com.cloudsurf.mobile

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/** Result of asking a server whether it is up. */
data class ServerCheck(val ok: Boolean, val message: String)

private val healthClient = OkHttpClient.Builder()
    .connectTimeout(4, TimeUnit.SECONDS)
    .readTimeout(4, TimeUnit.SECONDS)
    .build()

/** Make a typed address usable: trim it, drop a trailing slash, and assume http:// if no scheme. */
fun normalizeServerUrl(raw: String): String {
    val trimmed = raw.trim().trimEnd('/')
    if (trimmed.isEmpty()) return ""
    return if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) trimmed else "http://$trimmed"
}

/** Ask the server's /health endpoint whether it is reachable. */
suspend fun checkServer(baseUrl: String): ServerCheck = withContext(Dispatchers.IO) {
    val url = normalizeServerUrl(baseUrl)
    if (url.isEmpty()) return@withContext ServerCheck(false, "Enter the address of your server.")
    try {
        healthClient.newCall(Request.Builder().url("$url/health").build()).execute().use { response ->
            if (response.isSuccessful) ServerCheck(true, "Connected.")
            else ServerCheck(false, "The server answered with an error (${response.code}).")
        }
    } catch (error: IllegalArgumentException) {
        ServerCheck(false, "That doesn't look like a web address.")
    } catch (error: Exception) {
        ServerCheck(false, "Couldn't reach it. Is the server running, and is this phone on the same network?")
    }
}

private enum class ServerStatus { CHECKING, CONNECTED, UNREACHABLE }

/** Where to find the server: the one setting a new install needs. */
@Composable
fun ServerAddressDialog(settings: SurfaceSettingsStore, onDismiss: () -> Unit) {
    var text by remember { mutableStateOf(settings.serverUrl) }
    var result by remember { mutableStateOf<ServerCheck?>(null) }
    var testing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = SurfaceTheme.panel,
        title = { Text("Server address", color = Color.White) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it; result = null },
                    singleLine = true,
                    label = { Text("Address") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.fillMaxWidth()
                )
                Text(
                    "On your home Wi\u2011Fi: http://192.168.x.x:8787\nPlugged in by USB (adb reverse): http://localhost:8787\nOn a public or private-network host: https://your-host",
                    color = SurfaceTheme.muted,
                    fontSize = 11.sp
                )
                when {
                    testing -> Text("Checking\u2026", color = SurfaceTheme.muted, fontSize = 12.sp)
                    result != null -> Text(
                        result!!.message,
                        color = if (result!!.ok) Color(0xFF40D17A) else Color(0xFFFFA626),
                        fontSize = 12.sp
                    )
                }
            }
        },
        confirmButton = {
            Row {
                TextButton(onClick = {
                    testing = true
                    scope.launch {
                        result = checkServer(text)
                        testing = false
                    }
                }) { Text("Test", color = SurfaceTheme.accent) }
                TextButton(onClick = {
                    val cleaned = normalizeServerUrl(text)
                    if (cleaned.isNotEmpty()) {
                        settings.serverUrl = cleaned
                        settings.save()
                    }
                    onDismiss()
                }) { Text("Save", color = SurfaceTheme.accent) }
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel", color = SurfaceTheme.muted) } }
    )
}

/**
 * The whole app in one screen: a big microphone button, what the assistant
 * said, and a hands-free switch. Everything else lives behind the menu.
 */
@Composable
fun SimpleVoiceScreen(
    voice: VoiceAssistantClient,
    settings: SurfaceSettingsStore,
    onStart: () -> Unit,
    onOpenFullApp: () -> Unit,
    onSignOut: () -> Unit,
    onEditServer: () -> Unit
) {
    var serverStatus by remember { mutableStateOf(ServerStatus.CHECKING) }
    var menuOpen by remember { mutableStateOf(false) }

    LaunchedEffect(settings.serverUrl) {
        serverStatus = ServerStatus.CHECKING
        while (true) {
            serverStatus = if (checkServer(settings.serverUrl).ok) ServerStatus.CONNECTED else ServerStatus.UNREACHABLE
            delay(15_000)
        }
    }

    val isIdle = voice.state == VoiceAssistantState.IDLE || voice.state == VoiceAssistantState.ERROR
    val waitingForWake = voice.handsFree && !voice.isAwake && voice.state == VoiceAssistantState.LISTENING
    val lastUser = voice.activity.lastOrNull { it.kind == VoiceActivityKind.USER }?.title
    val lastAssistant = voice.activity.lastOrNull { it.kind == VoiceActivityKind.ASSISTANT }?.title
    val lastAction = voice.activity.lastOrNull { it.kind == VoiceActivityKind.ACTION || it.kind == VoiceActivityKind.PROBLEM }

    fun ask(phrase: String) {
        if (isIdle) onStart()
        voice.say(phrase)
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(SurfaceTheme.background)
            .statusBarsPadding()
            .navigationBarsPadding()
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Surface", color = Color.White, fontSize = 22.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
            ConnectionChip(serverStatus, onClick = onEditServer)
            Box {
                IconButton(onClick = { menuOpen = true }) {
                    Icon(Icons.Filled.MoreVert, contentDescription = "Menu", tint = Color.White)
                }
                DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    DropdownMenuItem(text = { Text("Server address") }, onClick = { menuOpen = false; onEditServer() })
                    DropdownMenuItem(text = { Text("Open the full app") }, onClick = { menuOpen = false; onOpenFullApp() })
                    DropdownMenuItem(text = { Text("Sign out") }, onClick = { menuOpen = false; onSignOut() })
                }
            }
        }

        Spacer(Modifier.weight(1f))

        BigMicButton(voice = voice, isIdle = isIdle, onClick = { if (isIdle) onStart() else voice.stop() })
        Spacer(Modifier.size(20.dp))
        Text(
            text = when (voice.state) {
                VoiceAssistantState.IDLE -> "Tap to talk"
                VoiceAssistantState.CONNECTING -> "Connecting\u2026"
                VoiceAssistantState.LISTENING -> if (waitingForWake) "Say \u201CHey Surface\u201D" else "Listening"
                VoiceAssistantState.SPEAKING -> "Speaking"
                VoiceAssistantState.ERROR -> "Couldn't connect"
            },
            color = Color.White,
            fontSize = 26.sp,
            fontWeight = FontWeight.SemiBold
        )
        Text(
            text = when {
                voice.state == VoiceAssistantState.ERROR -> voice.statusMessage
                isIdle && serverStatus == ServerStatus.UNREACHABLE -> "Can't reach your server. Tap the status at the top to set its address."
                isIdle -> "Or turn on hands-free below and just say \u201CHey Surface\u201D."
                waitingForWake -> "Hands-free is on. Nothing is recorded until you say it."
                voice.state == VoiceAssistantState.LISTENING -> "Ask a question or give a command."
                else -> ""
            },
            color = if (voice.state == VoiceAssistantState.ERROR || (isIdle && serverStatus == ServerStatus.UNREACHABLE)) Color(0xFFFFA626) else SurfaceTheme.muted,
            fontSize = 14.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 6.dp, start = 12.dp, end = 12.dp)
        )

        Spacer(Modifier.weight(1f))

        if (lastUser != null || lastAssistant != null || lastAction != null) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(20.dp))
                    .background(SurfaceTheme.panel)
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                if (lastUser != null) {
                    Text("You: $lastUser", color = SurfaceTheme.muted, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                if (lastAssistant != null) {
                    Text(lastAssistant, color = Color.White, fontSize = 18.sp, maxLines = 6, overflow = TextOverflow.Ellipsis)
                }
                if (lastAction != null) {
                    val problem = lastAction.kind == VoiceActivityKind.PROBLEM
                    Text(
                        (if (problem) "\u26A0 " else "\u2713 ") + lastAction.title + if (lastAction.detail.isNotEmpty()) " \u00b7 ${lastAction.detail}" else "",
                        color = if (problem) Color(0xFFFFA626) else Color(0xFF40D17A),
                        fontSize = 12.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
            Spacer(Modifier.size(12.dp))
        }

        if (isIdle) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("Where am I?", "What's the weather?", "Find gas near me").forEach { phrase ->
                    Text(
                        phrase,
                        color = Color.White,
                        fontSize = 12.sp,
                        modifier = Modifier
                            .clip(RoundedCornerShape(50))
                            .background(SurfaceTheme.elevated)
                            .clickable { ask(phrase) }
                            .padding(horizontal = 12.dp, vertical = 8.dp)
                    )
                }
            }
            Spacer(Modifier.size(12.dp))
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Switch(
                checked = voice.handsFree,
                onCheckedChange = { voice.updateHandsFree(it) },
                colors = SwitchDefaults.colors(checkedTrackColor = SurfaceTheme.accent)
            )
            Column {
                Text("Hands-free", color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                Text(
                    if (voice.handsFree) {
                        if (voice.wakeOnDevice) "\u201CHey Surface\u201D is detected on this phone." else "\u201CHey Surface\u201D is detected in the cloud."
                    } else {
                        "Say \u201CHey Surface\u201D instead of tapping."
                    },
                    color = SurfaceTheme.muted,
                    fontSize = 12.sp
                )
            }
        }
    }
}

@Composable
private fun ConnectionChip(status: ServerStatus, onClick: () -> Unit) {
    val (color, label) = when (status) {
        ServerStatus.CONNECTED -> Color(0xFF40D17A) to "Connected"
        ServerStatus.UNREACHABLE -> Color(0xFFFFA626) to "Can't reach server"
        ServerStatus.CHECKING -> SurfaceTheme.muted to "Checking\u2026"
    }
    Row(
        modifier = Modifier
            .clip(RoundedCornerShape(50))
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Box(modifier = Modifier.size(8.dp).clip(CircleShape).background(color))
        Text(label, color = color, fontSize = 12.sp)
    }
}

@Composable
private fun BigMicButton(voice: VoiceAssistantClient, isIdle: Boolean, onClick: () -> Unit) {
    val active = voice.state == VoiceAssistantState.LISTENING || voice.state == VoiceAssistantState.SPEAKING
    val pulse = rememberInfiniteTransition(label = "pulse")
    val ringScale by pulse.animateFloat(
        initialValue = 1f,
        targetValue = 1.28f,
        animationSpec = infiniteRepeatable(tween(1300), RepeatMode.Restart),
        label = "ring"
    )
    val ringAlpha by pulse.animateFloat(
        initialValue = 0.5f,
        targetValue = 0f,
        animationSpec = infiniteRepeatable(tween(1300), RepeatMode.Restart),
        label = "ringAlpha"
    )
    Box(contentAlignment = Alignment.Center, modifier = Modifier.size(230.dp)) {
        if (active) {
            Box(
                modifier = Modifier
                    .size(172.dp)
                    .scale(ringScale)
                    .alpha(ringAlpha)
                    .clip(CircleShape)
                    .background(SurfaceTheme.accent)
            )
        }
        Box(
            modifier = Modifier
                .size(172.dp)
                .clip(CircleShape)
                .background(if (isIdle) SurfaceTheme.accent else SurfaceTheme.elevated)
                .clickable(onClick = onClick),
            contentAlignment = Alignment.Center
        ) {
            if (voice.state == VoiceAssistantState.CONNECTING) {
                CircularProgressIndicator(modifier = Modifier.size(44.dp), color = Color.White, strokeWidth = 3.dp)
            } else {
                Icon(
                    imageVector = if (isIdle) Icons.Filled.Mic else Icons.Filled.GraphicEq,
                    contentDescription = if (isIdle) "Start the voice assistant" else "Stop the voice assistant",
                    tint = Color.White,
                    modifier = Modifier.size(72.dp)
                )
            }
        }
    }
}
