"""Two short demos. The car readings are made up; no car is connected."""
import json
import tempfile
from pathlib import Path

from nova_proof import finish, say, start


def show(title, receipt):
    print(f"\n{title}\n  NOVA: {say(receipt)}")
    for c in receipt["checks"]:
        print(f"  [{c['status']}] {c['id']}: {c['evidence']}")


with tempfile.TemporaryDirectory() as temp:
    root, store = Path(temp) / "work", Path(temp) / "store"
    root.mkdir()

    note = [{"id": "summary.md", "type": "file_contains", "path": "summary.md", "text": "Total"}]
    task = start("Gumawa ng summary", root, note, store)
    show("1a. Sinabi ng agent na tapos na, pero wala siyang ginawa", finish(task, store))
    task = start("Gumawa ng summary", root, note, store)
    (root / "summary.md").write_text("Total: 3 files")
    show("1b. Ginawa talaga ng agent ang summary", finish(task, store))

    scan = root / "scan.json"
    repair = [
        {"id": "fault code P0301", "type": "json_value", "path": "scan.json",
         "key": "codes", "op": "not_contains", "value": "P0301"},
        {"id": "misfire count", "type": "json_value", "path": "scan.json",
         "key": "misfires", "op": "lte", "value": 2},
    ]
    for title, after in (("2a. Binura lang ang fault code", {"codes": [], "misfires": 31}),
                         ("2b. Pinalitan ang ignition coil", {"codes": [], "misfires": 0})):
        scan.write_text(json.dumps({"codes": ["P0301"], "misfires": 48}))
        task = start("Ayusin ang misfire", root, repair, store)
        scan.write_text(json.dumps(after))
        show(title, finish(task, store))
