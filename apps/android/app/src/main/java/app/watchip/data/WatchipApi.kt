package app.watchip.data

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.serializer
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.net.URLEncoder
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** A request that failed: status 0 when the server couldn't be reached. */
class ApiException(val status: Int, message: String) : IOException(message) {
    val unauthorized: Boolean get() = status == 401
    val notFound: Boolean get() = status == 404
}

/** Runs the call without blocking a thread, cancelling it with the coroutine. */
suspend fun Call.await(): Response = suspendCancellableCoroutine { continuation ->
    continuation.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onResponse(call: Call, response: Response) {
            continuation.resume(response) { _, value, _ -> value.close() }
        }

        override fun onFailure(call: Call, e: IOException) {
            continuation.resumeWithException(e)
        }
    })
}

private val JSON_TYPE = "application/json".toMediaType()

/**
 * The API of one Watchip server, reached at [base] (which may include a
 * path, behind a reverse proxy). Signed in when [token] is set.
 */
class WatchipApi(
    private val http: OkHttpClient,
    val base: HttpUrl,
    val token: String?,
    /** Called when the server says the token is no longer valid. */
    private val onUnauthorized: () -> Unit = {},
) {
    /** The absolute URL of a server path such as `/api/play/...`. */
    fun url(path: String): HttpUrl = resolve(base, path)

    /** Artwork from the server's TMDB cache; [size] is a TMDB size such as w342. */
    fun imageUrl(path: String?, size: String): String? =
        path?.let { url("/api/images/$size$it").toString() }

    suspend fun server(): ServerInfo = get("/api/server")

    suspend fun login(username: String, password: String, device: String): LoginResponse =
        send("POST", "/api/auth/login", encode(LoginRequest(username, password, device)))

    suspend fun logout() {
        text("POST", "/api/auth/logout", null)
    }

    suspend fun startCodeSignIn(device: String): CodeResponse =
        send("POST", "/api/auth/code", encode(CodeRequest(device)))

    suspend fun pollCodeSignIn(secret: String): CodePollResponse =
        send("POST", "/api/auth/code/poll", encode(CodePoll(secret)))

    suspend fun approveCode(code: String): CodeApproved =
        send("POST", "/api/auth/code/approve", encode(CodeApprove(code)))

    suspend fun me(): User = get("/api/auth/me")

    suspend fun preferences(): Preferences = get("/api/auth/me/preferences")

    suspend fun setAutoplay(on: Boolean): Preferences =
        send("PUT", "/api/auth/me/preferences", encode(AutoplayUpdate(on)))

    /** The subtitle language to start videos with: a code, "und", or null for none. */
    suspend fun setSubtitleLanguage(language: String?) {
        // Null has to be sent: a field left out means "unchanged".
        val body = buildJsonObject { put("subtitle_language", language?.let(::JsonPrimitive) ?: JsonNull) }
        text("PUT", "/api/auth/me/preferences", body.toString())
    }

    suspend fun home(): Home = get("/api/home")

    suspend fun libraries(): List<Library> = get("/api/libraries")

    suspend fun libraryItems(id: Long, sort: String, offset: Int, limit: Int): ItemsPage =
        get("/api/libraries/$id/items?sort=$sort&offset=$offset&limit=$limit")

    suspend fun item(id: Long): ItemDetail {
        val text = text("GET", "/api/items/$id", null)
        return ItemDetail(
            item = ApiJson.decodeFromString(Item.serializer(), text),
            extras = ApiJson.decodeFromString(ItemExtras.serializer(), text),
        )
    }

    suspend fun children(id: Long): List<Item> = get("/api/items/$id/children")

    suspend fun search(query: String): List<Item> =
        get("/api/search?q=${URLEncoder.encode(query, "UTF-8")}")

    suspend fun setWatched(id: Long, watched: Boolean): Item =
        send("PUT", "/api/items/$id/watched", encode(WatchedUpdate(watched)))

    suspend fun progress(id: Long, position: Double, duration: Double?) {
        text("POST", "/api/items/$id/progress", encode(ProgressReport(position, duration)))
    }

    suspend fun play(id: Long, request: PlayRequest): PlayResponse =
        send("POST", "/api/items/$id/play", encode(request))

    suspend fun stopPlayback(sessionId: String) {
        text("DELETE", "/api/play/$sessionId", null)
    }

    suspend fun syncSubtitles(itemId: Long, request: SubtitleSyncRequest): SubtitleSyncResult =
        send("POST", "/api/items/$itemId/subtitles/sync", encode(request))

    /** Moves a text track's subtitles; kept on the server for everyone who plays the file. */
    suspend fun setSubtitleTiming(itemId: Long, update: SubtitleTimingUpdate): SubtitleTiming =
        send("PUT", "/api/items/$itemId/subtitles/timing", encode(update))

    /** Searches the subtitle sites the server is set up with; [language] null for its first suggestion. */
    suspend fun searchSubtitles(itemId: Long, language: String?, fileId: Long?): OnlineSubtitleSearch {
        val query = listOfNotNull(
            language?.let { "language=${URLEncoder.encode(it, "UTF-8")}" },
            fileId?.let { "file_id=$it" },
        ).joinToString("&")
        return get("/api/items/$itemId/subtitles/online" + if (query.isEmpty()) "" else "?$query")
    }

    /** Downloads a search result next to the video and adds it to the playback session. */
    suspend fun downloadSubtitle(itemId: Long, candidate: OnlineSubtitle, fileId: Long?, sessionId: String?): SubtitleDownload {
        val body = buildJsonObject {
            put("candidate", candidate.json)
            fileId?.let { put("file_id", it) }
            sessionId?.let { put("session_id", it) }
        }
        return send("POST", "/api/items/$itemId/subtitles/online", body.toString())
    }

    /** A text subtitle track as WebVTT, and whether the server is still reading it (202). */
    suspend fun subtitleText(url: HttpUrl): Pair<String, Boolean> {
        val response = try {
            http.newCall(request(url, "GET", null)).await()
        } catch (e: CancellationException) {
            throw e
        } catch (e: IOException) {
            throw ApiException(0, "Can't reach the Watchip server.")
        }
        response.use {
            if (!it.isSuccessful) throw ApiException(it.code, "Subtitles couldn't be loaded (${it.code})")
            return it.body.string() to (it.code == 202)
        }
    }

    private suspend inline fun <reified T> get(path: String): T = send("GET", path, null)

    private suspend inline fun <reified T> send(method: String, path: String, json: String?): T =
        ApiJson.decodeFromString(serializer<T>(), text(method, path, json).ifBlank { "{}" })

    private inline fun <reified B> encode(body: B): String = ApiJson.encodeToString(serializer<B>(), body)

    private suspend fun text(method: String, path: String, json: String?): String {
        val body: RequestBody? = json?.toRequestBody(JSON_TYPE)
            ?: if (method == "POST" || method == "PUT") "{}".toRequestBody(JSON_TYPE) else null
        val response = try {
            http.newCall(request(url(path), method, body)).await()
        } catch (e: CancellationException) {
            throw e
        } catch (e: IOException) {
            throw ApiException(0, "Can't reach the Watchip server.")
        }
        response.use {
            val text = it.body.string()
            if (!it.isSuccessful) {
                if (it.code == 401 && token != null) onUnauthorized()
                val message = runCatching { ApiJson.decodeFromString(ErrorBody.serializer(), text).error }
                    .getOrNull() ?: "Request failed (${it.code})"
                throw ApiException(it.code, message)
            }
            return text
        }
    }

    private fun request(url: HttpUrl, method: String, body: RequestBody?): Request =
        Request.Builder()
            .url(url)
            .method(method, body)
            .apply { token?.let { header("Authorization", "Bearer $it") } }
            .build()

    companion object {
        /** [path] (`/api/...`, with any query) under [base], keeping base's own path. */
        fun resolve(base: HttpUrl, path: String): HttpUrl {
            val prefix = base.toString().trimEnd('/')
            return (prefix + path).toHttpUrl()
        }
    }
}
