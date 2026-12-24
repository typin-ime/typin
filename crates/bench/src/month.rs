//! `ime-bench month`：模擬使用一個月，讓使用者層學習（ADR 0006、0008）。
//!
//! 模擬的使用者每天打幾句日常句子，加上幾句自己常打、基礎模型容易選錯的句子（人名、店名）。
//! 首選不對時像真人一樣移動游標、開候選窗選字，改到對才送出；每 [`UNNOTICED`] 句錯的有一句
//! 沒發現就送出。全程經由組字狀態機，和使用者打字走同一條路徑（Seam A）。

use std::sync::Arc;

use ime_core::gold::Sentence;
use ime_core::{
    CandidateList, Composer, Dictionary, Effect, Key, KeyEvent, Learned, MemoryUserDict, Preedit,
    Reranker, UserDict,
};

use crate::run::Tones;

/// 選字最多試幾次，避免詞庫沒有的字讓人一直選下去。
const MAX_CORRECTIONS: usize = 20;
/// 每幾句錯的有一句沒發現，錯著送出。
const UNNOTICED: usize = 10;

/// 一份模擬使用紀錄：每天打的句子，依序。
pub type Diary<'a> = Vec<Vec<&'a Sentence>>;

/// 安排 `days` 天：每天 `per_day` 句日常句子，再輪流打 `personal_per_day` 句自己常打的。
/// `skip` 是先跳過幾句日常句子，用來換一份不重疊的紀錄。
///
/// 日常句子依編號取，編號是雜湊，所以等於固定的隨機抽樣。內容和 `gold` 相同的句子不用，
/// 否則等於先看過考題。
pub fn diary<'a>(
    everyday: &'a [Sentence],
    personal: &'a [Sentence],
    gold: &[Sentence],
    skip: usize,
    days: usize,
    per_day: usize,
    personal_per_day: usize,
) -> Diary<'a> {
    let exam: std::collections::HashSet<&str> = gold.iter().map(|s| s.text.as_str()).collect();
    let mut pool: Vec<&Sentence> = everyday
        .iter()
        .filter(|s| !exam.contains(s.text.as_str()))
        .collect();
    pool.sort_by(|a, b| a.id.cmp(&b.id));
    let mut pool = pool.into_iter().skip(skip);
    let mut habits = personal.iter().cycle();
    (0..days)
        .map(|_| {
            let mut today: Vec<&Sentence> = pool.by_ref().take(per_day).collect();
            today.extend(habits.by_ref().take(personal_per_day));
            today
        })
        .collect()
}

/// 一個月之後的使用者層，以及途中的統計。
#[derive(Debug, Default)]
pub struct Month {
    pub learned: Arc<Learned>,
    pub sentences: usize,
    /// 不選字就對的句數。
    pub first_try: usize,
    /// 選字的次數。
    pub choices: usize,
    /// 按「別再這樣選」的次數。
    pub rejections: usize,
    /// 錯著送出的句數（沒發現，或詞庫裡選不到）。
    pub sent_wrong: usize,
}

/// 打完整份使用紀錄，一天過完就讓時間往前一天。`reranker` 是這個月一直開著的重排器：
/// 使用者是看著重排後的首選決定要不要選字的。`reject` 時，使用者選字之前先對錯的首選按
/// 「別再這樣選」；按完就對了便不再選。
pub fn live<D: Dictionary + Copy>(
    dict: D,
    diary: &Diary<'_>,
    reranker: Option<Arc<dyn Reranker>>,
    reject: bool,
) -> Month {
    let user = Arc::new(MemoryUserDict::new());
    let mut composer = Composer::new(dict).with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
    if let Some(reranker) = reranker {
        composer = composer.with_reranker(reranker);
    }
    let mut month = Month::default();
    let mut wrong = 0;
    for (day, sentences) in diary.iter().enumerate() {
        if day > 0 {
            user.pass_days(1);
        }
        for s in sentences {
            let mut screen = Screen::default();
            for c in Tones::Typed.keys(&s.syllables).chars() {
                let key = if c == ' ' { Key::Space } else { Key::Char(c) };
                screen.press(&mut composer, key);
            }
            month.sentences += 1;
            if screen.text() == s.text {
                month.first_try += 1;
            } else {
                wrong += 1;
                if wrong % UNNOTICED != 0 {
                    let (choices, rejections) =
                        correct(&mut composer, &mut screen, &s.text, reject);
                    month.choices += choices;
                    month.rejections += rejections;
                }
            }
            screen.press(&mut composer, Key::Enter);
            month.sent_wrong += usize::from(screen.committed != s.text);
        }
    }
    month.learned = user.learned();
    month
}

/// 使用者看到的畫面。
#[derive(Default)]
struct Screen {
    /// 打字途中自動送出的部分也算在內。
    committed: String,
    preedit: Preedit,
    candidates: Option<CandidateList>,
}

impl Screen {
    fn press<D: Dictionary>(&mut self, composer: &mut Composer<D>, key: Key) {
        self.show(composer.key(key));
    }

    fn show(&mut self, effects: Vec<Effect>) {
        self.candidates = None;
        for effect in effects {
            match effect {
                Effect::Commit(text) => self.committed.push_str(&text),
                Effect::Preedit(p) => self.preedit = p,
                Effect::Candidates(list) => self.candidates = Some(list),
                // 評測只按鍵，不會重新轉換。
                Effect::HideCandidates
                | Effect::Notice(_)
                | Effect::PassThrough
                | Effect::Reclaim(_) => {}
            }
        }
    }

    fn text(&self) -> String {
        self.committed.clone() + &self.preedit.text()
    }
}

/// 從左到右把錯的詞改對；回傳選了幾次、按了幾次「別再這樣選」。選不到對的詞就放棄。
fn correct<D: Dictionary>(
    composer: &mut Composer<D>,
    screen: &mut Screen,
    expected: &str,
    reject: bool,
) -> (usize, usize) {
    let mut choices = 0;
    let mut rejections = 0;
    let mut rejected_at = None;
    while choices < MAX_CORRECTIONS {
        let Some(rest) = expected.strip_prefix(screen.committed.as_str()) else {
            return (choices, rejections);
        };
        let wanted: Vec<char> = rest.chars().collect();
        let shown: Vec<char> = screen.preedit.text().chars().collect();
        // 注音佔位的字數對不起來：詞庫裡沒有這個字，選不了。
        if shown.len() != wanted.len() {
            return (choices, rejections);
        }
        let Some(wrong) = shown.iter().zip(&wanted).position(|(a, b)| a != b) else {
            return (choices, rejections);
        };
        // 先從錯的那個詞的開頭選；那裡沒有對的詞（斷詞也錯了）就從錯的字選。
        let mut start = 0;
        for s in &screen.preedit.segments {
            if start + s.syllables > wrong {
                break;
            }
            start += s.syllables;
        }
        // 每個地方只按一次：按了還是錯，就自己選。
        if reject && rejected_at != Some(wrong) {
            rejected_at = Some(wrong);
            if reject_shown(composer, screen, start) {
                rejections += 1;
                continue;
            }
        }
        if !choose(composer, screen, start, &wanted, wrong)
            && !choose(composer, screen, wrong, &wanted, wrong)
        {
            return (choices, rejections);
        }
        choices += 1;
    }
    (choices, rejections)
}

/// 對第 `at` 格開始、現在顯示的那個詞按「別再這樣選」，再關掉候選窗。
fn reject_shown<D: Dictionary>(composer: &mut Composer<D>, screen: &mut Screen, at: usize) -> bool {
    let mut start = 0;
    let Some(shown) = screen.preedit.segments.iter().find(|s| {
        start += s.syllables;
        start - s.syllables == at
    }) else {
        return false;
    };
    let shown = shown.text.clone();
    open_at(composer, screen, at);
    let Some(target) = screen.candidates.as_ref().and_then(|list| {
        list.items
            .iter()
            .position(|c| c.start == at && c.text == shown)
    }) else {
        screen.press(composer, Key::Esc);
        return false;
    };
    for _ in 0..target {
        screen.press(composer, Key::Right);
    }
    screen.show(composer.key(KeyEvent {
        shift: true,
        ..Key::Delete.into()
    }));
    screen.press(composer, Key::Esc);
    true
}

fn open_at<D: Dictionary>(composer: &mut Composer<D>, screen: &mut Screen, at: usize) {
    screen.press(composer, Key::Home);
    for _ in 0..at {
        screen.press(composer, Key::Right);
    }
    screen.press(composer, Key::Down);
}

/// 把游標移到 `at`，選最長、和正確答案相符又改得到第 `wrong` 個字的候選。選不到時關掉候選窗。
fn choose<D: Dictionary>(
    composer: &mut Composer<D>,
    screen: &mut Screen,
    at: usize,
    wanted: &[char],
    wrong: usize,
) -> bool {
    open_at(composer, screen, at);
    let Some(list) = &screen.candidates else {
        return false;
    };
    let target = list.items.iter().position(|c| {
        let end = c.start + c.syllables;
        c.start == at
            && end > wrong
            && end <= wanted.len()
            && c.text.chars().eq(wanted[at..end].iter().copied())
    });
    let Some(target) = target else {
        screen.press(composer, Key::Esc);
        return false;
    };
    for _ in 0..target {
        screen.press(composer, Key::Right);
    }
    screen.press(composer, Key::Enter);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::gold::Status;
    use ime_core::{BaseDict, DictBuilder, Syllable, Variant};

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn sentence(id: &str, text: &str, zhuyin: &str) -> Sentence {
        Sentence {
            id: id.into(),
            status: Status::Verified,
            text: text.into(),
            syllables: syl(zhuyin),
            source: "test".into(),
            note: String::new(),
            surrounding: String::new(),
        }
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        for (text, zhuyin, score) in [
            ("你", "ㄋㄧˇ", -2.5),
            ("好", "ㄏㄠˇ", -2.4),
            ("你好", "ㄋㄧˇ ㄏㄠˇ", -4.0),
            ("版本", "ㄅㄢˇ ㄅㄣˇ", -3.8),
            ("坂本", "ㄅㄢˇ ㄅㄣˇ", -5.5),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, Variant::Primary);
        }
        b.build()
    }

    #[test]
    fn the_simulated_user_fixes_mistakes_once_and_the_layer_remembers() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let name = sentence("p", "坂本你好", "ㄅㄢˇ ㄅㄣˇ ㄋㄧˇ ㄏㄠˇ");
        let month = live(dict, &vec![vec![&name]; 30], None, false);
        assert_eq!((month.sentences, month.first_try), (30, 29));
        assert_eq!((month.choices, month.sent_wrong), (1, 0));
        assert_eq!(month.learned.today(), 29);
        assert!(!month.learned.is_empty());
    }

    #[test]
    fn a_user_who_rejects_the_first_choice_does_not_have_to_pick() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let name = sentence("p", "坂本你好", "ㄅㄢˇ ㄅㄣˇ ㄋㄧˇ ㄏㄠˇ");
        let month = live(dict, &vec![vec![&name]; 4], None, true);
        // 句首的詞要按過兩次，之後的句子才會記得。
        assert_eq!((month.sentences, month.first_try), (4, 2));
        assert_eq!((month.choices, month.rejections), (0, 2));
        assert_eq!(month.sent_wrong, 0);
    }

    #[test]
    fn words_missing_from_the_dictionary_do_not_trap_the_user() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let unknown = sentence("p", "阪本", "ㄅㄢˇ ㄅㄣˇ");
        let month = live(dict, &vec![vec![&unknown]], None, false);
        assert_eq!((month.choices, month.sent_wrong), (0, 1));
        assert!(month.learned.is_empty());
    }

    #[test]
    fn the_diary_never_contains_exam_sentences() {
        let everyday = [
            sentence("c", "你", "ㄋㄧˇ"),
            sentence("a", "好", "ㄏㄠˇ"),
            sentence("b", "你好", "ㄋㄧˇ ㄏㄠˇ"),
        ];
        let personal = [sentence("p", "坂本", "ㄅㄢˇ ㄅㄣˇ")];
        let gold = [sentence("g", "你好", "ㄋㄧˇ ㄏㄠˇ")];
        let days = diary(&everyday, &personal, &gold, 0, 2, 1, 1);
        let ids: Vec<Vec<&str>> = days
            .iter()
            .map(|day| day.iter().map(|s| s.id.as_str()).collect())
            .collect();
        assert_eq!(ids, [["a", "p"], ["c", "p"]]);
        let next = diary(&everyday, &personal, &gold, 1, 1, 1, 0);
        assert_eq!(next[0][0].id, "c", "another month, other sentences");
    }
}
