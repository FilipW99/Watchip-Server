import AVKit
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import WatchipKit

/// Subtitles and audio: drawing the chosen text track, the menus, moving a
/// track's timing, and finding subtitles online.
extension PlaybackCoordinator {
    // MARK: Showing a track

    func showSubtitles(_ track: SubtitleTrack?) {
        subtitleTask?.cancel()
        cues = CueIndex([])
        shownCues = []
        subtitleView.show([])
        timing = track?.timing
        subtitleTools.description = Format.timing(timing)
        subtitleTools.message = nil
        guard let track, let path = track.webVTTPath else { return }
        subtitleTask = Task { [weak self] in await self?.fetchSubtitles(path) }
        syncAutomatically(track)
    }

    /// Fetches a track, again and again while the server is still reading
    /// it out of the video (it starts where the viewer is).
    private func fetchSubtitles(_ path: String) async {
        let waits: [Duration] = [.milliseconds(500), .seconds(1), .seconds(2), .seconds(3)]
        var polls = 0
        var failures = 0
        while !Task.isCancelled {
            do {
                let (text, complete) = try await client.subtitleText(path: path, at: pendingSeek ?? position)
                guard !Task.isCancelled else { return }
                cues = CueIndex(WebVTT.parse(text))
                shownCues = []
                failures = 0
                if complete { return }
                try await Task.sleep(for: waits[min(polls, waits.count - 1)])
                polls += 1
            } catch is CancellationError {
                return
            } catch {
                failures += 1
                if failures >= 3 { return }
                try? await Task.sleep(for: .seconds(2 * failures))
            }
        }
    }

    func chooseSubtitle(_ track: SubtitleTrack?) {
        guard let play else { return }
        let client = client
        let language = SubtitleTrack.preference(for: track)
        Task { try? await client.setSubtitleLanguage(language) }
        let current = play.subtitles.first { $0.id == subtitleID }
        subtitleRequest = track?.id ?? "none"
        if current?.format == .image || track?.format == .image {
            // Burned-in subtitles need a new conversion.
            restart(at: position)
            return
        }
        subtitleID = track?.id
        showSubtitles(track)
        updateMenus()
    }

    func chooseAudio(_ index: Int) {
        guard let play, play.selectedAudio != index else { return }
        audioStream = index
        subtitleRequest = subtitleID ?? "none"
        restart(at: position)
    }

    /// The text track being drawn, as the session lists it now.
    var currentTrack: SubtitleTrack? {
        guard let subtitleID else { return nil }
        return play?.subtitles.first { $0.id == subtitleID && $0.format == .text }
    }

    /// Keeps a track's timing, for showing it again after switching.
    private func remember(_ timing: SubtitleTiming?, for trackID: String) {
        guard let index = play?.subtitles.firstIndex(where: { $0.id == trackID }) else { return }
        play?.subtitles[index].timing = timing
    }

    // MARK: Timing

    /// A subtitle file shown for the first time is synced to the speech by
    /// the server, which leaves it alone when it already matches.
    private func syncAutomatically(_ track: SubtitleTrack) {
        guard let play, track.format == .text, track.external, track.timing == nil,
              !autoSynced.contains(track.id) else { return }
        autoSynced.insert(track.id)
        let client = client
        let itemID = item.id
        let sessionID = play.sessionId
        let audio = play.selectedAudio
        Task { [weak self] in
            guard let result = try? await client.syncSubtitles(
                itemID: itemID, sessionID: sessionID, track: track.id, automatic: true, audioStream: audio
            ) else { return }
            self?.automaticSyncFinished(result, track: track)
        }
    }

    private func automaticSyncFinished(_ result: SubtitleSyncResult, track: SubtitleTrack) {
        guard !closed, let timing = result.timing else { return }
        // A change made in the player meanwhile wins.
        guard play?.subtitles.first(where: { $0.id == track.id })?.timing == nil else { return }
        remember(timing, for: track.id)
        guard subtitleID == track.id else { return }
        self.timing = timing
        subtitleTools.description = Format.timing(timing)
        redrawSubtitles()
        switch result.result {
        case .synced:
            let moved = Format.timing(timing).replacingOccurrences(of: "Shown ", with: "")
            noticeView.show("Subtitles synced to the speech (\(moved))", for: 4)
        case .unsure where !track.forced:
            noticeView.show("These subtitles don't match the speech. They may be for another episode or version.", for: 8)
        default:
            break
        }
    }

    /// Moves the subtitles `delta` seconds later (earlier when negative).
    func shiftSubtitles(by delta: Double) {
        let current = timing ?? SubtitleTiming(offset: 0, speed: 1)
        let offset = ((current.offset + delta) * 1000).rounded() / 1000
        setTiming(SubtitleTiming(offset: offset, speed: current.speed, manual: true, sync: current.sync))
    }

    func resetSubtitleTiming() {
        setTiming(SubtitleTiming(offset: 0, speed: 1, manual: true, sync: timing?.sync))
    }

    private func setTiming(_ new: SubtitleTiming) {
        guard let track = currentTrack, let play else { return }
        timing = new
        redrawSubtitles()
        remember(new, for: track.id)
        subtitleTools.description = Format.timing(new)
        subtitleTools.message = nil
        // Saved for everyone watching this file, once the presses stop.
        timingSave?.cancel()
        let client = client
        let itemID = item.id
        let sessionID = play.sessionId
        timingSave = Task {
            try? await Task.sleep(for: .milliseconds(800))
            guard !Task.isCancelled else { return }
            _ = try? await client.setSubtitleTiming(
                itemID: itemID, sessionID: sessionID, track: track.id, offset: new.offset, speed: new.speed
            )
        }
    }

    /// Asks the server to listen to the audio and move the track to match.
    func syncSubtitlesToSpeech() {
        guard let track = currentTrack, let play else { return }
        timingSave?.cancel()
        subtitleTools.busy = true
        subtitleTools.message = "Listening to the audio. This can take a minute."
        let client = client
        let itemID = item.id
        Task { [weak self] in
            do {
                let result = try await client.syncSubtitles(
                    itemID: itemID, sessionID: play.sessionId, track: track.id, automatic: false, audioStream: play.selectedAudio
                )
                self?.syncFinished(result, trackID: track.id)
            } catch {
                self?.subtitleTools.busy = false
                self?.subtitleTools.message = (error as? WatchipError)?.message ?? error.localizedDescription
            }
        }
    }

    private func syncFinished(_ result: SubtitleSyncResult, trackID: String) {
        subtitleTools.busy = false
        if let timing = result.timing {
            remember(timing, for: trackID)
            if subtitleID == trackID {
                self.timing = timing
                redrawSubtitles()
                subtitleTools.description = Format.timing(timing)
            }
        }
        switch result.result {
        case .synced:
            subtitleTools.message = "Synced to the speech: \(Format.timing(result.timing).lowercased())."
        case .inSync:
            subtitleTools.message = "These subtitles already match the speech."
        default:
            subtitleTools.message = "These subtitles don't clearly match the speech, so the timing wasn't changed. They may be for another version of the video."
        }
    }

    /// The timing panel: shown over the top of the video, so the
    /// subtitles stay in sight while they move.
    func showTimingPanel() {
        guard currentTrack != nil else { return }
        subtitleTools.trackName = play.flatMap { play in
            play.subtitles.firstIndex { $0.id == subtitleID }.map { Format.subtitleLabel(play.subtitles[$0], number: $0 + 1) }
        }
        subtitleTools.description = Format.timing(timing)
        subtitleTools.message = nil
        let panel = SubtitleTimingPanel(
            tools: subtitleTools,
            shift: { [weak self] delta in self?.shiftSubtitles(by: delta) },
            reset: { [weak self] in self?.resetSubtitleTiming() },
            sync: { [weak self] in self?.syncSubtitlesToSpeech() },
            done: { [weak self] in self?.closeTimingPanel() }
        )
        #if os(macOS)
        showTimingPanel(panel)
        #else
        let hosting = UIHostingController(rootView: panel)
        hosting.modalPresentationStyle = .overFullScreen
        hosting.view.backgroundColor = .clear
        presentOverPlayer(hosting)
        #endif
    }

    #if !os(macOS)
    func closeTimingPanel() {
        controller.presentedViewController?.dismiss(animated: true) { [weak self] in
            self?.redrawSubtitles()
        }
    }

    /// Closes the online search.
    func closeSheet() {
        controller.presentedViewController?.dismiss(animated: true)
    }
    #endif

    // MARK: Online

    func showOnlineSearch() {
        guard let play else { return }
        let view = OnlineSubtitlesView(
            client: client,
            itemID: item.id,
            fileID: play.file.id,
            sessionID: play.sessionId,
            downloaded: { [weak self] result in self?.downloaded(result) },
            close: { [weak self] in self?.closeSheet() }
        )
        #if os(macOS)
        presentSheet(view)
        #else
        let hosting = UIHostingController(rootView: view)
        #if os(tvOS)
        hosting.modalPresentationStyle = .fullScreen
        #else
        hosting.modalPresentationStyle = .pageSheet
        #endif
        presentOverPlayer(hosting)
        #endif
    }

    /// A subtitle was downloaded into this session: show it.
    private func downloaded(_ result: SubtitleDownload) {
        closeSheet()
        guard let subtitles = result.subtitles else { return }
        play?.subtitles = subtitles
        let track = result.trackId.flatMap { id in subtitles.first { $0.id == id } }
        if let track {
            chooseSubtitle(track)
        } else {
            updateMenus()
        }
    }

    // MARK: Menus

    #if !os(macOS)
    private func menuItems() -> [UIMenuElement] {
        guard let play else { return [] }
        var subtitleActions: [UIMenuElement] = [
            UIAction(title: "Off", state: subtitleID == nil ? .on : .off) { [weak self] _ in
                self?.chooseSubtitle(nil)
            },
        ]
        for (number, track) in play.subtitles.enumerated() where track.format != .unknown {
            subtitleActions.append(UIAction(
                title: Format.subtitleLabel(track, number: number + 1),
                state: track.id == subtitleID ? .on : .off
            ) { [weak self] _ in
                self?.chooseSubtitle(track)
            })
        }
        var tools: [UIMenuElement] = []
        if currentTrack != nil {
            tools.append(UIAction(title: "Timing…", image: UIImage(systemName: "clock.arrow.2.circlepath")) { [weak self] _ in
                self?.showTimingPanel()
            })
        }
        tools.append(UIAction(title: "Find online…", image: UIImage(systemName: "magnifyingglass")) { [weak self] _ in
            self?.showOnlineSearch()
        })
        subtitleActions.append(UIMenu(title: "", options: .displayInline, children: tools))

        var menus: [UIMenuElement] = [
            UIMenu(title: "Subtitles", image: UIImage(systemName: "captions.bubble"), children: subtitleActions),
        ]
        if play.audioStreams.count > 1 {
            let audioActions = play.audioStreams.enumerated().map { number, stream in
                UIAction(
                    title: Format.audioLabel(stream, number: number + 1),
                    state: stream.index == play.selectedAudio ? .on : .off
                ) { [weak self] _ in
                    self?.chooseAudio(stream.index)
                }
            }
            menus.append(UIMenu(title: "Audio", image: UIImage(systemName: "speaker.wave.2"), children: audioActions))
        }
        return menus
    }
    #endif

    func updateMenus() {
        #if os(tvOS)
        controller.transportBarCustomMenuItems = startAndEndActions() + menuItems()
        #elseif os(macOS)
        updateMenuState()
        #else
        let items = menuItems()
        menuButton.menu = UIMenu(children: items.map { element in
            guard let menu = element as? UIMenu else { return element }
            return UIMenu(title: menu.title, options: .displayInline, children: menu.children)
        })
        menuButton.isHidden = items.isEmpty
        updateStartAndEndButtons()
        #endif
    }

    #if os(iOS)
    /// iOS's player has no place for extra menus, so subtitles and audio
    /// get a button of their own that comes and goes with a tap, like the
    /// player's controls (and Back to the beginning and Skip to the end
    /// with it).
    func addMenuButton() {
        var configuration = UIButton.Configuration.filled()
        configuration.image = UIImage(systemName: "captions.bubble")
        configuration.title = "Subtitles & audio"
        configuration.imagePadding = 6
        configuration.cornerStyle = .capsule
        configuration.baseBackgroundColor = UIColor.black.withAlphaComponent(0.55)
        configuration.baseForegroundColor = .white
        configuration.buttonSize = .small
        menuButton.configuration = configuration
        menuButton.showsMenuAsPrimaryAction = true
        menuButton.translatesAutoresizingMaskIntoConstraints = false
        menuButton.isHidden = true
        controller.view.addSubview(menuButton)
        NSLayoutConstraint.activate([
            menuButton.centerXAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.centerXAnchor),
            menuButton.topAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.topAnchor, constant: 12),
        ])
        let tap = UITapGestureRecognizer(target: self, action: #selector(playerTapped))
        tap.cancelsTouchesInView = false
        tap.delegate = self
        controller.view.addGestureRecognizer(tap)
        showMenuButton()
    }

    @objc private func playerTapped() {
        // Someone is watching: autoplay starts counting again.
        autoplayed = 0
        if menuButton.alpha > 0 {
            setMenuButtonVisible(false)
        } else {
            showMenuButton()
        }
    }

    func showMenuButton() {
        setMenuButtonVisible(true)
        hideMenuButton?.cancel()
        hideMenuButton = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            guard let self, !Task.isCancelled, self.player.timeControlStatus == .playing else { return }
            self.setMenuButtonVisible(false)
        }
    }

    private func setMenuButtonVisible(_ visible: Bool) {
        UIView.animate(withDuration: 0.25) {
            for button in [self.menuButton, self.startButton, self.endButton] {
                button.alpha = visible ? 1 : 0
            }
        }
    }
    #endif
}

#if os(iOS)
extension PlaybackCoordinator: UIGestureRecognizerDelegate {
    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer,
        shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
    ) -> Bool {
        true
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        // Taps on the buttons or the Up next card are theirs.
        guard let view = touch.view else { return true }
        return ![menuButton, startButton, endButton, skipButton, upNextCard].contains { view.isDescendant(of: $0) }
    }
}
#endif
