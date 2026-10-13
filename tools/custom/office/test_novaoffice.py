"""Tests: python3 -m unittest discover -s tools/custom/office"""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from novaoffice import documents, files, images
from novaoffice.reports import Report

MD = """# Title

Intro with **bold**, *italic* and `code`.

- one
- two

1. first
2. second

| Name | Qty |
|------|----:|
| Apple | 3 |

```
print("hi")
```

![Logo](logo.png)

---
"""


class Base(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name)
        from PIL import Image

        Image.new("RGBA", (400, 200), (40, 90, 200, 128)).save(self.dir / "logo.png")

    def tearDown(self):
        self._tmp.cleanup()


class Documents(Base):
    def test_parse_every_block(self):
        blocks = documents.parse_markdown(MD, base=self.dir)
        self.assertEqual(
            [b[0] for b in blocks], ["h", "p", "ul", "ol", "table", "code", "img", "hr"]
        )
        self.assertEqual(blocks[4][1], [["Name", "Qty"], ["Apple", "3"]])
        self.assertEqual(blocks[6][1], self.dir / "logo.png")
        self.assertEqual(
            documents.inline_runs("a **b** *c* `d`"),
            [("a ", ""), ("b", "b"), (" ", ""), ("c", "i"), (" ", ""), ("d", "code")],
        )

    def test_convert_to_each_format(self):
        src = self.dir / "in.md"
        src.write_text(MD)
        from docx import Document
        from pptx import Presentation

        doc = Document(documents.convert(src, self.dir / "out/a.docx", title="T"))
        self.assertIn("Title", [p.text for p in doc.paragraphs])
        self.assertEqual(doc.tables[0].cell(1, 0).text, "Apple")
        self.assertTrue(
            documents.convert(src, self.dir / "a.pdf").read_bytes().startswith(b"%PDF")
        )
        prs = Presentation(documents.convert(src, self.dir / "a.pptx", title="T"))
        self.assertGreaterEqual(len(prs.slides), 4)  # title, section, table, image
        with self.assertRaises(ValueError):
            documents.convert(src, self.dir / "a.odt")

    def test_xlsx_numbers_and_header(self):
        from openpyxl import load_workbook

        csv_path = self.dir / "d.csv"
        csv_path.write_text("Item,Price\nTea,1.50\nRice,-20\n")
        ws = load_workbook(documents.convert(csv_path, self.dir / "d.xlsx")).active
        self.assertEqual((ws["B2"].value, ws["B3"].value), (1.5, -20))
        self.assertTrue(ws["A1"].font.bold)
        self.assertEqual(ws.freeze_panes, "A2")


class Reports(Base):
    def test_report_builder(self):
        r = Report("Sales", author="NOVA", date="Dec 1, 2026")
        r.heading("Summary").text("Up **12%**.").bullets(["a", "b"], numbered=True)
        r.table(
            [{"Region": "North", "Total": 1250.5}, {"Region": "South", "Total": 980}]
        )
        r.image(self.dir / "logo.png", "Logo")
        md = r.to_markdown()
        self.assertIn("| North | 1,250.50 |", md)
        self.assertIn("*NOVA · Dec 1, 2026*", md)
        for ext in ("md", "docx", "pdf", "pptx"):
            self.assertGreater(r.save(self.dir / f"r.{ext}").stat().st_size, 0)


class Images(Base):
    def test_enhance_keeps_size_and_handles_alpha(self):
        from PIL import Image

        out = images.enhance(self.dir / "logo.png", self.dir / "e.jpg", denoise=True)
        with Image.open(out) as im:
            self.assertEqual((im.size, im.mode), ((400, 200), "RGB"))
        default = images.enhance(self.dir / "logo.png")
        self.assertEqual(default.name, "logo-enhanced.png")
        with Image.open(default) as im:
            self.assertEqual(im.mode, "RGBA")

    def test_resize_and_compress(self):
        from PIL import Image

        with Image.open(
            images.resize(self.dir / "logo.png", self.dir / "r.png", width=100)
        ) as im:
            self.assertEqual(im.size, (100, 50))
        with Image.open(images.compress(self.dir / "logo.png", max_side=50)) as im:
            self.assertEqual(im.size, (50, 25))
        with self.assertRaises(ValueError):
            images.resize(self.dir / "logo.png", self.dir / "x.png")


class Files(Base):
    def test_safe_filename(self):
        self.assertEqual(
            files.safe_filename("Q3: Sales/Final?.pdf"), "Q3- Sales-Final-.pdf"
        )
        self.assertEqual(files.safe_filename("CON.txt"), "_CON.txt")
        self.assertEqual(files.safe_filename("  ..  "), "file")
        self.assertLessEqual(len(files.safe_filename("x" * 300 + ".docx")), 120)

    def test_unique_path_and_atomic_write(self):
        p = files.write_atomic(self.dir / "sub/a.txt", "x")
        self.assertEqual(files.unique_path(p).name, "a (2).txt")
        self.assertEqual(files.unique_path(self.dir / "new.txt").name, "new.txt")

    def test_format_file(self):
        j = self.dir / "a.json"
        j.write_text('{"b":1,"a":[1,2]}')
        self.assertTrue(files.format_file(j, check=True))
        self.assertEqual(
            j.read_text(), '{"b":1,"a":[1,2]}'
        )  # check mode writes nothing
        self.assertTrue(files.format_file(j))
        self.assertEqual(json.loads(j.read_text()), {"b": 1, "a": [1, 2]})
        self.assertFalse(files.format_file(j))
        c = self.dir / "a.csv"
        c.write_text(" x , y \r\n1,2\r\n,\r\n")
        files.format_file(c)
        self.assertEqual(c.read_text(), "x,y\n1,2\n")
        m = self.dir / "a.md"
        m.write_text("line  \r\nnext\t\n\n\n\n\nend")
        files.format_file(m)
        self.assertEqual(m.read_text(), "line  \nnext\n\n\nend\n")
        b = self.dir / "a.bin"
        b.write_bytes(b"\x00\xff")
        self.assertFalse(files.format_file(b))


if __name__ == "__main__":
    unittest.main()
