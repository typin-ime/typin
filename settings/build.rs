fn main() {
    println!("cargo:rerun-if-changed=web");
    assert!(
        std::path::Path::new("web/js/main.js").exists(),
        "還沒有編譯畫面的 TypeScript；先在 settings/ 執行 npm ci 與 npm run build"
    );
    tauri_build::build();
}
