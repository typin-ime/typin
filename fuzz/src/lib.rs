//! 讓 Windows（MSVC）不開 ASAN 也能連結 fuzz target。
//!
//! 覆蓋率計數器放在固定名稱的區段裡，開頭與結尾的符號在 Linux 由連結器產生，在 MSVC 由
//! ASAN 的執行期程式庫提供。我們用 `--sanitizer none`，所以自己定義，內容照抄 compiler-rt 的
//! `sanitizer_coverage_win_sections.cpp`：連結器依 `$` 之後的名稱排序，計數器排在 A 與 Z 之間。
//!
//! 這個 crate 不能有函式：函式會被插樁而參考同名的符號，和這裡的定義衝突。

#[cfg(windows)]
mod sections {
    macro_rules! boundary {
        ($name:ident, $section:literal) => {
            #[used]
            #[unsafe(no_mangle)]
            #[unsafe(link_section = $section)]
            #[allow(non_upper_case_globals)]
            static mut $name: u64 = 0;
        };
    }
    boundary!(__start___sancov_cntrs, ".SCOV$CA");
    boundary!(__stop___sancov_cntrs, ".SCOV$CZ");
    boundary!(__start___sancov_pcs, ".SCOVP$A");
    boundary!(__stop___sancov_pcs, ".SCOVP$Z");
}
