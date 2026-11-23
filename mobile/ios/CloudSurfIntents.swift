import AppIntents
import Foundation

@MainActor
final class CloudSurfAssistantState {
    static let shared = CloudSurfAssistantState()
    var rideActive = false
    var latestSafetyAlert = "No active safety alerts."
    var motorcycleStatus = "Surface rider, Yamaha MT-10 SP (2025), ready"
    var maintenanceStatus = "Maintenance status unavailable"
    var currentCommunityRides = "No community ride data loaded"
    var meetupTitle: String?
    var meetupLatitude: Double?
    var meetupLongitude: Double?
    var selectedNavigationProvider = "apple_maps"

    init() {
        maintenanceStatus = UserDefaults.standard.string(forKey: "cloudsurf.maintenance_status") ?? "Maintenance status unavailable"
    }

    func startRide() { rideActive = true }
    func stopRide() { rideActive = false }

    func updateLiveTelemetry(speedKmh: Double, speedLimitKmh: Double?, surface: String?, camera: String?) {
        let conditions = surface.map { "Road condition: \($0)." } ?? "Road conditions clear."
        let cameraText = camera.map { "Camera alert: \($0)." } ?? "No camera alerts."
        latestSafetyAlert = "\(conditions) \(cameraText) Speed: \(Int(speedKmh)) km/h."
        motorcycleStatus = "Surface rider, Yamaha MT-10 SP (2025), traveling at \(Int(speedKmh)) km/h"
    }

    func updateCommunityRides(_ rides: String) { currentCommunityRides = rides }
    func selectMeetup(title: String, latitude: Double, longitude: Double) { meetupTitle = title; meetupLatitude = latitude; meetupLongitude = longitude }
    func updateMaintenance(_ status: String) { maintenanceStatus = status; UserDefaults.standard.set(status, forKey: "cloudsurf.maintenance_status") }

}

struct StartMyRideIntent: AppIntent {
    static var title: LocalizedStringResource = "Start My Ride"
    static var description = IntentDescription("Starts Surface ride tracking.")
    static var openAppWhenRun = true

    func perform() async throws -> some IntentResult & ProvidesDialog {
        await MainActor.run { CloudSurfAssistantState.shared.startRide() }
        return .result(dialog: "Your ride session is starting.")
    }
}

struct ReadSafetyAlertsIntent: AppIntent {
    static var title: LocalizedStringResource = "Read My Safety Alerts"
    static var description = IntentDescription("Reads road conditions, motorcycle status, and maintenance status.")

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let message = await MainActor.run {
            let state = CloudSurfAssistantState.shared
            return "Safety: \(state.latestSafetyAlert) Motorcycle: \(state.motorcycleStatus) Maintenance: \(state.maintenanceStatus)."
        }
        return .result(dialog: IntentDialog(stringLiteral: message))
    }
}

struct OpenCurrentCommunityRidesIntent: AppIntent {
    static var title: LocalizedStringResource = "Open Current Community Rides"
    static var description = IntentDescription("Shows public community rides, locations, start times, and hosts.")
    static var openAppWhenRun = true

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let rides = await MainActor.run { CloudSurfAssistantState.shared.currentCommunityRides }
        return .result(dialog: IntentDialog(stringLiteral: rides))
    }
}

struct SetMeetupDestinationIntent: AppIntent {
    static var title: LocalizedStringResource = "Navigate to Meetup"
    static var description = IntentDescription("Sets the selected community meetup as the navigation destination.")
    static var openAppWhenRun = true

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let meetup = await MainActor.run {
            let state = CloudSurfAssistantState.shared
            return (state.meetupTitle, state.meetupLatitude, state.meetupLongitude)
        }
        guard let title = meetup.0, let latitude = meetup.1, let longitude = meetup.2 else {
            return .result(dialog: "No meetup destination is selected.")
        }
        let destination = "http://maps.apple.com/?ll=\(latitude),\(longitude)&q=\(title.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? title)"
        guard URL(string: destination) != nil else {
            return .result(dialog: "The meetup destination is invalid.")
        }
        return .result(dialog: "Open navigation to \(title): \(destination)")
    }
}

struct CloudSurfShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: StartMyRideIntent(), phrases: ["Start my ride in \(.applicationName)", "Begin my ride with \(.applicationName)"], shortTitle: "Start Ride", systemImageName: "motorcycle.fill")
        AppShortcut(intent: ReadSafetyAlertsIntent(), phrases: ["Read my safety alerts in \(.applicationName)", "How safe is my ride in \(.applicationName)"], shortTitle: "Safety Alerts", systemImageName: "shield.checkered")
        AppShortcut(intent: OpenCurrentCommunityRidesIntent(), phrases: ["Open current community rides in \(.applicationName)", "Show local rides in \(.applicationName)"], shortTitle: "Community Rides", systemImageName: "person.3.fill")
        AppShortcut(intent: SetMeetupDestinationIntent(), phrases: ["Navigate to my meetup in \(.applicationName)", "Set my meetup destination in \(.applicationName)"], shortTitle: "Navigate to Meetup", systemImageName: "map.fill")
    }
}
