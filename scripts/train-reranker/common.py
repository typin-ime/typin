"""重排模型 v1 共用的部分：字詞表、編碼與模型。

模型是以字為單位的因果 transformer（pre-LN、學習式位置向量、輸出層和字向量共用權重），
規格見 docs/experiments/2026-12-24-reranker-v1.md。
"""

from dataclasses import asdict, dataclass
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

PAD, BOS, UNK = 0, 1, 2
SPECIALS = 3
# 打分時「漢字串在這裡結束」的機率：下一個字是這些標點之一的機率總和（評測句都切在標點處）。
END_PUNCT = "，。！？；：、」』）…"


class Vocab:
    """`prepare.py` 產生的 `vocab.tsv`：第 i 行的字編號為 i + SPECIALS，其餘的字都是 UNK。"""

    def __init__(self, chars):
        self.chars = list(chars)
        self.table = np.full(0x110000, UNK, dtype=np.uint16)
        for i, c in enumerate(self.chars):
            self.table[ord(c)] = i + SPECIALS

    @classmethod
    def load(cls, path):
        chars = []
        # 不用 splitlines：它把 U+2028 這類字元也當換行。
        for line in Path(path).read_text(encoding="utf-8").split("\n"):
            if line:
                ch, _, _ = line.rpartition("\t")
                chars.append(ch)
        return cls(chars)

    def __len__(self):
        return len(self.chars) + SPECIALS

    def encode(self, text):
        return self.table[np.frombuffer(text.encode("utf-32-le"), dtype=np.uint32)]

    def known_ids(self, chars):
        return [int(self.table[ord(c)]) for c in chars if self.table[ord(c)] != UNK]


@dataclass
class Config:
    vocab: int
    dim: int = 256
    layers: int = 5
    heads: int = 4
    ff: int = 1024
    max_len: int = 192


class Block(nn.Module):
    def __init__(self, c):
        super().__init__()
        self.heads = c.heads
        self.ln1 = nn.LayerNorm(c.dim)
        self.qkv = nn.Linear(c.dim, 3 * c.dim)
        self.proj = nn.Linear(c.dim, c.dim)
        self.ln2 = nn.LayerNorm(c.dim)
        self.up = nn.Linear(c.dim, c.ff)
        self.down = nn.Linear(c.ff, c.dim)

    def forward(self, x):
        b, t, d = x.shape
        q, k, v = self.qkv(self.ln1(x)).view(b, t, 3, self.heads, d // self.heads).permute(2, 0, 3, 1, 4)
        # 補齊用的 PAD 都在序列尾端，因果遮罩已保證真正的字不會看到它們。
        a = F.scaled_dot_product_attention(q, k, v, is_causal=True)
        x = x + self.proj(a.transpose(1, 2).reshape(b, t, d))
        return x + self.down(F.gelu(self.up(self.ln2(x))))


class CharLM(nn.Module):
    def __init__(self, config):
        super().__init__()
        self.config = config
        self.tok = nn.Embedding(config.vocab, config.dim)
        self.pos = nn.Embedding(config.max_len, config.dim)
        self.blocks = nn.ModuleList(Block(config) for _ in range(config.layers))
        self.ln = nn.LayerNorm(config.dim)
        for m in self.modules():
            if isinstance(m, (nn.Linear, nn.Embedding)):
                nn.init.normal_(m.weight, std=0.02)
            if isinstance(m, nn.Linear):
                nn.init.zeros_(m.bias)

    def features(self, ids):
        """輸出層之前的向量；只需要部分位置的 logits 時先取這個，省顯存。"""
        x = self.tok(ids) + self.pos(torch.arange(ids.shape[1], device=ids.device))
        for block in self.blocks:
            x = block(x)
        return self.ln(x)

    def logits(self, features):
        return features @ self.tok.weight.T

    def forward(self, ids):
        return self.logits(self.features(ids))

    def parameters_count(self):
        return sum(p.numel() for p in self.parameters())


def save(path, model, vocab_path, extra):
    torch.save(
        {"config": asdict(model.config), "state": model.state_dict(), "vocab": str(vocab_path), **extra},
        path,
    )


def load(path, device):
    ckpt = torch.load(path, map_location=device, weights_only=False)
    model = CharLM(Config(**ckpt["config"])).to(device)
    model.load_state_dict(ckpt["state"])
    model.eval()
    return model, ckpt


def batch_tensor(seqs, device):
    """每個序列前面加 BOS、右邊補 PAD。"""
    width = max(len(s) for s in seqs) + 1
    out = np.zeros((len(seqs), width), dtype=np.int64)
    out[:, 0] = BOS
    for i, s in enumerate(seqs):
        out[i, 1 : len(s) + 1] = s
    return torch.from_numpy(out).to(device)


def pair_batch(contexts, texts, device):
    """BOS＋周邊文字＋漢字串的批次（都已編碼），回傳 token、周邊文字長度與漢字串長度。"""
    ids = batch_tensor([np.concatenate([c, t]) for c, t in zip(contexts, texts)], device)
    ctx_lens = torch.tensor([len(c) for c in contexts], device=device)
    text_lens = torch.tensor([len(t) for t in texts], device=device)
    return ids, ctx_lens, text_lens


def pair_scores(model, ids, ctx_lens, text_lens, end_ids, lm_rows=None):
    """每列的 log P(漢字串＋句尾標點 | BOS＋周邊文字)，自然對數；可微分。

    `ids` 第 0 欄是 BOS，接著周邊文字、漢字串；位置 j 的輸出預測第 j + 1 個 token，
    所以漢字串由位置 ctx_len … ctx_len + text_len - 1 預測，句尾標點由位置 ctx_len + text_len 預測。
    只對這些位置過輸出層。給了 `lm_rows` 時另外回傳那幾列所有 token 的平均語言模型損失。
    """
    h = model.features(ids)
    rows = torch.arange(len(ids), device=ids.device)
    k = torch.arange(int(text_lens.max()) + 1, device=ids.device)
    pos = (ctx_lens[:, None] + k[None, :]).clamp(max=ids.shape[1] - 1)
    logp = torch.log_softmax(model.logits(h[rows[:, None], pos]).float(), dim=-1)
    target = ids[rows[:, None], (pos + 1).clamp(max=ids.shape[1] - 1)]
    chars = logp.gather(2, target[:, :, None]).squeeze(2)
    chars = (chars * (k[None, :] < text_lens[:, None])).sum(dim=1)
    end = torch.logsumexp(logp[rows, text_lens][:, end_ids], dim=-1)
    scores = chars + end
    if lm_rows is None:
        return scores
    gold = ids[lm_rows, 1:]
    nll = F.cross_entropy(model.logits(h[lm_rows, :-1]).float().transpose(1, 2), gold, ignore_index=PAD)
    return scores, nll


@torch.inference_mode()
def score_texts(model, vocab, texts, device, contexts=None, batch_size=1024):
    """每個漢字串的 log P(字串＋句尾標點 | BOS＋周邊文字)，自然對數；沒給 `contexts` 就沒有周邊文字。"""
    end_ids = torch.tensor(vocab.known_ids(END_PUNCT), device=device)
    encoded = [vocab.encode(t) for t in texts]
    ctx = [vocab.encode(c) for c in contexts] if contexts else [encoded[0][:0]] * len(texts)
    order = sorted(range(len(texts)), key=lambda i: len(ctx[i]) + len(encoded[i]))
    out = [0.0] * len(texts)
    for start in range(0, len(order), batch_size):
        idx = order[start : start + batch_size]
        batch = pair_batch([ctx[i] for i in idx], [encoded[i] for i in idx], device)
        with torch.autocast(device.type, dtype=torch.bfloat16, enabled=device.type == "cuda"):
            scores = pair_scores(model, *batch, end_ids)
        for i, s in zip(idx, scores.tolist()):
            out[i] = s
    return out
