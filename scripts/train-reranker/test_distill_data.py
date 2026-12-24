"""`distill_data.py` 的測試：`uv run --no-project python -m unittest discover -s scripts/train-reranker -p "test_d*.py"`。"""

import unittest

from distill_data import HAN_RUN, MAX_CONTEXT, pick, sample


class PickTest(unittest.TestCase):
    def test_context_is_previous_sentences_plus_the_text_before_the_run(self):
        doc = ["昨天下雨。", "今天放晴，我們去市場吧。"]
        run = list(HAN_RUN.finditer(doc[1]))[1]
        self.assertEqual(run.group(), "我們去市場吧")
        self.assertEqual(pick(doc, 1, run, 0), "")
        self.assertEqual(pick(doc, 1, run, 1), "昨天下雨。今天放晴，")
        self.assertEqual(pick(doc, 1, run, 2), "昨天下雨。今天放晴，", "never crosses the document start")

    def test_context_keeps_only_the_nearest_characters(self):
        doc = ["遠" + "字" * MAX_CONTEXT + "。", "近處的句子。"]
        run = next(HAN_RUN.finditer(doc[1]))
        context = pick(doc, 1, run, 1)
        self.assertEqual(len(context), MAX_CONTEXT)
        self.assertNotIn("遠", context)


class SampleTest(unittest.TestCase):
    def test_samples_are_unique_runs_of_allowed_length_and_skip_eval_texts(self):
        docs = [["好。", "版本更新了，請重新啟動。"], ["我們出門吧！"] * 5]
        got = sample(docs, count=100, eval_texts={"版本更新了"}, seed=1)
        self.assertEqual(set(got), {"請重新啟動", "我們出門吧"})

    def test_sampling_is_reproducible(self):
        docs = [[f"第{i}句的內容，接著還有{i}。" for i in range(50)]]
        self.assertEqual(sample(docs, 20, set(), seed=3), sample(docs, 20, set(), seed=3))


if __name__ == "__main__":
    unittest.main()
