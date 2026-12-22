package app.watchip.data

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.IOException
import java.security.cert.CertPathValidatorException
import java.security.cert.CertificateException
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLPeerUnverifiedException

/** What answered at an address. */
sealed interface Probe {
    /** A Watchip server, at [base] after any redirects. */
    data class Found(val base: HttpUrl, val info: ServerInfo) : Probe {
        val tooNew: Boolean get() = (info.apiVersion ?: 1) > API_VERSION
    }

    /** Watchip from before apps could connect (0.3.0 and older). */
    data class OldServer(val version: String?) : Probe

    /** Something answered, but not Watchip. */
    data object NotWatchip : Probe

    /** HTTPS with a certificate this device doesn't trust. */
    data object Untrusted : Probe

    data object Unreachable : Probe
}

/** The outcome of checking what the user typed. */
sealed interface Connection {
    data class Ok(val found: Probe.Found) : Connection
    data class Failed(val message: String) : Connection
}

/** Checks addresses with `GET /api/server` (docs/connecting.md, sections 1 and 2). */
class Connector(http: OkHttpClient) {
    private val client = http.newBuilder()
        .callTimeout(5, TimeUnit.SECONDS)
        .connectTimeout(5, TimeUnit.SECONDS)
        .followRedirects(true)
        .followSslRedirects(true)
        .build()

    /** A shorter timeout for sweeping the home network. */
    val sweepClient: OkHttpClient = http.newBuilder()
        .callTimeout(1500, TimeUnit.MILLISECONDS)
        .connectTimeout(1500, TimeUnit.MILLISECONDS)
        .followRedirects(false)
        .build()

    suspend fun probe(base: HttpUrl, http: OkHttpClient = client): Probe {
        val request = Request.Builder().url(WatchipApi.resolve(base, "/api/server")).get().build()
        val response = try {
            http.newCall(request).await()
        } catch (e: CancellationException) {
            throw e
        } catch (e: IOException) {
            return if (untrusted(e)) Probe.Untrusted else Probe.Unreachable
        }
        response.use {
            val text = runCatching { it.body.string() }.getOrNull() ?: return Probe.NotWatchip
            val json = runCatching { ApiJson.parseToJsonElement(text) as? JsonObject }.getOrNull()
            if (!it.isSuccessful || json == null) return Probe.NotWatchip
            val product = json["product"]?.jsonPrimitive?.contentOrNull
            if (product == "watchip") {
                val info = runCatching { ApiJson.decodeFromJsonElement(ServerInfo.serializer(), json) }.getOrNull()
                    ?: return Probe.NotWatchip
                return Probe.Found(Addresses.baseOf(it.request.url), info)
            }
            if (json.containsKey("version") && json.containsKey("setup_required")) {
                return Probe.OldServer(json["version"]?.jsonPrimitive?.contentOrNull)
            }
            return Probe.NotWatchip
        }
    }

    /**
     * Checks every candidate for what the user typed at once, and takes the
     * first one in order of preference that is Watchip.
     */
    suspend fun connect(typed: String): Connection = coroutineScope {
        val candidates = Addresses.candidates(typed)
        if (candidates.isEmpty()) return@coroutineScope Connection.Failed("That doesn't look like an address.")
        val probes = candidates.map { async { probe(it) } }
        val results = mutableListOf<Probe>()
        for (probe in probes) {
            val result = probe.await()
            if (result is Probe.Found) {
                probes.forEach { it.cancel() }
                return@coroutineScope Connection.Ok(result)
            }
            results += result
        }
        val host = candidates.first().host
        Connection.Failed(
            results.filterIsInstance<Probe.OldServer>().firstOrNull()?.let {
                "This server runs Watchip ${it.version ?: "0.3.0 or older"}. Update it to use the app."
            } ?: if (Probe.NotWatchip in results) {
                "$host answered, but it isn't a Watchip server. Watchip uses port $DEFAULT_PORT unless it was changed."
            } else if (Probe.Untrusted in results) {
                "$host has a certificate this device doesn't trust."
            } else {
                "Couldn't reach $host. Check the address and that Watchip is running."
            },
        )
    }

    private fun untrusted(e: Throwable): Boolean {
        var cause: Throwable? = e
        while (cause != null) {
            if (cause is SSLPeerUnverifiedException || cause is CertPathValidatorException ||
                cause is CertificateException
            ) {
                return true
            }
            cause = cause.cause
        }
        return false
    }
}
