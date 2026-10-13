"""Write an image and read it back. Only simulated drives can be written for now."""
import hashlib
import os
import time
from pathlib import Path

from .drives import BootableError
from .images import BLOCK, check_image


class SimulatedDrive:
    """A file that stands in for a USB drive."""

    def __init__(self, path, size, name="Simulated USB", serial="SIM1"):
        self.path = Path(path)
        if not self.path.exists():
            with open(self.path, "wb") as out:
                out.truncate(size)
        self.name, self.serial = name, serial

    def info(self):
        return {"device": f"simulated:{self.path}", "name": self.name, "serial": self.serial,
                "size": self.path.stat().st_size, "usable": True}

    def open(self):
        return open(self.path, "r+b", buffering=0)


def plan(image, drive, sha256=None):
    """Check everything that can be checked before asking the owner. Writes nothing."""
    checked = check_image(image, sha256)
    if checked["method"] != "write":
        raise BootableError("This image can't be copied straight to a drive. Windows images need "
                            "Ventoy or a similar tool")
    if checked["size"] > drive["size"]:
        raise BootableError(f"The image doesn't fit on {drive['name']}")
    return {"image": checked, "drive": dict(drive)}


def describe(job, language="tl"):
    """The plain words for the owner's permission request."""
    drive, image = job["drive"], job["image"]
    text = {"tl": "buburahin ang LAHAT ng laman ng {name} ({size:.0f} GB) at isusulat ang {image}",
            "en": "erase EVERYTHING on {name} ({size:.0f} GB) and write {image}"}[language]
    warning = {"tl": ". Hindi pa napatunayang orihinal ang image", "en": ". The image is not verified as original"}
    return text.format(name=drive["name"], size=drive["size"] / 1e9, image=Path(image["path"]).name) \
        + ("" if image["checked"] else warning[language])


def write(job, drive, progress=lambda done, total: None):
    """Erases the drive. Call it only through nova_permissions, as a danger tool."""
    if not isinstance(drive, SimulatedDrive):
        raise BootableError("Writing to real drives is turned off in this prototype")
    if drive.info() != job["drive"]:
        raise BootableError("This is not the drive that was approved, so nothing was written")
    total, started, sent = job["image"]["size"], time.monotonic(), hashlib.sha256()
    with open(job["image"]["path"], "rb") as image, drive.open() as out:
        done = 0
        for block in iter(lambda: image.read(BLOCK), b""):
            sent.update(block)
            view = memoryview(block)
            while view:
                view = view[out.write(view):]
            done += len(block)
            progress(done, total)
        os.fsync(out.fileno())
    if done != total or sent.hexdigest() != job["image"]["sha256"]:
        raise BootableError("The image changed while it was being written; the drive is not usable")
    seconds, read = time.monotonic() - started, hashlib.sha256()
    with drive.open() as back:
        left = total
        while left:
            block = back.read(min(BLOCK, left))
            if not block:
                break
            read.update(block)
            left -= len(block)
    if read.hexdigest() != job["image"]["sha256"]:
        raise BootableError("The drive doesn't match the image. It may be faulty, so don't use it")
    return {"verified": True, "bytes": total, "seconds": round(seconds, 2)}
