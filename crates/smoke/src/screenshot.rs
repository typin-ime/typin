//! 把螢幕上的一塊存成 PNG。從螢幕抓而不是從視窗抓，候選窗（另一個視窗）才會一起入鏡。

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

/// 存下 `window` 所在的範圍；沒有視窗（例如宿主開不起來）時存整個螢幕。
pub fn save(window: Option<HWND>, path: &Path) -> Result<(), String> {
    let area = window.and_then(window_rect).unwrap_or_else(whole_screen);
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let pixels = grab(area.left, area.top, width, height).map_err(|e| e.to_string())?;
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&pixels))
        .map_err(|e| e.to_string())
}

fn window_rect(window: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    // SAFETY: `r` 可寫；視窗不在時回傳錯誤。
    unsafe { GetWindowRect(window, &mut r) }.ok()?;
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

fn whole_screen() -> RECT {
    // SAFETY: 沒有前置條件。
    let metric = |i| unsafe { GetSystemMetrics(i) };
    let (left, top) = (metric(SM_XVIRTUALSCREEN), metric(SM_YVIRTUALSCREEN));
    RECT {
        left,
        top,
        right: left + metric(SM_CXVIRTUALSCREEN),
        bottom: top + metric(SM_CYVIRTUALSCREEN),
    }
}

/// `window` 在螢幕上真的有內容：看得到 `background`（RGB），上面還有別的顏色（字）。
/// 程式以為畫好了、螢幕上卻只有空框時，只有看像素才知道。
pub fn has_content(window: HWND, background: [u8; 3]) -> bool {
    let Some(r) = window_rect(window) else {
        return false;
    };
    let Ok(pixels) = grab(r.left, r.top, r.right - r.left, r.bottom - r.top) else {
        return false;
    };
    drawn(&pixels, background)
}

fn drawn(pixels: &[u8], background: [u8; 3]) -> bool {
    let total = pixels.len() / 3;
    let count = |accept: &dyn Fn(u8) -> bool| {
        pixels
            .chunks_exact(3)
            .filter(|p| {
                accept(
                    (0..3)
                        .map(|i| p[i].abs_diff(background[i]))
                        .max()
                        .unwrap_or(0),
                )
            })
            .count()
    };
    // 圖案、邊框和陰影也占地方，實際量到最少的約有兩成是底色。底色容許一點誤差；字和底色的對比至少 4.5:1，差距遠大於 64。
    count(&|d| d <= 2) * 6 > total && count(&|d| d > 64) * 200 > total
}

/// 由上而下、每像素 RGB 三個位元組。
fn grab(x: i32, y: i32, width: i32, height: i32) -> windows_core::Result<Vec<u8>> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // 負的高度表示由上而下。
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgrx = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: GDI 物件都在這個區塊內釋放；緩衝區大小符合上面的格式。
    let (copied, lines) = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(memory, 0, 0, width, height, Some(screen), x, y, SRCCOPY);
        // GetDIBits 要求點陣圖沒有被選進 DC。
        SelectObject(memory, previous);
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(bgrx.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        (copied, lines)
    };
    copied?;
    if lines == 0 {
        return Err(windows_core::Error::from_thread());
    }
    Ok(bgrx
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect())
}

#[cfg(test)]
mod tests {
    use super::drawn;

    #[test]
    fn an_empty_frame_is_not_content() {
        let background = [0xF9, 0xF9, 0xF9];
        let fill = |color: [u8; 3], count: usize| color.repeat(count);
        let text = [fill(background, 95), fill([0x1B; 3], 5)].concat();
        assert!(drawn(&text, background));
        let pattern = [
            fill(background, 20),
            fill([0xC0; 3], 60),
            fill([0x1B; 3], 20),
        ]
        .concat();
        assert!(drawn(&pattern, background), "有圖案和邊框");
        assert!(!drawn(&fill(background, 100), background), "只有底色");
        assert!(!drawn(&fill([0; 3], 100), background), "全黑");
        let through = [fill([0xE6, 0xE8, 0xEC], 95), fill([0x1B; 3], 5)].concat();
        assert!(!drawn(&through, background), "透出後面的視窗");
    }
}
