import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from nova_device_doctor import DoctorError, examine, say, scan, tools
from tests.pretend import ANDROID, GB, IPHONE, android, iphone, runner

YES = lambda tool: True


def levels(report):
    return {f["code"]: f["level"] for f in report["findings"]}


class DoctorTest(unittest.TestCase):
    def look(self, answers, platform="iphone", device=IPHONE):
        return examine(platform, device, run=runner(answers))

    def test_only_listed_commands_can_run(self):
        with mock.patch.object(subprocess, "run") as real:
            for command in ("idevicediagnostics -u @ restart", "adb -s @ shell rm -rf /data",
                            "adb -s @ reboot", "idevicerestore -e", "fastboot flashing unlock",
                            "idevicepair -u @ unpair"):
                with self.subTest(command=command), self.assertRaises(DoctorError):
                    tools.run(command, IPHONE)
            for device in ("-x", "a;reboot", "a b", "", None):
                with self.subTest(device=device), self.assertRaises(DoctorError):
                    tools.run("adb -s @ shell getprop", device)
            real.assert_not_called()

    def test_every_command_used_is_listed(self):
        used = set(iphone()) | set(android())
        self.assertLessEqual({tuple(c.split()) for c in used}, tools.READ_ONLY)

    def test_iphone_report(self):
        report = self.look(iphone())
        r = report["readings"]
        self.assertEqual((r["battery_health_percent"], r["battery_cycles"], r["battery_design_cycles"],
                          r["charge_percent"], r["system"]), (84, 612, 500, 64, "iOS 26.1"))
        self.assertEqual(levels(report), {"battery_health": "ok", "battery_cycles": "watch",
                                          "storage": "watch"})

    def test_private_details_stay_out(self):
        for report in (self.look(iphone()), self.look(android(), "android", ANDROID)):
            text = json.dumps(report)
            for secret in ("SECRETSERIAL", "356000000000000", "+639170000000", "Ana", IPHONE, ANDROID):
                self.assertNotIn(secret, text)

    def test_battery_layouts_and_nonsense(self):
        for options, health in (({"nested": False}, 84), ({"health": (100, 100)}, None),
                                ({"health": (2400, 3227)}, 74), ({"health": (3300, 3227)}, 100),
                                ({"health": (None, 3227)} , None)):
            answers = iphone(**{k: v for k, v in options.items() if v != (None, 3227)})
            if options.get("health") == (None, 3227):
                answers.pop("idevicediagnostics -u @ ioregentry AppleSmartBattery")
            with self.subTest(options=options):
                report = self.look(answers)
                self.assertEqual(report["readings"]["battery_health_percent"], health)
                self.assertEqual(levels(report)["battery_health"],
                                 "unknown" if health is None else "ok" if health >= 80 else "watch")

    def test_design_cycles_by_model(self):
        for model, design in (("iPhone15,2", 500), ("iPhone15,4", 1000), ("iPhone17,1", 1000),
                              ("iPad14,1", None)):
            with self.subTest(model=model):
                self.assertEqual(self.look(iphone(model=model))["readings"]["battery_design_cycles"], design)

    def test_android_report(self):
        report = self.look(android(), "android", ANDROID)
        self.assertEqual(report["readings"]["model"], "samsung SM-A546E")
        self.assertEqual(report["readings"]["battery_celsius"], 31.0)
        self.assertEqual(levels(report), {"battery_condition": "ok", "storage": "ok"})
        report = self.look(android(health=4, temperature=480, free_kb=1000), "android", ANDROID)
        self.assertEqual(levels(report), {"battery_condition": "problem", "battery_hot": "problem",
                                          "storage": "problem"})

    def test_scan_states(self):
        both = scan(runner({**iphone(), **android("unauthorized")}), YES)
        self.assertEqual([d["state"] for d in both["devices"]], ["ready", "needs_trust"])
        self.assertEqual(scan(runner(iphone(paired=False)), YES)["devices"][0]["state"], "needs_trust")
        stuck = {"idevice_id -l": b"", "irecovery -q": b"CPID: 0x8110\nMODE: Recovery\n"}
        self.assertEqual(scan(runner(stuck), YES)["devices"][0]["state"], "recovery")
        fast = {"adb devices": b"List of devices attached\n", "fastboot devices": b"ABC123\tfastboot\n"}
        self.assertEqual(scan(runner(fast), YES)["devices"][0]["state"], "bootloader")

    def test_nothing_found_differs_from_could_not_look(self):
        quiet = {"idevice_id -l": b"", "adb devices": b"List of devices attached\n\n"}
        self.assertIn("Wala akong nakikitang phone", say(scan(runner(quiet), YES)))
        self.assertIn("Hindi ko nahanap", say(scan(runner({}), YES)))
        self.assertIn("isn't installed", say(scan(runner({}), lambda tool: False), "en"))

    def test_silent_phone_is_an_error_not_a_clean_report(self):
        with self.assertRaises(DoctorError):
            self.look({})

    def test_every_sentence_exists_in_both_languages(self):
        cases = [iphone(), iphone(health=(1, 1), free=0, activation="Unactivated"),
                 iphone(health=(2000, 3227), cycles=3, free=90 * GB), iphone(free=200 * GB)]
        reports = [self.look(c) for c in cases]
        reports += [self.look(android(health=h, temperature=t), "android", ANDROID)
                    for h, t in ((2, 300), (3, 500), (1, 300))]
        for report in reports:
            for language in ("tl", "en"):
                self.assertNotIn("{", say(report, language))

    def test_saved_report_and_command_line(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "phone.json"
            report = examine("iphone", IPHONE, save=path, run=runner(iphone()))
            self.assertEqual(json.loads(path.read_text(encoding="utf-8")), report)
        done = subprocess.run([sys.executable, "-m", "nova_device_doctor", "scan"], input=b"{}",
                              capture_output=True)
        self.assertIn("devices", json.loads(done.stdout)["result"])


if __name__ == "__main__":
    unittest.main()
