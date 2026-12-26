"""Typin：用 ime-bench 打題目。接著打的那一輪，前一句用它自己剛剛送出的字，不用正確答案。

用法：python typin.py <ime-bench> <base.dict> <reranker.bin> questions.tsv > typin.tsv
      最後一個參數也可以是 --wiring <regression.tsv>
"""

import json
import os
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from typing_keys import questions, wiring


def typed(bench, dictionary, model, sentences):
    """sentences：編號、字、注音、前文。回傳每一句送出的字。"""
    with tempfile.TemporaryDirectory() as folder:
        gold, config, out = (os.path.join(folder, n) for n in ("gold.tsv", "config.json", "out.json"))
        with open(gold, "w", encoding="utf-8", newline="\n") as f:
            for id, text, zhuyin, surrounding in sentences:
                print(id, "verified", text, zhuyin, "comparison", "", surrounding, sep="\t", file=f)
        with open(config, "w", encoding="utf-8") as f:
            json.dump({"reranker": os.path.abspath(model)}, f)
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
    engine = [os.path.abspath(path) for path in sys.argv[1:4]]
    source = wiring(sys.argv[5]) if sys.argv[4] == "--wiring" else questions(sys.argv[4])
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
