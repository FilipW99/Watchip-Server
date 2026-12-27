#if !os(macOS)
import UIKit
import WatchipKit

/// Draws subtitle cues over the video, sized for the screen it's on.
final class SubtitleLabel: UIView {
    private let label = UILabel()
    private var cues: [SubtitleCue] = []
    private var bottom: NSLayoutConstraint?
    private var lastHeight: CGFloat = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        label.numberOfLines = 0
        label.textAlignment = .center
        label.translatesAutoresizingMaskIntoConstraints = false
        label.layer.shadowColor = UIColor.black.cgColor
        label.layer.shadowOpacity = 0.9
        label.layer.shadowRadius = 4
        label.layer.shadowOffset = .zero
        addSubview(label)
        let bottom = label.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -40)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: centerXAnchor),
            label.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.9),
            bottom,
        ])
        self.bottom = bottom
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    func show(_ cues: [SubtitleCue]) {
        self.cues = cues
        render()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.height != lastHeight {
            lastHeight = bounds.height
            bottom?.constant = -bounds.height * 0.07
            render()
        }
    }

    private func render() {
        guard !cues.isEmpty, bounds.height > 0 else {
            label.attributedText = nil
            return
        }
        // About 52 pt on a 1080p TV, 19 pt on a phone held sideways.
        let size = max(17, min(64, bounds.height * 0.048))
        let text = NSMutableAttributedString()
        for (number, line) in cues.flatMap(\.lines).enumerated() {
            if number > 0 { text.append(NSAttributedString(string: "\n")) }
            for run in line {
                var font = UIFont.systemFont(ofSize: size, weight: run.bold ? .bold : .semibold)
                if run.italic, let descriptor = font.fontDescriptor.withSymbolicTraits(.traitItalic) {
                    font = UIFont(descriptor: descriptor, size: size)
                }
                var attributes: [NSAttributedString.Key: Any] = [
                    .font: font,
                    .foregroundColor: UIColor.white,
                    // A negative width draws the outline and fills the text.
                    .strokeColor: UIColor.black,
                    .strokeWidth: -3.0,
                ]
                if run.underline {
                    attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
                }
                text.append(NSAttributedString(string: run.text, attributes: attributes))
            }
        }
        label.attributedText = text
    }
}
#endif
