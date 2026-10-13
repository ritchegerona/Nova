import json
import tempfile
import unittest
from pathlib import Path

from nova_permissions import Gate, Owner, PermissionProblem


class PermissionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.log, self.now, self.ran = Path(temp.name) / "log.jsonl", 0, []
        self.gate = Gate(self.log, clock=lambda: self.now)
        self.owner = Owner(self.gate)

        def tool(name):
            return lambda **a: self.ran.append((name, a)) or name
        self.gate.register("look", tool("look"), "read", lambda **a: "tumingin")
        self.gate.register("edit", tool("edit"), "change", lambda file: f"baguhin ang {file}")
        self.gate.register("wipe", tool("wipe"), "danger", lambda drive: f"burahin ang {drive}",
                           target=lambda drive: drive)
        self.gate.register("save", tool("save"), lambda delete: "danger" if delete else "change",
                           lambda delete: "mag-save", target=lambda delete: "files")

    def events(self):
        return [json.loads(line)["what"] for line in self.log.read_text(encoding="utf-8").splitlines()]

    def test_read_runs_at_once(self):
        self.assertEqual(self.gate.call("look"), {"status": "done", "result": "look"})

    def test_change_waits_and_runs_once(self):
        ask = self.gate.call("edit", file="a.txt")
        self.assertEqual((ask["status"], self.ran), ("ask", []))
        self.assertIn("a.txt", ask["say"])
        self.owner.approve(ask["id"])
        self.assertEqual(self.ran, [("edit", {"file": "a.txt"})])
        with self.assertRaises(PermissionProblem):
            self.owner.approve(ask["id"])
        self.assertEqual(self.events(), ["asked", "approved", "started", "finished"])

    def test_danger_needs_two_answers(self):
        ask = self.gate.call("wipe", drive="SanDisk 32 GB")
        with self.assertRaises(PermissionProblem):
            self.owner.confirm(ask["id"], "BURAHIN SanDisk 32 GB")
        step = self.owner.approve(ask["id"])
        self.assertEqual((step["status"], self.ran), ("confirm", []))
        self.owner.approve(ask["id"])  # a second tap on OK is not a confirmation
        self.assertEqual(self.ran, [])
        self.owner.confirm(ask["id"], " burahin sandisk 32 gb ")
        self.assertEqual(len(self.ran), 1)

    def test_wrong_phrase_cancels(self):
        ask = self.gate.call("wipe", drive="X")
        self.owner.approve(ask["id"])
        with self.assertRaises(PermissionProblem):
            self.owner.confirm(ask["id"], "oo")
        with self.assertRaises(PermissionProblem):
            self.owner.confirm(ask["id"], "BURAHIN X")
        self.assertEqual(self.ran, [])

    def test_requests_expire(self):
        ask, wipe = self.gate.call("edit", file="a"), self.gate.call("wipe", drive="X")
        self.owner.approve(wipe["id"])
        self.now = 121
        with self.assertRaises(PermissionProblem):
            self.owner.confirm(wipe["id"], "BURAHIN X")
        self.assertEqual(len(self.owner.waiting()), 1)
        self.now = 601
        with self.assertRaises(PermissionProblem):
            self.owner.approve(ask["id"])
        self.assertEqual((self.ran, self.owner.waiting()), ([], []))

    def test_arguments_cannot_change_after_asking(self):
        files = ["a"]
        ask = self.gate.call("edit", file=files)
        files.append("everything")
        self.owner.approve(ask["id"])
        self.assertEqual(self.ran[0][1], {"file": ["a"]})

    def test_level_can_depend_on_arguments(self):
        self.assertEqual(self.gate.call("save", delete=False)["level"], "change")
        self.assertEqual(self.gate.call("save", delete=True)["level"], "danger")

    def test_always_is_for_changes_only(self):
        for name in ("wipe", "nope"):
            with self.assertRaises(PermissionProblem):
                self.owner.always(name)
        self.owner.always("edit")
        self.owner.always("save")
        self.assertEqual(self.gate.call("edit", file="a")["status"], "done")
        self.assertEqual(self.gate.call("save", delete=True)["status"], "ask")
        self.owner.always("edit", False)
        self.assertEqual(self.gate.call("edit", file="a")["status"], "ask")

    def test_deny_unknown_and_failures(self):
        ask = self.gate.call("edit", file="a")
        self.owner.deny(ask["id"])
        with self.assertRaises(PermissionProblem):
            self.owner.approve(ask["id"])
        with self.assertRaises(PermissionProblem):
            self.gate.call("format_everything")
        self.gate.register("bad", lambda: 1 / 0, "read", lambda: "x")
        with self.assertRaises(ZeroDivisionError):
            self.gate.call("bad")
        self.assertEqual(self.events(), ["asked", "denied", "refused", "started", "failed"])

    def test_danger_must_name_its_target(self):
        with self.assertRaises(PermissionProblem):
            self.gate.register("x", print, "danger", lambda: "x")


if __name__ == "__main__":
    unittest.main()
