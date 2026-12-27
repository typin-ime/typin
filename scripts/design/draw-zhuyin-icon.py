"""畫出工作列的「ㄅ」：深色工作列用白線，淺色用深色線，都不加外框。

    python scripts/design/draw-zhuyin-icon.py

寫到 crates/options/icons。需要 Pillow 與 Windows 內建的微軟正黑體。
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ICONS = Path(__file__).resolve().parents[2] / "crates" / "options" / "icons"
FONT = r"C:\Windows\Fonts\msjhbd.ttc"
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
# 和工作列上「中」「英」指示器的顏色相同（crates/tsf/src/indicator.rs）。
COLORS = {"zhuyin-dark": (255, 255, 255), "zhuyin-light": (27, 27, 27)}
# 先畫大再縮小，邊緣才平滑。
SCALE = 8


def glyph(size: int, color: tuple[int, int, int]) -> Image.Image:
    side = size * SCALE
    big = Image.new("L", (side * 2, side * 2))
    ImageDraw.Draw(big).text((side // 2, side // 4), "ㄅ", font=ImageFont.truetype(FONT, side, index=1), fill=255)
    big = big.crop(big.getbbox())
    ratio = side * 0.86 / max(big.size)
    big = big.resize((round(big.width * ratio), round(big.height * ratio)), Image.LANCZOS)
    mask = Image.new("L", (side, side))
    mask.paste(big, ((side - big.width) // 2, (side - big.height) // 2))
    icon = Image.new("RGBA", (size, size), color + (0,))
    icon.putalpha(mask.resize((size, size), Image.BOX))
    return icon


for name, color in COLORS.items():
    *small, largest = [glyph(size, color) for size in SIZES]
    largest.save(ICONS / f"{name}.ico", sizes=[(size, size) for size in SIZES], append_images=small)
