"""The only place that runs phone tools. Commands that are not on the list can't be run."""
import re
import shutil
import subprocess

# "@" stands for the phone's id. Everything here only reads. Tools such as idevicediagnostics
# and adb can also restart, install or erase, which is why whole commands are listed.
READ_ONLY = {tuple(line.split()) for line in """
idevice_id -l
idevicepair -u @ validate
ideviceinfo -u @ -s -x
ideviceinfo -u @ -x
ideviceinfo -u @ -q com.apple.mobile.battery -x
ideviceinfo -u @ -q com.apple.disk_usage -x
ideviceinfo -u @ -q com.apple.mobile.backup -x
idevicediagnostics -u @ ioregentry AppleSmartBattery
irecovery -q
adb devices
adb -s @ shell getprop
adb -s @ shell dumpsys battery
adb -s @ shell df -k /data
fastboot devices
""".strip().splitlines()}
ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._:-]{0,99}")


class DoctorError(Exception):
    pass


def installed(tool):
    return shutil.which(tool) is not None


def run(command, device=None, timeout=20):
    """Run one listed command. Returns (worked, output bytes, error text)."""
    words = tuple(command.split())
    if words not in READ_ONLY:
        raise DoctorError(f"Not a read-only command: {command}")
    if "@" in words and not ID.fullmatch(device or ""):
        raise DoctorError("Invalid phone id")
    program = shutil.which(words[0])
    if not program:
        return False, b"", "not installed"
    argv = [program] + [device if w == "@" else w for w in words[1:]]
    try:
        done = subprocess.run(argv, capture_output=True, timeout=timeout, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        return False, b"", "no answer from the phone"
    except OSError as error:
        return False, b"", str(error)
    message = done.stderr.decode("utf-8", "replace") or done.stdout.decode("utf-8", "replace")
    return done.returncode == 0, done.stdout, message.strip()[:300]
