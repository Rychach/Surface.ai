import AppKit
import FactoryCore
import SwiftUI

@MainActor
final class FactoryStore: ObservableObject {
    private static let projectKey = "projectPath"

    @Published private(set) var project: URL?
    @Published private(set) var jobs: [JobRow] = []
    @Published private(set) var detail: JobDetail?
    @Published var selectedID: String?
    @Published private(set) var message: String?
    @Published private(set) var busy = false

    private var knownNeedsYou: Set<String>?  // nil until the first refresh: no alerts for old jobs
    private var timer: Timer?

    var needsYouCount: Int { jobs.filter { $0.group == .needsYou }.count }

    init() {
        if let path = UserDefaults.standard.string(forKey: Self.projectKey) {
            let url = URL(fileURLWithPath: path)
            if FacClient.isProject(url) { project = url }
        }
        Notifier.requestPermission()
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
    }

    // MARK: Project

    func chooseProject() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose the project that contains factory/fac.py"
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard FacClient.isProject(url) else {
            message = "\(url.lastPathComponent) has no factory/fac.py."
            return
        }
        UserDefaults.standard.set(url.path, forKey: Self.projectKey)
        project = url
        knownNeedsYou = nil
        selectedID = nil
        detail = nil
        message = nil
        refresh()
    }

    // MARK: Reading

    func refresh() {
        guard let project else { jobs = []; return }
        let client = FacClient(project: project)
        let wanted = selectedID
        Task {
            do {
                let rows = try await Task.detached { try client.list() }.value
                let detail = await Task.detached { () -> JobDetail? in
                    guard let wanted else { return nil }
                    return try? client.show(wanted)
                }.value
                self.apply(rows, detail: detail)
            } catch {
                self.message = error.localizedDescription
            }
        }
    }

    private func apply(_ rows: [JobRow], detail: JobDetail?) {
        jobs = rows.sorted { ($0.group.rawValue, $0.issue) < ($1.group.rawValue, $1.issue) }
        let now = Set(rows.filter { $0.group == .needsYou }.map(\.id))
        if let known = knownNeedsYou {
            for row in rows where now.contains(row.id) && !known.contains(row.id) {
                Notifier.needsYou(row)
            }
        }
        knownNeedsYou = now
        if selectedID != nil { self.detail = detail }
    }

    func select(_ id: String) {
        selectedID = id
        detail = nil
        refresh()
    }

    // MARK: Human decisions (fac.py does the work and may refuse)

    func sendFeedback(_ text: String) {
        act { try $0.feedback($1, text: text) }
    }

    func merge() {
        guard let sha = detail?.prLive?.headRefOid else { return }
        act { try $0.humanMerge($1, sha: sha) }
    }

    func reject(reason: String) {
        act { try $0.reject($1, reason: reason) }
    }

    private func act(_ work: @escaping @Sendable (FacClient, String) throws -> Void) {
        guard let project, let id = selectedID, !busy else { return }
        let client = FacClient(project: project)
        busy = true
        message = nil
        Task {
            do {
                try await Task.detached { try work(client, id) }.value
                message = "Done."
            } catch {
                message = error.localizedDescription
            }
            busy = false
            refresh()
        }
    }

    // MARK: Running the factory

    /// Opens Terminal in the project with `claude "/factory run"`. The agents need a
    /// Claude Code session, which this app does not host.
    func runFactory() {
        guard let project else { return }
        let path = project.path
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let source = """
        tell application "Terminal"
            activate
            do script "cd " & quoted form of "\(path)" & " && claude \\"/factory run\\""
        end tell
        """
        var error: NSDictionary?
        NSAppleScript(source: source)?.executeAndReturnError(&error)
        if let error { message = "Could not open Terminal: \(error[NSAppleScript.errorMessage] ?? "unknown")" }
    }
}
