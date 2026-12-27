#if !os(macOS)
import AVKit
import UIKit

/// Closing the player, and picture in picture: the player goes away while
/// the video carries on in a corner, and comes back when the small window
/// asks for it. Closing the small window ends playback.
extension PlaybackCoordinator: AVPlayerViewControllerDelegate {
    #if os(iOS)
    func playerViewController(
        _ playerViewController: AVPlayerViewController,
        willEndFullScreenPresentationWithAnimationCoordinator coordinator: UIViewControllerTransitionCoordinator
    ) {
        coordinator.animate(alongsideTransition: nil) { [weak self] context in
            guard let self, !context.isCancelled, !self.pictureInPicture else { return }
            self.close()
        }
    }
    #else
    func playerViewControllerDidEndDismissalTransition(_ playerViewController: AVPlayerViewController) {
        guard !pictureInPicture else { return }
        close()
    }
    #endif

    func playerViewControllerWillStartPictureInPicture(_ playerViewController: AVPlayerViewController) {
        pictureInPicture = true
        updateUpNext()
    }

    func playerViewController(
        _ playerViewController: AVPlayerViewController,
        failedToStartPictureInPictureWithError error: Error
    ) {
        pictureInPicture = false
    }

    func playerViewControllerDidStopPictureInPicture(_ playerViewController: AVPlayerViewController) {
        pictureInPicture = false
        let restored = restoringFromPictureInPicture
        restoringFromPictureInPicture = false
        // Closed from the small window rather than brought back.
        if !restored, controller.presentingViewController == nil, controller.viewIfLoaded?.window == nil {
            close()
        } else {
            updateUpNext()
        }
    }

    func playerViewController(
        _ playerViewController: AVPlayerViewController,
        restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void
    ) {
        restoringFromPictureInPicture = true
        if controller.presentingViewController != nil || controller.viewIfLoaded?.window != nil {
            completionHandler(true)
            return
        }
        guard let top = Self.topViewController() else {
            completionHandler(false)
            return
        }
        top.present(controller, animated: true) {
            completionHandler(true)
        }
    }
}
#endif
