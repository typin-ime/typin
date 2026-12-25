# Typin 注音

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
  protocol/ 薄殼、設定介面與引擎之間的 IPC 協定（Seam B）
  options/  使用者選項（登錄檔），薄殼與設定介面共用
  tsf/      Windows TSF 薄殼 DLL 與候選窗
  bench/    評測基準 CLI
  fuzz/     fuzz target 的本體
  smoke/    宿主冒煙測試（Seam C）
  tools/    資料管線：語料清洗、G2P、詞頻、模型匯出
fuzz/       cargo-fuzz 薄殼、種子與回歸輸入（獨立的 cargo workspace）
settings/   設定介面（Tauri；獨立的 cargo workspace）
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

### 表情與快速片語

表情資料在 `data/emoji.txt`（由 Unicode CLDR 產生）與 `data/emoji-picks.txt`（自己編選，可以直接改），來源、授權與重新產生的方法見 [data/emoji.NOTICE.txt](data/emoji.NOTICE.txt)。

快速片語是使用者詞庫旁的 `quick_phrases.txt`，一行一個，存檔後下一次打開候選窗就生效：

```text
地址 臺北市信義區市府路 1 號
簽名 王小明\n敬上
```

### 主題詞庫

把自己的詞清單（文字檔或 CSV）匯入成可開關的主題詞庫，注音自動標好：

```powershell
cargo run --release -p ime-tools -- import-pack --input 我的清單.txt
```

也可以在設定介面的「主題詞庫」頁匯入、確認注音與開關。格式與選字規則見 [docs/phrase-packs.md](docs/phrase-packs.md)。

官方主題詞庫「動漫與遊戲」用 `./scripts/build-official-pack.ps1` 產生，見 [docs/official-packs.md](docs/official-packs.md)。

### 設定介面

畫面是 `settings/ts` 的 TypeScript 與 `settings/web` 的 HTML/CSS，需要 Node.js：

```powershell
npm ci --prefix settings
npm run build --prefix settings       # 型別檢查並編譯到 settings/web/js
cargo run --manifest-path settings/Cargo.toml -- --dict data/base.dict
```

這樣開的是你自己的使用者詞庫與選項。要隔離測試，另外給 `--user-dict`、`--pipe`（和測試用引擎相同）與 `--options-key`（`HKCU` 底下的登錄機碼）。

### 在 Windows 上試打（開發用安裝）

先照上面建好 `data/base.dict`，並裝好 Node.js，然後：

```powershell
./scripts/tsf-install.ps1     # 建置、裝到 C:\Program Files\Typin、註冊並加進輸入法清單（跳一次 UAC）
./scripts/tsf-uninstall.ps1   # 取消註冊、從清單移除、刪除安裝目錄（跳一次 UAC）
```

裝好後在記事本按 Win+Space 切到「Typin 注音」，用大千配列打字、Enter 送出。
第一次用時薄殼會在背景啟動 `ime-engine.exe`，之後同一個登入工作階段的所有程式共用它。
方向鍵 ↓ 打開候選窗，數字鍵 1–0 選字，Space／PageDown 翻頁。在設定打開「讀音查詢」（預設關）後，選取一個字按 Win+/，候選窗會多一列那個字的所有讀音。組字中按 Ctrl+A 選取整個組字區，沒有正在組的注音時按 Space 插入空格。候選窗開著時按 \` 找選取的詞的表情符號與顏文字；打出快速片語的關鍵詞，內容就在第二個候選。只裝 64 位元 DLL。

候選窗方向、工作列圖示、半形標點、Ctrl 標點、自動補聲調、鄰鍵容錯、模糊音、中英混打、讀音查詢、表情符號與顏文字、快速片語、自訂詞與主題詞庫在開始功能表的「Typin 設定」裡調整。選項在切回打字的視窗時生效，主題詞庫立刻生效。

不安裝也能看候選窗長什麼樣子：`cargo run -p ime-tsf --example candidate_preview -- 1a`
（參數是 mockup 的 frame 代碼 `1a`–`1h`，見 `docs/design/mockups/README.md`）。

### 宿主冒煙測試

`pwsh scripts/smoke.ps1` 安裝開發版、在 Office、瀏覽器、VS Code 等第一級宿主裡自動打字比對、再移除。參數、失敗時看什麼、怎麼新增宿主，見 [docs/smoke-tests.md](docs/smoke-tests.md)。

### Fuzzing 與資源閘門

CI 每次都對組字狀態機與 IPC 協定做 fuzzing，並檢查引擎的記憶體、冷啟動與每鍵延遲（ADR 0013）。在本機執行的方法見 [docs/fuzzing.md](docs/fuzzing.md) 與 [docs/resource-gates.md](docs/resource-gates.md)。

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
