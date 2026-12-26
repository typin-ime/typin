"""從下載的公開資料切出短句，寫成 source.tsv。不看任何輸入法的結果。

用法：python -I collect.py <放 hpa.json 與 culture-*.json 的資料夾> > source.tsv
"""

import glob
import html
import json
import os
import re
import sys

HAN = re.compile(r"[\u4e00-\u9fff]+")
SHORTEST, LONGEST = 5, 25
# 只用這一天以後發布的健康文章、以後開始的活動。
SINCE = "2026-12-01"
# 題目不碰政治與宗教。整篇只要出現一次就不用，不是只刪那一句。
UNWANTED = re.compile(
    "總統|副總統|院長|部長|立委|立法委員|議員|市長|縣長|政黨|國民黨|民進黨|民眾黨|選舉|投票|公投|罷免"
    "|中共|中國大陸|兩岸|統一|獨立|主權|戰爭|戰後|威權|白色恐怖|轉型正義|二二八|解嚴|戒嚴|抗議|革命|殖民|日治"
    "|宗教|佛|菩薩|神明|媽祖|廟|教會|基督|天主|耶穌|上帝|聖經|伊斯蘭|道教|法會|信仰|信徒|禪"
)


def articles(folder):
    for path in sorted(glob.glob(os.path.join(folder, "*.json"))):
        health = os.path.basename(path) == "hpa.json"
        with open(path, encoding="utf-8-sig") as f:
            rows = json.load(f)
        for row in rows:
            if health:
                date, text = row["發布日期"] or "", row["內容"] or ""
                yield "健康", date, row["連結網址"] or "", row["標題"], text
            else:
                date = (row.get("startDate") or "").replace("/", "-")
                yield "藝文", date, row["UID"], row["title"], row["descriptionFilterHtml"] or ""


def plain(text):
    text = html.unescape(html.unescape(text))
    # 換段的標籤是句子的結尾，其他標籤（粗體、連結）在句子中間。
    text = re.sub(r"</?(?:p|div|br|li|ul|ol|h\d|t[rdh]|table)\b[^>]*>", "\n", text, flags=re.I)
    text = re.sub(r"<[^>]*>", "", text)
    return re.sub(r"[ \t\u00a0\u2000-\u200f\u3000\ufeff]+", "", text)


def main():
    seen = set()
    counts = {}
    for kind, date, where, title, text in sorted(articles(sys.argv[1])):
        if date < SINCE or UNWANTED.search(title + text):
            continue
        before = ""
        for part in re.split(r"[，。！？；：、,.!?;:\r\n]+", plain(text)):
            usable = HAN.fullmatch(part) and SHORTEST <= len(part) <= LONGEST
            if usable and part not in seen:
                seen.add(part)
                counts[kind] = counts.get(kind, 0) + 1
                print(kind, date, where, before, part, sep="\t")
            before = part if usable else ""
    print(counts, file=sys.stderr)


if __name__ == "__main__":
    main()
