import FactoryCore
import SwiftUI

/// The menu-bar popover: a glance at every job, with the ones that need you first.
struct MenuView: View {
    @EnvironmentObject var store: FactoryStore
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if store.project == nil {
                Text(verbatim: "Choose the project folder that has factory/fac.py.")
                Button("Choose folder…") { store.chooseProject() }
            } else if store.jobs.isEmpty {
                Text(verbatim: "No jobs yet. Label a GitHub issue “factory” and run the factory.")
                    .foregroundStyle(.secondary)
            } else {
                ForEach(JobGroup.allCases, id: \.self) { group in
                    let rows = store.jobs.filter { $0.group == group }
                    if !rows.isEmpty {
                        Text(verbatim: group.title).font(.caption).foregroundStyle(.secondary)
                        ForEach(rows) { row in
                            Button { open(row) } label: { JobRowView(row: row) }
                                .buttonStyle(.plain)
                        }
                    }
                }
            }
            if let message = store.message {
                Text(verbatim: message).font(.caption).foregroundStyle(.orange)
            }
            Divider()
            HStack {
                Button("Open window") { show() }
                Button("Run factory") { store.runFactory() }.disabled(store.project == nil)
                Spacer()
                Menu("More") {
                    Button("Refresh") { store.refresh() }
                    Button("Choose folder…") { store.chooseProject() }
                    Divider()
                    Button("Quit") { NSApplication.shared.terminate(nil) }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
            }
        }
        .padding(14)
        .frame(width: 360)
    }

    private func open(_ row: JobRow) {
        store.select(row.id)
        show()
    }

    private func show() {
        NSApp.activate(ignoringOtherApps: true)
        openWindow(id: "factory")
    }
}

struct JobRowView: View {
    let row: JobRow

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(verbatim: row.displayTitle).lineLimit(1)
                Spacer()
                Text(verbatim: row.stage).font(.caption).foregroundStyle(color)
            }
            if !row.summary.isEmpty {
                Text(verbatim: row.summary).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
        }
        .contentShape(Rectangle())
    }

    private var color: Color {
        switch row.group {
        case .needsYou: return .orange
        case .running: return .blue
        case .done: return row.stage == "merged" ? .green : .secondary
        }
    }
}
