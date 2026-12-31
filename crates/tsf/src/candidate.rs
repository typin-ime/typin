//! 候選窗：Win32 popup 加 Direct2D/DirectWrite 自繪（ADR 0011）。
//! 排版與位置由 `present` 決定，這裡只量字、畫圖、搬視窗。
//!
//! 出現、換頁、移動選取都是同一次同步重繪，沒有任何動畫，並停用 DWM 的視窗轉場（D1）。

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::rc::Rc;

use ime_options::Options;
use ime_options::look::{Background, Border, Look, Selection};
use ime_protocol::{CandidateLayout, CandidateList, Lookup, Notice, Preedit};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LAYER_OPTIONS_NONE,
    D2D1_LAYER_PARAMETERS, D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget,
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
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWINDOWATTRIBUTE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, BeginPaint, BitBlt, EndPaint, GetMonitorInfoW, HDC,
    InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT, SRCCOPY,
    UpdateWindow,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, UiaDisconnectProvider, UiaReturnRawElementProvider, UiaRootObjectId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GWLP_USERDATA, GetWindowLongPtrW,
    GetWindowRect, HWND_TOPMOST, IsWindowVisible, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, ULW_ALPHA, UnregisterClassW, UpdateLayeredWindow, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETOBJECT, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{BOOL, ComObject, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::a11y::{Announcer, CandidateUiaProvider};
use crate::canvas::{Canvas, Factories, Shadow};
use crate::look::{Art, Skin};
use crate::owner::Owner;
use crate::pattern::{Pen, rounded};
use crate::picture::Picture;
use crate::present::{self, Bounds, Frame, Geometry, ItemSize, Orientation, ReadingSizes};
use crate::theme::{self, Color, Palette};

/// 候選窗的視窗類別；測試工具用它找候選窗。
pub const CLASS: PCWSTR = w!("TypinCandidateWindow");

/// 字級（DIP）。候選字的在 [`Look::size`]。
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

/// 選取的底線與外框（DIP）。
const UNDERLINE: f32 = 3.0;
const OUTLINE: f32 = 2.0;
/// 稿紙格線的粗細（DIP）。
const GRID_LINE: f32 = 1.0;
/// 自己畫的陰影（DIP）：分層視窗沒有系統的陰影。
const SHADOW_DROP: f32 = 5.0;
const SHADOW_BLUR: f32 = 16.0;

/// 一次顯示要用的外觀設定；平常取系統值，預覽工具可以指定。
#[derive(Debug, Clone)]
pub struct Style {
    /// 系統的顏色；高對比時蓋過 `look` 的顏色、圖案與邊框。
    pub palette: Palette,
    pub text_scale: f32,
    pub orientation: Orientation,
    /// 使用者選的外觀。
    pub look: Look,
}

impl Style {
    pub fn system() -> Self {
        Self {
            palette: Palette::system(),
            text_scale: theme::text_scale(),
            orientation: theme::preferred_orientation(),
            look: Options::default().look(),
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
    skin: Rc<Skin>,
    /// 直式的窗：圖案用直式的構圖。
    tall: bool,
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
    /// （倍率, 候選字級, 候選字型）
    key: (f32, u8, String),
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
    /// 畫布，以及它是不是透明的（給分層視窗）。
    canvas: Option<(Canvas, bool)>,
    skin: Option<CachedSkin>,
    /// 讀過的背景圖片；讀不到也記著，不必每次按鍵都再試。
    picture: Option<(PathBuf, Option<Rc<Picture>>)>,
    scene: Option<Scene>,
    uia: ComObject<CandidateUiaProvider>,
    announcer: Announcer,
}

/// 上次算好的外觀，選項與系統顏色都沒變時沿用。
struct CachedSkin {
    look: Look,
    system: Palette,
    skin: Rc<Skin>,
}

pub struct CandidateWindow {
    hwnd: HWND,
    /// 現在是不是分層視窗，以及窗外圍留給陰影的寬度（像素）。
    layered: Cell<Option<i32>>,
    instance: HINSTANCE,
    /// 視窗程序經由 GWLP_USERDATA 讀它，所以放在固定位址。
    painter: Box<RefCell<Painter>>,
    owner: Owner,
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

fn set_dwm(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) -> Result<()> {
    // SAFETY: 屬性值是 4 位元組的整數。
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&raw const value).cast(),
            size_of::<u32>() as u32,
        )
    }
}

impl CandidateWindow {
    /// `owner` 是正在輸入的視窗，見 [`Owner`]。
    pub fn new(owner: Option<HWND>) -> Result<Self> {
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
        // SAFETY: 類別剛註冊；擁有者無效時建立失敗。
        let (hwnd, owner) = Owner::create(owner, |owner| unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                None,
                Some(instance),
                None,
            )
        })?;
        // D1：不要 DWM 的出現與消失轉場。
        let _ = set_dwm(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        // Windows 11 的圓角與陰影；邊框自己畫（對比佈景主題要 2 DIP）。
        let _ = set_dwm(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
        let _ = set_dwm(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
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
            canvas: None,
            skin: None,
            picture: None,
            scene: None,
            uia: ComObject::new(CandidateUiaProvider::new(hwnd)),
            announcer: Announcer::default(),
        }));
        // SAFETY: `painter` 的位址在視窗存活期間不變（Drop 先摧毀視窗）。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *painter as isize) };
        Ok(Self {
            hwnd,
            layered: Cell::new(None),
            instance,
            painter,
            owner,
        })
    }

    /// 還能不能給正在 `owner` 輸入的人用；不能就要重新建立。
    pub fn belongs_to(&self, owner: Option<HWND>) -> bool {
        self.owner.is(self.hwnd, owner)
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

        let (width, height, first_word_x, layered) = {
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
                needs_alpha(&scene.skin).then(|| shadow_margin(scale)),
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
        self.set_layered(layered);
        if let Some(margin) = layered {
            return self.show_layered((x - margin, y - margin));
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

    /// 齒孔、雙線與粗線的角是透明的，要用分層視窗；細線框用一般視窗，圓角與陰影由系統畫。
    fn set_layered(&self, margin: Option<i32>) {
        let was = self.layered.replace(margin);
        if was.is_some() == margin.is_some() {
            return;
        }
        let corners = if margin.is_some() {
            DWMWCP_DONOTROUND
        } else {
            DWMWCP_ROUND
        };
        let _ = set_dwm(self.hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, corners.0 as u32);
        // SAFETY: 視窗是我們建立的。
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED.0 as isize;
            let style = match margin {
                Some(_) => style | layered,
                None => style & !layered,
            };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
        }
    }

    fn show_layered(&self, (x, y): (i32, i32)) -> Result<()> {
        let Ok(mut painter) = self.painter.try_borrow_mut() else {
            return Ok(());
        };
        let Some(canvas) = painter.render(true)? else {
            return Ok(());
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: 視窗與畫布都有效；不搶焦點。
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x, y }),
                Some(&SIZE {
                    cx: canvas.width,
                    cy: canvas.height,
                }),
                Some(canvas.dc()),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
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

    /// 候選窗在螢幕上的範圍，不含陰影；沒顯示時是 `None`。
    pub fn bounds(&self) -> Option<Bounds> {
        let mut r = RECT::default();
        // SAFETY: 視窗是我們建立的。
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                return None;
            }
            GetWindowRect(self.hwnd, &mut r).ok()?;
        }
        let margin = self.layered.get().unwrap_or(0);
        Some(Bounds {
            left: r.left + margin,
            top: r.top + margin,
            right: r.right - margin,
            bottom: r.bottom - margin,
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
    /// 這次要用的外觀。每個按鍵都會問，所以沒變就不重算，圖片也只讀一次。
    fn skin(&mut self, style: &Style) -> Rc<Skin> {
        if let Some(cached) = &self.skin {
            if cached.look == style.look && cached.system == style.palette {
                return cached.skin.clone();
            }
        }
        let picture = match &style.look.background {
            Background::Picture(path) => {
                if !matches!(&self.picture, Some((read, _)) if read == path) {
                    let picture = Picture::load(path).map(Rc::new);
                    self.picture = Some((path.clone(), picture));
                }
                self.picture
                    .as_ref()
                    .and_then(|(_, picture)| picture.clone())
            }
            _ => {
                self.picture = None;
                None
            }
        };
        let skin = Rc::new(Skin::new(&style.look, style.palette, picture));
        self.skin = Some(CachedSkin {
            look: style.look.clone(),
            system: style.palette,
            skin: skin.clone(),
        });
        skin
    }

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
    fn fonts(&mut self, scale: f32, look: &Look) -> Result<Fonts> {
        let same = |f: &&Fonts| {
            let (old, size, font) = &f.key;
            (*old, *size) == (scale, look.size) && *font == look.font
        };
        if let Some(fonts) = self.fonts.as_ref().filter(same) {
            return Ok(fonts.clone());
        }
        let chosen: Vec<u16> = look.font.encode_utf16().chain([0]).collect();
        let system = [w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")];
        // 沒有選，或選的字型移除了，就用系統字型。
        let words = [PCWSTR(chosen.as_ptr()), system[0], system[1]];
        let fonts = Fonts {
            key: (scale, look.size, look.font.clone()),
            word: self.format(&words, f32::from(look.size) * scale)?,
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
        } = self.fonts(scale, &style.look)?;
        let skin = self.skin(style);
        let line = f32::from(style.look.size) * LINE_HEIGHT * scale;
        let frame = |orientation| Frame {
            orientation,
            scale,
            border: skin.palette.border,
            spacing: f32::from(style.look.spacing) - f32::from(Look::default().spacing),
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
        let tall = geometry.height > geometry.width;
        Ok(Scene {
            geometry,
            frame: frame(orientation),
            skin: skin.clone(),
            tall,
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

    /// 畫出目前的內容，貼到視窗的 `dc`。
    fn paint(&mut self, dc: HDC) -> Result<()> {
        let Some(canvas) = self.render(false)? else {
            return Ok(());
        };
        canvas.make_opaque();
        let (width, height) = (canvas.width, canvas.height);
        // SAFETY: `dc` 是 BeginPaint 給的；畫布有效。
        unsafe { BitBlt(dc, 0, 0, width, height, Some(canvas.dc()), 0, 0, SRCCOPY) }
    }

    /// 畫出目前的內容。`alpha`：角是透明的，外圍連陰影一起畫。
    fn render(&mut self, alpha: bool) -> Result<Option<&mut Canvas>> {
        let Some(scene) = &self.scene else {
            return Ok(None);
        };
        let margin = if alpha { shadow_margin(scene.scale) } else { 0 };
        let size = (
            scene.geometry.width.ceil() as i32 + 2 * margin,
            scene.geometry.height.ceil() as i32 + 2 * margin,
        );
        if !matches!(&self.canvas, Some((c, a)) if (c.width, c.height, *a) == (size.0, size.1, alpha))
        {
            // 軟體繪製：GPU 第一次建立裝置要 150–250 ms，每個程序第一次按 ↓ 都會卡；
            // 候選窗這麼小，CPU 畫只要不到 1 ms（candidate_latency 量的）。
            let canvas = if alpha {
                Canvas::transparent(&self.d2d, size.0, size.1)?
            } else {
                Canvas::opaque(&self.d2d, size.0, size.1)?
            };
            self.canvas = Some((canvas, alpha));
        }
        let Some((canvas, _)) = &mut self.canvas else {
            return Ok(None);
        };
        if let Err(e) = draw(&self.d2d, canvas, scene, alpha.then_some(margin)) {
            // 下次重建。
            self.canvas = None;
            return Err(e);
        }
        Ok(self.canvas.as_mut().map(|(canvas, _)| canvas))
    }
}

/// 窗的外形不是系統能裁的圓角。
fn needs_alpha(skin: &Skin) -> bool {
    skin.border != Border::Thin
}

/// 窗外圍留給陰影的寬度（像素）。
fn shadow_margin(scale: f32) -> i32 {
    ((SHADOW_DROP + SHADOW_BLUR / 2.0) * scale).ceil() as i32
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

/// 離屏畫好的候選窗：預乘 alpha，外圍有 `margin` 像素的陰影。
pub struct Rendered {
    pub canvas: Canvas,
    pub margin: i32,
}

/// 把候選窗或符號表離屏畫成點陣圖（設定介面的預覽、和 mockup 並排比較用），和視窗共用
/// 同一份 `draw`；圓角與陰影在視窗上由系統畫，這裡自己畫。`above`：窗在組字區上方。
pub fn render_offscreen(
    list: &CandidateList,
    style: Style,
    scale: f32,
    work: Bounds,
    above: bool,
) -> Result<Rendered> {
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
        canvas: None,
        skin: None,
        picture: None,
        scene: None,
        uia: ComObject::new(CandidateUiaProvider::new(HWND::default())),
        announcer: Announcer::default(),
    };
    let mut scene = painter.compose(list, &style, scale, work)?;
    if above {
        scene.geometry.move_readings_to_bottom(scene.frame);
    }
    painter.scene = Some(scene);
    painter.render(true)?;
    let (canvas, _) = painter.canvas.take().expect("just rendered");
    Ok(Rendered {
        canvas,
        margin: shadow_margin(scale),
    })
}

/// 只畫背景，填滿 `width × height`（DIP）：設定介面的背景清單用。稿紙畫成一般的格子。
pub fn render_background(
    look: &Look,
    system: Palette,
    (width, height): (f32, f32),
    scale: f32,
) -> Result<Canvas> {
    /// 清單裡一格稿紙的大小。
    const CELL: f32 = 24.0;
    let factories = Factories::new()?;
    let pixels = |dip: f32| (dip * scale).round().max(1.0) as i32;
    let mut canvas = Canvas::opaque(&factories.d2d, pixels(width), pixels(height))?;
    let picture = match &look.background {
        Background::Picture(path) => Picture::load(path).map(Rc::new),
        _ => None,
    };
    let skin = Skin::new(look, system, picture);
    let target = canvas.target();
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        target.BeginDraw();
        target.Clear(Some(&color(skin.palette.surface)));
        let pen = Pen::new(&factories.d2d, &target, Matrix3x2::scale(scale, scale))?;
        pen.art(&skin.art, (width, height), false)?;
        target.SetTransform(&Matrix3x2::identity());
        if let Some(grid) = skin.grid {
            let brush = target.CreateSolidColorBrush(&color(grid), None)?;
            let line = (GRID_LINE * scale).round().max(1.0);
            let (right, bottom) = (canvas.width as f32, canvas.height as f32);
            let mut at = (CELL * scale).round();
            let step = at;
            while at < right.max(bottom) {
                for (x, y, w, h) in [(at, 0.0, line, bottom), (0.0, at, right, line)] {
                    target.FillRectangle(&rect(present::Rect { x, y, w, h }), &brush);
                }
                at += step;
            }
        }
        target.EndDraw(None, None)?;
    }
    canvas.make_opaque();
    Ok(canvas)
}

/// 畫窗的底：外形、背景圖案、讀音列的淡底與邊框。
fn draw_base(
    d2d: &ID2D1Factory,
    target: &ID2D1RenderTarget,
    scene: &Scene,
    base: Matrix3x2,
    own_shape: bool,
) -> Result<()> {
    let p = &scene.skin.palette;
    let skin = &scene.skin;
    let s = scene.scale;
    let g = &scene.geometry;
    let (w, h) = (g.width / s, g.height / s);
    let inside = |inset: f32| D2D_RECT_F {
        left: inset,
        top: inset,
        right: w - inset,
        bottom: h - inset,
    };
    let pen = Pen::new(d2d, target, Matrix3x2::scale(s, s) * base)?;
    // 每種邊框：線的中心離外緣多遠、圓角、粗細，以及圖案從哪裡開始、圓角。
    let (line, art) = match skin.border {
        Border::Thin => {
            let half = p.border / 2.0;
            (
                (half, CORNER - half, p.border),
                (p.border, CORNER - p.border),
            )
        }
        Border::Thick => ((1.5, 11.0, 3.0), (2.0, 10.0)),
        Border::Double => ((1.0, 5.0, 2.0), (1.0, 4.0)),
        Border::Stamp => ((7.5, 2.0, 1.0), (7.5, 2.0)),
    };
    if own_shape {
        if skin.border == Border::Stamp {
            pen.stamp((w, h), skin.paper, p.stroke)?;
        }
        pen.fill_rounded(inside(line.0), line.1, p.surface)?;
    }
    if !matches!(skin.art, Art::None) && skin.art_opacity > 0.0 {
        // 細線框的角由系統裁掉，不必自己裁，省一層。
        let layer = own_shape || skin.art_opacity < 1.0;
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間；推進去的圖層一定會拿出來。
        unsafe {
            if layer {
                target.SetTransform(&pen.base);
                let shape = d2d.CreateRoundedRectangleGeometry(&rounded(inside(art.0), art.1))?;
                let parameters = D2D1_LAYER_PARAMETERS {
                    contentBounds: inside(art.0),
                    geometricMask: ManuallyDrop::new(Some(shape.cast()?)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: skin.art_opacity,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                target.PushLayer(&parameters, None);
                drop(ManuallyDrop::into_inner(parameters.geometricMask));
            }
            let drawn = pen.art(&skin.art, (w, h), scene.tall);
            if layer {
                target.PopLayer();
            }
            drawn?;
        }
    }
    // SAFETY: 目標有效。
    unsafe { target.SetTransform(&base) };
    if let Some(row) = &g.readings {
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
        unsafe {
            let band = target.CreateSolidColorBrush(&color(p.band), None)?;
            target.FillRectangle(&rect(row.band), &band);
            if p.high_contrast {
                let on_top = row.band.y <= p.border * s;
                let edge = row.band.y + if on_top { row.band.h - s } else { 0.0 };
                let line = present::Rect {
                    y: edge,
                    h: s,
                    ..row.band
                };
                let stroke = target.CreateSolidColorBrush(&color(p.stroke), None)?;
                target.FillRectangle(&rect(line), &stroke);
            }
        }
    }
    if skin.border == Border::Double {
        pen.notched((w, h), skin.inner_line)?;
    }
    pen.frame(inside(line.0), line.1, p.stroke, line.2)?;
    // SAFETY: 目標有效。
    unsafe { target.SetTransform(&base) };
    Ok(())
}

/// 稿紙的格線：一個候選一格。
fn draw_grid(target: &ID2D1RenderTarget, scene: &Scene, ink: Color) -> Result<()> {
    let line = GRID_LINE * scene.scale;
    let grown = |r: present::Rect, by: f32| present::Rect {
        x: r.x - by,
        y: r.y - by,
        w: r.w + 2.0 * by,
        h: r.h + 2.0 * by,
    };
    let items = &scene.geometry.items;
    let (Some(first), Some(last)) = (items.first(), items.last()) else {
        return Ok(());
    };
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        let brush = target.CreateSolidColorBrush(&color(ink), None)?;
        if scene.stacked {
            // 符號表的格子之間有空隙，線畫在空隙中間，相鄰兩格共用。
            for item in items {
                target.DrawRectangle(&rect(grown(item.rect, line)), &brush, line, None);
            }
            return Ok(());
        }
        let all = present::Rect {
            w: last.rect.x + last.rect.w - first.rect.x,
            h: last.rect.y + last.rect.h - first.rect.y,
            ..first.rect
        };
        target.DrawRectangle(&rect(grown(all, line / 2.0)), &brush, line, None);
        for pair in items.windows(2) {
            let r = pair[1].rect;
            // 對齊像素，每一條才一樣粗。
            let between = if r.y == pair[0].rect.y {
                present::Rect {
                    x: r.x.round(),
                    w: line,
                    ..r
                }
            } else {
                present::Rect {
                    y: r.y.round(),
                    h: line,
                    ..r
                }
            };
            target.FillRectangle(&rect(between), &brush);
        }
    }
    Ok(())
}

/// 選到的候選。
fn draw_selection(target: &ID2D1RenderTarget, scene: &Scene, r: present::Rect) -> Result<()> {
    let p = &scene.skin.palette;
    let s = scene.scale;
    let radius = if scene.skin.grid.is_some() {
        0.0
    } else {
        ITEM_CORNER * s
    };
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        let accent = target.CreateSolidColorBrush(&color(p.accent), None)?;
        match scene.skin.selection {
            Selection::Bar | Selection::Fill => {
                let fill = target.CreateSolidColorBrush(&color(p.selected_fill), None)?;
                target.FillRoundedRectangle(&rounded(rect(r), radius), &fill);
            }
            Selection::Underline => {
                let line = present::Rect {
                    y: r.y + r.h - UNDERLINE * s,
                    h: UNDERLINE * s,
                    ..r
                };
                target.FillRectangle(&rect(line), &accent);
            }
            Selection::Outline => {
                let half = OUTLINE * s / 2.0;
                let line = present::Rect {
                    x: r.x + half,
                    y: r.y + half,
                    w: r.w - 2.0 * half,
                    h: r.h - 2.0 * half,
                };
                let radius = (radius - half).max(0.0);
                target.DrawRoundedRectangle(
                    &rounded(rect(line), radius),
                    &accent,
                    OUTLINE * s,
                    None,
                );
            }
        }
        if scene.skin.selection == Selection::Bar {
            let h = r.h * BAR_HEIGHT;
            let bar = present::Rect {
                y: r.y + (r.h - h) / 2.0,
                w: BAR_WIDTH * s,
                h,
                ..r
            };
            target.FillRoundedRectangle(&rounded(rect(bar), BAR_WIDTH * s / 2.0), &accent);
        }
    }
    Ok(())
}

/// 畫一頁候選。`margin` 有值時畫布是透明的，窗的外形與陰影也自己畫。
fn draw(d2d: &ID2D1Factory, canvas: &mut Canvas, scene: &Scene, margin: Option<i32>) -> Result<()> {
    let target = &canvas.target();
    let p = &scene.skin.palette;
    let s = scene.scale;
    let g = &scene.geometry;
    let inset = margin.unwrap_or(0) as f32;
    let base = Matrix3x2::translation(inset, inset);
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
        target.SetTransform(&Matrix3x2::identity());
        target.Clear(Some(&color(match margin {
            Some(_) => Color::rgba(0, 0.0),
            None => p.surface,
        })));
        target.SetTransform(&base);
        // 中途失敗時沒有 EndDraw，呼叫端會把整個畫布丟掉重建。
        draw_base(d2d, target, scene, base, margin.is_some())?;
        if let Some(grid) = scene.skin.grid {
            draw_grid(target, scene, grid)?;
        }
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
                draw_selection(target, scene, r)?;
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
                let num_top = r.y + (present::GRID_CELL_VERTICAL + scene.frame.spacing) * s;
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
        target.EndDraw(None, None)?;
    }
    if let Some(margin) = margin {
        let body = RECT {
            left: margin,
            top: margin,
            right: margin + g.width.ceil() as i32,
            bottom: margin + g.height.ceil() as i32,
        };
        let radius = match scene.skin.border {
            Border::Thin => CORNER,
            Border::Thick => 12.5,
            Border::Double => 6.0,
            Border::Stamp => 1.0,
        };
        let shadow = Shadow {
            drop: SHADOW_DROP * s,
            blur: SHADOW_BLUR * s,
            peak: if p.is_dark() { 0.36 } else { 0.18 },
        };
        canvas.add_shadow(body, radius * s, shadow);
    }
    Ok(())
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
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let painter = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Painter>;
                if let Some(mut painter) = painter.as_ref().and_then(|p| p.try_borrow_mut().ok()) {
                    let _ = painter.paint(dc);
                }
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        // SAFETY: 其他訊息交給預設處理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
