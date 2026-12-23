import SwiftUI
import WatchipKit

#if os(iOS)
/// Signs a TV (or another device showing a code) in as this user: the
/// phone side of sign-in with a code, like the web client's /link page.
struct ApproveCodeView: View {
    let client: WatchipClient

    @State private var code = ""
    @State private var working = false
    @State private var signedIn: String?
    @State private var error: String?
    @FocusState private var focused: Bool

    /// Letters and digits the server uses, without spaces or dashes.
    private var cleaned: String {
        code.uppercased().filter { $0.isLetter || $0.isNumber }
    }

    var body: some View {
        Form {
            Section {
                TextField("Code", text: $code)
                    .font(.title2.monospaced())
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .focused($focused)
                    .submitLabel(.go)
                    .onSubmit(approve)
                    .onChange(of: code) {
                        if !code.isEmpty { signedIn = nil; error = nil }
                    }
            } footer: {
                Text("Enter the code the TV shows. It will be signed in as you.")
            }

            Section {
                Button(action: approve) {
                    HStack {
                        Text("Sign in")
                        if working {
                            Spacer()
                            ProgressView()
                        }
                    }
                }
                .disabled(cleaned.count != 6 || working)
            }

            if let signedIn {
                Section {
                    Label("\(signedIn) is signed in.", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                }
            }
            if let error {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                }
            }
        }
        .navigationTitle("Sign in a TV")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { focused = true }
    }

    private func approve() {
        guard cleaned.count == 6, !working else { return }
        working = true
        error = nil
        Task {
            defer { working = false }
            do {
                let device = try await client.approveSignInCode(cleaned)
                signedIn = device.isEmpty ? "The device" : device
                code = ""
            } catch let failure as WatchipError {
                switch failure.kind {
                case .server(status: 400):
                    error = "No TV is waiting with that code. Check it, or ask the TV for a new one."
                case .server(status: 409):
                    error = "Someone else already entered that code."
                case .server(status: 404), .server(status: 405):
                    error = "This server doesn't offer sign-in with a code. Update it to the latest version."
                default:
                    error = failure.message
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
#endif
