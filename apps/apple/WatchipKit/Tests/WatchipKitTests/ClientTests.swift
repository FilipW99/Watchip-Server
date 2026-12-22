import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import Testing
@testable import WatchipKit

/// Answers requests from a table, and records them.
final class StubTransport: HTTPTransport, @unchecked Sendable {
    typealias Handler = @Sendable (URLRequest) throws -> (Int, String)
    private let handler: Handler
    private let lock = NSLock()
    private var recorded: [URLRequest] = []

    init(_ handler: @escaping Handler) {
        self.handler = handler
    }

    var requests: [URLRequest] {
        lock.lock()
        defer { lock.unlock() }
        return recorded
    }

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        lock.withLock { recorded.append(request) }
        let (status, body) = try handler(request)
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil)!
        return (Data(body.utf8), response)
    }
}

let infoJSON = """
{"product":"watchip","id":"0f8c2e4a-9b1d-4c3e-8a57-2d6f1e9b3c40","name":"Living room","version":"0.4.0","api_version":1,"setup_required":false}
"""

@Suite struct ClientTests {
    let base = URL(string: "http://192.168.1.20:8460")!

    @Test func buildsURLs() {
        let client = WatchipClient(baseURL: URL(string: "https://example.com/watchip/")!)
        #expect(client.url("/api/home").absoluteString == "https://example.com/watchip/api/home")
        #expect(client.imageURL("/abc.jpg", size: "w342")?.absoluteString == "https://example.com/watchip/api/images/w342/abc.jpg")
        #expect(client.imageURL(nil, size: "w342") == nil)
        #expect(WatchipClient.queryValue("Tom & Jerry+1 #2?") == "Tom%20%26%20Jerry%2B1%20%232%3F")
    }

    @Test func sendsTokenAndSnakeCaseBodies() async throws {
        let stub = StubTransport { request in
            #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer secret")
            return (200, "{}")
        }
        let client = WatchipClient(baseURL: base, token: "secret", transport: stub)
        try await client.reportProgress(7, position: 12.5, duration: nil)
        let request = try #require(stub.requests.first)
        #expect(request.httpMethod == "POST")
        #expect(request.url?.absoluteString == "http://192.168.1.20:8460/api/items/7/progress")
        let body = try #require(request.httpBody)
        let json = try #require(try JSONSerialization.jsonObject(with: body) as? [String: Any])
        #expect(json["position_secs"] as? Double == 12.5)
        #expect(json["duration_secs"] == nil)
    }

    @Test func playRequestEncodesCapabilities() throws {
        let request = PlayRequest(capabilities: DeviceCapabilities.make(hevc: true, av1: false, limitTo1080p: true), audioStream: 2, forceTranscode: true)
        let data = try WatchipClient.encoder.encode(request)
        let json = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["audio_stream"] as? Int == 2)
        #expect(json["force_transcode"] as? Bool == true)
        #expect(json["subtitle"] == nil)
        let caps = try #require(json["capabilities"] as? [String: Any])
        #expect(caps["video_codecs"] as? [String] == ["h264", "hevc"])
        #expect(caps["hls_video_codecs"] as? [String] == ["h264", "hevc"])
        #expect(caps["hls_audio_codecs"] as? [String] == ["aac", "ac3", "eac3"])
        #expect(caps["max_width"] as? Int == 1920)
    }

    @Test func nullSubtitleLanguageIsSent() async throws {
        let stub = StubTransport { _ in (200, #"{"subtitle_language":null,"autoplay_next":true}"#) }
        try await WatchipClient(baseURL: base, token: "t", transport: stub).setSubtitleLanguage(nil)
        let body = try #require(stub.requests.first?.httpBody)
        #expect(String(decoding: body, as: UTF8.self) == #"{"subtitle_language":null}"#)
    }

    @Test func errorsCarryTheServersMessage() async {
        let stub = StubTransport { request in
            request.url!.path.hasSuffix("/login")
                ? (400, #"{"error":"wrong username or password"}"#)
                : (401, #"{"error":"authentication required"}"#)
        }
        let client = WatchipClient(baseURL: base, transport: stub)
        await #expect(throws: WatchipError(.server(status: 400), "Wrong username or password.")) {
            try await client.login(username: "a", password: "b", deviceName: "iPhone")
        }
        await #expect(throws: WatchipError(.unauthorized, "Authentication required.")) {
            try await client.home()
        }
    }

    @Test func unreachableServer() async {
        let stub = StubTransport { _ in throw URLError(.cannotConnectToHost) }
        await #expect(throws: WatchipError(.unreachable, "Couldn't reach 192.168.1.20:8460. Check the address and that Watchip is running.")) {
            try await WatchipClient(baseURL: base, transport: stub).home()
        }
    }

    @Test func subtitleTextReportsPartialAnswers() async throws {
        let stub = StubTransport { request in
            #expect(request.url?.query == "at=61")
            return (202, "WEBVTT\n")
        }
        let client = WatchipClient(baseURL: base, transport: stub)
        let (text, complete) = try await client.subtitleText(path: "/api/play/abc/subtitles/2.vtt", at: 61.9)
        #expect(text == "WEBVTT\n")
        #expect(!complete)
    }

    @Test func codeSignInIsOptional() async throws {
        let missing = StubTransport { _ in (404, #"{"error":"not found"}"#) }
        #expect(try await WatchipClient(baseURL: base, transport: missing).requestSignInCode(deviceName: "Apple TV") == nil)

        let offered = StubTransport { request in
            if request.url!.path.hasSuffix("/poll") {
                return (200, #"{"status":"approved","token":"tok","user":{"id":1,"username":"filip","is_admin":true,"created_at":0}}"#)
            }
            return (200, #"{"code":"K7M4QX","secret":"ab12","expires_in":600,"interval":2}"#)
        }
        let client = WatchipClient(baseURL: base, transport: offered)
        let code = try #require(try await client.requestSignInCode(deviceName: "Apple TV"))
        #expect(code.code == "K7M4QX")
        #expect(code.interval == 2)
        guard case .approved(let token, let user) = try await client.pollSignInCode(secret: code.secret) else {
            Issue.record("not approved")
            return
        }
        #expect(token == "tok")
        #expect(user.username == "filip")
    }
}

@Suite struct ServerCheckTests {
    func check(_ input: String, _ handler: @escaping StubTransport.Handler) async -> (Result<FoundServer, WatchipError>, [String]) {
        let stub = StubTransport(handler)
        let result = await ServerCheck.find(typed: input, transport: stub)
        return (result, stub.requests.map { $0.url!.absoluteString })
    }

    @Test func earlierCandidateWins() async throws {
        let (result, _) = await check("192.168.1.20") { request in
            (200, infoJSON)
        }
        let found = try result.get()
        #expect(found.baseURL.absoluteString == "https://192.168.1.20")
        #expect(found.info.name == "Living room")
        #expect(found.info.id == "0f8c2e4a-9b1d-4c3e-8a57-2d6f1e9b3c40")
    }

    @Test func fallsBackToWatchipPort() async throws {
        let (result, requests) = await check("192.168.1.20") { request in
            if request.url!.port == 8460 { return (200, infoJSON) }
            throw URLError(.cannotConnectToHost)
        }
        #expect(try result.get().baseURL.absoluteString == "http://192.168.1.20:8460")
        #expect(requests.contains("https://192.168.1.20/api/server"))
    }

    @Test func explainsOldServers() async {
        let (result, _) = await check("192.168.1.20") { request in
            if request.url!.port == 8460 { return (200, #"{"name":"Watchip","version":"0.3.0","setup_required":false}"#) }
            if request.url!.scheme == "http" { return (200, "<html>router</html>") }
            throw URLError(.serverCertificateUntrusted)
        }
        #expect(result == .failure(WatchipError(.invalidResponse, "This server runs Watchip 0.3.0. Update it to use the app.")))
    }

    @Test func explainsSomethingElseAnswering() async {
        let (result, _) = await check("nas.local") { request in
            if request.url!.port == nil && request.url!.scheme == "http" { return (404, "nope") }
            throw URLError(.timedOut)
        }
        #expect(result == .failure(WatchipError(
            .invalidResponse,
            "nas.local answered, but it isn't a Watchip server. Watchip uses port 8460 unless it was changed."
        )))
    }

    @Test func explainsUntrustedCertificates() async {
        let (result, _) = await check("https://media.example.com") { _ in throw URLError(.serverCertificateUntrusted) }
        #expect(result == .failure(WatchipError(.untrustedCertificate, "media.example.com has a certificate this device doesn't trust.")))
    }

    @Test func explainsNoAnswer() async {
        let (result, _) = await check("10.0.0.9:9000") { _ in throw URLError(.timedOut) }
        #expect(result == .failure(WatchipError(.unreachable, "Couldn't reach 10.0.0.9:9000. Check the address and that Watchip is running.")))
    }

    @Test func refusesNewerAPIs() async {
        let newer = infoJSON.replacingOccurrences(of: #""api_version":1"#, with: #""api_version":2"#)
            .replacingOccurrences(of: "0.4.0", with: "2.0.0")
        let (result, _) = await check("http://watchip:8460") { _ in (200, newer) }
        #expect(result == .failure(WatchipError(.invalidResponse, "This server runs a newer Watchip (2.0.0). Update the app.")))
    }
}

@Suite struct SavedServerTests {
    @Test func sameServerAtANewAddressStaysOneEntry() throws {
        var list = ServerList()
        let info = try WatchipClient.decoder.decode(ServerInfo.self, from: Data(infoJSON.utf8))
        list.add(FoundServer(baseURL: URL(string: "http://192.168.1.20:8460")!, info: info))
        let moved = list.add(FoundServer(baseURL: URL(string: "https://media.example.com")!, info: info))
        #expect(list.servers.count == 1)
        #expect(moved.addresses.map(\.absoluteString) == ["https://media.example.com", "http://192.168.1.20:8460"])
        list.select(moved.id)
        #expect(list.current?.name == "Living room")
        list.remove(moved.id)
        #expect(list.current == nil)
        #expect(list.servers.isEmpty)
    }

    @Test func storesAndLoads() throws {
        let defaults = try #require(UserDefaults(suiteName: "watchip-tests-\(UUID().uuidString)"))
        var list = ServerList()
        let saved = list.add(FoundServer(baseURL: URL(string: "http://nas:8460")!, info: ServerInfo(id: "abc", name: "NAS", version: "0.4.0")))
        list.select(saved.id)
        list.save(to: defaults)
        let loaded = ServerList.load(from: defaults)
        #expect(loaded.current?.addresses == [URL(string: "http://nas:8460")!])
    }
}
