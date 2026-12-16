import AppKit
import SwiftUI

/// The on-screen marker while recording or transcribing: a small pill at the bottom
/// of the screen, above everything, on every Space and over full-screen apps.
@MainActor
final class Pill {
    var onClick: (() -> Void)?

    private var panel: PillPanel?
    private var host: NSHostingView<PillView>?
    private var shown: (state: String, text: String)?

    private static let bottomMargin: CGFloat = 28

    func show(state: String, text: String?) {
        guard let text else {
            if shown != nil {
                panel?.orderOut(nil)
                shown = nil
            }
            return
        }
        if let shown, shown == (state, text) { return }
        shown = (state, text)

        let panel = self.panel ?? makePanel()
        let view = PillView(text: text, fill: Self.fill(state))
        if let host {
            host.rootView = view
        } else {
            let host = NSHostingView(rootView: view)
            panel.contentView = host
            self.host = host
        }
        // Click-through, except when the click is what the pill asks for.
        panel.ignoresMouseEvents = state != "unpasted"
        let size = host?.fittingSize ?? NSSize(width: 200, height: 32)
        // The screen with keyboard focus, which is where the text will land.
        if let area = (NSScreen.main ?? NSScreen.screens.first)?.visibleFrame {
            let origin = NSPoint(
                x: area.midX - size.width / 2, y: area.minY + Self.bottomMargin)
            panel.setFrame(NSRect(origin: origin, size: size), display: true)
        }
        panel.orderFrontRegardless()
    }

    private static func fill(_ state: String) -> Color {
        switch state {
        case "unpasted": Color(.sRGB, red: 0.80, green: 0.42, blue: 0.04, opacity: 0.96)
        case "locked": Color(.sRGB, red: 0.78, green: 0.12, blue: 0.12, opacity: 0.95)
        case "recording": Color(.sRGB, red: 0.10, green: 0.10, blue: 0.11, opacity: 0.92)
        default: Color(.sRGB, red: 0.10, green: 0.10, blue: 0.11, opacity: 0.75)
        }
    }

    private func makePanel() -> PillPanel {
        // Non-activating, so even a click on it leaves focus with the app being
        // dictated into.
        let panel = PillPanel(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 32),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.level = .statusBar
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [
            .canJoinAllSpaces, .stationary, .ignoresCycle, .fullScreenAuxiliary,
        ]
        panel.onClick = { [weak self] in self?.onClick?() }
        self.panel = panel
        return panel
    }
}

private final class PillPanel: NSPanel {
    var onClick: (() -> Void)?

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    override func sendEvent(_ event: NSEvent) {
        if event.type == .leftMouseDown {
            onClick?()
        }
        super.sendEvent(event)
    }
}

private struct PillView: View {
    let text: String
    let fill: Color

    var body: some View {
        Text(text)
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(.white)
            .padding(.horizontal, 18)
            .frame(height: 32)
            .background(Capsule().fill(fill))
            .fixedSize()
    }
}
