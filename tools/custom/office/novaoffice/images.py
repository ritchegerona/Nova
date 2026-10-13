"""Image helpers on Pillow. EXIF orientation is applied, and saved files carry
no metadata (location, camera), so they are safe to share.

The output format follows the destination's extension (.jpg, .png, .webp, ...).
"""

from __future__ import annotations

from pathlib import Path


def _open(src):
    from PIL import Image, ImageOps

    with Image.open(src) as im:
        im = ImageOps.exif_transpose(im)
        im.load()
    if im.mode not in ("RGB", "RGBA", "L"):
        im = im.convert(
            "RGBA" if "A" in im.getbands() or "transparency" in im.info else "RGB"
        )
    return im


def _save(im, dst, quality: int = 90) -> Path:
    from PIL import Image

    dst = Path(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    ext = dst.suffix.lower()
    if ext in (".jpg", ".jpeg") and im.mode == "RGBA":
        bg = Image.new("RGB", im.size, "white")
        bg.paste(im, mask=im.getchannel("A"))
        im = bg
    opts = {}
    if ext in (".jpg", ".jpeg"):
        opts = {"quality": quality, "optimize": True, "progressive": True}
    elif ext == ".webp":
        opts = {"quality": quality}
    elif ext == ".png":
        opts = {"optimize": True}
    im.save(dst, **opts)
    return dst


def _derived(src, tag: str) -> Path:
    src = Path(src)
    return src.with_name(f"{src.stem}-{tag}{src.suffix}")


def enhance(
    src,
    dst=None,
    *,
    autocontrast: bool = True,
    brightness: float = 1.0,
    contrast: float = 1.1,
    color: float = 1.05,
    sharpness: float = 1.4,
    denoise: bool = False,
    max_side: int | None = None,
    quality: int = 90,
) -> Path:
    """Clearer photo or scan: auto-levels, a little contrast, colour and sharpening.

    Factors are 1.0 for "unchanged". `denoise` applies a 3x3 median filter
    first (good for grainy scans, softens fine detail). Default output is
    "<name>-enhanced.<ext>" next to the source.
    """
    from PIL import Image, ImageEnhance, ImageFilter, ImageOps

    im = _open(src)
    alpha = im.getchannel("A") if im.mode == "RGBA" else None
    if alpha is not None:
        im = im.convert("RGB")
    if max_side:
        im.thumbnail((max_side, max_side), Image.LANCZOS)
        if alpha is not None:
            alpha = alpha.resize(im.size, Image.LANCZOS)
    if denoise:
        im = im.filter(ImageFilter.MedianFilter(3))
    if autocontrast:
        im = ImageOps.autocontrast(im, cutoff=0.5)
    for factor, enhancer in (
        (brightness, ImageEnhance.Brightness),
        (contrast, ImageEnhance.Contrast),
        (color if im.mode == "RGB" else 1.0, ImageEnhance.Color),
        (sharpness, ImageEnhance.Sharpness),
    ):
        if factor != 1.0:
            im = enhancer(im).enhance(factor)
    if alpha is not None:
        im.putalpha(alpha)
    return _save(im, dst or _derived(src, "enhanced"), quality)


def resize(
    src,
    dst,
    *,
    width: int | None = None,
    height: int | None = None,
    max_side: int | None = None,
) -> Path:
    """Resize keeping the aspect ratio unless both width and height are given."""
    from PIL import Image

    im = _open(src)
    w, h = im.size
    if max_side:
        im.thumbnail((max_side, max_side), Image.LANCZOS)
    elif width or height:
        size = (width or round(w * height / h), height or round(h * width / w))
        im = im.resize(size, Image.LANCZOS)
    else:
        raise ValueError("give width, height or max_side")
    return _save(im, dst)


def convert(src, dst, quality: int = 90) -> Path:
    """Change format, e.g. HEIC/PNG -> JPEG (transparency becomes white)."""
    return _save(_open(src), dst, quality)


def compress(src, dst=None, *, quality: int = 80, max_side: int | None = 2000) -> Path:
    """Smaller file for email or documents. Default output "<name>-small.<ext>"."""
    from PIL import Image

    im = _open(src)
    if max_side:
        im.thumbnail((max_side, max_side), Image.LANCZOS)
    return _save(im, dst or _derived(src, "small"), quality)
