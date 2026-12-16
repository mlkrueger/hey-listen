import AVFoundation
import SwiftUI

/// First-run checklist: the three permissions and the speech model.
struct SetupView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 0) {
                PermissionRows()
                Divider()
                ModelRow()
                if model.needsRelaunchForHotkey && model.permissions.inputMonitoring {
                    Divider()
                    SetupRow(
                        title: "Relaunch hey-listen",
                        detail: "macOS applies Input Monitoring when the app next starts.",
                        done: false
                    ) {
                        Button("Relaunch") { model.relaunch() }
                    }
                }
            }
        } label: {
            Text("Finish setting up").font(.headline)
        }
    }
}

/// Microphone, Input Monitoring and Accessibility, each with its state and a button.
struct PermissionRows: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        SetupRow(
            title: "Microphone", detail: "To hear what you say.",
            done: model.microphone == .authorized
        ) {
            Button("Allow…") { model.requestMicrophone() }
        }
        Divider()
        SetupRow(
            title: "Input Monitoring",
            detail: "To notice the hotkey while you work in other apps.",
            done: model.permissions.inputMonitoring
        ) {
            Button("Allow…") { model.requestInputMonitoring() }
        }
        Divider()
        SetupRow(
            title: "Accessibility",
            detail: "To paste the text where your cursor is.",
            done: model.permissions.accessibility
        ) {
            Button("Allow…") { model.requestAccessibility() }
        }
    }
}

private struct ModelRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.tick.phase {
        case "ready":
            SetupRow(title: "Speech model", detail: "Loaded.", done: true) { EmptyView() }
        case "failed":
            SetupRow(
                title: "Speech model",
                detail: model.tick.error ?? "Could not start.", done: false, failed: true
            ) {
                Button("Try Again") { model.retryStart() }
            }
        case "downloading":
            SetupRow(title: "Speech model", detail: downloadDetail, done: false) {
                if let fraction {
                    ProgressView(value: fraction).frame(width: 120)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
        default:
            SetupRow(title: "Speech model", detail: "Loading…", done: false) {
                ProgressView().controlSize(.small)
            }
        }
    }

    private var fraction: Double? {
        guard let d = model.tick.download, let total = d.total, total > 0 else { return nil }
        return Double(d.done) / Double(total)
    }

    private var downloadDetail: String {
        guard let d = model.tick.download else { return "Downloading…" }
        let done = ByteCountFormatter.string(fromByteCount: d.done, countStyle: .file)
        guard let total = d.total else { return "Downloading: \(done)" }
        let all = ByteCountFormatter.string(fromByteCount: total, countStyle: .file)
        return "Downloading, one time only: \(done) of \(all)"
    }
}

struct SetupRow<Action: View>: View {
    let title: String
    let detail: String
    let done: Bool
    var failed = false
    @ViewBuilder var action: () -> Action

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .foregroundStyle(done ? .green : failed ? .red : .secondary)
                .font(.title3)
                .frame(width: 24)
                .accessibilityLabel(done ? "Done" : failed ? "Failed" : "To do")
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
            if !done {
                action()
            }
        }
        .padding(.vertical, 8)
    }

    private var symbol: String {
        done ? "checkmark.circle.fill" : failed ? "xmark.octagon.fill" : "circle"
    }
}
