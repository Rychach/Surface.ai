import json
import unittest
from pathlib import Path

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
