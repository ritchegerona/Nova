#!/usr/bin/env python3
"""One command for all of NOVA's Python tools.

  python3 nova_tools.py list          every tool: level, purpose and inputs (no stdin needed)
  python3 nova_tools.py TOOL          JSON object on stdin, one JSON object on stdout

Answers: {"ok": true, "result": ..., "say"?: ...}    exit code 0
         {"ok": false, "code": ..., "error": ...}    exit code 1
Codes: bad_input, not_allowed, changes_off, failed, not_set_up

Settings are in config.json beside this file, or where NOVA_TOOLS_CONFIG points:
  folders         project folders the tools may use
  private         NOVA's own folder for undo copies, receipts and lessons; outside the project folders
  allow_changes   false until NOVA itself asks the owner before each "change" tool
  proof_commands  exact commands that Proof Mode may run, such as [["cargo", "test"]]
  language        "tl" or "en"
"""
import json
import os
import plistlib
import sys
import time
from datetime import date, timedelta
from pathlib import Path

HERE = Path(__file__).resolve().parent
for folder in ("nova-proof-mode", "nova-time-machine", "nova-learning", "nova-office",
               "nova-device-doctor", "nova-bootable-usb", "nova-care", "nova-radar"):
    sys.path.insert(0, str(HERE.parent / folder))

import nova_bootable as bootable  # noqa: E402
import nova_care as care  # noqa: E402
import nova_device_doctor as doctor  # noqa: E402
import nova_learning as learning  # noqa: E402
import nova_office as office  # noqa: E402
import nova_proof as proof  # noqa: E402
import nova_radar as radar  # noqa: E402
import nova_time_machine as machine  # noqa: E402

OWN_ERRORS = (bootable.BootableError, care.CareError, radar.RadarError, doctor.DoctorError, learning.LearningError, office.OfficeError,
              proof.ProofError, machine.TimeMachineError)
SEARCH_SECONDS = 80      # NOVA stops a tool after 120 seconds
RECORD_SECONDS = 35      # longest first scan that still leaves time to work and scan again
CHECK_SECONDS = 80       # for all of Proof Mode's commands together
READ_CHARACTERS = 14000  # of JSON; NOVA cuts a tool's output at 16,384 characters


class Refused(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


TOOLS = {}


def tool(level, about, **inputs):
    """inputs: name="description". A description that starts with "optional" may be left out."""
    def add(function):
        TOOLS[function.__name__] = {"run": function, "level": level, "about": about, "inputs": inputs}
        return function
    return add


class Settings:
    def __init__(self):
        path = Path(os.environ.get("NOVA_TOOLS_CONFIG") or HERE / "config.json")
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            self.folders = [Path(f).expanduser().resolve(strict=True) for f in data["folders"]]
            self.private = Path(data["private"]).expanduser().resolve()
            self.changes = data.get("allow_changes") is True
            self.commands = data.get("proof_commands", [])
            self.language = data.get("language", "tl")
        except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
            raise Refused("not_set_up", f"Check {path.name}: {error}") from error
        if not self.folders or self.language not in ("tl", "en"):
            raise Refused("not_set_up", f"Check folders and language in {path.name}")
        if any(self.private == f or f in self.private.parents for f in self.folders):
            raise Refused("not_set_up", "The private folder must be outside the project folders")

    def inside(self, path):
        path = Path(path).expanduser().resolve()
        if not any(path == f or f in path.parents for f in self.folders):
            raise Refused("not_allowed", f"This is outside the allowed folders: {path}")
        return path

    def recorded(self, label, folder, work):
        """Run work so that "undo" can put the files back."""
        store, started = self.private / "time", time.monotonic()
        record = machine.begin(label, folder, store)
        if time.monotonic() - started > RECORD_SECONDS:
            machine.forget(record, store)
            raise Refused("failed", "This folder is too big to protect with undo, so nothing was changed")
        try:
            result = work()
        finally:
            machine.done(record, store)
        return {"result": result, "undo_id": record}


def shorten(content):
    left, cut = READ_CHARACTERS, False

    def fits(value):
        nonlocal left, cut
        left -= len(json.dumps(value, default=str)) + 2
        cut = cut or left < 0
        return left >= 0

    parts = []
    for part in content["parts"]:
        room = left
        if not fits(part):
            # a character takes at most 12 in JSON, so this much of the text is sure to fit
            part = {**part, "text": part["text"][:max(room - 100, 0) // 12]}
            if part["text"]:
                parts.append(part)
            break
        parts.append(part)
    for table in content["tables"]:
        rows = table["rows"]
        table["rows"] = []
        if fits(table):
            for row in rows:
                if not fits(row):
                    break
                table["rows"].append(row)
        else:
            table["columns"] = []
    return {**content, "parts": parts, "truncated": cut}


@tool("read", "Read a Word, Excel, PowerPoint, PDF, CSV or text file", path="file")
def office_read(s, path):
    return shorten(office.read(s.inside(path)))


@tool("read", "Find files by name and content across project folders", query="words to find",
      folders="optional list of folders; all allowed folders if left out")
def office_search(s, query, folders=None):
    return office.search([s.inside(f) for f in folders or s.folders], query, seconds=SEARCH_SECONDS)


@tool("read", "Show stalled projects and duplicate files", folders="list of project folders",
      stalled_days="optional number of days, normally 14")
def office_overview(s, folders, stalled_days=14):
    return office.overview([s.inside(f) for f in folders], stalled_days)


@tool("read", "Compare two versions of a table", old="file", new="file", key="column that names each row")
def office_compare(s, old, new, key):
    return office.compare(s.inside(old), s.inside(new), key)


@tool("read", "Suggest how to tidy a folder; moves nothing", folder="folder",
      by='optional "type" or "month"')
def office_plan_tidy(s, folder, by="type"):
    return office.plan_moves(s.inside(folder), by)


@tool("read", "Preview letters made from a Word template and a table; writes nothing", template="docx file",
      table="xlsx or csv file", output_folder="folder", name_pattern='file name such as "Letter {{Name}}"')
def office_preview_letters(s, template, table, output_folder, name_pattern):
    return office.mail_merge(s.inside(template), s.inside(table), s.inside(output_folder), name_pattern, True)


@tool("change", "Make one letter per table row", template="docx file", table="xlsx or csv file",
      output_folder="folder", name_pattern='file name such as "Letter {{Name}}"')
def office_make_letters(s, template, table, output_folder, name_pattern):
    template, table, folder = s.inside(template), s.inside(table), s.inside(output_folder)
    office.mail_merge(template, table, folder, name_pattern, True)  # find problems before touching anything
    folder.mkdir(parents=True, exist_ok=True)
    return s.recorded("letters", folder, lambda: office.mail_merge(template, table, folder, name_pattern))


@tool("change", "Combine tables from several files into a new Excel file", files="list of files",
      output="new xlsx file in an existing folder")
def office_combine(s, files, output):
    files, output = [s.inside(f) for f in files], s.inside(output)
    return s.recorded("combine", output.parent, lambda: office.combine(files, output))


@tool("change", "Move files as office_plan_tidy suggested", plan="the whole result of office_plan_tidy")
def office_tidy(s, plan):
    return s.recorded("tidy", s.inside(plan["folder"]), lambda: office.apply_moves(plan))


@tool("read", "Show what undoing the last change in a folder would do", folder="folder that was changed")
def undo_preview(s, folder):
    store = s.private / "time"
    last = machine.latest(s.inside(folder), store)
    return machine.preview_undo(last, store) if last else None


@tool("change", "Undo a change made by these tools", undo_id="from the change or from undo_preview")
def undo(s, undo_id):
    result = machine.undo(undo_id, s.private / "time")
    return result, machine.say(result, s.language)


@tool("read", "Find iPhones and Android phones on USB")
def phone_scan(s):
    result = doctor.scan()
    return result, doctor.say(result, s.language)


@tool("read", "Read a phone's battery, storage and system; changes nothing", platform="iphone or android",
      device_id="id from phone_scan")
def phone_examine(s, platform, device_id):
    report = doctor.examine(platform, device_id)
    return report, doctor.say(report, s.language)


@tool("read", "List external USB drives")
def usb_drives(s):
    return bootable.list_drives()


@tool("read", "Check whether an image can boot from USB and is original", path="iso or img file",
      sha256="optional code published by the image's maker")
def usb_check_image(s, path, sha256=None):
    return bootable.check_image(s.inside(path), sha256)


@tool("read", "Before a task: record the state and fix the checks that will prove it", task="what will be done",
      folder="task folder", checks="list of checks, see nova-proof-mode/README.md",
      expected_paths="optional list of patterns that may change")
def proof_start(s, task, folder, checks, expected_paths=None):
    commands = [c for c in checks if isinstance(c, dict) and c.get("type") == "command"]
    for check in commands:  # together they must finish before NOVA stops this tool
        check["timeout"] = min(float(check.get("timeout", CHECK_SECONDS)), CHECK_SECONDS / len(commands))
    return {"task_id": proof.start(task, s.inside(folder), checks, s.private / "proof", expected_paths)}


@tool("read", "After a task: check it and get verified, failed or unsure", task_id="from proof_start")
def proof_finish(s, task_id):
    receipt = proof.finish(task_id, s.private / "proof", allowed_commands=s.commands)
    return {"receipt": receipt, "dashboard": proof.to_dashboard(receipt, s.language)}, \
        proof.say(receipt, s.language)


@tool("read", "Get lessons that fit a situation", tags="list of words such as phone, battery")
def lessons_recall(s, tags):
    return learning.Learning(s.private / "lessons.json").recall(tags)


@tool("read", "Save a lesson from a verified task, on trial", text="the lesson", tags="list of words",
      task_id="from proof_start; the task must be verified")
def lessons_learn(s, text, tags, task_id):
    receipt = proof.load_receipt(task_id, s.private / "proof")
    return {"lesson_id": learning.Learning(s.private / "lessons.json").learn(text, tags, receipt)}


@tool("read", "Tell the lessons that were used how the task went", task_id="a finished task",
      used="list of lesson ids")
def lessons_record(s, task_id, used):
    learning.Learning(s.private / "lessons.json").record(proof.load_receipt(task_id, s.private / "proof"), used)
    return {"recorded": len(used)}


@tool("read", "What was learned on a day", day="optional date as YYYY-MM-DD, today if left out")
def lessons_day(s, day=None):
    report = learning.Learning(s.private / "lessons.json").day(day)
    return report, learning.say_day(report, s.language)


@tool("read", "Open a repair record; reads the phone first", platform="iphone or android",
      device_id="id from phone_scan", label="name the owner will recognize", problem="what is wrong")
def repair_open(s, platform, device_id, label, problem):
    repair = care.Repairs(s.private / "repairs.json").open(
        device_id, label, problem, doctor.examine(platform, device_id))
    return repair, care.say_repair(repair, s.language)


@tool("read", "Add a note to an open repair", repair_id="from repair_open", text="what was done or found")
def repair_note(s, repair_id, text):
    return care.Repairs(s.private / "repairs.json").note(repair_id, text)


@tool("read", "Close a repair; with the phone connected, compares it with before", repair_id="from repair_open",
      outcome="fixed, not_fixed or unsure, as the owner said", platform="optional iphone or android",
      device_id="optional id from phone_scan, together with platform")
def repair_close(s, repair_id, outcome, platform=None, device_id=None):
    if (platform is None) != (device_id is None):
        raise Refused("bad_input", "Give platform and device_id together")
    report = doctor.examine(platform, device_id) if platform else None
    repair = care.Repairs(s.private / "repairs.json").close(repair_id, outcome, device_id, report)
    return repair, care.say_repair(repair, s.language)


@tool("read", "Past repairs, newest first", device_id="optional id from phone_scan, for one phone")
def repair_history(s, device_id=None):
    return care.Repairs(s.private / "repairs.json").history(device_id)


@tool("change", "Copy a phone to this computer in the background; changes nothing on the phone",
      platform="iphone or android", device_id="id from phone_scan")
def backup_start(s, platform, device_id):
    readings, encrypted = doctor.examine(platform, device_id)["readings"], None
    if platform == "iphone":
        worked, out, _ = doctor.tools.run("ideviceinfo -u @ -q com.apple.mobile.backup -x", device_id)
        if worked:
            encrypted = plistlib.loads(out).get("WillEncrypt") is True
    result = care.start(platform, device_id, s.private / "backups", readings, encrypted)
    return result, care.say_backup(result, s.language)


@tool("read", "How a backup is going", backup_id="optional, the newest one if left out")
def backup_status(s, backup_id=None):
    result = care.status(s.private / "backups", backup_id)
    return result, care.say_backup(result, s.language)


@tool("change", "Stop a running backup", backup_id="from backup_start")
def backup_cancel(s, backup_id):
    return care.cancel(s.private / "backups", backup_id)


def look_around(s, folders, stalled_days):
    """The radar, plus the keys of what the last daily brief already told."""
    path = s.private / "radar.json"
    seen = json.loads(path.read_text(encoding="utf-8")) if path.exists() else []
    return radar.scan(folders, stalled_days, SEARCH_SECONDS, seen), path


@tool("read", "Find conflicts, late tasks, duplicate work, unsaved git work and stalled projects",
      folders="optional list of folders; all allowed folders if left out",
      stalled_days="optional number of days, normally 14")
def project_radar(s, folders=None, stalled_days=14):
    result, _ = look_around(s, [s.inside(f) for f in folders or s.folders], stalled_days)
    return result, radar.say(result, s.language)


@tool("read", "One short report: new radar findings, open repairs, last backup and yesterday's lessons")
def daily_brief(s):
    result, path = look_around(s, s.folders, 14)
    repairs = [r for r in care.Repairs(s.private / "repairs.json").history(limit=1000) if not r["closed"]]
    backup = care.status(s.private / "backups")
    lessons = learning.Learning(s.private / "lessons.json").day((date.today() - timedelta(days=1)).isoformat())
    say = [radar.say(result, s.language, only_new=True)]
    if repairs:
        names = ", ".join(r["label"] for r in repairs[:3])
        say.append({"tl": f"Bukas pa ang {len(repairs)} repair: {names}.",
                    "en": f"{len(repairs)} repairs are still open: {names}."}[s.language])
    if backup and backup["state"] in ("running", "failed", "stopped"):
        say.append(care.say_backup(backup, s.language))
    if any(lessons[k] for k in lessons if k != "day"):
        say.append({"tl": "Kahapon: ", "en": "Yesterday: "}[s.language] + learning.say_day(lessons, s.language))
    if not result["incomplete"]:
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.write_text(json.dumps([f["key"] for f in result["findings"]]), encoding="utf-8")
    return {"radar": result, "open_repairs": repairs, "backup": backup, "lessons": lessons}, " ".join(say)


def catalog():
    return [{"name": name, "level": t["level"], "about": t["about"], "inputs": t["inputs"]}
            for name, t in TOOLS.items()]


def call(name, raw):
    if name not in TOOLS:
        raise Refused("bad_input", f"No tool named {name}; try: list")
    chosen = TOOLS[name]
    try:
        request = json.loads(raw.decode("utf-8")) if raw.strip() else {}
    except ValueError as error:
        raise Refused("bad_input", f"The input is not valid JSON: {error}") from error
    if not isinstance(request, dict):
        raise Refused("bad_input", "The input must be a JSON object")
    required = {n for n, d in chosen["inputs"].items() if not d.startswith("optional")}
    missing, extra = sorted(required - request.keys()), sorted(request.keys() - chosen["inputs"].keys())
    if missing or extra:
        raise Refused("bad_input", "; ".join(
            f"{label}: {', '.join(names)}" for label, names in (("missing", missing), ("unknown", extra)) if names))
    settings = Settings()
    if chosen["level"] != "read" and not settings.changes:
        raise Refused("changes_off", "Tools that change files are turned off until NOVA can ask the owner first")
    return chosen["run"](settings, **request)


def fit(answer):
    """NOVA cuts output at 16,384 characters, which would break the JSON; shorten the biggest list and say so."""
    def lists(value):
        if isinstance(value, dict):
            for key, inner in list(value.items()):
                if isinstance(inner, list) and len(inner) > 1:
                    yield len(json.dumps(inner, default=str)), value, key
                yield from lists(inner)
        elif isinstance(value, list):
            for inner in value:
                yield from lists(inner)

    while len(json.dumps(answer, default=str)) > 15000:
        biggest = max(lists(answer), key=lambda found: found[0], default=None)
        if biggest is None:
            break
        _, holder, key = biggest
        keep = len(holder[key]) // 2
        answer["left_out"] = answer.get("left_out", 0) + len(holder[key]) - keep
        holder[key] = holder[key][:keep]
    return answer


def main():
    try:
        if len(sys.argv) != 2:
            raise Refused("bad_input", "Use: nova_tools.py list, or nova_tools.py TOOL")
        if sys.argv[1] == "list":
            answer = {"ok": True, "result": catalog()}
        else:
            result = call(sys.argv[1], sys.stdin.buffer.read())
            answer = {"ok": True, "result": result}
            if isinstance(result, tuple):
                answer = {"ok": True, "result": result[0], "say": result[1]}
    except Refused as error:
        answer = {"ok": False, "code": error.code, "error": str(error)}
    except OWN_ERRORS as error:
        answer = {"ok": False, "code": "failed", "error": str(error)}
    except (KeyError, TypeError, ValueError, AttributeError) as error:
        answer = {"ok": False, "code": "bad_input", "error": f"{type(error).__name__}: {error}"}
    except Exception as error:  # NOVA must always get an answer it can read
        answer = {"ok": False, "code": "failed", "error": f"{type(error).__name__}: {error}"}
    print(json.dumps(answer if sys.argv[1:] == ["list"] else fit(answer), default=str))  # ASCII only, so every console encoding can carry it
    return 0 if answer["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
