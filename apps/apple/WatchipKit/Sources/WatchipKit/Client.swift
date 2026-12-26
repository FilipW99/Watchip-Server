// The Watchip JSON API.

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Sends HTTP requests; a stand-in replaces it in tests.
public protocol HTTPTransport: Sendable {
    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse)
}

public struct URLSessionTransport: HTTPTransport {
    public let session: URLSession

    public init(session: URLSession) {
        self.session = session
    }

    /// For API calls: no cookies, and a failed connection fails at once
    /// rather than waiting for the network to come back.
    public static let shared: URLSessionTransport = {
        let configuration = URLSessionConfiguration.default
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.timeoutIntervalForRequest = 30
        return URLSessionTransport(session: URLSession(configuration: configuration))
    }()

    public func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw URLError(.badServerResponse)
        }
        return (data, http)
    }
}

public struct WatchipError: Error, LocalizedError, Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        /// No answer: wrong address, server down, no network.
        case unreachable
        /// The server's https certificate isn't trusted by this device.
        case untrustedCertificate
        /// The token was revoked or has expired: sign in again.
        case unauthorized
        /// The server answered with an error.
        case server(status: Int)
        /// An answer that isn't what the API sends.
        case invalidResponse
    }

    public var kind: Kind
    public var message: String

    public init(_ kind: Kind, _ message: String) {
        self.kind = kind
        self.message = message
    }

    public var errorDescription: String? { message }

    /// Sorts a transport failure into a kind with a message to show.
    public static func from(_ error: Error, host: String) -> WatchipError {
        if let error = error as? WatchipError { return error }
        if let error = error as? URLError {
            switch error.code {
            case .serverCertificateUntrusted, .serverCertificateHasBadDate,
                .serverCertificateHasUnknownRoot, .serverCertificateNotYetValid,
                .clientCertificateRejected:
                return WatchipError(
                    .untrustedCertificate,
                    "\(host) has a certificate this device doesn't trust."
                )
            case .notConnectedToInternet:
                return WatchipError(
                    .unreachable,
                    "This device isn't connected to a network."
                )
            default:
                break
            }
        }
        return WatchipError(
            .unreachable,
            "Couldn't reach \(host). Check the address and that Watchip is running."
        )
    }
}

/// Talks to one Watchip server, as one signed-in user (or none).
public final class WatchipClient: Sendable {
    public let baseURL: URL
    public let token: String?
    let transport: HTTPTransport

    public init(baseURL: URL, token: String? = nil, transport: HTTPTransport = URLSessionTransport.shared) {
        self.baseURL = baseURL
        self.token = token
        self.transport = transport
    }

    /// The same server with another token.
    public func with(token: String?) -> WatchipClient {
        WatchipClient(baseURL: baseURL, token: token, transport: transport)
    }

    /// A server path such as "/api/play/..." as a full URL.
    public func url(_ path: String) -> URL {
        var base = baseURL.absoluteString
        while base.hasSuffix("/") { base.removeLast() }
        let joined = path.hasPrefix("/") ? base + path : base + "/" + path
        return URL(string: joined) ?? baseURL
    }

    /// Artwork from the server's TMDB cache. `size` is a TMDB size such as
    /// "w342", "w780" or "original".
    public func imageURL(_ path: String?, size: String) -> URL? {
        guard let path, !path.isEmpty else { return nil }
        return url("/api/images/\(size)\(path.hasPrefix("/") ? path : "/" + path)")
    }

    var host: String { ServerAddress.displayHost(baseURL) }

    // MARK: Requests

    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    static let encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return encoder
    }()

    func makeRequest(_ method: String, _ path: String, body: Data? = nil, timeout: TimeInterval? = nil) -> URLRequest {
        var request = URLRequest(url: url(path))
        request.httpMethod = method
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        if let timeout {
            request.timeoutInterval = timeout
        }
        return request
    }

    /// Sends a request and returns the body of a successful answer.
    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let data: Data
        let response: HTTPURLResponse
        do {
            (data, response) = try await transport.send(request)
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as URLError where error.code == .cancelled {
            throw CancellationError()
        } catch {
            throw WatchipError.from(error, host: host)
        }
        guard (200..<300).contains(response.statusCode) else {
            let message = Self.errorMessage(data) ?? "The server answered with an error (\(response.statusCode))."
            if response.statusCode == 401 {
                throw WatchipError(.unauthorized, message)
            }
            throw WatchipError(.server(status: response.statusCode), message)
        }
        return (data, response)
    }

    static func errorMessage(_ data: Data) -> String? {
        struct Body: Decodable { var error: String }
        guard let body = try? JSONDecoder().decode(Body.self, from: data) else { return nil }
        // Errors are lower case sentences without a full stop.
        let text = body.error.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = text.first else { return nil }
        let capitalized = first.uppercased() + text.dropFirst()
        return capitalized.hasSuffix(".") || capitalized.hasSuffix("?") ? capitalized : capitalized + "."
    }

    func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        do {
            return try Self.decoder.decode(type, from: data)
        } catch {
            throw WatchipError(.invalidResponse, "The server sent something this app doesn't understand.")
        }
    }

    func call<T: Decodable>(_ method: String, _ path: String, timeout: TimeInterval? = nil) async throws -> T {
        let (data, _) = try await send(makeRequest(method, path, timeout: timeout))
        return try decode(T.self, from: data)
    }

    func call<T: Decodable, B: Encodable>(_ method: String, _ path: String, body: B, timeout: TimeInterval? = nil) async throws -> T {
        let encoded = try Self.encoder.encode(body)
        let (data, _) = try await send(makeRequest(method, path, body: encoded, timeout: timeout))
        return try decode(T.self, from: data)
    }

    func callIgnoringResult<B: Encodable>(_ method: String, _ path: String, body: B) async throws {
        let encoded = try Self.encoder.encode(body)
        _ = try await send(makeRequest(method, path, body: encoded))
    }

    // MARK: Server and accounts

    public func serverInfo(timeout: TimeInterval = 5) async throws -> ServerInfo {
        try await call("GET", "/api/server", timeout: timeout)
    }

    public func login(username: String, password: String, deviceName: String) async throws -> LoginResponse {
        struct Body: Encodable { var username, password, deviceName: String }
        return try await call("POST", "/api/auth/login", body: Body(username: username, password: password, deviceName: deviceName))
    }

    public func logout() async throws {
        struct Empty: Encodable {}
        try await callIgnoringResult("POST", "/api/auth/logout", body: Empty())
    }

    public func me() async throws -> User {
        try await call("GET", "/api/auth/me")
    }

    public func preferences() async throws -> Preferences {
        try await call("GET", "/api/auth/me/preferences")
    }

    /// Sets the subtitle language the server picks by default; nil turns
    /// subtitles off.
    public func setSubtitleLanguage(_ language: String?) async throws {
        struct Body: Encodable {
            var subtitleLanguage: String?
            func encode(to encoder: Encoder) throws {
                // Null means off, so it has to be sent rather than left out.
                var c = encoder.container(keyedBy: CodingKeys.self)
                try c.encode(subtitleLanguage, forKey: .subtitleLanguage)
            }
            enum CodingKeys: String, CodingKey { case subtitleLanguage }
        }
        try await callIgnoringResult("PUT", "/api/auth/me/preferences", body: Body(subtitleLanguage: language))
    }

    /// Asks for a code to sign in with on another device. Nil when the
    /// server doesn't offer it (older than code sign-in).
    public func requestSignInCode(deviceName: String) async throws -> SignInCode? {
        struct Body: Encodable { var deviceName: String }
        do {
            return try await call("POST", "/api/auth/code", body: Body(deviceName: deviceName))
        } catch let error as WatchipError where error.kind == .server(status: 404) || error.kind == .server(status: 405) {
            return nil
        }
    }

    public func pollSignInCode(secret: String) async throws -> SignInCodeStatus {
        struct Body: Encodable { var secret: String }
        struct Answer: Decodable {
            var status: String
            var token: String?
            var user: User?
        }
        let answer: Answer = try await call("POST", "/api/auth/code/poll", body: Body(secret: secret))
        switch answer.status {
        case "approved":
            guard let token = answer.token, let user = answer.user else {
                throw WatchipError(.invalidResponse, "The server sent something this app doesn't understand.")
            }
            return .approved(token: token, user: user)
        case "expired":
            return .expired
        default:
            return .pending
        }
    }

    /// Signs another device (a TV showing a code) in as this user. Returns
    /// that device's name.
    public func approveSignInCode(_ code: String) async throws -> String {
        struct Body: Encodable { var code: String }
        struct Answer: Decodable { var deviceName: String }
        let answer: Answer = try await call("POST", "/api/auth/code/approve", body: Body(code: code))
        return answer.deviceName
    }

    // MARK: Browsing

    public func home() async throws -> Home {
        try await call("GET", "/api/home")
    }

    public func libraries() async throws -> [Library] {
        try await call("GET", "/api/libraries")
    }

    public func libraryItems(_ libraryID: Int64, sort: LibrarySort, offset: Int, limit: Int) async throws -> ItemsPage {
        try await call("GET", "/api/libraries/\(libraryID)/items?sort=\(sort.rawValue)&offset=\(offset)&limit=\(limit)")
    }

    public func item(_ id: Int64) async throws -> ItemDetail {
        try await call("GET", "/api/items/\(id)")
    }

    /// A show's seasons or a season's episodes.
    public func children(_ id: Int64) async throws -> [Item] {
        try await call("GET", "/api/items/\(id)/children")
    }

    public func search(_ query: String) async throws -> [Item] {
        try await call("GET", "/api/search?q=\(Self.queryValue(query))")
    }

    public func setWatched(_ id: Int64, watched: Bool) async throws -> Item {
        struct Body: Encodable { var watched: Bool }
        return try await call("PUT", "/api/items/\(id)/watched", body: Body(watched: watched))
    }

    // MARK: Playback

    public func play(_ itemID: Int64, _ request: PlayRequest) async throws -> PlayResponse {
        try await call("POST", "/api/items/\(itemID)/play", body: request)
    }

    /// Saves where the user is in a movie or episode.
    public func reportProgress(_ itemID: Int64, position: Double, duration: Double?) async throws {
        struct Body: Encodable { var positionSecs: Double; var durationSecs: Double? }
        try await callIgnoringResult(
            "POST", "/api/items/\(itemID)/progress",
            body: Body(positionSecs: max(0, position), durationSecs: duration)
        )
    }

    /// Ends a playback session, so the server stops converting for it.
    public func stopPlayback(_ sessionID: String) async throws {
        _ = try await send(makeRequest("DELETE", "/api/play/\(sessionID)"))
    }

    /// A text subtitle track. `complete` is false while the server is still
    /// reading it out of the video; ask again for the rest.
    public func subtitleText(path: String, at position: Double) async throws -> (text: String, complete: Bool) {
        let separator = path.contains("?") ? "&" : "?"
        let request = makeRequest("GET", "\(path)\(separator)at=\(Int(max(0, position)))")
        let (data, response) = try await send(request)
        return (String(decoding: data, as: UTF8.self), response.statusCode != 202)
    }

    /// Escapes a value for a query string, including & + = and #.
    static func queryValue(_ value: String) -> String {
        var allowed = CharacterSet.urlQueryAllowed
        allowed.remove(charactersIn: "&+=#?/")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
    }
}
