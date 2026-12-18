# 候選窗用 Rust 原生繪製，設定介面用 Tauri

候選窗在打字的關鍵路徑上，以 Rust 透過 `windows` crate 呼叫 Win32 + Direct2D/DirectWrite 自行繪製，目標一個 frame 內重繪。設定介面是獨立程序、對延遲不敏感，重點是質感與開發速度，因此用 Tauri（後端 Rust、畫面 HTML/CSS/TypeScript、WebView2）。

## Considered Options

- **Slint**：純 Rust、有 Fluent 風格，但大型詞庫表格與搜尋等元件需自行補足；若日後強烈要求全 Rust，這是首選替代。
- **egui / iced**：難以做出像系統內建程式的質感。
