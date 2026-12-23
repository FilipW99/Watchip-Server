// What the Apple TV's Top Shelf shows for Watchip: written by the app
// when Home loads, read by the Top Shelf extension, which can't sign in.

import Foundation

public struct TopShelfSnapshot: Codable, Sendable, Equatable {
    public struct Entry: Codable, Sendable, Equatable {
        public var id: Int64
        public var title: String
        /// Server images need no token, so the extension can load them.
        public var imageURL: URL?
        /// A 16:9 picture (Continue watching) rather than a poster.
        public var wide: Bool
        /// How far in, 0...1, for a progress bar.
        public var progress: Double?
    }

    public struct Section: Codable, Sendable, Equatable {
        public var title: String
        public var entries: [Entry]
    }

    /// The server the items are on, for links back into the app.
    public var serverID: String
    public var sections: [Section]

    /// Shared by the app and its Top Shelf extension.
    public static let appGroup = "group.io.github.filipw99.watchip"
    static let key = "watchip.topShelf"
    /// Rows of recently added items shown after Continue watching.
    static let libraryRows = 2
    static let perSection = 12

    public init(serverID: String, sections: [Section]) {
        self.serverID = serverID
        self.sections = sections
    }

    /// Continue watching, then what's new in the first libraries.
    public init(home: Home, client: WatchipClient, serverID: String) {
        var sections: [Section] = []
        let resuming = home.continueWatching.prefix(Self.perSection).map { item in
            Entry(
                id: item.id,
                title: [item.showTitle, Format.episodeCode(item), item.kind == .episode ? nil : item.title]
                    .compactMap { $0 }.joined(separator: " · "),
                imageURL: client.imageURL(item.stillPath ?? item.backdropPath ?? item.posterPath, size: "w780"),
                wide: true,
                progress: Format.progress(of: item)
            )
        }
        if !resuming.isEmpty {
            sections.append(Section(title: "Continue watching", entries: Array(resuming)))
        }
        for row in home.libraries.filter({ !$0.recentlyAdded.isEmpty }).prefix(Self.libraryRows) {
            sections.append(Section(
                title: "Recently added to \(row.library.name)",
                entries: row.recentlyAdded.prefix(Self.perSection).map { item in
                    Entry(
                        id: item.id,
                        title: item.title,
                        imageURL: client.imageURL(item.posterPath, size: "w342"),
                        wide: false,
                        progress: nil
                    )
                }
            ))
        }
        self.init(serverID: serverID, sections: sections)
    }

    public static func load(from defaults: UserDefaults?) -> TopShelfSnapshot? {
        guard let data = defaults?.data(forKey: key) else { return nil }
        return try? JSONDecoder().decode(TopShelfSnapshot.self, from: data)
    }

    /// Saves the snapshot; returns false when nothing changed.
    @discardableResult
    public func save(to defaults: UserDefaults?) -> Bool {
        guard let defaults, Self.load(from: defaults) != self,
              let data = try? JSONEncoder().encode(self) else { return false }
        defaults.set(data, forKey: Self.key)
        return true
    }

    public static func clear(_ defaults: UserDefaults?) {
        defaults?.removeObject(forKey: key)
    }
}

/// `watchip://item/12?server=<id>` opens an item, `watchip://play/12?...`
/// plays it: the links Top Shelf items open the app with.
public struct AppLink: Equatable, Sendable {
    public enum Action: String, Sendable {
        case item, play
    }

    public var action: Action
    public var itemID: Int64
    public var serverID: String?

    public init(action: Action, itemID: Int64, serverID: String?) {
        self.action = action
        self.itemID = itemID
        self.serverID = serverID
    }

    public static let scheme = "watchip"

    public init?(_ url: URL) {
        guard url.scheme == Self.scheme,
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let action = components.host.flatMap(Action.init(rawValue:)),
              let id = Int64(components.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")))
        else { return nil }
        self.action = action
        itemID = id
        serverID = components.queryItems?.first { $0.name == "server" }?.value
    }

    public var url: URL {
        var components = URLComponents()
        components.scheme = Self.scheme
        components.host = action.rawValue
        components.path = "/\(itemID)"
        if let serverID {
            components.queryItems = [URLQueryItem(name: "server", value: serverID)]
        }
        return components.url!
    }
}
