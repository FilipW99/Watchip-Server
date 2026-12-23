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
        return languageNames[code]
            ?? languageAliases[code]
            ?? Locale(identifier: "en").localizedString(forLanguageCode: code)
            ?? code
    }

    /// Languages to search subtitles in, by name: the server's ISO 639-2/B
    /// codes, as in the web client.
    public static let subtitleLanguages: [String] = languageNames.keys.sorted {
        languageNames[$0]! < languageNames[$1]!
    }

    /// ISO 639-2/B codes (the server's) and their English names.
    static let languageNames: [String: String] = [
        "eng": "English", "swe": "Swedish", "nor": "Norwegian", "dan": "Danish", "fin": "Finnish",
        "ice": "Icelandic", "ger": "German", "fre": "French", "spa": "Spanish", "ita": "Italian",
        "por": "Portuguese", "dut": "Dutch", "pol": "Polish", "cze": "Czech", "slo": "Slovak",
        "slv": "Slovenian", "hrv": "Croatian", "srp": "Serbian", "bos": "Bosnian", "hun": "Hungarian",
        "rum": "Romanian", "bul": "Bulgarian", "gre": "Greek", "tur": "Turkish", "rus": "Russian",
        "ukr": "Ukrainian", "est": "Estonian", "lav": "Latvian", "lit": "Lithuanian", "ara": "Arabic",
        "heb": "Hebrew", "per": "Persian", "hin": "Hindi", "tha": "Thai", "vie": "Vietnamese",
        "ind": "Indonesian", "may": "Malay", "chi": "Chinese", "jpn": "Japanese", "kor": "Korean",
        "cat": "Catalan", "baq": "Basque", "glg": "Galician", "gle": "Irish", "wel": "Welsh",
        "alb": "Albanian", "mac": "Macedonian", "tam": "Tamil", "tel": "Telugu", "ben": "Bengali",
        "urd": "Urdu", "tgl": "Tagalog", "lat": "Latin",
    ]

    /// ISO 639-2/T spellings (used by MP4 files) of the codes above.
    static let languageAliases: [String: String] = [
        "deu": "German", "fra": "French", "nld": "Dutch", "zho": "Chinese", "ces": "Czech",
        "slk": "Slovak", "ron": "Romanian", "ell": "Greek", "fas": "Persian", "isl": "Icelandic",
        "msa": "Malay", "eus": "Basque", "cym": "Welsh", "sqi": "Albanian", "mkd": "Macedonian",
        "nob": "Norwegian", "nno": "Norwegian",
    ]

    /// "Shown 1.5 seconds later", "Shown matched to the video's frame rate
    /// and 0.3 seconds earlier", or "As in the subtitle file".
    public static func timing(_ timing: SubtitleTiming?) -> String {
        guard let timing, !timing.isUnchanged else { return "As in the subtitle file" }
        var parts: [String] = []
        if abs(timing.speed - 1) >= 1e-6 { parts.append("matched to the video's frame rate") }
        if abs(timing.offset) >= 0.05 {
            parts.append("\(seconds(timing.offset)) \(timing.offset > 0 ? "later" : "earlier")")
        }
        guard !parts.isEmpty else { return "As in the subtitle file" }
        return "Shown " + parts.joined(separator: " and ")
    }

    /// "0.3 seconds", "1 second".
    /// "1 second", "0.1 seconds", "2.5 seconds".
    public static func seconds(_ value: Double) -> String {
        let rounded = (abs(value) * 10).rounded() / 10
        let text = rounded == rounded.rounded() ? String(Int(rounded)) : String(format: "%.1f", rounded)
        return "\(text) \(rounded == 1 ? "second" : "seconds")"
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
