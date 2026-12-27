"""把 Chiron GoRound TC 切成安裝與移除視窗用得到的字，寫到 installer/web/fonts。

    python scripts/subset-installer-font.py <ChironGoRoundTC 可變字型> [主題詞庫的資料夾]

改了那兩個視窗的文字之後執行；`cargo test` 會檢查有沒有漏字。字型從
https://github.com/google/fonts/tree/main/ofl/chirongoroundtc 下載。主題詞庫的資料夾是 typin-data 的 packs/，
給了才會收詞庫的名稱與代表詞。沒收的字會用系統字型畫，不會不見。

需要 fontTools。WOFF2 要用 Brotli：有 brotli 模組就用它，沒有就用 Node.js 內建的。
"""
import re
import subprocess
import sys
import types
from pathlib import Path

INSTALLER = Path(__file__).resolve().parent.parent / "installer"
CHARSET = INSTALLER / "charset.txt"
OUT = INSTALLER / "web" / "fonts" / "chiron-goround-tc.woff2"

try:
    import brotli  # noqa: F401
except ImportError:
    JS = (
        "const z=require('zlib'),b=[];process.stdin.on('data',d=>b.push(d)).on('end',()=>{"
        "const i=Buffer.concat(b),c=z.constants;process.stdout.write(z.brotliCompressSync(i,{params:{"
        "[c.BROTLI_PARAM_QUALITY]:11,[c.BROTLI_PARAM_MODE]:c.BROTLI_MODE_FONT,"
        "[c.BROTLI_PARAM_SIZE_HINT]:i.length}}))})"
    )
    shim = types.ModuleType("brotli")
    shim.MODE_FONT = 2
    shim.compress = lambda data, mode=None, **_: subprocess.run(
        ["node", "-e", JS], input=data, stdout=subprocess.PIPE, check=True
    ).stdout
    sys.modules["brotli"] = shim

from fontTools import subset  # noqa: E402
from fontTools.ttLib import TTFont  # noqa: E402
from fontTools.varLib import instancer  # noqa: E402


def used() -> set[str]:
    """兩個視窗的原始碼裡，註解以外的字。"""
    sources = [*INSTALLER.glob("ts/*.ts"), *INSTALLER.glob("web/*.html"), *INSTALLER.glob("src/*.rs")]
    lines = "\n".join(path.read_text("utf-8") for path in sources).splitlines()
    text = "".join(line.split("//")[0] for line in lines if "<!--" not in line)
    text += "".join(map(chr, range(0x20, 0x7F))) + "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙㄚㄛㄜㄝㄞㄟㄠㄡㄢㄣㄤㄥㄦㄧㄨㄩˊˇˋ˙"
    if len(sys.argv) > 2:
        for pack in Path(sys.argv[2]).glob("*/*.txt"):
            text += "".join(re.findall(r"^# (?:名稱|群組|代表詞)：(.*)$", pack.read_text("utf-8"), re.M))
    return {c for c in text if c.isprintable()}


font = TTFont(sys.argv[1])
known = font.getBestCmap()
wanted = used()
lacking = "".join(sorted(c for c in wanted if ord(c) not in known))
# name 表格裡有版權與授權聲明，要全部留著。
options = subset.Options(flavor="woff2", layout_features=["kern", "palt", "calt", "ccmp", "locl", "mark"], name_IDs=["*"])
cut = subset.Subsetter(options)
cut.populate(text="".join(wanted))
cut.subset(font)
font = instancer.instantiateVariableFont(font, {"wght": (400, 700)})
font.flavor = "woff2"
OUT.parent.mkdir(exist_ok=True)
font.save(OUT)
CHARSET.write_text("".join(sorted(wanted)) + "\n", "utf-8", newline="\n")
sys.stdout.reconfigure(encoding="utf-8")
print(f"{OUT.name}：{len(wanted)} 個字，{OUT.stat().st_size:,} bytes；用系統字型畫的：{lacking}")
