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
"""重排模型 v1 蒸餾：讓老師（Breeze）替每個候選句連同周邊文字打分。

分數是 log P(候選句 + 「。」| BOS + 台灣前綴 + 周邊文字)，自然對數，和
`scripts/teacher-eval/score.py` 的台灣前綴設定相同，只是前綴後面多接周邊文字。
同一句的候選共用的開頭不計分；周邊文字最後的字若和候選句併成一個 token，就從那個 token 開始算。

輸出 `--out` 是 ScoreEntry jsonl（`{"id", "scores": {候選句: 分數}}`），可以直接給
`ime-bench rerank`。每打完一塊就附加寫入；中斷後用同樣參數重跑，已打過的 id 會跳過。
"""

import argparse
import json
import time
from pathlib import Path

import torch
from transformers import AutoModelForCausalLM, AutoTokenizer

PREFIX = "以下是台灣人用繁體中文寫的句子："
SUFFIX = "。"


def shared_length(head, rows):
    """`rows` 和 `head` 共同開頭的 token 數；至少 1（BOS）。"""
    shared = 1
    while shared < len(head) and all(len(r) > shared and r[shared] == head[shared] for r in rows):
        shared += 1
    return shared


def encode(tokenizer, entries, contexts):
    """每句拆成共用的開頭與各候選句的尾巴。

    尾巴從最後一個共用 token 開始，模型在那個位置的輸出才預測得到第一個要計分的 token；
    所以尾巴的第一個 token 不計分，其餘都計分。
    """
    out = []
    for e in entries:
        head_text = PREFIX + contexts.get(e["expected"], "")
        texts = [c["text"] for c in e["candidates"]]
        ids = tokenizer([head_text + t + SUFFIX for t in texts], add_special_tokens=False)["input_ids"]
        ids = [[tokenizer.bos_token_id, *x] for x in ids]
        head = [tokenizer.bos_token_id, *tokenizer(head_text, add_special_tokens=False)["input_ids"]]
        shared = shared_length(head, ids)
        assert shared >= 2, "前綴至少要有一個 token 不和候選句合併"
        out.append((ids[0][: shared - 1], [x[shared - 1 :] for x in ids]))
    return out


def batches(encoded, batch_tokens):
    """依開頭長度排序後切批；每批展開後（每個候選句一列）的 token 數不超過 `batch_tokens`。"""
    order = sorted(range(len(encoded)), key=lambda i: len(encoded[i][0]))
    start = 0
    while start < len(order):
        end, rows, width = start, 0, 0
        while end < len(order):
            head, tails = encoded[order[end]]
            w = max(width, len(head) + max(len(t) for t in tails))
            if end > start and (rows + len(tails)) * w > batch_tokens:
                break
            rows, width, end = rows + len(tails), w, end + 1
        yield order[start:end]
        start = end


@torch.inference_mode()
def score(model, encoded, batch_tokens):
    """每句每個候選句尾巴的對數機率總和。

    開頭（前綴＋周邊文字）每句只過一次模型，KV cache 再複製給它的每個候選句。
    """
    device = model.device
    out = [None] * len(encoded)
    for batch in batches(encoded, batch_tokens):
        heads = [encoded[i][0] for i in batch]
        tails = [t for i in batch for t in encoded[i][1]]
        owner = torch.tensor([r for r, i in enumerate(batch) for _ in encoded[i][1]], device=device)

        # 開頭靠右對齊（左邊補齊），每句開頭的最後一個 token 才都在同一欄。
        h_width = max(len(h) for h in heads)
        h_ids = torch.zeros((len(heads), h_width), dtype=torch.long)
        h_mask = torch.zeros_like(h_ids)
        for r, h in enumerate(heads):
            h_ids[r, h_width - len(h) :] = torch.tensor(h)
            h_mask[r, h_width - len(h) :] = 1
        h_ids, h_mask = h_ids.to(device), h_mask.to(device)
        h_pos = (h_mask.cumsum(1) - 1).clamp(min=0)
        cache = model.model(input_ids=h_ids, attention_mask=h_mask, position_ids=h_pos, use_cache=True).past_key_values
        for layer in cache.layers:
            layer.keys = layer.keys.index_select(0, owner)
            layer.values = layer.values.index_select(0, owner)

        t_width = max(len(t) for t in tails)
        t_ids = torch.zeros((len(tails), t_width), dtype=torch.long)
        t_mask = torch.zeros_like(t_ids)
        for r, t in enumerate(tails):
            t_ids[r, : len(t)] = torch.tensor(t)
            t_mask[r, : len(t)] = 1
        t_ids, t_mask = t_ids.to(device), t_mask.to(device)
        t_pos = h_mask.sum(1)[owner, None] + torch.arange(t_width, device=device)
        hidden = model.model(
            input_ids=t_ids,
            attention_mask=torch.cat([h_mask[owner], t_mask], dim=1),
            position_ids=t_pos,
            past_key_values=cache,
            use_cache=False,
        ).last_hidden_state
        del cache

        # 詞彙有六萬多個，整批 logits 會把顯存撐爆；只取要算的位置，分小塊過輸出層。
        scored = t_mask.bool()
        scored[:, 0] = False
        r_idx, c_idx = scored.nonzero(as_tuple=True)
        h = hidden[r_idx, c_idx - 1]
        t = t_ids[r_idx, c_idx]
        logp = torch.cat(
            [
                -torch.nn.functional.cross_entropy(model.lm_head(hh).float(), tt, reduction="none")
                for hh, tt in zip(h.split(1024), t.split(1024))
            ]
        )
        totals = torch.zeros(len(tails), dtype=torch.double, device=device)
        totals.index_add_(0, r_idx, logp.double())
        totals = iter(totals.tolist())
        for i in batch:
            out[i] = [next(totals) for _ in encoded[i][1]]
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--model", required=True)
    ap.add_argument("--revision", required=True, help="固定的 commit，結果才能重現")
    ap.add_argument("--nbest", type=Path, required=True, help="ime-bench nbest 的輸出")
    ap.add_argument("--context", type=Path, help="distill_data.py 的 context.jsonl；沒給就不接周邊文字")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--limit", type=int, help="只打前幾句（試跑用）")
    ap.add_argument("--chunk", type=int, default=2000, help="每幾句寫入一次")
    ap.add_argument("--batch-tokens", type=int, default=8192)
    args = ap.parse_args()

    contexts = {}
    if args.context:
        for line in args.context.open(encoding="utf-8"):
            row = json.loads(line)
            contexts[row["text"]] = row["context"]
    entries = [json.loads(x) for x in args.nbest.open(encoding="utf-8")][: args.limit]
    done = set()
    if args.out.exists():
        done = {json.loads(x)["id"] for x in args.out.open(encoding="utf-8")}
    todo = [e for e in entries if e["id"] not in done]
    print(f"{len(entries):,} 句，已打 {len(done):,}，剩 {len(todo):,}", flush=True)
    if not todo:
        return

    # Windows 顯存不夠時會悄悄改用系統記憶體、慢上許多；設上限讓快取先被回收。
    torch.cuda.set_per_process_memory_fraction(0.85)
    tokenizer = AutoTokenizer.from_pretrained(args.model, revision=args.revision)
    # use_kernels=False：不從網路抓第三方 GPU kernel 來執行，結果也才只取決於鎖定的套件版本。
    model = AutoModelForCausalLM.from_pretrained(
        args.model, revision=args.revision, dtype=torch.bfloat16, device_map={"": 0}, use_kernels=False
    ).eval()

    begin = time.time()
    finished = 0
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("a", encoding="utf-8", newline="\n") as f:
        for at in range(0, len(todo), args.chunk):
            chunk = todo[at : at + args.chunk]
            values = score(model, encode(tokenizer, chunk, contexts), args.batch_tokens)
            for e, v in zip(chunk, values):
                scores = {c["text"]: x for c, x in zip(e["candidates"], v)}
                f.write(json.dumps({"id": e["id"], "scores": scores}, ensure_ascii=False) + "\n")
            f.flush()
            finished += len(chunk)
            rate = finished / (time.time() - begin)
            left = (len(todo) - finished) / rate
            print(f"{finished:,}/{len(todo):,} 句，每秒 {rate:.1f} 句，約剩 {left / 60:.0f} 分鐘", flush=True)
    print(f"顯示記憶體峰值 {torch.cuda.max_memory_allocated() / 1e9:.1f} GB")


if __name__ == "__main__":
    main()
