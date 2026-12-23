import Foundation
import WatchipKit
#if os(tvOS)
import TVServices
#endif

/// Links into the app (from the Apple TV's Top Shelf) and what the Top
/// Shelf shows.
extension AppModel {
    /// Opens or plays the item a `watchip://` link names. The signed-in
    /// screen picks it up from `pendingLink`; a link to another saved
    /// server switches to that server first.
    func openLink(_ url: URL) async {
        guard let link = AppLink(url) else { return }
        // A video playing over the app would hide the item.
        if link.action == .item {
            playback?.close()
        }
        pendingLink = link
        // While the app starts, it opens the server used last, which is
        // the one the Top Shelf shows.
        if let serverID = link.serverID, let current = session?.id, serverID != current,
           let server = list.server(serverID) {
            await open(server)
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
