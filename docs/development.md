# 開發說明

從原始碼建置、測試與試打 Typin。送出變更的規則見 [CONTRIBUTING.md](../CONTRIBUTING.md)，其他文件見[文件目錄](README.md)。

## 需要的工具

- 64 位元的 Windows 11
- [Rust](https://rustup.rs/) 最新穩定版，與 Visual Studio Build Tools 的「使用 C++ 的桌面開發」
- [Node.js](https://nodejs.org/)：編譯設定介面的畫面
- [PowerShell 7](https://learn.microsoft.com/powershell/)（`pwsh`）：執行 `scripts/` 裡的腳本
- Chrome：把 mockup 轉成圖片，改畫面時才需要
- Python 3：產生官方主題詞庫或訓練模型時才需要

只改 `core`、`learn` 這類純邏輯的 crate 時，裝 Rust 就夠了。

## 結構

```text
crates/
  core/     音節、鍵盤配列、網格、解碼（純邏輯，不碰平台與 I/O）
  neural/   小型語言模型推論（INT8、KV cache）
  learn/    使用者層：計數、修正、衰減、上限
  engine/   常駐引擎程序：IPC、狀態機、載入模型與詞庫
  protocol/ 薄殼、設定介面與引擎之間的 IPC 協定（Seam B）
  options/  使用者選項（登錄檔），薄殼與設定介面共用
  update/   更新用的資料清單與簽章，不連網
  updater/  更新程序：唯一會連網的程式，只下載，預設關閉
  tsf/      Windows TSF 薄殼 DLL 與候選窗
  bench/    評測基準 CLI
  fuzz/     fuzz target 的本體
  smoke/    宿主冒煙測試（Seam C）
  tools/    資料管線：語料清洗、G2P、詞頻、模型匯出
fuzz/       cargo-fuzz 薄殼、種子與回歸輸入（獨立的 cargo workspace）
settings/   設定介面（Tauri；獨立的 cargo workspace）
installer/  安裝與首次使用的視窗（Tauri；屬於 settings/ 的 workspace）
gold/       評測句
```

薄殼 DLL 載入每個打字的程式，只負責按鍵與畫面；選字都在獨立的引擎程序裡，引擎當掉時不影響正在打字的程式（[ADR 0003](adr/0003-out-of-process-engine.md)）。名詞的意思見 [GLOSSARY.md](../GLOSSARY.md)。

## 第一次建置

```powershell
git clone https://github.com/typin-ime/typin
cd typin
cargo test --workspace
```

測試不需要詞庫，沒有詞庫時會略過用到它的項目。

### 詞庫

要真的打字，得先建基礎詞庫。它由新酷音的 v4 詞庫資料轉換而來，資料與產物都在 `data/` 底下，不進版控：

```powershell
./scripts/fetch-libchewing-data.ps1
cargo run --release -p ime-tools -- build-dict --rev 6edeee888a5f555e5f3a8dd68ecfbd299d6b8591
cargo run --release -p ime-bench -- type "su3cl3"
```

最後一行應該打出「你好」。`type` 走完整的組字流程（大千按鍵 → 音節 → 整句首選 → Enter 送出），並印出斷詞與每鍵延遲；`lookup ㄋㄧˇ ㄏㄠˇ` 查詞庫裡有哪些詞。

`build-dict` 會同時寫出 `data/base.dict.NOTICE.txt`（授權與出處），散佈詞庫檔時必須附上。

### 重排模型

`data/reranker.bin` 是讀上下文重新排序候選句的小型模型，不在版控裡，目前也沒有提供下載。沒有它時引擎只用 n-gram 選字：可以打字，也可以開發大部分功能，但選字會比較差，和模型有關的評測分數也無法重現。訓練的程式在 [`scripts/train-reranker`](../scripts/train-reranker)，每個檔案開頭寫了用法；做法與結果見[實驗紀錄](experiments/2026-12-24-reranker-v1.md)。

## 在 Windows 上試打

先建好 `data/base.dict`，然後：

```powershell
./scripts/tsf-install.ps1     # 建置、安裝、註冊並加進輸入法清單
./scripts/tsf-uninstall.ps1   # 取消註冊、從清單移除、刪除安裝目錄
```

兩個腳本各跳一次 UAC。程式裝在 `C:\Program Files\Typin Dev`；移除時不會刪掉你的自訂詞、學習紀錄與選項，位置見[隱私說明](../PRIVACY.zh-TW.md)。

裝好後在記事本按 Win+Space 切到「Typin」，用大千配列打字。第一次用時薄殼會在背景啟動 `ime-engine.exe`，之後同一個登入工作階段的所有程式共用它。按鍵見[使用說明](https://typin-ime.github.io/guide/#keys)，選項在開始功能表的「Typin」。

只裝 64 位元的 DLL，在 32 位元的程式裡用不到。

## 設定介面

畫面是 `settings/ts` 的 TypeScript 與 `settings/web` 的 HTML/CSS：

```powershell
npm ci --prefix settings
npm run build --prefix settings       # 型別檢查並編譯到 settings/web/js
cargo run --manifest-path settings/Cargo.toml -- --dict data/base.dict
```

這樣開的是你自己的自訂詞與選項。要試「更新」頁，先 `cargo build -p ime-updater`，再加上 `--updater target/debug/ime-updater.exe` 與 `--updates-dir`；做法見[發布資料更新](releasing-data.md)。要隔離測試，另外給 `--user-dict`、`--pipe`（和測試用引擎相同）與 `--options-key`（`HKCU` 底下的登錄機碼）。

## 安裝視窗

`installer/` 是安裝與首次使用的視窗，和設定介面一起編譯：

```powershell
npm run build --prefix settings       # 同時編譯兩邊的 TypeScript
cargo run --manifest-path settings/Cargo.toml -p ime-installer -- --rehearse install --packs data/packs --user-dict target/rehearsal/user_dict.txt --options-key Software\Typin-rehearsal
```

- `--rehearse` 走過每一步而不裝程式檔：`install` 是第一次安裝，`update` 是已經裝過，`fail` 會做到一半失敗。
- 選好的功能與主題詞庫會真的存下來，所以要另外給 `--user-dict` 與 `--options-key`，才不會改到自己的設定。
- 不給 `--rehearse` 時會說安裝檔不完整：直接用 `cargo` 編譯的裡面沒有包程式檔。

移除的視窗也在這個套件裡：

```powershell
cargo run --manifest-path settings/Cargo.toml -p ime-installer --bin ime-uninstaller -- --rehearse remove --user-dict target/rehearsal/user_dict.txt --options-key Software\Typin-rehearsal
```

- `--rehearse remove` 或 `fail`，另外兩個參數一定要給：選「刪除」時，那個使用者詞庫旁邊的檔案與登錄機碼真的會刪掉。
- 不給參數就是真的移除這台電腦上的 Typin。

這兩個視窗用自己的字型，只有畫面上會出現的字。改了文字後測試會說缺哪些字，照它說的執行 `scripts/subset-installer-font.py`。

要做出真的安裝檔，執行 `pwsh scripts/build-installer.ps1`，成品在 `target/installer`；裡面有什麼、怎麼簽章見[發布程式的新版本](releasing.md)。裝之前先用 `tsf-uninstall.ps1` 移除開發版：兩個註冊的是同一個輸入法，後裝的會蓋掉先裝的。

## 改畫面

1. 先看 [docs/design](design/context.md)：要做給誰用、有哪些限制；[決定與理由](design/decisions.md)寫了為什麼長這樣，[品牌規範](design/brand.md)管標誌、顏色與用語。
2. 找到對應的 [mockup](design/mockups/README.md)，照那裡的說明轉成圖片。行為有變時，先改 mockup 再改程式。
3. 把做出來的畫面和 mockup 並排比較。候選窗、指示器與符號表不必安裝就能畫成圖片，用的是同一份繪圖程式碼：

   ```powershell
   cargo run -p ime-tsf --example candidate_preview -- 1a
   ```

   其他畫面見 `crates/tsf/examples` 裡的 `indicator_preview`、`symbol_preview`，自訂的外觀用 `look_preview`，工作列圖示用 `icon_preview`；檔案開頭寫了參數。
4. 深色、高對比、文字放大 200% 和只用鍵盤操作都要看過。
5. PR 附上改之前與改之後的截圖。

## 測試

| 要測什麼 | 怎麼跑 | 什麼時候要跑 |
|---|---|---|
| 格式與 lint | `cargo fmt --all --check`、`cargo clippy --workspace --all-targets` | 每次，CI 會擋 |
| 單元與整合測試 | `cargo test --workspace` | 每次，CI 會擋 |
| 引擎與薄殼不連網 | `./scripts/check-engine-offline.ps1` | 加了相依套件時，CI 會擋 |
| Fuzzing | 見 [fuzzing.md](fuzzing.md) | 改了組字狀態機或 IPC 協定時，CI 會擋 |
| 記憶體、冷啟動與每鍵延遲 | 見 [resource-gates.md](resource-gates.md) | 改了引擎時，CI 會擋 |
| 安裝、更新、移除 | `scripts/test-installer.ps1`，會改動整台電腦，不要在自己的電腦執行 | 改了安裝檔時，CI 會擋 |
| 在 Office、瀏覽器、VS Code 裡自動打字 | `pwsh scripts/smoke.ps1`，見 [smoke-tests.md](smoke-tests.md) | 改了薄殼時；CI 不能跑，要在自己的電腦上跑 |
| 選字品質 | 見下一節 | 改了會影響選字的程式、詞庫或模型時 |

`settings/`（包含 `installer/`）與 `fuzz/` 是獨立的 workspace，格式、clippy 與測試要另外加 `--manifest-path`。

### 評測

影響選字的變更都要附評測分數，分數下降不能合併（[ADR 0008](adr/0008-bench-as-quality-gate.md)）。在改之前和改之後各跑一次：

```powershell
cargo run --release -p ime-bench -- run --out data/bench/before.json
# 改程式
cargo run --release -p ime-bench -- run --out data/bench/after.json --baseline data/bench/before.json
```

這樣量的是只用 n-gram 的結果。有 `data/reranker.bin` 時，再用組態檔量一次含重排的分數（改之前和改之後都要）：

```powershell
'{ "reranker": "data/reranker.bin" }' | Set-Content data/bench/rerank.json
cargo run --release -p ime-bench -- run --config data/bench/rerank.json --out data/bench/after-rerank.json --baseline data/bench/before-rerank.json
```

把印出的比較貼進 PR，並註明有沒有含重排。沒有模型的話，寫明就好，由維護者補量。

黃金集在版控裡。另外有約兩萬句的自動標註集，用來看趨勢，要自己產生：

```powershell
./scripts/fetch-corpora.ps1
cargo run --release -p ime-tools -- build-gold --rev eb757bc1ce32738596303261bf65d5d6e0c83624
```

評測句格式與指標怎麼算見 [gold/README.md](../gold/README.md)。

## 其他資料

- **主題詞庫**：匯入、開關與檔案格式見 [phrase-packs.md](phrase-packs.md)，官方主題詞庫怎麼產生見 [official-packs.md](official-packs.md)，成品放在 [typin-data](https://github.com/typin-ime/typin-data)。
- **表情符號與顏文字**：`data/emoji.txt` 由 Unicode CLDR 產生，`data/emoji-picks.txt` 是自己編選的，可以直接改。來源與重新產生的方法見 [data/emoji.NOTICE.txt](../data/emoji.NOTICE.txt)。
- **符號表**：`data/symbols.txt`，可以直接改。
- **自訂詞、學習紀錄與快速片語**：見 [user-dict.md](user-dict.md)。
