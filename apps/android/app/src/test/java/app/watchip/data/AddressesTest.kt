package app.watchip.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import okhttp3.HttpUrl.Companion.toHttpUrl

/** docs/connecting.md, section 2: what to try for what the user typed. */
class AddressesTest {
    private fun tries(typed: String) = Addresses.candidates(typed).map { Addresses.display(it) }

    @Test
    fun hostWithoutPortTriesHttpsThenWatchipsPortThenHttp() {
        assertEquals(
            listOf("https://nas.local", "http://nas.local:8460", "http://nas.local"),
            tries("  nas.local/ "),
        )
    }

    @Test
    fun hostWithPortTriesHttpsThenHttp() {
        assertEquals(listOf("https://192.168.1.20:8460", "http://192.168.1.20:8460"), tries("192.168.1.20:8460"))
    }

    @Test
    fun schemeIsTriedAlone() {
        assertEquals(listOf("http://192.168.1.20:9000"), tries("http://192.168.1.20:9000/"))
        assertEquals(listOf("https://media.example.com/watchip"), tries("https://media.example.com/watchip"))
    }

    @Test
    fun pathIsKeptBehindAReverseProxy() {
        assertEquals(
            listOf("https://example.com/watchip", "http://example.com:8460/watchip", "http://example.com/watchip"),
            tries("example.com/watchip"),
        )
    }

    @Test
    fun ipv6InBrackets() {
        assertEquals(listOf("https://[fd00::12]:8460", "http://[fd00::12]:8460"), tries("[fd00::12]:8460"))
        assertEquals(
            listOf("https://[fd00::12]", "http://[fd00::12]:8460", "http://[fd00::12]"),
            tries("fd00::12"),
        )
    }

    @Test
    fun notAnAddress() {
        assertEquals(emptyList<String>(), tries(""))
        assertEquals(emptyList<String>(), tries("ftp://example.com"))
        assertEquals(emptyList<String>(), tries("two words"))
    }

    @Test
    fun apiPathsKeepTheBasePath() {
        assertEquals(
            "https://example.com/watchip/api/server",
            WatchipApi.resolve("https://example.com/watchip".toHttpUrl(), "/api/server").toString(),
        )
        assertEquals(
            "http://10.0.0.5:8460/api/items/3",
            WatchipApi.resolve("http://10.0.0.5:8460/".toHttpUrl(), "/api/items/3").toString(),
        )
    }

    @Test
    fun baseAfterRedirect() {
        assertEquals(
            "https://example.com/watchip",
            Addresses.display(Addresses.baseOf("https://example.com/watchip/api/server".toHttpUrl())),
        )
    }

    @Test
    fun homeAddresses() {
        listOf("10.1.2.3", "172.20.0.1", "192.168.0.10", "100.100.1.1", "169.254.3.4", "fd00::1", "fe80::1", "nas.local", "nas")
            .forEach { assertTrue(it, Addresses.isLocal(it)) }
        listOf("8.8.8.8", "172.32.0.1", "100.128.0.1", "media.example.com", "2001:db8::1")
            .forEach { assertFalse(it, Addresses.isLocal(it)) }
    }

    @Test
    fun warnsOnlyForPlainHttpToPublicAddresses() {
        assertTrue(Addresses.isInsecurePublic("http://media.example.com".toHttpUrl()))
        assertFalse(Addresses.isInsecurePublic("https://media.example.com".toHttpUrl()))
        assertFalse(Addresses.isInsecurePublic("http://192.168.1.20:8460".toHttpUrl()))
    }
}
