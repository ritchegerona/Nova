"""Needs the other prototypes on PYTHONPATH."""
import tempfile
import unittest
from pathlib import Path

try:
    from nova_toolbox import build
except ImportError:
    build = None
from nova_permissions import Owner, PermissionProblem


@unittest.skipIf(build is None, "the other prototypes are not on PYTHONPATH")
class ToolboxTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name).resolve()
        self.root = self.temp / "projects"
        self.root.mkdir()
        (self.temp / "secret.txt").write_text("secret")
        for name in ("a.csv", "b.csv"):
            (self.root / name).write_text("Item,Qty\nPen,1\n")
        self.gate = build([self.root], self.temp / "nova")
        self.owner = Owner(self.gate)

    def names(self):
        return sorted(p.name for p in self.root.rglob("*") if p.is_file())

    def test_reading_stays_inside_the_folders(self):
        self.assertEqual(self.gate.call("office_search", folders=[self.root], query="pen")["result"]["total"], 2)
        for path in (self.temp / "secret.txt", self.root / "../secret.txt"):
            with self.assertRaises(PermissionProblem):
                self.gate.call("office_read", path=str(path))
        with self.assertRaises(PermissionProblem):
            build([self.temp], self.temp / "nova")

    def test_change_asks_then_can_be_undone(self):
        plan = self.gate.call("office_plan_moves", folder=self.root)["result"]
        ask = self.gate.call("office_tidy", plan=plan)
        self.assertFalse((self.root / "Spreadsheets").exists())
        self.owner.approve(ask["id"])
        self.assertTrue((self.root / "Spreadsheets/a.csv").exists())
        self.owner.approve(self.gate.call("undo", folder=self.root)["id"])
        self.assertTrue((self.root / "a.csv").exists())
        self.assertFalse((self.root / "Spreadsheets").exists())

    def test_combine_and_outside_output(self):
        files = [self.root / "a.csv", self.root / "b.csv"]
        ask = self.gate.call("office_combine", files=files, output=self.root / "all.xlsx")
        self.assertEqual(self.owner.approve(ask["id"])["result"]["result"]["rows"], 2)
        ask = self.gate.call("office_combine", files=files, output=self.temp / "out.xlsx")
        with self.assertRaises(PermissionProblem):
            self.owner.approve(ask["id"])
        self.assertFalse((self.temp / "out.xlsx").exists())


if __name__ == "__main__":
    unittest.main()
