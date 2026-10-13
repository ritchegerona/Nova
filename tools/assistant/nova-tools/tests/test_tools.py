import json
import os
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parents[1] / "nova_tools.py"


class ToolsTest(unittest.TestCase):
    """Runs the real program, the way NOVA would."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name).resolve()
        self.root = self.temp / "projects"
        self.root.mkdir()
        (self.root / "a.csv").write_text("Name,Qty\nAna,1\nBen,2\n", encoding="utf-8")
        (self.root / "b.csv").write_text("Name,Qty\nAna,5\nBen,2\n", encoding="utf-8")
        (self.temp / "secret.txt").write_text("secret")
        self.configure()

    def configure(self, **changes):
        data = {"folders": [str(self.root)], "private": str(self.temp / "nova"), **changes}
        (self.temp / "config.json").write_text(json.dumps(data))

    def call(self, name, body=None, **inputs):
        body = json.dumps(inputs).encode() if body is None else body
        done = subprocess.run([sys.executable, str(TOOL), name], input=body, capture_output=True, cwd="/",
                              env={**os.environ, "NOVA_TOOLS_CONFIG": str(self.temp / "config.json")})
        self.assertEqual(done.stderr, b"")
        answer = json.loads(done.stdout)
        self.assertEqual(done.returncode, 0 if answer["ok"] else 1)
        return answer

    def fails(self, code, name, body=None, **inputs):
        answer = self.call(name, body, **inputs)
        self.assertEqual((answer["ok"], answer.get("code")), (False, code), answer)

    def test_list_matches_the_functions(self):
        import inspect
        sys.path.insert(0, str(TOOL.parent))
        import nova_tools
        self.assertEqual(len(self.call("list")["result"]), len(nova_tools.TOOLS))
        for name, t in nova_tools.TOOLS.items():
            parameters = list(inspect.signature(t["run"]).parameters.values())[1:]
            self.assertEqual({p.name: p.default is not p.empty for p in parameters},
                             {n: d.startswith("optional") for n, d in t["inputs"].items()}, name)

    def test_bad_input_always_gets_an_answer(self):
        for body in (b"x{", b"[]", b"\xff", b'{"zzz": 1}', b"", b'{"path": 5}'):
            with self.subTest(body=body):
                self.fails("bad_input", "office_read", body)
        self.fails("bad_input", "nope")
        self.fails("failed", "office_read", path=str(self.root / "none.txt"))

    def test_settings(self):
        self.configure(private=str(self.root / "nova"))
        self.fails("not_set_up", "usb_drives")
        self.configure(folders=[str(self.temp / "gone")])
        self.fails("not_set_up", "usb_drives")
        (self.temp / "config.json").unlink()
        self.fails("not_set_up", "usb_drives")

    def test_only_allowed_folders(self):
        for path in (self.temp / "secret.txt", self.root / "../secret.txt"):
            self.fails("not_allowed", "office_read", path=str(path))
        self.fails("not_allowed", "office_search", query="secret", folders=[str(self.temp)])
        self.fails("not_allowed", "proof_start", task="x", folder=str(self.temp), checks=[])

    def test_reading(self):
        self.assertEqual(self.call("office_search", query="ana")["result"]["total"], 2)
        result = self.call("office_compare", old=str(self.root / "a.csv"), new=str(self.root / "b.csv"), key="Name")
        self.assertEqual(len(result["result"]["changed"]), 1)
        (self.root / "big.txt").write_text("x" * 90000)
        big = self.call("office_read", path=str(self.root / "big.txt"))["result"]
        self.assertTrue(big["truncated"] and big["parts"][0]["text"].startswith("xxx"))
        self.assertTrue(self.call("office_overview", folders=[str(self.root)])["ok"])
        self.assertTrue(self.call("phone_scan")["say"])
        self.assertTrue(self.call("usb_drives")["ok"])

    def test_changes_are_off_until_turned_on_then_undoable(self):
        plan = self.call("office_plan_tidy", folder=str(self.root))["result"]
        self.fails("changes_off", "office_tidy", plan=plan)
        self.configure(allow_changes="yes")  # only a real true counts
        self.fails("changes_off", "office_tidy", plan=plan)
        self.configure(allow_changes=True)
        done = self.call("office_tidy", plan=plan)["result"]
        self.assertTrue((self.root / "Spreadsheets/a.csv").exists())
        preview = self.call("undo_preview", folder=str(self.root))["result"]
        self.assertEqual(preview["id"], done["undo_id"])
        self.assertIn("Naibalik", self.call("undo", undo_id=done["undo_id"])["say"])
        self.assertTrue((self.root / "a.csv").exists())
        files = [str(self.root / n) for n in ("a.csv", "b.csv")]
        self.assertEqual(self.call("office_combine", files=files, output=str(self.root / "all.xlsx"))
                         ["result"]["result"]["rows"], 4)
        self.fails("not_allowed", "office_combine", files=files, output=str(self.temp / "all.xlsx"))

    def test_letters(self):
        from docx import Document
        letter = Document()
        letter.add_paragraph("Hi {{Name}}")
        letter.save(self.root / "t.docx")
        inputs = {"template": str(self.root / "t.docx"), "table": str(self.root / "a.csv"),
                  "output_folder": str(self.root / "out"), "name_pattern": "{{Name}}"}
        self.assertEqual(len(self.call("office_preview_letters", **inputs)["result"]["files"]), 2)
        self.configure(allow_changes=True)
        self.fails("failed", "office_make_letters", **{**inputs, "name_pattern": "{{Nope}}"})
        self.assertFalse((self.root / "out").exists())
        self.assertTrue(self.call("office_make_letters", **inputs)["ok"])
        self.assertTrue((self.root / "out/Ana.docx").exists())

    def test_proof_and_lessons(self):
        def task(work):
            check = {"id": "made", "type": "file_exists", "path": "new.txt"}
            job = self.call("proof_start", task="t", folder=str(self.root), checks=[check])["result"]["task_id"]
            work()
            return job, self.call("proof_finish", task_id=job)["result"]
        job, result = task(lambda: None)
        self.assertEqual(result["dashboard"]["ver"]["v"], "contradicted")
        self.fails("failed", "lessons_learn", text="x", tags=["a"], task_id=job)
        job, result = task(lambda: (self.root / "new.txt").write_text("x"))
        self.assertEqual(result["receipt"]["verdict"], "verified")
        lesson = self.call("lessons_learn", text="Mag-preview muna", tags=["office"], task_id=job)["result"]["lesson_id"]
        self.assertEqual(self.call("lessons_recall", tags=["office"])["result"][0]["id"], lesson)
        self.assertTrue(self.call("lessons_record", task_id=job, used=[lesson])["ok"])
        self.assertIn("Mag-preview", self.call("lessons_day")["say"])

    def test_agent_cannot_choose_commands(self):
        argv = [sys.executable, "-c", "pass"]
        for commands, verdict in (([], "unsure"), ([argv], "verified")):
            self.configure(proof_commands=commands)
            job = self.call("proof_start", task="t", folder=str(self.root),
                            checks=[{"id": "c", "type": "command", "argv": argv}])["result"]["task_id"]
            self.assertEqual(self.call("proof_finish", task_id=job)["result"]["receipt"]["verdict"], verdict)

    def test_command_time_is_shared(self):
        sys.path.insert(0, str(TOOL.parent))
        import nova_tools
        checks = [{"id": str(n), "type": "command", "argv": ["x"], **more}
                  for n, more in enumerate(({}, {"timeout": 999}, {"timeout": 5}))]
        self.call("proof_start", task="t", folder=str(self.root), checks=checks)
        record = json.loads(next((self.temp / "nova/proof").glob("*.open.json")).read_text())
        limits = [c["timeout"] for c in record["checks"]]
        self.assertEqual(limits[2], 5)
        self.assertLessEqual(sum(limits), nova_tools.CHECK_SECONDS)

    def pretend_phone(self):
        """Fake phone tools on PATH, so the whole route is run."""
        import plistlib
        import runpy
        pretend = runpy.run_path(str(TOOL.parent.parent / "nova-device-doctor/tests/pretend.py"))
        IPHONE, iphone = pretend["IPHONE"], pretend["iphone"]
        answers = {c.replace("@", IPHONE): a.decode() for c, a in iphone().items()}
        answers[f"ideviceinfo -u {IPHONE} -q com.apple.mobile.backup -x"] = plistlib.dumps({"WillEncrypt": False}).decode()
        answers[f"ideviceinfo -u {IPHONE} -q com.apple.disk_usage -x"] = plistlib.dumps(
            {"TotalDataCapacity": 2 * 10 ** 9, "TotalDataAvailable": 10 ** 9,
             "TotalDiskCapacity": 2 * 10 ** 9, "AmountDataAvailable": 10 ** 9}).decode()
        folder = self.temp / "tools"
        folder.mkdir()
        (folder / "answers.json").write_text(json.dumps(answers))
        script = f"""#!{sys.executable}
import json, os, plistlib, sys
name = os.path.basename(sys.argv[0])
if name == "idevicebackup2":
    place = os.path.join(sys.argv[-1], sys.argv[2]); os.makedirs(place)
    open(os.path.join(place, "Manifest.db"), "w").write("x")
    open(os.path.join(place, "Status.plist"), "wb").write(plistlib.dumps({{"SnapshotState": "finished"}}))
    sys.exit()
answer = json.load(open({str(folder / "answers.json")!r})).get(" ".join([name] + sys.argv[1:]))
sys.exit("no answer") if answer is None else print(answer)
"""
        for name in ("idevice_id", "idevicepair", "ideviceinfo", "idevicediagnostics", "idevicebackup2"):
            (folder / name).write_text(script)
            (folder / name).chmod(stat.S_IRWXU)
        old = os.environ["PATH"]
        os.environ["PATH"] = f"{folder}{os.pathsep}{old}"
        self.addCleanup(os.environ.__setitem__, "PATH", old)
        return IPHONE

    @unittest.skipIf(os.name == "nt", "the pretend tools are Unix scripts")
    def test_phone_care(self):
        phone = {"platform": "iphone", "device_id": self.pretend_phone()}
        self.assertEqual(self.call("phone_scan")["result"]["devices"][0]["id"], phone["device_id"])
        repair = self.call("repair_open", **phone, label="iPhone ni Ana", problem="Battery")["result"]
        self.assertEqual(repair["before"]["battery_health_percent"], 84)
        self.assertIn("iPhone ni Ana", self.call("daily_brief")["say"])
        self.fails("changes_off", "backup_start", **phone)
        self.configure(allow_changes=True)
        started = self.call("backup_start", **phone)
        self.assertIn("result", started, started)
        self.assertEqual(started["result"]["encrypted"], False)
        for _ in range(100):
            backup = self.call("backup_status")
            if backup["result"]["state"] != "running":
                break
            time.sleep(0.05)
        self.assertEqual(backup["result"]["state"], "finished")
        self.assertIn("passwords", backup["say"])
        self.call("repair_note", repair_id=repair["id"], text="Pinalitan")
        self.fails("bad_input", "repair_close", repair_id=repair["id"], outcome="fixed", platform="iphone")
        self.assertEqual(self.call("repair_close", repair_id=repair["id"], outcome="fixed", **phone)["result"]["changes"], [])
        self.assertEqual(len(self.call("repair_history")["result"]), 1)

    def test_radar_and_brief(self):
        self.assertTrue(self.call("daily_brief")["say"])
        (self.root / "a.md").write_text("Budget: 5\n- [ ] Pay the bill 2020-01-01\n")
        (self.root / "b.md").write_text("Budget: 9\n")
        found = self.call("project_radar")["result"]["findings"]
        self.assertEqual([(f["kind"], f["new"]) for f in found], [("conflict", True), ("overdue", True)])
        self.assertIn("Budget".lower(), self.call("daily_brief")["say"].lower())
        self.assertIn("Wala akong nakitang", self.call("daily_brief")["say"])  # already told
        self.assertEqual(len(self.call("project_radar")["result"]["findings"]), 2)


if __name__ == "__main__":
    unittest.main()
