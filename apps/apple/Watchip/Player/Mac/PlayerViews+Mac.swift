#if os(macOS)
import AppKit
import Observation
import SwiftUI
import WatchipKit

// The Mac versions of the views the player draws over the video. They
// have the same names and methods as the iPhone and iPad ones in
// PlayerViews.swift and SubtitleLabel.swift, so the shared player code
// drives both.

typealias PlatformImage = NSImage

extension NSView {
    /// Shows a hidden view, fading it in.
    func fadeIn(duration: TimeInterval = 0.25) {
        alphaValue = 0
        isHidden = false
        NSAnimationContext.runAnimationGroup { context in
            context.duration = duration
            animator().alphaValue = 1
        }
    }

    /// Fades a view out, then hides it so it takes no clicks.
    func fadeOut(duration: TimeInterval = 0.25) {
        guard !isHidden else { return }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = duration
            animator().alphaValue = 0
        } completionHandler: { [weak self] in
            // Unless it was shown again meanwhile.
            MainActor.assumeIsolated {
                if let self, self.alphaValue == 0 { self.isHidden = true }
            }
        }
    }
}

/// Holds the player and everything over it; SwiftUI shows it in the
/// app's window. It makes the window report the mouse moving, which
/// brings the player's controls back.
final class PlayerContainerView: NSView {
    var onWindowChange: ((NSWindow?) -> Void)?
    private var tracking: NSTrackingArea?

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(
            rect: .zero,
            options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
            owner: self
        )
        addTrackingArea(area)
        tracking = area
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        onWindowChange?(window)
    }
}

/// Shows a coordinator's player in SwiftUI.
struct PlayerScreen: NSViewRepresentable {
    let playback: PlaybackCoordinator

    func makeNSView(context: Context) -> PlayerContainerView {
        playback.container
    }

    func updateNSView(_ view: PlayerContainerView, context: Context) {}
}

/// Draws subtitle cues over the video, sized for the window it's in.
final class SubtitleLabel: NSView {
    private let label = NSTextField(wrappingLabelWithString: "")
    private var cues: [SubtitleCue] = []
    private var bottom: NSLayoutConstraint?
    private var lastSize = NSSize.zero

    override init(frame: NSRect) {
        super.init(frame: frame)
        label.isSelectable = false
        label.drawsBackground = false
        label.isBezeled = false
        label.alignment = .center
        label.maximumNumberOfLines = 0
        label.translatesAutoresizingMaskIntoConstraints = false
        let shadow = NSShadow()
        shadow.shadowColor = NSColor.black.withAlphaComponent(0.9)
        shadow.shadowBlurRadius = 4
        shadow.shadowOffset = .zero
        label.shadow = shadow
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

    /// Clicks go through to the player.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(_ cues: [SubtitleCue]) {
        self.cues = cues
        render()
    }

    override func layout() {
        super.layout()
        if bounds.size != lastSize {
            lastSize = bounds.size
            bottom?.constant = -bounds.height * 0.07
            label.preferredMaxLayoutWidth = bounds.width * 0.9
            render()
        }
    }

    private func render() {
        guard !cues.isEmpty, bounds.height > 0 else {
            label.attributedStringValue = NSAttributedString()
            return
        }
        // As on the other Apple devices: about 34 pt in a 700 pt tall
        // window, more in full screen.
        let size = max(16, min(64, bounds.height * 0.048))
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = .center
        let text = NSMutableAttributedString()
        for (number, line) in cues.flatMap(\.lines).enumerated() {
            if number > 0 { text.append(NSAttributedString(string: "\n")) }
            for run in line {
                var font = NSFont.systemFont(ofSize: size, weight: run.bold ? .bold : .semibold)
                if run.italic {
                    font = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
                }
                var attributes: [NSAttributedString.Key: Any] = [
                    .font: font,
                    .foregroundColor: NSColor.white,
                    // A negative width draws the outline and fills the text.
                    .strokeColor: NSColor.black,
                    .strokeWidth: -3.0,
                    .paragraphStyle: paragraph,
                ]
                if run.underline {
                    attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
                }
                text.append(NSAttributedString(string: run.text, attributes: attributes))
            }
        }
        label.attributedStringValue = text
    }
}

/// A short message over the top of the video, such as "Subtitles synced
/// to the speech".
final class PlayerNoticeView: NSView {
    private let box = NSView()
    private let label = NSTextField(wrappingLabelWithString: "")
    private var hideTask: Task<Void, Never>?

    override init(frame: NSRect) {
        super.init(frame: frame)
        box.wantsLayer = true
        box.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.7).cgColor
        box.layer?.cornerRadius = 12
        box.translatesAutoresizingMaskIntoConstraints = false
        box.alphaValue = 0
        label.isSelectable = false
        label.alignment = .center
        label.textColor = .white
        label.font = .systemFont(ofSize: 15)
        label.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(label)
        addSubview(box)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 16),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -16),
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 10),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -10),
            box.centerXAnchor.constraint(equalTo: centerXAnchor),
            // Below the player's top bar.
            box.topAnchor.constraint(equalTo: topAnchor, constant: 80),
            box.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.8),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        label.preferredMaxLayoutWidth = bounds.width * 0.8 - 32
    }

    func show(_ text: String, for seconds: Double) {
        label.stringValue = text
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.25
            box.animator().alphaValue = 1
        }
        hideTask?.cancel()
        hideTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard let self, !Task.isCancelled else { return }
            // The completion handler picks the plain (not async) call.
            NSAnimationContext.runAnimationGroup({ context in
                context.duration = 0.4
                self.box.animator().alphaValue = 0
            }, completionHandler: nil)
        }
    }
}

/// What the *Up next* card shows.
@Observable
final class UpNextCardModel {
    var label = ""
    var title = ""
    var playTitle = "Play"
    var otherTitle = "Hide"
    var image: NSImage?
}

/// The *Up next* card: the next episode's picture, a line such as "Next
/// episode in 12 seconds", its title, and Play and Cancel buttons.
final class UpNextCardView: NSView {
    let model = UpNextCardModel()
    var onPlay: (() -> Void)?
    var onOther: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        let content = NSHostingView(rootView: UpNextCardContent(
            model: model,
            play: { [weak self] in self?.onPlay?() },
            other: { [weak self] in self?.onOther?() }
        ))
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: leadingAnchor),
            content.trailingAnchor.constraint(equalTo: trailingAnchor),
            content.topAnchor.constraint(equalTo: topAnchor),
            content.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }

    func update(label: String, title: String, playTitle: String, otherTitle: String) {
        if model.label != label { model.label = label }
        if model.title != title { model.title = title }
        if model.playTitle != playTitle { model.playTitle = playTitle }
        if model.otherTitle != otherTitle { model.otherTitle = otherTitle }
    }

    func setImage(_ image: NSImage?) {
        model.image = image
    }
}

private struct UpNextCardContent: View {
    let model: UpNextCardModel
    let play: () -> Void
    let other: () -> Void

    var body: some View {
        HStack(spacing: 14) {
            ZStack {
                Color(white: 0.2)
                if let image = model.image {
                    Image(nsImage: image)
                        .resizable()
                        .aspectRatio(contentMode: .fill)
                }
            }
            .frame(width: 176, height: 99)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            VStack(alignment: .leading, spacing: 4) {
                Text(model.label)
                    .font(.callout)
                    .foregroundStyle(Color(white: 0.75))
                Text(model.title)
                    .font(.headline)
                    .lineLimit(2)
                HStack(spacing: 8) {
                    Button(action: play) {
                        Label(model.playTitle, systemImage: "play.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .help("Return")
                    Button(model.otherTitle, action: other)
                        .buttonStyle(.bordered)
                }
                .controlSize(.large)
                .padding(.top, 6)
            }
            .frame(maxWidth: 280, alignment: .leading)
        }
        .padding(14)
        .background(Color(white: 0.08).opacity(0.9), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .foregroundStyle(.white)
        .tint(.watchipAccent)
        .environment(\.colorScheme, .dark)
    }
}

/// *Skip intro* (or *Skip credits*): a button at the bottom right while
/// the video is in one.
final class SkipButtonView: NSView {
    @Observable
    final class Model {
        var title = ""
    }

    let model = Model()
    var onPress: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        let content = NSHostingView(rootView: SkipButtonContent(model: model) { [weak self] in self?.onPress?() })
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: leadingAnchor),
            content.trailingAnchor.constraint(equalTo: trailingAnchor),
            content.topAnchor.constraint(equalTo: topAnchor),
            content.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("not used from storyboards")
    }
}

private struct SkipButtonContent: View {
    let model: SkipButtonView.Model
    let press: () -> Void

    var body: some View {
        Button(action: press) {
            Label(model.title, systemImage: "forward.end.fill")
                .font(.headline)
                .padding(.horizontal, 18)
                .padding(.vertical, 10)
                .background(Color(white: 0.08).opacity(0.9), in: Capsule())
                .overlay(Capsule().strokeBorder(.white.opacity(0.25)))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.white)
        .help("Return")
        .environment(\.colorScheme, .dark)
    }
}
#endif
