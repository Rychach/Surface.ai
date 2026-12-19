import Foundation

/// One line of `fac.py list`.
public struct JobRow: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let issue: Int
    public let title: String
    public let stage: String
    public let round: Int
    public let roundLimit: Int
    public let pr: Int?
    public let prUrl: String?
    public let branch: String
    public let summary: String

    public init(id: String, issue: Int, title: String, stage: String, round: Int,
                roundLimit: Int, pr: Int?, prUrl: String?, branch: String, summary: String) {
        self.id = id; self.issue = issue; self.title = title; self.stage = stage
        self.round = round; self.roundLimit = roundLimit; self.pr = pr
        self.prUrl = prUrl; self.branch = branch; self.summary = summary
    }

    public var group: JobGroup { JobGroup(stage: stage) }

    /// "Fix it" if the job has a title, else "Issue #4".
    public var displayTitle: String { title.isEmpty ? "Issue #\(issue)" : title }
}

public enum JobGroup: Int, CaseIterable, Sendable {
    case needsYou, running, done

    public init(stage: String) {
        switch stage {
        case "needs-human": self = .needsYou
        case "merged", "rejected": self = .done
        default: self = .running
        }
    }

    public var title: String {
        switch self {
        case .needsYou: return "Needs you"
        case .running: return "Running"
        case .done: return "Done"
        }
    }
}

public struct Review: Codable, Equatable, Sendable {
    public let verdict: String
    public let text: String
}

/// What GitHub says about the PR right now (only for parked jobs).
public struct PRLive: Codable, Equatable, Sendable {
    public let state: String
    public let baseRefName: String
    public let headRefName: String
    public let headRefOid: String
    public let isDraft: Bool
}

/// The output of `fac.py show`.
public struct JobDetail: Codable, Equatable, Sendable {
    public let job: JobRow
    public let issue: String
    public let spec: String
    public let build: String
    public let checks: String
    public let reviews: [String: Review]
    public let decision: String
    public let prLive: PRLive?
    public let protectedHits: [String]

    /// A human may merge only an open PR whose head we have shown them.
    public var canMerge: Bool { job.stage == "needs-human" && prLive?.state == "OPEN" }
}

public enum Validate {
    /// `issue-<digits>`, the only job ids fac.py accepts.
    public static func isJobID(_ s: String) -> Bool {
        s.range(of: #"^issue-[0-9]+$"#, options: .regularExpression) != nil
    }

    /// A full lowercase git commit id.
    public static func isSHA(_ s: String) -> Bool {
        s.range(of: #"^[0-9a-f]{40}$"#, options: .regularExpression) != nil
    }

    /// Only https links to github.com are ever opened from the app.
    public static func openableURL(_ s: String?) -> URL? {
        guard let s, let url = URL(string: s), url.scheme == "https",
              url.host == "github.com" else { return nil }
        return url
    }
}
