"""A short demo in a temporary folder."""
import tempfile
from pathlib import Path

from nova_time_machine import apply, begin, done, latest, propose, say, undo

with tempfile.TemporaryDirectory() as temp:
    root, store = Path(temp) / "project", Path(temp) / "store"
    root.mkdir()
    (root / "plan.md").write_text("Budget: 5000\n")
    (root / "notes.md").write_text("Importante ito\n")

    plan = propose("I-update ang budget", root, {"plan.md": "Budget: 8000\n"}, store)
    print("NOVA:", say(plan))
    print(plan["files"][0]["diff"])
    apply(plan["plan_id"], store)
    print("plan.md ngayon:", (root / "plan.md").read_text())

    task = begin("Maglinis ng files", root, store)
    (root / "notes.md").unlink()
    done(task, store)
    print("Files matapos maglinis:", sorted(p.name for p in root.iterdir()))

    for _ in range(2):
        print("\nIKAW: NOVA, ibalik mo.")
        print("NOVA:", say(undo(latest(root, store), store)))
        print("Files:", {p.name: p.read_text().strip() for p in sorted(root.iterdir())})
