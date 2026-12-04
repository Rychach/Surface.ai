import AVFoundation
import AppKit
import CoreLocation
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

final class AppDelegate: NSObject, NSApplicationDelegate, CLLocationManagerDelegate {
    private var hotKey: GlobalHotKey?
    private let locationManager = CLLocationManager()

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Control-Option-M from any app starts or ends a conversation with Marie.
        hotKey = GlobalHotKey(keyCode: GlobalHotKey.keyM, modifiers: GlobalHotKey.controlOption) {
            MarieController.shared.toggleTalk()
        }
        askForPermissions()
    }

    /// Asks for the microphone and location as soon as Surface opens, so the
    /// macOS prompts appear up front and not in the middle of a first call or
    /// a first look at the Ride map. macOS shows each prompt once; after
    /// that the answer is kept (and can be changed in System Settings).
    private func askForPermissions() {
        // Bring Surface forward first: macOS shows these prompts over the active app.
        NSApp.activate(ignoringOtherApps: true)
        AVCaptureDevice.requestAccess(for: .audio) { [weak self] _ in
            DispatchQueue.main.async { self?.recordPermissions() }
        }
        locationManager.delegate = self
        if locationManager.authorizationStatus == .notDetermined {
            locationManager.requestWhenInUseAuthorization()
        }
        recordPermissions()
    }

    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        recordPermissions()
    }

    /// Keeps the current answers where they can be checked from outside the
    /// app (`defaults read com.cloudsurf.surface.mac permissions`).
    private func recordPermissions() {
        let microphone: String
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: microphone = "allowed"
        case .denied: microphone = "denied"
        case .restricted: microphone = "restricted"
        default: microphone = "not asked yet"
        }
        let location: String
        switch locationManager.authorizationStatus {
        case .authorizedAlways, .authorized: location = "allowed"
        case .denied: location = CLLocationManager.locationServicesEnabled() ? "denied" : "location services are off"
        case .restricted: location = "restricted"
        default: location = "not asked yet"
        }
        UserDefaults.standard.set(["microphone": microphone, "location": location], forKey: "permissions")
    }

    /// Closing the window keeps Surface in the menu bar, so the shortcut still works.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}
