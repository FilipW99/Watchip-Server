import Observation
import SwiftUI
#if !os(macOS)
import UIKit
#endif
import WatchipKit

/// A server the user is signed in to.
struct Session {
    var server: SavedServer
    var client: WatchipClient
    var user: User

    var id: String { server.id }
}

/// Which server the app talks to, who is signed in, and what is playing.
@Observable
final class AppModel {
    enum Screen {
        /// Connecting; the message says to what.
        case starting(String?)
        /// Pick a saved server, one on the network, or type an address.
        case servers
        /// The server answered at `base`; nobody is signed in.
        case signIn(SavedServer, base: URL)
        case unreachable(SavedServer, message: String)
        case ready(Session)
    }

    private(set) var screen: Screen = .starting(nil)
    private(set) var list: ServerList
    /// Raised when watch progress may have changed, so screens reload.
    private(set) var contentVersion = 0
    /// The player, while one is open.
    private(set) var playback: PlaybackCoordinator?
    /// On a Mac: the player steps aside for the browsing screens while the
    /// video plays in picture in picture.
    private(set) var playerHidden = false
    /// A link that came while starting up or switching servers; the
    /// signed-in screen follows it once it's open.
    var pendingLink: AppLink?
    /// An item a link asked to open; the signed-in screen shows it on Home.
    var linkedItem: Item?

    @ObservationIgnored private let tokens: TokenStore
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var started = false

    init(tokens: TokenStore = KeychainTokenStore(), defaults: UserDefaults = .standard) {
        self.tokens = tokens
        self.defaults = defaults
        list = ServerList.load(from: defaults)
    }

    var savedServers: [SavedServer] { list.sorted }

    var session: Session? {
        if case .ready(let session) = screen { return session }
        return nil
    }

    /// Opens the server used last, if any.
    func start() async {
        guard !started else { return }
        started = true
        if let current = list.current {
            await open(current)
        } else {
            screen = .servers
        }
    }

    func showServers() {
        playback?.close()
        screen = .servers
    }

    /// Connects to a saved server, trying its addresses with the last good
    /// one first, and signs in with its saved token if there is one.
    func open(_ server: SavedServer) async {
        screen = .starting("Connecting to \(server.name)…")
        switch await ServerCheck.find(candidates: server.addresses, shownHost: server.name) {
        case .failure(let error):
            screen = .unreachable(server, message: error.message)
        case .success(let found):
            if let id = found.info.id, id != server.id {
                screen = .unreachable(
                    server,
                    message: "Another Watchip server (\(found.info.name)) answers at \(ServerAddress.display(found.baseURL)) now."
                )
                return
            }
            await connect(found)
        }
    }

    /// Continues with a server that answered: straight in with a saved
    /// token, otherwise to signing in.
    func connect(_ found: FoundServer) async {
        var server = list.add(found)
        list.select(server.id)
        list.save(to: defaults)
        guard let token = tokens.token(for: server.id) else {
            screen = .signIn(server, base: found.baseURL)
            return
        }
        let client = WatchipClient(baseURL: found.baseURL, token: token)
        do {
            let user = try await client.me()
            server.user = user
            list.update(server)
            list.save(to: defaults)
            screen = .ready(Session(server: server, client: client, user: user))
        } catch let error as WatchipError where error.kind == .unauthorized {
            tokens.setToken(nil, for: server.id)
            screen = .signIn(server, base: found.baseURL)
        } catch {
            screen = .unreachable(server, message: error.localizedDescription)
        }
    }

    /// Signs in with a username and password.
    func signIn(_ server: SavedServer, base: URL, username: String, password: String) async throws {
        let response = try await WatchipClient(baseURL: base).login(
            username: username, password: password, deviceName: DeviceInfo.name
        )
        finishSignIn(server, base: base, token: response.token, user: response.user)
    }

    /// Keeps a token from any kind of sign-in and opens the server.
    func finishSignIn(_ server: SavedServer, base: URL, token: String, user: User) {
        tokens.setToken(token, for: server.id)
        var server = list.server(server.id) ?? server
        server.user = user
        server.remember(base)
        server.lastUsed = Date()
        list.update(server)
        list.select(server.id)
        list.save(to: defaults)
        screen = .ready(Session(server: server, client: WatchipClient(baseURL: base, token: token), user: user))
    }

    func signOut() async {
        guard let session else { return }
        playback?.close()
        try? await session.client.logout()
        tokens.setToken(nil, for: session.server.id)
        clearTopShelf()
        var server = session.server
        server.user = nil
        list.update(server)
        list.save(to: defaults)
        screen = .signIn(server, base: session.client.baseURL)
    }

    func remove(_ server: SavedServer) {
        if TopShelfSnapshot.load(from: UserDefaults(suiteName: TopShelfSnapshot.appGroup))?.serverID == server.id {
            clearTopShelf()
        }
        tokens.setToken(nil, for: server.id)
        list.remove(server.id)
        list.save(to: defaults)
    }

    /// Call with any error from the API: a revoked token leads back to
    /// signing in. Returns the message to show otherwise.
    @discardableResult
    func handle(_ error: Error) -> String? {
        if error is CancellationError { return nil }
        if let error = error as? WatchipError, error.kind == .unauthorized, let session {
            tokens.setToken(nil, for: session.server.id)
            screen = .signIn(session.server, base: session.client.baseURL)
            return nil
        }
        return error.localizedDescription
    }

    // MARK: Playback

    /// Plays a movie or episode from `position` seconds.
    func play(_ item: Item, from position: Double) {
        guard let session, item.kind.isPlayable else { return }
        let coordinator = PlaybackCoordinator(app: self, client: session.client, item: item, position: position)
        let previous = playback
        playback = coordinator
        playerHidden = false
        if let previous {
            // A video still playing (in picture in picture, or when the Top
            // Shelf starts another) gives way first.
            previous.close { coordinator.present() }
        } else {
            coordinator.present()
        }
    }

    func playbackEnded(_ coordinator: PlaybackCoordinator) {
        if playback === coordinator {
            playback = nil
            playerHidden = false
        }
        contentVersion += 1
        refreshTopShelf()
    }

    func contentChanged() {
        contentVersion += 1
    }

    func setPlayerHidden(_ hidden: Bool) {
        playerHidden = hidden
    }
}

enum DeviceInfo {
    /// What the server lists this device as (docs/connecting.md).
    static var name: String {
        #if os(tvOS)
        "Apple TV"
        #elseif os(macOS)
        "Mac"
        #else
        UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        #endif
    }
}
