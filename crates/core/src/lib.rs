//! 注音輸入法的核心邏輯：音節、鍵盤配列、詞網格與解碼。
//!
//! 這個 crate 不碰任何平台 API 或 I/O，讓所有平台殼與評測基準共用同一份邏輯。

mod annotate;
pub mod composer;
mod dates;
pub mod decoder;
pub mod dict;
mod emoji;
mod english;
mod glyphs;
pub mod gold;
pub mod keyboard;
pub mod learned;
mod lookup;
mod numerals;
mod quick_phrases;
pub mod rerank;
mod shortcuts;
pub mod syllable;
pub mod symbols;
pub mod tolerance;
pub mod user_dict;

pub use annotate::{Piece, annotate, is_han};
pub use composer::{
    Candidate, CandidateLayout, CandidateList, CannotReconvert, Composer, Effect, Key, KeyEvent,
    Notice, Preedit, PreeditSegment,
};
pub use dates::Date;
pub use dict::{BaseDict, Choice, DictBuilder, DictError, Dictionary, Phrase, Variant, WordId};
pub use emoji::{EmojiTable, Expression};
pub use glyphs::{GlyphPair, GlyphRule, GlyphTable};
pub use keyboard::{KeyResult, Splits, SyllableEditor, daqian_keys, neighbouring_keys};
pub use learned::{Learned, Observation};
pub use lookup::{Lookup, Reading};
pub use quick_phrases::{
    InvalidPhrase, MAX_CONTENT_CHARS as MAX_PHRASE_CHARS,
    MAX_PER_KEYWORD as MAX_PHRASES_PER_KEYWORD, QuickPhrase, QuickPhrases,
};
pub use rerank::{NoopReranker, Reranker};
pub use shortcuts::{Chord, Modifiers, Shortcuts};
pub use syllable::{Final, Initial, Medial, ParseSyllableError, Syllable, Tone};
pub use symbols::{SymbolCategory, SymbolError, SymbolTable};
pub use tolerance::{FuzzySounds, Tolerance};
pub use user_dict::{LayeredDict, MemoryUserDict, NoopUserDict, UserDict, UserDictData};
