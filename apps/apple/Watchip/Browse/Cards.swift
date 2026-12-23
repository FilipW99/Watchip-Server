import SwiftUI
import WatchipKit

/// Sizes that differ between a TV across the room and a phone in the hand.
enum Metrics {
    #if os(tvOS)
    static let posterWidth: CGFloat = 220
    static let wideWidth: CGFloat = 400
    static let rowSpacing: CGFloat = 48
    static let cardSpacing: CGFloat = 40
    static let pagePadding: CGFloat = 0
    #else
    static let posterWidth: CGFloat = 120
    static let wideWidth: CGFloat = 240
    static let rowSpacing: CGFloat = 24
    static let cardSpacing: CGFloat = 14
    static let pagePadding: CGFloat = 16
    #endif
    static var posterHeight: CGFloat { posterWidth * 1.5 }
    static var wideHeight: CGFloat { wideWidth * 9 / 16 }
}

/// Artwork from the server, with the title standing in until it loads.
struct Artwork: View {
    let url: URL?
    let fallback: String

    var body: some View {
        AsyncImage(url: url, transaction: Transaction(animation: .easeOut(duration: 0.2))) { phase in
            switch phase {
            case .success(let image):
                image.resizable().aspectRatio(contentMode: .fill)
            default:
                ZStack {
                    LinearGradient(
                        colors: [Color(white: 0.16), Color(white: 0.09)],
                        startPoint: .topLeading, endPoint: .bottomTrailing
                    )
                    Text(fallback)
                        .font(.caption)
                        .multilineTextAlignment(.center)
                        .foregroundStyle(.secondary)
                        .padding(8)
                }
            }
        }
    }
}

/// How far into an item the user is.
struct ProgressBar: View {
    let fraction: Double

    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Capsule().fill(.black.opacity(0.55))
                Capsule().fill(Color.watchipAccent)
                    .frame(width: max(4, geometry.size.width * fraction))
            }
        }
        .frame(height: 5)
    }
}

/// A watched tick in the corner of a card.
struct WatchedBadge: View {
    var body: some View {
        Image(systemName: "checkmark.circle.fill")
            .symbolRenderingMode(.palette)
            .foregroundStyle(Color.black, Color.watchipAccent)
            .font(.title3)
            .padding(6)
    }
}

enum CardStyle {
    /// Portrait posters (movies, shows, seasons).
    case poster
    /// Landscape stills or backdrops (episodes, continue watching).
    case wide
}

/// A card that opens an item.
struct ItemCard: View {
    @Environment(\.watchip) private var client
    let item: Item
    let style: CardStyle

    var body: some View {
        NavigationLink(value: item) {
            VStack(alignment: .leading, spacing: 6) {
                ZStack(alignment: .bottom) {
                    Artwork(url: imageURL, fallback: item.title)
                        .frame(width: width, height: height)
                    if let fraction = Format.progress(of: item) {
                        ProgressBar(fraction: fraction).padding(8)
                    }
                }
                .frame(width: width, height: height)
                .overlay(alignment: .topTrailing) {
                    if item.watch?.watched == true || isFullyWatched {
                        WatchedBadge()
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                #if os(tvOS)
                .hoverEffect(.highlight)
                #endif

                Text(title)
                    .font(.footnote.weight(.medium))
                    .lineLimit(1)
                    .frame(width: width, alignment: .leading)
                if let subtitle {
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: width, alignment: .leading)
                }
            }
        }
        #if os(tvOS)
        .buttonStyle(.borderless)
        #else
        .buttonStyle(.plain)
        #endif
    }

    private var width: CGFloat { style == .poster ? Metrics.posterWidth : Metrics.wideWidth }
    private var height: CGFloat { style == .poster ? Metrics.posterHeight : Metrics.wideHeight }

    private var isFullyWatched: Bool {
        guard let episodes = item.episodes else { return false }
        return episodes.total > 0 && episodes.watched >= episodes.total
    }

    private var imageURL: URL? {
        switch style {
        case .poster:
            return client.imageURL(item.posterPath, size: "w342")
        case .wide:
            let path = item.kind == .episode ? (item.stillPath ?? item.backdropPath) : (item.backdropPath ?? item.stillPath)
            return client.imageURL(path ?? item.posterPath, size: "w780")
        }
    }

    /// Episodes in rows read better with the show's name first.
    private var title: String {
        if style == .wide, item.kind == .episode, let show = item.showTitle { return show }
        return item.title
    }

    private var subtitle: String? {
        if style == .wide, item.kind == .episode {
            return [Format.episodeCode(item), item.title].compactMap { $0 }.joined(separator: " · ")
        }
        return Format.subtitle(for: item)
    }
}

/// A titled, sideways-scrolling row of cards.
struct ItemRow<Trailing: View>: View {
    let title: String
    let items: [Item]
    let style: CardStyle
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(title).font(.title3.weight(.semibold))
                Spacer()
                trailing()
            }
            .padding(.horizontal, Metrics.pagePadding)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Metrics.cardSpacing) {
                    ForEach(items) { item in
                        ItemCard(item: item, style: style)
                    }
                }
                .padding(.horizontal, Metrics.pagePadding)
            }
            .scrollClipDisabled()
        }
        #if os(tvOS)
        .focusSection()
        #endif
    }
}

extension ItemRow where Trailing == EmptyView {
    init(title: String, items: [Item], style: CardStyle) {
        self.init(title: title, items: items, style: style) { EmptyView() }
    }
}

/// A grid of posters that fills the width.
struct ItemGrid: View {
    let items: [Item]
    var onLastAppear: (() -> Void)?

    var body: some View {
        LazyVGrid(
            columns: [GridItem(.adaptive(minimum: Metrics.posterWidth, maximum: Metrics.posterWidth), spacing: Metrics.cardSpacing, alignment: .top)],
            alignment: .leading,
            spacing: Metrics.rowSpacing
        ) {
            ForEach(items) { item in
                ItemCard(item: item, style: .poster)
                    .onAppear {
                        if item.id == items.last?.id { onLastAppear?() }
                    }
            }
        }
        .padding(.horizontal, Metrics.pagePadding)
    }
}

/// Loading and error states shared by the browsing screens.
struct LoadState: View {
    let loading: Bool
    let error: String?
    let retry: () -> Void

    var body: some View {
        if let error {
            ContentUnavailableView {
                Label("Couldn't load this", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            } actions: {
                Button("Try again", action: retry)
            }
        } else if loading {
            ProgressView()
        }
    }
}
