"""Draw packaging/windows/side.bmp, the picture on the last page of the installer.

    python scripts/make-installer-art.py

The app icon on the dark background of the app. Three times the size that Windows shows
at 100%, so it stays sharp on dense screens. Needs Pillow.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SIZE = (164 * 3, 314 * 3)
BACKGROUND = (24, 28, 28)

icon = Image.open(ROOT / "build" / "icon.png").convert("RGBA")
# The shadow of the icon is meant for light backgrounds.
icon.putalpha(icon.getchannel("A").point(lambda a: 0 if a < 200 else a))
side = 210
icon = icon.resize((side, side), Image.LANCZOS)

art = Image.new("RGB", SIZE, BACKGROUND)
art.paste(icon, ((SIZE[0] - side) // 2, 150), icon)
# NSIS reads plain BMP only. Few colors, so it compresses to almost nothing in the installer.
art.quantize(128).save(ROOT / "packaging" / "windows" / "side.bmp")
