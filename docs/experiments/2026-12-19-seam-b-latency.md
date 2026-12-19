# Seam B 按鍵往返延遲

日期：2026-12-19
問題：TSF 薄殼經 named pipe 問引擎程序，一個按鍵的往返是否在 ADR 0003 的預算（< 0.1 ms）內？

## 量法

`crates/engine/tests/seam_b.rs` 啟動真的 `ime-engine` 程序，假客戶端經 named pipe 送按鍵，計時「送出請求到收到回應」。

```powershell
cargo test --release -p ime-engine --test seam_b latency -- --nocapture
```

- **IPC 往返**：送 `TestKey`。引擎只查一下狀態，幾乎不做事，所以量到的就是協定編解碼與 pipe 的成本。這才是 ADR 0003 預算的對象。
- **按鍵往返（測試詞庫）**：送 `Key`，詞庫只有幾個詞。
- **按鍵往返（真實詞庫）**：送 `Key`，用 `data/base.dict`，打兩句 11–12 音節的長句。它包含整句重算的解碼成本，句子越長越慢。

機器：開發機，Windows 11，release build。測試和引擎跑在同一台機器上，其他程式照常開著。

## 結果

| 項目 | p50 | p99 |
|---|---|---|
| IPC 往返（TestKey） | 10.2 µs | 21.7 µs |
| 按鍵往返（測試詞庫） | 13.3 µs | 30.0 µs |
| 按鍵往返（真實詞庫，長句） | 13.1 µs | 84.4 µs |

debug build 的數字約慢一倍（真實詞庫 p99 約 1 ms），量延遲時一律用 `--release`。

## 結論

- IPC 本身的 p99 約 22 µs，在 0.1 ms 預算內，還有約 4.5 倍的餘裕。
- 連解碼一起算，p99 也在 0.1 ms 內。這個 p99 主要來自長句末端的整句重算（`ime-bench run` 量到的組字狀態機 p99 約 60 µs），不是 IPC。
- CI 機器的負載不穩定，測試裡只用 p50 < 1 ms 擋明顯的退化，不拿 0.1 ms 當門檻。
