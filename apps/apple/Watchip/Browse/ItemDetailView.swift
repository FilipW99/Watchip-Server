import SwiftUI
import WatchipKit

/// A movie, show, season or episode: artwork, details, play buttons, and
/// the seasons or episodes inside it.
struct ItemDetailView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.watchip) private var client
    let item: Item

    @State private var detail: ItemDetail?
    @State private var error: String?
    @State private var updating = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Metrics.rowSpacing) {
                header
                if let detail {
                    children(detail)
                }
            }
            // Full width even when nothing inside is (a movie's page), so
            // the page lines up at the leading edge.
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, 40)
        }
        .background(alignment: .top) { backdrop }
        .overlay { LoadState(loading: false, error: detail == nil ? error : nil) { Task { await load() } } }
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(current.kind == .episode ? (current.showTitle ?? current.title) : current.title)
        .task(id: app.contentVersion) { await load() }
    }

    /// The loaded item, or the one from the list until it has loaded.
    private var current: Item { detail?.item ?? item }

    private func load() async {
        do {
            detail = try await client.item(item.id)
            error = nil
        } catch {
            self.error = app.handle(error)
        }
    }

    // MARK: Header

    private var backdrop: some View {
        Artwork(url: client.imageURL(current.backdropPath ?? current.stillPath, size: "w1280"), fallback: "")
            .frame(maxWidth: .infinity)
            .frame(height: backdropHeight)
            .clipped()
            .overlay {
                LinearGradient(
                    colors: [.black.opacity(0.35), .black.opacity(0.75), .black],
                    startPoint: .top, endPoint: .bottom
                )
            }
            #if os(macOS)
            // A Mac window's background isn't black: fade out into it.
            .mask {
                LinearGradient(colors: [.black, .black, .clear], startPoint: .top, endPoint: .bottom)
            }
            #endif
            .ignoresSafeArea()
    }

    private var backdropHeight: CGFloat {
        #if os(tvOS)
        1080
        #elseif os(macOS)
        520
        #else
        420
        #endif
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 32) {
            #if os(tvOS) || os(macOS)
            if current.kind != .episode {
                Artwork(url: client.imageURL(current.posterPath, size: "w500"), fallback: current.title)
                    .frame(width: Metrics.detailPosterWidth, height: Metrics.detailPosterWidth * 1.5)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .shadow(color: .black.opacity(0.5), radius: 16, y: 6)
            }
            #endif
            VStack(alignment: .leading, spacing: 14) {
                if current.kind == .episode || current.kind == .season, let show = current.showTitle {
                    Text(show).font(.headline).foregroundStyle(.secondary)
                }
                Text(current.title)
                    .font(.largeTitle.weight(.bold))
                    .lineLimit(3)
                if let facts = facts {
                    Text(facts).font(.subheadline).foregroundStyle(.secondary)
                }
                actions
                if let tagline = current.tagline, !tagline.isEmpty {
                    Text(tagline).font(.headline).italic()
                }
                if let overview = current.overview, !overview.isEmpty {
                    Text(overview)
                        .font(.body)
                        .lineLimit(8)
                        .frame(maxWidth: 900, alignment: .leading)
                }
                if let file = detail?.files.first, let summary = fileSummary(file) {
                    Text(summary).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.horizontal, Metrics.pagePadding)
        .padding(.top, headerTop)
        #if os(tvOS)
        .focusSection()
        #endif
    }

    private var headerTop: CGFloat {
        #if os(tvOS)
        40
        #elseif os(macOS)
        120
        #else
        180
        #endif
    }

    /// "2022 · S1 · E1 · 57 min · ★ 8.1 · Drama, Thriller".
    private var facts: String? {
        var parts: [String] = []
        if let code = Format.episodeCode(current) { parts.append(code) }
        if current.kind != .episode, let year = current.year { parts.append(String(year)) }
        if let runtime = Format.runtime(minutes: current.runtimeMinutes) { parts.append(runtime) }
        if let rating = current.rating, rating > 0 { parts.append(String(format: "★ %.1f", rating)) }
        if let episodes = current.episodes, episodes.total > 0 {
            parts.append(episodes.watched > 0 ? "\(episodes.watched) of \(episodes.total) watched" : "\(episodes.total) episodes")
        }
        if let genres = current.genres, !genres.isEmpty { parts.append(genres.prefix(3).joined(separator: ", ")) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func fileSummary(_ file: MediaFile) -> String? {
        var parts: [String] = []
        if let height = file.height {
            parts.append(height >= 2000 ? "4K" : height >= 1000 ? "1080p" : height >= 700 ? "720p" : "\(height)p")
        }
        if let video = file.videoCodec { parts.append(video.uppercased()) }
        if let audio = file.audioCodec {
            parts.append(Format.codecLabel(audio) + (file.audioChannels.map { " " + Format.channelLabel($0) } ?? ""))
        }
        if let container = file.container { parts.append(container.uppercased()) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    // MARK: Actions

    /// What the main button plays: the item itself, or for shows and
    /// seasons the episode to continue with.
    private var playable: Item? {
        if current.kind.isPlayable { return current }
        return detail?.onDeck
    }

    @ViewBuilder
    private var actions: some View {
        HStack(spacing: 16) {
            if let target = playable {
                let resume = Format.resumePosition(of: target)
                let label = target.id == current.id ? "" : " " + (Format.episodeCode(target) ?? target.title)
                Button {
                    app.play(target, from: resume ?? 0)
                } label: {
                    Label(
                        resume.map { "Resume\(label) from \(Format.duration($0))" } ?? "Play\(label)",
                        systemImage: "play.fill"
                    )
                }
                .buttonStyle(.borderedProminent)
                if resume != nil {
                    Button {
                        app.play(target, from: 0)
                    } label: {
                        Label("From the start", systemImage: "backward.end.fill")
                    }
                    .buttonStyle(.bordered)
                }
            }
            if current.kind != .unknown {
                let watched = isWatched
                Button {
                    Task { await setWatched(!watched) }
                } label: {
                    Label(watched ? "Mark unwatched" : "Mark watched", systemImage: watched ? "eye.slash" : "checkmark")
                }
                .buttonStyle(.bordered)
                .disabled(updating)
            }
        }
        .padding(.vertical, 8)
    }

    private var isWatched: Bool {
        if let episodes = current.episodes, episodes.total > 0 {
            return episodes.watched >= episodes.total
        }
        return current.watch?.watched == true
    }

    private func setWatched(_ watched: Bool) async {
        updating = true
        defer { updating = false }
        do {
            _ = try await client.setWatched(current.id, watched: watched)
            app.contentChanged()
        } catch {
            self.error = app.handle(error)
        }
    }

    // MARK: Seasons and episodes

    @ViewBuilder
    private func children(_ detail: ItemDetail) -> some View {
        switch detail.item.kind {
        case .show where !detail.children.isEmpty:
            ItemRow(title: "Seasons", items: detail.children, style: .poster)
        case .season where !detail.children.isEmpty:
            VStack(alignment: .leading, spacing: 12) {
                Text("Episodes").font(.title3.weight(.semibold))
                    .padding(.horizontal, Metrics.pagePadding)
                LazyVStack(alignment: .leading, spacing: Metrics.cardSpacing) {
                    ForEach(detail.children) { episode in
                        EpisodeRow(episode: episode)
                    }
                }
            }
            #if os(tvOS)
            .focusSection()
            #endif
        case .episode:
            if let showID = detail.item.showId {
                OtherEpisodes(episode: detail.item, showID: showID)
            }
        default:
            EmptyView()
        }
    }
}

/// An episode's page lists the show's episodes too, from its own season,
/// to switch to another one.
struct OtherEpisodes: View {
    @Environment(\.watchip) private var client
    let episode: Item
    let showID: Int64

    @State private var seasons: [Item] = []
    @State private var season: Int64?
    @State private var episodes: [Item] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if !seasons.isEmpty {
                Text("Episodes").font(.title3.weight(.semibold))
                    .padding(.horizontal, Metrics.pagePadding)
                if seasons.count > 1 {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 12) {
                            ForEach(seasons) { item in
                                if item.id == season {
                                    Button(item.title) { season = item.id }
                                        .buttonStyle(.borderedProminent)
                                } else {
                                    Button(item.title) { season = item.id }
                                        .buttonStyle(.bordered)
                                }
                            }
                        }
                        .padding(.horizontal, Metrics.pagePadding)
                        .padding(.vertical, 8)
                    }
                    .scrollClipDisabled()
                    #if os(tvOS)
                    .focusSection()
                    #endif
                }
                LazyVStack(alignment: .leading, spacing: Metrics.cardSpacing) {
                    ForEach(episodes) { item in
                        EpisodeRow(episode: item, current: item.id == episode.id)
                    }
                }
                #if os(tvOS)
                .focusSection()
                #endif
            }
        }
        .task(id: showID) {
            season = season ?? episode.parentId
            guard let list = try? await client.children(showID) else { return }
            // Specials go last, as on the show's page.
            seasons = list.filter { $0.seasonNumber != 0 } + list.filter { $0.seasonNumber == 0 }
        }
        .task(id: season) {
            guard let season, let list = try? await client.children(season) else { return }
            episodes = list
        }
    }
}

/// An episode in a season's list: still, number, title and overview.
/// `current` marks the one whose page it's on.
struct EpisodeRow: View {
    @Environment(\.watchip) private var client
    let episode: Item
    var current = false

    var body: some View {
        NavigationLink(value: episode) {
            HStack(alignment: .top, spacing: 20) {
                ZStack(alignment: .bottom) {
                    Artwork(url: client.imageURL(episode.stillPath ?? episode.backdropPath, size: "w500"), fallback: episode.title)
                        .frame(width: Metrics.wideWidth, height: Metrics.wideHeight)
                    if let fraction = Format.progress(of: episode) {
                        ProgressBar(fraction: fraction).padding(8)
                    }
                }
                .frame(width: Metrics.wideWidth, height: Metrics.wideHeight)
                .overlay(alignment: .topTrailing) {
                    if episode.watch?.watched == true { WatchedBadge() }
                }
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                #if os(tvOS)
                .hoverEffect(.highlight)
                #elseif os(macOS)
                .modifier(HoverLift())
                #endif
                VStack(alignment: .leading, spacing: 6) {
                    Text([episode.episodeNumber.map { "\($0)." }, episode.title].compactMap { $0 }.joined(separator: " "))
                        .font(.headline)
                        .foregroundStyle(current ? Color.accentColor : Color.primary)
                        .lineLimit(2)
                    if let runtime = Format.runtime(minutes: episode.runtimeMinutes) {
                        Text(runtime).font(.caption).foregroundStyle(.secondary)
                    }
                    if let overview = episode.overview, !overview.isEmpty {
                        Text(overview)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(3)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, Metrics.pagePadding)
            .contentShape(Rectangle())
        }
        #if os(tvOS)
        .buttonStyle(.borderless)
        #else
        .buttonStyle(.plain)
        #endif
    }
}
