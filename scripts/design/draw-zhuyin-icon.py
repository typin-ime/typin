"""畫出工作列的「ㄅ」：深色工作列用白線，淺色用深色線，都不加外框。

    python scripts/design/draw-zhuyin-icon.py

字形是自己畫的線條，不取自任何字型。寫到 crates/options/icons。需要 Pillow。
"""
from pathlib import Path

from PIL import Image, ImageDraw

ICONS = Path(__file__).resolve().parents[2] / "crates" / "options" / "icons"
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
# 和工作列上「中」「英」指示器的顏色相同（crates/tsf/src/indicator.rs）。
COLORS = {"zhuyin-dark": (255, 255, 255), "zhuyin-light": (27, 27, 27)}
# 先畫大再縮小，邊緣才平滑。
SCALE = 8


# 筆畫的中線與粗細，都是佔圖示邊長的比例。一筆畫完：撇、橫、往下、勾回來。
START, CORNER, TURN = (0.37, 0.115), (0.175, 0.385), (0.83, 0.385)
# 往下之後的彎是一條三次貝茲曲線。
BEND = (0.815, 0.64), (0.80, 0.85), (0.77, 0.885), (0.62, 0.885)
END = (0.46, 0.885)
WIDTH = 0.08


def bend(t: float) -> tuple[float, float]:
    u = 1 - t
    weights = u**3, 3 * u * u * t, 3 * u * t * t, t**3
    return tuple(sum(w * point[axis] for w, point in zip(weights, BEND)) for axis in (0, 1))


def glyph(size: int, color: tuple[int, int, int]) -> Image.Image:
    side = size * SCALE
    mask = Image.new("L", (side, side))
    draw = ImageDraw.Draw(mask)
    line = [START, CORNER, TURN, *(bend(i / 40) for i in range(41)), END]
    line = [(x * side, y * side) for x, y in line]
    width = WIDTH * side
    draw.line(line, fill=255, width=round(width))
    # 每個點都蓋上圓，頭尾和轉角才是圓的。
    for x, y in line:
        draw.ellipse([x - width / 2, y - width / 2, x + width / 2, y + width / 2], fill=255)
    icon = Image.new("RGBA", (size, size), color + (0,))
    icon.putalpha(mask.resize((size, size), Image.BOX))
    return icon


for name, color in COLORS.items():
    *small, largest = [glyph(size, color) for size in SIZES]
    largest.save(ICONS / f"{name}.ico", sizes=[(size, size) for size in SIZES], append_images=small)
