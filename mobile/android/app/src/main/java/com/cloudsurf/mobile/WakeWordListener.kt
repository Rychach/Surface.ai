package com.cloudsurf.mobile

import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer

/**
 * Listens for "Hey Surface" on the phone using Android's on-device speech
 * recognizer, so nothing leaves the device while the assistant is waiting to
 * be woken. It owns the microphone while it listens, so the voice session only
 * records after the phrase is heard.
 *
 * On-device recognition needs Android 13+. Where it isn't available
 * [canRunOnDevice] is false and the assistant falls back to the server
 * detecting the phrase instead.
 */
class WakeWordListener(
    private val context: Context,
    /** Called on the main thread with whatever was said after the wake phrase (may be empty). */
    private val onWake: (String) -> Unit
) {
    private val main = Handler(Looper.getMainLooper())
    private var recognizer: SpeechRecognizer? = null
    private var running = false

    fun start() {
        main.post {
            if (running) return@post
            running = true
            listen()
        }
    }

    fun stop() {
        main.post {
            running = false
            main.removeCallbacksAndMessages(null)
            destroy()
        }
    }

    private fun listen() {
        if (!running || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        destroy()
        val created = SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
        recognizer = created
        created.setRecognitionListener(object : RecognitionListener {
            override fun onPartialResults(partialResults: Bundle?) {
                check(partialResults)
            }
            override fun onResults(results: Bundle?) {
                if (!check(results)) restartSoon(200)
            }
            override fun onError(error: Int) {
                // No speech / no match are routine while waiting; keep listening.
                restartSoon(if (error == SpeechRecognizer.ERROR_RECOGNIZER_BUSY) 1_000 else 250)
            }
            override fun onReadyForSpeech(params: Bundle?) {}
            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(rmsdB: Float) {}
            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onEvent(eventType: Int, params: Bundle?) {}
        })
        created.startListening(
            Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE, "en-US")
                .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
                .putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
        )
    }

    /** Returns true if the wake phrase was found (and the listener stopped). */
    private fun check(bundle: Bundle?): Boolean {
        val text = bundle?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return false
        if (!WakePhrase.contains(text)) return false
        running = false
        main.removeCallbacksAndMessages(null)
        destroy()
        onWake(WakePhrase.remainder(text))
        return true
    }

    private fun restartSoon(delayMs: Long) {
        if (!running) return
        main.postDelayed({ listen() }, delayMs)
    }

    private fun destroy() {
        recognizer?.apply {
            try { cancel() } catch (_: Exception) {}
            destroy()
        }
        recognizer = null
    }

    companion object {
        /** True when speech recognition can run fully on this device. */
        fun canRunOnDevice(context: Context): Boolean =
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && SpeechRecognizer.isOnDeviceRecognitionAvailable(context)
    }
}

/**
 * The same wake-phrase rule the server uses, so on-device and server-side
 * detection agree: a greeting word immediately followed by "surface".
 */
object WakePhrase {
    private val greetings = setOf("hey", "hay", "hi", "okay", "ok", "yo")
    private val names = setOf("surface", "surfaces", "serface", "surfice", "surfus", "surfis")

    private fun normalize(word: String) = word.lowercase().filter { it.isLetterOrDigit() }

    private fun indexAfterPhrase(words: List<String>): Int? {
        val normalized = words.map(::normalize)
        normalized.indexOf("heysurface").takeIf { it >= 0 }?.let { return it + 1 }
        for (i in 0 until normalized.size - 1) {
            if (normalized[i] in greetings && normalized[i + 1] in names) return i + 2
        }
        return null
    }

    fun contains(text: String): Boolean = indexAfterPhrase(text.trim().split(Regex("\\s+"))) != null

    /** Whatever was said after the wake phrase, e.g. "open my garage". */
    fun remainder(text: String): String {
        val words = text.trim().split(Regex("\\s+"))
        val start = indexAfterPhrase(words) ?: return ""
        return words.drop(start).joinToString(" ").trim()
    }
}
