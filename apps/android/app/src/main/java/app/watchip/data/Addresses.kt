// Turning what the user typed into server addresses to try, as described in
// docs/connecting.md (section 2), and telling home addresses from public ones.

package app.watchip.data

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/** The port Watchip listens on unless it was changed. */
const val DEFAULT_PORT = 8460

/** The newest `api_version` this app knows how to use. */
const val API_VERSION = 1

object Addresses {
    /**
     * The base URLs to try for what the user typed, best first: only the
     * given scheme when there is one; otherwise https before http, and
     * without a port https on 443, then Watchip's own port, then plain http.
     * Empty when it can't be an address.
     */
    fun candidates(typed: String): List<HttpUrl> {
        val input = typed.trim().trimEnd('/')
        if (input.isEmpty() || input.any { it.isWhitespace() }) return emptyList()
        val schemeMatch = Regex("^([a-zA-Z][a-zA-Z0-9+.-]*)://").find(input)
        if (schemeMatch != null) {
            val scheme = schemeMatch.groupValues[1].lowercase()
            if (scheme != "http" && scheme != "https") return emptyList()
            return listOfNotNull(base(input))
        }
        val slash = input.indexOf('/')
        var authority = if (slash >= 0) input.substring(0, slash) else input
        val path = if (slash >= 0) input.substring(slash) else ""
        if (authority.isEmpty() || authority.contains('@')) return emptyList()
        // A bare IPv6 address (more than one colon, no brackets) has no port.
        if (!authority.startsWith("[") && authority.count { it == ':' } > 1) authority = "[$authority]"
        val hasPort = Regex("^(\\[[^]]+]|[^:\\[\\]]+):\\d+$").matches(authority)
        val tries = if (hasPort) {
            listOf("https://$authority$path", "http://$authority$path")
        } else {
            listOf("https://$authority$path", "http://$authority:$DEFAULT_PORT$path", "http://$authority$path")
        }
        return tries.mapNotNull(::base).distinct()
    }

    /** A base URL without query or fragment; null when it isn't one. */
    private fun base(text: String): HttpUrl? {
        val url = text.toHttpUrlOrNull() ?: return null
        if (url.host.isEmpty()) return null
        return url.newBuilder().query(null).fragment(null).build()
    }

    /** The base URL after following redirects to `<base>/api/server`. */
    fun baseOf(finalUrl: HttpUrl): HttpUrl {
        val text = finalUrl.newBuilder().query(null).fragment(null).build().toString()
        val stripped = text.removeSuffix("/").removeSuffix("/api/server")
        return stripped.toHttpUrlOrNull() ?: finalUrl
    }

    /** How a base URL is shown and saved: no trailing slash. */
    fun display(url: HttpUrl): String = url.toString().trimEnd('/')

    /**
     * Whether a host is on the home network (or a private network such as
     * Tailscale): private and link-local IPv4 and IPv6 addresses, `.local`
     * names and names without a dot.
     */
    fun isLocal(host: String): Boolean {
        val h = host.removePrefix("[").removeSuffix("]").lowercase()
        ipv4(h)?.let { (a, b) ->
            return a == 10 || a == 127 ||
                (a == 172 && b in 16..31) ||
                (a == 192 && b == 168) ||
                (a == 100 && b in 64..127) ||
                (a == 169 && b == 254)
        }
        if (h.contains(':')) {
            if (h == "::1") return true
            val first = h.substringBefore(':').ifEmpty { "0" }.toIntOrNull(16) ?: return false
            return (first and 0xfe00) == 0xfc00 || (first and 0xffc0) == 0xfe80
        }
        return h.endsWith(".local") || !h.contains('.')
    }

    /** Warn before sending a password over http to a public address. */
    fun isInsecurePublic(url: HttpUrl): Boolean = !url.isHttps && !isLocal(url.host)

    private fun ipv4(host: String): Pair<Int, Int>? {
        val parts = host.split('.')
        if (parts.size != 4) return null
        val numbers = parts.map { it.toIntOrNull()?.takeIf { n -> n in 0..255 } ?: return null }
        return numbers[0] to numbers[1]
    }
}
