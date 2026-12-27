import AVKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import WatchipKit

/// "Back to the beginning" and "Skip to the end". Skip to the end counts
/// the video as watched and plays the next episode, or closes the player
/// when there's none, as at the end. On Apple TV both are buttons in the
/// player's transport bar, before Subtitles and Audio; on iPhone and iPad
/// they sit either side of the Subtitles & audio button. Like the web
/// client.
extension PlaybackCoordinator {
    /// What Skip to the end does here, for its label.
    var toEndTitle: String {
        detail?.nextEpisode == nil ? "Skip to the end" : "Next episode"
    }

    /// Plays the video from the beginning again.
    func toStart() {
        guard play != nil, !closed, !awaitingStart else { return }
        // Someone pressed a button: the count of unattended episodes starts over.
        autoplayed = 0
        player.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
            Task { @MainActor [weak self] in self?.redrawSubtitles() }
        }
    }

    /// Saves the video as watched to its end, then goes on as at its end,
    /// except that the next episode starts whatever autoplay says.
    func toEnd() {
        guard play != nil, !closed else { return }
        autoplayed = 0
        skippedToEnd = true
        player.pause()
        report(force: true)
        if let next = detail?.nextEpisode {
            startNext(next)
        } else {
            close()
        }
    }

    #if os(tvOS)
    /// Both as buttons for the transport bar.
    func startAndEndActions() -> [UIMenuElement] {
        guard play != nil else { return [] }
        return [
            UIAction(title: "Back to the beginning", image: UIImage(systemName: "backward.end.fill")) { [weak self] _ in
                self?.toStart()
            },
            UIAction(title: toEndTitle, image: UIImage(systemName: "forward.end.fill")) { [weak self] _ in
                self?.toEnd()
            },
        ]
    }
    #endif

    #if os(iOS)
    /// The buttons either side of the Subtitles & audio button, which come
    /// and go with it. Call after `addMenuButton`.
    func addStartAndEndButtons() {
        for (button, image) in [(startButton, "backward.end.fill"), (endButton, "forward.end.fill")] {
            var configuration = UIButton.Configuration.filled()
            configuration.image = UIImage(systemName: image)
            configuration.cornerStyle = .capsule
            configuration.baseBackgroundColor = UIColor.black.withAlphaComponent(0.55)
            configuration.baseForegroundColor = .white
            configuration.buttonSize = .small
            button.configuration = configuration
            button.translatesAutoresizingMaskIntoConstraints = false
            button.isHidden = true
            controller.view.addSubview(button)
        }
        startButton.accessibilityLabel = "Back to the beginning"
        startButton.addAction(UIAction { [weak self] _ in self?.toStart() }, for: .primaryActionTriggered)
        endButton.addAction(UIAction { [weak self] _ in self?.toEnd() }, for: .primaryActionTriggered)
        NSLayoutConstraint.activate([
            startButton.trailingAnchor.constraint(equalTo: menuButton.leadingAnchor, constant: -10),
            startButton.centerYAnchor.constraint(equalTo: menuButton.centerYAnchor),
            endButton.leadingAnchor.constraint(equalTo: menuButton.trailingAnchor, constant: 10),
            endButton.centerYAnchor.constraint(equalTo: menuButton.centerYAnchor),
        ])
    }

    func updateStartAndEndButtons() {
        let hidden = play == nil
        startButton.isHidden = hidden
        endButton.isHidden = hidden
        endButton.accessibilityLabel = toEndTitle
    }
    #endif
}
