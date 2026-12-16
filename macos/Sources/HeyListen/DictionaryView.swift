import SwiftUI

struct DictionaryView: View {
    @Environment(AppModel.self) private var model
    @State private var words: [String] = []
    @State private var newWord = ""
    @State private var error: String?
    @FocusState private var fieldFocused: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text(
                    "Names, jargon and product names Whisper should spell your way. "
                        + "Changes apply to the next dictation."
                )
                .foregroundStyle(.secondary)

                HStack {
                    TextField("Add a word or phrase", text: $newWord)
                        .textFieldStyle(.roundedBorder)
                        .focused($fieldFocused)
                        .onSubmit(add)
                    Button("Add", action: add)
                        .disabled(newWord.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                .frame(maxWidth: 420)

                if let error {
                    Text(error).foregroundStyle(.red)
                }
                if words.isEmpty {
                    Text("No words yet.").foregroundStyle(.secondary)
                } else {
                    FlowLayout(spacing: 8) {
                        ForEach(words, id: \.self) { word in
                            Chip(word: word) { save(words.filter { $0 != word }) }
                        }
                    }
                }
            }
            .padding(24)
            .frame(maxWidth: 900, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Dictionary")
        .task(id: model.ready) {
            if let v: Vocabulary = try? await Core.call("vocabulary") {
                words = v.words
            }
        }
    }

    private func add() {
        let added = newWord.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        guard !added.isEmpty else { return }
        save(words + added)
        newWord = ""
        fieldFocused = true
    }

    private func save(_ new: [String]) {
        Task {
            do {
                let v: Vocabulary = try await Core.call("set_vocabulary", ["words": new])
                words = v.words
                error = nil
            } catch {
                self.error = "Not saved: \(error.localizedDescription)"
            }
        }
    }
}

private struct Chip: View {
    let word: String
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Text(word)
            Button(action: remove) {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .help("Remove")
            .accessibilityLabel("Remove \(word)")
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 6)
        .background(.quaternary.opacity(0.6), in: Capsule())
    }
}

/// Lays its children out left to right, wrapping onto new lines.
struct FlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(width: proposal.width ?? .infinity, subviews: subviews).size
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        let spots = arrange(width: bounds.width, subviews: subviews).spots
        for (view, spot) in zip(subviews, spots) {
            view.place(
                at: CGPoint(x: bounds.minX + spot.x, y: bounds.minY + spot.y),
                proposal: .unspecified)
        }
    }

    private func arrange(width: CGFloat, subviews: Subviews) -> (size: CGSize, spots: [CGPoint]) {
        var spots: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        var widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            spots.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
            widest = max(widest, x - spacing)
        }
        return (CGSize(width: widest, height: y + rowHeight), spots)
    }
}
