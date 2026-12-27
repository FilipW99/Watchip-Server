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
            .frame(maxWidth: maxWidth)
            .frame(maxWidth: .infinity)
        #else
        self
        #endif
    }
}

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
