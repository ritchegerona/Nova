import json
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

CONNECT = Path(__file__).resolve().parents[2] / "connect.py"


class ConnectTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name).resolve()
        self.root = self.temp / "projects"
        self.root.mkdir()
        self.connect("tools", "config.json")

    def connect(self, folder, config, ok=True):
        done = subprocess.run([sys.executable, "-B", str(CONNECT), str(self.temp / folder), str(self.temp / config),
                               str(self.root)], capture_output=True, text=True)
        self.assertEqual(done.returncode == 0, ok, done.stderr)

    def call(self, name, **inputs):
        tool = tomllib.loads((self.temp / "tools" / f"{name}.toml").read_text())
        done = subprocess.run(tool["command"].split(), input=json.dumps(inputs), capture_output=True, text=True)
        return json.loads(done.stdout), len(done.stdout)

    def test_what_runs_without_asking(self):
        risks = {p.stem: tomllib.loads(p.read_text())["risk"] for p in (self.temp / "tools").glob("*.toml")}
        self.assertEqual({n for n, risk in risks.items() if risk != "safe"},
                         {"repair_close", "backup_start", "backup_cancel"})
        self.assertFalse([n for n in risks if n.startswith(("proof", "lessons", "undo", "office_make",
                                                            "office_combine", "office_tidy"))])

    def test_reading_writes_nothing(self):
        before = sorted(self.temp.rglob("*"))
        self.assertTrue(self.call("office_overview", folders=[str(self.root)])[0]["ok"])
        self.assertTrue(self.call("office_search", query="x")[0]["ok"])
        self.assertTrue(self.call("project_radar")[0]["ok"])
        self.assertTrue(self.call("repair_history")[0]["ok"])
        self.assertEqual(sorted(self.temp.rglob("*")), before)

    def test_radar_and_brief_fit_in_novas_limit(self):
        (self.root / "tasks.md").write_text("".join(f"- [ ] Task number {n} {'x' * 150} 2020-01-01\n" for n in range(300)))
        for name in ("project_radar", "daily_brief"):
            answer, size = self.call(name)
            self.assertTrue(answer["ok"])
            self.assertLess(size, 16384, name)

    def test_an_existing_config_is_kept(self):
        (self.temp / "config.json").write_text("mine")
        self.connect("tools", "config.json")
        self.assertEqual((self.temp / "config.json").read_text(), "mine")

    def test_spaces_are_refused(self):
        self.connect("other", "my config.json", ok=False)
        self.assertFalse((self.temp / "other").exists())

    def test_long_files_fit_in_novas_limit(self):
        for name, text in (("lines.txt", "é\n" * 9000), ("one.txt", "\x01" * 90000),
                           ("t.csv", "a,b\n" + "1,2\n" * 9000), ("wide.csv", "é," * 9000)):
            (self.root / name).write_text(text, encoding="utf-8")
            answer, size = self.call("office_read", path=str(self.root / name))
            self.assertTrue(answer["ok"] and answer["result"]["truncated"], name)
            self.assertLess(size, 16384, name)


if __name__ == "__main__":
    unittest.main()
