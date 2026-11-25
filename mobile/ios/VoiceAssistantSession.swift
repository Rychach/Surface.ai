import AVFoundation
import AudioToolbox
import Combine
import CoreLocation
import Foundation
import UserNotifications
import Vapi
#if canImport(UIKit)
import UIKit
#endif

/// One line in the demo's live activity feed.
public struct VoiceActivity: Identifiable, Equatable {
    public enum Kind { case user, assistant, action, problem }
    public let id = UUID()
    public var kind: Kind
    public var title: String
    public var detail: String = ""
    public var icon: String = ""
}

/// A change the server asks the phone to carry out on the rider's behalf.
public struct VoiceDeviceCommand {
    public let action: String
    public let params: [String: Any]
}

/// A live, two-way voice conversation with Surface, run by Vapi.
///
/// Vapi handles the call audio (Krisp noise suppression, speech-to-text, the
/// Claude model, text-to-speech) over WebRTC. The Surface server keeps the
/// rider-specific parts: before a call the phone opens a voice session there
/// (`POST /api/voice/vapi/session`), which returns the Vapi assistant id and
/// public key plus a `surface_session` id that the call carries, so Vapi's
/// tool calls run for this rider. During the call the phone keeps the
/// rider's context and location current on the server and collects actions
/// the assistant asked it to carry out (open maps, switch screens, ...).
///
/// Hands-free: "Hey Marie" is recognised on the phone, with nothing sent
/// anywhere while it waits; a Vapi call starts only once the phrase is heard,
/// and the phone goes back to waiting when the call ends.
@MainActor
public final class VoiceAssistantSession: NSObject, ObservableObject {
    public enum State: Equatable {
        case idle
        case connecting
        case listening
        case speaking
        case error(String)
    }

    @Published public private(set) var state: State = .idle
    /// Conversation and actions, newest last. Drives the voice demo screen.
    @Published public private(set) var activity: [VoiceActivity] = []
    @Published public private(set) var signedInAs: String = ""
    /// "Hey Marie" hands-free mode: no call runs until the rider says the phrase.
    @Published public var handsFree: Bool = UserDefaults.standard.bool(forKey: "voice_hands_free") {
        didSet {
            guard handsFree != oldValue else { return }
            UserDefaults.standard.set(handsFree, forKey: "voice_hands_free")
            handsFreeChanged()
        }
    }
    /// True when "Hey Marie" is recognised on this phone, so nothing is sent while waiting.
    @Published public private(set) var wakeOnDevice: Bool = false
    /// Play a short chime when the assistant wakes up.
    @Published public var wakeChimeEnabled: Bool = (UserDefaults.standard.object(forKey: "voice_wake_chime") as? Bool) ?? true {
        didSet { UserDefaults.standard.set(wakeChimeEnabled, forKey: "voice_wake_chime") }
    }
    /// False while hands-free mode is waiting for the wake phrase.
    @Published public private(set) var isAwake: Bool = true

    /// Carries out a command the assistant asked the phone to run.
    public var onDeviceCommand: ((VoiceDeviceCommand) -> Void)?
    /// Supplies the profile / garage / settings snapshot the assistant reads.
    public var contextProvider: (() -> [String: Any])?

    private enum VoiceError: LocalizedError {
        case signedOut
        case server(String)
        case notConfigured

        var errorDescription: String? {
            switch self {
            case .signedOut: return "Sign in to use the voice assistant."
            case .server(let message): return message
            case .notConfigured: return "The Surface server isn't set up for voice yet (missing Vapi assistant or public key)."
            }
        }
    }

    private var serverURL = ""
    private var sessionToken = ""
    /// The rider turned the assistant on: a call is running or hands-free is waiting.
    private var isActive = false
    /// A Vapi call is connected.
    private var isReady = false
    private var vapi: Vapi?
    private var events: AnyCancellable?
    private var surfaceSession: String?
    private var commandPolling: Task<Void, Never>?
    private var pendingPhrase: String?

    private let wakeListener = WakeWordListener()
    private let wakeEngine = AVAudioEngine()
    private var wakeTapInstalled = false

    private let locationManager = CLLocationManager()
    private var lastLocation: CLLocation?
    private let http = URLSession(configuration: .ephemeral)

    public override init() {
        super.init()
        wakeListener.onWake = { [weak self] in
            Task { @MainActor in self?.handleLocalWake() }
        }
        locationManager.delegate = self
        locationManager.desiredAccuracy = kCLLocationAccuracyHundredMeters
        locationManager.distanceFilter = 25
        NavigationLinkOpener.shared.install()
    }

    /// Start talking to Surface. `serverURL` is the same Surface server address
    /// configured in Settings, e.g. `http://192.168.4.20:8787`.
    public func start(serverURL: String, sessionToken: String?) {
        guard state == .idle || isError else { return }
        guard let sessionToken, !sessionToken.isEmpty else {
            state = .error("Sign in to use the voice assistant.")
            return
        }
        self.serverURL = serverURL.trimmingCharacters(in: CharacterSet(charactersIn: "/ "))
        self.sessionToken = sessionToken
        isActive = true
        startLocationUpdates()
        if handsFree {
            prepareHandsFree()
        } else {
            beginCall(firstMessage: nil)
        }
    }

    public func stop() {
        isActive = false
        stopWakeListening()
        endCall()
        stopLocationUpdates()
        pendingPhrase = nil
        isAwake = true
        state = .idle
    }

    private var isError: Bool {
        if case .error = state { return true }
        return false
    }

    private func fail(_ message: String) {
        activity.append(VoiceActivity(kind: .problem, title: "Voice session problem", detail: message, icon: "exclamationmark.triangle.fill"))
        trimActivity()
        isActive = false
        stopWakeListening()
        endCall()
        stopLocationUpdates()
        state = .error(message)
    }

    // MARK: - Vapi call

    private func beginCall(firstMessage: String?) {
        guard isActive, vapi == nil else { return }
        state = .connecting
        isAwake = true
        Task {
            do {
                let opened = try await post("/api/voice/vapi/session", ["context": contextSnapshot()])
                guard let id = opened["surface_session"] as? String,
                      let assistantId = opened["assistant_id"] as? String, !assistantId.isEmpty,
                      let publicKey = opened["public_key"] as? String, !publicKey.isEmpty else {
                    throw VoiceError.notConfigured
                }
                guard isActive else { return }
                surfaceSession = id
                signedInAs = opened["signed_in_as"] as? String ?? ""

                let vapi = Vapi(publicKey: publicKey)
                self.vapi = vapi
                events = vapi.eventPublisher
                    .receive(on: DispatchQueue.main)
                    .sink { [weak self] event in self?.handle(event) }

                // `rider_memory` fills the end of Marie's instructions with what she
                // has learned about this rider; Vapi needs a value for every variable.
                let memory = (opened["rider_memory"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Nothing yet."
                // `rider_name` fills Marie's greeting: "Hello Ry! What can I do for you?"
                let firstName = (opened["first_name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "there"
                var overrides: [String: Any] = ["variableValues": ["surface_session": id, "rider_memory": memory, "rider_name": firstName]]
                if let firstMessage { overrides["firstMessage"] = firstMessage }
                _ = try await vapi.start(assistantId: assistantId, metadata: ["surface_session": id], assistantOverrides: overrides)
            } catch {
                fail(error.localizedDescription)
            }
        }
    }

    /// Ends the Vapi call (if any) and releases the server-side voice session.
    private func endCall() {
        commandPolling?.cancel()
        commandPolling = nil
        events = nil
        vapi?.stop()
        vapi = nil
        isReady = false
        if let id = surfaceSession {
            surfaceSession = nil
            Task { _ = try? await post("/api/voice/vapi/end", ["surface_session": id]) }
        }
    }

    private func handle(_ event: Vapi.Event) {
        switch event {
        case .callDidStart:
            isReady = true
            state = .listening
            startCommandPolling()
            refreshContext()
            if let phrase = pendingPhrase {
                pendingPhrase = nil
                say(phrase)
            }
        case .callDidEnd:
            endCall()
            if isActive && handsFree {
                // Back to waiting for "Hey Marie".
                prepareHandsFree()
            } else if !isError {
                isActive = false
                stopLocationUpdates()
                state = .idle
            }
        case .transcript(let transcript):
            guard transcript.transcriptType == .final else { return }
            appendTranscript(kind: transcript.role == .user ? .user : .assistant, fragment: transcript.transcript)
        case .speechUpdate(let update):
            guard isReady else { return }
            if update.role == .assistant {
                state = update.status == .started ? .speaking : .listening
            }
        case .userInterrupted:
            if state == .speaking { state = .listening }
        case .toolCalls(let calls):
            for call in calls.toolCallList {
                guard case .object(let fields) = call,
                      case .object(let function)? = fields["function"],
                      case .string(let name)? = function["name"] else { continue }
                let args = Self.arguments(from: function["arguments"])
                recordToolEvent(name: name, args: args, result: [:])
            }
        case .error(let error):
            fail(error.localizedDescription)
        default:
            break
        }
    }

    /// Tool arguments arrive as an object or as a JSON-encoded string.
    private static func arguments(from value: JSONValue?) -> [String: Any] {
        switch value {
        case .object?:
            return (value.map(Self.plain) as? [String: Any]) ?? [:]
        case .string(let text)?:
            guard let data = text.data(using: .utf8) else { return [:] }
            return ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any]) ?? [:]
        default:
            return [:]
        }
    }

    private static func plain(_ value: JSONValue) -> Any {
        switch value {
        case .string(let text): return text
        case .number(let number): return number
        case .bool(let flag): return flag
        case .object(let fields): return fields.mapValues(plain)
        case .array(let items): return items.map(plain)
        @unknown default: return NSNull()
        }
    }

    /// Collects actions the assistant queued for the phone (Vapi can't push them).
    private func startCommandPolling() {
        commandPolling?.cancel()
        commandPolling = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, let id = self.surfaceSession else { return }
                if let reply = try? await self.post("/api/voice/vapi/commands", ["surface_session": id]),
                   let commands = reply["commands"] as? [[String: Any]], !commands.isEmpty {
                    for command in commands {
                        var params = command
                        params.removeValue(forKey: "type")
                        let action = (params.removeValue(forKey: "action") as? String) ?? ""
                        self.onDeviceCommand?(VoiceDeviceCommand(action: action, params: params))
                    }
                    self.refreshContext()
                }
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
        }
    }

    // MARK: - Activity feed

    /// Keeps growing the latest message from the same speaker instead of
    /// adding one row per sentence.
    private func appendTranscript(kind: VoiceActivity.Kind, fragment: String) {
        guard !fragment.isEmpty else { return }
        if let last = activity.last, last.kind == kind {
            var merged = last
            let needsSpace = !(last.title.last?.isWhitespace ?? true) && !(fragment.first?.isWhitespace ?? true) && !(fragment.first?.isPunctuation ?? false)
            merged.title += (needsSpace ? " " : "") + fragment
            activity[activity.count - 1] = merged
        } else {
            activity.append(VoiceActivity(kind: kind, title: fragment.trimmingCharacters(in: .whitespaces)))
        }
        trimActivity()
    }

    private func recordToolEvent(name: String, args: [String: Any], result: [String: Any]) {
        let item: VoiceActivity
        if let error = result["error"] as? String {
            item = VoiceActivity(kind: .problem, title: Self.actionTitle(name: name, args: args), detail: error, icon: "exclamationmark.triangle.fill")
        } else {
            item = VoiceActivity(kind: .action, title: Self.actionTitle(name: name, args: args), detail: Self.actionDetail(name: name, args: args, result: result), icon: Self.actionIcon(name: name))
        }
        activity.append(item)
        trimActivity()
    }

    private func trimActivity() {
        if activity.count > 60 { activity.removeFirst(activity.count - 60) }
    }

    static func actionTitle(name: String, args: [String: Any]) -> String {
        switch name {
        case "get_profile": return "Read your profile"
        case "get_garage": return "Checked your garage"
        case "get_device_settings": return "Read your app settings"
        case "get_ride_status": return "Checked ride status"
        case "open_screen": return "Opened the \((args["screen"] as? String) ?? "requested") screen"
        case "set_navigation_provider": return "Changed navigation app"
        case "set_speed_unit": return "Changed speed unit"
        case "set_camera_alerts": return "Updated camera alerts"
        case "set_overspeed_alerts": return "Updated overspeed alerts"
        case "call_emergency_contact": return "Calling your emergency contact"
        case "start_navigation": return "Started navigation"
        case "change_route": return "Changed the route"
        case "search_in_maps": return "Searched your maps app"
        case "save_place": return "Saved a place"
        case "get_my_location": return "Checked your location"
        case "get_current_route": return "Checked your route"
        case "web_search": return "Searched the web"
        case "read_webpage": return "Read a web page"
        case "lookup_traffic_law": return "Checked California law"
        case "lookup_rider_aid": return "Checked your bike's rider aids"
        case "lookup_owner_manual": return "Checked your owner's manual"
        case "riding_coach": return "Riding coach"
        case "get_weather": return "Checked the weather"
        case "report_road_hazard": return "Reported a road hazard"
        case "mute_safety_alerts": return "Muted spoken alerts"
        case "unmute_safety_alerts": return "Unmuted spoken alerts"
        default: return name
        }
    }

    static func actionDetail(name: String, args: [String: Any], result: [String: Any]) -> String {
        switch name {
        case "start_navigation", "change_route":
            if let note = result["provider_note"] as? String { return note }
            if let destination = (result["destination"] as? String) ?? (args["destination"] as? String) {
                return "\((result["opened_in"] as? String) ?? "Maps") · \(destination)"
            }
            return ""
        case "search_in_maps":
            return "\((result["opened_in"] as? String) ?? "Maps") · \((result["search"] as? String) ?? (args["query"] as? String) ?? "")"
        case "save_place":
            return "\((result["saved"] as? String) ?? (args["name"] as? String) ?? ""): \((result["address"] as? String) ?? (args["address"] as? String) ?? "")"
        case "get_my_location":
            return (result["near"] as? String) ?? ""
        case "web_search":
            let query = (args["query"] as? String) ?? ""
            let source = (result["source"] as? String).map { " · \($0)" } ?? ""
            return "“\(query)”\(source)"
        case "read_webpage":
            return (args["url"] as? String).flatMap { URL(string: $0)?.host } ?? ""
        case "get_weather":
            return (args["place"] as? String) ?? "Your location"
        case "set_navigation_provider", "set_speed_unit", "set_camera_alerts", "set_overspeed_alerts", "open_screen":
            return "Sent to your phone"
        case "report_road_hazard":
            return "Logged at your current location"
        case "get_ride_status":
            if let speed = result["speed_kmh"] as? Double { return String(format: "%.0f km/h", speed) }
            return (result["message"] as? String) ?? ""
        default:
            return ""
        }
    }

    static func actionIcon(name: String) -> String {
        switch name {
        case "get_profile": return "person.crop.circle.fill"
        case "get_garage": return "shippingbox.fill"
        case "get_device_settings": return "gearshape.fill"
        case "get_ride_status": return "speedometer"
        case "open_screen": return "rectangle.portrait.on.rectangle.portrait.fill"
        case "set_navigation_provider": return "map.fill"
        case "set_speed_unit": return "gauge.with.dots.needle.67percent"
        case "set_camera_alerts", "set_overspeed_alerts": return "bell.badge.fill"
        case "call_emergency_contact": return "phone.fill"
        case "start_navigation": return "location.fill"
        case "change_route": return "arrow.triangle.turn.up.right.diamond.fill"
        case "search_in_maps": return "map.fill"
        case "save_place": return "mappin.circle.fill"
        case "get_my_location": return "location.circle.fill"
        case "get_current_route": return "arrow.triangle.branch"
        case "web_search": return "magnifyingglass"
        case "read_webpage": return "doc.text.fill"
        case "lookup_traffic_law": return "building.columns.fill"
        case "lookup_rider_aid": return "gauge.with.dots.needle.bottom.50percent"
        case "lookup_owner_manual": return "book.closed.fill"
        case "riding_coach": return "figure.outdoor.cycle"
        case "get_weather": return "cloud.sun.fill"
        case "report_road_hazard": return "exclamationmark.triangle.fill"
        case "mute_safety_alerts": return "speaker.slash.fill"
        case "unmute_safety_alerts": return "speaker.wave.2.fill"
        default: return "wand.and.stars"
        }
    }

    // MARK: - Messages to the assistant and server

    /// Sends the profile / garage / settings snapshot, with the phone's
    /// location, so "near me" answers use where the rider is.
    public func refreshContext() {
        guard let id = surfaceSession else { return }
        let snapshot = contextSnapshot()
        Task { _ = try? await post("/api/voice/vapi/context", ["surface_session": id, "context": snapshot]) }
    }

    private func contextSnapshot() -> [String: Any] {
        var snapshot = contextProvider?() ?? [:]
        if let location = lastLocation {
            snapshot["location"] = [
                "latitude": location.coordinate.latitude,
                "longitude": location.coordinate.longitude,
                "accuracy_m": location.horizontalAccuracy,
                "speed_kmh": max(location.speed, 0) * 3.6,
                "timestamp_unix": Int(location.timestamp.timeIntervalSince1970),
            ]
        }
        return snapshot
    }

    /// Speaks a phrase to the assistant as if the rider had said it. Used by
    /// the demo's tap-to-try examples; queued until the call is connected.
    public func say(_ phrase: String) {
        guard isReady, let vapi else {
            pendingPhrase = phrase
            return
        }
        Task {
            do {
                try await vapi.send(message: VapiMessage(type: "add-message", role: "user", content: phrase))
            } catch {
                activity.append(VoiceActivity(kind: .problem, title: "Couldn't send that", detail: error.localizedDescription, icon: "exclamationmark.triangle.fill"))
            }
        }
    }

    public func clearActivity() { activity.removeAll() }

    private func post(_ path: String, _ body: [String: Any]) async throws -> [String: Any] {
        guard let url = URL(string: serverURL + path) else { throw VoiceError.server("The Surface server URL is invalid.") }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("Bearer \(sessionToken)", forHTTPHeaderField: "Authorization")
        request.httpBody = try JSONSerialization.data(withJSONObject: body)
        request.timeoutInterval = 15
        let (data, response) = try await http.data(for: request)
        let reply = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any]) ?? [:]
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 { throw VoiceError.signedOut }
        guard (200..<300).contains(status) else {
            throw VoiceError.server((reply["error"] as? String) ?? "The Surface server returned \(status).")
        }
        return reply
    }

    // MARK: - Hands-free ("Hey Marie")

    private func handsFreeChanged() {
        guard isActive, !isReady, vapi == nil else { return }
        if handsFree {
            prepareHandsFree()
        } else {
            stopWakeListening()
            beginCall(firstMessage: nil)
        }
    }

    private func prepareHandsFree() {
        // Hands-free runs with the app in the background; a notification is how
        // iOS lets the assistant offer to open the maps app from there.
        NavigationLinkOpener.shared.requestPermission()
        WakeWordListener.requestAuthorization { [weak self] _ in
            Task { @MainActor in self?.waitForWakePhrase() }
        }
    }

    /// Listens on the phone for "Hey Marie". Nothing leaves the phone meanwhile.
    private func waitForWakePhrase() {
        guard isActive, vapi == nil else { return }
        guard WakeWordListener.canRunOnDevice else {
            // Without on-device recognition, run an ordinary call instead.
            wakeOnDevice = false
            beginCall(firstMessage: nil)
            return
        }
        do {
            #if os(iOS)
            let audioSession = AVAudioSession.sharedInstance()
            try audioSession.setCategory(.playAndRecord, mode: .measurement, options: [.allowBluetoothHFP, .defaultToSpeaker])
            try audioSession.setActive(true)
            #endif
            let input = wakeEngine.inputNode
            let format = input.outputFormat(forBus: 0)
            // A 0 Hz / 0 channel format (simulator, a Bluetooth route switching)
            // would make installTap raise an exception.
            guard format.sampleRate > 0, format.channelCount > 0 else {
                fail("No microphone input is available. Check microphone access and the audio route, then try again.")
                return
            }
            if !wakeTapInstalled {
                input.installTap(onBus: 0, bufferSize: 2_048, format: format) { [wakeListener] buffer, _ in
                    wakeListener.feed(buffer)
                }
                wakeTapInstalled = true
            }
            try wakeEngine.start()
            wakeListener.start()
            wakeOnDevice = true
            isAwake = false
            state = .listening
        } catch {
            fail("Couldn't start listening for “Hey Marie”: \(error.localizedDescription)")
        }
    }

    private func stopWakeListening() {
        wakeListener.stop()
        if wakeTapInstalled {
            wakeEngine.inputNode.removeTap(onBus: 0)
            wakeTapInstalled = false
        }
        wakeEngine.stop()
        wakeOnDevice = false
    }

    /// "Hey Marie" was heard: hand the microphone to a Vapi call.
    private func handleLocalWake() {
        guard isActive, handsFree, wakeOnDevice, vapi == nil else { return }
        stopWakeListening()
        isAwake = true
        if wakeChimeEnabled { AudioServicesPlaySystemSound(1113) }
        beginCall(firstMessage: "Yes?")
    }

    // MARK: - Location

    private func startLocationUpdates() {
        switch locationManager.authorizationStatus {
        case .notDetermined:
            locationManager.requestWhenInUseAuthorization()
        case .authorizedWhenInUse, .authorizedAlways:
            locationManager.startUpdatingLocation()
        default:
            break
        }
    }

    private func stopLocationUpdates() {
        locationManager.stopUpdatingLocation()
    }
}

extension VoiceAssistantSession: CLLocationManagerDelegate {
    nonisolated public func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        Task { @MainActor in
            if self.isActive, [.authorizedWhenInUse, .authorizedAlways].contains(manager.authorizationStatus) {
                manager.startUpdatingLocation()
            }
        }
    }

    nonisolated public func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let location = locations.last else { return }
        Task { @MainActor in
            self.lastLocation = location
            self.refreshContext()
        }
    }

    nonisolated public func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {}
}

// MARK: - Opening the maps app

/// The only links the phone opens on the assistant's say-so: https links to the
/// three maps services. The server applies the same rule before it sends one.
enum NavigationLinkPolicy {
    static func allows(_ url: URL) -> Bool {
        guard url.scheme == "https", url.user == nil, url.password == nil, url.port == nil, let host = url.host else { return false }
        switch host {
        case "www.google.com": return url.path.hasPrefix("/maps")
        case "maps.apple.com": return true
        case "waze.com", "www.waze.com": return url.path.hasPrefix("/ul")
        default: return false
        }
    }
}

/// Named places the rider has saved by voice ("save my home as ..."), so the
/// assistant can later take them "home".
enum SavedPlaces {
    private static let key = "voice_places"

    static var all: [String: String] {
        (UserDefaults.standard.dictionary(forKey: key) as? [String: String]) ?? [:]
    }

    static func save(name: String, address: String) {
        let cleanName = name.lowercased().trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanAddress = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanName.isEmpty, !cleanAddress.isEmpty, cleanName.count <= 30, cleanAddress.count <= 200 else { return }
        var places = all
        places[cleanName] = cleanAddress
        UserDefaults.standard.set(places, forKey: key)
    }
}

/// Opens a maps link right away when the app is in front. iOS does not let a
/// background app launch another app, and hands-free mode usually runs while
/// the maps app is in front, so then it posts a notification the rider taps.
final class NavigationLinkOpener: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NavigationLinkOpener()
    private var installed = false

    func install() {
        guard !installed else { return }
        installed = true
        UNUserNotificationCenter.current().delegate = self
    }

    func requestPermission() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    @MainActor
    func open(_ url: URL, label: String) {
        guard NavigationLinkPolicy.allows(url) else { return }
        #if canImport(UIKit)
        if UIApplication.shared.applicationState == .active {
            UIApplication.shared.open(url)
            return
        }
        #endif
        let content = UNMutableNotificationContent()
        content.title = "Tap to open directions"
        content.body = label
        content.sound = .default
        content.userInfo = ["url": url.absoluteString]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler completionHandler: @escaping () -> Void) {
        if let text = response.notification.request.content.userInfo["url"] as? String, let url = URL(string: text) {
            Task { @MainActor in
                #if canImport(UIKit)
                if NavigationLinkPolicy.allows(url) { UIApplication.shared.open(url) }
                #endif
            }
        }
        completionHandler()
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
}
