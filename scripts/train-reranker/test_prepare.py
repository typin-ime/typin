"""`prepare.py` 的測試：`uv run --no-project python -m unittest discover scripts/train-reranker`。"""

import unittest
from collections import Counter

from prepare import build_vocab, clean, split, split_sentences


def run(text, eval_texts=()):
    stats = {"lines_in": 0, "dropped": Counter()}
    return clean(text, set(eval_texts), stats), stats


class CleanTest(unittest.TestCase):
    def test_each_rule_drops_what_it_names(self):
        text = "\n".join(
            [
                "導覽",  # too_short
                "Star Wars: Galaxy of Heroes 哈啦板討論區",  # not_chinese
                "这个问题我们还没有讨论过。",  # simplified
                "今天天氣很好，我們去散步。",
                "今天天氣很好，我們去散步。",  # duplicate
                "",
            ]
        )
        docs, stats = run(text)
        self.assertEqual(docs, [["今天天氣很好，我們去散步。"]])
        self.assertEqual(
            stats["dropped"],
            {"too_short": 1, "not_chinese": 1, "simplified": 1, "duplicate": 1},
        )
        self.assertEqual(stats["lines_in"], 5)

    def test_punctuation_and_mixed_english_do_not_count_against_chinese(self):
        lines = ["「嗚！……不……不……我沒有……是……", "google主張java API的實作方式無法計入著作權保護。"]
        docs, stats = run("\n".join(lines) + "\n\n")
        self.assertEqual(stats["dropped"], {})
        self.assertEqual(len(docs[0]), 6)

    def test_a_single_simplified_character_is_tolerated(self):
        docs, _ = run("他說這件事无法再拖下去了。\n\n")
        self.assertEqual(docs, [["他說這件事无法再拖下去了。"]])

    def test_sentences_containing_an_eval_sentence_are_dropped(self):
        text = "昨天下雨。版本更新了，請重新啟動。我們出門吧！\n\n"
        docs, stats = run(text, eval_texts={"版本更新了"})
        self.assertEqual(docs, [["昨天下雨。", "我們出門吧！"]])
        self.assertEqual(stats["dropped"]["eval_overlap"], 1)
        # 只是包含評測句的一部分不算。
        docs, _ = run(text, eval_texts={"版本更新"})
        self.assertEqual(len(docs[0]), 3)

    def test_short_eval_sentences_are_common_words_and_not_dropped(self):
        docs, stats = run("所以，我們出門吧。\n\n", eval_texts={"所以"})
        self.assertEqual(docs, [["所以，我們出門吧。"]])
        self.assertEqual(stats["dropped"]["eval_overlap"], 0)

    def test_the_last_document_may_be_cut_and_is_dropped(self):
        docs, _ = run("第一份文件的內容。\n\n第二份文件被截")
        self.assertEqual(docs, [["第一份文件的內容。"]])

    def test_documents_keep_their_order_and_boundaries(self):
        docs, _ = run("甲文件第一行。\n甲文件第二行。\n\n乙文件只有一行。\n\n")
        self.assertEqual(docs, [["甲文件第一行。", "甲文件第二行。"], ["乙文件只有一行。"]])


class SentenceTest(unittest.TestCase):
    def test_splits_after_sentence_ending_punctuation_only(self):
        self.assertEqual(
            split_sentences("你好，今天去哪？我想去市場！好；走吧"),
            ["你好，今天去哪？", "我想去市場！", "好；", "走吧"],
        )

    def test_ellipses_and_closing_quotes_stay_with_their_sentence(self):
        self.assertEqual(
            split_sentences("「嗚！……不……我沒有……"),
            ["「嗚！……", "不……", "我沒有……"],
        )
        self.assertEqual(
            split_sentences("他說：「好啊！」然後走了。（見上文。）"),
            ["他說：「好啊！」", "然後走了。", "（見上文。）"],
        )


class VocabTest(unittest.TestCase):
    def test_vocab_is_ordered_by_count_and_stops_at_coverage(self):
        docs = [["的" * 9980 + "是" * 19 + "罕"]]
        vocab, coverage, total = build_vocab(docs)
        self.assertEqual([c for c, _ in vocab], ["的", "是"])
        self.assertEqual(total, 10000)
        self.assertAlmostEqual(coverage, 0.9999)


class SplitTest(unittest.TestCase):
    def test_split_is_deterministic_and_disjoint(self):
        docs = [[str(i)] for i in range(1000)]
        a = split(docs, 0.1, seed=1)
        self.assertEqual(a, split(docs, 0.1, seed=1))
        self.assertEqual(len(a[0]) + len(a[1]), 1000)
        self.assertTrue(50 < len(a[1]) < 150)


if __name__ == "__main__":
    unittest.main()
