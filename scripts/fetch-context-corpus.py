"""取得上下文評測集的語料：中文維基百科優良條目（CC BY-SA 4.0），台灣正體。

    python scripts/fetch-context-corpus.py            # 依清單下載，並檢查雜湊
    python scripts/fetch-context-corpus.py --select 300   # 重新挑條目、改寫清單（平常不用）

條目清單 `gold/context/zhwiki-revisions.txt` 進版控，每行是修訂版本、標題、文字的 SHA-256。內容固定在
修訂版本，但維基百科的模板與字詞轉換表會隨時間改變，所以另外記雜湊：對不上時列出條目並以非零
結束，提醒這次的評測句可能和之前不同。

只用標準函式庫。輸出 `data/corpora/zhwiki/<修訂版本>.txt`，一行一段，保留原文順序。
"""

import argparse
import gzip
import hashlib
import json
import re
import sys
import time
import urllib.parse
import urllib.request
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
API = "https://zh.wikipedia.org/w/api.php"
CATEGORY = "優良條目"
VOID = {"br", "img", "hr", "input", "link", "meta", "wbr", "source", "track", "col", "area", "embed"}
SKIP_TAGS = {"style", "script", "sup", "table", "math", "figure"}
SKIP_CLASSES = {"noprint", "navbox", "infobox", "thumb", "mwe-math-element", "hatnote", "metadata"}


def api(**params):
    params |= {"format": "json", "formatversion": "2", "maxlag": "5"}
    url = f"{API}?{urllib.parse.urlencode(params)}"
    headers = {"User-Agent": "zhwiki-context-corpus/1.0", "Accept-Encoding": "gzip"}
    request = urllib.request.Request(url, headers=headers)
    for attempt in range(5):
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                body = response.read()
                if response.headers.get("Content-Encoding") == "gzip":
                    body = gzip.decompress(body)
            data = json.loads(body)
            if "error" not in data:
                return data
            error = data["error"]
            if error.get("code") != "maxlag":
                raise SystemExit(f"API 錯誤：{error}")
        except OSError as e:
            error = e
        time.sleep(5 * (attempt + 1))
    raise SystemExit(f"API 連續失敗：{error}")


class Paragraphs(HTMLParser):
    """收集正文 `<p>` 的文字；註腳、表格、圖說、公式與隱藏元素不要。"""

    def __init__(self):
        super().__init__()
        self.stack = []  # (標籤, 是否略過)
        self.out = []
        self.current = None

    def skipping(self):
        return bool(self.stack) and self.stack[-1][1]

    def handle_starttag(self, tag, attrs):
        if tag in VOID:
            return
        attrs = dict(attrs)
        style = (attrs.get("style") or "").replace(" ", "")
        skip = (
            self.skipping()
            or tag in SKIP_TAGS
            or bool(SKIP_CLASSES & set((attrs.get("class") or "").split()))
            or "display:none" in style
        )
        self.stack.append((tag, skip))
        if tag == "p" and not skip:
            self.current = []

    def handle_endtag(self, tag):
        if tag not in (t for t, _ in self.stack):
            return
        while self.stack.pop()[0] != tag:
            pass
        if tag == "p" and self.current is not None:
            text = re.sub(r"\s+", " ", "".join(self.current)).strip()
            if text:
                self.out.append(text)
            self.current = None

    def handle_data(self, data):
        if self.current is not None and not self.skipping():
            self.current.append(data)


def article_text(revision):
    parsed = api(action="parse", oldid=revision, prop="text", variant="zh-tw", disableeditsection="1")
    parser = Paragraphs()
    parser.feed(parsed["parse"]["text"])
    parser.close()
    return "\n".join(parser.out) + "\n"


def select(count):
    """優良條目中內文提到臺灣的，依標題雜湊取 `count` 篇，記下當下的修訂版本。"""
    titles, offset = [], {}
    while True:
        found = api(
            action="query", list="search", srsearch=f'incategory:"{CATEGORY}" 臺灣',
            srnamespace="0", srlimit="500", srprop="", **offset,
        )
        titles += [hit["title"] for hit in found["query"]["search"]]
        if "continue" not in found:
            break
        offset = {"sroffset": found["continue"]["sroffset"]}
    print(f"符合條件的條目 {len(titles)} 篇")
    titles = sorted(set(titles), key=lambda t: hashlib.sha256(t.encode()).digest())[:count]
    rows = []
    for i in range(0, len(titles), 50):
        pages = api(action="query", prop="revisions", rvprop="ids", titles="|".join(titles[i : i + 50]))
        rows += [(str(p["revisions"][0]["revid"]), p["title"]) for p in pages["query"]["pages"]]
    return sorted(rows, key=lambda r: int(r[0]))


def read_list(path):
    lines = path.read_text(encoding="utf-8").splitlines()
    return [tuple(line.split("\t")) for line in lines if line.strip() and not line.startswith("#")]


def write_list(path, rows):
    header = (
        f"# 上下文評測集的語料：中文維基百科「{CATEGORY}」中提到臺灣的條目（CC BY-SA 4.0）\n"
        "# 由 scripts/fetch-context-corpus.py --select 產生\n"
        "# 原文：https://zh.wikipedia.org/w/index.php?oldid=<修訂版本>\n"
        "# 欄位：修訂版本\t標題\t文字的 SHA-256\n"
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    body = "".join("\t".join(row) + "\n" for row in rows)
    path.write_text(header + body, encoding="utf-8", newline="\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--list", type=Path, default=ROOT / "gold/context/zhwiki-revisions.txt")
    ap.add_argument("--dest", type=Path, default=ROOT / "data/corpora/zhwiki")
    ap.add_argument("--select", type=int, metavar="篇數", help="重新挑條目並改寫清單")
    args = ap.parse_args()

    rows = select(args.select) if args.select else read_list(args.list)
    args.dest.mkdir(parents=True, exist_ok=True)
    digests, changed = [], []
    for i, (revision, title, *expected) in enumerate(rows, 1):
        path = args.dest / f"{revision}.txt"
        data = path.read_bytes() if path.exists() else b""
        if not data or (expected and hashlib.sha256(data).hexdigest() != expected[0]):
            data = article_text(revision).encode("utf-8")
            path.write_bytes(data)
            time.sleep(0.2)
        digest = hashlib.sha256(data).hexdigest()
        digests.append((revision, title, digest))
        if expected and digest != expected[0]:
            changed.append(f"{title}（{revision}）")
        if i % 25 == 0:
            print(f"  {i}/{len(rows)}", flush=True)

    if args.select:
        write_list(args.list, digests)
        print(f"清單已寫到 {args.list}")
    print(f"{len(rows)} 篇 -> {args.dest}")
    if changed:
        print("文字和清單的雜湊不同，評測句可能和之前不同：", *changed, sep="\n  ", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    main()
