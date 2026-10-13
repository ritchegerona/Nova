"""One office job with all of NOVA's prototypes. The people and amounts are made up."""
import sys
import tempfile
from pathlib import Path

import nova_learning as learning
import nova_office as office
import nova_proof as proof
import nova_time_machine as machine
from docx import Document

with tempfile.TemporaryDirectory() as temp:
    root, private = Path(temp) / "Opisina", Path(temp) / "nova"
    root.mkdir()
    (root / "clients.csv").write_text("Name,Amount\nAna Cruz,1500\nBen Santos,900\n", encoding="utf-8")
    template = Document()
    template.add_paragraph("Mahal na {{Name}}, ang balanse mo ay PHP {{Amount}}.")
    template.save(root / "template.docx")

    check = [sys.executable, "-m", "nova_office", "verify", "letters/Ana Cruz.docx", "PHP 1500"]
    job = proof.start("Gumawa ng sulat para sa mga client", root, [
        {"id": "sulat ni Ana", "type": "command", "argv": check},
        {"id": "sulat ni Ben", "type": "file_exists", "path": "letters/Ben Santos.docx"},
    ], private / "proof", expected_paths=["letters/*"])
    undo_point = machine.begin("Gumawa ng mga sulat", root, private / "time")

    made = office.mail_merge(root / "template.docx", root / "clients.csv", root / "letters", "{{Name}}")
    print("Ginawa:", made["files"])

    machine.done(undo_point, private / "time")
    receipt = proof.finish(job, private / "proof", allowed_commands=[check])
    print("NOVA:", proof.say(receipt))
    nova = learning.Learning(private / "lessons.json")
    nova.learn("Mag-preview muna bago gumawa ng maraming sulat", ["office", "letters"], receipt)
    print("NOVA:", learning.say_day(nova.day()))
    print("IKAW: NOVA, ibalik mo.")
    print("NOVA:", machine.say(machine.undo(undo_point, private / "time")))
    print("Natira:", sorted(p.name for p in root.rglob("*")))
