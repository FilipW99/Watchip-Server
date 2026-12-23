package app.watchip.player

import app.watchip.data.ApiJson
import app.watchip.data.OnlineSubtitleSearch
import app.watchip.data.SubtitleTiming
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Locale

class SubtitleToolsTest {
    @Test
    fun describesTimingsLikeTheWebClient() {
        assertEquals("As in the subtitle file", describeTiming(null))
        assertEquals("As in the subtitle file", describeTiming(SubtitleTiming(offset = 0.0002)))
        assertEquals("As in the subtitle file", describeTiming(SubtitleTiming(offset = 0.04)))
        assertEquals("Shown 0.3 seconds later", describeTiming(SubtitleTiming(offset = 0.3)))
        assertEquals("Shown 1 second earlier", describeTiming(SubtitleTiming(offset = -1.0)))
        assertEquals("Shown 2 seconds later", describeTiming(SubtitleTiming(offset = 2.0)))
        assertEquals(
            "Shown matched to the video's frame rate and 1.5 seconds earlier",
            describeTiming(SubtitleTiming(offset = -1.5, speed = 1.0427)),
        )
        assertTrue(SubtitleTiming(offset = 0.0, speed = 1.0).isUnchanged)
        assertFalse(SubtitleTiming(offset = 0.1).isUnchanged)
    }

    @Test
    fun readsSearchResultsAndKeepsThemForDownloading() {
        val search = ApiJson.decodeFromString(
            OnlineSubtitleSearch.serializer(),
            """
            {"language":"swe","languages":["swe","eng"],
             "providers":[{"key":"opensubtitles","name":"OpenSubtitles.com"},{"key":"subdl","name":"SubDL"}],
             "results":[
               {"provider":"opensubtitles","id":"123","language":"swe","release":"Movie.2010.1080p",
                "hearing_impaired":true,"forced":false,"hash_match":true,"machine_translated":false,
                "downloads":12345,"score":90,"something_new":[1,2]},
               {"provider":"subdl","id":"x/9.zip","language":"swe","release":null,"hearing_impaired":false,
                "forced":true,"hash_match":false,"machine_translated":true,"downloads":null,"score":10}
             ],
             "errors":["SubDL: daily limit reached"]}
            """.trimIndent(),
        )
        assertEquals(listOf("swe", "eng"), search.languages)
        val (first, second) = search.candidates
        assertEquals("opensubtitles", first.provider)
        assertEquals("Movie.2010.1080p", first.release)
        // Sent back as the server sent it, fields the app doesn't know included.
        assertTrue(first.json.containsKey("something_new"))
        assertEquals("123", first.json["id"]!!.jsonPrimitive.content)
        val locale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        try {
            assertEquals("Made for this file · SDH · 12,345 downloads · OpenSubtitles", first.details())
        } finally {
            Locale.setDefault(locale)
        }
        assertEquals(null, second.release)
        assertEquals("Foreign parts only · Machine translated · SubDL", second.details())
    }

    @Test
    fun offersTheWebClientsLanguages() {
        assertEquals(SUBTITLE_LANGUAGES.size, SUBTITLE_LANGUAGES.toSet().size)
        assertTrue(SUBTITLE_LANGUAGES.all { it.length == 3 })
        assertTrue("swe" in SUBTITLE_LANGUAGES && "eng" in SUBTITLE_LANGUAGES)
    }
}
