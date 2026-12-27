import Observation
#if !os(macOS)
import UIKit

typealias PlatformImage = UIImage

extension UIView {
    /// Shows a hidden view, fading it in.
    func fadeIn() {
        alpha = 0
        isHidden = false
        UIView.animate(withDuration: 0.25) { self.alpha = 1 }
    }
}

/// A short message over the top of the video, such as "Subtitles synced
/// to the speech".
final class PlayerNoticeView: UIView {
    private let box = UIView()
    private let label = UILabel()
    private var hideTask: Task<Void, Never>?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        box.backgroundColor = UIColor.black.withAlphaComponent(0.7)
        box.layer.cornerRadius = 12
        box.translatesAutoresizingMaskIntoConstraints = false
        box.alpha = 0
        label.numberOfLines = 0
        label.textAlignment = .center
        label.textColor = .white
        #if os(tvOS)
        label.font = .preferredFont(forTextStyle: .callout)
        #else
        label.font = .preferredFont(forTextStyle: .subheadline)
        #endif
        label.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(label)
        addSubview(box)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 16),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -16),
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 10),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -10),
            box.centerXAnchor.constraint(equalTo: centerXAnchor),
            box.topAnchor.constraint(equalTo: safeAreaLayoutGuide.topAnchor, constant: 64),
            box.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.8),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    func show(_ text: String, for seconds: Double) {
        label.text = text
        UIView.animate(withDuration: 0.25) { self.box.alpha = 1 }
        hideTask?.cancel()
        hideTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            UIView.animate(withDuration: 0.4) { self?.box.alpha = 0 }
        }
    }
}

/// The *Up next* card: the next episode's picture, a line such as "Next
/// episode in 12 seconds", and its title. On iPhone and iPad it has its own
/// buttons; on Apple TV they are the player's contextual actions.
final class UpNextCardView: UIView {
    private let imageView = UIImageView()
    private let label = UILabel()
    private let titleLabel = UILabel()
    #if os(iOS)
    private let playButton = UIButton(type: .system)
    private let otherButton = UIButton(type: .system)
    var onPlay: (() -> Void)?
    var onOther: (() -> Void)?
    #endif

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = UIColor(white: 0.08, alpha: 0.88)
        layer.cornerRadius = 14
        clipsToBounds = true

        #if os(tvOS)
        let imageWidth: CGFloat = 320
        let spacing: CGFloat = 24
        label.font = .preferredFont(forTextStyle: .callout)
        titleLabel.font = .preferredFont(forTextStyle: .headline)
        #else
        let imageWidth: CGFloat = 144
        let spacing: CGFloat = 12
        label.font = .preferredFont(forTextStyle: .caption1)
        titleLabel.font = .preferredFont(forTextStyle: .subheadline).withWeight(.semibold)
        #endif

        imageView.contentMode = .scaleAspectFill
        imageView.clipsToBounds = true
        imageView.layer.cornerRadius = 8
        imageView.backgroundColor = UIColor(white: 0.2, alpha: 1)
        imageView.translatesAutoresizingMaskIntoConstraints = false
        label.textColor = UIColor(white: 0.75, alpha: 1)
        titleLabel.textColor = .white
        titleLabel.numberOfLines = 2

        let text = UIStackView(arrangedSubviews: [label, titleLabel])
        text.axis = .vertical
        text.spacing = 4
        #if os(iOS)
        var play = UIButton.Configuration.filled()
        play.image = UIImage(systemName: "play.fill")
        play.imagePadding = 4
        play.buttonSize = .small
        play.cornerStyle = .capsule
        playButton.configuration = play
        playButton.addAction(UIAction { [weak self] _ in self?.onPlay?() }, for: .primaryActionTriggered)
        var other = UIButton.Configuration.gray()
        other.buttonSize = .small
        other.cornerStyle = .capsule
        other.baseForegroundColor = .white
        otherButton.configuration = other
        otherButton.addAction(UIAction { [weak self] _ in self?.onOther?() }, for: .primaryActionTriggered)
        let buttons = UIStackView(arrangedSubviews: [playButton, otherButton])
        buttons.spacing = 8
        buttons.alignment = .leading
        text.addArrangedSubview(buttons)
        text.setCustomSpacing(8, after: titleLabel)
        #endif

        let row = UIStackView(arrangedSubviews: [imageView, text])
        row.spacing = spacing
        row.alignment = .center
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([
            imageView.widthAnchor.constraint(equalToConstant: imageWidth),
            imageView.heightAnchor.constraint(equalTo: imageView.widthAnchor, multiplier: 9.0 / 16.0),
            row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: spacing),
            row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -spacing),
            row.topAnchor.constraint(equalTo: topAnchor, constant: spacing),
            row.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -spacing),
            text.widthAnchor.constraint(lessThanOrEqualToConstant: imageWidth * 1.6),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    func update(label: String, title: String, playTitle: String, otherTitle: String) {
        if self.label.text != label { self.label.text = label }
        if titleLabel.text != title { titleLabel.text = title }
        #if os(iOS)
        if playButton.configuration?.title != playTitle { playButton.configuration?.title = playTitle }
        if otherButton.configuration?.title != otherTitle { otherButton.configuration?.title = otherTitle }
        #endif
    }

    func setImage(_ image: UIImage?) {
        imageView.image = image
    }
}

#if os(iOS)
private extension UIFont {
    func withWeight(_ weight: UIFont.Weight) -> UIFont {
        let descriptor = fontDescriptor.addingAttributes([
            .traits: [UIFontDescriptor.TraitKey.weight: weight],
        ])
        return UIFont(descriptor: descriptor, size: pointSize)
    }
}
#endif
#endif

/// What the subtitle timing panel shows, kept up to date by the player.
@Observable
final class SubtitleTools {
    /// "Shown 0.3 seconds later".
    var description = "As in the subtitle file"
    var trackName: String?
    /// The outcome of syncing, or why it failed.
    var message: String?
    /// Listening to the audio.
    var busy = false
}
