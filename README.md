# Typin

一個以「整句一次對」為目標、完全離線、懂上下文的注音輸入法。Windows 優先，核心以 Rust 撰寫。

- 願景、北極星指標與里程碑：[docs/vision.md](docs/vision.md)
- 關鍵決策：[docs/adr/](docs/adr/)
- 專案用語：[GLOSSARY.md](GLOSSARY.md)

## 結構

```
crates/
  core/     音節、鍵盤配列、網格、解碼（純邏輯，不碰平台與 I/O）
  neural/   小型語言模型推論（INT8、KV cache）
  learn/    使用者層：計數、修正、衰減、上限
  engine/   常駐引擎程序：IPC、狀態機、載入模型與詞庫
  tsf/      Windows TSF 薄殼 DLL 與候選窗
  bench/    評測基準 CLI
  tools/    資料管線：語料清洗、G2P、詞頻、模型匯出
```

## 開發

```powershell
cargo test --workspace
cargo run -p ime-bench -- keys "su3cl3"
```

## 授權

引擎程式碼：MIT OR Apache-2.0。詞庫與模型資料另行授權（見 [ADR 0002](docs/adr/0002-separate-engine-and-data-licensing.md)）。
