"""Look inside an image file to see if and how it can boot from USB."""
import hashlib
import re
from pathlib import Path

from .drives import BootableError

BLOCK = 4 * 1024 * 1024


def check_image(path, sha256=None):
    """method is "write" (copy it to the drive as it is) or "files" (such as Windows; needs Ventoy
    or a similar tool). checked is True only if the maker's SHA-256 was given and matches."""
    path = Path(path)
    if not path.is_file():
        raise BootableError(f"No such file: {path.name}")
    size = path.stat().st_size
    with open(path, "rb") as image:
        start = image.read(512)
        image.seek(32769)
        iso = image.read(5) == b"CD001"
        image.seek(0)
        digest = hashlib.sha256()
        for block in iter(lambda: image.read(BLOCK), b""):
            digest.update(block)
    if sha256 is not None:
        if not re.fullmatch(r"[0-9a-fA-F]{64}", sha256.strip()):
            raise BootableError("That is not a SHA-256 code")
        if sha256.strip().lower() != digest.hexdigest():
            raise BootableError("The image is damaged or not the original: its SHA-256 doesn't match")
    # A disk image starts with a partition table: signature 55 AA and at least one used entry.
    table = len(start) == 512 and start[510:] == b"\x55\xaa" \
        and any(start[446 + 16 * n + 4] for n in range(4))
    if not table and not iso:
        raise BootableError(f"{path.name} doesn't look like a bootable image")
    return {"path": str(path.resolve()), "size": size, "sha256": digest.hexdigest(),
            "checked": sha256 is not None, "method": "write" if table else "files"}
