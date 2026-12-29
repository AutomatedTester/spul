package dev.spul.checkout

import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.RecordedRequest
import org.json.JSONObject
import org.json.JSONTokener

/**
 * Answers what the app asks for from one of the web client's tapes. The app
 * has to ask for the same things, so a request that the tape does not have
 * is in [unanswered], and fails the test. What the web client never asks for
 * can be in [also]: a request, and the one on the tape whose answer it gets,
 * or an answer of its own, in JSON.
 */
class Tape(name: String, private val also: Map<String, String> = emptyMap()) : Dispatcher() {
    private class Entry(val method: String, val path: String, val body: String?, val status: Int, val answer: String) {
        fun response() = MockResponse().setResponseCode(status).setHeader("content-type", "application/json").setBody(answer)
    }

    private val all = read(name)
    /** What the app has not asked for. */
    private val left = all.toMutableList()
    val unanswered = mutableListOf<String>()

    fun unasked(): List<String> = synchronized(this) { left.map { "${it.method} ${it.path}" } }

    @Synchronized
    override fun dispatch(request: RecordedRequest): MockResponse {
        val body = request.body.readUtf8()
        val entry = left.firstOrNull { it.method == request.method && it.path == request.path && same(it.body, body) }
        if (entry == null) {
            val like = also["${request.method} ${request.path}"]
            if (like?.startsWith("{") == true) return MockResponse().setHeader("content-type", "application/json").setBody(like)
            all.find { "${it.method} ${it.path}" == like }?.let { return it.response() }
            unanswered += "${request.method} ${request.path} $body".trim()
            return MockResponse().setResponseCode(599).setBody("""{"error":"not on the tape"}""")
        }
        left -= entry
        return entry.response()
    }

    private companion object {
        const val APP = "{app}"

        fun read(name: String): List<Entry> {
            val file = checkNotNull(Tape::class.java.classLoader!!.getResourceAsStream("$name.json")) { "no tape $name" }
            val entries = JSONObject(file.bufferedReader().readText()).getJSONArray("entries")
            return (0 until entries.length()).map(entries::getJSONObject).filter { it.getJSONObject("request").getString("url").startsWith(APP) }.map {
                val (request, response) = it.getJSONObject("request") to it.getJSONObject("response")
                Entry(
                    request.getString("method"),
                    request.getString("url").removePrefix(APP),
                    if (request.has("body")) request.getString("body") else null,
                    response.getInt("status"),
                    response.getString("body"),
                )
            }
        }

        /** Whether two JSON bodies say the same. */
        fun same(tape: String?, sent: String): Boolean =
            if (tape == null) sent.isEmpty() else sent.isNotEmpty() && "${JSONTokener(tape).nextValue()}" == "${JSONTokener(sent).nextValue()}"
    }
}
