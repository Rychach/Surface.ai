import FactoryCore
import SwiftUI

@main
struct FactoryBarApp: App {
    @StateObject private var store = FactoryStore()

    var body: some Scene {
        MenuBarExtra {
            MenuView().environmentObject(store)
        } label: {
            // The count is the badge: how many jobs wait for a human.
            Label(store.needsYouCount > 0 ? "\(store.needsYouCount)" : "Factory",
                  systemImage: store.needsYouCount > 0 ? "exclamationmark.gearshape.fill" : "gearshape.2")
        }
        .menuBarExtraStyle(.window)

        Window("Software factory", id: "factory") {
            DetailWindow().environmentObject(store)
        }
        .defaultSize(width: 860, height: 620)
    }
}
