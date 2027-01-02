//! 「自訂」頁：工作列圖示（mockup `icons-1a`、`1b`）。圖示的寫法和登錄值相同，見 [`Icon`]。

use std::path::{Path, PathBuf};

use ime_options::Options;
use ime_options::taskbar_icon::{Icon, Icons, save_drawn, taskbar_is_dark};
use ime_tsf::canvas::Factories;
use ime_tsf::icon::{self, Artwork, EXTENSION, Picture};
use serde::{Deserialize, Serialize};
use tauri::ipc::Response;
use tauri::{AppHandle, State, WebviewWindow};

use crate::look::{image, pick_picture, purge, save_picture};
use crate::{App, not_saved, picture, taskbar};

/// 給畫面用的 [`Icons`]。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IconValues {
    chinese: String,
    english: String,
    ime: String,
}

impl From<&Icons> for IconValues {
    fn from(icons: &Icons) -> Self {
        Self {
            chinese: icons.chinese.to_string(),
            english: icons.english.to_string(),
            ime: icons.input_method.to_string(),
        }
    }
}

#[derive(Serialize)]
pub struct IconState {
    icons: IconValues,
    /// 匯入過的圖片，可以再選。
    pictures: Vec<String>,
    /// 工作列現在是不是深色。
    dark: bool,
}

#[tauri::command(async)]
pub fn icons(app: State<App>) -> IconState {
    let pictures = app.options.icon_pictures().into_iter();
    let mut icons = app.options.icons();
    // 圖片不見時工作列上是原本的字，畫面也照著顯示。
    let default = Icons::default();
    let lost = |icon: &Icon| Artwork::load(icon).is_none();
    if lost(&icons.chinese) || lost(&icons.english) {
        icons.chinese = default.chinese;
        icons.english = default.english;
    }
    if lost(&icons.input_method) {
        icons.input_method = default.input_method;
    }
    IconState {
        icons: (&icons).into(),
        pictures: pictures
            .filter(|path| path.is_file())
            .map(|path| Icon::Picture(path).to_string())
            .collect(),
        dark: taskbar_is_dark(),
    }
}

fn parse(text: &str) -> Result<Icon, String> {
    Icon::parse(text).ok_or_else(|| format!("沒有這個圖示：{text}"))
}

fn load(icon: &Icon) -> Result<Artwork, String> {
    Artwork::load(icon).ok_or_else(|| "讀不到匯入的圖片，請再匯入一次".into())
}

/// 存下三個圖示與還留著的圖片；不再用到的檔案等下次打開設定才刪，之前都能復原。
/// 圖示檔換成功才記下選擇，畫面和工作列才不會各說各話。回傳工作列會不會馬上顯示新圖示。
#[tauri::command(async)]
pub fn set_icons(
    window: WebviewWindow,
    app: State<App>,
    icons: IconValues,
    pictures: Vec<String>,
) -> Result<bool, String> {
    let icons = Icons {
        chinese: parse(&icons.chinese)?,
        english: parse(&icons.english)?,
        input_method: parse(&icons.ime)?,
    };
    if icons.chinese == icons.english {
        return Err("中文和英文要用不同的圖示，才分得出目前的模式".into());
    }
    let pictures = pictures.iter().filter_map(|text| match Icon::parse(text) {
        Some(Icon::Picture(path)) => Some(path),
        _ => None,
    });
    let pictures: Vec<PathBuf> = pictures.collect();
    let _turn = app.changing_icon.lock().unwrap_or_else(|e| e.into_inner());
    let options = &app.options;
    let same_input_method = options.icons().input_method == icons.input_method;
    write_input_method(&icons.input_method, &app.taskbar_icon)?;
    let saved = options
        .set_icons(&icons)
        .and_then(|()| options.set_icon_pictures(&pictures));
    saved.map_err(|e| not_saved(&e))?;
    // 中文和英文的圖示不必切換輸入法，回到打字的程式就會換。
    Ok(same_input_method || taskbar::refresh(&window))
}

fn write_input_method(icon: &Icon, path: &Path) -> Result<(), String> {
    if !icon.is_bundled() {
        let artwork = load(icon)?;
        let draw = |dark| {
            let factories = Factories::new()?;
            icon::ico(&factories, &artwork, dark)
        };
        let drawn = |dark| draw(dark).map_err(|e| format!("畫不出圖示：{e}"));
        save_drawn(path, &drawn(false)?, &drawn(true)?).map_err(|e| not_saved(&e))?;
    }
    icon.write(path).map_err(|e| not_saved(&e))
}

/// `size × size` 像素的圖示；回傳格式同 [`crate::look::render_look`]。
#[tauri::command(async)]
pub fn render_icon(icon: &str, size: i32, dark: bool) -> Result<Response, String> {
    let artwork = load(&parse(icon)?)?;
    let canvas = Factories::new()
        .and_then(|factories| icon::draw(&factories, &artwork, size.clamp(8, 512), dark, false))
        .map_err(|e| format!("畫不出預覽：{e}"))?;
    Ok(image(&canvas, 0))
}

/// 選一張圖片，存成圖示；要不要用由 [`set_icons`] 決定。`pictures` 裡已經有同一張時直接用那張，
/// 中文和英文才不會選到一樣的。使用者取消選檔時是 `None`。
#[tauri::command(async)]
pub fn choose_icon(
    handle: AppHandle,
    app: State<App>,
    pictures: Vec<String>,
) -> Result<Option<String>, String> {
    let Some(path) = pick_picture(&handle, "選擇圖示")? else {
        return Ok(None);
    };
    let picture = picture::read_icon(&path)?;
    if let Some(same) = pictures.into_iter().find(|text| is(text, &picture)) {
        return Ok(Some(same));
    }
    let saved = save_picture(&app.pictures_dir, EXTENSION, &picture.to_bytes());
    let saved = saved.map_err(|e| not_saved(&e))?;
    Ok(Some(Icon::Picture(saved).to_string()))
}

fn is(text: &str, picture: &Picture) -> bool {
    match Icon::parse(text) {
        Some(Icon::Picture(path)) => Picture::load(&path).as_ref() == Some(picture),
        _ => false,
    }
}

/// 刪掉已經沒有人用的圖片。
pub fn purge_icons(options: &Options, dir: &Path) {
    let icons = options.icons();
    let mut used = options.icon_pictures();
    for icon in [icons.chinese, icons.english, icons.input_method] {
        if let Icon::Picture(path) = icon {
            used.push(path);
        }
    }
    purge(dir, EXTENSION, &used);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_icons_nobody_uses_are_deleted() {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("typin-icons-{id}"));
        let options = Options::at(format!(r"Software\Typin-test-icons-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let [now, last, old, background] =
            ["1.icon", "2.icon", "3.icon", "4.picture"].map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, "x").unwrap();
                path
            });
        let icons = Icons {
            input_method: Icon::Picture(now.clone()),
            ..Icons::default()
        };
        options.set_icons(&icons).unwrap();
        options
            .set_icon_pictures(std::slice::from_ref(&last))
            .unwrap();
        purge_icons(&options, &dir);
        for kept in [&now, &last, &background] {
            assert!(kept.exists(), "{}", kept.display());
        }
        assert!(!old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        options.remove().unwrap();
    }

    #[test]
    fn the_input_method_icon_is_drawn_for_both_taskbars() {
        let dir = std::env::temp_dir().join(format!("typin-drawn-{}", std::process::id()));
        let path = dir.join("taskbar.ico");
        write_input_method(&Icon::Chinese, &path).unwrap();
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
        let (light, dark) = (read("taskbar-light.ico"), read("taskbar-dark.ico"));
        assert_ne!(light, dark);
        assert_eq!(
            read("taskbar.ico"),
            if taskbar_is_dark() { dark } else { light }
        );
        let lost = Icon::Picture(r"C:\沒有\這張.icon".into());
        assert!(write_input_method(&lost, &path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
