import FactoryCore
import SwiftUI

/// All text from issues, specs and reviews is untrusted: it is only ever shown as
/// plain `Text(verbatim:)`, never parsed as Markdown or HTML.
struct DetailWindow: View {
    @EnvironmentObject var store: FactoryStore

    var body: some View {
        HSplitView {
            List(selection: Binding(get: { store.selectedID },
                                    set: { if let id = $0 { store.select(id) } })) {
                ForEach(JobGroup.allCases, id: \.self) { group in
                    let rows = store.jobs.filter { $0.group == group }
                    if !rows.isEmpty {
                        Section(group.title) {
                            ForEach(rows) { JobRowView(row: $0).tag($0.id) }
                        }
                    }
                }
            }
            .frame(minWidth: 220, idealWidth: 260, maxWidth: 340)

            Group {
                if let detail = store.detail {
                    JobDetailView(detail: detail)
                } else {
                    Text(verbatim: store.selectedID == nil ? "Select a job." : "Loading…")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minWidth: 460)
        }
    }
}

struct JobDetailView: View {
    @EnvironmentObject var store: FactoryStore
    let detail: JobDetail

    @State private var feedback = ""
    @State private var reason = ""
    @State private var confirmMerge = false
    @State private var confirmReject = false

    private var job: JobRow { detail.job }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                header
                if job.stage == "needs-human" { decisionPanel }
                if let message = store.message {
                    Text(verbatim: message).foregroundStyle(.orange)
                }
                if !detail.protectedHits.isEmpty { protectedWarning }
                if job.stage == "needs-human", !detail.decision.isEmpty {
                    Text(verbatim: "Why it is parked").font(.headline)
                    monoText(detail.decision)
                }
                section("Gate", detail.checks)
                reviews
                section("Spec", detail.spec)
                section("Build notes", detail.build)
                section("Issue (untrusted text)", detail.issue)
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    // MARK: Pieces

    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: job.displayTitle).font(.title2).bold()
            Text(verbatim: "\(job.id) · \(job.stage) · round \(job.round) of \(job.roundLimit)")
                .foregroundStyle(.secondary)
            if let url = Validate.openableURL(job.prUrl), let pr = job.pr {
                Link("Open PR #\(pr) on GitHub", destination: url)
            }
        }
    }

    private var decisionPanel: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: "Your decision").font(.headline)
            if let live = detail.prLive {
                Text(verbatim: "PR is \(live.state.lowercased())\(live.isDraft ? " (draft)" : ""), "
                     + "head \(live.headRefOid.prefix(7)) → \(live.baseRefName)")
                    .font(.callout).foregroundStyle(.secondary)
            }
            TextEditor(text: $feedback)
                .font(.body)
                .frame(height: 80)
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(.quaternary))
            HStack {
                Button("Send feedback to the builder") {
                    store.sendFeedback(feedback)
                    feedback = ""
                }
                .disabled(feedback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || store.busy)

                Button("Merge as is…") { confirmMerge = true }
                    .disabled(!detail.canMerge || store.busy)

                Button("Reject…", role: .destructive) { confirmReject = true }
                    .disabled(store.busy)
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
        .confirmationDialog(mergeTitle, isPresented: $confirmMerge, titleVisibility: .visible) {
            Button("Merge PR") { store.merge() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(verbatim: "This squash-merges exactly the commit shown above. If anyone pushes first, it refuses.")
        }
        .sheet(isPresented: $confirmReject) { rejectSheet }
    }

    private var mergeTitle: String {
        let sha = detail.prLive?.headRefOid.prefix(7) ?? "?"
        return "Merge PR #\(job.pr ?? 0) at \(sha)?"
    }

    private var rejectSheet: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(verbatim: "Reject \(job.displayTitle)").font(.headline)
            Text(verbatim: "The reason is posted on the issue, the PR is closed, and the job ends.")
                .foregroundStyle(.secondary)
            TextEditor(text: $reason)
                .frame(height: 100)
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(.quaternary))
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { confirmReject = false }
                Button("Reject", role: .destructive) {
                    store.reject(reason: reason)
                    reason = ""
                    confirmReject = false
                }
                .disabled(reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 420)
    }

    private var protectedWarning: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: "This PR changes protected files").bold().foregroundStyle(.orange)
            ForEach(detail.protectedHits, id: \.self) { Text(verbatim: $0).font(.system(.caption, design: .monospaced)) }
        }
    }

    @ViewBuilder
    private var reviews: some View {
        let shown = ["correctness", "security", "usability"].filter { !(detail.reviews[$0]?.verdict ?? "").isEmpty }
        if !shown.isEmpty {
            DisclosureGroup("Reviews") {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(shown, id: \.self) { focus in
                        if let review = detail.reviews[focus] {
                            Text(verbatim: "\(focus): \(review.verdict)").bold()
                            monoText(review.text)
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func section(_ title: String, _ text: String) -> some View {
        if !text.isEmpty {
            DisclosureGroup(title) { monoText(text) }
        }
    }

    private func monoText(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.system(.callout, design: .monospaced))
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
