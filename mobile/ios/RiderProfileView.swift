import SwiftUI

struct RiderProfileData: Codable {
    var name = ""
    var phone = ""
    var email = ""
    var emergencyName = ""
    var emergencyPhone = ""
}

@MainActor
final class RiderProfileStore: ObservableObject {
    @Published var profile: RiderProfileData
    private let key = "surface.rider_profile"
    init() { profile = (try? JSONDecoder().decode(RiderProfileData.self, from: UserDefaults.standard.data(forKey: key) ?? Data())) ?? RiderProfileData() }
    func save() { if let data = try? JSONEncoder().encode(profile) { UserDefaults.standard.set(data, forKey: key) } }
}

private enum RiderProfileValidation {
    static func isValidEmail(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        guard let atIndex = trimmed.firstIndex(of: "@") else { return false }
        let domain = trimmed[trimmed.index(after: atIndex)...]
        return trimmed.contains("@") && domain.contains(".") && domain.count > 2
    }

    static func isValidPhone(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        let digits = trimmed.filter(\.isNumber)
        return digits.count >= 7
    }
}

struct RiderProfileView: View {
    @StateObject private var store = RiderProfileStore()
    @Environment(\.dismiss) private var dismiss

    private var emailIsValid: Bool { RiderProfileValidation.isValidEmail(store.profile.email) }
    private var phoneIsValid: Bool { RiderProfileValidation.isValidPhone(store.profile.phone) }
    private var emergencyPhoneIsValid: Bool { RiderProfileValidation.isValidPhone(store.profile.emergencyPhone) }
    private var canSave: Bool { emailIsValid && phoneIsValid && emergencyPhoneIsValid }

    var body: some View {
        Form {
            Section("Rider") {
                TextField("Name", text: $store.profile.name)
                TextField("Phone number", text: $store.profile.phone)
                    .textContentType(.telephoneNumber)
                    .keyboardType(.phonePad)
                if !phoneIsValid {
                    Text("Enter a valid phone number (at least 7 digits).").font(.caption).foregroundStyle(.red)
                }
                TextField("Email address", text: $store.profile.email)
                    .textContentType(.emailAddress)
                    .textInputAutocapitalization(.never)
                    .keyboardType(.emailAddress)
                if !emailIsValid {
                    Text("Enter a valid email address.").font(.caption).foregroundStyle(.red)
                }
            }
            Section("Emergency contact") {
                TextField("Contact name", text: $store.profile.emergencyName)
                TextField("Contact phone", text: $store.profile.emergencyPhone)
                    .textContentType(.telephoneNumber)
                    .keyboardType(.phonePad)
                if !emergencyPhoneIsValid {
                    Text("Enter a valid phone number (at least 7 digits).").font(.caption).foregroundStyle(.red)
                }
            }
            Section { Text("Keep emergency information current. Surface does not automatically contact emergency services.").font(.footnote).foregroundStyle(.secondary) }
        }
        .tint(SurfaceTheme.accent)
        .navigationTitle("Rider profile")
        .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Save") { store.save(); dismiss() }.disabled(!canSave) } }
    }
}

// MARK: - What Marie knows

/// One remembered fact, as the server lists it.
struct MarieMemoryFact: Identifiable, Equatable {
    var id: String { text }
    let text: String
    /// "rider" (asked to remember) or "learned" (picked up from a conversation).
    let source: String
}

/// Reads and edits what Marie remembers about the signed-in rider
/// (`POST /api/memory`, `POST /api/memory/forget`).
@MainActor
final class MarieMemoryStore: ObservableObject {
    @Published private(set) var facts: [MarieMemoryFact] = []
    @Published private(set) var habits: [String] = []
    @Published private(set) var isLoading = false
    @Published var problem: String?

    private var serverURL: String {
        (UserDefaults.standard.string(forKey: "server_url") ?? "http://127.0.0.1:8787").trimmingCharacters(in: CharacterSet(charactersIn: "/ "))
    }

    func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let reply = try await post("/api/memory", [:])
            facts = ((reply["facts"] as? [[String: Any]]) ?? []).compactMap { item in
                guard let text = item["text"] as? String else { return nil }
                return MarieMemoryFact(text: text, source: item["source"] as? String ?? "learned")
            }
            habits = (reply["frequent_requests"] as? [String]) ?? []
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    func forget(_ fact: MarieMemoryFact) async {
        facts.removeAll { $0 == fact }
        do { _ = try await post("/api/memory/forget", ["fact": fact.text]) } catch { problem = error.localizedDescription }
        await load()
    }

    func forgetEverything() async {
        do { _ = try await post("/api/memory/forget", ["all": true]) } catch { problem = error.localizedDescription }
        await load()
    }

    private func post(_ path: String, _ body: [String: Any]) async throws -> [String: Any] {
        guard let token = SessionTokenStore().token, !token.isEmpty else {
            throw NSError(domain: "Marie", code: 401, userInfo: [NSLocalizedDescriptionKey: "Sign in to see what Marie remembers."])
        }
        guard let url = URL(string: serverURL + path) else {
            throw NSError(domain: "Marie", code: 0, userInfo: [NSLocalizedDescriptionKey: "The Surface server URL is invalid."])
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.httpBody = try JSONSerialization.data(withJSONObject: body)
        let (data, response) = try await URLSession.shared.data(for: request)
        let reply = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any]) ?? [:]
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            throw NSError(domain: "Marie", code: status, userInfo: [NSLocalizedDescriptionKey: (reply["error"] as? String) ?? "The server returned \(status)."])
        }
        return reply
    }
}

/// "What Marie knows": the rider sees every remembered fact and can remove
/// any of them, or everything, at any time.
struct MarieMemoryView: View {
    @StateObject private var store = MarieMemoryStore()
    @State private var confirmingForgetAll = false

    var body: some View {
        List {
            Section {
                Text("Marie remembers what you tell her and picks up lasting preferences from your conversations, so she can help faster next time. You can remove anything here, or ask her “forget that”.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            if let problem = store.problem {
                Section { Label(problem, systemImage: "exclamationmark.triangle.fill").foregroundStyle(SurfaceTheme.warning) }
            }
            Section("Remembered") {
                if store.facts.isEmpty {
                    Text(store.isLoading ? "Loading…" : "Nothing yet. Talk to Marie and she’ll start learning your preferences.")
                        .foregroundStyle(.secondary)
                }
                ForEach(store.facts) { fact in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(fact.text)
                        Text(fact.source == "rider" ? "You asked her to remember" : "Learned from a conversation")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .onDelete { offsets in
                    let removed = offsets.map { store.facts[$0] }
                    Task { for fact in removed { await store.forget(fact) } }
                }
            }
            if !store.habits.isEmpty {
                Section("Your frequent requests") {
                    ForEach(store.habits, id: \.self) { Text($0).font(.callout) }
                }
            }
            Section {
                Button("Forget everything", role: .destructive) { confirmingForgetAll = true }
                    .disabled(store.facts.isEmpty && store.habits.isEmpty)
            }
        }
        .tint(SurfaceTheme.accent)
        .navigationTitle("What Marie knows")
        .refreshable { await store.load() }
        .task { await store.load() }
        .confirmationDialog("Forget everything Marie knows about you?", isPresented: $confirmingForgetAll, titleVisibility: .visible) {
            Button("Forget everything", role: .destructive) { Task { await store.forgetEverything() } }
        } message: {
            Text("This removes every remembered fact and your request history. It can’t be undone.")
        }
    }
}
