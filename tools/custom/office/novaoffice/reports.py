"""Build a report in code, then save it as .md, .docx, .pdf or .pptx.

from novaoffice.reports import Report
r = Report("Monthly sales", author="NOVA")
r.heading("Summary").text("Sales rose **12%**.")
r.table([{"Region": "North", "Total": 1250.5}, {"Region": "South", "Total": 980}])
r.bullets(["Restock item A", "Call supplier B"])
r.save("sales.pdf")
"""

from __future__ import annotations

import datetime as _dt
from pathlib import Path

from . import documents


def _fmt(v) -> str:
    if isinstance(v, bool) or v is None:
        return "" if v is None else str(v)
    if isinstance(v, int):
        return f"{v:,}"
    if isinstance(v, float):
        return f"{v:,.2f}"
    return str(v)


class Report:
    def __init__(
        self, title: str, subtitle: str = "", author: str = "", date: str | None = None
    ):
        self.title = title
        self.blocks: list[tuple] = []
        when = date if date is not None else _dt.date.today().strftime("%B %d, %Y")
        meta = " · ".join(x for x in (subtitle, author, when) if x)
        if meta:
            self.blocks.append(("p", f"*{meta}*"))

    def heading(self, text: str, level: int = 1) -> Report:
        self.blocks.append(("h", level, text))
        return self

    def text(self, text: str) -> Report:
        self.blocks.append(("p", text))
        return self

    def bullets(self, items, numbered: bool = False) -> Report:
        self.blocks.append(("ol" if numbered else "ul", [str(i) for i in items]))
        return self

    def table(self, rows, header: list[str] | None = None) -> Report:
        """Rows as lists (first row is the header unless `header` is given) or as dicts."""
        rows = list(rows)
        if rows and isinstance(rows[0], dict):
            header = header or list(rows[0])
            rows = [[r.get(k) for k in header] for r in rows]
        if header:
            rows = [header] + rows
        self.blocks.append(("table", [[_fmt(c) for c in row] for row in rows]))
        return self

    def image(self, path: str | Path, caption: str = "") -> Report:
        self.blocks.append(("img", Path(path), caption))
        return self

    def code(self, text: str) -> Report:
        self.blocks.append(("code", text))
        return self

    def markdown(self, md: str, base: str | Path | None = None) -> Report:
        self.blocks += documents.parse_markdown(md, base)
        return self

    def to_markdown(self) -> str:
        out = [f"# {self.title}"]
        for b in self.blocks:
            kind = b[0]
            if kind == "h":
                out.append(f"{'#' * min(b[1] + 1, 6)} {b[2]}")
            elif kind == "p":
                out.append(b[1])
            elif kind in ("ul", "ol"):
                out.append(
                    "\n".join(
                        f"{'-' if kind == 'ul' else f'{n}.'} {x}"
                        for n, x in enumerate(b[1], 1)
                    )
                )
            elif kind == "table" and b[1]:
                head, *body = b[1]
                lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
                lines += ["| " + " | ".join(row) + " |" for row in body]
                out.append("\n".join(lines))
            elif kind == "code":
                out.append(f"```\n{b[1]}\n```")
            elif kind == "img":
                out.append(f"![{b[2]}]({b[1]})")
            elif kind == "hr":
                out.append("---")
        return "\n\n".join(out) + "\n"

    def save(self, path: str | Path) -> Path:
        path = Path(path)
        suffix = path.suffix.lower()
        if suffix == ".md":
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(self.to_markdown(), encoding="utf-8")
            return path
        if suffix not in documents.WRITERS:
            raise ValueError(
                f"cannot save a report as {suffix or 'a file without an extension'}"
            )
        blocks = self.blocks  # slides break on level-1/2 headings
        if suffix != ".pptx":
            # Report headings sit one level under the title, as in to_markdown().
            blocks = [
                ("h", min(b[1] + 1, 6), b[2]) if b[0] == "h" else b for b in blocks
            ]
        return documents.WRITERS[suffix](blocks, path, self.title)
