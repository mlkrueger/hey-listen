import SwiftUI

struct HistoryView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""
    @State private var limit = 50
    @State private var total = 0
    @State private var entries: [Entry] = []
    @State private var loaded = false
    @State private var edits = 0
    @State private var toDelete: Entry?

    private struct Reload: Equatable {
        let query: String
        let limit: Int
        let revision: Int
        let edits: Int
    }

    var body: some View {
        List {
            ForEach(entries) { entry in
                EntryRow(entry: entry, showRaw: true)
                    .contextMenu {
                        Button("Copy") { copyToClipboard(entry.text) }
                        Divider()
                        Button("Delete…", role: .destructive) { toDelete = entry }
                    }
            }
            if entries.count < total {
                Button("Load More") { limit += 50 }
                    .frame(maxWidth: .infinity)
            }
        }
        .overlay {
            if loaded && entries.isEmpty {
                if query.isEmpty {
                    ContentUnavailableView(
                        "No dictations yet", systemImage: "waveform",
                        description: Text("Hold the hotkey and start talking."))
                } else {
                    ContentUnavailableView.search(text: query)
                }
            }
        }
        .searchable(text: $query, prompt: "Search dictations")
        .navigationTitle("History")
        .navigationSubtitle(subtitle)
        .onChange(of: query) { limit = 50 }
        .task(
            id: Reload(query: query, limit: limit, revision: model.revision, edits: edits)
        ) {
            // Wait out fast typing in the search field.
            try? await Task.sleep(for: .milliseconds(150))
            if Task.isCancelled { return }
            await load()
        }
        .confirmationDialog(
            "Delete this dictation from history?",
            isPresented: Binding(get: { toDelete != nil }, set: { if !$0 { toDelete = nil } }),
            presenting: toDelete
        ) { entry in
            Button("Delete", role: .destructive) { delete(entry) }
        } message: { entry in
            Text(entry.text)
        }
    }

    private var subtitle: String {
        guard loaded else { return "" }
        let noun = total == 1 ? "dictation" : "dictations"
        return query.isEmpty
            ? "\(total.formatted()) \(noun)" : "\(total.formatted()) matching \(noun)"
    }

    private func load() async {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard
            let page: HistoryPage = try? await Core.call(
                "history", ["q": q, "limit": limit])
        else { return }
        entries = page.entries
        total = page.total
        loaded = true
    }

    private func delete(_ entry: Entry) {
        Task {
            let _: Ignored? = try? await Core.call("delete", ["id": entry.id])
            edits += 1
            await model.refreshHome()
        }
    }
}
