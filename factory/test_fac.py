import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import fac

PROTECTED = json.loads((Path(__file__).parent / "config.json").read_text())["protected_paths"]


def state(stage, rnd=1, limit=3):
    return {"stage": stage, "round": rnd, "round_limit": limit}


class MoveRules(unittest.TestCase):
    def test_happy_path(self):
        s = state("build")
        for to in ["gate", "review", "decide", "merged"]:
            s = fac.move(s, to, 3)
        self.assertEqual(s["stage"], "merged")

    def test_illegal_jumps_refused(self):
        for here, to in [("build", "merged"), ("build", "review"),
                         ("gate", "decide"), ("merged", "build"),
                         ("decide", "build"), ("needs-human", "gate")]:
            with self.assertRaises(fac.Refusal, msg=f"{here}->{to}"):
                fac.move(state(here), to, 3)

    def test_failed_gate_starts_next_round(self):
        s = fac.move(state("gate", rnd=1), "build", 3)
        self.assertEqual((s["stage"], s["round"]), ("build", 2))

    def test_last_round_cannot_rebuild(self):
        with self.assertRaises(fac.Refusal):
            fac.move(state("review", rnd=3, limit=3), "build", 3)
        # but it can park
        self.assertEqual(fac.move(state("review", rnd=3, limit=3),
                                  "needs-human", 3)["stage"], "needs-human")

    def test_feedback_grants_a_fresh_budget(self):
        s = fac.move(state("needs-human", rnd=3, limit=3), "build", 3)
        self.assertEqual((s["round"], s["round_limit"]), (4, 6))

    def test_move_does_not_mutate(self):
        s = state("build")
        fac.move(s, "gate", 3)
        self.assertEqual(s["stage"], "build")


class Protection(unittest.TestCase):
    def test_control_plane_is_protected(self):
        for p in ["factory/fac.py", "factory/config.json",
                  ".claude/agents/builder.md", ".claude/skills/factory/SKILL.md",
                  ".claude/settings.json", ".claude/settings.local.json",
                  ".github/workflows/ci.yml"]:
            self.assertTrue(fac.is_protected(p, PROTECTED), p)

    def test_ordinary_files_are_not(self):
        for p in ["src/main.rs", "README.md", "factory_notes.md",
                  ".claude/commands/x.md"]:
            self.assertFalse(fac.is_protected(p, PROTECTED), p)

    def test_hits_are_sorted_and_filtered(self):
        got = fac.protected_hits(["src/a.rs", "factory/fac.py", ".github/x"], PROTECTED)
        self.assertEqual(got, [".github/x", "factory/fac.py"])


class JobIds(unittest.TestCase):
    def test_valid(self):
        self.assertTrue(fac.valid_job_id("issue-12"))

    def test_invalid(self):
        for bad in ["", "issue-", "../x", "issue-1/../../x", "issue-1\n", "ISSUE-1"]:
            self.assertFalse(fac.valid_job_id(bad), repr(bad))
            with self.assertRaises(fac.Refusal):
                fac.job_dir(bad)


SHA = "a" * 40


class HumanActions(unittest.TestCase):
    """list/show/human-merge/reject against a throwaway jobs folder."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.jobs = Path(self.tmp.name)
        patcher = mock.patch.object(fac, "JOBS", self.jobs)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.calls = []
        run_patch = mock.patch.object(
            fac, "run", side_effect=lambda cmd, **kw: self.calls.append(cmd) or "")
        run_patch.start()
        self.addCleanup(run_patch.stop)
        self.make("needs-human")

    def make(self, stage):
        d = self.jobs / "issue-1"
        d.mkdir(exist_ok=True)
        (d / "state.json").write_text(json.dumps({
            "id": "issue-1", "issue": 1, "title": "Fix it", "stage": stage,
            "round": 2, "round_limit": 3, "branch": "factory/issue-1",
            "worktree": "/nonexistent", "base": "main", "pr": 7,
            "pr_url": "https://example.test/pr/7", "gated_sha": None}))
        (d / "decision.md").write_text("DECISION: ESCALATE\n\nTouches auth. Ok?\n")

    def stage(self):
        return json.loads((self.jobs / "issue-1" / "state.json").read_text())["stage"]

    def pr(self, **over):
        pr = {"state": "OPEN", "baseRefName": "main",
              "headRefName": "factory/issue-1", "headRefOid": SHA}
        pr.update(over)
        return pr

    def test_step_cannot_enter_terminal_stages(self):
        for to in ["merged", "rejected"]:
            with self.assertRaises(fac.Refusal):
                fac.cmd_step(["issue-1", to])

    def test_human_merge(self):
        with mock.patch.object(fac, "gh_json", return_value=self.pr()):
            fac.cmd_human_merge(["issue-1", "--sha", SHA])
        self.assertEqual(self.stage(), "merged")
        merge = [c for c in self.calls if c[:3] == ["gh", "pr", "merge"]]
        self.assertEqual(len(merge), 1)
        self.assertIn(SHA, merge[0])

    def test_human_merge_refuses_a_moved_head(self):
        with mock.patch.object(fac, "gh_json", return_value=self.pr(headRefOid="b" * 40)):
            with self.assertRaises(fac.Refusal):
                fac.cmd_human_merge(["issue-1", "--sha", SHA])
        self.assertEqual(self.stage(), "needs-human")
        self.assertFalse([c for c in self.calls if c[:3] == ["gh", "pr", "merge"]])

    def test_human_merge_refuses_closed_pr_and_bad_args(self):
        with mock.patch.object(fac, "gh_json", return_value=self.pr(state="CLOSED")):
            with self.assertRaises(fac.Refusal):
                fac.cmd_human_merge(["issue-1", "--sha", SHA])
        for args in (["issue-1"], ["issue-1", "--sha", "abc"],
                     ["issue-1", "--sha", SHA.upper()]):
            with self.assertRaises(fac.Refusal):
                fac.cmd_human_merge(args)

    def test_human_merge_only_from_needs_human(self):
        self.make("build")
        with mock.patch.object(fac, "gh_json", return_value=self.pr()):
            with self.assertRaises(fac.Refusal):
                fac.cmd_human_merge(["issue-1", "--sha", SHA])

    def test_reject_needs_a_reason(self):
        with mock.patch("sys.stdin", io.StringIO("  \n")):
            with self.assertRaises(fac.Refusal):
                fac.cmd_reject(["issue-1"])
        self.assertEqual(self.stage(), "needs-human")

    def test_reject(self):
        with mock.patch("sys.stdin", io.StringIO("Not wanted\n")):
            fac.cmd_reject(["issue-1"])
        self.assertEqual(self.stage(), "rejected")
        self.assertEqual((self.jobs / "issue-1" / "rejection.md").read_text(), "Not wanted\n")
        self.assertTrue([c for c in self.calls if c[:3] == ["gh", "pr", "close"]])

    def test_reject_only_from_needs_human(self):
        self.make("review")
        with mock.patch("sys.stdin", io.StringIO("no")):
            with self.assertRaises(fac.Refusal):
                fac.cmd_reject(["issue-1"])

    def test_list_and_show(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fac.cmd_list(["--json"])
        row = json.loads(out.getvalue())[0]
        self.assertEqual((row["id"], row["stage"], row["pr"]), ("issue-1", "needs-human", 7))
        self.assertEqual(row["summary"], "Touches auth. Ok?")

        live = dict(self.pr(), isDraft=True, files=[{"path": "factory/x"}, {"path": "src/a.rs"}])
        out = io.StringIO()
        with mock.patch.object(fac, "gh_json", return_value=live), \
                contextlib.redirect_stdout(out):
            fac.cmd_show(["issue-1", "--json"])
        shown = json.loads(out.getvalue())
        self.assertEqual(shown["pr_live"]["headRefOid"], SHA)
        self.assertEqual(shown["protected_hits"], ["factory/x"])
        self.assertIn("Touches auth", shown["decision"])

    def test_show_rejects_bad_ids(self):
        with self.assertRaises(fac.Refusal):
            fac.cmd_show(["../etc"])


class Misc(unittest.TestCase):
    def test_first_line_missing_file(self):
        self.assertEqual(fac.first_line("/nonexistent/file"), "")

    def test_config_is_valid(self):
        cfg = json.loads((Path(__file__).parent / "config.json").read_text())
        for key in ["label", "base", "concurrency", "max_rounds", "checks",
                    "protected_paths", "check_timeout_s", "needs_human_label"]:
            self.assertIn(key, cfg)


if __name__ == "__main__":
    unittest.main()
