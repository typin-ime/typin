# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["torch>=2.6", "numpy"]
#
# [[tool.uv.index]]
# name = "pytorch-cu126"
# url = "https://download.pytorch.org/whl/cu126"
# explicit = true
#
# [tool.uv.sources]
# torch = { index = "pytorch-cu126" }
# ///
"""重排模型 v1：替 `ime-bench nbest` 的候選句打分，輸出 `ime-bench rerank` 讀的分數檔。

分數是 log P(候選句＋句尾標點 | BOS)，自然對數，沒有周邊文字（評測句目前都沒有）。

    uv run --script score.py --model <ckpt> --nbest nbest.jsonl --out scores.jsonl
"""

import argparse
import json
import time

import torch

from common import Vocab, load, score_texts


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--model", required=True)
    ap.add_argument("--nbest", required=True)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    model, ckpt = load(args.model, device)
    vocab = Vocab.load(ckpt["vocab"])
    entries = [json.loads(line) for line in open(args.nbest, encoding="utf-8")]
    texts = sorted({c["text"] for e in entries for c in e["candidates"]})
    t0 = time.time()
    scores = dict(zip(texts, score_texts(model, vocab, texts, device)))
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        for e in entries:
            row = {"id": e["id"], "scores": {c["text"]: scores[c["text"]] for c in e["candidates"]}}
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    print(f"{len(texts):,} 個不重複的候選句，{time.time() - t0:.0f} 秒")


if __name__ == "__main__":
    main()
