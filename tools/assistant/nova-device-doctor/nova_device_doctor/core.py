"""Find phones, read them, and say what the readings mean."""
import json
import os
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from . import android, iphone, tools
from .tools import DoctorError

PLATFORMS = {"iphone": iphone, "android": android}
MAIN_TOOL = {"iphone": "idevice_id", "android": "adb"}


def scan(run=tools.run, installed=tools.installed):
    """List phones on USB. "problems" says why a search could not be done."""
    devices, problems = [], {}
    for name, platform in PLATFORMS.items():
        if not installed(MAIN_TOOL[name]):
            problems[name] = "tool_missing"
            continue
        found, problem = platform.scan(run)
        devices += found
        if problem:
            problems[name] = problem
    return {"devices": devices, "problems": problems}


def _finding(code, level, **details):
    return {"code": code, "level": level, **details}


def _judge(r):
    """ok, watch (keep an eye on it), problem, or unknown (could not be read)."""
    out = []
    if "battery_health_percent" in r:
        health, cycles, design = (r["battery_health_percent"], r["battery_cycles"],
                                  r["battery_design_cycles"])
        if health is None:
            out.append(_finding("battery_health", "unknown"))
        else:  # 80% is Apple's design target, not a rule that the battery must be replaced
            out.append(_finding("battery_health", "ok" if health >= 80 else "watch", percent=health))
        if cycles is not None and design:
            out.append(_finding("battery_cycles", "ok" if cycles < design else "watch",
                                cycles=cycles, design=design))
    if "battery_condition" in r:
        condition = r["battery_condition"]
        out.append(_finding("battery_condition", "unknown" if condition is None else
                            "ok" if condition == "good" else "problem", condition=condition))
        if r["battery_celsius"] is not None and r["battery_celsius"] >= 45:
            out.append(_finding("battery_hot", "problem", celsius=r["battery_celsius"]))
    total, free = r["storage_total_bytes"], r["storage_free_bytes"]
    if not total or free is None or not 0 <= free <= total:
        out.append(_finding("storage", "unknown"))
    else:
        share = 100 * free / total
        out.append(_finding("storage", "ok" if share >= 10 else "watch" if share >= 5 else "problem",
                            free_gb=round(free / 1e9, 1), free_percent=round(share)))
    if r.get("activation") not in (None, "Activated"):
        out.append(_finding("not_activated", "problem"))
    return out


def examine(platform, device_id, save=None, run=tools.run):
    """Read one phone. save: a file for the report, so Proof Mode can compare it later."""
    if platform not in PLATFORMS:
        raise DoctorError("The platform must be iphone or android")
    readings = PLATFORMS[platform].read(run, device_id)
    if not readings["model"] and not readings["system"]:
        raise DoctorError("The phone did not answer. Unlock it and check that this computer is trusted")
    report = {"platform": platform, "time": datetime.now(timezone.utc).isoformat(timespec="seconds"),
              "readings": readings, "findings": _judge(readings)}
    if save:
        path = Path(save)
        path.parent.mkdir(parents=True, exist_ok=True)
        handle, temp = tempfile.mkstemp(dir=path.parent, prefix=".nova-")
        with os.fdopen(handle, "w", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
        os.replace(temp, path)
    return report
