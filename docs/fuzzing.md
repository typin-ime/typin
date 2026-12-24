# Fuzzing

依 [ADR 0013](adr/0013-stability-and-resource-gates.md)，任意輸入都不得讓程式 panic。有兩個 target：

| Target | 輸入 | 檢查 |
|---|---|---|
| `composer` | 按鍵序列，穿插切換模式、重置、周邊文字、重新轉換選取的文字與過幾天 | 不 panic；`accepts` 和實際處理一致；游標、候選與音節數都在範圍內 |
| `protocol` | IPC 位元組，當成請求、回應與一串框 | 不 panic；讀得懂的訊息重新編碼後內容相同；薄殼的版面計算不超出範圍 |

本體在 `crates/fuzz`（輸入格式見 `composer.rs` 的 `Input::step`），`fuzz/` 只是 cargo-fuzz 的薄殼。

## 執行

```powershell
cargo install cargo-fuzz --version 0.13.2 --locked
cargo fuzz run --sanitizer none --jobs 4 composer fuzz/corpus/composer fuzz/seeds/composer -- -max_total_time=60 -max_len=128
```

第一個資料夾是輸出：fuzzer 會把新輸入寫進去，所以不要直接給 `fuzz/seeds/...`。`--sanitizer none` 讓穩定版工具鏈就能用，Windows 也可以；這兩個 target 都是安全的 Rust，用不到 ASAN。

CI 每個 PR 各跑 90 秒，一有 panic、卡住超過 20 秒或記憶體用盡就失敗，並把那個輸入存成 artifact。

## 找到 panic 時

1. 縮小輸入：`cargo fuzz tmin --sanitizer none <target> <檔案>`。
2. 把檔案放進 `fuzz/regressions/<target>/`，檔名寫出問題是什麼。`cargo test -p ime-fuzz` 會重播，這時應該失敗。
3. 修好，讓測試通過，和輸入檔一起提交。

`fuzz/seeds/` 是手寫的起點，一般測試也會重播。新增按鍵行為或 IPC 訊息時，補一個走到那裡的種子。
