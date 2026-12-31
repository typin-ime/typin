//! 設定介面（ADR 0011）。
//!
//! 用法：`ime-settings [--dict PATH] [--updates-dir PATH] [--user-dict PATH] [--pipe NAME] [--options-key KEY]
//! [--updater PATH]`。
//! 預設值和引擎相同：基礎詞庫等資料檔的位置見 [`ime_learn::DataFiles`]，使用者詞庫與主題詞庫的位置見
//! [`ime_learn::UserFiles`]；更新程序在執行檔旁。
//! 改動直接寫進引擎與薄殼會讀的檔案與登錄值；這個程式不連網（ADR 0007）。
#![windows_subsystem = "windows"]

mod about;
mod caption;
mod glyphs;
mod import;
mod learned;
mod look;
mod packs;
mod picture;
mod quick_phrases;
mod shortcuts;
mod taskbar;
mod update;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ime_core::{BaseDict, FuzzySounds};
use ime_learn::{
    DataFiles, GlyphFile, PackStore, QuickPhraseFile, UserFiles, glyphs_path_beside,
    quick_phrases_path_beside,
};
use ime_options::taskbar_icon::TaskbarIcon;
use ime_options::{CandidateOrientation, Options};
use ime_protocol::client::reload;
use ime_tools::g2p::G2p;
use serde::{Deserialize, Serialize};
use tauri::{Manager, State, WebviewWindow};

/// 所有指令共用的狀態。
struct App {
    /// 基礎詞庫與授權說明等資料檔。
    files: DataFiles,
    /// 更新程序的執行檔，以及要照傳給它的參數。
    updater: PathBuf,
    shared_args: Vec<String>,
    user_dict: PathBuf,
    packs_dir: PathBuf,
    taskbar_icon: PathBuf,
    pictures_dir: PathBuf,
    pipe: String,
    options: Options,
    store: PackStore,
    quick_phrases: QuickPhraseFile,
    glyphs: GlyphFile,
    g2p: OnceLock<G2p>,
    /// 學習紀錄頁最近一次單筆操作的復原資料。
    learned_undo: Mutex<Option<learned::Undo>>,
    /// 改主題詞庫、學習紀錄（含通知引擎）、快速片語、字形偏好或快捷鍵，一次只做一件；指令在不同執行緒上跑，同時改會互相蓋掉。
    changing: Mutex<()>,
    /// 換工作列圖示也一次只做一件：會寫同一個檔案，還會切換輸入法。
    changing_icon: Mutex<()>,
}

impl App {
    fn from_args() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut updater = exe.with_file_name("ime-updater.exe");
        let mut shared_args = Vec::new();
        let (mut dict, mut updates) = (None, None);
        let mut user_dict = None;
        let mut pipe = ime_protocol::client::pipe_name();
        let mut options = Options::default();
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} 需要一個值"))?;
            if flag != "--updater" {
                shared_args.extend([flag.clone(), value.clone()]);
            }
            match flag.as_str() {
                "--updater" => updater = value.into(),
                "--dict" => dict = Some(value.into()),
                "--updates-dir" => updates = Some(value.into()),
                "--user-dict" => user_dict = Some(value.into()),
                "--pipe" => pipe = value,
                "--options-key" => options = Options::at(value),
                _ => return Err(format!("不認得的參數 {flag}")),
            }
        }
        let files = UserFiles::locate(user_dict, options.user_folder())
            .ok_or("找不到 %APPDATA%，請用 --user-dict 指定使用者詞庫")?;
        let data = DataFiles::locate(dict, updates).map_err(|e| e.to_string())?;
        let store = PackStore::open(&files.packs_dir);
        let quick_phrases = QuickPhraseFile::open(quick_phrases_path_beside(&files.user_dict));
        let glyphs = GlyphFile::open(glyphs_path_beside(&files.user_dict));
        Ok(Self {
            files: data,
            updater,
            shared_args,
            user_dict: files.user_dict,
            packs_dir: files.packs_dir,
            taskbar_icon: files.taskbar_icon,
            pictures_dir: files.pictures_dir,
            pipe,
            options,
            store,
            quick_phrases,
            glyphs,
            g2p: OnceLock::new(),
            learned_undo: Mutex::default(),
            changing: Mutex::default(),
            changing_icon: Mutex::default(),
        })
    }

    /// 標注音要用的詞典；第一次匯入時才載入。
    fn g2p(&self) -> Result<&G2p, String> {
        if let Some(g2p) = self.g2p.get() {
            return Ok(g2p);
        }
        let dict = self.files.current().dict();
        let missing = |e: &dyn std::fmt::Display| {
            format!("讀不到基礎詞庫，無法標注音（{}：{e}）", dict.display())
        };
        let bytes = std::fs::read(&dict).map_err(|e| missing(&e))?;
        let dict = BaseDict::from_bytes(&bytes).map_err(|e| missing(&e))?;
        Ok(self.g2p.get_or_init(|| G2p::from_base(&dict)))
    }

    /// 請引擎重新讀取主題詞庫。引擎沒在跑就不必通知：它啟動時會讀到新的。
    /// 其他失敗回傳要告訴使用者的話；檔案已經存好，最晚下一個輸入框就會生效。
    fn reload_engine(&self) -> Option<String> {
        match reload(&self.pipe) {
            Ok(()) => None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some("已儲存，但輸入法沒有回應；切到別的輸入框後才會生效".into()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Layout {
    Horizontal,
    Vertical,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OptionValues {
    candidate_layout: Layout,
    taskbar_icon: &'static str,
    halfwidth_punctuation: bool,
    ctrl_punctuation: bool,
    tone_guessing: bool,
    neighbouring_keys: bool,
    fuzzy_sounds: bool,
    fuzzy_pairs: Vec<FuzzyPair>,
    mixed_english: bool,
    reading_lookup: bool,
    numerals: bool,
    dates: bool,
    emoji: bool,
    quick_phrases: bool,
    shortcuts: shortcuts::AllShown,
}

/// 一組模糊音，以及打開模糊音時用不用它。
#[derive(Serialize)]
struct FuzzyPair {
    sounds: (char, char),
    on: bool,
}

#[tauri::command(async)]
fn options(app: State<App>) -> OptionValues {
    OptionValues {
        candidate_layout: match app.options.candidate_layout() {
            CandidateOrientation::Horizontal => Layout::Horizontal,
            CandidateOrientation::Vertical => Layout::Vertical,
        },
        shortcuts: shortcuts::show(&app.options.shortcuts()),
        taskbar_icon: app.options.taskbar_icon().id(),
        halfwidth_punctuation: app.options.halfwidth_punctuation(),
        ctrl_punctuation: app.options.ctrl_punctuation(),
        tone_guessing: app.options.tone_guessing(),
        neighbouring_keys: app.options.neighbouring_keys(),
        fuzzy_sounds: app.options.fuzzy_sounds(),
        fuzzy_pairs: {
            let chosen = app.options.fuzzy_pairs();
            let pairs = FuzzySounds::PAIRS.into_iter().enumerate();
            pairs
                .map(|(i, sounds)| FuzzyPair {
                    sounds,
                    on: chosen & (1 << i) != 0,
                })
                .collect()
        },
        mixed_english: app.options.mixed_english(),
        reading_lookup: app.options.reading_lookup(),
        numerals: app.options.numerals(),
        dates: app.options.dates(),
        emoji: app.options.emoji(),
        quick_phrases: app.options.quick_phrases(),
    }
}

#[tauri::command(async)]
fn set_candidate_layout(app: State<App>, layout: Layout) -> Result<(), String> {
    let layout = match layout {
        Layout::Horizontal => CandidateOrientation::Horizontal,
        Layout::Vertical => CandidateOrientation::Vertical,
    };
    let saved = app.options.set_candidate_layout(layout);
    saved.map_err(|e| not_saved(&e))
}

/// 圖示檔換成功才記下選擇，畫面和工作列才不會各說各話。回傳工作列會不會馬上顯示新圖示。
#[tauri::command(async)]
fn set_taskbar_icon(window: WebviewWindow, app: State<App>, id: &str) -> Result<bool, String> {
    let icon = TaskbarIcon::from_id(id).ok_or_else(|| not_saved(&id))?;
    let _turn = app.changing_icon.lock().unwrap_or_else(|e| e.into_inner());
    icon.write(&app.taskbar_icon).map_err(|e| not_saved(&e))?;
    let saved = app.options.set_taskbar_icon(icon);
    saved.map_err(|e| not_saved(&e))?;
    Ok(taskbar::refresh(&window))
}

#[tauri::command(async)]
fn set_halfwidth_punctuation(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_halfwidth_punctuation(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_ctrl_punctuation(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_ctrl_punctuation(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_tone_guessing(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_tone_guessing(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_neighbouring_keys(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_neighbouring_keys(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_mixed_english(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_mixed_english(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_reading_lookup(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_reading_lookup(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_numerals(app: State<App>, on: bool) -> Result<(), String> {
    app.options.set_numerals(on).map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_dates(app: State<App>, on: bool) -> Result<(), String> {
    app.options.set_dates(on).map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_emoji(app: State<App>, on: bool) -> Result<(), String> {
    app.options.set_emoji(on).map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_quick_phrases(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_quick_phrases(on);
    saved.map_err(|e| not_saved(&e))
}

#[tauri::command(async)]
fn set_fuzzy_sounds(app: State<App>, on: bool) -> Result<(), String> {
    let saved = app.options.set_fuzzy_sounds(on);
    saved.map_err(|e| not_saved(&e))
}

/// `on` 依 `options` 給的順序，一組一個。
#[tauri::command(async)]
fn set_fuzzy_pairs(app: State<App>, on: Vec<bool>) -> Result<(), String> {
    let chosen = on.iter().take(FuzzySounds::PAIRS.len()).enumerate();
    let pairs = chosen.fold(0, |bits, (i, &on)| bits | u8::from(on) << i);
    let saved = app.options.set_fuzzy_pairs(pairs);
    saved.map_err(|e| not_saved(&e))
}

/// `key` 是按下的鍵，`None` 是還原預設。回傳改完的四個快捷鍵。
#[tauri::command(async)]
fn set_shortcut(
    app: State<App>,
    name: shortcuts::Row,
    key: &str,
) -> Result<shortcuts::AllShown, String> {
    let _turn = app.changing.lock().unwrap_or_else(|e| e.into_inner());
    let changed = shortcuts::change(app.options.shortcuts(), name.into(), key)?;
    let saved = app.options.set_shortcut(&changed, name.into());
    saved.map_err(|e| not_saved(&e))?;
    Ok(shortcuts::show(&changed))
}

fn not_saved(e: &dyn std::fmt::Display) -> String {
    format!("沒有存成功：{e}")
}

/// 讀寫使用者會手改的檔案失敗；`name` 是裡面放什麼。
fn file_error(
    name: &str,
    e: &std::io::Error,
    other: impl Fn(&dyn std::fmt::Display) -> String,
) -> String {
    if e.kind() == std::io::ErrorKind::InvalidData {
        format!("{name}的檔案不是 UTF-8，讀不懂；用記事本打開，另存成 UTF-8 就能繼續用")
    } else {
        other(e)
    }
}

fn unreadable(name: &str, e: &std::io::Error) -> String {
    file_error(name, e, |e| format!("讀不到{name}的檔案：{e}"))
}

/// 可以用系統預設程式打開的東西。畫面只能從這裡挑，不能給任意路徑或網址。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum Target {
    /// 放基礎詞庫等資料檔的資料夾。
    DataFolder,
    UserDict,
    QuickPhrases,
    Glyphs,
    /// 放主題詞庫的資料夾。
    PacksFolder,
    Pack {
        id: String,
    },
    Source,
    Releases,
    Issues,
}

const REPOSITORY: &str = "https://github.com/typin-ime/typin";

#[tauri::command(async)]
fn open(app: State<App>, target: Target) -> Result<(), String> {
    let path = |path: &Path| {
        tauri_plugin_opener::open_path(path, None::<&str>)
            .map_err(|e| format!("打不開 {}：{e}", path.display()))
    };
    let url = |url: &str| {
        tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| format!("打不開 {url}：{e}"))
    };
    match target {
        Target::DataFolder => path(
            app.files
                .current()
                .dict()
                .parent()
                .unwrap_or(Path::new(".")),
        ),
        Target::UserDict if app.user_dict.exists() => path(&app.user_dict),
        Target::UserDict => {
            let keys = shortcuts::add_phrase_keys(&app.options.shortcuts());
            Err(format!(
                "還沒有自訂詞。打字時按 {keys} 就能新增，之後可以在這裡看到"
            ))
        }
        Target::QuickPhrases => {
            let file = &app.quick_phrases;
            file.create_if_missing().map_err(|e| not_saved(&e))?;
            path(file.path())
        }
        Target::Glyphs => {
            let file = &app.glyphs;
            file.create_if_missing().map_err(|e| not_saved(&e))?;
            path(file.path())
        }
        Target::PacksFolder => path(&app.packs_dir),
        Target::Pack { id } => path(&packs::find(&app.store, &id).map(|p| app.store.path(&p.id))?),
        Target::Source => url(REPOSITORY),
        Target::Releases => url(&format!("{REPOSITORY}/releases")),
        Target::Issues => url(&format!("{REPOSITORY}/issues/new")),
    }
}

fn main() {
    let app = match App::from_args() {
        Ok(app) => app,
        Err(e) => {
            eprintln!("ime-settings: {e}");
            std::process::exit(2);
        }
    };
    // 上次移除的主題詞庫已經沒有「復原」可按了。
    let purge = PackStore::open(&app.packs_dir);
    let (stored, pictures) = (app.options.clone(), app.pictures_dir.clone());
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(app)
        .setup(move |_| {
            // 第二個實例走不到這裡，不會刪掉第一個還能復原的檔案。
            purge.purge_removed();
            look::purge_pictures(&stored, &pictures);
            Ok(())
        })
        .on_page_load(|webview, payload| {
            // 畫好才顯示，深色模式開啟時不會先閃一片白。
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = webview.window().show();
            }
        })
        .invoke_handler(tauri::generate_handler![
            options,
            set_candidate_layout,
            set_taskbar_icon,
            set_halfwidth_punctuation,
            set_ctrl_punctuation,
            set_tone_guessing,
            set_neighbouring_keys,
            set_fuzzy_sounds,
            set_fuzzy_pairs,
            set_mixed_english,
            set_reading_lookup,
            set_numerals,
            set_dates,
            set_emoji,
            set_quick_phrases,
            set_shortcut,
            open,
            caption::place_caption_buttons,
            caption::press_caption_button,
            about::about,
            about::notice,
            about::model,
            about::reload_model,
            packs::packs,
            packs::set_pack_enabled,
            packs::set_group_enabled,
            packs::enable_whole_group,
            packs::remove_group,
            packs::restore_group,
            packs::remove_pack,
            packs::restore_pack,
            quick_phrases::quick_phrases,
            quick_phrases::add_quick_phrase,
            quick_phrases::remove_quick_phrase,
            glyphs::glyph_pairs,
            glyphs::prefer_glyph,
            learned::learned,
            learned::forget_learned,
            learned::restore_rejected,
            learned::hide_learned,
            learned::undo_learned,
            learned::forget_all_learned,
            update::updates,
            update::set_auto_update,
            update::check_updates,
            look::look,
            look::look_fonts,
            look::shade_colors,
            look::set_look,
            look::render_look,
            look::render_background,
            look::choose_picture,
            import::choose_import,
            import::import_other_ime,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start the settings window");
}
