package com.cloudsurf.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.ToneGenerator
import android.media.MediaRecorder
import android.location.Location
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import com.google.android.gms.location.LocationCallback
import com.google.android.gms.location.LocationRequest
import com.google.android.gms.location.LocationResult
import com.google.android.gms.location.LocationServices
import com.google.android.gms.location.Priority
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

enum class VoiceAssistantState { IDLE, CONNECTING, LISTENING, SPEAKING, ERROR }

enum class VoiceActivityKind { USER, ASSISTANT, ACTION, PROBLEM }

/** One line in the demo's live feed: speech, or something the assistant did. */
data class VoiceActivity(
    val id: Long,
    val kind: VoiceActivityKind,
    val title: String,
    val detail: String = "",
    val tool: String = ""
)

/**
 * A live, two-way voice conversation with Surface's safety assistant,
 * streamed to the rider's Bluetooth-linked headphones.
 *
 * Captures the phone's microphone as 16 kHz mono PCM16, streams it to the
 * Rust backend's voice bridge over a WebSocket, and plays back Gemini's
 * spoken response (24 kHz mono PCM16) through [AudioTrack]. Android routes
 * [AudioTrack] media output to a connected Bluetooth device automatically;
 * no device-specific Bluetooth code is required for playback.
 */
class VoiceAssistantClient(private val context: Context) {
    var state by mutableStateOf(VoiceAssistantState.IDLE)
        private set
    var statusMessage by mutableStateOf("Tap to start a live conversation through your Bluetooth headset.")
        private set
    /** Conversation and actions, oldest first. Drives the voice demo screen. */
    val activity = mutableStateListOf<VoiceActivity>()
    var signedInAs by mutableStateOf("")
        private set

    private val voicePrefs = context.getSharedPreferences("surface.voice", Context.MODE_PRIVATE)
    /** "Hey Marie" hands-free mode: the assistant stays quiet until it hears the phrase. */
    var handsFree by mutableStateOf(voicePrefs.getBoolean("hands_free", false))
        private set
    /** False while hands-free mode is waiting for the wake phrase. */
    var isAwake by mutableStateOf(true)
        private set

    /** True when "Hey Marie" is recognised on this phone, so nothing is sent while waiting. */
    var wakeOnDevice by mutableStateOf(false)
        private set
    /** Play a short chime when the assistant wakes up. */
    var wakeChimeEnabled by mutableStateOf(voicePrefs.getBoolean("wake_chime", true))
        private set

    fun updateWakeChime(enabled: Boolean) {
        wakeChimeEnabled = enabled
        voicePrefs.edit().putBoolean("wake_chime", enabled).apply()
    }

    private val wakeListener = WakeWordListener(context) { remainder -> handleLocalWake(remainder) }

    fun updateHandsFree(enabled: Boolean) {
        if (handsFree == enabled) return
        handsFree = enabled
        voicePrefs.edit().putBoolean("hands_free", enabled).apply()
        webSocket?.send(JSONObject().put("type", "hands_free").put("enabled", enabled).toString())
        applyWakeMode()
    }

    /** Pick on-device or server-side wake detection for the current session. */
    private fun applyWakeMode() {
        val socket = webSocket ?: return
        if (handsFree && WakeWordListener.canRunOnDevice(context)) {
            wakeOnDevice = true
            if (!isAwake) {
                stopRecording()
                wakeListener.start()
            }
        } else {
            wakeOnDevice = false
            wakeListener.stop()
            if (!isRecording) startRecording(socket)
        }
    }

    /** "Hey Marie" was heard on this phone: wake the server and start streaming audio. */
    private fun handleLocalWake(remainder: String) {
        val socket = webSocket ?: return
        if (!handsFree || !wakeOnDevice) return
        socket.send(JSONObject().put("type", "wake").toString())
        // Words spoken right after the phrase ("Hey Marie, open my garage") were already
        // heard on-device; pass them along as text so nothing is lost while the mic switches over.
        if (remainder.isNotBlank()) sendSay(remainder)
        if (!isRecording) startRecording(socket)
        if (!isAwake) {
            isAwake = true
            playWakeChime()
        }
    }

    /** Stop waiting for the wake phrase and release the background microphone service. */
    private fun releaseListening() {
        stopLocationSharing()
        wakeListener.stop()
        wakeOnDevice = false
        VoiceForegroundService.stop(context.applicationContext)
    }

    private var toneGenerator: ToneGenerator? = null

    private fun playWakeChime() {
        if (!wakeChimeEnabled) return
        try {
            toneGenerator?.release()
            toneGenerator = ToneGenerator(AudioManager.STREAM_MUSIC, 70).also {
                it.startTone(ToneGenerator.TONE_PROP_ACK, 180)
            }
            mainHandler.postDelayed({ toneGenerator?.release(); toneGenerator = null }, 500)
        } catch (_: Exception) {
            // A missing chime is not worth interrupting the rider for.
        }
    }

    /** Carries out a change the assistant asked the phone to make: (action, parameters). */
    var onDeviceCommand: ((String, JSONObject) -> Unit)? = null
    /** Supplies the profile / garage / settings snapshot the assistant reads. */
    var contextProvider: (() -> JSONObject)? = null

    private val mainHandler = Handler(Looper.getMainLooper())
    private val settleToListening = Runnable {
        if (state == VoiceAssistantState.SPEAKING) {
            state = VoiceAssistantState.LISTENING
            statusMessage = "Listening\u2014speak into your phone or headset mic."
        }
    }
    private var nextActivityId = 0L
    @Volatile private var isReady = false
    private var pendingPhrase: String? = null

    private val client = OkHttpClient.Builder()
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()
    private var webSocket: WebSocket? = null
    private var audioRecord: AudioRecord? = null
    private var audioTrack: AudioTrack? = null
    private var recordingThread: Thread? = null
    @Volatile private var isRecording = false

    private val uplinkSampleRate = 16_000
    private val downlinkSampleRate = 24_000

    fun hasMicPermission(): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission")
    fun start(serverUrl: String, sessionToken: String?) {
        if (state != VoiceAssistantState.IDLE && state != VoiceAssistantState.ERROR) return
        if (!hasMicPermission()) {
            state = VoiceAssistantState.ERROR
            statusMessage = "Microphone permission is required to talk to Marie."
            return
        }

        // The server closes voice sockets from riders who aren't signed in.
        if (sessionToken.isNullOrEmpty()) {
            state = VoiceAssistantState.ERROR
            statusMessage = "Sign in to use the voice assistant."
            return
        }

        val wsUrl = voiceWebSocketUrl(serverUrl)
        if (wsUrl == null) {
            state = VoiceAssistantState.ERROR
            statusMessage = "The HUD server URL is invalid."
            return
        }

        state = VoiceAssistantState.CONNECTING
        statusMessage = "Connecting\u2026"
        isReady = false
        // Lets the microphone keep working with the screen off or the app in the background.
        VoiceForegroundService.start(context.applicationContext)

        setupPlayback()
        // Start finding the phone's position now so it's ready when the session is.
        startLocationSharing()

        val request = Request.Builder()
            .url(wsUrl)
            .apply { if (!sessionToken.isNullOrEmpty()) addHeader("Authorization", "Bearer $sessionToken") }
            .build()
        webSocket = client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                state = VoiceAssistantState.LISTENING
                statusMessage = "Listening\u2014speak into your phone or headset mic."
                if (handsFree && WakeWordListener.canRunOnDevice(context)) {
                    // Wait for "Hey Marie" on the phone; no audio is recorded or sent meanwhile.
                    wakeOnDevice = true
                    wakeListener.start()
                } else {
                    startRecording(webSocket)
                }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                mainHandler.post {
                    state = VoiceAssistantState.SPEAKING
                    statusMessage = "Marie is speaking."
                    mainHandler.removeCallbacks(settleToListening)
                    mainHandler.postDelayed(settleToListening, 800)
                }
                playDownlinkPcm(bytes.toByteArray())
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                mainHandler.post { handleServerEvent(text) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                mainHandler.post {
                    // Keep the server's explanation if it already told us what went wrong.
                    if (state != VoiceAssistantState.ERROR) {
                        state = VoiceAssistantState.ERROR
                        statusMessage = t.message ?: "The voice connection failed."
                    }
                    isReady = false
                    stopRecording()
                    releaseListening()
                }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                // 1008 = policy violation: the server refused an unauthenticated session.
                if (code == 1008) {
                    mainHandler.post {
                        state = VoiceAssistantState.ERROR
                        statusMessage = "Sign in to use the voice assistant."
                        isReady = false
                        stopRecording()
                        releaseListening()
                    }
                }
                webSocket.close(1000, null)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                mainHandler.post {
                    if (state != VoiceAssistantState.ERROR) {
                        state = VoiceAssistantState.IDLE
                        statusMessage = "Tap to start a live conversation through your Bluetooth headset."
                    }
                    isReady = false
                    stopRecording()
                    releaseListening()
                }
            }
        })
    }

    // region Server events

    private fun handleServerEvent(text: String) {
        val event = try { JSONObject(text) } catch (_: Exception) { return }
        when (event.optString("type")) {
            "ready" -> {
                isReady = true
                signedInAs = if (event.isNull("signed_in_as")) "" else event.optString("signed_in_as")
                refreshContext()
                pendingPhrase?.let {
                    pendingPhrase = null
                    sendSay(it)
                }
            }
            "transcript" -> appendTranscript(
                if (event.optString("role") == "user") VoiceActivityKind.USER else VoiceActivityKind.ASSISTANT,
                event.optString("text")
            )
            "tool_event" -> recordToolEvent(
                event.optString("name"),
                event.optJSONObject("args") ?: JSONObject(),
                event.optJSONObject("result") ?: JSONObject()
            )
            "wake" -> {
                val awake = event.optBoolean("awake", true)
                val wasAwake = isAwake
                isAwake = awake
                if (handsFree && event.optBoolean("hands_free", false)) {
                    val socket = webSocket
                    if (awake) {
                        wakeListener.stop()
                        if (!isRecording && socket != null) startRecording(socket)
                        if (!wasAwake) playWakeChime()
                    } else if (wakeOnDevice) {
                        stopRecording()
                        wakeListener.start()
                    }
                }
            }
            "interrupted" -> {
                // The rider talked over the assistant: drop any speech still queued.
                audioTrack?.apply { pause(); flush(); play() }
                if (state == VoiceAssistantState.SPEAKING) {
                    state = VoiceAssistantState.LISTENING
                    statusMessage = "Listening\u2014speak into your phone or headset mic."
                }
            }
            "error" -> {
                val message = event.optString("message", "The voice session ended unexpectedly.")
                activity.add(VoiceActivity(nextActivityId++, VoiceActivityKind.PROBLEM, "Voice session problem", message))
                state = VoiceAssistantState.ERROR
                statusMessage = message
            }
            "device_command" -> {
                val action = event.optString("action")
                event.remove("type")
                event.remove("action")
                onDeviceCommand?.invoke(action, event)
                refreshContext()
            }
        }
    }

    /** Transcripts arrive in small fragments; keep growing the latest message from the same speaker. */
    private fun appendTranscript(kind: VoiceActivityKind, fragment: String) {
        if (fragment.isEmpty()) return
        val last = activity.lastOrNull()
        if (last != null && last.kind == kind) {
            val needsSpace = !last.title.last().isWhitespace() && !fragment.first().isWhitespace() && fragment.first().isLetterOrDigit()
            activity[activity.lastIndex] = last.copy(title = last.title + (if (needsSpace) " " else "") + fragment)
        } else {
            activity.add(VoiceActivity(nextActivityId++, kind, fragment.trim()))
        }
        trimActivity()
    }

    private fun recordToolEvent(name: String, args: JSONObject, result: JSONObject) {
        val error = result.optString("error")
        val item = if (error.isNotEmpty()) {
            VoiceActivity(nextActivityId++, VoiceActivityKind.PROBLEM, actionTitle(name, args), error, name)
        } else {
            VoiceActivity(nextActivityId++, VoiceActivityKind.ACTION, actionTitle(name, args), actionDetail(name, args, result), name)
        }
        activity.add(item)
        trimActivity()
    }

    private fun trimActivity() {
        while (activity.size > 60) activity.removeAt(0)
    }

    private fun actionTitle(name: String, args: JSONObject): String = when (name) {
        "get_profile" -> "Read your profile"
        "get_garage" -> "Checked your garage"
        "get_device_settings" -> "Read your app settings"
        "get_ride_status" -> "Checked ride status"
        "open_screen" -> "Opened the ${args.optString("screen", "requested")} screen"
        "set_navigation_provider" -> "Changed navigation app"
        "set_speed_unit" -> "Changed speed unit"
        "set_camera_alerts" -> "Updated camera alerts"
        "set_overspeed_alerts" -> "Updated overspeed alerts"
        "call_emergency_contact" -> "Calling your emergency contact"
        "start_navigation" -> "Started navigation"
        "change_route" -> "Changed the route"
        "search_in_maps" -> "Searched your maps app"
        "save_place" -> "Saved a place"
        "get_my_location" -> "Checked your location"
        "get_current_route" -> "Checked your route"
        "web_search" -> "Searched the web"
        "read_webpage" -> "Read a web page"
        "lookup_traffic_law" -> "Checked California law"
        "lookup_rider_aid" -> "Checked your bike's rider aids"
        "lookup_owner_manual" -> "Checked your owner's manual"
        "riding_coach" -> "Riding coach"
        "get_weather" -> "Checked the weather"
        "report_road_hazard" -> "Reported a road hazard"
        "mute_safety_alerts" -> "Muted spoken alerts"
        "unmute_safety_alerts" -> "Unmuted spoken alerts"
        else -> name
    }

    private fun actionDetail(name: String, args: JSONObject, result: JSONObject): String = when (name) {
        "start_navigation", "change_route" ->
            result.optString("provider_note").ifEmpty { "${result.optString("opened_in", "Maps")} \u00b7 ${result.optString("destination")}" }
        "search_in_maps" -> "${result.optString("opened_in", "Maps")} \u00b7 ${result.optString("search")}"
        "save_place" -> "${result.optString("saved")}: ${result.optString("address")}"
        "get_my_location" -> result.optString("near")
        "web_search" -> "\u201C${args.optString("query")}\u201D" + result.optString("source").takeIf { it.isNotEmpty() }?.let { " \u00b7 $it" }.orEmpty()
        "read_webpage" -> runCatching { java.net.URI(args.optString("url")).host.orEmpty() }.getOrDefault("")
        "lookup_traffic_law" -> result.optJSONArray("matches")?.optJSONObject(0)?.optString("citation").orEmpty()
        "lookup_rider_aid" -> result.optJSONArray("matches")?.optJSONObject(0)?.optString("name").orEmpty()
        "lookup_owner_manual" -> result.optJSONArray("results")?.optJSONObject(0)?.optString("page")?.let { "Page $it" }.orEmpty()
        "get_weather" -> args.optString("place").ifEmpty { "Your location" }
        "set_navigation_provider", "set_speed_unit", "set_camera_alerts", "set_overspeed_alerts", "open_screen" -> "Sent to your phone"
        "report_road_hazard" -> "Logged at your current location"
        "get_ride_status" -> if (result.has("speed_kmh") && !result.isNull("speed_kmh")) "%.0f km/h".format(result.optDouble("speed_kmh")) else result.optString("message")
        else -> ""
    }

    // endregion

    // region Messages to the server

    /**
     * Re-sends the profile / garage / settings snapshot after anything changes,
     * with the phone's latest location so "near me" questions and searches are
     * answered for where the rider actually is, even with no ride running.
     */
    fun refreshContext() {
        if (!isReady) return
        val snapshot = contextProvider?.invoke() ?: JSONObject()
        lastLocation?.let { location ->
            snapshot.put(
                "location",
                JSONObject()
                    .put("latitude", location.latitude)
                    .put("longitude", location.longitude)
                    .put("accuracy_m", location.accuracy.toDouble())
                    .put("speed_kmh", if (location.hasSpeed()) location.speed * 3.6 else 0.0)
                    .put("timestamp_unix", location.time / 1000)
            )
        }
        snapshot.put("type", "context")
        webSocket?.send(snapshot.toString())
    }

    // region Location shared with the voice session

    private val fusedLocation by lazy { LocationServices.getFusedLocationProviderClient(context) }
    private var lastLocation: Location? = null
    private var locationCallback: LocationCallback? = null

    fun hasLocationPermission(): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED

    /** Keeps [lastLocation] current while a conversation is open; a no-op without location permission. */
    @SuppressLint("MissingPermission")
    private fun startLocationSharing() {
        if (locationCallback != null || !hasLocationPermission()) return
        val callback = object : LocationCallback() {
            override fun onLocationResult(result: LocationResult) {
                val location = result.lastLocation ?: return
                lastLocation = location
                refreshContext()
            }
        }
        locationCallback = callback
        try {
            fusedLocation.lastLocation.addOnSuccessListener { location ->
                if (location != null && lastLocation == null) {
                    lastLocation = location
                    refreshContext()
                }
            }
            val request = LocationRequest.Builder(Priority.PRIORITY_BALANCED_POWER_ACCURACY, 15_000L)
                .setMinUpdateDistanceMeters(25f)
                .build()
            fusedLocation.requestLocationUpdates(request, callback, Looper.getMainLooper())
        } catch (_: Exception) {
            // Without Play services location the assistant simply says it has no location.
            locationCallback = null
        }
    }

    private fun stopLocationSharing() {
        locationCallback?.let { fusedLocation.removeLocationUpdates(it) }
        locationCallback = null
    }

    // endregion

    /** Speaks a phrase to the assistant as if the rider had said it; queued until the session is ready. */
    fun say(phrase: String) {
        if (isReady) sendSay(phrase) else pendingPhrase = phrase
    }

    private fun sendSay(phrase: String) {
        webSocket?.send(JSONObject().put("type", "say").put("text", phrase).toString())
    }

    fun clearActivity() = activity.clear()

    // endregion

    fun stop() {
        mainHandler.removeCallbacks(settleToListening)
        isReady = false
        isAwake = true
        pendingPhrase = null
        webSocket?.close(1000, "Rider ended the conversation")
        webSocket = null
        stopRecording()
        releaseListening()
        teardownPlayback()
        state = VoiceAssistantState.IDLE
        statusMessage = "Tap to start a live conversation through your Bluetooth headset."
    }

    @SuppressLint("MissingPermission")
    private fun startRecording(webSocket: WebSocket) {
        val minBufferSize = AudioRecord.getMinBufferSize(
            uplinkSampleRate,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        val bufferSize = maxOf(minBufferSize, 3_200)
        val record = AudioRecord(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION,
            uplinkSampleRate,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            bufferSize
        )
        // AudioRecord fails to initialize when the mic is busy or absent (some
        // emulators, another app recording); startRecording() would then throw
        // and kill the app.
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            mainHandler.post {
                state = VoiceAssistantState.ERROR
                statusMessage = "No microphone input is available. Check microphone access and the audio route, then try again."
                isReady = false
            }
            webSocket.close(1000, null)
            return
        }
        audioRecord = record
        isRecording = true
        record.startRecording()

        recordingThread = thread(name = "surface-voice-uplink") {
            val buffer = ByteArray(bufferSize)
            while (isRecording) {
                val read = record.read(buffer, 0, buffer.size)
                if (read > 0) {
                    webSocket.send(ByteString.of(*buffer.copyOf(read)))
                }
            }
        }
    }

    private fun stopRecording() {
        isRecording = false
        recordingThread?.join(500)
        recordingThread = null
        audioRecord?.apply {
            stop()
            release()
        }
        audioRecord = null
    }

    private fun setupPlayback() {
        val minBufferSize = AudioTrack.getMinBufferSize(
            downlinkSampleRate,
            AudioFormat.CHANNEL_OUT_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        audioTrack = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build()
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(downlinkSampleRate)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build()
            )
            .setBufferSizeInBytes(maxOf(minBufferSize, 4_096))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        audioTrack?.play()
    }

    private fun playDownlinkPcm(bytes: ByteArray) {
        audioTrack?.write(bytes, 0, bytes.size)
    }

    private fun teardownPlayback() {
        audioTrack?.apply {
            stop()
            release()
        }
        audioTrack = null
    }

    private fun voiceWebSocketUrl(serverUrl: String): String? = buildVoiceWebSocketUrl(serverUrl, handsFree)

}

/**
 * Where the voice WebSocket lives for a given server address.
 *
 * - `http://host:8787` (a local server): the next port, `ws://host:8788/`.
 * - `https://host` (a public server behind a reverse proxy): `wss://host/voice`.
 * - `http://host` with no port: `ws://host:8788/`.
 */
fun buildVoiceWebSocketUrl(serverUrl: String, handsFree: Boolean): String? {
    val uri = try {
        java.net.URI(serverUrl.trim())
    } catch (error: Exception) {
        return null
    }
    val host = uri.host ?: return null
    val secure = uri.scheme == "https"
    val scheme = if (secure) "wss" else "ws"
    val base = when {
        uri.port > 0 -> "$scheme://$host:${uri.port + 1}/"
        secure -> "$scheme://$host/voice"
        else -> "$scheme://$host:8788/"
    }
    return if (handsFree) "$base?hands_free=1" else base
}
