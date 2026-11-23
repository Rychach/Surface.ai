import PhotosUI
import SwiftUI
#if os(iOS)
import UIKit
#endif

struct GarageMotorcycle: Codable, Identifiable {
    let id: UUID
    var make: String
    var model: String
    var year: Int
    var photoData: Data?
}

struct GarageHelmet: Codable, Identifiable { let id: UUID; var brand: String; var model: String; var photoData: Data? }
struct GarageProfile: Codable, Identifiable { let id: UUID; var motorcycles: [GarageMotorcycle]; var helmets: [GarageHelmet] }

@MainActor
final class GarageStore: ObservableObject {
    @Published var motorcycles: [GarageMotorcycle] = []
    @Published var helmets: [GarageHelmet] = []
    private let vehicleKey = "surface.garage.motorcycles"
    private let helmetKey = "surface.garage.helmets"
    init() { load() }
    func add(make: String, model: String, year: Int, photoData: Data?) -> GarageMotorcycle { let item = GarageMotorcycle(id: UUID(), make: make, model: model, year: year, photoData: photoData); motorcycles.append(item); save(); return item }
    func addHelmet(brand: String, model: String, photoData: Data?) -> GarageHelmet { let item = GarageHelmet(id: UUID(), brand: brand, model: model, photoData: photoData); helmets.append(item); save(); return item }
    func update(_ motorcycle: GarageMotorcycle) { if let index = motorcycles.firstIndex(where: { $0.id == motorcycle.id }) { motorcycles[index] = motorcycle; save() } }
    func updateHelmet(_ helmet: GarageHelmet) { if let index = helmets.firstIndex(where: { $0.id == helmet.id }) { helmets[index] = helmet; save() } }
    func remove(_ motorcycle: GarageMotorcycle) { motorcycles.removeAll { $0.id == motorcycle.id }; save() }
    func removeHelmet(_ helmet: GarageHelmet) { helmets.removeAll { $0.id == helmet.id }; save() }
    private func load() { if let data = UserDefaults.standard.data(forKey: vehicleKey), let value = try? JSONDecoder().decode([GarageMotorcycle].self, from: data) { motorcycles = value }; if let data = UserDefaults.standard.data(forKey: helmetKey), let value = try? JSONDecoder().decode([GarageHelmet].self, from: data) { helmets = value } }
    private func save() { if let data = try? JSONEncoder().encode(motorcycles) { UserDefaults.standard.set(data, forKey: vehicleKey) }; if let data = try? JSONEncoder().encode(helmets) { UserDefaults.standard.set(data, forKey: helmetKey) } }
}
