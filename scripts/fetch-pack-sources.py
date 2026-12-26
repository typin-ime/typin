"""取得官方主題詞庫「動漫與遊戲」的來源快照（ADR 0012）。

    python scripts/fetch-pack-sources.py            # 全部重新抓
    python scripts/fetch-pack-sources.py --series   # 只更新既有快照的作品關聯

- Wikidata（CC0）：動漫、遊戲、角色與招式的標籤，以及角色出自哪部作品、作品屬於哪個系列，
  用查詢服務取得，不下載整份資料庫。
- 中文維基百科（CC BY-SA 4.0）：公共轉換組（CGroup）與條目開頭 NoteTA 的字詞轉換規則，
  裡面寫明各地的譯名。每條規則記下修訂版本。
- OpenCC 的字典（Apache-2.0）：固定在 commit。

只用標準函式庫，約需幾十分鐘，大多在等流量限制；中斷後重跑會接著抓。全部成功才會換掉 `--dest` 裡的舊快照。輸出的格式見
`docs/official-packs.md`，由 `ime-tools build-pack` 讀取。
"""

import argparse
import datetime
import gzip
import hashlib
import json
import re
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WIKI = "https://zh.wikipedia.org/w/api.php"
SPARQL = "https://query.wikidata.org/sparql"
PARTIAL = ROOT / "data/corpora/pack-sources.partial"
USER_AGENT = "ime-pack-sources/1.0"
# 同時進行的 SPARQL 查詢數；服務限制單一來源的並行數，不要調高。
SPARQL_WORKERS = 4
OPENCC_VERSION = "ver.1.4.2"
OPENCC_COMMIT = "025f371dc76b598d77384fbdab90c937471844d8"
OPENCC = f"https://raw.githubusercontent.com/BYVoid/OpenCC/{OPENCC_COMMIT}/data/dictionary"
OPENCC_FILES = ("STPhrases.txt", "STCharacters.txt", "TWVariants.txt")

# 項目的類別；`?i` 是項目。
CLASSES = {
    "電視動畫": "?i wdt:P31 wd:Q63952888",
    "動畫電影": "?i wdt:P31 wd:Q20650540",
    "漫畫": "?i wdt:P31 wd:Q21198342",
    "輕小說": "?i wdt:P31 wd:Q104213567",
    "遊戲": "?i wdt:P31 wd:Q7889",
    "遊戲系列": "?i wdt:P31 wd:Q7058673",
    "動畫角色": "?i wdt:P31 wd:Q80447738",
    "漫畫角色": "?i wdt:P31 wd:Q87576284",
    "遊戲角色": "?i wdt:P31 wd:Q1569167",
    "寶可夢": "?i wdt:P31/wdt:P279* wd:Q3966183",
    "忍術": "?i wdt:P31 wd:Q20457882",
    "寶可夢特性": "?i wdt:P31 wd:Q12640000",
    "招式與能力": "?i wdt:P31 wd:Q104698487",
    "格鬥遊戲招式": "?i wdt:P31 wd:Q135907582",
}
# 用來把項目歸到系列的關聯。「改編自」（P144）會連到聯動作品的每一部原作，不用。
SERIES = {
    "出自作品": "P1441",
    "系列": "P179",
    "媒體企劃": "P8345",
    "虛構世界": "P1080",
    "屬於": "P361",
}
# 招式與能力的類別，不是作品的名稱。
MOVES = ("忍術", "寶可夢特性", "招式與能力", "格鬥遊戲招式")
# 角色 → 作品 → 系列 → 媒體企劃。
SERIES_HOPS = 3
CHINESE = ("zh-tw", "zh-hant", "zh", "zh-hans", "zh-cn")
ORIGINAL = ("ja", "en")
LANGUAGES = (*ORIGINAL, *CHINESE)

# 動漫與遊戲的公共轉換組。《絕對武力》與《虹彩六號》的多半是地圖名稱，不是譯名對照，不用；
# 《暴雪英霸》把「魔獸世界」對應到「魔獸爭霸」，會誤判譯名，也不用。
MODULES = """
Anime|Games|Games-zh|OnePiece|Nintendo|Square Enix|SEGA|Tales|SAO|SaintSeiyaOmega
Saint Seiya The Lost Canvas|ResidentEvil|Danball Senki|閃電十一人|Minecraft|LOL|Summon Night|鬥陣特攻
Half-Life|Doraemon|Fujiko Fujio|BlueArchive|SPY×FAMILY|BLEACH|OshinoKo|Solo Leveling
Jewelpet|Hayate the Combat Butler|Frieren|The Promised Neverland|KingOfFighters|Precure
幸福爆發！光之美少女|開闊天空！光之美少女|星光樂園|咕嚕咕嚕魔法陣|機獸系列|一拳超人|暗影诗章 (动画)
Valorant|蠟筆小新|miHoYo|Wow
"""
TEMPLATES = """
GundamSeed|Gundam00|GundamUC|GundamAGE|GundamW|GundamIBO|GGundam|GundamTWFM|GundamX|GundamGQuuuuuuX
Pokemon|Reborn|NARUTO|Mabinogi|Warcraft|FullmetalAlchemist|Shugo Chara!|StarCraft|StarCraft2
Cyber Formula|Code Geass|Yes! 光之美少女5|MapleStory|DragonBall|CANAAN|Eyeshield21
Crazyracing Kartrider|Sailor Moon|Ghibli|HUNTER|WORKING!!|Digimon|Might&Magic|GOSICK|magi
Battle Spirits|Pretty Rhythm|Bakuman|The World God Only Knows|Diablo|Aikatsu|GBF
Toaru|Death Note|BUDDYCOMPLEX|loghorizon|Pichi Pichi Pitch|regalia|Mazinger|MyHeroAcademia|Valkyria
The Witcher|Getter Robo|COD|GaoGaiGar|Shinkalion|Aquarion|魔法咪路咪路|童話槍手小紅帽|黑執事
涼宮春日的憂鬱|潘朵拉之心|愛天使傳說|黑塔系列|戰鬥陀螺 鋼鐵奇兵|四驅兄弟|名偵探柯南|爆丸|咲-Saki-
小魔女DoReMi|打工吧！魔王大人|進擊的巨人|妖怪手錶|驅魔少年|百變小櫻|通靈王|C&C
"""


def names(text):
    return [n for line in text.split("\n") for n in line.split("|") if n]


def get(url, data=None):
    """下載；中斷後重跑時直接用已經拿到的回應，整份快照完成後才清掉。"""
    cached = PARTIAL / hashlib.sha256(url.encode() + b"\n" + (data or b"")).hexdigest()
    if cached.exists():
        return cached.read_bytes()
    body = download(url, data)
    # maxlag 之類的錯誤要重試，不能留下來。
    if not body.startswith(b'{"error"'):
        writing = cached.with_suffix(".tmp")
        writing.write_bytes(body)
        writing.replace(cached)
    return body


def download(url, data):
    headers = {"User-Agent": USER_AGENT, "Accept-Encoding": "gzip"}
    error = None
    for attempt in range(6):
        try:
            request = urllib.request.Request(url, data=data, headers=headers)
            with urllib.request.urlopen(request, timeout=120) as response:
                body = response.read()
                if response.headers.get("Content-Encoding") == "gzip":
                    body = gzip.decompress(body)
            return body
        except urllib.error.HTTPError as e:
            if e.code not in (429, 500, 502, 503, 504):
                raise SystemExit(f"{url[:120]}: {e}")
            error = e
            wait = e.headers.get("Retry-After", "")
            print(f"  {e.code}，稍後重試", file=sys.stderr, flush=True)
            time.sleep(int(wait) if wait.isdigit() else 10 * (attempt + 1))
        except OSError as e:
            error = e
            time.sleep(10 * (attempt + 1))
    raise SystemExit(f"連續失敗：{url[:120]}: {error}")


def sparql(query):
    body = get(SPARQL, urllib.parse.urlencode({"query": query, "format": "json"}).encode())
    rows = json.loads(body)["results"]["bindings"]
    return [{k: v["value"] for k, v in row.items()} for row in rows]


def wiki(**params):
    params |= {"format": "json", "formatversion": "2", "maxlag": "5"}
    for attempt in range(6):
        # 條目名稱很多時網址太長，用 POST。
        data = json.loads(get(WIKI, urllib.parse.urlencode(params).encode()))
        if "error" not in data:
            return data
        if data["error"].get("code") != "maxlag":
            break
        time.sleep(5 * (attempt + 1))
    raise SystemExit(f"API 錯誤：{data['error']}")


def clean(text):
    return re.sub(r"\s+", " ", text).strip()


def fetch_items():
    """有中文標籤的項目：編號 → {語言: 標籤, "page": 條目名稱}。"""
    queries = []
    for pattern in CLASSES.values():
        for language in CHINESE:
            queries.append(
                f"SELECT DISTINCT ?i ?v WHERE {{ {pattern}. ?i rdfs:label ?v. "
                f'FILTER(LANG(?v) = "{language}") }}'
            )
        queries.append(
            f"SELECT DISTINCT ?i ?v WHERE {{ {pattern}. ?s schema:about ?i; "
            "schema:isPartOf <https://zh.wikipedia.org/>; schema:name ?v }"
        )
    fields = (*CHINESE, "page")
    items = {}
    with ThreadPoolExecutor(SPARQL_WORKERS) as pool:
        results = pool.map(sparql, queries)
        for name in CLASSES:
            found = {}
            for field in fields:
                for row in next(results):
                    found.setdefault(row["i"].rsplit("/", 1)[1], {})[field] = clean(row["v"])
            found = {i: v for i, v in found.items() if any(k.startswith("zh") for k in v)}
            print(f"  {name} {len(found)}", flush=True)
            for i, labels in found.items():
                kind = "character" if name.endswith(("角色", "寶可夢")) else "other"
                items.setdefault(i, {"kind": kind}).update(labels)
        # 日文與英文標籤只查有中文標籤的項目：光是遊戲就有十幾萬個沒有中文標籤。
        ids = sorted(items)
        batches = [" ".join(f"wd:{i}" for i in ids[n : n + 500]) for n in range(0, len(ids), 500)]
        labels = pool.map(
            lambda batch: sparql(
                f"SELECT ?i ?v (LANG(?v) AS ?g) WHERE {{ VALUES ?i {{ {batch} }} ?i rdfs:label ?v. "
                'FILTER(LANG(?v) IN ("ja", "en")) }'
            ),
            batches,
        )
        for row in (row for rows in labels for row in rows):
            items[row["i"].rsplit("/", 1)[1]][row["g"]] = clean(row["v"])
    return dict(sorted(items.items(), key=lambda kv: int(kv[0][1:])))


def fetch_series(ids):
    """（項目, 屬性, 目標）的清單：作品關聯，加上招式與能力的類別（P31）。"""

    def related(ids, triple):
        batches = [" ".join(f"wd:{i}" for i in ids[n : n + 500]) for n in range(0, len(ids), 500)]
        found = pool.map(
            lambda batch: sparql(f"SELECT ?i ?p ?o WHERE {{ VALUES ?i {{ {batch} }} {triple} }}"),
            batches,
        )
        rows = {tuple(row[k].rsplit("/", 1)[1] for k in "ipo") for part in found for row in part}
        # 「不明」與「沒有」的值不是項目。
        return {r for r in rows if re.fullmatch(r"Q\d+", r[2])}

    properties = " ".join(f"wdt:{p}" for p in SERIES.values())
    classes = " ".join(CLASSES[name].rsplit(" ", 1)[1] for name in MOVES)
    with ThreadPoolExecutor(SPARQL_WORKERS) as pool:
        out = related(ids, f"VALUES ?p {{ wdt:P31 }} VALUES ?o {{ {classes} }} ?i ?p ?o.")
        seen, new = set(), set(ids)
        for _ in range(SERIES_HOPS):
            links = related(sorted(new), f"VALUES ?p {{ {properties} }} ?i ?p ?o.")
            out |= links
            seen |= new
            new = {target for _, _, target in links} - seen
    print(f"  作品關聯 {len(out)}", flush=True)
    return sorted(out, key=lambda r: (int(r[0][1:]), r[1], int(r[2][1:])))


def fetch_surnames():
    rows = sparql(
        "SELECT DISTINCT ?l WHERE { ?i wdt:P31 wd:Q101352; wdt:P407 wd:Q5287; rdfs:label ?l. "
        'FILTER(LANG(?l) = "ja") }'
    )
    kanji = re.compile(r"[\u3005\u3400-\u9fff\uf900-\ufaff]+")
    return sorted({row["l"] for row in rows if kanji.fullmatch(row["l"])})


STRING = r"""(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)')"""
LUA = re.compile(
    rf"""^[ \t]*--.*$                                   # 註解掉的規則
    |(?P<heading>(?<![=\[])==(?!=)[^=\n]+==(?!=))
    |Item\(\s*(?:nil|{STRING})\s*,\s*{STRING}
    |\{{\s*type\s*=\s*['"]item['"](?P<fields>[^\n]*)""",
    re.M | re.X,
)


def lua_rules(text):
    """`Module:CGroup/*` 的（段落, 原文, 規則）。"""
    section = ""
    for m in LUA.finditer(text):
        if m["heading"]:
            section = m["heading"].strip("= ")
        elif m["fields"]:
            values = dict(
                (k, a or b) for k, a, b in re.findall(rf"(original|rule)\s*=\s*{STRING}", m["fields"])
            )
            if values.get("rule"):
                yield section, values.get("original", ""), values["rule"]
        elif m[2] or m[3] or m[4] or m[5]:
            rule = m[4] or m[5]
            if rule:
                yield section, m[2] or m[3] or "", rule


def template(text, start):
    """從 `start` 的 `{{` 開始的模板參數，不切開裡面的模板與連結。"""
    depth, parts, last, i = 0, [], start + 2, start
    while i < len(text) - 1:
        pair = text[i : i + 2]
        if pair in ("{{", "[[", "-{"):
            depth += 1
            i += 2
        elif pair in ("}}", "]]", "}-"):
            depth -= 1
            if depth == 0:
                return parts + [text[last:i]]
            i += 2
        else:
            if text[i] == "|" and depth == 1:
                parts.append(text[last:i])
                last = i + 1
            i += 1
    return []


def params(parts):
    out, index = {}, 0
    for part in parts[1:]:
        key, equals, value = part.partition("=")
        # `甲=>zh-tw:乙` 的等號不是參數名稱。
        if equals and not value.startswith(">") and re.fullmatch(r"\s*\w+\s*", key):
            out[key.strip()] = value.strip()
        else:
            index += 1
            out[str(index)] = part.strip()
    return out


def template_rules(text):
    """`Template:CGroup/*` 的（段落, 原文, 規則）。"""
    text = re.sub(r"<!--.*?-->", "", text, flags=re.S)
    section = ""
    for m in re.finditer(r"^==(?!=)\s*(.+?)\s*==\s*$|\{\{\s*(?:CItem\w*|CNoteA)\s*\|", text, re.M):
        if m[1]:
            section = m[1]
            continue
        values = params(template(text, m.start()))
        if values.get("1"):
            yield section, values.get("original", ""), values["1"]


def note_ta_rules(text):
    """條目開頭 `{{NoteTA}}` 的轉換規則。"""
    text = re.sub(r"<!--.*?-->", "", text, flags=re.S)
    for m in re.finditer(r"\{\{\s*noteTA\s*(?=\|)", text, re.I):
        for key, value in params(template(text, m.start())).items():
            if key == "T" or key.isdigit():
                yield value


def revisions(titles, **extra):
    """（頁面, 修訂版本, 內容）的清單；找不到的頁面略過。"""

    def batch(start):
        out, more = [], {}
        while True:
            data = wiki(
                action="query", prop="revisions", rvprop="ids|content", rvslots="main",
                titles="|".join(titles[start : start + 50]), **extra, **more,
            )
            for page in data["query"].get("pages", []):
                for revision in page.get("revisions", []):
                    content = revision["slots"]["main"].get("content", "")
                    out.append((page["title"], str(revision["revid"]), content))
            if "continue" not in data:
                return out
            more = data["continue"]

    out = []
    # 一次只送一個請求：同時送好幾個很快就會被限流（429）。
    for start in range(0, len(titles), 50):
        out += batch(start)
        if start % 1000 == 0:
            print(f"  {start}/{len(titles)}", flush=True)
    return out


def row(*cells):
    return "\t".join(clean(c) for c in cells) + "\n"


def fetch_rules(pages):
    out = []
    groups = [f"Module:CGroup/{n}" for n in names(MODULES)]
    groups += [f"Template:CGroup/{n}" for n in names(TEMPLATES)]
    count = 0
    for title, revision, text in revisions(groups):
        find = lua_rules if "Item(" in text or "type = " in text else template_rules
        rules = [row(title, revision, "group", *rule) for rule in find(text)]
        if not rules:
            print(f"  沒有規則：{title}", file=sys.stderr)
        count += bool(rules)
        out += rules
    print(f"公共轉換組 {count}/{len(groups)} 個、規則 {len(out)} 條", flush=True)
    for title, revision, text in revisions(pages, rvsection="0"):
        out += [row(title, revision, "page", "", "", rule) for rule in note_ta_rules(text)]
    # 條目依名稱排序，同一頁的規則保持原本的順序。
    return sorted(out, key=lambda line: line.split("\t", 1)[0])


def write_snapshot(dest, files, date, series_date):
    """寫好整份快照後才換掉舊的。"""
    digest = hashlib.sha256()
    for name in sorted(files):
        digest.update(files[name].encode("utf-8"))
    files["source.tsv"] = (
        row("date", date)
        + row("series", series_date)
        + row("opencc", OPENCC_VERSION)
        + row("sha256", digest.hexdigest())
    )
    staging = dest.with_name(dest.name + ".new")
    shutil.rmtree(staging, ignore_errors=True)
    staging.mkdir(parents=True)
    for name, text in files.items():
        (staging / name).write_text(text, encoding="utf-8", newline="\n")
    shutil.rmtree(dest, ignore_errors=True)
    staging.rename(dest)
    shutil.rmtree(PARTIAL, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--dest", type=Path, default=ROOT / "data/corpora/anime-games")
    parser.add_argument("--series", action="store_true", help="只更新既有快照的作品關聯")
    args = parser.parse_args()

    # 續傳時用第一次開始抓的日期，因為暫存的回應是那時候的。
    PARTIAL.mkdir(parents=True, exist_ok=True)
    started = PARTIAL / "date"
    if not started.exists():
        started.write_text(datetime.datetime.now(datetime.timezone.utc).date().isoformat())
    date = started.read_text()

    if args.series:
        source = dict(line.split("\t") for line in (args.dest / "source.tsv").read_text("utf-8").splitlines())
        items = (args.dest / "items.tsv").read_text("utf-8").splitlines()
        files = {
            f.name: f.read_text("utf-8")
            for f in args.dest.iterdir()
            if f.name not in ("series.tsv", "source.tsv")
        }
        files["series.tsv"] = "".join(row(*r) for r in fetch_series([i.split("\t")[1] for i in items]))
        write_snapshot(args.dest, files, source["date"], date)
        return

    files = {name: get(f"{OPENCC}/{name}").decode("utf-8") for name in OPENCC_FILES}
    print("Wikidata 項目", flush=True)
    items = fetch_items()
    files["items.tsv"] = "".join(
        row(v["kind"], i, v.get("page", ""), *(v.get(language, "") for language in LANGUAGES))
        for i, v in items.items()
    )
    files["series.tsv"] = "".join(row(*r) for r in fetch_series(list(items)))
    files["surnames.txt"] = "".join(s + "\n" for s in fetch_surnames())
    print("維基百科的轉換規則", flush=True)
    files["rules.tsv"] = "".join(fetch_rules(sorted({v["page"] for v in items.values() if "page" in v})))

    write_snapshot(args.dest, files, date, date)
    print(f"{len(items)} 個項目 -> {args.dest}")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    main()
