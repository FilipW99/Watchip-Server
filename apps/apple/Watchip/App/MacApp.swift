#if os(macOS)
import AppKit
import SwiftUI
import WatchipKit

/// Owns the app's model, keeps the app dark like the other Watchip apps,
/// and saves where a video was stopped before the app quits.
final class MacAppDelegate: NSObject, NSApplicationDelegate {
    let app = AppModel()

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSApp.appearance = NSAppearance(named: .darkAqua)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let playback = app.playback else { return .terminateNow }
        Task {
            await playback.finish()
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

/// The menu bar: a Playback menu while a video is open, and switching
/// servers next to Settings.
struct WatchipCommands: Commands {
    let app: AppModel

    var body: some Commands {
        CommandGroup(before: .systemServices) {
            SwitchServerButton(app: app)
        }
        CommandMenu("Playback") {
            PlaybackMenu(app: app)
        }
    }
}

private struct SwitchServerButton: View {
    let app: AppModel

    var body: some View {
        Button("Switch server…") { app.showServers() }
            .disabled(app.session == nil)
    }
}

/// The Playback menu. Space, the arrow keys, F and Esc also work in the
/// player itself (see PlaybackCoordinator+Mac).
private struct PlaybackMenu: View {
    let app: AppModel

    var body: some View {
        let state = app.playback?.menuState
        let ready = state?.ready == true
        Button(state?.playing == true ? "Pause" : "Play") { state?.togglePlay() }
            .disabled(!ready)
        Button("Back 10 seconds") { state?.seek(by: -10) }
            .keyboardShortcut(.leftArrow, modifiers: .command)
            .disabled(!ready)
        Button("Forward 10 seconds") { state?.seek(by: 10) }
            .keyboardShortcut(.rightArrow, modifiers: .command)
            .disabled(!ready)
        Divider()
        Button("Back to the beginning") { state?.toStart() }
            .keyboardShortcut(.leftArrow, modifiers: [.command, .shift])
            .disabled(!ready)
        Button(state?.toEndTitle ?? "Skip to the end") { state?.toEnd() }
            .keyboardShortcut(.rightArrow, modifiers: [.command, .shift])
            .disabled(!ready)
        Divider()
        if let state, ready {
            Menu("Subtitles") { SubtitleMenuItems(state: state) }
            if state.audio.count > 1 {
                Menu("Audio") { AudioMenuItems(state: state) }
            }
        } else {
            Menu("Subtitles") {}
                .disabled(true)
        }
        Divider()
        Button(state?.fullScreen == true ? "Exit full screen" : "Full screen") { state?.toggleFullScreen() }
            .disabled(state == nil || app.playerHidden)
        Button("Close player") { state?.close() }
            .disabled(state == nil)
    }
}

/// Settings (⌘,): the server, the account and signing in a TV.
struct MacSettingsView: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        Group {
            if let session = app.session {
                NavigationStack {
                    SettingsView(session: session)
                }
                .environment(\.watchip, session.client)
            } else {
                ContentUnavailableView(
                    "Not signed in",
                    systemImage: "person.crop.circle.badge.questionmark",
                    description: Text("Choose a server and sign in, and its settings show up here.")
                )
            }
        }
        .frame(width: 520, height: 520)
    }
}
#endif
