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
| `surrounding` | 否 | **周邊文字**：打這一句之前游標前已有的文字，可含標點與英數字。只有[上下文評測集](#上下文評測集)有這一欄；沒有這一欄的檔案照常可讀 |

空行與 `#` 開頭的行會略過，可以用來寫檔頭說明。

```text
# 欄位：id	status	text	zhuyin	source	note
g-0001	verified	版本	ㄅㄢˇ ㄅㄣˇ	自編	已知錯例（坂本）
g-0002	verified	什麼	ㄕㄣˊ ㄇㄜ˙	自編	依教育部重編國語辭典
```

### 音節要標「使用者實際會打的」讀音

評測模擬使用者打字，所以 `zhuyin` 是使用者按下的注音，不一定是語音學上的實際讀音：

- 「不」在第四聲前標 `ㄅㄨˊ`，其他標 `ㄅㄨˋ`：「不是」標 `ㄅㄨˊ ㄕˋ`，「不能」標 `ㄅㄨˋ ㄋㄥˊ`。
- 「一」一律標 `ㄧ`，不標變調：「一個」標 `ㄧ ㄍㄜ˙`，「一樣」標 `ㄧ ㄧㄤˋ`。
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

啟動本機網頁介面（預設 `http://127.0.0.1:3847`），依來源分層抽樣候選句，同一來源內先抽含標記的句子。

沒有標記的字不必逐字確認：讀過整句沒問題，按一次 `Enter` 就確認整句。工具只標出容易標錯的位置（ADR 0008 再補充）：

| 標記 | 標在哪裡 |
|---|---|
| 破音字 | 所在的詞在詞庫中有多個常用讀音的字。以詞判斷：單獨的「行」會標，「銀行」的「行」只有一種讀音，不標 |
| 變調 | 所有的「一」「不」。標法見上，自動標註給的讀音常和它不同 |
| 語氣詞 | 句子最後連續的語氣詞（啊、嗎、了、啦等） |
| 輕聲 | 所在的詞同時有輕聲與非輕聲常用讀音的字，例如「東西」的「西」。念輕聲的「的」「們」幾乎不會標錯，不標 |

每次確認即時寫入 `gold/verified.tsv`（略過句另存於 `data/gold/review-rejected.txt`），可用 `Enter`／`Space` 確認整句、`Tab`／`Shift+Tab` 在標記之間跳、`←`／`→` 逐字移動、`1`–`9` 切換讀音、`D` 略過、`A` 新增自訂句。

## 上下文評測集

量重排讀**周邊文字**的效果（ADR 0008 再補充）。和黃金集、自動標註集分開存放、分開報告，`ime-bench run` 預設不會讀到它：

| | 位置 |
|---|---|
| 條目清單（修訂版本、標題、雜湊） | `gold/context/zhwiki-revisions.txt`（進版控） |
| 自動標註 | `data/context/auto-zhwiki.tsv`（由指令產生，不進版控） |
| 人工確認過標記位置 | `gold/context/verified.tsv`（進版控） |

### 產生

```powershell
python scripts/fetch-context-corpus.py
cargo run --release -p ime-tools -- build-context
```

- **語料**：中文維基百科的優良條目中提到臺灣的 300 篇，以台灣正體（`zh-tw`）呈現。Common Voice 是獨立單句，沒有前文，不適用。
- **授權**：[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/deed.zh-hant)。每句的 `source` 欄是 `zhwiki/條目名稱@修訂版本`，原文在 `https://zh.wikipedia.org/w/index.php?oldid=<修訂版本>`。`data/context/` 與 `gold/context/` 下的評測句沿用同一授權，不適用引擎的 MIT／Apache-2.0。
- **重現**：條目固定在修訂版本。維基百科的模板與字詞轉換表仍可能改變，所以清單另外記了文字的雜湊，對不上時下載腳本會列出條目並以非零結束。
- **取句**：句子是段落中的一個子句（4–40 字、全是漢字、兩側都是標點），每篇最多 10 句，全域去重。周邊文字是同一段裡它前面的一到兩句，加上本句在它之前的部分，最多 128 字，和引擎實際讀到的長度相同。段落的第一句沒有前文，不取。

### 人工確認

**還沒做，延後到重排模型有結果之後**：上下文評測集比的是同一句有、無前文的差距，讀音標錯對差距的影響比對絕對分數小。差距明顯就不必校對；差距小到看不清楚時，再校對 100–300 句排除雜訊。在那之前，成績只看趨勢。

沿用校對工具，只看被標記的位置；卡片上方會顯示前文：

```powershell
cargo run --release -p ime-tools -- review-gold --input data/context/auto-zhwiki.tsv `
  --out gold/context/verified.tsv --rejected data/context/review-rejected.txt --sample 300
```

### 評測

```powershell
cargo run --release -p ime-bench -- context --out-without data/bench/ctx-without.json --out-with data/bench/ctx-with.json
```

同一份評測句先不給、再給周邊文字各跑一次，分開列出兩邊的指標，最後是「沒有 → 有」的配對檢定。引擎還沒有重排器時兩邊必然相同。

外部模型也能這樣比：`nbest --gold data/context` 匯出的每一筆會帶 `surrounding` 欄，模型不讀、讀這一欄各打一次分，分別 `rerank` 後用 `diff` 比較。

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
- **95% 信賴區間**：以句子為單位重抽 10,000 次的 bootstrap（百分位法）。亂數種子固定，同樣的兩份結果每次得到同樣的區間。2026-12-24 驗收選字時，看的是黃金集這一列：差距 ≥ 5 個百分點，而且區間下限 > 0。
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
  "user_dict": "data/bench/user-after-a-month.txt",
  "strict_tones": false,
  "strict_keys": false,
  "fuzzy": false,
  "mixed_english": false
}
```

| 欄位 | 說明 |
|---|---|
| `name` | 顯示用名稱；省略時用組態檔路徑 |
| `dict` | 基礎詞庫檔；省略時用 `--dict`（預設 `data/base.dict`） |
| `packs` | 要掛上的主題詞庫檔，依序疊在基礎模型之上、使用者層之下：先列的在下面，後列的同音詞排在前面。格式見 [主題詞庫說明](../docs/phrase-packs.md)。檔案不存在或格式錯誤時報錯 |
| `user_dict` | 使用者層的狀態，格式同引擎的使用者詞庫檔（`ime-learn`）。評測期間唯讀，每一句都從同一個狀態開始 |
| `learned` | 學習紀錄檔（`user_dict.learned.txt` 的格式，或 `month --save` 存下的檔案）。評測期間唯讀，不會繼續學習 |
| `reranker` | 重排模型檔（例：`data/reranker.bin`），和引擎一樣以 int8 執行、看前 10 名；省略時不重排。評測時沒有時間上限 |
| `strict_tones` | `true` 關掉漏調容錯（設定介面的「自動補聲調」）。預設 `false`，和使用者拿到的一樣開著 |
| `strict_keys` | `true` 關掉鄰鍵容錯。預設 `false`，和使用者拿到的一樣開著 |
| `fuzzy` | `true` 打開所有模糊音。預設 `false`，和使用者拿到的一樣關著 |
| `mixed_english` | `true` 打開中英混打。預設 `false`，和使用者拿到的一樣關著 |

- 主題詞庫與使用者層檔都是 UTF-8 純文字，一行一詞：`詞彙 音節1 音節2 ...`（例：`坂本 ㄅㄢˇ ㄅㄣˇ`），`#` 開頭為註解，`-詞彙 音節...` 表示隱藏下層的詞。評測期間都是唯讀的。
- 主題詞庫的加分相對於同讀音的基礎詞（ADR 0012 補充）：「版本」明顯比「坂本」常用，所以單獨打也不會被搶走首選；沒有常用同音詞的「伊拉橋」則會成為首選。
- 所有欄位都可省略；`{}` 等於不指定組態。未知的欄位會報錯，避免打錯字卻默默跑了預設組態。
- 路徑相對於執行 `ime-bench` 的目錄。
- 之後的選項在功能完成時加入新欄位；每句的周邊文字屬於評測句本身（`surrounding` 欄），不放在組態裡。
- 有指定組態時，結果檔多一個 `config` 欄記下組態內容；不指定時沒有這一欄。

## 「不得變錯」比較

ADR 0008 再補充的三道閘門（學習一個月後、開啟容錯後、開啟所有官方主題詞庫後）都用這個指令：同一份評測句用兩種組態各跑一次，列出**原本打對、後來打錯**的每一句，有任何一句就以非零結束。

```powershell
# A 省略 = 預設組態；B 是要把關的組態
cargo run --release -p ime-bench -- compare --after data/bench/all-packs.json
# 兩邊都指定組態，並把兩次結果存起來
cargo run --release -p ime-bench -- compare --before a.json --after b.json --out-before data/bench/a.json --out-after data/bench/b.json
```

`gold/packs/gate-test.json` 是主題詞庫的閘門測試組態：掛上一個刻意含同音衝突（坂本、沃耀蚩、曲麥）的小主題詞庫。改動主題詞庫的加分時一定要跑：

```powershell
cargo run --release -p ime-bench -- compare --after gold/packs/gate-test.json
```

`gold/packs/official.json` 掛上所有官方主題詞庫（每個小詞庫都要列，有測試檢查），是 ADR 0008 的第三道閘門。重新產生官方主題詞庫後要跑，並確認 `gold/packs/` 裡 `*-examples.tsv` 的打字範例全對，見 [docs/official-packs.md](../docs/official-packs.md#把關)。

漏調容錯預設開著，所以閘門反過來比：A 關掉、B 用預設組態。改動 `OMITTED_TONE_PENALTY` 或解碼的分數時一定要跑：

```powershell
cargo run --release -p ime-bench -- compare --before gold/strict-tones.json
```

鄰鍵容錯也一樣，改動 `SLIP_PENALTY` 或鄰鍵表時一定要跑：

```powershell
cargo run --release -p ime-bench -- compare --before gold/strict-keys.json
```

模糊音預設關著，不受閘門約束（ADR 0008 的 2026-12-24 補充）：打開它本來就會改錯少數打對的句子。改動 `FUZZY_PENALTY` 或音組時，用下面的指令看錯了哪些：

```powershell
cargo run --release -p ime-bench -- compare --after gold/fuzzy.json
```

中英混打預設關著，但打開後也不能把打對的注音變成英文。改動 `crates/core/src/english.rs` 或 `english.txt` 時，自動補聲調開、關兩種都要跑：

```powershell
cargo run --release -p ime-bench -- compare --before gold/strict-tones.json --after gold/mixed-english-strict-tones.json
cargo run --release -p ime-bench -- compare --after gold/mixed-english.json
```

- `--before`／`--after` 至少指定一個，省略的那一邊是預設組態。
- 預設只讀黃金集（`gold/`），因為閘門以黃金集把關；要看自動標註集的趨勢就加 `--gold data/gold`。
- 兩次都經由組字狀態機打字，和 `ime-bench run` 是同一條程式路徑。
- 報告也列出各子集的首選正確率與「原本錯、後來對」的句數，但只有「原本對、後來錯」決定結束碼：整體正確率沒變，也可能是一句改對、一句改錯。

## 模擬一個月使用

「學習不能變笨」的閘門（ADR 0006）：從空的使用者層開始，模擬打一個月的字並從中學習，再用學到的東西重跑黃金集。有任何一句原本打對、後來打錯，就以非零結束。改動 `crates/core/src/learned.rs` 的規則或常數、`USER_BOOST` 或解碼的分數時一定要跑：

```powershell
cargo run --release -p ime-bench -- month
```

- 使用紀錄預設是自動標註集（`data/gold/`，要先產生），每天 100 句，加上 `gold/usage/personal.tsv` 的個人用語。和黃金集重複的句子會排除。
- `--sample N` 換一份不重複的紀錄。調整規則時至少跑 1～6，只看一份容易剛好通過。
- `--days`、`--per-day` 改用量；`--save <PATH>` 存下學到的東西，可以放進引擎組態的 `learned`。
- 報告也列出同一批日常句子與個人用語學習前後的成績，不影響結束碼。

`gold/usage/personal.tsv` 是自己寫的 15 句（CC0），格式同評測句，但不是黃金集，`run` 不會讀到它。第一次的結果見 [docs/experiments/2026-12-24-user-learning.md](../docs/experiments/2026-12-24-user-learning.md)。

## 漏打聲調的成績

`run --tones` 用同一份評測句模擬漏打聲調，量漏調容錯猜得回多少。第一次的結果見 [docs/experiments/2026-12-24-omitted-tones.md](../docs/experiments/2026-12-24-omitted-tones.md)。

```powershell
cargo run --release -p ime-bench -- run --tones omitted   # 完全不按聲調鍵
cargo run --release -p ime-bench -- run --tones space     # 聲調一律按空白鍵
```

## 打錯的成績

`run --mistakes` 模擬打錯的人，每一句錯在哪裡由句子編號決定，所以每次都一樣。可以和 `--tones` 一起用。第一次的結果見 [docs/experiments/2026-12-24-neighbouring-keys.md](../docs/experiments/2026-12-24-neighbouring-keys.md)。

```powershell
cargo run --release -p ime-bench -- run --mistakes slip                             # 每句一個鍵按到隔壁
cargo run --release -p ime-bench -- run --mistakes fuzzy --config gold/fuzzy.json   # 分不清模糊音，並打開模糊音
```

## 選字天花板

```powershell
cargo run --release -p ime-bench -- oracle --n 50 --out data/bench/oracle.json
```

列出正確句子落在解碼器前 N 名之內的比例（oracle 正確率），以及不在前 N 名的原因（分數輸了、被候選上限裁掉、詞庫查不到）。用來判斷該改打分還是該修網格；第一次的結果與結論見 [docs/experiments/2026-12-19-nbest-ceiling.md](../docs/experiments/2026-12-19-nbest-ceiling.md)。

## 用外部模型重排

`nbest` 匯出每一句的前 N 名候選句，外部模型打分後，`rerank` 依分數選出首選，存成和 `run` 同格式的結果檔，可以直接用 `diff` 做配對檢定。大模型老師就是這樣評選的，完整指令見 [docs/experiments/2026-12-23-teacher-selection.md](../docs/experiments/2026-12-23-teacher-selection.md)。

```powershell
cargo run --release -p ime-bench -- nbest --n 20 --out data/bench/nbest.jsonl
cargo run --release -p ime-bench -- rerank --nbest data/bench/nbest.jsonl --scores data/bench/scores.jsonl --weight 0.8 --out data/bench/reranked.json
```

分數檔一行一句：`{"id": "句子編號", "scores": {"候選句": 對數機率}}`，用自然對數。`--weight` 是 n-gram 分數的權重（預設 0，只看外部模型），可以重複指定來一次比較多個值。結果檔沒有按鍵，延遲欄都是 0。
