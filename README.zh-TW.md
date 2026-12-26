<p align="center"><img src="settings/web/logo.svg" width="96" alt=""></p>
<h1 align="center">Typin 注音</h1>
<p align="center">打字，不該這麼累。</p>
<p align="center"><a href="README.md">English</a> · 繁體中文</p>

Typin 是 Windows 上免費、開放原始碼的注音輸入法，為台灣的繁體中文設計。一次打完一整句，它會看整句話和前面的文字來選字。所有運算都在你的電腦上，輸入法完全不連網。

> [!NOTE]
> 第一個 Beta 還沒發布，目前要[自己從原始碼建置](docs/development.md)。

![打「寄到地址」，第二個候選就是事先存好的完整地址](docs/images/quick-phrase.webp)

## 功能

- **主題詞庫**：動漫、遊戲等專有名詞一包一包分好，用不到的可以關掉，也能匯入你自己的。
- **表情符號與顏文字**：打「笑」，按 `` ` ``，就能選 😂 或 (≧▽≦)。
- **快速片語**：打幾個字，帶出一長串，例如你的地址。
- **數字與日期**：1234 變成壹仟貳佰參拾肆，打「今天」帶出日期，西元年和民國年也能互換。
- **看得到的學習紀錄**：它會記住你選過的字。記了什麼都看得到，也都能刪。
- **字形偏好**：要寫「臺」還是「台」，選一次就統一。
- **鄰鍵容錯**：不小心按到隔壁鍵，整句明顯不通時會幫你修正。
- **重新選字**：選取已經送出的字，按 <kbd>Win</kbd>+<kbd>/</kbd> 就能重選。
- **其他選項**（預設關閉）：中英混打、自動補聲調、ㄣㄥ 不分這類模糊音、讀音查詢。

![「笑」的表情符號與顏文字](docs/images/emoji.webp)

![Typin 設定](docs/images/settings.webp)

## 安裝

**需要：** 64 位元的 Windows 11。目前只有大千鍵盤配列，也還不支援 32 位元的程式。

Beta 發布後，安裝檔會放在 [Releases](https://github.com/typin-ime/typin/releases)。在那之前，請照[開發說明](docs/development.md)建置與安裝。

Beta 沒有程式碼簽章，打開安裝檔時 Windows 會跳出警告；智慧型應用程式控制開啟時不能安裝。每個警告的意思與做法見[安裝說明](docs/install.zh-TW.md)。請只從 Releases 下載。

裝好後按 <kbd>Win</kbd>+<kbd>Space</kbd>，切到「Typin 注音」就能開始打字。

| 按鍵 | 作用 |
|---|---|
| <kbd>Enter</kbd> | 送出整句 |
| <kbd>←</kbd> <kbd>→</kbd> | 移到想改的詞 |
| <kbd>↓</kbd> | 打開候選窗，用 <kbd>1</kbd>–<kbd>0</kbd> 選字 |
| <kbd>Tab</kbd> | 整句換另一種選字 |
| <kbd>Shift</kbd> | 切換中英文 |
| <kbd>`</kbd> | 符號表；候選窗開著時是表情 |
| <kbd>Win</kbd>+<kbd>/</kbd> | 重選已經送出的字 |
| <kbd>Ctrl</kbd>+<kbd>2</kbd>–<kbd>9</kbd> | 把前面 2–9 個字存成自訂詞 |
| <kbd>Shift</kbd>+<kbd>Delete</kbd> | 別再優先選這個候選 |

其他選項在開始功能表的「Typin 設定」。

## 隱私

不用帳號、沒有遙測，輸入法也不連網。它記住的東西都存成文字檔，你可以打開、修改、刪除。每個檔案都列在[隱私說明](PRIVACY.zh-TW.md)。

## 回報問題與參與

- 選錯字、當掉、想要的功能：[開 issue](https://github.com/typin-ime/typin/issues/new/choose)，中英文都可以。
- 安全性問題：見 [SECURITY.md](SECURITY.md)。
- 程式、資料與文件：見 [CONTRIBUTING.md](CONTRIBUTING.md)與[文件目錄](docs/README.md)。

## 授權

程式以 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 授權，任選其一。資料檔另行授權：

| 資料 | 授權 |
|---|---|
| 基礎詞庫，由[新酷音](https://codeberg.org/chewing/libchewing-data)衍生 | LGPL-2.1 |
| 雙詞頻，由新酷音衍生 | CC BY 4.0 |
| 重排模型 | [Apache-2.0](data/reranker.bin.NOTICE.txt) |
| 表情的名稱與關鍵字，由 Unicode CLDR 衍生 | [Unicode-3.0](data/emoji.NOTICE.txt) |
| 官方主題詞庫，放在 [typin-data](https://github.com/typin-ime/typin-data) | CC BY-SA 4.0 |
