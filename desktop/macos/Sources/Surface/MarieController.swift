import AppKit
import SwiftUI
import WebKit

/// Owns the one web view that runs the Marie web app. It outlives the
/// window, so closing the window doesn't end a conversation or sign you out.
@MainActor
final class MarieController: NSObject, ObservableObject {
    static let shared = MarieController()

    /// The web app's address. Override with
    /// `defaults write com.cloudsurf.surface.mac serverURL https://…/marie/`.
    static var appURL: URL {
        let stored = UserDefaults.standard.string(forKey: "serverURL") ?? ""
        return URL(string: stored).flatMap { $0.scheme == "https" ? $0 : nil }
            ?? URL(string: "https://surface-marie.fly.dev/marie/")!
    }

    @Published private(set) var inCall = false
    @Published private(set) var loadError: String?
    private var checkedPageLocation = false

    let webView: WKWebView

    override init() {
        let configuration = WKWebViewConfiguration()
        // Sign-ins persist between launches, like a browser.
        configuration.websiteDataStore = .default()
        // Marie's voice plays without a click first (the shortcut starts calls).
        configuration.mediaTypesRequiringUserActionForPlayback = []
        configuration.userContentController.addUserScript(WKUserScript(
            source: Self.bridgeScript, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        webView = WKWebView(frame: .zero, configuration: configuration)
        super.init()
        configuration.userContentController.add(WeakMessageHandler(self), name: "surface")
        webView.uiDelegate = self
        webView.navigationDelegate = self
        webView.allowsBackForwardNavigationGestures = false
        webView.setValue(false, forKey: "drawsBackground")
        webView.load(URLRequest(url: Self.appURL))
    }

    /// Reports whether a conversation is live, from the mic button's state.
    private static let bridgeScript = """
    (() => {
      const mic = document.getElementById("mic");
      if (!mic) return;
      const report = () => window.webkit.messageHandlers.surface.postMessage(
        { inCall: mic.classList.contains("live") || mic.classList.contains("busy") });
      new MutationObserver(report).observe(mic, { attributes: true, attributeFilter: ["class"] });
      report();
    })();
    """

    /// Starts or ends a conversation. If Marie isn't ready (signed out, still
    /// loading), brings the window forward instead.
    func toggleTalk() {
        let script = """
        (() => {
          const talk = document.getElementById("talk");
          const mic = document.getElementById("mic");
          if (!mic || !talk || talk.classList.contains("hidden")) return false;
          mic.click();
          return true;
        })();
        """
        webView.evaluateJavaScript(script) { [weak self] result, _ in
            if (result as? Bool) != true { self?.showWindow() }
        }
    }

    func reload() {
        loadError = nil
        webView.load(URLRequest(url: Self.appURL))
    }

    func showWindow() {
        NSApp.activate(ignoringOtherApps: true)
        if let window = NSApp.windows.first(where: { $0.identifier?.rawValue.hasPrefix("main") == true || $0.title == "Surface" }) {
            window.makeKeyAndOrderFront(nil)
        }
    }

    fileprivate func receive(_ body: Any) {
        if let message = body as? [String: Any], let live = message["inCall"] as? Bool {
            inCall = live
        }
    }

    private func isAppPage(_ url: URL) -> Bool {
        url.scheme == "https" && url.host == Self.appURL.host
    }
}

extension MarieController: WKUIDelegate {
    /// Microphone (and camera, unused) only for the Surface server itself.
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) {
        decisionHandler(origin.protocol == "https" && origin.host == Self.appURL.host ? .grant : .deny)
    }

    /// Links that open a new window (maps results) go to your default browser.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = navigationAction.request.url { NSWorkspace.shared.open(url) }
        return nil
    }
}

extension MarieController: WKNavigationDelegate {
    /// The app stays on the Surface server; anything else (maps, the
    /// authenticator link) opens in the app that handles it.
    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = navigationAction.request.url else { return decisionHandler(.cancel) }
        if isAppPage(url) || ["about", "blob", "data"].contains(url.scheme ?? "") {
            decisionHandler(.allow)
        } else {
            NSWorkspace.shared.open(url)
            decisionHandler(.cancel)
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        loadError = nil
        checkPageLocation()
    }

    /// Asks the page for the rider's position once per launch. This brings up
    /// the web view's own "allow location" prompt early, and records whether
    /// the pages (Ride, Community, Marie) can actually get a position, where
    /// it can be checked from outside the app
    /// (`defaults read com.cloudsurf.surface.mac pageLocation`).
    private func checkPageLocation() {
        guard !checkedPageLocation else { return }
        checkedPageLocation = true
        let probe = """
        return await new Promise((resolve) => {
          if (!navigator.geolocation) return resolve("no location service in this web view");
          navigator.geolocation.getCurrentPosition(
            () => resolve("working"),
            (error) => resolve(["", "refused", "position unavailable", "timed out"][error.code] || "failed"),
            { timeout: 20000, maximumAge: 60000 });
        });
        """
        webView.callAsyncJavaScript(probe, arguments: [:], in: nil, in: .page) { result in
            let outcome = (try? result.get()) as? String ?? "could not be checked"
            UserDefaults.standard.set(outcome, forKey: "pageLocation")
        }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        loadError = "Can't reach Surface right now. Check your internet connection, then press ⌘R."
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        loadError = "Can't reach Surface right now. Check your internet connection, then press ⌘R."
    }
}

/// Avoids a retain cycle between the web view's content controller and us.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: MarieController?
    init(_ target: MarieController) { self.target = target }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        let body = message.body
        MainActor.assumeIsolated { target?.receive(body) }
    }
}

/// The window's content: the web view, with a message if the server is unreachable.
struct MarieWindow: View {
    @EnvironmentObject private var marie: MarieController

    var body: some View {
        ZStack(alignment: .bottom) {
            WebViewHost(webView: marie.webView)
                .ignoresSafeArea()
            if let error = marie.loadError {
                HStack(spacing: 10) {
                    Text(error).font(.callout)
                    Button("Retry") { marie.reload() }
                }
                .padding(12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                .padding()
            }
        }
        .background(Color(red: 0.04, green: 0.06, blue: 0.09))
    }
}

struct WebViewHost: NSViewRepresentable {
    let webView: WKWebView
    func makeNSView(context: Context) -> WKWebView { webView }
    func updateNSView(_ nsView: WKWebView, context: Context) {}
}
