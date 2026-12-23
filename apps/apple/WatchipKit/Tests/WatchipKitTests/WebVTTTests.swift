import Testing
@testable import WatchipKit

@Suite struct WebVTTTests {
    let sample = """
    WEBVTT
    X-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:0

    NOTE made by Watchip

    1
    00:00:01.000 --> 00:00:03.500 align:middle line:90%
    Hello <i>there</i>,
    <b>General</b> Kenobi &amp; co

    00:01:02,5 --> 00:01:04.25
    <c.yellow>Coloured</c> &#x2665;\r
    \t
    01:00:00.000 --> 01:00:02.000
    <v Bob>Voice</v>

    00:00:05.000 --> 00:00:04.000
    Backwards, dropped

    00:00:06.000 --> 00:00:07.000
    <i> </i>
    """

    @Test func parsesCues() {
        let cues = WebVTT.parse(sample)
        #expect(cues.count == 3)
        #expect(cues[0].start == 1)
        #expect(cues[0].end == 3.5)
        #expect(cues[0].lines == [
            [SubtitleRun(text: "Hello "), SubtitleRun(text: "there", italic: true), SubtitleRun(text: ",")],
            [SubtitleRun(text: "General", bold: true), SubtitleRun(text: " Kenobi & co")],
        ])
        #expect(cues[1].start == 62.5)
        #expect(cues[1].end == 64.25)
        #expect(cues[1].lines == [[SubtitleRun(text: "Coloured"), SubtitleRun(text: " \u{2665}")]])
        #expect(cues[2].start == 3600)
        #expect(cues[2].lines == [[SubtitleRun(text: "Voice")]])
    }

    @Test func times() {
        #expect(WebVTT.parseTime("00:01.000") == 1)
        #expect(WebVTT.parseTime("1:02:03.4") == 3723.4)
        #expect(WebVTT.parseTime("100:00:00.000") == 360_000)
        #expect(WebVTT.parseTime("00:61.000") == nil)
        #expect(WebVTT.parseTime("abc") == nil)
        #expect(WebVTT.parseTime("00:01") == nil)
    }

    @Test func entities() {
        #expect(WebVTT.decodeEntities("a &lt;b&gt; &unknown; &#65;&") == "a <b> &unknown; A&")
    }

    @Test func cueIndexFindsOverlappingCues() {
        let long = SubtitleCue(start: 0, end: 100, lines: [[SubtitleRun(text: "long")]])
        let short = SubtitleCue(start: 10, end: 12, lines: [[SubtitleRun(text: "short")]])
        let later = SubtitleCue(start: 50, end: 51, lines: [[SubtitleRun(text: "later")]])
        let index = CueIndex([later, short, long])
        #expect(index.at(11).map(\.start) == [0, 10])
        #expect(index.at(12).map(\.start) == [0])
        #expect(index.at(50.5).map(\.start) == [0, 50])
        #expect(index.at(100).isEmpty)
        #expect(index.at(-1).isEmpty)
        #expect(CueIndex([]).at(5).isEmpty)
    }

    @Test func timingMovesCues() {
        let timing = SubtitleTiming(offset: 2, speed: 25.0 / 23.976)
        // Written for 100 s, shown at speed * 100 + 2.
        let shownAt = timing.speed * 100 + 2
        #expect(abs(timing.cueTime(at: shownAt) - 100) < 0.0001)
    }
}
