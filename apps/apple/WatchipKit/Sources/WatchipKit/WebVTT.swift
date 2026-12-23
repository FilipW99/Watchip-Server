// WebVTT subtitles, drawn by the app over the video (like the web client
// does) so they work the same for streamed files and HLS.

import Foundation

public struct SubtitleRun: Sendable, Hashable {
    public var text: String
    public var italic: Bool
    public var bold: Bool
    public var underline: Bool

    public init(text: String, italic: Bool = false, bold: Bool = false, underline: Bool = false) {
        self.text = text
        self.italic = italic
        self.bold = bold
        self.underline = underline
    }
}

public struct SubtitleCue: Sendable, Hashable {
    public var start: Double
    public var end: Double
    /// Lines of styled text.
    public var lines: [[SubtitleRun]]

    public init(start: Double, end: Double, lines: [[SubtitleRun]]) {
        self.start = start
        self.end = end
        self.lines = lines
    }
}

public enum WebVTT {
    /// Parses a WebVTT file. Cue settings, styles and regions are ignored.
    public static func parse(_ source: String) -> [SubtitleCue] {
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        var cues: [SubtitleCue] = []
        for block in blocks(normalized) {
            let lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
            guard let timingIndex = lines.firstIndex(where: { $0.contains("-->") }) else { continue }
            let parts = lines[timingIndex].components(separatedBy: "-->")
            guard parts.count == 2,
                  let start = parseTime(parts[0]),
                  let endText = parts[1].split(whereSeparator: { $0 == " " || $0 == "\t" }).first,
                  let end = parseTime(String(endText)),
                  end > start
            else { continue }
            let text = parseCueText(lines[(timingIndex + 1)...].joined(separator: "\n"))
            if !text.isEmpty {
                cues.append(SubtitleCue(start: start, end: end, lines: text))
            }
        }
        return cues
    }

    /// Splits on blank lines (which may hold spaces or tabs).
    static func blocks(_ text: String) -> [String] {
        var blocks: [String] = []
        var current: [Substring] = []
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            if line.allSatisfy({ $0 == " " || $0 == "\t" }) {
                if !current.isEmpty { blocks.append(current.joined(separator: "\n")) }
                current = []
            } else {
                current.append(line)
            }
        }
        if !current.isEmpty { blocks.append(current.joined(separator: "\n")) }
        return blocks
    }

    /// "01:02:03.456", "02:03.456" or with a comma, in seconds.
    static func parseTime(_ text: String) -> Double? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        let fraction = trimmed.split(whereSeparator: { $0 == "." || $0 == "," })
        guard fraction.count == 2, let ms = Int(fraction[1]), (1...3).contains(fraction[1].count) else { return nil }
        let fields = fraction[0].split(separator: ":", omittingEmptySubsequences: false)
        guard (2...3).contains(fields.count), fields.allSatisfy({ !$0.isEmpty && $0.allSatisfy(\.isASCII) }) else {
            return nil
        }
        let numbers = fields.compactMap { Int($0) }
        guard numbers.count == fields.count else { return nil }
        let (h, m, s) = numbers.count == 3 ? (numbers[0], numbers[1], numbers[2]) : (0, numbers[0], numbers[1])
        guard m < 60, s < 60 else { return nil }
        let millis = Double(ms) / pow(10, Double(fraction[1].count))
        return Double(h * 3600 + m * 60 + s) + millis
    }

    /// Splits cue text into lines of runs, keeping <i>, <b> and <u> and
    /// dropping other tags.
    public static func parseCueText(_ text: String) -> [[SubtitleRun]] {
        var lines: [[SubtitleRun]] = [[]]
        var italic = 0, bold = 0, underline = 0
        var index = text.startIndex
        while index < text.endIndex {
            if text[index] == "<", let close = text[index...].firstIndex(of: ">") {
                let tag = text[text.index(after: index)..<close]
                let closing = tag.hasPrefix("/")
                let name = tag.drop(while: { $0 == "/" }).prefix(while: { $0.isLetter }).lowercased()
                let step = closing ? -1 : 1
                switch name {
                case "i": italic = max(0, italic + step)
                case "b": bold = max(0, bold + step)
                case "u": underline = max(0, underline + step)
                default: break
                }
                index = text.index(after: close)
                continue
            }
            let next = text[index...].firstIndex(of: "<") ?? text.endIndex
            let chunk = decodeEntities(String(text[index..<next]))
            for (number, part) in chunk.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                if number > 0 { lines.append([]) }
                if !part.isEmpty {
                    lines[lines.count - 1].append(SubtitleRun(
                        text: String(part), italic: italic > 0, bold: bold > 0, underline: underline > 0
                    ))
                }
            }
            index = next
        }
        return lines.filter { line in
            line.contains { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty }
        }
    }

    static let entities: [String: String] = [
        "amp": "&", "lt": "<", "gt": ">", "quot": "\"", "apos": "'",
        "nbsp": "\u{00a0}", "lrm": "\u{200e}", "rlm": "\u{200f}",
    ]

    static func decodeEntities(_ text: String) -> String {
        guard text.contains("&") else { return text }
        var result = ""
        var index = text.startIndex
        while index < text.endIndex {
            if text[index] == "&", let semicolon = text[index...].prefix(12).firstIndex(of: ";") {
                let name = text[text.index(after: index)..<semicolon]
                var replacement: String?
                if name.hasPrefix("#x") || name.hasPrefix("#X") {
                    replacement = UInt32(name.dropFirst(2), radix: 16).flatMap(Unicode.Scalar.init).map { String(Character($0)) }
                } else if name.hasPrefix("#") {
                    replacement = UInt32(name.dropFirst()).flatMap(Unicode.Scalar.init).map { String(Character($0)) }
                } else {
                    replacement = entities[name.lowercased()]
                }
                if let replacement {
                    result += replacement
                    index = text.index(after: semicolon)
                    continue
                }
            }
            result.append(text[index])
            index = text.index(after: index)
        }
        return result
    }
}

/// Finds the cues showing at a given time.
public struct CueIndex: Sendable {
    public let cues: [SubtitleCue]
    /// Latest end time among cues[0...i], to stop looking back early.
    private let maxEnd: [Double]

    public init(_ cues: [SubtitleCue]) {
        self.cues = cues.sorted { $0.start < $1.start }
        var max = -Double.infinity
        maxEnd = self.cues.map { cue in
            max = Swift.max(max, cue.end)
            return max
        }
    }

    public var isEmpty: Bool { cues.isEmpty }

    public func at(_ time: Double) -> [SubtitleCue] {
        var lo = 0
        var hi = cues.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if cues[mid].start <= time { lo = mid + 1 } else { hi = mid }
        }
        var active: [SubtitleCue] = []
        var i = lo - 1
        while i >= 0, maxEnd[i] > time {
            if cues[i].end > time { active.append(cues[i]) }
            i -= 1
        }
        return active.reversed()
    }
}
