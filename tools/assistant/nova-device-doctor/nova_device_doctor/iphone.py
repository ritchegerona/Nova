"""Read an iPhone or iPad with libimobiledevice."""
import plistlib
import re


def scan(run):
    """Returns (devices, problem). problem is None when the search itself worked."""
    worked, out, message = run("idevice_id -l")
    if not worked:
        return [], message
    found = []
    for udid in dict.fromkeys(out.decode("utf-8", "replace").split()):
        paired = run("idevicepair -u @ validate", udid)[0]
        found.append({"platform": "iphone", "id": udid, "state": "ready" if paired else "needs_trust"})
    if not found:
        worked, out, _ = run("irecovery -q")
        mode = re.search(r"^MODE:\s*(\w+)", out.decode("utf-8", "replace"), re.M) if worked else None
        if mode:
            found.append({"platform": "iphone", "id": None, "state": "recovery"})
    return found, None


def _plist(result):
    worked, out, _ = result
    if not worked:
        return {}
    try:
        data = plistlib.loads(out[max(out.find(b"<?xml"), 0):])
    except Exception:  # plistlib raises several kinds of errors for bad input
        return {}
    return data if isinstance(data, dict) else {}


def _number(*values):
    return next((v for v in values if isinstance(v, (int, float)) and not isinstance(v, bool)), None)


def _battery_registry(data):
    """The battery values are nested differently in different iOS versions."""
    for name in ("IORegistry", "AppleSmartBattery"):
        if isinstance(data.get(name), dict):
            data = data[name]
    inner = data.get("BatteryData")
    return data, inner if isinstance(inner, dict) else {}


def _design_cycles(model):
    """Apple's design target: 1000 cycles from iPhone 15 on, 500 before that."""
    match = re.fullmatch(r"iPhone(\d+),(\d+)", model or "")
    if not match:
        return None
    major, minor = int(match[1]), int(match[2])
    return 1000 if major >= 16 or (major, minor) in ((15, 4), (15, 5)) else 500


def read(run, udid):
    info = _plist(run("ideviceinfo -u @ -x", udid))
    charge = _plist(run("ideviceinfo -u @ -q com.apple.mobile.battery -x", udid))
    disk = _plist(run("ideviceinfo -u @ -q com.apple.disk_usage -x", udid))
    outer, inner = _battery_registry(_plist(run("idevicediagnostics -u @ ioregentry AppleSmartBattery", udid)))

    now = _number(inner.get("NominalChargeCapacity"), outer.get("NominalChargeCapacity"))
    design = _number(inner.get("DesignCapacity"), outer.get("DesignCapacity"))
    health = None
    if now and design and design > 500 and 0.2 <= now / design <= 1.2:  # else not real mAh values
        health = min(round(100 * now / design), 100)
    # Picked one by one, so serial number, IMEI and phone number never enter the report.
    return {
        "model": info.get("ProductType"),
        "system": f"iOS {info['ProductVersion']}" if info.get("ProductVersion") else None,
        "activation": info.get("ActivationState"),
        "charge_percent": _number(charge.get("BatteryCurrentCapacity")),
        "charging": charge.get("BatteryIsCharging"),
        "battery_health_percent": health,
        "battery_cycles": _number(inner.get("CycleCount"), outer.get("CycleCount")),
        "battery_design_cycles": _design_cycles(info.get("ProductType")),
        "storage_total_bytes": _number(disk.get("TotalDataCapacity"), disk.get("TotalDiskCapacity")),
        "storage_free_bytes": _number(disk.get("TotalDataAvailable")),
    }
