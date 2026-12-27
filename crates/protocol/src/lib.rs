//! TSF 薄殼與引擎程序之間的 IPC 協定（Seam B，ADR 0003）。
//!
//! 每則訊息是一個框：4 位元組小端序長度，接著是內容。內容第一個位元組是訊息種類，
//! 其後依種類編碼欄位：整數一律小端序，字串是 4 位元組長度加 UTF-8，布林是一個位元組。
//!
//! 對話流程：客戶端連上後先送 [`Request::Hello`]，引擎回 [`Response::Hello`] 帶自己的版本；
//! 版本不同時引擎在回應後關閉連線，客戶端應停用中文並把按鍵交還宿主。之後每個請求恰好
//! 對應一個回應。
//!
//! 這個 crate 不依賴 `ime-core`：薄殼只認得這裡的型別，不會連結任何選字邏輯。

#[cfg(windows)]
pub mod client;

use std::io::{self, Read, Write};
use std::ops::Range;

/// 協定版本。訊息格式有任何不相容的改變都要加一。
pub const VERSION: u32 = 17;
/// 單一訊息的上限，防止損壞的長度欄位讓對方配置大量記憶體。
pub const MAX_FRAME: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Backspace,
    Delete,
    Esc,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// 功能鍵 F1–F12。
    F(u8),
}

/// 一起按住的修飾鍵。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
    };
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };
    pub const CTRL: Self = Self {
        ctrl: true,
        ..Self::NONE
    };
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
    pub const CTRL_SHIFT: Self = Self {
        shift: true,
        ctrl: true,
        alt: false,
    };
    pub const CTRL_ALT: Self = Self {
        shift: false,
        ctrl: true,
        alt: true,
    };
}

/// 一個按鍵組合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: Key,
    pub modifiers: Modifiers,
}

/// 引擎處理的快捷鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcuts {
    /// 別再這樣選。
    pub reject: Chord,
    /// 新增自訂詞：按住這些再按 2 到 9。
    pub add_phrase: Modifiers,
    /// 符號表與表情。
    pub symbols: Chord,
}

impl Shortcuts {
    pub const DEFAULT: Self = Self {
        reject: Chord {
            key: Key::Delete,
            modifiers: Modifiers::SHIFT,
        },
        add_phrase: Modifiers::CTRL,
        symbols: Chord {
            key: Key::Char('`'),
            modifiers: Modifiers::NONE,
        },
    };
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
    /// 目前是英文模式（模式由薄殼持有，所有程式共用）。
    pub english: bool,
    /// 目前是全形英數模式。
    pub fullwidth: bool,
    /// 使用者選了半形標點（設定由薄殼讀取）。
    pub halfwidth_punctuation: bool,
    /// 使用者關掉了自動補聲調（設定由薄殼讀取）。
    pub strict_tones: bool,
    /// 使用者關掉了鄰鍵容錯（設定由薄殼讀取）。
    pub strict_keys: bool,
    /// 使用者開著哪幾組模糊音，一組一個位元；0 是全部關著（設定由薄殼讀取）。
    pub fuzzy: u8,
    /// 使用者打開了中英混打（設定由薄殼讀取）。
    pub mixed_english: bool,
    /// 使用者選的快捷鍵（設定由薄殼讀取）。
    pub shortcuts: Shortcuts,
}

impl KeyEvent {
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            shift: false,
            ctrl: false,
            alt: false,
            caps_lock: false,
            english: false,
            fullwidth: false,
            halfwidth_punctuation: false,
            strict_tones: false,
            strict_keys: false,
            fuzzy: 0,
            mixed_english: false,
            shortcuts: Shortcuts::DEFAULT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreeditSegment {
    pub text: String,
    pub syllables: u32,
    pub pinned: bool,
}

/// 組字區的完整快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    pub segments: Vec<PreeditSegment>,
    /// 游標位置，以音節計。
    pub cursor: u32,
    /// 游標處尚未完成的注音符號。
    pub pending: String,
    /// 整個組字區選取著（Ctrl+A）。
    pub selected: bool,
}

impl Preedit {
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty() && self.pending.is_empty()
    }

    /// 宿主要顯示的組字區文字：各段文字，未完成的注音符號插在游標處。
    pub fn display(&self) -> String {
        self.layout().0
    }

    /// 組字區文字，以及插入點在其中的位置（以 UTF-16 code unit 計，TSF 的單位）。
    ///
    /// 插入點在未完成的注音符號之後。游標落在一個多音節詞的中間時，若詞的字數等於音節數
    /// 就從中間切開，否則（例如以注音佔位的音節）放在這個詞之後。
    pub fn layout(&self) -> (String, usize) {
        let (text, caret, _) = self.build();
        (text, caret)
    }

    /// 組字區文字中每一塊的範圍（UTF-16），依序排列、互不重疊、合起來就是整段文字。
    /// 未完成的注音符號插在一段中間時，那段會被切成前後兩塊。
    pub fn spans(&self) -> Vec<Span> {
        self.build().2
    }

    fn build(&self) -> (String, usize, Vec<Span>) {
        struct Out {
            text: String,
            len: usize,
            spans: Vec<Span>,
        }
        impl Out {
            fn push(&mut self, s: &str, segment: Option<usize>, syllables: Range<usize>) {
                let n = s.encode_utf16().count();
                if n > 0 {
                    self.text.push_str(s);
                    self.spans.push(Span {
                        range: self.len..self.len + n,
                        segment,
                        syllables: syllables.start as u32..syllables.end as u32,
                    });
                    self.len += n;
                }
            }
            /// 在音節位置 `at` 接上未完成的注音符號，回傳插入點。
            fn caret(&mut self, pending: &str, at: usize) -> usize {
                self.push(pending, None, at..at);
                self.len
            }
        }
        let mut out = Out {
            text: String::new(),
            len: 0,
            spans: Vec::new(),
        };
        let mut caret = None;
        let cursor = self.cursor as usize;
        let mut pos = 0usize;
        for (i, seg) in self.segments.iter().enumerate() {
            let n = seg.syllables as usize;
            if caret.is_none() && cursor <= pos {
                caret = Some(out.caret(&self.pending, cursor));
            }
            if caret.is_none()
                && cursor < pos + n
                && !self.pending.is_empty()
                && seg.text.chars().count() == n
            {
                let split = seg
                    .text
                    .char_indices()
                    .nth(cursor - pos)
                    .map_or(seg.text.len(), |(i, _)| i);
                out.push(&seg.text[..split], Some(i), pos..cursor);
                caret = Some(out.caret(&self.pending, cursor));
                out.push(&seg.text[split..], Some(i), cursor..pos + n);
            } else if caret.is_none() && cursor < pos + n && seg.text.chars().count() == n {
                // 沒有未完成的注音：插入點落在字中間，但這段不必切開。
                let before: usize = seg
                    .text
                    .chars()
                    .take(cursor - pos)
                    .map(char::len_utf16)
                    .sum();
                caret = Some(out.len + before);
                out.push(&seg.text, Some(i), pos..pos + n);
            } else {
                out.push(&seg.text, Some(i), pos..pos + n);
            }
            pos += n;
        }
        let caret = match caret {
            Some(c) => c,
            None => out.caret(&self.pending, cursor.min(pos)),
        };
        (out.text, caret, out.spans)
    }
}

/// 組字區文字中的一塊：某一段（`segments` 的索引）或未完成的注音符號（`None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub segment: Option<usize>,
    /// 這一塊涵蓋的音節；未完成的注音符號是游標處的空範圍。
    pub syllables: Range<u32>,
}

/// 一個候選：取代組字區中 `[start, start + syllables)` 的詞。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    /// 次要說明文字：符號表分類層的代表符號，表情層給螢幕報讀的名稱，其餘為空。
    pub hint: String,
    pub start: u32,
    pub syllables: u32,
    /// 這次開著候選窗時按了「別再這樣選」：加刪除線、改次要色。
    pub demoted: bool,
}

/// 候選窗的版面種類。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CandidateLayout {
    /// 一般選字候選窗。
    #[default]
    Words,
    /// 符號表分類層（直式清單，每列顯示名稱加代表符號 `hint`）。
    SymbolCategories,
    /// 符號表符號層（每列 10 格，頂端顯示分類名稱）。
    SymbolGrid { title: String },
    /// 一個詞的表情符號與顏文字（每列 10 格，頂端顯示是哪個詞）。
    EmojiGrid { title: String },
}

/// 一個字的一種讀音。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub zhuyin: String,
    /// 念這個音的常見詞；找不到時是空的。
    pub example: String,
}

/// 讀音查詢：一個字的所有讀音，候選窗多畫一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    /// 查的字。
    pub text: String,
    /// 至少一個；第一個是它在原文裡的讀音。
    pub readings: Vec<Reading>,
}

/// 候選窗的完整狀態，足以畫候選窗、提供 TSF 候選清單 UI element 與螢幕報讀器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateList {
    /// 全部候選，長詞在前。
    pub items: Vec<Candidate>,
    /// 選取的候選在 `items` 中的索引；目前頁由它決定。
    pub selected: u32,
    pub page_size: u32,
    pub layout: CandidateLayout,
    /// 只有重新轉換一個字時才有。
    pub lookup: Option<Lookup>,
}

impl CandidateList {
    /// 目前頁（0 起算）。
    pub fn page(&self) -> usize {
        (self.selected / self.page_size.max(1)) as usize
    }

    pub fn page_count(&self) -> usize {
        self.items.len().div_ceil(self.page_size.max(1) as usize)
    }

    /// 目前頁的候選。
    pub fn page_items(&self) -> &[Candidate] {
        let size = self.page_size.max(1) as usize;
        let start = (self.page() * size).min(self.items.len());
        &self.items[start..(start + size).min(self.items.len())]
    }

    pub fn has_previous_page(&self) -> bool {
        self.page() > 0
    }

    pub fn has_next_page(&self) -> bool {
        self.page() + 1 < self.page_count()
    }
}

/// 在候選窗按 Shift+Delete 的結果，附上是哪個詞；薄殼用一句話告訴使用者。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// 別再這樣選，之後的組字也算數；對同一個候選再按一次會復原。
    Rejected(String),
    /// 同上，但前文太少，只有這次組字算數。
    RejectedHere(String),
    /// 復原了「別再這樣選」。
    Restored(String),
    /// 刪掉了使用者自己加的詞。
    Removed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// 重新轉換：把選取的（沒有選取時是游標前的）這段文字收進組字區，緊接著的
    /// [`Effect::Preedit`] 取代它。
    Reclaim(String),
    Preedit(Preedit),
    /// 候選窗開著時，每個被處理的按鍵都附上完整狀態。
    Candidates(CandidateList),
    /// 候選窗在這個按鍵關閉。
    HideCandidates,
    Notice(Notice),
    Commit(String),
    PassThrough,
}

/// 輸入情境的編號，由客戶端在同一條連線內自行分配。
pub type ContextId = u32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Hello {
        version: u32,
    },
    CreateContext {
        context: ContextId,
    },
    DestroyContext {
        context: ContextId,
    },
    /// 清空組字區，不送出任何文字（例如焦點離開）。
    Reset {
        context: ContextId,
    },
    /// 只問引擎會不會處理這個按鍵，不改變狀態。
    TestKey {
        context: ContextId,
        event: KeyEvent,
    },
    Key {
        context: ContextId,
        event: KeyEvent,
    },
    /// 使用者切換了中英模式：候選窗開著就關掉，組字區保留。回應 [`Response::Effects`]。
    ModeChanged {
        context: ContextId,
    },
    /// 游標前已存在的文字（周邊文字），在開始組字的那個按鍵之前送；引擎用到這次組字結束就丟掉，
    /// 不寫入任何檔案或紀錄。宿主不提供時送空字串。回應 [`Response::Ok`]。
    SurroundingText {
        context: ContextId,
        text: String,
    },
    /// 重新轉換：把選取的文字 `selected` 放回組字區；空的表示沒有選取，改放回最近一次送出的
    /// 那一段。`before` 與 `after` 是它前後（沒有選取時是游標前後）的文字，用來判斷讀音，以及
    /// 最近送出的那一段還在不在原處。三段文字本身都不寫入任何檔案或紀錄（只有冒煙測試開的
    /// `--trace` 會印出回應裡的組字區）；之後改選的詞和打字時一樣會學習。
    ///
    /// 回應 [`Response::Effects`]，第一個是 [`Effect::Reclaim`]；不能轉時是
    /// [`Response::CannotReconvert`]。
    Reconvert {
        context: ContextId,
        before: String,
        selected: String,
        after: String,
        /// 只有一個字時要不要附上它的所有讀音（設定由薄殼讀取）。
        lookup: bool,
    },
    /// 設定介面改了主題詞庫：請引擎重新讀取。所有連線的輸入情境都會在下一次開始組字時換上，
    /// 正在組的字不受影響。不需要輸入情境，回應 [`Response::Ok`]。
    ///
    /// 薄殼不送這個請求，所以加入它時沒有升 [`VERSION`]；更舊的引擎會回 [`Response::Error`]。
    Reload,
    /// 設定介面問選字模型現在能不能用。不需要輸入情境，回應 [`Response::Model`]。
    /// 和 [`Self::Reload`] 一樣，薄殼不送，所以沒有升 [`VERSION`]。
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Hello {
        version: u32,
        engine: String,
    },
    Ok,
    TestKey {
        accepted: bool,
    },
    Effects(Vec<Effect>),
    /// 不能重新轉換；組字區與宿主的文字都不變。
    CannotReconvert(CannotReconvert),
    Model(ModelState),
    Error(String),
}

/// 選字模型的狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelState {
    /// 還在背景載入，先用詞庫選字。
    Loading,
    Ready,
    /// 沒有檔案、讀不懂或當掉了，只用詞庫選字。
    Missing,
}

/// 為什麼不能重新轉換；薄殼用一句話告訴使用者。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CannotReconvert {
    /// 沒有可以重新轉換的字。
    Nothing,
    /// 選取的字超過組字區的上限。
    TooLong,
    /// 選取的文字裡沒有中文。
    NoChinese,
    /// 選取範圍跨行。
    MultipleLines,
}

// ---- 框 ----

/// 寫出一個框（長度＋內容）。
pub fn write_frame(w: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame too large",
        ));
    }
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    // 一次寫出，避免長度和內容分成兩次系統呼叫。
    w.write_all(&buf)?;
    w.flush()
}

/// 讀一個框；對方關閉連線時回傳 `UnexpectedEof`。
pub fn read_frame(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(invalid("frame too large"));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(payload)
}

pub fn send_request(w: &mut impl Write, req: &Request) -> io::Result<()> {
    write_frame(w, &encode_request(req))
}

pub fn recv_request(r: &mut impl Read) -> io::Result<Request> {
    decode_request(&read_frame(r)?)
}

pub fn send_response(w: &mut impl Write, resp: &Response) -> io::Result<()> {
    write_frame(w, &encode_response(resp))
}

pub fn recv_response(r: &mut impl Read) -> io::Result<Response> {
    decode_response(&read_frame(r)?)
}

// ---- 編碼 ----

mod tag {
    pub const HELLO: u8 = 1;
    pub const CREATE_CONTEXT: u8 = 2;
    pub const DESTROY_CONTEXT: u8 = 3;
    pub const RESET: u8 = 4;
    pub const TEST_KEY: u8 = 5;
    pub const KEY: u8 = 6;
    pub const MODE_CHANGED: u8 = 7;
    pub const SURROUNDING_TEXT: u8 = 8;
    pub const RELOAD: u8 = 9;
    pub const MODEL: u8 = 11;
    pub const RECONVERT: u8 = 10;

    pub const R_HELLO: u8 = 101;
    pub const R_OK: u8 = 102;
    pub const R_TEST_KEY: u8 = 103;
    pub const R_EFFECTS: u8 = 104;
    pub const R_ERROR: u8 = 105;
    pub const R_CANNOT_RECONVERT: u8 = 106;
    pub const R_MODEL: u8 = 107;

    pub const E_PREEDIT: u8 = 1;
    pub const E_COMMIT: u8 = 2;
    pub const E_PASS_THROUGH: u8 = 3;
    pub const E_CANDIDATES: u8 = 4;
    pub const E_HIDE_CANDIDATES: u8 = 5;
    pub const E_NOTICE: u8 = 6;
    pub const E_RECLAIM: u8 = 7;
}

pub fn encode_request(req: &Request) -> Vec<u8> {
    let mut w = Vec::new();
    match req {
        Request::Hello { version } => {
            w.push(tag::HELLO);
            put_u32(&mut w, *version);
        }
        Request::CreateContext { context } => {
            w.push(tag::CREATE_CONTEXT);
            put_u32(&mut w, *context);
        }
        Request::DestroyContext { context } => {
            w.push(tag::DESTROY_CONTEXT);
            put_u32(&mut w, *context);
        }
        Request::Reset { context } => {
            w.push(tag::RESET);
            put_u32(&mut w, *context);
        }
        Request::TestKey { context, event } => {
            w.push(tag::TEST_KEY);
            put_u32(&mut w, *context);
            put_key_event(&mut w, event);
        }
        Request::Key { context, event } => {
            w.push(tag::KEY);
            put_u32(&mut w, *context);
            put_key_event(&mut w, event);
        }
        Request::ModeChanged { context } => {
            w.push(tag::MODE_CHANGED);
            put_u32(&mut w, *context);
        }
        Request::SurroundingText { context, text } => {
            w.push(tag::SURROUNDING_TEXT);
            put_u32(&mut w, *context);
            put_str(&mut w, text);
        }
        Request::Reconvert {
            context,
            before,
            selected,
            after,
            lookup,
        } => {
            w.push(tag::RECONVERT);
            put_u32(&mut w, *context);
            put_str(&mut w, before);
            put_str(&mut w, selected);
            put_str(&mut w, after);
            w.push(u8::from(*lookup));
        }
        Request::Reload => w.push(tag::RELOAD),
        Request::Model => w.push(tag::MODEL),
    }
    w
}

pub fn decode_request(buf: &[u8]) -> io::Result<Request> {
    let mut r = Reader(buf);
    let req = match r.u8()? {
        tag::HELLO => Request::Hello { version: r.u32()? },
        tag::CREATE_CONTEXT => Request::CreateContext { context: r.u32()? },
        tag::DESTROY_CONTEXT => Request::DestroyContext { context: r.u32()? },
        tag::RESET => Request::Reset { context: r.u32()? },
        tag::TEST_KEY => Request::TestKey {
            context: r.u32()?,
            event: r.key_event()?,
        },
        tag::KEY => Request::Key {
            context: r.u32()?,
            event: r.key_event()?,
        },
        tag::MODE_CHANGED => Request::ModeChanged { context: r.u32()? },
        tag::SURROUNDING_TEXT => Request::SurroundingText {
            context: r.u32()?,
            text: r.string()?,
        },
        tag::RECONVERT => Request::Reconvert {
            context: r.u32()?,
            before: r.string()?,
            selected: r.string()?,
            after: r.string()?,
            lookup: r.bool()?,
        },
        tag::RELOAD => Request::Reload,
        tag::MODEL => Request::Model,
        t => return Err(invalid_owned(format!("unknown request tag {t}"))),
    };
    r.finish()?;
    Ok(req)
}

pub fn encode_response(resp: &Response) -> Vec<u8> {
    let mut w = Vec::new();
    match resp {
        Response::Hello { version, engine } => {
            w.push(tag::R_HELLO);
            put_u32(&mut w, *version);
            put_str(&mut w, engine);
        }
        Response::Ok => w.push(tag::R_OK),
        Response::TestKey { accepted } => {
            w.push(tag::R_TEST_KEY);
            w.push(u8::from(*accepted));
        }
        Response::Effects(effects) => {
            w.push(tag::R_EFFECTS);
            put_u32(&mut w, effects.len() as u32);
            for e in effects {
                put_effect(&mut w, e);
            }
        }
        Response::CannotReconvert(reason) => {
            w.push(tag::R_CANNOT_RECONVERT);
            w.push(match reason {
                CannotReconvert::Nothing => 0,
                CannotReconvert::TooLong => 1,
                CannotReconvert::NoChinese => 2,
                CannotReconvert::MultipleLines => 3,
            });
        }
        Response::Model(state) => {
            w.push(tag::R_MODEL);
            w.push(match state {
                ModelState::Loading => 0,
                ModelState::Ready => 1,
                ModelState::Missing => 2,
            });
        }
        Response::Error(msg) => {
            w.push(tag::R_ERROR);
            put_str(&mut w, msg);
        }
    }
    w
}

pub fn decode_response(buf: &[u8]) -> io::Result<Response> {
    let mut r = Reader(buf);
    let resp = match r.u8()? {
        tag::R_HELLO => Response::Hello {
            version: r.u32()?,
            engine: r.string()?,
        },
        tag::R_OK => Response::Ok,
        tag::R_TEST_KEY => Response::TestKey {
            accepted: r.bool()?,
        },
        tag::R_EFFECTS => {
            let n = r.u32()? as usize;
            let mut effects = Vec::with_capacity(n.min(16));
            for _ in 0..n {
                effects.push(r.effect()?);
            }
            Response::Effects(effects)
        }
        tag::R_CANNOT_RECONVERT => Response::CannotReconvert(match r.u8()? {
            0 => CannotReconvert::Nothing,
            1 => CannotReconvert::TooLong,
            2 => CannotReconvert::NoChinese,
            3 => CannotReconvert::MultipleLines,
            v => {
                return Err(invalid_owned(format!(
                    "unknown reason not to reconvert {v}"
                )));
            }
        }),
        tag::R_MODEL => Response::Model(match r.u8()? {
            0 => ModelState::Loading,
            1 => ModelState::Ready,
            2 => ModelState::Missing,
            v => return Err(invalid_owned(format!("unknown model state {v}"))),
        }),
        tag::R_ERROR => Response::Error(r.string()?),
        t => return Err(invalid_owned(format!("unknown response tag {t}"))),
    };
    r.finish()?;
    Ok(resp)
}

fn put_u32(w: &mut Vec<u8>, v: u32) {
    w.extend_from_slice(&v.to_le_bytes());
}

fn put_str(w: &mut Vec<u8>, s: &str) {
    put_u32(w, s.len() as u32);
    w.extend_from_slice(s.as_bytes());
}

fn put_key(w: &mut Vec<u8>, key: Key) {
    let (code, value) = match key {
        Key::Char(c) => (0u8, c as u32),
        Key::Space => (1, 0),
        Key::Enter => (2, 0),
        Key::Backspace => (3, 0),
        Key::Delete => (4, 0),
        Key::Esc => (5, 0),
        Key::Tab => (6, 0),
        Key::Left => (7, 0),
        Key::Right => (8, 0),
        Key::Up => (9, 0),
        Key::Down => (10, 0),
        Key::Home => (11, 0),
        Key::End => (12, 0),
        Key::PageUp => (13, 0),
        Key::PageDown => (14, 0),
        Key::F(n) => (15, n.into()),
    };
    w.push(code);
    put_u32(w, value);
}

fn put_modifiers(w: &mut Vec<u8>, m: Modifiers) {
    w.push(u8::from(m.shift) | u8::from(m.ctrl) << 1 | u8::from(m.alt) << 2);
}

fn put_chord(w: &mut Vec<u8>, c: Chord) {
    put_key(w, c.key);
    put_modifiers(w, c.modifiers);
}

fn put_key_event(w: &mut Vec<u8>, e: &KeyEvent) {
    put_key(w, e.key);
    let mods = u8::from(e.shift)
        | u8::from(e.ctrl) << 1
        | u8::from(e.alt) << 2
        | u8::from(e.caps_lock) << 3
        | u8::from(e.english) << 4
        | u8::from(e.fullwidth) << 5
        | u8::from(e.halfwidth_punctuation) << 6
        | u8::from(e.strict_tones) << 7;
    w.push(mods);
    w.push(u8::from(e.strict_keys));
    w.push(e.fuzzy);
    w.push(u8::from(e.mixed_english));
    put_chord(w, e.shortcuts.reject);
    put_modifiers(w, e.shortcuts.add_phrase);
    put_chord(w, e.shortcuts.symbols);
}

fn put_effect(w: &mut Vec<u8>, e: &Effect) {
    match e {
        Effect::Preedit(p) => {
            w.push(tag::E_PREEDIT);
            put_u32(w, p.segments.len() as u32);
            for s in &p.segments {
                put_str(w, &s.text);
                put_u32(w, s.syllables);
                w.push(u8::from(s.pinned));
            }
            put_u32(w, p.cursor);
            put_str(w, &p.pending);
            w.push(u8::from(p.selected));
        }
        Effect::Commit(text) => {
            w.push(tag::E_COMMIT);
            put_str(w, text);
        }
        Effect::Reclaim(text) => {
            w.push(tag::E_RECLAIM);
            put_str(w, text);
        }
        Effect::PassThrough => w.push(tag::E_PASS_THROUGH),
        Effect::Candidates(list) => {
            w.push(tag::E_CANDIDATES);
            put_u32(w, list.items.len() as u32);
            for c in &list.items {
                put_str(w, &c.text);
                put_str(w, &c.hint);
                put_u32(w, c.start);
                put_u32(w, c.syllables);
                w.push(u8::from(c.demoted));
            }
            put_u32(w, list.selected);
            put_u32(w, list.page_size);
            match &list.layout {
                CandidateLayout::Words => w.push(0),
                CandidateLayout::SymbolCategories => w.push(1),
                CandidateLayout::SymbolGrid { title } => {
                    w.push(2);
                    put_str(w, title);
                }
                CandidateLayout::EmojiGrid { title } => {
                    w.push(3);
                    put_str(w, title);
                }
            }
            w.push(u8::from(list.lookup.is_some()));
            if let Some(lookup) = &list.lookup {
                put_str(w, &lookup.text);
                put_u32(w, lookup.readings.len() as u32);
                for r in &lookup.readings {
                    put_str(w, &r.zhuyin);
                    put_str(w, &r.example);
                }
            }
        }
        Effect::HideCandidates => w.push(tag::E_HIDE_CANDIDATES),
        Effect::Notice(notice) => {
            let (kind, word) = match notice {
                Notice::Rejected(word) => (0, word),
                Notice::Restored(word) => (1, word),
                Notice::Removed(word) => (2, word),
                Notice::RejectedHere(word) => (3, word),
            };
            w.push(tag::E_NOTICE);
            w.push(kind);
            put_str(w, word);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.0.len() < n {
            return Err(invalid("truncated message"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            v => Err(invalid_owned(format!("invalid bool {v}"))),
        }
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn string(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        let bytes = self.take(n)?.to_vec();
        String::from_utf8(bytes).map_err(|_| invalid("invalid UTF-8"))
    }

    fn key(&mut self) -> io::Result<Key> {
        let code = self.u8()?;
        let value = self.u32()?;
        Ok(match code {
            0 => Key::Char(char::from_u32(value).ok_or_else(|| invalid("invalid char"))?),
            1 => Key::Space,
            2 => Key::Enter,
            3 => Key::Backspace,
            4 => Key::Delete,
            5 => Key::Esc,
            6 => Key::Tab,
            7 => Key::Left,
            8 => Key::Right,
            9 => Key::Up,
            10 => Key::Down,
            11 => Key::Home,
            12 => Key::End,
            13 => Key::PageUp,
            14 => Key::PageDown,
            15 => match value {
                1..=12 => Key::F(value as u8),
                n => return Err(invalid_owned(format!("invalid function key {n}"))),
            },
            c => return Err(invalid_owned(format!("unknown key code {c}"))),
        })
    }

    fn modifiers(&mut self) -> io::Result<Modifiers> {
        match self.u8()? {
            bits @ 0..=7 => Ok(Modifiers {
                shift: bits & 1 != 0,
                ctrl: bits & 2 != 0,
                alt: bits & 4 != 0,
            }),
            bits => Err(invalid_owned(format!("invalid modifiers {bits}"))),
        }
    }

    fn chord(&mut self) -> io::Result<Chord> {
        Ok(Chord {
            key: self.key()?,
            modifiers: self.modifiers()?,
        })
    }

    fn key_event(&mut self) -> io::Result<KeyEvent> {
        let key = self.key()?;
        let mods = self.u8()?;
        Ok(KeyEvent {
            key,
            shift: mods & 1 != 0,
            ctrl: mods & 2 != 0,
            alt: mods & 4 != 0,
            caps_lock: mods & 8 != 0,
            english: mods & 16 != 0,
            fullwidth: mods & 32 != 0,
            halfwidth_punctuation: mods & 64 != 0,
            strict_tones: mods & 128 != 0,
            strict_keys: self.bool()?,
            fuzzy: self.u8()?,
            mixed_english: self.bool()?,
            shortcuts: Shortcuts {
                reject: self.chord()?,
                add_phrase: self.modifiers()?,
                symbols: self.chord()?,
            },
        })
    }

    fn effect(&mut self) -> io::Result<Effect> {
        Ok(match self.u8()? {
            tag::E_PREEDIT => {
                let n = self.u32()? as usize;
                let mut segments = Vec::with_capacity(n.min(64));
                for _ in 0..n {
                    segments.push(PreeditSegment {
                        text: self.string()?,
                        syllables: self.u32()?,
                        pinned: self.bool()?,
                    });
                }
                Effect::Preedit(Preedit {
                    segments,
                    cursor: self.u32()?,
                    pending: self.string()?,
                    selected: self.bool()?,
                })
            }
            tag::E_COMMIT => Effect::Commit(self.string()?),
            tag::E_RECLAIM => Effect::Reclaim(self.string()?),
            tag::E_PASS_THROUGH => Effect::PassThrough,
            tag::E_CANDIDATES => {
                let n = self.u32()? as usize;
                let mut items = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    items.push(Candidate {
                        text: self.string()?,
                        hint: self.string()?,
                        start: self.u32()?,
                        syllables: self.u32()?,
                        demoted: self.bool()?,
                    });
                }
                let selected = self.u32()?;
                let page_size = self.u32()?;
                let layout = match self.u8()? {
                    0 => CandidateLayout::Words,
                    1 => CandidateLayout::SymbolCategories,
                    2 => CandidateLayout::SymbolGrid {
                        title: self.string()?,
                    },
                    3 => CandidateLayout::EmojiGrid {
                        title: self.string()?,
                    },
                    t => return Err(invalid_owned(format!("unknown candidate layout {t}"))),
                };
                let lookup = self.bool()?.then(|| self.lookup()).transpose()?;
                if page_size == 0 || (selected as usize) >= items.len() {
                    return Err(invalid("invalid candidate list"));
                }
                Effect::Candidates(CandidateList {
                    items,
                    selected,
                    page_size,
                    layout,
                    lookup,
                })
            }
            tag::E_HIDE_CANDIDATES => Effect::HideCandidates,
            tag::E_NOTICE => Effect::Notice(match self.u8()? {
                0 => Notice::Rejected(self.string()?),
                1 => Notice::Restored(self.string()?),
                2 => Notice::Removed(self.string()?),
                3 => Notice::RejectedHere(self.string()?),
                t => return Err(invalid_owned(format!("unknown notice {t}"))),
            }),
            t => return Err(invalid_owned(format!("unknown effect tag {t}"))),
        })
    }

    fn lookup(&mut self) -> io::Result<Lookup> {
        let text = self.string()?;
        let n = self.u32()? as usize;
        let mut readings = Vec::with_capacity(n.min(16));
        for _ in 0..n {
            readings.push(Reading {
                zhuyin: self.string()?,
                example: self.string()?,
            });
        }
        if readings.is_empty() {
            return Err(invalid("a lookup without readings"));
        }
        Ok(Lookup { text, readings })
    }

    fn finish(&self) -> io::Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(invalid("trailing bytes"))
        }
    }
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn invalid_owned(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_preedit() -> Preedit {
        Preedit {
            segments: vec![
                PreeditSegment {
                    text: "你好".into(),
                    syllables: 2,
                    pinned: false,
                },
                PreeditSegment {
                    text: "ㄅㄚ".into(),
                    syllables: 1,
                    pinned: true,
                },
            ],
            cursor: 3,
            pending: "ㄋㄧ".into(),
            selected: true,
        }
    }

    #[test]
    fn requests_round_trip() {
        let event = KeyEvent {
            key: Key::Char('ㄅ'),
            shift: true,
            ctrl: false,
            alt: true,
            caps_lock: true,
            english: true,
            fullwidth: true,
            halfwidth_punctuation: true,
            strict_tones: true,
            strict_keys: true,
            fuzzy: 0b101,
            mixed_english: true,
            shortcuts: Shortcuts {
                reject: Chord {
                    key: Key::Backspace,
                    modifiers: Modifiers::CTRL_SHIFT,
                },
                add_phrase: Modifiers::ALT,
                symbols: Chord {
                    key: Key::F(12),
                    modifiers: Modifiers::NONE,
                },
            },
        };
        let reqs = [
            Request::Hello { version: VERSION },
            Request::CreateContext { context: 7 },
            Request::DestroyContext { context: 7 },
            Request::Reset { context: u32::MAX },
            Request::ModeChanged { context: 3 },
            Request::SurroundingText {
                context: 3,
                text: "第一行\n𠀀版本".into(),
            },
            Request::SurroundingText {
                context: 3,
                text: String::new(),
            },
            Request::Reconvert {
                context: 3,
                before: "剛送出的𠀀".into(),
                selected: String::new(),
                after: String::new(),
                lookup: false,
            },
            Request::Reconvert {
                context: 3,
                before: "前文".into(),
                selected: "選取的𠀀".into(),
                after: "\n後文".into(),
                lookup: true,
            },
            Request::Reload,
            Request::Model,
            Request::TestKey { context: 1, event },
            Request::Key {
                context: 2,
                event: KeyEvent::plain(Key::PageDown),
            },
            Request::Key {
                context: 2,
                event: KeyEvent::plain(Key::F(1)),
            },
        ];
        for req in reqs {
            assert_eq!(decode_request(&encode_request(&req)).unwrap(), req);
        }
    }

    #[test]
    fn responses_round_trip() {
        let resps = [
            Response::Hello {
                version: VERSION,
                engine: "ime-engine 0.0.1".into(),
            },
            Response::Ok,
            Response::TestKey { accepted: true },
            Response::Effects(vec![
                Effect::Commit("市場".into()),
                Effect::Reclaim("市場".into()),
                Effect::Preedit(sample_preedit()),
                Effect::PassThrough,
                Effect::Candidates(sample_candidates()),
                Effect::Candidates(CandidateList {
                    layout: CandidateLayout::EmojiGrid {
                        title: "「笑」的表情".into(),
                    },
                    ..sample_candidates()
                }),
                Effect::Candidates(CandidateList {
                    layout: CandidateLayout::Words,
                    lookup: Some(sample_lookup()),
                    ..sample_candidates()
                }),
                Effect::HideCandidates,
                Effect::Notice(Notice::Rejected("坂本".into())),
                Effect::Notice(Notice::RejectedHere("坂本".into())),
                Effect::Notice(Notice::Restored("坂本".into())),
                Effect::Notice(Notice::Removed("信賞".into())),
            ]),
            Response::Effects(vec![]),
            Response::CannotReconvert(CannotReconvert::Nothing),
            Response::CannotReconvert(CannotReconvert::TooLong),
            Response::CannotReconvert(CannotReconvert::NoChinese),
            Response::CannotReconvert(CannotReconvert::MultipleLines),
            Response::Model(ModelState::Loading),
            Response::Model(ModelState::Ready),
            Response::Model(ModelState::Missing),
            Response::Error("no such context".into()),
        ];
        for resp in resps {
            assert_eq!(decode_response(&encode_response(&resp)).unwrap(), resp);
        }
    }

    #[test]
    fn frames_round_trip_over_a_stream() {
        let mut buf = Vec::new();
        send_request(&mut buf, &Request::Hello { version: 1 }).unwrap();
        send_response(&mut buf, &Response::Ok).unwrap();
        let mut r = buf.as_slice();
        assert_eq!(recv_request(&mut r).unwrap(), Request::Hello { version: 1 });
        assert_eq!(recv_response(&mut r).unwrap(), Response::Ok);
        assert_eq!(
            read_frame(&mut r).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn malformed_messages_are_rejected() {
        assert!(decode_request(&[]).is_err());
        assert!(decode_request(&[99]).is_err(), "unknown tag");
        assert!(decode_request(&[tag::HELLO, 1, 0]).is_err(), "truncated");
        let mut extra = encode_request(&Request::Reset { context: 1 });
        extra.push(0);
        assert!(decode_request(&extra).is_err(), "trailing bytes");
        // 損壞的長度欄位不能讓對方配置大量記憶體。
        let huge = (MAX_FRAME as u32 + 1).to_le_bytes();
        assert!(read_frame(&mut huge.as_slice()).is_err());
        // 無效的字元碼點。
        let mut bad = vec![tag::KEY];
        bad.extend_from_slice(&1u32.to_le_bytes());
        bad.push(0);
        bad.extend_from_slice(&0xD800u32.to_le_bytes());
        bad.push(0);
        assert!(decode_request(&bad).is_err());
    }

    #[test]
    fn preedit_display_appends_pending_symbols() {
        assert_eq!(sample_preedit().display(), "你好ㄅㄚㄋㄧ");
        assert!(Preedit::default().is_empty());
    }

    fn preedit(segments: &[(&str, u32)], cursor: u32, pending: &str) -> Preedit {
        Preedit {
            segments: segments
                .iter()
                .map(|&(text, syllables)| PreeditSegment {
                    text: text.into(),
                    syllables,
                    pinned: false,
                })
                .collect(),
            cursor,
            pending: pending.into(),
            selected: false,
        }
    }

    #[test]
    fn layout_puts_pending_symbols_and_caret_at_the_cursor() {
        let segs = [("市場", 2), ("好", 1)];
        assert_eq!(preedit(&segs, 3, "").layout(), ("市場好".into(), 3));
        assert_eq!(preedit(&segs, 0, "ㄋ").layout(), ("ㄋ市場好".into(), 1));
        assert_eq!(preedit(&segs, 2, "ㄋ").layout(), ("市場ㄋ好".into(), 3));
        // 游標在「市場」中間：從字中間切開。
        assert_eq!(preedit(&segs, 1, "ㄋ").layout(), ("市ㄋ場好".into(), 2));
        assert_eq!(preedit(&segs, 1, "").layout(), ("市場好".into(), 1));
        // 注音佔位的音節字數和音節數不同：游標放在它之後。
        let unknown = [("ㄅㄚ", 1), ("好", 1)];
        assert_eq!(preedit(&unknown, 1, "").layout(), ("ㄅㄚ好".into(), 2));
        assert_eq!(preedit(&[], 0, "ㄋㄧ").layout(), ("ㄋㄧ".into(), 2));
    }

    fn sample_lookup() -> Lookup {
        let reading = |zhuyin: &str, example: &str| Reading {
            zhuyin: zhuyin.into(),
            example: example.into(),
        };
        Lookup {
            text: "重".into(),
            readings: vec![reading("ㄔㄨㄥˊ", "重新"), reading("ㄓㄨㄥˋ", "")],
        }
    }

    fn sample_candidates() -> CandidateList {
        let items = (0..23)
            .map(|i| Candidate {
                text: format!("詞{i}"),
                hint: if i == 0 {
                    "→←↑".into()
                } else {
                    String::new()
                },
                start: if i < 3 { 0 } else { 1 },
                syllables: if i < 3 { 2 } else { 1 },
                demoted: i == 1,
            })
            .collect();
        CandidateList {
            items,
            selected: 12,
            page_size: 10,
            layout: CandidateLayout::SymbolGrid {
                title: "箭頭".into(),
            },
            lookup: None,
        }
    }

    #[test]
    fn candidate_pages() {
        let mut list = sample_candidates();
        assert_eq!((list.page(), list.page_count()), (1, 3));
        assert_eq!(list.page_items().len(), 10);
        assert_eq!(list.page_items()[0].text, "詞10");
        assert!(list.has_previous_page() && list.has_next_page());
        list.selected = 22;
        assert_eq!(list.page_items().len(), 3, "last page is short");
        assert!(!list.has_next_page());
    }

    #[test]
    fn invalid_candidate_lists_are_rejected() {
        let mut list = sample_candidates();
        list.selected = 23;
        let bytes = encode_response(&Response::Effects(vec![Effect::Candidates(list)]));
        assert!(decode_response(&bytes).is_err(), "selection out of range");
        let mut list = sample_candidates();
        let mut lookup = sample_lookup();
        lookup.readings.clear();
        list.lookup = Some(lookup);
        let bytes = encode_response(&Response::Effects(vec![Effect::Candidates(list)]));
        assert!(decode_response(&bytes).is_err(), "no reading to show");
    }

    #[test]
    fn spans_cover_each_segment_and_the_pending_symbols() {
        let segs = [("市場", 2), ("好", 1)];
        let seg = |range, i, syllables| Span {
            range,
            segment: Some(i),
            syllables,
        };
        let pending = |range, at| Span {
            range,
            segment: None,
            syllables: at..at,
        };
        assert_eq!(
            preedit(&segs, 3, "").spans(),
            [seg(0..2, 0, 0..2), seg(2..3, 1, 2..3)]
        );
        assert_eq!(
            preedit(&segs, 2, "ㄋ").spans(),
            [seg(0..2, 0, 0..2), pending(2..3, 2), seg(3..4, 1, 2..3)]
        );
        // 游標在「市場」中間：同一段切成兩塊，中間是未完成的注音。
        assert_eq!(
            preedit(&segs, 1, "ㄋ").spans(),
            [
                seg(0..1, 0, 0..1),
                pending(1..2, 1),
                seg(2..3, 0, 1..2),
                seg(3..4, 1, 2..3)
            ]
        );
        // 沒有未完成的注音時不切開，也不產生空的範圍。
        assert_eq!(
            preedit(&segs, 1, "").spans(),
            [seg(0..2, 0, 0..2), seg(2..3, 1, 2..3)]
        );
        assert_eq!(
            preedit(&[("𠀀", 1)], 1, "ㄋ").spans(),
            [seg(0..2, 0, 0..1), pending(2..3, 1)]
        );
    }

    #[test]
    fn layout_counts_utf16_units() {
        // 擴充區漢字在 UTF-16 佔兩個單位。
        let p = preedit(&[("𠀀", 1), ("好", 1)], 1, "");
        assert_eq!(p.layout(), ("𠀀好".into(), 2));
    }
}
