"""Shared file helpers."""
import os
import tempfile
from pathlib import Path

SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "venv", ".next"}


def walk(root):
    """Every normal, visible file under root. Links are not followed."""
    for folder, names, files in os.walk(root):
        names[:] = sorted(n for n in names if n not in SKIP_DIRS and not n.startswith("."))
        for name in sorted(files):
            path = Path(folder) / name
            if not name.startswith((".", "~$")) and not path.is_symlink() and path.is_file():
                yield path


def save_new(path, save):
    """Call save(temporary path), then move the result into place. Never overwrites."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        raise FileExistsError(f"Already exists: {path.name}")
    handle, temp = tempfile.mkstemp(dir=path.parent, prefix=".nova-", suffix=path.suffix)
    os.close(handle)
    try:
        save(temp)
        os.chmod(temp, 0o644)
        os.replace(temp, path)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)
