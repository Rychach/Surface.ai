package com.cloudsurf.mobile

import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/** One remembered fact; [source] is "rider" (asked to remember) or "learned". */
data class MarieFact(val text: String, val source: String)

data class MarieMemoryListing(val facts: List<MarieFact>, val habits: List<String>)

/** Reads and edits what Marie remembers (`POST /api/memory`, `POST /api/memory/forget`). */
class MarieMemoryClient(private val context: Context) {
    private val client = OkHttpClient.Builder().callTimeout(15, TimeUnit.SECONDS).build()

    private suspend fun post(path: String, body: JSONObject): JSONObject = withContext(Dispatchers.IO) {
        val token = SessionTokenStore(context).token
        if (token.isNullOrEmpty()) throw IllegalStateException("Sign in to see what Marie remembers.")
        val base = SurfaceSettingsStore(context).serverUrl.trimEnd('/', ' ')
        val request = Request.Builder()
            .url(base + path)
            .header("Authorization", "Bearer $token")
            .post(body.toString().toRequestBody("application/json".toMediaType()))
            .build()
        client.newCall(request).execute().use { response ->
            val reply = runCatching { JSONObject(response.body?.string().orEmpty()) }.getOrDefault(JSONObject())
            if (!response.isSuccessful) throw IllegalStateException(reply.optString("error").ifEmpty { "The server returned ${response.code}." })
            reply
        }
    }

    suspend fun load(): MarieMemoryListing {
        val reply = post("/api/memory", JSONObject())
        val facts = reply.optJSONArray("facts")
        val habits = reply.optJSONArray("frequent_requests")
        return MarieMemoryListing(
            facts = (0 until (facts?.length() ?: 0)).mapNotNull { index ->
                facts?.optJSONObject(index)?.let { MarieFact(it.optString("text"), it.optString("source", "learned")) }
            }.filter { it.text.isNotEmpty() },
            habits = (0 until (habits?.length() ?: 0)).map { habits!!.optString(it) }
        )
    }

    suspend fun forget(fact: MarieFact) { post("/api/memory/forget", JSONObject().put("fact", fact.text)) }

    suspend fun forgetEverything() { post("/api/memory/forget", JSONObject().put("all", true)) }
}

/**
 * "What Marie knows": every remembered fact with a remove button, plus
 * "Forget everything". The rider can also just ask Marie to forget something.
 */
@Composable
fun MarieMemoryCard() {
    val context = LocalContext.current
    val memory = remember { MarieMemoryClient(context.applicationContext) }
    val scope = rememberCoroutineScope()
    var listing by remember { mutableStateOf<MarieMemoryListing?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var confirmingForgetAll by remember { mutableStateOf(false) }

    suspend fun reload() {
        try {
            listing = memory.load()
            problem = null
        } catch (error: Exception) {
            problem = error.message
        }
    }

    LaunchedEffect(Unit) { reload() }

    SurfaceCard {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("What Marie knows", color = SurfaceTheme.accentText, fontSize = 12.sp)
            Text(
                "Marie remembers what you tell her and picks up lasting preferences from your conversations. Remove anything here, or ask her “forget that”.",
                color = SurfaceTheme.muted,
                fontSize = 12.sp
            )
            problem?.let { Text(it, color = SurfaceTheme.warning, fontSize = 13.sp) }
            val facts = listing?.facts.orEmpty()
            if (listing != null && facts.isEmpty()) {
                Text("Nothing yet. Talk to Marie and she’ll start learning your preferences.", color = SurfaceTheme.muted, fontSize = 14.sp)
            }
            facts.forEach { fact ->
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(fact.text, color = Color.White, fontSize = 15.sp)
                        Text(
                            if (fact.source == "rider") "You asked her to remember" else "Learned from a conversation",
                            color = SurfaceTheme.muted,
                            fontSize = 11.sp
                        )
                    }
                    IconButton(onClick = { scope.launch { runCatching { memory.forget(fact) }.onFailure { problem = it.message }; reload() } }) {
                        Icon(Icons.Filled.Close, contentDescription = "Forget “${fact.text}”", tint = SurfaceTheme.muted)
                    }
                }
            }
            val habits = listing?.habits.orEmpty()
            if (habits.isNotEmpty()) {
                Text("Your frequent requests", color = SurfaceTheme.accentText, fontSize = 12.sp)
                habits.forEach { Text(it, color = SurfaceTheme.muted, fontSize = 13.sp) }
            }
            if (facts.isNotEmpty() || habits.isNotEmpty()) {
                TextButton(onClick = { confirmingForgetAll = true }) { Text("Forget everything", color = SurfaceTheme.accentText) }
            }
        }
    }

    if (confirmingForgetAll) {
        AlertDialog(
            onDismissRequest = { confirmingForgetAll = false },
            title = { Text("Forget everything Marie knows about you?") },
            text = { Text("This removes every remembered fact and your request history. It can’t be undone.") },
            confirmButton = {
                TextButton(onClick = {
                    confirmingForgetAll = false
                    scope.launch { runCatching { memory.forgetEverything() }.onFailure { problem = it.message }; reload() }
                }) { Text("Forget everything") }
            },
            dismissButton = { TextButton(onClick = { confirmingForgetAll = false }) { Text("Cancel") } }
        )
    }
}

private val Int.dp get() = androidx.compose.ui.unit.Dp(this.toFloat())
