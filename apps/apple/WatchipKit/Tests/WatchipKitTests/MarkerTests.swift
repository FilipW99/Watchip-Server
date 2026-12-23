import Testing
@testable import WatchipKit

/// Skip intro and the *Up next* timing, as in the web client.
@Suite struct MarkerTests {
    let intro = Marker(kind: .intro, startSecs: 60, endSecs: 150)
    let midCredits = Marker(kind: .credits, startSecs: 1200, endSecs: 1260)
    let endCredits = Marker(kind: .credits, startSecs: 1300, endSecs: 1380, atEnd: true)

    @Test func skipsTheIntroAndCreditsWithMoreAfterThem() {
        let markers = [intro, midCredits, endCredits]
        #expect(Marker.skippable(in: markers, at: 59.9) == nil)
        #expect(Marker.skippable(in: markers, at: 60) == intro)
        #expect(Marker.skippable(in: markers, at: 148.9) == intro)
        // The button goes in the last second.
        #expect(Marker.skippable(in: markers, at: 149.5) == nil)
        #expect(Marker.skippable(in: markers, at: 1230) == midCredits)
        #expect(midCredits.skipTitle == "Skip credits")
        #expect(intro.skipTitle == "Skip intro")
        // Credits that run to the end get Up next instead.
        #expect(Marker.skippable(in: markers, at: 1320) == nil)
        #expect(Marker.skippable(in: [Marker(kind: .unknown, startSecs: 0, endSecs: 30)], at: 10) == nil)
    }

    @Test func upNextAtTheCredits() {
        let schedule = UpNextSchedule(duration: 1380, markers: [intro, endCredits])
        #expect(schedule.credits == endCredits)
        #expect(!schedule.nearEnd(at: 1299))
        #expect(schedule.nearEnd(at: 1300))
        #expect(schedule.playAt(countdownFrom: 1300) == 1310)
        // Jumping into the middle of the credits gives the full countdown.
        #expect(schedule.playAt(countdownFrom: 1350) == 1360)
        #expect(schedule.playAt(countdownFrom: 1375) == 1380)
    }

    @Test func upNextWithoutCredits() {
        let schedule = UpNextSchedule(duration: 1380, markers: [intro, midCredits])
        #expect(schedule.credits == nil)
        #expect(schedule.showAt == 1350)
        #expect(schedule.playAt(countdownFrom: 1350) == 1380)
        // Short videos: the last 5%.
        #expect(UpNextSchedule(duration: 200, markers: []).showAt == 190)
        // Unknown length: never.
        #expect(!UpNextSchedule(duration: 0, markers: [endCredits]).nearEnd(at: 5000))
        // Credits found to start at the very end don't count.
        let late = Marker(kind: .credits, startSecs: 1379.5, endSecs: 1380, atEnd: true)
        #expect(UpNextSchedule(duration: 1380, markers: [late]).credits == nil)
    }
}
