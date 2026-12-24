//! Fuzz target 的本體（ADR 0013）：任意位元組進來，任何 panic 都是要修的問題。
//!
//! 和 fuzzer 分開，`cargo test` 才能用穩定版工具鏈重播 `fuzz/regressions/` 裡的輸入。
//! 執行方式見 `docs/fuzzing.md`。

mod composer;
mod protocol;

pub use composer::composer;
pub use protocol::protocol;

/// Panic 時改用 C 的 `abort` 結束。
///
/// libfuzzer-sys 用 `std::process::abort`，在 Windows 是 `__fastfail`，libFuzzer 攔不到，
/// 讓程式 panic 的輸入就不會存下來。C 的 `abort` 會先送出 libFuzzer 有接的 SIGABRT。
pub fn save_input_on_panic() {
    #[cfg(windows)]
    {
        unsafe extern "C" {
            safe fn abort() -> !;
        }
        // 先拿掉 libfuzzer-sys 裝的，回到預設的處理。
        drop(std::panic::take_hook());
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            abort();
        }));
    }
}
