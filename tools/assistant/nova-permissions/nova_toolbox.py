"""Puts NOVA's prototypes behind the permission levels. This is the one file to connect to NOVA.

    gate = build(["/path/to/projects"], "/private/nova")   # for the agent
    owner = Owner(gate)                                    # for the interface only
    gate.call("office_search", folders=["/path/to/projects"], query="invoice")

Tools can only reach files inside the folders the owner listed. Every change to files is
recorded by Time Machine, so "undo" can put it back.
"""
from pathlib import Path

import nova_device_doctor as doctor
import nova_office as office
import nova_time_machine as machine
from nova_permissions import Gate, PermissionProblem


def build(folders, private, language="tl"):
    allowed, private = [Path(f).resolve() for f in folders], Path(private).resolve()
    if any(private == f or f in private.parents for f in allowed):
        raise PermissionProblem("NOVA's private folder must be outside the project folders")
    history = private / "time"

    def inside(path):
        path = Path(path).resolve()
        if not any(path == f or f in path.parents for f in allowed):
            raise PermissionProblem(f"This is outside the folders you allowed: {path.name}")
        return path

    def recorded(label, folder, work):
        """Run work with a Time Machine record, kept even if the work stops halfway."""
        record = machine.begin(label, folder, history)
        try:
            result = work()
        finally:
            machine.done(record, history)
        return {"result": result, "undo_id": record}

    def combine(files, output):
        output = inside(output)
        output.parent.mkdir(parents=True, exist_ok=True)
        return recorded("combine", output.parent, lambda: office.combine([inside(f) for f in files], output))

    def letters(template, table, output_folder, name_pattern):
        target = inside(output_folder)
        target.mkdir(parents=True, exist_ok=True)
        return recorded("letters", target, lambda: office.mail_merge(
            inside(template), inside(table), target, name_pattern))

    def tidy(plan):
        return recorded("tidy", inside(plan["folder"]), lambda: office.apply_moves(plan))

    text = {
        "tl": {"combine": "pagsamahin ang {n} files sa {out}", "letters": "gumawa ng mga sulat sa {out}",
               "tidy": "ilipat ang {n} files sa {out}", "undo": "ibalik ang huling pagbabago sa {out}"},
        "en": {"combine": "combine {n} files into {out}", "letters": "make letters in {out}",
               "tidy": "move {n} files in {out}", "undo": "undo the last change in {out}"},
    }[language]

    def undo(folder):
        last = machine.latest(inside(folder), history)
        if last is None:
            raise PermissionProblem("There is nothing to undo here")
        return machine.undo(last, history)

    gate = Gate(private / "permissions.jsonl", language)

    def look(name, function):
        gate.register(name, function, "read", lambda **a: name)

    def change(name, function, words):
        gate.register(name, function, "change", words)

    look("office_read", lambda path: office.read(inside(path)))
    look("office_search", lambda folders, query: office.search([inside(f) for f in folders], query))
    look("office_overview", lambda folders: office.overview([inside(f) for f in folders]))
    look("office_compare", lambda old, new, key: office.compare(inside(old), inside(new), key))
    look("office_plan_moves", lambda folder, by="type": office.plan_moves(inside(folder), by))
    look("phone_scan", lambda: doctor.scan())
    look("phone_examine", lambda platform, device_id: doctor.examine(platform, device_id))
    change("office_combine", combine,
           lambda files, output: text["combine"].format(n=len(files), out=output))
    change("office_letters", letters,
           lambda template, table, output_folder, name_pattern: text["letters"].format(out=output_folder))
    change("office_tidy", tidy, lambda plan: text["tidy"].format(n=len(plan["moves"]), out=plan["folder"]))
    change("undo", undo, lambda folder: text["undo"].format(out=folder))
    return gate
