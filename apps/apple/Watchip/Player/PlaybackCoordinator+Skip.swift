import AVKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import WatchipKit

/// "Skip intro" (and "Skip credits" for credits with more of the episode
/// after them): a button while the video is in one, which jumps to its
/// end. On Apple TV it is one of the player's contextual actions, at the
/// bottom right, where a press of the remote's select button takes it; on
/// iPhone and iPad a button of its own above the player's controls. Like
/// the web client.
extension PlaybackCoordinator {
    /// Shows the Skip button for where the video is, or hides it. Called
    /// from `updateUpNext` when the Up next card isn't showing.
    func updateSkip(at now: Double) {
        if let skipped = skippedMarker, Marker.skippable(in: [skipped], at: now) == nil {
            skippedMarker = nil
        }
        let marker = skippableMarker(at: now)
        #if os(tvOS)
        if let marker {
            setContextualActions([
                ContextualAction(title: marker.skipTitle, image: "forward.end.fill") { [weak self] in self?.skipCurrent() },
            ])
        } else {
            setContextualActions([])
        }
        #else
        showSkipButton(marker)
        #endif
    }

    private func skippableMarker(at now: Double) -> Marker? {
        guard let play, !closed, !pictureInPicture, !awaitingStart else { return nil }
        guard let marker = Marker.skippable(in: play.markers, at: now), marker != skippedMarker else { return nil }
        return marker
    }

    /// Jumps to the end of the intro the video is in.
    func skipCurrent() {
        guard let marker = skippableMarker(at: position) else { return }
        // Someone pressed a button: the count of unattended episodes starts over.
        autoplayed = 0
        skippedMarker = marker
        updateUpNext()
        let target = CMTime(seconds: marker.endSecs, preferredTimescale: 600)
        player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.redrawSubtitles()
                self?.report(force: true)
            }
        }
    }

    #if os(tvOS)
    struct ContextualAction {
        var title: String
        var image: String
        var handler: () -> Void
    }

    /// The buttons at the bottom right of the player on Apple TV: the Up
    /// next card's or Skip intro. Only replaced when they change, so the
    /// focus stays put.
    func setContextualActions(_ actions: [ContextualAction]) {
        let key = actions.map(\.title).joined(separator: "|")
        guard key != contextualActionsKey else { return }
        contextualActionsKey = key
        controller.contextualActions = actions.map { action in
            let handler = action.handler
            return UIAction(title: action.title, image: UIImage(systemName: action.image)) { _ in handler() }
        }
    }
    #endif

    #if os(iOS)
    func addSkipButton() {
        var configuration = UIButton.Configuration.filled()
        configuration.image = UIImage(systemName: "forward.end.fill")
        configuration.imagePadding = 6
        configuration.cornerStyle = .capsule
        configuration.baseBackgroundColor = UIColor(white: 0.08, alpha: 0.88)
        configuration.baseForegroundColor = .white
        skipButton.configuration = configuration
        skipButton.isHidden = true
        skipButton.translatesAutoresizingMaskIntoConstraints = false
        skipButton.addAction(UIAction { [weak self] _ in self?.skipCurrent() }, for: .primaryActionTriggered)
        controller.view.addSubview(skipButton)
        let guide = controller.view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            skipButton.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -16),
            // Above the player's own controls, where the Up next card goes.
            skipButton.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -84),
        ])
    }

    /// Shows the button for `marker`, or hides it.
    func showSkipButton(_ marker: Marker?) {
        guard let marker else {
            if !skipButton.isHidden { skipButton.isHidden = true }
            return
        }
        if skipButton.configuration?.title != marker.skipTitle {
            skipButton.configuration?.title = marker.skipTitle
        }
        if skipButton.isHidden {
            skipButton.alpha = 0
            skipButton.isHidden = false
            UIView.animate(withDuration: 0.25) { self.skipButton.alpha = 1 }
        }
    }
    #endif
}
