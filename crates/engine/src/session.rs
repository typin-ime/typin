//! 一條客戶端連線的對話狀態：握手、輸入情境、把請求交給組字狀態機。
//!
//! 這裡不碰 pipe，只把 [`Request`] 變成 [`Response`]，讓協定邏輯可以直接測試。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use ime_core::{
    Composer, Dictionary, EmojiTable, NoopReranker, Reranker, SymbolTable, UserDict, UserDictData,
};
use ime_learn::PackStore;
use ime_protocol::{self as proto, ContextId, Request, Response, VERSION};

use crate::rerank::ModelStatus;
use crate::special_input::SpecialInput;

pub const ENGINE_NAME: &str = concat!("ime-engine ", env!("CARGO_PKG_VERSION"));

/// 回應之後要不要繼續這條連線。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Close,
}

/// 一起更新的資料：基礎詞庫、符號表、表情與模型。同一句從頭到尾用同一份。
#[derive(Clone)]
pub struct Base<D> {
    pub dict: D,
    pub symbols: Arc<SymbolTable>,
    pub emoji: Arc<EmojiTable>,
    pub reranker: Arc<dyn Reranker>,
    /// `reranker` 的模型載入了沒。
    pub model: ModelStatus,
}

/// 收到現在用的，有要換的才回傳：更新程序下載了新的，或模型要重新載入。
type Newer<D> = Box<dyn Fn(&Base<D>) -> Option<Base<D>> + Send + Sync>;

/// 所有連線共用的 [`Base`] 與主題詞庫。
///
/// [`reload`](Self::reload) 在收到請求的那條連線上讀檔，讀完才上鎖換掉，
/// 所以重新載入大的詞庫也不會卡住按鍵。
pub struct Lexicon<D> {
    store: PackStore,
    newer: Newer<D>,
    /// 一次只重新載入一次，較舊的結果才不會蓋掉較新的。
    reloading: Mutex<()>,
    loaded: RwLock<Loaded<D>>,
}

struct Loaded<D> {
    /// 第幾次載入。
    generation: u64,
    base: Base<D>,
    /// `base` 是第幾次載入時換的。
    base_since: u64,
    packs: Vec<Arc<UserDictData>>,
}

impl<D: Dictionary + Copy> Lexicon<D> {
    pub fn new(base: Base<D>, store: PackStore, newer: Newer<D>) -> Self {
        Self {
            store,
            newer,
            reloading: Mutex::default(),
            loaded: RwLock::new(Loaded {
                generation: 0,
                base,
                base_since: 0,
                packs: Vec::new(),
            }),
        }
    }

    fn reload(&self) {
        let _one = self.reloading.lock().expect("reloading lock");
        let now = self.base();
        let base = (self.newer)(&now);
        let packs = self.store.enabled();
        // 檔案都讀完才上鎖：這時別的連線可能正要拿來打字。
        let mut loaded = self.loaded.write().expect("lexicon lock");
        loaded.generation += 1;
        if let Some(base) = base {
            loaded.base = base;
            loaded.base_since = loaded.generation;
        }
        loaded.packs = packs;
    }

    fn base(&self) -> Base<D> {
        self.loaded.read().expect("lexicon lock").base.clone()
    }
}

/// 一個輸入情境，以及它用的是第幾次載入的詞庫。
struct Context<D> {
    composer: Composer<D>,
    emoji: Arc<EmojiTable>,
    generation: u64,
}

impl<D: Dictionary + Copy> Context<D> {
    /// 處理可能開始組字的請求之前呼叫：還沒開始組字時，換上現在的資料與字形偏好。
    fn before(&mut self, lexicon: &Lexicon<D>, special: &SpecialInput) {
        if !self.composer.is_empty() {
            return;
        }
        let loaded = lexicon.loaded.read().expect("lexicon lock");
        if self.generation != loaded.generation {
            if loaded.base_since > self.generation {
                self.composer
                    .set_base(loaded.base.dict, Arc::clone(&loaded.base.symbols));
                self.emoji = Arc::clone(&loaded.base.emoji);
            }
            self.composer.set_phrase_packs(loaded.packs.clone());
            self.generation = loaded.generation;
        }
        self.composer
            .set_reranker(Arc::clone(&loaded.base.reranker));
        drop(loaded);
        special.apply_glyphs(&mut self.composer);
    }

    /// 處理完請求之後呼叫：這一句結束了就放掉模型。不然換了新模型之後，
    /// 每個開著卻沒在打字的程式都會讓舊的留在記憶體。
    fn after(&mut self) {
        if self.composer.is_empty() {
            self.composer.set_reranker(Arc::new(NoopReranker));
        }
    }

    /// 換上現在的特殊輸入。只在要打開候選窗時呼叫：要讀登錄檔，不必每個鍵都讀。
    fn refresh_special_input(&mut self, special: &SpecialInput) {
        special.apply(&mut self.composer, &self.emoji);
    }
}

pub struct Session<D> {
    /// 每個輸入情境建立時掛上當下的詞庫，重新載入後在下一次開始組字時換上。
    lexicon: Arc<Lexicon<D>>,
    user_dict: Arc<dyn UserDict>,
    special: Arc<SpecialInput>,
    greeted: bool,
    contexts: HashMap<ContextId, Context<D>>,
}

impl<D: Dictionary + Copy> Session<D> {
    #[cfg(test)]
    pub fn new(dict: D) -> Self {
        Self::with_resources(
            only_base(dict, Arc::new(NoopReranker)),
            Arc::new(ime_core::NoopUserDict::default()),
            no_special_input(),
        )
    }

    pub fn with_resources(
        lexicon: Arc<Lexicon<D>>,
        user_dict: Arc<dyn UserDict>,
        special: Arc<SpecialInput>,
    ) -> Self {
        Self {
            lexicon,
            user_dict,
            special,
            greeted: false,
            contexts: HashMap::new(),
        }
    }

    pub fn handle(&mut self, req: Request) -> (Response, Flow) {
        if !self.greeted {
            return match req {
                Request::Hello { version } => {
                    let resp = Response::Hello {
                        version: VERSION,
                        engine: ENGINE_NAME.to_string(),
                    };
                    if version == VERSION {
                        self.greeted = true;
                        (resp, Flow::Continue)
                    } else {
                        // 版本不同：告訴對方我們的版本後就關閉，由客戶端決定怎麼降級。
                        (resp, Flow::Close)
                    }
                }
                _ => (Response::Error("expected Hello".into()), Flow::Close),
            };
        }
        let resp = match req {
            Request::Hello { .. } => Response::Error("already greeted".into()),
            Request::CreateContext { context } => {
                let (generation, base) = {
                    let loaded = self.lexicon.loaded.read().expect("lexicon lock");
                    (loaded.generation, loaded.base.clone())
                };
                let user_dict = Arc::clone(&self.user_dict);
                let mut composer = Composer::with_resources(base.dict, base.symbols, user_dict);
                composer.set_phrase_packs(self.lexicon.store.enabled());
                self.contexts.insert(
                    context,
                    Context {
                        composer,
                        emoji: base.emoji,
                        generation,
                    },
                );
                Response::Ok
            }
            Request::DestroyContext { context } => {
                self.contexts.remove(&context);
                Response::Ok
            }
            Request::Reset { context } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    c.composer.reset();
                    c.after();
                    Response::Ok
                }
                None => unknown(context),
            },
            Request::TestKey { context, event } => match self.contexts.get(&context) {
                Some(c) => Response::TestKey {
                    accepted: c.composer.accepts(core_event(event)),
                },
                None => unknown(context),
            },
            Request::Key { context, event } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    c.before(&self.lexicon, &self.special);
                    if event.key == proto::Key::Down {
                        c.refresh_special_input(&self.special);
                    }
                    let effects = c.composer.key(core_event(event));
                    c.after();
                    Response::Effects(effects.into_iter().map(wire_effect).collect())
                }
                None => unknown(context),
            },
            Request::ModeChanged { context } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    let effects = c.composer.mode_changed();
                    c.after();
                    Response::Effects(effects.into_iter().map(wire_effect).collect())
                }
                None => unknown(context),
            },
            Request::SurroundingText { context, text } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    c.composer.set_surrounding_text(&text);
                    Response::Ok
                }
                None => unknown(context),
            },
            Request::Reconvert {
                context,
                before,
                selected,
                after,
                lookup,
            } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    c.composer.set_reading_lookup(lookup);
                    c.before(&self.lexicon, &self.special);
                    c.refresh_special_input(&self.special);
                    let result = if selected.is_empty() {
                        Ok(c.composer.reconvert(&before))
                    } else {
                        c.composer.reconvert_selection(&before, &selected, &after)
                    };
                    c.after();
                    match result {
                        Ok(effects) if effects.is_empty() => {
                            Response::CannotReconvert(proto::CannotReconvert::Nothing)
                        }
                        Ok(effects) => {
                            Response::Effects(effects.into_iter().map(wire_effect).collect())
                        }
                        Err(reason) => Response::CannotReconvert(wire_reason(reason)),
                    }
                }
                None => unknown(context),
            },
            Request::Reload => {
                self.lexicon.reload();
                self.user_dict.reload();
                Response::Ok
            }
            Request::Model => Response::Model(self.lexicon.base().model.state()),
        };
        (resp, Flow::Continue)
    }
}

fn unknown(context: ContextId) -> Response {
    Response::Error(format!("unknown context {context}"))
}

fn core_key(key: proto::Key) -> ime_core::Key {
    use ime_core::Key as C;
    use proto::Key as P;
    match key {
        P::Char(c) => C::Char(c),
        P::Space => C::Space,
        P::Enter => C::Enter,
        P::Backspace => C::Backspace,
        P::Delete => C::Delete,
        P::Esc => C::Esc,
        P::Tab => C::Tab,
        P::Left => C::Left,
        P::Right => C::Right,
        P::Up => C::Up,
        P::Down => C::Down,
        P::Home => C::Home,
        P::End => C::End,
        P::PageUp => C::PageUp,
        P::PageDown => C::PageDown,
        P::F(n) => C::F(n),
    }
}

fn core_modifiers(m: proto::Modifiers) -> ime_core::Modifiers {
    ime_core::Modifiers {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
    }
}

fn core_chord(c: proto::Chord) -> ime_core::Chord {
    ime_core::Chord {
        key: core_key(c.key),
        modifiers: core_modifiers(c.modifiers),
    }
}

fn core_event(e: proto::KeyEvent) -> ime_core::KeyEvent {
    ime_core::KeyEvent {
        key: core_key(e.key),
        shift: e.shift,
        ctrl: e.ctrl,
        alt: e.alt,
        caps_lock: e.caps_lock,
        english: e.english,
        fullwidth: e.fullwidth,
        halfwidth_punctuation: e.halfwidth_punctuation,
        strict_tones: e.strict_tones,
        strict_keys: e.strict_keys,
        fuzzy: ime_core::FuzzySounds(e.fuzzy),
        mixed_english: e.mixed_english,
        shortcuts: ime_core::Shortcuts {
            reject: core_chord(e.shortcuts.reject),
            add_phrase: core_modifiers(e.shortcuts.add_phrase),
            symbols: core_chord(e.shortcuts.symbols),
        },
    }
}

fn wire_reason(reason: ime_core::CannotReconvert) -> proto::CannotReconvert {
    match reason {
        ime_core::CannotReconvert::Nothing => proto::CannotReconvert::Nothing,
        ime_core::CannotReconvert::TooLong => proto::CannotReconvert::TooLong,
        ime_core::CannotReconvert::NoChinese => proto::CannotReconvert::NoChinese,
        ime_core::CannotReconvert::MultipleLines => proto::CannotReconvert::MultipleLines,
    }
}

fn wire_effect(e: ime_core::Effect) -> proto::Effect {
    match e {
        ime_core::Effect::Preedit(p) => proto::Effect::Preedit(proto::Preedit {
            segments: p
                .segments
                .into_iter()
                .map(|s| proto::PreeditSegment {
                    text: s.text,
                    syllables: s.syllables as u32,
                    pinned: s.pinned,
                })
                .collect(),
            cursor: p.cursor as u32,
            pending: p.pending,
            selected: p.selected,
        }),
        ime_core::Effect::Candidates(list) => proto::Effect::Candidates(proto::CandidateList {
            items: list
                .items
                .into_iter()
                .map(|c| proto::Candidate {
                    text: c.text,
                    hint: c.hint,
                    start: c.start as u32,
                    syllables: c.syllables as u32,
                    demoted: c.demoted,
                })
                .collect(),
            selected: list.selected as u32,
            page_size: list.page_size as u32,
            layout: match list.layout {
                ime_core::CandidateLayout::Words => proto::CandidateLayout::Words,
                ime_core::CandidateLayout::SymbolCategories => {
                    proto::CandidateLayout::SymbolCategories
                }
                ime_core::CandidateLayout::SymbolGrid { title } => {
                    proto::CandidateLayout::SymbolGrid { title }
                }
                ime_core::CandidateLayout::EmojiGrid { title } => {
                    proto::CandidateLayout::EmojiGrid { title }
                }
            },
            lookup: list.lookup.map(|lookup| proto::Lookup {
                text: lookup.text,
                readings: lookup
                    .readings
                    .into_iter()
                    .map(|r| proto::Reading {
                        zhuyin: r.syllable.to_string(),
                        example: r.example,
                    })
                    .collect(),
            }),
        }),
        ime_core::Effect::HideCandidates => proto::Effect::HideCandidates,
        ime_core::Effect::Notice(notice) => proto::Effect::Notice(match notice {
            ime_core::Notice::Rejected(word) => proto::Notice::Rejected(word),
            ime_core::Notice::RejectedHere(word) => proto::Notice::RejectedHere(word),
            ime_core::Notice::Restored(word) => proto::Notice::Restored(word),
            ime_core::Notice::Removed(word) => proto::Notice::Removed(word),
        }),
        ime_core::Effect::Commit(text) => proto::Effect::Commit(text),
        ime_core::Effect::Reclaim(text) => proto::Effect::Reclaim(text),
        ime_core::Effect::PassThrough => proto::Effect::PassThrough,
    }
}

/// 沒有主題詞庫，也不會有更新。
#[cfg(test)]
fn only_base<D: Dictionary + Copy>(dict: D, reranker: Arc<dyn Reranker>) -> Arc<Lexicon<D>> {
    let base = Base {
        dict,
        symbols: Arc::default(),
        emoji: Arc::default(),
        reranker,
        model: ModelStatus::default(),
    };
    let no_packs = PackStore::open("no-packs-in-tests");
    Arc::new(Lexicon::new(base, no_packs, Box::new(|_| None)))
}

/// 特殊輸入全部關著。
#[cfg(test)]
fn no_special_input() -> Arc<SpecialInput> {
    Arc::new(SpecialInput::new(
        ime_learn::QuickPhraseFile::open("no-quick-phrases-in-tests"),
        ime_learn::GlyphFile::open("no-glyphs-in-tests"),
        Default::default,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::{BaseDict, DictBuilder, Syllable, Variant};
    use proto::{Effect, Key, KeyEvent};

    fn dict_bytes() -> Vec<u8> {
        let syl = |s: &str| -> Vec<Syllable> {
            s.split_whitespace().map(|x| x.parse().unwrap()).collect()
        };
        let mut b = DictBuilder::new();
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, Variant::Primary);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, Variant::Primary);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, Variant::Primary);
        b.build()
    }

    fn greeted(dict: BaseDict<'_>) -> Session<BaseDict<'_>> {
        let mut s = Session::new(dict);
        assert_eq!(
            s.handle(Request::Hello { version: VERSION }).1,
            Flow::Continue
        );
        assert_eq!(
            s.handle(Request::CreateContext { context: 1 }).0,
            Response::Ok
        );
        s
    }

    fn key(c: char) -> Request {
        Request::Key {
            context: 1,
            event: KeyEvent::plain(Key::Char(c)),
        }
    }

    #[test]
    fn version_mismatch_answers_then_closes() {
        let bytes = dict_bytes();
        let mut s = Session::new(BaseDict::from_bytes(&bytes).unwrap());
        let (resp, flow) = s.handle(Request::Hello {
            version: VERSION + 1,
        });
        assert_eq!(
            resp,
            Response::Hello {
                version: VERSION,
                engine: ENGINE_NAME.into()
            }
        );
        assert_eq!(flow, Flow::Close);
    }

    #[test]
    fn requests_before_hello_are_refused() {
        let bytes = dict_bytes();
        let mut s = Session::new(BaseDict::from_bytes(&bytes).unwrap());
        let (resp, flow) = s.handle(Request::CreateContext { context: 1 });
        assert!(matches!(resp, Response::Error(_)));
        assert_eq!(flow, Flow::Close);
    }

    #[test]
    fn types_a_word_through_the_protocol() {
        let bytes = dict_bytes();
        let mut s = greeted(BaseDict::from_bytes(&bytes).unwrap());
        for c in "su3cl3".chars() {
            s.handle(key(c));
        }
        let (resp, _) = s.handle(Request::Key {
            context: 1,
            event: KeyEvent::plain(Key::Enter),
        });
        let Response::Effects(effects) = resp else {
            panic!("{resp:?}")
        };
        assert_eq!(effects[0], Effect::Commit("你好".into()));
    }

    #[test]
    fn test_key_does_not_change_state() {
        let bytes = dict_bytes();
        let mut s = greeted(BaseDict::from_bytes(&bytes).unwrap());
        let test = |s: &mut Session<_>, c| {
            s.handle(Request::TestKey {
                context: 1,
                event: KeyEvent::plain(Key::Char(c)),
            })
            .0
        };
        assert_eq!(test(&mut s, 's'), Response::TestKey { accepted: true });
        assert_eq!(test(&mut s, '['), Response::TestKey { accepted: false });
        // 測試過的鍵沒有被組進去：組字區仍是空的，'[' 仍交還宿主。
        assert_eq!(
            s.handle(key('[')).0,
            Response::Effects(vec![Effect::PassThrough])
        );
    }

    /// 記下每次收到的周邊文字，維持 n-gram 首選。
    #[derive(Debug, Default)]
    struct RecordingReranker(std::sync::Mutex<Vec<String>>);

    impl Reranker for RecordingReranker {
        fn n_best(&self) -> usize {
            5
        }

        fn rerank(
            &self,
            surrounding: &str,
            _candidates: &[ime_core::decoder::Hypothesis],
        ) -> Option<usize> {
            self.0.lock().unwrap().push(surrounding.to_owned());
            None
        }
    }

    #[test]
    fn each_context_reranks_with_its_own_surrounding_text() {
        let mut b = DictBuilder::new();
        for (text, score) in [("是", -1.5), ("市", -3.5)] {
            b.add_phrase(text, &["ㄕˋ".parse().unwrap()], score, Variant::Primary);
        }
        let bytes = b.build();
        let reranker = Arc::new(RecordingReranker::default());
        let mut s = Session::with_resources(
            only_base(BaseDict::from_bytes(&bytes).unwrap(), reranker.clone()),
            Arc::new(ime_core::NoopUserDict::default()),
            no_special_input(),
        );
        s.handle(Request::Hello { version: VERSION });
        for (context, text) in [(1, "甲文件"), (2, "乙文件"), (3, "")] {
            s.handle(Request::CreateContext { context });
            let text = text.to_owned();
            assert_eq!(
                s.handle(Request::SurroundingText { context, text }).0,
                Response::Ok
            );
        }
        // 三個情境交錯打字。
        for c in ['g', '4'] {
            for context in [2, 1, 3] {
                s.handle(Request::Key {
                    context,
                    event: KeyEvent::plain(Key::Char(c)),
                });
            }
        }
        assert_eq!(*reranker.0.lock().unwrap(), ["乙文件", "甲文件", ""]);
        let unknown = Request::SurroundingText {
            context: 9,
            text: "秘密".into(),
        };
        let Response::Error(message) = s.handle(unknown).0 else {
            panic!("unknown context must be an error")
        };
        assert!(!message.contains("秘密"), "never echo the text: {message}");
    }

    #[test]
    fn contexts_are_independent_and_resettable() {
        let bytes = dict_bytes();
        let mut s = greeted(BaseDict::from_bytes(&bytes).unwrap());
        s.handle(Request::CreateContext { context: 2 });
        s.handle(key('s'));
        // 情境 2 是空的，'[' 交還宿主；情境 1 有組字，'[' 被吞下。
        let other = Request::Key {
            context: 2,
            event: KeyEvent::plain(Key::Char('[')),
        };
        assert_eq!(
            s.handle(other.clone()).0,
            Response::Effects(vec![Effect::PassThrough])
        );
        assert_ne!(
            s.handle(key('[')).0,
            Response::Effects(vec![Effect::PassThrough])
        );
        assert_eq!(s.handle(Request::Reset { context: 1 }).0, Response::Ok);
        assert_eq!(
            s.handle(key('[')).0,
            Response::Effects(vec![Effect::PassThrough])
        );
        assert_eq!(
            s.handle(Request::DestroyContext { context: 2 }).0,
            Response::Ok
        );
        assert!(matches!(s.handle(other).0, Response::Error(_)));
    }

    /// 永遠挑這個字。
    #[derive(Debug)]
    struct Picks(&'static str);

    impl Reranker for Picks {
        fn n_best(&self) -> usize {
            5
        }

        fn rerank(
            &self,
            _surrounding: &str,
            candidates: &[ime_core::decoder::Hypothesis],
        ) -> Option<usize> {
            candidates.iter().position(|h| h.text() == self.0)
        }
    }

    #[test]
    fn updated_data_waits_for_the_next_sentence_and_the_old_model_is_released() {
        let mut b = DictBuilder::new();
        for (text, score) in [("是", -1.5), ("市", -2.0), ("事", -2.5)] {
            b.add_phrase(text, &["ㄕˋ".parse().unwrap()], score, Variant::Primary);
        }
        let bytes: &'static [u8] = b.build().leak();
        let base = |model, emoji: &str| Base {
            dict: BaseDict::from_bytes(bytes).unwrap(),
            symbols: Arc::default(),
            emoji: Arc::new(EmojiTable::parse(&format!("{emoji}\t圖\t市 事\n"), "").unwrap()),
            reranker: Arc::new(Picks(model)),
            model: ModelStatus::default(),
        };
        let first = base("市", "😀");
        let old_model = Arc::downgrade(&first.reranker);
        let next = Mutex::new(Some(base("事", "😂")));
        let special = SpecialInput::new(
            ime_learn::QuickPhraseFile::open("no-quick-phrases-in-tests"),
            ime_learn::GlyphFile::open("no-glyphs-in-tests"),
            || crate::special_input::Switches {
                emoji: true,
                ..Default::default()
            },
        );
        let mut s = Session::with_resources(
            Arc::new(Lexicon::new(
                first,
                PackStore::open("no-packs-in-tests"),
                Box::new(move |_| next.lock().unwrap().take()),
            )),
            Arc::new(ime_core::NoopUserDict::default()),
            Arc::new(special),
        );
        s.handle(Request::Hello { version: VERSION });
        for context in [1, 2] {
            s.handle(Request::CreateContext { context });
        }
        let press = |s: &mut Session<_>, context, key| {
            let event = KeyEvent::plain(key);
            match s.handle(Request::Key { context, event }).0 {
                Response::Effects(effects) => effects,
                other => panic!("{other:?}"),
            }
        };
        let type_one = |s: &mut Session<_>, context| {
            for c in ['g', '4'] {
                press(s, context, Key::Char(c));
            }
            press(s, context, Key::Enter)
        };
        // 情境 2 打過字之後閒著。
        assert_eq!(type_one(&mut s, 2)[0], Effect::Commit("市".into()));

        press(&mut s, 1, Key::Char('g'));
        assert_eq!(s.handle(Request::Reload).0, Response::Ok);
        press(&mut s, 1, Key::Char('4'));
        let shown = |effects: &[Effect], emoji: &str| {
            effects.iter().any(|e| {
                matches!(e, Effect::Candidates(list) if list.items.iter().any(|c| c.text == emoji))
            })
        };
        press(&mut s, 1, Key::Down);
        let opened = press(&mut s, 1, Key::Char('`'));
        assert!(shown(&opened, "😀") && !shown(&opened, "😂"), "{opened:?}");
        // 先關表情，再關候選窗。
        press(&mut s, 1, Key::Esc);
        press(&mut s, 1, Key::Esc);
        assert!(old_model.upgrade().is_some(), "這一句還在用");
        assert_eq!(press(&mut s, 1, Key::Enter)[0], Effect::Commit("市".into()));
        assert!(old_model.upgrade().is_none(), "閒著的情境不能留著舊模型");

        for c in ['g', '4'] {
            press(&mut s, 1, Key::Char(c));
        }
        press(&mut s, 1, Key::Down);
        let opened = press(&mut s, 1, Key::Char('`'));
        assert!(shown(&opened, "😂") && !shown(&opened, "😀"), "{opened:?}");
        // 先關表情，再關候選窗。
        press(&mut s, 1, Key::Esc);
        press(&mut s, 1, Key::Esc);
        assert_eq!(press(&mut s, 1, Key::Enter)[0], Effect::Commit("事".into()));
        assert_eq!(type_one(&mut s, 2)[0], Effect::Commit("事".into()));
    }
}
