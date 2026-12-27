import SwiftUI

// Small differences in how forms and lists look on a Mac.

extension View {
    /// List rows that are buttons look like rows on a Mac, not like push
    /// buttons.
    @ViewBuilder
    func rowButtonStyle() -> some View {
        #if os(macOS)
        buttonStyle(.plain)
        #else
        self
        #endif
    }

    /// Forms on a Mac are grouped, like System Settings, and no wider
    /// than reads well.
    @ViewBuilder
    func macFormStyle(maxWidth: CGFloat = 620) -> some View {
        #if os(macOS)
        formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .modifier(NoTopScrollEdgeEffect())
            .frame(maxWidth: maxWidth)
            .frame(maxWidth: .infinity)
        #else
        self
        #endif
    }
}

#if os(macOS)
/// macOS 26 shades a scroll view's top edge under the title bar; under a
/// form narrower than the window that shows as a lighter strip.
private struct NoTopScrollEdgeEffect: ViewModifier {
    func body(content: Content) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26, *) {
            content.scrollEdgeEffectHidden(true, for: .top)
        } else {
            content
        }
        #else
        content
        #endif
    }
}
#endif

/// A form's main button: a row of its own on iPhone, iPad and Apple TV, a
/// default push button (Return presses it) at the trailing edge on a Mac.
struct FormActionButton: View {
    let title: String
    var working = false
    let action: () -> Void

    var body: some View {
        #if os(macOS)
        HStack {
            Spacer()
            if working {
                ProgressView().controlSize(.small)
            }
            Button(title, action: action)
                .keyboardShortcut(.defaultAction)
        }
        #else
        Button(action: action) {
            HStack {
                Text(title)
                if working {
                    Spacer()
                    ProgressView()
                }
            }
        }
        #endif
    }
}
