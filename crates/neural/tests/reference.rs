//! 和 PyTorch 算的分數比對：`tests/data` 由 `scripts/train-reranker/export.py --tiny` 產生。

use ime_neural::Model;

fn tiny() -> Model {
    Model::load(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tiny.bin")).unwrap()
}

fn reference() -> Vec<(String, String, f32)> {
    let text = include_str!("data/tiny-reference.tsv");
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut f = l.split('\t');
            let (c, t, s) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
            (c.to_string(), t.to_string(), s.parse().unwrap())
        })
        .collect()
}

#[test]
fn scores_match_pytorch() {
    let model = tiny();
    for (context, text, want) in reference() {
        let ctx = model.context(&context, 8);
        let got = model.score(&ctx, &[&text])[0].unwrap();
        assert!(
            (got - want).abs() < 1e-3,
            "「{context}」+「{text}」：{got} ≠ {want}"
        );
    }
}

#[test]
fn a_batch_scores_each_candidate_as_if_alone() {
    let model = tiny();
    let ctx = model.context("今天放晴，", 8);
    let texts = ["我們去市場吧", "市場", "是", "我們去是場吧"];
    let batch = model.score(&ctx, &texts);
    for (text, got) in texts.iter().zip(batch) {
        let alone = model.score(&ctx, &[text])[0].unwrap();
        assert!((got.unwrap() - alone).abs() < 1e-4, "{text}");
    }
}

#[test]
fn candidates_that_do_not_fit_or_are_empty_get_no_score() {
    let model = tiny();
    assert_eq!(model.max_len(), 24);
    let ctx = model.context(
        "的的的的的的的的的的的的的的的的的的的的的的的的的的的的",
        8,
    );
    assert_eq!(ctx.len(), 24 - 8, "周邊文字從左邊截掉，留 8 個位置");
    let scores = model.score(&ctx, &["市場", "", "我們去市場吧今天放晴"]);
    assert!(scores[0].is_some());
    assert_eq!(scores[1], None);
    assert_eq!(scores[2], None);
}

mod prefix_cache {
    use ime_neural::{Model, PrefixCache, Scored};

    fn tiny() -> Model {
        super::tiny()
    }

    fn assert_same(model: &Model, cache: &mut PrefixCache, candidates: &[&str]) {
        let direct = model.score(cache.context(), candidates);
        let cached = cache.score(model, candidates);
        for ((c, a), b) in candidates.iter().zip(direct).zip(cached) {
            match (a, b) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 1e-4, "「{c}」：{a} ≠ {b}"),
                (a, b) => assert_eq!(a, b, "「{c}」"),
            }
        }
    }

    #[test]
    fn scores_match_scoring_without_the_cache_while_typing() {
        let model = tiny();
        let mut cache = PrefixCache::new(model.context("今天放晴，", 8));
        // 模擬一個字一個字打出「我們去市場吧」，每次的候選句有的延續、有的換字。
        let rounds: [&[&str]; 6] = [
            &["我", "的"],
            &["我們", "我的", "的們"],
            &["我們去", "我的去", "我們是"],
            &["我們去市", "我們去是", "我的去市"],
            &["我們去市場", "我們去是場", "我們去市晴"],
            &["我們去市場吧", "我們去是場吧", "我們去市場", "罕見字"],
        ];
        for candidates in rounds {
            assert_same(&model, &mut cache, candidates);
        }
    }

    #[test]
    fn only_characters_not_yet_in_the_tree_are_computed() {
        let model = tiny();
        let mut cache = PrefixCache::new(model.context("", 8));
        cache.score(&model, &["我們去", "我們是"]);
        assert_eq!(cache.computed(), 4, "「我們」兩個候選句共用，只算一次");
        cache.score(&model, &["我們去市", "我們是市"]);
        assert_eq!(cache.computed(), 2, "每個候選句只多算最後一個字");
        cache.score(&model, &["我們去"]);
        assert_eq!(cache.computed(), 0, "倒退回原本的字首不必重算");
    }

    #[test]
    fn nodes_unused_for_two_rounds_are_reclaimed() {
        let model = tiny();
        let mut cache = PrefixCache::new(model.context("", 8));
        cache.score(&model, &["我們去市場"]);
        assert_eq!(cache.nodes(), 5);
        cache.score(&model, &["今天"]);
        assert_eq!(cache.nodes(), 7, "上一次用過的還留著");
        cache.score(&model, &["今天放晴"]);
        assert_eq!(cache.nodes(), 4, "「我們去市場」兩次沒用到，收掉");
        assert_same(&model, &mut cache, &["我們去市場", "今天放晴吧"]);
    }

    #[test]
    fn a_limit_defers_later_candidates_that_need_too_many_new_characters() {
        let model = tiny();
        let mut cache = PrefixCache::new(model.context("", 8));
        // 「我們去」3 字、「今天放晴」4 字、「我們是」只多 1 字。
        let scores = cache.score_within(&model, &["我們去", "今天放晴", "我們是"], 4);
        assert_eq!(cache.computed(), 4);
        assert!(matches!(scores[0], Scored::Logp(_)));
        assert_eq!(scores[1], Scored::Deferred, "放進來會超過 4 個字");
        assert!(matches!(scores[2], Scored::Logp(_)), "後面放得下的照算");
        // 補算之後同一批候選句不必再算。
        cache.extend(&model, &["今天放晴"]);
        assert_eq!(cache.nodes(), 8);
        let again = cache.score_within(&model, &["我們去", "今天放晴", "我們是"], 0);
        assert_eq!(cache.computed(), 0);
        assert!(again.iter().all(|s| matches!(s, Scored::Logp(_))));
        assert_same(&model, &mut cache, &["我們去", "今天放晴", "我們是"]);
    }

    #[test]
    fn the_first_candidate_is_scored_whatever_the_limit() {
        let model = tiny();
        let mut cache = PrefixCache::new(model.context("", 8));
        let scores = cache.score_within(&model, &["我們去市場", "今天"], 1);
        assert!(matches!(scores[0], Scored::Logp(_)));
        assert_eq!(scores[1], Scored::Deferred);
    }

    #[test]
    fn candidates_that_do_not_fit_or_are_empty_get_no_score() {
        let model = tiny();
        let mut cache =
            PrefixCache::new(model.context("的的的的的的的的的的的的的的的的的的的的", 8));
        let scores = cache.score(&model, &["市場", "", "我們去市場吧今天放晴"]);
        assert!(scores[0].is_some());
        assert_eq!(&scores[1..], &[None, None]);
    }
}

mod int8 {
    use ime_neural::{Model, PrefixCache};

    fn quantized() -> Model {
        let mut m = super::tiny();
        m.quantize();
        m
    }

    #[test]
    fn quantized_scores_stay_close_to_pytorch() {
        let model = quantized();
        for (context, text, want) in super::reference() {
            let ctx = model.context(&context, 8);
            let got = model.score(&ctx, &[&text])[0].unwrap();
            // 小模型的權重刻意放大，量化誤差比真實模型大；這裡只確認沒有算錯位置。
            assert!(
                (got - want).abs() < 0.05 * want.abs(),
                "「{context}」+「{text}」：{got} vs {want}"
            );
        }
    }

    #[test]
    fn prefix_cache_matches_direct_scoring_when_quantized() {
        let model = quantized();
        let mut cache = PrefixCache::new(model.context("今天放晴，", 8));
        for candidates in [
            &["我們", "我的"][..],
            &["我們去", "我的去", "我們是"],
            &["我們去市場吧", "我們是"],
        ] {
            let direct = model.score(cache.context(), candidates);
            let cached = cache.score(&model, candidates);
            for (a, b) in direct.iter().zip(&cached) {
                assert!((a.unwrap() - b.unwrap()).abs() < 1e-4, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn quantized_weights_are_about_a_quarter_the_size() {
        let mut model = super::tiny();
        let before = model.weight_bytes();
        model.quantize();
        assert!(
            model.weight_bytes() < before * 2 / 3,
            "{} → {}",
            before,
            model.weight_bytes()
        );
    }
}
