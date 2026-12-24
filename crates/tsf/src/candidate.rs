//! 候選窗：Win32 popup 加 Direct2D/DirectWrite 自繪（ADR 0011）。
//! 排版與位置由 `present` 決定，這裡只量字、畫圖、搬視窗。
//!
//! 出現、換頁、移動選取都是同一次同步重繪，沒有任何動畫，並停用 DWM 的視窗轉場（D1）。

use std::cell::RefCell;

use ime_protocol::{CandidateLayout, CandidateList, Lookup, Notice, Preedit};
use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_UNKNOWN, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat, IDWriteTextLayout, IDWriteTextLayout1,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    UpdateWindow, ValidateRect,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, UiaDisconnectProvider, UiaReturnRawElementProvider, UiaRootObjectId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
    GetWindowRect, HWND_TOPMOST, IsWindowVisible, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    UnregisterClassW, WM_DPICHANGED, WM_ERASEBKGND, WM_GETOBJECT, WM_MOUSEACTIVATE, WM_PAINT,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{BOOL, ComObject, Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::a11y::{Announcer, CandidateUiaProvider};
use crate::present::{self, Bounds, Frame, Geometry, ItemSize, Orientation, ReadingSizes};
use crate::theme::{self, Color, Palette};

/// 候選窗的視窗類別；測試工具用它找候選窗。
pub const CLASS: PCWSTR = w!("TypinCandidateWindow");

/// 字級（DIP）。候選字 15 是 D7（mockup 原為 18，實機太厚重）；數字與箭頭同 mockup。
pub const WORD_SIZE: f32 = 15.0;
const NUMBER_SIZE: f32 = 12.0;
const GRID_NUMBER_SIZE: f32 = 10.0;
const HEADER_SIZE: f32 = 13.0;
const ARROW_SIZE: f32 = 10.0;
/// 讀音列（mockup `.rd`、D28）：比候選字小一級，注音的字距收緊，聲調再貼近一點（單位是字級）。
const READING_SIZE: f32 = 12.0;
const EXAMPLE_GAP: f32 = 5.0;
const ZHUYIN_SPACING: f32 = -0.08;
const TONE_SPACING: f32 = -0.2;
/// 候選字的行高（mockup `line-height: 1.35`）。
const LINE_HEIGHT: f32 = 1.35;
const CORNER: f32 = 8.0;
const ITEM_CORNER: f32 = 4.0;
/// 選取條（D3）：3 DIP 寬、約半個候選高。
const BAR_WIDTH: f32 = 3.0;
const BAR_HEIGHT: f32 = 0.55;

/// 一次顯示要用的外觀設定；平常取系統值，預覽工具可以指定。
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub palette: Palette,
    pub text_scale: f32,
    pub orientation: Orientation,
    /// 候選字的字級（DIP，100% 縮放、文字大小 100% 時）。
    pub word_size: f32,
}

impl Style {
    pub fn system() -> Self {
        Self {
            palette: Palette::system(),
            text_scale: theme::text_scale(),
            orientation: theme::preferred_orientation(),
            word_size: WORD_SIZE,
        }
    }
}

struct ItemLayouts {
    number: IDWriteTextLayout,
    word: IDWriteTextLayout,
    hint: Option<IDWriteTextLayout>,
    /// 按過「別再這樣選」：字已經加了刪除線，再改次要色（D10）。
    demoted: bool,
}

/// 讀音列的一個讀音；第一個是目前的讀音，畫成粗體。
struct ReadingLayouts {
    zhuyin: IDWriteTextLayout,
    example: Option<IDWriteTextLayout>,
}

struct Arrow {
    layout: IDWriteTextLayout,
    enabled: bool,
}

/// 畫一頁候選或符號表需要的一切。
struct Scene {
    geometry: Geometry,
    frame: Frame,
    palette: Palette,
    scale: f32,
    selected: usize,
    stacked: bool,
    header: Option<IDWriteTextLayout>,
    items: Vec<ItemLayouts>,
    readings: Vec<ReadingLayouts>,
    previous: Option<Arrow>,
    next: Option<Arrow>,
}

#[derive(Clone)]
struct Fonts {
    /// （倍率, 候選字級）
    key: (f32, f32),
    word: IDWriteTextFormat,
    number: IDWriteTextFormat,
    grid_number: IDWriteTextFormat,
    header: IDWriteTextFormat,
    reading: IDWriteTextFormat,
    icons: IDWriteTextFormat,
}

struct Painter {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    fonts: Option<Fonts>,
    target: Option<ID2D1HwndRenderTarget>,
    scene: Option<Scene>,
    uia: ComObject<CandidateUiaProvider>,
    announcer: Announcer,
}

pub struct CandidateWindow {
    hwnd: HWND,
    instance: HINSTANCE,
    /// 視窗程序經由 GWLP_USERDATA 讀它，所以放在固定位址。
    painter: Box<RefCell<Painter>>,
}

/// 這段程式碼所在的模組：裝成輸入法時是 DLL，在預覽工具裡是 exe。
pub(crate) fn this_module() -> HINSTANCE {
    let mut module = HMODULE::default();
    // SAFETY: 以本函式的位址查詢；不增加參考計數。
    let _ = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(this_module as *const u16),
            &mut module,
        )
    };
    module.into()
}

impl CandidateWindow {
    pub fn new() -> Result<Self> {
        let instance = this_module();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: 結構有效；同一個類別已經註冊過時會失敗，沿用即可。
        unsafe { RegisterClassExW(&class) };
        // SAFETY: 類別剛註冊；沒有父視窗。
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        let set = |attr, value: u32| {
            // SAFETY: 屬性值是 4 位元組的整數。
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    attr,
                    (&raw const value).cast(),
                    size_of::<u32>() as u32,
                )
            }
        };
        // D1：不要 DWM 的出現與消失轉場。
        let _ = set(DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        // Windows 11 的圓角與陰影；邊框自己畫（對比佈景主題要 2 DIP）。
        let _ = set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
        let _ = set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
        // SAFETY: 單執行緒工廠，只在這條執行緒上用。
        let (d2d, dwrite) = unsafe {
            (
                D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)?,
            )
        };
        let painter = Box::new(RefCell::new(Painter {
            d2d,
            dwrite,
            fonts: None,
            target: None,
            scene: None,
            uia: ComObject::new(CandidateUiaProvider::new(hwnd)),
            announcer: Announcer::default(),
        }));
        // SAFETY: `painter` 的位址在視窗存活期間不變（Drop 先摧毀視窗）。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *painter as isize) };
        Ok(Self {
            hwnd,
            instance,
            painter,
        })
    }

    /// 以系統外觀顯示候選窗。`focus_left` 是游標所在段的左緣，`composition` 是整個組字區，
    /// 都是螢幕座標。
    pub fn show(&self, list: &CandidateList, focus_left: i32, composition: Bounds) -> Result<()> {
        self.show_with(list, focus_left, composition, Style::system())
    }

    pub fn show_with(
        &self,
        list: &CandidateList,
        focus_left: i32,
        composition: Bounds,
        style: Style,
    ) -> Result<()> {
        let rect = RECT {
            left: composition.left,
            top: composition.top,
            right: composition.right,
            bottom: composition.bottom,
        };
        // SAFETY: 矩形有效；找不到時取最近的螢幕。
        let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: 結構大小正確。
        unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
        let work = Bounds {
            left: info.rcWork.left,
            top: info.rcWork.top,
            right: info.rcWork.right,
            bottom: info.rcWork.bottom,
        };
        let dpi = theme::effective_dpi(self.hwnd, monitor);
        let scale = dpi as f32 / 96.0 * style.text_scale;

        let (width, height, first_word_x) = {
            // 不會 panic 的借用：這裡由 COM 回呼叫到，重入時放棄這次重畫。
            let Ok(mut painter) = self.painter.try_borrow_mut() else {
                return Ok(());
            };
            let scene = painter.compose(list, &style, scale, work)?;
            let g = &scene.geometry;
            let size = (
                g.width.ceil() as i32,
                g.height.ceil() as i32,
                g.first_word_x.round() as i32,
            );
            painter.scene = Some(scene);
            size
        };
        let (x, y) = present::place((width, height), first_word_x, focus_left, composition, work);
        if y < composition.top {
            if let Ok(mut painter) = self.painter.try_borrow_mut() {
                if let Some(scene) = &mut painter.scene {
                    scene.geometry.move_readings_to_bottom(scene.frame);
                }
            }
        }
        // SAFETY: 視窗是我們建立的；不搶焦點。
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            // 立刻同步重繪，不等訊息迴圈（D1：跟手）。
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = UpdateWindow(self.hwnd);
        }
        Ok(())
    }

    /// 關閉候選窗並丟掉內容。
    pub fn hide(&self) {
        if let Ok(mut painter) = self.painter.try_borrow_mut() {
            painter.scene = None;
            painter.announcer.clear_candidate();
        }
        // SAFETY: 視窗是我們建立的。
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// 候選清單由宿主自己畫：收起我們的窗，但照樣報讀。
    pub fn announce_only(&self, list: &CandidateList) {
        if let Ok(mut painter) = self.painter.try_borrow_mut() {
            painter.scene = None;
        }
        self.suspend();
        self.announce_candidate(list);
    }

    /// 透過 UIA 通知螢幕報讀器目前選取的候選與頁次（無報讀器監聽時零開銷）。
    pub fn announce_candidate(&self, list: &CandidateList) {
        if let Ok(mut painter) = self.painter.try_borrow_mut() {
            let uia = painter.uia.clone();
            painter.announcer.announce_candidate(&uia, list);
        }
    }

    /// 透過 UIA 通知螢幕報讀器在候選窗按 Shift+Delete 的結果。
    pub fn announce_notice(&self, notice: &Notice) {
        if let Ok(painter) = self.painter.try_borrow() {
            painter.announcer.announce_notice(&painter.uia, notice);
        }
    }

    /// 候選窗在螢幕上的範圍；沒顯示時是 `None`。
    pub fn bounds(&self) -> Option<Bounds> {
        let mut r = RECT::default();
        // SAFETY: 視窗是我們建立的。
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                return None;
            }
            GetWindowRect(self.hwnd, &mut r).ok()?;
        }
        Some(Bounds {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        })
    }

    /// 透過 UIA 通知螢幕報讀器組字區內容變化（無報讀器監聽時零開銷）。
    pub fn announce_preedit(&self, preedit: &Preedit) {
        if let Ok(mut painter) = self.painter.try_borrow_mut() {
            let uia = painter.uia.clone();
            painter.announcer.announce_preedit(&uia, preedit);
        }
    }

    /// 清除組字區報讀快取（送出或清空組字區時呼叫）。
    pub fn clear_preedit_a11y(&self) {
        if let Ok(mut painter) = self.painter.try_borrow_mut() {
            painter.announcer.clear_preedit();
        }
    }

    /// 暫時藏起來（例如宿主失去焦點），內容留著。
    pub fn suspend(&self) {
        // SAFETY: 同上。
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// 回復 `suspend` 前的樣子；已經 `hide` 過就什麼都不做。
    pub fn resume(&self) {
        let open = self
            .painter
            .try_borrow()
            .is_ok_and(|painter| painter.scene.is_some());
        if open {
            // SAFETY: 同上。
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        if let Ok(painter) = self.painter.try_borrow() {
            let iface: IRawElementProviderSimple = painter.uia.to_interface();
            // SAFETY: 視窗摧毀前先中斷 UIA provider，避免報讀器持有失效指標。
            let _ = unsafe { UiaDisconnectProvider(&iface) };
        }
        // SAFETY: 先摧毀視窗，視窗程序就不會再讀 `painter`。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            // 同一個程序裡還有別的候選窗時會失敗，留給最後一個。
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Painter {
    fn format(&self, families: &[PCWSTR], size: f32) -> Result<IDWriteTextFormat> {
        // SAFETY: 參數都是有效的字串與常數。
        unsafe {
            let mut fonts: Option<IDWriteFontCollection> = None;
            self.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let family = fonts
                .and_then(|fonts| {
                    families.iter().copied().find(|f| {
                        let (mut index, mut exists) = (0, BOOL(0));
                        fonts.FindFamilyName(*f, &mut index, &mut exists).is_ok()
                            && exists.as_bool()
                    })
                })
                .unwrap_or(families[families.len() - 1]);
            self.dwrite.CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-tw"),
            )
        }
    }

    fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Result<IDWriteTextLayout> {
        // SAFETY: 字串與格式有效。
        unsafe {
            self.dwrite
                .CreateTextLayout(&wide(text), format, 10_000.0, 10_000.0)
        }
    }

    fn readings(
        &self,
        lookup: &Lookup,
        format: &IDWriteTextFormat,
        scale: f32,
    ) -> Result<Vec<ReadingLayouts>> {
        let em = READING_SIZE * scale;
        let range = |start: usize, length: usize| DWRITE_TEXT_RANGE {
            startPosition: start as u32,
            length: length as u32,
        };
        let readings = lookup.readings.iter().enumerate().map(|(i, r)| {
            let zhuyin = self.layout(&r.zhuyin, format)?;
            let example = (!r.example.is_empty())
                .then(|| self.layout(&r.example, format))
                .transpose()?;
            // 注音符號與聲調都在 BMP，一個字元一個 UTF-16 單位。
            let length = r.zhuyin.chars().count();
            let spaced: IDWriteTextLayout1 = zhuyin.cast()?;
            // SAFETY: 版面有效，範圍都在字串裡。
            unsafe {
                spaced.SetCharacterSpacing(0.0, ZHUYIN_SPACING * em, 0.0, range(0, length))?;
                if length > 1 && r.zhuyin.ends_with(['ˊ', 'ˇ', 'ˋ', '˙']) {
                    let before_tone = range(length - 2, 1);
                    spaced.SetCharacterSpacing(0.0, TONE_SPACING * em, 0.0, before_tone)?;
                }
                if i == 0 {
                    zhuyin.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range(0, length))?;
                    if let Some(example) = &example {
                        let length = r.example.encode_utf16().count();
                        example.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range(0, length))?;
                    }
                }
            }
            Ok(ReadingLayouts { zhuyin, example })
        });
        readings.collect()
    }

    /// 候選字、數字、箭頭的字型；倍率與字級不變時沿用，不在每個按鍵重建。
    fn fonts(&mut self, scale: f32, word_size: f32) -> Result<Fonts> {
        let key = (scale, word_size);
        if let Some(fonts) = self.fonts.as_ref().filter(|f| f.key == key) {
            return Ok(fonts.clone());
        }
        let fonts = Fonts {
            key,
            word: self.format(
                &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
                word_size * scale,
            )?,
            number: self.format(
                &[w!("Segoe UI Variable Text"), w!("Segoe UI")],
                NUMBER_SIZE * scale,
            )?,
            grid_number: self.format(
                &[w!("Segoe UI Variable Text"), w!("Segoe UI")],
                GRID_NUMBER_SIZE * scale,
            )?,
            header: self.format(
                &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
                HEADER_SIZE * scale,
            )?,
            reading: self.format(
                &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
                READING_SIZE * scale,
            )?,
            icons: self.format(
                &[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")],
                ARROW_SIZE * scale,
            )?,
        };
        self.fonts = Some(fonts.clone());
        Ok(fonts)
    }

    /// 量好這一頁並排版；一般選字橫式放不下螢幕時改直式（D5），符號表依兩層版面排版。
    fn compose(
        &mut self,
        list: &CandidateList,
        style: &Style,
        scale: f32,
        work: Bounds,
    ) -> Result<Scene> {
        let Fonts {
            word,
            number,
            grid_number,
            header: header_font,
            reading,
            icons,
            ..
        } = self.fonts(scale, style.word_size)?;
        let line = style.word_size * LINE_HEIGHT * scale;
        let frame = |orientation| Frame {
            orientation,
            scale,
            border: style.palette.border,
        };
        let mut items = Vec::new();
        let mut sizes = Vec::new();
        let multi_page = list.has_previous_page() || list.has_next_page();
        let (mut geometry, orientation, header, stacked) = match &list.layout {
            CandidateLayout::SymbolGrid { title } | CandidateLayout::EmojiGrid { title } => {
                let header_layout = self.layout(title, &header_font)?;
                let mut max_num_h = 0.0f32;
                let mut max_word_h = line;
                for (i, c) in list.page_items().iter().enumerate() {
                    let n = self.layout(&((i + 1) % 10).to_string(), &grid_number)?;
                    let w = self.layout(&c.text, &word)?;
                    max_num_h = max_num_h.max(height(&n));
                    max_word_h = max_word_h.max(height(&w));
                    sizes.push(ItemSize {
                        number: width(&n),
                        word: width(&w),
                        hint: 0.0,
                    });
                    items.push(ItemLayouts {
                        number: n,
                        word: w,
                        hint: None,
                        demoted: false,
                    });
                }
                let geometry = present::symbol_grid_geometry(
                    frame(Orientation::Vertical),
                    &sizes,
                    present::SymbolGridSpec {
                        header_width: width(&header_layout),
                        header_height: height(&header_layout),
                        number_height: max_num_h,
                        word_height: max_word_h,
                        has_previous: list.has_previous_page(),
                        has_next: list.has_next_page(),
                        uniform: matches!(list.layout, CandidateLayout::SymbolGrid { .. }),
                        max_width: (work.right - work.left).max(1) as f32,
                    },
                );
                (geometry, Orientation::Horizontal, Some(header_layout), true)
            }
            CandidateLayout::SymbolCategories => {
                let mut line_h = line;
                for (i, c) in list.page_items().iter().enumerate() {
                    let n = self.layout(&((i + 1) % 10).to_string(), &number)?;
                    let w = self.layout(&c.text, &word)?;
                    line_h = line_h.max(height(&w));
                    let h = if c.hint.is_empty() {
                        None
                    } else {
                        // 用細空白模擬 mockup `.rep { letter-spacing: .15em }`。
                        let spaced: String = c
                            .hint
                            .chars()
                            .enumerate()
                            .flat_map(|(idx, ch)| {
                                (idx > 0).then_some('\u{2009}').into_iter().chain(Some(ch))
                            })
                            .collect();
                        let hl = self.layout(&spaced, &word)?;
                        line_h = line_h.max(height(&hl));
                        Some(hl)
                    };
                    sizes.push(ItemSize {
                        number: width(&n),
                        word: width(&w),
                        hint: h.as_ref().map_or(0.0, width),
                    });
                    items.push(ItemLayouts {
                        number: n,
                        word: w,
                        hint: h,
                        demoted: false,
                    });
                }
                let geometry = present::symbol_categories_geometry(
                    frame(Orientation::Vertical),
                    &sizes,
                    line_h,
                    multi_page,
                );
                (geometry, Orientation::Vertical, None, false)
            }
            CandidateLayout::Words => {
                let mut line_h = line;
                for (i, c) in list.page_items().iter().enumerate() {
                    let n = self.layout(&((i + 1) % 10).to_string(), &number)?;
                    let shown = present::shown_text(&c.text);
                    let w = self.layout(&shown, &word)?;
                    line_h = line_h.max(height(&w));
                    sizes.push(ItemSize {
                        number: width(&n),
                        word: width(&w),
                        hint: 0.0,
                    });
                    if c.demoted {
                        let length = shown.encode_utf16().count() as u32;
                        let whole = DWRITE_TEXT_RANGE {
                            startPosition: 0,
                            length,
                        };
                        // SAFETY: 版面有效，範圍是整個字串。
                        unsafe { w.SetStrikethrough(true, whole)? };
                    }
                    items.push(ItemLayouts {
                        number: n,
                        word: w,
                        hint: None,
                        demoted: c.demoted,
                    });
                }
                let mut orientation = style.orientation;
                let mut geometry =
                    present::geometry(frame(orientation), &sizes, line_h, multi_page);
                if orientation == Orientation::Horizontal {
                    orientation =
                        present::orientation(orientation, geometry.width, work.right - work.left);
                    if orientation == Orientation::Vertical {
                        geometry =
                            present::geometry(frame(orientation), &sizes, line_h, multi_page);
                    }
                }
                (geometry, orientation, None, false)
            }
        };
        let (back, forward) = match orientation {
            Orientation::Horizontal => ("\u{E76B}", "\u{E76C}"),
            Orientation::Vertical => ("\u{E70E}", "\u{E70D}"),
        };
        let has_previous = list.has_previous_page();
        let has_next = list.has_next_page();
        // 超過一頁時兩個箭頭都顯示，不可翻的方向淡化呈現（D14）。
        let previous = multi_page
            .then(|| {
                Ok::<_, windows_core::Error>(Arrow {
                    layout: self.layout(back, &icons)?,
                    enabled: has_previous,
                })
            })
            .transpose()?;
        let next = multi_page
            .then(|| {
                Ok::<_, windows_core::Error>(Arrow {
                    layout: self.layout(forward, &icons)?,
                    enabled: has_next,
                })
            })
            .transpose()?;
        let mut readings = Vec::new();
        if let Some(lookup) = &list.lookup {
            readings = self.readings(lookup, &reading, scale)?;
            let example_gap = EXAMPLE_GAP * scale;
            let widths: Vec<f32> = readings
                .iter()
                .map(|r| {
                    let example = r.example.as_ref();
                    width(&r.zhuyin) + example.map_or(0.0, |e| example_gap + width(e))
                })
                .collect();
            geometry.add_readings(
                frame(orientation),
                ReadingSizes {
                    widths: &widths,
                    line_height: readings
                        .iter()
                        .map(|r| height(&r.zhuyin))
                        .fold(0.0, f32::max),
                    max_width: (work.right - work.left) as f32,
                },
            );
        }
        Ok(Scene {
            geometry,
            frame: frame(orientation),
            palette: style.palette,
            scale,
            selected: list.selected as usize % list.page_size.max(1) as usize,
            stacked,
            header,
            items,
            readings,
            previous,
            next,
        })
    }

    fn paint(&mut self, hwnd: HWND) -> Result<()> {
        let Some(scene) = &self.scene else {
            return Ok(());
        };
        let size = D2D_SIZE_U {
            width: scene.geometry.width.ceil() as u32,
            height: scene.geometry.height.ceil() as u32,
        };
        let target = match &self.target {
            Some(t) => {
                // SAFETY: 目標仍然有效。
                unsafe { t.Resize(&size)? };
                t.clone()
            }
            None => {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    // 軟體繪製：GPU 第一次建立裝置要 150–250 ms，每個程序第一次按 ↓ 都會卡；
                    // 候選窗這麼小，CPU 畫只要不到 1 ms（candidate_latency 量的）。
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        alphaMode: D2D1_ALPHA_MODE_UNKNOWN,
                        ..Default::default()
                    },
                    // 以實際像素作畫：排版已經乘過倍率。
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: size,
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                // SAFETY: 屬性有效。
                let t = unsafe { self.d2d.CreateHwndRenderTarget(&props, &hwnd_props)? };
                self.target = Some(t.clone());
                t
            }
        };
        let result = draw(&target.cast()?, scene);
        if result.is_err() {
            // 裝置遺失等錯誤：下次重建。
            self.target = None;
        }
        result
    }
}

fn width(layout: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: 版面有效。
    let _ = unsafe { layout.GetMetrics(&mut m) };
    m.widthIncludingTrailingWhitespace
}

fn height(layout: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: 版面有效。
    let _ = unsafe { layout.GetMetrics(&mut m) };
    m.height
}

fn baseline(layout: &IDWriteTextLayout) -> f32 {
    let mut lines = [DWRITE_LINE_METRICS::default()];
    let mut count = 0;
    // SAFETY: 緩衝區可放一行；候選只有一行。
    let _ = unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count) };
    lines[0].baseline
}

fn color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn rect(r: present::Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

/// 把候選窗或符號表離屏畫成點陣圖（預覽與 mockup 並排比較用，和視窗共用同一份 `draw`）。
/// `above`：窗在組字區上方。
pub fn render_offscreen(
    list: &CandidateList,
    style: Style,
    scale: f32,
    work: Bounds,
    above: bool,
) -> Result<crate::canvas::Canvas> {
    // SAFETY: 單執行緒工廠。
    let (d2d, dwrite) = unsafe {
        (
            D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)?,
        )
    };
    let mut painter = Painter {
        d2d,
        dwrite,
        fonts: None,
        target: None,
        scene: None,
        uia: ComObject::new(CandidateUiaProvider::new(HWND::default())),
        announcer: Announcer::default(),
    };
    let mut scene = painter.compose(list, &style, scale, work)?;
    if above {
        scene.geometry.move_readings_to_bottom(scene.frame);
    }
    let factories = crate::canvas::Factories::new()?;
    let canvas = crate::canvas::Canvas::new(
        &factories,
        scene.geometry.width.ceil() as i32,
        scene.geometry.height.ceil() as i32,
    )?;
    draw(&canvas.target(), &scene)?;
    Ok(canvas)
}

/// 畫一頁候選。任何 Direct2D 目標都可以（視窗或離屏點陣圖）。
fn draw(target: &ID2D1RenderTarget, scene: &Scene) -> Result<()> {
    let p = &scene.palette;
    let s = scene.scale;
    let g = &scene.geometry;
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        let brush = |c: Color| -> Result<ID2D1SolidColorBrush> {
            target.CreateSolidColorBrush(&color(c), None)
        };
        let text = brush(p.text)?;
        let secondary = brush(p.text_secondary)?;
        let secondary_dim = brush(p.text_disabled)?;
        let selected_text = brush(p.selected_text)?;
        target.BeginDraw();
        target.Clear(Some(&color(p.surface)));
        let border = p.border * s;
        let half = border / 2.0;
        if let Some(row) = &g.readings {
            target.FillRectangle(&rect(row.band), &brush(p.band)?);
            if p.high_contrast {
                let on_top = row.band.y <= border;
                let edge = row.band.y + if on_top { row.band.h - s } else { 0.0 };
                let line = present::Rect {
                    y: edge,
                    h: s,
                    ..row.band
                };
                target.FillRectangle(&rect(line), &brush(p.stroke)?);
            }
        }
        target.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: half,
                    top: half,
                    right: g.width - half,
                    bottom: g.height - half,
                },
                radiusX: CORNER * s - half,
                radiusY: CORNER * s - half,
            },
            &brush(p.stroke)?,
            border,
            None,
        );
        if let (Some(header), Some(hr)) = (&scene.header, g.header) {
            target.DrawTextLayout(
                Vector2 { x: hr.x, y: hr.y },
                header,
                &secondary,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        if let Some(row) = &g.readings {
            for (i, (r, layouts)) in row.boxes.iter().zip(&scene.readings).enumerate() {
                let ink = if i == 0 { &text } else { &secondary };
                target.DrawTextLayout(
                    Vector2 { x: r.x, y: r.y },
                    &layouts.zhuyin,
                    ink,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                if let Some(example) = &layouts.example {
                    target.DrawTextLayout(
                        Vector2 {
                            x: r.x + width(&layouts.zhuyin) + EXAMPLE_GAP * s,
                            y: r.y + baseline(&layouts.zhuyin) - baseline(example),
                        },
                        example,
                        ink,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
        }
        for (i, (item, layouts)) in g.items.iter().zip(&scene.items).enumerate() {
            let r = item.rect;
            let selected = i == scene.selected;
            if selected {
                target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(r),
                        radiusX: ITEM_CORNER * s,
                        radiusY: ITEM_CORNER * s,
                    },
                    &brush(p.selected_fill)?,
                );
                let bar_h = r.h * BAR_HEIGHT;
                target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: r.x,
                            top: r.y + (r.h - bar_h) / 2.0,
                            right: r.x + BAR_WIDTH * s,
                            bottom: r.y + (r.h + bar_h) / 2.0,
                        },
                        radiusX: BAR_WIDTH * s / 2.0,
                        radiusY: BAR_WIDTH * s / 2.0,
                    },
                    &brush(p.accent)?,
                );
            }
            let (word_brush, number_brush) = if selected {
                (&selected_text, &selected_text)
            } else if layouts.demoted {
                (&secondary, &secondary)
            } else {
                (&text, &secondary)
            };
            // emoji 用彩色字型。
            if scene.stacked {
                let num_top = r.y + present::GRID_CELL_VERTICAL * s;
                let word_top = num_top + height(&layouts.number);
                target.DrawTextLayout(
                    Vector2 {
                        x: r.x + item.number_x,
                        y: num_top,
                    },
                    &layouts.number,
                    number_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                target.DrawTextLayout(
                    Vector2 {
                        x: r.x + item.word_x,
                        y: word_top,
                    },
                    &layouts.word,
                    word_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            } else {
                // 字在候選裡垂直置中；數字和字對齊基線。
                let word_top = r.y + (r.h - height(&layouts.word)) / 2.0;
                let line = word_top + baseline(&layouts.word);
                target.DrawTextLayout(
                    Vector2 {
                        x: r.x + item.number_x,
                        y: line - baseline(&layouts.number),
                    },
                    &layouts.number,
                    number_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                target.DrawTextLayout(
                    Vector2 {
                        x: r.x + item.word_x,
                        y: word_top,
                    },
                    &layouts.word,
                    word_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                if let Some(hint) = &layouts.hint {
                    target.DrawTextLayout(
                        Vector2 {
                            x: r.x + item.hint_x,
                            y: word_top,
                        },
                        hint,
                        number_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
        }
        for (cell, arrow) in [(g.previous, &scene.previous), (g.next, &scene.next)] {
            if let Some(arrow) = arrow {
                let arrow_brush = if arrow.enabled {
                    &secondary
                } else {
                    &secondary_dim
                };
                target.DrawTextLayout(
                    Vector2 {
                        x: cell.x + (cell.w - width(&arrow.layout)) / 2.0,
                        y: cell.y + (cell.h - height(&arrow.layout)) / 2.0,
                    },
                    &arrow.layout,
                    arrow_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
        target.EndDraw(None, None)
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 點到候選窗也不搶宿主的焦點。
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        // 跨不同 DPI 螢幕移動時，尺寸與位置已由 `show_with` 以目標螢幕 DPI 算好實際像素，
        // 攔截 WM_DPICHANGED 避免系統覆寫視窗幾何。
        WM_DPICHANGED => LRESULT(0),
        WM_GETOBJECT if lparam.0 as i32 == UiaRootObjectId => {
            // SAFETY: GWLP_USERDATA 是 `CandidateWindow::new` 放的 `Painter`，視窗摧毀前都有效。
            unsafe {
                let painter = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Painter>;
                if let Some(painter) = painter.as_ref().and_then(|p| p.try_borrow().ok()) {
                    let iface: IRawElementProviderSimple = painter.uia.to_interface();
                    return UiaReturnRawElementProvider(hwnd, wparam, lparam, &iface);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_PAINT => {
            // SAFETY: GWLP_USERDATA 是 `CandidateWindow::new` 放的 `Painter`，視窗摧毀前都有效。
            unsafe {
                let painter = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Painter>;
                if let Some(mut painter) = painter.as_ref().and_then(|p| p.try_borrow_mut().ok()) {
                    let _ = painter.paint(hwnd);
                }
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        // SAFETY: 其他訊息交給預設處理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
