import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from nova_proof import ProofError, finish, load_receipt, say, start, to_dashboard

OK = [sys.executable, "-c", "print('fine')"]
BAD = [sys.executable, "-c", "import sys; print('API_KEY=abc123'); sys.exit(1)"]


class ProofTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "project"
        self.root.mkdir()
        self.store = Path(temp.name) / "store"

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content if isinstance(content, str) else json.dumps(content),
                        encoding="utf-8")

    def run_task(self, checks, work=lambda: None, expected=None, **options):
        task = start("test task", self.root, checks, self.store, expected)
        work()
        return finish(task, self.store, **options)

    def test_real_work_is_verified(self):
        checks = [{"id": "made", "type": "file_exists", "path": "a.txt"},
                  {"id": "text", "type": "file_contains", "path": "a.txt", "text": "hi"},
                  {"id": "touched", "type": "file_changed", "path": "a.txt"}]
        r = self.run_task(checks, lambda: self.write("a.txt", "hi"))
        self.assertEqual(r["verdict"], "verified")
        self.assertEqual(r["changes"]["added"], ["a.txt"])
        self.assertEqual(load_receipt(r["id"], self.store), r)

    def test_agent_that_did_nothing_fails(self):
        r = self.run_task([{"id": "made", "type": "file_exists", "path": "a.txt"}])
        self.assertEqual(r["verdict"], "failed")
        self.assertIn("made", say(r))

    def test_already_true_is_unsure_unless_keep(self):
        self.write("a.txt", "hi")
        check = {"id": "c", "type": "file_contains", "path": "a.txt", "text": "hi"}
        self.assertEqual(self.run_task([check])["verdict"], "unsure")
        self.assertEqual(self.run_task([{**check, "keep": True}])["verdict"], "verified")

    def test_no_checks_is_unsure(self):
        self.assertEqual(self.run_task([])["verdict"], "unsure")

    def test_commands(self):
        ok, bad = ({"id": "c", "type": "command", "argv": a} for a in (OK, BAD))
        self.assertEqual(self.run_task([ok])["verdict"], "unsure")  # not allowed
        self.assertEqual(self.run_task([ok], allowed_commands=[OK])["verdict"], "verified")
        r = self.run_task([bad], allowed_commands=[BAD])
        self.assertEqual(r["verdict"], "failed")
        self.assertNotIn("abc123", json.dumps(r))

    def test_command_timeout_is_unsure(self):
        slow = [sys.executable, "-c", "import time; time.sleep(9)"]
        check = {"id": "c", "type": "command", "argv": slow, "timeout": 0.3}
        self.assertEqual(self.run_task([check], allowed_commands=[slow])["verdict"], "unsure")

    def test_owner_answer(self):
        check = {"id": "quiet", "type": "ask_owner", "question": "Is the noise gone?"}
        self.assertEqual(self.run_task([check])["verdict"], "unsure")
        self.assertEqual(self.run_task([check], confirmations={"quiet": True})["verdict"], "verified")
        self.assertEqual(self.run_task([check], confirmations={"quiet": False})["verdict"], "failed")
        self.assertEqual(self.run_task([check], confirmations={"quiet": "yes"})["verdict"], "unsure")

    def test_unexpected_change_is_unsure(self):
        def work():
            self.write("src/a.txt", "x")
            self.write("other.txt", "x")
        check = {"id": "made", "type": "file_exists", "path": "src/a.txt"}
        r = self.run_task([check], work, expected=["src/*"])
        self.assertEqual((r["verdict"], r["unexpected_changes"]), ("unsure", ["other.txt"]))
        self.assertIn("other.txt", say(r, "en"))

    def test_repair_readings(self):
        checks = [{"id": "code", "type": "json_value", "path": "scan.json", "key": "codes",
                   "op": "not_contains", "value": "P0301"},
                  {"id": "misfires", "type": "json_value", "path": "scan.json",
                   "key": "live.misfires", "op": "lte", "value": 2}]
        broken = {"codes": ["P0301"], "live": {"misfires": 48}}
        for after, verdict in (
                ({"codes": [], "live": {"misfires": 0}}, "verified"),
                ({"codes": [], "live": {"misfires": 31}}, "failed"),  # code cleared, not fixed
                ({"codes": []}, "unsure"),                            # sensor gave no reading
                ({"codes": [], "live": {"misfires": "0"}}, "unsure"),
                (broken, "failed")):
            with self.subTest(after=after):
                self.write("scan.json", broken)
                r = self.run_task(checks, lambda: self.write("scan.json", after))
                self.assertEqual(r["verdict"], verdict)

    def test_no_before_reading_is_unsure(self):
        check = {"id": "t", "type": "json_value", "path": "s.json", "key": "t", "op": "lt", "value": 9}
        r = self.run_task([check], lambda: self.write("s.json", {"t": 1}))
        self.assertEqual(r["verdict"], "unsure")

    def test_store_inside_root_is_not_a_change(self):
        self.store = self.root / ".proof"
        r = self.run_task([])
        self.assertEqual(r["changes"]["added"], [])

    def test_bad_input_is_refused(self):
        for checks in ([{"id": "x", "type": "file_exists", "path": "../secret"}],
                       [{"id": "x", "type": "magic"}],
                       [{"id": "x", "type": "file_exists"}],
                       [{"id": "x", "type": "file_exists", "path": "a"}] * 2):
            with self.subTest(checks=checks), self.assertRaises(ProofError):
                start("t", self.root, checks, self.store)
        with self.assertRaises(ProofError):
            finish("../../etc/passwd", self.store)

    def test_finish_only_once(self):
        r = self.run_task([])
        with self.assertRaises(ProofError):
            finish(r["id"], self.store)

    def test_dashboard_format(self):
        check = {"id": "made", "type": "file_exists", "path": "a.txt"}
        ask = {"id": "ok", "type": "ask_owner", "question": "OK?"}
        make = lambda: self.write("a.txt", "x")
        for checks, work, state, verdict in (([check], make, "done", "proven"),
                                             ([check, ask], lambda: self.write("a.txt", "y"),
                                              "open", "not_enough"),
                                             ([check], lambda: None, "open", "contradicted")):
            (self.root / "a.txt").unlink(missing_ok=True)
            with self.subTest(verdict=verdict):
                task = to_dashboard(self.run_task(checks, work))
                self.assertEqual((task["s"], task["ver"]["v"], task["ver"]["by"]),
                                 (state, verdict, "measured"))
                self.assertEqual(bool(task["ver"]["missing"]), verdict != "proven")
                self.assertTrue(all(e["t"] == "note" and isinstance(e["x"], str) for e in task["ev"]))

    def cli(self, action, request):
        done = subprocess.run([sys.executable, "-m", "nova_proof", action], text=True,
                              input=json.dumps(request), capture_output=True)
        return done.returncode, json.loads(done.stdout)

    def test_command_line(self):
        check = {"id": "made", "type": "file_exists", "path": "a.txt"}
        code, out = self.cli("start", {"task": "Año ✓", "root": str(self.root),
                                       "checks": [check], "store": str(self.store)})
        self.assertEqual(code, 0)
        self.write("a.txt", "x")
        code, out = self.cli("finish", {"task_id": out["task_id"], "store": str(self.store)})
        self.assertEqual((code, out["receipt"]["verdict"]), (0, "verified"))
        code, out = self.cli("finish", {"wrong": 1})
        self.assertEqual(code, 2)
        self.assertIn("error", out)


if __name__ == "__main__":
    unittest.main()
