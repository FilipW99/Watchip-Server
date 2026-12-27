import AVKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import WatchipKit

/// Plays one movie or episode (and the episodes after it) in the system
/// player, and keeps the server's session and the user's progress up to
/// date. Subtitles are drawn by the app from the server's WebVTT, like in
/// the web client, so they work for every file and stream.
///
/// Subtitles, the *Up next* card and picture in picture live in the
/// other PlaybackCoordinator+ files; on a Mac the player is an AVPlayerView
/// in the app's window (Mac/PlaybackCoordinator+Mac.swift).
final class PlaybackCoordinator: NSObject {
    weak var app: AppModel?
    let client: WatchipClient
    #if os(macOS)
    let playerView = AVPlayerView()
    let container = PlayerContainerView()
    #else
    let controller = AVPlayerViewController()
    #endif
    let player = AVPlayer()
    let subtitleView = SubtitleLabel()
    let noticeView = PlayerNoticeView()
    let upNextCard = UpNextCardView()

    var item: Item
    var detail: ItemDetail?
    var play: PlayResponse?
    private let startPosition: Double

    // What the next play request asks for.
    var forceTranscode = false
    var audioStream: Int?
    /// A subtitle track id, "none", or nil to let the server decide.
    var subtitleRequest: String?

    // Subtitles (PlaybackCoordinator+Subtitles).
    /// The text track being drawn.
    var subtitleID: String?
    var timing: SubtitleTiming?
    var cues = CueIndex([])
    var shownCues: [SubtitleCue] = []
    var subtitleTask: Task<Void, Never>?
    /// Tracks the server was asked to sync by themselves.
    var autoSynced: Set<String> = []
    var timingSave: Task<Void, Never>?
    let subtitleTools = SubtitleTools()

    // Up next (PlaybackCoordinator+UpNext).
    var autoplayNext = true
    /// Episodes started by themselves in a row since someone last touched
    /// the player; at three the card asks "Still watching?" instead.
    var autoplayed = 0
    var upNextCancelled = false
    /// The episode ended and the card waits for an answer.
    var upNextWaiting = false
    var upNextImageFor: Int64?
    var contextualActionsKey = ""
    /// "Watch credits": the card stays hidden until the episode ends.
    var watchingCredits = false
    /// Where the countdown at the end credits started: where the card
    /// appeared, which is later than their start after a jump into them.
    var creditsCountdownFrom: Double?

    // Skip intro (PlaybackCoordinator+Skip).
    /// A skipped intro stays without its button while the seek takes effect.
    var skippedMarker: Marker?

    // Picture in picture (PlaybackCoordinator+PictureInPicture).
    var pictureInPicture = false
    var restoringFromPictureInPicture = false

    /// Set by Skip to the end: the progress saved from then on is the end,
    /// wherever the player stopped.
    var skippedToEnd = false

    /// Where to seek once the new stream is ready, before playing.
    var pendingSeek: Double?
    var awaitingStart = false
    private var lastReported = -1.0
    private var lastReportTime = Date.distantPast
    /// The last progress report and session stop sent, for waiting on them
    /// when the Mac app quits.
    var reportTask: Task<Void, Never>?
    var stopTask: Task<Void, Never>?
    var presented = false
    var closed = false

    var loadTask: Task<Void, Never>?
    private var timeObserver: Any?
    private var statusObservation: NSKeyValueObservation?
    private var rateObservation: NSKeyValueObservation?
    private var endObserver: NSObjectProtocol?
    private var watchdog: Timer?

    #if os(iOS)
    let menuButton = UIButton(type: .system)
    var hideMenuButton: Task<Void, Never>?
    let skipButton = UIButton(type: .system)
    let startButton = UIButton(type: .system)
    let endButton = UIButton(type: .system)
    #endif

    #if os(macOS)
    /// What the player's top bar and the Playback menu show.
    let menuState = PlayerMenuState()
    let skipButton = SkipButtonView()
    var topBar: NSView?
    var timingPanel: NSView?
    var sheet: NSWindow?
    var eventMonitor: Any?
    var hideControlsTask: Task<Void, Never>?
    var controlsShown = true
    var menuOpen = false
    var windowTitle: String?
    var lastNowPlaying = Date.distantPast
    /// Undoes observers and remote commands when the player closes.
    var cleanups: [() -> Void] = []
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
        #if os(macOS)
        setUpPlayerView()
        updateMenus()
        observePlayer()
        presented = true
        #else
        controller.player = player
        controller.delegate = self
        controller.modalPresentationStyle = .fullScreen
        controller.allowsPictureInPicturePlayback = true
        #if os(iOS)
        // Leaving the app while a video plays carries on in picture in
        // picture.
        controller.canStartPictureInPictureAutomaticallyFromInline = true
        #endif
        controller.loadViewIfNeeded()
        if let overlay = controller.contentOverlayView {
            for view in [subtitleView, noticeView] as [UIView] {
                view.frame = overlay.bounds
                view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                overlay.addSubview(view)
            }
        }
        addUpNextCard()
        #if os(iOS)
        addMenuButton()
        addStartAndEndButtons()
        addSkipButton()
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
        #endif
        let item = item
        let position = startPosition
        loadTask = Task { [weak self] in
            await self?.loadPreferences()
            await self?.start(item, at: position)
        }
    }

    /// Ends playback: saves progress, stops the server's session and
    /// takes the player away if it's still showing.
    /// Ends playback and closes the player; `then` runs once it is gone,
    /// to show another one.
    func close(then next: (() -> Void)? = nil) {
        guard !closed else {
            next?()
            return
        }
        report(force: true)
        closed = true
        player.pause()
        loadTask?.cancel()
        subtitleTask?.cancel()
        timingSave?.cancel()
        watchdog?.invalidate()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        statusObservation = nil
        rateObservation = nil
        if let endObserver { NotificationCenter.default.removeObserver(endObserver) }
        if let play { stopSession(play.sessionId) }
        #if os(macOS)
        tearDownPlayerView()
        player.replaceCurrentItem(with: nil)
        app?.playbackEnded(self)
        next?()
        #else
        let dismissing = controller.presentingViewController != nil
        if dismissing {
            controller.dismiss(animated: true, completion: next)
        }
        player.replaceCurrentItem(with: nil)
        app?.playbackEnded(self)
        if !dismissing {
            next?()
        }
        #endif
    }

    #if !os(macOS)

    /// Catches the player going away in a way the delegate didn't report.
    private func checkStillShown() {
        guard presented, !closed, !pictureInPicture, !restoringFromPictureInPicture else { return }
        if controller.presentingViewController == nil, controller.viewIfLoaded?.window == nil {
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

    /// Where to present something over the player: the player itself, or
    /// what it already shows.
    /// Shows a panel or alert over the player. On Apple TV the info bar,
    /// with the menu just used, is AVKit's own presented controller: a
    /// panel shown on top of it would close with it, so it goes first.
    func presentOverPlayer(_ shown: UIViewController) {
        #if os(tvOS)
        Task { @MainActor [weak self] in
            // Let the menu finish closing.
            try? await Task.sleep(for: .milliseconds(300))
            guard let self, !self.closed else { return }
            if let current = self.controller.presentedViewController {
                current.dismiss(animated: true) { [weak self] in
                    self?.controller.present(shown, animated: true)
                }
            } else {
                self.controller.present(shown, animated: true)
            }
        }
        #else
        var top: UIViewController = controller
        while let presented = top.presentedViewController {
            top = presented
        }
        top.present(shown, animated: true)
        #endif
    }
    #endif

    func fail(_ message: String?) {
        guard !closed else { return }
        guard let message else {
            // Signed out: the app shows the sign-in screen.
            close()
            return
        }
        #if os(macOS)
        showFailure(message)
        #else
        let alert = UIAlertController(title: "Can't play \(item.title)", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { [weak self] _ in
            self?.close()
        })
        presentOverPlayer(alert)
        #endif
    }

    // MARK: Starting streams

    private func loadPreferences() async {
        if let preferences = try? await client.preferences() {
            autoplayNext = preferences.autoplayNext
        }
    }

    /// Asks the server for a stream of `item` and plays it from `position`.
    func start(_ item: Item, at position: Double) async {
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
        #if !os(macOS)
        playerItem.externalMetadata = metadata()
        #endif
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
        updateUpNext()
        #if os(macOS)
        updateNowPlaying()
        #endif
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
    func restart(at position: Double) {
        loadTask?.cancel()
        let item = item
        loadTask = Task { [weak self] in await self?.start(item, at: position) }
    }

    func stopSession(_ id: String) {
        let client = client
        stopTask = Task { try? await client.stopPlayback(id) }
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

    var position: Double {
        let seconds = player.currentTime().seconds
        return seconds.isFinite ? max(0, seconds) : 0
    }

    /// The video's length, once known.
    var duration: Double? {
        if let seconds = play?.durationSecs, seconds > 0 { return seconds }
        let seconds = player.currentItem?.duration.seconds
        return seconds.flatMap { $0.isFinite && $0 > 0 ? $0 : nil }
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

    /// Shows the cues for the current position at once, also while
    /// paused (the player only reports the time while playing).
    func redrawSubtitles() {
        let now = position
        shownCues = cues.at(timing?.cueTime(at: now) ?? now)
        subtitleView.show(shownCues)
    }

    private func tick() {
        let now = position
        let cueTime = timing?.cueTime(at: now) ?? now
        let active = cues.at(cueTime)
        if active != shownCues {
            shownCues = active
            subtitleView.show(active)
        }
        updateUpNext()
        if player.timeControlStatus == .playing {
            report()
        }
        #if os(macOS)
        if Date().timeIntervalSince(lastNowPlaying) > 5 {
            updateNowPlaying()
        }
        #endif
    }

    private func playingChanged() {
        #if os(macOS)
        menuState.playing = player.timeControlStatus != .paused
        updateNowPlaying()
        if player.timeControlStatus == .playing {
            scheduleHidingControls()
        }
        #endif
        guard player.timeControlStatus == .paused, play != nil, !awaitingStart else { return }
        report(force: true)
        // A pause before the end is someone at the remote.
        if let duration, position < duration - 2 {
            autoplayed = 0
        }
        #if os(iOS)
        showMenuButton()
        #elseif os(macOS)
        showControls()
        #endif
    }

    /// Saves the position every 10 seconds, and at once when `force`.
    func report(force: Bool = false) {
        guard play != nil, !closed, presented, !awaitingStart else { return }
        let duration = self.duration
        let now = skippedToEnd ? (duration ?? position) : position
        guard now > 0 || force else { return }
        if !force && (abs(now - lastReported) < 1 || Date().timeIntervalSince(lastReportTime) < 10) { return }
        lastReported = now
        lastReportTime = Date()
        let client = client
        let id = item.id
        reportTask = Task { try? await client.reportProgress(id, position: now, duration: duration) }
    }

    /// Plays another episode in this player: the next one, by itself or
    /// from the *Up next* card.
    func startNext(_ next: Item) {
        forceTranscode = false
        audioStream = nil
        subtitleRequest = nil
        skippedToEnd = false
        upNextCancelled = false
        upNextWaiting = false
        watchingCredits = false
        creditsCountdownFrom = nil
        skippedMarker = nil
        if let play { stopSession(play.sessionId) }
        play = nil
        showSubtitles(nil)
        updateUpNext()
        loadTask?.cancel()
        loadTask = Task { [weak self] in await self?.start(next, at: Format.resumePosition(of: next) ?? 0) }
    }
}
