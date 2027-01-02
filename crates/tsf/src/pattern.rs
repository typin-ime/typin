//! 向量圖的畫筆，以及候選窗的背景圖案與邊框（`docs/design/mockups/2026-12-customize.html`）。座標都是 DIP，
//! 縮放與位置放在變換矩陣裡。圖案是 mockup 的 SVG 路徑，數字直接對得起來。

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_BEZIER_SEGMENT,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID, D2D1_ELLIPSE,
    D2D1_LINE_JOIN_ROUND, D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, ID2D1Factory,
    ID2D1GeometrySink, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_core::Result;
use windows_numerics::{Matrix3x2, Vector2};

use crate::canvas;
use crate::look::{Art, Night, Sea, Tung};
use crate::picture::Picture;
use crate::theme::Color;

/// 齒孔的半徑與間距。
const HOLE: f32 = 2.5;
const HOLE_GAP: f32 = 8.4;

const PETAL: &str =
    "M0-1C-2-4-5.6-7.5-4.3-11.3-3.5-13.6-1.3-13.3 0-12 1.3-13.3 3.5-13.6 4.3-11.3 5.6-7.5 2-4 0-1Z";
const VEINS: &str = "M0-2V-6.5M-.9-2.2-1.9-5M.9-2.2 1.9-5";
const LEAF: &str = "M0 0C-9-5-12-15-7-21-4-24-1-26 0-31 1-26 4-24 7-21 12-15 9-5 0 0Z";
const LEAF_VEINS: &str = "M0-1V-26M0-8-5.5-15M0-8 5.5-15";
const CURL: &str =
    "M22 20C22 10 17 4 11 4 6 4 3.5 7.5 4.5 11 5.5 14.5 10.5 14.5 11 11 11.2 9.3 9.8 8.4 8.7 9";
const BARS: &str = "M0-1V41M22 14l4.5 6-4.5 6-4.5-6zM0 20h17.5M26.5 20H44";
/// 鐵窗花一格的大小，與第一格從哪裡開始。
const TILE: (f32, f32) = (44.0, 40.0);
const TILE_START: f32 = -2.0;

/// 橫式與直式各有一張構圖，窗比較大時跟著放大、填滿。
const WIDE: (f32, f32) = (530.0, 40.0);
const TALL: (f32, f32) = (78.0, 330.0);

/// 在一個目標上畫向量圖。
pub struct Pen<'a> {
    pub factory: &'a ID2D1Factory,
    pub target: &'a ID2D1RenderTarget,
    /// DIP 到像素。
    pub base: Matrix3x2,
    round: ID2D1StrokeStyle,
}

impl<'a> Pen<'a> {
    pub fn new(
        factory: &'a ID2D1Factory,
        target: &'a ID2D1RenderTarget,
        base: Matrix3x2,
    ) -> Result<Self> {
        let round = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        Ok(Self {
            factory,
            target,
            base,
            // SAFETY: 結構有效，沒有虛線。
            round: unsafe { factory.CreateStrokeStyle(&round, None)? },
        })
    }

    pub(crate) fn place(&self, at: Matrix3x2) {
        // SAFETY: 目標有效。
        unsafe { self.target.SetTransform(&(at * self.base)) };
    }

    pub(crate) fn fill(&self, shape: &ID2D1PathGeometry, color: Color) -> Result<()> {
        // SAFETY: 資源屬於同一個目標與工廠。
        unsafe {
            let brush = self
                .target
                .CreateSolidColorBrush(&canvas::color(color), None)?;
            self.target.FillGeometry(shape, &brush, None);
        }
        Ok(())
    }

    pub(crate) fn stroke(&self, shape: &ID2D1PathGeometry, color: Color, width: f32) -> Result<()> {
        // SAFETY: 同上。
        unsafe {
            let brush = self
                .target
                .CreateSolidColorBrush(&canvas::color(color), None)?;
            self.target.DrawGeometry(shape, &brush, width, &self.round);
        }
        Ok(())
    }

    fn circle(&self, x: f32, y: f32, r: f32, color: Color) -> Result<()> {
        self.ellipse((x, y), (r, r), color)
    }

    pub(crate) fn ellipse(
        &self,
        (x, y): (f32, f32),
        (rx, ry): (f32, f32),
        color: Color,
    ) -> Result<()> {
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { x, y },
            radiusX: rx,
            radiusY: ry,
        };
        // SAFETY: 同上。
        unsafe {
            let brush = self
                .target
                .CreateSolidColorBrush(&canvas::color(color), None)?;
            self.target.FillEllipse(&ellipse, &brush);
        }
        Ok(())
    }

    pub(crate) fn shape(&self, path: &str) -> Result<ID2D1PathGeometry> {
        parse(self.factory, path)
    }

    /// 沿著 `rect`（DIP）畫圓角框，線的中心在邊上。
    pub fn frame(&self, rect: D2D_RECT_F, radius: f32, color: Color, width: f32) -> Result<()> {
        self.place(Matrix3x2::identity());
        // SAFETY: 同上。
        unsafe {
            let brush = self
                .target
                .CreateSolidColorBrush(&canvas::color(color), None)?;
            let rounded = rounded(rect, radius);
            self.target
                .DrawRoundedRectangle(&rounded, &brush, width, None);
        }
        Ok(())
    }

    pub fn fill_rounded(&self, rect: D2D_RECT_F, radius: f32, color: Color) -> Result<()> {
        self.place(Matrix3x2::identity());
        // SAFETY: 同上。
        unsafe {
            let brush = self
                .target
                .CreateSolidColorBrush(&canvas::color(color), None)?;
            self.target
                .FillRoundedRectangle(&rounded(rect, radius), &brush);
        }
        Ok(())
    }

    /// 郵票的紙，四邊是齒孔。
    pub fn stamp(&self, (w, h): (f32, f32), paper: Color, line: Color) -> Result<()> {
        self.place(Matrix3x2::identity());
        let shape = perforated(self.factory, w, h)?;
        self.fill(&shape, paper)?;
        self.stroke(&shape, line.with_alpha(line.a * 0.5), 0.75)
    }

    /// 雙線裡面那條，四個角往內凹。
    pub fn notched(&self, size: (f32, f32), color: Color) -> Result<()> {
        self.place(Matrix3x2::identity());
        let shape = notched(self.factory, size, 5.5, 5.0)?;
        self.stroke(&shape, color, 1.0)
    }

    /// 把圖案填滿 `size`（DIP）的窗。`tall`：用直式的構圖。
    pub fn art(&self, art: &Art, (w, h): (f32, f32), tall: bool) -> Result<()> {
        // 橫式靠右置中，直式靠下置中，構圖的重點在那裡。
        let (view, align) = if tall {
            (TALL, (0.5, 1.0))
        } else {
            (WIDE, (1.0, 0.5))
        };
        let k = (w / view.0).max(h / view.1);
        let fit = Matrix3x2::scale(k, k)
            * Matrix3x2::translation((w - view.0 * k) * align.0, (h - view.1 * k) * align.1);
        match art {
            Art::None => Ok(()),
            Art::Tung(colors) => self.tung(colors, fit, tall),
            Art::Sea(colors) => self.sea(colors, fit, tall),
            Art::Night(colors) => self.night(colors, fit, tall),
            Art::Grille(color) => self.grille(*color, (w, h)),
            Art::Picture(picture) => self.picture(picture, (w, h)),
        }
    }

    fn tung(&self, c: &Tung, fit: Matrix3x2, tall: bool) -> Result<()> {
        // （x, y, 大小, 角度）
        type Spots = &'static [(f32, f32, f32, f32)];
        let (leaves, flowers, falling): (Spots, Spots, Spots) = if tall {
            (
                &[(12.0, 322.0, 1.3, -20.0), (80.0, 262.0, 1.2, -70.0)],
                &[
                    (70.0, 314.0, 1.9, 10.0),
                    (5.0, 284.0, 1.4, 40.0),
                    (74.0, 254.0, 1.2, -12.0),
                ],
                &[
                    (20.0, 226.0, 0.9, 70.0),
                    (58.0, 192.0, 0.75, -35.0),
                    (24.0, 140.0, 0.65, 110.0),
                ],
            )
        } else {
            (
                &[
                    (470.0, 48.0, 1.1, -38.0),
                    (520.0, -6.0, 1.0, -150.0),
                    (404.0, -4.0, 0.8, 165.0),
                ],
                &[
                    (521.0, 38.0, 1.45, 10.0),
                    (474.0, 1.0, 1.25, 40.0),
                    (426.0, 40.0, 1.05, -12.0),
                ],
                &[
                    (368.0, 16.0, 0.75, 70.0),
                    (318.0, 35.0, 0.65, -35.0),
                    (247.0, 8.0, 0.55, 110.0),
                ],
            )
        };
        let at = |&(x, y, k, angle): &(f32, f32, f32, f32)| {
            Matrix3x2::rotation(angle) * Matrix3x2::scale(k, k) * Matrix3x2::translation(x, y) * fit
        };
        let (leaf, leaf_veins) = (self.shape(LEAF)?, self.shape(LEAF_VEINS)?);
        for spot in leaves {
            self.place(at(spot));
            self.fill(&leaf, c.leaf)?;
            self.stroke(&leaf_veins, c.leaf_vein, 0.7)?;
        }
        let (petal, veins) = (self.shape(PETAL)?, self.shape(VEINS)?);
        for spot in flowers {
            for i in 0..5 {
                self.place(Matrix3x2::rotation(i as f32 * 72.0) * at(spot));
                self.fill(&petal, c.petal)?;
                self.stroke(&veins, c.vein, 0.55)?;
            }
            self.place(at(spot));
            self.circle(0.0, 0.0, 1.5, c.heart)?;
        }
        for spot in falling {
            self.place(at(spot));
            self.fill(&petal, c.petal)?;
        }
        Ok(())
    }

    fn sea(&self, c: &Sea, fit: Matrix3x2, tall: bool) -> Result<()> {
        let waves = if tall {
            [
                "M-5 226C12 218 26 219 40 228S66 236 85 224V340H-5Z",
                "M-5 262C10 270 24 270 38 261S66 250 85 258V340H-5Z",
                "M-5 298C14 289 28 291 42 299S68 304 85 295V340H-5Z",
            ]
        } else {
            [
                "M-5 34C60 34 95 27 150 29S250 35 300 27 385 11 430 14 500 21 540 10V45H-5Z",
                "M-5 39C70 37 120 34 190 36S310 34 356 27 420 20 462 25 515 28 540 20V45H-5Z",
                "M200 42C280 40 330 36 384 34S470 33 540 30V45H200Z",
            ]
        };
        self.place(fit);
        for (wave, color) in waves.into_iter().zip(c.waves) {
            let wave = self.shape(wave)?;
            self.fill(&wave, color)?;
            self.stroke(&wave, c.foam, 1.1)?;
        }
        Ok(())
    }

    fn night(&self, c: &Night, fit: Matrix3x2, tall: bool) -> Result<()> {
        let (stars, moon, hills): (&[(f32, f32)], _, _) = if tall {
            (
                &[
                    (14.0, 40.0),
                    (62.0, 78.0),
                    (30.0, 112.0),
                    (66.0, 150.0),
                    (12.0, 182.0),
                ],
                (53.0, 222.0, 15.0),
                [
                    "M-2 262 14 246 26 254 44 236 58 250 80 238V332H-2Z",
                    "M-2 288 20 274 36 284 56 266 80 280V332H-2Z",
                ],
            )
        } else {
            (
                &[
                    (116.0, 4.0),
                    (166.0, 5.0),
                    (262.0, 4.0),
                    (359.0, 5.0),
                    (408.0, 4.0),
                ],
                (478.0, 15.0, 11.0),
                [
                    "M210 42 262 33 290 36 338 24 362 29 398 18 424 27 452 21 492 30 520 22 540 26V42Z",
                    "M130 42 214 37 260 39 318 31 352 36 404 28 448 36 496 29 540 35V42Z",
                ],
            )
        };
        self.place(fit);
        for &(x, y) in stars {
            self.circle(x, y, 0.9, c.star)?;
        }
        self.circle(moon.0, moon.1, moon.2, c.moon)?;
        for (hill, color) in hills.into_iter().zip(c.hills) {
            self.fill(&self.shape(hill)?, color)?;
        }
        Ok(())
    }

    fn grille(&self, color: Color, (w, h): (f32, f32)) -> Result<()> {
        let (curl, bars) = (self.shape(CURL)?, self.shape(BARS)?);
        let flip = |x: f32, y: f32| {
            let shift = |on: f32, size: f32| if on < 0.0 { size } else { 0.0 };
            Matrix3x2::scale(x, y) * Matrix3x2::translation(shift(x, TILE.0), shift(y, TILE.1))
        };
        let corners = [
            flip(1.0, 1.0),
            flip(-1.0, 1.0),
            flip(1.0, -1.0),
            flip(-1.0, -1.0),
        ];
        let mut top = 0.0;
        while top < h {
            let mut left = TILE_START;
            while left < w {
                let tile = Matrix3x2::translation(left, top);
                for corner in corners {
                    self.place(corner * tile);
                    self.stroke(&curl, color, 1.5)?;
                }
                self.place(tile);
                self.stroke(&bars, color, 1.5)?;
                left += TILE.0;
            }
            top += TILE.1;
        }
        Ok(())
    }

    /// 圖片置中、填滿，超出的部分裁掉。
    fn picture(&self, picture: &Picture, (w, h): (f32, f32)) -> Result<()> {
        let (pw, ph) = (picture.width as f32, picture.height as f32);
        let k = (w / pw).max(h / ph);
        let (sw, sh) = (w / k, h / k);
        let (sx, sy) = ((pw - sw) / 2.0, (ph - sh) / 2.0);
        // 只把看得到的那幾列交給 Direct2D，不必每次複製整張。
        let top = (sy.floor().max(0.0) as u32).min(picture.height - 1);
        let bottom = ((sy + sh).ceil() as u32).clamp(top + 1, picture.height);
        let pitch = picture.width * 4;
        let rows = &picture.pixels[(top * pitch) as usize..(bottom * pitch) as usize];
        let size = D2D_SIZE_U {
            width: picture.width,
            height: bottom - top,
        };
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        self.place(Matrix3x2::identity());
        // SAFETY: `rows` 有 `size.height` 列，每列 `pitch` 位元組，呼叫時就複製走。
        unsafe {
            let bitmap =
                self.target
                    .CreateBitmap(size, Some(rows.as_ptr().cast()), pitch, &properties)?;
            self.target.DrawBitmap(
                &bitmap,
                Some(&D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w,
                    bottom: h,
                }),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&D2D_RECT_F {
                    left: sx,
                    top: sy - top as f32,
                    right: sx + sw,
                    bottom: sy + sh - top as f32,
                }),
            );
        }
        Ok(())
    }
}

pub fn rounded(rect: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

/// 畫一條路徑；`draw` 裡加線段，開始與結束由它自己處理。
fn path(
    factory: &ID2D1Factory,
    draw: impl FnOnce(&ID2D1GeometrySink),
) -> Result<ID2D1PathGeometry> {
    // SAFETY: 剛建立的路徑，只開一次。
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        draw(&sink);
        sink.Close()?;
        Ok(path)
    }
}

/// 四邊打了齒孔的紙：孔是往內凹的半圓。
fn perforated(factory: &ID2D1Factory, w: f32, h: f32) -> Result<ID2D1PathGeometry> {
    const EDGE: f32 = 0.5;
    let (across, down) = (w - 2.0 * EDGE, h - 2.0 * EDGE);
    path(factory, |sink| {
        let side = |length: f32, at: &dyn Fn(f32) -> Vector2| {
            let count = (length / HOLE_GAP).round().max(1.0);
            let gap = length / count;
            for i in 1..count as u32 {
                let middle = i as f32 * gap;
                // SAFETY: 在 BeginFigure 與 EndFigure 之間。
                unsafe {
                    sink.AddLine(at(middle - HOLE));
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: at(middle + HOLE),
                        size: D2D_SIZE_F {
                            width: HOLE,
                            height: HOLE,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                }
            }
            // SAFETY: 同上。
            unsafe { sink.AddLine(at(length)) };
        };
        // SAFETY: 一個封閉的圖形。
        unsafe { sink.BeginFigure(point(EDGE, EDGE), D2D1_FIGURE_BEGIN_FILLED) };
        side(across, &|t| point(EDGE + t, EDGE));
        side(down, &|t| point(w - EDGE, EDGE + t));
        side(across, &|t| point(w - EDGE - t, h - EDGE));
        side(down, &|t| point(EDGE, h - EDGE - t));
        // SAFETY: 同上。
        unsafe { sink.EndFigure(D2D1_FIGURE_END_CLOSED) };
    })
}

/// 四角往內凹的框，離外緣 `inset`，凹角半徑 `r`。
fn notched(
    factory: &ID2D1Factory,
    (w, h): (f32, f32),
    inset: f32,
    r: f32,
) -> Result<ID2D1PathGeometry> {
    let (left, top, right, bottom) = (inset, inset, w - inset, h - inset);
    path(factory, |sink| {
        let line = |x, y| {
            // SAFETY: 在 BeginFigure 與 EndFigure 之間。
            unsafe { sink.AddLine(point(x, y)) }
        };
        let corner = |x, y| {
            let arc = D2D1_ARC_SEGMENT {
                point: point(x, y),
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            };
            // SAFETY: 同上。
            unsafe { sink.AddArc(&arc) }
        };
        // SAFETY: 一個封閉的圖形。
        unsafe { sink.BeginFigure(point(left + r, top), D2D1_FIGURE_BEGIN_FILLED) };
        line(right - r, top);
        corner(right, top + r);
        line(right, bottom - r);
        corner(right - r, bottom);
        line(left + r, bottom);
        corner(left, bottom - r);
        line(left, top + r);
        corner(left + r, top);
        // SAFETY: 同上。
        unsafe { sink.EndFigure(D2D1_FIGURE_END_CLOSED) };
    })
}

/// 讀 SVG 的路徑。只給程式裡的常數用，所以只認得用到的指令（`M L H V C S Q Z`），
/// 看不懂的地方就停。
fn parse(factory: &ID2D1Factory, text: &str) -> Result<ID2D1PathGeometry> {
    path(factory, |sink| {
        let mut numbers = Numbers(text);
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let mut start = (0.0, 0.0);
        // 上一段曲線的第二個控制點，`S` 用它的對稱點。
        let mut control = None;
        let mut open = false;
        let mut command = 'M';
        loop {
            if let Some(next) = numbers.command() {
                command = next;
            } else if numbers.0.is_empty() {
                break;
            }
            let relative = command.is_ascii_lowercase();
            let (ox, oy) = if relative { (x, y) } else { (0.0, 0.0) };
            let mut pair = || Some((ox + numbers.next()?, oy + numbers.next()?));
            let mut curve = None;
            // SAFETY: `open` 記著圖形有沒有開始；每個圖形都會結束。
            unsafe {
                match command.to_ascii_uppercase() {
                    'M' => {
                        let Some(to) = pair() else { break };
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        (x, y) = to;
                        start = to;
                        sink.BeginFigure(point(x, y), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                        // 後面沒有指令的數字是直線。
                        command = if relative { 'l' } else { 'L' };
                    }
                    'L' => {
                        let Some(to) = pair() else { break };
                        (x, y) = to;
                        sink.AddLine(point(x, y));
                    }
                    'H' => {
                        let Some(to) = numbers.next() else { break };
                        x = ox + to;
                        sink.AddLine(point(x, y));
                    }
                    'V' => {
                        let Some(to) = numbers.next() else { break };
                        y = oy + to;
                        sink.AddLine(point(x, y));
                    }
                    'C' | 'S' => {
                        let first = if command.eq_ignore_ascii_case(&'C') {
                            pair()
                        } else {
                            let (cx, cy) = control.unwrap_or((x, y));
                            Some((2.0 * x - cx, 2.0 * y - cy))
                        };
                        let (Some(a), Some(b), Some(to)) = (first, pair(), pair()) else {
                            break;
                        };
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: point(a.0, a.1),
                            point2: point(b.0, b.1),
                            point3: point(to.0, to.1),
                        });
                        (x, y) = to;
                        curve = Some(b);
                    }
                    'Q' => {
                        let (Some(a), Some(to)) = (pair(), pair()) else {
                            break;
                        };
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: point(a.0, a.1),
                            point2: point(to.0, to.1),
                        });
                        (x, y) = to;
                    }
                    'Z' => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            open = false;
                        }
                        (x, y) = start;
                    }
                    _ => break,
                }
            }
            control = curve;
        }
        if open {
            // SAFETY: 同上。
            unsafe { sink.EndFigure(D2D1_FIGURE_END_OPEN) };
        }
    })
}

/// SVG 路徑裡的數字：負號與第二個小數點也是分隔。
struct Numbers<'a>(&'a str);

impl Numbers<'_> {
    fn skip(&mut self) {
        self.0 = self.0.trim_start_matches([' ', ',']);
    }

    fn command(&mut self) -> Option<char> {
        self.skip();
        let c = self.0.chars().next().filter(char::is_ascii_alphabetic)?;
        self.0 = &self.0[1..];
        Some(c)
    }

    fn next(&mut self) -> Option<f32> {
        self.skip();
        let mut dot = false;
        let end = self.0.char_indices().find(|&(i, c)| match c {
            '-' => i > 0,
            '.' => std::mem::replace(&mut dot, true),
            _ => !c.is_ascii_digit(),
        });
        let (number, rest) = self.0.split_at(end.map_or(self.0.len(), |(i, _)| i));
        self.0 = rest;
        number.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_split_like_in_svg() {
        let mut n = Numbers("-.9-2.2 1.9,-5.5.25h");
        let all: Vec<f32> = std::iter::from_fn(|| n.next()).collect();
        assert_eq!(all, [-0.9, -2.2, 1.9, -5.5, 0.25]);
        assert_eq!(n.command(), Some('h'));
    }

    #[test]
    fn every_drawing_is_read_to_the_end() {
        let factories = canvas::Factories::new().unwrap();
        for (text, figures) in [
            (PETAL, 1),
            (VEINS, 3),
            (LEAF, 1),
            (LEAF_VEINS, 3),
            (CURL, 1),
            (BARS, 4),
        ] {
            let shape = parse(&factories.d2d, text).unwrap();
            // SAFETY: 路徑已經關閉。
            assert_eq!(
                unsafe { shape.GetFigureCount() }.unwrap(),
                figures,
                "{text}"
            );
        }
    }
}
