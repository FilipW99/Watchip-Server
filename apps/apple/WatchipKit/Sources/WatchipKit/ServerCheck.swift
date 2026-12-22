// Checking typed or saved addresses with `GET /api/server`
// (docs/connecting.md sections 1 and 2).

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// A Watchip server that answered, and the address it answered at.
public struct FoundServer: Sendable, Hashable {
    public var baseURL: URL
    public var info: ServerInfo

    public init(baseURL: URL, info: ServerInfo) {
        self.baseURL = baseURL
        self.info = info
    }
}

public enum ServerCheck {
    /// The newest `api_version` this app understands.
    public static let supportedAPIVersion = 1

    /// What one address turned out to be.
    enum Outcome: Sendable {
        case watchip(FoundServer)
        /// Watchip 0.3.0 or older, which apps can't use.
        case oldWatchip(version: String)
        /// Something answered, but not Watchip.
        case notWatchip
        case untrustedCertificate
        case unreachable
        /// No network at all on this device.
        case offline
    }

    /// Checks one address. `timeout` is per request.
    static func probe(_ base: URL, transport: HTTPTransport, timeout: TimeInterval) async -> Outcome {
        let client = WatchipClient(baseURL: base, transport: transport)
        var request = client.makeRequest("GET", "/api/server", timeout: timeout)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let data: Data
        let response: HTTPURLResponse
        do {
            (data, response) = try await transport.send(request)
        } catch {
            switch WatchipError.from(error, host: "").kind {
            case .untrustedCertificate: return .untrustedCertificate
            default:
                if let error = error as? URLError, error.code == .notConnectedToInternet {
                    return .offline
                }
                return .unreachable
            }
        }
        guard response.statusCode == 200,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return .notWatchip
        }
        guard object["product"] as? String == "watchip" else {
            if let version = object["version"] as? String, object["setup_required"] != nil {
                return .oldWatchip(version: version)
            }
            return .notWatchip
        }
        guard let info = try? WatchipClient.decoder.decode(ServerInfo.self, from: data) else {
            return .notWatchip
        }
        // After a redirect, the server lives where it was redirected to.
        let finalBase = response.url.flatMap(ServerAddress.base(fromInfoURL:)) ?? base
        return .watchip(FoundServer(baseURL: finalBase, info: info))
    }

    /// Tries addresses at once and returns the first in `candidates` order
    /// that is Watchip, or the error to show. `shownHost` names the server
    /// in messages.
    public static func find(
        candidates: [URL],
        shownHost: String,
        transport: HTTPTransport = URLSessionTransport.shared,
        timeout: TimeInterval = 5
    ) async -> Result<FoundServer, WatchipError> {
        guard !candidates.isEmpty else {
            return .failure(WatchipError(.invalidResponse, "That isn't a server address."))
        }
        var outcomes = [Outcome?](repeating: nil, count: candidates.count)
        let winner: FoundServer? = await withTaskGroup(of: (Int, Outcome).self) { group in
            for (index, url) in candidates.enumerated() {
                group.addTask { (index, await probe(url, transport: transport, timeout: timeout)) }
            }
            for await (index, outcome) in group {
                outcomes[index] = outcome
                // The earliest address decides once everything before it is known.
                for earlier in outcomes {
                    guard let earlier else { break }
                    if case .watchip(let found) = earlier {
                        group.cancelAll()
                        return found
                    }
                }
            }
            return nil
        }
        if let winner {
            return validate(winner)
        }
        return .failure(explain(outcomes.compactMap { $0 }, host: shownHost))
    }

    /// Checks what the user typed.
    public static func find(
        typed input: String,
        transport: HTTPTransport = URLSessionTransport.shared
    ) async -> Result<FoundServer, WatchipError> {
        let candidates = ServerAddress.candidates(for: input)
        let shown = candidates.first.map(ServerAddress.displayHost) ?? input
        return await find(candidates: candidates, shownHost: shown, transport: transport)
    }

    /// Refuses servers this app can't use yet.
    static func validate(_ found: FoundServer) -> Result<FoundServer, WatchipError> {
        if let api = found.info.apiVersion, api > supportedAPIVersion {
            return .failure(WatchipError(
                .invalidResponse,
                "This server runs a newer Watchip (\(found.info.version)). Update the app."
            ))
        }
        return .success(found)
    }

    static func explain(_ outcomes: [Outcome], host: String) -> WatchipError {
        for outcome in outcomes {
            if case .oldWatchip(let version) = outcome {
                return WatchipError(
                    .invalidResponse,
                    "This server runs Watchip \(version). Update it to use the app."
                )
            }
        }
        if outcomes.contains(where: { if case .notWatchip = $0 { true } else { false } }) {
            return WatchipError(
                .invalidResponse,
                "\(host) answered, but it isn't a Watchip server. Watchip uses port \(ServerAddress.defaultPort) unless it was changed."
            )
        }
        if outcomes.contains(where: { if case .untrustedCertificate = $0 { true } else { false } }) {
            return WatchipError(.untrustedCertificate, "\(host) has a certificate this device doesn't trust.")
        }
        if !outcomes.isEmpty, outcomes.allSatisfy({ if case .offline = $0 { true } else { false } }) {
            return WatchipError(.unreachable, "This device isn't connected to a network.")
        }
        return WatchipError(
            .unreachable,
            "Couldn't reach \(host). Check the address and that Watchip is running."
        )
    }
}
