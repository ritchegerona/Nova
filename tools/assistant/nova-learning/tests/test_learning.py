import json
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime
from pathlib import Path

from nova_learning import Learning, LearningError, say_day


def receipt(number, verdict="verified"):
    return {"id": f"task{number}", "verdict": verdict}


class LearningTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "lessons.json"
        self.today = datetime(2026, 12, 27, 9)
        self.nova = Learning(self.path, now=lambda: self.today)

    def status(self, tags=("car", "p0301")):
        return [l["status"] for l in self.nova.recall(tags)]

    def add(self):
        return self.nova.learn("Swap the coil first.", ["car", "P0301"], receipt(1))

    def test_only_verified_tasks_teach(self):
        for verdict in ("unsure", "failed"):
            with self.assertRaises(LearningError):
                self.nova.learn("x", ["car"], receipt(1, verdict))
        self.assertEqual(self.nova.day()["learned"], [])

    def test_trust_needs_three_different_tasks(self):
        lesson = self.add()
        self.nova.record(receipt(1), [lesson])  # same task again
        self.nova.record(receipt(2), [lesson])
        self.nova.record(receipt(2), [lesson])
        self.nova.record(receipt(8, "unsure"), [lesson])
        self.assertEqual(self.status(), ["trial"])
        self.nova.record(receipt(3), [lesson])
        self.assertEqual(self.status(), ["trusted"])

    def test_bad_lesson_is_demoted_then_retired(self):
        lesson = self.add()
        for n in (2, 3):
            self.nova.record(receipt(n), [lesson])
        self.nova.record(receipt(4, "failed"), [lesson])
        self.assertEqual(self.status(), ["trial"])
        for n in (5, 6):
            self.nova.record(receipt(n, "failed"), [lesson])
        self.assertEqual(self.status(), [])
        self.assertEqual(self.nova.day()["retired"], ["Swap the coil first."])
        self.nova.learn("Swap the coil first.", ["P0301", "car"], receipt(7))
        self.assertEqual(self.status(), [])  # one good day does not bring it back

    def test_recall_needs_every_tag(self):
        self.add()
        self.assertEqual(self.status(["car"]), [])
        self.assertEqual(self.status(["Car", "P0301", "toyota"]), ["trial"])

    def test_owner_lessons_come_first_and_stay(self):
        self.add()
        mine = self.nova.teach("Ask me before buying parts", ["car"])
        for n in (1, 2, 3):
            self.nova.record(receipt(n, "failed"), [mine])
        self.assertEqual(self.status(), ["owner", "trial"])
        self.assertIn("Itutuloy ko pa ba?", say_day(self.nova.day()))

    def test_refused_input(self):
        for text, tags in (("password: hunter2", ["pc"]), ("", ["pc"]), ("x" * 501, ["pc"]),
                           ("x", []), ("x", "pc")):
            with self.subTest(text=text[:20], tags=tags), self.assertRaises(LearningError):
                self.nova.teach(text, tags)

    def test_saved_reported_by_day_and_forgotten(self):
        lesson = self.add()
        self.today = datetime(2026, 12, 28, 9)
        again = Learning(self.path, now=lambda: self.today)
        self.assertEqual(again.recall(["car", "p0301"])[0]["id"], lesson)
        self.assertEqual(again.day()["learned"], [])
        self.assertEqual(len(again.day("2026-12-27")["learned"]), 1)
        again.forget(lesson)
        self.assertNotIn("coil", self.path.read_text(encoding="utf-8"))

    def test_command_line(self):
        def call(action, **request):
            run = subprocess.run([sys.executable, "-m", "nova_learning", action],
                                 input=json.dumps({"path": str(self.path), **request}).encode(),
                                 capture_output=True)
            return run.returncode, json.loads(run.stdout)
        call("learn", text="Año ✓", when=["office"], receipt=receipt(1))
        self.assertEqual(call("recall", tags=["office"])[1]["result"][0]["text"], "Año ✓")
        self.assertIn("Año", call("day")[1]["say"])
        self.assertEqual(call("forget", lesson_id="nope")[0], 2)


if __name__ == "__main__":
    unittest.main()
