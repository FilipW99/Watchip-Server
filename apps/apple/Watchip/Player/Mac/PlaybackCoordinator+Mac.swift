#if os(macOS)
import AVKit
import AppKit
import MediaPlayer
import SwiftUI
import WatchipKit

/// The player on a Mac: AVKit's player view fills the app's window (the
/// browsing screens stay underneath), with AVKit's floating controls at
/// the bottom and a bar of Watchip's own buttons at the top that comes
/// and goes with them. The keyboard works as in other Mac video players:
/// space plays and pauses, the arrow keys jump 10 seconds, F goes full
/// screen and Esc leaves full screen, then the player.
extension PlaybackCoordinator {
    // MARK: Showing and closing

    func setUpPlayerView() {
        menuState.playback = self
        playerView.player = player
        playerView.controlsStyle = .floating
        // Full screen is the window's, so the top bar and the Up next
        // card come along.
        playerView.showsFullScreenToggleButton = false
        playerView.allowsPictureInPicturePlayback = true
        playerView.allowsVideoFrameAnalysis = false
        playerView.pictureInPictureDelegate = self
        playerView.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(playerView)
        pin(playerView, to: container)
        if let overlay = playerView.contentOverlayView {
            for view in [subtitleView, noticeView] as [NSView] {
                view.frame = overlay.bounds
                view.autoresizingMask = [.width, .height]
                overlay.addSubview(view)
            }
        }
        addUpNextCard()
        addSkipButton()
        addTopBar()
        container.onWindowChange = { [weak self] window in self?.moved(to: window) }
        if let window = container.window { moved(to: window) }
        watchEvents()
        setUpRemoteCommands()
        showControls()
    }

    func tearDownPlayerView() {
        if let eventMonitor { NSEvent.removeMonitor(eventMonitor) }
        eventMonitor = nil
        hideControlsTask?.cancel()
        closeSheet()
        timingPanel?.removeFromSuperview()
        timingPanel = nil
        for cleanup in cleanups { cleanup() }
        cleanups = []
        let nowPlaying = MPNowPlayingInfoCenter.default()
        nowPlaying.nowPlayingInfo = nil
        nowPlaying.playbackState = .stopped
        container.onWindowChange = nil
        setWindowButtonsShown(true, animated: false)
        if let window = container.window {
            if let windowTitle { window.title = windowTitle }
            // Full screen was for the video.
            if window.styleMask.contains(.fullScreen) { window.toggleFullScreen(nil) }
        }
        NSCursor.setHiddenUntilMouseMoves(false)
        playerView.player = nil
        menuState.ready = false
    }

    /// Closes the player and waits a moment for the last progress report
    /// to reach the server, for quitting the app.
    func finish() async {
        close()
        let pending = [reportTask, stopTask].compactMap { $0 }
        await withTaskGroup(of: Void.self) { group in
            group.addTask {
                for task in pending { await task.value }
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(2))
            }
            await group.next()
            group.cancelAll()
        }
    }

    private func moved(to window: NSWindow?) {
        guard let window, !closed else { return }
        window.acceptsMouseMovedEvents = true
        window.makeFirstResponder(playerView)
        if windowTitle == nil { windowTitle = window.title }
        window.title = item.title
        menuState.fullScreen = window.styleMask.contains(.fullScreen)
        let center = NotificationCenter.default
        for name in [NSWindow.didEnterFullScreenNotification, NSWindow.didExitFullScreenNotification] {
            let observer = center.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.menuState.fullScreen = window.styleMask.contains(.fullScreen)
                }
            }
            cleanups.append { center.removeObserver(observer) }
        }
    }

    func showFailure(_ message: String) {
        guard let window = container.window else {
            close()
            return
        }
        closeSheet()
        let alert = NSAlert()
        alert.messageText = "Can't play \(item.title)"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.beginSheetModal(for: window) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
    }

    // MARK: Buttons over the video

    private func pin(_ view: NSView, to parent: NSView) {
        NSLayoutConstraint.activate([
            view.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            view.topAnchor.constraint(equalTo: parent.topAnchor),
            view.bottomAnchor.constraint(equalTo: parent.bottomAnchor),
        ])
    }

    private func addTopBar() {
        let bar = NSHostingView(rootView: PlayerTopBar(state: menuState))
        bar.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(bar)
        NSLayoutConstraint.activate([
            bar.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            bar.topAnchor.constraint(equalTo: container.topAnchor),
        ])
        topBar = bar
    }

    private func addSkipButton() {
        skipButton.isHidden = true
        skipButton.translatesAutoresizingMaskIntoConstraints = false
        skipButton.onPress = { [weak self] in self?.skipCurrent() }
        container.addSubview(skipButton)
        NSLayoutConstraint.activate([
            skipButton.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -24),
            // Where the Up next card goes, above the floating controls.
            skipButton.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -100),
        ])
    }

    /// Shows the Skip intro button for `marker`, or hides it.
    func showSkipButton(_ marker: Marker?) {
        guard let marker else {
            if !skipButton.isHidden { skipButton.isHidden = true }
            return
        }
        if skipButton.model.title != marker.skipTitle {
            skipButton.model.title = marker.skipTitle
        }
        if skipButton.isHidden {
            skipButton.fadeIn()
        }
    }

    /// Shows the top bar, and hides it again after a few seconds of
    /// playing without the mouse moving, like AVKit's controls.
    func showControls() {
        guard !closed else { return }
        if !controlsShown, timingPanel == nil {
            controlsShown = true
            topBar?.fadeIn(duration: 0.15)
            setWindowButtonsShown(true)
        }
        scheduleHidingControls()
    }

    func scheduleHidingControls() {
        hideControlsTask?.cancel()
        hideControlsTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(3))
            guard let self, !Task.isCancelled else { return }
            self.hideControlsIfIdle()
        }
    }

    private func hideControlsIfIdle() {
        guard controlsShown, player.timeControlStatus == .playing, !menuOpen, sheet == nil else { return }
        controlsShown = false
        topBar?.fadeOut(duration: 0.4)
        setWindowButtonsShown(false)
        // The pointer goes too, if it's over the video.
        if let window = container.window, window.isKeyWindow {
            let point = container.convert(window.mouseLocationOutsideOfEventStream, from: nil)
            if container.bounds.contains(point) {
                NSCursor.setHiddenUntilMouseMoves(true)
            }
        }
    }

    /// The window's close, minimise and zoom buttons come and go with the
    /// controls, as in QuickTime Player. (The window's toolbar is hidden
    /// while the player is open, and the title bar's buttons with it.)
    private func setWindowButtonsShown(_ shown: Bool, animated: Bool = true) {
        guard let window = container.window else { return }
        for type in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            guard let button = window.standardWindowButton(type) else { continue }
            button.isHidden = false
            if animated {
                NSAnimationContext.runAnimationGroup({ context in
                    context.duration = shown ? 0.15 : 0.4
                    button.animator().alphaValue = shown ? 1 : 0
                }, completionHandler: nil)
            } else {
                button.alphaValue = shown ? 1 : 0
            }
        }
    }

    // MARK: Keyboard and mouse

    /// Watches the app's keyboard and mouse events while the player is
    /// open (before they reach the player view, which would use the arrow
    /// keys differently).
    private func watchEvents() {
        eventMonitor = NSEvent.addLocalMonitorForEvents(
            matching: [.keyDown, .mouseMoved, .leftMouseDown, .rightMouseDown, .scrollWheel]
        ) { [weak self] event in
            let handled = MainActor.assumeIsolated { self?.handle(event) ?? false }
            return handled ? nil : event
        }
        let center = NotificationCenter.default
        let began = center.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.menuOpen = true }
        }
        let ended = center.addObserver(forName: NSMenu.didEndTrackingNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.menuOpen = false
                self?.scheduleHidingControls()
            }
        }
        cleanups.append {
            center.removeObserver(began)
            center.removeObserver(ended)
        }
    }

    /// Returns true when the event was the player's.
    private func handle(_ event: NSEvent) -> Bool {
        guard !closed, !pictureInPicture, let window = container.window, event.window === window,
              window.attachedSheet == nil else { return false }
        switch event.type {
        case .keyDown:
            return handleKey(event, in: window)
        case .leftMouseDown, .rightMouseDown:
            // Someone is watching: autoplay starts counting again.
            autoplayed = 0
            showControls()
            return false
        default:
            showControls()
            return false
        }
    }

    private func handleKey(_ event: NSEvent, in window: NSWindow) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option])
        guard modifiers.isEmpty, !(window.firstResponder is NSText) else { return false }
        if timingPanel != nil {
            guard event.keyCode == KeyCode.escape else { return false }
            closeTimingPanel()
            return true
        }
        let longJump = event.modifierFlags.contains(.shift)
        switch event.keyCode {
        case KeyCode.space:
            togglePlayPause()
        case KeyCode.left:
            seek(by: longJump ? -30 : -10)
        case KeyCode.right:
            seek(by: longJump ? 30 : 10)
        case KeyCode.escape:
            if window.styleMask.contains(.fullScreen) {
                window.toggleFullScreen(nil)
            } else {
                close()
                return true
            }
        case KeyCode.returnKey, KeyCode.enter:
            // Takes the button at the bottom right, like OK on a remote.
            if !skipButton.isHidden {
                skipCurrent()
            } else if !upNextCard.isHidden {
                playNextNow()
            } else {
                return false
            }
        default:
            guard event.charactersIgnoringModifiers?.lowercased() == "f" else { return false }
            toggleFullScreen()
        }
        autoplayed = 0
        showControls()
        return true
    }

    private enum KeyCode {
        static let returnKey: UInt16 = 36
        static let space: UInt16 = 49
        static let escape: UInt16 = 53
        static let enter: UInt16 = 76
        static let left: UInt16 = 123
        static let right: UInt16 = 124
    }

    // MARK: Playing

    func togglePlayPause() {
        guard play != nil, !awaitingStart else { return }
        if player.timeControlStatus == .paused {
            // At the end of an episode, play means the next one, as on TVs.
            if upNextWaiting {
                playNextNow()
            } else {
                player.play()
            }
        } else {
            player.pause()
        }
    }

    func seek(by seconds: Double) {
        guard play != nil, !awaitingStart else { return }
        var target = max(0, position + seconds)
        if let duration { target = min(target, max(0, duration - 1)) }
        seek(to: target)
    }

    func seek(to seconds: Double) {
        guard play != nil, !awaitingStart else { return }
        player.seek(to: CMTime(seconds: seconds, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.redrawSubtitles()
                self?.updateNowPlaying()
            }
        }
    }

    func toggleFullScreen() {
        container.window?.toggleFullScreen(nil)
    }

    // MARK: Panels

    /// The subtitle timing panel, over the top of the video so the
    /// subtitles stay in sight while they move.
    func showTimingPanel(_ panel: SubtitleTimingPanel) {
        timingPanel?.removeFromSuperview()
        let view = NSHostingView(rootView: panel.environment(\.colorScheme, .dark))
        view.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(view)
        NSLayoutConstraint.activate([
            view.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            view.topAnchor.constraint(equalTo: container.topAnchor),
            view.widthAnchor.constraint(lessThanOrEqualTo: container.widthAnchor),
        ])
        timingPanel = view
        controlsShown = false
        topBar?.fadeOut(duration: 0.15)
    }

    func closeTimingPanel() {
        timingPanel?.removeFromSuperview()
        timingPanel = nil
        redrawSubtitles()
        showControls()
    }

    /// Shows a SwiftUI view as a sheet on the window, such as the online
    /// subtitle search.
    func presentSheet<Content: View>(_ content: Content) {
        guard let window = container.window else { return }
        closeSheet()
        let controller = NSHostingController(rootView: content.frame(minWidth: 520, minHeight: 440))
        let sheet = NSWindow(contentViewController: controller)
        sheet.setContentSize(NSSize(width: 580, height: 600))
        self.sheet = sheet
        window.beginSheet(sheet)
    }

    func closeSheet() {
        guard let sheet else { return }
        self.sheet = nil
        sheet.sheetParent?.endSheet(sheet)
    }

    // MARK: Media keys and Now Playing

    /// The keyboard's play/pause and track keys, Control Center and
    /// headphones control the video while the player is open.
    func setUpRemoteCommands() {
        let center = MPRemoteCommandCenter.shared()
        func on(_ command: MPRemoteCommand, _ action: @escaping (PlaybackCoordinator) -> Void) {
            command.isEnabled = true
            let target = command.addTarget { [weak self] _ in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard let self, !self.closed else { return }
                        action(self)
                    }
                }
                return .success
            }
            cleanups.append { command.removeTarget(target) }
        }
        on(center.playCommand) { $0.player.play() }
        on(center.pauseCommand) { $0.player.pause() }
        on(center.togglePlayPauseCommand) { $0.togglePlayPause() }
        center.skipForwardCommand.preferredIntervals = [10]
        center.skipBackwardCommand.preferredIntervals = [10]
        on(center.skipForwardCommand) { $0.seek(by: 10) }
        on(center.skipBackwardCommand) { $0.seek(by: -10) }
        on(center.nextTrackCommand) { $0.toEnd() }
        on(center.previousTrackCommand) { $0.toStart() }

        let positionCommand = center.changePlaybackPositionCommand
        positionCommand.isEnabled = true
        let target = positionCommand.addTarget { [weak self] event in
            guard let seconds = (event as? MPChangePlaybackPositionCommandEvent)?.positionTime else { return .commandFailed }
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.seek(to: seconds) }
            }
            return .success
        }
        cleanups.append { positionCommand.removeTarget(target) }
    }

    /// What Control Center's Now Playing shows.
    func updateNowPlaying() {
        guard play != nil, !closed else { return }
        lastNowPlaying = Date()
        let playing = player.timeControlStatus != .paused
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: item.title,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.video.rawValue,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: position,
            MPNowPlayingInfoPropertyPlaybackRate: playing ? 1.0 : 0.0,
        ]
        if let duration {
            info[MPMediaItemPropertyPlaybackDuration] = duration
        }
        if item.kind == .episode, let show = item.showTitle {
            info[MPMediaItemPropertyArtist] = show
        }
        if item.kind == .episode, let code = Format.episodeCode(item) {
            info[MPMediaItemPropertyAlbumTitle] = code
        }
        let center = MPNowPlayingInfoCenter.default()
        center.nowPlayingInfo = info
        center.playbackState = playing ? .playing : .paused
    }
}

// MARK: - Picture in picture

/// The video can go to a small window above everything (AVKit's own
/// button in the controls); the app's window goes back to browsing until
/// the small window brings the video back. Closing the small window ends
/// playback.
extension PlaybackCoordinator: AVPlayerViewPictureInPictureDelegate {
    func playerViewWillStartPicture(inPicture playerView: AVPlayerView) {
        pictureInPicture = true
        restoringFromPictureInPicture = false
        updateUpNext()
        if let window = container.window, window.styleMask.contains(.fullScreen) {
            window.toggleFullScreen(nil)
        }
        app?.setPlayerHidden(true)
    }

    func playerView(_ playerView: AVPlayerView, failedToStartPictureInPictureWithError error: Error) {
        pictureInPicture = false
        app?.setPlayerHidden(false)
    }

    func playerView(
        _ playerView: AVPlayerView,
        restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void
    ) {
        restoringFromPictureInPicture = true
        app?.setPlayerHidden(false)
        NSApp.activate()
        container.window?.makeKeyAndOrderFront(nil)
        completionHandler(true)
    }

    func playerViewDidStopPicture(inPicture playerView: AVPlayerView) {
        pictureInPicture = false
        let restored = restoringFromPictureInPicture
        restoringFromPictureInPicture = false
        if restored {
            container.window?.makeFirstResponder(playerView)
            updateUpNext()
            showControls()
        } else {
            close()
        }
    }
}
#endif
