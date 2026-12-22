//! 一條客戶端連線的對話狀態：握手、輸入情境、把請求交給組字狀態機。
//!
//! 這裡不碰 pipe，只把 [`Request`] 變成 [`Response`]，讓協定邏輯可以直接測試。

use std::collections::HashMap;
use std::sync::Arc;

use ime_core::{Composer, Dictionary, SymbolTable, UserDict};
use ime_learn::PackStore;
use ime_protocol::{self as proto, ContextId, Request, Response, VERSION};

pub const ENGINE_NAME: &str = concat!("ime-engine ", env!("CARGO_PKG_VERSION"));

/// 回應之後要不要繼續這條連線。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Close,
}

pub struct Session<D> {
    dict: D,
    symbols: Arc<SymbolTable>,
    user_dict: Arc<dyn UserDict>,
    /// 主題詞庫；每個輸入情境建立時掛上當下開啟的那些。
    packs: Arc<PackStore>,
    greeted: bool,
    contexts: HashMap<ContextId, Composer<D>>,
}

impl<D: Dictionary + Copy> Session<D> {
    #[cfg(test)]
    pub fn new(dict: D) -> Self {
        Self::with_resources(
            dict,
            Arc::new(SymbolTable::default()),
            Arc::new(ime_core::NoopUserDict::default()),
            Arc::new(PackStore::open("no-packs-in-tests")),
        )
    }

    pub fn with_resources(
        dict: D,
        symbols: Arc<SymbolTable>,
        user_dict: Arc<dyn UserDict>,
        packs: Arc<PackStore>,
    ) -> Self {
        Self {
            dict,
            symbols,
            user_dict,
            packs,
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
                let mut composer = Composer::with_resources(
                    self.dict,
                    Arc::clone(&self.symbols),
                    Arc::clone(&self.user_dict),
                );
                for pack in self.packs.enabled() {
                    composer = composer.with_phrase_pack(pack);
                }
                self.contexts.insert(context, composer);
                Response::Ok
            }
            Request::DestroyContext { context } => {
                self.contexts.remove(&context);
                Response::Ok
            }
            Request::Reset { context } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    c.reset();
                    Response::Ok
                }
                None => unknown(context),
            },
            Request::TestKey { context, event } => match self.contexts.get(&context) {
                Some(c) => Response::TestKey {
                    accepted: c.accepts(core_event(event)),
                },
                None => unknown(context),
            },
            Request::Key { context, event } => match self.contexts.get_mut(&context) {
                Some(c) => Response::Effects(
                    c.key(core_event(event))
                        .into_iter()
                        .map(wire_effect)
                        .collect(),
                ),
                None => unknown(context),
            },
            Request::ModeChanged { context } => match self.contexts.get_mut(&context) {
                Some(c) => {
                    Response::Effects(c.mode_changed().into_iter().map(wire_effect).collect())
                }
                None => unknown(context),
            },
        };
        (resp, Flow::Continue)
    }
}

fn unknown(context: ContextId) -> Response {
    Response::Error(format!("unknown context {context}"))
}

fn core_event(e: proto::KeyEvent) -> ime_core::KeyEvent {
    use ime_core::Key as C;
    use proto::Key as P;
    let key = match e.key {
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
    };
    ime_core::KeyEvent {
        key,
        shift: e.shift,
        ctrl: e.ctrl,
        alt: e.alt,
        caps_lock: e.caps_lock,
        english: e.english,
        fullwidth: e.fullwidth,
        halfwidth_punctuation: e.halfwidth_punctuation,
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
            },
        }),
        ime_core::Effect::HideCandidates => proto::Effect::HideCandidates,
        ime_core::Effect::Commit(text) => proto::Effect::Commit(text),
        ime_core::Effect::PassThrough => proto::Effect::PassThrough,
    }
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
}
