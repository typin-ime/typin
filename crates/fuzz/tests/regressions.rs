//! 重播 `fuzz/` 裡的種子與找到過的 crash 輸入；新的 crash 輸入放進 `fuzz/regressions/` 就會跑到。

use std::path::{Path, PathBuf};

/// 平行重播 `fuzz/{seeds,regressions}/<name>/` 裡的每個檔案。
fn replay(name: &str, target: fn(&[u8])) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz");
    let files: Vec<PathBuf> = ["seeds", "regressions"]
        .iter()
        .flat_map(|kind| std::fs::read_dir(root.join(kind).join(name)).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!files.is_empty(), "沒有任何輸入，路徑錯了？");
    let failed: Vec<&PathBuf> = std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .iter()
            .map(|path| {
                let data = std::fs::read(path).unwrap();
                (path, scope.spawn(move || target(&data)))
            })
            .collect();
        runs.into_iter()
            .filter_map(|(path, run)| run.join().is_err().then_some(path))
            .collect()
    });
    assert!(failed.is_empty(), "這些輸入讓程式 panic：{failed:#?}");
}

#[test]
fn composer_inputs_do_not_panic() {
    replay("composer", ime_fuzz::composer);
}

#[test]
fn protocol_inputs_do_not_panic() {
    replay("protocol", ime_fuzz::protocol);
}
