import Foundation
import TVServices
import WatchipKit

/// Fills the Top Shelf (above the app's icon in the Apple TV's top row)
/// with Continue watching and recently added items. The app saves them
/// when Home loads; this extension can't sign in itself.
final class ContentProvider: TVTopShelfContentProvider {
    override func loadTopShelfContent() async -> (any TVTopShelfContent)? {
        let defaults = UserDefaults(suiteName: TopShelfSnapshot.appGroup)
        guard let snapshot = TopShelfSnapshot.load(from: defaults), !snapshot.sections.isEmpty else {
            return nil
        }
        let sections = snapshot.sections.map { section in
            let collection = TVTopShelfItemCollection(items: section.entries.map { entry in
                item(entry, server: snapshot.serverID)
            })
            collection.title = section.title
            return collection
        }
        return TVTopShelfSectionedContent(sections: sections)
    }

    private func item(_ entry: TopShelfSnapshot.Entry, server: String) -> TVTopShelfSectionedItem {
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
