# tools/

Standalone helper tools used alongside NOVA. They are not part of the Rust crate
or its tool catalog; the agent runs them with `run_command`, or you run them
directly. `tools/assistant/` holds the assistant prototypes and `tools/custom/`
the scripts below.

## Categories

### reporting/
| Tool | Origin | Purpose |
|------|--------|---------|
| `generate_report.py` | built here | Render a Markdown report to PDF/DOCX (scenario-specific; hardcoded paths, adjust before use). |

### office/
| Tool | Origin | Purpose |
|------|--------|---------|
| `office.py` | built here | CLI over the `novaoffice` library (below). |
| `novaoffice/` | built here | Importable package: `documents`, `reports`, `images`, `files`. |
| `test_novaoffice.py` | built here | `python3 -m unittest discover -s tools/custom/office` |

```bash
python3 tools/custom/office/office.py convert notes.md notes.pdf --title "Notes"   # also .docx, .pptx
python3 tools/custom/office/office.py convert data.csv data.xlsx                   # bold frozen header, numbers as numbers
python3 tools/custom/office/office.py image enhance scan.jpg --denoise             # -> scan-enhanced.jpg
python3 tools/custom/office/office.py image compress photo.jpg --max-side 1600     # -> photo-small.jpg
python3 tools/custom/office/office.py format data.json README.md [--check]
```

```python
import sys; sys.path.insert(0, "tools/custom/office")
from novaoffice.reports import Report
r = Report("Monthly sales", author="NOVA")
r.heading("Summary").text("Sales rose **12%**.")
r.table([{"Region": "North", "Total": 1250.5}])
r.save("sales.pdf")            # or .docx, .pptx, .md
```

- Markdown subset: headings, paragraphs, `-`/`1.` lists, pipe tables, code fences,
  `![caption](image)`, `---`; inline `**bold**`, `*italic*`, `` `code` ``.
  No nested lists or links.
- PDFs use the built-in fonts, which cover Latin-1 only (no emoji or CJK).
- Saved images carry no metadata (EXIF/GPS stripped); EXIF rotation is applied.
- `format` handles JSON, CSV, Markdown and plain text; Python goes through
  `ruff format` when it is installed. Other types are left alone.
- Needs python-docx, python-pptx, openpyxl, Pillow and reportlab
  (`pip install -r tools/custom/requirements.txt`); `files` is stdlib only.

## Assistant prototypes (tools/assistant/)

Python prototypes (office, phone, repair history, backup, Project Radar, daily
brief, permissions, time machine, proof mode, device doctor, bootable USB,
learning, care). Each folder has its own README.

`tools/assistant/connect.py` connects `nova-tools` to NOVA as external TOML
tools: 16 marked safe and 3 that ask first (see the lists in the script). It has
not been run on the installed app, so none of them is active there.
