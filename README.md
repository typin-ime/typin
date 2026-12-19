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

### 詞庫

基礎模型詞庫由新酷音的 v4 詞庫資料轉換而來，資料與產物都在被 gitignore 的 `data/` 底下：

```powershell
./scripts/fetch-libchewing-data.ps1
cargo run --release -p ime-tools -- build-dict --rev 6edeee888a5f555e5f3a8dd68ecfbd299d6b8591
cargo run --release -p ime-bench -- lookup ㄋㄧˇ ㄏㄠˇ
cargo run --release -p ime-bench -- type "su3cl3"
```

`type` 走完整的組字狀態機（大千按鍵 → 音節 → 整句首選 → Enter 送出），並在 stderr 印出斷詞與每鍵延遲。

`build-dict` 會同時寫出 `data/base.dict.NOTICE.txt`（授權與出處），詞庫檔散佈時必須附上。

### 評測

影響選字的變更都要附評測分數（ADR 0008）。先產生自動標註集，再跑評測：

```powershell
./scripts/fetch-corpora.ps1
cargo run --release -p ime-tools -- build-gold --rev eb757bc1ce32738596303261bf65d5d6e0c83624
cargo run --release -p ime-bench -- run --out data/bench/after.json --baseline data/bench/before.json
```

評測句格式、黃金集與自動標註集的差別、指標怎麼算，見 [gold/README.md](gold/README.md)。

## 授權

引擎程式碼：MIT OR Apache-2.0。詞庫與模型資料另行授權（見 [ADR 0002](docs/adr/0002-separate-engine-and-data-licensing.md)）。
