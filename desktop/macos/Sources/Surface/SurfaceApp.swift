import AppKit
import SwiftUI

/// Surface for Mac: the Marie web app in a desktop window, plus a menu-bar
/// mic and a keyboard shortcut (Control-Option-M) that works from any app.
@main
struct SurfaceApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @StateObject private var marie = MarieController.shared

    var body: some Scene {
        Window("Surface", id: "main") {
            MarieWindow()
                .environmentObject(marie)
                .frame(minWidth: 380, idealWidth: 440, minHeight: 600, idealHeight: 820)
        }
        .defaultSize(width: 440, height: 820)
        .commands {
            CommandGroup(replacing: .newItem) {}
            CommandMenu("Marie") {
                Button("Talk to Marie") { marie.toggleTalk() }
                    .keyboardShortcut("m", modifiers: [.control, .option])
                Divider()
                Button("Reload") { marie.reload() }
                    .keyboardShortcut("r")
            }
        }

        MenuBarExtra {
            MenuBarContent().environmentObject(marie)
        } label: {
            Image(systemName: marie.inCall ? "waveform.circle.fill" : "waveform")
        }
    }
}

struct MenuBarContent: View {
    @EnvironmentObject private var marie: MarieController
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button(marie.inCall ? "End conversation" : "Talk to Marie  (⌃⌥M)") { marie.toggleTalk() }
        Button("Show Surface") {
            openWindow(id: "main")
            NSApp.activate(ignoringOtherApps: true)
        }
        Divider()
        Button("Quit Surface") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var hotKey: GlobalHotKey?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Control-Option-M from any app starts or ends a conversation with Marie.
        hotKey = GlobalHotKey(keyCode: GlobalHotKey.keyM, modifiers: GlobalHotKey.controlOption) {
            MarieController.shared.toggleTalk()
        }
    }

    /// Closing the window keeps Surface in the menu bar, so the shortcut still works.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}
