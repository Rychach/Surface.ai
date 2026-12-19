import XCTest
@testable import FactoryCore

final class ModelTests: XCTestCase {
    // Same shape as `fac.py list` and `fac.py show` print.
    let row = """
    {"id":"issue-1","issue":1,"title":"Fix it","stage":"needs-human","round":2,
     "round_limit":3,"pr":7,"pr_url":"https://github.com/o/r/pull/7",
     "branch":"factory/issue-1","summary":"Touches auth. Ok?"}
    """

    func decoder() -> JSONDecoder {
        let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d
    }

    func testDecodesAJobRow() throws {
        let r = try decoder().decode(JobRow.self, from: Data(row.utf8))
        XCTAssertEqual(r.roundLimit, 3)
        XCTAssertEqual(r.prUrl, "https://github.com/o/r/pull/7")
        XCTAssertEqual(r.group, .needsYou)
    }

    func testDecodesARowWithoutAPR() throws {
        let json = """
        {"id":"issue-2","issue":2,"title":"","stage":"build","round":1,"round_limit":3,
         "pr":null,"pr_url":null,"branch":"b","summary":""}
        """
        let r = try decoder().decode(JobRow.self, from: Data(json.utf8))
        XCTAssertNil(r.pr)
        XCTAssertEqual(r.displayTitle, "Issue #2")
        XCTAssertEqual(r.group, .running)
    }

    func testDecodesADetail() throws {
        let json = """
        {"job":\(row),"issue":"i","spec":"s","build":"b","checks":"GATE: PASS",
         "reviews":{"security":{"verdict":"VERDICT: PASS","text":"ok"}},
         "decision":"DECISION: ESCALATE","pr_live":{"state":"OPEN","baseRefName":"main",
         "headRefName":"factory/issue-1","headRefOid":"\(String(repeating: "a", count: 40))",
         "isDraft":true},"protected_hits":["factory/x"]}
        """
        let d = try decoder().decode(JobDetail.self, from: Data(json.utf8))
        XCTAssertEqual(d.protectedHits, ["factory/x"])
        XCTAssertEqual(d.prLive?.headRefOid.count, 40)
        XCTAssertTrue(d.canMerge)
    }

    func testGroups() {
        XCTAssertEqual(JobGroup(stage: "merged"), .done)
        XCTAssertEqual(JobGroup(stage: "rejected"), .done)
        for s in ["build", "gate", "review", "decide"] { XCTAssertEqual(JobGroup(stage: s), .running) }
    }

    func testValidation() {
        XCTAssertTrue(Validate.isJobID("issue-12"))
        for bad in ["", "issue-", "../x", "issue-1/../x", "issue-1\n", "ISSUE-1"] {
            XCTAssertFalse(Validate.isJobID(bad), bad)
        }
        XCTAssertTrue(Validate.isSHA(String(repeating: "a", count: 40)))
        XCTAssertFalse(Validate.isSHA(String(repeating: "A", count: 40)))
        XCTAssertFalse(Validate.isSHA("abc"))
        XCTAssertNotNil(Validate.openableURL("https://github.com/o/r/pull/7"))
        for bad in ["http://github.com/x", "https://evil.test/github.com", "file:///etc/passwd", ""] {
            XCTAssertNil(Validate.openableURL(bad), bad)
        }
        XCTAssertNil(Validate.openableURL(nil))
    }
}

/// Runs the real bridge against a stand-in fac.py that records what it was given.
final class ClientTests: XCTestCase {
    var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("factorybar-\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: dir.appendingPathComponent("factory"), withIntermediateDirectories: true)
        let fake = """
        import sys, json
        args = sys.argv[1:]
        if args[0] == "list":
            print(json.dumps([{"id":"issue-1","issue":1,"title":"T","stage":"build","round":1,
              "round_limit":3,"pr":None,"pr_url":None,"branch":"b","summary":""}]))
        elif args[0] == "reject" and sys.stdin.read().strip() == "boom":
            print("REFUSED: not parked", file=sys.stderr); sys.exit(1)
        else:
            print(json.dumps({"args": args, "stdin": sys.stdin.read()}))
        """
        try fake.write(to: dir.appendingPathComponent("factory/fac.py"),
                       atomically: true, encoding: .utf8)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: dir) }

    func testListGoesThroughTheScript() throws {
        let rows = try FacClient(project: dir).list()
        XCTAssertEqual(rows.map(\.id), ["issue-1"])
    }

    func testFeedbackTravelsOnStdinNotInArguments() throws {
        let text = "quote \" and $(touch pwned) and 'single'\nnewline"
        let out = try FacClient(project: dir).run(["feedback", "issue-1"], stdin: text)
        let obj = try JSONSerialization.jsonObject(with: Data(out.utf8)) as! [String: Any]
        XCTAssertEqual(obj["args"] as? [String], ["feedback", "issue-1"])
        XCTAssertEqual(obj["stdin"] as? String, text)
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("pwned").path))
    }

    func testARefusalSurfacesTheMessage() {
        XCTAssertThrowsError(try FacClient(project: dir).reject("issue-1", reason: "boom")) {
            XCTAssertEqual($0 as? FacError, .refused("REFUSED: not parked"))
        }
    }

    func testBadInputNeverReachesTheScript() {
        let c = FacClient(project: dir)
        XCTAssertThrowsError(try c.humanMerge("issue-1", sha: "abc"))
        XCTAssertThrowsError(try c.humanMerge("../x", sha: String(repeating: "a", count: 40)))
        XCTAssertThrowsError(try c.feedback("issue-1", text: "  \n"))
        XCTAssertThrowsError(try c.reject("issue-1", reason: ""))
        XCTAssertThrowsError(try c.show("nope"))
    }

    func testNotAProject() {
        let empty = FileManager.default.temporaryDirectory
        XCTAssertThrowsError(try FacClient(project: empty).list())
    }
}
