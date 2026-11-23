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
