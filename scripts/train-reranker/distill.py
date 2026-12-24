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
"""重排模型 v1 第二步：從預訓練的模型出發，蒸餾老師在 N-best 上的偏好。

每個樣本是一句的 N-best 連同周邊文字。學生替每個候選句打分（和 `score.py` 同樣的
log P(候選句＋句尾標點 | BOS＋周邊文字)），損失是老師分數的 softmax 對學生分數 softmax 的
KL 散度（`--temperature` 同時套在兩邊），再加上 `--lm-weight` 倍老師首選那一列所有字的語言模型損失，
免得模型只顧排序、忘了語言。

重排時學生的分數會和 n-gram 相加，所以兩邊都可以先加上 n-gram 分數（自然對數）再比：
老師端是 `--teacher-ngram-weight`（老師＋0.8 倍 n-gram 是老師最好的組合），學生端是
`--ngram-weight`（要和重排時用的權重相同）。這樣學生只需要補 n-gram 不會的部分。

依 id 雜湊留 2% 句子當驗證，看 KL 與首選和老師一致的比率；最佳的存成 `<out>/best.pt`。

    uv run --script distill.py --init <pretrain/best.pt> --nbest nbest10.jsonl \\
        --teacher teacher-scores.jsonl --context context.jsonl --out <資料夾>
"""

import argparse
import hashlib
import json
import math
import time
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F

from common import END_PUNCT, PAD, Vocab, load, pair_batch, pair_scores, save


def read_samples(nbest, teacher, context, vocab):
    """每句：(id, 周邊文字, [候選句], 老師分數, n-gram 分數)；只留兩個以上候選句的句子。

    n-gram 分數在 N-best 檔裡是 log10，這裡換成自然對數，和 `ime-bench rerank` 的結合方式相同。
    """
    contexts = {}
    for line in open(context, encoding="utf-8"):
        row = json.loads(line)
        contexts[row["text"]] = row["context"]
    scores = {}
    for line in open(teacher, encoding="utf-8"):
        row = json.loads(line)
        scores[row["id"]] = row["scores"]
    samples = []
    for line in open(nbest, encoding="utf-8"):
        e = json.loads(line)
        if e["id"] not in scores or len(e["candidates"]) < 2:
            continue
        texts = [c["text"] for c in e["candidates"]]
        samples.append(
            (
                e["id"],
                vocab.encode(contexts.get(e["expected"], "")),
                [vocab.encode(t) for t in texts],
                np.array([scores[e["id"]][t] for t in texts], dtype=np.float32),
                np.array([c["score"] * math.log(10) for c in e["candidates"]], dtype=np.float32),
            )
        )
    return samples


def is_valid(sample_id, fraction):
    h = int.from_bytes(hashlib.sha256(sample_id.encode()).digest()[:4], "little")
    return h < fraction * 2**32


def distill_loss(model, samples, args, end_ids, device):
    """回傳 (總損失, KL, 語言模型損失, 加上 n-gram 後首選和老師一致的句數)。

    每句的候選句在批次裡是連續的幾列。
    """
    contexts, texts = [], []
    for _, ctx, cands, _, _ in samples:
        contexts += [ctx] * len(cands)
        texts += cands
    counts = [len(s[2]) for s in samples]
    ids, ctx_lens, text_lens = pair_batch(contexts, texts, device)
    teacher = torch.from_numpy(np.concatenate([s[3] for s in samples])).to(device)
    ngram = torch.from_numpy(np.concatenate([s[4] for s in samples])).to(device)

    # 排成「句 × 候選」的矩陣，不足的格子填 -inf，softmax 時不佔機率。
    n = torch.tensor(counts, device=device)
    present = torch.arange(max(counts), device=device)[None, :] < n[:, None]
    t = torch.full(present.shape, -math.inf, device=device).masked_scatter(present, teacher + args.teacher_ngram_weight * ngram)
    # 老師首選那一列：周邊文字與候選句的每個字都算語言模型損失。
    tops = n.cumsum(0) - n + t.argmax(1)
    with torch.autocast(device.type, dtype=torch.bfloat16, enabled=device.type == "cuda"):
        student, lm = pair_scores(model, ids, ctx_lens, text_lens, end_ids, lm_rows=tops)

    s = torch.full(present.shape, -math.inf, device=device).masked_scatter(present, student + args.ngram_weight * ngram)
    ls = F.log_softmax(s / args.temperature, dim=1)
    lt = F.log_softmax(t / args.temperature, dim=1)
    kl = torch.where(present, lt.exp() * (lt - ls), 0.0).sum() / len(samples) * args.temperature**2
    agree = int((s.argmax(1) == t.argmax(1)).sum())
    return kl + args.lm_weight * lm, kl, lm, agree


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--init", required=True, help="預訓練的 checkpoint")
    ap.add_argument("--nbest", required=True)
    ap.add_argument("--teacher", required=True)
    ap.add_argument("--context", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--epochs", type=float, default=2.0)
    ap.add_argument("--steps", type=int, help="直接指定步數（試探學習率用），蓋過 --epochs")
    ap.add_argument("--batch", type=int, default=32, help="每步幾句（每句約 10 個候選句）")
    ap.add_argument("--lr", type=float, default=3e-4)
    ap.add_argument("--warmup", type=int, default=200)
    ap.add_argument("--weight-decay", type=float, default=0.1)
    ap.add_argument("--temperature", type=float, default=1.0)
    ap.add_argument("--lm-weight", type=float, default=0.1)
    ap.add_argument("--ngram-weight", type=float, default=0.0, help="學生端加上幾倍 n-gram 分數")
    ap.add_argument("--teacher-ngram-weight", type=float, default=0.0, help="老師端加上幾倍 n-gram 分數")
    ap.add_argument("--valid-fraction", type=float, default=0.02)
    ap.add_argument("--eval-every", type=int, default=500)
    ap.add_argument("--seed", type=int, default=20261224)
    args = ap.parse_args()

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(args.seed)
    torch.backends.cuda.matmul.allow_tf32 = True
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    model, ckpt = load(args.init, device)
    model.train()
    vocab = Vocab.load(ckpt["vocab"])
    end_ids = torch.tensor(vocab.known_ids(END_PUNCT), device=device)

    t0 = time.time()
    samples = read_samples(args.nbest, args.teacher, args.context, vocab)
    valid = [s for s in samples if is_valid(s[0], args.valid_fraction)]
    train = [s for s in samples if not is_valid(s[0], args.valid_fraction)]
    print(f"樣本：訓練 {len(train):,} 句、驗證 {len(valid):,} 句（{time.time() - t0:.0f} 秒）", flush=True)

    decay = [p for p in model.parameters() if p.dim() >= 2]
    no_decay = [p for p in model.parameters() if p.dim() < 2]
    opt = torch.optim.AdamW(
        [{"params": decay, "weight_decay": args.weight_decay}, {"params": no_decay, "weight_decay": 0.0}],
        lr=args.lr,
        betas=(0.9, 0.95),
    )
    steps = args.steps or int(args.epochs * len(train) / args.batch)

    def lr_at(step):
        if step < args.warmup:
            return args.lr * (step + 1) / args.warmup
        progress = (step - args.warmup) / max(1, steps - args.warmup)
        return args.lr * (0.1 + 0.9 * 0.5 * (1 + math.cos(math.pi * progress)))

    @torch.no_grad()
    def evaluate():
        model.eval()
        kl = lm = agree = 0.0
        for at in range(0, len(valid), 256):
            part = valid[at : at + 256]
            _, k, l, a = distill_loss(model, part, args, end_ids, device)
            kl += float(k) * len(part)
            lm += float(l) * len(part)
            agree += a
        model.train()
        return {"kl": kl / len(valid), "lm": lm / len(valid), "agree": agree / len(valid)}

    meta = {"args": vars(args), "init": args.init, "torch": torch.__version__}
    log = open(out / "log.jsonl", "a", encoding="utf-8")
    log.write(json.dumps({"start": meta, "steps": steps}, ensure_ascii=False) + "\n")
    ev = evaluate()
    print("  起點驗證", json.dumps(ev), flush=True)
    log.write(json.dumps({"step": 0, **ev}) + "\n")
    best = ev["kl"]
    rng = np.random.default_rng(args.seed)
    order = np.array([], dtype=np.int64)
    t0 = time.time()
    for step in range(steps):
        if len(order) < args.batch:
            order = np.concatenate([order, rng.permutation(len(train))])
        picks, order = order[: args.batch], order[args.batch :]
        for g in opt.param_groups:
            g["lr"] = lr_at(step)
        loss, kl, lm, _ = distill_loss(model, [train[i] for i in picks], args, end_ids, device)
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        if (step + 1) % 100 == 0:
            rate = (step + 1) * args.batch / (time.time() - t0)
            print(f"step {step + 1}/{steps}  kl {kl.item():.4f}  lm {lm.item():.3f}  {rate:,.0f} 句/秒", flush=True)
        if (step + 1) % args.eval_every == 0 or step + 1 == steps:
            ev = evaluate()
            log.write(json.dumps({"step": step + 1, "seconds": round(time.time() - t0), **ev}) + "\n")
            log.flush()
            print("  驗證", json.dumps(ev), flush=True)
            extra = {"step": step + 1, "valid": ev, "meta": meta}
            save(out / "last.pt", model, ckpt["vocab"], extra)
            if ev["kl"] < best:
                best = ev["kl"]
                save(out / "best.pt", model, ckpt["vocab"], extra)


if __name__ == "__main__":
    main()
