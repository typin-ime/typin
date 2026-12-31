//! 把使用者選的外觀（[`Look`]）換成畫得出來的顏色。
//!
//! 使用者只選背景，字、數字、選取與邊框都由背景推出來（D51）：字與數字對底色至少 4.5:1，
//! 選取的樣子至少 3:1。內建圖案的顏色是 `docs/design/mockups/2026-12-customize.html` 裡調好的。

use std::rc::Rc;

use ime_options::look::{Background, Border, Look, Pattern, Selection};

use crate::picture::Picture;
use crate::theme::{Color, Palette, contrast};

/// 選取直條旁的淡底有多濃。
const TINT: f32 = 0.09;
/// 數字要多一點餘裕，顏色取整數之後才不會掉到 4.5 以下。
const NUMBER_CONTRAST: f32 = 4.6;

/// 候選窗除了文字以外的樣子。
#[derive(Debug, Clone)]
pub struct Skin {
    pub palette: Palette,
    pub border: Border,
    pub selection: Selection,
    /// 雙線裡面那條細線。
    pub inner_line: Color,
    /// 郵票外圍的紙邊。
    pub paper: Color,
    /// 稿紙的格線。
    pub grid: Option<Color>,
    pub art: Art,
    /// 圖案有多不透明，0–1。
    pub art_opacity: f32,
}

#[derive(Debug, Clone)]
pub enum Art {
    None,
    Tung(Tung),
    Sea(Sea),
    Night(Night),
    /// 鐵窗花的線條。
    Grille(Color),
    Picture(Rc<Picture>),
}

#[derive(Debug, Clone, Copy)]
pub struct Tung {
    pub petal: Color,
    pub vein: Color,
    pub heart: Color,
    pub leaf: Color,
    pub leaf_vein: Color,
}

#[derive(Debug, Clone, Copy)]
pub struct Sea {
    pub foam: Color,
    /// 由遠到近。
    pub waves: [Color; 3],
}

#[derive(Debug, Clone, Copy)]
pub struct Night {
    pub moon: Color,
    pub star: Color,
    pub hills: [Color; 2],
}

/// 一組互相配好的顏色。
#[derive(Debug, Clone, Copy)]
struct Theme {
    surface: Color,
    text: Color,
    number: Color,
    /// 選取的顏色，與疊在它上面的字。
    accent: Color,
    on_accent: Color,
    /// 選取直條旁的淡底。
    tint: Color,
    line: Color,
    /// 沒有就和 `line` 相同。
    inner_line: Option<Color>,
}

impl Skin {
    /// `system` 是跟著系統的顏色：沒有自訂時用它，也由它決定要深色版還是淺色版。
    /// 讀不到匯入的圖片時 `picture` 是 `None`，改用系統的底色。
    pub fn new(look: &Look, system: Palette, picture: Option<Rc<Picture>>) -> Self {
        let text_only;
        let look = if system.high_contrast {
            text_only = look.text_only();
            &text_only
        } else {
            look
        };
        let dark = system.is_dark();
        let plain_line = if dark { 0x8f8f8f } else { 0x5c5c5c };
        let system_theme = Theme {
            surface: system.surface,
            text: system.text,
            number: system.text_secondary,
            accent: system.accent,
            on_accent: readable_on(system.accent),
            tint: system.selected_fill,
            line: match look.border {
                Border::Thin => system.stroke,
                _ => Color::rgb(plain_line),
            },
            inner_line: None,
        };
        let (theme, grid, art) = match &look.background {
            Background::System => (system_theme, None, Art::None),
            Background::Color(rgb) => {
                let surface = shade(Color::rgb(*rgb), dark);
                (Theme::on_color(surface, dark), None, Art::None)
            }
            Background::Pattern(pattern) => pattern_theme(*pattern, look.line, dark),
            Background::Picture(_) => match picture {
                Some(picture) => (Theme::on_picture(&picture), None, Art::Picture(picture)),
                None => (system_theme, None, Art::None),
            },
        };
        let keep = 1.0 - f32::from(look.fade) / 100.0;
        Self {
            palette: theme.palette(look, system),
            border: look.border,
            selection: look.selection,
            inner_line: theme.inner_line.unwrap_or(theme.line),
            paper: if dark {
                theme.surface.mix(theme.text, 0.18)
            } else {
                Color::rgb(0xfffefa)
            },
            grid: grid.map(|grid| theme.surface.mix(grid, keep)),
            art,
            art_opacity: keep,
        }
    }
}

impl Theme {
    /// 由底色推出其他顏色。
    fn on(surface: Color) -> Self {
        let Oklch { c, h, .. } = Oklch::from(surface);
        let muted = c.min(0.09);
        let (black, white) = (Color::rgb(0), Color::rgb(0xffffff));
        let on_light = contrast(surface, black) > contrast(surface, white);
        let mut text = if on_light {
            Oklch::new(0.25, muted.min(0.035), h).color()
        } else {
            Oklch::new(0.97, muted.min(0.015), h).color()
        };
        if contrast(text, surface) < 7.0 {
            text = if on_light { black } else { white };
        }
        let mut number = text;
        for step in (0..=21).rev() {
            number = text.mix(surface, step as f32 * 0.02).rounded();
            if contrast(number, surface) >= NUMBER_CONTRAST {
                break;
            }
        }
        // 不深不淺的底色上，淡底往字的顏色靠就會看不清楚字，要往反方向。
        let mut tint = text.with_alpha(TINT);
        if contrast(text, tint.over(surface)) < NUMBER_CONTRAST {
            tint = if on_light { white } else { black }.with_alpha(TINT);
        }
        // 選取的顏色和底色同一個色相，淺底用深的、深底用亮的；在淡底上也要看得出來。
        let tinted = tint.over(surface);
        let strong = if c < 0.02 {
            0.025
        } else {
            (c * 1.6).clamp(0.05, 0.1)
        };
        let (mut l, chroma, step) = if on_light {
            (0.45, strong, -0.02)
        } else {
            (0.88, strong * 0.7, 0.02)
        };
        let mut accent = Oklch::new(l, chroma, h).color();
        while contrast(accent, surface).min(contrast(accent, tinted)) < 3.0 && l > 0.12 && l < 0.99
        {
            l += step;
            accent = Oklch::new(l, chroma, h).color();
        }
        Self {
            surface,
            text,
            number,
            accent,
            on_accent: readable_on(accent),
            tint,
            line: surface.mix(text, 0.16),
            inner_line: None,
        }
    }

    /// 素色背景。`dark` 是系統現在是不是深色。
    fn on_color(surface: Color, dark: bool) -> Self {
        let theme = Self::on(surface);
        let black = Color::rgb(0);
        // 淺色模式裡的深色窗：外框更深，雙線的內線反而要亮，才看得到。
        let light_text = theme.text.luminance() > surface.luminance();
        let (line, inner_line) = match (light_text, dark) {
            (true, true) => (surface.mix(theme.text, 0.45), true),
            (true, false) => (surface.mix(black, 0.45), true),
            (false, _) => (theme.accent.mix(black, 0.15), false),
        };
        Self {
            line,
            inner_line: inner_line.then(|| surface.mix(theme.text, 0.55)),
            ..theme
        }
    }

    fn on_picture(picture: &Picture) -> Self {
        let hex = |dark, light| Color::rgb(if picture.dark { dark } else { light });
        Self {
            surface: hex(0x262626, 0xf4f4f4),
            text: hex(0xffffff, 0x1b1b1b),
            number: PICTURE_NUMBER[usize::from(picture.dark)],
            accent: hex(0xffffff, 0x1b1b1b),
            on_accent: hex(0x1b1b1b, 0xffffff),
            tint: hex(0xffffff, 0x1b1b1b).with_alpha(TINT),
            line: hex(0x8f8f8f, 0x4a4a4a),
            inner_line: None,
        }
    }

    fn palette(self, look: &Look, system: Palette) -> Palette {
        if system.high_contrast {
            return system;
        }
        let clear = Color {
            a: 0.0,
            ..self.surface
        };
        let (selected_fill, selected_text) = match look.selection {
            Selection::Bar => (self.tint, self.text),
            Selection::Fill => (self.accent, self.on_accent),
            Selection::Underline | Selection::Outline => (clear, self.text),
        };
        let own = look.background != Background::System;
        Palette {
            surface: self.surface,
            stroke: self.line,
            text: self.text,
            text_secondary: self.number,
            text_disabled: self.number.with_alpha(0.30),
            accent: self.accent,
            selected_fill,
            selected_text,
            band: match own {
                true => self
                    .text
                    .with_alpha(if system.is_dark() { 0.045 } else { 0.035 }),
                false => system.band,
            },
            border: border_width(look.border),
            high_contrast: false,
        }
    }
}

/// 圖片上的數字顏色：淺色的圖、深色的圖。遮罩要多濃也由它決定（見 [`Picture`]）。
pub const PICTURE_NUMBER: [Color; 2] = [Color::rgb(0x3d3d3d), Color::rgb(0xe6e6e6)];

/// 從窗的外緣到線的內緣（DIP）；候選從這裡再往內留空。
fn border_width(border: Border) -> f32 {
    match border {
        Border::Thin => 1.0,
        Border::Thick => 3.0,
        Border::Double => 6.0,
        Border::Stamp => 8.0,
    }
}

/// 使用者選的顏色在淺色或深色模式實際用的底色：淺色模式用原色，深色模式只把太亮的
/// 換成同色相的深色。
pub fn shade(color: Color, dark: bool) -> Color {
    let Oklch { l, c, h } = Oklch::from(color);
    if !dark || l < 0.56 {
        return color;
    }
    Oklch::new(0.29, c.min(0.045), h).color()
}

/// 稿紙與鐵窗花的線條顏色；第一個是原本的。
pub fn line_colors(pattern: Pattern) -> [Color; 4] {
    match pattern {
        Pattern::Paper => [0x3f7757, 0xb04a3c, 0x33658f, 0x8a5a2c],
        Pattern::Grille => [0x2f7565, 0xa34a52, 0x3a5f94, 0x80622e],
        _ => return [Color::rgb(0); 4],
    }
    .map(Color::rgb)
}

fn pattern_theme(pattern: Pattern, line: u8, dark: bool) -> (Theme, Option<Color>, Art) {
    let hex = |light, dark_one| Color::rgb(if dark { dark_one } else { light });
    if line > 0 && matches!(pattern, Pattern::Paper | Pattern::Grille) {
        return recolored(pattern, line, dark);
    }
    let theme = |surface, text: Color, number, accent, on_accent, line| Theme {
        surface,
        text,
        number,
        accent,
        on_accent,
        tint: text.with_alpha(TINT),
        line,
        inner_line: None,
    };
    match pattern {
        Pattern::Paper => (
            theme(
                hex(0xfbf9f1, 0x22312a),
                hex(0x26332b, 0xeef5ef),
                hex(0x5b7365, 0xa9c4b3),
                hex(0x3f7757, 0xa9d6ba),
                hex(0xffffff, 0x1b2921),
                hex(0x3f7757, 0x6d9480),
            ),
            Some(hex(0xa9ccb7, 0x456152)),
            Art::None,
        ),
        Pattern::Tung => (
            theme(
                hex(0xe3ebda, 0x26382b),
                hex(0x24331f, 0xf2f6ec),
                hex(0x43553b, 0xd6e2d2),
                hex(0x4d7040, 0xdbe8c8),
                hex(0xffffff, 0x24331f),
                hex(0x4d6b42, 0x7f9a80),
            ),
            None,
            Art::Tung(Tung {
                petal: hex(0xfdfcf6, 0x4a6350),
                vein: hex(0xecc3b3, 0x56664f),
                heart: hex(0xf0dfb4, 0x586345),
                leaf: hex(0xd2dfc6, 0x2f4535),
                leaf_vein: hex(0xc3d3b5, 0x3a5241),
            }),
        ),
        Pattern::Sea => (
            theme(
                hex(0xf3f6f2, 0x14303a),
                hex(0x17333b, 0xeef7f7),
                hex(0x38545c, 0xbcd5d9),
                hex(0x1f6f80, 0x9fd6d8),
                hex(0xffffff, 0x10272f),
                hex(0x1c5b6a, 0x4f8592),
            ),
            None,
            Art::Sea(Sea {
                foam: hex(0xfbfdfb, 0x2f5a66),
                waves: [
                    hex(0xdbeae8, 0x193b47),
                    hex(0xc4dedf, 0x1f4754),
                    hex(0xaed0d5, 0x265461),
                ],
            }),
        ),
        Pattern::Night => (
            theme(
                hex(0xece9f0, 0x202846),
                hex(0x2c2a40, 0xf3f3fa),
                hex(0x4b4862, 0xd2d7ea),
                hex(0x57527c, 0xf0dca6),
                hex(0xffffff, 0x262b45),
                hex(0x46416a, 0x6f7bad),
            ),
            None,
            Art::Night(Night {
                moon: hex(0xfaf3df, 0x4c5680),
                star: hex(0xc9c3d8, 0x505a84),
                hills: [hex(0xdcd7e5, 0x2a3357), hex(0xccc6da, 0x19203a)],
            }),
        ),
        Pattern::Grille => (
            theme(
                hex(0xdfece6, 0x1d3633),
                hex(0x1d352f, 0xeef6f3),
                hex(0x435e55, 0xa8c6bd),
                hex(0x2f7565, 0xa5dccb),
                hex(0xffffff, 0x17302b),
                hex(0x28604f, 0x5c8a80),
            ),
            None,
            Art::Grille(hex(0xc6dcd2, 0x2b4b47)),
        ),
    }
}

/// 換了線條顏色的稿紙或鐵窗花：由那個顏色推出整組。
fn recolored(pattern: Pattern, line: u8, dark: bool) -> (Theme, Option<Color>, Art) {
    let main = line_colors(pattern)[usize::from(line) % 4];
    let h = Oklch::from(main).h;
    let paper = pattern == Pattern::Paper;
    let surface = match (paper, dark) {
        (true, true) => Oklch::new(0.30, 0.022, h).color(),
        (true, false) => Color::rgb(0xfbf9f1),
        (false, true) => Oklch::new(0.30, 0.03, h).color(),
        (false, false) => Oklch::new(0.925, 0.02, h).color(),
    };
    let base = Theme::on(surface);
    let accent = if dark {
        Oklch::new(0.84, 0.06, h).color()
    } else {
        main
    };
    let bars = surface.mix(accent, if dark { 0.14 } else { 0.17 });
    // 數字會壓在鐵條上，對鐵條也要看得清楚。
    let mut number = base.number;
    for _ in 0..24 {
        if contrast(number, bars) >= NUMBER_CONTRAST + 0.1 {
            break;
        }
        number = number.mix(base.text, 0.12);
    }
    let theme = Theme {
        number,
        accent,
        on_accent: if dark {
            Oklch::new(0.25, 0.03, h).color()
        } else {
            Color::rgb(0xffffff)
        },
        line: if dark {
            surface.mix(accent, 0.55)
        } else {
            accent.mix(Color::rgb(0), 0.12)
        },
        ..base
    };
    if paper {
        let grid = surface.mix(accent, if dark { 0.28 } else { 0.42 });
        (theme, Some(grid), Art::None)
    } else {
        (theme, None, Art::Grille(bars))
    }
}

/// 疊在 `color` 上比較清楚的字色。
fn readable_on(color: Color) -> Color {
    let (white, black) = (Color::rgb(0xffffff), Color::rgb(0x1b1b1b));
    if contrast(color, white) >= contrast(color, black) {
        white
    } else {
        black
    }
}

/// OKLCH：亮度、彩度、色相（弧度）。同樣的亮度看起來一樣亮，推顏色時才不會有的太深有的太淺。
#[derive(Debug, Clone, Copy)]
struct Oklch {
    l: f32,
    c: f32,
    h: f32,
}

impl Oklch {
    fn new(l: f32, c: f32, h: f32) -> Self {
        Self { l, c, h }
    }

    fn from(color: Color) -> Self {
        let [r, g, b] = color.linear();
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let x = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let y = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        Self {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            c: x.hypot(y),
            h: y.atan2(x),
        }
    }

    /// 螢幕顯示不出來的顏色降低彩度，不改亮度與色相。
    fn color(self) -> Color {
        let mut c = self.c;
        while c > 0.0 {
            let rgb = Self { c, ..self }.linear();
            if rgb.iter().all(|v| (-0.001..=1.001).contains(v)) {
                return Color::from_linear(rgb).rounded();
            }
            c -= 0.004;
        }
        Color::from_linear([self.l.powi(3); 3]).rounded()
    }

    fn linear(self) -> [f32; 3] {
        let (a, b) = (self.c * self.h.cos(), self.c * self.h.sin());
        let l = (self.l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (self.l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (self.l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin(look: &Look, dark: bool) -> Skin {
        let system = if dark {
            Palette::dark(None)
        } else {
            Palette::light(None)
        };
        Skin::new(look, system, None)
    }

    /// 字與數字的底：底色，以及鐵窗花的鐵條。
    fn grounds(skin: &Skin) -> Vec<Color> {
        let mut grounds = vec![skin.palette.surface];
        match &skin.art {
            Art::None | Art::Picture(_) => {}
            Art::Grille(bars) => grounds.push(*bars),
            Art::Tung(t) => grounds.extend([t.petal, t.vein, t.heart, t.leaf, t.leaf_vein]),
            Art::Sea(s) => grounds.extend(s.waves.into_iter().chain([s.foam])),
            Art::Night(n) => grounds.extend(n.hills.into_iter().chain([n.moon, n.star])),
        }
        grounds
    }

    #[track_caller]
    fn assert_readable(look: &Look, dark: bool) {
        let skin = skin(look, dark);
        let p = &skin.palette;
        for ground in grounds(&skin) {
            let (text, number) = (contrast(p.text, ground), contrast(p.text_secondary, ground));
            assert!(text >= 4.5, "字 {text:.2} {look} dark={dark}");
            assert!(number >= 4.5, "數字 {number:.2} {look} dark={dark}");
            if look.selection == Selection::Bar {
                let selected = p.selected_fill.over(ground);
                let text = contrast(p.selected_text, selected);
                assert!(text >= 4.5, "選取的字 {text:.2} {look} dark={dark}");
            }
        }
        let mark = p.bar_contrast(p.accent);
        assert!(
            mark >= 3.0 || look.selection == Selection::Fill,
            "選取 {mark:.2} {look} dark={dark}"
        );
        let mark = contrast(p.accent, p.surface);
        assert!(mark >= 3.0, "選取 {mark:.2} {look} dark={dark}");
        if look.selection == Selection::Fill {
            let text = contrast(p.selected_text, p.selected_fill);
            assert!(text >= 4.5, "整塊選取的字 {text:.2} {look} dark={dark}");
        }
    }

    fn for_each_way(background: Background) {
        for selection in Selection::ALL {
            for line in 0..4 {
                let look = Look {
                    background: background.clone(),
                    selection,
                    line,
                    ..Look::default()
                };
                assert_readable(&look, false);
                assert_readable(&look, true);
            }
        }
    }

    #[test]
    fn every_color_a_person_can_pick_stays_readable() {
        // 每個色版 18 階，5,832 種顏色。
        let steps: Vec<u32> = (0..18).map(|i| i * 15).collect();
        for r in &steps {
            for g in &steps {
                for b in &steps {
                    for selection in Selection::ALL {
                        let look = Look {
                            background: Background::Color((r << 16) | (g << 8) | b),
                            selection,
                            ..Look::default()
                        };
                        assert_readable(&look, false);
                        assert_readable(&look, true);
                    }
                }
            }
        }
    }

    #[test]
    fn every_pattern_stays_readable() {
        for pattern in Pattern::ALL {
            for_each_way(Background::Pattern(pattern));
        }
        for_each_way(Background::System);
    }

    #[test]
    fn the_default_look_is_exactly_the_system_one() {
        for system in [Palette::light(None), Palette::dark(None)] {
            let skin = Skin::new(&Look::default(), system, None);
            assert_eq!(skin.palette, system);
            assert!(matches!(skin.art, Art::None) && skin.grid.is_none());
        }
    }

    #[test]
    fn a_bright_color_turns_dark_with_windows_and_a_dark_one_stays() {
        let cream = Color::rgb(0xf7f2e8);
        assert_eq!(shade(cream, false), cream);
        assert!(shade(cream, true).luminance() < 0.05);
        let navy = Color::rgb(0x263f66);
        assert_eq!(shade(navy, true), navy);
    }

    #[test]
    fn a_picture_that_cannot_be_read_leaves_the_system_colors() {
        let look = Look {
            background: Background::Picture(r"C:\沒有.picture".into()),
            ..Look::default()
        };
        let skin = skin(&look, false);
        assert_eq!(skin.palette.surface, Palette::light(None).surface);
        assert_readable(&look, false);
    }
}
