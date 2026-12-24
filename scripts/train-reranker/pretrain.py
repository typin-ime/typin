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
"""重排模型 v1 第一步：在清理過的語料上預訓練字級語言模型。

每個訓練樣本取一句當目標，前面隨機附同一份文件的 0、1 或 2 句當周邊文字（各約三分之一），
超過 `max_len` 時從左邊截掉；所有字都算損失。驗證時另外只看目標句的損失，分成沒有前文與有兩句前文，
看模型有沒有學會讀上下文。

    uv run --script pretrain.py --data <prepare.py 的輸出資料夾>
"""

import argparse
import json
import math
import time
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F

from common import PAD, CharLM, Config, Vocab, batch_tensor, save


class Corpus:
    """整份語料編成一條字串列，加上每句的起點與所屬文件的第一句。"""

    def __init__(self, tokens, starts, first):
        self.tokens, self.starts, self.first = tokens, starts, first

    def __len__(self):
        return len(self.first)

    @classmethod
    def build(cls, jsonl, vocab):
        chunks, lengths, first = [], [], []
        with open(jsonl, encoding="utf-8") as f:
            for line in f:
                sentences = json.loads(line)["sentences"]
                chunks.append(vocab.encode("".join(sentences)))
                first.extend([len(lengths)] * len(sentences))
                lengths.extend(len(s) for s in sentences)
        starts = np.zeros(len(lengths) + 1, dtype=np.int64)
        np.cumsum(lengths, out=starts[1:])
        return cls(np.concatenate(chunks), starts, np.asarray(first, dtype=np.int64))

    @classmethod
    def cached(cls, jsonl, vocab, cache):
        cache = Path(cache)
        if cache.exists():
            z = np.load(cache)
            return cls(z["tokens"], z["starts"], z["first"])
        corpus = cls.build(jsonl, vocab)
        np.savez(cache, tokens=corpus.tokens, starts=corpus.starts, first=corpus.first)
        return corpus

    def sample(self, sentences, context, max_len):
        """第 `sentences[i]` 句連同前面最多 `context[i]` 句（不跨文件），回傳序列與目標句在其中的長度。"""
        start = np.maximum(self.first[sentences], sentences - context)
        seqs, targets = [], []
        for a, s, e in zip(self.starts[start], self.starts[sentences], self.starts[sentences + 1]):
            seq = self.tokens[a:e][-(max_len - 1) :]
            seqs.append(seq)
            targets.append(min(e - s, len(seq)))
        return seqs, targets


def losses(model, ids, targets=None):
    """所有字的平均損失；給了 `targets` 時改算每個序列最後 `targets[i]` 個字（目標句）的平均損失。"""
    logits = model(ids[:, :-1]).float()
    gold = ids[:, 1:]
    nll = F.cross_entropy(logits.transpose(1, 2), gold, ignore_index=PAD, reduction="none")
    if targets is None:
        return nll.sum() / (gold != PAD).sum()
    lengths = (gold != PAD).sum(dim=1)
    pos = torch.arange(gold.shape[1], device=ids.device)
    t = torch.as_tensor(targets, device=ids.device)
    mask = (pos[None, :] >= (lengths - t)[:, None]) & (gold != PAD)
    return (nll * mask).sum() / mask.sum()


@torch.no_grad()
def evaluate(model, valid, args, device):
    model.eval()
    rng = np.random.default_rng(args.seed + 1)
    picks = [rng.integers(0, len(valid), args.batch) for _ in range(args.eval_batches)]
    out = {}
    for name, ctx in (("all", None), ("target_ctx0", 0), ("target_ctx2", 2)):
        total = 0.0
        for i, sentences in enumerate(picks):
            context = (
                np.random.default_rng(args.seed + 100 + i).integers(0, 3, len(sentences))
                if ctx is None
                else np.full(len(sentences), ctx)
            )
            seqs, targets = valid.sample(sentences, context, args.max_len)
            ids = batch_tensor(seqs, device)
            with torch.autocast(device.type, dtype=torch.bfloat16, enabled=device.type == "cuda"):
                total += float(losses(model, ids, None if ctx is None else targets))
        out[name] = total / len(picks)
    model.train()
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--data", required=True, help="prepare.py 的輸出資料夾")
    ap.add_argument("--out", help="預設為 <data>/pretrain")
    ap.add_argument("--steps", type=int, default=40000)
    ap.add_argument("--batch", type=int, default=256)
    ap.add_argument("--lr", type=float, default=1e-3)
    ap.add_argument("--warmup", type=int, default=1000)
    ap.add_argument("--weight-decay", type=float, default=0.1)
    ap.add_argument("--eval-every", type=int, default=2000)
    ap.add_argument("--eval-batches", type=int, default=40)
    ap.add_argument("--seed", type=int, default=20261223)
    ap.add_argument("--dim", type=int, default=256)
    ap.add_argument("--layers", type=int, default=5)
    ap.add_argument("--heads", type=int, default=4)
    ap.add_argument("--ff", type=int, default=1024)
    ap.add_argument("--max-len", type=int, default=192)
    args = ap.parse_args()

    data = Path(args.data)
    out = Path(args.out) if args.out else data / "pretrain"
    out.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(args.seed)
    torch.backends.cuda.matmul.allow_tf32 = True
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")

    vocab = Vocab.load(data / "vocab.tsv")
    t0 = time.time()
    train = Corpus.cached(data / "train.jsonl", vocab, data / "train.npz")
    valid = Corpus.cached(data / "valid.jsonl", vocab, data / "valid.npz")
    print(f"語料：訓練 {len(train):,} 句、驗證 {len(valid):,} 句（{time.time() - t0:.0f} 秒）")

    config = Config(len(vocab), args.dim, args.layers, args.heads, args.ff, args.max_len)
    model = CharLM(config).to(device)
    print(f"模型：{model.parameters_count():,} 個參數，{config}")
    decay = [p for p in model.parameters() if p.dim() >= 2]
    no_decay = [p for p in model.parameters() if p.dim() < 2]
    opt = torch.optim.AdamW(
        [{"params": decay, "weight_decay": args.weight_decay}, {"params": no_decay, "weight_decay": 0.0}],
        lr=args.lr,
        betas=(0.9, 0.95),
    )

    def lr_at(step):
        if step < args.warmup:
            return args.lr * (step + 1) / args.warmup
        progress = (step - args.warmup) / max(1, args.steps - args.warmup)
        return args.lr * (0.1 + 0.9 * 0.5 * (1 + math.cos(math.pi * progress)))

    rng = np.random.default_rng(args.seed)
    log = open(out / "log.jsonl", "a", encoding="utf-8")
    meta = {"args": vars(args), "params": model.parameters_count(), "torch": torch.__version__}
    log.write(json.dumps({"start": meta}, ensure_ascii=False) + "\n")
    best = math.inf
    tokens = 0
    t0 = time.time()
    for step in range(args.steps):
        for g in opt.param_groups:
            g["lr"] = lr_at(step)
        seqs, _ = train.sample(rng.integers(0, len(train), args.batch), rng.integers(0, 3, args.batch), args.max_len)
        ids = batch_tensor(seqs, device)
        tokens += int((ids != PAD).sum())
        with torch.autocast(device.type, dtype=torch.bfloat16, enabled=device.type == "cuda"):
            loss = losses(model, ids)
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        if (step + 1) % 200 == 0:
            rate = tokens / (time.time() - t0)
            print(f"step {step + 1}  loss {loss.item():.3f}  lr {lr_at(step):.2e}  {rate:,.0f} 字/秒", flush=True)
        if (step + 1) % args.eval_every == 0 or step + 1 == args.steps:
            ev = evaluate(model, valid, args, device)
            entry = {"step": step + 1, "train_loss": loss.item(), "seconds": round(time.time() - t0), **ev}
            log.write(json.dumps(entry) + "\n")
            log.flush()
            print("  驗證", json.dumps(ev), flush=True)
            extra = {"step": step + 1, "valid": ev, "meta": meta}
            save(out / "last.pt", model, data / "vocab.tsv", extra)
            if ev["all"] < best:
                best = ev["all"]
                save(out / "best.pt", model, data / "vocab.tsv", extra)


if __name__ == "__main__":
    main()
