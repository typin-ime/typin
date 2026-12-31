//! 組字區與候選窗的呈現規則（m1.md「組字區與候選窗的呈現」、D1–D6）。
//! 純計算、不碰 Win32，所以可以在任何平台上測試。

use std::borrow::Cow;
use std::ops::Range;

use ime_protocol::{Candidate, CandidateLayout, CandidateList, Preedit, Span};

/// 組字區每一塊的底線（D2）：只用形狀表達狀態，顏色跟隨宿主文字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Underline {
    /// 自動段落與未完成的注音符號：細虛線。
    Dotted,
    /// 使用者固定的段落：細實線。
    Solid,
    /// 游標所在段（候選窗作用的對象）：粗實線。
    Bold,
}

/// 組字區要怎麼標示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marks {
    /// 每一塊的範圍（UTF-16）與底線。
    pub underlines: Vec<(Range<usize>, Underline)>,
    /// 候選窗對齊用的範圍（D6）：第一個候選（最長）在組字區文字中的範圍。
    /// 移動選取時不變，窗才不會左右跳。候選窗關著時就是粗實線那段。
    pub anchor: Option<Range<usize>>,
}

fn span_of(c: &Candidate) -> Range<u32> {
    c.start..c.start + c.syllables
}

/// 候選會取代組字區裡的字（符號表則是插入新的字）。
fn replaces_text(list: &CandidateList) -> bool {
    matches!(
        list.layout,
        CandidateLayout::Words | CandidateLayout::EmojiGrid { .. }
    )
}

/// 橫式與直式候選窗裡一個候選最多顯示幾個字（mockup `feat-4e`）。
const MAX_SHOWN_CHARS: usize = 16;

/// 候選在窗裡顯示的文字：長的快速片語只顯示第一行的前 [`MAX_SHOWN_CHARS`] 個字，後面加「…」。
/// 報讀與送出的仍是全文。
pub fn shown_text(text: &str) -> Cow<'_, str> {
    let line = text.lines().next().unwrap_or_default();
    let end = line
        .char_indices()
        .nth(MAX_SHOWN_CHARS)
        .map_or(line.len(), |(i, _)| i);
    if end == text.len() {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("{}…", line[..end].trim_end()))
    }
}

/// 粗實線的音節範圍：候選窗開著時是選取的候選會取代的字；關著時是游標後面那段
/// （按 ↓ 會改的那段）。游標在尾端時是在打字，沒有粗實線。
fn bold_syllables(preedit: &Preedit, candidates: Option<&CandidateList>) -> Option<Range<u32>> {
    if let Some(list) = candidates {
        if !replaces_text(list) {
            return None;
        }
        return list.items.get(list.selected as usize).map(span_of);
    }
    let mut pos = 0;
    for seg in &preedit.segments {
        let end = pos + seg.syllables;
        if (pos..end).contains(&preedit.cursor) {
            return Some(pos..end);
        }
        pos = end;
    }
    None
}

/// 一塊文字裡對應音節 `r` 的 UTF-16 範圍；`r` 和這塊沒有交集時回傳 `None`。
/// 一個字一個音節時可以切到字；否則（例如以注音佔位的音節）只能整塊。
fn piece(span: &Span, text: &[u16], r: &Range<u32>) -> Option<Range<usize>> {
    let start = span.syllables.start.max(r.start);
    let end = span.syllables.end.min(r.end);
    if start >= end {
        return None;
    }
    let chars: Vec<usize> = char::decode_utf16(text[span.range.clone()].iter().copied())
        .map(|c| c.map_or(1, char::len_utf16))
        .collect();
    if chars.len() != span.syllables.len() {
        return Some(span.range.clone());
    }
    let offset = |syllable: u32| -> usize {
        span.range.start
            + chars[..(syllable - span.syllables.start) as usize]
                .iter()
                .sum::<usize>()
    };
    Some(offset(start)..offset(end))
}

pub fn marks(preedit: &Preedit, candidates: Option<&CandidateList>) -> Marks {
    let bold = bold_syllables(preedit, candidates);
    let anchor = match candidates {
        Some(list) if replaces_text(list) => list.items.first().map(span_of),
        Some(_) => None,
        None => bold.clone(),
    };
    let text: Vec<u16> = preedit.display().encode_utf16().collect();
    let mut marks = Marks {
        underlines: Vec::new(),
        anchor: None,
    };
    for span in preedit.spans() {
        let Some(i) = span.segment else {
            marks.underlines.push((span.range, Underline::Dotted));
            continue;
        };
        if let Some(r) = anchor.as_ref().and_then(|a| piece(&span, &text, a)) {
            let a = marks.anchor.get_or_insert(r.clone());
            a.start = a.start.min(r.start);
            a.end = a.end.max(r.end);
        }
        let base = if preedit.segments[i].pinned {
            Underline::Solid
        } else {
            Underline::Dotted
        };
        let Some(b) = bold.as_ref().and_then(|b| piece(&span, &text, b)) else {
            marks.underlines.push((span.range, base));
            continue;
        };
        // 選取的候選只蓋住這塊的一部分時，切成前、中、後三塊。
        for (r, line) in [
            (span.range.start..b.start, base),
            (b.clone(), Underline::Bold),
            (b.end..span.range.end, base),
        ] {
            if r.is_empty() {
                continue;
            }
            // 跨段的候選接成一整條粗實線。
            match marks.underlines.last_mut() {
                Some((last, Underline::Bold)) if line == Underline::Bold && last.end == r.start => {
                    last.end = r.end;
                }
                _ => marks.underlines.push((r, line)),
            }
        }
    }
    marks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

/// 候選窗外框的參數。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub orientation: Orientation,
    /// 實際像素對 DIP 的倍率：螢幕 DPI ÷ 96 × Windows「文字大小」。
    pub scale: f32,
    /// 邊框佔的寬度（DIP）：一般 1，對比佈景主題 2，自訂的邊框更寬。
    pub border: f32,
    /// 每個候選的上下左右比預設多留多少（DIP）；負的是比較密。
    pub spacing: f32,
}

/// 一個候選量出來的寬度（實際像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemSize {
    pub number: f32,
    pub word: f32,
    /// 次要說明文字寬度（符號表分類層的代表符號，其餘為 0）。
    pub hint: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemBox {
    /// 候選的底色範圍（相對於窗的左上角）。
    pub rect: Rect,
    /// 數字、字與次要說明文字的左緣（相對於 `rect`）。
    pub number_x: f32,
    pub word_x: f32,
    pub hint_x: f32,
}

/// 候選窗的排版，單位都是實際像素。
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub width: f32,
    pub height: f32,
    /// 符號層頂端的分類名稱位置（一般選字與分類層為 `None`）。
    pub header: Option<Rect>,
    pub items: Vec<ItemBox>,
    /// 上一頁、下一頁箭頭的位置，並排在一處：橫式在最右邊、直式在最下面（D14）。
    /// 超過一頁時兩格都在，換頁時候選不跳動；只有一頁時寬高為 0。
    pub previous: Rect,
    pub next: Rect,
    /// 第一個候選的字離窗左緣多遠；窗要往左移這麼多，字才對齊游標所在段（D6）。
    pub first_word_x: f32,
    /// 讀音列；見 [`Geometry::add_readings`]。
    pub readings: Option<ReadingRow>,
}

/// 候選窗貼著組字區那一側的一列讀音（mockup `look-*`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ReadingRow {
    /// 每個讀音（注音加例詞）的位置。
    pub boxes: Vec<Rect>,
    /// 整列的淡底，從邊框到邊框。
    pub band: Rect,
}

/// 讀音列量出來的尺寸（實際像素）。
#[derive(Debug, Clone, Copy)]
pub struct ReadingSizes<'a> {
    /// 每個讀音（注音加例詞）的寬度。
    pub widths: &'a [f32],
    pub line_height: f32,
    /// 橫式的窗最寬到哪裡；直式照窗本來的寬度。
    pub max_width: f32,
}

impl Geometry {
    /// 在候選上方加一列讀音，靠左對齊候選的數字（D28）。放不下就換行，絕不截斷；
    /// 窗只在連一個讀音都放不下時才為它加寬（橫式先加寬到 `max_width`）。
    pub fn add_readings(&mut self, frame: Frame, sizes: ReadingSizes<'_>) {
        let s = frame.scale;
        let border = frame.border * s;
        let gap = dip::READING_GAP * s;
        let left = border + (dip::PAD + dip::ITEM_LEFT + frame.spacing) * s;
        let around = left + dip::READING_RIGHT * s + border;
        let widest = sizes.widths.iter().copied().fold(0.0, f32::max);
        let one_line =
            sizes.widths.iter().sum::<f32>() + gap * sizes.widths.len().saturating_sub(1) as f32;
        let wanted = match frame.orientation {
            Orientation::Horizontal => (around + one_line).min(sizes.max_width),
            Orientation::Vertical => 0.0,
        };
        let width = self.width.max(wanted).max(around + widest);
        if frame.orientation == Orientation::Vertical {
            // 直式的候選撐滿窗寬，箭頭以中線為界。
            let extra = width - self.width;
            for item in &mut self.items {
                item.rect.w += extra;
            }
            self.previous.x += extra / 2.0;
            self.next.x += extra / 2.0;
        }
        self.width = width;

        // 多留一點誤差，剛好放得下的一行才不會因為浮點數誤差換行。
        let right = width - around + left + 0.01;
        let (mut x, mut y) = (left, border + dip::READING_VERTICAL * s);
        let mut boxes = Vec::with_capacity(sizes.widths.len());
        for &w in sizes.widths {
            if x > left && x + w > right {
                x = left;
                y += sizes.line_height + dip::READING_LINE_GAP * s;
            }
            boxes.push(Rect {
                x,
                y,
                w,
                h: sizes.line_height,
            });
            x += w + gap;
        }
        let band = Rect {
            x: border,
            y: border,
            w: width - 2.0 * border,
            h: y + sizes.line_height + dip::READING_VERTICAL * s - border,
        };
        self.move_candidates(band.h);
        self.height += band.h;
        self.readings = Some(ReadingRow { boxes, band });
    }

    /// 窗翻到組字區上方時，把讀音列換到窗的底端，仍然緊貼組字區。
    pub fn move_readings_to_bottom(&mut self, frame: Frame) {
        let Some(mut row) = self.readings.take() else {
            return;
        };
        let border = frame.border * frame.scale;
        self.move_candidates(-row.band.h);
        let dy = self.height - border - row.band.h - row.band.y;
        row.band.y += dy;
        for b in &mut row.boxes {
            b.y += dy;
        }
        self.readings = Some(row);
    }

    fn move_candidates(&mut self, dy: f32) {
        for item in &mut self.items {
            item.rect.y += dy;
        }
        self.previous.y += dy;
        self.next.y += dy;
    }
}

pub const GRID_CELL_VERTICAL: f32 = 4.0;

/// mockup 的尺寸（DIP，100% 縮放、文字大小 100%）。
mod dip {
    pub const PAD: f32 = 4.0;
    pub const ITEM_LEFT: f32 = 12.0;
    pub const ITEM_RIGHT: f32 = 10.0;
    pub const ITEM_VERTICAL: f32 = 5.0;
    pub const NUMBER_GAP: f32 = 6.0;
    pub const HINT_GAP: f32 = 10.0;
    /// 數字格最少 0.7em（數字 12 DIP），1 到 0 的寬度不同時字仍然對齊。
    pub const NUMBER_MIN: f32 = 8.4;
    pub const ARROW_WIDTH: f32 = 18.0;
    pub const ARROW_HEIGHT: f32 = 16.0;
    /// 直式並排在底部時每個箭頭的寬度。
    pub const VERTICAL_ARROW_WIDTH: f32 = 24.0;
    pub const VERTICAL_MIN_WIDTH: f32 = 128.0;
    pub const CATEGORY_MIN_WIDTH: f32 = 220.0;
    pub const GRID_CELL_LEFT: f32 = 10.0;
    pub const GRID_CELL_RIGHT: f32 = 8.0;
    pub const GRID_CELL_VERTICAL: f32 = super::GRID_CELL_VERTICAL;
    pub const GRID_GAP: f32 = 2.0;
    pub const HEADER_LEFT: f32 = 6.0;
    pub const HEADER_TOP: f32 = 4.0;
    pub const HEADER_BOTTOM: f32 = 6.0;
    pub const READING_VERTICAL: f32 = 6.0;
    pub const READING_RIGHT: f32 = 14.0;
    /// 同一行的兩個讀音之間、以及兩行之間。
    pub const READING_GAP: f32 = 16.0;
    pub const READING_LINE_GAP: f32 = 4.0;
}

/// 排版候選窗。`line_height` 是候選字一行的高度（實際像素）；
/// `multi_page` 為真時才留換頁箭頭的位置（D14）。
pub fn geometry(frame: Frame, items: &[ItemSize], line_height: f32, multi_page: bool) -> Geometry {
    geometry_with_min_width(
        frame,
        items,
        line_height,
        dip::VERTICAL_MIN_WIDTH,
        multi_page,
    )
}

/// 排版符號表分類層（直式、最小寬度 220 DIP，每列可帶代表符號）。
/// 換頁箭頭同直式候選窗（D14）。
pub fn symbol_categories_geometry(
    frame: Frame,
    items: &[ItemSize],
    line_height: f32,
    multi_page: bool,
) -> Geometry {
    geometry_with_min_width(
        Frame {
            orientation: Orientation::Vertical,
            ..frame
        },
        items,
        line_height,
        dip::CATEGORY_MIN_WIDTH,
        multi_page,
    )
}

fn geometry_with_min_width(
    frame: Frame,
    items: &[ItemSize],
    line_height: f32,
    vertical_min_width: f32,
    multi_page: bool,
) -> Geometry {
    let s = frame.scale;
    let inset = (frame.border + dip::PAD) * s;
    let item_height = line_height + 2.0 * (dip::ITEM_VERTICAL + frame.spacing) * s;
    let number_cell = |i: &ItemSize| i.number.max(dip::NUMBER_MIN * s);
    let hint_extra = |i: &ItemSize| {
        if i.hint > 0.0 {
            dip::HINT_GAP * s + i.hint
        } else {
            0.0
        }
    };
    let item_width = |i: &ItemSize| {
        (dip::ITEM_LEFT + dip::NUMBER_GAP + dip::ITEM_RIGHT + 2.0 * frame.spacing) * s
            + number_cell(i)
            + i.word
            + hint_extra(i)
    };
    let item_box = |rect: Rect, i: &ItemSize| {
        let number_x = (dip::ITEM_LEFT + frame.spacing) * s;
        let word_x = number_x + number_cell(i) + dip::NUMBER_GAP * s;
        ItemBox {
            rect,
            number_x,
            word_x,
            hint_x: word_x + i.word + dip::HINT_GAP * s,
        }
    };
    let mut boxes = Vec::with_capacity(items.len());
    let (width, height, previous, next) = match frame.orientation {
        Orientation::Horizontal => {
            let arrow = if multi_page {
                dip::ARROW_WIDTH * s
            } else {
                0.0
            };
            let mut x = inset;
            for i in items {
                let w = item_width(i);
                boxes.push(item_box(
                    Rect {
                        x,
                        y: inset,
                        w,
                        h: item_height,
                    },
                    i,
                ));
                x += w;
            }
            let previous = Rect {
                x,
                y: inset,
                w: arrow,
                h: item_height,
            };
            let next = Rect {
                x: x + arrow,
                ..previous
            };
            let width = x + 2.0 * arrow + inset;
            (width, item_height + 2.0 * inset, previous, next)
        }
        Orientation::Vertical => {
            let (arrow_w, arrow_h) = if multi_page {
                (dip::VERTICAL_ARROW_WIDTH * s, dip::ARROW_HEIGHT * s)
            } else {
                (0.0, 0.0)
            };
            let w = items
                .iter()
                .map(item_width)
                .fold(vertical_min_width * s, f32::max);
            let mut y = inset;
            for i in items {
                boxes.push(item_box(
                    Rect {
                        x: inset,
                        y,
                        w,
                        h: item_height,
                    },
                    i,
                ));
                y += item_height;
            }
            let next = Rect {
                x: inset + w / 2.0,
                y,
                w: arrow_w,
                h: arrow_h,
            };
            let previous = Rect {
                x: next.x - arrow_w,
                ..next
            };
            (w + 2.0 * inset, y + arrow_h + inset, previous, next)
        }
    };
    let first_word_x = boxes.first().map_or(0.0, |b| b.rect.x + b.word_x);
    Geometry {
        width,
        height,
        header: None,
        items: boxes,
        previous,
        next,
        first_word_x,
        readings: None,
    }
}

/// 符號層排版所需的量測與分頁狀態。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SymbolGridSpec {
    pub header_width: f32,
    pub header_height: f32,
    pub number_height: f32,
    pub word_height: f32,
    pub has_previous: bool,
    pub has_next: bool,
    /// 每格一樣寬（符號表）；否則每欄照內容的寬度（表情：顏文字比 emoji 寬得多）。
    pub uniform: bool,
    /// 可用螢幕工作區寬度（實際像素）；單列 10 格超過此寬度時自動折成多列（優先 5×2）以免裁切。
    pub max_width: f32,
}

/// 排版符號表符號層（sym-3b）：頂端分類名稱（多頁時右側放左右換頁箭頭 `‹` / `›`）、
/// 下方預設單列 10 格（數字在上、符號在下）；放大字級導致單列放不下螢幕時自動折列（優先 5×2），
/// 翻頁時符號格與視窗高度不跳動（D4）。表情層（feat-4d）用同一個版面。
pub fn symbol_grid_geometry(frame: Frame, items: &[ItemSize], spec: SymbolGridSpec) -> Geometry {
    let s = frame.scale;
    let inset = (frame.border + dip::PAD) * s;
    let gap = dip::GRID_GAP * s;
    let cell_top = (dip::GRID_CELL_VERTICAL + frame.spacing) * s;
    let cell_h = spec.number_height + spec.word_height + 2.0 * cell_top;
    let cell_left = (dip::GRID_CELL_LEFT + frame.spacing) * s;
    let pad_x = cell_left + (dip::GRID_CELL_RIGHT + frame.spacing) * s;
    let cell_w = |i: &ItemSize| (i.number.max(i.word) + pad_x).max(32.0 * s);
    let widest = items.iter().map(cell_w).fold(32.0 * s, f32::max);
    // 排成 `cols` 欄時每一欄的寬度。
    let column_widths = |cols: usize| -> Vec<f32> {
        let column = |col| items.iter().skip(col).step_by(cols).map(cell_w);
        (0..cols)
            .map(|col| match spec.uniform {
                true => widest,
                false => column(col).fold(0.0, f32::max),
            })
            .collect()
    };
    let total =
        |widths: &[f32]| widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let avail = spec.max_width - 2.0 * inset;
    // 單列放不下時優先排成 5×2，對應 1–5 與 6–0 兩列；再放不下就更少欄。
    let widths = std::iter::once(items.len())
        .chain((1..items.len().min(6)).rev())
        .map(column_widths)
        .find(|widths| widths.len() <= 1 || total(widths) <= avail)
        .unwrap_or_default();
    let cols = widths.len();
    let rows = if cols == 0 {
        0
    } else {
        items.len().div_ceil(cols)
    };
    let grid_w = total(&widths);
    let multi_page = spec.has_previous || spec.has_next;
    let arrow_w = dip::ARROW_WIDTH * s;
    let arrow_gap = 2.0 * s;
    let nav_w = if multi_page {
        2.0 * arrow_w + arrow_gap + dip::HEADER_LEFT * s
    } else {
        0.0
    };
    let content_w = grid_w.max(spec.header_width + 2.0 * dip::HEADER_LEFT * s + nav_w);
    let header_rect = Rect {
        x: inset + dip::HEADER_LEFT * s,
        y: inset + dip::HEADER_TOP * s,
        w: spec.header_width,
        h: spec.header_height,
    };
    let nav_right = inset + content_w - 4.0 * s;
    let next = Rect {
        x: nav_right - arrow_w,
        y: header_rect.y,
        w: arrow_w,
        h: spec.header_height,
    };
    let previous = Rect {
        x: next.x - arrow_gap - arrow_w,
        y: header_rect.y,
        w: arrow_w,
        h: spec.header_height,
    };
    let grid_top = inset + dip::HEADER_TOP * s + spec.header_height + dip::HEADER_BOTTOM * s;
    let mut boxes = Vec::with_capacity(items.len());
    for (idx, i) in items.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let cell_w = widths[col];
        let x = inset + widths[..col].iter().map(|w| w + gap).sum::<f32>();
        let y = grid_top + row as f32 * (cell_h + gap);
        let inner_w = cell_w - pad_x;
        boxes.push(ItemBox {
            rect: Rect {
                x,
                y,
                w: cell_w,
                h: cell_h,
            },
            number_x: cell_left + (inner_w - i.number) / 2.0,
            word_x: cell_left + (inner_w - i.word) / 2.0,
            hint_x: 0.0,
        });
    }
    let grid_h = if rows == 0 {
        0.0
    } else {
        cell_h * rows as f32 + gap * (rows.saturating_sub(1)) as f32
    };
    let first_word_x = boxes.first().map_or(0.0, |b| b.rect.x + b.word_x);
    Geometry {
        width: content_w + 2.0 * inset,
        height: grid_top + grid_h + inset,
        header: Some(header_rect),
        items: boxes,
        previous,
        next,
        first_word_x,
        readings: None,
    }
}

/// 使用者偏好橫式，但橫式窄條比螢幕工作區還寬時，整個窗改用直式（D5）。
pub fn orientation(preferred: Orientation, horizontal_width: f32, work_width: i32) -> Orientation {
    if preferred == Orientation::Horizontal && horizontal_width > work_width as f32 {
        Orientation::Vertical
    } else {
        preferred
    }
}

/// 螢幕上的矩形（實際像素，右下不含）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// 候選窗左上角的螢幕座標。
///
/// - 第一個候選的字對齊 `focus_left`（游標所在段的左緣，D6）；窗靠螢幕邊緣時往內推。
/// - 預設在組字區正下方；下方放不下就翻到上方；兩邊都放不下時選空間大的一邊。
///   任何情況都不往組字區裡推（不遮住組字區優先於留在工作區內）。
pub fn place(
    size: (i32, i32),
    first_word_x: i32,
    focus_left: i32,
    composition: Bounds,
    work: Bounds,
) -> (i32, i32) {
    let (w, h) = size;
    let x = (focus_left - first_word_x)
        .min(work.right - w)
        .max(work.left);
    let below = work.bottom - composition.bottom;
    let above = composition.top - work.top;
    let y = if h <= below || below >= above {
        composition.bottom
    } else {
        composition.top - h
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Underline::*;
    use ime_protocol::{Candidate, PreeditSegment};

    /// `(文字, 音節數, 是否固定)`
    fn preedit(segments: &[(&str, u32, bool)], cursor: u32, pending: &str) -> Preedit {
        Preedit {
            segments: segments
                .iter()
                .map(|&(text, syllables, pinned)| PreeditSegment {
                    text: text.into(),
                    syllables,
                    pinned,
                })
                .collect(),
            cursor,
            pending: pending.into(),
        }
    }

    fn candidates(start: u32, syllables: u32) -> CandidateList {
        CandidateList {
            items: vec![Candidate {
                text: "版本".into(),
                hint: String::new(),
                start,
                syllables,
                demoted: false,
            }],
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        }
    }

    #[test]
    fn typing_at_the_end_marks_every_segment_dotted() {
        // mockup `comp-2a`：我們明天下午開會 + 未完成的 ㄊㄠˇ。
        let segs = [
            ("我們", 2, false),
            ("明天", 2, false),
            ("下午", 2, false),
            ("開會", 2, false),
        ];
        let m = marks(&preedit(&segs, 8, "ㄊㄠˇ"), None);
        assert_eq!(
            m.underlines,
            [
                (0..2, Dotted),
                (2..4, Dotted),
                (4..6, Dotted),
                (6..8, Dotted),
                (8..11, Dotted)
            ]
        );
        assert_eq!(m.anchor, None);
    }

    #[test]
    fn pinned_segments_are_solid_and_the_cursor_segment_is_bold() {
        // mockup `comp-2b`：「明天」被固定，游標移到「下午」前面。
        let segs = [
            ("我們", 2, false),
            ("明天", 2, true),
            ("下午", 2, false),
            ("開會", 2, false),
        ];
        let m = marks(&preedit(&segs, 4, ""), None);
        assert_eq!(
            m.underlines,
            [(0..2, Dotted), (2..4, Solid), (4..6, Bold), (6..8, Dotted)]
        );
        assert_eq!(m.anchor, Some(4..6));
    }

    #[test]
    fn open_candidates_mark_the_segment_they_replace() {
        // mockup `cand-1a`：今天版本更新，候選窗正在改「版本」；游標在尾端也一樣。
        let segs = [("今天", 2, false), ("版本", 2, false), ("更新", 2, false)];
        let m = marks(&preedit(&segs, 6, ""), Some(&candidates(2, 2)));
        assert_eq!(m.underlines, [(0..2, Dotted), (2..4, Bold), (4..6, Dotted)]);
        assert_eq!(m.anchor, Some(2..4));
    }

    /// 候選窗開著，候選是 `(起點, 音節數)`，選在第 `selected` 個。
    fn list(items: &[(u32, u32)], selected: u32) -> CandidateList {
        CandidateList {
            items: items
                .iter()
                .map(|&(start, syllables)| Candidate {
                    text: "詞".repeat(syllables as usize),
                    hint: String::new(),
                    start,
                    syllables,
                    demoted: false,
                })
                .collect(),
            selected,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        }
    }

    #[test]
    fn selecting_a_shorter_candidate_marks_only_the_characters_it_replaces() {
        // 候選窗在「版本」：選到「版」時只標「版」，按下去也只換掉這一個字。
        let segs = [("今天", 2, false), ("版本", 2, false), ("更新", 2, false)];
        let m = marks(&preedit(&segs, 2, ""), Some(&list(&[(2, 2), (2, 1)], 1)));
        assert_eq!(
            m.underlines,
            [(0..2, Dotted), (2..3, Bold), (3..4, Dotted), (4..6, Dotted)]
        );
        // 候選窗仍對齊第一個候選（D6），移動選取時窗不跳。
        assert_eq!(m.anchor, Some(2..4));
    }

    #[test]
    fn the_unselected_rest_of_a_pinned_segment_stays_solid() {
        let segs = [("版本", 2, true), ("更新", 2, false)];
        let m = marks(&preedit(&segs, 0, ""), Some(&list(&[(0, 2), (0, 1)], 1)));
        assert_eq!(m.underlines, [(0..1, Bold), (1..2, Solid), (2..4, Dotted)]);
    }

    #[test]
    fn rear_candidates_anchor_on_the_longest_one() {
        // 游標在尾端時候選是往前找、長詞在前：選到短的「新」只標「新」，窗仍對齊「更新」。
        let segs = [("今天", 2, false), ("更新", 2, false)];
        let m = marks(&preedit(&segs, 4, ""), Some(&list(&[(2, 2), (3, 1)], 1)));
        assert_eq!(m.underlines, [(0..2, Dotted), (2..3, Dotted), (3..4, Bold)]);
        assert_eq!(m.anchor, Some(2..4));
    }

    #[test]
    fn a_candidate_spanning_several_segments_marks_all_of_them() {
        let segs = [("今天", 2, false), ("版", 1, false), ("本", 1, false)];
        let m = marks(&preedit(&segs, 4, ""), Some(&candidates(2, 2)));
        // 跨段的候選是一整條粗實線，宿主才不會只畫出其中一段。
        assert_eq!(m.underlines, [(0..2, Dotted), (2..4, Bold)]);
        assert_eq!(m.anchor, Some(2..4));
    }

    #[test]
    fn a_candidate_covering_the_tail_of_one_segment_and_the_next_is_one_bold_line() {
        // 「大家｜好」游標在尾端按 ↓，第一個候選「家好」：粗實線蓋住「家好」整段。
        let segs = [("大家", 2, false), ("好", 1, false)];
        let m = marks(&preedit(&segs, 3, ""), Some(&list(&[(1, 2), (2, 1)], 0)));
        assert_eq!(m.underlines, [(0..1, Dotted), (1..3, Bold)]);
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn assert_rect(r: Rect, x: f32, y: f32, w: f32, h: f32) {
        assert!(
            approx(r.x, x) && approx(r.y, y) && approx(r.w, w) && approx(r.h, h),
            "{r:?} != ({x}, {y}, {w}, {h})"
        );
    }

    const TWO: [ItemSize; 2] = [
        ItemSize {
            number: 7.0,
            word: 36.0,
            hint: 0.0,
        },
        ItemSize {
            number: 7.0,
            word: 36.0,
            hint: 0.0,
        },
    ];

    #[test]
    fn horizontal_strip_puts_both_arrows_after_the_last_candidate() {
        let frame = Frame {
            orientation: Orientation::Horizontal,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let g = geometry(frame, &TWO, 24.0, true);
        // 每個候選：左 12 + 數字格（至少 8.4）+ 6 + 字 + 右 10 = 72.4。
        assert_rect(g.items[0].rect, 5.0, 5.0, 72.4, 34.0);
        assert_rect(g.items[1].rect, 77.4, 5.0, 72.4, 34.0);
        assert_rect(g.previous, 149.8, 5.0, 18.0, 34.0);
        assert_rect(g.next, 167.8, 5.0, 18.0, 34.0);
        assert!(approx(g.width, 190.8) && approx(g.height, 44.0), "{g:?}");
        // D6：第一個候選的字離窗左緣多遠。
        assert!(approx(g.first_word_x, 31.4), "{}", g.first_word_x);
        assert!(approx(g.items[0].number_x, 12.0) && approx(g.items[0].word_x, 26.4));
    }

    #[test]
    fn vertical_list_puts_both_arrows_side_by_side_at_the_bottom() {
        let frame = Frame {
            orientation: Orientation::Vertical,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let g = geometry(frame, &TWO, 24.0, true);
        // 直式至少 128 寬，候選撐滿寬度。
        assert_rect(g.items[0].rect, 5.0, 5.0, 128.0, 34.0);
        assert_rect(g.items[1].rect, 5.0, 39.0, 128.0, 34.0);
        // 兩個箭頭各 24 寬，以窗的中線為界。
        assert_rect(g.previous, 45.0, 73.0, 24.0, 16.0);
        assert_rect(g.next, 69.0, 73.0, 24.0, 16.0);
        assert!(approx(g.width, 138.0) && approx(g.height, 94.0), "{g:?}");
        assert!(approx(g.first_word_x, 31.4), "{}", g.first_word_x);
    }

    #[test]
    fn a_single_page_has_no_arrow_space() {
        // D14：只有一頁時不留箭頭的位置，候選前後左右只剩窗的內距。
        let frame = |orientation| Frame {
            orientation,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let h = geometry(frame(Orientation::Horizontal), &TWO, 24.0, false);
        assert!(approx(h.width, 154.8) && approx(h.height, 44.0), "{h:?}");
        let v = geometry(frame(Orientation::Vertical), &TWO, 24.0, false);
        assert!(approx(v.width, 138.0) && approx(v.height, 78.0), "{v:?}");
    }

    fn with_readings(orientation: Orientation, widths: &[f32], max_width: f32) -> Geometry {
        let frame = Frame {
            orientation,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let mut g = geometry(frame, &TWO, 24.0, false);
        let line_height = 20.0;
        g.add_readings(
            frame,
            ReadingSizes {
                widths,
                line_height,
                max_width,
            },
        );
        g
    }

    #[test]
    fn readings_sit_above_the_candidates_aligned_with_the_numbers() {
        // mockup `look-5a`。
        let g = with_readings(Orientation::Horizontal, &[70.0, 70.0], 1000.0);
        let row = g.readings.as_ref().unwrap();
        // 上下各留 6，兩個讀音隔 16。
        assert_rect(row.boxes[0], 17.0, 7.0, 70.0, 20.0);
        assert_rect(row.boxes[1], 103.0, 7.0, 70.0, 20.0);
        // 窗為讀音列加寬（17 + 156 + 14 + 1），淡底從邊框到邊框。
        assert!(approx(g.width, 188.0), "{}", g.width);
        assert_rect(row.band, 1.0, 1.0, 186.0, 32.0);
        // 候選整組往下移，自己的高度不變。
        assert_rect(g.items[0].rect, 5.0, 37.0, 72.4, 34.0);
        assert!(approx(g.height, 76.0), "{}", g.height);
        assert!(approx(g.first_word_x, 31.4));
    }

    #[test]
    fn readings_move_to_the_bottom_when_the_window_is_above_the_text() {
        // mockup `look-5c`：窗在上方時讀音列在底端，窗的大小不變。
        let mut g = with_readings(Orientation::Horizontal, &[70.0, 70.0], 1000.0);
        let frame = Frame {
            orientation: Orientation::Horizontal,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        g.move_readings_to_bottom(frame);
        assert_rect(g.items[0].rect, 5.0, 5.0, 72.4, 34.0);
        let row = g.readings.as_ref().unwrap();
        assert_rect(row.band, 1.0, 43.0, 186.0, 32.0);
        assert_rect(row.boxes[0], 17.0, 49.0, 70.0, 20.0);
        assert!(approx(g.height, 76.0), "{}", g.height);
    }

    #[test]
    fn readings_that_do_not_fit_wrap_instead_of_being_cut_off() {
        // 橫式最寬到螢幕邊緣。
        let g = with_readings(Orientation::Horizontal, &[70.0; 4], 250.0);
        let row = g.readings.as_ref().unwrap();
        assert!(approx(g.width, 250.0), "{}", g.width);
        assert_rect(row.boxes[1], 103.0, 7.0, 70.0, 20.0);
        assert_rect(row.boxes[2], 17.0, 31.0, 70.0, 20.0);
        // mockup `look-5f`：直式照窗寬（138），一行放不下兩個。
        let g = with_readings(Orientation::Vertical, &[70.0, 70.0], 1000.0);
        let row = g.readings.as_ref().unwrap();
        assert!(approx(g.width, 138.0), "{}", g.width);
        assert_rect(row.boxes[1], 17.0, 31.0, 70.0, 20.0);
        // 連一個都放不下時才加寬，候選跟著撐滿。
        let g = with_readings(Orientation::Vertical, &[120.0], 1000.0);
        assert!(approx(g.width, 152.0), "{}", g.width);
        assert_rect(g.items[0].rect, 5.0, 37.0, 142.0, 34.0);
    }

    #[test]
    fn text_scale_enlarges_every_spacing() {
        // mockup `cand-1g`：文字 200% 時字、數字、間距、箭頭整組放大。
        let frame = Frame {
            orientation: Orientation::Horizontal,
            scale: 2.0,
            border: 1.0,
            spacing: 0.0,
        };
        let doubled = TWO.map(|i| ItemSize {
            number: i.number * 2.0,
            word: i.word * 2.0,
            hint: i.hint * 2.0,
        });
        let g = geometry(frame, &doubled, 48.0, true);
        assert!(approx(g.width, 381.6) && approx(g.height, 88.0), "{g:?}");
        assert!(approx(g.first_word_x, 62.8), "{}", g.first_word_x);
    }

    #[test]
    fn horizontal_strip_too_wide_for_the_screen_turns_vertical() {
        // D5。
        use Orientation::*;
        assert_eq!(orientation(Horizontal, 900.0, 1000), Horizontal);
        assert_eq!(orientation(Horizontal, 1001.0, 1000), Vertical);
        assert_eq!(orientation(Vertical, 100.0, 1000), Vertical);
    }

    const WORK: Bounds = Bounds {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 800,
    };

    #[test]
    fn window_sits_below_with_the_first_word_under_the_segment() {
        // 組字區在 y 100–124，「版本」左緣在 x 300。
        let composition = Bounds {
            left: 250,
            top: 100,
            right: 400,
            bottom: 124,
        };
        let p = place((190, 44), 49, 300, composition, WORK);
        assert_eq!(p, (251, 124));
    }

    #[test]
    fn window_flips_above_near_the_bottom_of_the_screen() {
        let composition = Bounds {
            left: 250,
            top: 770,
            right: 400,
            bottom: 794,
        };
        let p = place((190, 44), 49, 300, composition, WORK);
        assert_eq!(p, (251, 726));
    }

    #[test]
    fn window_stays_inside_the_work_area_horizontally() {
        let composition = Bounds {
            left: 900,
            top: 100,
            right: 990,
            bottom: 124,
        };
        assert_eq!(place((190, 44), 49, 950, composition, WORK).0, 810);
        // 靠左緣：窗框本來會往左凸出（D6），改往右推。
        let composition = Bounds {
            left: 10,
            top: 100,
            right: 90,
            bottom: 124,
        };
        assert_eq!(place((190, 44), 49, 20, composition, WORK).0, 0);
    }

    #[test]
    fn window_never_covers_the_composition_when_neither_side_fits() {
        // 上下都放不下時選空間大的一邊，緊貼組字區，不往組字區裡推。
        let composition = Bounds {
            left: 100,
            top: 300,
            right: 200,
            bottom: 324,
        };
        let tall = (100, 500);
        assert_eq!(place(tall, 0, 100, composition, WORK).1, 324);
        let composition = Bounds {
            left: 100,
            top: 500,
            right: 200,
            bottom: 524,
        };
        assert_eq!(place(tall, 0, 100, composition, WORK).1, 0);
    }

    #[test]
    fn a_pinned_segment_under_the_cursor_is_bold() {
        let segs = [("明天", 2, true), ("下午", 2, false)];
        let m = marks(&preedit(&segs, 0, ""), None);
        assert_eq!(m.underlines, [(0..2, Bold), (2..4, Dotted)]);
    }

    #[test]
    fn symbol_categories_omits_arrows_on_single_page_and_reserves_when_multipage() {
        let frame = Frame {
            orientation: Orientation::Vertical,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let single = symbol_categories_geometry(frame, &TWO, 24.0, false);
        assert!(approx(single.previous.h, 0.0) && approx(single.next.h, 0.0));
        assert!(approx(single.items[0].rect.y, 5.0));
        assert!(approx(single.height, 78.0), "{single:?}");

        let multi = symbol_categories_geometry(frame, &TWO, 24.0, true);
        assert!(approx(multi.previous.h, 16.0) && approx(multi.next.h, 16.0));
        assert!(approx(multi.items[0].rect.y, 5.0));
        assert!(approx(multi.height, 94.0), "{multi:?}");
    }

    #[test]
    fn symbol_grid_places_paging_arrows_in_header_with_stable_height() {
        let frame = Frame {
            orientation: Orientation::Horizontal,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        let page1 = symbol_grid_geometry(
            frame,
            &TWO,
            SymbolGridSpec {
                header_width: 26.0,
                header_height: 16.0,
                number_height: 12.0,
                word_height: 20.0,
                has_previous: false,
                has_next: true,
                uniform: true,
                max_width: 1920.0,
            },
        );
        let page2 = symbol_grid_geometry(
            frame,
            &TWO,
            SymbolGridSpec {
                header_width: 26.0,
                header_height: 16.0,
                number_height: 12.0,
                word_height: 20.0,
                has_previous: true,
                has_next: true,
                uniform: true,
                max_width: 1920.0,
            },
        );
        let hr = page1.header.expect("header");
        // 換頁箭頭與分類標題在同一列、靠右側排列。
        assert!(approx(page1.previous.y, hr.y) && approx(page1.next.y, hr.y));
        assert!(page1.previous.x < page1.next.x && page1.next.x + page1.next.w <= page1.width);
        // 翻頁時視窗高度與符號格位置維持不變（D4）。
        assert!(approx(page1.height, page2.height));
        assert!(approx(page1.items[0].rect.y, page2.items[0].rect.y));
    }

    #[test]
    fn symbol_grid_wraps_to_five_by_two_at_225_percent_when_single_row_overflows() {
        // 225% 文字大小搭配 200% DPI（scale = 4.5）在 1280 寬螢幕上，單列 10 格會超過工作區。
        let s = 2.0 * 2.25;
        let frame = Frame {
            orientation: Orientation::Horizontal,
            scale: s,
            border: 1.0,
            spacing: 0.0,
        };
        let ten = vec![
            ItemSize {
                number: 7.0 * s,
                word: 16.0 * s,
                hint: 0.0,
            };
            10
        ];
        let work_w = 1280.0;
        let g = symbol_grid_geometry(
            frame,
            &ten,
            SymbolGridSpec {
                header_width: 26.0 * s,
                header_height: 16.0 * s,
                number_height: 12.0 * s,
                word_height: 20.0 * s,
                has_previous: false,
                has_next: true,
                uniform: true,
                max_width: work_w,
            },
        );
        assert!(g.width <= work_w, "wrapped width {} > {work_w}", g.width);
        // 1–5 在第一列，6–0 在第二列。
        assert!(approx(g.items[0].rect.y, g.items[4].rect.y));
        assert!(g.items[5].rect.y > g.items[0].rect.y);
        assert!(approx(g.items[5].rect.y, g.items[9].rect.y));
        assert!(approx(g.items[0].rect.x, g.items[5].rect.x));
    }

    #[test]
    fn high_text_scale_switches_horizontal_words_to_vertical_without_clipping() {
        // 225% 文字大小、125% DPI（scale = 2.8125），10 個二字候選在 1920 工作區放不下 → 改直式（D5）。
        let s = 1.25 * 2.25;
        let ten = vec![
            ItemSize {
                number: 8.0 * s,
                word: 30.0 * s,
                hint: 0.0,
            };
            10
        ];
        let horiz = geometry(
            Frame {
                orientation: Orientation::Horizontal,
                scale: s,
                border: 1.0,
                spacing: 0.0,
            },
            &ten,
            20.0 * s,
            true,
        );
        assert!(horiz.width > 1920.0);
        assert_eq!(
            orientation(Orientation::Horizontal, horiz.width, 1920),
            Orientation::Vertical
        );
        let vert = geometry(
            Frame {
                orientation: Orientation::Vertical,
                scale: s,
                border: 1.0,
                spacing: 0.0,
            },
            &ten,
            20.0 * s,
            true,
        );
        assert!(vert.width < 1920.0);
    }

    #[test]
    fn place_works_on_negative_coordinate_secondary_monitor() {
        // 副螢幕在主螢幕左側（負座標），工作區 [-1920, 0) × [0, 1040)。
        let left_monitor = Bounds {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let composition = Bounds {
            left: -1905,
            top: 200,
            right: -1820,
            bottom: 230,
        };
        let (x, y) = place((400, 50), 30, -1905, composition, left_monitor);
        // -1905 - 30 = -1935 超出副螢幕左緣，推回 -1920。
        assert_eq!((x, y), (-1920, 230));
        // 靠副螢幕右緣（x = 0 附近）時往左推留在副螢幕內。
        let near_right = Bounds {
            left: -100,
            top: 200,
            right: -20,
            bottom: 230,
        };
        let (x2, y2) = place((400, 50), 30, -100, near_right, left_monitor);
        assert_eq!((x2, y2), (-400, 230));
    }

    #[test]
    fn emoji_cells_are_as_wide_as_their_own_text() {
        let size = |word| ItemSize {
            number: 6.0,
            word,
            hint: 0.0,
        };
        let spec = SymbolGridSpec {
            header_width: 80.0,
            header_height: 18.0,
            number_height: 14.0,
            word_height: 20.0,
            has_previous: false,
            has_next: true,
            uniform: false,
            max_width: 1920.0,
        };
        let frame = Frame {
            orientation: Orientation::Vertical,
            scale: 1.0,
            border: 1.0,
            spacing: 0.0,
        };
        // 5 個 emoji 與 5 個顏文字。
        let items: Vec<ItemSize> = [20.0; 5].into_iter().chain([60.0; 5]).map(size).collect();
        let g = symbol_grid_geometry(frame, &items, spec);
        assert_eq!((g.items[0].rect.w, g.items[5].rect.w), (38.0, 78.0));
        assert_eq!(g.items[6].rect.x - g.items[5].rect.x, 80.0);
        // 每格都置中。
        assert_eq!(g.items[5].number_x, 10.0 + (60.0 - 6.0) / 2.0);
        // 放不下時排成 5×2，上下兩列對齊。
        let narrow = SymbolGridSpec {
            max_width: 500.0,
            ..spec
        };
        let g = symbol_grid_geometry(frame, &items, narrow);
        assert_eq!(g.items[0].rect.x, g.items[5].rect.x);
        assert_eq!(g.items[0].rect.w, 78.0);
        assert!(g.width <= 500.0);
    }

    #[test]
    fn choosing_an_emoji_marks_the_word_it_replaces() {
        let list = CandidateList {
            layout: CandidateLayout::EmojiGrid {
                title: "「笑」的表情".into(),
            },
            ..candidates(1, 1)
        };
        let p = preedit(&[("好", 1, false), ("笑", 1, false)], 2, "");
        let m = marks(&p, Some(&list));
        assert_eq!(m.underlines, [(0..1, Dotted), (1..2, Bold)]);
        assert_eq!(m.anchor, Some(1..2));
    }

    #[test]
    fn long_phrases_are_shown_shortened() {
        assert_eq!(shown_text("地址"), "地址");
        assert_eq!(shown_text(&"長".repeat(16)), "長".repeat(16));
        assert_eq!(shown_text(&"長".repeat(17)), "長".repeat(16) + "…");
        assert_eq!(shown_text("王小明\n敬上"), "王小明…");
        // 截斷處的空白不留。
        assert_eq!(
            shown_text("一二三四五六七八九十一二三四五 六"),
            "一二三四五六七八九十一二三四五…"
        );
    }
}
