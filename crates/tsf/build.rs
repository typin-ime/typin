fn main() {
    println!("cargo:rerun-if-changed=resources/profile.rc");
    println!("cargo:rerun-if-changed=resources/bopomofo.ico");
    embed_resource::compile_for_cdylib("resources/profile.rc", embed_resource::NONE)
        .manifest_required()
        .expect("無法編譯輸入法圖示");
}
