import os
import subprocess
import tempfile
import time
import unittest
from datetime import date
from pathlib import Path

from nova_radar import RadarError, say, scan

TODAY = date(2026, 12, 28)


class RadarTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def scan(self, **options):
        return scan([self.root], today=TODAY, **options)

    def kinds(self, **options):
        return [f["kind"] for f in self.scan(**options)["findings"]]

    def test_conflicts(self):
        self.write("shop/plan.md", "# Plan\n- **Budget:** 5,000\nNotes: a\n")
        self.write("shop/notes.txt", "Budget: 8000\nNotes: b\n")
        self.write("other/x.md", "Budget: 1\n")
        found = self.scan()["findings"]
        self.assertEqual([(f["kind"], f["fact"], f["projects"]) for f in found], [("conflict", "budget", ["shop"])])
        self.assertIn("8000 (notes.txt)", say(self.scan()))
        self.write("shop/notes.txt", "budget: 5000\n")
        self.assertEqual(self.kinds(), [])
        self.write("shop/notes.txt", "Price: 1\nPrice: 2\n")  # a price list is not a conflict
        self.write("shop/plan.md", "Price: 1\n")
        self.assertEqual(self.kinds(), [])

    def test_tasks(self):
        self.write("a/todo.md", "- [ ] Call Santos about the invoice 2026-12-20\n- [x] Old 2020-01-01\n")
        self.write("b/todo.md", "* [ ] call santos about the invoice\n- [ ] Pay 2027-01-05\n- [ ] Odd 2026-99-99\n")
        found = self.scan()["findings"]
        self.assertEqual([f["kind"] for f in found], ["overdue", "same_task"])
        self.assertEqual(found[0]["days"], 8)

    def test_stalled(self):
        path = self.write("old/a.bin", "x")
        self.write("live/a.bin", "x")
        os.utime(path, (time.time() - 20 * 86400,) * 2)
        self.assertEqual([f["projects"] for f in self.scan()["findings"]], [["old"]])
        self.assertEqual(self.kinds(stalled_days=30), [])

    def test_git(self):
        def git(*argv):
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *argv],
                           cwd=self.root / "app", check=True, capture_output=True)
        self.write("app/a.txt", "x")
        git("init")
        found = self.scan()["findings"]
        self.assertEqual((found[0]["kind"], found[0]["uncommitted"]), ("unsaved", 1))
        git("add", "."), git("commit", "-m", "x")
        self.assertEqual(self.kinds(), [])

    def test_new_and_seen(self):
        self.write("a/x.md", "- [ ] Pay the electric bill 2026-12-01\n")
        first = self.scan()
        self.assertTrue(first["findings"][0]["new"])
        again = scan([self.root], today=date(2026, 12, 30), seen=[f["key"] for f in first["findings"]])
        self.assertFalse(again["findings"][0]["new"])
        self.assertIn("Wala akong nakitang", say(again, only_new=True))

    def test_time_limit_and_missing_folder(self):
        self.write("a/x.md", "x")
        self.assertTrue(self.scan(seconds=-1)["incomplete"])
        with self.assertRaises(RadarError):
            scan([self.root / "gone"])


if __name__ == "__main__":
    unittest.main()
