"""Runs one backup and keeps job.json up to date. Started by backup.start()."""
import json
import os
import plistlib
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from nova_care.files import save_json  # noqa: E402

BEAT_SECONDS = 3


def size(folder):
    total = 0
    for here, _, names in os.walk(folder):
        for name in names:
            try:
                total += os.lstat(os.path.join(here, name)).st_size
            except OSError:
                pass  # the backup tool renames files while it works
    return total


def check(job, data):
    """Why the copy can't be trusted, or None."""
    if job["platform"] == "android":
        return None if any(data.rglob("*")) else "No files were copied"
    place = data / job["device_id"]
    try:
        state = plistlib.loads((place / "Status.plist").read_bytes()).get("SnapshotState")
    except Exception:  # missing or damaged
        return "The backup has no readable status"
    if state != "finished" or not (place / "Manifest.db").is_file():
        return "The backup is not complete"
    return None


def main(place):
    job, data = json.loads((place / "job.json").read_text(encoding="utf-8")), place / "data"
    if job["platform"] == "iphone":
        argv = ["idevicebackup2", "-u", job["device_id"], "backup", "--full", str(data)]
    else:
        argv = ["adb", "-s", job["device_id"], "pull", "-a", "/sdcard/.", str(data)]
    argv[0] = shutil.which(argv[0]) or argv[0]
    log = place / "log.txt"
    try:
        with open(log, "wb") as out:
            tool = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)
            while True:
                try:
                    code = tool.wait(BEAT_SECONDS)
                    break
                except subprocess.TimeoutExpired:
                    pass
                if (place / "cancel").exists():
                    tool.terminate()
                    tool.wait()
                    job.update(state="cancelled", problem="Stopped by the owner")
                    return
                job.update(beat=time.time())
                save_json(place / "job.json", job)
        problem = check(job, data) if code == 0 else \
            log.read_bytes()[-300:].decode("utf-8", "replace").strip() or f"exit code {code}"
        job.update(state="failed" if problem else "finished", problem=problem)
    except Exception as error:
        job.update(state="failed", problem=str(error))
    finally:
        job.update(beat=time.time(), bytes=size(data))
        save_json(place / "job.json", job)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
