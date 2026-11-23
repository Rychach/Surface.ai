import Foundation
import SwiftUI
import WebKit

struct NavigationMapSearchView: View {
    let provider: NavigationProvider
    @State private var query = ""
    @State private var submittedQuery = ""

    var body: some View {
        VStack(spacing: 14) {
            safestRouteSummary

            HStack(spacing: 8) {
                TextField("Search an address or business", text: $query)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { submittedQuery = query }

                Button("Search") { submittedQuery = query }
                    .surfacePrimaryButton()
                    .frame(width: 100)
            }

            HStack {
                Label(provider.label, systemImage: provider.symbolName)
                    .font(.subheadline.weight(.semibold))
                Spacer()
                if provider == .coyote {
                    Text("Alerts open in the Coyote site/app")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            ProviderWebView(provider: provider, query: submittedQuery)
                .frame(minHeight: 360)
                .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.cornerRadius, style: .continuous))
        }
    }

    private var safestRouteSummary: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 14) {
                HStack(alignment: .top) {
                    VStack(alignment: .leading, spacing: 5) {
                        Text("SAFEST ROUTE")
                            .font(.caption.weight(.bold))
                            .tracking(2)
                            .foregroundStyle(SurfaceTheme.success)
                        Text("Safety overview")
                            .font(.title3.bold())
                    }
                    Spacer()
                    SurfaceStatusBadge(text: "Low risk", color: SurfaceTheme.success)
                }

                HStack(spacing: 10) {
                    SafetyMetric(value: "8.7", label: "Route score", color: SurfaceTheme.success)
                    SafetyMetric(value: "2", label: "Cautions", color: SurfaceTheme.warning)
                    SafetyMetric(value: "45", label: "Max km/h", color: SurfaceTheme.information)
                }

                HStack(spacing: 10) {
                    Image(systemName: "checkmark.shield.fill")
                        .foregroundStyle(SurfaceTheme.success)
                    Text("Prioritizes safer roads, lower-risk conditions, and fewer active alerts.")
                        .font(.caption)
                        .foregroundStyle(SurfaceTheme.muted)
                }

                Button {
                    submittedQuery = query
                } label: {
                    HStack {
                        Image(systemName: "location.north.line.fill")
                        Text("Use safest route")
                        Spacer()
                        Image(systemName: "arrow.right")
                    }
                }
                .surfacePrimaryButton()
            }
        }
    }
}

private struct SafetyMetric: View {
    let value: String
    let label: String
    let color: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(value)
                .font(.title2.bold())
                .foregroundStyle(color)
            Text(label)
                .font(.caption2)
                .foregroundStyle(SurfaceTheme.muted)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .background(Color.white.opacity(0.05))
        .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
    }
}


struct ProviderWebView: UIViewRepresentable {
    let provider: NavigationProvider
    let query: String

    func makeUIView(context: Context) -> WKWebView {
        let webView = WKWebView()
        webView.allowsBackForwardNavigationGestures = true
        load(query: query, provider: provider, in: webView)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        load(query: query, provider: provider, in: webView)
    }
}

struct GoogleMapsSearchView: View {
    var body: some View {
        NavigationMapSearchView(provider: .googleMaps)
            .navigationTitle("Google Maps")
            .navigationBarTitleDisplayMode(.inline)
    }
}

extension NavigationProvider {
    var symbolName: String {
        switch self {
        case .appleMaps: return "map.fill"
        case .googleMaps: return "mappin.and.ellipse"
        case .waze: return "car.fill"
        case .coyote: return "exclamationmark.triangle.fill"
        }
    }

    var mapURL: URL? {
        NavigationMapURLBuilder.url(provider: self, query: "")
    }
}

enum NavigationMapURLBuilder {
    static func url(provider: NavigationProvider, query: String) -> URL? {
        let destination = query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "United States" : query
        var components: URLComponents?

        switch provider {
        case .appleMaps:
            components = URLComponents(string: "https://maps.apple.com/")
            components?.queryItems = [URLQueryItem(name: "q", value: destination)]
        case .googleMaps:
            components = URLComponents(string: "https://www.google.com/maps/search/")
            components?.queryItems = [
                URLQueryItem(name: "api", value: "1"),
                URLQueryItem(name: "query", value: destination)
            ]
        case .waze:
            components = URLComponents(string: "https://www.waze.com/ul")
            components?.queryItems = [
                URLQueryItem(name: "q", value: destination),
                URLQueryItem(name: "navigate", value: "no")
            ]
        case .coyote:
            components = URLComponents(string: "https://www.coyote.eu/")
            components?.queryItems = [URLQueryItem(name: "q", value: destination)]
        }
        return components?.url
    }
}

private func load(query: String, provider: NavigationProvider, in webView: WKWebView) {
    guard let url = NavigationMapURLBuilder.url(provider: provider, query: query), webView.url != url else { return }
    webView.load(URLRequest(url: url))
}
