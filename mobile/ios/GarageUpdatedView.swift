import SwiftUI
#if os(iOS)
import UIKit
#endif

struct GarageUpdatedView: View {
    let motorcycle: GarageMotorcycle
    let addMore: () -> Void
    let complete: () -> Void
    private let accent = Color(red: 0.05, green: 0.63, blue: 0.86)

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            VStack(spacing: 26) {
                Spacer()
                HStack(spacing: 12) {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).font(.title)
                    Text("Your garage updated!").font(.title.bold())
                }
                VStack(alignment: .leading, spacing: 12) {
                    #if os(iOS)
                    if let data = motorcycle.photoData, let image = UIImage(data: data) {
                        Image(uiImage: image).resizable().scaledToFill().frame(height: 210).frame(maxWidth: .infinity).clipShape(RoundedRectangle(cornerRadius: 18))
                    } else {
                        Image(systemName: "motorcycle.fill").font(.system(size: 72)).frame(maxWidth: .infinity).frame(height: 210).background(Color.white.opacity(0.06)).clipShape(RoundedRectangle(cornerRadius: 18))
                    }
                    #else
                    Image(systemName: "motorcycle.fill").font(.system(size: 72)).frame(maxWidth: .infinity).frame(height: 210).background(Color.white.opacity(0.06)).clipShape(RoundedRectangle(cornerRadius: 18))
                    #endif
                    Text("\(motorcycle.make) \(motorcycle.model) · \(motorcycle.year.surfaceYear)").font(.title2.bold())
                }
                .padding(18).background(Color.white.opacity(0.05)).clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                Spacer()
                Button(action: addMore) { Label("ADD MORE", systemImage: "plus").font(.headline).frame(maxWidth: .infinity).padding(18) }.buttonStyle(.borderedProminent).tint(accent)
                Button("COMPLETE", action: complete).font(.headline).tracking(1).foregroundStyle(accent)
            }.padding(28)
        }.preferredColorScheme(.dark)
    }
}
