//! 中英混打：一串按鍵是英文還是注音？
//!
//! 判斷偏向注音：誤判會把使用者的注音變成英文。照順序拼得成詞庫裡的音節就一定是注音，所以打對的
//! 注音不會受影響；和英文撞鍵的（`up` 是 ㄧㄣ）也算注音。拼不成時，才看是不是認得的英文詞
//! （`english.txt`），或亂到不可能只是改了一個符號。
//!
//! 「段」是照聲母、介音、韻母的順序能放進同一個音節的一串鍵。`su` 是一段，`is`（ㄛ、ㄋ）是兩段。
//! 漏調容錯（設定的「自動補聲調」）關著時，正常的注音只有一段；不只一段的可能是倒著打，也可能是
//! 按錯後重按一個符號，蓋掉原本的。

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::keyboard::{self, daqian_pieces};
use crate::syllable::{Syllable, Tone};

/// 蓋掉這麼多個符號，就不像是按錯後重按。
const TOO_MANY_OVERWRITTEN: usize = 2;
/// 一個音節平均不到兩個鍵的英文詞，至少要這麼多段才不當成漏打聲調的音節。
const MIN_SPARSE_PIECES: usize = 3;
/// 不在清單裡、只憑拼不成注音就當成英文的，至少要這麼長。
const MIN_UNKNOWN_WORD: usize = 4;

/// 一串按鍵怎麼結束。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// 空白鍵：第一聲，或英文詞後面的空格。
    Space,
    /// 其他聲調鍵；也是數字鍵。
    Tone(Tone),
    /// Enter、標點、方向鍵：後面不會再有聲調了。
    Finish,
}

/// 一串按鍵的意思。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    Zhuyin,
    English,
    /// 前面這麼多個鍵是英文，後面緊接著一個音節（`iphoneji3` 是「iphone我」）。
    EnglishThen(usize, Syllable),
}

fn words() -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashSet<&str>> = OnceLock::new();
    WORDS.get_or_init(|| {
        include_str!("english.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .flat_map(str::split_whitespace)
            .collect()
    })
}

fn is_word(word: &str) -> bool {
    words().contains(word)
}

/// `text` 後面接撇號是不是縮寫的開頭（`don't`、`i'm`）。
pub(crate) fn starts_contraction(text: &str) -> bool {
    let start = text.to_ascii_lowercase() + "'";
    words().iter().any(|word| word.starts_with(&start))
}

/// 注音裡不會出現的字元：大寫字母（Shift）、大千沒用到的鍵，以及音節中間的聲調鍵。
fn never_zhuyin(c: char) -> bool {
    keyboard::tone(c).is_some() || daqian_pieces(c.encode_utf8(&mut [0; 4])).is_none()
}

/// 判斷用的環境：開沒開漏調容錯，以及音節在詞庫裡最高的分數（沒有字時是 `None`；
/// 沒有聲調的音節表示任何聲調都行）。
pub(crate) struct Judge<F> {
    pub omitted_tones: bool,
    /// 前面是空格，也就是接在英文後面（`iPhone 16`）。
    pub after_space: bool,
    pub score: F,
}

/// 按鍵與它切成的段；只算一次。
struct Keys<'a> {
    text: &'a str,
    /// 注音裡不會出現的字元到哪裡為止（位元組）；沒有就是 0。
    certain_end: usize,
    /// `text` 的各段；含有注音裡不會出現的字元時是空的。
    pieces: Vec<Syllable>,
    /// 全部當成一個音節的話，有幾個符號被後來同一類的蓋掉。
    overwritten: usize,
}

impl<'a> Keys<'a> {
    fn new(text: &'a str) -> Self {
        let certain_end = text
            .char_indices()
            .rfind(|&(_, c)| never_zhuyin(c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let pieces = if certain_end == 0 {
            daqian_pieces(text).unwrap_or_default()
        } else {
            Vec::new()
        };
        let kept = [
            pieces.iter().any(|p| p.initial.is_some()),
            pieces.iter().any(|p| p.medial.is_some()),
            pieces.iter().any(|p| p.final_.is_some()),
        ];
        let kept = kept.into_iter().filter(|&k| k).count();
        let typed = if pieces.is_empty() { 0 } else { text.len() };
        Self {
            text,
            certain_end,
            pieces,
            overwritten: typed - kept,
        }
    }

    /// 不可能是一個音節：有注音裡不會出現的字元，或蓋掉太多符號。
    fn garbled(&self) -> bool {
        self.certain_end > 0 || self.overwritten >= TOO_MANY_OVERWRITTEN
    }

    /// 認得的英文詞，可以帶數字、連字號與標點（`iphone16`、`github.com`、`hello,`）。
    /// 帶了這些字元就容易和注音混淆，所以要夠亂才算。
    fn known(&self) -> bool {
        let lower = self.text.to_ascii_lowercase();
        // 全是數字、又有音節中間不會出現的聲調鍵：空格後面的 `30`。
        let number = self.certain_end > 0 && lower.bytes().all(|b| b.is_ascii_digit());
        if number || is_word(&lower) {
            return true;
        }
        let word = lower.trim_end_matches([',', '.', ';']);
        let word = word.trim_end_matches(|c: char| c.is_ascii_digit());
        self.garbled() && !word.is_empty() && word.split(['-', '.', '/']).all(is_word)
    }

    /// 就算每一段都唸得出來也是英文：認得的詞，而且一個音節平均不到兩個鍵。`hello` 是
    /// ㄘ ㄍㄠ ㄠ ㄟ，漏打聲調的人也不會這樣說話。
    fn unlikely_syllables(&self) -> bool {
        self.pieces.len() >= MIN_SPARSE_PIECES
            && self.pieces.len() * 2 > self.text.len()
            && self.known()
    }

    /// 清單裡沒有，但全是字母、又拼不成注音（`kubectl`）。
    fn looks_english(&self) -> bool {
        let word = self.text.trim_end_matches([',', '.', ';']);
        self.garbled()
            && word.len() >= MIN_UNKNOWN_WORD
            && word
                .split(['-', '.', '/'])
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphabetic()))
    }

    /// 在哪些地方切開時，前面是確定的英文、後面是一段注音。`syllables` 是整串也可能都是漏打聲調的
    /// 音節，這時前面的英文要更確定。
    fn splits(&self, syllables: bool) -> impl Iterator<Item = (usize, Syllable)> + '_ {
        let garbled = self.garbled();
        let from = self.certain_end.max(1);
        (from..self.text.len()).filter_map(move |at| {
            let (english, rest) = self.text.split_at_checked(at)?;
            let [syllable] = daqian_pieces(rest)?[..] else {
                return None;
            };
            let certain = at == self.certain_end || {
                let english = Keys::new(english);
                if syllables {
                    english.unlikely_syllables()
                } else {
                    english.known()
                }
            };
            (garbled && certain).then_some((at, syllable))
        })
    }
}

impl<F: Fn(&Syllable) -> Option<f64>> Judge<F> {
    /// 還在打的這串鍵要不要照英文顯示。最後一段還沒打完，不能說它拼不成注音。
    pub fn shows_english(&self, text: &str) -> bool {
        let keys = Keys::new(text);
        if keys.certain_end > 0 {
            return true;
        }
        let finished = match keys.pieces.split_last() {
            Some((_, finished)) if !finished.is_empty() => finished,
            _ => return false,
        };
        let syllables = self.could_be_syllables(finished);
        let known = if syllables {
            keys.unlikely_syllables()
        } else {
            keys.known()
        };
        known
            || (!self.omitted_tones && keys.looks_english())
            || keys.splits(syllables).next().is_some()
    }

    /// 英文的空格後面全是數字，而且不是漏打聲調的音節。
    fn is_number(&self, keys: &Keys<'_>) -> bool {
        self.after_space
            && keys.text.bytes().all(|b| b.is_ascii_digit())
            && (keys.pieces.len() == 1 || !self.could_be_syllables(&keys.pieces))
    }

    /// 這幾段是不是都可能是漏打聲調的音節。
    fn could_be_syllables(&self, pieces: &[Syllable]) -> bool {
        self.omitted_tones && pieces.iter().all(Syllable::is_pronounceable)
    }

    /// `text` 以 `end` 結束時是什麼。
    pub fn read(&self, text: &str, end: End) -> Reading {
        let keys = Keys::new(text);
        let tone = match end {
            End::Tone(t) => Some(t),
            // 漏調容錯開著時，空白鍵的音節也可能是漏打別的聲調。
            _ if self.omitted_tones => None,
            _ => Some(Tone::First),
        };
        let toned = |s: Syllable| Syllable { tone, ..s };
        let digit = matches!(end, End::Tone(_));
        // 按了聲調鍵的一段就是注音，詞庫沒有這個字也一樣。
        if let [only] = keys.pieces[..]
            && ((digit && !self.is_number(&keys)) || (self.score)(&toned(only)).is_some())
        {
            return Reading::Zhuyin;
        }
        // 空格後面的數字：拼得成字的（10 是 ㄅㄢ）上面已經當成注音了。
        if self.is_number(&keys) {
            return Reading::English;
        }
        let syllables = keys.pieces.len() > 1 && self.could_be_syllables(&keys.pieces);
        let known = if syllables {
            keys.unlikely_syllables()
        } else {
            keys.known() && (!digit || keys.garbled())
        };
        if known {
            return Reading::English;
        }
        // 後面沒有聲調的一段，在漏調容錯關著時不是音節。
        if end != End::Finish || self.omitted_tones {
            let split = keys
                .splits(syllables)
                .filter_map(|(at, s)| Some((at, toned(s), (self.score)(&toned(s))?)))
                .max_by(|a, b| a.2.total_cmp(&b.2));
            if let Some((at, syllable, _)) = split {
                return Reading::EnglishThen(at, syllable);
            }
        }
        if syllables {
            return Reading::Zhuyin;
        }
        if digit
            && !self.omitted_tones
            && let Some((at, syllable)) = self.unknown_then_syllable(&keys, toned)
        {
            return Reading::EnglishThen(at, syllable);
        }
        if self.shows_english(text) && (!digit || keys.garbled()) {
            return Reading::English;
        }
        Reading::Zhuyin
    }

    /// 清單裡沒有的英文後面緊接一個音節（`kubectlji3`）：取最長的音節。只有一個鍵的音節不算，
    /// 那多半是英文後面的數字。
    fn unknown_then_syllable(
        &self,
        keys: &Keys<'_>,
        toned: impl Fn(Syllable) -> Syllable,
    ) -> Option<(usize, Syllable)> {
        if keys.certain_end > 0 {
            return None;
        }
        (1..keys.text.len().saturating_sub(1)).find_map(|at| {
            let (english, rest) = keys.text.split_at_checked(at)?;
            let [syllable] = daqian_pieces(rest)?[..] else {
                return None;
            };
            let syllable = toned(syllable);
            (Keys::new(english).looks_english() && (self.score)(&syllable).is_some())
                .then_some((at, syllable))
        })
    }
}
