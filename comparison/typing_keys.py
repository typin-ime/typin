"""把題目換成要打的鍵，讓每個輸入法收到一模一樣的按鍵。

用法：python typing_keys.py questions.tsv > typing.tsv
      python typing_keys.py --wiring ../gold/regression.tsv > typing.tsv   （只用來確認線路接對）
欄位：編號、方式（single 或 after）、前一句的按鍵、題目的按鍵。
single 直接打題目；after 先打前一句並送出，再接著打題目。每個音節都打聲調，一聲按空白鍵。
"""

import sys

KEYS = dict(zip(
    "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙㄧㄨㄩㄚㄛㄜㄝㄞㄟㄠㄡㄢㄣㄤㄥㄦˊˇˋ˙",
    "1qaz2wsxedcrfv5tgbyhnujm8ik,9ol.0p;/-6347"))


def keys(zhuyin):
    out = ""
    for syllable in zhuyin.split():
        typed = "".join(KEYS[symbol] for symbol in syllable)
        out += typed if typed[-1] in "6347" else typed + " "
    return out


def rows(path):
    with open(path, encoding="utf-8") as f:
        return [line.rstrip("\n").split("\t") for line in f if line.strip() and not line.startswith("#")]


def questions(path):
    """編號、類型、前一句、前一句的注音、題目、題目的注音。"""
    return rows(path)


def wiring(path):
    """回歸句只有單句，拿上一行當前一句。"""
    sentences = [(row[0], row[2], row[3]) for row in rows(path)]
    before = [("", "", "")] + sentences
    return [(id, "接線", b[1], b[2], text, zhuyin) for b, (id, text, zhuyin) in zip(before, sentences)]


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    source = wiring(sys.argv[2]) if sys.argv[1] == "--wiring" else questions(sys.argv[1])
    for id, _, _, _, _, zhuyin in source:
        print(id, "single", "", keys(zhuyin), sep="\t")
    for id, _, before, before_zhuyin, _, zhuyin in source:
        if before:
            print(id, "after", keys(before_zhuyin), keys(zhuyin), sep="\t")


if __name__ == "__main__":
    main()
