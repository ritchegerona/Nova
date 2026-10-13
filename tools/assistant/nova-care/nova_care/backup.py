"""Copy a phone to this computer. The copy runs in the background, because it can take hours.

iPhone: a normal backup, like Finder's. Android: the files in shared storage only, such as photos.
Nothing here can restore, erase or change a setting on the phone.
"""
import json
import re
import secrets
import shutil
import subprocess
import sys
import time
from pathlib import Path

from .errors import CareError
from .files import save_json

TOOL = {"iphone": "idevicebackup2", "android": "adb"}
ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._:-]{0,99}")
SPARE_BYTES = 5 * 10 ** 9
SILENT_SECONDS = 60  # the worker reports every few seconds; after this it must have died


def _jobs(folder):
    jobs = []
    for path in Path(folder).glob("*/job.json"):
        jobs.append((path.parent, json.loads(path.read_text(encoding="utf-8"))))
    return sorted(jobs, key=lambda j: j[1]["started"])


def _state(job):
    if job["state"] == "running" and time.time() - job["beat"] > SILENT_SECONDS:
        return "stopped"
    return job["state"]


def _public(folder, job):
    return {"backup_id": folder.name, "platform": job["platform"], "state": _state(job),
            "folder": str(folder / "data"), "gigabytes": round(job["bytes"] / 1e9, 2),
            "minutes": round((job["beat"] - job["started"]) / 60), "encrypted": job["encrypted"],
            "problem": job["problem"]}


def start(platform, device_id, folder, readings, encrypted=None):
    """readings: from Device Doctor, to check that the copy will fit."""
    if platform not in TOOL or not ID.fullmatch(device_id or ""):
        raise CareError("Unknown phone")
    if not shutil.which(TOOL[platform]):
        raise CareError(f"{TOOL[platform]} is not installed")
    total, free = readings.get("storage_total_bytes"), readings.get("storage_free_bytes")
    if not total or free is None:
        raise CareError("I couldn't read how much the phone holds, so I can't tell if the backup fits")
    folder = Path(folder)
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    if any(_state(job) == "running" and job["device_id"] == device_id for _, job in _jobs(folder)):
        raise CareError("A backup of this phone is already running")
    room = shutil.disk_usage(folder).free
    if room < total - free + SPARE_BYTES:
        raise CareError(f"There may not be enough room: the phone holds up to {(total - free) / 1e9:.0f} GB "
                        f"and this computer has {room / 1e9:.0f} GB free")
    place = folder / secrets.token_hex(6)
    (place / "data").mkdir(mode=0o700, parents=True)
    job = {"platform": platform, "device_id": device_id, "state": "running", "started": time.time(),
           "beat": time.time(), "bytes": 0, "encrypted": encrypted, "problem": None}
    save_json(place / "job.json", job)
    own = {"creationflags": 0x00000008 | 0x00000200} if sys.platform == "win32" else {"start_new_session": True}
    subprocess.Popen([sys.executable, str(Path(__file__).with_name("worker.py")), str(place)],
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **own)
    return _public(place, job)


def status(folder, backup_id=None):
    """The backup with this id, or the newest one, or None."""
    jobs = [j for j in _jobs(folder) if backup_id in (None, j[0].name)]
    if not jobs and backup_id is not None:
        raise CareError("No such backup")
    return _public(*jobs[-1]) if jobs else None


def cancel(folder, backup_id):
    for place, job in _jobs(folder):
        if place.name == backup_id:
            if _state(job) != "running":
                raise CareError("This backup is not running")
            (place / "cancel").touch()
            return {"backup_id": backup_id, "state": "stopping"}
    raise CareError("No such backup")
