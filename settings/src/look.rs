//! 「自訂」頁：候選窗的外觀（mockup `custom-1b`–`1h`）。
//!
//! 預覽用 `ime-tsf` 的繪圖程式，和打字時看到的是同一份；像素直接交給畫面的 canvas。

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ime_options::Options;
use ime_options::look::{Background, Look};
use ime_protocol::{Candidate, CandidateLayout, CandidateList};
use ime_tsf::candidate::{self, Style};
use ime_tsf::canvas::Canvas;
use ime_tsf::picture::EXTENSION;
use ime_tsf::present::{Bounds, Orientation};
use ime_tsf::theme::{self, Color, Palette};
use ime_tsf::{fonts, look as skin};
use serde::{Deserialize, Serialize};
use tauri::ipc::Response;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::{App, not_saved, picture};

/// 預覽裡的候選。
const WORDS: [&str; 10] = [
    "版本", "坂本", "版", "板", "闆", "阪", "坂", "舨", "鈑", "粄",
];
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 給畫面用的 [`Look`]。背景是 `system`、`#rrggbb`、圖案的名稱，或 `picture:` 加路徑，
/// 寫法和登錄值相同；畫面不必看懂路徑，原樣傳回來就好。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookValues {
    background: String,
    line: u8,
    fade: u8,
    border: String,
    selection: String,
    font: String,
    size: u8,
    spacing: u8,
}

impl From<&Look> for LookValues {
    fn from(look: &Look) -> Self {
        Self {
            background: look.background.to_string(),
            line: look.line,
            fade: look.fade,
            border: look.border.id().into(),
            selection: look.selection.id().into(),
            font: look.font.clone(),
            size: look.size,
            spacing: look.spacing,
        }
    }
}

impl From<LookValues> for Look {
    fn from(v: LookValues) -> Self {
        // 界線與認不得的值由同一個地方處理。
        let rest = Look::parse(&format!(
            "background={};line={};fade={};border={};selection={};size={};spacing={}",
            v.background, v.line, v.fade, v.border, v.selection, v.size, v.spacing,
        ));
        Look {
            font: v.font,
            ..rest
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookState {
    look: LookValues,
    /// 「自己搭的」那一格；還沒搭過是 `None`。
    own: Option<LookValues>,
    /// 匯入過的圖片，寫法同 [`LookValues::background`]。
    picture: Option<String>,
    /// Windows 現在是不是深色模式。
    dark: bool,
    /// 稿紙與鐵窗花的線條顏色。
    lines: [[String; 4]; 2],
}

#[tauri::command(async)]
pub fn look(app: State<App>) -> LookState {
    use ime_options::look::Pattern::{Grille, Paper};
    LookState {
        look: (&app.options.look()).into(),
        own: app.options.own_look().as_ref().map(LookValues::from),
        picture: usable_picture(&app.options).map(|path| Background::Picture(path).to_string()),
        dark: theme::apps_use_dark(),
        lines: [Paper, Grille].map(|p| skin::line_colors(p).map(css)),
    }
}

fn usable_picture(options: &Options) -> Option<PathBuf> {
    options.picture().filter(|path| path.is_file())
}

fn css(color: Color) -> String {
    format!("#{:06x}", color.hex())
}

/// （存進選項的名稱, 給人看的名稱）
#[tauri::command(async)]
pub fn look_fonts() -> Result<Vec<(String, String)>, String> {
    let fonts = fonts::chinese().map_err(|e| format!("讀不到字型的清單：{e}"))?;
    Ok(fonts.into_iter().map(|f| (f.family, f.name)).collect())
}

/// `colors`（`#rrggbb`）在深色模式實際用的底色。
#[tauri::command(async)]
pub fn shade_colors(colors: Vec<String>) -> Vec<String> {
    let shade = |color: String| match Look::parse(&format!("background={color}")).background {
        Background::Color(rgb) => css(skin::shade(Color::rgb(rgb), true)),
        _ => color,
    };
    colors.into_iter().map(shade).collect()
}

/// 存下整頁的選擇。`picture` 是還留著的圖片；不再用到的檔案等下次打開設定才刪，之前都能復原。
#[tauri::command(async)]
pub fn set_look(
    app: State<App>,
    look: LookValues,
    own: Option<LookValues>,
    picture: Option<String>,
) -> Result<(), String> {
    let _changing = app.changing.lock().unwrap_or_else(|e| e.into_inner());
    let own = own.map(Look::from);
    let picture = picture.map(|text| Look::parse(&format!("background={text}")).background);
    let picture = match &picture {
        Some(Background::Picture(path)) => Some(path.as_path()),
        _ => None,
    };
    let options = &app.options;
    let saved = options
        .set_look(&look.into())
        .and_then(|()| options.set_own_look(own.as_ref()))
        .and_then(|()| options.set_picture(picture));
    saved.map_err(|e| not_saved(&e))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    look: LookValues,
    vertical: bool,
    dark: bool,
    /// 畫幾個候選。
    count: usize,
    /// 一個 DIP 是幾個實際像素；放不進 `max` 時縮小。
    scale: f32,
    /// 最寬與最高（實際像素），不含陰影。
    max: (f32, f32),
}

/// 候選窗的樣子。回傳寬、高、陰影邊的寬度（各 4 位元組），接著是 RGBA 像素。
#[tauri::command(async)]
pub fn render_look(preview: Preview) -> Result<Response, String> {
    let list = CandidateList {
        items: WORDS.iter().take(preview.count.max(1)).map(word).collect(),
        selected: 0,
        page_size: 10,
        layout: CandidateLayout::Words,
        lookup: None,
    };
    let style = Style {
        palette: Palette::for_mode(preview.dark),
        text_scale: 1.0,
        orientation: match preview.vertical {
            true => Orientation::Vertical,
            false => Orientation::Horizontal,
        },
        look: preview.look.into(),
    };
    // 只排版不換方向：預覽放不下時縮小，不像螢幕太窄時改成直式。
    let work = Bounds {
        left: 0,
        top: 0,
        right: 100_000,
        bottom: 100_000,
    };
    let render = |scale: f32| {
        candidate::render_offscreen(&list, style.clone(), scale, work, false)
            .map_err(|e| format!("畫不出預覽：{e}"))
    };
    let scale = preview.scale.clamp(0.25, 8.0);
    let mut window = render(scale)?;
    let size = |v: i32| (v - 2 * window.margin).max(1) as f32;
    let (width, height) = (size(window.canvas.width), size(window.canvas.height));
    let fit = (preview.max.0 / width).min(preview.max.1 / height);
    if fit < 1.0 {
        window = render((scale * fit).max(0.1))?;
    }
    Ok(image(&window.canvas, window.margin))
}

fn word(text: &&str) -> Candidate {
    Candidate {
        text: (*text).into(),
        hint: String::new(),
        start: 0,
        syllables: text.chars().count() as u32,
        demoted: false,
    }
}

/// 只有背景，填滿 `width × height`（CSS 像素）。回傳格式同 [`render_look`]。
#[tauri::command(async)]
pub fn render_background(
    look: LookValues,
    dark: bool,
    width: f32,
    height: f32,
    scale: f32,
) -> Result<Response, String> {
    let size = (width.clamp(1.0, 1000.0), height.clamp(1.0, 1000.0));
    let system = Palette::for_mode(dark);
    let canvas = candidate::render_background(&look.into(), system, size, scale.clamp(0.25, 8.0))
        .map_err(|e| format!("畫不出預覽：{e}"))?;
    Ok(image(&canvas, 0))
}

/// 畫布是預乘的 BGRA；網頁的 `ImageData` 要沒有預乘的 RGBA。
pub fn image(canvas: &Canvas, margin: i32) -> Response {
    let mut bytes = Vec::with_capacity(12 + canvas.pixels().len());
    for value in [canvas.width, canvas.height, margin] {
        bytes.extend((value as u32).to_le_bytes());
    }
    for [b, g, r, a] in canvas.straight().as_chunks::<4>().0 {
        bytes.extend([r, g, b, a]);
    }
    Response::new(bytes)
}

/// 選一張圖片，存成候選窗用的格式；要不要用由 [`set_look`] 決定。回傳可以放進 [`LookValues::background`] 的值；
/// 使用者取消選檔時是 `None`。
#[tauri::command(async)]
pub fn choose_picture(handle: AppHandle, app: State<App>) -> Result<Option<String>, String> {
    let Some(path) = pick_picture(&handle, "選擇背景圖片")? else {
        return Ok(None);
    };
    let bytes = picture::read(&path)?.to_bytes();
    let saved = save_picture(&app.pictures_dir, EXTENSION, &bytes).map_err(|e| not_saved(&e))?;
    Ok(Some(Background::Picture(saved).to_string()))
}

/// 使用者取消選檔時是 `None`。
pub fn pick_picture(handle: &AppHandle, title: &str) -> Result<Option<PathBuf>, String> {
    let picked = handle
        .dialog()
        .file()
        .set_title(title)
        .add_filter("圖片", &picture::EXTENSIONS)
        .blocking_pick_file();
    let path = picked.map(|picked| picked.into_path().map_err(|e| e.to_string()));
    path.transpose()
}

/// 每次存成新的檔名：正在打字的程式才知道換了一張，也才能復原成上一張。
pub fn save_picture(dir: &Path, extension: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    // 登錄值要完整路徑；`--user-dict` 可以是相對的。
    let dir = std::path::absolute(dir)?;
    std::fs::create_dir_all(&dir)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let name = now.map_or(0, |t| t.as_millis());
    let path = dir.join(format!("{name}.{extension}"));
    std::fs::write(&path, bytes)?;
    let_sandboxed_apps_read(&path);
    Ok(path)
}

/// 開始選單、設定這些受限的程式裡也有候選窗與工作列圖示，預設讀不到使用者的檔案。沒有成功也不要緊：
/// 那裡會改用系統的底色與原本的字。
fn let_sandboxed_apps_read(path: &Path) {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let _ = Command::new(Path::new(&system).join(r"System32\icacls.exe"))
        .arg(path)
        // 所有應用程式套件，以及限制更嚴的那一種。
        .args(["/grant", "*S-1-15-2-1:(R)", "*S-1-15-2-2:(R)"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

/// 刪掉已經沒有人用的背景圖片。
pub fn purge_pictures(options: &Options, dir: &Path) {
    let looks = [Some(options.look()), options.own_look()];
    let mut used: Vec<PathBuf> = options.picture().into_iter().collect();
    used.extend(
        looks
            .into_iter()
            .flatten()
            .filter_map(|l| match l.background {
                Background::Picture(path) => Some(path),
                _ => None,
            }),
    );
    purge(dir, EXTENSION, &used);
}

/// 刪掉 `dir` 裡副檔名是 `extension`、又不在 `used` 裡的檔案。
pub fn purge(dir: &Path, extension: &str, used: &[PathBuf]) {
    let Ok(entries) = std::path::absolute(dir).and_then(std::fs::read_dir) else {
        return;
    };
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        if path.extension().is_some_and(|e| e == extension) && !used.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use ime_options::look::{Border, Pattern, Selection};

    use super::*;

    #[test]
    fn a_look_goes_to_the_page_and_back() {
        let look = Look {
            background: Background::Picture(r"C:\我的; 100%\1.picture".into()),
            line: 2,
            fade: 30,
            border: Border::Double,
            selection: Selection::Underline,
            font: "標楷體; 100%3B".into(),
            size: 18,
            spacing: 4,
        };
        assert_eq!(Look::from(LookValues::from(&look)), look);
        let wrong = LookValues {
            background: "#zzzzzz".into(),
            size: 99,
            ..LookValues::from(&look)
        };
        let look = Look::from(wrong);
        assert_eq!((look.background, look.size), (Background::System, 24));
    }

    #[test]
    fn only_pictures_nobody_uses_are_deleted() {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("typin-pictures-{id}"));
        let options = Options::at(format!(r"Software\Typin-test-pictures-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "x").unwrap();
            path
        };
        let [now, own, last, old] = ["1", "2", "3", "4"].map(|n| file(&format!("{n}.picture")));
        let theirs = file("notes.txt");
        let using = |path: &PathBuf| Look {
            background: Background::Picture(path.clone()),
            ..Look::default()
        };
        options.set_look(&using(&now)).unwrap();
        options.set_own_look(Some(&using(&own))).unwrap();
        options.set_picture(Some(&last)).unwrap();
        purge_pictures(&options, &dir);
        for kept in [&now, &own, &last, &theirs] {
            assert!(kept.exists(), "{}", kept.display());
        }
        assert!(!old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        options.remove().unwrap();
    }

    #[test]
    fn a_saved_picture_can_be_read_by_sandboxed_apps() {
        let dir = std::env::temp_dir().join(format!("typin-saved-{}", std::process::id()));
        let path = save_picture(&dir, EXTENSION, b"x").unwrap();
        assert!(path.is_absolute());
        let shown = Command::new("icacls").arg(&path).output().unwrap();
        let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
        assert!(shown.matches("(R)").count() >= 2, "{shown}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dark_mode_shades_are_the_ones_the_window_uses() {
        let shaded = shade_colors(vec!["#f7f2e8".into(), "#263f66".into()]);
        assert_ne!(shaded[0], "#f7f2e8");
        assert_eq!(shaded[1], "#263f66");
        assert_eq!(skin::line_colors(Pattern::Paper).map(css)[0], "#3f7757");
    }
}
