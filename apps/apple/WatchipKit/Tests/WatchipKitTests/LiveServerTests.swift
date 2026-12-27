import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import Testing
@testable import WatchipKit

/// Runs against a real server when WATCHIP_TEST_SERVER (an address as a
/// user would type it), WATCHIP_TEST_USER and WATCHIP_TEST_PASSWORD are
/// set. The server needs a movie (an H.264 MP4) and a show with an MKV
/// episode that has an external .srt file.
@Suite(.enabled(if: ProcessInfo.processInfo.environment["WATCHIP_TEST_SERVER"] != nil))
struct LiveServerTests {
    let environment = ProcessInfo.processInfo.environment

    func signIn() async throws -> WatchipClient {
        let found = try await ServerCheck.find(typed: environment["WATCHIP_TEST_SERVER"]!).get()
        #expect(found.info.product == "watchip")
        #expect(found.info.id != nil)
        let anonymous = WatchipClient(baseURL: found.baseURL)
        let login = try await anonymous.login(
            username: environment["WATCHIP_TEST_USER"] ?? "",
            password: environment["WATCHIP_TEST_PASSWORD"] ?? "",
            deviceName: "iPhone"
        )
        return anonymous.with(token: login.token)
    }

    @Test func browseAndPlay() async throws {
        let client = try await signIn()
        #expect(try await client.me().username == environment["WATCHIP_TEST_USER"])

        let libraries = try await client.libraries()
        let movies = try #require(libraries.first { $0.kind == .movies })
        let shows = try #require(libraries.first { $0.kind == .shows })
        let home = try await client.home()
        #expect(home.libraries.count == libraries.count)

        // A movie in MP4 plays as it is.
        let moviePage = try await client.libraryItems(movies.id, sort: .added, offset: 0, limit: 10)
        let movie = try #require(moviePage.items.first)
        let caps = DeviceCapabilities.make(hevc: true, av1: false, limitTo1080p: false)
        let direct = try await client.play(movie.id, PlayRequest(capabilities: caps))
        #expect(direct.method == .direct)
        let (_, streamResponse) = try await client.send(client.makeRequest("GET", direct.url))
        #expect(streamResponse.statusCode == 200)
        try await client.stopPlayback(direct.sessionId)

        // Progress (past the first 30 s) shows up as Continue watching.
        try await client.reportProgress(movie.id, position: 31, duration: 40)
        let resumed = try await client.item(movie.id)
        #expect(resumed.item.watch?.positionSecs == 31)
        #expect(try await client.home().continueWatching.contains { $0.id == movie.id })
        _ = try await client.setWatched(movie.id, watched: false)

        // An episode in MKV: the video is copied into HLS, AC-3 kept.
        let showPage = try await client.libraryItems(shows.id, sort: .title, offset: 0, limit: 10)
        let show = try #require(showPage.items.first)
        let showDetail = try await client.item(show.id)
        let season = try #require(showDetail.children.first)
        // An episode's page lists the show's seasons and their episodes.
        #expect(Set(try await client.children(show.id).map(\.id)) == Set(showDetail.children.map(\.id)))
        #expect(showDetail.onDeck != nil)
        let seasonDetail = try await client.item(season.id)
        let episode = try #require(seasonDetail.children.first)
        let episodeDetail = try await client.item(episode.id)
        #expect(episodeDetail.nextEpisode != nil)
        let hls = try await client.play(episode.id, PlayRequest(capabilities: caps, subtitle: nil))
        #expect(hls.method == .hls)
        #expect(hls.copyVideo)
        let (master, _) = try await client.send(client.makeRequest("GET", hls.url))
        #expect(String(decoding: master, as: UTF8.self).contains("#EXT-X-STREAM-INF"))

        // Its .srt file comes as WebVTT, which the app parses.
        let track = try #require(hls.subtitles.first { $0.format == .text })
        let path = try #require(track.webVTTPath)
        var cues: [SubtitleCue] = []
        for _ in 0..<10 {
            let (text, complete) = try await client.subtitleText(path: path, at: 0)
            cues = WebVTT.parse(text)
            if complete { break }
            try await Task.sleep(for: .seconds(1))
        }
        #expect(cues.first?.lines.first?.contains(SubtitleRun(text: "world", italic: true)) == true)
        try await client.stopPlayback(hls.sessionId)

        // Search finds the show, preferences can be changed.
        #expect(try await client.search(show.title).contains { $0.id == show.id })
        try await client.setSubtitleLanguage("eng")
        #expect(try await client.preferences().subtitleLanguage == "eng")
        try await client.setSubtitleLanguage(nil)
        #expect(try await client.preferences().subtitleLanguage == nil)

        try await client.logout()
        await #expect(throws: WatchipError.self) { try await client.me() }
    }

    /// An Apple TV shows a code; a signed-in phone enters it.
    @Test func signInWithACode() async throws {
        let phone = try await signIn()
        let tv = WatchipClient(baseURL: phone.baseURL)
        let code = try #require(try await tv.requestSignInCode(deviceName: "Apple TV"))
        #expect(code.code.count == 6)
        guard case .pending = try await tv.pollSignInCode(secret: code.secret) else {
            Issue.record("expected pending")
            return
        }
        // Case, spaces and dashes don't matter.
        let typed = code.code.lowercased().prefix(3) + "-" + code.code.lowercased().suffix(3)
        #expect(try await phone.approveSignInCode(String(typed)) == "Apple TV")
        guard case .approved(let token, let user) = try await tv.pollSignInCode(secret: code.secret) else {
            Issue.record("expected approved")
            return
        }
        #expect(user.username == environment["WATCHIP_TEST_USER"])
        #expect(try await tv.with(token: token).me().username == user.username)
        // The token is given once.
        guard case .expired = try await tv.pollSignInCode(secret: code.secret) else {
            Issue.record("expected expired after use")
            return
        }
        // A wrong code is refused.
        await #expect(throws: WatchipError.self) { try await phone.approveSignInCode("ZZZZZZ") }
        try await tv.with(token: token).logout()
    }
}
