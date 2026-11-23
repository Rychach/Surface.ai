import SwiftUI

private struct DemoHazard: Identifiable {
    let id = UUID()
    let material: String
    let distanceM: Double
}

private struct DemoProximityAlert {
    let direction: String
    let distanceM: Double
    let closingSpeedKmh: Double
    let severity: String
    let message: String
}

private struct SafetyDemoStep: Identifiable {
    let id = UUID()
    let title: String
    let narrative: String
    let priority: String
    let speedKmh: Double
    let speedLimitKmh: Double
    let hazards: [DemoHazard]
    let proximityAlert: DemoProximityAlert?
}

/// A self-contained, in-app replay of the same safety-alert algorithm
/// demonstrated by `demo_hazards.sh` against the Rust HUD server: a
/// route-relevant surface hazard that stays tracked as the rider
/// approaches, followed by fast-approaching vehicle alerts from the rear
/// and side. No network connection is required to view this demo.
struct RiderSafetyDemoView: View {
    @State private var stepIndex = 0
    @State private var isPlaying = false

    private let steps = RiderSafetyDemoView.makeSteps()
    private let timer = Timer.publish(every: 3.5, on: .main, in: .common).autoconnect()

    var body: some View {
        SurfaceScreen(title: "Rider Safety Demo", eyebrow: "Live alert simulation") {
            Text("This replays the same backend algorithm as demo_hazards.sh: route-relevant road hazards and fast-approaching vehicle alerts, running locally in the app.")
                .font(.subheadline)
                .foregroundStyle(SurfaceTheme.muted)

            stepCard
            priorityRow
            hazardsCard
            proximityCard
            controls
        }
        .navigationTitle("")
        .onReceive(timer) { _ in
            guard isPlaying else { return }
            advance()
        }
    }

    private var currentStep: SafetyDemoStep { steps[stepIndex] }

    private var stepCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 8) {
                Text("STEP \(stepIndex + 1) OF \(steps.count)")
                    .font(.caption.weight(.bold))
                    .tracking(2)
                    .foregroundStyle(SurfaceTheme.accent)
                Text(currentStep.title)
                    .font(.title3.bold())
                Text(currentStep.narrative)
                    .font(.subheadline)
                    .foregroundStyle(SurfaceTheme.muted)
                HStack {
                    Label("\(Int(currentStep.speedKmh)) km/h", systemImage: "speedometer")
                    Spacer()
                    Label("Limit \(Int(currentStep.speedLimitKmh)) km/h", systemImage: "road.lanes")
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
    }

    private var priorityRow: some View {
        HStack {
            Text("Priority")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            SurfaceStatusBadge(text: priorityLabel, color: priorityColor)
            Spacer()
        }
    }

    private var hazardsCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(currentStep.hazards.isEmpty ? SurfaceTheme.muted : SurfaceTheme.warning)
                    Text("Nearby road hazards").font(.headline)
                }
                if currentStep.hazards.isEmpty {
                    Text("None nearby").font(.subheadline).foregroundStyle(.secondary)
                } else {
                    ForEach(currentStep.hazards) { hazard in
                        HStack {
                            Text(hazard.material.capitalized)
                            Spacer()
                            Text("\(Int(hazard.distanceM)) m ahead").foregroundStyle(.secondary)
                        }
                        .font(.subheadline)
                    }
                }
            }
        }
    }

    private var proximityCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Image(systemName: "car.rear.and.exclamationmark")
                        .foregroundStyle(proximityColor)
                    Text("Vehicle proximity").font(.headline)
                }
                if let alert = currentStep.proximityAlert {
                    Text(alert.message).font(.subheadline)
                    Text("\(alert.severity.capitalized) \u{b7} \(Int(alert.closingSpeedKmh)) km/h closing")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    Text("Clear").font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
    }

    private var controls: some View {
        VStack(spacing: 12) {
            HStack(spacing: 10) {
                Button {
                    stepIndex = max(0, stepIndex - 1)
                } label: {
                    Label("Back", systemImage: "chevron.left")
                }
                .surfacePrimaryButton()
                .disabled(stepIndex == 0)

                Button {
                    advance()
                } label: {
                    Label("Next", systemImage: "chevron.right")
                }
                .surfacePrimaryButton()
                .disabled(stepIndex == steps.count - 1)
            }

            Button {
                isPlaying.toggle()
            } label: {
                Label(isPlaying ? "Pause auto-play" : "Auto-play steps", systemImage: isPlaying ? "pause.fill" : "play.fill")
            }
            .surfacePrimaryButton()

            Button {
                stepIndex = 0
                isPlaying = false
            } label: {
                Label("Restart demo", systemImage: "arrow.counterclockwise")
            }
            .buttonStyle(.plain)
            .foregroundStyle(SurfaceTheme.information)
            .frame(minHeight: SurfaceTheme.touchTarget)
        }
    }

    private func advance() {
        if stepIndex < steps.count - 1 {
            stepIndex += 1
        } else {
            isPlaying = false
        }
    }

    private var priorityLabel: String {
        switch currentStep.priority {
        case "vehicle_threat_critical": return "Vehicle threat"
        case "vehicle_threat_warning": return "Vehicle warning"
        case "surface_hazard": return "Surface hazard"
        case "camera_alert": return "Camera alert"
        case "speed_warning": return "Speed warning"
        default: return "Normal"
        }
    }

    private var priorityColor: Color {
        switch currentStep.priority {
        case "vehicle_threat_critical": return SurfaceTheme.accent
        case "vehicle_threat_warning": return SurfaceTheme.warning
        case "surface_hazard": return SurfaceTheme.warning
        case "camera_alert": return SurfaceTheme.accent
        case "speed_warning": return SurfaceTheme.warning
        default: return SurfaceTheme.success
        }
    }

    private var proximityColor: Color {
        guard let alert = currentStep.proximityAlert else { return SurfaceTheme.success }
        return alert.severity == "critical" ? SurfaceTheme.accent : SurfaceTheme.warning
    }

    private static func makeSteps() -> [SafetyDemoStep] {
        [
            SafetyDemoStep(
                title: "Baseline ride",
                narrative: "Rider heading north at 40 km/h. No hazards or vehicle threats nearby.",
                priority: "normal",
                speedKmh: 40,
                speedLimitKmh: 50,
                hazards: [],
                proximityAlert: nil
            ),
            SafetyDemoStep(
                title: "Water detected ahead",
                narrative: "Front sensor spots water on the road 50 m ahead.",
                priority: "surface_hazard",
                speedKmh: 35,
                speedLimitKmh: 50,
                hazards: [DemoHazard(material: "water", distanceM: 50)],
                proximityAlert: nil
            ),
            SafetyDemoStep(
                title: "Hazard stays relevant",
                narrative: "The rider has moved closer. The hazard stays tracked even without a fresh sensor hit, now 33 m ahead.",
                priority: "surface_hazard",
                speedKmh: 30,
                speedLimitKmh: 50,
                hazards: [DemoHazard(material: "water", distanceM: 33)],
                proximityAlert: nil
            ),
            SafetyDemoStep(
                title: "Vehicle closing fast from behind",
                narrative: "A car closes to 9 m behind, 28 km/h faster than the rider. Critical alert.",
                priority: "vehicle_threat_critical",
                speedKmh: 30,
                speedLimitKmh: 50,
                hazards: [DemoHazard(material: "water", distanceM: 33)],
                proximityAlert: DemoProximityAlert(
                    direction: "rear",
                    distanceM: 9,
                    closingSpeedKmh: 28,
                    severity: "critical",
                    message: "Vehicle closing fast behind you: 9 m, 28 km/h faster than you"
                )
            ),
            SafetyDemoStep(
                title: "Vehicle drifting close on the left",
                narrative: "A car approaches on the left at 25 m, closing moderately. Warning alert.",
                priority: "vehicle_threat_warning",
                speedKmh: 30,
                speedLimitKmh: 50,
                hazards: [DemoHazard(material: "water", distanceM: 33)],
                proximityAlert: DemoProximityAlert(
                    direction: "left",
                    distanceM: 25,
                    closingSpeedKmh: 14,
                    severity: "warning",
                    message: "Vehicle approaching on your left: 25 m away"
                )
            ),
            SafetyDemoStep(
                title: "Clear",
                narrative: "The rider has passed the hazard and no vehicle threat remains.",
                priority: "normal",
                speedKmh: 32,
                speedLimitKmh: 50,
                hazards: [],
                proximityAlert: nil
            )
        ]
    }
}
