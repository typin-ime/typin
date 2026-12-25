//! 用真的候選窗程式碼畫出 mockup 的 frame，給並排比較用（docs/design/mockups/README.md）。
//!
//! ```text
//! cargo run -p ime-tsf --example candidate_preview -- 1a [秒數]
//! ```
//!
//! 先畫一塊和 mockup `.ph` 一樣的背景板（桌面色、上面一塊宿主，寫著「今天版本更新」與底線），
//! 再把候選窗放在宿主文字下面，停留指定秒數後結束。開始時在標準輸出印出背景板的螢幕範圍
//! `x y 寬 高`，截圖由呼叫端負責。底線是示意，真正的組字區由宿主依 display attribute 畫。

#[cfg(windows)]
fn main() -> windows_core::Result<()> {
    preview::run()
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod preview {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::candidate::{CandidateWindow, Style};
    use ime_tsf::present::{Bounds, Orientation};
    use ime_tsf::theme::{Color, Palette};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetSystemMetrics, MSG, PM_REMOVE,
        PeekMessageW, RegisterClassExW, SM_CYSCREEN, SW_SHOWNOACTIVATE, ShowWindow,
        TranslateMessage, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };
    use windows_core::{Result, w};

    const WORDS: [&str; 23] = [
        "版本", "板本", "坂本", "阪本", "版", "板", "闆", "坂", "阪", "舨", "鈑", "昄", "本", "苯",
        "畚", "笨", "奔", "賁", "犇", "錛", "坌", "体", "夯",
    ];

    #[derive(Clone, Copy)]
    struct Frame {
        dark: bool,
        high_contrast: bool,
        vertical: bool,
        text_scale: f32,
        page: u32,
        /// 宿主貼近螢幕底部，候選窗要翻到上方。
        bottom: bool,
        /// 背景板大小（DIP），同 mockup。
        size: (i32, i32),
    }

    fn frame(id: &str) -> Frame {
        let base = Frame {
            dark: false,
            high_contrast: false,
            vertical: false,
            text_scale: 1.0,
            page: 0,
            bottom: false,
            size: (760, 170),
        };
        let tall = (300, 520);
        match id {
            "1b" => Frame { page: 1, ..base },
            "1c" => Frame {
                vertical: true,
                size: tall,
                ..base
            },
            "1d" => Frame { dark: true, ..base },
            "1e" => Frame {
                dark: true,
                vertical: true,
                size: tall,
                ..base
            },
            "1f" => Frame {
                high_contrast: true,
                ..base
            },
            "1g" => Frame {
                text_scale: 2.0,
                size: (1400, 260),
                ..base
            },
            "1h" => Frame {
                bottom: true,
                size: (760, 300),
                ..base
            },
            _ => base,
        }
    }

    thread_local! {
        static FRAME: Cell<Option<Frame>> = const { Cell::new(None) };
        static SCALE: Cell<f32> = const { Cell::new(1.0) };
    }

    /// 宿主文字的左上角（相對於背景板，實際像素）與一個字的寬度。
    fn text_origin(f: &Frame, s: f32, board_h: i32) -> (i32, i32, i32) {
        let t = s * f.text_scale;
        let ch = (18.0 * t).round() as i32;
        let y = if f.bottom {
            // 文字在背景板底部的工作列上方。
            board_h - (48.0 * s) as i32 - (36.0 * t) as i32
        } else {
            (20.0 * s + 14.0 * s + 19.0 * s) as i32
        };
        ((20.0 * s + 16.0 * s) as i32, y, ch)
    }

    extern "system" fn board_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg != WM_PAINT {
            // SAFETY: 預設處理。
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let f = FRAME.get().expect("frame set before the window is shown");
        let s = SCALE.get();
        // SAFETY: 標準的 WM_PAINT 處理。
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let (desk, host, fg) = if f.high_contrast {
                (0x202020, 0x202020, 0xffffff)
            } else if f.dark {
                (0x121212, 0x1f1f1f, 0xffffff)
            } else {
                (0xf3eee9, 0xffffff, 0x1b1b1b) // COLORREF 是 BGR：#e9eef3
            };
            let fill = |r: RECT, c: u32| {
                let b = CreateSolidBrush(COLORREF(c));
                FillRect(dc, &r, b);
                let _ = DeleteObject(b.into());
            };
            let board = ps.rcPaint;
            fill(board, desk);
            let pad = (20.0 * s) as i32;
            let host_rect = if f.bottom {
                RECT {
                    left: pad,
                    top: pad,
                    right: board.right - pad,
                    bottom: board.bottom - (48.0 * s) as i32,
                }
            } else {
                RECT {
                    left: pad,
                    top: pad,
                    right: board.right - pad,
                    bottom: pad + (14.0 * s + 19.0 * s + 34.0 * s * f.text_scale + 18.0 * s) as i32,
                }
            };
            fill(host_rect, host);
            if f.bottom {
                // 工作列。
                fill(
                    RECT {
                        left: 0,
                        top: board.bottom - (48.0 * s) as i32,
                        right: board.right,
                        bottom: board.bottom,
                    },
                    0xeeeeee,
                );
            }
            let (x0, y0, ch) = text_origin(&f, s, board.bottom);
            let font = CreateFontW(
                -ch,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                0,
                w!("Microsoft JhengHei UI"),
            );
            let old = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(fg));
            let _ = TextOutW(
                dc,
                x0,
                y0,
                &"今天版本更新".encode_utf16().collect::<Vec<_>>(),
            );
            let line_y = y0 + ch + (6.0 * s) as i32;
            // 「版本」粗實線，「更新」細虛線。
            fill(
                RECT {
                    left: x0 + 2 * ch,
                    top: line_y,
                    right: x0 + 4 * ch - 2,
                    bottom: line_y + (3.0 * s) as i32,
                },
                fg,
            );
            let mut x = x0 + 4 * ch + 2;
            while x < x0 + 6 * ch {
                fill(
                    RECT {
                        left: x,
                        top: line_y + 1,
                        right: x + 1,
                        bottom: line_y + 2,
                    },
                    fg,
                );
                x += 3;
            }
            // 插入點。
            fill(
                RECT {
                    left: x0 + 6 * ch + 1,
                    top: y0,
                    right: x0 + 6 * ch + 2,
                    bottom: y0 + ch + (4.0 * s) as i32,
                },
                fg,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(hwnd, &ps);
        }
        LRESULT(0)
    }

    pub fn run() -> Result<()> {
        let mut args = std::env::args().skip(1);
        let id = args.next().unwrap_or_else(|| "1a".into());
        let seconds: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(3.0);
        // 第三個參數：候選字級（DIP），比較不同字級用。
        let word_size: f32 = args
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(ime_tsf::candidate::WORD_SIZE);
        let f = frame(&id);
        // SAFETY: 程序剛啟動，還沒有視窗。
        let s = unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            GetDpiForSystem() as f32 / 96.0
        };
        FRAME.set(Some(f));
        SCALE.set(s);

        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(board_proc),
            lpszClassName: w!("TypinPreviewBoard"),
            ..Default::default()
        };
        // SAFETY: 結構有效。
        unsafe { RegisterClassExW(&class) };
        let window = CandidateWindow::new(None)?;

        let (w, h) = ((f.size.0 as f32 * s) as i32, (f.size.1 as f32 * s) as i32);
        let x = 200;
        let y = if f.bottom {
            // 背景板的底部貼齊螢幕底部（工作列畫在背景板裡）。
            // SAFETY: 沒有前置條件。
            let screen = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            screen - h
        } else {
            200
        };
        println!("{x} {y} {w} {h}");
        // SAFETY: 類別剛註冊。
        let board = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("TypinPreviewBoard"),
                w!(""),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                None,
                None,
            )?
        };
        // SAFETY: 視窗剛建立。
        unsafe {
            let _ = ShowWindow(board, SW_SHOWNOACTIVATE);
        }

        let (x0, y0, ch) = text_origin(&f, s, h);
        let composition = Bounds {
            left: x + x0,
            top: y + y0,
            right: x + x0 + 6 * ch,
            bottom: y + y0 + ch + (10.0 * s) as i32,
        };
        let items = WORDS
            .iter()
            .map(|t| Candidate {
                text: (*t).into(),
                hint: String::new(),
                start: 2,
                syllables: t.chars().count() as u32,
                demoted: false,
            })
            .collect();
        let list = CandidateList {
            items,
            selected: f.page * 10,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        };
        let palette = if f.high_contrast {
            // 對比佈景主題「水生」(Aquatic) 的系統色；裝成輸入法時由 GetSysColor 取得。
            Palette::contrast_with_disabled(
                Color::rgb(0x202020),
                Color::rgb(0xffffff),
                Color::rgb(0x8ee3f0),
                Color::rgb(0x263b50),
                Color::rgb(0xa6a6a6),
            )
        } else if f.dark {
            Palette::dark(None)
        } else {
            Palette::light(None)
        };
        let style = Style {
            palette,
            text_scale: f.text_scale,
            orientation: if f.vertical {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            },
            word_size,
        };
        // 第一個候選的字對齊「版本」的左緣（D6）。
        window.show_with(&list, x + x0 + 2 * ch, composition, style)?;

        let end = Instant::now() + Duration::from_secs_f32(seconds);
        let mut msg = MSG::default();
        while Instant::now() < end {
            // SAFETY: 標準訊息迴圈。
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}
