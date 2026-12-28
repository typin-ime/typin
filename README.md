<p align="center"><img src="settings/web/logo.svg" width="72" alt=""></p>
<h1 align="center">Typin</h1>
<p align="center">離線、輕量的 Windows 注音輸入法，以 Rust 寫成。</p>
<p align="center"><a href="https://typin-ime.github.io/">官網</a> · <a href="https://typin-ime.github.io/guide/">使用說明</a> · <a href="docs/README.md">文件</a> · <a href="README.en.md">English</a></p>

> [!NOTE]
> 目前是 Beta，從 [Releases](https://github.com/typin-ime/typin/releases/latest) 下載。支援 64 位元的 Windows 11 與大千鍵盤，還不能在 32 位元的程式裡使用。

## 效能

| 項目 | 實測 | [上限](docs/resource-gates.md) |
|---|---|---|
| 每鍵延遲（p99） | 1.85 ms | 3 ms |
| 引擎記憶體 | 90 MB | 150 MB |
| 啟動到選出第一個字 | 0.08 秒 | 0.5 秒 |

## 運作方式

```mermaid
flowchart TB
  dll["ime_tsf.dll<br/>載入每個打字的程式<br/>接收按鍵、畫候選窗"]
  subgraph engine["ime-engine.exe（常駐，所有程式共用）"]
    direction LR
    key["按鍵<br/>→ 注音音節"] --> lattice["詞網格<br/>+ n-gram"] --> best["前 10 個<br/>整句"] --> model["重排模型"]
    data[("基礎詞庫<br/>主題詞庫<br/>學習紀錄")] --> lattice
    before["游標前的文字"] --> model
  end
  dll <-->|"named pipe"| engine

  classDef box fill:none,stroke:#8b949e
  classDef main fill:#ffc53d,stroke:#ffc53d,color:#1f2328
  class engine,dll,key,lattice,best,data,before box
  class model main
```

1. **薄殼**：`ime_tsf.dll` 透過 Windows 的 TSF 載入每個程式，只處理按鍵與畫面。引擎在另一個程序，當掉時不會拖垮正在打字的程式。
2. **找出候選句**：音節展開成詞網格，用 unigram 與 bigram 分數找出最好的 10 個整句。
3. **重排**：小型 Transformer 讀游標前的文字與這 10 句，算出每句有多通順，再加上 n-gram 分數，選總分最高的。16 ms 內沒算完，就先用 n-gram 的結果。

設計理由：[引擎為什麼是獨立程序](docs/adr/0003-out-of-process-engine.md)、[為什麼用 n-gram 加小模型](docs/adr/0004-hybrid-ngram-neural-offline.md)。

## 重排模型

| 項目 | 內容 |
|---|---|
| 架構 | 字級因果 Transformer，5 層、256 維、4 個 attention head |
| 大小 | 532 萬個參數；檔案 21 MB，載入後量化成 int8，權重約 11 MB |
| 訓練 | CC-100 繁體中文語料，再從 [Breeze-7B](https://huggingface.co/MediaTek-Research/Breeze-7B-Base-v1_0) 蒸餾 |
| 推論 | 純 Rust 手寫，AVX2 與 AVX-VNNI，只用 CPU，不依賴其他推論框架 |
| 快取 | 前文與候選句開頭的 KV cache 跨按鍵保留，每次只算新的字 |

推論在 [`crates/neural`](crates/neural)，訓練在 [`scripts/train-reranker`](scripts/train-reranker)，過程與結果見[實驗紀錄](docs/experiments/2026-12-24-reranker-v1.md)。

## 隱私

- **輸入法與引擎不連網**：CI 會檢查依賴，出現網路套件或 Windows 網路 API 就失敗。
- **只有 `ime-updater` 會連網**：預設關閉，只下載詞庫與模型，並驗證 ECDSA P-256 簽章與 SHA-256。
- **學習紀錄只留在你的電腦**：存成可以打開、修改、刪除的文字檔。游標前的文字只在記憶體裡用，不會存下來。

每個檔案的位置與內容見[隱私說明](PRIVACY.zh-TW.md)。

## 建置

需要 Rust、Visual Studio Build Tools、Node.js 與 PowerShell 7。

```powershell
git clone https://github.com/typin-ime/typin
cd typin
cargo test --workspace

# 建立基礎詞庫
./scripts/fetch-libchewing-data.ps1
cargo run --release -p ime-tools -- build-dict --rev 6edeee888a5f555e5f3a8dd68ecfbd299d6b8591

# 不安裝，直接在終端機試打：印出「你好」
cargo run --release -p ime-bench -- type "su3cl3"

# 安裝到 Windows；移除用 tsf-uninstall.ps1
./scripts/tsf-install.ps1
```

重排模型還沒開放下載。少了它也能打字，但只用 n-gram 選字。細節見[開發說明](docs/development.md)。

## 程式結構

| 位置 | 內容 |
|---|---|
| [`crates/core`](crates/core) | 音節、鍵盤、詞網格、解碼；不碰平台與 I/O |
| [`crates/neural`](crates/neural) | 重排模型的推論 |
| [`crates/learn`](crates/learn) | 從使用者選過的字學習；影響有上限，會隨時間變小 |
| [`crates/engine`](crates/engine) | 常駐引擎：載入詞庫與模型，回應每次按鍵 |
| [`crates/tsf`](crates/tsf) | TSF 薄殼，候選窗用 Direct2D 與 DirectWrite 繪製 |
| [`crates/updater`](crates/updater) | 更新程式，唯一會連網的部分 |
| [`crates/bench`](crates/bench) | 選字評測工具 |
| [`settings`](settings)、[`installer`](installer) | 設定與安裝視窗，用 Tauri 2 製作 |

完整清單見[開發說明](docs/development.md#結構)。主題詞庫在另一個 repo：[typin-data](https://github.com/typin-ime/typin-data)。

## 參與

- **回報選錯字、當掉或許願**：[開 issue](https://github.com/typin-ime/typin/issues/new/choose)。
- **改程式**：先看 [CONTRIBUTING.md](CONTRIBUTING.md)。影響選字的變更要附[評測分數](docs/development.md#評測)，分數下降就不合併。
- **加詞**：到 [typin-data](https://github.com/typin-ime/typin-data) 開 PR。
- **安全性問題**：見 [SECURITY.md](SECURITY.md)。

## 授權

程式以 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 授權，任選其一。資料與字體另行授權：

| 項目 | 授權 |
|---|---|
| 基礎詞庫，由[新酷音](https://codeberg.org/chewing/libchewing-data)衍生 | [LGPL-2.1](crates/tools/lexicon/LGPL-2.1.txt) |
| 雙詞頻，由新酷音衍生 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| 重排模型 | [Apache-2.0](data/reranker.bin.NOTICE.txt) |
| 表情的名稱與關鍵字，由 Unicode CLDR 衍生 | [Unicode-3.0](data/emoji.NOTICE.txt) |
| 官方主題詞庫，放在 [typin-data](https://github.com/typin-ime/typin-data) | 寫在每個詞庫檔的開頭 |
| 安裝視窗的字體 Chiron GoRound TC | [OFL-1.1](installer/web/fonts/OFL.txt) |
