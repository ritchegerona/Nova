"""The checks. Each one is looked at before the work and judged after it.

A check on a file's content that was already true before the work proves nothing
about the work, so it comes back "unknown" unless the check sets "keep": true
(meaning: this was fine before and must stay fine).
"""
import json
import re
import subprocess
from pathlib import Path

from .errors import ProofError

PASS, FAIL, UNKNOWN = "pass", "fail", "unknown"

FIELDS = {
    "file_exists": ("path",),
    "file_contains": ("path", "text"),
    "file_changed": ("path",),
    "json_value": ("path", "key", "op", "value"),
    "command": ("argv",),
    "ask_owner": ("question",),
}
STATE_CHECKS = ("file_exists", "file_contains", "json_value")
SECRET = re.compile(
    r"(?i)([\w-]*(?:api[_-]?key|token|secret|password)[\w-]*[\"']?\s*[=:]\s*)\S+")


def _is_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def _numeric(compare):
    def run(actual, wanted):
        return compare(actual, wanted) if _is_number(actual) and _is_number(wanted) else None
    return run


def _contains(actual, wanted):
    if isinstance(actual, list):
        return wanted in actual
    if isinstance(actual, str) and isinstance(wanted, str):
        return wanted in actual
    return None


def _not_contains(actual, wanted):
    found = _contains(actual, wanted)
    return None if found is None else not found


OPS = {
    "eq": lambda a, b: a == b,
    "lt": _numeric(lambda a, b: a < b),
    "lte": _numeric(lambda a, b: a <= b),
    "gt": _numeric(lambda a, b: a > b),
    "gte": _numeric(lambda a, b: a >= b),
    "contains": _contains,
    "not_contains": _not_contains,
}


def _resolve(root, relative):
    path = (Path(root) / relative).resolve()
    if path != Path(root) and Path(root) not in path.parents:
        raise ProofError(f"Path is outside the task folder: {relative}")
    return path


def validate(checks, root):
    if not isinstance(checks, list):
        raise ProofError("checks must be a list")
    seen = set()
    for check in checks:
        if not isinstance(check, dict) or check.get("type") not in FIELDS:
            raise ProofError(f"Unknown check: {check!r}")
        for field in ("id",) + FIELDS[check["type"]]:
            if field not in check:
                raise ProofError(f"Check {check.get('id', '?')} is missing '{field}'")
        if check["id"] in seen:
            raise ProofError(f"Two checks share the id {check['id']}")
        seen.add(check["id"])
        if "path" in check:
            _resolve(root, check["path"])
        if check["type"] == "json_value" and check["op"] not in OPS:
            raise ProofError(f"Unknown op: {check['op']}")
        if check["type"] == "command" and not (
                isinstance(check["argv"], list) and check["argv"]
                and all(isinstance(a, str) for a in check["argv"])):
            raise ProofError("argv must be a list of strings")


def observe(check, root):
    """Return {"ok": True/False/None, "seen": what was found}. None means can't tell."""
    kind = check["type"]
    if kind not in STATE_CHECKS:
        return None
    path = _resolve(root, check["path"])
    if kind == "file_exists":
        exists = path.is_file()
        return {"ok": exists, "seen": "file exists" if exists else "no file"}
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return {"ok": None if kind == "json_value" else False, "seen": "no file"}
    except (OSError, UnicodeDecodeError):
        return {"ok": None, "seen": "file could not be read as text"}
    if kind == "file_contains":
        found = check["text"] in text
        return {"ok": found, "seen": "text found" if found else "text not found"}
    try:
        value = json.loads(text)
        for part in check["key"].split("."):
            value = value[part]
    except (ValueError, KeyError, TypeError):
        return {"ok": None, "seen": "reading missing or not valid"}
    return {"ok": OPS[check["op"]](value, check["value"]), "seen": value}


def _run(argv, root, timeout):
    try:
        done = subprocess.run(argv, cwd=root, capture_output=True, text=True,
                              errors="replace", timeout=timeout, stdin=subprocess.DEVNULL)
    except FileNotFoundError:
        return UNKNOWN, "command not found"
    except subprocess.TimeoutExpired:
        return UNKNOWN, f"no result after {timeout} seconds"
    except OSError as error:
        return UNKNOWN, f"could not run: {error}"
    tail = SECRET.sub(r"\1[hidden]", (done.stdout + done.stderr).strip())[-500:]
    return (PASS if done.returncode == 0 else FAIL), f"exit code {done.returncode}\n{tail}"


def judge(check, before, root, changes, allowed_commands, confirmations):
    kind, result = check["type"], {"id": check["id"], "type": check["type"]}

    if kind == "file_changed":
        path = _resolve(root, check["path"]).relative_to(root).as_posix()
        if path in changes["unreadable"]:
            return {**result, "status": UNKNOWN, "evidence": f"{path} could not be read"}
        how = next((k for k in ("added", "modified") if path in changes[k]), None)
        return {**result, "status": PASS if how else FAIL,
                "evidence": f"{path} was {how}" if how else f"{path} did not change"}

    if kind == "command":
        if check["argv"] not in [list(a) for a in allowed_commands]:
            return {**result, "status": UNKNOWN, "evidence": "command is not on the allowed list"}
        status, evidence = _run(check["argv"], root, check.get("timeout", 120))
        return {**result, "status": status, "evidence": evidence}

    if kind == "ask_owner":
        answer = confirmations.get(check["id"])
        if not isinstance(answer, bool):
            return {**result, "status": UNKNOWN, "evidence": f"waiting for owner: {check['question']}"}
        return {**result, "status": PASS if answer else FAIL,
                "evidence": f"owner said {'yes' if answer else 'no'}: {check['question']}"}

    after = observe(check, root)
    result.update(before=before["seen"], after=after["seen"])
    if after["ok"] is None:
        return {**result, "status": UNKNOWN, "evidence": "could not be measured after the work"}
    if not after["ok"]:
        return {**result, "status": FAIL, "evidence": "not true after the work"}
    if check.get("keep"):
        return {**result, "status": PASS, "evidence": "still true after the work"}
    if before["ok"] is None:
        return {**result, "status": UNKNOWN, "evidence": "true now, but there is no 'before' to compare"}
    if before["ok"]:
        return {**result, "status": UNKNOWN, "evidence": "already true before the work"}
    return {**result, "status": PASS, "evidence": "false before the work, true after"}
