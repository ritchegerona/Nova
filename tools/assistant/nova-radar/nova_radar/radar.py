"""Look through project folders and list what needs attention. Reads only.

  conflict   two files in one project give different values, such as "Budget: 5000" and "Budget: 8000"
  same_task  two projects have nearly the same open task
  overdue    an open task whose date has passed
  stalled    no file has changed for a while
  unsaved    git work that is not committed or not pushed
"""
import hashlib
import os
import re
import shutil
import subprocess
import time
from datetime import date
from pathlib import Path

import nova_office as office
from nova_office.files import walk

FACTS = ("budget", "deadline", "due date", "price", "total", "client", "version", "launch date",
         "presyo", "halaga", "petsa", "takdang petsa")
NOTES = {".md", ".txt", ".docx"}
FACT = re.compile(r"^\W*([^\W\d][\w ]{1,30}?)\W{0,3}:\W{0,3}?\s*(\S.{0,80}?)\s*$")
TASK = re.compile(r"^\s*[-*+]\s+\[ \]\s+(.+)$")
DAY = re.compile(r"\b(20\d\d)-(\d\d)-(\d\d)\b")


class RadarError(Exception):
    pass


def projects(folders):
    """A folder with .git or without subfolders is a project; otherwise its subfolders are."""
    found = []
    for folder in folders:
        folder = Path(folder).resolve()
        if not folder.is_dir():
            raise RadarError(f"Not a folder: {folder}")
        inside = [p for p in sorted(folder.iterdir())
                  if p.is_dir() and not p.is_symlink() and not p.name.startswith(".")]
        found += [folder] if (folder / ".git").exists() or not inside else inside
    return list(dict.fromkeys(found))


def _value(text):
    text = text.strip(" *_`.").casefold()
    number = re.sub(r"(?<=\d),(?=\d{3}\b)", "", text)
    return " ".join(number.split())


def _words(task):
    return frozenset(re.findall(r"\w+", DAY.sub("", task).casefold()))


def _git(root):
    """(uncommitted files, commits not pushed, commits not pulled), or None."""
    if not (root / ".git").exists() or not shutil.which("git"):
        return None
    try:
        done = subprocess.run(["git", "-c", "core.fsmonitor=false", "-C", str(root), "status",
                               "--porcelain=v2", "--branch"], capture_output=True, timeout=15,
                              stdin=subprocess.DEVNULL,
                              env={**os.environ, "GIT_OPTIONAL_LOCKS": "0", "GIT_TERMINAL_PROMPT": "0"})
    except (OSError, subprocess.TimeoutExpired):
        return None
    if done.returncode:
        return None
    lines = done.stdout.decode("utf-8", "replace").splitlines()
    ahead = next((re.findall(r"\d+", line) for line in lines if line.startswith("# branch.ab ")), ["0", "0"])
    return sum(not line.startswith("#") for line in lines), int(ahead[0]), int(ahead[1])


def _finding(kind, where, **details):
    # The key leaves out numbers that change every day, so an old finding is not called new again.
    steady = [kind, *map(str, where), str(details.get("fact", "")), str(details.get("task", ""))]
    key = hashlib.sha256("\n".join(steady).encode()).hexdigest()[:16]
    return {"kind": kind, "key": key, "projects": [Path(w).name for w in where], **details}


def scan(folders, stalled_days=14, seconds=None, seen=(), today=None):
    """seen: keys from the last scan; findings that are not among them get "new": True."""
    today, stop = today or date.today(), time.monotonic() + seconds if seconds is not None else None
    findings, tasks, incomplete, roots = [], [], False, projects(folders)
    for root in roots:
        newest, facts = None, {}
        for path in walk(root):
            if stop is not None and time.monotonic() > stop:
                incomplete = True
                break
            changed = path.stat().st_mtime
            newest = max(newest or 0, changed)
            if path.suffix.lower() not in NOTES:
                continue
            name = path.relative_to(root).as_posix()
            try:
                lines = [p["text"] for p in office.read(path)["parts"]]
            except office.OfficeError:
                continue
            for line in lines:
                task, fact = TASK.match(line), FACT.match(line)
                if task:
                    tasks.append((root, name, task[1].strip()[:200]))
                elif fact and " ".join(fact[1].casefold().split()) in FACTS:
                    label = " ".join(fact[1].split())
                    facts.setdefault(label.casefold(), []).append((name, fact[2].strip(" *_`"), _value(fact[2])))
        if incomplete:
            break
        for label, seen_at in facts.items():
            by_file = {}
            for name, shown, value in seen_at:  # several values inside one file may be a list
                by_file.setdefault(name, {})[value] = shown
            single = {name: next(iter(v.items())) for name, v in by_file.items() if len(v) == 1}
            if len({value for value, _ in single.values()}) > 1:
                findings.append(_finding("conflict", [root], fact=label, values=[
                    {"file": name, "value": shown} for name, (_, shown) in sorted(single.items())]))
        idle = int((time.time() - newest) // 86400) if newest else None
        if idle is not None and idle >= stalled_days:
            findings.append(_finding("stalled", [root], days=idle))
        git = _git(root)
        if git and any(git[:2]):
            findings.append(_finding("unsaved", [root], uncommitted=git[0], not_pushed=git[1], not_pulled=git[2]))

    for n, (root, name, task) in enumerate(tasks):
        for match in DAY.finditer(task):
            try:
                due = date(*map(int, match.groups()))
            except ValueError:
                continue
            if due < today:
                findings.append(_finding("overdue", [root], task=task, file=name, days=(today - due).days))
            break
        words = _words(task)
        for other_root, other_name, other in tasks[n + 1:]:
            theirs = _words(other)
            if other_root != root and min(len(words), len(theirs)) >= 3 \
                    and len(words & theirs) / len(words | theirs) >= 0.75:
                findings.append(_finding("same_task", [root, other_root], task=task, other=other,
                                         files=[name, other_name]))
    order = ("conflict", "overdue", "same_task", "unsaved", "stalled")
    unique = {f["key"]: f for f in findings}.values()
    findings = sorted(({**f, "new": f["key"] not in seen} for f in unique),
                      key=lambda f: (not f["new"], order.index(f["kind"])))
    return {"projects": len(roots), "findings": findings, "incomplete": incomplete}
