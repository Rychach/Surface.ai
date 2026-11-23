import Foundation
import SwiftUI
import Charts

struct RideEvent: Codable, Identifiable {
    let id: UUID
    let date: Date
    let kind: String
    let severity: Double
}

struct RideRecord: Codable, Identifiable {
    let id: UUID
    let startedAt: Date
    let endedAt: Date
    let rating: Int
    let events: [RideEvent]
}

@MainActor
final class RideHistoryStore: ObservableObject {
    @Published private(set) var rides: [RideRecord] = []
    @Published private(set) var activeEvents: [RideEvent] = []
    private let key = "cloudsurf.ride_history"

    init() { load() }
    var currentRating: Int { score(activeEvents) }
    func startRide() { activeEvents = [] }
    func record(kind: String, severity: Double) { activeEvents.append(RideEvent(id: UUID(), date: Date(), kind: kind, severity: severity)) }
    func finishRide() { let now = Date(); rides.insert(RideRecord(id: UUID(), startedAt: now.addingTimeInterval(-600), endedAt: now, rating: currentRating, events: activeEvents), at: 0); save(); activeEvents = [] }
    private func score(_ events: [RideEvent]) -> Int { max(1, min(10, Int((10 - events.reduce(0) { $0 + min(1, max(0, $1.severity)) } * 1.5).rounded()))) }
    private func load() { guard let data = UserDefaults.standard.data(forKey: key), let value = try? JSONDecoder().decode([RideRecord].self, from: data) else { return }; rides = value }
    private func save() { if let data = try? JSONEncoder().encode(rides) { UserDefaults.standard.set(data, forKey: key) } }
}

struct SafetyView: View {
    @ObservedObject var history: RideHistoryStore
    var body: some View {
        ScrollView { VStack(alignment: .leading, spacing: 16) {
            Text("Safety rating").font(.largeTitle.bold())
            HStack { Text("\(history.currentRating)").font(.system(size: 72, weight: .bold, design: .rounded)); Text("/ 10").font(.title2).foregroundStyle(.secondary) }.frame(maxWidth: .infinity, alignment: .center).padding(24).background(Color.green.opacity(0.12)).clipShape(RoundedRectangle(cornerRadius: 24))
            Text("Your rating is based on recorded riding events. It is advisory, not a measurement of legal or physical safety.").font(.footnote).foregroundStyle(.secondary)
            Button("Record sample overspeed event") { history.record(kind: "Overspeed", severity: 0.5) }.buttonStyle(.borderedProminent)
        }.padding() }
    }
}

struct RideHistoryView: View {
    @ObservedObject var history: RideHistoryStore
    var body: some View {
        List { Section("Rating trend") { Chart(history.rides.reversed()) { ride in LineMark(x: .value("Ride", ride.startedAt), y: .value("Rating", ride.rating)).foregroundStyle(.orange); PointMark(x: .value("Ride", ride.startedAt), y: .value("Rating", ride.rating)).foregroundStyle(.orange) }.frame(height: 190).chartYScale(domain: 1...10) }; Section("Recent rides") { ForEach(history.rides) { ride in HStack { VStack(alignment: .leading) { Text(ride.startedAt, style: .date); Text("\(ride.events.count) events").font(.caption).foregroundStyle(.secondary) }; Spacer(); Text("\(ride.rating)/10").font(.headline) } } } }
        .navigationTitle("Ride history")
    }
}
