//! 檢查一次更新：下載清單、驗章、下載不一樣的檔案，全部對得上才安裝。

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use ime_learn::{DataFiles, PackStore, install_data, remove_old_data};
use ime_update::crypto::PublicKey;
use ime_update::{Entry, MANIFEST, MAX_MANIFEST, Manifest, Outcome, Rejected};

use crate::net;

pub struct Updater<'a> {
    /// 檔案都在這個網址底下，結尾沒有 `/`。
    pub from: String,
    pub keys: Vec<PublicKey>,
    pub files: DataFiles,
    pub updates: PathBuf,
    pub packs: PackStore,
    /// 自動更新還開著嗎；下載途中也會一直問。
    pub wanted: &'a dyn Fn() -> bool,
    /// 下載了多少，0 到 1。
    pub progress: &'a dyn Fn(f64),
}

/// 沒有做完的原因。
#[derive(Debug)]
pub enum Stopped {
    /// 使用者中途關掉了。
    TurnedOff,
    Failed(Outcome, String),
}

/// 同一個群組的主題詞庫檔。
type Group<'a> = (&'a str, Vec<&'a Entry>);

impl Updater<'_> {
    pub fn run(&self) -> Result<Outcome, Stopped> {
        let manifest = self.get(MANIFEST, MAX_MANIFEST, &|_| ())?;
        let manifest = Manifest::open(&manifest, &self.keys).map_err(|why| match why {
            Rejected::NewerFormat => {
                Stopped::Failed(Outcome::NeedsNewerProgram, "清單的格式比較新".into())
            }
            Rejected::Signature | Rejected::Malformed => {
                Stopped::Failed(Outcome::Rejected, format!("清單不能用：{why:?}"))
            }
        })?;
        let set = self.files.current();
        // 比現在舊的不裝：有人可能拿以前簽過的清單，想換回有問題的舊資料。
        if manifest.serial < set.serial() {
            return Ok(Outcome::UpToDate);
        }

        let files: Vec<&Entry> = (manifest.files.iter())
            .filter(|entry| !is_same(entry, &set.path(&entry.name)))
            .collect();
        let groups = self.changed_groups(&manifest);
        let packs = groups.iter().flat_map(|(_, files)| files);
        let packs = packs.filter(|entry| !is_same(entry, &self.pack_path(entry)));
        let wanted: Vec<&Entry> = files.iter().chain(packs).copied().collect();
        let same = files.is_empty() && groups.is_empty();
        if same && manifest.serial == set.serial() {
            remove_old_data(&self.updates);
            return Ok(Outcome::UpToDate);
        }
        let downloaded = self.download(&wanted)?;

        let not_saved = |e: io::Error| Stopped::Failed(Outcome::NotSaved, e.to_string());
        if !(self.wanted)() {
            return Err(Stopped::TurnedOff);
        }
        for (name, entries) in &groups {
            self.install_group(name, entries, &downloaded)
                .map_err(not_saved)?;
        }
        // 最後才換編號：前面失敗的話，下次還會再試。
        install_data(&self.updates, manifest.serial, |to| {
            for entry in &manifest.files {
                let to = to.join(&entry.name);
                if let Some(bytes) = downloaded.get(entry.name.as_str()) {
                    std::fs::write(to, bytes)?;
                } else if let Some(from) = set.updated(&entry.name) {
                    std::fs::hard_link(&from, &to)
                        .or_else(|_| std::fs::copy(&from, &to).map(drop))?;
                }
            }
            Ok(())
        })
        .map_err(not_saved)?;
        Ok(if same {
            Outcome::UpToDate
        } else {
            Outcome::Updated
        })
    }

    /// 有檔案不一樣的群組，連同裡面沒變的檔案：安裝時要整組一起。
    fn changed_groups<'m>(&self, manifest: &'m Manifest) -> Vec<Group<'m>> {
        let mut groups: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for pack in &manifest.packs {
            groups.entry(&pack.group).or_default().push(&pack.file);
        }
        let changed = |files: &Vec<&Entry>| files.iter().any(|f| !is_same(f, &self.pack_path(f)));
        groups.into_iter().filter(|(_, f)| changed(f)).collect()
    }

    fn pack_path(&self, entry: &Entry) -> PathBuf {
        self.packs
            .path(entry.name.strip_suffix(".txt").unwrap_or(&entry.name))
    }

    /// 全部下載並核對完才回傳；沒核對過的不會寫進磁碟。
    fn download<'m>(&self, wanted: &[&'m Entry]) -> Result<BTreeMap<&'m str, Vec<u8>>, Stopped> {
        let total = wanted.iter().map(|e| e.size).sum::<usize>().max(1);
        let mut before = 0;
        let mut downloaded = BTreeMap::new();
        for &entry in wanted {
            let progress = |done| (self.progress)((before + done) as f64 / total as f64);
            let bytes = self.get(&entry.name, entry.size, &progress)?;
            if !entry.matches(&bytes) {
                return Err(Stopped::Failed(
                    Outcome::Rejected,
                    format!("{} 和簽過的清單對不上", entry.name),
                ));
            }
            before += entry.size;
            downloaded.insert(entry.name.as_str(), bytes);
        }
        Ok(downloaded)
    }

    fn get(&self, name: &str, limit: usize, progress: &dyn Fn(usize)) -> Result<Vec<u8>, Stopped> {
        // 連線之前也要問：關著就一個連線都不能有。
        let turned_off = Cell::new(!(self.wanted)());
        if turned_off.get() {
            return Err(Stopped::TurnedOff);
        }
        let go_on = |done| {
            progress(done);
            turned_off.set(!(self.wanted)());
            !turned_off.get()
        };
        net::get(&format!("{}/{name}", self.from), limit, &go_on).map_err(|e| {
            if turned_off.get() {
                Stopped::TurnedOff
            } else {
                Stopped::Failed(Outcome::Offline, format!("{name}：{e}"))
            }
        })
    }

    /// 裝好一個群組，已經有的維持原本的開關；新的群組是關著的，使用者想用再開。
    fn install_group(
        &self,
        name: &str,
        entries: &[&Entry],
        downloaded: &BTreeMap<&str, Vec<u8>>,
    ) -> io::Result<()> {
        let staging = self.updates.join("staging");
        let _ = std::fs::remove_dir_all(&staging);
        let dir = staging.join(name);
        std::fs::create_dir_all(&dir)?;
        let filled = entries.iter().try_for_each(|entry| {
            let to = dir.join(&entry.name);
            match downloaded.get(entry.name.as_str()) {
                Some(bytes) => std::fs::write(to, bytes),
                None => std::fs::copy(self.pack_path(entry), to).map(drop),
            }
        });
        let installed = filled.and_then(|()| self.packs.install_group(&dir));
        let _ = std::fs::remove_dir_all(&staging);
        installed.map(drop)
    }
}

/// `path` 已經是清單上的那一份。大小不同就不必讀內容。
fn is_same(entry: &Entry, path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() == entry.size as u64)
        && std::fs::read(path).is_ok_and(|bytes| entry.matches(&bytes))
}
