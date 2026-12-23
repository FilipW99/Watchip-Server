import Foundation
import Testing
@testable import WatchipKit

/// JSON in the shape the server sends (see crates/watchip-server/src/api).
@Suite struct ModelTests {
    func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try WatchipClient.decoder.decode(type, from: Data(json.utf8))
    }

    let episode = """
    {"id":42,"library_id":2,"kind":"episode","parent_id":41,"title":"Good News About Hell",
     "original_title":null,"year":2022,"season_number":1,"episode_number":1,"overview":"Mark leads a team.",
     "tagline":null,"genres":[],"rating":8.1,"runtime_minutes":57,"release_date":"2022-02-18",
     "poster_path":"/season.jpg","backdrop_path":"/backdrop.jpg","still_path":"/still.jpg","tmdb_id":1,
     "imdb_id":null,"metadata_status":"matched","metadata_updated_at":1,"added_at":1700000000,"updated_at":1700000000,
     "watch":{"item_id":42,"position_secs":600.5,"duration_secs":3420.0,"watched":false,"play_count":0,"last_watched_at":1700000100},
     "show_id":40,"show_title":"Severance"}
    """

    @Test func item() throws {
        let item = try decode(Item.self, episode)
        #expect(item.kind == .episode)
        #expect(item.showTitle == "Severance")
        #expect(item.watch?.positionSecs == 600.5)
        #expect(Format.subtitle(for: item) == "Severance · S1 · E1")
        #expect(Format.progress(of: item).map { ($0 * 1000).rounded() } == 176)
        #expect(Format.resumePosition(of: item) == 600.5)
    }

    @Test func unknownKindsDontBreakDecoding() throws {
        let item = try decode(Item.self, episode.replacingOccurrences(of: #""kind":"episode""#, with: #""kind":"trailer""#))
        #expect(item.kind == .unknown)
    }

    @Test func itemDetail() throws {
        let json = """
        {"id":40,"library_id":2,"kind":"show","parent_id":null,"title":"Severance","genres":["Drama"],
         "metadata_status":"matched","added_at":0,"updated_at":0,"watch":null,
         "episodes":{"total":19,"watched":3},
         "files":[],
         "children":[{"id":41,"library_id":2,"kind":"season","parent_id":40,"title":"Season 1","season_number":1,
                      "genres":[],"metadata_status":"matched","added_at":0,"updated_at":0,"watch":null,
                      "show_id":40,"show_title":"Severance","episodes":{"total":9,"watched":3}}],
         "on_deck":\(episode)}
        """
        let detail = try decode(ItemDetail.self, json)
        #expect(detail.item.title == "Severance")
        #expect(detail.item.genres == ["Drama"])
        #expect(detail.item.episodes?.total == 19)
        #expect(detail.children.first?.kind == .season)
        #expect(detail.onDeck?.id == 42)
        #expect(detail.nextEpisode == nil)
    }

    @Test func playResponse() throws {
        let json = """
        {"session_id":"s1","method":"hls","url":"/api/play/s1/hls/master.m3u8","duration_secs":3420.2,
         "resume_secs":600.5,"reasons":["container mkv isn't supported"],"copy_video":true,"copy_audio":false,
         "file":{"id":9,"item_id":42,"library_id":2,"path":"","size":123,"mtime":0,"container":"mkv",
                 "duration_secs":3420.2,"bitrate":null,"video_codec":"hevc","video_profile":"Main 10",
                 "pix_fmt":"yuv420p10le","width":3840,"height":2160,"audio_codec":"truehd","audio_channels":8,
                 "streams":[{"index":0,"kind":"video","codec":"hevc","default":true,"forced":false,"width":3840,"height":2160},
                            {"index":1,"kind":"audio","codec":"truehd","language":"eng","default":true,"forced":false,"channels":8},
                            {"index":2,"kind":"audio","codec":"ac3","language":"swe","default":false,"forced":false,"channels":6}],
                 "probe_error":null,"probed_at":1,"added_at":0,"file_name":"Severance.S01E01.mkv"},
         "audio_streams":[{"index":1,"kind":"audio","codec":"truehd","language":"eng","default":true,"forced":false,"channels":8},
                          {"index":2,"kind":"audio","codec":"ac3","language":"swe","default":false,"forced":false,"channels":6}],
         "selected_audio":1,
         "subtitles":[{"id":"3","codec":"ass","format":"text","language":"eng","default":false,"forced":false,
                       "hearing_impaired":true,"external":false,"url":"/api/play/s1/subtitles/3.ass",
                       "timing":{"offset":0.5,"speed":1.0,"manual":false,"sync":"synced"}},
                      {"id":"4","codec":"hdmv_pgs_subtitle","format":"image","language":"swe","default":false,
                       "forced":true,"hearing_impaired":false,"external":false}],
         "subtitle":"3","online_subtitles":true,
         "markers":[{"kind":"intro","start_secs":62.5,"end_secs":152.0,"at_end":false,"source":"audio"},
                    {"kind":"credits","start_secs":3300.0,"end_secs":3420.2,"at_end":true,"source":"video"},
                    {"kind":"recap","start_secs":0,"end_secs":30}]}
        """
        let play = try decode(PlayResponse.self, json)
        #expect(play.markers.map(\.kind) == [.intro, .credits, .unknown])
        #expect(play.markers[0] == Marker(kind: .intro, startSecs: 62.5, endSecs: 152))
        #expect(play.markers[1].atEnd)
        #expect(play.method == .hls)
        #expect(play.copyVideo)
        #expect(!play.isFullTranscode)
        #expect(play.file.fileName == "Severance.S01E01.mkv")
        #expect(play.file.streams?.count == 3)
        #expect(play.audioStreams.map(\.index) == [1, 2])
        #expect(play.audioStreams[0].isDefault)
        #expect(play.subtitles[0].webVTTPath == "/api/play/s1/subtitles/3.vtt")
        #expect(play.subtitles[0].timing == SubtitleTiming(offset: 0.5, speed: 1, sync: "synced"))
        #expect(play.subtitles[1].webVTTPath == nil)
        #expect(Format.subtitleLabel(play.subtitles[0], number: 1) == "English (SDH)")
        #expect(Format.subtitleLabel(play.subtitles[1], number: 2) == "Swedish (Forced, PGS)")
        #expect(Format.audioLabel(play.audioStreams[1], number: 2) == "Swedish · AC-3 5.1")
    }

    @Test func home() throws {
        let json = """
        {"continue_watching":[\(episode)],
         "libraries":[{"library":{"id":2,"name":"Shows","kind":"shows","created_at":0,"last_scan_at":null,"paths":["/media/tv"]},
                       "recently_added":[]}]}
        """
        let home = try decode(Home.self, json)
        #expect(home.continueWatching.count == 1)
        #expect(home.libraries.first?.library.kind == .shows)
    }

    @Test func formats() {
        #expect(Format.duration(3723.9) == "1:02:03")
        #expect(Format.duration(65) == "1:05")
        #expect(Format.runtime(minutes: 92) == "1 h 32 min")
        #expect(Format.runtime(minutes: 45) == "45 min")
        #expect(Format.language("eng") == "English")
        #expect(Format.language("und") == nil)
    }
}
