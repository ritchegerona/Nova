#!/usr/bin/env python3
"""CLI for the novaoffice library: documents, reports, images, file formatting.

    python3 tools/custom/office/office.py convert notes.md notes.pdf --title "Notes"
    python3 tools/custom/office/office.py convert data.csv data.xlsx
    python3 tools/custom/office/office.py image enhance scan.jpg --denoise
    python3 tools/custom/office/office.py format data.json README.md

From Python: sys.path.insert(0, "<repo>/tools/custom/office"); import novaoffice.
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from novaoffice.__main__ import main

sys.exit(main())
