"""Keeps copies of files, named by their hash, plus one JSON record per task."""
import hashlib
import json
import os
import shutil
import tempfile
import uuid
from pathlib import Path


class TimeMachineError(Exception):
    pass


def write_atomic(path, fill, mode=None):
    """Write through a temporary file, so a crash never leaves half a file behind."""
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temp = tempfile.mkstemp(dir=path.parent, prefix=".nova-")
    try:
        with os.fdopen(handle, "wb") as out:
            fill(out)
        if mode is not None:
            os.chmod(temp, mode)
        os.replace(temp, path)
    except BaseException:
        if os.path.exists(temp):
            os.unlink(temp)
        raise


def hash_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


class Store:
    def __init__(self, folder):
        self.folder = Path(folder).resolve()
        self.blobs, self.records = self.folder / "files", self.folder / "records"
        for path in (self.folder, self.blobs, self.records):
            path.mkdir(mode=0o700, parents=True, exist_ok=True)

    def blob(self, digest):
        return self.blobs / digest

    def keep(self, path):
        """Save a copy of the file and return its hash."""
        digest = hash_file(path)
        if self.blob(digest).exists():
            return digest
        handle, temp = tempfile.mkstemp(dir=self.blobs, prefix=".nova-")
        os.close(handle)
        try:
            shutil.copyfile(path, temp)
            digest = hash_file(temp)  # the copy is what counts if the file changed meanwhile
            os.replace(temp, self.blob(digest))
        finally:
            if os.path.exists(temp):
                os.unlink(temp)
        return digest

    def put_back(self, entry, path):
        blob = self.blob(entry["hash"])
        if not blob.exists() or hash_file(blob) != entry["hash"]:
            raise TimeMachineError("the saved copy is missing or damaged")
        with open(blob, "rb") as source:
            write_atomic(path, lambda out: shutil.copyfileobj(source, out), entry["mode"])

    def _path(self, record_id):
        try:
            return self.records / f"{uuid.UUID(hex=record_id).hex}.json"
        except (ValueError, AttributeError, TypeError):
            raise TimeMachineError("Invalid id") from None

    def save(self, record):
        data = json.dumps(record).encode("utf-8")
        write_atomic(self._path(record["id"]), lambda out: out.write(data), 0o600)

    def load(self, record_id):
        try:
            return json.loads(self._path(record_id).read_text(encoding="utf-8"))
        except FileNotFoundError:
            raise TimeMachineError("No such record") from None

    def all(self):
        records = [json.loads(p.read_text(encoding="utf-8")) for p in self.records.glob("*.json")]
        return sorted(records, key=lambda r: r["order"])

    def drop(self, record_id):
        self.load(record_id)
        self._path(record_id).unlink()
        used = {e["hash"] for r in self.all() for side in ("before", "after")
                for e in (r.get(side) or {}).get("files", {}).values()}
        for blob in self.blobs.iterdir():
            if blob.name not in used:
                blob.unlink()
