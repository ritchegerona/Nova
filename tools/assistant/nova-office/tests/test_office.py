import json
import os
import subprocess
import sys
import tempfile
import unittest
from datetime import date
from pathlib import Path
from unittest import mock

from docx import Document
from openpyxl import Workbook, load_workbook
from pptx import Presentation

from nova_office import (OfficeError, apply_moves, combine, compare, mail_merge, overview,
                         plan_moves, read, search)


class OfficeTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def text(self, name, content, encoding="utf-8"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding=encoding)
        return path

    def sheet(self, name, rows):
        book = Workbook()
        for row in rows:
            book.active.append(row)
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        book.save(path)
        return path

    def letter(self, name="template.docx"):
        document = Document()
        document.sections[0].header.paragraphs[0].text = "Para kay {{Name}}"
        paragraph = document.add_paragraph("Mahal na ")
        for piece in ("{{", "Na", "me }}"):  # Word often splits a field like this
            paragraph.add_run(piece).bold = True
        paragraph.add_run(", utang mo ay {{Amount}} hanggang {{Due}}.")
        document.add_table(1, 1).cell(0, 0).text = "{{Amount}}"
        document.save(self.root / name)
        return self.root / name

    def test_reads_every_kind(self):
        self.letter()
        slides = Presentation()
        slide = slides.slides.add_slide(slides.slide_layouts[1])
        slide.shapes.title.text = "Plano"
        slide.notes_slide.notes_text_frame.text = "sikretong nota"
        slides.save(self.root / "s.pptx")
        self.assertIn("sikretong nota", read(self.root / "s.pptx")["parts"][0]["text"])
        self.assertIn("Mahal na", read(self.root / "template.docx")["parts"][0]["text"])
        table = read(self.sheet("x.xlsx", [[None, None], ["A", "A"], [1, None], [None, None]]))["tables"][0]
        self.assertEqual((table["columns"], table["rows"]), (["A", "A (2)"], [[1, None]]))
        for encoding in ("utf-8-sig", "cp1252"):
            path = self.text("p.csv", "Name;Age\nNiño;5\n", encoding)
            self.assertEqual(read(path)["tables"][0]["rows"], [["Niño", "5"]])
        subprocess.run(["soffice", "--headless", "--convert-to", "pdf", "--outdir", str(self.root),
                        str(self.root / "template.docx")], check=True, capture_output=True)
        self.assertEqual(read(self.root / "template.pdf")["parts"][0]["place"], "page 1")

    def test_damaged_and_unknown_files(self):
        for name in ("bad.docx", "bad.xlsx", "bad.pptx", "bad.pdf", "odd.xyz"):
            with self.subTest(name=name), self.assertRaises(OfficeError):
                read(self.text(name, "not really"))

    def test_search_across_folders(self):
        self.sheet("a/sales.xlsx", [["Client", "Total"], ["Santos Trading", 900]])
        self.text("b/notes.md", "wala\nTawagan si Santos bukas\n")
        self.text("b/.git/hidden.md", "Santos")
        self.text("b/bad.pdf", "broken")
        found = search([self.root / "a", self.root / "b"], "santos")
        self.assertEqual([(Path(h["file"]).name, h["where"][0]["place"]) for h in found["hits"]],
                         [("sales.xlsx", "sheet Sheet, data row 1"), ("notes.md", "line 2")])
        self.assertEqual(len(found["could_not_read"]), 1)
        self.assertEqual(search([self.root], "santos 900")["total"], 1)
        self.assertFalse(found["incomplete"])
        self.assertTrue(search([self.root], "santos", seconds=-1)["incomplete"])

    def test_combine(self):
        one = self.text("jan.csv", "Item,Qty\n=1+1,2\n")
        two = self.text("feb.csv", "Item,Price\nPen,5\n")
        out = self.root / "all.xlsx"
        result = combine([one, two], out)
        self.assertEqual(result["columns_not_in_every_file"], ["Qty", "Price"])
        sheet = load_workbook(out).active
        self.assertEqual([[c.value for c in r] for r in sheet.iter_rows()],
                         [["Source file", "Item", "Qty", "Price"], ["jan.csv", "=1+1", "2", None],
                          ["feb.csv", "Pen", None, "5"]])
        self.assertEqual(sheet["B2"].data_type, "s")
        with self.assertRaises(FileExistsError):
            combine([one, two], out)

    def test_formula_without_result_is_not_silently_blank(self):
        path = self.sheet("f.xlsx", [["Total"], ["=1+1"]])
        self.assertEqual(read(path)["tables"][0]["formulas_without_result"], 1)
        with self.assertRaises(OfficeError):
            combine([path, path], self.root / "out.xlsx")

    def test_compare(self):
        old = self.sheet("old.xlsx", [["ID", "Name", "Qty"], [1, "Pen", 5], [2, "Ink", 3]])
        new = self.text("new.csv", "ID,Name,Qty,Note\n1,Pen,5.0,\n3,Pad,1,\n")
        result = compare(old, new, "ID")
        self.assertEqual((result["added"], result["removed"], result["changed"], result["new_columns"]),
                         (["3"], ["2"], [], ["Note"]))
        new = self.text("new.csv", "ID,Name,Qty\n1,Pen,8\n2,Ink,3\n")
        self.assertEqual(compare(old, new, "ID")["changed"],
                         [{"key": "1", "column": "Qty", "old": 5, "new": "8"}])
        for text in ("ID\n1\n1\n", "Other\n1\n"):
            with self.assertRaises(OfficeError):
                compare(old, self.text("new.csv", text), "ID")

    def test_mail_merge(self):
        table = self.sheet("people.xlsx", [["Name", "Amount", "Due"], ["Ana/Cruz", 1500, date(2027, 1, 5)],
                                           ["Ben", 200.0, None]])
        out = self.root / "letters"
        plan = mail_merge(self.letter(), table, out, "Letter {{Name}}", preview=True)
        self.assertEqual(plan["files"], ["Letter Ana-Cruz.docx", "Letter Ben.docx"])
        self.assertEqual(plan["blank_fields"], ["row 2: Due"])
        self.assertFalse(out.exists())
        mail_merge(self.root / "template.docx", table, out, "Letter {{Name}}")
        letter = Document(out / "Letter Ana-Cruz.docx")
        self.assertEqual(letter.paragraphs[0].text,
                         "Mahal na Ana/Cruz, utang mo ay 1500 hanggang January 5, 2027.")
        self.assertTrue(letter.paragraphs[0].runs[1].bold)
        self.assertEqual(letter.sections[0].header.paragraphs[0].text, "Para kay Ana/Cruz")
        self.assertEqual(letter.tables[0].cell(0, 0).text, "1500")
        for pattern in ("Letter", "{{Nope}}", "Letter {{Name}}"):  # same name, no column, exists
            with self.subTest(pattern=pattern), self.assertRaises(OfficeError):
                mail_merge(self.root / "template.docx", table, out, pattern)

    def test_overview(self):
        self.text("live/a.txt", "same")
        old = self.text("old/b.txt", "same")
        os.utime(old, (1000, 1000))
        (self.root / "empty").mkdir()
        result = overview([self.root / n for n in ("live", "old", "empty")])
        self.assertEqual([p["stalled"] for p in result["projects"]], [False, True, False])
        self.assertEqual(len(result["duplicates"]), 1)

    def test_tidy_folder(self):
        for name in ("a.pdf", "b.xlsx", "c.weird", "sub/keep.pdf", "Documents/a.pdf"):
            self.text(name, name)
        plan = plan_moves(self.root)
        self.assertEqual({m["from"]: m["to"] for m in plan["moves"]},
                         {"a.pdf": "Documents/a (2).pdf", "b.xlsx": "Spreadsheets/b.xlsx",
                          "c.weird": "Other/c.weird"})
        real, calls = Path.rename, []

        def flaky(self, target):
            calls.append(target)
            if len(calls) == 2:
                raise OSError("in use")
            return real(self, target)
        with mock.patch.object(Path, "rename", flaky), self.assertRaises(OfficeError):
            apply_moves(plan)
        self.assertTrue((self.root / "a.pdf").exists())
        self.assertEqual(apply_moves(plan)["moved"], 3)
        self.assertEqual((self.root / "Documents/a (2).pdf").read_text(), "a.pdf")
        with self.assertRaises(OfficeError):
            apply_moves(plan)
        with self.assertRaises(OfficeError):
            apply_moves({"folder": str(self.root), "moves": [{"from": "sub/keep.pdf", "to": "../x"}]})

    def test_command_line(self):
        path = self.text("a.txt", "Año ✓")
        run = lambda *a, **k: subprocess.run([sys.executable, "-m", "nova_office", *a],
                                             capture_output=True, **k)
        done = run("search", input=json.dumps({"folders": [str(self.root)], "query": "año"}).encode())
        self.assertEqual(json.loads(done.stdout)["result"]["total"], 1)
        self.assertEqual(run("verify", str(path), "AÑO").returncode, 0)
        self.assertEqual(run("verify", str(path), "wala").returncode, 1)
        self.assertEqual(run("read", input=b'{"path": "nope.txt"}').returncode, 2)


if __name__ == "__main__":
    unittest.main()
