import json
import os
import stat
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

from nova_care import CareError, Repairs, cancel, say_backup, say_repair, start, status

UDID = "00008110-000A1B2C3D4E5F60"
ROOM = {"storage_total_bytes": 10 ** 9, "storage_free_bytes": 9 * 10 ** 8}
FAKE = """#!{python}
import os, plistlib, sys, time
mode = os.environ["FAKE"]
if mode == "refuse":
    sys.exit("ERROR: device is locked")
if "pull" in sys.argv:
    open(os.path.join(sys.argv[-1], "photo.jpg"), "w").write("x") if mode != "empty" else None
    sys.exit(0)
assert sys.argv[3:5] == ["backup", "--full"], sys.argv
place = os.path.join(sys.argv[-1], sys.argv[2])
os.makedirs(place)
open(os.path.join(place, "Manifest.db"), "w").write("db")
time.sleep(30 if mode == "slow" else 0)
state = "new" if mode == "partial" else "finished"
open(os.path.join(place, "Status.plist"), "wb").write(plistlib.dumps({{"SnapshotState": state}}))
"""


def report(**readings):
    return {"readings": {"model": "iPhone14,5", "battery_health_percent": 74, **readings}}


class RepairsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "repairs.json"

    def test_a_whole_repair(self):
        repair = Repairs(self.path).open(UDID, "iPhone ni Ana", "Mabilis maubos ang battery", report())
        with self.assertRaises(CareError):
            Repairs(self.path).open(UDID, "iPhone ni Ana", "iba pa", report())
        Repairs(self.path).note(repair["id"], "Pinalitan ang battery")
        with self.assertRaisesRegex(CareError, "different phone"):
            Repairs(self.path).close(repair["id"], "fixed", "other", report())
        closed = Repairs(self.path).close(repair["id"], "fixed", UDID, report(battery_health_percent=100))
        self.assertEqual(closed["changes"], [{"reading": "battery_health_percent", "before": 74, "after": 100}])
        self.assertIn("naayos", say_repair(closed))
        for action in (lambda: Repairs(self.path).note(repair["id"], "x"),
                       lambda: Repairs(self.path).close(repair["id"], "fixed"),
                       lambda: Repairs(self.path).note("nope", "x")):
            with self.assertRaises(CareError):
                action()
        Repairs(self.path).open(UDID, "iPhone ni Ana", "Basag ang screen", report())
        Repairs(self.path).open("other", "Android", "Mabagal", report())
        self.assertEqual([r["problem"] for r in Repairs(self.path).history(UDID)],
                         ["Basag ang screen", "Mabilis maubos ang battery"])
        self.assertEqual(len(Repairs(self.path).history()), 3)
        self.assertNotIn(UDID, self.path.read_text(encoding="utf-8"))

    def test_bad_input(self):
        repair = Repairs(self.path).open(UDID, "A", "B", report())
        for outcome in ("great", None):
            with self.assertRaises(CareError):
                Repairs(self.path).close(repair["id"], outcome)
        with self.assertRaises(CareError):
            Repairs(self.path).note(repair["id"], " ")


@unittest.skipIf(os.name == "nt", "the pretend tools are Unix scripts")
class BackupTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder, tools = Path(temp.name) / "backups", Path(temp.name) / "tools"
        tools.mkdir()
        for name in ("idevicebackup2", "adb"):
            (tools / name).write_text(FAKE.format(python=sys.executable))
            (tools / name).chmod(stat.S_IRWXU)
        patch = mock.patch.dict(os.environ, {"PATH": str(tools), "FAKE": "good"})
        patch.start()
        self.addCleanup(patch.stop)

    def finish(self, mode, platform="iphone"):
        os.environ["FAKE"] = mode
        job = start(platform, UDID, self.folder, ROOM, encrypted=False)
        self.assertEqual(job["state"], "running")
        return self.wait(job)

    def wait(self, job):
        for _ in range(200):
            result = status(self.folder, job["backup_id"])
            if result["state"] != "running":
                return result
            time.sleep(0.05)
        self.fail("still running")

    def test_results_are_checked(self):
        for mode, platform, state in (("good", "iphone", "finished"), ("partial", "iphone", "failed"),
                                      ("refuse", "iphone", "failed"), ("good", "android", "finished"),
                                      ("empty", "android", "failed")):
            with self.subTest(mode=mode, platform=platform):
                result = self.finish(mode, platform)
                self.assertEqual(result["state"], state, result)
                self.assertNotIn(UDID, json.dumps(result))
                self.assertTrue(say_backup(result))
                if mode == "refuse":
                    self.assertIn("locked", result["problem"])
        self.assertEqual(self.folder.stat().st_mode & 0o077, 0)

    def test_one_at_a_time_and_cancel(self):
        os.environ["FAKE"] = "slow"
        job = start("iphone", UDID, self.folder, ROOM)
        with self.assertRaisesRegex(CareError, "already running"):
            start("iphone", UDID, self.folder, ROOM)
        cancel(self.folder, job["backup_id"])
        self.assertEqual(self.wait(job)["state"], "cancelled")
        with self.assertRaises(CareError):
            cancel(self.folder, job["backup_id"])

    def test_refusals(self):
        for platform, device, readings in (("iphone", "-x", ROOM), ("toaster", UDID, ROOM),
                                           ("iphone", UDID, {}),
                                           ("iphone", UDID, {"storage_total_bytes": 10 ** 18, "storage_free_bytes": 0})):
            with self.subTest(device=device, readings=readings), self.assertRaises(CareError):
                start(platform, device, self.folder, readings)
        self.assertIsNone(status(self.folder))
        with mock.patch.dict(os.environ, {"PATH": "/nowhere"}), self.assertRaisesRegex(CareError, "installed"):
            start("iphone", UDID, self.folder, ROOM)

    def test_dead_worker_is_not_reported_as_running(self):
        job = self.finish("good")
        path = self.folder / job["backup_id"] / "job.json"
        path.write_text(json.dumps({**json.loads(path.read_text()), "state": "running", "beat": time.time() - 100}))
        self.assertEqual(status(self.folder)["state"], "stopped")


if __name__ == "__main__":
    unittest.main()
