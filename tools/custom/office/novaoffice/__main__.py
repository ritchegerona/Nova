"""Command line for novaoffice. Run: python3 tools/custom/office/office.py --help"""

from __future__ import annotations

import argparse
import sys


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="office.py", description="Documents, reports, images and file formatting."
    )
    sub = ap.add_subparsers(dest="cmd", required=True)

    c = sub.add_parser(
        "convert", help="Markdown or CSV -> .docx/.pdf/.pptx (CSV also -> .xlsx)"
    )
    c.add_argument("src")
    c.add_argument("dst")
    c.add_argument("--title", help="title on the first page or slide")

    img = sub.add_parser("image", help="enhance, resize, convert or compress an image")
    isub = img.add_subparsers(dest="op", required=True)
    e = isub.add_parser("enhance", help="auto-levels, contrast, colour, sharpening")
    e.add_argument("src")
    e.add_argument("-o", "--out")
    e.add_argument("--max-side", type=int)
    e.add_argument("--denoise", action="store_true")
    e.add_argument("--no-autocontrast", action="store_true")
    e.add_argument("--contrast", type=float, default=1.1)
    e.add_argument("--sharpness", type=float, default=1.4)
    e.add_argument("--brightness", type=float, default=1.0)
    r = isub.add_parser("resize")
    r.add_argument("src")
    r.add_argument("dst")
    r.add_argument("--width", type=int)
    r.add_argument("--height", type=int)
    r.add_argument("--max-side", type=int)
    v = isub.add_parser("convert", help="change format by the destination's extension")
    v.add_argument("src")
    v.add_argument("dst")
    v.add_argument("--quality", type=int, default=90)
    s = isub.add_parser("compress", help="smaller file for sharing")
    s.add_argument("src")
    s.add_argument("-o", "--out")
    s.add_argument("--quality", type=int, default=80)
    s.add_argument("--max-side", type=int, default=2000)

    f = sub.add_parser(
        "format", help="tidy text files in place (JSON, CSV, Markdown, Python, ...)"
    )
    f.add_argument("files", nargs="+")
    f.add_argument(
        "--check",
        action="store_true",
        help="only report; exit 1 if any file would change",
    )

    a = ap.parse_args(argv)
    try:
        if a.cmd == "convert":
            from .documents import convert

            print(convert(a.src, a.dst, a.title))
        elif a.cmd == "image":
            from . import images

            if a.op == "enhance":
                out = images.enhance(
                    a.src,
                    a.out,
                    autocontrast=not a.no_autocontrast,
                    contrast=a.contrast,
                    sharpness=a.sharpness,
                    brightness=a.brightness,
                    denoise=a.denoise,
                    max_side=a.max_side,
                )
            elif a.op == "resize":
                out = images.resize(
                    a.src, a.dst, width=a.width, height=a.height, max_side=a.max_side
                )
            elif a.op == "convert":
                out = images.convert(a.src, a.dst, a.quality)
            else:
                out = images.compress(
                    a.src, a.out, quality=a.quality, max_side=a.max_side
                )
            print(out)
        else:
            from .files import format_file

            changed = [p for p in a.files if format_file(p, check=a.check)]
            for p in changed:
                print(("would format " if a.check else "formatted ") + p)
            if a.check and changed:
                return 1
    except (OSError, ValueError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
