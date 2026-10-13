"""Fill a Word template once for every row of a table. {{Name}} becomes the row's Name."""
import re
from datetime import date, datetime
from pathlib import Path

from .errors import OfficeError
from .files import save_new
from .tables import first_table

FIELD = re.compile(r"\{\{\s*([^{}]+?)\s*\}\}")
BAD_IN_NAMES = re.compile(r'[<>:"/\\|?*\x00-\x1f]')
RESERVED = re.compile(r"(?i)^(con|prn|aux|nul|com\d|lpt\d)(\.|$)")


def _show(value):
    if value is None:
        return ""
    if isinstance(value, (date, datetime)):
        return f"{value:%B} {value.day}, {value.year}"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return str(value)


def _paragraphs(container):
    yield from container.paragraphs
    for table in container.tables:
        seen = set()
        for row in table.rows:
            for cell in row.cells:
                if cell._tc not in seen:  # merged cells appear more than once
                    seen.add(cell._tc)
                    yield from _paragraphs(cell)


def _all_paragraphs(document):
    yield from _paragraphs(document)
    for section in document.sections:
        for part in (section.header, section.footer):
            if not part.is_linked_to_previous:
                yield from _paragraphs(part)


def _fill(paragraph, values):
    """Replace fields but keep the formatting, even if Word split a field into pieces."""
    runs = paragraph.runs
    for match in reversed(list(FIELD.finditer("".join(r.text for r in runs)))):
        position, first = 0, True
        for run in runs:
            start, end = position, position + len(run.text)
            position = end
            low, high = max(match.start(), start), min(match.end(), end)
            if low < high:
                text = run.text
                run.text = text[:low - start] + (values[match.group(1)] if first else "") \
                    + text[high - start:]
                first = False


def _file_name(pattern, values):
    name = FIELD.sub(lambda m: values[m.group(1)], pattern)
    name = BAD_IN_NAMES.sub("-", name).strip(" .")[:120] or "letter"
    return ("_" if RESERVED.match(name) else "") + name + ".docx"


def mail_merge(template, table, output_folder, name_pattern, preview=False):
    """Make one letter per row. With preview=True, nothing is written. Nothing is ever sent."""
    from docx import Document
    if Path(template).suffix.lower() != ".docx" or not Path(template).is_file():
        raise OfficeError("The template must be a .docx file")
    data = first_table(table)
    document = Document(str(template))
    needed = {m for p in _all_paragraphs(document) for m in FIELD.findall(p.text)}
    if not needed:
        raise OfficeError("The template has no {{fields}}")
    unknown = (needed | set(FIELD.findall(name_pattern))) - set(data["columns"])
    if unknown:
        raise OfficeError(f"The table has no column for: {', '.join(sorted(unknown))}")

    jobs, blanks = [], []
    for number, row in enumerate(data["rows"], 1):
        values = {c: _show(v) for c, v in zip(data["columns"], row)}
        jobs.append((_file_name(name_pattern, values), values))
        blanks += [f"row {number}: {field}" for field in sorted(needed) if not values[field].strip()]
    names = [name.casefold() for name, _ in jobs]
    if len(set(names)) < len(names):
        raise OfficeError("Some letters would get the same file name; add a unique field to it")
    existing = [name for name, _ in jobs if (Path(output_folder) / name).exists()]
    if existing:
        raise OfficeError(f"These files already exist: {', '.join(existing[:5])}")

    if not preview:
        for name, values in jobs:
            letter = Document(str(template))
            for paragraph in _all_paragraphs(letter):
                _fill(paragraph, values)
                if FIELD.search(paragraph.text):
                    raise OfficeError("A field is inside a link or text box, which I can't fill")
            save_new(Path(output_folder) / name, letter.save)
    return {"files": [name for name, _ in jobs], "blank_fields": blanks, "written": not preview}
