import SwiftUI

enum SurfaceTheme {
    static let background = Color(red: 0.035, green: 0.035, blue: 0.045)
    static let panel = Color(red: 0.095, green: 0.095, blue: 0.115)
    static let elevated = Color(red: 0.145, green: 0.14, blue: 0.17)
    static let accent = Color(red: 0.92, green: 0.055, blue: 0.08)
    static let accentPressed = Color(red: 0.68, green: 0.025, blue: 0.04)
    static let information = Color(red: 0.24, green: 0.66, blue: 0.96)
    static let success = Color(red: 0.25, green: 0.82, blue: 0.48)
    static let warning = Color(red: 1.0, green: 0.65, blue: 0.15)
    static let muted = Color.white.opacity(0.62)
    static let cornerRadius: CGFloat = 22
    static let smallCornerRadius: CGFloat = 14
    static let touchTarget: CGFloat = 48
}

struct SurfaceScreen<Content: View>: View {
    let title: String
    let eyebrow: String?
    let content: Content

    init(title: String, eyebrow: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.eyebrow = eyebrow
        self.content = content()
    }

    var body: some View {
        ZStack {
            SurfaceTheme.background.ignoresSafeArea()
            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 20) {
                    if let eyebrow {
                        Text(eyebrow.uppercased())
                            .font(.caption.weight(.bold))
                            .tracking(2)
                            .foregroundStyle(SurfaceTheme.accent)
                    }
                    Text(title)
                        .font(.system(size: 34, weight: .bold, design: .rounded))
                        .foregroundStyle(.white)
                    content
                }
                .padding(.horizontal, 18)
                .padding(.top, 18)
                .padding(.bottom, 110)
            }
        }
        .preferredColorScheme(.dark)
    }
}

struct SurfaceCard<Content: View>: View {
    let content: Content
    init(@ViewBuilder content: () -> Content) { self.content = content() }
    var body: some View {
        content
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(SurfaceTheme.panel)
            .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.cornerRadius, style: .continuous))
    }
}

struct SurfacePrimaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(minHeight: SurfaceTheme.touchTarget)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 18)
            .background(configuration.isPressed ? SurfaceTheme.accentPressed : SurfaceTheme.accent)
            .foregroundStyle(.white)
            .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
    }
}

struct SurfaceIconButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(width: SurfaceTheme.touchTarget, height: SurfaceTheme.touchTarget)
            .contentShape(Rectangle())
            .background(Color.white.opacity(configuration.isPressed ? 0.12 : 0.07))
            .clipShape(Circle())
            .opacity(configuration.isPressed ? 0.7 : 1)
    }
}

extension View {
    func surfacePrimaryButton() -> some View { buttonStyle(SurfacePrimaryButtonStyle()) }
    func surfaceIconButton() -> some View { buttonStyle(SurfaceIconButtonStyle()) }
}

extension Int {
    var surfaceYear: String { String(format: "%04d", self) }
}

struct SurfaceStatusBadge: View {
    let text: String
    let color: Color
    var body: some View {
        Text(text.uppercased())
            .font(.caption2.weight(.bold))
            .tracking(1)
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(color.opacity(0.16))
            .foregroundStyle(color)
            .clipShape(Capsule())
    }
}

struct SurfaceEmptyState: View {
    let icon: String
    let title: String
    let message: String
    var body: some View {
        SurfaceCard {
            VStack(spacing: 10) {
                Image(systemName: icon).font(.largeTitle).foregroundStyle(SurfaceTheme.information)
                Text(title).font(.headline)
                Text(message).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
        }
    }
}
