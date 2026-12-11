"""Builds the app icon from the supplied YETI mascot (SPEC.md 12.4): the
mascot, unchanged, centered on a Dark Prussian Blue (#164664) rounded tile.
The mascot is only scaled (aspect ratio kept), never redrawn or recolored.

    python3 scripts/make-icon.py
    pnpm tauri icon src-tauri/icons/source.png -o src-tauri/icons
"""
from PIL import Image, ImageDraw

SIZE = 1024
TILE = 824  # macOS-style inset so the icon sits well beside other apps
RADIUS = 186
PRUSSIAN = (0x16, 0x46, 0x64, 255)

mascot = Image.open("assets/brand/yeti-mascot.png").convert("RGBA")
canvas = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
mask = Image.new("L", (SIZE, SIZE), 0)
off = (SIZE - TILE) // 2
ImageDraw.Draw(mask).rounded_rectangle([off, off, off + TILE, off + TILE], radius=RADIUS, fill=255)
canvas.paste(Image.new("RGBA", (SIZE, SIZE), PRUSSIAN), (0, 0), mask)

target = int(TILE * 0.72)
scale = target / max(mascot.size)
mascot = mascot.resize((round(mascot.width * scale), round(mascot.height * scale)), Image.LANCZOS)
x = (SIZE - mascot.width) // 2
y = (SIZE - mascot.height) // 2 + int(TILE * 0.02)
canvas.alpha_composite(mascot, (x, y))
canvas.save("src-tauri/icons/source.png")
print("wrote src-tauri/icons/source.png")
