import SwiftUI

struct MotorcycleSelector: View {
    @Binding var selectedID: String
    @Environment(\.dismiss) private var dismiss
    private let accent = Color(red: 0.95, green: 0.10, blue: 0.12)

    var body: some View {
        NavigationStack {
            List {
                Section("Your motorcycles") {
                    ForEach(CloudSurfMotorcycles.options) { bike in
                        Button {
                            selectedID = bike.id
                            dismiss()
                        } label: {
                            HStack(spacing: 14) {
                                Image(systemName: bike.icon).font(.title2).foregroundStyle(bike.id == selectedID ? accent : .primary)
                                VStack(alignment: .leading) {
                                    Text(bike.name).font(.headline)
                                    Text(bike.detail).font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                if bike.id == selectedID { Image(systemName: "checkmark.circle.fill").foregroundStyle(accent) }
                            }
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .navigationTitle("Select motorcycle")
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}
