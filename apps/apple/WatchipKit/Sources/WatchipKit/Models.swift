// What the Watchip server sends and accepts, as in its JSON API. Keys are
// snake_case on the wire; `WatchipClient` converts them.

import Foundation

/// `GET /api/server`: what an address is, before signing in.
public struct ServerInfo: Codable, Sendable, Hashable {
    /// Always "watchip" (servers 0.3.0 and older leave it out).
    public var product: String?
    /// Stays the same across restarts, updates and address changes.
    public var id: String?
    public var name: String
    public var version: String
    /// Raised only for changes that break existing apps.
    public var apiVersion: Int?
    /// The server has no accounts yet.
    public var setupRequired: Bool

    public init(
        product: String? = "watchip",
        id: String?,
        name: String,
        version: String,
        apiVersion: Int? = 1,
        setupRequired: Bool = false
    ) {
        self.product = product
        self.id = id
        self.name = name
        self.version = version
        self.apiVersion = apiVersion
        self.setupRequired = setupRequired
    }
}

public struct User: Codable, Sendable, Hashable, Identifiable {
    public var id: Int64
    public var username: String
    public var isAdmin: Bool

    public init(id: Int64, username: String, isAdmin: Bool) {
        self.id = id
        self.username = username
        self.isAdmin = isAdmin
    }
}

public struct LoginResponse: Decodable, Sendable {
    public var token: String
    public var user: User
}

/// Decodes unknown values as `unknown` instead of failing the whole response,
/// so a newer server with a new kind doesn't break older apps.
public protocol LenientEnum: RawRepresentable, Codable, Sendable, Hashable where RawValue == String {
    static var unknown: Self { get }
}

extension LenientEnum {
    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .unknown
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

public enum LibraryKind: String, LenientEnum {
    case movies, shows, unknown
}

public struct Library: Decodable, Sendable, Hashable, Identifiable {
    public var id: Int64
    public var name: String
    public var kind: LibraryKind

    public init(id: Int64, name: String, kind: LibraryKind) {
        self.id = id
        self.name = name
        self.kind = kind
    }
}

public enum ItemKind: String, LenientEnum {
    case movie, show, season, episode, unknown

    /// Movies and episodes can be played; shows and seasons hold them.
    public var isPlayable: Bool { self == .movie || self == .episode }
}

/// The signed-in user's progress in a movie or episode.
public struct WatchState: Decodable, Sendable, Hashable {
    public var itemId: Int64
    public var positionSecs: Double
    public var durationSecs: Double?
    public var watched: Bool
    public var playCount: Int
    public var lastWatchedAt: Int64

    public init(
        itemId: Int64,
        positionSecs: Double,
        durationSecs: Double? = nil,
        watched: Bool = false,
        playCount: Int = 0,
        lastWatchedAt: Int64 = 0
    ) {
        self.itemId = itemId
        self.positionSecs = positionSecs
        self.durationSecs = durationSecs
        self.watched = watched
        self.playCount = playCount
        self.lastWatchedAt = lastWatchedAt
    }
}

public struct EpisodeCounts: Decodable, Sendable, Hashable {
    public var total: Int
    public var watched: Int
}

/// A movie, show, season or episode, with the user's progress and, for
/// seasons and episodes, the show it belongs to.
public struct Item: Decodable, Sendable, Hashable, Identifiable {
    public var id: Int64
    public var libraryId: Int64
    public var kind: ItemKind
    public var parentId: Int64?
    public var title: String
    public var originalTitle: String?
    public var year: Int?
    public var seasonNumber: Int?
    public var episodeNumber: Int?
    public var overview: String?
    public var tagline: String?
    public var genres: [String]?
    public var rating: Double?
    public var runtimeMinutes: Int?
    public var releaseDate: String?
    public var posterPath: String?
    public var backdropPath: String?
    public var stillPath: String?
    public var watch: WatchState?
    public var showId: Int64?
    public var showTitle: String?
    public var episodes: EpisodeCounts?

    public init(id: Int64, libraryId: Int64 = 1, kind: ItemKind, title: String) {
        self.id = id
        self.libraryId = libraryId
        self.kind = kind
        self.title = title
    }
}

/// One stream of a media file, as ffprobe found it.
public struct StreamInfo: Decodable, Sendable, Hashable {
    public var index: Int
    /// "video", "audio", "subtitle", ...
    public var kind: String
    public var codec: String?
    public var profile: String?
    public var language: String?
    public var title: String?
    public var isDefault: Bool
    public var forced: Bool
    public var channels: Int?
    public var width: Int?
    public var height: Int?

    enum CodingKeys: String, CodingKey {
        case index, kind, codec, profile, language, title, forced, channels, width, height
        case isDefault = "default"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        index = try c.decode(Int.self, forKey: .index)
        kind = try c.decode(String.self, forKey: .kind)
        codec = try c.decodeIfPresent(String.self, forKey: .codec)
        profile = try c.decodeIfPresent(String.self, forKey: .profile)
        language = try c.decodeIfPresent(String.self, forKey: .language)
        title = try c.decodeIfPresent(String.self, forKey: .title)
        isDefault = try c.decodeIfPresent(Bool.self, forKey: .isDefault) ?? false
        forced = try c.decodeIfPresent(Bool.self, forKey: .forced) ?? false
        channels = try c.decodeIfPresent(Int.self, forKey: .channels)
        width = try c.decodeIfPresent(Int.self, forKey: .width)
        height = try c.decodeIfPresent(Int.self, forKey: .height)
    }
}

public struct MediaFile: Decodable, Sendable, Hashable, Identifiable {
    public var id: Int64
    public var fileName: String
    public var size: Int64?
    public var container: String?
    public var durationSecs: Double?
    public var videoCodec: String?
    public var width: Int?
    public var height: Int?
    public var audioCodec: String?
    public var audioChannels: Int?
    public var streams: [StreamInfo]?
}

/// An item with its files and children, from `GET /api/items/{id}`.
public struct ItemDetail: Decodable, Sendable {
    public var item: Item
    public var files: [MediaFile]
    /// Seasons of a show, or episodes of a season.
    public var children: [Item]
    /// For shows and seasons: the episode Play should start.
    public var onDeck: Item?
    /// For episodes: the one to play after it.
    public var nextEpisode: Item?

    enum CodingKeys: String, CodingKey {
        case files, children, onDeck, nextEpisode
    }

    public init(from decoder: Decoder) throws {
        item = try Item(from: decoder)
        let c = try decoder.container(keyedBy: CodingKeys.self)
        files = try c.decodeIfPresent([MediaFile].self, forKey: .files) ?? []
        children = try c.decodeIfPresent([Item].self, forKey: .children) ?? []
        onDeck = try c.decodeIfPresent(Item.self, forKey: .onDeck)
        nextEpisode = try c.decodeIfPresent(Item.self, forKey: .nextEpisode)
    }
}

public struct Home: Decodable, Sendable {
    public struct LibraryRow: Decodable, Sendable, Identifiable {
        public var library: Library
        public var recentlyAdded: [Item]
        public var id: Int64 { library.id }
    }

    /// In-progress items and next episodes, most recent first.
    public var continueWatching: [Item]
    public var libraries: [LibraryRow]
}

public struct ItemsPage: Decodable, Sendable {
    public var items: [Item]
    public var total: Int
    public var offset: Int
}

public enum LibrarySort: String, CaseIterable, Sendable, Identifiable {
    case title, added, year, rating

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .title: "Title"
        case .added: "Recently added"
        case .year: "Year"
        case .rating: "Rating"
        }
    }
}

public struct Preferences: Codable, Sendable, Hashable {
    /// A language code, "und" for subtitles without a language, or nil for none.
    public var subtitleLanguage: String?
    /// Start the next episode by itself when one ends.
    public var autoplayNext: Bool
}

// MARK: - Playback

/// What a device plays without the server converting it. Codec and
/// container names are ffprobe's (h264, hevc, aac, eac3, mp4, ...).
public struct Capabilities: Codable, Sendable, Hashable {
    public var containers: [String]
    public var videoCodecs: [String]
    public var audioCodecs: [String]
    public var maxWidth: Int?
    public var maxHeight: Int?
    /// Codecs that may be copied into an HLS stream unchanged.
    public var hlsVideoCodecs: [String]?
    public var hlsAudioCodecs: [String]?

    public init(
        containers: [String],
        videoCodecs: [String],
        audioCodecs: [String],
        maxWidth: Int? = nil,
        maxHeight: Int? = nil,
        hlsVideoCodecs: [String]? = nil,
        hlsAudioCodecs: [String]? = nil
    ) {
        self.containers = containers
        self.videoCodecs = videoCodecs
        self.audioCodecs = audioCodecs
        self.maxWidth = maxWidth
        self.maxHeight = maxHeight
        self.hlsVideoCodecs = hlsVideoCodecs
        self.hlsAudioCodecs = hlsAudioCodecs
    }
}

/// `POST /api/items/{id}/play`.
public struct PlayRequest: Encodable, Sendable, Hashable {
    public var fileId: Int64?
    /// ffprobe index of the audio track; nil lets the server pick.
    public var audioStream: Int?
    /// A subtitle track id, "none", or nil to let the user's language decide.
    public var subtitle: String?
    public var capabilities: Capabilities
    /// Convert everything, e.g. after the original or a copied stream failed.
    public var forceTranscode: Bool

    public init(
        capabilities: Capabilities,
        fileId: Int64? = nil,
        audioStream: Int? = nil,
        subtitle: String? = nil,
        forceTranscode: Bool = false
    ) {
        self.capabilities = capabilities
        self.fileId = fileId
        self.audioStream = audioStream
        self.subtitle = subtitle
        self.forceTranscode = forceTranscode
    }
}

public enum PlayMethod: String, LenientEnum {
    /// The original file, streamed as it is.
    case direct
    /// HLS from the server: converted, or with the video copied.
    case hls
    case unknown
}

/// How a subtitle track's cues are moved to match the video: a cue written
/// for time t is shown at `speed * t + offset` seconds.
public struct SubtitleTiming: Decodable, Sendable, Hashable {
    public var offset: Double
    public var speed: Double
    /// Set in a player rather than found by syncing to the speech.
    public var manual: Bool
    /// What syncing to the speech found, once it has run: "synced",
    /// "in_sync" or "unsure".
    public var sync: String?

    public init(offset: Double, speed: Double, manual: Bool = false, sync: String? = nil) {
        self.offset = offset
        self.speed = speed
        self.manual = manual
        self.sync = sync
    }

    enum CodingKeys: String, CodingKey {
        case offset, speed, manual, sync
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        offset = try c.decodeIfPresent(Double.self, forKey: .offset) ?? 0
        speed = try c.decodeIfPresent(Double.self, forKey: .speed) ?? 1
        manual = try c.decodeIfPresent(Bool.self, forKey: .manual) ?? false
        sync = try c.decodeIfPresent(String.self, forKey: .sync)
    }

    /// The time a cue was written for, given where playback is.
    public func cueTime(at playerTime: Double) -> Double {
        speed > 0 ? (playerTime - offset) / speed : playerTime
    }

    /// Whether the cues are shown where the file says.
    public var isUnchanged: Bool {
        abs(offset) < 0.0005 && abs(speed - 1) < 1e-6
    }
}

public enum SubtitleFormat: String, LenientEnum {
    /// Drawn by the app from WebVTT.
    case text
    /// Burned into the video by the server.
    case image
    case unknown
}

public struct SubtitleTrack: Decodable, Sendable, Hashable, Identifiable {
    public var id: String
    public var codec: String
    public var format: SubtitleFormat
    public var language: String?
    public var title: String?
    public var isDefault: Bool
    public var forced: Bool
    public var hearingImpaired: Bool
    public var external: Bool
    /// Text tracks: where to fetch them (ASS for ASS/SSA, WebVTT otherwise).
    public var url: String?
    public var timing: SubtitleTiming?

    enum CodingKeys: String, CodingKey {
        case id, codec, format, language, title, forced, hearingImpaired, external, url, timing
        case isDefault = "default"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        codec = try c.decodeIfPresent(String.self, forKey: .codec) ?? ""
        format = try c.decodeIfPresent(SubtitleFormat.self, forKey: .format) ?? .unknown
        language = try c.decodeIfPresent(String.self, forKey: .language)
        title = try c.decodeIfPresent(String.self, forKey: .title)
        isDefault = try c.decodeIfPresent(Bool.self, forKey: .isDefault) ?? false
        forced = try c.decodeIfPresent(Bool.self, forKey: .forced) ?? false
        hearingImpaired = try c.decodeIfPresent(Bool.self, forKey: .hearingImpaired) ?? false
        external = try c.decodeIfPresent(Bool.self, forKey: .external) ?? false
        url = try c.decodeIfPresent(String.self, forKey: .url)
        timing = try c.decodeIfPresent(SubtitleTiming.self, forKey: .timing)
    }

    /// The subtitle language to remember when the user picks `track` (nil
    /// for off). Forced subtitles show anyway, so picking one means off.
    public static func preference(for track: SubtitleTrack?) -> String? {
        guard let track, !track.forced else { return nil }
        return track.language ?? "und"
    }

    /// The WebVTT version of a text track. ASS/SSA tracks come as ASS by
    /// default; the app draws plain WebVTT for every text track.
    public var webVTTPath: String? {
        guard format == .text, let url else { return nil }
        guard let dot = url.lastIndex(of: "."), !url[dot...].contains("/") else { return url }
        return url[..<dot] + ".vtt"
    }
}

/// The answer to `POST /api/items/{id}/play`.
public struct PlayResponse: Decodable, Sendable {
    public var sessionId: String
    public var method: PlayMethod
    /// Server path of the file or HLS playlist.
    public var url: String
    public var durationSecs: Double?
    /// Where the user left off, if anywhere.
    public var resumeSecs: Double?
    /// Why the original file couldn't be played as it is.
    public var reasons: [String]
    /// HLS with the video copied unchanged.
    public var copyVideo: Bool
    public var copyAudio: Bool
    public var file: MediaFile
    public var audioStreams: [StreamInfo]
    public var selectedAudio: Int?
    public var subtitles: [SubtitleTrack]
    /// Id of the subtitle track to show, if any.
    public var subtitle: String?
    /// The intro and end credits, where the server found them.
    public var markers: [Marker]

    enum CodingKeys: String, CodingKey {
        case sessionId, method, url, durationSecs, resumeSecs, reasons, copyVideo, copyAudio
        case file, audioStreams, selectedAudio, subtitles, subtitle, markers
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try c.decode(String.self, forKey: .sessionId)
        method = try c.decode(PlayMethod.self, forKey: .method)
        url = try c.decode(String.self, forKey: .url)
        durationSecs = try c.decodeIfPresent(Double.self, forKey: .durationSecs)
        resumeSecs = try c.decodeIfPresent(Double.self, forKey: .resumeSecs)
        reasons = try c.decodeIfPresent([String].self, forKey: .reasons) ?? []
        copyVideo = try c.decodeIfPresent(Bool.self, forKey: .copyVideo) ?? false
        copyAudio = try c.decodeIfPresent(Bool.self, forKey: .copyAudio) ?? false
        file = try c.decode(MediaFile.self, forKey: .file)
        audioStreams = try c.decodeIfPresent([StreamInfo].self, forKey: .audioStreams) ?? []
        selectedAudio = try c.decodeIfPresent(Int.self, forKey: .selectedAudio)
        subtitles = try c.decodeIfPresent([SubtitleTrack].self, forKey: .subtitles) ?? []
        subtitle = try c.decodeIfPresent(String.self, forKey: .subtitle)
        markers = try c.decodeIfPresent([Marker].self, forKey: .markers) ?? []
    }

    /// Whether the server converts the video, so a retry can't do better.
    public var isFullTranscode: Bool { method == .hls && !copyVideo && !copyAudio }
}

// MARK: - Signing in with a code

/// `POST /api/auth/code`: a code to show on a TV.
public struct SignInCode: Decodable, Sendable, Hashable {
    public var code: String
    public var secret: String
    public var expiresIn: Int
    public var interval: Int
}

/// `POST /api/auth/code/poll`.
public enum SignInCodeStatus: Sendable {
    case pending
    case approved(token: String, user: User)
    case expired
}
