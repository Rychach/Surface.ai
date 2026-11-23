import AVFoundation
import Foundation

public final class HelmetAudioPlayer {
    private let audioEngine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private var started = false

    public init() {
        audioEngine.attach(player)
    }

    public func start() throws {
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playback, mode: .voicePrompt, options: [.allowBluetoothHFP, .allowBluetoothA2DP])
        try session.setActive(true)
        #endif
        let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24000, channels: 1, interleaved: true)!
        audioEngine.connect(player, to: audioEngine.mainMixerNode, format: format)
        try audioEngine.start()
        player.play()
        started = true
    }

    public func playGeminiPCM(_ data: Data) throws {
        if !started { try start() }
        let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24000, channels: 1, interleaved: true)!
        let frameCount = AVAudioFrameCount(data.count / 2)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frameCount) else { return }
        buffer.frameLength = frameCount
        data.withUnsafeBytes { raw in
            guard let source = raw.bindMemory(to: Int16.self).baseAddress,
                  let destination = buffer.int16ChannelData?.pointee else { return }
            destination.update(from: source, count: Int(frameCount))
        }
        player.scheduleBuffer(buffer)
    }

    public func stop() {
        player.stop()
        audioEngine.stop()
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try? session.setActive(false, options: .notifyOthersOnDeactivation)
        #endif
        started = false
    }
}
