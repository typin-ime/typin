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
"""重排模型 v1：把 checkpoint 匯出成 `ime-neural` 讀的模型檔。

格式（全部 little-endian）：

    "BCLM"、版本 u32 = 1
    vocab、dim、layers、heads、ff、max_len：各一個 u32
    字表：字數 u32，接著每個字的 Unicode 碼位 u32（第 i 個字的編號是 i + 3）
    句尾標點：個數 u32，接著每個的編號 u32
    權重：f32，依 `TENSORS` 的順序，每層 block 重複一次

`--tiny` 改成產生一個固定亂數的小模型與參考分數（`ime-neural` 的測試資料）：

    uv run --script export.py --model <best.pt> --out model.bin
    uv run --script export.py --tiny --out crates/neural/tests/data
"""

import argparse
import struct
from pathlib import Path

import torch

from common import END_PUNCT, SPECIALS, CharLM, Config, Vocab, load, score_texts

MAGIC = b"BCLM"
VERSION = 1
BLOCK_TENSORS = [
    "ln1.weight", "ln1.bias", "qkv.weight", "qkv.bias", "proj.weight", "proj.bias",
    "ln2.weight", "ln2.bias", "up.weight", "up.bias", "down.weight", "down.bias",
]


def write(model, vocab, path):
    c = model.config
    state = {k: v.detach().float().cpu().contiguous() for k, v in model.state_dict().items()}
    end_ids = vocab.known_ids(END_PUNCT)
    with open(path, "wb") as f:
        f.write(MAGIC)
        f.write(struct.pack("<7I", VERSION, c.vocab, c.dim, c.layers, c.heads, c.ff, c.max_len))
        f.write(struct.pack(f"<I{len(vocab.chars)}I", len(vocab.chars), *map(ord, vocab.chars)))
        f.write(struct.pack(f"<I{len(end_ids)}I", len(end_ids), *end_ids))
        names = ["tok.weight", "pos.weight"]
        names += [f"blocks.{i}.{t}" for i in range(c.layers) for t in BLOCK_TENSORS]
        names += ["ln.weight", "ln.bias"]
        assert set(names) == set(state), set(state) ^ set(names)
        for name in names:
            f.write(state[name].numpy().tobytes())


def tiny(out):
    """固定亂數的小模型；權重放大一些，分數才不會都差不多。"""
    torch.manual_seed(20261224)
    chars = "的是市場，。我們去吧今天放晴"
    vocab = Vocab(chars)
    model = CharLM(Config(len(vocab), dim=16, layers=2, heads=2, ff=32, max_len=24))
    with torch.no_grad():
        for p in model.parameters():
            p.normal_(0, 0.3)
    model.eval()
    out.mkdir(parents=True, exist_ok=True)
    write(model, vocab, out / "tiny.bin")
    cases = [
        ("", "市場"), ("", "我們去市場吧"), ("今天放晴，", "我們去市場吧"),
        ("今天放晴，", "我們去是場吧"), ("的的的的的的的的的的", "是"), ("", "罕見字"),
    ]
    scores = score_texts(model, vocab, [t for _, t in cases], torch.device("cpu"), contexts=[c for c, _ in cases])
    lines = ["# 周邊文字\t漢字串\tPyTorch 算的分數（float32）"]
    lines += [f"{c}\t{t}\t{s!r}" for (c, t), s in zip(cases, scores)]
    (out / "tiny-reference.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--model")
    ap.add_argument("--tiny", action="store_true")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    if args.tiny:
        tiny(Path(args.out))
        return
    model, ckpt = load(args.model, torch.device("cpu"))
    vocab = Vocab.load(ckpt["vocab"])
    assert len(vocab) == model.config.vocab and SPECIALS == 3
    write(model, vocab, args.out)
    print(f"{args.out}：{Path(args.out).stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
