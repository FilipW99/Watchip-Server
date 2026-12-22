// Servers the user has added, keyed by the server's id so that one server
// found at a new address stays one entry (docs/connecting.md section 3).
// Tokens are kept apart, in the keychain.

import Foundation

public struct SavedServer: Codable, Sendable, Hashable, Identifiable {
    /// The server's own id from `/api/server`.
    public var id: String
    public var name: String
    public var version: String
    /// Base URLs that worked, the last good one first.
    public var addresses: [URL]
    /// Who is signed in, if anyone.
    public var user: User?
    public var lastUsed: Date

    public init(id: String, name: String, version: String, addresses: [URL], user: User? = nil, lastUsed: Date = Date()) {
        self.id = id
        self.name = name
        self.version = version
        self.addresses = addresses
        self.user = user
        self.lastUsed = lastUsed
    }

    /// Puts `address` first, keeping the others as fallbacks.
    public mutating func remember(_ address: URL) {
        addresses.removeAll { $0 == address }
        addresses.insert(address, at: 0)
        if addresses.count > 5 { addresses.removeLast(addresses.count - 5) }
    }
}

/// Where tokens are kept: the keychain in the app, memory in tests.
public protocol TokenStore: Sendable {
    func token(for serverID: String) -> String?
    func setToken(_ token: String?, for serverID: String)
}

public final class MemoryTokenStore: TokenStore, @unchecked Sendable {
    private var tokens: [String: String] = [:]
    private let lock = NSLock()

    public init() {}

    public func token(for serverID: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return tokens[serverID]
    }

    public func setToken(_ token: String?, for serverID: String) {
        lock.lock()
        defer { lock.unlock() }
        tokens[serverID] = token
    }
}

/// The saved list, stored in UserDefaults.
public struct ServerList: Sendable {
    public private(set) var servers: [SavedServer]
    /// The server the app opens with.
    public private(set) var currentID: String?

    public init(servers: [SavedServer] = [], currentID: String? = nil) {
        self.servers = servers
        self.currentID = currentID
    }

    public var current: SavedServer? {
        servers.first { $0.id == currentID }
    }

    /// Most recently used first.
    public var sorted: [SavedServer] {
        servers.sorted { $0.lastUsed > $1.lastUsed }
    }

    public func server(_ id: String) -> SavedServer? {
        servers.first { $0.id == id }
    }

    /// Adds a server, or updates the saved one with the same id (it may
    /// have moved to another address).
    @discardableResult
    public mutating func add(_ found: FoundServer, now: Date = Date()) -> SavedServer {
        let id = found.info.id ?? found.baseURL.absoluteString
        var server = server(id) ?? SavedServer(id: id, name: found.info.name, version: found.info.version, addresses: [])
        server.name = found.info.name
        server.version = found.info.version
        server.remember(found.baseURL)
        server.lastUsed = now
        update(server)
        return server
    }

    public mutating func update(_ server: SavedServer) {
        if let index = servers.firstIndex(where: { $0.id == server.id }) {
            servers[index] = server
        } else {
            servers.append(server)
        }
    }

    public mutating func remove(_ id: String) {
        servers.removeAll { $0.id == id }
        if currentID == id { currentID = nil }
    }

    public mutating func select(_ id: String?) {
        currentID = id
    }

    // MARK: Storage

    struct Stored: Codable {
        var servers: [SavedServer]
        var currentID: String?
    }

    static let key = "watchip.servers"

    public static func load(from defaults: UserDefaults = .standard) -> ServerList {
        guard let data = defaults.data(forKey: key),
              let stored = try? JSONDecoder().decode(Stored.self, from: data)
        else { return ServerList() }
        return ServerList(servers: stored.servers, currentID: stored.currentID)
    }

    public func save(to defaults: UserDefaults = .standard) {
        if let data = try? JSONEncoder().encode(Stored(servers: servers, currentID: currentID)) {
            defaults.set(data, forKey: Self.key)
        }
    }
}
