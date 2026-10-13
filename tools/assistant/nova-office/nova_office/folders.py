"""Search, summarize and tidy whole project folders."""
import hashlib
import time
from collections import defaultdict
from datetime import datetime
from pathlib import Path

from .errors import OfficeError
from .files import walk
from .reading import TYPES, read

GROUPS = {"Documents": {".docx", ".doc", ".pdf", ".txt", ".md", ".rtf", ".odt"},
          "Spreadsheets": {".xlsx", ".xls", ".csv", ".ods"},
          "Presentations": {".pptx", ".ppt", ".odp", ".key"},
          "Images": {".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".svg"},
          "Audio and video": {".mp3", ".wav", ".m4a", ".mp4", ".mov", ".mkv"},
          "Archives": {".zip", ".rar", ".7z", ".gz", ".tar"}}
DAY = 86400


def _root(folder):
    root = Path(folder).resolve()
    if not root.is_dir():
        raise OfficeError(f"Not a folder: {folder}")
    return root


def _snippet(text, words):
    flat = " ".join(text.split())
    at = min((i for i in (flat.casefold().find(w) for w in words) if i >= 0), default=0)
    start = max(at - 40, 0)
    return ("..." if start else "") + flat[start:start + 160] + ("..." if start + 160 < len(flat) else "")


def search(folders, query, limit=20, seconds=None):
    """Find files whose name or content has every word. Best matches first.

    seconds: stop looking after this long; "incomplete" is then True.
    """
    words = query.casefold().split()
    if not words:
        raise OfficeError("Say what to look for")
    hits, unread, incomplete = [], [], False
    stop = time.monotonic() + seconds if seconds is not None else None
    for root in map(_root, folders):
        for path in walk(root):
            if stop is not None and time.monotonic() > stop:
                incomplete = True
                break
            in_name = all(w in path.name.casefold() for w in words)
            places = []
            if path.suffix.lower() in TYPES:
                try:
                    content = read(path)
                except OfficeError as error:
                    unread.append({"file": str(path), "why": str(error)})
                    content = {"parts": [], "tables": []}
                spots = [(p["place"], p["text"]) for p in content["parts"]]
                for table in content["tables"]:
                    spots.append((f"{table['place']}, header", " | ".join(table["columns"])))
                    spots += [(f"{table['place']}, data row {n}",
                               " | ".join(str(v) for v in row if v is not None))
                              for n, row in enumerate(table["rows"], 1)]
                places = [s for s in spots if all(w in s[1].casefold() for w in words)]
            if in_name or places:
                hits.append({"file": str(path), "in_name": in_name, "matches": len(places),
                             "where": [{"place": p, "text": _snippet(t, words)} for p, t in places[:3]]})
    hits.sort(key=lambda h: (-h["in_name"], -h["matches"], h["file"]))
    return {"hits": hits[:limit], "total": len(hits), "could_not_read": unread,
            "incomplete": incomplete}


def _duplicates(paths):
    """Files with identical content, grouped. Empty files are ignored."""
    by_size, by_hash = defaultdict(list), defaultdict(list)
    for path in paths:
        if path.stat().st_size:
            by_size[path.stat().st_size].append(path)
    for same in by_size.values():
        if len(same) > 1:
            for path in same:
                digest = hashlib.sha256()
                with open(path, "rb") as handle:
                    for block in iter(lambda: handle.read(1 << 20), b""):
                        digest.update(block)
                by_hash[digest.hexdigest()].append(str(path))
    return [group for group in by_hash.values() if len(group) > 1]


def overview(folders, stalled_days=14, now=None):
    """One line per project folder, stalled ones marked, plus files that exist twice."""
    now, projects, everything = now or time.time(), [], []
    for root in map(_root, folders):
        paths = list(walk(root))
        everything += paths
        newest = max(paths, key=lambda p: p.stat().st_mtime, default=None)
        idle = int((now - newest.stat().st_mtime) // DAY) if newest else None
        projects.append({"folder": str(root), "files": len(paths),
                         "last_file": str(newest.relative_to(root)) if newest else None,
                         "idle_days": idle, "stalled": idle is not None and idle >= stalled_days})
    return {"projects": projects, "duplicates": _duplicates(dict.fromkeys(everything))}


def _group(path, by):
    if by == "month":
        return datetime.fromtimestamp(path.stat().st_mtime).strftime("%Y-%m")
    return next((g for g, kinds in GROUPS.items() if path.suffix.lower() in kinds), "Other")


def plan_moves(folder, by="type"):
    """Suggest a tidy folder. Only looks at loose files, never inside subfolders."""
    if by not in ("type", "month"):
        raise OfficeError("Sort by type or by month")
    root, moves, taken = _root(folder), [], set()
    for path in walk(root):
        if path.parent != root:
            continue
        target, count = Path(_group(path, by)) / path.name, 2
        while (root / target).exists() or str(target).casefold() in taken:
            target = target.with_name(f"{path.stem} ({count}){path.suffix}")
            count += 1
        taken.add(str(target).casefold())
        moves.append({"from": path.name, "to": target.as_posix()})
    return {"folder": str(root), "moves": moves}


def apply_moves(plan):
    """Do the moves the owner approved. If one fails, the earlier ones are put back."""
    root, pairs = _root(plan["folder"]), []
    for move in plan["moves"]:
        source, target = root / move["from"], root / move["to"]
        if root not in source.resolve().parents or root not in target.resolve().parents:
            raise OfficeError("A move leads outside the folder")
        if not source.is_file() or source.is_symlink() or target.exists():
            raise OfficeError(f"The folder changed after the plan was made: {move['from']}")
        pairs.append((source, target))
    if len({str(t).casefold() for _, t in pairs}) < len(pairs):
        raise OfficeError("Two files would get the same name")
    finished = []
    try:
        for source, target in pairs:
            target.parent.mkdir(parents=True, exist_ok=True)
            source.rename(target)
            finished.append((source, target))
    except OSError as error:
        for source, target in reversed(finished):
            target.rename(source)
        raise OfficeError(f"Could not move the files, so nothing was moved: {error}") from error
    return {"moved": len(pairs)}
