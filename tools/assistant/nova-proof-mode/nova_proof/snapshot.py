"""Fingerprint a folder. Only hashes are kept, never file contents."""
import hashlib
import os
from pathlib import Path

SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "venv", ".next",
             ".pytest_cache", ".DS_Store"}
UNREADABLE = "unreadable"


def _fingerprint(path):
    digest = hashlib.sha256()
    try:
        with open(path, "rb") as handle:
            for block in iter(lambda: handle.read(1 << 20), b""):
                digest.update(block)
    except OSError:
        return UNREADABLE
    return digest.hexdigest()


def take(root, skip=None):
    root, files = Path(root), {}
    for folder, dirs, names in os.walk(root):
        here = Path(folder)
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS and here / d != skip]
        for name in names:
            path = here / name
            if name in SKIP_DIRS or not (path.is_symlink() or path.is_file()):
                continue
            relative = path.relative_to(root).as_posix()
            files[relative] = ("link:" + os.readlink(path)) if path.is_symlink() \
                else _fingerprint(path)
    return files


def diff(before, after):
    shared = before.keys() & after.keys()
    unreadable = {p for p in before if before[p] == UNREADABLE} \
        | {p for p in after if after[p] == UNREADABLE}
    return {
        "added": sorted(after.keys() - before.keys()),
        "modified": sorted(p for p in shared - unreadable if before[p] != after[p]),
        "deleted": sorted(before.keys() - after.keys()),
        "unreadable": sorted(unreadable),
    }
