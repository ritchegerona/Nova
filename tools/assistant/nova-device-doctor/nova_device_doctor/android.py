"""Read an Android phone with adb."""
import re

STATES = {"device": "ready", "unauthorized": "needs_trust", "offline": "offline",
          "recovery": "recovery", "sideload": "recovery", "bootloader": "bootloader"}
HEALTH = {2: "good", 3: "overheat", 4: "dead", 5: "over_voltage", 6: "failure", 7: "cold"}


def _lines(out):
    return out.decode("utf-8", "replace").splitlines()


def scan(run):
    worked, out, message = run("adb devices")
    if not worked:
        return [], message
    found = []
    for line in _lines(out):
        match = re.fullmatch(r"(\S+)\t(.+)", line.strip())
        if match:
            found.append({"platform": "android", "id": match[1],
                          "state": STATES.get(match[2].strip(), "offline")})
    worked, out, _ = run("fastboot devices")
    if worked:
        found += [{"platform": "android", "id": line.split()[0], "state": "bootloader"}
                  for line in _lines(out) if len(line.split()) >= 2]
    return found, None


def read(run, serial):
    properties = {m[1]: m[2] for line in _lines(run("adb -s @ shell getprop", serial)[1])
                  if (m := re.fullmatch(r"\[(.+?)\]: \[(.*)\]", line.strip()))}
    battery = {}
    for line in _lines(run("adb -s @ shell dumpsys battery", serial)[1]):
        key, _, value = line.partition(":")
        battery.setdefault(key.strip(), value.strip())

    def number(key):
        value = battery.get(key, "")
        return int(value) if re.fullmatch(r"-?\d+", value) else None

    total = free = None
    for line in _lines(run("adb -s @ shell df -k /data", serial)[1]):
        match = re.search(r"\s(\d+)\s+(\d+)\s+(\d+)\s+\d+%\s", line)
        if match:
            total, free = int(match[1]) * 1024, int(match[3]) * 1024
    temperature = number("temperature")
    release = properties.get("ro.build.version.release")
    return {
        "model": " ".join(filter(None, (properties.get("ro.product.manufacturer"),
                                        properties.get("ro.product.model")))) or None,
        "system": f"Android {release}" if release else None,
        "security_patch": properties.get("ro.build.version.security_patch") or None,
        "charge_percent": number("level"),
        "charging": number("status") == 2 if number("status") is not None else None,
        "battery_condition": HEALTH.get(number("health")),
        "battery_celsius": temperature / 10 if temperature is not None else None,
        "storage_total_bytes": total,
        "storage_free_bytes": free,
    }
