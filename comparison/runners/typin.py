"""Typin：用 ime-bench 打題目。接著打的那一輪，前一句用它自己剛剛送出的字，不用正確答案。

用法：python typin.py <ime-bench> <base.dict> <reranker.bin> questions.tsv > typin.tsv
      最後一個參數也可以是 --wiring <regression.tsv>
      加上 --packs <主題詞庫的資料夾> 會打開全部的官方主題詞庫，和剛裝好時一樣
"""

import json
import os
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from typing_keys import questions, wiring


def official_packs(folder):
    """順序照 gold/packs/official.json：後面的詞庫優先。"""
    listed = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "gold", "packs", "official.json")
    with open(listed, encoding="utf-8") as f:
        return [os.path.join(folder, *path.split("/")[-2:]) for path in json.load(f)["packs"]]


def typed(bench, dictionary, model, packs, sentences):
    """sentences：編號、字、注音、前文。回傳每一句送出的字。"""
    with tempfile.TemporaryDirectory() as folder:
        gold, config, out = (os.path.join(folder, n) for n in ("gold.tsv", "config.json", "out.json"))
        with open(gold, "w", encoding="utf-8", newline="\n") as f:
            for id, text, zhuyin, surrounding in sentences:
                print(id, "verified", text, zhuyin, "comparison", "", surrounding, sep="\t", file=f)
        with open(config, "w", encoding="utf-8") as f:
            json.dump({"reranker": os.path.abspath(model), "packs": packs}, f)
        subprocess.run([bench, "run", "--dict", dictionary, "--config", config, "--gold", gold, "--out", out],
                       check=True, stdout=subprocess.DEVNULL)
        with open(out, encoding="utf-8") as f:
            result = json.load(f)
    if len(result["evaluated"]) != len(sentences):
        sys.exit("ime-bench 沒有打完所有題目")
    wrong = {row["id"]: row["got"] for row in result["failures"]}
    return {id: wrong.get(id, text) for id, text, _, _ in sentences}


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    arguments = sys.argv[1:]
    packs = []
    if "--packs" in arguments:
        at = arguments.index("--packs")
        packs = official_packs(os.path.abspath(arguments[at + 1]))
        del arguments[at:at + 2]
    engine = [os.path.abspath(path) for path in arguments[:3]] + [packs]
    source = wiring(arguments[4]) if arguments[3] == "--wiring" else questions(arguments[3])
    single = typed(*engine, [(r[0], r[4], r[5], "") for r in source])
    pairs = [r for r in source if r[2]]
    before = typed(*engine, [(r[0], r[2], r[3], "") for r in pairs])
    after = typed(*engine, [(r[0], r[4], r[5], before[r[0]]) for r in pairs])
    for row in source:
        print(row[0], "single", "", single[row[0]], sep="\t")
    for row in pairs:
        print(row[0], "after", before[row[0]], after[row[0]], sep="\t")


if __name__ == "__main__":
    main()
