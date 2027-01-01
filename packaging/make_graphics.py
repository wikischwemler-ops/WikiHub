"""Draws the program icon. Run in the repo folder: python packaging/make_graphics.py"""
from pathlib import Path

from PIL import Image, ImageDraw

P = Path(__file__).resolve().parent
TOP, BOTTOM = (33, 36, 43), (16, 18, 22)
TEAL, BLUE, AMBER, GREY = (32, 201, 172), (90, 160, 255), (240, 170, 60), (139, 152, 165)


def icon(px):
    s = 1024
    ground = Image.new("RGBA", (s, s))
    d = ImageDraw.Draw(ground)
    for y in range(s):
        t = y / (s - 1)
        d.line([(0, y), (s, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)) + (255,))
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([24, 24, s - 24, s - 24], radius=200, fill=255)
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    img.paste(ground, (0, 0), mask)
    d = ImageDraw.Draw(img)
    # Four programs in one place; the last one is just arriving.
    for x, y, c in [(214, 214, TEAL), (534, 214, BLUE), (214, 534, AMBER)]:
        d.rounded_rectangle([x, y, x + 276, y + 276], radius=64, fill=c)
    d.rounded_rectangle([534, 534, 810, 810], radius=64, outline=GREY, width=30)
    d.line([(672, 596), (672, 738)], fill=(230, 237, 243), width=38)
    d.line([(606, 680), (672, 746), (738, 680)], fill=(230, 237, 243), width=38, joint="curve")
    return img.resize((px, px), Image.LANCZOS)


icon(256).save(P / "wikihub.png")
icon(256).save(P / "wikihub.ico", sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
