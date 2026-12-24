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
"""`common.py` 與 `pretrain.py` 的測試：`uv run --script test_train.py`。"""

import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

from common import BOS, END_PUNCT, PAD, UNK, CharLM, Config, Vocab, batch_tensor, score_texts
from pretrain import Corpus, losses

CPU = torch.device("cpu")


def vocab_of(chars):
    return Vocab(chars)


class VocabTest(unittest.TestCase):
    def test_encodes_known_unknown_and_astral_characters(self):
        v = vocab_of("的是𠀀")
        self.assertEqual(v.encode("是的𠀀罕").tolist(), [4, 3, 5, UNK])
        self.assertEqual(len(v), 6)

    def test_loads_vocab_tsv_including_unusual_characters(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "vocab.tsv"
            p.write_text("，\t9\n \t5\n\u2028\t3\n的\t2\n", encoding="utf-8")
            v = Vocab.load(p)
        self.assertEqual(v.chars, ["，", " ", "\u2028", "的"])


class CorpusTest(unittest.TestCase):
    def corpus(self):
        docs = [["甲一。", "甲二。", "甲三。"], ["乙一。", "乙二。"]]
        v = vocab_of("甲乙一二三。")
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "train.jsonl"
            p.write_text("".join(json.dumps({"sentences": x}) + "\n" for x in docs), encoding="utf-8")
            return Corpus.build(p, v), v

    def decode(self, v, seq):
        return "".join(v.chars[i - 3] for i in seq)

    def test_context_stays_inside_the_document(self):
        c, v = self.corpus()
        seqs, targets = c.sample(np.array([3, 2, 0]), np.array([2, 2, 1]), max_len=64)
        self.assertEqual([self.decode(v, s) for s in seqs], ["乙一。", "甲一。甲二。甲三。", "甲一。"])
        self.assertEqual(targets, [3, 3, 3])

    def test_long_samples_are_cut_from_the_left(self):
        c, v = self.corpus()
        seqs, targets = c.sample(np.array([2]), np.array([2]), max_len=5)
        self.assertEqual(self.decode(v, seqs[0]), "。甲三。")
        self.assertEqual(targets, [3])


class ModelTest(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(0)
        self.vocab = vocab_of("的是市場，。")
        self.model = CharLM(Config(len(self.vocab), dim=32, layers=2, heads=2, ff=64, max_len=32)).eval()

    def test_model_is_causal(self):
        ids = torch.tensor([[BOS, 3, 4, 5, 6]])
        other = ids.clone()
        other[0, 4] = 8
        with torch.no_grad():
            a, b = self.model(ids), self.model(other)
        self.assertTrue(torch.allclose(a[0, :4], b[0, :4], atol=1e-6))

    def test_score_is_characters_plus_ending_punctuation(self):
        ids = torch.tensor([[BOS, 5, 6]])
        with torch.no_grad():
            logp = torch.log_softmax(self.model(ids), dim=-1)[0]
        end = torch.logsumexp(logp[2, self.vocab.known_ids(END_PUNCT)], dim=0)
        expected = float(logp[0, 5] + logp[1, 6] + end)
        got = score_texts(self.model, self.vocab, ["市場", "是"], CPU)
        self.assertAlmostEqual(got[0], expected, places=4)
        self.assertEqual(len(got), 2)

    def test_surrounding_text_is_read_but_not_scored(self):
        ids = torch.tensor([[BOS, 3, 7, 5, 6]])
        with torch.no_grad():
            logp = torch.log_softmax(self.model(ids), dim=-1)[0]
        end = torch.logsumexp(logp[4, self.vocab.known_ids(END_PUNCT)], dim=0)
        expected = float(logp[2, 5] + logp[3, 6] + end)
        got = score_texts(self.model, self.vocab, ["市場", "是"], CPU, contexts=["的，", ""])
        self.assertAlmostEqual(got[0], expected, places=4)
        self.assertAlmostEqual(got[1], score_texts(self.model, self.vocab, ["是"], CPU)[0], places=4)

    def test_target_loss_counts_only_the_last_sentence(self):
        ids = batch_tensor([np.array([3, 4, 5]), np.array([6])], CPU)
        self.assertEqual(ids[1].tolist(), [BOS, 6, PAD, PAD])
        with torch.no_grad():
            full = losses(self.model, ids)
            last1 = losses(self.model, ids, targets=[1, 1])
            logp = torch.log_softmax(self.model(ids[:, :-1]), dim=-1)
        manual = -(logp[0, 2, 5] + logp[1, 0, 6]) / 2
        self.assertAlmostEqual(float(last1), float(manual), places=4)
        self.assertNotAlmostEqual(float(full), float(last1), places=3)


if __name__ == "__main__":
    unittest.main()
