package com.cloudsurf.surface

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.util.Log

/**
 * Listens for "Hey Marie" with Android's on-device speech recognizer, so
 * nothing leaves the phone while Marie is waiting to be woken. It holds the
 * microphone while it listens, and lets go of it the moment the phrase is
 * heard so the conversation can have it.
 */
class WakeListener(
    private val context: Context,
    /** Called on the main thread with whatever was said after the phrase (may be empty). */
    private val onWake: (String) -> Unit,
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

    /**
     * One recognizer is kept and asked to listen again each time it finishes
     * (it stops by itself after a few seconds of quiet). Making a new one for
     * every round does not work: the phone's speech service reports itself
     * busy or disconnected and never listens again. It is only rebuilt when
     * the connection to that service is really lost.
     */
    private fun listen() {
        if (!running) return
        val current = recognizer ?: try {
            SpeechRecognizer.createOnDeviceSpeechRecognizer(context).also { created ->
                created.setRecognitionListener(Heard())
                recognizer = created
            }
        } catch (_: Exception) {
            return again(5_000)
        }
        try { current.startListening(request) } catch (_: Exception) { rebuild(2_000) }
    }

    private val request: Intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
        .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
        .putExtra(RecognizerIntent.EXTRA_LANGUAGE, "en-US")
        .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
        .putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)

    private inner class Heard : RecognitionListener {
        override fun onPartialResults(partialResults: Bundle?) { check(partialResults) }
        override fun onResults(results: Bundle?) { if (!check(results)) again(150) }
        override fun onError(error: Int) {
            note("stopped with code $error")
            when (error) {
                // Quiet, or speech that wasn't the phrase: routine while waiting.
                SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> again(150)
                // Still finishing the last round: let it, then ask again.
                SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> { try { recognizer?.cancel() } catch (_: Exception) {}; again(1_200) }
                else -> rebuild(1_500)
            }
        }
        override fun onReadyForSpeech(params: Bundle?) = note("listening")
        override fun onBeginningOfSpeech() {}
        override fun onRmsChanged(rmsdB: Float) {}
        override fun onBufferReceived(buffer: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(eventType: Int, params: Bundle?) {}
    }

    /** True if the wake phrase was found (and the listener has stopped). */
    private fun check(bundle: Bundle?): Boolean {
        val text = bundle?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return false
        if (!WakePhrase.contains(text)) return false
        note("heard the phrase")
        running = false
        main.removeCallbacksAndMessages(null)
        destroy()
        onWake(WakePhrase.remainder(text))
        return true
    }

    /** Development builds only, and never what was said: just what the listener is doing. */
    private fun note(what: String) { if (BuildConfig.DEBUG) Log.d("SurfaceWake", what) }

    private fun again(delayMs: Long) {
        if (running) main.postDelayed({ listen() }, delayMs)
    }

    /** The speech service went away: start over with a fresh recognizer. */
    private fun rebuild(delayMs: Long) {
        destroy()
        again(delayMs)
    }

    private fun destroy() {
        recognizer?.apply {
            try { cancel() } catch (_: Exception) {}
            destroy()
        }
        recognizer = null
    }

    companion object {
        /** Whether speech recognition can run fully on this phone. Without it, nothing listens. */
        fun canRunOnDevice(context: Context): Boolean = try { SpeechRecognizer.isOnDeviceRecognitionAvailable(context) } catch (_: Exception) { false }
    }
}

/**
 * The same wake-phrase rule the server uses (`src/wake.rs`): a greeting word
 * immediately followed by "Marie", or a common mishearing of it.
 */
object WakePhrase {
    private val greetings = setOf("hey", "hay", "hi", "okay", "ok", "yo")
    private val names = setOf("marie", "mary", "maria", "mari", "maree")

    private fun normalize(word: String) = word.lowercase().filter { it.isLetterOrDigit() }

    private fun indexAfterPhrase(words: List<String>): Int? {
        val normalized = words.map(::normalize)
        normalized.indexOf("heymarie").takeIf { it >= 0 }?.let { return it + 1 }
        for (i in 0 until normalized.size - 1) {
            if (normalized[i] in greetings && normalized[i + 1] in names) return i + 2
        }
        return null
    }

    fun contains(text: String): Boolean = indexAfterPhrase(text.trim().split(Regex("\\s+"))) != null

    /** Whatever was said after the wake phrase, e.g. "next song". */
    fun remainder(text: String): String {
        val words = text.trim().split(Regex("\\s+"))
        val start = indexAfterPhrase(words) ?: return ""
        return words.drop(start).joinToString(" ").trim()
    }
}
