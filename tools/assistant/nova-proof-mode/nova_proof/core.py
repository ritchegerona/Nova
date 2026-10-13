"""Start a task, let the agent work, then finish it with a verdict.

The checks are fixed when the task starts, so the agent cannot pick easier ones
afterwards. A verdict is one of:

  verified  every check passed
  failed    at least one check failed
  unsure    nothing failed, but the evidence is incomplete
"""
import json
import os
import uuid
from datetime import datetime, timezone
from fnmatch import fnmatch
from pathlib import Path

from .checks import PASS, FAIL, UNKNOWN, observe, judge, validate
from .errors import ProofError
from .snapshot import diff, take

VERIFIED, FAILED, UNSURE = "verified", "failed", "unsure"


def _now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(path.name + ".tmp")
    temp.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
    os.replace(temp, path)


def _read_json(path, what):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise ProofError(f"No {what} found at {path}") from None


def _file(store, task_id, suffix):
    try:
        clean = uuid.UUID(hex=task_id).hex
    except (ValueError, AttributeError, TypeError):
        raise ProofError("Invalid task id") from None
    return Path(store) / f"{clean}.{suffix}.json"


def start(task, root, checks, store, expected_paths=None):
    """Record the state before the work. Returns the task id."""
    root, store = Path(root).resolve(), Path(store).resolve()
    if not root.is_dir():
        raise ProofError(f"Not a folder: {root}")
    if not isinstance(task, str) or not task.strip():
        raise ProofError("The task needs a description")
    validate(checks, root)
    task_id = uuid.uuid4().hex
    _write_json(_file(store, task_id, "open"), {
        "id": task_id,
        "task": task.strip(),
        "root": str(root),
        "started": _now(),
        "expected_paths": expected_paths,
        "checks": checks,
        "before": [observe(check, root) for check in checks],
        "snapshot": take(root, skip=store),
    })
    return task_id


def finish(task_id, store, allowed_commands=(), confirmations=None):
    """Check the work and save a receipt. Returns the receipt.

    allowed_commands: exact argument lists that NOVA's owner allows to run.
    confirmations: {check id: True/False}, the owner's answers to "ask_owner" checks.
    """
    store = Path(store).resolve()
    receipt_path = _file(store, task_id, "receipt")
    if receipt_path.exists():
        raise ProofError("This task is already finished")
    record = _read_json(_file(store, task_id, "open"), "open task")
    root = Path(record["root"])

    # Compare files first, so files written by a test command are not blamed on the agent.
    changes = diff(record["snapshot"], take(root, skip=store))
    results = [
        judge(check, before, root, changes, allowed_commands, confirmations or {})
        for check, before in zip(record["checks"], record["before"])
    ]

    unexpected = []
    if record["expected_paths"] is not None:
        touched = changes["added"] + changes["modified"] + changes["deleted"]
        unexpected = [p for p in touched
                      if not any(fnmatch(p, pattern) for pattern in record["expected_paths"])]

    statuses = [r["status"] for r in results]
    if FAIL in statuses:
        verdict = FAILED
    elif not statuses or UNKNOWN in statuses or unexpected or changes["unreadable"]:
        verdict = UNSURE
    else:
        verdict = VERIFIED

    receipt = {
        "id": record["id"],
        "task": record["task"],
        "verdict": verdict,
        "started": record["started"],
        "finished": _now(),
        "checks": results,
        "changes": changes,
        "unexpected_changes": unexpected,
    }
    _write_json(receipt_path, receipt)
    return receipt


def load_receipt(task_id, store):
    return _read_json(_file(store, task_id, "receipt"), "receipt")
