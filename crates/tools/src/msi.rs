//! 做出 MSI：把一個資料夾裡的檔案全部裝到 `C:\Program Files\Typin`，並註冊輸入法。
//!
//! 直接用 Windows 內建的 MSI 資料庫介面與 `makecab`，不需要另外安裝打包工具。
//! 表格的意義見 <https://learn.microsoft.com/windows/win32/msi/database-tables>。

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ime_setup::UPGRADE_CODE;
use ime_update::crypto::{Hash, sha256};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    MSIDBOPEN_CREATE, MSIHANDLE, MsiCloseHandle, MsiCreateRecord, MsiDatabaseCommit,
    MsiDatabaseImportW, MsiDatabaseOpenViewW, MsiGetFileVersionW, MsiGetSummaryInformationW,
    MsiOpenDatabaseW, MsiRecordSetInteger, MsiRecordSetStreamW, MsiRecordSetStringW,
    MsiSummaryInfoPersist, MsiSummaryInfoSetPropertyW, MsiViewExecute,
};

const PRODUCT: &str = "Typin";
const MAKER: &str = "The Typin contributors";
const HOME: &str = "https://github.com/typin-ime/typin";
const SETTINGS_SHORTCUT: &str = "Typin";
/// 資料庫裡的字串用 Big5 存，Windows Installer 對 UTF-8 的支援不完整。
const CODE_PAGE: i32 = 950;
const LANGUAGE: i32 = 1028;

/// 移除的視窗。Windows 的「解除安裝」會打開它，由它問要不要留著使用者的詞，再叫 Windows Installer 移除。
const UNINSTALLER: &str = "ime-uninstaller.exe";
/// 「已安裝的應用程式」裡的那一項。
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Typin";

const CABINET: &str = "typin.cab";

/// 少了任何一個，裝好的輸入法就不能用，或是沒有附上授權要求的說明。
const REQUIRED: [&str; 19] = [
    "ime_tsf.dll",
    UNINSTALLER,
    "ime-engine.exe",
    "ime-settings.exe",
    "ime-updater.exe",
    "base.dict",
    "base.dict.NOTICE.txt",
    "data-version",
    "reranker.bin",
    "reranker.bin.NOTICE.txt",
    "symbols.txt",
    "symbols.NOTICE.txt",
    "emoji.txt",
    "emoji-picks.txt",
    "emoji.NOTICE.txt",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-LICENSES.txt",
    "RUST-LIBRARY-LICENSES.html",
];

pub struct Sources<'a> {
    /// 要安裝的檔案；底下的資料夾原樣保留。
    pub files: &'a Path,
    /// `ime_setup.dll`，安裝時執行的動作。
    pub actions: &'a Path,
    /// 「已安裝的應用程式」裡的圖示。
    pub icon: &'a Path,
    /// 平常是 [`ime_setup::VERSION`]；測試更新時才會不同。
    pub version: &'a str,
    /// 最後一步故意失敗，測試復原用。
    pub fails: bool,
}

/// 要安裝的一個檔案。
struct Item {
    /// File 表格的鍵，也是它在壓縮檔裡的名稱。
    key: String,
    /// Directory 表格的鍵。
    folder: String,
    /// 相對於安裝資料夾，用 `/` 分隔。
    path: String,
    size: u64,
    /// 版本與語言；沒有版本資源的檔案都是空的。
    version: [String; 2],
}

impl Item {
    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

pub fn build(sources: &Sources, out: &Path) -> io::Result<()> {
    let (folders, items) = scan(sources.files)?;
    for name in REQUIRED {
        if !items.iter().any(|item| item.path == name) {
            let folder = sources.files.display();
            return Err(io::Error::other(format!("{folder} 裡沒有 {name}")));
        }
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let work = out.with_extension("work");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let entries = items.iter().map(|i| (i.path.clone(), i.key.clone()));
    let cabinet = work.join(CABINET);
    cab(sources.files, entries, &cabinet)?;

    let _ = std::fs::remove_file(out);
    let database = Database::create(out)?;
    let code_page = work.join("codepage.idt");
    std::fs::write(
        &code_page,
        format!("\r\n\r\n{CODE_PAGE}\t_ForceCodepage\r\n"),
    )?;
    database.import(&code_page)?;
    fill(&database, sources, &folders, &items)?;
    database.insert(
        "_Streams",
        "`Name`, `Data`",
        &[Text(CABINET), Stream(&cabinet)],
    )?;
    // 每次建置都不同：Windows 用它分辨是不是同一個檔案。
    database.summarize(&unique_guid("package"))?;
    database.commit()?;
    drop(database);
    std::fs::remove_dir_all(work)
}

/// 資料夾（鍵、上一層的鍵、名稱）與檔案，都照名稱排序，同樣的輸入做出同樣的順序。
fn scan(root: &Path) -> io::Result<(Vec<[String; 3]>, Vec<Item>)> {
    let mut folders = Vec::new();
    let mut items = Vec::new();
    let mut pending = vec![(root.to_path_buf(), INSTALL_FOLDER.to_owned(), String::new())];
    while let Some((dir, folder, prefix)) = pending.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<io::Result<_>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            if !path.is_ascii() {
                return Err(io::Error::other(format!("{path}：檔名只能用英文")));
            }
            if entry.file_type()?.is_dir() {
                let key = format!("D{}", folders.len() + 1);
                folders.push([key.clone(), folder.clone(), name]);
                pending.push((entry.path(), key, format!("{path}/")));
            } else {
                items.push(Item {
                    key: format!("F{}", items.len() + 1),
                    folder: folder.clone(),
                    path,
                    size: entry.metadata()?.len(),
                    version: file_version(&entry.path())?,
                });
            }
        }
    }
    Ok((folders, items))
}

/// Windows Installer 照 MSI 裡寫的版本決定要不要換掉電腦上的檔案；沒寫的話，它會以為電腦上的比較新。
fn file_version(path: &Path) -> io::Result<[String; 2]> {
    let path = wide_path(path)?;
    let (mut version, mut language) = ([0u16; 72], [0u16; 72]);
    let (mut version_len, mut language_len) = (version.len() as u32, language.len() as u32);
    // SAFETY: 路徑以 0 結尾，長度就是緩衝區的長度。
    let result = unsafe {
        MsiGetFileVersionW(
            path.as_ptr(),
            version.as_mut_ptr(),
            &mut version_len,
            language.as_mut_ptr(),
            &mut language_len,
        )
    };
    if result != ERROR_SUCCESS {
        return Ok(Default::default());
    }
    let text = |buffer: &[u16], len: u32| String::from_utf16_lossy(&buffer[..len as usize]);
    Ok([text(&version, version_len), text(&language, language_len)])
}

/// 把整個資料夾壓成一個檔，保留底下的資料夾。
pub fn cab_folder(root: &Path, out: &Path) -> io::Result<()> {
    let (_, items) = scan(root)?;
    let work = out.with_extension("work");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let cabinet = work.join("files.cab");
    let entries = items.iter().map(|i| (i.path.clone(), i.path.clone()));
    cab(root, entries, &cabinet)?;
    std::fs::rename(cabinet, out)?;
    std::fs::remove_dir_all(work)
}

/// 用 Windows 內建的 `makecab` 把 `root` 裡的檔案壓成一個檔。`entries` 是（來源，壓縮檔裡的名稱），
/// 順序照原樣。
fn cab(root: &Path, entries: impl Iterator<Item = (String, String)>, out: &Path) -> io::Result<()> {
    let folder = std::path::absolute(out.parent().unwrap_or(Path::new(".")))?;
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    let mut script = format!(
        ".OPTION EXPLICIT\r\n.Set Cabinet=on\r\n.Set Compress=on\r\n.Set CompressionType=LZX\r\n\
         .Set CompressionMemory=21\r\n.Set MaxDiskSize=0\r\n.Set UniqueFiles=off\r\n\
         .Set DiskDirectoryTemplate=.\r\n.Set CabinetNameTemplate={name}\r\n\
         .Set RptFileName=nul\r\n.Set InfFileName=nul\r\n"
    );
    // 相對路徑，才不會受使用者資料夾裡的中文影響。
    for (from, to) in entries {
        let from = from.replace('/', "\\");
        let to = to.replace('/', "\\");
        script.push_str(&format!("\"files\\{from}\" \"{to}\"\r\n"));
    }
    let directives = folder.join("cab.ddf");
    std::fs::write(&directives, script)?;
    let files = folder.join("files");
    copy_tree(root, &files)?;
    let output = Command::new("makecab.exe")
        .args(["/F", "cab.ddf"])
        .current_dir(&folder)
        .stdin(Stdio::null())
        .output()?;
    std::fs::remove_dir_all(files)?;
    std::fs::remove_file(directives)?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        return Err(io::Error::other(format!("makecab：{text}")));
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else {
            // 只是給 makecab 讀的，不必真的複製一份。
            std::fs::hard_link(entry.path(), &to)
                .or_else(|_| std::fs::copy(entry.path(), &to).map(drop))?;
        }
    }
    Ok(())
}

/// 這兩個是大寫的「公開屬性」，MSI 才會把它們傳給有系統管理員權限的那一半。
const INSTALL_FOLDER: &str = "INSTALLFOLDER";
const NEWER_FOUND: &str = "NEWERFOUND";
const OLDER_FOUND: &str = "OLDERFOUND";

/// 自訂動作的種類，見 <https://learn.microsoft.com/windows/win32/msi/summary-list-of-all-custom-action-types>。
mod kind {
    pub const DLL: i32 = 1;
    pub const PROGRAM: i32 = 34;
    pub const SET_PROPERTY: i32 = 51;
    pub const IGNORE_RESULT: i32 = 64;
    /// 排進安裝的步驟裡，而不是在準備階段就執行。
    pub const DEFERRED: i32 = 1024;
    /// 後面失敗時才執行。
    pub const ROLLBACK: i32 = 256 + DEFERRED;
    /// 全部成功、不會再復原時才執行。
    pub const COMMIT: i32 = 512 + DEFERRED;
    /// 用系統的身分；沒有這個就是用使用者本人的身分。
    pub const AS_SYSTEM: i32 = 2048;
}

/// 我們自己的動作：（順序、名稱、種類、DLL 的函式或命令列、條件）。
/// `ROLLBACK` 要排在它要復原的動作前面；復原時照相反的順序執行。
fn actions(fails: bool) -> Vec<(i32, &'static str, i32, &'static str, &'static str)> {
    use kind::*;
    // 移除，而不是被新版換掉。換版本時舊的不取消註冊，使用者的清單才不會閃一下。
    const REMOVING: &str = "REMOVE=\"ALL\" AND NOT UPGRADINGPRODUCTCODE";
    const REMOVING_ANY: &str = "REMOVE=\"ALL\"";
    const INSTALLING: &str = "NOT REMOVE";
    // 全新安裝失敗時要清掉使用者那邊的；更新失敗時舊版本還在，不能清。
    const FIRST_TIME: &str = "NOT REMOVE AND NOT Installed AND NOT OLDERFOUND";
    const REGISTER: &str = "\"[System64Folder]regsvr32.exe\" /s \"[INSTALLFOLDER]ime_tsf.dll\"";
    const UNREGISTER: &str =
        "\"[System64Folder]regsvr32.exe\" /s /u \"[INSTALLFOLDER]ime_tsf.dll\"";
    const REMOVE_TASK: &str = "\"[System64Folder]schtasks.exe\" /Delete /F /TN \"Typin Updater\"";
    // 更新時，移除舊版本是另一次安裝，包在新版本的裡面。最先開始、最後復原的是它，
    // 最後成功的是新版本。
    const LAST_UNDO: &str = "UPGRADINGPRODUCTCODE OR NOT OLDERFOUND";
    const LAST_DONE: &str = "NOT UPGRADINGPRODUCTCODE";
    let mut actions = vec![
        (
            1809,
            "UndoStopRunning",
            DLL + ROLLBACK + AS_SYSTEM,
            "AllowEngine",
            LAST_UNDO,
        ),
        (
            1810,
            "StopRunning",
            DLL + DEFERRED + AS_SYSTEM,
            "StopRunning",
            "",
        ),
        (
            1820,
            "UndoRemoveForUser",
            DLL + ROLLBACK,
            "AddForUser",
            REMOVING,
        ),
        (
            1821,
            "RemoveForUser",
            DLL + DEFERRED,
            "RemoveForUser",
            REMOVING,
        ),
        (
            1830,
            "UndoUnregister",
            PROGRAM + ROLLBACK + AS_SYSTEM + IGNORE_RESULT,
            REGISTER,
            REMOVING_ANY,
        ),
        (
            1831,
            "Unregister",
            PROGRAM + DEFERRED + AS_SYSTEM + IGNORE_RESULT,
            UNREGISTER,
            REMOVING,
        ),
        (
            1840,
            "RemoveTask",
            PROGRAM + DEFERRED + AS_SYSTEM + IGNORE_RESULT,
            REMOVE_TASK,
            REMOVING,
        ),
        (
            5100,
            "UndoAddForUser",
            DLL + ROLLBACK,
            "RemoveForUser",
            FIRST_TIME,
        ),
        (
            5101,
            "WriteUserIcon",
            DLL + DEFERRED,
            "WriteUserIcon",
            INSTALLING,
        ),
        (
            5200,
            "UndoRegister",
            PROGRAM + ROLLBACK + AS_SYSTEM + IGNORE_RESULT,
            UNREGISTER,
            INSTALLING,
        ),
        (
            5201,
            "Register",
            PROGRAM + DEFERRED + AS_SYSTEM,
            REGISTER,
            INSTALLING,
        ),
        (6500, "AddForUser", DLL + DEFERRED, "AddForUser", INSTALLING),
        (
            6550,
            "AllowEngine",
            DLL + COMMIT + AS_SYSTEM,
            "AllowEngine",
            LAST_DONE,
        ),
    ];
    if fails {
        const FAIL: &str = "\"[System64Folder]cmd.exe\" /c exit 1";
        actions.push((
            6450,
            "Fail",
            PROGRAM + DEFERRED + AS_SYSTEM,
            FAIL,
            INSTALLING,
        ));
    }
    actions
}

/// Windows Installer 內建的動作與建議的順序。
const EXECUTE: [(&str, i32); 23] = [
    ("FindRelatedProducts", 25),
    ("LaunchConditions", 100),
    ("CostInitialize", 800),
    ("FileCost", 900),
    ("CostFinalize", 1000),
    ("InstallValidate", 1400),
    ("InstallInitialize", 1500),
    // 先移除舊的再裝新的，都在同一次安裝裡，失敗時一起復原。
    ("RemoveExistingProducts", 1501),
    ("ProcessComponents", 1600),
    ("UnpublishFeatures", 1800),
    ("RemoveRegistryValues", 2600),
    ("RemoveShortcuts", 3200),
    ("RemoveFiles", 3500),
    ("RemoveFolders", 3600),
    ("CreateFolders", 3700),
    ("InstallFiles", 4000),
    ("CreateShortcuts", 4500),
    ("WriteRegistryValues", 5000),
    ("RegisterUser", 6000),
    ("RegisterProduct", 6100),
    ("PublishFeatures", 6300),
    ("PublishProduct", 6400),
    ("InstallFinalize", 6600),
];

/// 直接打開 MSI 時的畫面階段：我們沒有自己的對話框，只做檢查。
const UI: [(&str, i32); 6] = [
    ("FindRelatedProducts", 25),
    ("LaunchConditions", 100),
    ("CostInitialize", 800),
    ("FileCost", 900),
    ("CostFinalize", 1000),
    ("ExecuteAction", 1300),
];

/// 系統管理員先把 MSI 指派給電腦（`msiexec /jm`）時用的。
const ADVERTISE: [(&str, i32); 7] = [
    ("CostInitialize", 800),
    ("CostFinalize", 1000),
    ("InstallValidate", 1400),
    ("InstallInitialize", 1500),
    ("PublishFeatures", 6300),
    ("PublishProduct", 6400),
    ("InstallFinalize", 6600),
];

const TABLES: [&str; 17] = [
    "`Property` (`Property` CHAR(72) NOT NULL, `Value` LONGCHAR NOT NULL LOCALIZABLE PRIMARY KEY `Property`)",
    "`Directory` (`Directory` CHAR(72) NOT NULL, `Directory_Parent` CHAR(72), `DefaultDir` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY `Directory`)",
    "`Component` (`Component` CHAR(72) NOT NULL, `ComponentId` CHAR(38), `Directory_` CHAR(72) NOT NULL, `Attributes` SHORT NOT NULL, `Condition` CHAR(255), `KeyPath` CHAR(72) PRIMARY KEY `Component`)",
    "`Feature` (`Feature` CHAR(38) NOT NULL, `Feature_Parent` CHAR(38), `Title` CHAR(64) LOCALIZABLE, `Description` CHAR(255) LOCALIZABLE, `Display` SHORT, `Level` SHORT NOT NULL, `Directory_` CHAR(72), `Attributes` SHORT NOT NULL PRIMARY KEY `Feature`)",
    "`FeatureComponents` (`Feature_` CHAR(38) NOT NULL, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Feature_`, `Component_`)",
    "`File` (`File` CHAR(72) NOT NULL, `Component_` CHAR(72) NOT NULL, `FileName` CHAR(255) NOT NULL LOCALIZABLE, `FileSize` LONG NOT NULL, `Version` CHAR(72), `Language` CHAR(20), `Attributes` SHORT, `Sequence` SHORT NOT NULL PRIMARY KEY `File`)",
    "`Media` (`DiskId` SHORT NOT NULL, `LastSequence` SHORT NOT NULL, `DiskPrompt` CHAR(64) LOCALIZABLE, `Cabinet` CHAR(255), `VolumeLabel` CHAR(32), `Source` CHAR(72) PRIMARY KEY `DiskId`)",
    "`Shortcut` (`Shortcut` CHAR(72) NOT NULL, `Directory_` CHAR(72) NOT NULL, `Name` CHAR(128) NOT NULL LOCALIZABLE, `Component_` CHAR(72) NOT NULL, `Target` CHAR(72) NOT NULL, `Arguments` CHAR(255), `Description` CHAR(255) LOCALIZABLE, `Hotkey` SHORT, `Icon_` CHAR(72), `IconIndex` SHORT, `ShowCmd` SHORT, `WkDir` CHAR(72) PRIMARY KEY `Shortcut`)",
    "`Registry` (`Registry` CHAR(72) NOT NULL, `Root` SHORT NOT NULL, `Key` CHAR(255) NOT NULL LOCALIZABLE, `Name` CHAR(255) LOCALIZABLE, `Value` LONGCHAR LOCALIZABLE, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Registry`)",
    "`Upgrade` (`UpgradeCode` CHAR(38) NOT NULL, `VersionMin` CHAR(20), `VersionMax` CHAR(20), `Language` CHAR(255), `Attributes` LONG NOT NULL, `Remove` CHAR(255), `ActionProperty` CHAR(72) NOT NULL PRIMARY KEY `UpgradeCode`, `VersionMin`, `VersionMax`, `Language`, `Attributes`)",
    "`LaunchCondition` (`Condition` CHAR(255) NOT NULL, `Description` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY `Condition`)",
    "`CustomAction` (`Action` CHAR(72) NOT NULL, `Type` SHORT NOT NULL, `Source` CHAR(72), `Target` CHAR(255) PRIMARY KEY `Action`)",
    "`Binary` (`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL PRIMARY KEY `Name`)",
    "`Icon` (`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL PRIMARY KEY `Name`)",
    "`InstallExecuteSequence` (`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT PRIMARY KEY `Action`)",
    "`InstallUISequence` (`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT PRIMARY KEY `Action`)",
    "`AdvtExecuteSequence` (`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT PRIMARY KEY `Action`)",
];

fn fill(
    db: &Database,
    sources: &Sources,
    folders: &[[String; 3]],
    items: &[Item],
) -> io::Result<()> {
    for table in TABLES {
        db.execute(&format!("CREATE TABLE {table}"), &[])?;
    }

    let language = LANGUAGE.to_string();
    let product_code = unique_guid("product");
    let secure = format!("{NEWER_FOUND};{OLDER_FOUND}");
    for (name, value) in [
        ("ProductCode", product_code.as_str()),
        ("ProductName", PRODUCT),
        ("ProductVersion", sources.version),
        ("ProductLanguage", &language),
        ("Manufacturer", MAKER),
        ("UpgradeCode", UPGRADE_CODE),
        ("ALLUSERS", "1"),
        ("SecureCustomProperties", &secure),
        // 預設會關掉所有載入輸入法的程式，例如瀏覽器和 Word；只停我們自己的就好。
        ("MSIRESTARTMANAGERCONTROL", "Disable"),
        // 沒有要重新開機的理由：載著舊 DLL 的程式重開之後就用新的。
        ("REBOOT", "ReallySuppress"),
        // 資料夾裡都是我們的檔案，一律換成這一版的。
        ("REINSTALLMODE", "amus"),
        // MSI 自己的那一項只能直接移除，不能先問，所以藏起來，換成 `add_uninstall_entry` 的。
        ("ARPSYSTEMCOMPONENT", "1"),
        ("ARPPRODUCTICON", "Typin.ico"),
    ] {
        db.insert(
            "Property",
            "`Property`, `Value`",
            &[Text(name), Text(value)],
        )?;
    }

    let columns = "`Directory`, `Directory_Parent`, `DefaultDir`";
    for [key, parent, name] in [
        ["TARGETDIR", "", "SourceDir"],
        ["ProgramFiles64Folder", "TARGETDIR", "."],
        ["ProgramMenuFolder", "TARGETDIR", "."],
        ["System64Folder", "TARGETDIR", "."],
        [INSTALL_FOLDER, "ProgramFiles64Folder", "Typin"],
    ] {
        db.insert("Directory", columns, &[Text(key), Text(parent), Text(name)])?;
    }
    for (i, [key, parent, name]) in folders.iter().enumerate() {
        let name = format!("DIR{i}|{name}");
        db.insert(
            "Directory",
            columns,
            &[Text(key), Text(parent), Text(&name)],
        )?;
    }

    db.insert(
        "Feature",
        "`Feature`, `Title`, `Display`, `Level`, `Attributes`",
        // 8：不能只裝一部分；16：不能「第一次使用時才安裝」。
        &[
            Text("Typin"),
            Text(PRODUCT),
            Number(1),
            Number(1),
            Number(8 + 16),
        ],
    )?;
    for (i, item) in items.iter().enumerate() {
        add_file(db, i as i32 + 1, item)?;
    }
    let component = |path: &str| {
        let item = items.iter().find(|item| item.path == path);
        item.expect("checked by build").key.as_str()
    };
    let settings = component("ime-settings.exe");
    add_uninstall_entry(db, sources.version, items, component(UNINSTALLER))?;
    db.insert(
        "Media",
        "`DiskId`, `LastSequence`, `Cabinet`",
        &[
            Number(1),
            Number(items.len() as i32),
            Text(&format!("#{CABINET}")),
        ],
    )?;
    db.insert(
        "Shortcut",
        "`Shortcut`, `Directory_`, `Name`, `Component_`, `Target`, `WkDir`",
        &[
            Text("Settings"),
            Text("ProgramMenuFolder"),
            Text(&format!("TYPIN|{SETTINGS_SHORTCUT}")),
            Text(settings),
            Text(&format!("[{INSTALL_FOLDER}]ime-settings.exe")),
            Text(INSTALL_FOLDER),
        ],
    )?;

    let columns = "`UpgradeCode`, `VersionMin`, `VersionMax`, `Attributes`, `ActionProperty`";
    const INCLUDE_MIN: i32 = 256;
    const INCLUDE_MAX: i32 = 512;
    const DETECT_ONLY: i32 = 2;
    // 同一個版本重新做過的也換掉。
    let older = [
        Text(UPGRADE_CODE),
        Text("0.0.0"),
        Text(sources.version),
        Number(INCLUDE_MIN + INCLUDE_MAX),
        Text(OLDER_FOUND),
    ];
    db.insert("Upgrade", columns, &older)?;
    let newer = [
        Text(UPGRADE_CODE),
        Text(sources.version),
        Text(""),
        Number(DETECT_ONLY),
        Text(NEWER_FOUND),
    ];
    db.insert("Upgrade", columns, &newer)?;
    for (condition, message) in [
        (
            format!("Installed OR NOT {NEWER_FOUND}"),
            "這台電腦已經有比較新的 Typin，不用再裝一次。",
        ),
        (
            "Installed OR VersionNT64 >= 603".into(),
            "Typin 需要 64 位元的 Windows 11。",
        ),
    ] {
        db.insert(
            "LaunchCondition",
            "`Condition`, `Description`",
            &[Text(&condition), Text(message)],
        )?;
    }

    db.insert(
        "Binary",
        "`Name`, `Data`",
        &[Text("Actions"), Stream(sources.actions)],
    )?;
    db.insert(
        "Icon",
        "`Name`, `Data`",
        &[Text("Typin.ico"), Stream(sources.icon)],
    )?;

    let step = |table: &str, name: &str, when: &str, sequence: i32| {
        db.insert(
            table,
            "`Action`, `Condition`, `Sequence`",
            &[Text(name), Text(when), Number(sequence)],
        )
    };
    for (table, steps) in [
        ("InstallExecuteSequence", &EXECUTE[..]),
        ("InstallUISequence", &UI[..]),
        ("AdvtExecuteSequence", &ADVERTISE[..]),
    ] {
        for &(name, sequence) in steps {
            step(table, name, "", sequence)?;
        }
    }
    let data = format!("[{INSTALL_FOLDER}]|[AppDataFolder]|[LocalAppDataFolder]");
    for (sequence, name, kind, target, when) in actions(sources.fails) {
        let add = |name: &str, kind: i32, source: &str, target: &str| {
            db.insert(
                "CustomAction",
                "`Action`, `Type`, `Source`, `Target`",
                &[Text(name), Number(kind), Text(source), Text(target)],
            )
        };
        let from_dll = kind & 63 == kind::DLL;
        add(
            name,
            kind,
            if from_dll {
                "Actions"
            } else {
                "System64Folder"
            },
            target,
        )?;
        step("InstallExecuteSequence", name, when, sequence)?;
        if from_dll {
            // 和動作同名的屬性，就是它執行時讀到的 `CustomActionData`。
            let set = format!("Set{name}");
            add(&set, kind::SET_PROPERTY, name, &data)?;
            step("InstallExecuteSequence", &set, when, 1010 + sequence % 100)?;
        }
    }
    Ok(())
}

/// 「已安裝的應用程式」裡的一項，見 <https://learn.microsoft.com/windows/win32/msi/uninstall-registry-key>。
fn add_uninstall_entry(
    db: &Database,
    version: &str,
    items: &[Item],
    component: &str,
) -> io::Result<()> {
    const LOCAL_MACHINE: i32 = 2;
    let uninstaller = format!("[{INSTALL_FOLDER}]{UNINSTALLER}");
    let kilobytes = items.iter().map(|item| item.size).sum::<u64>() / 1024;
    for (name, value) in [
        ("DisplayName", PRODUCT),
        ("DisplayVersion", version),
        ("Publisher", MAKER),
        ("DisplayIcon", &uninstaller),
        ("URLInfoAbout", HOME),
        ("InstallLocation", &format!("[{INSTALL_FOLDER}]")),
        ("UninstallString", &format!("\"{uninstaller}\"")),
        // 給不顯示畫面的工具用；和直接用 `msiexec` 移除一樣，會留著使用者的詞。
        (
            "QuietUninstallString",
            "msiexec.exe /x [ProductCode] /qn /norestart",
        ),
        // `#` 開頭是數字。
        ("EstimatedSize", &format!("#{kilobytes}")),
        ("NoModify", "#1"),
        ("NoRepair", "#1"),
    ] {
        db.insert(
            "Registry",
            "`Registry`, `Root`, `Key`, `Name`, `Value`, `Component_`",
            &[
                Text(name),
                Number(LOCAL_MACHINE),
                Text(UNINSTALL_KEY),
                Text(name),
                Text(value),
                Text(component),
            ],
        )?;
    }
    Ok(())
}

fn add_file(db: &Database, sequence: i32, item: &Item) -> io::Result<()> {
    const COMPONENT_64_BIT: i32 = 256;
    // 同一個位置的檔案在每個版本都要有同樣的識別碼。
    let id = guid(&sha256(format!("typin component {}", item.path).as_bytes()));
    db.insert(
        "Component",
        "`Component`, `ComponentId`, `Directory_`, `Attributes`, `KeyPath`",
        &[
            Text(&item.key),
            Text(&id),
            Text(&item.folder),
            Number(COMPONENT_64_BIT),
            Text(&item.key),
        ],
    )?;
    db.insert(
        "FeatureComponents",
        "`Feature_`, `Component_`",
        &[Text("Typin"), Text(&item.key)],
    )?;
    let size = i32::try_from(item.size).map_err(io::Error::other)?;
    db.insert(
        "File",
        "`File`, `Component_`, `FileName`, `FileSize`, `Version`, `Language`, `Attributes`, `Sequence`",
        &[
            Text(&item.key),
            Text(&item.key),
            Text(&format!("{}|{}", item.key, item.name())),
            Number(size),
            Text(&item.version[0]),
            Text(&item.version[1]),
            // 512：這個檔案壞了，安裝就算失敗。
            Number(512),
            Number(sequence),
        ],
    )
}

fn unique_guid(what: &str) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap_or_default().as_nanos();
    guid(&sha256(
        format!("typin {what} {now} {}", std::process::id()).as_bytes(),
    ))
}

fn guid(hash: &Hash) -> String {
    let hex = |range: std::ops::Range<usize>| -> String {
        hash[range].iter().map(|b| format!("{b:02X}")).collect()
    };
    format!(
        "{{{}-{}-{}-{}-{}}}",
        hex(0..4),
        hex(4..6),
        hex(6..8),
        hex(8..10),
        hex(10..16)
    )
}

use Cell::{Number, Stream, Text};

/// 一格資料。空字串就是 NULL。
enum Cell<'a> {
    Text(&'a str),
    Number(i32),
    Stream(&'a Path),
}

struct Handle(MSIHANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: handle 是我們開的，只關一次。
        unsafe { MsiCloseHandle(self.0) };
    }
}

struct Database(Handle);

impl Database {
    fn create(path: &Path) -> io::Result<Self> {
        let mut handle = 0;
        // SAFETY: 路徑以 0 結尾；`MSIDBOPEN_CREATE` 是規定的特殊值。
        let result =
            unsafe { MsiOpenDatabaseW(wide_path(path)?.as_ptr(), MSIDBOPEN_CREATE, &mut handle) };
        check(result, || path.display().to_string())?;
        Ok(Self(Handle(handle)))
    }

    fn import(&self, file: &Path) -> io::Result<()> {
        let folder = wide_path(file.parent().unwrap_or(Path::new(".")))?;
        let name = wide(&file.file_name().unwrap_or_default().to_string_lossy());
        // SAFETY: 字串都以 0 結尾。
        let result = unsafe { MsiDatabaseImportW(self.0.0, folder.as_ptr(), name.as_ptr()) };
        check(result, || file.display().to_string())
    }

    fn insert(&self, table: &str, columns: &str, cells: &[Cell]) -> io::Result<()> {
        let marks = vec!["?"; cells.len()].join(", ");
        let query = format!("INSERT INTO `{table}` ({columns}) VALUES ({marks})");
        self.execute(&query, cells)
    }

    fn execute(&self, query: &str, cells: &[Cell]) -> io::Result<()> {
        let what = || {
            let first = cells.iter().find_map(|cell| match cell {
                Text(text) => Some(*text),
                _ => None,
            });
            format!("{query}（{}）", first.unwrap_or_default())
        };
        // SAFETY: 字串都以 0 結尾，欄位編號在範圍內；handle 用完由 `Handle` 關閉。
        unsafe {
            let record = Handle(MsiCreateRecord(cells.len() as u32));
            for (i, cell) in cells.iter().enumerate() {
                let field = i as u32 + 1;
                let result = match cell {
                    Text(text) => MsiRecordSetStringW(record.0, field, wide(text).as_ptr()),
                    Number(n) => MsiRecordSetInteger(record.0, field, *n),
                    Stream(path) => MsiRecordSetStreamW(record.0, field, wide_path(path)?.as_ptr()),
                };
                check(result, what)?;
            }
            let mut view = 0;
            let result = MsiDatabaseOpenViewW(self.0.0, wide(query).as_ptr(), &mut view);
            check(result, what)?;
            let view = Handle(view);
            check(MsiViewExecute(view.0, record.0), what)
        }
    }

    fn summarize(&self, package_code: &str) -> io::Result<()> {
        const SHORT: u32 = 2;
        const LONG: u32 = 3;
        const TEXT: u32 = 30;
        let template = format!("x64;{LANGUAGE}");
        let numbers: BTreeMap<u32, (u32, i32)> = [
            (1, (SHORT, CODE_PAGE)),
            // 需要的 Windows Installer 版本：5.0。
            (14, (LONG, 500)),
            // 長檔名、檔案都在壓縮檔裡。
            (15, (LONG, 2)),
            // 建議以唯讀開啟。
            (19, (LONG, 2)),
        ]
        .into();
        let texts = [
            (2, "Installation Database"),
            (3, PRODUCT),
            (4, MAKER),
            (5, "Installer"),
            (7, template.as_str()),
            (9, package_code),
            (18, "Typin"),
        ];
        // SAFETY: 字串都以 0 結尾，型別和每個屬性規定的一樣。
        unsafe {
            let mut summary = 0;
            let count = (numbers.len() + texts.len()) as u32;
            let result = MsiGetSummaryInformationW(self.0.0, std::ptr::null(), count, &mut summary);
            check(result, || "summary".into())?;
            let summary = Handle(summary);
            let set = |id: u32, kind: u32, number: i32, text: &str| {
                let text = wide(text);
                let none = std::ptr::null_mut();
                let result =
                    MsiSummaryInfoSetPropertyW(summary.0, id, kind, number, none, text.as_ptr());
                check(result, || format!("summary {id}"))
            };
            for (id, (kind, number)) in numbers {
                set(id, kind, number, "")?;
            }
            for (id, text) in texts {
                set(id, TEXT, 0, text)?;
            }
            check(MsiSummaryInfoPersist(summary.0), || "summary".into())
        }
    }

    fn commit(&self) -> io::Result<()> {
        // SAFETY: handle 有效。
        check(unsafe { MsiDatabaseCommit(self.0.0) }, || "commit".into())
    }
}

fn check(result: u32, what: impl FnOnce() -> String) -> io::Result<()> {
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::from_raw_os_error(result as i32);
    Err(io::Error::new(error.kind(), format!("{}：{error}", what())))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let path: PathBuf = std::path::absolute(path)?;
    Ok(wide(&path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
        MSIDBOPEN_READONLY, MsiRecordGetStringW, MsiViewFetch,
    };

    fn read(msi: &Path, query: &str) -> Vec<String> {
        let mut rows = Vec::new();
        unsafe {
            let mut db = 0;
            let path = wide_path(msi).unwrap();
            assert_eq!(
                MsiOpenDatabaseW(path.as_ptr(), MSIDBOPEN_READONLY, &mut db),
                0
            );
            let db = Handle(db);
            let mut view = 0;
            assert_eq!(
                MsiDatabaseOpenViewW(db.0, wide(query).as_ptr(), &mut view),
                0
            );
            let view = Handle(view);
            assert_eq!(MsiViewExecute(view.0, 0), 0);
            let mut record = 0;
            while MsiViewFetch(view.0, &mut record) == 0 {
                let record = Handle(record);
                let mut buffer = [0u16; 512];
                let mut len = 512;
                assert_eq!(
                    MsiRecordGetStringW(record.0, 1, buffer.as_mut_ptr(), &mut len),
                    0
                );
                rows.push(String::from_utf16_lossy(&buffer[..len as usize]));
            }
        }
        rows
    }

    #[test]
    fn the_package_holds_every_file_and_keeps_chinese_text() {
        let dir = std::env::temp_dir().join(format!("typin-msi-中文-{}", std::process::id()));
        let files = dir.join("files");
        std::fs::create_dir_all(files.join("packs/slang-words")).unwrap();
        std::fs::write(files.join("packs/slang-words/slang.txt"), "母湯").unwrap();
        for name in REQUIRED {
            std::fs::write(files.join(name), name).unwrap();
        }
        let extra = dir.join("extra");
        std::fs::write(&extra, "x").unwrap();
        let sources = Sources {
            files: &files,
            actions: &extra,
            icon: &extra,
            version: "1.2.3",
            fails: false,
        };
        let msi = dir.join("Typin.msi");
        build(&sources, &msi).unwrap();

        let names = read(&msi, "SELECT `FileName` FROM `File`");
        assert_eq!(names.len(), REQUIRED.len() + 1);
        assert!(names.iter().any(|name| name.ends_with("|slang.txt")));
        let product = "SELECT `Value` FROM `Property` WHERE `Property` = 'ProductName'";
        assert_eq!(read(&msi, product), [PRODUCT]);
        let command = "SELECT `Value` FROM `Registry` WHERE `Name` = 'UninstallString'";
        assert_eq!(
            read(&msi, command),
            ["\"[INSTALLFOLDER]ime-uninstaller.exe\""]
        );
        let first = read(&msi, "SELECT `ComponentId` FROM `Component`");
        let code = "SELECT `Value` FROM `Property` WHERE `Property` = 'ProductCode'";
        let first_code = read(&msi, code);

        build(&sources, &msi).unwrap();
        assert_eq!(read(&msi, "SELECT `ComponentId` FROM `Component`"), first);
        assert_ne!(read(&msi, code), first_code);

        std::fs::remove_file(files.join("reranker.bin.NOTICE.txt")).unwrap();
        let error = build(&sources, &msi).unwrap_err().to_string();
        assert!(error.contains("reranker.bin.NOTICE.txt"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn versions_are_read_from_programs_only() {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let [version, language] = file_version(&system.join("notepad.exe")).unwrap();
        assert_eq!(version.split('.').count(), 4, "{version}");
        assert!(!language.is_empty());
        let none = file_version(&system.join("drivers/etc/hosts")).unwrap();
        assert_eq!(none, [String::new(), String::new()]);
    }

    #[test]
    fn a_rollback_comes_before_what_it_undoes() {
        let mut names: Vec<_> = actions(true).into_iter().map(|a| (a.0, a.1)).collect();
        names.sort_unstable();
        let at = |name: &str| names.iter().position(|(_, n)| *n == name).unwrap();
        assert!(at("UndoStopRunning") < at("StopRunning"));
        assert!(at("UndoRegister") < at("Register"));
        assert!(at("UndoAddForUser") < at("WriteUserIcon"));
        assert!(at("UndoRemoveForUser") < at("RemoveForUser"));
        assert!(at("Fail") < at("AddForUser"), "失敗時還沒動到使用者的詞庫");
    }
}
