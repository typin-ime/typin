# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["torch>=2.6", "transformers>=4.51,<6", "accelerate", "sentencepiece", "protobuf"]
#
# [[tool.uv.index]]
# name = "pytorch-cu126"
# url = "https://download.pytorch.org/whl/cu126"
# explicit = true
#
# [tool.uv.sources]
# torch = { index = "pytorch-cu126" }
# ///
"""大模型老師評選：替 N-best 的每個候選句算對數機率，並跑台灣用語探針。

分數是 log P(候選句 + 「。」| BOS + 前綴)，自然對數。整串一起斷 token，所有候選句
共同的開頭（BOS 與前綴）不計分。
句尾加「。」是因為評測句都切在標點處，讓模型知道句子到此結束。

重排的首選與檢定由 `ime-bench rerank`、`ime-bench diff` 計算，這裡只負責打分。
"""

import argparse
import json
import time
from collections import defaultdict
from pathlib import Path

import torch
from transformers import AutoModelForCausalLM, AutoTokenizer

PREFIXES = {
    "bare": "",
    "taiwan": "以下是台灣人用繁體中文寫的句子：",
}
SUFFIX = "。"


@torch.inference_mode()
def score(model, tokenizer, texts, prefix, batch_tokens):
    """每個字串的對數機率總和。依長度分批，補齊的 token 才少。"""
    ids = tokenizer([prefix + t + SUFFIX for t in texts], add_special_tokens=False)["input_ids"]
    ids = [[tokenizer.bos_token_id, *x] for x in ids]
    # BOS 與前綴對每個候選句都貢獻同樣的機率，不必算。前綴最後的字若和候選句併成一個 token，
    # 就從那個 token 開始計分。
    head = [tokenizer.bos_token_id, *tokenizer(prefix, add_special_tokens=False)["input_ids"]]
    shared = 1
    while shared < len(head) and all(x[shared] == head[shared] for x in ids):
        shared += 1
    order = sorted(range(len(ids)), key=lambda i: len(ids[i]))
    out = [0.0] * len(ids)
    start = 0
    while start < len(order):
        end = start + 1
        while end < len(order) and len(ids[order[end]]) * (end - start + 1) <= batch_tokens:
            end += 1
        batch = order[start:end]
        width = len(ids[batch[-1]])
        tokens = torch.zeros((len(batch), width), dtype=torch.long)
        mask = torch.zeros_like(tokens)
        for row, i in enumerate(batch):
            tokens[row, : len(ids[i])] = torch.tensor(ids[i])
            mask[row, : len(ids[i])] = 1
        tokens, mask = tokens.to(model.device), mask.to(model.device)
        hidden = model.model(input_ids=tokens, attention_mask=mask, use_cache=False).last_hidden_state
        # 詞彙有六萬多個，整批 logits 會把顯存撐爆；只取要算的位置，分小塊過輸出層。
        rows, cols = mask[:, shared:].nonzero(as_tuple=True)
        hidden = hidden[rows, cols + shared - 1]
        targets = tokens[rows, cols + shared]
        logp = torch.cat(
            [
                -torch.nn.functional.cross_entropy(model.lm_head(h).float(), t, reduction="none")
                for h, t in zip(hidden.split(1024), targets.split(1024))
            ]
        )
        totals = torch.zeros(len(batch), dtype=torch.double, device=model.device)
        totals.index_add_(0, rows, logp.double())
        for i, total in zip(batch, totals.tolist()):
            out[i] = total
        start = end
    return out


def read_probe(path):
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            kind, taiwan, other = line.split("\t")
            rows.append((kind, taiwan, other))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", required=True)
    parser.add_argument("--revision", required=True, help="固定的 commit，結果才能重現")
    parser.add_argument("--nbest", type=Path, required=True)
    parser.add_argument("--probe", type=Path, default=Path(__file__).with_name("probe.tsv"))
    parser.add_argument("--out", type=Path, required=True, help="輸出資料夾")
    parser.add_argument("--limit", type=int, help="只打前幾句（試跑用）")
    parser.add_argument("--batch-tokens", type=int, default=4096)
    args = parser.parse_args()

    # Windows 顯存不夠時會悄悄改用系統記憶體、慢上許多；設上限讓快取先被回收。
    torch.cuda.set_per_process_memory_fraction(0.85)
    tokenizer = AutoTokenizer.from_pretrained(args.model, revision=args.revision)
    # use_kernels=False：不從網路抓第三方 GPU kernel 來執行，結果也才只取決於鎖定的套件版本。
    model = AutoModelForCausalLM.from_pretrained(
        args.model,
        revision=args.revision,
        dtype=torch.bfloat16,
        device_map={"": 0},
        use_kernels=False,
    ).eval()
    entries = [json.loads(x) for x in args.nbest.read_text(encoding="utf-8").splitlines()]
    entries = entries[: args.limit]
    texts = sorted({c["text"] for e in entries for c in e["candidates"]})
    probe = read_probe(args.probe)
    args.out.mkdir(parents=True, exist_ok=True)

    for label, prefix in PREFIXES.items():
        begin = time.time()
        table = dict(zip(texts, score(model, tokenizer, texts, prefix, args.batch_tokens)))
        with (args.out / f"scores-{label}.jsonl").open("w", encoding="utf-8", newline="\n") as f:
            for e in entries:
                scores = {c["text"]: table[c["text"]] for c in e["candidates"]}
                f.write(json.dumps({"id": e["id"], "scores": scores}, ensure_ascii=False) + "\n")
        print(f"[{label}] {len(texts)} 個候選句，{time.time() - begin:.0f} 秒", flush=True)

        flat = score(model, tokenizer, [t for _, a, b in probe for t in (a, b)], prefix, args.batch_tokens)
        kinds = defaultdict(list)
        for (kind, taiwan, other), a, b in zip(probe, flat[::2], flat[1::2]):
            kinds[kind].append((a - b, taiwan, other))
        for kind, rows in kinds.items():
            wins = sum(d > 0 for d, _, _ in rows)
            print(f"[{label}] 探針 {kind}：{wins}/{len(rows)} 偏好台灣寫法")
            for d, taiwan, other in sorted(rows):
                if d <= 0:
                    print(f"    {d:+.2f}  {taiwan} ← {other}")
        (args.out / f"probe-{label}.json").write_text(
            json.dumps(kinds, ensure_ascii=False, indent=1), encoding="utf-8"
        )
    print(f"顯示記憶體峰值 {torch.cuda.max_memory_allocated() / 1e9:.1f} GB")


if __name__ == "__main__":
    main()
