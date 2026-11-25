import AVFoundation
import Speech

/// Recognises the wake phrase ("Hey Marie") on the phone itself, using
/// Apple's on-device speech recognizer, so nothing leaves the device while the
/// assistant is waiting to be woken.
///
/// It shares the voice session's microphone feed: the session passes every
/// microphone buffer to `feed(_:)`. If on-device recognition isn't available
/// or permitted, `canRunOnDevice` is false and the session falls back to the
/// server detecting the phrase instead.
final class WakeWordListener: @unchecked Sendable {
    private let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US"))
    private let lock = NSLock()
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var running = false
    private var generation = 0

    /// Called (off the main thread) when the wake phrase is heard.
    var onWake: (@Sendable () -> Void)?

    /// True when the recognizer works fully on-device and the rider allowed it.
    static var canRunOnDevice: Bool {
        guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) else { return false }
        return recognizer.isAvailable
            && recognizer.supportsOnDeviceRecognition
            && SFSpeechRecognizer.authorizationStatus() == .authorized
    }

    static func requestAuthorization(_ completion: @escaping @Sendable (Bool) -> Void) {
        SFSpeechRecognizer.requestAuthorization { status in completion(status == .authorized) }
    }

    func start() {
        lock.lock(); defer { lock.unlock() }
        guard !running else { return }
        running = true
        beginRequestLocked()
    }

    func stop() {
        lock.lock(); defer { lock.unlock() }
        running = false
        generation += 1
        task?.cancel()
        request?.endAudio()
        task = nil
        request = nil
    }

    /// Hand the listener a microphone buffer (in the engine's native format).
    func feed(_ buffer: AVAudioPCMBuffer) {
        lock.lock()
        let current = request
        lock.unlock()
        current?.append(buffer)
    }

    // MARK: - Recognition loop

    private func beginRequestLocked() {
        guard running, let recognizer else { return }
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.shouldReportPartialResults = true
        request.requiresOnDeviceRecognition = true   // never fall back to Apple's servers
        request.taskHint = .search
        generation += 1
        let myGeneration = generation
        self.request = request
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            guard let self else { return }
            if let text = result?.bestTranscription.formattedString, WakePhrase.contains(text) {
                self.heardWakePhrase(generation: myGeneration)
                return
            }
            if error != nil || result?.isFinal == true {
                self.restart(afterGeneration: myGeneration)
            }
        }
    }

    private func heardWakePhrase(generation heard: Int) {
        lock.lock()
        guard running, heard == generation else { lock.unlock(); return }
        // Start fresh so the same words can't trigger twice.
        task?.cancel()
        request?.endAudio()
        beginRequestLocked()
        lock.unlock()
        onWake?()
    }

    private func restart(afterGeneration ended: Int) {
        // Recognition tasks end on their own (timeouts, errors); keep listening,
        // with a small delay so a persistent failure can't spin the CPU.
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.4) { [weak self] in
            guard let self else { return }
            self.lock.lock()
            if self.running, ended == self.generation {
                self.task = nil
                self.request = nil
                self.beginRequestLocked()
            }
            self.lock.unlock()
        }
    }
}

/// The same wake-phrase rule the server uses, so on-device and server-side
/// detection agree: a greeting word immediately followed by "Marie" (or a common mishearing).
enum WakePhrase {
    private static let greetings: Set<String> = ["hey", "hay", "hi", "okay", "ok", "yo"]
    private static let names: Set<String> = ["marie", "mary", "maria", "mari", "maree", "marie's"]

    static func contains(_ text: String) -> Bool {
        let cleaned = String(text.lowercased().map { $0.isLetter || $0.isNumber ? $0 : " " })
        let words = cleaned.split(separator: " ").map(String.init)
        if words.contains("heymarie") { return true }
        guard words.count >= 2 else { return false }
        for index in 0..<(words.count - 1) where greetings.contains(words[index]) && names.contains(words[index + 1]) {
            return true
        }
        return false
    }
}

/// Decides whether microphone audio goes to the server or stays on the phone.
/// While the assistant is waiting for the wake phrase, audio is only kept in a
/// short on-device lead-in buffer; when the phrase is heard, that lead-in is
/// released first so the start of "Hey Marie, open my garage" isn't lost.
final class UplinkRouter: @unchecked Sendable {
    private let lock = NSLock()
    private var streaming = true
    private var preroll: [Data] = []
    private var prerollBytes = 0
    private let maxPrerollBytes = 80_000   // 2.5 s of 16 kHz mono PCM16

    /// Returns the chunks to send right now (none while waiting).
    func route(_ data: Data) -> [Data] {
        lock.lock(); defer { lock.unlock() }
        if streaming { return [data] }
        preroll.append(data)
        prerollBytes += data.count
        while prerollBytes > maxPrerollBytes, !preroll.isEmpty {
            prerollBytes -= preroll.removeFirst().count
        }
        return []
    }

    /// Turn streaming on or off. Turning it on returns the buffered lead-in to send first.
    func setStreaming(_ on: Bool) -> [Data] {
        lock.lock(); defer { lock.unlock() }
        streaming = on
        let buffered = on ? preroll : []
        preroll = []
        prerollBytes = 0
        return buffered
    }
}
