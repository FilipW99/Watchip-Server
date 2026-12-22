// Turning what the user typed into server addresses to try, as described
// in docs/connecting.md (section 2), and telling local addresses apart.

import Foundation

public enum ServerAddress {
    /// The port Watchip listens on unless it was changed.
    public static let defaultPort = 8460

    /// What was typed, taken apart.
    struct Parsed: Equatable {
        var scheme: String?
        /// Without brackets for IPv6.
        var host: String
        var port: Int?
        /// "" or a path starting with "/", without a trailing slash.
        var path: String
    }

    /// Addresses to try for what the user typed, in order; an earlier one
    /// that turns out to be Watchip wins over a later one. Empty when it
    /// can't be an address.
    public static func candidates(for input: String) -> [URL] {
        guard let parsed = parse(input) else { return [] }
        let urls: [URL?]
        if let scheme = parsed.scheme {
            urls = [make(scheme, parsed.host, parsed.port, parsed.path)]
        } else if let port = parsed.port {
            urls = [
                make("https", parsed.host, port, parsed.path),
                make("http", parsed.host, port, parsed.path),
            ]
        } else {
            urls = [
                make("https", parsed.host, nil, parsed.path),
                make("http", parsed.host, defaultPort, parsed.path),
                make("http", parsed.host, nil, parsed.path),
            ]
        }
        return urls.compactMap { $0 }
    }

    static func parse(_ input: String) -> Parsed? {
        var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        // A pasted web client address may carry a page (#/item/3) or query.
        if let hash = text.firstIndex(of: "#") { text = String(text[..<hash]) }
        if let query = text.firstIndex(of: "?") { text = String(text[..<query]) }
        guard !text.isEmpty else { return nil }

        var scheme: String?
        if let range = text.range(of: "://") {
            let given = text[..<range.lowerBound].lowercased()
            guard given == "http" || given == "https" else { return nil }
            scheme = given
            text = String(text[range.upperBound...])
        }

        // Host and port, then the path.
        let authorityEnd = text.firstIndex(of: "/") ?? text.endIndex
        let authority = String(text[..<authorityEnd])
        var path = String(text[authorityEnd...])
        while path.hasSuffix("/") { path.removeLast() }
        guard !path.contains(" ") else { return nil }

        var host: String
        var port: Int?
        if authority.hasPrefix("[") {
            // [fd00::12] or [fd00::12]:8460
            guard let close = authority.firstIndex(of: "]") else { return nil }
            host = String(authority[authority.index(after: authority.startIndex)..<close])
            let rest = authority[authority.index(after: close)...]
            if !rest.isEmpty {
                guard rest.hasPrefix(":"), let number = Int(rest.dropFirst()) else { return nil }
                port = number
            }
            guard isIPv6(host) else { return nil }
        } else if authority.filter({ $0 == ":" }).count > 1 {
            // An IPv6 address typed without brackets can't have a port.
            host = authority
            guard isIPv6(host) else { return nil }
        } else if let colon = authority.firstIndex(of: ":") {
            host = String(authority[..<colon])
            guard let number = Int(authority[authority.index(after: colon)...]) else { return nil }
            port = number
        } else {
            host = authority
        }
        if let port, !(1...65535).contains(port) { return nil }
        host = host.lowercased()
        guard !host.isEmpty, isIPv6(host) || isHostName(host) else { return nil }
        return Parsed(scheme: scheme, host: host, port: port, path: path)
    }

    static func make(_ scheme: String, _ host: String, _ port: Int?, _ path: String) -> URL? {
        var hostPart = host
        if isIPv6(host) {
            // A zone (fe80::1%en0) is written %25en0 in a URL.
            hostPart = "[" + host.replacingOccurrences(of: "%", with: "%25") + "]"
        }
        let portPart = port.map { ":\($0)" } ?? ""
        return URL(string: "\(scheme)://\(hostPart)\(portPart)\(path)")
    }

    static func isHostName(_ host: String) -> Bool {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyz0123456789-._")
        return host.unicodeScalars.allSatisfy { allowed.contains($0) || $0.value > 127 }
            && !host.hasPrefix(".") && !host.hasPrefix("-")
    }

    static func isIPv6(_ host: String) -> Bool {
        let address = host.split(separator: "%", maxSplits: 1).first.map(String.init) ?? host
        guard address.contains(":") else { return false }
        let allowed = CharacterSet(charactersIn: "0123456789abcdefABCDEF:.")
        return address.unicodeScalars.allSatisfy { allowed.contains($0) }
            && address.components(separatedBy: "::").count <= 2
    }

    /// The base URL of the server when `final` is where `GET <base>/api/server`
    /// ended up after redirects.
    public static func base(fromInfoURL final: URL) -> URL? {
        var text = final.absoluteString
        if let query = text.firstIndex(of: "?") { text = String(text[..<query]) }
        guard text.hasSuffix("/api/server") else { return nil }
        text.removeLast("/api/server".count)
        while text.hasSuffix("/") { text.removeLast() }
        return URL(string: text)
    }

    /// "192.168.1.20:8460" or "watchip.example.com" for messages.
    public static func displayHost(_ url: URL) -> String {
        guard let host = url.host else { return url.absoluteString }
        let shown = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
        return url.port.map { "\(shown):\($0)" } ?? shown
    }

    /// What to show for a saved address: no scheme for http, the path kept.
    public static func display(_ url: URL) -> String {
        var text = url.absoluteString
        if text.hasPrefix("http://") { text.removeFirst("http://".count) }
        return text
    }

    // MARK: Local addresses

    /// Whether a plain http connection to this address stays on a home or
    /// private network (docs/connecting.md section 3), so the app needn't
    /// warn that passwords and video travel unencrypted.
    public static func isLocal(_ url: URL) -> Bool {
        guard let rawHost = url.host?.lowercased() else { return false }
        var host = rawHost
        if host.hasPrefix("[") && host.hasSuffix("]") {
            host = String(host.dropFirst().dropLast())
        }
        if let octets = ipv4Octets(host) {
            let (a, b) = (octets[0], octets[1])
            return a == 10
                || a == 127
                || (a == 172 && (16...31).contains(b))
                || (a == 192 && b == 168)
                || (a == 100 && (64...127).contains(b))
                || (a == 169 && b == 254)
        }
        if isIPv6(host) {
            let address = host.split(separator: "%", maxSplits: 1).first.map(String.init) ?? host
            if address == "::1" { return true }
            let first = address.hasPrefix("::") ? 0 : UInt16(address.split(separator: ":").first ?? "", radix: 16) ?? 0
            return first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
        let name = host.hasSuffix(".") ? String(host.dropLast()) : host
        return name.hasSuffix(".local") || !name.contains(".")
    }

    /// The four numbers of a dotted IPv4 address.
    public static func ipv4Octets(_ host: String) -> [Int]? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        for part in parts {
            guard !part.isEmpty, part.count <= 3, part.allSatisfy(\.isASCII), let value = Int(part), (0...255).contains(value) else {
                return nil
            }
            octets.append(value)
        }
        return octets
    }
}
