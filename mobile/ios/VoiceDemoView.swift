import SwiftUI

/// A guided place to try the voice assistant: start/stop, tap-to-try example
/// phrases (which work even without speaking), and a live feed showing what
/// the assistant heard, said, and actually did in the app.
struct VoiceDemoView: View {
    @ObservedObject var voice: VoiceAssistantSession
    let start: () -> Void
    let stop: () -> Void

    private let accent = SurfaceTheme.accent

    private var isIdle: Bool {
        if case .idle = voice.state { return true }
        if case .error = voice.state { return true }
        return false
    }

    private var isActive: Bool { !isIdle && voice.state != .connecting }

    var body: some View {
        SurfaceScreen(title: "Voice assistant", eyebrow: "Try it out") {
            statusCard
            examplesCard
            activityCard
            capabilitiesCard
        }
    }

    // MARK: - Status

    private var statusCard: some View {
        SurfaceCard {
            HStack(spacing: 16) {
                micButton
                VStack(alignment: .leading, spacing: 4) {
                    Text(statusTitle).font(.headline)
                    Text(statusDetail).font(.caption).foregroundStyle(statusIsError ? SurfaceTheme.warning : SurfaceTheme.muted)
                    Toggle(isOn: $voice.handsFree) {
                        Text("Hands-free: say “Hey Surface”").font(.caption)
                    }
                    .tint(accent)
                    .padding(.top, 4)
                    if voice.handsFree {
                        Label(voice.wakeOnDevice ? "“Hey Surface” is detected on your phone. Nothing is sent while it waits." : "“Hey Surface” is detected in the cloud because on-device recognition isn't available.",
                              systemImage: voice.wakeOnDevice ? "lock.shield.fill" : "cloud.fill")
                            .font(.caption2)
                            .foregroundStyle(voice.wakeOnDevice ? SurfaceTheme.success : SurfaceTheme.warning)
                    }
                    Toggle(isOn: $voice.wakeChimeEnabled) {
                        Text("Chime when it wakes up").font(.caption)
                    }
                    .tint(accent)
                    if !voice.signedInAs.isEmpty && isActive {
                        Label(voice.signedInAs, systemImage: "checkmark.seal.fill")
                            .font(.caption2)
                            .foregroundStyle(SurfaceTheme.success)
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }

    private var micButton: some View {
        Button(action: { isIdle ? start() : stop() }) {
            ZStack {
                if isActive { PulsingRing(color: accent) }
                Circle().fill(isIdle ? accent : SurfaceTheme.elevated).frame(width: 68, height: 68)
                if voice.state == .connecting {
                    ProgressView().tint(.white)
                } else {
                    Image(systemName: isIdle ? "mic.fill" : "stop.fill")
                        .font(.system(size: 26, weight: .semibold))
                        .foregroundStyle(.white)
                }
            }
            .frame(width: 84, height: 84)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(isIdle ? "Start voice assistant" : "Stop voice assistant")
    }

    private var statusIsError: Bool {
        if case .error = voice.state { return true }
        return false
    }

    private var statusTitle: String {
        switch voice.state {
        case .idle: return "Tap the mic to start"
        case .connecting: return "Connecting…"
        case .listening: return waitingForWakePhrase ? "Waiting for “Hey Surface”" : "Listening"
        case .speaking: return "Speaking"
        case .error: return "Couldn't connect"
        }
    }

    /// Hands-free is on and the assistant hasn't been woken yet.
    private var waitingForWakePhrase: Bool { voice.handsFree && !voice.isAwake }

    private var statusDetail: String {
        switch voice.state {
        case .idle: return "Then just talk, or tap any example below."
        case .connecting: return "Opening a secure voice session."
        case .listening: return waitingForWakePhrase ? "Say “Hey Surface”, then ask or give a command." : "Ask a question or give a command."
        case .speaking: return "Your assistant is answering."
        case .error(let message): return message
        }
    }

    // MARK: - Examples

    private struct ExampleGroup: Identifiable {
        let id = UUID()
        let title: String
        let icon: String
        let phrases: [String]
    }

    private let groups: [ExampleGroup] = [
        ExampleGroup(title: "Your profile", icon: "person.crop.circle.fill", phrases: [
            "What's my email address?", "Who is my emergency contact?", "What name is on my account?"
        ]),
        ExampleGroup(title: "Your garage", icon: "shippingbox.fill", phrases: [
            "What bikes are in my garage?", "How many motorcycles do I have?"
        ]),
        ExampleGroup(title: "Control the app", icon: "slider.horizontal.3", phrases: [
            "Open my garage.", "Show my profile.", "Switch my speed unit to miles per hour.",
            "Use Waze for navigation.", "Turn off camera alerts."
        ]),
        ExampleGroup(title: "Navigation", icon: "location.fill", phrases: [
            "Take me to the Eiffel Tower in Paris.", "Avoid highways on that route.", "Add a stop at Gare du Nord.",
            "Find a gas station near me.", "Where am I right now?", "Save my home as 1 Main Street, London."
        ]),
        ExampleGroup(title: "From the internet", icon: "globe", phrases: [
            "What's the weather in Lisbon right now?", "Search the web for the latest Formula One results.",
            "Will it rain on my ride today?"
        ]),
        ExampleGroup(title: "On the road", icon: "motorcycle.fill", phrases: [
            "What's my current speed?", "Report oil on the road.", "Mute safety alerts."
        ])
    ]

    private var examplesCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 16) {
                Text("Try saying").font(.headline)
                Text(isIdle ? "Tapping an example starts the assistant and asks it for you." : "Tap an example, or say it out loud.")
                    .font(.caption)
                    .foregroundStyle(SurfaceTheme.muted)
                ForEach(groups) { group in
                    VStack(alignment: .leading, spacing: 8) {
                        Label(group.title, systemImage: group.icon)
                            .font(.caption.weight(.bold))
                            .foregroundStyle(accent)
                        ForEach(group.phrases, id: \.self) { phrase in
                            Button { run(phrase) } label: {
                                HStack {
                                    Text("“\(phrase)”").font(.subheadline).multilineTextAlignment(.leading)
                                    Spacer(minLength: 8)
                                    Image(systemName: "play.circle.fill").foregroundStyle(accent)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 11)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(SurfaceTheme.elevated)
                                .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
        }
    }

    private func run(_ phrase: String) {
        if isIdle { start() }
        voice.say(phrase)
    }

    // MARK: - Live activity

    private var activityCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("Conversation and actions").font(.headline)
                    Spacer()
                    if !voice.activity.isEmpty {
                        Button("Clear") { voice.clearActivity() }
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(accent)
                    }
                }
                if voice.activity.isEmpty {
                    Text("What you say, what the assistant answers, and every action it takes in the app will show up here.")
                        .font(.caption)
                        .foregroundStyle(SurfaceTheme.muted)
                        .padding(.vertical, 8)
                } else {
                    ScrollViewReader { proxy in
                        ScrollView(showsIndicators: false) {
                            LazyVStack(alignment: .leading, spacing: 10) {
                                ForEach(voice.activity) { item in
                                    row(for: item).id(item.id)
                                }
                            }
                        }
                        .frame(height: 320)
                        .onChange(of: voice.activity.count) { scrollToEnd(proxy) }
                        .onChange(of: voice.activity.last?.title) { scrollToEnd(proxy) }
                    }
                }
            }
        }
    }

    private func scrollToEnd(_ proxy: ScrollViewProxy) {
        guard let last = voice.activity.last else { return }
        withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(last.id, anchor: .bottom) }
    }

    @ViewBuilder
    private func row(for item: VoiceActivity) -> some View {
        switch item.kind {
        case .user:
            HStack {
                Spacer(minLength: 40)
                Text(item.title)
                    .font(.subheadline)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .background(accent.opacity(0.28))
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            }
        case .assistant:
            HStack {
                Text(item.title)
                    .font(.subheadline)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .background(SurfaceTheme.elevated)
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                Spacer(minLength: 40)
            }
        case .action, .problem:
            let tint = item.kind == .problem ? SurfaceTheme.warning : SurfaceTheme.success
            HStack(spacing: 10) {
                Image(systemName: item.icon.isEmpty ? "wand.and.stars" : item.icon)
                    .font(.footnote)
                    .foregroundStyle(tint)
                    .frame(width: 30, height: 30)
                    .background(tint.opacity(0.16))
                    .clipShape(Circle())
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.title).font(.footnote.weight(.semibold))
                    if !item.detail.isEmpty {
                        Text(item.detail).font(.caption2).foregroundStyle(SurfaceTheme.muted)
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }

    // MARK: - Capabilities

    private var capabilitiesCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 12) {
                Text("What it can do").font(.headline)
                capability("person.crop.circle.fill", "Answer questions", "Your account, rider profile, emergency contact, garage, and app settings.")
                capability("hand.tap.fill", "Run the app for you", "Open screens, change speed unit and navigation app, toggle alerts, call your emergency contact.")
                capability("location.fill", "Work with your maps app", "Start directions, avoid highways, add stops, search nearby, and take you to saved places like home.")
                capability("globe", "Look things up anywhere", "Search the internet, read a web page, and check the weather for any place in the world.")
                capability("exclamationmark.triangle.fill", "Look out for you", "Report road hazards, mute or unmute spoken alerts, and check your speed against the limit.")
                Text("Changes are only made when you ask. The assistant tells you when it can't do something.")
                    .font(.caption2)
                    .foregroundStyle(SurfaceTheme.muted)
            }
        }
    }

    private func capability(_ icon: String, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: icon).foregroundStyle(accent).frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.subheadline.weight(.semibold))
                Text(detail).font(.caption).foregroundStyle(SurfaceTheme.muted)
            }
        }
    }
}

/// An expanding ring that shows the session is live.
private struct PulsingRing: View {
    let color: Color
    @State private var expanded = false

    var body: some View {
        Circle()
            .stroke(color.opacity(expanded ? 0 : 0.5), lineWidth: 3)
            .frame(width: 68, height: 68)
            .scaleEffect(expanded ? 1.28 : 1)
            .onAppear {
                withAnimation(.easeOut(duration: 1.2).repeatForever(autoreverses: false)) { expanded = true }
            }
    }
}

/// A voice assistant button that floats over every screen, so the assistant is
/// one tap away anywhere in the app.
struct VoiceFloatingButton: View {
    @ObservedObject var voice: VoiceAssistantSession
    let start: () -> Void
    let stop: () -> Void

    private var isIdle: Bool {
        if case .idle = voice.state { return true }
        if case .error = voice.state { return true }
        return false
    }

    private var caption: String? {
        switch voice.state {
        case .idle: return nil
        case .connecting: return "Connecting…"
        case .speaking: return "Speaking…"
        case .error: return "Tap to retry"
        case .listening: return voice.handsFree && !voice.isAwake ? "Say “Hey Surface”" : "Listening"
        }
    }

    var body: some View {
        HStack(spacing: 10) {
            if let caption {
                Text(caption)
                    .font(.caption.weight(.semibold))
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .background(SurfaceTheme.panel.opacity(0.96))
                    .clipShape(Capsule())
                    .transition(.opacity)
            }
            Button { isIdle ? start() : stop() } label: {
                ZStack {
                    Circle().fill(isIdle ? SurfaceTheme.accent : SurfaceTheme.elevated).frame(width: 56, height: 56)
                    Circle().stroke(SurfaceTheme.accent, lineWidth: isIdle ? 0 : 2).frame(width: 56, height: 56)
                    Image(systemName: isIdle ? "mic.fill" : "waveform")
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(.white)
                }
                .shadow(color: .black.opacity(0.4), radius: 8, y: 3)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isIdle ? "Start voice assistant" : "Stop voice assistant")
        }
        .animation(.easeOut(duration: 0.2), value: voice.state)
    }
}
