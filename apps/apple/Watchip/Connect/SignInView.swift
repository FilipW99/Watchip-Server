import CoreImage.CIFilterBuiltins
import SwiftUI
import WatchipKit

/// Signing in to a server: with a code approved on another device (the
/// default on Apple TV, where typing is slow) or a username and password.
struct SignInView: View {
    @Environment(AppModel.self) private var app
    let server: SavedServer
    let base: URL

    @State private var username = ""
    @State private var password = ""
    @State private var working = false
    @State private var error: String?
    #if os(tvOS)
    @State private var usePassword = false
    #else
    @State private var usePassword = true
    #endif
    /// False once the server turns out not to offer code sign-in.
    @State private var codeOffered = true

    private enum Field { case username, password }
    @FocusState private var focus: Field?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent("Server", value: server.name)
                    LabeledContent("Address", value: ServerAddress.display(base))
                } footer: {
                    if base.scheme == "http" && !ServerAddress.isLocal(base) {
                        Label(
                            "This connection isn't encrypted, so your password and what you watch can be read on the way. Use an https address to avoid this.",
                            systemImage: "exclamationmark.triangle"
                        )
                        .foregroundStyle(.orange)
                    }
                }

                if usePassword || !codeOffered {
                    passwordSection
                } else {
                    CodeSignIn(server: server, base: base, offered: $codeOffered)
                }

                Section {
                    if codeOffered {
                        Button(usePassword ? "Sign in with a code instead" : "Use a password instead") {
                            usePassword.toggle()
                            error = nil
                        }
                    }
                    Button("Choose another server") { app.showServers() }
                }
            }
            .navigationTitle("Sign in")
        }
    }

    private var passwordSection: some View {
        Section {
            TextField("Username", text: $username)
                .textContentType(.username)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($focus, equals: .username)
                .submitLabel(.next)
                .onSubmit { focus = .password }
            SecureField("Password", text: $password)
                .textContentType(.password)
                .focused($focus, equals: .password)
                .submitLabel(.go)
                .onSubmit { Task { await signIn() } }
            Button {
                Task { await signIn() }
            } label: {
                HStack {
                    Text("Sign in")
                    if working {
                        Spacer()
                        ProgressView()
                    }
                }
            }
            .disabled(username.isEmpty || password.isEmpty || working)
        } footer: {
            if let error {
                Text(error).foregroundStyle(.red)
            }
        }
    }

    private func signIn() async {
        guard !working, !username.isEmpty, !password.isEmpty else { return }
        working = true
        error = nil
        defer { working = false }
        do {
            try await app.signIn(server, base: base, username: username, password: password)
        } catch {
            self.error = error.localizedDescription
        }
    }
}

/// Shows a code to approve on a phone or computer, and waits for it.
struct CodeSignIn: View {
    @Environment(AppModel.self) private var app
    let server: SavedServer
    let base: URL
    @Binding var offered: Bool

    @State private var code: SignInCode?
    @State private var error: String?

    var body: some View {
        Section {
            if let code {
                let link = WatchipClient(baseURL: base).url("/link")
                VStack(spacing: 24) {
                    Text("On your phone or computer, open \(ServerAddress.display(link)) and enter")
                        .multilineTextAlignment(.center)
                    Text(spaced(code.code))
                        .font(.system(size: 64, weight: .bold, design: .monospaced))
                        .foregroundStyle(Color.watchipAccent)
                    if let qr = QRCode.image(for: WatchipClient(baseURL: base).url("/link?code=\(code.code)").absoluteString) {
                        qr
                            .interpolation(.none)
                            .resizable()
                            .frame(width: 220, height: 220)
                            .accessibilityLabel("QR code for the sign-in page")
                        Text("Or scan this with your phone's camera.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical)
            } else if let error {
                Text(error).foregroundStyle(.red)
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
        } header: {
            Text("Sign in with a code")
        }
        .task { await run() }
    }

    /// "K7M 4QX" reads more easily from across the room.
    private func spaced(_ code: String) -> String {
        guard code.count == 6 else { return code }
        return "\(code.prefix(3)) \(code.suffix(3))"
    }

    private func run() async {
        let client = WatchipClient(baseURL: base)
        while !Task.isCancelled {
            do {
                guard let fresh = try await client.requestSignInCode(deviceName: DeviceInfo.name) else {
                    offered = false
                    return
                }
                code = fresh
                error = nil
                let deadline = Date().addingTimeInterval(TimeInterval(fresh.expiresIn))
                polling: while Date() < deadline {
                    try await Task.sleep(for: .seconds(max(1, fresh.interval)))
                    switch try await client.pollSignInCode(secret: fresh.secret) {
                    case .pending:
                        continue
                    case .approved(let token, let user):
                        app.finishSignIn(server, base: base, token: token, user: user)
                        return
                    case .expired:
                        break polling
                    }
                }
                // Expired: ask for a new code.
            } catch is CancellationError {
                return
            } catch {
                self.error = error.localizedDescription
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }
}

enum QRCode {
    static func image(for text: String) -> Image? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
              let cgImage = CIContext().createCGImage(output, from: output.extent)
        else { return nil }
        return Image(decorative: cgImage, scale: 1)
    }
}
