"""novaoffice: reusable helpers for documents, reports, images and files.

Modules (import only what you need; each pulls its own third-party library
lazily, so `files` works with the standard library alone):

- documents: Markdown subset -> DOCX / PDF / PPTX, tables -> XLSX, `convert()`
- reports:   `Report` builder saved as .md, .docx, .pdf or .pptx
- images:    enhance, resize, convert, compress (Pillow; strips metadata)
- files:     safe names, unique paths, atomic writes, `format_file()`

CLI: python3 tools/custom/office/office.py --help
"""

__version__ = "1.0.0"
