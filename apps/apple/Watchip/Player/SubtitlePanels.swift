import SwiftUI
import WatchipKit

/// Moves the subtitles earlier or later, or syncs them to the speech.
/// Shown at the top of the screen so the subtitles stay in sight.
struct SubtitleTimingPanel: View {
    let tools: SubtitleTools
    let shift: (Double) -> Void
    let reset: () -> Void
    let sync: () -> Void
    let done: () -> Void

    #if os(tvOS)
    private let spacing: CGFloat = 24
    #else
    private let spacing: CGFloat = 10
    #endif

    var body: some View {
        ZStack(alignment: .top) {
            #if os(iOS)
            // A tap beside the panel closes it.
            Color.black.opacity(0.001)
                .ignoresSafeArea()
                .onTapGesture(perform: done)
            #endif
            VStack(spacing: spacing) {
                VStack(spacing: 4) {
                    Text("Subtitle timing").font(.headline)
                    if let name = tools.trackName {
                        Text(name).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                Text(tools.description)
                    .font(.title3)
                    .multilineTextAlignment(.center)
                HStack(spacing: spacing) {
                    step("−1 s", by: -1)
                    step("−0.1 s", by: -0.1)
                    step("+0.1 s", by: 0.1)
                    step("+1 s", by: 1)
                }
                Text("Minus shows them earlier, plus later.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                HStack(spacing: spacing) {
                    Button(action: sync) {
                        Label("Sync to the speech", systemImage: "waveform")
                    }
                    .disabled(tools.busy)
                    Button("Reset", action: reset)
                        .disabled(tools.busy)
                    Button("Done", action: done)
                }
                if tools.busy {
                    ProgressView()
                }
                if let message = tools.message {
                    Text(message)
                        .font(.footnote)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            #if !os(tvOS)
            .buttonStyle(.bordered)
            #endif
            .padding(spacing * 2)
            .frame(maxWidth: 820)
            .background(panelBackground, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .padding(.horizontal, 16)
            .padding(.top, 24)
        }
        #if !os(iOS)
        .onExitCommand(perform: done)
        #endif
    }

    #if os(tvOS)
    // Material over video is too see-through to read on a TV.
    private var panelBackground: some ShapeStyle { Color(white: 0.08).opacity(0.94) }
    #else
    private var panelBackground: some ShapeStyle { .regularMaterial }
    #endif

    private func step(_ title: String, by delta: Double) -> some View {
        Button(title) { shift(delta) }
            .monospacedDigit()
            .accessibilityLabel(Text(verbatim: delta < 0 ? "\(Format.seconds(-delta)) earlier" : "\(Format.seconds(delta)) later"))
    }
}

/// Searches the subtitle sites the server is set up with, and downloads
/// one next to the video.
struct OnlineSubtitlesView: View {
    let client: WatchipClient
    let itemID: Int64
    let fileID: Int64?
    let sessionID: String?
    let downloaded: (SubtitleDownload) -> Void
    let close: () -> Void

    /// Chosen by the user; until then the server picks.
    @State private var language: String?
    @State private var search: SubtitleSearch?
    @State private var loading = false
    @State private var error: String?
    @State private var downloading: SubtitleCandidate?

    private var shownLanguage: String {
        language ?? search?.language ?? "eng"
    }

    /// The server's suggestions first, then every other language.
    private var languages: [String] {
        var first = search?.languages ?? []
        if !first.contains(shownLanguage) { first.append(shownLanguage) }
        return first + Format.subtitleLanguages.filter { !first.contains($0) }
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Picker("Language", selection: Binding(get: { shownLanguage }, set: { language = $0 })) {
                        ForEach(languages, id: \.self) { code in
                            Text(Format.language(code) ?? code).tag(code)
                        }
                    }
                    .disabled(downloading != nil)
                    #if os(tvOS)
                    // A TV draws the default as one row of segments.
                    .pickerStyle(.navigationLink)
                    #endif
                }
                if let error {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.orange)
                    }
                }
                if loading {
                    Section {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text("Searching…").foregroundStyle(.secondary)
                        }
                    }
                } else if let search {
                    results(search)
                }
            }
            .navigationTitle("Find subtitles online")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            #if !os(tvOS)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", action: close)
                }
            }
            #endif
            #if os(macOS)
            // A sheet on a Mac has no title bar to show the title in.
            .safeAreaInset(edge: .top) {
                Text("Find subtitles online")
                    .font(.title2.weight(.semibold))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20)
                    .padding(.top, 16)
            }
            #endif
        }
        .task(id: language) { await load() }
    }

    @ViewBuilder
    private func results(_ search: SubtitleSearch) -> some View {
        if !search.errors.isEmpty {
            Section {
                ForEach(search.errors, id: \.self) { message in
                    Text(message).foregroundStyle(.secondary)
                }
            }
        }
        Section {
            ForEach(search.results, id: \.self) { candidate in
                Button {
                    Task { await download(candidate) }
                } label: {
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(candidate.release ?? "Untitled")
                                .lineLimit(2)
                            Text(candidate.details)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 0)
                        if downloading == candidate {
                            ProgressView()
                        }
                    }
                    .contentShape(Rectangle())
                }
                .rowButtonStyle()
                .disabled(downloading != nil)
            }
            if search.results.isEmpty {
                Text("No \(Format.language(search.language) ?? search.language) subtitles found.")
                    .foregroundStyle(.secondary)
            }
        } footer: {
            if search.providers.contains(where: { $0.key == "opensubtitles" }) {
                Text("Subtitles provided by OpenSubtitles.com")
            }
        }
    }

    private func load() async {
        loading = true
        error = nil
        defer { loading = false }
        do {
            search = try await client.searchSubtitles(itemID: itemID, language: language, fileID: fileID)
        } catch is CancellationError {
            return
        } catch {
            search = nil
            self.error = (error as? WatchipError)?.message ?? error.localizedDescription
        }
    }

    private func download(_ candidate: SubtitleCandidate) async {
        downloading = candidate
        error = nil
        defer { downloading = nil }
        do {
            let result = try await client.downloadSubtitle(
                itemID: itemID, candidate: candidate, fileID: fileID, sessionID: sessionID
            )
            downloaded(result)
        } catch {
            self.error = (error as? WatchipError)?.message ?? error.localizedDescription
        }
    }
}
