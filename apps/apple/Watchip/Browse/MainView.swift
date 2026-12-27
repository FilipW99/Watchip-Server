import SwiftUI
import WatchipKit

#if !os(macOS)
/// The signed-in app: Home, Libraries, Search and Settings. (The Mac has
/// a sidebar instead, in MainView+Mac.swift.)
struct MainView: View {
    enum Tab: Hashable {
        case home, libraries, search, settings
    }

    @Environment(AppModel.self) private var app
    let session: Session
    @State private var tab = Tab.home
    @State private var homePath = NavigationPath()

    var body: some View {
        TabView(selection: $tab) {
            BrowseStack(path: $homePath) { HomeView() }
                .tabItem { Label("Home", systemImage: "house") }
                .tag(Tab.home)
            BrowseStack { LibrariesView() }
                .tabItem { Label("Libraries", systemImage: "rectangle.stack") }
                .tag(Tab.libraries)
            BrowseStack { SearchView() }
                .tabItem { Label("Search", systemImage: "magnifyingglass") }
                .tag(Tab.search)
            NavigationStack { SettingsView(session: session) }
                .tabItem { Label("Settings", systemImage: "gear") }
                .tag(Tab.settings)
        }
        .onChange(of: app.pendingLink, initial: true) { _, link in
            guard let link, link.serverID == nil || link.serverID == session.id else { return }
            app.pendingLink = nil
            Task { await app.follow(link) }
        }
        .onChange(of: app.linkedItem) { _, item in
            guard let item else { return }
            app.linkedItem = nil
            tab = .home
            homePath = NavigationPath([item])
        }
    }
}
#endif

/// A navigation stack that opens items and libraries.
struct BrowseStack<Root: View>: View {
    var path: Binding<NavigationPath>?
    @ViewBuilder var root: () -> Root
    @State private var ownPath = NavigationPath()

    init(path: Binding<NavigationPath>? = nil, @ViewBuilder root: @escaping () -> Root) {
        self.path = path
        self.root = root
    }

    var body: some View {
        NavigationStack(path: path ?? $ownPath) {
            root()
                .navigationDestination(for: Item.self) { item in
                    ItemDetailView(item: item)
                }
                .navigationDestination(for: Library.self) { library in
                    LibraryView(library: library)
                }
        }
    }
}

struct HomeView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    @State private var home: Home?
    @State private var error: String?

    var body: some View {
        ScrollView {
            if let home {
                LazyVStack(alignment: .leading, spacing: Metrics.rowSpacing) {
                    if !home.continueWatching.isEmpty {
                        ItemRow(title: "Continue watching", items: home.continueWatching, style: .wide)
                    }
                    ForEach(home.libraries) { row in
                        if !row.recentlyAdded.isEmpty {
                            ItemRow(title: "Recently added to \(row.library.name)", items: row.recentlyAdded, style: .poster) {
                                NavigationLink("See all", value: row.library)
                                    #if os(iOS)
                                    .font(.subheadline)
                                    #endif
                            }
                        }
                    }
                }
                .padding(.vertical)
                if home.continueWatching.isEmpty && home.libraries.allSatisfy({ $0.recentlyAdded.isEmpty }) {
                    ContentUnavailableView(
                        "Nothing here yet",
                        systemImage: "film.stack",
                        description: Text("Add libraries under Settings in Watchip's web client, and they show up here.")
                    )
                }
            }
        }
        .overlay { LoadState(loading: home == nil, error: error) { Task { await load() } } }
        .navigationTitle("Home")
        .task(id: app.contentVersion) { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        do {
            let home = try await client.home()
            self.home = home
            error = nil
            app.updateTopShelf(home)
        } catch {
            if home == nil { self.error = app.handle(error) }
        }
    }
}

struct LibrariesView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    @State private var libraries: [Library]?
    @State private var error: String?

    var body: some View {
        List {
            ForEach(libraries ?? []) { library in
                NavigationLink(value: library) {
                    Label(library.name, systemImage: library.kind == .shows ? "tv" : "film")
                }
            }
        }
        .overlay {
            if libraries?.isEmpty == true {
                ContentUnavailableView(
                    "No libraries",
                    systemImage: "rectangle.stack",
                    description: Text("Add your movie and show folders under Settings in Watchip's web client.")
                )
            } else {
                LoadState(loading: libraries == nil, error: error) { Task { await load() } }
            }
        }
        .navigationTitle("Libraries")
        .task { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        do {
            libraries = try await client.libraries()
            error = nil
        } catch {
            if libraries == nil { self.error = app.handle(error) }
        }
    }
}

/// Every movie or show in a library, a page at a time.
struct LibraryView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    let library: Library

    @State private var sort: LibrarySort = .title
    @State private var items: [Item] = []
    @State private var total: Int?
    @State private var loadingMore = false
    @State private var error: String?

    private let pageSize = 100

    var body: some View {
        ScrollView {
            #if os(tvOS)
            Picker("Sort by", selection: $sort) {
                ForEach(LibrarySort.allCases) { option in
                    Text(option.label).tag(option)
                }
            }
            .pickerStyle(.segmented)
            .padding(.bottom)
            #endif
            ItemGrid(items: items) {
                Task { await loadMore() }
            }
            .padding(.vertical)
        }
        .overlay {
            if total == 0 {
                ContentUnavailableView("Nothing in \(library.name) yet", systemImage: "film")
            } else {
                LoadState(loading: total == nil, error: error) { Task { await reload() } }
            }
        }
        .navigationTitle(library.name)
        #if !os(tvOS)
        .toolbar {
            ToolbarItem {
                Menu {
                    Picker("Sort by", selection: $sort) {
                        ForEach(LibrarySort.allCases) { option in
                            Text(option.label).tag(option)
                        }
                    }
                } label: {
                    Label("Sort by", systemImage: "arrow.up.arrow.down")
                }
            }
        }
        #endif
        .task(id: TaskKey(sort: sort, version: app.contentVersion)) { await reload() }
    }

    private struct TaskKey: Equatable {
        var sort: LibrarySort
        var version: Int
    }

    private func reload() async {
        do {
            let page = try await client.libraryItems(library.id, sort: sort, offset: 0, limit: pageSize)
            items = page.items
            total = page.total
            error = nil
        } catch {
            if total == nil { self.error = app.handle(error) }
        }
    }

    private func loadMore() async {
        guard let total, items.count < total, !loadingMore else { return }
        loadingMore = true
        defer { loadingMore = false }
        do {
            let page = try await client.libraryItems(library.id, sort: sort, offset: items.count, limit: pageSize)
            let known = Set(items.map(\.id))
            items += page.items.filter { !known.contains($0.id) }
            self.total = page.total
        } catch {
            app.handle(error)
        }
    }
}

struct SearchView: View {
    @State private var query = ""

    var body: some View {
        SearchResults(query: query)
            .navigationTitle("Search")
            .searchable(text: $query, prompt: "Movies, shows and episodes")
    }
}

/// What a search finds, as a grid of posters.
struct SearchResults: View {
    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    let query: String
    @State private var results: [Item] = []
    @State private var searched = false

    var body: some View {
        ScrollView {
            ItemGrid(items: results).padding(.vertical)
        }
        .overlay {
            if searched && results.isEmpty && !query.isEmpty {
                ContentUnavailableView.search(text: query)
            }
        }
        .task(id: query) {
            let text = query.trimmingCharacters(in: .whitespaces)
            guard !text.isEmpty else {
                results = []
                searched = false
                return
            }
            do {
                try await Task.sleep(for: .milliseconds(300))
                results = try await client.search(text)
                searched = true
            } catch {
                app.handle(error)
            }
        }
    }
}
