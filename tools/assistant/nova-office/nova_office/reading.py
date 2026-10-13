"""Read any office file into the same shape.

read() returns {"parts": [{"place", "text"}], "tables": [{"place", "columns", "rows"}]}.
"place" says where it was found, such as "page 3" or "sheet Sales". A table also has
"formulas_without_result" if some of its formulas were never calculated.
"""
import csv
import io
from pathlib import Path

from .errors import OfficeError

MAX_BYTES = 50 * 1024 * 1024
TEXT_TYPES = {".txt", ".md", ".log", ".json"}
TYPES = TEXT_TYPES | {".csv", ".docx", ".xlsx", ".pptx", ".pdf"}


def _blank(value):
    return value is None or (isinstance(value, str) and not value.strip())


def _table(place, rows):
    """The first row with content is the header."""
    rows = [list(r) for r in rows if not all(_blank(v) for v in r)]
    if not rows:
        return None
    header, columns = rows[0], []
    while header and _blank(header[-1]):
        header.pop()
    taken, counts = set(), {}  # so thousands of columns with one name stay fast
    for number, name in enumerate(header, 1):
        name = base = f"Column {number}" if _blank(name) else str(name).strip()
        while name in taken:
            counts[base] = counts.get(base, 1) + 1
            name = f"{base} ({counts[base]})"
        taken.add(name)
        columns.append(name)
    body = [(r + [None] * len(columns))[:len(columns)] for r in rows[1:]]
    return {"place": place, "columns": columns, "rows": body}


def _decode(path):
    data = path.read_bytes()
    for encoding in ("utf-8-sig", "cp1252"):
        try:
            return data.decode(encoding)
        except UnicodeDecodeError:
            pass
    raise OfficeError(f"{path.name} is not readable text")


def _csv(path):
    text = _decode(path)
    try:
        dialect = csv.Sniffer().sniff(text[:5000], delimiters=",;\t|")
    except csv.Error:
        dialect = csv.excel
    return [], [_table("table", csv.reader(io.StringIO(text), dialect))]


def _docx(path):
    from docx import Document
    document = Document(str(path))
    parts = [{"place": f"paragraph {n}", "text": p.text}
             for n, p in enumerate(document.paragraphs, 1) if p.text.strip()]
    tables = [_table(f"table {n}", [[c.text for c in row.cells] for row in table.rows])
              for n, table in enumerate(document.tables, 1)]
    return parts, tables


def _xlsx(path):
    from openpyxl import load_workbook
    # Excel saves each formula with its last result. Other programs may leave the result out,
    # and then the cell looks empty, so count those instead of silently losing them.
    results = load_workbook(str(path), read_only=True, data_only=True)
    formulas = load_workbook(str(path), read_only=True)
    try:
        tables = []
        for sheet, source in zip(results.worksheets, formulas.worksheets):
            rows = list(sheet.iter_rows(values_only=True))
            table = _table(f"sheet {sheet.title}", rows)
            missing = sum(value is None and cell.data_type == "f"
                          for row, cells in zip(rows, source.iter_rows())
                          for value, cell in zip(row, cells))
            if missing:
                table = table or {"place": f"sheet {sheet.title}", "columns": [], "rows": []}
                table["formulas_without_result"] = missing
            tables.append(table)
        return [], tables
    finally:
        results.close()
        formulas.close()


def _pptx(path):
    from pptx import Presentation
    parts, tables = [], []
    for number, slide in enumerate(Presentation(str(path)).slides, 1):
        texts = [s.text_frame.text for s in slide.shapes if s.has_text_frame]
        if slide.has_notes_slide and slide.notes_slide.notes_text_frame:
            texts.append(slide.notes_slide.notes_text_frame.text)
        text = "\n".join(t for t in texts if t.strip())
        if text:
            parts.append({"place": f"slide {number}", "text": text})
        for shape in slide.shapes:
            if shape.has_table:
                tables.append(_table(f"slide {number}",
                                     [[c.text for c in row.cells] for row in shape.table.rows]))
    return parts, tables


def _pdf(path):
    from pypdf import PdfReader
    reader = PdfReader(str(path))
    if reader.is_encrypted and not reader.decrypt(""):
        raise OfficeError(f"{path.name} needs a password")
    parts = [{"place": f"page {n}", "text": page.extract_text() or ""}
             for n, page in enumerate(reader.pages, 1)]
    parts = [p for p in parts if p["text"].strip()]
    if not parts:
        raise OfficeError(f"{path.name} has no text; it is probably a scan")
    return parts, []


def read(path):
    path = Path(path)
    kind = path.suffix.lower()
    if kind not in TYPES:
        raise OfficeError(f"I can't read this kind of file: {path.name}")
    if not path.is_file():
        raise OfficeError(f"No such file: {path.name}")
    if path.stat().st_size > MAX_BYTES:
        raise OfficeError(f"{path.name} is too big to read")
    try:
        if kind in TEXT_TYPES:
            parts, tables = [{"place": f"line {n}", "text": line} for n, line
                             in enumerate(_decode(path).splitlines(), 1) if line.strip()], []
        else:
            parts, tables = {".csv": _csv, ".docx": _docx, ".xlsx": _xlsx,
                             ".pptx": _pptx, ".pdf": _pdf}[kind](path)
    except OfficeError:
        raise
    except Exception as error:  # the libraries raise many kinds of errors for damaged files
        raise OfficeError(f"{path.name} could not be opened: {error}") from error
    return {"parts": parts, "tables": [t for t in tables if t]}
