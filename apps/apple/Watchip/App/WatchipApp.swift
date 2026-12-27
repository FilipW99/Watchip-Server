import AVFoundation
import SwiftUI
import WatchipKit

@main
struct WatchipApp: App {
    #if os(macOS)
    // The Mac app delegate owns the model, so it can save progress when
    // the app quits.
    @NSApplicationDelegateAdaptor(MacAppDelegate.self) private var delegate
    private var app: AppModel { delegate.app }
    #else
    @State private var app = AppModel()
    #endif

    init() {
        // Artwork is cached for a year by the server; keep plenty of it.
        URLCache.shared = URLCache(memoryCapacity: 64 << 20, diskCapacity: 512 << 20)
        #if !os(macOS)
        // Play sound even with the ring/silent switch on silent.
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
        #endif
    }

    var body: some Scene {
        #if os(macOS)
        // One window: the player plays in it, and the app quits when it
        // closes.
        Window("Watchip", id: "main") {
            RootView()
                .environment(app)
                .tint(.watchipAccent)
                .preferredColorScheme(.dark)
                .frame(minWidth: 760, minHeight: 480)
        }
        .defaultSize(width: 1200, height: 780)
        .commands { WatchipCommands(app: app) }
        Settings {
            MacSettingsView()
                .environment(app)
                .tint(.watchipAccent)
                .preferredColorScheme(.dark)
        }
        #else
        WindowGroup {
            RootView()
                .environment(app)
                .tint(.watchipAccent)
                .preferredColorScheme(.dark)
        }
        #endif
    }
}

extension Color {
    /// The web client's accent colour.
    static let watchipAccent = Color(red: 0x2e / 255, green: 0xd3 / 255, blue: 0xb7 / 255)
}

struct RootView: View {
    @Environment(AppModel.self) private var app

    #if os(macOS)
    private var playerShown: Bool { app.playback != nil && !app.playerHidden }
    #endif

    var body: some View {
        Group {
            switch app.screen {
            case .starting(let message):
                VStack(spacing: 16) {
                    ProgressView()
                    if let message {
                        Text(message).foregroundStyle(.secondary)
                    }
                }
            case .servers:
                ServerPickerView()
            case .signIn(let server, let base):
                SignInView(server: server, base: base)
            case .unreachable(let server, let message):
                UnreachableView(server: server, message: message)
            case .ready(let session):
                MainView(session: session)
                    .environment(\.watchip, session.client)
                    .id(session.id + (session.user.username))
            }
        }
        #if os(macOS)
        // The player covers the whole window while it's open (the pages
        // under it are out of reach, VoiceOver included), and steps aside
        // for picture in picture.
        .accessibilityHidden(playerShown)
        .overlay {
            if let playback = app.playback {
                PlayerScreen(playback: playback)
                    .ignoresSafeArea()
                    .opacity(app.playerHidden ? 0 : 1)
                    .allowsHitTesting(!app.playerHidden)
            }
        }
        .toolbar(playerShown ? .hidden : .automatic, for: .windowToolbar)
        #endif
        .task { await app.start() }
        // watchip://item/12 and watchip://play/12, from the Top Shelf.
        .onOpenURL { url in
            Task { await app.openLink(url) }
        }
    }
}

/// A saved server that didn't answer at any of its addresses.
struct UnreachableView: View {
    @Environment(AppModel.self) private var app
    let server: SavedServer
    let message: String

    var body: some View {
        ContentUnavailableView {
            Label(server.name, systemImage: "wifi.exclamationmark")
        } description: {
            Text(message)
        } actions: {
            Button("Try again") {
                Task { await app.open(server) }
            }
            .buttonStyle(.borderedProminent)
            Button("Choose another server") {
                app.showServers()
            }
        }
    }
}

// MARK: - Environment

nonisolated private struct ClientKey: EnvironmentKey {
    static let defaultValue = WatchipClient(baseURL: URL(string: "http://localhost:8460")!)
}

extension EnvironmentValues {
    /// The signed-in server.
    var watchip: WatchipClient {
        get { self[ClientKey.self] }
        set { self[ClientKey.self] = newValue }
    }
}
