"""Draws the WiSAK icon: two overlapping WiFi channels on a dark tile.

Writes assets/wisak.ico (16-256 px) and assets/icon-256.png. Needed only when
the icon changes; the outputs are committed. Requires Pillow.

    python scripts/make-icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

# Colors from src/theme.rs.
TILE = (0x18, 0x1E, 0x28, 255)
BORDER = (0x26, 0x2E, 0x3B, 255)
MUTED = (0x8A, 0x94, 0xA6, 255)
BLUE = (0x4C, 0x9A, 0xFF)
ORANGE = (0xFB, 0x92, 0x3C)

SIZES = [16, 24, 32, 48, 64, 128, 256]
SUPERSAMPLE = 4


def channel(img, color, left, right, top, width):
    """One network as the channel graph draws it: a filled trapezoid."""
    s = img.width
    slope = 0.07
    points = [(left, 0.76), (left + slope, top), (right - slope, top), (right, 0.76)]
    points = [(x * s, y * s) for x, y in points]
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    d.polygon(points, fill=(*color, 110))
    d.line(points, fill=(*color, 255), width=round(width * s), joint="curve")
    return Image.alpha_composite(img, layer)


def draw(size):
    """The icon at `size` px. Small sizes use thicker lines and no border."""
    s = size * SUPERSAMPLE
    small = size < 32
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    border = 0 if small else max(1, s // 64)
    d.rounded_rectangle([0, 0, s - 1, s - 1], radius=s * 0.22, fill=TILE, outline=BORDER, width=border)
    line = 0.075 if small else 0.045
    img = channel(img, ORANGE, 0.40, 0.88, 0.44, line)
    img = channel(img, BLUE, 0.12, 0.62, 0.24, line)
    d = ImageDraw.Draw(img)
    d.line([(0.10 * s, 0.78 * s), (0.90 * s, 0.78 * s)], fill=MUTED, width=round(line * s))
    return img.resize((size, size), Image.LANCZOS)


def main():
    out = Path(__file__).resolve().parent.parent / "assets"
    out.mkdir(exist_ok=True)
    images = [draw(size) for size in SIZES]
    images[-1].save(out / "icon-256.png")
    sizes = [(s, s) for s in SIZES]
    images[-1].save(out / "wisak.ico", sizes=sizes, append_images=images[:-1])
    return images


if __name__ == "__main__":
    main()
