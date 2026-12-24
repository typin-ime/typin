# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = []
# ///
"""重排模型 v1 第二步的資料：從訓練集抽蒸餾用的句子與周邊文字。

每個樣本是訓練集裡某一句中、標點之間的一段漢字串（2～20 字，和評測句的切法一致），
周邊文字隨機取 0、1 或 2 句前文（各約三分之一）；有前文時連同同一句裡這段之前的文字，
截到最後 128 字，和輸入法讀到的周邊文字一樣。和評測句原文相同的漢字串不抽。

輸出到 `--out`：

- `corpus/targets.txt`：每行一段漢字串，交給 `ime-tools build-gold --corpus` 自動標注音。
- `context.jsonl`：`{"text": 漢字串, "context": 周邊文字}`，漢字串不重複。

接著：

    ime-tools build-gold --corpus <out>/corpus --out <out>/gold.tsv
    ime-bench nbest --gold <out>/gold.tsv --n 10 --out <out>/nbest10.jsonl
"""

import argparse
import json
import random
import re
from pathlib import Path

from prepare import HAN_RUN, load_eval_texts

MIN_CHARS, MAX_CHARS = 2, 20
MAX_CONTEXT = 128


def pick(sentences, index, run, context_sentences):
    """`sentences[index]` 裡的漢字串 `run`（re.Match）連同前文。"""
    if context_sentences == 0:
        return ""
    before = sentences[max(0, index - context_sentences) : index]
    context = "".join(before) + sentences[index][: run.start()]
    return context[-MAX_CONTEXT:]


def sample(docs, count, eval_texts, seed):
    rng = random.Random(seed)
    total = sum(len(d) for d in docs)
    wanted = set(rng.sample(range(total), min(total, count)))
    out = {}
    index = 0
    for doc in docs:
        for i, sentence in enumerate(doc):
            if index in wanted:
                runs = [
                    m
                    for m in HAN_RUN.finditer(sentence)
                    if MIN_CHARS <= len(m.group()) <= MAX_CHARS and m.group() not in eval_texts
                ]
                if runs:
                    run = rng.choice(runs)
                    text = run.group()
                    if text not in out:
                        out[text] = pick(doc, i, run, rng.randrange(3))
            index += 1
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--data", required=True, help="prepare.py 的輸出資料夾")
    ap.add_argument("--gold", action="append", required=True, help="評測句檔或資料夾，可重複")
    ap.add_argument("--out", required=True)
    ap.add_argument("--sentences", type=int, default=240000, help="抽幾句；標注音會再丟掉一些")
    ap.add_argument("--seed", type=int, default=20261224)
    args = ap.parse_args()

    docs = [json.loads(line)["sentences"] for line in open(Path(args.data) / "train.jsonl", encoding="utf-8")]
    samples = sample(docs, args.sentences, load_eval_texts(args.gold), args.seed)
    out = Path(args.out)
    (out / "corpus").mkdir(parents=True, exist_ok=True)
    with open(out / "corpus" / "targets.txt", "w", encoding="utf-8", newline="\n") as f:
        f.writelines(t + "\n" for t in samples)
    with open(out / "context.jsonl", "w", encoding="utf-8", newline="\n") as f:
        for text, context in samples.items():
            f.write(json.dumps({"text": text, "context": context}, ensure_ascii=False) + "\n")
    with_context = sum(1 for c in samples.values() if c)
    print(f"{len(samples):,} 段漢字串，其中 {with_context:,} 段有周邊文字")


if __name__ == "__main__":
    main()
