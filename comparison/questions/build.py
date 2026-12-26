"""合併標好的短句與聊天句，寫成固定的題目 questions.tsv。

用法：python build.py labeled.tsv > questions.tsv
欄位：編號、類型、前一句、前一句的注音、題目、題目的注音。前一句沒有把握時兩欄都空白。
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def rows(path):
    with open(path, encoding="utf-8") as f:
        return [line.rstrip("\n").split("\t") for line in f if not line.startswith("#")]


def main():
    rejected = {row[0] for row in rows(os.path.join(HERE, "rejected.tsv"))}
    questions = []
    for kind, _, _, before, text, reading, before_reading in rows(sys.argv[1]):
        if text in rejected:
            continue
        usable = before_reading and before not in rejected
        questions.append((kind, before if usable else "", before_reading if usable else "", text, reading))
    chat = rows(os.path.join(HERE, "chat.tsv"))
    for first, second in zip(chat[::2], chat[1::2]):
        questions += [("聊天", "", "", *first), ("聊天", *first, *second)]
    print("# 固定的題目；測試開始之後不再修改。欄位：編號、類型、前一句、前一句的注音、題目、題目的注音")
    for number, row in enumerate(questions, 1):
        print(f"q{number:04}", *row, sep="\t")


if __name__ == "__main__":
    main()
