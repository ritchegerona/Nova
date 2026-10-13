"""One record per repair: the problem, readings before, notes, readings after, and the outcome.

Phones are told apart by a scrambled id, so the record never holds a phone's real id.
"""
import hashlib
import json
import secrets
from datetime import datetime
from pathlib import Path

from .errors import CareError
from .files import save_json

OUTCOMES = ("fixed", "not_fixed", "unsure")
COMPARED = ("system", "charge_percent", "battery_health_percent", "battery_cycles", "battery_condition",
            "battery_celsius", "storage_free_bytes", "activation", "security_patch")


def _text(value, what):
    value = " ".join(str(value).split())
    if not 0 < len(value) <= 500:
        raise CareError(f"The {what} needs 1 to 500 characters")
    return value


class Repairs:
    def __init__(self, path, now=datetime.now):
        self.path, self.now = Path(path), now
        try:
            self.data = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            self.data = {"salt": secrets.token_hex(16), "repairs": []}

    def _time(self):
        return self.now().isoformat(timespec="minutes")

    def _phone(self, device_id):
        return hashlib.sha256(f"{self.data['salt']}:{device_id}".encode()).hexdigest()[:16]

    def _get(self, repair_id, must_be_open=True):
        repair = next((r for r in self.data["repairs"] if r["id"] == repair_id), None)
        if repair is None:
            raise CareError("No such repair")
        if must_be_open and repair["closed"]:
            raise CareError("This repair is already closed")
        return repair

    def open(self, device_id, label, problem, report):
        """label: a name the owner will recognize. report: from Device Doctor."""
        phone = self._phone(device_id)
        if any(r["phone"] == phone and not r["closed"] for r in self.data["repairs"]):
            raise CareError("This phone already has an open repair")
        repair = {"id": secrets.token_hex(6), "phone": phone, "label": _text(label, "label"),
                  "problem": _text(problem, "problem"), "opened": self._time(), "closed": None,
                  "model": report["readings"].get("model"), "before": report["readings"], "after": None,
                  "notes": [], "outcome": None, "changes": []}
        self.data["repairs"].append(repair)
        save_json(self.path, self.data)
        return repair

    def note(self, repair_id, text):
        repair = self._get(repair_id)
        repair["notes"].append({"time": self._time(), "text": _text(text, "note")})
        save_json(self.path, self.data)
        return repair

    def close(self, repair_id, outcome, device_id=None, report=None):
        """Give the phone's id and a new report to compare it with the one from before."""
        repair = self._get(repair_id)
        if outcome not in OUTCOMES:
            raise CareError("The outcome must be fixed, not_fixed or unsure")
        if report is not None:
            if self._phone(device_id) != repair["phone"]:
                raise CareError("This is a different phone from the one in the repair")
            before, after = repair["before"], report["readings"]
            repair["after"] = after
            repair["changes"] = [{"reading": k, "before": before.get(k), "after": after.get(k)}
                                 for k in COMPARED if before.get(k) != after.get(k)]
        repair["outcome"], repair["closed"] = outcome, self._time()
        save_json(self.path, self.data)
        return repair

    def history(self, device_id=None, limit=20):
        """Newest first; for one phone if its id is given."""
        found = self.data["repairs"]
        if device_id is not None:
            found = [r for r in found if r["phone"] == self._phone(device_id)]
        return found[::-1][:limit]
