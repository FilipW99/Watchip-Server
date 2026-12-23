import Foundation

/// The opening titles or the end credits of an episode, as the server found
/// them (from chapters, music shared with other episodes, or the picture).
public struct Marker: Decodable, Sendable, Hashable {
    public var kind: MarkerKind
    public var startSecs: Double
    public var endSecs: Double
    /// Credits that run to the end of the video: *Up next* appears when
    /// they start. Credits with more of the episode after them get a
    /// "Skip credits" button instead.
    public var atEnd: Bool

    enum CodingKeys: String, CodingKey {
        case kind, startSecs, endSecs, atEnd
    }

    public init(kind: MarkerKind, startSecs: Double, endSecs: Double, atEnd: Bool = false) {
        self.kind = kind
        self.startSecs = startSecs
        self.endSecs = endSecs
        self.atEnd = atEnd
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decodeIfPresent(MarkerKind.self, forKey: .kind) ?? .unknown
        startSecs = try c.decode(Double.self, forKey: .startSecs)
        endSecs = try c.decode(Double.self, forKey: .endSecs)
        atEnd = try c.decodeIfPresent(Bool.self, forKey: .atEnd) ?? false
    }

    /// The Skip button goes once this little of the intro is left.
    public static let skipHideBeforeEnd: Double = 1

    /// The intro (or credits with more after them) that `time` is in, for
    /// a Skip button that jumps to its end.
    public static func skippable(in markers: [Marker], at time: Double) -> Marker? {
        markers.first { marker in
            switch marker.kind {
            case .intro: break
            case .credits where !marker.atEnd: break
            default: return false
            }
            return time >= marker.startSecs && time < marker.endSecs - skipHideBeforeEnd
        }
    }

    /// "Skip intro" or "Skip credits".
    public var skipTitle: String {
        kind == .intro ? "Skip intro" : "Skip credits"
    }
}

public enum MarkerKind: String, LenientEnum {
    case intro, credits, unknown
}

/// When the *Up next* card shows and when autoplay starts the next
/// episode. With the end credits found, the card appears when they start
/// and the next episode follows a few seconds later; otherwise the card
/// shows in the last half minute and the next episode starts at the end.
/// Like the web client.
public struct UpNextSchedule: Sendable, Equatable {
    /// Without credits the card appears this many seconds before the end...
    public static let lead: Double = 30
    /// ...or in the last 5% of short videos, so it never covers much of them.
    public static let share: Double = 0.05
    /// With the credits found, the next episode starts this long after
    /// the card appears.
    public static let creditsCountdown: Double = 10

    /// The end credits, when the server found where they start.
    public var credits: Marker?
    /// The card shows from here on.
    public var showAt: Double
    public var duration: Double

    public init(duration: Double, markers: [Marker]) {
        self.duration = duration
        credits = duration > 0
            ? markers.first { $0.kind == .credits && $0.atEnd && $0.startSecs < duration - 1 }
            : nil
        if let credits {
            showAt = credits.startSecs
        } else if duration > 0 {
            showAt = duration - min(Self.lead, duration * Self.share)
        } else {
            showAt = .infinity
        }
    }

    public func nearEnd(at time: Double) -> Bool {
        time >= showAt
    }

    /// When autoplay starts the next episode, given where the countdown
    /// started (the card appearing: the start of the credits, or later
    /// when the player jumped into them).
    public func playAt(countdownFrom start: Double?) -> Double {
        guard credits != nil, let start else { return duration }
        return min(duration, max(start, showAt) + Self.creditsCountdown)
    }
}
