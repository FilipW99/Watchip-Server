import Foundation
import WatchipKit
#if os(tvOS)
import TVServices
#endif

/// Links into the app (from the Apple TV's Top Shelf) and what the Top
/// Shelf shows.
extension AppModel {
    /// Opens or plays the item a `watchip://` link names. A link to
    /// another saved server switches to that server first.
    func openLink(_ url: URL) async {
        guard let link = AppLink(url) else { return }
        guard let session else {
            // Starting up: the server used last opens, which is the one
            // the Top Shelf shows.
            pendingLink = link
            return
        }
        if let serverID = link.serverID, serverID != session.id {
            guard let server = list.server(serverID) else { return }
            pendingLink = link
            await open(server)
            return
        }
        await follow(link)
    }

    /// Plays the linked item (for a show, the episode to continue with),
    /// or closes any player and shows it on Home.
    func follow(_ link: AppLink) async {
        guard let session else { return }
        do {
            let detail = try await session.client.item(link.itemID)
            let target = detail.item.kind.isPlayable ? detail.item : detail.onDeck
            if link.action == .play, let target {
                play(target, from: Format.resumePosition(of: target) ?? 0)
            } else {
                playback?.close()
                linkedItem = detail.item
            }
        } catch {
            handle(error)
        }
    }

    /// Saves Continue watching and the newest items for the Top Shelf, and
    /// asks tvOS to show them. Does nothing on iPhone and iPad.
    func updateTopShelf(_ home: Home) {
        #if os(tvOS)
        guard let session else { return }
        let snapshot = TopShelfSnapshot(home: home, client: session.client, serverID: session.id)
        if snapshot.save(to: UserDefaults(suiteName: TopShelfSnapshot.appGroup)) {
            TVTopShelfContentProvider.topShelfContentDidChange()
        }
        #endif
    }

    /// Reloads Home for the Top Shelf, after watching something.
    func refreshTopShelf() {
        #if os(tvOS)
        guard let client = session?.client else { return }
        Task {
            if let home = try? await client.home() {
                updateTopShelf(home)
            }
        }
        #endif
    }

    /// Empties the Top Shelf, after signing out.
    func clearTopShelf() {
        #if os(tvOS)
        TopShelfSnapshot.clear(UserDefaults(suiteName: TopShelfSnapshot.appGroup))
        TVTopShelfContentProvider.topShelfContentDidChange()
        #endif
    }
}
