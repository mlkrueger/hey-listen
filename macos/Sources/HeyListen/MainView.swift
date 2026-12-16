import SwiftUI

enum Page: String, CaseIterable, Identifiable {
    case home, history, dictionary

    var id: String { rawValue }

    var title: String {
        switch self {
        case .home: "Home"
        case .history: "History"
        case .dictionary: "Dictionary"
        }
    }

    var symbol: String {
        switch self {
        case .home: "house"
        case .history: "clock.arrow.circlepath"
        case .dictionary: "character.book.closed"
        }
    }
}

struct MainView: View {
    @Environment(AppModel.self) private var model
    @State private var page: Page? = .home

    var body: some View {
        NavigationSplitView {
            List(selection: $page) {
                ForEach(Page.allCases) { page in
                    Label(page.title, systemImage: page.symbol).tag(page)
                }
            }
            .navigationSplitViewColumnWidth(min: 170, ideal: 190, max: 240)
            .safeAreaInset(edge: .bottom) {
                StatusFooter()
            }
        } detail: {
            switch page ?? .home {
            case .home: HomeView(page: $page)
            case .history: HistoryView()
            case .dictionary: DictionaryView()
            }
        }
    }
}

/// "Ready", "Listening…" and so on, at the bottom of the sidebar.
private struct StatusFooter: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(color)
                .frame(width: 8, height: 8)
            Text(model.look.status)
                .font(.callout)
                .foregroundStyle(.secondary)
            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
    }

    private var color: Color {
        switch model.indicator {
        case "recording", "locked": .red
        case "processing", "loading": .orange
        case "failed", "unpasted": .yellow
        default: .green
        }
    }
}

// MARK: - Shared pieces

private let entryTime: DateFormatter = {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.dateFormat = "yyyy-MM-dd'T'HH:mm:ss"
    return f
}()

/// "3:42 PM", "Yesterday 3:42 PM" or "Dec 3, 3:42 PM".
func relativeTime(_ stamp: String) -> String {
    guard let date = entryTime.date(from: stamp) else { return stamp }
    let time = date.formatted(date: .omitted, time: .shortened)
    let calendar = Calendar.current
    if calendar.isDateInToday(date) { return time }
    if calendar.isDateInYesterday(date) { return "Yesterday \(time)" }
    return "\(date.formatted(.dateTime.month(.abbreviated).day())), \(time)"
}

struct CopyButton: View {
    let text: String
    @State private var copied = false

    var body: some View {
        Button {
            copyToClipboard(text)
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.2))
                copied = false
            }
        } label: {
            // Just the two overlapping squares; a check mark for a moment once copied.
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .foregroundStyle(copied ? .green : .secondary)
                .frame(width: 20, height: 20)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .help("Copy this dictation")
        .accessibilityLabel(copied ? "Copied" : "Copy this dictation")
    }
}

struct EntryRow: View {
    let entry: Entry
    @State private var showOriginal = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(relativeTime(entry.time))
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 120, alignment: .leading)
            VStack(alignment: .leading, spacing: 4) {
                Text(entry.text)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                // Cleanup changed it: the words as Whisper heard them, one click away.
                if !entry.raw.isEmpty && entry.raw != entry.text {
                    // A plain button: a DisclosureGroup here only opens from its
                    // small triangle, and not at all inside the history list.
                    Button {
                        showOriginal.toggle()
                    } label: {
                        Label(
                            showOriginal ? "Hide original" : "Cleaned up · show original",
                            systemImage: showOriginal ? "chevron.down" : "chevron.right"
                        )
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.borderless)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    if showOriginal {
                        Text(entry.raw)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            CopyButton(text: entry.text)
        }
        .padding(.vertical, 4)
    }
}
