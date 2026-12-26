"""用兩份各自編的詞典替 source.tsv 標注音；兩份都標得一樣的才留下。

用法：python label.py <chewing_v4 資料夾> <小麥注音的 Source/Data 資料夾> source.tsv > labeled.tsv
輸出：source.tsv 的每一欄，加上「短句的注音」「前一句的注音（沒有把握時空白）」。
"""

import collections
import glob
import math
import os
import sys

# 這兩個字在小麥注音的單字表裡先列書面讀音；一般人打的是輕聲。
USUAL = {"們": "ㄇㄣ˙", "麼": "ㄇㄜ˙"}
RANK = {"": 0, "primary": 0, "secondary": 1, "uncommon": 2}


class Lexicon:
    """斷詞取詞頻機率乘積最高的斷法；一個詞有好幾種讀音時，取每個字最常見的讀音。"""

    def __init__(self, readings, frequency):
        """readings：詞 → 讀音（tuple）的清單；frequency：詞 → log10 機率。"""
        floor = min(frequency.values()) - 1
        share = collections.defaultdict(float)
        for word, options in readings.items():
            weight = 10 ** frequency.get(word, floor) / len(options)
            for option in options:
                for char, syllable in zip(word, option):
                    share[char, syllable] += weight
        self.words = {}
        for word, options in readings.items():
            best = max(options, key=lambda o: sum(math.log(share[p]) for p in zip(word, o)))
            self.words[word] = (frequency.get(word, floor), best)
        self.longest = max(map(len, self.words))

    def label(self, text):
        best = [(0.0, ())] + [None] * len(text)
        for start in range(len(text)):
            if best[start] is None:
                continue
            for end in range(start + 1, min(len(text), start + self.longest) + 1):
                word = self.words.get(text[start:end])
                if word is None:
                    continue
                score = best[start][0] + word[0]
                if best[end] is None or score > best[end][0]:
                    best[end] = (score, best[start][1] + word[1])
        return best[-1] and best[-1][1]


def chewing(folder):
    ranked = collections.defaultdict(dict)
    for path in sorted(glob.glob(os.path.join(folder, "dictionary", "*.rec"))):
        with open(path, encoding="utf-8") as f:
            for record in f.read().split("\n\n"):
                fields = dict(
                    line.split(":", 1) for line in record.splitlines() if ":" in line and line[0] not in "#%+"
                )
                if "F" not in fields or "Z" not in fields:
                    continue
                word, reading = fields["F"].strip(), tuple(fields["Z"].split())
                rank = RANK.get(fields.get("V", "").strip())
                if rank is not None and len(word) == len(reading):
                    ranked[word].setdefault(reading, rank)
    readings = {}
    for word, options in ranked.items():
        top = min(options.values())
        readings[word] = [r for r, rank in options.items() if rank == top]
    frequency = {}
    for name in ("tsi_unigram.arpa", "static_lm.arpa"):
        inside = False
        with open(os.path.join(folder, name), encoding="utf-8") as f:
            for line in f:
                if line.startswith("\\"):
                    if inside:
                        break
                    inside = line.startswith("\\1-grams")
                elif inside and line.strip():
                    parts = line.split()
                    frequency[parts[1]] = float(parts[0])
    return Lexicon(readings, {w: p for w, p in frequency.items() if w in readings})


def mcbopomofo(folder):
    readings = collections.defaultdict(list)
    for name, first in (("BPMFMappings.txt", 1), ("BPMFBase.txt", 1)):
        with open(os.path.join(folder, name), encoding="utf-8") as f:
            for line in f:
                parts = line.split()
                if len(parts) < 2 or parts[0].startswith("#"):
                    continue
                word = parts[0]
                reading = tuple(parts[first : first + len(word)])
                if len(reading) == len(word) and reading not in readings[word]:
                    readings[word].append(reading)
    counts = {}
    with open(os.path.join(folder, "phrase.occ"), encoding="utf-8") as f:
        for line in f:
            parts = line.split()
            if len(parts) == 2 and parts[0] in readings:
                counts[parts[0]] = int(parts[1]) + 0.5
    total = sum(counts.values())
    return Lexicon(readings, {w: math.log10(c / total) for w, c in counts.items()})


def usual(text, reading):
    return reading and tuple(USUAL.get(char, syllable) for char, syllable in zip(text, reading))


def main():
    folder_a, folder_b, source = sys.argv[1:]
    lexicons = chewing(folder_a), mcbopomofo(folder_b)
    kept = total = 0
    with open(source, encoding="utf-8") as f:
        for line in f:
            columns = line.rstrip("\n").split("\t")
            total += 1

            def agreed(text):
                a, b = (usual(text, lexicon.label(text)) for lexicon in lexicons)
                if a != b and text == columns[4]:
                    show = [f"{c}:{x}/{y}" for c, x, y in zip(text, a or "?" * 99, b or "?" * 99) if x != y]
                    print(text, *show, file=sys.stderr)
                return " ".join(a) if a and a == b else ""

            reading = agreed(columns[4])
            if reading:
                kept += 1
                before = agreed(columns[3]) if columns[3] else ""
                print(*columns, reading, before, sep="\t")
    print(f"{kept} / {total}", file=sys.stderr)


if __name__ == "__main__":
    main()
