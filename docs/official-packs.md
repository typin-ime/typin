# 官方主題詞庫的產生方式

官方主題詞庫（[ADR 0012](adr/0012-phrase-packs-and-taiwan-naming.md)）有三個，前兩個由 `ime-tools` 從公開資料產生，「流行語」是自己寫的：

- **動漫與遊戲**：作品、角色、招式，只收台灣譯名，來自 Wikidata 與中文維基百科。切成 38 個小詞庫，可以整組開關，也可以只開幾個。
- **台灣地名與路名**：縣市、鄉鎮市區、村里與路名，來自政府開放資料。說明在[台灣地名與路名](#台灣地名與路名)。
- **流行語**：台灣網路與日常的流行語。說明在[最後一節](#流行語)。

主題詞庫檔的格式與選字規則見 [phrase-packs.md](phrase-packs.md)。以下到「快照格式」為止說的是「動漫與遊戲」。

## 產生

```powershell
./scripts/build-official-pack.ps1            # 沒有快照時先抓，再產生
./scripts/build-official-pack.ps1 -Refresh   # 重新抓最新的資料
```

需要先建好 `data/base.dict`（見 [開發說明](development.md#詞庫)）和 Python 3。抓資料要幾十分鐘，大多在等維基百科的流量限制；中斷後重跑會接著抓。

分成兩步，所以改規則時不必重新下載：

1. `scripts/fetch-pack-sources.py` 把來源抓成一份快照，放在 `data/corpora/anime-games/`。加上 `--series` 只更新既有快照的作品關聯（`series.tsv`），幾分鐘就好，收的詞不會變。
2. `ime-tools build-pack` 讀快照、不連網。同一份快照與同一份 `base.dict` 一定產生同樣的檔案。

Wikidata 沒有可以指定的歷史版本，日後重抓的內容會不同。要重現某一版，需要保留那一版的快照；主題詞庫的「來源」欄記著取得日期與快照的 SHA-256。

## 輸出

都在 `data/packs/anime-games/`（不進版控，資料與程式分開授權、分開存放，見 [ADR 0002](adr/0002-separate-engine-and-data-licensing.md)）：

| 檔案 | 內容 |
|---|---|
| `anime-games-<代號>.txt` | 小詞庫，檔頭有版本、來源、授權與所屬的群組 |
| `anime-games.NOTICE.txt` | 授權與出處，含用到的維基百科頁面與修訂版本；散佈時必須附上 |
| `anime-games.pending.tsv` | **待確認**：沒有把握是台灣譯名的名稱，不在主題詞庫裡 |
| `anime-games.readings.txt` | 已收進主題詞庫、但注音沒有把握的詞，以及查不到讀音而沒收的詞 |

授權是 CC BY-SA 4.0，因為用了維基百科的內容。

裝到這台電腦：

```powershell
cargo run --release -p ime-tools -- install-packs --from data/packs/anime-games
```

已經裝過的會更新並維持原本的開關。原本整組都開著的，新增的小詞庫也會打開；裝過切開之前的單一詞庫時，會換成群組，原本開著就整組打開。

## 怎麼切成小詞庫

小詞庫列在 [`crates/tools/packs/anime-games.tsv`](../crates/tools/packs/anime-games.tsv)，設定介面照這個順序顯示。要新增系列或換代表詞就改這個檔再重新產生，不必重抓資料。

- **依類型**：作品名稱、角色名稱。招式這類兩者都不是的詞，只在依作品的小詞庫裡。
- **依作品**：符合以下任何一項就屬於那個系列：
  - Wikidata 上直接或間接連到清單裡的系列（出自、所屬系列、媒體企劃、虛構宇宙、屬於）。
  - 名稱裡有清單指定的字，例如「寶可夢」。
  - 出自清單指定的維基百科公共轉換組。
- **其他作品**：沒有歸到任何系列的詞，所以依作品的小詞庫全部開啟就等於整組。

同一個詞可以在好幾個小詞庫裡，全部合起來和不切開時完全相同。詞太少的系列（約 100 個以下）不單獨列，留在「其他作品」。代表詞一定要在那個小詞庫裡，否則 `build-pack` 會報錯。

## 怎麼決定台灣譯名

前面有就不看後面：

1. 維基百科條目自己的轉換規則明寫的 `zh-tw` 用字。
2. Wikidata 的 `zh-tw` 標籤，但不能夾著已知的中國或香港譯名（三個字以上才比對，兩個字的太容易和別的作品的角色同名）。
3. 維基百科公共轉換組（各作品的譯名對照表）中，原文或中國譯名和這個項目相同的規則的 `zh-tw` 用字。
4. Wikidata 的 `zh-hant` 標籤，但不能是、也不能夾著已知的中國或香港譯名。
5. 都沒有：以 OpenCC 轉成台灣字形，列入待確認。

「已知的中國或香港譯名」來自轉換規則裡其他地區的寫法、有台灣譯名的項目的簡體標籤，以及 `official_pack.rs` 的 `KNOWN_FOREIGN`。發現漏網的中國譯名時，加進 `KNOWN_FOREIGN`。

公共轉換組的台灣用字本身也收，角色與招式名大多來自這裡；一般用語的段落（網路、螢幕）不收，只寫 `zh-hant` 的規則照第 4 條檢查。標成正體、其實是簡體字的標籤當作沒有。

名稱在標點與英數字處切開，收 2–10 個漢字的部分；緊接在數字後面的（「7人之刃」的「人之刃」）與夾著假名的名稱不收。日文姓名另外收只有名字的部分（竈門炭治郎 → 炭治郎），只拆兩個字以上的姓。

切開後剛好等於已知的中國或香港譯名的部分也不收，例如《惡靈古堡7 生化危機》的「生化危機」。

基礎模型已經有的詞不收：本來就打得出來，再加分只會改變它和同音詞的先後，例如「大和」壓過「大河」。

## 快照格式

UTF-8，欄位以 Tab 分隔：

| 檔案 | 欄位 |
|---|---|
| `items.tsv` | `character`（角色）或 `other`、Wikidata 編號、條目名稱，以及 `ja`、`en`、`zh-tw`、`zh-hant`、`zh`、`zh-hans`、`zh-cn` 標籤 |
| `rules.tsv` | 頁面、修訂版本、`group`（公共轉換組）或 `page`（條目）、段落、原文、轉換規則 |
| `surnames.txt` | 日文姓氏，一行一個 |
| `series.tsv` | 作品關聯：Wikidata 編號、屬性、目標的編號 |
| `source.tsv` | `date`、`series`（作品關聯的取得日期）、`opencc`、`sha256` |
| `STPhrases.txt`、`STCharacters.txt`、`TWVariants.txt` | OpenCC 的字典，原樣 |

## 把關

```powershell
# 開啟所有官方主題詞庫後，黃金集原本打對的句子不得變錯（ADR 0008）
cargo run --release -p ime-bench -- compare --after gold/packs/official.json
# 每個小詞庫單獨開啟時也一樣
Get-ChildItem data/packs/anime-games/anime-games-*.txt | ForEach-Object {
    $config = New-TemporaryFile
    @{ name = $_.BaseName; packs = @($_.FullName) } | ConvertTo-Json | Set-Content $config
    cargo run --release -q -p ime-bench -- compare --after $config
    if ($LASTEXITCODE -ne 0) { Write-Error "$($config.FullName)：有句子變錯" }
}
# 代表詞的打字範例
cargo run --release -p ime-bench -- run --config gold/packs/official.json --gold gold/packs/anime-games-examples.tsv
cargo run --release -p ime-bench -- run --config gold/packs/official.json --gold gold/packs/taiwan-places-examples.tsv
cargo run --release -p ime-bench -- run --config gold/packs/official.json --gold gold/packs/slang-examples.tsv
```

## 台灣地名與路名

一個詞庫、一個開關，不分縣市。檔頭的群組和名稱相同，所以設定介面把它放在「官方提供」，顯示成一般的一包。

```powershell
python scripts/fetch-place-sources.py                    # 抓快照，約十秒
cargo run --release -p ime-tools -- build-places         # 讀快照、不連網，同一份快照結果相同
cargo run --release -p ime-tools -- install-packs --from data/packs/taiwan-places
```

### 來源

都是[政府資料開放授權條款第 1 版](https://data.gov.tw/license)，要標示提供機關，可以改作與散布。裡面沒有門牌或個人資料。

| 內容 | 來源 |
|---|---|
| 路名 | 內政部戶政司[全國路名資料](https://data.gov.tw/dataset/35321)，115 年版 |
| 縣市、鄉鎮市區 | 內政部國土測繪中心[鄉鎮市區清單](https://data.gov.tw/dataset/102011) |
| 村里 | 內政部國土測繪中心[村里清單](https://data.gov.tw/dataset/102017) |

快照在 `data/corpora/taiwan-places/`，UTF-8，欄位以 Tab 分隔：

| 檔案 | 欄位 |
|---|---|
| `places.tsv` | 縣市、鄉鎮市區、村里 |
| `roads.tsv` | 縣市、縣市加鄉鎮市區、路名 |
| `source.tsv` | `date`、`roads`（路名資料的年版）、`sha256` |

抓取時只統一編碼：全形轉半形、去掉標示罕用字的方括號，並把看得出是哪個字的自造字換回來（同一個鄉鎮市區的村里清單寫的是一般的字）。

### 收哪些

地名很多，又常和一般的詞或彼此同音。全部收進來會讓原本打對的句子變錯，所以：

- 基礎模型已經有的詞不收，例如「忠孝東路」。
- 異體字統一成現在通用的寫法（脚 → 腳、舘 → 館、臺 → 台）。想打「臺」的人在自行偏好裡設定。
- 兩個字的只收縣市與鄉鎮市區。
- 和一般的詞同音的不收：「員山」與「圓山」、「豐功路」與「公路」。
- 「某某里」與「某某裡」同音。「某某」是一般的詞時，基礎模型看過它後面接「里」比接「裡」多才收：收「中正里」，不收「布袋里」。
- 彼此同音時只收一個：最多鄉鎮市區在用的，一樣多時取比較常用的字。收「民權街」，不收「民全街」。

沒有收的地名仍然可以逐字選，也可以加成自訂詞。

破音字照 `places.rs` 的地名讀音表。常有兩種念法的兩種都收，例如「圳」念ㄗㄨㄣˋ或ㄓㄣˋ。詞典與教育部辭典都查不到讀音的字不猜。

### 輸出

都在 `data/packs/taiwan-places/`：

| 檔案 | 內容 |
|---|---|
| `taiwan-places.txt` | 主題詞庫 |
| `taiwan-places.NOTICE.txt` | 出處；授權要求標示，散佈時必須附上 |
| `taiwan-places.dropped.tsv` | 沒有收的地名與原因 |
| `taiwan-places.readings.txt` | 注音沒有把握的詞，以及查不到讀音而沒收的詞 |

### 結果

2026-12-26 的快照收了 23,616 個詞：

| 測試 | 沒開 | 開啟 |
|---|---|---|
| 黃金集 525 句 | 83.43% | 83.43%，0 句變錯 |
| 詞庫裡的地名單獨打 | 49.3% | 99.9% |
| 自動標註集 19,904 句 | 82.98% | 83.48%，114 句變對、14 句變錯 |

變錯的 14 句大多是同音的路名（鳳屏路與鳳平路）或字形（台南市與臺南市）。

## 流行語

一個檔案、一個開關。沒有授權可以用的公開詞表，所以由專案自己寫，授權 CC0 1.0。直接改 [typin-data](https://github.com/typin-ime/typin-data) 的 `packs/slang/slang.txt`，不必產生；把 `packs/slang` 複製到這裡的 `data/packs/slang` 就能跑上面的把關。

### 收哪些

- 台灣日常聊天看得到的說法，例如「不揪」「已讀不回」「盧小小」。
- 不收髒話、罵人的話、性與政治相關的詞，也不收只在其他地區流行的說法。
- 來源詞庫已經有的詞不收，例如「傻眼」「安安」。
- 很多人會打、第一個候選卻不成詞的，另外放進基礎模型（`crates/tools/lexicon/additions.tsv`），例如「奧客」（奧克）。其中會被神經重排拆成單字的，流行語裡也留著，例如「人設」（人社）。
- 和常用詞完全同音、又幾乎沒人會想打的不收，例如「塊陶」（快逃）。

### 注音

- 先寫下平常的念法，再和 `import-pack` 自動標的比對，不一樣的逐一看過。
- 有兩種常見念法的兩種都收，例如「哈囉」的「囉」念ㄌㄨㄛ或ㄌㄨㄛˊ。
- 台語借來的詞沒有標準的注音，台語音和國字音都收，例如「落漆」念ㄌㄨㄛˋ ㄑㄧ或ㄌㄠˋ ㄑㄧ。

### 結果

2026-12-27 收了 257 個詞。以下都含神經重排：

| 測試 | 沒開 | 開啟 |
|---|---|---|
| 黃金集與回歸句 525 句 | 88.57% | 88.57%，0 句變錯 |
| 自動標註集 19,904 句 | 87.34% | 87.34%，2 句變對；另有 1 句題目寫「地圖炮」，開啟後打出「地圖砲」 |
| 新聞稿與活動介紹的子句 17,408 句 | 88.72% | 88.72%，0 句變錯 |
| 詞庫裡的詞單獨打 | 78.3% | 97.8% |
| 打字範例 38 句 | 25 句 | 38 句 |

三個官方主題詞庫一起開，黃金集與回歸句也是 0 句變錯。單獨打還排不到第一的，大多是同音的詞更常用，例如「甲意」與「假意」，可以在候選窗選。
