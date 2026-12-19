import Foundation

public enum FacError: Error, LocalizedError, Equatable {
    case notAProject(String)
    case invalidJobID(String)
    case invalidSHA(String)
    case empty(String)
    case refused(String)
    case badOutput(String)

    public var errorDescription: String? {
        switch self {
        case .notAProject(let p): return "\(p) has no factory/fac.py."
        case .invalidJobID(let s): return "\"\(s)\" is not a job id."
        case .invalidSHA(let s): return "\"\(s)\" is not a full commit id."
        case .empty(let what): return "\(what) is empty."
        case .refused(let m): return m
        case .badOutput(let m): return "Unexpected output from fac.py: \(m)"
        }
    }
}

/// Runs `python3 factory/fac.py ...` in a project. The only way the app changes
/// anything: no logic is repeated here, and fac.py can still refuse. Arguments
/// are passed as an array (no shell); free text goes on stdin.
public struct FacClient: Sendable {
    public let project: URL

    public init(project: URL) { self.project = project }

    public static func isProject(_ url: URL) -> Bool {
        FileManager.default.isReadableFile(
            atPath: url.appendingPathComponent("factory/fac.py").path)
    }

    // MARK: Reads

    public func list() throws -> [JobRow] {
        try decode([JobRow].self, from: run(["list", "--json"]))
    }

    public func show(_ id: String) throws -> JobDetail {
        try requireID(id)
        return try decode(JobDetail.self, from: run(["show", id, "--json"]))
    }

    // MARK: Human decisions

    public func feedback(_ id: String, text: String) throws {
        try requireID(id)
        try requireText(text, "Feedback")
        _ = try run(["feedback", id], stdin: text)
    }

    public func humanMerge(_ id: String, sha: String) throws {
        try requireID(id)
        guard Validate.isSHA(sha) else { throw FacError.invalidSHA(sha) }
        _ = try run(["human-merge", id, "--sha", sha])
    }

    public func reject(_ id: String, reason: String) throws {
        try requireID(id)
        try requireText(reason, "The reason")
        _ = try run(["reject", id], stdin: reason)
    }

    // MARK: Plumbing

    private func requireID(_ id: String) throws {
        guard Validate.isJobID(id) else { throw FacError.invalidJobID(id) }
    }

    private func requireText(_ s: String, _ what: String) throws {
        if s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { throw FacError.empty(what) }
    }

    private func decode<T: Decodable>(_ type: T.Type, from out: String) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        do { return try decoder.decode(type, from: Data(out.utf8)) }
        catch { throw FacError.badOutput(String(describing: error)) }
    }

    /// Blocking; call it off the main thread.
    func run(_ args: [String], stdin: String? = nil) throws -> String {
        guard Self.isProject(project) else { throw FacError.notAProject(project.path) }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = ["python3", "factory/fac.py"] + args
        process.currentDirectoryURL = project
        // A Finder-launched app has a bare PATH; python3, git and gh may live in Homebrew's.
        var env = ProcessInfo.processInfo.environment
        let extra = "/opt/homebrew/bin:/usr/local/bin"
        env["PATH"] = extra + ":" + (env["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin")
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        process.environment = env

        let out = Pipe(), err = Pipe(), inp = Pipe()
        process.standardOutput = out
        process.standardError = err
        process.standardInput = inp
        let outBox = Collector(), errBox = Collector()
        out.fileHandleForReading.readabilityHandler = { outBox.append($0.availableData) }
        err.fileHandleForReading.readabilityHandler = { errBox.append($0.availableData) }

        try process.run()
        if let stdin { inp.fileHandleForWriting.write(Data(stdin.utf8)) }
        try? inp.fileHandleForWriting.close()
        process.waitUntilExit()
        out.fileHandleForReading.readabilityHandler = nil
        err.fileHandleForReading.readabilityHandler = nil
        outBox.append(out.fileHandleForReading.readDataToEndOfFile())
        errBox.append(err.fileHandleForReading.readDataToEndOfFile())

        let stdout = outBox.string, stderr = errBox.string
        guard process.terminationStatus == 0 else {
            let msg = (stderr.isEmpty ? stdout : stderr).trimmingCharacters(in: .whitespacesAndNewlines)
            throw FacError.refused(msg.isEmpty ? "fac.py exited with \(process.terminationStatus)" : msg)
        }
        return stdout
    }
}

private final class Collector: @unchecked Sendable {
    private let lock = NSLock()
    private var data = Data()
    func append(_ d: Data) { lock.lock(); data.append(d); lock.unlock() }
    var string: String { lock.lock(); defer { lock.unlock() }; return String(decoding: data, as: UTF8.self) }
}
