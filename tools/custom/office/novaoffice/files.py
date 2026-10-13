"""File helpers, standard library only: safe names, unique paths, atomic
writes, and `format_file()` that tidies text files in place.
"""

from __future__ import annotations

import csv
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import unicodedata
from pathlib import Path

_RESERVED = {
    "con",
    "prn",
    "aux",
    "nul",
    *(f"com{i}" for i in range(1, 10)),
    *(f"lpt{i}" for i in range(1, 10)),
}

TEXT_SUFFIXES = {
    ".txt",
    ".md",
    ".json",
    ".csv",
    ".py",
    ".rs",
    ".js",
    ".ts",
    ".tsx",
    ".jsx",
    ".html",
    ".css",
    ".yaml",
    ".yml",
    ".toml",
    ".sh",
    ".xml",
    ".ini",
    ".cfg",
}


def safe_filename(name: str, max_len: int = 120) -> str:
    """A name that is valid on macOS, Linux and Windows: "Q3: Sales/Final?" -> "Q3- Sales-Final"."""
    name = unicodedata.normalize("NFC", name)
    name = re.sub(r'[\x00-\x1f<>:"/\\|?*]+', "-", name)
    name = re.sub(r"\s+", " ", name).strip(" .")
    stem, dot, ext = name.rpartition(".")
    if not dot or not stem:
        stem, ext = name, ""
    if stem.lower() in _RESERVED:
        stem = f"_{stem}"
    ext = f".{ext}" if ext else ""
    stem = stem[: max(1, max_len - len(ext))].rstrip(" .")
    return (stem or "file") + ext


def unique_path(path: str | Path) -> Path:
    """`path`, or "name (2).ext", "name (3).ext"... when it already exists."""
    path = Path(path)
    n = 2
    candidate = path
    while candidate.exists():
        candidate = path.with_name(f"{path.stem} ({n}){path.suffix}")
        n += 1
    return candidate


def write_atomic(path: str | Path, data: str | bytes, encoding: str = "utf-8") -> Path:
    """Write via a temp file and rename, so readers never see half a file."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data.encode(encoding) if isinstance(data, str) else data)
        if path.exists():
            shutil.copymode(path, tmp)
        os.replace(tmp, path)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise
    return path


def _tidy(text: str, keep_trailing_spaces: bool = False) -> str:
    lines = text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    # keep_trailing_spaces: Markdown's two-space line break survives, other trailing blanks go.
    lines = [
        line.rstrip()
        + (
            "  "
            if keep_trailing_spaces and line.endswith("  ") and line.strip()
            else ""
        )
        for line in lines
    ]
    text = "\n".join(lines)
    text = re.sub(r"\n{4,}", "\n\n\n", text)  # at most two blank lines in a row
    return text.strip("\n") + "\n" if text.strip() else ""


def format_text(text: str, suffix: str) -> str:
    """Formatted text for a file of this type. Raises ValueError on invalid JSON."""
    suffix = suffix.lower()
    if suffix == ".json":
        return json.dumps(json.loads(text), indent=2, ensure_ascii=False) + "\n"
    if suffix == ".csv":
        rows = [[c.strip() for c in row] for row in csv.reader(io.StringIO(text))]
        while rows and not any(rows[-1]):
            rows.pop()
        out = io.StringIO()
        csv.writer(out, lineterminator="\n").writerows(rows)
        return out.getvalue()
    if suffix == ".py" and shutil.which("ruff"):
        done = subprocess.run(
            ["ruff", "format", "--stdin-filename", "x.py", "-"],
            input=text,
            capture_output=True,
            text=True,
            check=False,
        )
        if done.returncode == 0:
            return done.stdout
    return _tidy(text, keep_trailing_spaces=suffix == ".md")


def format_file(path: str | Path, check: bool = False) -> bool:
    """Format one text file in place; True when it changed (or would, with check=True).

    Unknown or binary files are left alone and return False.
    """
    path = Path(path)
    if path.suffix.lower() not in TEXT_SUFFIXES:
        return False
    try:
        old = path.read_text(encoding="utf-8-sig")
    except UnicodeDecodeError:
        return False
    new = format_text(old, path.suffix)
    raw = path.read_bytes()
    if new.encode("utf-8") == raw:
        return False
    if not check:
        write_atomic(path, new)
    return True
