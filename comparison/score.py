"""計分。規則寫在 README.md，在第一次正式測試之前就固定。

用法：python score.py questions.tsv 結果資料夾 [--wrong]
      python score.py --wiring ../gold/regression.tsv 結果資料夾
結果資料夾裡每個輸入法一個 <名稱>.tsv，欄位：編號、方式、前一句送出的字、題目送出的字。
"""

import math
import os
import sys

from typing_keys import questions, rows, wiring

# 同一個字的不同寫法；左邊的一律看成右邊的。
VARIANTS = str.maketrans(dict((
    "臺台 裏裡 着著 秘祕 牀床 爲為 啓啟 羣群 綫線 麪麵 衆眾 峯峰 濶闊 僞偽 衞衛 鷄雞 踪蹤 汚污 脚腳 "
    "却卻 麽麼 説說 産產 强強 温溫 毁毀 眞真 内內 録錄 晒曬 沈沉 汙污 泄洩 擡抬 癡痴 竈灶 糉粽 脣唇 喫吃 檐簷 "
    "踊踴 鉢缽 棱稜 痹痺 皁皂 繮韁 嫺嫻").split()))

REFERENCE = "typin"
Z = 1.959964
# 規則是照四個對象訂的，所以門檻從 0.05 除以 4；後來少測一個，門檻不變。
THRESHOLD = 0.05 / 4


def same(text):
    return text.strip().translate(VARIANTS).replace("甚麼", "什麼")


def distance(a, b):
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        left, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            left, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, left + (x != y))
    return row[-1]


def wilson(right, total):
    p = right / total
    middle = p + Z * Z / (2 * total)
    spread = Z * math.sqrt(p * (1 - p) / total + Z * Z / (4 * total * total))
    return tuple((middle + sign * spread) / (1 + Z * Z / total) for sign in (-1, 1))


def paired(only_a, only_b):
    """McNemar 精確檢定，雙尾。"""
    n = only_a + only_b
    if n == 0:
        return 1.0
    return min(1.0, 2 * sum(math.comb(n, k) for k in range(min(only_a, only_b) + 1)) / 2**n)


def load(folder, expected):
    results = {}
    for file in sorted(os.listdir(folder)):
        if not file.endswith(".tsv"):
            continue
        # 空的欄位也要留著，所以不用 rows()。
        with open(os.path.join(folder, file), encoding="utf-8-sig") as f:
            got = [line.rstrip("\r\n").split("\t") for line in f]
        answers = {(row[0], row[1]): row[3] for row in got}
        if len(answers) != len(got) or set(answers) != expected:
            sys.exit(f"{file}：題目不齊或重複")
        results[file[:-4]] = answers
    return results


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    arguments = [a for a in sys.argv[1:] if not a.startswith("--")]
    source = (wiring if "--wiring" in sys.argv else questions)(arguments[0])
    text = {row[0]: row[4] for row in source}
    kind = {row[0]: row[1] for row in source}
    expected = {(row[0], "single") for row in source} | {(row[0], "after") for row in source if row[2]}
    results = load(arguments[1], expected)
    right = {name: {key: same(got[key]) == same(text[key[0]]) for key in expected} for name, got in results.items()}

    groups = [("主要題", lambda k: k not in ("聊天",)), ("健康", lambda k: k == "健康"),
              ("藝文", lambda k: k == "藝文"), ("聊天", lambda k: k == "聊天")]
    for mode, title in (("single", "單句"), ("after", "接著打")):
        for group, wanted in groups:
            keys = sorted(k for k in expected if k[1] == mode and wanted(kind[k[0]]))
            if not keys:
                continue
            print(f"\n### {title}・{group}（{len(keys)} 題）\n")
            print("| 輸入法 | 整句全對 | 95% 區間 | 錯字率 | 只有它對 | 只有 Typin 對 | p | 差距 |")
            print("|---|---|---|---|---|---|---|---|")
            for name in sorted(results, key=lambda n: -sum(right[n][k] for k in keys)):
                count = sum(right[name][k] for k in keys)
                low, high = wilson(count, len(keys))
                errors = sum(distance(same(results[name][k]), same(text[k[0]])) for k in keys)
                errors /= sum(len(text[k[0]]) for k in keys)
                line = f"| {name} | {count / len(keys):.1%}（{count}） | {low:.1%}–{high:.1%} | {errors:.2%} |"
                if name == REFERENCE or REFERENCE not in results:
                    print(line + " | | | |")
                    continue
                theirs = sum(right[name][k] and not right[REFERENCE][k] for k in keys)
                ours = sum(right[REFERENCE][k] and not right[name][k] for k in keys)
                p = paired(theirs, ours)
                verdict = "分不出高下" if p >= THRESHOLD else "它比較準" if theirs > ours else "Typin 比較準"
                print(line + f" {theirs} | {ours} | {p:.2g} | {verdict} |")

    if "--wrong" in sys.argv:
        for name, got in results.items():
            print(f"\n### {name} 答錯的題目\n")
            for key in sorted(expected, key=lambda k: (k[1] != "single", k[0])):
                if not right[name][key]:
                    print(f"- {key[0]} {key[1]}：{text[key[0]]} → {got[key]}")


if __name__ == "__main__":
    main()
