import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import Testing
@testable import WatchipKit

@Suite struct SubtitleTests {
    let base = URL(string: "http://192.168.1.20:8460")!

    static let searchJSON = """
    {"language":"swe","languages":["swe","eng"],
     "providers":[{"key":"opensubtitles","name":"OpenSubtitles.com"}],
     "results":[{"provider":"opensubtitles","id":"3673726","language":"swe","release":"House.of.Cards.S01E01.720p",
                 "hearing_impaired":true,"forced":false,"hash_match":true,"machine_translated":false,"downloads":1234,"score":90},
                {"provider":"subdl","id":"abc","language":"swe"}],
     "errors":["SubDL: daily limit reached"]}
    """

    @Test func searchesAndSendsTheCandidateBack() async throws {
        let stub = StubTransport { request in
            if request.httpMethod == "GET" { return (200, Self.searchJSON) }
            return (200, #"{"track_id":"ext-2","subtitles":[{"id":"ext-2","codec":"subrip","format":"text","language":"swe","external":true,"url":"/api/play/s1/subtitles/ext-2.vtt"}]}"#)
        }
        let client = WatchipClient(baseURL: base, token: "t", transport: stub)
        let search = try await client.searchSubtitles(itemID: 9, language: "swe", fileID: 4)
        #expect(stub.requests[0].url?.absoluteString == "http://192.168.1.20:8460/api/items/9/subtitles/online?language=swe&file_id=4")
        #expect(search.languages == ["swe", "eng"])
        #expect(search.errors.count == 1)
        let best = try #require(search.results.first)
        #expect(best.hashMatch && best.hearingImpaired)
        #expect(best.details == "Made for this file · SDH · \(Int64(1234).formatted()) downloads · OpenSubtitles")
        #expect(search.results[1].details == "SubDL")

        let download = try await client.downloadSubtitle(itemID: 9, candidate: best, fileID: 4, sessionID: "s1")
        #expect(download.trackId == "ext-2")
        #expect(download.subtitles?.first?.external == true)
        let body = try #require(stub.requests[1].httpBody)
        let json = try #require(try JSONSerialization.jsonObject(with: body) as? [String: Any])
        #expect(json["session_id"] as? String == "s1")
        #expect(json["file_id"] as? Int == 4)
        let candidate = try #require(json["candidate"] as? [String: Any])
        #expect(candidate["provider"] as? String == "opensubtitles")
        #expect(candidate["id"] as? String == "3673726")
        #expect(candidate["hash_match"] as? Bool == true)
        #expect(candidate["release"] as? String == "House.of.Cards.S01E01.720p")
    }

    @Test func syncAndTiming() async throws {
        let stub = StubTransport { request in
            if request.url?.path.hasSuffix("/sync") == true {
                return (200, #"{"timing":{"offset":-1.2,"speed":0.959,"manual":false,"sync":"synced"},"result":"synced"}"#)
            }
            return (200, #"{"offset":0.3,"speed":1,"manual":true}"#)
        }
        let client = WatchipClient(baseURL: base, token: "t", transport: stub)
        let synced = try await client.syncSubtitles(itemID: 3, sessionID: "s", track: "ext-0", automatic: true, audioStream: nil)
        #expect(synced.result == .synced)
        #expect(synced.timing?.sync == "synced")
        let body = try #require(stub.requests[0].httpBody)
        let json = try #require(try JSONSerialization.jsonObject(with: body) as? [String: Any])
        #expect(json["automatic"] as? Bool == true)
        #expect(json["audio_stream"] == nil)

        let timing = try await client.setSubtitleTiming(itemID: 3, sessionID: "s", track: "ext-0", offset: 0.3, speed: nil)
        #expect(timing.manual)
        #expect(stub.requests[1].httpMethod == "PUT")
        #expect(stub.requests[1].url?.path == "/api/items/3/subtitles/timing")
    }

    @Test func describesTimings() {
        #expect(Format.seconds(1) == "1 second")
        #expect(Format.seconds(0.1) == "0.1 seconds")
        #expect(Format.seconds(-2.5) == "2.5 seconds")
        #expect(Format.timing(nil) == "As in the subtitle file")
        #expect(Format.timing(SubtitleTiming(offset: 0.02, speed: 1)) == "As in the subtitle file")
        #expect(Format.timing(SubtitleTiming(offset: 1, speed: 1)) == "Shown 1 second later")
        #expect(Format.timing(SubtitleTiming(offset: -0.3, speed: 1)) == "Shown 0.3 seconds earlier")
        #expect(Format.timing(SubtitleTiming(offset: 2.5, speed: 0.959)) == "Shown matched to the video's frame rate and 2.5 seconds later")
        #expect(Format.language("ger") == "German")
        #expect(Format.language("deu") == "German")
        #expect(Format.subtitleLanguages.first == "alb")
        // An old server without manual/sync still decodes.
        let old = try? Client.decode(#"{"offset":1,"speed":1}"#)
        #expect(old?.manual == false)
    }

    enum Client {
        static func decode(_ json: String) throws -> SubtitleTiming {
            try WatchipClient.decoder.decode(SubtitleTiming.self, from: Data(json.utf8))
        }
    }
}
