"""List external USB drives. This only reads. Anything that might be a system disk is left out."""
import json
import plistlib
import subprocess
import sys

MAX_BYTES = 2 * 10 ** 12  # bigger drives are more likely to be a backup disk than a USB stick


class BootableError(Exception):
    pass


def _run(argv):
    try:
        done = subprocess.run(argv, capture_output=True, timeout=30, stdin=subprocess.DEVNULL)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise BootableError(f"Could not list the drives: {error}") from error
    if done.returncode:
        raise BootableError("Could not list the drives: " + done.stderr.decode("utf-8", "replace")[:300])
    return done.stdout


def _drive(device, name, size, serial, usable):
    return {"device": device, "name": " ".join(str(name or "USB drive").split()),
            "size": size if isinstance(size, int) else 0,
            "serial": str(serial or "").strip() or None, "usable": usable}


def _mac(run):
    found = []
    for disk in plistlib.loads(run(["diskutil", "list", "-plist", "external", "physical"])).get("WholeDisks", []):
        d = plistlib.loads(run(["diskutil", "info", "-plist", disk]))
        if d.get("BusProtocol") != "USB" or d.get("Internal") is not False:
            continue
        found.append(_drive(f"/dev/{disk}", d.get("MediaName"), d.get("TotalSize", d.get("Size")), None,
                            d.get("WritableMedia") is True))
    return found


def _mounts(node):
    points = node.get("mountpoints") or [node.get("mountpoint")]
    return [p for p in points if p] + [p for c in node.get("children") or [] for p in _mounts(c)]


def _linux(run):
    fields = "NAME,PATH,TYPE,TRAN,RO,SIZE,VENDOR,MODEL,SERIAL,MOUNTPOINTS"
    found = []
    for d in json.loads(run(["lsblk", "-J", "-b", "-o", fields])).get("blockdevices", []):
        if d.get("type") != "disk" or d.get("tran") != "usb":
            continue
        safe = all(p.startswith(("/media/", "/run/media/", "/mnt/")) for p in _mounts(d))
        if safe:  # a USB disk that Linux itself runs from is skipped
            name = f"{d.get('vendor') or ''} {d.get('model') or ''}"
            found.append(_drive(d["path"], name, d.get("size"), d.get("serial"), not d.get("ro")))
    return found


def _windows(run):
    script = ("ConvertTo-Json -Compress @(Get-Disk | Select-Object Number,FriendlyName,"
              "@{n='Bus';e={[string]$_.BusType}},Size,SerialNumber,IsBoot,IsSystem,IsReadOnly)")
    found = []
    for d in json.loads(run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script]) or b"[]"):
        if d.get("Bus") != "USB" or d.get("IsBoot") is not False or d.get("IsSystem") is not False:
            continue
        found.append(_drive(rf"\\.\PhysicalDrive{d['Number']}", d.get("FriendlyName"), d.get("Size"),
                            d.get("SerialNumber"), not d.get("IsReadOnly")))
    return found


def list_drives(platform=sys.platform, run=_run):
    reader = {"darwin": _mac, "linux": _linux, "win32": _windows}.get(platform)
    if reader is None:
        raise BootableError("I can't list drives on this system")
    try:
        drives = reader(run)
    except (KeyError, TypeError, ValueError, plistlib.InvalidFileException) as error:
        raise BootableError(f"The drive list could not be understood: {error}") from error
    return [d for d in drives if d["usable"] and 0 < d["size"] <= MAX_BYTES]
