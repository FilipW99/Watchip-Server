// Text shown for items, tracks and times.

import Foundation

public enum Format {
    /// "1:02:03" or "2:03".
    public static func duration(_ seconds: Double) -> String {
        let total = max(0, Int(seconds.isFinite ? seconds : 0))
        let h = total / 3600, m = (total % 3600) / 60, s = total % 60
        return h > 0
            ? String(format: "%d:%02d:%02d", h, m, s)
            : String(format: "%d:%02d", m, s)
    }

    /// "1 h 32 min" or "45 min".
    public static func runtime(minutes: Int?) -> String? {
        guard let minutes, minutes > 0 else { return nil }
        let h = minutes / 60, m = minutes % 60
        return h > 0 ? "\(h) h \(m) min" : "\(m) min"
    }

    /// "S1 · E3".
    public static func episodeCode(_ item: Item) -> String? {
        guard let season = item.seasonNumber, let episode = item.episodeNumber else { return nil }
        return "S\(season) · E\(episode)"
    }

    /// The line under an item's title in rows and grids.
    public static func subtitle(for item: Item) -> String? {
        switch item.kind {
        case .episode:
            let parts = [item.showTitle, episodeCode(item)].compactMap { $0 }
            return parts.isEmpty ? nil : parts.joined(separator: " · ")
        case .season:
            return item.showTitle
        default:
            return item.year.map(String.init)
        }
    }

    /// How far into an item the user is, 0...1, or nil when not started or watched.
    public static func progress(of item: Item) -> Double? {
        guard let watch = item.watch, !watch.watched, watch.positionSecs > 0 else { return nil }
        let duration = watch.durationSecs ?? item.runtimeMinutes.map { Double($0) * 60 } ?? 0
        guard duration > 0 else { return nil }
        return min(1, watch.positionSecs / duration)
    }

    /// Where to resume an item, if anywhere.
    public static func resumePosition(of item: Item) -> Double? {
        guard let watch = item.watch, !watch.watched, watch.positionSecs > 0 else { return nil }
        return watch.positionSecs
    }

    /// "English", "Swedish", or the code when the system doesn't know it.
    public static func language(_ code: String?) -> String? {
        guard let code, !code.isEmpty, code != "und" else { return nil }
        return Locale(identifier: "en").localizedString(forLanguageCode: code)
            ?? Locale.current.localizedString(forLanguageCode: code)
            ?? code
    }

    /// "English (SDH)", "Swedish · Forced", "Track 3".
    public static func subtitleLabel(_ track: SubtitleTrack, number: Int) -> String {
        var label = track.title.flatMap { $0.isEmpty ? nil : $0 }
            ?? language(track.language)
            ?? "Track \(number)"
        if let title = track.title, !title.isEmpty, let language = language(track.language), !title.localizedCaseInsensitiveContains(language) {
            label = "\(language) · \(title)"
        }
        var notes: [String] = []
        if track.forced { notes.append("Forced") }
        if track.hearingImpaired { notes.append("SDH") }
        if track.format == .image { notes.append(codecLabel(track.codec)) }
        return notes.isEmpty ? label : "\(label) (\(notes.joined(separator: ", ")))"
    }

    /// "English · AC-3 5.1".
    public static func audioLabel(_ stream: StreamInfo, number: Int) -> String {
        let name = language(stream.language) ?? "Track \(number)"
        var details: [String] = []
        if let codec = stream.codec { details.append(codecLabel(codec)) }
        if let channels = stream.channels { details.append(channelLabel(channels)) }
        var label = details.isEmpty ? name : "\(name) · \(details.joined(separator: " "))"
        if let title = stream.title, !title.isEmpty { label += " · \(title)" }
        return label
    }

    public static func codecLabel(_ codec: String) -> String {
        switch codec {
        case "aac": "AAC"
        case "ac3": "AC-3"
        case "eac3": "E-AC-3"
        case "truehd": "TrueHD"
        case "dts": "DTS"
        case "flac": "FLAC"
        case "opus": "Opus"
        case "mp3": "MP3"
        case "hdmv_pgs_subtitle": "PGS"
        case "dvd_subtitle": "VobSub"
        case "dvb_subtitle": "DVB"
        default: codec.uppercased()
        }
    }

    public static func channelLabel(_ channels: Int) -> String {
        switch channels {
        case 1: "mono"
        case 2: "stereo"
        case 6: "5.1"
        case 8: "7.1"
        default: "\(channels) ch"
        }
    }
}
