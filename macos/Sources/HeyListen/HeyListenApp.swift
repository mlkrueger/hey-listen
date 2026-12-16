import AppKit
import SwiftUI

@main
struct HeyListenApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model = AppModel.shared

    var body: some Scene {
        Window("hey-listen", id: "main") {
            MainView()
                .environment(model)
                .frame(minWidth: 720, minHeight: 480)
        }
        .defaultSize(width: 900, height: 640)
        .commands {
            // One window; "New Window" has nothing to make.
            CommandGroup(replacing: .newItem) {}
            CommandGroup(after: .appInfo) {
                Button("Check for Updates…") { Updates.shared.check() }
                    .disabled(!Updates.shared.canCheck)
            }
        }

        SwiftUI.Settings {
            SettingsView()
                .environment(model)
        }

        MenuBarExtra {
            MenuBarMenu()
                .environment(model)
        } label: {
            MenuBarLabel(look: model.look)
        }
    }
}

/// The menu bar icon: a microphone, red while recording.
private struct MenuBarLabel: View {
    let look: Look

    var body: some View {
        HStack(spacing: 4) {
            Image(nsImage: image)
            if !look.title.isEmpty {
                Text(look.title)
            }
        }
        .accessibilityLabel("hey-listen: \(look.status)")
    }

    /// The app's own menu bar mark, at menu bar size whatever the file's DPI says.
    private static let mark: NSImage? = {
        guard let image = NSImage(named: "ListenTemplate")?.copy() as? NSImage else {
            return nil
        }
        image.size = NSSize(width: 18, height: 18)
        return image
    }()

    private var image: NSImage {
        // Our own mark when idle or listening; a system symbol for the in-between
        // states (transcribing, not pasted, loading), which say what is going on.
        let ownMark = look.symbol == "mic" || look.symbol == "mic.fill"
        let base =
            (ownMark ? Self.mark : nil)
            ?? NSImage(systemSymbolName: look.symbol, accessibilityDescription: nil)
            ?? NSImage(systemSymbolName: "mic", accessibilityDescription: nil)
            ?? NSImage()
        guard look.alert else {
            base.isTemplate = true
            return base
        }
        // Red while recording: fill the mark's shape with the colour.
        let image = NSImage(size: base.size, flipped: false) { rect in
            base.draw(in: rect)
            NSColor.systemRed.set()
            rect.fill(using: .sourceAtop)
            return true
        }
        image.isTemplate = false
        return image
    }
}

private struct MenuBarMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        Text("hey-listen: \(model.look.status)")
        Divider()
        Button("Stop Recording") { model.stopRecording() }
            .disabled(!model.isRecording)
        Button("Copy Last Dictation") { model.copyLast() }
            .disabled(model.recent.isEmpty)
        Divider()
        Button("Open hey-listen") {
            AppDelegate.comeForward()
            openWindow(id: "main")
        }
        Button("Settings…") {
            AppDelegate.comeForward()
            openSettings()
        }
        .keyboardShortcut(",")
        if Updates.shared.available {
            Button(Updates.shared.updateWaiting ? "Update Available…" : "Check for Updates…") {
                Updates.shared.check()
            }
            .disabled(!Updates.shared.canCheck)
        }
        Divider()
        Button("Quit hey-listen") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        AppModel.shared.start()
        Updates.shared.start()
        if LoginItem.launchedAtLogin {
            // Started with the Mac: stay in the menu bar, no window.
            DispatchQueue.main.async {
                for window in NSApp.windows where window.canBecomeMain {
                    window.close()
                }
            }
        }

        // In the Dock only while a window is open; otherwise just the menu bar icon.
        let center = NotificationCenter.default
        center.addObserver(
            forName: NSWindow.didBecomeKeyNotification, object: nil, queue: .main
        ) { note in
            guard let window = note.object as? NSWindow, window.canBecomeMain else { return }
            if NSApp.activationPolicy() != .regular {
                NSApp.setActivationPolicy(.regular)
            }
        }
        center.addObserver(
            forName: NSWindow.willCloseNotification, object: nil, queue: .main
        ) { note in
            guard let closing = note.object as? NSWindow, closing.canBecomeMain else { return }
            DispatchQueue.main.async {
                let open = NSApp.windows.contains {
                    $0 !== closing && $0.isVisible && $0.canBecomeMain
                }
                if !open {
                    NSApp.setActivationPolicy(.accessory)
                }
            }
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        // Leave without running C++ static destructors: whisper.cpp's Metal backend
        // aborts in its own when a model is still loaded. Nothing is left to flush;
        // history, settings and the log are written as they change.
        _exit(0)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    /// Clicking the Dock icon (or opening the app again) brings the window back.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        true
    }

    @MainActor
    static func comeForward() {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }
}
