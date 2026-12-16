import Charts
import SwiftUI

struct HomeView: View {
    @Environment(AppModel.self) private var model
    @Binding var page: Page?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(
                    "Hold \(keyLabel(model.hotkey)) to dictate. Double-tap for hands-free."
                )
                .foregroundStyle(.secondary)

                if model.needsSetup {
                    SetupView()
                }
                if model.ready, let error = model.tick.error {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(12)
                        .background(.red.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
                }
                if let stats = model.stats {
                    tiles(stats)
                    chart(stats)
                }
                if model.ready {
                    recent
                }
            }
            .padding(24)
            .frame(maxWidth: 900, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Home")
        .task { await model.refreshHome() }
    }

    private func tiles(_ stats: Stats) -> some View {
        let saved = minutes(stats.minutesSaved)
        return LazyVGrid(
            columns: [GridItem(.adaptive(minimum: 150), spacing: 12)], spacing: 12
        ) {
            Tile(label: "Words this week", value: stats.words7D.formatted())
            Tile(label: "Total words", value: stats.totalWords.formatted())
            Tile(
                label: "Average speed",
                value: stats.avgWpm.map { Int($0.rounded()).formatted() } ?? "–", unit: "wpm")
            Tile(label: "Time saved", value: saved.0, unit: saved.1)
                .help("Estimated: typing these words at 40 wpm, minus the time spent speaking")
            Tile(
                label: "Day streak", value: stats.streakDays.formatted(),
                unit: stats.streakDays == 1 ? "day" : "days")
        }
    }

    private func minutes(_ m: Double) -> (String, String) {
        if m < 1 { return (String(Int((m * 60).rounded())), "sec") }
        if m < 60 { return (String(format: m < 10 ? "%.1f" : "%.0f", m), "min") }
        return (String(format: "%.1f", m / 60), "hr")
    }

    private func chart(_ stats: Stats) -> some View {
        GroupBox {
            Chart(stats.daily) { day in
                BarMark(
                    x: .value("Day", ChartDay.date(day.date), unit: .day),
                    y: .value("Words", day.words)
                )
                .cornerRadius(3)
                .accessibilityLabel(day.date)
                .accessibilityValue("\(day.words) words, \(day.dictations) dictations")
            }
            .frame(height: 180)
            .padding(.top, 8)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Words per day").font(.headline)
                Text("Last 30 days").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var recent: some View {
        GroupBox {
            if model.recent.isEmpty {
                Text("No dictations yet. Hold the hotkey and start talking.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 8)
            } else {
                VStack(spacing: 0) {
                    ForEach(model.recent) { entry in
                        if entry.id != model.recent.first?.id {
                            Divider()
                        }
                        EntryRow(entry: entry)
                    }
                }
                .padding(.top, 4)
            }
        } label: {
            HStack {
                Text("Recent").font(.headline)
                Spacer()
                Button("See All") { page = .history }
                    .buttonStyle(.link)
            }
        }
    }
}

private enum ChartDay {
    private static let format: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()

    static func date(_ day: String) -> Date {
        format.date(from: day) ?? .distantPast
    }
}

private struct Tile: View {
    let label: String
    let value: String
    var unit: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label)
                .font(.subheadline)
                .foregroundStyle(.secondary)
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(value)
                    .font(.system(.title, design: .rounded).weight(.semibold))
                if let unit {
                    Text(unit)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        .accessibilityElement(children: .combine)
    }
}
