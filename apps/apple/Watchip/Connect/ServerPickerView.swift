import SwiftUI
import WatchipKit

/// Saved servers, servers found on the network, and adding one by address.
struct ServerPickerView: View {
    @Environment(AppModel.self) private var app
    @State private var discovery = ServerDiscovery()
    @State private var address = ""
    @State private var checking = false
    @State private var error: String?
    /// A server with no accounts yet: set it up in a browser first.
    @State private var needsSetup: FoundServer?

    /// A Mac form shows the field's label beside it; elsewhere the prompt
    /// is all there is.
    #if os(macOS)
    private static let addressPrompt = "e.g. 192.168.1.20"
    #else
    private static let addressPrompt = "Address, e.g. 192.168.1.20"
    #endif

    var body: some View {
        NavigationStack {
            ListOrForm {
                if !app.savedServers.isEmpty {
                    Section("Your servers") {
                        ForEach(app.savedServers) { server in
                            Button {
                                Task { await app.open(server) }
                            } label: {
                                ServerRow(
                                    name: server.name,
                                    detail: server.addresses.first.map(ServerAddress.display),
                                    note: server.user.map { "Signed in as \($0.username)" }
                                )
                            }
                            .rowButtonStyle()
                            .contextMenu {
                                Button("Remove", systemImage: "trash", role: .destructive) {
                                    app.remove(server)
                                }
                            }
                            #if os(iOS)
                            .swipeActions {
                                Button("Remove", role: .destructive) { app.remove(server) }
                            }
                            #endif
                        }
                    }
                }

                Section {
                    ForEach(nearby, id: \.baseURL) { found in
                        Button {
                            Task { await choose(found) }
                        } label: {
                            ServerRow(
                                name: found.info.name,
                                detail: ServerAddress.display(found.baseURL),
                                note: "Watchip \(found.info.version)"
                            )
                        }
                        .rowButtonStyle()
                    }
                    // Never empty, so the section keeps its height (an
                    // empty one leaves its header on top of the next).
                    if nearby.isEmpty {
                        Text(discovery.searching ? "Looking for servers…" : "No servers found on this network.")
                            .foregroundStyle(.secondary)
                    }
                } header: {
                    HStack {
                        Text("On this network")
                        if discovery.searching {
                            ProgressView().padding(.leading, 8)
                        }
                    }
                }

                Section {
                    TextField("Address", text: $address, prompt: Text(Self.addressPrompt))
                        #if !os(macOS)
                        .textContentType(.URL)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .keyboardType(.URL)
                        #endif
                        .submitLabel(.go)
                        .onSubmit { Task { await check() } }
                    FormActionButton(title: "Connect", working: checking) {
                        Task { await check() }
                    }
                    .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty || checking)
                } header: {
                    Text("Add by address")
                } footer: {
                    if let error {
                        Text(error).foregroundStyle(.red)
                    } else if let needsSetup {
                        Text("\(needsSetup.info.name) isn't set up yet. Finish setting it up in a browser at \(needsSetup.baseURL.absoluteString), then connect again.")
                    } else {
                        Text("The address of the computer running Watchip, as you'd open it in a browser. Watchip uses port \(String(ServerAddress.defaultPort)).")
                    }
                }
            }
            .macFormStyle()
            .navigationTitle("Choose a server")
        }
        .onAppear { discovery.start() }
        .onDisappear { discovery.stop() }
    }

    /// Servers found on the network that aren't saved yet.
    private var nearby: [FoundServer] {
        let saved = Set(app.savedServers.map(\.id))
        return discovery.servers.filter { found in
            guard let id = found.info.id else { return true }
            return !saved.contains(id)
        }
    }

    private func check() async {
        guard !checking else { return }
        checking = true
        error = nil
        needsSetup = nil
        defer { checking = false }
        switch await ServerCheck.find(typed: address) {
        case .success(let found):
            await choose(found)
        case .failure(let failure):
            error = failure.message
        }
    }

    private func choose(_ found: FoundServer) async {
        if found.info.setupRequired {
            needsSetup = found
            error = nil
            return
        }
        await app.connect(found)
    }
}

struct ServerRow: View {
    let name: String
    let detail: String?
    let note: String?

    var body: some View {
        HStack(spacing: 16) {
            Image(systemName: "server.rack")
                .font(.title2)
                .foregroundStyle(Color.watchipAccent)
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.headline)
                if let detail {
                    Text(detail).font(.subheadline).foregroundStyle(.secondary)
                }
                if let note {
                    Text(note).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// A list on iPhone, iPad and Apple TV; a grouped form on a Mac, where a
/// plain list of sections looks unfinished.
struct ListOrForm<Content: View>: View {
    @ViewBuilder var content: () -> Content

    var body: some View {
        #if os(macOS)
        Form(content: content)
        #else
        List(content: content)
        #endif
    }
}
