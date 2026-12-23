import Foundation
import os
import TVServices
import WatchipKit

/// Fills the Top Shelf (above the app's icon in the Apple TV's top row)
/// with Continue watching and recently added items. The app saves them
/// when Home loads; this extension can't sign in itself.
final class ContentProvider: TVTopShelfContentProvider {
    /// Read with Console.app or `log stream --predicate 'subsystem == "io.github.filipw99.watchip"'`.
    private static let log = Logger(subsystem: "io.github.filipw99.watchip", category: "TopShelf")

    // The completion handler form, as Apple suggests: the async one can't
    // return the content under strict concurrency checking.
    override func loadTopShelfContent(completionHandler: @escaping ((any TVTopShelfContent)?) -> Void) {
        let defaults = UserDefaults(suiteName: TopShelfSnapshot.appGroup)
        guard let snapshot = TopShelfSnapshot.load(from: defaults), !snapshot.sections.isEmpty else {
            Self.log.notice("Nothing saved by the app yet")
            completionHandler(nil)
            return
        }
        let sections = snapshot.sections.map { section in
            let collection = TVTopShelfItemCollection(items: section.entries.map { entry in
                Self.item(entry, server: snapshot.serverID)
            })
            collection.title = section.title
            return collection
        }
        Self.log.notice("Showing \(sections.count) sections, \(snapshot.sections.reduce(0) { $0 + $1.entries.count }) items")
        completionHandler(TVTopShelfSectionedContent(sections: sections))
    }

    private static func item(_ entry: TopShelfSnapshot.Entry, server: String) -> TVTopShelfSectionedItem {
        let item = TVTopShelfSectionedItem(identifier: String(entry.id))
        item.title = entry.title
        item.imageShape = entry.wide ? .hdtv : .poster
        if let url = entry.imageURL {
            item.setImageURL(url, for: .screenScale1x)
            item.setImageURL(url, for: .screenScale2x)
        }
        if let progress = entry.progress {
            item.playbackProgress = progress
        }
        item.displayAction = TVTopShelfAction(url: AppLink(action: .item, itemID: entry.id, serverID: server).url)
        item.playAction = TVTopShelfAction(url: AppLink(action: .play, itemID: entry.id, serverID: server).url)
        return item
    }
}
