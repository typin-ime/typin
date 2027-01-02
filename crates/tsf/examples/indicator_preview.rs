//! 用真的指示器圖示與小膠囊程式碼畫出 mockup `ind-*` 的 frame，存成 PNG 給並排比較用
//! （docs/design/mockups/README.md）。
//!
//! ```text
//! cargo run -p ime-tsf --example indicator_preview -- <4a|4b|4c|4d|4e|4f|4g> <out.png>
//! ```
//!
//! 全部畫在記憶體裡，不開視窗、不截螢幕。背景板照 mockup 的 `.ph`：4a–4e 是一段工作列
//! （系統匣圖示、指示器、時鐘），4f、4g 是一塊宿主加上組字區與游標。以 200% 縮放作畫，
//! 和 render-mockup 的輸出一樣大小。工作列上的圖示用真的小圖示尺寸（100% 時 16 像素）。

#[cfg(windows)]
fn main() -> windows_core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(id), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("用法：indicator_preview <4a|4b|4c|4d|4e|4f|4g> <out.png>");
        std::process::exit(2);
    };
    preview::run(id, out)
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod preview {
    use ime_options::taskbar_icon::Icons;
    use ime_tsf::canvas::{self, Canvas, Factories};
    use ime_tsf::indicator::{self, Look};
    use ime_tsf::pill;
    use ime_tsf::present::Bounds;
    use ime_tsf::theme::{Color, Palette};
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
    use windows::Win32::Graphics::Direct2D::{
        D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT, ID2D1RenderTarget,
    };
    use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT_NORMAL, IDWriteTextLayout};
    use windows_core::{Result, w};
    use windows_numerics::Vector2;

    /// 作畫倍率（200%）。
    const S: f32 = 2.0;

    struct Theme {
        desk: Color,
        host_bg: Color,
        host_text: Color,
        tb_bg: Color,
        tb_text: Color,
        tb_stroke: Color,
    }

    fn theme(dark: bool) -> Theme {
        if dark {
            Theme {
                desk: Color::rgb(0x121212),
                host_bg: Color::rgb(0x1f1f1f),
                host_text: Color::rgb(0xffffff),
                tb_bg: Color::rgb(0x1c1c1c),
                tb_text: Color::rgb(0xffffff),
                tb_stroke: Color::rgb(0x2e2e2e),
            }
        } else {
            Theme {
                desk: Color::rgb(0xe9eef3),
                host_bg: Color::rgb(0xffffff),
                host_text: Color::rgb(0x1b1b1b),
                tb_bg: Color::rgb(0xeeeeee),
                tb_text: Color::rgb(0x1b1b1b),
                tb_stroke: Color::rgb(0xd6d6d6),
            }
        }
    }

    pub fn run(id: &str, out: &str) -> Result<()> {
        let f = Factories::new()?;
        let scene = match id {
            "4a" => taskbar(&f, Look::default(), false)?,
            "4b" => taskbar(
                &f,
                Look {
                    english: true,
                    ..Look::default()
                },
                false,
            )?,
            "4c" => taskbar(
                &f,
                Look {
                    degraded: true,
                    ..Look::default()
                },
                false,
            )?,
            "4d" => taskbar(
                &f,
                Look {
                    password: true,
                    ..Look::default()
                },
                false,
            )?,
            "4e" => taskbar(
                &f,
                Look {
                    degraded: true,
                    ..Look::default()
                },
                true,
            )?,
            "4f" => host(&f, &["我們", "明天"], "英", false)?,
            "4g" => host(&f, &["meeting at 3"], "中", true)?,
            _ => {
                eprintln!("不認得的 frame：{id}");
                std::process::exit(2);
            }
        };
        write_png(out, &scene)
            .map_err(|e| windows_core::Error::new(windows_core::HRESULT(-1), e.to_string()))?;
        println!("{out}");
        Ok(())
    }

    fn text(
        f: &Factories,
        target: &ID2D1RenderTarget,
        layout: &IDWriteTextLayout,
        at: (f32, f32),
        color: Color,
    ) -> Result<()> {
        // SAFETY: 在 BeginDraw 與 EndDraw 之間。
        unsafe {
            let brush = target.CreateSolidColorBrush(&canvas::color(color), None)?;
            target.DrawTextLayout(
                Vector2 { x: at.0, y: at.1 },
                layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        let _ = f;
        Ok(())
    }

    fn fill(target: &ID2D1RenderTarget, r: D2D_RECT_F, radius: f32, color: Color) -> Result<()> {
        // SAFETY: 在 BeginDraw 與 EndDraw 之間。
        unsafe {
            let brush = target.CreateSolidColorBrush(&canvas::color(color), None)?;
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        Ok(())
    }

    /// mockup 4a–4e：300 × 88 的背景板，上面 20 是桌面，接著 48 高的工作列。
    fn taskbar(f: &Factories, look: Look, dark: bool) -> Result<Canvas> {
        let t = theme(dark);
        let (w, h) = (300.0 * S, 88.0 * S);
        let mut scene = Canvas::new(f, w as i32, h as i32)?;
        let target = scene.target();
        let ui = f.format(
            &[w!("Segoe UI Variable Text"), w!("Segoe UI")],
            12.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let icons = f.format(
            &[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")],
            16.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let top = 20.0 * S;
        let bar_h = 48.0 * S;
        let mid = top + bar_h / 2.0;
        // 由右往左排：時鐘、指示器、系統匣（flex-end、間距 4、左右內距 10）。
        let clock = [f.layout("下午 3:24", &ui)?, f.layout("2026/12/19", &ui)?];
        let clock_w = clock
            .iter()
            .map(|l| canvas::metrics(l).width)
            .fold(0.0, f32::max);
        let right = w - 10.0 * S;
        let clock_x = right - 6.0 * S - clock_w;
        let ind_right = clock_x - 8.0 * S - 4.0 * S;
        let ind_left = ind_right - 32.0 * S;
        let tray = f.layout("\u{E701}\u{E767}", &icons)?;
        let tray_m = canvas::metrics(&tray);
        let tray_x = ind_left - 4.0 * S - 8.0 * S - tray_m.width;
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間。
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&canvas::color(t.desk)));
        }
        fill(
            &target,
            D2D_RECT_F {
                left: 0.0,
                top,
                right: w,
                bottom: top + bar_h,
            },
            0.0,
            t.tb_stroke,
        )?;
        fill(
            &target,
            D2D_RECT_F {
                left: 0.0,
                top: top + S,
                right: w,
                bottom: top + bar_h,
            },
            0.0,
            t.tb_bg,
        )?;
        let tb_text = Color {
            a: 0.9,
            ..t.tb_text
        };
        text(
            f,
            &target,
            &tray,
            (tray_x, mid - tray_m.height / 2.0),
            tb_text,
        )?;
        let line = 12.0 * S * 1.35;
        for (i, l) in clock.iter().enumerate() {
            let m = canvas::metrics(l);
            let y = mid - line + i as f32 * line + (line - m.height) / 2.0;
            text(f, &target, l, (clock_x + clock_w - m.width, y), t.tb_text)?;
        }
        // SAFETY: 同上。
        unsafe { target.EndDraw(None, None)? };
        // 指示器：真的圖示，100% 時是 16 像素的小圖示，置中在 32 寬的按鈕裡。
        let size = (16.0 * S) as i32;
        let artwork = indicator::artwork_of(&Icons::default());
        let icon = indicator::render(f, look, &artwork, size, dark)?;
        let x = (ind_left + (32.0 * S - size as f32) / 2.0).round() as i32;
        let y = (mid - size as f32 / 2.0).round() as i32;
        blend(&mut scene, &icon, x, y);
        Ok(scene)
    }

    /// mockup 4f、4g：420 × 130 的背景板，一塊宿主（上內距 44）裡有組字區與游標，
    /// 小膠囊依真的擺放規則放在旁邊。
    fn host(f: &Factories, segments: &[&str], pill_text: &str, dark: bool) -> Result<Canvas> {
        let t = theme(dark);
        let (w, h) = (420.0 * S, 130.0 * S);
        let mut scene = Canvas::new(f, w as i32, h as i32)?;
        let target = scene.target();
        let cjk = f.format(
            &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
            18.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let pad = 20.0 * S;
        let line_top = pad + 44.0 * S;
        let line_h = 18.0 * 1.9 * S;
        let mut x = pad + 16.0 * S;
        let start = x;
        let mut glyph = (0.0, 0.0);
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間。
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&canvas::color(t.desk)));
        }
        fill(
            &target,
            D2D_RECT_F {
                left: pad,
                top: pad,
                right: w - pad,
                bottom: h + 10.0 * S,
            },
            4.0 * S,
            t.host_bg,
        )?;
        let composing = segments.len() > 1;
        for seg in segments {
            let l = f.layout(seg, &cjk)?;
            let m = canvas::metrics(&l);
            let y = line_top + (line_h - m.height) / 2.0;
            glyph = (y, y + m.height);
            text(f, &target, &l, (x, y), t.host_text)?;
            if composing {
                // 細虛線底線（自動段落），段與段之間不留空（D8）。
                let base = y + m.baseline + 5.0 * S;
                let mut dot = x;
                while dot < x + m.width {
                    fill(
                        &target,
                        D2D_RECT_F {
                            left: dot,
                            top: base,
                            right: dot + S,
                            bottom: base + S,
                        },
                        0.0,
                        t.host_text,
                    )?;
                    dot += 2.0 * S;
                }
            }
            x += m.width;
        }
        // 游標：1 寬、1.1em 高。
        let caret_h = 18.0 * 1.1 * S;
        let caret_top = (glyph.0 + glyph.1) / 2.0 - caret_h / 2.0;
        fill(
            &target,
            D2D_RECT_F {
                left: x + S,
                top: caret_top,
                right: x + 2.0 * S,
                bottom: caret_top + caret_h,
            },
            0.0,
            t.host_text,
        )?;
        // SAFETY: 同上。
        unsafe { target.EndDraw(None, None)? };
        // 有組字區時膠囊靠著整個組字區，沒有時靠著游標（同 service 的規則）。
        let anchor = Bounds {
            left: start as i32,
            top: glyph.0 as i32,
            right: (x + 2.0 * S) as i32,
            bottom: glyph.1 as i32,
        };
        let work = Bounds {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let palette = if dark {
            Palette::dark(None)
        } else {
            Palette::light(None)
        };
        let capsule = pill::render(f, pill_text, None, palette, S)?;
        let (px, py) = pill::place((capsule.width, capsule.height), S, anchor, work);
        blend(&mut scene, &capsule, px, py);
        Ok(scene)
    }

    /// 把預乘 alpha 的 `top` 疊在 `base` 的 (x, y)。
    fn blend(base: &mut Canvas, top: &Canvas, x: i32, y: i32) {
        let (bw, bh) = (base.width, base.height);
        let src = top.pixels().to_vec();
        let dst = base.pixels_mut();
        for ty in 0..top.height {
            for tx in 0..top.width {
                let (dx, dy) = (x + tx, y + ty);
                if dx < 0 || dy < 0 || dx >= bw || dy >= bh {
                    continue;
                }
                let s = ((ty * top.width + tx) * 4) as usize;
                let d = ((dy * bw + dx) * 4) as usize;
                let a = u32::from(src[s + 3]);
                for c in 0..4 {
                    dst[d + c] = (u32::from(src[s + c]) + u32::from(dst[d + c]) * (255 - a) / 255)
                        .min(255) as u8;
                }
            }
        }
    }

    /// 存成 PNG（不壓縮的 deflate；背景不透明，直接把 BGRA 換成 RGBA）。
    fn write_png(path: &str, canvas: &Canvas) -> std::io::Result<()> {
        let (w, h) = (canvas.width as u32, canvas.height as u32);
        let mut raw = Vec::with_capacity(((w * 4 + 1) * h) as usize);
        for row in canvas.pixels().chunks_exact((w * 4) as usize) {
            raw.push(0);
            for px in row.chunks_exact(4) {
                raw.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        let mut z = vec![0x78, 0x01];
        let mut chunks = raw.chunks(65_535).peekable();
        while let Some(block) = chunks.next() {
            z.push(u8::from(chunks.peek().is_none()));
            let len = block.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &raw {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        for (kind, data) in [(b"IHDR", &ihdr), (b"IDAT", &z), (b"IEND", &Vec::new())] {
            png.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            png.extend_from_slice(&body);
            png.extend_from_slice(&crc32(&body).to_be_bytes());
        }
        std::fs::write(path, png)
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
}
