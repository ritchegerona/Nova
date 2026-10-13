"""A simulated USB drive behind NOVA's permission levels. No real drive is touched."""
import tempfile
from pathlib import Path

import nova_bootable as usb
from nova_permissions import Gate, Owner, PermissionProblem
from tests.test_bootable import MB, image

with tempfile.TemporaryDirectory() as temp:
    iso = Path(temp) / "linux.iso"
    iso.write_bytes(image())
    drive = usb.SimulatedDrive(Path(temp) / "usb.img", 64 * MB, "SanDisk Ultra")
    gate = Gate(Path(temp) / "log.jsonl")
    owner = Owner(gate)
    gate.register("make_usb", lambda job: usb.write(job, drive), "danger",
                  describe=lambda job: usb.describe(job), target=lambda job: job["drive"]["name"])
    job = usb.plan(iso, drive.info(), usb.check_image(iso)["sha256"])

    for typed in ("oo", None):
        ask = gate.call("make_usb", job=job)
        print("NOVA:", ask["say"], "\nIKAW: OK")
        step = owner.approve(ask["id"])
        print("NOVA:", step["say"])
        print("IKAW:", typed or step["phrase"])
        try:
            result = owner.confirm(ask["id"], typed or step["phrase"])["result"]
            print("NOVA: Tapos na. Binasa ko ulit ang USB at tugma sa image:", result["verified"])
        except PermissionProblem as problem:
            print("NOVA: Itinigil ko.", problem, "\n")
