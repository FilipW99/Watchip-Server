#if os(macOS)
import SwiftUI
import WatchipKit

/// What the player's top bar and the menu bar's Playback menu show, and
/// what their buttons do. The player keeps it up to date.
@Observable
final class PlayerMenuState {
    struct Choice: Identifiable, Hashable {
        let id: String
        let label: String
    }

    struct AudioChoice: Identifiable, Hashable {
        let id: Int
        let label: String
    }

    @ObservationIgnored weak var playback: PlaybackCoordinator?

    /// A stream is playing (or paused): the buttons work.
    var ready = false
    var playing = false
    var fullScreen = false
    var title = ""
    /// "Show · S1 · E2" for episodes.
    var detail: String?
    var subtitles: [Choice] = []
    /// The track shown, or nil for Off.
    var selectedSubtitle: String?
    /// A text track is shown, so its timing can be changed.
    var canTime = false
    var audio: [AudioChoice] = []
    var selectedAudio: Int?
    var toEndTitle = "Skip to the end"

    func close() { playback?.close() }
    func togglePlay() { playback?.togglePlayPause() }
    func seek(by seconds: Double) { playback?.seek(by: seconds) }
    func toStart() { playback?.toStart() }
    func toEnd() { playback?.toEnd() }
    func toggleFullScreen() { playback?.toggleFullScreen() }
    func showTiming() { playback?.showTimingPanel() }
    func findOnline() { playback?.showOnlineSearch() }

    func chooseSubtitle(_ id: String?) {
        guard let playback, id != selectedSubtitle else { return }
        let track = id.flatMap { id in playback.play?.subtitles.first { $0.id == id } }
        playback.chooseSubtitle(track)
    }

    func chooseAudio(_ index: Int) {
        playback?.chooseAudio(index)
    }
}

extension PlaybackCoordinator {
    /// Copies what the menus show from the session.
    func updateMenuState() {
        let state = menuState
        state.playback = self
        state.ready = play != nil
        state.title = item.title
        state.detail = item.kind == .episode
            ? [item.showTitle, Format.episodeCode(item)].compactMap { $0 }.joined(separator: " · ")
            : nil
        state.toEndTitle = toEndTitle
        if windowTitle != nil {
            container.window?.title = item.title
        }
        guard let play else {
            state.subtitles = []
            state.audio = []
            state.canTime = false
            return
        }
        state.subtitles = play.subtitles.enumerated().compactMap { number, track in
            track.format == .unknown ? nil : PlayerMenuState.Choice(id: track.id, label: Format.subtitleLabel(track, number: number + 1))
        }
        state.selectedSubtitle = subtitleID
        state.canTime = currentTrack != nil
        state.audio = play.audioStreams.enumerated().map { number, stream in
            PlayerMenuState.AudioChoice(id: stream.index, label: Format.audioLabel(stream, number: number + 1))
        }
        state.selectedAudio = play.selectedAudio
    }
}

/// The Subtitles menu: Off, each track, Timing… and Find online…, in the
/// player's top bar and the menu bar.
struct SubtitleMenuItems: View {
    let state: PlayerMenuState

    var body: some View {
        Picker("Subtitles", selection: Binding(
            get: { state.selectedSubtitle ?? "" },
            set: { state.chooseSubtitle($0.isEmpty ? nil : $0) }
        )) {
            Text("Off").tag("")
            ForEach(state.subtitles) { choice in
                Text(choice.label).tag(choice.id)
            }
        }
        .pickerStyle(.inline)
        .labelsHidden()
        Divider()
        Button("Timing…", action: state.showTiming)
            .disabled(!state.canTime)
        Button("Find online…", action: state.findOnline)
    }
}

/// The Audio menu: one entry for each audio track.
struct AudioMenuItems: View {
    let state: PlayerMenuState

    var body: some View {
        Picker("Audio", selection: Binding(
            get: { state.selectedAudio ?? -1 },
            set: { state.chooseAudio($0) }
        )) {
            ForEach(state.audio) { choice in
                Text(choice.label).tag(choice.id)
            }
        }
        .pickerStyle(.inline)
        .labelsHidden()
    }
}

/// Across the top of the video while the controls show: back, the title,
/// and the buttons the system player has no place for. AVKit's own
/// controls (play, the timeline, volume, picture in picture) float at
/// the bottom.
struct PlayerTopBar: View {
    let state: PlayerMenuState

    var body: some View {
        HStack(spacing: 6) {
            Button(action: state.close) {
                Label("Back", systemImage: "chevron.backward")
            }
            .help("Back (Esc)")
            VStack(alignment: .leading, spacing: 2) {
                Text(state.title)
                    .font(.headline)
                    .lineLimit(1)
                if let detail = state.detail, !detail.isEmpty {
                    Text(detail)
                        .font(.subheadline)
                        .foregroundStyle(.white.opacity(0.7))
                        .lineLimit(1)
                }
            }
            .padding(.leading, 6)
            Spacer(minLength: 24)
            if state.ready {
                Button(action: state.toStart) {
                    Label("Back to the beginning", systemImage: "backward.end.fill")
                }
                .help("Back to the beginning")
                Button(action: state.toEnd) {
                    Label(state.toEndTitle, systemImage: "forward.end.fill")
                }
                .help(state.toEndTitle)
                Menu {
                    SubtitleMenuItems(state: state)
                } label: {
                    Label("Subtitles", systemImage: "captions.bubble")
                }
                .help("Subtitles")
                if state.audio.count > 1 {
                    Menu {
                        AudioMenuItems(state: state)
                    } label: {
                        Label("Audio", systemImage: "speaker.wave.2")
                    }
                    .help("Audio")
                }
            }
            Button(action: state.toggleFullScreen) {
                Label(
                    state.fullScreen ? "Exit full screen" : "Full screen",
                    systemImage: state.fullScreen
                        ? "arrow.down.right.and.arrow.up.left"
                        : "arrow.up.left.and.arrow.down.right"
                )
            }
            .help(state.fullScreen ? "Exit full screen (F)" : "Full screen (F)")
        }
        // Icons on screen, names for VoiceOver.
        .labelStyle(.iconOnly)
        .buttonStyle(PlayerIconButtonStyle())
        .menuStyle(.button)
        .menuIndicator(.hidden)
        .foregroundStyle(.white)
        .padding(.horizontal, 16)
        // In a window, clear of the title bar's buttons.
        .padding(.top, state.fullScreen ? 12 : 30)
        .padding(.bottom, 40)
        .background {
            LinearGradient(colors: [.black.opacity(0.75), .black.opacity(0)], startPoint: .top, endPoint: .bottom)
                .allowsHitTesting(false)
        }
        .environment(\.colorScheme, .dark)
    }
}

/// Round, see-through icon buttons over the video.
private struct PlayerIconButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        PlayerIconButton(configuration: configuration)
    }
}

private struct PlayerIconButton: View {
    let configuration: ButtonStyleConfiguration
    @State private var hovering = false

    var body: some View {
        configuration.label
            .font(.system(size: 15, weight: .semibold))
            .frame(width: 34, height: 34)
            .background(Circle().fill(.white.opacity(configuration.isPressed ? 0.3 : hovering ? 0.18 : 0)))
            .contentShape(Circle())
            .onHover { hovering = $0 }
    }
}
#endif
