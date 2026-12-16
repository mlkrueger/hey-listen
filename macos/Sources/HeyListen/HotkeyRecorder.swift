import AppKit
import SwiftUI

/// Shows the hotkey and records a new one from the keyboard. The keys are read by
/// the core (which sees left and right modifiers apart, and Fn); this view only
/// starts and stops the recording and shows its progress.
struct HotkeyRecorder: View {
    @Environment(AppModel.self) private var model
    @Binding var hotkey: String

    /// Label of a hotkey recorded here that the core has not applied yet.
    @State private var recordedLabel: String?
    @State private var recording = false
    @State private var held = ""
    @State private var error: String?
    @State private var monitor: Any?

    private var shown: String {
        if recording { return held.isEmpty ? "Press the keys…" : held }
        return hotkey == model.hotkey ? model.hotkeyLabel : (recordedLabel ?? hotkey)
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            HStack(spacing: 8) {
                Text(shown)
                    .foregroundStyle(recording && held.isEmpty ? .secondary : .primary)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(
                        recording ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.07),
                        in: RoundedRectangle(cornerRadius: 6)
                    )
                    .accessibilityLabel("Current hotkey")
                    .accessibilityValue(shown)
                Button(recording ? "Cancel" : "Record…") {
                    if recording { stop() } else { start() }
                }
            }
            if let error {
                Text(error).font(.caption).foregroundStyle(.red)
            } else if recording {
                Text("Hold the keys, then let go. Esc cancels.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .task(id: recording) { await poll() }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification)) {
            _ in stop()
        }
        .onDisappear { stop() }
    }

    private func start() {
        error = nil
        Task {
            do {
                let _: HotkeyCapture = try await Core.call("capture_hotkey", ["on": true])
                held = ""
                recording = true
                // Keep the keys pressed while recording away from the window and menus.
                monitor = NSEvent.addLocalMonitorForEvents(
                    matching: [.keyDown, .keyUp, .flagsChanged]
                ) { _ in nil }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    /// Abandon a recording in progress.
    private func stop() {
        guard recording else { return }
        error = nil
        finish()
        Task {
            let _: HotkeyCapture? = try? await Core.call("capture_hotkey", ["on": false])
        }
    }

    private func finish() {
        recording = false
        held = ""
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }

    private func poll() async {
        while recording, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(60))
            guard recording,
                let status: HotkeyCapture = try? await Core.call("capture_status")
            else { continue }
            if let new = status.hotkey {
                recordedLabel = status.label
                hotkey = new
                error = nil
                finish()
            } else if !status.active {
                error = nil
                finish()  // cancelled with Esc
            } else {
                held = status.held
                if let message = status.error {
                    error = message
                } else if !held.isEmpty {
                    error = nil
                }
            }
        }
    }
}
