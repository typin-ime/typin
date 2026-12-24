# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = []
# ///
"""重排模型 v1：清理 CC-100 語料、切訓練與驗證集、建字詞表。

規格見 docs/experiments/2026-12-24-reranker-v1.md。輸入是 `fetch` 下來的 CC-100 `zh-Hant` 前段（文件之間以空行分隔），
輸出到 `--out`：

- `train.jsonl`、`valid.jsonl`：每行一份文件 `{"sentences": [...]}`，句子依原文順序。
  訓練時取句子裡標點之間的漢字串當作要打分的句子（和評測句的切法一致），前面的句子當周邊文字。
- `vocab.tsv`：「字<TAB>次數」，依次數由多到少，涵蓋訓練集 99.9% 的字次；其餘的字在模型裡是未知字。
- `stats.json`：每條規則丟掉多少行、輸入檔的 SHA-256 與參數，給實驗文件引用。

清理規則（依序套用，一行只算在第一條命中的規則）：

1. `too_short`：漢字少於 4 個（多半是導覽列、標題殘片）。
2. `not_chinese`：漢字佔文字（漢字與各種字母）不到一半；標點、數字不算，刪節號多的對話和中英混寫的句子才不會被誤刪。
3. `simplified`：含 2 個以上簡體專用字，且佔漢字 1% 以上。
4. `duplicate`：和前面某一行完全相同（網站的固定版面）。

之後在句子層級剔除評測句：句子裡任何一段標點之間的漢字串和 5 個字以上的評測句原文相同，整句丟掉
（`eval_overlap`）。2～4 個字的評測句多半是「所以」「謝謝」這類到處都有的詞，剔除它們擋不住背答案，
只會丟掉大量正常的句子。
最後一份文件可能被下載截斷，一律丟掉。
"""

import argparse
import hashlib
import json
import random
import re
from collections import Counter
from pathlib import Path

# 常見、在繁體中文裡幾乎不出現的簡體字。刻意不收繁簡共用或繁體也有的字（后、里、干、准、只、台……）。
SIMPLIFIED = set(
    "这们个说为时会对没过还进经关问觉现开动应实样东车长门马话让认间边见电机业书头无从产给员题"
    "农运钱节华区岁乐买卖亲热爱么乡师饭贵读写语讲课听视网络软脑总统国军队战败选举权议论标传递"
    "务处变压历劳办设计报纸艺专职称资负债结构组织联维护执审监测检验证续继识访谈简单复杂质价调"
    "数库层级领导发际"
)
HAN = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\U00020000-\U0003134f]")
HAN_RUN = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\U00020000-\U0003134f]+")
# 一句：到一整串句尾標點（連同收尾的引號、括號）為止；最後沒有標點的部分自成一句。
SENTENCE = re.compile(r"[^。！？；!?;…]*[。！？；!?;…]+[」』”）)]*|[^。！？；!?;…]+$")
COVERAGE = 0.999
# 剔除評測句時只看這麼長以上的評測句（見模組說明）。
MIN_EVAL_CHARS = 5


def han_count(text):
    return len(HAN.findall(text))


def line_rule(line, seen):
    """這行該被哪條規則丟掉；保留時回傳 None。`seen` 收集已保留的行，用來去重複。"""
    han = han_count(line)
    if han < 4:
        return "too_short"
    letters = sum(1 for c in line if c.isalpha())
    if han * 2 < letters:
        return "not_chinese"
    simplified = sum(1 for c in line if c in SIMPLIFIED)
    if simplified >= 2 and simplified * 100 >= han:
        return "simplified"
    if line in seen:
        return "duplicate"
    seen.add(line)
    return None


def split_sentences(line):
    return [s for s in (m.group().strip() for m in SENTENCE.finditer(line)) if s]


def overlaps_eval(sentence, eval_texts):
    return any(run in eval_texts for run in HAN_RUN.findall(sentence))


def documents(text):
    """以空行分隔的文件；最後一份可能被截斷，不回傳。"""
    doc = []
    complete = []
    for raw in text.split("\n"):
        line = raw.strip()
        if line:
            doc.append(line)
        elif doc:
            complete.append(doc)
            doc = []
    return complete


def clean(text, eval_texts, stats):
    """清理後的文件，每份是句子的清單。"""
    eval_texts = {t for t in eval_texts if len(t) >= MIN_EVAL_CHARS}
    seen = set()
    out = []
    for doc in documents(text):
        sentences = []
        for line in doc:
            stats["lines_in"] += 1
            rule = line_rule(line, seen)
            if rule:
                stats["dropped"][rule] += 1
                continue
            for s in split_sentences(line):
                if overlaps_eval(s, eval_texts):
                    stats["dropped"]["eval_overlap"] += 1
                else:
                    sentences.append(s)
        if sentences:
            out.append(sentences)
    return out


def load_eval_texts(paths):
    """評測句檔（`gold/README.md` 的格式）裡所有句子的原文。"""
    texts = set()
    for p in paths:
        p = Path(p)
        files = sorted(p.glob("*.tsv")) if p.is_dir() else [p]
        for f in files:
            for line in f.read_text(encoding="utf-8").splitlines():
                fields = line.split("\t")
                if len(fields) >= 5 and not line.startswith("#"):
                    texts.add(fields[2])
    return texts


def build_vocab(docs):
    counts = Counter()
    for doc in docs:
        for s in doc:
            counts.update(s)
    total = sum(counts.values())
    vocab = []
    covered = 0
    for ch, n in counts.most_common():
        if total and covered / total >= COVERAGE:
            break
        vocab.append((ch, n))
        covered += n
    return vocab, (covered / total if total else 0.0), total


def split(docs, fraction, seed):
    rng = random.Random(seed)
    train, valid = [], []
    for doc in docs:
        (valid if rng.random() < fraction else train).append(doc)
    return train, valid


def write_jsonl(path, docs):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        for doc in docs:
            f.write(json.dumps({"sentences": doc}, ensure_ascii=False) + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--gold", action="append", required=True, help="評測句檔或資料夾，可重複")
    ap.add_argument("--out", required=True)
    ap.add_argument("--valid-fraction", type=float, default=0.01)
    ap.add_argument("--seed", type=int, default=20261223)
    args = ap.parse_args()

    raw = Path(args.corpus).read_bytes()
    eval_texts = load_eval_texts(args.gold)
    stats = {
        "corpus": args.corpus,
        "corpus_sha256": hashlib.sha256(raw).hexdigest(),
        "corpus_bytes": len(raw),
        "eval_texts": len(eval_texts),
        "seed": args.seed,
        "valid_fraction": args.valid_fraction,
        "lines_in": 0,
        "dropped": Counter(),
    }
    docs = clean(raw.decode("utf-8", errors="ignore"), eval_texts, stats)
    train, valid = split(docs, args.valid_fraction, args.seed)
    vocab, coverage, total = build_vocab(train)

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    write_jsonl(out / "train.jsonl", train)
    write_jsonl(out / "valid.jsonl", valid)
    with open(out / "vocab.tsv", "w", encoding="utf-8", newline="\n") as f:
        for ch, n in vocab:
            f.write(f"{ch}\t{n}\n")
    stats.update(
        documents={"train": len(train), "valid": len(valid)},
        sentences={"train": sum(map(len, train)), "valid": sum(map(len, valid))},
        train_chars=total,
        train_han=sum(han_count(s) for d in train for s in d),
        vocab_size=len(vocab),
        vocab_coverage=coverage,
    )
    (out / "stats.json").write_text(
        json.dumps(stats, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(json.dumps(stats, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
