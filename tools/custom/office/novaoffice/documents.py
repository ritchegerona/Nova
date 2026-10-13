"""Documents from a small Markdown subset: DOCX, PDF and PPTX; tables to XLSX.

Everything goes through a list of blocks, plain tuples that callers (see
reports.py) can also build without Markdown:

    ("h", level, text)   ("p", text)        ("ul", [items])   ("ol", [items])
    ("table", rows)      first row is the header
    ("code", text)       ("img", path, caption)               ("hr",)

Inline markup inside text: **bold**, *italic*, `code`.
Not supported: nested lists, links, escaped pipes inside table cells.
"""

from __future__ import annotations

import csv
import html
import re
from pathlib import Path

_INLINE = re.compile(r"(\*\*[^*]+\*\*|`[^`]+`|\*[^*\s][^*]*\*)")
_NUMBER = re.compile(r"-?\d+(\.\d+)?")


def inline_runs(text: str) -> list[tuple[str, str]]:
    """Split text into (chunk, style) pairs; style is "", "b", "i" or "code"."""
    runs = []
    for part in _INLINE.split(text):
        if not part:
            continue
        if len(part) > 4 and part.startswith("**") and part.endswith("**"):
            runs.append((part[2:-2], "b"))
        elif len(part) > 2 and part.startswith("`") and part.endswith("`"):
            runs.append((part[1:-1], "code"))
        elif len(part) > 2 and part.startswith("*") and part.endswith("*"):
            runs.append((part[1:-1], "i"))
        else:
            runs.append((part, ""))
    return runs


def plain(text: str) -> str:
    """Text with the inline markers removed."""
    return "".join(chunk for chunk, _ in inline_runs(text))


def parse_markdown(md: str, base: str | Path | None = None) -> list[tuple]:
    """Parse Markdown into blocks. Image paths are resolved against `base`."""
    blocks: list[tuple] = []
    para: list[str] = []
    lines = md.replace("\r\n", "\n").split("\n")
    i = 0

    def flush() -> None:
        if para:
            blocks.append(("p", " ".join(para)))
            para.clear()

    while i < len(lines):
        s = lines[i].strip()
        if s.startswith("```"):
            flush()
            i += 1
            code = []
            while i < len(lines) and not lines[i].strip().startswith("```"):
                code.append(lines[i])
                i += 1
            blocks.append(("code", "\n".join(code)))
            i += 1
            continue
        m = re.match(r"(#{1,6})\s+(.*)", s)
        if m:
            flush()
            blocks.append(("h", len(m.group(1)), m.group(2).rstrip("#").strip()))
        elif re.fullmatch(r"-{3,}|\*{3,}|_{3,}", s):
            flush()
            blocks.append(("hr",))
        elif m := re.fullmatch(r"!\[([^\]]*)\]\(([^)]+)\)", s):
            flush()
            path = Path(m.group(2))
            if base is not None and not path.is_absolute():
                path = Path(base) / path
            blocks.append(("img", path, m.group(1)))
        elif s.startswith("|"):
            flush()
            rows = []
            while i < len(lines) and lines[i].strip().startswith("|"):
                cells = [c.strip() for c in lines[i].strip().strip("|").split("|")]
                if not all(
                    re.fullmatch(r":?-+:?", c) for c in cells
                ):  # skip the |---| line
                    rows.append(cells)
                i += 1
            blocks.append(("table", rows))
            continue
        elif re.match(r"([-*+]|\d+[.)])\s+", s):
            flush()
            kind = "ul" if s[0] in "-*+" else "ol"
            pat = r"[-*+]\s+(.*)" if kind == "ul" else r"\d+[.)]\s+(.*)"
            items = []
            while i < len(lines) and (m := re.match(pat, lines[i].strip())):
                items.append(m.group(1))
                i += 1
            blocks.append((kind, items))
            continue
        elif not s:
            flush()
        else:
            para.append(s)
        i += 1
    flush()
    return blocks


def _out(path: str | Path) -> Path:
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    return path


def _cell_value(v):
    """Numbers stay numbers in spreadsheets, even when they arrive as text."""
    if isinstance(v, str) and _NUMBER.fullmatch(v.strip()):
        return float(v) if "." in v else int(v)
    return v


# ---------- DOCX ----------


def _docx_runs(paragraph, text: str, bold: bool = False) -> None:
    from docx.shared import Pt

    for chunk, style in inline_runs(text):
        run = paragraph.add_run(chunk)
        run.bold = bold or style == "b"
        run.italic = style == "i"
        if style == "code":
            run.font.name = "Courier New"
            run.font.size = Pt(9)


def write_docx(blocks: list[tuple], path: str | Path, title: str | None = None) -> Path:
    from docx import Document
    from docx.shared import Inches, Pt

    path = _out(path)
    doc = Document()
    if title:
        doc.core_properties.title = title
        doc.add_heading(title, 0)
    for b in blocks:
        kind = b[0]
        if kind == "h":
            _docx_runs(doc.add_heading("", min(b[1], 9)), b[2])
        elif kind == "p":
            _docx_runs(doc.add_paragraph(), b[1])
        elif kind in ("ul", "ol"):
            style = "List Bullet" if kind == "ul" else "List Number"
            for item in b[1]:
                _docx_runs(doc.add_paragraph(style=style), item)
        elif kind == "table" and b[1]:
            rows = b[1]
            table = doc.add_table(rows=len(rows), cols=max(len(r) for r in rows))
            table.style = "Table Grid"
            for r, row in enumerate(rows):
                for c, value in enumerate(row):
                    _docx_runs(table.cell(r, c).paragraphs[0], str(value), bold=r == 0)
            doc.add_paragraph()
        elif kind == "code":
            run = doc.add_paragraph().add_run(b[1])
            run.font.name = "Courier New"
            run.font.size = Pt(9)
        elif kind == "img":
            from PIL import Image

            with Image.open(b[1]) as im:
                native = im.width / (im.info.get("dpi", (96, 96))[0] or 96)
            doc.add_picture(str(b[1]), width=Inches(min(6.0, native)))
            if b[2]:
                doc.add_paragraph(b[2], style="Caption")
        elif kind == "hr":
            doc.add_paragraph()
    doc.save(path)
    return path


# ---------- PDF ----------


def _markup(text: str) -> str:
    """Inline Markdown to reportlab's mini-HTML, escaped."""
    out = []
    for chunk, style in inline_runs(text):
        esc = html.escape(chunk, quote=False)
        out.append(
            {
                "b": f"<b>{esc}</b>",
                "i": f"<i>{esc}</i>",
                "code": f'<font face="Courier">{esc}</font>',
            }.get(style, esc)
        )
    return "".join(out)


def write_pdf(blocks: list[tuple], path: str | Path, title: str | None = None) -> Path:
    """A4 PDF with page numbers. Built-in fonts cover Latin-1 text only."""
    from reportlab.lib import colors
    from reportlab.lib.pagesizes import A4
    from reportlab.lib.styles import getSampleStyleSheet
    from reportlab.lib.units import cm
    from reportlab.lib.utils import ImageReader
    from reportlab.platypus import (
        HRFlowable,
        Image,
        ListFlowable,
        ListItem,
        Paragraph,
        Preformatted,
        SimpleDocTemplate,
        Spacer,
        Table,
        TableStyle,
    )

    path = _out(path)
    ss = getSampleStyleSheet()
    width = A4[0] - 4 * cm
    story = []
    if title:
        story.append(Paragraph(_markup(title), ss["Title"]))
    for b in blocks:
        kind = b[0]
        if kind == "h":
            story.append(Paragraph(_markup(b[2]), ss[f"Heading{min(b[1], 6)}"]))
        elif kind == "p":
            story.append(Paragraph(_markup(b[1]), ss["BodyText"]))
        elif kind in ("ul", "ol"):
            items = [ListItem(Paragraph(_markup(x), ss["BodyText"])) for x in b[1]]
            story += [
                ListFlowable(
                    items,
                    bulletType="bullet" if kind == "ul" else "1",
                    start=None if kind == "ul" else 1,
                ),
                Spacer(1, 6),
            ]
        elif kind == "table" and b[1]:
            cols = max(len(r) for r in b[1])
            data = [
                [Paragraph(_markup(str(c)), ss["BodyText"]) for c in row]
                + [""] * (cols - len(row))
                for row in b[1]
            ]
            table = Table(data, colWidths=[width / cols] * cols, repeatRows=1)
            table.setStyle(
                TableStyle(
                    [
                        ("GRID", (0, 0), (-1, -1), 0.5, colors.grey),
                        ("BACKGROUND", (0, 0), (-1, 0), colors.HexColor("#dde6f0")),
                        ("VALIGN", (0, 0), (-1, -1), "TOP"),
                    ]
                )
            )
            story += [table, Spacer(1, 8)]
        elif kind == "code":
            story.append(Preformatted(b[1], ss["Code"]))
        elif kind == "img":
            w, h = ImageReader(str(b[1])).getSize()
            scale = min(1.0, width / w)
            story.append(Image(str(b[1]), w * scale, h * scale))
            if b[2]:
                story.append(Paragraph(f"<i>{html.escape(b[2])}</i>", ss["BodyText"]))
        elif kind == "hr":
            story.append(HRFlowable(width="100%", color=colors.grey))

    def footer(canvas, doc):
        canvas.setFont("Helvetica", 8)
        canvas.drawRightString(A4[0] - 2 * cm, 1.2 * cm, f"Page {doc.page}")

    doc = SimpleDocTemplate(
        str(path),
        pagesize=A4,
        leftMargin=2 * cm,
        rightMargin=2 * cm,
        topMargin=2 * cm,
        bottomMargin=2 * cm,
        title=title or "",
    )
    doc.build(story, onFirstPage=footer, onLaterPages=footer)
    return path


# ---------- PPTX ----------


def _pptx_runs(paragraph, text: str) -> None:
    for chunk, style in inline_runs(text):
        run = paragraph.add_run()
        run.text = chunk
        run.font.bold = style == "b" or None
        run.font.italic = style == "i" or None


def write_pptx(blocks: list[tuple], path: str | Path, title: str | None = None) -> Path:
    """One slide per level-1/2 heading; tables and images get their own slide.

    Long sections are not split: keep each one to about 7 bullets.
    """
    from pptx import Presentation
    from pptx.util import Inches

    path = _out(path)
    prs = Presentation()
    if title:
        slide = prs.slides.add_slide(prs.slide_layouts[0])
        slide.shapes.title.text = title
        slide.placeholders[1].text = ""
    frame = None
    heading = title or ""

    def bullet_frame():
        nonlocal frame
        if frame is None:
            slide = prs.slides.add_slide(prs.slide_layouts[1])
            slide.shapes.title.text = plain(heading)
            frame = slide.placeholders[1].text_frame
            return frame, frame.paragraphs[0]
        return frame, frame.add_paragraph()

    for b in blocks:
        kind = b[0]
        if kind == "h" and b[1] <= 2:
            heading, frame = b[2], None
        elif kind in ("h", "p", "code"):
            _, p = bullet_frame()
            _pptx_runs(p, b[2] if kind == "h" else b[1])
        elif kind in ("ul", "ol"):
            for n, item in enumerate(b[1], 1):
                _, p = bullet_frame()
                _pptx_runs(p, item if kind == "ul" else f"{n}. {item}")
        elif kind == "table" and b[1]:
            slide = prs.slides.add_slide(prs.slide_layouts[5])
            slide.shapes.title.text = plain(heading)
            rows, cols = len(b[1]), max(len(r) for r in b[1])
            shape = slide.shapes.add_table(
                rows, cols, Inches(0.5), Inches(1.6), Inches(9), Inches(0.4) * rows
            )
            for r, row in enumerate(b[1]):
                for c, value in enumerate(row):
                    shape.table.cell(r, c).text = plain(str(value))
            frame = None
        elif kind == "img":
            slide = prs.slides.add_slide(prs.slide_layouts[5])
            slide.shapes.title.text = plain(b[2] or heading)
            pic = slide.shapes.add_picture(str(b[1]), Inches(0.5), Inches(1.5))
            scale = min(1.0, Inches(9) / pic.width, Inches(5.7) / pic.height)
            pic.width, pic.height = int(pic.width * scale), int(pic.height * scale)
            pic.left = int((prs.slide_width - pic.width) / 2)
            frame = None
    prs.save(path)
    return path


# ---------- XLSX ----------


def write_xlsx(sheets: dict[str, list[list]] | list[list], path: str | Path) -> Path:
    """Sheets as {name: rows}; the first row of each is a bold, frozen, filterable header."""
    from openpyxl import Workbook
    from openpyxl.styles import Font
    from openpyxl.utils import get_column_letter

    path = _out(path)
    if not isinstance(sheets, dict):
        sheets = {"Sheet1": sheets}
    wb = Workbook()
    wb.remove(wb.active)
    for name, rows in sheets.items():
        ws = wb.create_sheet(re.sub(r"[\[\]:*?/\\]", "-", str(name))[:31] or "Sheet")
        for r, row in enumerate(rows):
            ws.append([v if r == 0 else _cell_value(v) for v in row])
        if not rows:
            continue
        for cell in ws[1]:
            cell.font = Font(bold=True)
        ws.freeze_panes = "A2"
        ws.auto_filter.ref = ws.dimensions
        for c in range(1, ws.max_column + 1):
            longest = max(
                len(str(ws.cell(r, c).value or "")) for r in range(1, ws.max_row + 1)
            )
            ws.column_dimensions[get_column_letter(c)].width = min(60, longest + 2)
    wb.save(path)
    return path


WRITERS = {".docx": write_docx, ".pdf": write_pdf, ".pptx": write_pptx}


def convert(src: str | Path, dst: str | Path, title: str | None = None) -> Path:
    """Markdown (.md/.txt) or .csv into .docx, .pdf, .pptx; .csv also into .xlsx."""
    src, dst = Path(src), Path(dst)
    out = dst.suffix.lower()
    if src.suffix.lower() == ".csv":
        with open(src, newline="", encoding="utf-8-sig") as f:
            rows = list(csv.reader(f))
        if out == ".xlsx":
            return write_xlsx({src.stem: rows}, dst)
        blocks = [("table", rows)]
    else:
        blocks = parse_markdown(src.read_text(encoding="utf-8"), base=src.parent)
    if out not in WRITERS:
        raise ValueError(
            f"cannot write {out or 'files without an extension'}; use one of {sorted(WRITERS)}"
        )
    return WRITERS[out](blocks, dst, title)
