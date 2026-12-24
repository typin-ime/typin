# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["torch>=2.6", "numpy"]
#
# [[tool.uv.index]]
# name = "pytorch-cu126"
# url = "https://download.pytorch.org/whl/cu126"
# explicit = true
#
# [tool.uv.sources]
# torch = { index = "pytorch-cu126" }
# ///
"""`distill.py` 的測試：`uv run --script test_distill.py`。"""

import unittest
from types import SimpleNamespace

import numpy as np
import torch

from common import BOS, END_PUNCT, CharLM, Config, Vocab, score_texts
from distill import distill_loss, is_valid

CPU = torch.device("cpu")


class DistillLossTest(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(0)
        self.vocab = Vocab("的是市場，。")
        self.model = CharLM(Config(len(self.vocab), dim=32, layers=2, heads=2, ff=64, max_len=32)).eval()
        self.end_ids = torch.tensor(self.vocab.known_ids(END_PUNCT))
        # 兩句，候選句數不同；第二句有周邊文字。
        # 每句：周邊文字、候選句、老師分數、n-gram 分數（自然對數）。
        self.raw = [
            ("", ["市場", "是的", "的是"], [-1.0, -3.0, -2.0], [-2.0, -1.0, -6.0]),
            ("的，", ["市", "是"], [-5.0, -4.0], [-1.0, -3.0]),
        ]
        self.samples = [
            (
                f"s{i}",
                self.vocab.encode(c),
                [self.vocab.encode(t) for t in texts],
                np.array(t, dtype=np.float32),
                np.array(g, dtype=np.float32),
            )
            for i, (c, texts, t, g) in enumerate(self.raw)
        ]

    def loss(self, temperature=1.0, lm_weight=0.0, ngram_weight=0.0, teacher_ngram_weight=0.0):
        args = SimpleNamespace(
            temperature=temperature,
            lm_weight=lm_weight,
            ngram_weight=ngram_weight,
            teacher_ngram_weight=teacher_ngram_weight,
        )
        with torch.no_grad():
            return distill_loss(self.model, self.samples, args, self.end_ids, CPU)

    def expected_kl(self, w_student, w_teacher):
        expected = 0.0
        for ctx, texts, teacher, ngram in self.raw:
            g = torch.tensor(ngram)
            s = torch.tensor(score_texts(self.model, self.vocab, texts, CPU, contexts=[ctx] * len(texts)))
            ls = torch.log_softmax(s + w_student * g, 0)
            lt = torch.log_softmax(torch.tensor(teacher) + w_teacher * g, 0)
            expected += float((lt.exp() * (lt - ls)).sum())
        return expected / len(self.raw)

    def test_kl_is_between_teacher_and_student_distributions_per_sentence(self):
        _, kl, _, _ = self.loss()
        self.assertAlmostEqual(float(kl), self.expected_kl(0.0, 0.0), places=4)

    def test_both_sides_can_add_ngram_scores_before_comparing(self):
        _, kl, _, _ = self.loss(ngram_weight=0.6, teacher_ngram_weight=0.8)
        self.assertAlmostEqual(float(kl), self.expected_kl(0.6, 0.8), places=4)

    def test_language_model_row_follows_the_combined_teacher_ranking(self):
        # 老師＋3 倍 n-gram：第一句「是的」-6 勝過「市場」-7，首選改變，語言模型損失也跟著改。
        _, _, lm0, _ = self.loss()
        _, _, lm3, _ = self.loss(teacher_ngram_weight=3.0)
        self.assertNotAlmostEqual(float(lm0), float(lm3), places=4)

    def test_language_model_loss_reads_the_teachers_first_choice(self):
        # 第一句老師首選「市場」，第二句「是」（周邊文字「的，」也計入）。
        ids = [[BOS, 5, 6], [BOS, 3, 7, 4]]
        with torch.no_grad():
            total, count = 0.0, 0
            for row in ids:
                x = torch.tensor([row])
                logp = torch.log_softmax(self.model(x), dim=-1)[0]
                total -= float(sum(logp[j, row[j + 1]] for j in range(len(row) - 1)))
                count += len(row) - 1
        _, _, lm, _ = self.loss()
        self.assertAlmostEqual(float(lm), total / count, places=4)

    def test_total_adds_weighted_language_model_loss(self):
        total, kl, lm, agree = self.loss(lm_weight=0.5)
        self.assertAlmostEqual(float(total), float(kl + 0.5 * lm), places=5)
        self.assertIn(agree, (0, 1, 2))


class SplitTest(unittest.TestCase):
    def test_validation_split_is_stable_and_about_the_requested_size(self):
        ids = [f"cv-{i:06x}" for i in range(20000)]
        picked = [i for i in ids if is_valid(i, 0.02)]
        self.assertEqual(picked, [i for i in ids if is_valid(i, 0.02)])
        self.assertAlmostEqual(len(picked) / len(ids), 0.02, delta=0.005)


if __name__ == "__main__":
    unittest.main()
