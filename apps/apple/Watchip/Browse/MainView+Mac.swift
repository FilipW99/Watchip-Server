#if os(macOS)
import SwiftUI
import WatchipKit

/// The signed-in app on a Mac: a sidebar with Home and each library, the
/// search field at the top of it, and the server and account at the
/// bottom. Settings are in the app menu (⌘,).
struct MainView: View {
    enum Place: Hashable {
        case home
        case library(Library)
    }

    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    let session: Session
    @State private var place: Place? = .home
    @State private var libraries: [Library] = []
    @State private var path = NavigationPath()
    @State private var query = ""

    var body: some View {
        NavigationSplitView {
            List(selection: Binding(get: { place }, set: { go(to: $0) })) {
                Label("Home", systemImage: "house").tag(Place.home)
                if !libraries.isEmpty {
                    Section("Libraries") {
                        ForEach(libraries) { library in
                            Label(library.name, systemImage: library.kind == .shows ? "tv" : "film")
                                .tag(Place.library(library))
                        }
                    }
                }
            }
            .navigationSplitViewColumnWidth(min: 180, ideal: 220, max: 320)
            .safeAreaInset(edge: .bottom) { account }
        } detail: {
            NavigationStack(path: $path) {
                content
                    .navigationDestination(for: Item.self) { item in
                        ItemDetailView(item: item)
                    }
                    .navigationDestination(for: Library.self) { library in
                        LibraryView(library: library)
                    }
            }
        }
        .searchable(text: $query, placement: .sidebar, prompt: "Movies, shows and episodes")
        .onChange(of: query) {
            // Typing shows the results, from wherever the user was.
            path = NavigationPath()
        }
        .task { await loadLibraries() }
        .onChange(of: app.pendingLink, initial: true) { _, link in
            guard let link, link.serverID == nil || link.serverID == session.id else { return }
            app.pendingLink = nil
            Task { await app.follow(link) }
        }
        .onChange(of: app.linkedItem) { _, item in
            guard let item else { return }
            app.linkedItem = nil
            place = .home
            query = ""
            path = NavigationPath([item])
        }
    }

    @ViewBuilder
    private var content: some View {
        if !query.trimmingCharacters(in: .whitespaces).isEmpty {
            SearchResults(query: query)
                .navigationTitle("Search")
        } else {
            switch place {
            case .library(let library):
                LibraryView(library: library)
                    .id(library.id)
            case .home, nil:
                HomeView()
            }
        }
    }

    /// A press in the sidebar starts afresh there.
    private func go(to place: Place?) {
        guard let place else { return }
        self.place = place
        query = ""
        path = NavigationPath()
    }

    private var account: some View {
        HStack(spacing: 10) {
            Image(systemName: "server.rack")
                .foregroundStyle(Color.watchipAccent)
            VStack(alignment: .leading, spacing: 1) {
                Text(session.server.name)
                    .font(.callout.weight(.medium))
                    .lineLimit(1)
                Text(session.user.username)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
            SettingsLink {
                Image(systemName: "gear")
            }
            .buttonStyle(.borderless)
            .help("Settings")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func loadLibraries() async {
        do {
            libraries = try await client.libraries()
        } catch {
            app.handle(error)
        }
    }
}
#endif
