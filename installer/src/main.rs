//! 安裝與首次使用的視窗；用法見 `src/install.rs`。
#![windows_subsystem = "windows"]

fn main() {
    installer::install::main();
}
