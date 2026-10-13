"""Combine and compare spreadsheets."""
from collections import Counter
from pathlib import Path

from .errors import OfficeError
from .files import save_new
from .reading import read


def first_table(path):
    tables = read(path)["tables"]
    if not tables:
        raise OfficeError(f"There is no table in {Path(path).name}")
    if tables[0].get("formulas_without_result"):
        raise OfficeError(f"{Path(path).name} has formulas without results; "
                          "open it in Excel, save it, and try again")
    return tables[0]


def save_table(path, columns, rows):
    from openpyxl import Workbook
    from openpyxl.styles import Font, PatternFill
    from openpyxl.utils import get_column_letter
    if Path(path).suffix.lower() != ".xlsx":
        raise OfficeError("The new spreadsheet's name must end in .xlsx")
    book = Workbook()
    sheet = book.active
    for r, row in enumerate([columns] + rows, 1):
        for c, value in enumerate(row, 1):
            cell = sheet.cell(r, c, value)
            if isinstance(value, str):
                cell.data_type = "s"  # so text starting with "=" is never run as a formula
    for c, name in enumerate(columns, 1):
        cell = sheet.cell(1, c)
        cell.font, cell.fill = Font(bold=True), PatternFill("solid", fgColor="DDE6F0")
        longest = max([len(str(name))] + [len(str(r[c - 1])) for r in rows if r[c - 1] is not None])
        sheet.column_dimensions[get_column_letter(c)].width = min(max(longest + 2, 10), 50)
    sheet.freeze_panes = "A2"
    sheet.auto_filter.ref = sheet.dimensions
    save_new(path, book.save)


def combine(files, output):
    """Stack the first table of each file, with a column saying where each row came from."""
    if len(files) < 2:
        raise OfficeError("Combining needs at least two files")
    tables, names = [first_table(f) for f in files], [Path(f).name for f in files]
    if len(set(names)) < len(names):
        names = [f"{Path(f).parent.name}/{Path(f).name}" for f in files]
    columns = list(dict.fromkeys(c for t in tables for c in t["columns"]))
    source = "Source file"
    while source in columns:
        source += " "
    rows = []
    for name, table in zip(names, tables):
        for row in table["rows"]:
            values = dict(zip(table["columns"], row))
            rows.append([name] + [values.get(c) for c in columns])
    save_table(output, [source] + columns, rows)
    return {"output": str(output), "rows": len(rows),
            "rows_per_file": [[n, len(t["rows"])] for n, t in zip(names, tables)],
            "columns_not_in_every_file": [c for c in columns
                                          if not all(c in t["columns"] for t in tables)]}


def _same(old, new):
    """CSV gives text and Excel gives numbers, so 5, 5.0 and "5" count as equal."""
    if old == new or (old in (None, "") and new in (None, "")):
        return True
    try:
        return not isinstance(old, bool) and not isinstance(new, bool) \
            and float(old) == float(new)
    except (TypeError, ValueError):
        return str(old).strip() == str(new).strip()


def _by_key(path, key):
    table = first_table(path)
    if key not in table["columns"]:
        raise OfficeError(f"{Path(path).name} has no column named {key}")
    rows = [dict(zip(table["columns"], row)) for row in table["rows"]]
    keys = []
    for row in rows:
        value = row[key]
        keys.append(str(int(value) if isinstance(value, float) and value.is_integer()
                        else "" if value is None else value).strip())
    repeated = [k for k, n in Counter(keys).items() if n > 1]
    if repeated:
        raise OfficeError(f"{Path(path).name} repeats {key}: {', '.join(repeated[:5])}")
    return table["columns"], dict(zip(keys, rows))


def compare(old, new, key):
    """What changed between two versions of a table. key: the column that names each row."""
    old_columns, before = _by_key(old, key)
    new_columns, after = _by_key(new, key)
    shared = [c for c in old_columns if c in new_columns and c != key]
    changed = [{"key": k, "column": c, "old": before[k][c], "new": after[k][c]}
               for k in before if k in after for c in shared
               if not _same(before[k][c], after[k][c])]
    return {"added": [k for k in after if k not in before],
            "removed": [k for k in before if k not in after],
            "changed": changed,
            "new_columns": [c for c in new_columns if c not in old_columns],
            "missing_columns": [c for c in old_columns if c not in new_columns]}
