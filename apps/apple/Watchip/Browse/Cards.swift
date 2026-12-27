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
    #elseif os(macOS)
    static let posterWidth: CGFloat = 150
    static let wideWidth: CGFloat = 280
    static let rowSpacing: CGFloat = 28
    static let cardSpacing: CGFloat = 18
    static let pagePadding: CGFloat = 24
    #else
    static let posterWidth: CGFloat = 120
    static let wideWidth: CGFloat = 240
    static let rowSpacing: CGFloat = 24
    static let cardSpacing: CGFloat = 14
    static let pagePadding: CGFloat = 16
    #endif
    static var posterHeight: CGFloat { posterWidth * 1.5 }
    #if os(tvOS)
    static let detailPosterWidth: CGFloat = 300
    #else
    static let detailPosterWidth: CGFloat = 200
    #endif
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
                #elseif os(macOS)
                .modifier(HoverLift())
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
    #if os(macOS)
    /// The first card in sight, and how wide the row is, for the arrows.
    @State private var firstShown: Item.ID?
    @State private var width: CGFloat = 0
    #endif

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(title).font(.title3.weight(.semibold))
                Spacer()
                trailing()
                #if os(macOS)
                pageButtons
                #endif
            }
            .padding(.horizontal, Metrics.pagePadding)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Metrics.cardSpacing) {
                    ForEach(items) { item in
                        ItemCard(item: item, style: style)
                    }
                }
                #if os(macOS)
                .scrollTargetLayout()
                #endif
                .padding(.horizontal, Metrics.pagePadding)
            }
            .scrollClipDisabled()
            #if os(macOS)
            .scrollPosition(id: $firstShown, anchor: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            #endif
        }
        #if os(tvOS)
        .focusSection()
        #endif
    }

    #if os(macOS)
    /// A mouse's wheel doesn't scroll sideways, so rows that don't fit get
    /// arrows that move them a screenful at a time.
    private var perPage: Int {
        let card = (style == .poster ? Metrics.posterWidth : Metrics.wideWidth) + Metrics.cardSpacing
        return max(1, Int((width - Metrics.pagePadding * 2 + Metrics.cardSpacing) / card))
    }

    private var firstIndex: Int {
        items.firstIndex { $0.id == firstShown } ?? 0
    }

    @ViewBuilder
    private var pageButtons: some View {
        if items.count > perPage {
            HStack(spacing: 4) {
                Button { page(by: -1) } label: { Image(systemName: "chevron.left") }
                    .disabled(firstIndex == 0)
                    .help("Back")
                Button { page(by: 1) } label: { Image(systemName: "chevron.right") }
                    .disabled(firstIndex + perPage >= items.count)
                    .help("More")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .padding(.leading, 8)
        }
    }

    private func page(by direction: Int) {
        let target = min(max(0, firstIndex + direction * perPage), max(0, items.count - perPage))
        withAnimation(.easeInOut(duration: 0.35)) {
            firstShown = items[target].id
        }
    }
    #endif
}

#if os(macOS)
/// Lifts a card a little under the mouse pointer.
struct HoverLift: ViewModifier {
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .scaleEffect(hovering ? 1.04 : 1)
            .shadow(color: .black.opacity(hovering ? 0.45 : 0), radius: 10, y: 4)
            .animation(.easeOut(duration: 0.15), value: hovering)
            .onHover { hovering = $0 }
    }
}
#endif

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
