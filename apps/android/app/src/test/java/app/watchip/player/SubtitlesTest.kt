package app.watchip.player

import app.watchip.data.SubtitleTiming
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SubtitlesTest {
    private val vtt = """
        WEBVTT

        1
        00:00:01.000 --> 00:00:03.500 align:center
        Hello <i>there</i>
        &lt;friend&gt;

        00:02.000 --> 00:04.000
        <v Bob>Overlapping</v>

        00:10.000 --> 00:09.000
        Ends before it starts
    """.trimIndent()

    @Test
    fun parsesCuesAndStyles() {
        val cues = WebVtt.parse(vtt)
        assertEquals(2, cues.size)
        assertEquals(1.0, cues[0].start, 1e-9)
        assertEquals(3.5, cues[0].end, 1e-9)
        assertEquals(listOf(Run("Hello "), Run("there", italic = true)), cues[0].lines[0].runs)
        assertEquals("<friend>", cues[0].lines[1].runs.single().text)
        assertEquals("Overlapping", cues[1].lines[0].runs.single().text)
    }

    @Test
    fun times() {
        assertEquals(3723.25, WebVtt.time("01:02:03.250")!!, 1e-9)
        assertEquals(62.5, WebVtt.time("01:02,500")!!, 1e-9)
        assertNull(WebVtt.time("nonsense"))
    }

    @Test
    fun findsShowingCues() {
        val index = CueIndex(WebVtt.parse(vtt))
        assertEquals(0, index.at(0.5).size)
        assertEquals(1, index.at(1.5).size)
        assertEquals(2, index.at(2.5).size)
        assertEquals(1, index.at(3.7).size)
        assertEquals(0, index.at(5.0).size)
    }

    @Test
    fun timingMovesCues() {
        // Shown at speed * t + offset: at video time 12 s, cues written for 5 s show.
        assertEquals(5.0, SubtitleTiming(offset = 2.0, speed = 2.0).cueTime(12.0), 1e-9)
        assertEquals(12.0, (null as SubtitleTiming?).cueTime(12.0), 1e-9)
    }

    @Test
    fun webVttVersionOfATrack() {
        assertEquals("/api/play/s/subtitles/x1.vtt", Playback.vttPath("/api/play/s/subtitles/x1.ass"))
        assertEquals("/api/play/s/subtitles/3.vtt", Playback.vttPath("/api/play/s/subtitles/3.vtt"))
    }

    @Test
    fun capabilitiesOnlyOfferCodecsTheDevicePlays() {
        val caps = DeviceCapabilities.capabilities(listOf("h264", "vp9"), listOf("aac", "eac3", "opus"), 1920, 1080)
        assertEquals(listOf("h264"), caps.hlsVideoCodecs)
        assertEquals(listOf("aac", "eac3"), caps.hlsAudioCodecs)
        assertEquals(false, caps.h264TenBit)
    }
}
