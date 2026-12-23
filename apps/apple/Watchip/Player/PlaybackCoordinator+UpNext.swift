import AVKit
import UIKit
import WatchipKit

/// "Up next": near the end of an episode the player offers the next one,
/// and starts it by itself when the episode ends (unless the user turned
/// autoplay off in Settings → Playback). After three episodes in a row
/// without anyone touching the player, it asks instead, so a sleeping
/// viewer doesn't play through a whole season. Like the web client.
extension PlaybackCoordinator {
    /// The card appears this many seconds before the end...
    static let upNextLead: Double = 30
    /// ...or in the last 5% of short videos, so it never covers much of them.
    static let upNextShare: Double = 0.05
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

    /// Called on every tick: shows, updates or hides the card.
    func updateUpNext() {
        let next = detail?.nextEpisode
        let duration = duration ?? 0
        let lead = duration > 0 ? min(Self.upNextLead, duration * Self.upNextShare) : 0
        let remaining = max(0, duration - position)
        let nearEnd = lead > 0 && remaining <= lead
        // Seeking back out of the last seconds undoes Cancel.
        if !nearEnd && !upNextWaiting { upNextCancelled = false }

        guard let next, play != nil, !closed, !pictureInPicture, !upNextCancelled, nearEnd || upNextWaiting else {
            hideUpNext()
            return
        }
        let stillWatching = autoplayNext && autoplayed >= Self.unattendedLimit
        let countingDown = autoplayNext && !stillWatching && !upNextWaiting
        let label: String
        if countingDown {
            let seconds = Int(remaining.rounded(.up))
            label = "Next episode in \(seconds) \(seconds == 1 ? "second" : "seconds")"
        } else if stillWatching && upNextWaiting {
            label = "Still watching?"
        } else {
            label = "Up next"
        }
        let title = [Format.episodeCode(next), next.title].compactMap { $0 }.joined(separator: " · ")
        let playTitle = countingDown ? "Play now" : "Play"
        let otherTitle = upNextWaiting ? "Back" : (countingDown ? "Cancel" : "Hide")
        upNextCard.update(label: label, title: title, playTitle: playTitle, otherTitle: otherTitle)
        loadUpNextImage(for: next)
        if upNextCard.isHidden {
            upNextCard.alpha = 0
            upNextCard.isHidden = false
            UIView.animate(withDuration: 0.25) { self.upNextCard.alpha = 1 }
        }
        #if os(tvOS)
        setContextualActions(playTitle: playTitle, otherTitle: otherTitle)
        #endif
    }

    private func hideUpNext() {
        if !upNextCard.isHidden {
            upNextCard.isHidden = true
        }
        #if os(tvOS)
        setContextualActions(playTitle: nil, otherTitle: nil)
        #endif
    }

    #if os(tvOS)
    /// The card's buttons on Apple TV. Only replaced when they change, so
    /// the focus stays put.
    private func setContextualActions(playTitle: String?, otherTitle: String?) {
        let key = [playTitle, otherTitle].compactMap { $0 }.joined(separator: "|")
        guard key != contextualActionsKey else { return }
        contextualActionsKey = key
        guard let playTitle, let otherTitle else {
            controller.contextualActions = []
            return
        }
        // tvOS focuses the button in the corner, the last one: make that
        // Play now, as in the web client.
        controller.contextualActions = [
            UIAction(title: otherTitle, image: UIImage(systemName: otherTitle == "Back" ? "chevron.backward" : "xmark")) { [weak self] _ in
                self?.upNextOtherPressed()
            },
            UIAction(title: playTitle, image: UIImage(systemName: "play.fill")) { [weak self] _ in
                self?.playNextNow()
            },
        ]
    }
    #endif

    private func loadUpNextImage(for next: Item) {
        guard upNextImageFor != next.id else { return }
        upNextImageFor = next.id
        upNextCard.setImage(nil)
        guard let url = client.imageURL(next.stillPath ?? next.backdropPath, size: "w300") else { return }
        Task { [weak self] in
            guard let loaded = try? await URLSession.shared.data(from: url), let image = UIImage(data: loaded.0) else { return }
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
        if upNextWaiting {
            close()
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
