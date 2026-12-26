"""取得官方主題詞庫「台灣地名與路名」的來源快照。

    python scripts/fetch-place-sources.py

都是政府資料開放授權條款第 1 版（https://data.gov.tw/license），不含門牌或個人資料：

- 內政部戶政司「全國路名資料」：https://data.gov.tw/dataset/35321
- 內政部國土測繪中心的縣市、鄉鎮市區與村里清單：
  https://data.gov.tw/dataset/102011、https://data.gov.tw/dataset/102017

只用標準函式庫，約需一分鐘。全部成功才會換掉 `--dest` 裡的舊快照。輸出的格式見
`docs/official-packs.md`，由 `ime-tools build-places` 讀取。
"""

import argparse
import csv
import datetime
import hashlib
import io
import shutil
import time
import unicodedata
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
USER_AGENT = "ime-pack-sources/1.0"
ROADS_YEAR = "115"
ROADS = (
    "https://opdadm.moi.gov.tw/api/v1/no-auth/resource/api/dataset/"
    "E2EDC47D-2D3F-4EB1-878A-4DEB6160FD4C/resource/"
    "EB1B8C49-5C2A-42E0-8CC3-6B69B37DA66F/download"
)
PLACES = "https://api.nlsc.gov.tw/other"
# 同時進行的查詢數，不要讓政府的服務太忙。
WORKERS = 4
TRIES = 4
# 戶政系統的自造字。村里清單把同一個字寫成一般的字，同一個鄉鎮市區裡對得起來的才列；
# 其他的保留原樣，產生器不收。
PRIVATE_USE = str.maketrans({"\U000fffa8": "磘", "\U000fb56f": "塭"})


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    for attempt in range(TRIES):
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                return response.read()
        except (urllib.error.URLError, TimeoutError):
            if attempt == TRIES - 1:
                raise
            time.sleep(2**attempt)


def clean(name):
    """統一編碼：全形空白與數字、相容漢字，以及村里清單標示罕用字的方括號。"""
    name = unicodedata.normalize("NFKC", name).translate(PRIVATE_USE)
    return "".join(c for c in name if c not in "[]" and not c.isspace())


def listing(path, *fields):
    """清單服務回傳的每一項，依 `fields` 的順序；空的清單是錯誤。"""
    items = list(ET.fromstring(get(f"{PLACES}/{path}")))
    if not items:
        raise SystemExit(f"{path} 沒有資料")
    return [tuple((item.findtext(f) or "").strip() for f in fields) for item in items]


def places():
    """所有村里：縣市、鄉鎮市區、村里。"""
    towns = [
        (code, county, town_code, town)
        for code, county in listing("ListCounty", "countycode", "countyname")
        for town_code, town in listing(f"ListTown1/{code}", "towncode01", "townname")
    ]

    def villages(entry):
        code, county, town_code, town = entry
        found = listing(f"ListVillage/{code}/{town_code}", "villageName")
        # 有些鄉鎮市區附近的海域也列在裡面，沒有名稱。
        return [(county, town, clean(village)) for (village,) in found if village]

    with ThreadPoolExecutor(WORKERS) as pool:
        return sorted({row for rows in pool.map(villages, towns) for row in rows})


def roads():
    """所有路名：縣市、鄉鎮市區（含縣市）、路名。"""
    rows = csv.DictReader(io.StringIO(get(ROADS).decode("utf-8-sig")))
    return sorted({(r["city"], clean(r["site_id"]), clean(r["road"])) for r in rows})


def tsv(rows):
    return "".join("\t".join(row) + "\n" for row in rows).encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--dest", type=Path, default=ROOT / "data/corpora/taiwan-places")
    dest = parser.parse_args().dest

    files = {"places.tsv": tsv(places()), "roads.tsv": tsv(roads())}
    digest = hashlib.sha256(b"".join(files.values())).hexdigest()
    source = [("date", datetime.date.today().isoformat()), ("roads", ROADS_YEAR), ("sha256", digest)]
    files["source.tsv"] = tsv(source)

    partial = dest.with_name(dest.name + ".partial")
    shutil.rmtree(partial, ignore_errors=True)
    partial.mkdir(parents=True)
    for name, body in files.items():
        (partial / name).write_bytes(body)
    shutil.rmtree(dest, ignore_errors=True)
    partial.rename(dest)
    for name, body in files.items():
        print(f"{name}: {body.count(b'\n')} 行")
    print(f"快照 SHA-256 {digest}")


if __name__ == "__main__":
    main()
