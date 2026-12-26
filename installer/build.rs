use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=web");
    assert!(
        Path::new("web/js/main.js").exists(),
        "還沒有編譯畫面的 TypeScript；先在 settings/ 執行 npm ci 與 npm run build"
    );
    embed_payload();
    tauri_build::build();
}

/// `TYPIN_PAYLOAD` 是放著 MSI 與主題詞庫的資料夾（`scripts/build-installer.ps1`），整個包進執行檔。
/// 沒有給就是開發用的：看得到畫面，但裝不了程式檔。
fn embed_payload() {
    println!("cargo:rerun-if-env-changed=TYPIN_PAYLOAD");
    let folder = std::env::var("TYPIN_PAYLOAD").ok();
    let bytes = |name: &str| match &folder {
        Some(folder) => {
            let path = std::path::absolute(Path::new(folder).join(name)).unwrap();
            println!("cargo:rerun-if-changed={}", path.display());
            format!("Some(include_bytes!({path:?}))")
        }
        None => "None".into(),
    };
    let code = format!(
        "const MSI: Option<&[u8]> = {};\nconst PACKS: Option<&[u8]> = {};\n",
        bytes("Typin.msi"),
        bytes("packs.cab")
    );
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("payload.rs"), code).unwrap();
}
