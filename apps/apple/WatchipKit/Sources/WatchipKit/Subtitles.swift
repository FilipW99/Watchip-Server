// Finding subtitles online, and moving a track's timing to match the video.

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// A subtitle found online. Sent back as it is to download it.
public struct SubtitleCandidate: Codable, Sendable, Hashable, Identifiable {
    /// "opensubtitles" or "subdl".
    public var provider: String
    /// What the provider needs to download it.
    public var id: String
    public var language: String
    public var release: String?
    public var hearingImpaired: Bool
    /// Only translates foreign-language parts.
    public var forced: Bool
    /// Made for this exact file, so it should be in sync.
    public var hashMatch: Bool
    public var machineTranslated: Bool
    public var downloads: Int64?
    public var score: Int64

    enum CodingKeys: String, CodingKey {
        case provider, id, language, release, hearingImpaired, forced, hashMatch, machineTranslated, downloads, score
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        provider = try c.decode(String.self, forKey: .provider)
        id = try c.decode(String.self, forKey: .id)
        language = try c.decode(String.self, forKey: .language)
        release = try c.decodeIfPresent(String.self, forKey: .release)
        hearingImpaired = try c.decodeIfPresent(Bool.self, forKey: .hearingImpaired) ?? false
        forced = try c.decodeIfPresent(Bool.self, forKey: .forced) ?? false
        hashMatch = try c.decodeIfPresent(Bool.self, forKey: .hashMatch) ?? false
        machineTranslated = try c.decodeIfPresent(Bool.self, forKey: .machineTranslated) ?? false
        downloads = try c.decodeIfPresent(Int64.self, forKey: .downloads)
        score = try c.decodeIfPresent(Int64.self, forKey: .score) ?? 0
    }

    /// "Made for this file · SDH · 1,234 downloads · OpenSubtitles".
    public var details: String {
        var parts: [String] = []
        if hashMatch { parts.append("Made for this file") }
        if hearingImpaired { parts.append("SDH") }
        if forced { parts.append("Foreign parts only") }
        if machineTranslated { parts.append("Machine translated") }
        if let downloads, downloads > 0 {
            parts.append("\(downloads.formatted()) downloads")
        }
        parts.append(Self.providerName(provider))
        return parts.joined(separator: " · ")
    }

    public static func providerName(_ key: String) -> String {
        switch key {
        case "opensubtitles": "OpenSubtitles"
        case "subdl": "SubDL"
        default: key
        }
    }
}

/// `GET /api/items/{id}/subtitles/online`.
public struct SubtitleSearch: Decodable, Sendable {
    public struct Provider: Decodable, Sendable, Hashable {
        public var key: String
        public var name: String
    }

    /// The language searched.
    public var language: String
    /// Languages to offer first.
    public var languages: [String]
    public var providers: [Provider]
    /// Best first.
    public var results: [SubtitleCandidate]
    /// Sites that failed, with why.
    public var errors: [String]
}

/// `POST /api/items/{id}/subtitles/online`.
public struct SubtitleDownload: Decodable, Sendable {
    /// The new track in the session's list.
    public var trackId: String?
    /// The session's tracks, including the new one.
    public var subtitles: [SubtitleTrack]?
}

/// `POST /api/items/{id}/subtitles/sync`.
public struct SubtitleSyncResult: Decodable, Sendable {
    public enum Outcome: String, LenientEnum {
        /// Moved to match the speech.
        case synced
        /// Already matched.
        case inSync = "in_sync"
        /// Doesn't clearly match: often subtitles for another episode or cut.
        case unsure
        /// Automatic syncing didn't run (done before, or turned off).
        case skipped
        case unknown
    }

    /// The track's timing now; nil when it's as in the file.
    public var timing: SubtitleTiming?
    public var result: Outcome
}

extension WatchipClient {
    public func searchSubtitles(itemID: Int64, language: String?, fileID: Int64?) async throws -> SubtitleSearch {
        var query: [String] = []
        if let language { query.append("language=\(Self.queryValue(language))") }
        if let fileID { query.append("file_id=\(fileID)") }
        let suffix = query.isEmpty ? "" : "?" + query.joined(separator: "&")
        // Searching asks the subtitle sites, which can be slow.
        return try await call("GET", "/api/items/\(itemID)/subtitles/online\(suffix)", timeout: 60)
    }

    /// Downloads a subtitle next to the video. With a session, the answer
    /// has the session's tracks including the new one.
    public func downloadSubtitle(
        itemID: Int64,
        candidate: SubtitleCandidate,
        fileID: Int64?,
        sessionID: String?
    ) async throws -> SubtitleDownload {
        struct Body: Encodable {
            var candidate: SubtitleCandidate
            var fileId: Int64?
            var sessionId: String?
        }
        return try await call(
            "POST", "/api/items/\(itemID)/subtitles/online",
            body: Body(candidate: candidate, fileId: fileID, sessionId: sessionID)
        )
    }

    /// Syncs a text track to the speech. `automatic` only syncs a subtitle
    /// file that hasn't been synced or set by hand before. Listening can
    /// take a minute.
    public func syncSubtitles(
        itemID: Int64,
        sessionID: String,
        track: String,
        automatic: Bool,
        audioStream: Int?
    ) async throws -> SubtitleSyncResult {
        struct Body: Encodable {
            var sessionId: String
            var track: String
            var automatic: Bool
            var audioStream: Int?
        }
        return try await call(
            "POST", "/api/items/\(itemID)/subtitles/sync",
            body: Body(sessionId: sessionID, track: track, automatic: automatic, audioStream: audioStream),
            timeout: 300
        )
    }

    /// Moves a track by hand and saves it for everyone watching this file.
    public func setSubtitleTiming(
        itemID: Int64,
        sessionID: String,
        track: String,
        offset: Double,
        speed: Double?
    ) async throws -> SubtitleTiming {
        struct Body: Encodable {
            var sessionId: String
            var track: String
            var offset: Double
            var speed: Double?
        }
        return try await call(
            "PUT", "/api/items/\(itemID)/subtitles/timing",
            body: Body(sessionId: sessionID, track: track, offset: offset, speed: speed)
        )
    }
}
