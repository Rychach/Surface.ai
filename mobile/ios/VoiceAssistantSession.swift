import AVFoundation
import Foundation
import UserNotifications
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

/// A live, two-way voice conversation with Surface's safety assistant,
/// streamed to the rider's Bluetooth-linked helmet speakers.
///
/// Captures the phone's microphone (letting iOS route from a connected
/// Bluetooth headset's mic when available), streams 16 kHz mono PCM16
/// audio to the Rust backend's voice bridge over a WebSocket, and plays
/// back Gemini's spoken response (24 kHz mono PCM16) through the same
/// Bluetooth-aware audio session.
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
    /// "Hey Surface" hands-free mode: the assistant stays quiet until it hears the phrase.
    @Published public var handsFree: Bool = UserDefaults.standard.bool(forKey: "voice_hands_free") {
        didSet {
            guard handsFree != oldValue else { return }
            UserDefaults.standard.set(handsFree, forKey: "voice_hands_free")
            sendJSON(["type": "hands_free", "enabled": handsFree])
            prepareWakeMode()
        }
    }
    /// True when "Hey Surface" is recognised on this phone, so nothing is sent while waiting.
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

    private var isReady = false
    private let wakeListener = WakeWordListener()
    private let uplink = UplinkRouter()
    private var pendingPhrase: String?
    private var settleTask: Task<Void, Never>?

    private let engine = AVAudioEngine()
    private let playerNode = AVAudioPlayerNode()
    private var webSocketTask: URLSessionWebSocketTask?
    private var session: URLSession?
    private var isTapInstalled = false

    /// 16 kHz mono PCM16, the format Gemini Live expects for microphone input.
    private let uplinkFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true)!
    /// 24 kHz mono PCM16, the format Gemini Live streams back.
    private let downlinkFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24_000, channels: 1, interleaved: true)!

    public override init() {
        super.init()
        engine.attach(playerNode)
        wakeListener.onWake = { [weak self] in
            Task { @MainActor in self?.handleLocalWake() }
        }
        NavigationLinkOpener.shared.install()
    }

    /// Start talking to Surface. `serverURL` is the same HUD server address
    /// configured in Settings, e.g. `http://192.168.4.20:8787`.
    public func start(serverURL: String, sessionToken: String?) {
        guard state == .idle || isError else { return }
        state = .connecting
        isReady = false

        do {
            try configureBluetoothAudioSession()
        } catch {
            state = .error("Could not configure audio: \(error.localizedDescription)")
            return
        }

        guard let wsURL = Self.voiceWebSocketURL(from: serverURL, handsFree: handsFree) else {
            state = .error("The HUD server URL is invalid.")
            return
        }

        let session = URLSession(configuration: .default)
        self.session = session
        var request = URLRequest(url: wsURL)
        if let sessionToken, !sessionToken.isEmpty {
            request.setValue("Bearer \(sessionToken)", forHTTPHeaderField: "Authorization")
        }
        let task = session.webSocketTask(with: request)
        webSocketTask = task
        task.resume()

        engine.connect(playerNode, to: engine.mainMixerNode, format: downlinkFormat)

        do {
            try engine.start()
        } catch {
            state = .error("Could not start audio engine: \(error.localizedDescription)")
            return
        }

        playerNode.play()
        installMicrophoneTap()
        receiveNextMessage()
        state = .listening
    }

    public func stop() {
        settleTask?.cancel()
        isReady = false
        isAwake = true
        wakeOnDevice = false
        wakeListener.stop()
        _ = uplink.setStreaming(true)
        pendingPhrase = nil
        webSocketTask?.cancel(with: .goingAway, reason: nil)
        webSocketTask = nil
        session = nil
        removeMicrophoneTap()
        playerNode.stop()
        engine.stop()
        #if os(iOS)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        #endif
        state = .idle
    }

    private var isError: Bool {
        if case .error = state { return true }
        return false
    }

    #if os(iOS)
    private func configureBluetoothAudioSession() throws {
        let audioSession = AVAudioSession.sharedInstance()
        try audioSession.setCategory(
            .playAndRecord,
            mode: .voiceChat,
            options: [.allowBluetoothHFP, .allowBluetoothA2DP, .defaultToSpeaker]
        )
        try audioSession.setActive(true)
    }
    #else
    private func configureBluetoothAudioSession() throws {}
    #endif

    private func installMicrophoneTap() {
        guard !isTapInstalled else { return }
        let input = engine.inputNode
        let inputFormat = input.outputFormat(forBus: 0)
        guard let converter = AVAudioConverter(from: inputFormat, to: uplinkFormat) else { return }

        input.installTap(onBus: 0, bufferSize: 2_048, format: inputFormat) { [weak self] buffer, _ in
            guard let self else { return }
            self.wakeListener.feed(buffer)
            let ratio = self.uplinkFormat.sampleRate / inputFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 16
            guard let converted = AVAudioPCMBuffer(pcmFormat: self.uplinkFormat, frameCapacity: capacity) else { return }

            var error: NSError?
            converter.convert(to: converted, error: &error) { _, outStatus in
                outStatus.pointee = .haveData
                return buffer
            }
            if error != nil { return }

            guard let channelData = converted.int16ChannelData?.pointee else { return }
            let data = Data(bytes: channelData, count: Int(converted.frameLength) * 2)
            // While waiting for "Hey Surface" on-device, audio stays on the phone.
            for chunk in self.uplink.route(data) { self.send(chunk) }
        }
        isTapInstalled = true
    }

    private func removeMicrophoneTap() {
        guard isTapInstalled else { return }
        engine.inputNode.removeTap(onBus: 0)
        isTapInstalled = false
    }

    private func send(_ data: Data) {
        webSocketTask?.send(.data(data)) { [weak self] error in
            if let error {
                Task { @MainActor in self?.state = .error(error.localizedDescription) }
            }
        }
    }

    private func receiveNextMessage() {
        webSocketTask?.receive { [weak self] result in
            guard let self else { return }
            Task { @MainActor in
                switch result {
                case .success(.data(let data)):
                    self.playDownlinkPCM(data)
                    self.noteSpeaking()
                    self.receiveNextMessage()
                case .success(.string(let text)):
                    self.handleServerEvent(text)
                    self.receiveNextMessage()
                case .success:
                    self.receiveNextMessage()
                case .failure(let error):
                    if self.webSocketTask?.closeCode == .policyViolation {
                        self.state = .error("Sign in to use the voice assistant.")
                    } else if self.state != .idle && !self.isError {
                        self.state = .error(error.localizedDescription)
                    }
                }
            }
        }
    }

    /// Shows "Speaking" while audio arrives and drops back to "Listening"
    /// once the reply has gone quiet.
    private func noteSpeaking() {
        state = .speaking
        settleTask?.cancel()
        settleTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard !Task.isCancelled, let self, self.state == .speaking else { return }
            self.state = .listening
        }
    }

    // MARK: - Server events

    private func handleServerEvent(_ text: String) {
        guard let data = text.data(using: .utf8),
              let event = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let type = event["type"] as? String else { return }
        switch type {
        case "ready":
            isReady = true
            signedInAs = event["signed_in_as"] as? String ?? ""
            refreshContext()
            prepareWakeMode()
            if let phrase = pendingPhrase {
                pendingPhrase = nil
                sendSay(phrase)
            }
        case "transcript":
            let role = event["role"] as? String
            appendTranscript(kind: role == "user" ? .user : .assistant, fragment: event["text"] as? String ?? "")
        case "tool_event":
            recordToolEvent(name: event["name"] as? String ?? "", args: event["args"] as? [String: Any] ?? [:], result: event["result"] as? [String: Any] ?? [:])
        case "device_command":
            var params = event
            params.removeValue(forKey: "type")
            let action = (params.removeValue(forKey: "action") as? String) ?? ""
            onDeviceCommand?(VoiceDeviceCommand(action: action, params: params))
            refreshContext()
        case "wake":
            let awake = (event["awake"] as? Bool) ?? true
            let wasAwake = isAwake
            isAwake = awake
            if handsFree, (event["hands_free"] as? Bool) == true {
                if awake {
                    wakeListener.stop()
                    flush(uplink.setStreaming(true))
                    if !wasAwake { playWakeChime() }
                } else if wakeOnDevice {
                    _ = uplink.setStreaming(false)
                    wakeListener.start()
                }
            }
        case "interrupted":
            // The rider talked over the assistant: drop any speech still queued.
            playerNode.stop()
            playerNode.play()
            if state == .speaking { state = .listening }
        case "error":
            let message = event["message"] as? String ?? "The voice session ended unexpectedly."
            activity.append(VoiceActivity(kind: .problem, title: "Voice session problem", detail: message, icon: "exclamationmark.triangle.fill"))
            state = .error(message)
        default:
            break
        }
    }

    /// Transcripts arrive in small fragments; keep growing the latest
    /// message from the same speaker instead of adding one row per fragment.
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
            return "\((result["opened_in"] as? String) ?? "Maps") · \((result["destination"] as? String) ?? "")"
        case "search_in_maps":
            return "\((result["opened_in"] as? String) ?? "Maps") · \((result["search"] as? String) ?? "")"
        case "save_place":
            return "\((result["saved"] as? String) ?? ""): \((result["address"] as? String) ?? "")"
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
        case "get_weather": return "cloud.sun.fill"
        case "report_road_hazard": return "exclamationmark.triangle.fill"
        case "mute_safety_alerts": return "speaker.slash.fill"
        case "unmute_safety_alerts": return "speaker.wave.2.fill"
        default: return "wand.and.stars"
        }
    }

    // MARK: - Messages to the server

    /// Re-sends the profile / garage / settings snapshot after anything changes.
    public func refreshContext() {
        guard isReady, let snapshot = contextProvider?() else { return }
        var payload = snapshot
        payload["type"] = "context"
        sendJSON(payload)
    }

    /// Speaks a phrase to the assistant as if the rider had said it. Used by
    /// the demo's tap-to-try examples; queued until the session is ready.
    public func say(_ phrase: String) {
        if isReady { sendSay(phrase) } else { pendingPhrase = phrase }
    }

    private func sendSay(_ phrase: String) {
        sendJSON(["type": "say", "text": phrase])
    }

    public func clearActivity() { activity.removeAll() }

    // MARK: - Wake phrase

    /// Ask for speech-recognition permission if hands-free is on, then pick
    /// on-device or server-side wake detection.
    private func prepareWakeMode() {
        if handsFree {
            // Hands-free runs with the app in the background; a notification is how
            // iOS lets the assistant offer to open the maps app from there.
            NavigationLinkOpener.shared.requestPermission()
            WakeWordListener.requestAuthorization { [weak self] _ in
                Task { @MainActor in self?.applyWakeMode() }
            }
        } else {
            applyWakeMode()
        }
    }

    private func applyWakeMode() {
        guard isReady else { return }
        if handsFree, WakeWordListener.canRunOnDevice {
            wakeOnDevice = true
            if !isAwake {
                _ = uplink.setStreaming(false)
                wakeListener.start()
            }
        } else {
            wakeOnDevice = false
            wakeListener.stop()
            flush(uplink.setStreaming(true))
        }
    }

    /// "Hey Surface" was heard on this phone. Wake the server and release the
    /// short lead-in audio so the start of the request isn't lost.
    private func handleLocalWake() {
        guard handsFree, wakeOnDevice else { return }
        wakeListener.stop()
        sendJSON(["type": "wake"])
        flush(uplink.setStreaming(true))
        if !isAwake {
            isAwake = true
            playWakeChime()
        }
    }

    private func flush(_ chunks: [Data]) {
        for chunk in chunks { send(chunk) }
    }

    /// A short rising two-note chime so the rider knows the assistant is listening.
    private func playWakeChime() {
        guard wakeChimeEnabled else { return }
        let rate = downlinkFormat.sampleRate
        let frames = Int(rate * 0.24)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: downlinkFormat, frameCapacity: AVAudioFrameCount(frames)),
              let samples = buffer.int16ChannelData?.pointee else { return }
        buffer.frameLength = AVAudioFrameCount(frames)
        for index in 0..<frames {
            let time = Double(index) / rate
            let first = time < 0.1
            let frequency = first ? 880.0 : 1318.5
            let local = first ? time : time - 0.1
            let envelope = min(1, local / 0.01) * max(0, 1 - local / 0.13)
            samples[index] = Int16(sin(2 * .pi * frequency * time) * envelope * 0.35 * 32767)
        }
        playerNode.scheduleBuffer(buffer)
    }

    private func sendJSON(_ object: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: object),
              let text = String(data: data, encoding: .utf8) else { return }
        webSocketTask?.send(.string(text)) { _ in }
    }

    private func playDownlinkPCM(_ data: Data) {
        let frameCount = AVAudioFrameCount(data.count / 2)
        guard frameCount > 0, let buffer = AVAudioPCMBuffer(pcmFormat: downlinkFormat, frameCapacity: frameCount) else { return }
        buffer.frameLength = frameCount
        data.withUnsafeBytes { raw in
            guard let source = raw.bindMemory(to: Int16.self).baseAddress,
                  let destination = buffer.int16ChannelData?.pointee else { return }
            destination.update(from: source, count: Int(frameCount))
        }
        playerNode.scheduleBuffer(buffer)
    }

    /// Converts the HUD server's HTTP base URL into the voice bridge's
    /// WebSocket URL on the adjacent port (HTTP port + 1 by default).
    static func voiceWebSocketURL(from serverURL: String, handsFree: Bool = false) -> URL? {
        guard let components = URLComponents(string: serverURL), let host = components.host else { return nil }
        let secure = components.scheme == "https"
        var voiceComponents = URLComponents()
        voiceComponents.scheme = secure ? "wss" : "ws"
        voiceComponents.host = host
        // A local server listens for voice on the next port (8787 -> 8788). A public
        // server behind a reverse proxy sends /voice to the voice port instead.
        if let port = components.port {
            voiceComponents.port = port + 1
        } else if secure {
            voiceComponents.path = "/voice"
        } else {
            voiceComponents.port = 8788
        }
        if handsFree { voiceComponents.queryItems = [URLQueryItem(name: "hands_free", value: "1")] }
        return voiceComponents.url
    }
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
