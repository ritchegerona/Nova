import json
import os
import plistlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from nova_bootable import BootableError, SimulatedDrive, check_image, describe, list_drives, plan, write

MB = 1024 * 1024


def image(size=9 * MB + 123, table=True, iso=True):
    data = bytearray(os.urandom(size))
    data[:512] = bytes(512)
    if table:
        data[446 + 4], data[510:512] = 0x17, b"\x55\xaa"
    data[32769:32774] = b"CD001" if iso else b"xxxxx"
    return bytes(data)


def mac(**changes):
    disk = {"BusProtocol": "USB", "Internal": False, "WritableMedia": True, "TotalSize": 32 * 10 ** 9,
            "MediaName": "Ultra  Fit", **changes}
    return lambda argv: plistlib.dumps({"WholeDisks": ["disk4"]} if argv[1] == "list" else disk)


def linux(**changes):
    disk = {"name": "sdb", "path": "/dev/sdb", "type": "disk", "tran": "usb", "ro": False, "size": 10 ** 9,
            "vendor": "SanDisk", "model": "Ultra", "serial": "A1", "mountpoints": [None],
            "children": [{"mountpoints": ["/media/ana/USB"]}], **changes}
    return lambda argv: json.dumps({"blockdevices": [disk]}).encode()


def windows(**changes):
    disk = {"Number": 2, "FriendlyName": "SanDisk", "Bus": "USB", "Size": 10 ** 9, "SerialNumber": "A1",
            "IsBoot": False, "IsSystem": False, "IsReadOnly": False, **changes}
    return lambda argv: json.dumps([disk]).encode()


class BootableTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        self.iso = self.dir / "linux.iso"
        self.iso.write_bytes(image())
        self.drive = SimulatedDrive(self.dir / "usb.img", 16 * MB)

    def test_drive_lists(self):
        self.assertEqual(list_drives("darwin", mac()), [{"device": "/dev/disk4", "name": "Ultra Fit",
                         "size": 32 * 10 ** 9, "serial": None, "usable": True}])
        self.assertEqual(list_drives("linux", linux())[0]["name"], "SanDisk Ultra")
        self.assertEqual(list_drives("win32", windows())[0]["device"], r"\\.\PhysicalDrive2")

    def test_risky_drives_are_left_out(self):
        for platform, run in (
                ("darwin", mac(Internal=True)), ("darwin", mac(BusProtocol="SATA")),
                ("darwin", mac(WritableMedia=False)), ("darwin", mac(TotalSize=4 * 10 ** 12)),
                ("linux", linux(tran="nvme")), ("linux", linux(mountpoints=["/"])),
                ("linux", linux(children=[{"children": [{"mountpoints": ["/home"]}]}])),
                ("linux", linux(size=0)), ("linux", linux(ro=True)),
                ("win32", windows(IsBoot=True)), ("win32", windows(IsSystem=None)),
                ("win32", windows(Bus="NVMe"))):
            self.assertEqual(list_drives(platform, run), [], (platform, run([0, "info"])))
        with self.assertRaises(BootableError):
            list_drives("linux", lambda argv: b"nonsense")

    @unittest.skipUnless(sys.platform == "linux", "uses the real lsblk")
    def test_real_list_command_works(self):
        self.assertIsInstance(list_drives(), list)

    def test_images(self):
        good = check_image(self.iso)
        self.assertEqual((good["method"], good["checked"]), ("write", False))
        self.assertTrue(check_image(self.iso, good["sha256"].upper())["checked"])
        for wrong in ("0" * 64, "short"):
            with self.assertRaises(BootableError):
                check_image(self.iso, wrong)
        self.iso.write_bytes(image(table=False))
        self.assertEqual(check_image(self.iso)["method"], "files")
        with self.assertRaises(BootableError):  # Windows-style image
            plan(self.iso, self.drive.info())
        for data in (image(table=False, iso=False), b"tiny"):
            self.iso.write_bytes(data)
            with self.assertRaises(BootableError):
                check_image(self.iso)

    def test_write_and_verify(self):
        steps = []
        job = plan(self.iso, self.drive.info())
        result = write(job, self.drive, lambda done, total: steps.append(done))
        self.assertTrue(result["verified"])
        self.assertEqual(steps[-1], job["image"]["size"])
        self.assertEqual(self.drive.path.read_bytes()[:job["image"]["size"]], self.iso.read_bytes())
        self.assertIn("LAHAT", describe(job))

    def test_refusals(self):
        with self.assertRaises(BootableError):
            plan(self.iso, SimulatedDrive(self.dir / "small.img", MB).info())
        job = plan(self.iso, self.drive.info())
        other = SimulatedDrive(self.dir / "other.img", 16 * MB, serial="SIM2")
        for drive in (other, "/dev/disk0", list_drives("linux", linux())[0]):
            with self.subTest(drive=drive), self.assertRaises(BootableError):
                write(job, drive)
        self.assertEqual(set(other.path.read_bytes()), {0})

    def test_faulty_drive_and_changed_image(self):
        class Faulty(SimulatedDrive):
            def open(self):
                handle = super().open()
                if self.path.read_bytes()[510:512] == b"\x55\xaa":  # reading back
                    handle.seek(5 * MB)
                    handle.write(b"broken")
                    handle.seek(0)
                return handle
        bad = Faulty(self.dir / "bad.img", 16 * MB)
        with self.assertRaisesRegex(BootableError, "faulty"):
            write(plan(self.iso, bad.info()), bad)
        job = plan(self.iso, self.drive.info())
        self.iso.write_bytes(image())
        with self.assertRaisesRegex(BootableError, "changed"):
            write(job, self.drive)

    @unittest.skipUnless(sys.platform == "linux", "uses the real lsblk")
    def test_command_line(self):
        def call(action, body):
            run = subprocess.run([sys.executable, "-m", "nova_bootable", action], capture_output=True,
                                 input=body if isinstance(body, bytes) else json.dumps(body).encode())
            return run.returncode, json.loads(run.stdout)
        self.assertEqual(call("list_drives", b"")[0], 0)
        self.assertEqual(call("check_image", {"path": str(self.iso)})[1]["result"]["method"], "write")
        for action, body in (("plan", {"image": str(self.iso), "device": "/dev/sda"}), ("write", {}),
                             ("check_image", b"x{"), ("check_image", [])):
            with self.subTest(action=action, body=body):
                code, answer = call(action, body)
                self.assertEqual((code, list(answer)), (2, ["error"]))


if __name__ == "__main__":
    unittest.main()
