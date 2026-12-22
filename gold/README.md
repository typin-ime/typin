# 評測句

`ime-bench run` 讀取的測試句。分成兩種，用同一種檔案格式：

| | 黃金集（回歸集） | 自動標註集 |
|---|---|---|
| 音節 | 人工校對（抽樣句 + 已知錯例與破音字回歸） | 程式自動標註（約 19,904 句） |
| 用途 | 針對已知錯例與破音字的回歸把關（ADR 0008） | 大樣本統計，只看趨勢 |
| 存放 | 這個資料夾（`gold/*.tsv`，進版控） | `data/gold/`（由指令產生，不進版控） |
| `status` 欄 | `verified` | `auto` |

`ime-bench run` 預設讀取 `gold/` 與 `data/gold/` 下所有 `.tsv`，兩種句子分開報告。要在不同引擎組態下評測、或做「不得變錯」比較，見下方[引擎組態](#引擎組態)。

## 檔案格式

UTF-8 純文字，副檔名 `.tsv`。每行一句，欄位以 Tab 分隔：

| 欄位 | 必填 | 說明 |
|---|---|---|
| `id` | 是 | 全部檔案中唯一的編號。比較兩次評測時以它對應同一句，所以句子內容不變時編號也不要變 |
| `status` | 是 | `verified`（人工校對）或 `auto`（自動標註） |
| `text` | 是 | 正確答案。只含漢字，不含標點、空白、英數字 |
| `zhuyin` | 是 | 以空白分隔的音節，一字一音節，數量必須與 `text` 的字數相同。第一聲不標，輕聲符號放在最後（例：`ㄇㄚ˙`） |
| `source` | 是 | 句子出處，必須是可散佈的授權 |
| `note` | 否 | 備註，例如有爭議的讀音以教育部辭典查證的結果 |

空行與 `#` 開頭的行會略過，可以用來寫檔頭說明。

```text
# 欄位：id	status	text	zhuyin	source	note
g-0001	verified	版本	ㄅㄢˇ ㄅㄣˇ	自編	已知錯例（坂本）
g-0002	verified	什麼	ㄕㄣˊ ㄇㄜ˙	自編	依教育部重編國語辭典
```

### 音節要標「使用者實際會打的」讀音

評測模擬使用者打字，所以 `zhuyin` 是使用者按下的注音，不一定是語音學上的實際讀音：

- 變調照本調標：「一個」標 `ㄧ ㄍㄜ˙`，「不是」標 `ㄅㄨˋ ㄕˋ`。
- 輕聲詞照詞典標輕聲：「東西」（物品）標 `ㄉㄨㄥ ㄒㄧ˙`。

## 評測怎麼算

每一句轉成大千按鍵序列，經組字狀態機打完後按 Enter，比對送出的文字與 `text`：

- **首選正確率**：送出的文字與 `text` 完全相同的句子比例。
- **字錯誤率**：送出文字與 `text` 的字元編輯距離總和，除以總字數。
- **每句選字次數**：錯字的連續段數（每段選一次字）。選字功能完成前是估計值，之後會改成實際模擬選字。
- **每鍵延遲**：每個按鍵在狀態機中的處理時間，報告 p50、p99。只有 release 建置的數字有意義。

## 自動標註集怎麼產生

```powershell
./scripts/fetch-corpora.ps1
cargo run --release -p ime-tools -- build-gold --rev eb757bc1ce32738596303261bf65d5d6e0c83624
```

- **語料**：Mozilla Common Voice 的 zh-TW 句子（CC0 1.0），固定在上面的 commit。每行在非漢字處切成子句，保留 2–40 字、去除重複。
- **標註（G2P）**：`ime-tools` 內建，用基礎詞庫的來源資料（台灣讀音）。
  1. 斷詞：在詞庫所有詞上取 unigram 機率總和最高的斷法。
  2. 讀音：取詞庫中最常用類別（primary）的讀音；同類別有多個讀音時，取「這個字在所有詞中最常見的讀音」。例如「沒」在「沒有」「沒關係」中念 ㄇㄟˊ，所以標 ㄇㄟˊ 而不是 ㄇㄛˋ。
- **已知限制**：讀音不看上下文，約 45% 的句子含有讀音有歧義的詞；字形以語料為準（例如語料寫「床」，解碼器送出「牀」就算錯）。這些都是不拿自動標註集對外宣稱成績的原因。

## 人工校對工具

```powershell
cargo run --release -p ime-tools -- review-gold
```

啟動本機網頁介面（預設 `http://127.0.0.1:3847`），依來源分層抽樣候選句並自動標出破音字。每次確認即時寫入 `gold/verified.tsv`（略過句另存於 `data/gold/review-rejected.txt`），可用 `Enter`／`Space` 確認、`Tab` 跳下一個破音字、`1`–`9` 切換讀音、`D` 略過、`A` 新增自訂句。

## 比較兩次評測

```powershell
cargo run --release -p ime-bench -- run --out data/bench/before.json
# 改程式或詞庫……
cargo run --release -p ime-bench -- run --out data/bench/after.json --baseline data/bench/before.json
cargo run --release -p ime-bench -- diff data/bench/before.json data/bench/after.json
```

差異報告列出各子集指標的變化，以及兩次都評測過的句子中「改對」與「改錯」的句子。

### 配對檢定

`diff`（以及 `run --baseline`）對黃金集與自動標註集**分開**做逐句配對檢定，回答「差距是不是運氣」。只計入兩次都評測過的句子：

- **首選正確率差距**：（改對 − 改錯）÷ 句數。
- **95% 信賴區間**：以句子為單位重抽 10,000 次的 bootstrap（百分位法）。亂數種子固定，同樣的兩份結果每次得到同樣的區間。M2 的門檻看黃金集這一列：差距 ≥ 5 個百分點，而且區間下限 > 0。
- **p 值**：McNemar 精確檢定（雙尾），只看改對與改錯的句數。

改對與改錯的句數很少時，百分位法的區間偏樂觀，可能下限 > 0 而 p 值仍然很大（例如 60 句中改對 4 句、改錯 0 句，p = 0.125）。這時兩個數字要一起看，不要只憑區間宣稱超越。

結果檔的 `subset_ids` 欄記錄每一句屬於哪個子集。沒有這一欄的舊結果仍可比較，只要另一份有記錄，或舊結果只含一個子集；兩份都看不出來時，報告會請你重新評測。

## 引擎組態

`ime-bench run` 預設只用基礎詞庫評測。要量「掛上某些東西之後」的分數，用 `--config` 指定一份引擎組態（JSON）：

```powershell
cargo run --release -p ime-bench -- run --config data/bench/user-layer.json
```

```json
{
  "name": "一個月學習之後",
  "dict": "data/base.dict",
  "packs": ["data/packs/anime.txt", "data/packs/places.txt"],
  "user_dict": "data/bench/user-after-a-month.txt"
}
```

| 欄位 | 說明 |
|---|---|
| `name` | 顯示用名稱；省略時用組態檔路徑 |
| `dict` | 基礎詞庫檔；省略時用 `--dict`（預設 `data/base.dict`） |
| `packs` | 要掛上的主題詞庫檔，依序疊在基礎模型之上、使用者層之下：先列的在下面，後列的同音詞排在前面。格式目前沿用使用者詞庫檔（見下）。檔案不存在或格式錯誤時報錯 |
| `user_dict` | 使用者層的狀態，格式同引擎的使用者詞庫檔（`ime-learn`）。評測期間唯讀，每一句都從同一個狀態開始 |

- 主題詞庫與使用者層檔都是 UTF-8 純文字，一行一詞：`詞彙 音節1 音節2 ...`（例：`坂本 ㄅㄢˇ ㄅㄣˇ`），`#` 開頭為註解，`-詞彙 音節...` 表示隱藏下層的詞。評測期間都是唯讀的。
- 主題詞庫的加分有上限（ADR 0012）：主題詞庫的「坂本」單獨打時會勝過「版本」，但在「版本更新了」這種有強 bigram 脈絡的句子裡不會。
- 所有欄位都可省略；`{}` 等於不指定組態。未知的欄位會報錯，避免打錯字卻默默跑了預設組態。
- 路徑相對於執行 `ime-bench` 的目錄。
- 容錯開關等選項在功能完成時加入新欄位；每句的周邊文字屬於評測句本身（上下文評測集），不放在組態裡。
- 有指定組態時，結果檔多一個 `config` 欄記下組態內容；不指定時沒有這一欄。

## 「不得變錯」比較

ADR 0008 再補充的三道閘門（學習一個月後、開啟容錯後、開啟所有官方主題詞庫後）都用這個指令：同一份評測句用兩種組態各跑一次，列出**原本打對、後來打錯**的每一句，有任何一句就以非零結束。

```powershell
# A 省略 = 預設組態；B 是要把關的組態
cargo run --release -p ime-bench -- compare --after data/bench/all-packs.json
# 兩邊都指定組態，並把兩次結果存起來
cargo run --release -p ime-bench -- compare --before a.json --after b.json --out-before data/bench/a.json --out-after data/bench/b.json
```

- `--before`／`--after` 至少指定一個，省略的那一邊是預設組態。
- 預設只讀黃金集（`gold/`），因為閘門以黃金集把關；要看自動標註集的趨勢就加 `--gold data/gold`。
- 兩次都經由組字狀態機打字，和 `ime-bench run` 是同一條程式路徑。
- 報告也列出各子集的首選正確率與「原本錯、後來對」的句數，但只有「原本對、後來錯」決定結束碼：整體正確率沒變，也可能是一句改對、一句改錯。

## 選字天花板

```powershell
cargo run --release -p ime-bench -- oracle --n 50 --out data/bench/oracle.json
```

列出正確句子落在解碼器前 N 名之內的比例（oracle 正確率），以及不在前 N 名的原因（分數輸了、被候選上限裁掉、詞庫查不到）。用來判斷該改打分還是該修網格；第一次的結果與結論見 [docs/experiments/2026-12-19-nbest-ceiling.md](../docs/experiments/2026-12-19-nbest-ceiling.md)。
