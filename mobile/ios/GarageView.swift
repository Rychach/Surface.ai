import PhotosUI
import SwiftUI
#if os(iOS)
import UIKit
#endif

struct GarageView: View {
    @StateObject private var garage = GarageStore()
    @State private var savedMotorcycle: GarageMotorcycle?
    @State private var showingAddMenu = false
    @State private var editingMotorcycle: GarageMotorcycle?
    @State private var editingHelmet: GarageHelmet?

    private let accent = SurfaceTheme.accent
    private let panel = SurfaceTheme.panel

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            SurfaceScreen(title: "My Garage", eyebrow: "Your ride collection") {
                Text("Add motorcycles and helmets to make this garage yours.")
                    .font(.subheadline)
                    .foregroundStyle(SurfaceTheme.muted)
                    .multilineTextAlignment(.leading)
                Button { showingAddMenu = true } label: {
                    HStack { Image(systemName: "plus"); Text("Add to garage") }
                }
                .surfacePrimaryButton()

                Text("MOTORCYCLES")
                    .font(.caption.weight(.bold))
                    .tracking(2)
                    .foregroundStyle(SurfaceTheme.accent)
                if garage.motorcycles.isEmpty {
                    SurfaceEmptyState(icon: "motorcycle.fill", title: "No motorcycles yet", message: "Add your motorcycle to personalize your ride dashboard.")
                } else {
                    VStack(spacing: 12) {
                        ForEach(garage.motorcycles) { bike in
                            GarageMotorcycleCard(motorcycle: bike, panel: panel, edit: { editingMotorcycle = bike }) { garage.remove(bike) }
                        }
                    }
                }

                Text("HELMETS")
                    .font(.caption.weight(.bold))
                    .tracking(2)
                    .foregroundStyle(SurfaceTheme.accent)
                if garage.helmets.isEmpty {
                    SurfaceEmptyState(icon: "helmet.open.fill", title: "No helmets yet", message: "Add a helmet to keep your gear organized.")
                } else {
                    VStack(spacing: 12) {
                        ForEach(garage.helmets) { helmet in
                            GarageHelmetCard(helmet: helmet, panel: panel, edit: { editingHelmet = helmet }) { garage.removeHelmet(helmet) }
                        }
                    }
                }
            }
        }
        .preferredColorScheme(.dark)
        .sheet(isPresented: $showingAddMenu) { GarageAddMenu(store: garage, showingAddMenu: $showingAddMenu) }
        .sheet(item: $savedMotorcycle) { bike in GarageUpdatedView(motorcycle: bike, addMore: { savedMotorcycle = nil; showingAddMenu = true }, complete: { savedMotorcycle = nil }) }
        .sheet(item: $editingMotorcycle) { bike in AddMotorcycleView(store: garage, editing: bike) { _ in editingMotorcycle = nil } }
        .sheet(item: $editingHelmet) { helmet in AddHelmetView(store: garage, editing: helmet) }
        .navigationTitle("")
    }
}

struct GarageHeroHeader: View {
    var body: some View {
        ZStack(alignment: .topTrailing) {
            LinearGradient(colors: [Color.black.opacity(0.2), Color.black.opacity(0.85)], startPoint: .top, endPoint: .bottom)
                .frame(height: 280)
            VStack { Spacer(); Image(systemName: "motorcycle.fill").font(.system(size: 88)).foregroundStyle(.white.opacity(0.9)); Spacer() }
                .frame(maxWidth: .infinity, minHeight: 280)
            Text("SURFACE").font(.caption.bold()).tracking(3).padding(.top, 22).padding(.trailing, 20).foregroundStyle(.white.opacity(0.8))
        }
    }
}

struct GarageMotorcycleCard: View {
    let motorcycle: GarageMotorcycle
    let panel: Color
    let edit: () -> Void
    let remove: () -> Void
    var body: some View {
        HStack(spacing: 14) {
            #if os(iOS)
            if let data = motorcycle.photoData, let image = UIImage(data: data) {
                Image(uiImage: image).resizable().scaledToFill().frame(width: 84, height: 84).clipShape(RoundedRectangle(cornerRadius: 14))
            } else {
                Image(systemName: "motorcycle.fill").font(.title).frame(width: 84, height: 84).background(Color.black.opacity(0.3)).clipShape(RoundedRectangle(cornerRadius: 14))
            }
            #else
            Image(systemName: "motorcycle.fill").font(.title).frame(width: 84, height: 84).background(Color.black.opacity(0.3)).clipShape(RoundedRectangle(cornerRadius: 14))
            #endif
            VStack(alignment: .leading, spacing: 5) {
                Text(motorcycle.make).font(.caption).foregroundStyle(.secondary)
                Text(motorcycle.model).font(.headline)
                Text(motorcycle.year.surfaceYear).font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer()
            Menu {
                Button("Edit", systemImage: "pencil", action: edit)
                Button("Remove", role: .destructive, action: remove)
            } label: { Image(systemName: "ellipsis").padding(10) }
        }
        .padding(12)
        .background(Color.white.opacity(0.06))
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
}

struct GarageHelmetCard: View {
    let helmet: GarageHelmet
    let panel: Color
    let edit: () -> Void
    let remove: () -> Void
    var body: some View {
        HStack(spacing: 14) {
            #if os(iOS)
            if let data = helmet.photoData, let image = UIImage(data: data) {
                Image(uiImage: image).resizable().scaledToFill().frame(width: 84, height: 84).clipShape(RoundedRectangle(cornerRadius: 14))
            } else {
                Image(systemName: "helmet.open.fill").font(.title).frame(width: 84, height: 84).background(Color.black.opacity(0.3)).clipShape(RoundedRectangle(cornerRadius: 14))
            }
            #else
            Image(systemName: "helmet.open.fill").font(.title).frame(width: 84, height: 84).background(Color.black.opacity(0.3)).clipShape(RoundedRectangle(cornerRadius: 14))
            #endif
            VStack(alignment: .leading, spacing: 5) {
                Text(helmet.brand).font(.caption).foregroundStyle(.secondary)
                Text(helmet.model).font(.headline)
            }
            Spacer()
            Menu {
                Button("Edit", systemImage: "pencil", action: edit)
                Button("Remove", role: .destructive, action: remove)
            } label: { Image(systemName: "ellipsis").padding(10) }
        }
        .padding(12)
        .background(Color.white.opacity(0.06))
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
}

struct AddMotorcycleView: View {
    @ObservedObject var store: GarageStore
    var editing: GarageMotorcycle?
    let onSaved: (GarageMotorcycle) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var make: String
    @State private var model: String
    @State private var year: String
    @State private var photoItem: PhotosPickerItem?
    @State private var photoData: Data?

    init(store: GarageStore, editing: GarageMotorcycle? = nil, onSaved: @escaping (GarageMotorcycle) -> Void) {
        self.store = store
        self.editing = editing
        self.onSaved = onSaved
        _make = State(initialValue: editing?.make ?? "")
        _model = State(initialValue: editing?.model ?? "")
        _year = State(initialValue: editing.map { String($0.year) } ?? "2025")
        _photoData = State(initialValue: editing?.photoData)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Motorcycle details") {
                    TextField("Make", text: $make)
                    TextField("Model", text: $model)
                    TextField("Year", text: $year)
                }
                Section("Photo") {
                    PhotosPicker(selection: $photoItem, matching: .images) { Label("Choose motorcycle photo", systemImage: "photo") }
                    #if os(iOS)
                    if let photoData, let image = UIImage(data: photoData) {
                        Image(uiImage: image).resizable().scaledToFit().frame(maxHeight: 180).clipShape(RoundedRectangle(cornerRadius: 12))
                    }
                    #else
                    if photoData != nil { Label("Photo selected", systemImage: "photo.fill") }
                    #endif
                }
            }
            .navigationTitle(editing == nil ? "Add motorcycle" : "Edit motorcycle")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { save() }.disabled(make.trimmed.isEmpty || model.trimmed.isEmpty || Int(year) == nil) }
            }
            .task(id: photoItem) { photoData = try? await photoItem?.loadTransferable(type: Data.self) }
        }
    }

    private func save() {
        guard let parsedYear = Int(year) else { return }
        if let editing {
            let updated = GarageMotorcycle(id: editing.id, make: make.trimmed, model: model.trimmed, year: parsedYear, photoData: photoData)
            store.update(updated)
            onSaved(updated)
        } else {
            let saved = store.add(make: make.trimmed, model: model.trimmed, year: parsedYear, photoData: photoData)
            onSaved(saved)
        }
        dismiss()
    }
}

private extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}
