import AVKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import WatchipKit

/// "Up next": near the end of an episode the player offers the next one,
/// and starts it by itself (unless the user turned autoplay off in
/// Settings → Playback). When the server found where the end credits
/// start, the card appears then and the next episode starts a few seconds
/// after it does; "Watch credits" hides the card and lets them play, and
/// the next episode starts when they end. Otherwise the card appears in the
/// last half minute and the next episode starts when this one ends. After
/// three episodes in a row without anyone touching the player, it asks
/// instead, so a sleeping viewer doesn't play through a whole season. Like
/// the web client.
extension PlaybackCoordinator {
    /// Episodes started by autoplay in a row before asking "Still watching?".
    static let unattendedLimit = 3

    func addUpNextCard() {
        upNextCard.isHidden = true
        upNextCard.translatesAutoresizingMaskIntoConstraints = false
        #if os(tvOS)
        // The buttons are the player's own contextual actions, at the
        // bottom right; the card sits above them and takes no focus.
        guard let overlay = controller.contentOverlayView else { return }
        overlay.addSubview(upNextCard)
        NSLayoutConstraint.activate([
            upNextCard.trailingAnchor.constraint(equalTo: overlay.trailingAnchor, constant: -90),
            upNextCard.bottomAnchor.constraint(equalTo: overlay.bottomAnchor, constant: -200),
        ])
        #elseif os(macOS)
        upNextCard.onPlay = { [weak self] in self?.playNextNow() }
        upNextCard.onOther = { [weak self] in self?.upNextOtherPressed() }
        container.addSubview(upNextCard)
        NSLayoutConstraint.activate([
            upNextCard.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -24),
            // Above the player's floating controls.
            upNextCard.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -100),
            upNextCard.widthAnchor.constraint(lessThanOrEqualTo: container.widthAnchor, constant: -48),
        ])
        #else
        upNextCard.onPlay = { [weak self] in self?.playNextNow() }
        upNextCard.onOther = { [weak self] in self?.upNextOtherPressed() }
        controller.view.addSubview(upNextCard)
        let guide = controller.view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            upNextCard.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -16),
            // Above the player's own controls.
            upNextCard.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -84),
            upNextCard.widthAnchor.constraint(lessThanOrEqualTo: guide.widthAnchor, constant: -32),
        ])
        #endif
    }

    /// Called on every tick: shows, updates or hides the card, or else the
    /// Skip intro button.
    func updateUpNext() {
        let now = position
        let schedule = UpNextSchedule(duration: duration ?? 0, markers: play?.markers ?? [])
        let nearEnd = schedule.nearEnd(at: now)
        // Seeking back out of the last seconds (or the credits) undoes
        // Cancel and Watch credits.
        if !nearEnd && !upNextWaiting {
            upNextCancelled = false
            watchingCredits = false
            creditsCountdownFrom = nil
        }

        guard let next = detail?.nextEpisode, play != nil, !closed, !pictureInPicture, !upNextCancelled,
              upNextWaiting || (nearEnd && !watchingCredits) else {
            hideUpNext()
            updateSkip(at: now)
            return
        }
        let credits = schedule.credits
        if credits != nil && creditsCountdownFrom == nil { creditsCountdownFrom = now }
        let playAt = schedule.playAt(countdownFrom: creditsCountdownFrom)
        let stillWatching = autoplayNext && autoplayed >= Self.unattendedLimit
        let countingDown = autoplayNext && !stillWatching && !upNextWaiting
        // With the credits found, the countdown ends before the episode
        // does (at the very end, the end of the video starts the next one).
        if countingDown && credits != nil && now >= playAt && playAt < schedule.duration {
            ended()
            return
        }

        let label: String
        if countingDown {
            let seconds = Int(max(0, playAt - now).rounded(.up))
            label = "Next episode in \(seconds) \(seconds == 1 ? "second" : "seconds")"
        } else if stillWatching && upNextWaiting {
            label = "Still watching?"
        } else {
            label = "Up next"
        }
        let title = [Format.episodeCode(next), next.title].compactMap { $0 }.joined(separator: " · ")
        let playTitle = countingDown ? "Play now" : "Play"
        let otherTitle: String
        if upNextWaiting {
            otherTitle = "Back"
        } else if credits != nil {
            otherTitle = "Watch credits"
        } else {
            otherTitle = countingDown ? "Cancel" : "Hide"
        }
        upNextCard.update(label: label, title: title, playTitle: playTitle, otherTitle: otherTitle)
        loadUpNextImage(for: next)
        if upNextCard.isHidden {
            upNextCard.fadeIn()
        }
        #if os(tvOS)
        // tvOS focuses the button in the corner, the last one: make that
        // Play now, as in the web client.
        let otherImage = switch otherTitle {
        case "Back": "chevron.backward"
        case "Watch credits": "text.below.photo"
        default: "xmark"
        }
        setContextualActions([
            ContextualAction(title: otherTitle, image: otherImage) { [weak self] in self?.upNextOtherPressed() },
            ContextualAction(title: playTitle, image: "play.fill") { [weak self] in self?.playNextNow() },
        ])
        #else
        showSkipButton(nil)
        #endif
    }

    private func hideUpNext() {
        if !upNextCard.isHidden {
            upNextCard.isHidden = true
        }
    }

    private func loadUpNextImage(for next: Item) {
        guard upNextImageFor != next.id else { return }
        upNextImageFor = next.id
        upNextCard.setImage(nil)
        guard let url = client.imageURL(next.stillPath ?? next.backdropPath, size: "w300") else { return }
        Task { [weak self] in
            guard let loaded = try? await URLSession.shared.data(from: url), let image = PlatformImage(data: loaded.0) else { return }
            guard self?.upNextImageFor == next.id else { return }
            self?.upNextCard.setImage(image)
        }
    }

    func playNextNow() {
        guard let next = detail?.nextEpisode else { return }
        // Someone pressed a button: the count of unattended episodes starts over.
        autoplayed = 0
        startNext(next)
    }

    private func upNextOtherPressed() {
        // Someone pressed a button: the count of unattended episodes starts over.
        autoplayed = 0
        if upNextWaiting {
            close()
        } else if UpNextSchedule(duration: duration ?? 0, markers: play?.markers ?? []).credits != nil {
            watchingCredits = true
            updateUpNext()
        } else {
            upNextCancelled = true
            updateUpNext()
        }
    }

    /// At the end of an episode the next one starts by itself, unless
    /// autoplay is off, the card was cancelled, or three have played
    /// without anyone touching the player; then the card waits.
    func ended() {
        report(force: true)
        guard let next = detail?.nextEpisode, !upNextCancelled else {
            close()
            return
        }
        if autoplayNext && autoplayed < Self.unattendedLimit {
            autoplayed += 1
            startNext(next)
        } else {
            upNextWaiting = true
            updateUpNext()
        }
    }
}
