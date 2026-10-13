"""Two ways to protect files:

  propose -> apply   NOVA lists its edits first, the owner sees the diff, then they are written
  begin   -> done    wrap any other work that changes files in the folder

Either one can be undone. Undo only touches files that the task changed, and it
leaves alone any file that somebody edited after the task finished.
"""
import difflib
import os
import stat
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path

from .store import Store, TimeMachineError, hash_file, write_atomic

SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "venv", ".next"}
MAX_BYTES = 100 * 1024 * 1024


def _new(kind, label, root, **extra):
    return {"id": uuid.uuid4().hex, "kind": kind, "label": label, "root": str(root),
            "order": time.time_ns(),
            "time": datetime.now(timezone.utc).isoformat(timespec="seconds"), **extra}


def _folder(root):
    root = Path(root).resolve()
    if not root.is_dir():
        raise TimeMachineError(f"Not a folder: {root}")
    return root


def _inside(root, relative):
    """The file's path, or an error if it or a folder above it leads out of root."""
    path = Path(root) / relative
    if Path(root) not in path.resolve().parents or path.is_symlink():
        raise TimeMachineError(f"Path is outside the folder or is a link: {relative}")
    return path


def _entry(path, digest):
    return {"hash": digest, "mode": stat.S_IMODE(path.stat().st_mode)}


def _scan(root, store, keep):
    """Look at every file. Files we can't protect go in "skipped" with their size and date."""
    files, dirs, skipped = {}, [], {}
    for folder, names, filenames in os.walk(root):
        here = Path(folder)
        names[:] = [n for n in names if n not in SKIP_DIRS and here / n != store.folder]
        dirs += [(here / n).relative_to(root).as_posix() for n in names]
        for name in filenames:
            path = here / name
            relative = path.relative_to(root).as_posix()
            try:
                info = path.lstat()
                if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_BYTES:
                    skipped[relative] = [info.st_size, info.st_mtime_ns]
                else:
                    files[relative] = _entry(path, store.keep(path) if keep else hash_file(path))
            except OSError:
                skipped[relative] = None
    return {"files": files, "dirs": dirs, "skipped": skipped}


def begin(label, root, store):
    root, store = _folder(root), Store(store)
    record = _new("task", label, root, status="open", before=_scan(root, store, keep=True))
    store.save(record)
    return record["id"]


def done(record_id, store):
    store = Store(store)
    record = store.load(record_id)
    if record["kind"] != "task" or record["status"] != "open":
        raise TimeMachineError("This is not an open task")
    record["after"] = _scan(Path(record["root"]), store, keep=False)
    record["status"] = "done"
    store.save(record)
    return _summary(record)


def _changed(record):
    before, after = record["before"]["files"], record["after"]["files"]
    return sorted(p for p in before.keys() | after.keys() if before.get(p) != after.get(p))


def _unprotected(record):
    """Files that changed but were never copied, so undo can't bring them back."""
    old, new = record["before"]["skipped"], record["after"]["skipped"]
    return sorted(p for p in old.keys() | new.keys()
                  if old.get(p) != new.get(p) or (p in old and old[p] is None))


def _summary(record):
    before, after = record["before"]["files"], record["after"]["files"]
    changed = _changed(record)
    return {"id": record["id"], "label": record["label"], "time": record["time"],
            "status": record["status"],
            "added": [p for p in changed if p not in before],
            "modified": [p for p in changed if p in before and p in after],
            "deleted": [p for p in changed if p not in after],
            "cannot_undo": _unprotected(record)}


def _text(data):
    try:
        return data.decode("utf-8").splitlines(keepends=True)
    except UnicodeDecodeError:
        return None


def _diff(path, old, new):
    old, new = _text(old), _text(new)
    if old is None or new is None:
        return f"{path}: not a text file\n"
    lines = difflib.unified_diff(old, new, f"before/{path}", f"after/{path}")
    return "".join(line if line.endswith("\n") else line + "\n" for line in lines)


def propose(label, root, edits, store):
    """edits: {path: new text, or None to delete}. Nothing in root is written."""
    root, store = _folder(root), Store(store)
    if not isinstance(edits, dict) or not edits:
        raise TimeMachineError("edits must list at least one file")
    base, previews = {}, []
    for relative, new in edits.items():
        path = _inside(root, relative)
        if new is not None and not isinstance(new, str):
            raise TimeMachineError(f"New content must be text: {relative}")
        if path.exists() and not path.is_file():
            raise TimeMachineError(f"Not a file: {relative}")
        old = path.read_bytes() if path.exists() else None
        if new is None and old is None:
            raise TimeMachineError(f"Nothing to delete: {relative}")
        base[relative] = hash_file(path) if old is not None else None
        action = "delete" if new is None else "change" if old is not None else "create"
        previews.append({"path": relative, "action": action,
                         "diff": _diff(relative, old or b"", (new or "").encode("utf-8"))})
    record = _new("plan", label, root, edits=edits, base=base)
    store.save(record)
    return {"plan_id": record["id"], "label": label, "files": previews}


def apply(plan_id, store):
    """Write a plan the owner approved. Refused if a file changed since the preview."""
    folder, store = store, Store(store)
    plan = store.load(plan_id)
    if plan["kind"] != "plan":
        raise TimeMachineError("This is not a plan")
    root = _folder(plan["root"])
    for relative, digest in plan["base"].items():
        path = _inside(root, relative)
        if (hash_file(path) if path.exists() else None) != digest:
            raise TimeMachineError(f"File changed after the preview: {relative}")
    task_id = begin(plan["label"], root, folder)
    try:
        for relative, new in plan["edits"].items():
            path = _inside(root, relative)
            if new is None:
                path.unlink()
            else:
                mode = stat.S_IMODE(path.stat().st_mode) if path.exists() else 0o644
                write_atomic(path, lambda out: out.write(new.encode("utf-8")), mode)
    except OSError as error:
        done(task_id, folder)
        undo(task_id, folder)
        raise TimeMachineError(f"Could not write, so the changes were undone: {error}") from error
    store.drop(plan_id)
    return done(task_id, folder)


def _undoable(record):
    if record["kind"] == "plan" or record["status"] == "open":
        raise TimeMachineError("There is nothing finished here to undo")
    if record["status"] == "undone":
        raise TimeMachineError("This was already undone")


def _sort_paths(record):
    """Split the changed files into: safe to put back, edited since, and already back."""
    root, ready, edited, already = Path(record["root"]), {}, [], []
    before, after = record["before"]["files"], record["after"]["files"]
    for relative in _changed(record):
        try:
            path = _inside(root, relative)
            now = _entry(path, hash_file(path)) if path.is_file() else None
            if now is None and path.exists() and before.get(relative) is None:
                now = "folder"
        except (OSError, TimeMachineError):
            edited.append(relative)
            continue
        if now == before.get(relative):
            already.append(relative)
        elif now == after.get(relative):
            ready[relative] = now
        else:
            edited.append(relative)
    return ready, edited, already


def preview_undo(record_id, store):
    record = Store(store).load(record_id)
    _undoable(record)
    ready, edited, _ = _sort_paths(record)
    before = record["before"]["files"]
    return {"id": record_id, "label": record["label"],
            "restore": [p for p in ready if p in before],
            "remove": [p for p in ready if p not in before],
            "edited_since": edited, "cannot_undo": _unprotected(record)}


def undo(record_id, store):
    """Put the files back. The result's undo_id can itself be undone, which is a redo."""
    store = Store(store)
    record = store.load(record_id)
    _undoable(record)
    root, before = Path(record["root"]), record["before"]
    ready, edited, _ = _sort_paths(record)

    # Copy the current versions first, so this undo can be undone too.
    current, failed = {}, []
    for relative, entry in list(ready.items()):
        if entry is None:
            continue
        try:
            current[relative] = {**entry, "hash": store.keep(_inside(root, relative))}
        except (OSError, TimeMachineError):
            failed.append(relative)
            del ready[relative]
    side = {"dirs": [], "skipped": {}}
    trace = _new("undo", record["label"], root, undoes=record_id, status="done",
                 before={**side, "files": current}, after={**side, "files": {}})
    trace["before"]["dirs"] = record["after"]["dirs"]
    trace["after"]["dirs"] = before["dirs"]
    trace["after"]["files"] = {p: before["files"][p] for p in ready if p in before["files"]}
    store.save(trace)

    restored, removed = [], []
    for relative in sorted(ready, key=lambda p: p in before["files"]):  # removals first
        try:
            path = _inside(root, relative)
            if relative in before["files"]:
                _clear_folders(root, record, relative)
                store.put_back(before["files"][relative], path)
                restored.append(relative)
            else:
                path.unlink()
                removed.append(relative)
        except (OSError, TimeMachineError):
            failed.append(relative)
    _clear_folders(root, record)

    record["status"] = "partly_undone" if edited or failed else "undone"
    store.save(record)
    if record["kind"] == "undo" and record["status"] == "undone":
        original = store.load(record["undoes"])
        original["status"] = "done"
        store.save(original)
    return {"undo_id": trace["id"], "label": record["label"], "status": record["status"],
            "restored": restored, "removed": removed, "edited_since": edited,
            "failed": failed, "cannot_undo": _unprotected(record)}


def _clear_folders(root, record, only=None):
    """Remove folders the task made, if they are empty now."""
    made = set(record["after"]["dirs"]) - set(record["before"]["dirs"])
    for relative in sorted(made, key=len, reverse=True):
        if only is None or relative == only or relative.startswith(only + "/"):
            try:
                _inside(root, relative).rmdir()
            except (OSError, TimeMachineError):
                pass  # not empty, or already gone


def history(store):
    return [_summary(r) for r in Store(store).all() if r["kind"] == "task" and r["status"] != "open"]


def latest(root, store):
    """The id that "undo that" refers to, or None."""
    root = str(Path(root).resolve())
    for record in reversed(Store(store).all()):
        if record["kind"] == "task" and record["root"] == root \
                and record["status"] in ("done", "partly_undone") and _changed(record):
            return record["id"]
    return None


def forget(record_id, store):
    """Delete a record and any saved copies that no other record needs."""
    Store(store).drop(record_id)
