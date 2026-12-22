import AVKit
import UIKit
import WatchipKit

/// Plays one movie or episode (and the episodes after it) in the system
/// player, and keeps the server's session and the user's progress up to
/// date. Subtitles are drawn by the app from the server's WebVTT, like in
/// the web client, so they work for every file and stream.
final class PlaybackCoordinator: NSObject {
    private weak var app: AppModel?
    private let client: WatchipClient
    private let controller = AVPlayerViewController()
    private let player = AVPlayer()
    private let subtitleView = SubtitleLabel()

    private var item: Item
    private var detail: ItemDetail?
    private var play: PlayResponse?
    private let startPosition: Double

    // What the next play request asks for.
    private var forceTranscode = false
    private var audioStream: Int?
    /// A subtitle track id, "none", or nil to let the server decide.
    private var subtitleRequest: String?

    /// The text track being drawn.
    private var subtitleID: String?
    private var timing: SubtitleTiming?
    private var cues = CueIndex([])
    private var shownCues: [SubtitleCue] = []

    private var autoplayNext = true
    /// Episodes started by themselves in a row; stops at three.
    private var autoplayed = 0
    /// Where to seek once the new stream is ready, before playing.
    private var pendingSeek: Double?
    private var awaitingStart = false
    private var lastReported = -1.0
    private var lastReportTime = Date.distantPast
    private var presented = false
    private var closed = false

    private var loadTask: Task<Void, Never>?
    private var subtitleTask: Task<Void, Never>?
    private var timeObserver: Any?
    private var statusObservation: NSKeyValueObservation?
    private var rateObservation: NSKeyValueObservation?
    private var endObserver: NSObjectProtocol?
    private var watchdog: Timer?

    #if os(iOS)
    private let menuButton = UIButton(type: .system)
    private var hideMenuButton: Task<Void, Never>?
    #endif

    init(app: AppModel, client: WatchipClient, item: Item, position: Double) {
        self.app = app
        self.client = client
        self.item = item
        self.startPosition = position
        super.init()
    }

    // MARK: Showing and closing

    func present() {
        controller.player = player
        controller.delegate = self
        controller.modalPresentationStyle = .fullScreen
        #if os(iOS)
        // Picture in picture would need the player brought back when it
        // ends; left for later.
        controller.allowsPictureInPicturePlayback = false
        #endif
        controller.loadViewIfNeeded()
        if let overlay = controller.contentOverlayView {
            subtitleView.frame = overlay.bounds
            subtitleView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            overlay.addSubview(subtitleView)
        }
        #if os(iOS)
        addMenuButton()
        #endif
        updateMenus()
        observePlayer()

        guard let top = Self.topViewController() else {
            close()
            return
        }
        top.present(controller, animated: true)
        presented = true
        watchdog = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.checkStillShown() }
        }
        let item = item
        let position = startPosition
        loadTask = Task { [weak self] in
            await self?.loadPreferences()
            await self?.start(item, at: position)
        }
    }

    /// Ends playback: saves progress, stops the server's session and
    /// takes the player away if it's still showing.
    func close() {
        guard !closed else { return }
        report(force: true)
        closed = true
        player.pause()
        loadTask?.cancel()
        subtitleTask?.cancel()
        watchdog?.invalidate()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        statusObservation = nil
        rateObservation = nil
        if let endObserver { NotificationCenter.default.removeObserver(endObserver) }
        if let play { stopSession(play.sessionId) }
        if controller.presentingViewController != nil {
            controller.dismiss(animated: true)
        }
        player.replaceCurrentItem(with: nil)
        app?.playbackEnded()
    }

    /// Catches the player going away in a way the delegate didn't report.
    private func checkStillShown() {
        if presented, !closed, controller.presentingViewController == nil, controller.viewIfLoaded?.window == nil {
            close()
        }
    }

    static func topViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let windows = scenes.flatMap(\.windows)
        var top = (windows.first { $0.isKeyWindow } ?? windows.first)?.rootViewController
        while let presented = top?.presentedViewController {
            top = presented
        }
        return top
    }

    private func fail(_ message: String?) {
        guard !closed else { return }
        guard let message else {
            // Signed out: the app shows the sign-in screen.
            close()
            return
        }
        let alert = UIAlertController(title: "Can't play \(item.title)", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { [weak self] _ in
            self?.close()
        })
        (controller.presentedViewController ?? controller).present(alert, animated: true)
    }

    // MARK: Starting streams

    private func loadPreferences() async {
        if let preferences = try? await client.preferences() {
            autoplayNext = preferences.autoplayNext
        }
    }

    /// Asks the server for a stream of `item` and plays it from `position`.
    private func start(_ item: Item, at position: Double) async {
        self.item = item
        let request = PlayRequest(
            capabilities: DeviceCapabilities.current,
            audioStream: audioStream,
            subtitle: subtitleRequest,
            forceTranscode: forceTranscode
        )
        do {
            async let details = client.item(item.id)
            let response = try await client.play(item.id, request)
            detail = try? await details
            if let loaded = detail?.item { self.item = loaded }
            guard !closed, !Task.isCancelled else {
                stopSession(response.sessionId)
                return
            }
            begin(response, at: position)
        } catch is CancellationError {
            return
        } catch {
            fail(app?.handle(error))
        }
    }

    private func begin(_ response: PlayResponse, at position: Double) {
        let previous = play
        play = response
        let playerItem = AVPlayerItem(url: client.url(response.url))
        playerItem.externalMetadata = metadata()
        statusObservation = playerItem.observe(\.status, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in self?.statusChanged() }
        }
        pendingSeek = position > 1 ? position : nil
        awaitingStart = true
        lastReported = -1
        player.replaceCurrentItem(with: playerItem)
        if let previous { stopSession(previous.sessionId) }

        subtitleID = response.subtitle
        showSubtitles(response.subtitles.first { $0.id == response.subtitle })
        updateMenus()
    }

    private func statusChanged() {
        guard let current = player.currentItem else { return }
        switch current.status {
        case .readyToPlay:
            guard awaitingStart else { return }
            awaitingStart = false
            hideBuiltInSubtitles(current)
            if let seek = pendingSeek {
                pendingSeek = nil
                player.seek(to: CMTime(seconds: seek, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
                    Task { @MainActor [weak self] in self?.player.play() }
                }
            } else {
                player.play()
            }
        case .failed:
            playbackFailed(current.error)
        default:
            break
        }
    }

    /// The original file or a copied stream didn't play: ask for one the
    /// server converts fully, from the same place.
    private func playbackFailed(_ error: Error?) {
        guard let play, !closed else { return }
        if !forceTranscode && !play.isFullTranscode {
            forceTranscode = true
            restart(at: pendingSeek ?? position)
            return
        }
        fail(error?.localizedDescription ?? "The video couldn't be played.")
    }

    /// Starts a new session for the same item, e.g. for another audio track.
    private func restart(at position: Double) {
        loadTask?.cancel()
        let item = item
        loadTask = Task { [weak self] in await self?.start(item, at: position) }
    }

    private func stopSession(_ id: String) {
        let client = client
        Task { try? await client.stopPlayback(id) }
    }

    /// Files with their own subtitle tracks (MP4 text) could show them
    /// twice: the app draws the chosen track itself.
    private func hideBuiltInSubtitles(_ playerItem: AVPlayerItem) {
        let asset = playerItem.asset
        Task {
            if let group = try? await asset.loadMediaSelectionGroup(for: .legible) {
                playerItem.select(nil, in: group)
            }
        }
    }

    /// Title and description for the player's info panel and Now Playing.
    private func metadata() -> [AVMetadataItem] {
        var items: [AVMetadataItem] = []
        func add(_ identifier: AVMetadataIdentifier, _ value: String?) {
            guard let value, !value.isEmpty else { return }
            let entry = AVMutableMetadataItem()
            entry.identifier = identifier
            entry.value = value as NSString
            entry.extendedLanguageTag = "und"
            items.append(entry)
        }
        add(.commonIdentifierTitle, item.title)
        if item.kind == .episode {
            add(.iTunesMetadataTrackSubTitle, [item.showTitle, Format.episodeCode(item)].compactMap { $0 }.joined(separator: " · "))
        }
        add(.commonIdentifierDescription, item.overview)
        return items
    }

    // MARK: Watching the player

    private var position: Double {
        let seconds = player.currentTime().seconds
        return seconds.isFinite ? max(0, seconds) : 0
    }

    private func observePlayer() {
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(value: 1, timescale: 5), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        rateObservation = player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in self?.playingChanged() }
        }
        endObserver = NotificationCenter.default.addObserver(
            forName: AVPlayerItem.didPlayToEndTimeNotification, object: nil, queue: .main
        ) { [weak self] notification in
            let ended = notification.object as AnyObject?
            MainActor.assumeIsolated {
                guard let self, ended === self.player.currentItem else { return }
                self.ended()
            }
        }
    }

    private func tick() {
        let now = position
        let cueTime = timing?.cueTime(at: now) ?? now
        let active = cues.at(cueTime)
        if active != shownCues {
            shownCues = active
            subtitleView.show(active)
        }
        if player.timeControlStatus == .playing {
            report()
        }
    }

    private func playingChanged() {
        guard player.timeControlStatus == .paused, play != nil, !awaitingStart else { return }
        report(force: true)
        // A pause before the end is someone at the remote.
        if let duration = player.currentItem?.duration.seconds, duration.isFinite, position < duration - 2 {
            autoplayed = 0
        }
        #if os(iOS)
        showMenuButton()
        #endif
    }

    /// Saves the position every 10 seconds, and at once when `force`.
    private func report(force: Bool = false) {
        guard let play, !closed, presented, !awaitingStart else { return }
        let now = position
        guard now > 0 || force else { return }
        if !force && (abs(now - lastReported) < 1 || Date().timeIntervalSince(lastReportTime) < 10) { return }
        lastReported = now
        lastReportTime = Date()
        let itemDuration = player.currentItem?.duration.seconds
        let duration = play.durationSecs ?? (itemDuration?.isFinite == true ? itemDuration : nil)
        let client = client
        let id = item.id
        Task { try? await client.reportProgress(id, position: now, duration: duration) }
    }

    /// At the end of an episode, the next one starts by itself unless the
    /// user turned that off or three have played without anyone touching
    /// the remote.
    private func ended() {
        report(force: true)
        if let next = detail?.nextEpisode, autoplayNext, autoplayed < 3 {
            autoplayed += 1
            forceTranscode = false
            audioStream = nil
            subtitleRequest = nil
            if let play { stopSession(play.sessionId) }
            play = nil
            showSubtitles(nil)
            loadTask?.cancel()
            loadTask = Task { [weak self] in await self?.start(next, at: Format.resumePosition(of: next) ?? 0) }
        } else {
            close()
        }
    }

    // MARK: Subtitles

    private func showSubtitles(_ track: SubtitleTrack?) {
        subtitleTask?.cancel()
        cues = CueIndex([])
        shownCues = []
        subtitleView.show([])
        timing = track?.timing
        guard let path = track?.webVTTPath else { return }
        subtitleTask = Task { [weak self] in await self?.fetchSubtitles(path) }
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

    private func chooseSubtitle(_ track: SubtitleTrack?) {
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

    private func chooseAudio(_ index: Int) {
        guard let play, play.selectedAudio != index else { return }
        audioStream = index
        subtitleRequest = subtitleID ?? "none"
        restart(at: position)
    }

    // MARK: Menus

    private func menuItems() -> [UIMenuElement] {
        guard let play else { return [] }
        var subtitleActions = [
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

    private func updateMenus() {
        #if os(tvOS)
        controller.transportBarCustomMenuItems = menuItems()
        #else
        let items = menuItems()
        menuButton.menu = UIMenu(children: items.map { element in
            guard let menu = element as? UIMenu else { return element }
            return UIMenu(title: menu.title, options: .displayInline, children: menu.children)
        })
        menuButton.isHidden = items.isEmpty
        #endif
    }

    #if os(iOS)
    /// iOS's player has no place for extra menus, so subtitles and audio
    /// get a button of their own that comes and goes with a tap, like the
    /// player's controls.
    private func addMenuButton() {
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
        if menuButton.alpha > 0 {
            setMenuButtonVisible(false)
        } else {
            showMenuButton()
        }
    }

    private func showMenuButton() {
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
            self.menuButton.alpha = visible ? 1 : 0
        }
    }
    #endif
}

extension PlaybackCoordinator: AVPlayerViewControllerDelegate {
    #if os(iOS)
    func playerViewController(
        _ playerViewController: AVPlayerViewController,
        willEndFullScreenPresentationWithAnimationCoordinator coordinator: UIViewControllerTransitionCoordinator
    ) {
        coordinator.animate(alongsideTransition: nil) { [weak self] context in
            if !context.isCancelled { self?.close() }
        }
    }
    #else
    func playerViewControllerDidEndDismissalTransition(_ playerViewController: AVPlayerViewController) {
        close()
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
        // Taps on the button itself open its menu.
        !(touch.view?.isDescendant(of: menuButton) ?? false)
    }
}
#endif
