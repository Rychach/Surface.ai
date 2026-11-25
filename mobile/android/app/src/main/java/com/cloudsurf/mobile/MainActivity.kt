package com.cloudsurf.mobile

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Explore
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.core.content.ContextCompat
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

class MainActivity : ComponentActivity() {
    override fun onStart() {
        super.onStart()
        AppForeground.visible = true
    }

    override fun onStop() {
        AppForeground.visible = false
        super.onStop()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            MaterialTheme(colorScheme = SurfaceTheme.colorScheme) {
                SurfaceApp()
            }
        }
    }
}

private enum class SurfaceTab(val label: String) {
    DISCOVER("Discover"),
    RIDE("Ride"),
    GARAGE("Garage"),
    VOICE("Voice"),
    PROFILE("Profile")
}

@Composable
private fun SurfaceApp() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val sessionStore = remember { SessionTokenStore(context) }
    val garage = remember { GarageStore(context) }
    val riderProfile = remember { RiderProfileStore(context) }
    val settings = remember { SurfaceSettingsStore(context) }

    var accountEmail by remember { mutableStateOf(if (sessionStore.token != null) sessionStore.accountEmail else "") }
    var tab by remember { mutableStateOf(SurfaceTab.RIDE) }
    var showingSettings by remember { mutableStateOf(false) }
    var showingServerDialog by remember { mutableStateOf(false) }
    var isServerReachable by remember { mutableStateOf(false) }

    // One voice session shared by the Ride card and the Voice demo tab.
    val voiceAssistant = remember { VoiceAssistantClient(context) }
    // Microphone is required; location is optional but lets "near me" questions
    // and searches use where the rider is instead of asking them.
    val voicePermissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { results ->
        if (results[Manifest.permission.RECORD_AUDIO] == true || voiceAssistant.hasMicPermission()) {
            voiceAssistant.start(settings.serverUrl, sessionStore.token)
        }
    }
    val notificationPermissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    val startVoice = {
        if (voiceAssistant.hasMicPermission() && voiceAssistant.hasLocationPermission()) {
            voiceAssistant.start(settings.serverUrl, sessionStore.token)
        } else {
            // Android skips the dialog for anything already decided and returns at once.
            voicePermissionLauncher.launch(
                arrayOf(
                    Manifest.permission.RECORD_AUDIO,
                    Manifest.permission.ACCESS_FINE_LOCATION,
                    Manifest.permission.ACCESS_COARSE_LOCATION
                )
            )
        }
    }

    val signOut: () -> Unit = {
        val token = sessionStore.token
        if (token != null) {
            scope.launch { AuthClient(settings.serverUrl).logout(token) }
        }
        voiceAssistant.stop()
        sessionStore.clear()
        accountEmail = ""
    }

    LaunchedEffect(Unit) {
        // What the assistant reads when asked about the rider's profile, garage, or settings.
        voiceAssistant.contextProvider = {
            val profile = riderProfile.profile
            JSONObject()
                .put(
                    "profile",
                    JSONObject()
                        .put("name", profile.name)
                        .put("phone", profile.phone)
                        .put("email", profile.email)
                        .put("emergency_name", profile.emergencyName)
                        .put("emergency_phone", profile.emergencyPhone)
                )
                .put(
                    "garage",
                    JSONArray(garage.motorcycles.map {
                        JSONObject().put("name", "${it.make} ${it.model}").put("make", it.make).put("model", it.model).put("year", it.year)
                    })
                )
                .put(
                    "helmets",
                    JSONArray(garage.helmets.map {
                        JSONObject().put("name", "${it.brand} ${it.model}").put("brand", it.brand).put("model", it.model)
                    })
                )
                .put("places", SavedPlaces.all(context))
                .put(
                    "settings",
                    JSONObject()
                        .put("navigation_provider", settings.navigationProvider.rawValue)
                        .put("speed_unit", settings.speedUnit)
                        .put("camera_alerts", settings.cameraAlertsEnabled)
                        .put("overspeed_alerts", settings.overspeedAlertsEnabled)
                )
        }
        // Android asks before an app may post the "tap to open directions" notification.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, android.Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            notificationPermissionLauncher.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        }
        // Hands-free means ready without tapping: reconnect when the app opens.
        if (voiceAssistant.handsFree && voiceAssistant.state == VoiceAssistantState.IDLE && voiceAssistant.hasMicPermission()) {
            startVoice()
        }
        // Only a fixed set of actions is honored; anything else is ignored.
        voiceAssistant.onDeviceCommand = { action, params ->
            when (action) {
                "open_screen" -> when (params.optString("screen")) {
                    "discover" -> tab = SurfaceTab.DISCOVER
                    "ride" -> tab = SurfaceTab.RIDE
                    "garage" -> tab = SurfaceTab.GARAGE
                    "voice" -> tab = SurfaceTab.VOICE
                    "profile" -> tab = SurfaceTab.PROFILE
                    "settings" -> showingSettings = true
                }
                "set_speed_unit" -> params.optString("unit").takeIf { it == "km/h" || it == "mph" }?.let {
                    settings.speedUnit = it
                    settings.save()
                }
                "set_navigation_provider" -> {
                    settings.navigationProvider = NavigationProvider.fromRawValue(params.optString("provider"))
                    settings.save()
                }
                "set_camera_alerts" -> if (params.has("enabled")) {
                    settings.cameraAlertsEnabled = params.optBoolean("enabled")
                    settings.save()
                }
                "set_overspeed_alerts" -> if (params.has("enabled")) {
                    settings.overspeedAlertsEnabled = params.optBoolean("enabled")
                    settings.save()
                }
                "open_url" -> NavigationLinkOpener.open(context, params.optString("url"), params.optString("label", "Open directions"))
                "save_place" -> SavedPlaces.save(context, params.optString("name"), params.optString("address"))
                "call_emergency_contact" -> {
                    val number = riderProfile.profile.emergencyPhone.filter { it.isDigit() || it == '+' }
                    if (number.isNotEmpty()) {
                        // ACTION_DIAL opens the dialer ready to call; the rider taps to place it.
                        context.startActivity(Intent(Intent.ACTION_DIAL, Uri.parse("tel:$number")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                    }
                }
            }
        }
    }

    Surface(modifier = Modifier.fillMaxSize(), color = SurfaceTheme.background) {
        if (showingServerDialog) {
            ServerAddressDialog(settings = settings, onDismiss = { showingServerDialog = false })
        }

        if (accountEmail.isEmpty()) {
            AccountScreen(
                sessionStore = sessionStore,
                serverUrl = settings.serverUrl,
                onChangeServer = { showingServerDialog = true }
            ) { accountEmail = sessionStore.accountEmail }
            return@Surface
        }

        // The default experience: one voice screen. The full app is one menu tap away.
        if (settings.simpleMode && !showingSettings) {
            SimpleVoiceScreen(
                voice = voiceAssistant,
                settings = settings,
                onStart = startVoice,
                onOpenFullApp = {
                    settings.simpleMode = false
                    settings.save()
                },
                onSignOut = signOut,
                onEditServer = { showingServerDialog = true }
            )
            return@Surface
        }

        if (showingSettings) {
            Scaffold(
                containerColor = SurfaceTheme.background,
                bottomBar = {
                    NavigationBar(containerColor = SurfaceTheme.panel) {
                        NavigationBarItem(
                            selected = true,
                            onClick = { showingSettings = false },
                            icon = { Icon(Icons.Filled.Settings, contentDescription = null) },
                            label = { Text("Back") }
                        )
                    }
                }
            ) { padding ->
                Surface(modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding), color = SurfaceTheme.background) {
                    SettingsScreen(settings = settings, isServerReachable = isServerReachable)
                }
            }
            return@Surface
        }

        Scaffold(
            containerColor = SurfaceTheme.background,
            bottomBar = {
                NavigationBar(containerColor = SurfaceTheme.panel) {
                    NavigationBarItem(
                        selected = tab == SurfaceTab.DISCOVER,
                        onClick = { tab = SurfaceTab.DISCOVER },
                        icon = { Icon(Icons.Filled.Explore, contentDescription = null) },
                        label = { Text(SurfaceTab.DISCOVER.label) }
                    )
                    NavigationBarItem(
                        selected = tab == SurfaceTab.RIDE,
                        onClick = { tab = SurfaceTab.RIDE },
                        icon = { Icon(Icons.Filled.Speed, contentDescription = null) },
                        label = { Text(SurfaceTab.RIDE.label) }
                    )
                    NavigationBarItem(
                        selected = tab == SurfaceTab.GARAGE,
                        onClick = { tab = SurfaceTab.GARAGE },
                        icon = { Icon(Icons.Filled.Build, contentDescription = null) },
                        label = { Text(SurfaceTab.GARAGE.label) }
                    )
                    NavigationBarItem(
                        selected = tab == SurfaceTab.VOICE,
                        onClick = { tab = SurfaceTab.VOICE },
                        icon = { Icon(Icons.Filled.GraphicEq, contentDescription = null) },
                        label = { Text(SurfaceTab.VOICE.label) }
                    )
                    NavigationBarItem(
                        selected = tab == SurfaceTab.PROFILE,
                        onClick = { tab = SurfaceTab.PROFILE },
                        icon = { Icon(Icons.Filled.Person, contentDescription = null) },
                        label = { Text(SurfaceTab.PROFILE.label) }
                    )
                }
            }
        ) { padding ->
            Box(modifier = Modifier.fillMaxSize()) {
            Surface(modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding), color = SurfaceTheme.background) {
                when (tab) {
                    SurfaceTab.DISCOVER -> CommunityScreen(hudClient = remember(settings.serverUrl) { HudClient(settings.serverUrl) })
                    SurfaceTab.RIDE -> RideScreen(settings = settings, voiceAssistant = voiceAssistant, onStartVoice = startVoice) { reachable -> isServerReachable = reachable }
                    SurfaceTab.VOICE -> VoiceDemoScreen(voice = voiceAssistant, onStart = startVoice)
                    SurfaceTab.GARAGE -> GarageScreen(garage = garage)
                    SurfaceTab.PROFILE -> ProfileTabScreen(
                        riderProfile = riderProfile,
                        onSimpleMode = {
                            settings.simpleMode = true
                            settings.save()
                        },
                        onOpenSettings = { showingSettings = true },
                        onSignOut = {
                            val token = sessionStore.token
                            if (token != null) {
                                scope.launch { AuthClient(settings.serverUrl).logout(token) }
                            }
                            sessionStore.clear()
                            accountEmail = ""
                        }
                    )
                }
            }
            // The assistant is one tap away on every screen except its own.
            if (tab != SurfaceTab.VOICE) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(end = 16.dp, bottom = padding.calculateBottomPadding() + 16.dp)
                ) {
                    VoiceFloatingButton(voice = voiceAssistant, onStart = startVoice)
                }
            }
            }
        }
    }
}

@Composable
private fun ProfileTabScreen(
    riderProfile: RiderProfileStore,
    onSimpleMode: () -> Unit,
    onOpenSettings: () -> Unit,
    onSignOut: () -> Unit
) {
    var showingSafetyDemo by remember { mutableStateOf(false) }
    var showingSettingsLink by remember { mutableStateOf(false) }

    if (showingSafetyDemo) {
        SafetyDemoScreen()
        return
    }

    SurfaceScreen(
        title = "Profile",
        eyebrow = "Rider account",
        content = listOf(
            { ProfileScreen(store = riderProfile) },
            {
                SurfacePrimaryButton(text = "Rider safety demo") { showingSafetyDemo = true }
            },
            {
                SurfacePrimaryButton(text = "Switch to simple voice mode") { onSimpleMode() }
            },
            {
                SurfaceSecondaryButton(text = "Settings") { onOpenSettings() }
            },
            {
                SurfaceSecondaryButton(text = "Sign out") { onSignOut() }
            }
        )
    )
}
