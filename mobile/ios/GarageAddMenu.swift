import PhotosUI
import SwiftUI
#if os(iOS)
import UIKit
#endif

struct GarageAddMenu: View {
    @ObservedObject var store: GarageStore
    @Binding var showingAddMenu: Bool
    @State private var showingVehicleForm = false
    @State private var showingHelmetForm = false
    private let accent = Color(red: 0.05, green: 0.63, blue: 0.86)

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                GarageActionRow(title: "Add vehicle", icon: "motorcycle.fill", accent: accent) { showingVehicleForm = true }
                Divider()
                GarageActionRow(title: "Add helmet", icon: "helmet.open.fill", accent: accent) { showingHelmetForm = true }
                Spacer()
                HStack(spacing: 12) {
                    Button("CANCEL") { showingAddMenu = false }
                        .font(.headline).tracking(1).foregroundStyle(accent)
                        .frame(maxWidth: .infinity).padding(20)
                        .background(accent.opacity(0.18))
                        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                    Button("FINISHED") { showingAddMenu = false }
                        .font(.headline).tracking(1).foregroundStyle(.white)
                        .frame(maxWidth: .infinity).padding(20)
                        .background(accent)
                        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                }
                .padding(18)
            }
            .padding(.top, 10)
            .background(Color(red: 0.13, green: 0.135, blue: 0.16))
            .preferredColorScheme(.dark)
            .navigationTitle("My Garage")
        }
        .sheet(isPresented: $showingVehicleForm) { AddMotorcycleView(store: store) { _ in showingVehicleForm = false; showingAddMenu = false } }
        .sheet(isPresented: $showingHelmetForm) { AddHelmetView(store: store) }
    }
}

struct GarageActionRow: View {
    let title: String
    let icon: String
    let accent: Color
    let action: () -> Void
    var body: some View {
        Button(action: action) { Label(title, systemImage: icon).font(.headline).frame(maxWidth: .infinity, alignment: .leading).padding(22) }.foregroundStyle(.white)
    }
}

struct AddHelmetView: View {
    @ObservedObject var store: GarageStore
    var editing: GarageHelmet?
    @Environment(\.dismiss) private var dismiss
    @State private var brand: String
    @State private var model: String
    @State private var photoItem: PhotosPickerItem?
    @State private var photoData: Data?

    init(store: GarageStore, editing: GarageHelmet? = nil) {
        self.store = store
        self.editing = editing
        _brand = State(initialValue: editing?.brand ?? "")
        _model = State(initialValue: editing?.model ?? "")
        _photoData = State(initialValue: editing?.photoData)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Helmet details") { TextField("Brand", text: $brand); TextField("Model", text: $model) }
                Section("Photo") {
                    PhotosPicker(selection: $photoItem, matching: .images) { Label("Choose helmet photo", systemImage: "photo") }
                    #if os(iOS)
                    if let photoData, let image = UIImage(data: photoData) { Image(uiImage: image).resizable().scaledToFit().frame(maxHeight: 180).clipShape(RoundedRectangle(cornerRadius: 12)) }
                    #else
                    if photoData != nil { Label("Photo selected", systemImage: "photo.fill") }
                    #endif
                }
            }
            .navigationTitle(editing == nil ? "Add helmet" : "Edit helmet")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { save() }.disabled(brand.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) }
            }
            .task(id: photoItem) { photoData = try? await photoItem?.loadTransferable(type: Data.self) }
        }
    }

    private func save() {
        if let editing {
            store.updateHelmet(GarageHelmet(id: editing.id, brand: brand.trimmingCharacters(in: .whitespacesAndNewlines), model: model.trimmingCharacters(in: .whitespacesAndNewlines), photoData: photoData))
        } else {
            _ = store.addHelmet(brand: brand.trimmingCharacters(in: .whitespacesAndNewlines), model: model.trimmingCharacters(in: .whitespacesAndNewlines), photoData: photoData)
        }
        dismiss()
    }
}
