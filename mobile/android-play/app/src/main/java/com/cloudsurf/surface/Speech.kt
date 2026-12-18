package com.cloudsurf.surface

import android.content.Context
import android.media.AudioAttributes
import android.os.Bundle
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener

/**
 * The phone's own voice, for turn-by-turn directions and road alerts. A web
 * view has no speech of its own, so the Ride page's "speak this" comes here.
 * It is marked as navigation guidance, so music dips while it talks.
 */
class Speech(context: Context, private val onDone: (id: String) -> Unit) {
    private var ready = false
    private val waiting = ArrayList<Pair<String, String>>()
    private val engine: TextToSpeech = TextToSpeech(context.applicationContext) { status ->
        ready = status == TextToSpeech.SUCCESS
        if (ready) {
            configure()
            waiting.forEach { (id, text) -> say(id, text) }
        } else {
            waiting.forEach { (id, _) -> onDone(id) }   // nothing will speak; don't leave the page waiting
        }
        waiting.clear()
    }

    private fun configure() {
        engine.setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build()
        )
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(id: String?) {}
            override fun onDone(id: String?) { id?.let(onDone) }
            @Deprecated("Required by the platform") override fun onError(id: String?) { id?.let(onDone) }
            override fun onError(id: String?, code: Int) { id?.let(onDone) }
            override fun onStop(id: String?, interrupted: Boolean) { id?.let(onDone) }
        })
    }

    fun speak(id: String, text: String) {
        if (ready) say(id, text) else waiting.add(id to text)
    }

    private fun say(id: String, text: String) {
        engine.speak(text.take(600), TextToSpeech.QUEUE_ADD, Bundle(), id)
    }

    fun cancel() {
        waiting.forEach { (id, _) -> onDone(id) }
        waiting.clear()
        if (ready) engine.stop()
    }

    fun shutdown() = engine.shutdown()
}
