import SwiftUI

struct MaintenanceView: View {
    @AppStorage("surface.maintenance_status") private var status = "Not set"
    @AppStorage("surface.next_service") private var nextService = "Not set"
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        Form {
            Section("Motorcycle maintenance") {
                TextField("Current status", text: $status)
                TextField("Next service", text: $nextService)
            }
            Section { Text("Example: Oil changed at 12,000 km · next service due at 15,000 km.").font(.footnote).foregroundStyle(.secondary) }
        }
        .navigationTitle("Maintenance")
        .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Save") { CloudSurfAssistantState.shared.updateMaintenance("\(status); next service: \(nextService)"); dismiss() } } }
    }
}
