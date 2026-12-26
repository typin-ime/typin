//! 發布資料更新：把詞庫、模型與官方主題詞庫收進一個資料夾，附上簽過章的清單。
//!
//! 更新程序只認得這樣做出來的發布（`docs/releasing-data.md`）。

use std::io;
use std::path::Path;

use ime_learn::{BUNDLED_SERIAL, PackStore};
use ime_update::crypto::{PrivateKey, PublicKey};
use ime_update::{Entry, MANIFEST, Manifest, PackFile, RELEASE_KEYS};

/// 每次都要發布的資料檔。授權要求附上的 NOTICE 也在裡面。
const DATA: [&str; 9] = [
    "base.dict",
    "base.dict.NOTICE.txt",
    "reranker.bin",
    "reranker.bin.NOTICE.txt",
    "symbols.txt",
    "symbols.NOTICE.txt",
    "emoji.txt",
    "emoji-picks.txt",
    "emoji.NOTICE.txt",
];

/// 產生一把新的私鑰存到 `path`，回傳公鑰。已經有檔案就不動它：蓋掉就再也簽不了更新。
pub fn new_key(path: &Path) -> io::Result<PublicKey> {
    use io::Write;
    let key = PrivateKey::generate()?;
    let mut file = std::fs::File::create_new(path)?;
    writeln!(file, "{}", key.to_secret_text())?;
    file.sync_all()?;
    Ok(key.public())
}

pub fn read_key(path: &Path) -> io::Result<PrivateKey> {
    let text = std::fs::read_to_string(path)?;
    let key = text.trim().parse();
    key.map_err(|e| io::Error::other(format!("{}：{e}", path.display())))
}

/// 正式的程式認不認得這把公鑰簽的更新。
pub fn is_release_key(key: &PublicKey) -> bool {
    RELEASE_KEYS.iter().any(|k| k.parse().as_ref() == Ok(key))
}

/// 把 `data` 裡的資料檔和 `packs` 裡每個群組的主題詞庫放進 `out`，簽好清單。
/// `out` 必須是空的或不存在，裡面的每個檔案都要上傳。
pub fn build(
    data: &Path,
    packs: &Path,
    serial: u64,
    key: &PrivateKey,
    out: &Path,
) -> io::Result<Manifest> {
    std::fs::create_dir_all(out)?;
    if std::fs::read_dir(out)?.next().is_some() {
        return Err(io::Error::other(format!("{} 不是空的", out.display())));
    }
    let add = |path: &Path| -> io::Result<Entry> {
        let failed = |e: io::Error| io::Error::new(e.kind(), format!("{}：{e}", path.display()));
        let bytes = std::fs::read(path).map_err(failed)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // 名稱在發布裡是平的，兩個資料夾裡不能有同名的檔案。
        let mut file = std::fs::File::create_new(out.join(&*name)).map_err(failed)?;
        io::Write::write_all(&mut file, &bytes)?;
        Ok(Entry::new(&name, &bytes))
    };

    let mut manifest = Manifest {
        serial,
        ..Manifest::default()
    };
    for name in DATA {
        manifest.files.push(add(&data.join(name))?);
    }
    let mut groups: Vec<_> = std::fs::read_dir(packs)?
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<_>>()?;
    groups.retain(|path| path.is_dir());
    groups.sort();
    for group in groups {
        let name = group.file_name().unwrap_or_default().to_string_lossy();
        let store = PackStore::open(&group);
        for entry in store.list() {
            // 資料夾裡還有整理用的清單，不屬於任何群組。
            if entry.pack.is_ok_and(|pack| !pack.meta.group.is_empty()) {
                manifest.packs.push(PackFile {
                    group: name.clone().into_owned(),
                    file: add(&store.path(&entry.id))?,
                });
            }
        }
        let notice = add(&group.join(format!("{name}.NOTICE.txt")))?;
        manifest.files.push(notice);
    }

    let signed = manifest.sign(key)?;
    let opened = Manifest::open(signed.as_bytes(), &[key.public()]);
    if opened.as_ref() != Ok(&manifest) {
        return Err(io::Error::other("簽好的清單驗不過"));
    }
    std::fs::write(out.join(MANIFEST), signed)?;
    std::fs::write(out.join(BUNDLED_SERIAL), format!("{serial}\n"))?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let name = format!("typin-release-{tag}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_release_has_every_listed_file_and_nothing_else() {
        let dir = Dir::new("build");
        for name in DATA {
            dir.write(&format!("data/{name}"), name);
        }
        dir.write("data/other.bin", "不發布");
        let pack = "# 名稱：薩爾達\n# 群組：動漫\n林克 ㄌㄧㄣˊ ㄎㄜˋ\n";
        dir.write("packs/anime/anime-zelda.txt", pack);
        dir.write("packs/anime/anime.NOTICE.txt", "出處");
        dir.write("packs/anime/anime.readings.txt", "林克 ㄌㄧㄣˊ ㄎㄜˋ\n");
        let key = PrivateKey::generate().unwrap();
        let build = |out: &str| {
            build(
                &dir.0.join("data"),
                &dir.0.join("packs"),
                2026122601,
                &key,
                &dir.0.join(out),
            )
        };
        let manifest = build("out").unwrap();
        assert_eq!(manifest.packs.len(), 1);
        assert_eq!(manifest.packs[0].file.name, "anime-zelda.txt");
        let listed = manifest.files.iter();
        let listed = listed.chain(manifest.packs.iter().map(|p| &p.file));
        let mut names: Vec<String> = listed.map(|e| e.name.clone()).collect();
        for entry in &manifest.files {
            let bytes = std::fs::read(dir.0.join("out").join(&entry.name)).unwrap();
            assert!(entry.matches(&bytes));
        }
        names.extend([MANIFEST.into(), BUNDLED_SERIAL.into()]);
        names.sort();
        let mut written: Vec<String> = std::fs::read_dir(dir.0.join("out"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        written.sort();
        assert_eq!(written, names);
        assert!(names.contains(&"anime.NOTICE.txt".to_owned()));

        assert!(build("out").is_err(), "不和上一次的混在一起");
        std::fs::remove_file(dir.0.join("packs/anime/anime.NOTICE.txt")).unwrap();
        assert!(build("no-notice").is_err(), "沒有授權說明不能發布");
    }

    #[test]
    fn a_key_is_never_overwritten() {
        let dir = Dir::new("key");
        let path = dir.0.join("key.txt");
        let public = new_key(&path).unwrap();
        assert!(read_key(&path).unwrap().public() == public);
        assert!(new_key(&path).is_err());
        assert!(read_key(&path).unwrap().public() == public);
        assert!(!is_release_key(&public));
    }

    #[test]
    fn the_release_keys_can_be_read() {
        for key in RELEASE_KEYS {
            assert!(is_release_key(&key.parse().unwrap()));
        }
    }
}
