//! 安裝與移除的視窗。兩個執行檔共用畫面、Windows Installer 的呼叫方式與這個 crate 的其他部分，
//! 只有安裝檔裡包著要安裝的東西。

mod choices;
pub mod install;
mod msi;
mod package;
mod payload;
pub mod remove;
mod window;

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// 漏掉的字會用系統字型畫，混在一起不好看。
    #[test]
    fn the_font_has_every_character_on_the_screens() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let have = std::fs::read_to_string(root.join("charset.txt")).unwrap();
        for (folder, extension) in [("ts", "ts"), ("web", "html"), ("src", "rs")] {
            for entry in std::fs::read_dir(root.join(folder)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|e| e != extension) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let lines = text.lines().filter(|line| !line.contains("<!--"));
                let shown = lines.flat_map(|line| line.split("//").next().unwrap().chars());
                let missing: String = shown.filter(|c| !have.contains(*c)).collect();
                let path = path.display();
                assert!(
                    missing.is_empty(),
                    "{path}：{missing}，請執行 scripts/subset-installer-font.py"
                );
            }
        }
    }
}
