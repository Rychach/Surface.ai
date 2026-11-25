import Foundation
import SwiftUI

struct SocialProviderStatus: Codable, Identifiable {
    let provider: String
    let connected: Bool
    let authorizationRequired: Bool
    var id: String { provider }
    enum CodingKeys: String, CodingKey { case provider; case connected; case authorizationRequired = "authorization_required" }
}

struct CommunityRide: Codable, Identifiable {
    let id: String
    let title: String
    let groupName: String
    let provider: String
    let startsAt: String
    let country: String
    let publicGroupURL: String
    enum CodingKeys: String, CodingKey { case id; case title; case groupName = "group_name"; case provider; case startsAt = "starts_at"; case country; case publicGroupURL = "public_group_url" }
}

struct CommunityResponse: Codable {
    let providers: [SocialProviderStatus]
    let rides: [CommunityRide]
    let notice: String
}

final class CommunityModel: ObservableObject {
    @Published var country = "US"
    @Published var radius = 50.0
    @Published var response: CommunityResponse?
    @Published var status = "Choose a country or use your current area"
    @Published var isLoading = false
    @Published var errorMessage: String?
    // Reads the same persisted "server_url" key the rest of the app uses
    // (Settings / CloudSurfHomeView), so Community search actually follows
    // whatever HUD server the user has configured instead of being stuck
    // on a hardcoded address.
    @AppStorage("server_url") var serverURL = "http://127.0.0.1:8787"

    func search() {
        guard let url = URL(string: serverURL + "/api/community/search") else {
            errorMessage = "The HUD server URL is invalid. Check it in Settings."
            return
        }
        isLoading = true
        errorMessage = nil
        var request = URLRequest(url: url); request.httpMethod = "POST"; request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONSerialization.data(withJSONObject: ["country": country, "latitude": NSNull(), "longitude": NSNull(), "radius_km": radius])
        URLSession.shared.dataTask(with: request) { data, httpResponse, error in
            DispatchQueue.main.async { self.isLoading = false }
            if let error {
                DispatchQueue.main.async { self.errorMessage = "Could not reach the HUD server: \(error.localizedDescription)" }
                return
            }
            if let httpResponse = httpResponse as? HTTPURLResponse, !(200...299).contains(httpResponse.statusCode) {
                DispatchQueue.main.async { self.errorMessage = "The HUD server returned an error (\(httpResponse.statusCode))." }
                return
            }
            guard let data, let value = try? JSONDecoder().decode(CommunityResponse.self, from: data) else {
                DispatchQueue.main.async { self.errorMessage = "The HUD server's response could not be read." }
                return
            }
            DispatchQueue.main.async {
                self.response = value
                self.status = value.notice
                let summary = value.rides.map { "\($0.title), hosted by \($0.groupName), starts \($0.startsAt), in \($0.country)" }.joined(separator: ". ")
                CloudSurfAssistantState.shared.updateCommunityRides(summary.isEmpty ? value.notice : summary)
                if let first = value.rides.first { CloudSurfAssistantState.shared.selectMeetup(title: first.title, latitude: 0, longitude: 0) }
            }
        }.resume()
    }
}

struct CommunityGroup: Identifiable {
    let id: String
    let name: String
    let url: URL
    let eventsURL: URL
    let subtitle: String
}

extension CommunityGroup {
    static let featured: [CommunityGroup] = [
        CommunityGroup(
            id: "2355724902",
            name: "Motorcycle Riders Group",
            url: URL(string: "https://www.facebook.com/groups/2355724902/")!,
            eventsURL: URL(string: "https://www.facebook.com/groups/2355724902/events/")!,
            subtitle: "Facebook motorcycle community"
        ),
        CommunityGroup(
            id: "899110030111822",
            name: "Bay Area Motorcycle Riders",
            url: URL(string: "https://www.facebook.com/groups/899110030111822/")!,
            eventsURL: URL(string: "https://www.facebook.com/groups/899110030111822/events/")!,
            subtitle: "Facebook motorcycle community"
        ),
        CommunityGroup(
            id: "bayarearidersforum",
            name: "Bay Area Riders Forum",
            url: URL(string: "https://www.facebook.com/groups/bayarearidersforum/")!,
            eventsURL: URL(string: "https://www.facebook.com/groups/bayarearidersforum/events/")!,
            subtitle: "Bay Area rider discussions"
        ),
        CommunityGroup(
            id: "1476084852690265",
            name: "East Bay Group Rides",
            url: URL(string: "https://www.facebook.com/groups/1476084852690265/")!,
            eventsURL: URL(string: "https://www.facebook.com/groups/1476084852690265/events/")!,
            subtitle: "East Bay group rides"
        )
    ]
}

/// Fetches events for a Facebook Group via the Graph API.
/// Requires a Facebook App with an authorized access token that has been
/// granted the `groups_access_member_info` permission (or equivalent) by
/// Meta's app review process. Public group content is not scrapeable, so
/// this call only succeeds for groups the authorized token can access.
enum FacebookGraphAPI {
    struct Event: Codable, Identifiable {
        let id: String
        let name: String
        let startTime: String?
        enum CodingKeys: String, CodingKey { case id; case name; case startTime = "start_time" }
    }

    struct EventsResponse: Codable { let data: [Event] }

    static func fetchEvents(groupID: String, accessToken: String, completion: @escaping (Result<[Event], Error>) -> Void) {
        var components = URLComponents(string: "https://graph.facebook.com/v19.0/\(groupID)/events")
        components?.queryItems = [URLQueryItem(name: "access_token", value: accessToken)]
        guard let url = components?.url else {
            completion(.failure(URLError(.badURL)))
            return
        }
        URLSession.shared.dataTask(with: url) { data, _, error in
            if let error { completion(.failure(error)); return }
            guard let data, let decoded = try? JSONDecoder().decode(EventsResponse.self, from: data) else {
                completion(.failure(URLError(.cannotParseResponse)))
                return
            }
            completion(.success(decoded.data))
        }.resume()
    }
}

struct CommunityView: View {
    @StateObject private var model = CommunityModel()
    var body: some View {
        NavigationStack { List {
            Section("Discover rides") {
                TextField("Country code", text: $model.country)
                Slider(value: $model.radius, in: 5...500, step: 5) { Text("Radius") }
                Text("Search radius: \(Int(model.radius)) km").font(.caption).foregroundStyle(.secondary)
                Button {
                    model.search()
                } label: {
                    if model.isLoading {
                        HStack { ProgressView().tint(.white); Text("Searching…") }
                    } else {
                        Text("Find public rides")
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(model.isLoading)
                if let errorMessage = model.errorMessage {
                    Text(errorMessage).font(.caption).foregroundStyle(.red)
                }
            }
            Section("Facebook riding groups") {
                ForEach(CommunityGroup.featured) { group in
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 12) {
                            Image(systemName: "person.3.fill")
                                .foregroundStyle(SurfaceTheme.accent)
                                .frame(width: 36, height: 36)
                                .background(SurfaceTheme.accent.opacity(0.14))
                                .clipShape(Circle())
                            VStack(alignment: .leading, spacing: 4) {
                                Text(group.name).font(.headline).foregroundStyle(.primary)
                                Text(group.subtitle).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                        }
                        HStack(spacing: 10) {
                            Link(destination: group.url) {
                                Label("Open group", systemImage: "arrow.up.right.square")
                                    .font(.caption.weight(.semibold))
                            }
                            Spacer()
                            Link(destination: group.eventsURL) {
                                Label("View events", systemImage: "calendar")
                                    .font(.caption.weight(.semibold))
                            }
                        }
                        .foregroundStyle(SurfaceTheme.information)
                    }
                    .padding(.vertical, 6)
                    .frame(minHeight: SurfaceTheme.touchTarget)
                }
                Text("Event listings open in the Facebook app or Safari. Pulling event data directly into Surface requires an authorized Facebook Graph API token approved for these groups.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Connected providers") {
                ForEach(model.response?.providers ?? []) { provider in
                    HStack { Text(provider.provider.replacingOccurrences(of: "_", with: " ").capitalized); Spacer(); Text(provider.connected ? "Connected" : "Connect in account settings").font(.caption).foregroundStyle(.secondary) }
                }
            }
            Section("Public ride groups") {
                if let rides = model.response?.rides, !rides.isEmpty {
                    ForEach(rides) { ride in
                        VStack(alignment: .leading) {
                            Text(ride.title).font(.headline)
                            Text("\(ride.groupName) · \(ride.country)").font(.caption).foregroundStyle(.secondary)
                            Text(ride.startsAt).font(.caption)
                            if let url = URL(string: ride.publicGroupURL) { Link("Open group", destination: url).font(.caption.weight(.semibold)) }
                        }
                    }
                } else {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(model.status).font(.subheadline).foregroundStyle(.secondary)
                        Text("Example: Saturday KSU 09:00 · Surface Riders · public group").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }.navigationTitle("Community") }
    }
}
