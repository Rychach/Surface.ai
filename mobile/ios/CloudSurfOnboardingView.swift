import SwiftUI

struct MotorcycleOption: Identifiable, Hashable {
    let id: String
    let name: String
    let detail: String
    let icon: String
}

struct CloudSurfOnboardingView: View {
    let onComplete: (String, MotorcycleOption) -> Void
    @State private var riderName = ""
    @State private var selectedBike = CloudSurfMotorcycles.options[0]
    private let accent = Color(red: 0.95, green: 0.10, blue: 0.12)

    var body: some View {
        NavigationStack {
            ZStack {
                Color(red: 0.055, green: 0.05, blue: 0.065).ignoresSafeArea()
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) {
                        Text("Set up your cockpit").font(.largeTitle.bold())
                        Text("Choose your rider profile and motorcycle so Surface can personalize your ride dashboard.")
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Rider profile").font(.headline)
                            TextField("Your name", text: $riderName).textFieldStyle(.roundedBorder)
                        }
                        VStack(alignment: .leading, spacing: 10) {
                            Text("Select motorcycle").font(.headline)
                            ForEach(CloudSurfMotorcycles.options) { bike in
                                Button { selectedBike = bike } label: {
                                    HStack(spacing: 14) {
                                        Image(systemName: bike.icon).font(.title2).foregroundStyle(selectedBike == bike ? accent : .white)
                                        VStack(alignment: .leading) { Text(bike.name).font(.headline); Text(bike.detail).font(.caption).foregroundStyle(.secondary) }
                                        Spacer()
                                        Image(systemName: selectedBike == bike ? "checkmark.circle.fill" : "circle").foregroundStyle(selectedBike == bike ? accent : .secondary)
                                    }
                                    .padding(16).background(Color.white.opacity(selectedBike == bike ? 0.12 : 0.06)).clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                                }.buttonStyle(.plain)
                            }
                        }
                        Button { onComplete(riderName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Rider" : riderName, selectedBike) } label: {
                            Text("Save profile").font(.headline).frame(maxWidth: .infinity).padding(.vertical, 16)
                        }.buttonStyle(.borderedProminent).tint(accent)
                    }.padding(20)
                }
            }.preferredColorScheme(.dark).navigationTitle("Welcome")
        }
    }
}

enum CloudSurfMotorcycles {
    static let options = [
        MotorcycleOption(id: "yamaha_mt10sp_2025", name: "Yamaha MT-10 SP (2025)", detail: "998 cc · Hyper Naked", icon: "motorcycle.fill"),
        MotorcycleOption(id: "kawasaki_klr650_2020", name: "Kawasaki KLR650 (2020)", detail: "652 cc · Adventure", icon: "mountain.2.fill"),
        MotorcycleOption(id: "yamaha_mt09sp_2025", name: "Yamaha MT-09 SP (2025)", detail: "890 cc · Hyper Naked", icon: "bolt.fill"),
        MotorcycleOption(id: "yamaha_tenere_700_2024", name: "Yamaha Ténéré 700 (2024)", detail: "689 cc · Adventure", icon: "mountain.2.fill"),
        MotorcycleOption(id: "yamaha_tracer_9_gt_2025", name: "Yamaha Tracer 9 GT (2025)", detail: "890 cc · Sport Touring", icon: "road.lanes"),
        MotorcycleOption(id: "kawasaki_ninja_1000sx_2024", name: "Kawasaki Ninja 1000SX (2024)", detail: "1,043 cc · Sport Touring", icon: "speedometer"),
        MotorcycleOption(id: "honda_africa_twin_2024", name: "Honda Africa Twin (2024)", detail: "1,084 cc · Adventure", icon: "globe.americas.fill"),
        MotorcycleOption(id: "bmw_r1300gs_2025", name: "BMW R 1300 GS (2025)", detail: "1,300 cc · Adventure", icon: "location.north.line.fill"),
        MotorcycleOption(id: "ducati_multistrada_v4_2025", name: "Ducati Multistrada V4 (2025)", detail: "1,158 cc · Sport Touring", icon: "wind"),
        MotorcycleOption(id: "triumph_tiger_900_2025", name: "Triumph Tiger 900 (2025)", detail: "888 cc · Adventure", icon: "pawprint.fill")
    ]
}
