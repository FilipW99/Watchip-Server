import SwiftUI
import WatchipKit

struct SettingsView: View {
    @Environment(AppModel.self) private var app
    let session: Session
    #if os(macOS)
    @State private var approvingCode = false
    #endif

    private static let sourceURL = URL(string: "https://github.com/FilipW99/Watchip-Server")!

    var body: some View {
        Form {
            Section("Server") {
                LabeledContent("Name", value: session.server.name)
                LabeledContent("Address", value: ServerAddress.display(session.client.baseURL))
                LabeledContent("Version", value: session.server.version)
                if session.client.baseURL.scheme == "http" && !ServerAddress.isLocal(session.client.baseURL) {
                    Label("This connection isn't encrypted. Use an https address to keep what you watch private.", systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                }
                Button("Switch server") { app.showServers() }
            }

            Section("Account") {
                LabeledContent("Signed in as", value: session.user.username)
                #if os(macOS)
                // A sheet, as Mac settings windows do it.
                Button("Sign in a TV…") { approvingCode = true }
                #elseif !os(tvOS)
                NavigationLink("Sign in a TV") { ApproveCodeView(client: session.client) }
                #endif
                Button("Sign out", role: .destructive) {
                    Task { await app.signOut() }
                }
            }

            Section {
                LabeledContent("App version", value: Self.appVersion)
                #if !os(tvOS)
                Link("Source code", destination: Self.sourceURL)
                #else
                LabeledContent("Source code", value: "github.com/FilipW99/Watchip-Server")
                #endif
            } header: {
                Text("About")
            } footer: {
                Text("Watchip is free software under the GNU Affero General Public License, version 3 or later.")
            }
        }
        .macFormStyle()
        .navigationTitle("Settings")
        #if os(macOS)
        .sheet(isPresented: $approvingCode) {
            ApproveCodeView(client: session.client)
                .safeAreaInset(edge: .top) {
                    Text("Sign in a TV").font(.headline).padding(.top, 16)
                }
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Done") { approvingCode = false }
                    }
                }
                .frame(width: 440, height: 280)
        }
        #endif
    }

    private static var appVersion: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}
