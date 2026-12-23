import AVFoundation
import SwiftUI
import WatchipKit

@main
struct WatchipApp: App {
    @State private var app = AppModel()

    init() {
        // Artwork is cached for a year by the server; keep plenty of it.
        URLCache.shared = URLCache(memoryCapacity: 64 << 20, diskCapacity: 512 << 20)
        // Play sound even with the ring/silent switch on silent.
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(app)
                .tint(.watchipAccent)
                .preferredColorScheme(.dark)
        }
    }
}

extension Color {
    /// The web client's accent colour.
    static let watchipAccent = Color(red: 0x2e / 255, green: 0xd3 / 255, blue: 0xb7 / 255)
}

struct RootView: View {
    @Environment(AppModel.self) private var app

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
