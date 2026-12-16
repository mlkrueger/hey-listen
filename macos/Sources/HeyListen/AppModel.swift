import AVFoundation
import AppKit
import ApplicationServices
import Observation

/// What to show for a state, in the menu bar and in the pill.
struct Look {
    var symbol: String
    var alert = false
    var title = ""
    var status: String
    var pill: String?
}

/// "KEY_RIGHTALT" -> "Right Option".
func keyLabel(_ name: String) -> String {
    switch name {
    case "KEY_FN": "Fn"
    case "KEY_RIGHTALT": "Right Option"
    case "KEY_RIGHTMETA": "Right Command"
    case "KEY_RIGHTCTRL": "Right Control"
    default: name
    }
}

func look(for state: String, hotkey: String) -> Look {
    switch state {
    case "recording":
        Look(symbol: "mic.fill", alert: true, status: "Listening", pill: "Listening…")
    case "locked":
        Look(
            symbol: "mic.fill", alert: true, title: "Hands-free",
            status: "Listening (hands-free)",
            pill: "Hands-free: tap \(keyLabel(hotkey)) to finish")
    case "processing":
        Look(symbol: "ellipsis.circle", status: "Transcribing", pill: "Transcribing…")
    case "unpasted":
        Look(
            symbol: "exclamationmark.circle", status: "Not pasted (no text field)",
            pill: "No text field selected. Click to copy")
    case "no_speech":
        Look(symbol: "mic", status: "Ready", pill: "Didn't hear any speech")
    case "copied":
        Look(symbol: "mic", status: "Ready", pill: "Copied. Paste with ⌘V")
    case "loading":
        Look(symbol: "arrow.down.circle", status: "Loading model")
    case "failed":
        Look(symbol: "exclamationmark.triangle", status: "Could not start")
    default:
        Look(symbol: "mic", status: "Ready")
    }
}

func copyToClipboard(_ text: String) {
    let board = NSPasteboard.general
    board.clearContents()
    board.setString(text, forType: .string)
}

enum Pane: String {
    case microphone = "Privacy_Microphone"
    case inputMonitoring = "Privacy_ListenEvent"
    case accessibility = "Privacy_Accessibility"

    func open() {
        let url = "x-apple.systempreferences:com.apple.preference.security?\(rawValue)"
        NSWorkspace.shared.open(URL(string: url)!)
    }
}

/// The app's live state: polls the Rust core and drives the menu bar, the pill
/// and the windows.
@MainActor
@Observable
final class AppModel {
    static let shared = AppModel()

    private(set) var tick = Tick(phase: "stopped", state: "loading")
    /// `tick.state`, or "copied" for a moment after the pill was clicked.
    private(set) var indicator = "loading"
    private(set) var permissions = Permissions(inputMonitoring: true, accessibility: true)
    private(set) var microphone = AVCaptureDevice.authorizationStatus(for: .audio)
    private(set) var info: Info?
    private(set) var stats: Stats?
    private(set) var recent: [Entry] = []
    /// Input Monitoring was missing when the app started; granting it usually
    /// needs a relaunch before the hotkey works.
    private(set) var needsRelaunchForHotkey = false

    private var timer: Timer?
    private var ticks = 0
    private var copiedUntil: Date?
    private let pill = Pill()

    var hotkey: String { tick.hotkey ?? "KEY_RIGHTALT" }
    var revision: Int { tick.revision ?? 0 }
    var ready: Bool { tick.phase == "ready" }
    var isRecording: Bool { indicator == "recording" || indicator == "locked" }
    var look: Look { HeyListen.look(for: indicator, hotkey: hotkey) }
    var permissionsGranted: Bool {
        permissions.inputMonitoring && permissions.accessibility && microphone == .authorized
    }
    var needsSetup: Bool { !ready || !permissionsGranted }

    func start() {
        guard timer == nil else { return }
        Core.start()
        info = try? Core.now("info")
        refreshPermissions()
        needsRelaunchForHotkey = !permissions.inputMonitoring
        pill.onClick = { [weak self] in self?.copyUnpasted() }
        let timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
        // Common modes, so the indicator keeps up while a menu is open.
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
        poll()
    }

    func retryStart() {
        Core.start()
    }

    private func poll() {
        ticks += 1
        if ticks % 10 == 0 && !permissionsGranted {
            refreshPermissions()
        }
        guard let new: Tick = try? Core.now("tick") else { return }
        let old = tick
        if new != old {
            tick = new
        }
        if new.revision != old.revision || new.phase != old.phase {
            Task { await refreshHome() }
        }

        var state = new.state
        if let until = copiedUntil {
            if Date() < until { state = "copied" } else { copiedUntil = nil }
        }
        if state != indicator {
            indicator = state
        }
        pill.show(state: state, text: HeyListen.look(for: state, hotkey: hotkey).pill)
    }

    func refreshPermissions() {
        if let p: Permissions = try? Core.now("permissions"), p != permissions {
            permissions = p
        }
        let mic = AVCaptureDevice.authorizationStatus(for: .audio)
        if mic != microphone {
            microphone = mic
        }
    }

    func refreshHome() async {
        guard ready else { return }
        if let s: Stats = try? await Core.call("stats", ["days": 30]), s != stats {
            stats = s
        }
        if let page: HistoryPage = try? await Core.call("history", ["limit": 5]),
            page.entries != recent
        {
            recent = page.entries
        }
    }

    // MARK: Actions

    func stopRecording() {
        let _: Ignored? = try? Core.now("stop")
    }

    func copyLast() {
        if let entry = recent.first {
            copyToClipboard(entry.text)
        }
    }

    private func copyUnpasted() {
        guard let reply: Unpasted = try? Core.now("take_unpasted"), let text = reply.text else {
            return
        }
        copyToClipboard(text)
        copiedUntil = Date().addingTimeInterval(1.8)
    }

    func requestMicrophone() {
        if microphone == .notDetermined {
            AVCaptureDevice.requestAccess(for: .audio) { _ in
                Task { @MainActor in self.refreshPermissions() }
            }
        } else {
            Pane.microphone.open()
        }
    }

    func requestInputMonitoring() {
        // Adds the app to the list (and prompts the first time); the switch itself
        // is the user's to flip.
        if !CGRequestListenEventAccess() {
            Pane.inputMonitoring.open()
        }
    }

    func requestAccessibility() {
        let prompt = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true]
        if !AXIsProcessTrustedWithOptions(prompt as CFDictionary) {
            Pane.accessibility.open()
        }
    }

    func relaunch() {
        let task = Process()
        task.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        task.arguments = ["-n", Bundle.main.bundlePath]
        try? task.run()
        NSApp.terminate(nil)
    }
}
