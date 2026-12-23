package app.watchip.data

import app.watchip.player.DeviceCapabilities
import app.watchip.player.Playback
import app.watchip.player.WebVtt
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.Request
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

/**
 * The app's API code against a running Watchip server. Skipped unless
 * WATCHIP_TEST_SERVER is set:
 *
 *     WATCHIP_TEST_SERVER=127.0.0.1:8460 WATCHIP_TEST_USER=filip \
 *     WATCHIP_TEST_PASSWORD=secret123 ./gradlew testDebugUnitTest --tests '*LiveServerTest*'
 *
 * The server needs a movie library with a movie that has an H.264/AAC MKV
 * file with two audio tracks and a text subtitle, and a show library with
 * a show of at least two episodes. It changes that user's watch state and
 * preferences. With a subtitle site set up on the server (SubDL can point
 * at a stand-in with `subdl_api_url` and `subdl_download_url`), it also
 * downloads a subtitle next to the movie.
 */
class LiveServerTest {
    private val address = System.getenv("WATCHIP_TEST_SERVER")
    private val http = OkHttpClient()

    @Test
    fun appTalksToARealServer() = runBlocking {
        assumeTrue("WATCHIP_TEST_SERVER isn't set", address != null)

        // Connecting as the server picker does.
        val connection = Connector(http).connect(address!!)
        assertTrue("$connection", connection is Connection.Ok)
        val found = (connection as Connection.Ok).found
        assertEquals("watchip", found.info.product)
        assertEquals(36, found.info.id?.length)
        assertFalse(found.tooNew)
        val nothing = Connector(http).connect("127.0.0.1:1")
        assertTrue("$nothing", nothing is Connection.Failed)

        // Signing in with a password.
        val anonymous = WatchipApi(http, found.base, null)
        val login = anonymous.login(
            System.getenv("WATCHIP_TEST_USER") ?: "filip",
            System.getenv("WATCHIP_TEST_PASSWORD") ?: "secret123",
            "Android phone",
        )
        var revoked = false
        val api = WatchipApi(http, found.base, login.token) { revoked = true }
        assertEquals(login.user.username, api.me().username)

        // Browsing.
        val home = api.home()
        val libraries = api.libraries()
        assertTrue(libraries.isNotEmpty())
        assertEquals(libraries.map { it.id }.toSet(), home.libraries.map { it.library.id }.toSet())
        val movies = libraries.first { it.kind == "movies" }
        val shows = libraries.first { it.kind == "shows" }
        val movieItems = api.libraryItems(movies.id, "added", 0, 100)
        assertEquals(movieItems.items.size, movieItems.total)
        val movie = movieItems.items.first { it.kind == "movie" }
        val show = api.libraryItems(shows.id, "title", 0, 100).items.first { it.kind == "show" }
        assertTrue((show.episodes?.total ?: 0) >= 2)
        val seasons = api.children(show.id)
        val episodes = api.children(seasons.first { it.kind == "season" }.id)
        assertTrue(episodes.size >= 2)
        val first = api.item(episodes[0].id)
        assertEquals("episode", first.item.kind)
        assertEquals(episodes[1].id, first.nextEpisode?.id)
        assertTrue(first.files.isNotEmpty())
        assertTrue(api.search(movie.title).any { it.id == movie.id })

        // Direct play, as a phone that plays H.264 and AAC.
        val capabilities = DeviceCapabilities.capabilities(listOf("h264"), listOf("aac"), 1920, 1080)
        val detail = api.item(movie.id)
        val file = detail.files.first()
        assertTrue(file.streams.count { it.kind == "audio" } >= 2)
        val direct = api.play(movie.id, PlayRequest(capabilities, subtitle = "none"))
        assertEquals("direct", direct.method)
        assertEquals(file.id, direct.file.id)
        assertTrue(direct.audioStreams.size >= 2)
        assertEquals(200, fetch(api, direct.url, range = true))

        // The text subtitle as WebVTT, the way the player loads it.
        val track = direct.subtitles.first { it.isText }
        val (vtt, partial) = api.subtitleText(api.url(Playback.vttPath(track.url!!)))
        assertFalse(partial)
        val cues = WebVtt.parse(vtt)
        assertTrue(vtt, cues.isNotEmpty())

        // Timing set in the player is kept for the file and comes back with the next session.
        val moved = api.setSubtitleTiming(movie.id, SubtitleTimingUpdate(direct.sessionId, track.id, 1.5))
        assertEquals(1.5, moved.offset, 1e-9)
        assertTrue(moved.manual)
        api.stopPlayback(direct.sessionId)
        val again = api.play(movie.id, PlayRequest(capabilities, subtitle = "none"))
        assertEquals(1.5, again.subtitles.first { it.id == track.id }.timing?.offset ?: 0.0, 1e-9)
        api.setSubtitleTiming(movie.id, SubtitleTimingUpdate(again.sessionId, track.id, 0.0, 1.0))
        // Syncing to the speech answers, even for a video with only tones in it.
        val sync = runCatching {
            api.syncSubtitles(movie.id, SubtitleSyncRequest(again.sessionId, track.id, automatic = false))
        }
        assertTrue(
            "$sync",
            sync.getOrNull()?.result in setOf("synced", "in_sync", "unsure") ||
                (sync.exceptionOrNull() as? ApiException)?.status == 503,
        )

        // Subtitles from the subtitle sites, when the server has one set up.
        if (again.onlineSubtitles) {
            val found = api.searchSubtitles(movie.id, null, file.id)
            assertTrue("$found", found.candidates.isNotEmpty())
            val downloaded = api.downloadSubtitle(movie.id, found.candidates.first(), file.id, again.sessionId)
            val added = downloaded.subtitles.orEmpty().first { it.id == downloaded.trackId }
            assertTrue(added.external && added.isText)
            val (text, _) = api.subtitleText(api.url(Playback.vttPath(added.url!!)))
            assertTrue(text, WebVtt.parse(text).isNotEmpty())
        } else {
            val error = runCatching { api.searchSubtitles(movie.id, null, file.id) }.exceptionOrNull()
            assertTrue("$error", error is ApiException && error.status == 503)
        }
        api.stopPlayback(again.sessionId)

        // A second audio track makes it HLS.
        val second = direct.audioStreams[1].index
        val hls = api.play(movie.id, PlayRequest(capabilities, audioStream = second, subtitle = "none"))
        assertTrue(hls.isHls)
        assertEquals(second, hls.selectedAudio)
        assertEquals(200, fetch(api, hls.url))
        api.stopPlayback(hls.sessionId)

        // Progress (past the 30 s the server ignores) shows up under Continue
        // watching, and resumes. The test movie must be longer than 45 s.
        api.progress(movie.id, 40.0, direct.durationSecs)
        assertTrue(api.home().continueWatching.any { it.id == movie.id })
        val resumed = api.play(movie.id, PlayRequest(capabilities, subtitle = "none"))
        assertEquals(40.0, resumed.resumeSecs ?: 0.0, 1.0)
        api.stopPlayback(resumed.sessionId)
        assertTrue(api.setWatched(movie.id, true).watch?.watched == true)
        assertFalse(api.setWatched(movie.id, false).watch?.watched == true)

        // Preferences.
        assertFalse(api.setAutoplay(false).autoplayNext)
        assertTrue(api.setAutoplay(true).autoplayNext)
        api.setSubtitleLanguage("eng")
        assertEquals("eng", api.preferences().subtitleLanguage)
        api.setSubtitleLanguage(null)
        assertEquals(null, api.preferences().subtitleLanguage)

        // Signing a TV in with a code, approved from the phone.
        val code = anonymous.startCodeSignIn("Google TV")
        assertEquals("pending", anonymous.pollCodeSignIn(code.secret).status)
        assertEquals("Google TV", api.approveCode(code.code).deviceName)
        val approved = anonymous.pollCodeSignIn(code.secret)
        assertEquals("approved", approved.status)
        val tv = WatchipApi(http, found.base, approved.token)
        assertEquals(login.user.username, tv.me().username)

        // A signed-out token is reported as revoked.
        api.logout()
        val error = runCatching { api.me() }.exceptionOrNull()
        assertTrue("$error", error is ApiException && error.unauthorized)
        assertTrue(revoked)
        assertNotNull(tv.me())
        tv.logout()
    }

    private fun fetch(api: WatchipApi, path: String, range: Boolean = false): Int {
        val request = Request.Builder().url(api.url(path))
            .apply { if (range) header("Range", "bytes=0-1023") }
            .build()
        return http.newCall(request).execute().use { if (it.code == 206) 200 else it.code }
    }
}
