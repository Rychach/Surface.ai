import AVFoundation
import Combine
import CoreLocation
import SwiftUI
import Charts

@main
struct CloudSurfApp: App {
    @StateObject private var model = CloudSurfAppModel()
    @StateObject private var history = RideHistoryStore()
    @AppStorage("surface.account.email") private var accountEmail = ""
    @AppStorage("surface.account.name") private var accountName = ""
    @AppStorage("cloudsurf.profile_name") private var profileName = ""
    @AppStorage("cloudsurf.motorcycle_id") private var motorcycleID = ""
    var body: some Scene {
        WindowGroup {
            if accountEmail.isEmpty {
                CloudSurfHomeView {
                    accountEmail = UserDefaults.standard.string(forKey: "surface.account.email") ?? ""
                    accountName = UserDefaults.standard.string(forKey: "surface.account.name") ?? ""
                }
            } else if profileName.isEmpty || motorcycleID.isEmpty {
                CloudSurfOnboardingView { name, bike in
                    profileName = name
                    motorcycleID = bike.id
                }
            } else {
                ContentView(model: model, history: history)
            }
        }
    }
}

final class CloudSurfAppModel: ObservableObject {
    @Published var locationStatus = "Ready to ride"
    @Published var serverURL = "http://127.0.0.1:8787"
    @Published var navigationProvider: NavigationProvider
    @Published var speedUnit = "km/h"
    @Published var cameraAlertsEnabled = true
    @Published var overspeedAlertsEnabled = true
    @Published var isRunning = false
    @Published var isServerReachable = false
    private let coyote = CoyoteBridge(verify: { _, _ in false })
    private let audio = HelmetAudioPlayer()
    private var locationService: CloudSurfLocationService?

    init() { serverURL = UserDefaults.standard.string(forKey: "server_url") ?? "http://127.0.0.1:8787"; navigationProvider = NavigationProvider(rawValue: UserDefaults.standard.string(forKey: "navigation_provider") ?? "apple_maps") ?? .appleMaps; speedUnit = UserDefaults.standard.string(forKey: "speed_unit") ?? "km/h"; cameraAlertsEnabled = UserDefaults.standard.object(forKey: "camera_alerts") as? Bool ?? true; overspeedAlertsEnabled = UserDefaults.standard.object(forKey: "overspeed_alerts") as? Bool ?? true }
    func saveSettings() { UserDefaults.standard.set(serverURL, forKey: "server_url"); UserDefaults.standard.set(navigationProvider.rawValue, forKey: "navigation_provider"); UserDefaults.standard.set(speedUnit, forKey: "speed_unit"); UserDefaults.standard.set(cameraAlertsEnabled, forKey: "camera_alerts"); UserDefaults.standard.set(overspeedAlertsEnabled, forKey: "overspeed_alerts") }
    func start() { guard let url = URL(string: serverURL), url.scheme != nil else { locationStatus = "Enter a valid server URL"; return }; saveSettings(); locationService = CloudSurfLocationService(serverURL: url, coyote: coyote, onTelemetry: { telemetry in Task { @MainActor in CloudSurfAssistantState.shared.updateLiveTelemetry(speedKmh: telemetry.gps.speedKmh, speedLimitKmh: telemetry.road.speedLimitKmh, surface: telemetry.surfaceObservation?.material, camera: telemetry.coyote?.kind); self.isServerReachable = true } }); locationService?.updateNavigationProvider(navigationProvider); locationService?.start(); isRunning = true; locationStatus = "Connected · \(navigationProvider.label)" }
    func stop() { locationService?.stop(); audio.stop(); isRunning = false; locationStatus = "Ready to ride" }
    func playAlertAudio() { guard let url = URL(string: serverURL + "/api/alert-audio") else { return }; var request = URLRequest(url: url); if let token = SessionTokenStore().token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }; URLSession.shared.dataTask(with: request) { data, _, _ in guard let data, let envelope = try? JSONDecoder().decode(AudioEnvelope.self, from: data), let encoded = envelope.pcmBase64, let pcm = Data(base64Encoded: encoded) else { return }; DispatchQueue.main.async { try? self.audio.playGeminiPCM(pcm) } }.resume() }
}

struct AudioEnvelope: Codable { let pcmBase64: String?; enum CodingKeys: String, CodingKey { case pcmBase64 = "pcm_base64" } }

struct ContentView: View {
    @ObservedObject var model: CloudSurfAppModel
    @ObservedObject var history: RideHistoryStore
    @StateObject private var voiceAssistant = VoiceAssistantSession()
    @AppStorage("surface.account.email") private var accountEmail = ""
    @State private var tab = 1
    @State private var showingSettings = false
    @State private var showingMotorcycles = false
    @State private var showingMap = true
    @AppStorage("cloudsurf.motorcycle_id") private var motorcycleID = ""
    private let red = SurfaceTheme.accent
    private let surface = SurfaceTheme.panel

    var body: some View {
        ZStack { SurfaceTheme.background.ignoresSafeArea(); Group { if tab == 0 { DiscoverView() } else if tab == 1 { rideView } else if tab == 2 { profileView } else if tab == 4 { VoiceDemoView(voice: voiceAssistant, start: { startVoiceAssistant() }, stop: { voiceAssistant.stop() }) } else { GarageView() } } }
        .preferredColorScheme(.dark)
        .safeAreaInset(edge: .bottom) { bottomBar }
        .sheet(isPresented: $showingSettings) { SettingsView(model: model) }
        .overlay(alignment: .bottomTrailing) {
            // The assistant is one tap away on every screen except its own.
            if tab != 4 {
                VoiceFloatingButton(voice: voiceAssistant, start: { startVoiceAssistant() }, stop: { voiceAssistant.stop() })
                    .padding(.trailing, 16)
                    .padding(.bottom, 92)
            }
        }
        .onAppear {
            voiceAssistant.contextProvider = { voiceContext() }
            voiceAssistant.onDeviceCommand = { command in handleVoiceCommand(command) }
            // Hands-free means ready without tapping: reconnect when the app opens.
            if voiceAssistant.handsFree, voiceAssistant.state == .idle { startVoiceAssistant() }
        }
    }

    private var rideView: some View { ScrollView { VStack(alignment: .leading, spacing: 14) { topBar("Ride", action: { showingSettings = true }); Button { showingMotorcycles = true } label: { HStack { VStack(alignment: .leading) { Text(selectedMotorcycle.name).font(.title3); Text(selectedMotorcycle.detail).font(.caption).foregroundStyle(.secondary) }; Spacer(); Image(systemName: "chevron.down") } }.buttonStyle(.plain); Picker("View", selection: $showingMap) { Text("Map").tag(true); Text("Dashboard").tag(false) }.pickerStyle(.segmented).tint(red); voiceAssistantCard; if showingMap { NavigationMapSearchView(provider: model.navigationProvider) } else { lastRide; metricGrid; safetyCard } }.padding(18) }.sheet(isPresented: $showingMotorcycles) { MotorcycleSelector(selectedID: $motorcycleID) } }
    private var voiceAssistantCard: some View {
        HStack(spacing: 12) {
            Image(systemName: voiceAssistantIcon)
                .foregroundStyle(voiceAssistantColor)
            VStack(alignment: .leading, spacing: 2) {
                Text("Talk to Marie").font(.subheadline.weight(.semibold))
                Text(voiceAssistantStatusText).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                toggleVoiceAssistant()
            } label: {
                Image(systemName: voiceAssistant.state == .idle ? "mic.fill" : "mic.slash.fill")
                    .padding(10)
                    .background(voiceAssistantColor)
                    .foregroundStyle(.white)
                    .clipShape(Circle())
            }
        }
        .padding(14)
        .background(surface)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
    private func toggleVoiceAssistant() {
        if voiceAssistant.state == .idle {
            startVoiceAssistant()
        } else {
            voiceAssistant.stop()
        }
    }

    private func startVoiceAssistant() {
        voiceAssistant.start(serverURL: model.serverURL, sessionToken: SessionTokenStore().token)
    }

    /// The snapshot the voice assistant reads when asked about the rider's
    /// profile, garage, or settings. Re-sent whenever a command changes them.
    private func voiceContext() -> [String: Any] {
        let profile = RiderProfileStore().profile
        let garage = GarageStore()
        return [
            "profile": [
                "name": profile.name, "phone": profile.phone, "email": profile.email,
                "emergency_name": profile.emergencyName, "emergency_phone": profile.emergencyPhone
            ],
            "garage": garage.motorcycles.map { ["name": "\($0.make) \($0.model)", "make": $0.make, "model": $0.model, "year": $0.year] },
            "helmets": garage.helmets.map { ["name": "\($0.brand) \($0.model)", "brand": $0.brand, "model": $0.model] },
            "places": SavedPlaces.all,
            "settings": [
                "navigation_provider": model.navigationProvider.rawValue,
                "speed_unit": model.speedUnit,
                "camera_alerts": model.cameraAlertsEnabled,
                "overspeed_alerts": model.overspeedAlertsEnabled
            ]
        ]
    }

    /// Carries out a change the voice assistant asked for. Only a fixed set
    /// of actions is honored; anything else is ignored.
    private func handleVoiceCommand(_ command: VoiceDeviceCommand) {
        switch command.action {
        case "open_screen":
            switch command.params["screen"] as? String {
            case "discover": tab = 0
            case "ride": tab = 1
            case "profile": tab = 2
            case "garage": tab = 3
            case "voice": tab = 4
            case "settings": showingSettings = true
            default: break
            }
        case "set_speed_unit":
            if let unit = command.params["unit"] as? String, ["km/h", "mph"].contains(unit) {
                model.speedUnit = unit
                model.saveSettings()
            }
        case "set_navigation_provider":
            if let raw = command.params["provider"] as? String, let provider = NavigationProvider(rawValue: raw) {
                model.navigationProvider = provider
                model.saveSettings()
            }
        case "set_camera_alerts":
            if let enabled = command.params["enabled"] as? Bool {
                model.cameraAlertsEnabled = enabled
                model.saveSettings()
            }
        case "set_overspeed_alerts":
            if let enabled = command.params["enabled"] as? Bool {
                model.overspeedAlertsEnabled = enabled
                model.saveSettings()
            }
        case "open_url":
            if let text = command.params["url"] as? String, let url = URL(string: text) {
                NavigationLinkOpener.shared.open(url, label: (command.params["label"] as? String) ?? "Open directions")
            }
        case "save_place":
            if let name = command.params["name"] as? String, let address = command.params["address"] as? String {
                SavedPlaces.save(name: name, address: address)
            }
        case "call_emergency_contact":
            let number = RiderProfileStore().profile.emergencyPhone.filter { $0.isNumber || $0 == "+" }
            if !number.isEmpty, let url = URL(string: "tel://\(number)") {
                UIApplication.shared.open(url)
            }
        default:
            break
        }
    }
    private var voiceAssistantStatusText: String {
        switch voiceAssistant.state {
        case .idle: return "Tap to start a live conversation through your Bluetooth headset."
        case .connecting: return "Connecting…"
        case .listening: return "Listening—speak into your helmet mic."
        case .speaking: return "Marie is speaking."
        case .error(let message): return message
        }
    }
    private var voiceAssistantIcon: String {
        switch voiceAssistant.state {
        case .idle: return "waveform"
        case .connecting: return "waveform.circle"
        case .listening: return "waveform.badge.mic"
        case .speaking: return "waveform.badge.plus"
        case .error: return "exclamationmark.triangle.fill"
        }
    }
    private var voiceAssistantColor: Color {
        switch voiceAssistant.state {
        case .idle: return .secondary
        case .connecting: return .orange
        case .listening, .speaking: return red
        case .error: return .red
        }
    }
    private var selectedMotorcycle: MotorcycleOption { CloudSurfMotorcycles.options.first(where: { $0.id == motorcycleID }) ?? CloudSurfMotorcycles.options[0] }
    private var lastRide: some View { VStack(alignment: .leading, spacing: 14) { Text("Last Ride").font(.title3); HStack { Text("Distance").foregroundStyle(.secondary); Spacer(); Text("37.2 miles").font(.title3.bold()); Text("01:15h").font(.caption).foregroundStyle(.secondary) } }.padding(18).frame(maxWidth: .infinity, alignment: .leading).background(surface).clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous)) }
    private var metricGrid: some View { HStack(spacing: 10) { MetricCard(title: "Lean Angle", value: "13° right", icon: "triangle.fill", color: red); MetricCard(title: "Power", value: "143 hp", icon: "engine.combustion", color: .white); MetricCard(title: "Acceleration", value: "0.33 g", icon: "gauge.with.dots.needle.67percent", color: .white) } }
    private var safetyCard: some View { HStack { Image(systemName: "shield.checkered").foregroundStyle(.green); VStack(alignment: .leading) { Text("Safety rating"); Text("\(history.currentRating) / 10").font(.headline) }; Spacer(); Button { model.playAlertAudio() } label: { Image(systemName: "play.fill").padding(10).background(red).clipShape(Circle()) } }.padding(16).background(surface).clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous)) }
    private var profileView: some View { NavigationStack { List { Section("Profile") { NavigationLink { RiderProfileView() } label: { Label("Rider profile", systemImage: "person.crop.circle") }; NavigationLink { MarieMemoryView() } label: { Label("What Marie knows", systemImage: "brain.head.profile") }; NavigationLink { GarageView() } label: { Label("Enter my garage", systemImage: "shippingbox.fill") }; NavigationLink { MaintenanceView() } label: { Label("Maintenance", systemImage: "wrench.and.screwdriver.fill") }; Text("Navigation: \(model.navigationProvider.label)"); Text("Safety rating: \(history.currentRating) / 10") }; Section("Garage") { NavigationLink("My Garage") { GarageView() } }; Section("Safety") { NavigationLink { RiderSafetyDemoView() } label: { Label("Rider safety demo", systemImage: "shield.lefthalf.filled") } }; Section("Activity") { NavigationLink("Ride history") { RideHistoryView(history: history) }; NavigationLink("Safety details") { SafetyView(history: history) } }; Section { Button("Settings") { showingSettings = true } } }.navigationTitle("Profile") } }
    private func topBar(_ title: String, action: @escaping () -> Void) -> some View { HStack { Text(title).font(.system(size: 34, weight: .bold, design: .rounded)); Spacer(); Button(action: action) { Image(systemName: "slider.horizontal.3").font(.headline) }.surfaceIconButton() } }
    private var bottomBar: some View { HStack { BottomItem(title: "Home", icon: "house.fill", selected: false, color: red) { signOut() }; Spacer(); BottomItem(title: "Discover", icon: "binoculars.fill", selected: tab == 0, color: red) { tab = 0 }; Spacer(); BottomItem(title: "Ride", icon: "motorcycle.fill", selected: tab == 1, color: red) { tab = 1 }; Spacer(); BottomItem(title: "Garage", icon: "shippingbox.fill", selected: tab == 3, color: red) { tab = 3 }; Spacer(); BottomItem(title: "Voice", icon: "waveform", selected: tab == 4, color: red) { tab = 4 }; Spacer(); BottomItem(title: "Profile", icon: "person.fill", selected: tab == 2, color: red) { tab = 2 } }.padding(.horizontal, 18).padding(.top, 10).padding(.bottom, 12).background(SurfaceTheme.panel.opacity(0.98)) }
    private func signOut() {
        let store = SessionTokenStore()
        if let token = store.token {
            Task { await AuthClient(baseURL: model.serverURL).logout(token: token) }
        }
        store.clear()
        accountEmail = ""
    }
}

struct MetricCard: View {
     let title: String
    let value: String
    let icon: String
    let color: Color
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Image(systemName: icon).font(.title2).foregroundStyle(color)
            Text(value).font(.caption)
        }
        .padding(13)
        .frame(maxWidth: .infinity, minHeight: 130, alignment: .leading)
        .background(Color(red: 0.16, green: 0.15, blue: 0.18))
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

struct BottomItem: View {
    let title: String
    let icon: String
    let selected: Bool
    let color: Color
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: icon).font(.headline)
                Text(title).font(.caption2.weight(.semibold))
            }
            .frame(minWidth: 56, minHeight: SurfaceTheme.touchTarget)
            .foregroundStyle(selected ? color : .white.opacity(0.65))
        }
        .buttonStyle(.plain)
    }
}

struct DiscoverView: View {
    @State private var section = 0
    @AppStorage("navigation_provider") private var provider = "apple_maps"

    var body: some View {
        SurfaceScreen(title: "Discover", eyebrow: "Surface community") {
            Picker("Discover", selection: $section) {
                Text("Riders").tag(0)
                Text("Routes").tag(1)
                Text("Events").tag(2)
            }
            .pickerStyle(.segmented)
            .tint(SurfaceTheme.accent)

            if section == 1 && provider == "google_maps" {
                GoogleMapsSearchView()
            } else if section == 2 {
                CommunityView()
            } else {
                SurfaceEmptyState(
                    icon: section == 0 ? "person.3.fill" : "map.fill",
                    title: section == 0 ? "Riders near you" : "Popular routes",
                    message: "Connect an authorized community provider to discover public rides and groups."
                )
            }
        }
    }
}

struct EmptyDiscoverCard: View {
    let title: String
    let icon: String
    var body: some View {
        SurfaceEmptyState(icon: icon, title: title, message: "Connect an authorized community provider to discover public rides and groups.")
    }
}

struct SettingsView: View {
    @ObservedObject var model: CloudSurfAppModel
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            Form {
                Section("Navigation provider") {
                    Picker("Provider", selection: $model.navigationProvider) { ForEach(NavigationProvider.allCases) { Text($0.label).tag($0) } }
                    Picker("Speed unit", selection: $model.speedUnit) { Text("km/h").tag("km/h"); Text("mph").tag("mph") }
                }
                Section("Safety") { Toggle("Camera alerts", isOn: $model.cameraAlertsEnabled); Toggle("Overspeed alerts", isOn: $model.overspeedAlertsEnabled) }
                Section("Connection") {
                TextField("HUD server URL", text: $model.serverURL).autocorrectionDisabled()
                Text("Enter the HUD server's local address, e.g. http://192.168.4.20:8787").font(.caption).foregroundStyle(.secondary)
                Label(model.isServerReachable ? "Telemetry connected" : "Telemetry not connected", systemImage: model.isServerReachable ? "checkmark.circle.fill" : "wifi.slash").foregroundStyle(model.isServerReachable ? .green : .orange)
            }
            }
            .navigationTitle("Settings")
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { model.saveSettings(); dismiss() } } }
        }
    }
}

