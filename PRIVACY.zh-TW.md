# 隱私說明

[English](PRIVACY.md)

你打的字只留在你的電腦上。Typin 不用帳號、沒有遙測、沒有廣告，我們不會收到任何資料。

## 會讀到什麼

| 內容 | 用途 | 會留下嗎 |
|---|---|---|
| 切到 Typin 時按的鍵 | 組成句子 | 只在記憶體，送出或清除為止 |
| 游標前最多 128 個字元 | 選出符合前文的字 | 只在記憶體 |
| 你選取或剛送出的文字，以及它前後的文字 | 按 <kbd>Win</kbd>+<kbd>/</kbd> 重新選字 | 只在記憶體 |

在密碼欄，Typin 不讀游標前後的文字，也只能打英文和數字。有些程式會自己在密碼欄關掉輸入法。

選字由同一台電腦上的另一個程式 `ime-engine.exe` 負責，它拒絕來自其他電腦的連線。

設定視窗會看這台電腦上有沒有其他注音輸入法的使用者詞庫。只有你按「匯入」時才會打開來讀，不會改到它；匯入的詞存成一包主題詞庫。

## 會存下什麼

都是 `%APPDATA%\Typin` 裡的文字檔，可以打開、修改、備份、刪除。

| 檔案 | 內容 |
|---|---|
| `user_dict.txt` | 你加的自訂詞，與你隱藏的詞 |
| `user_dict.learned.txt` | 從你選過的字學到的紀錄：詞、注音、前一個詞、次數與日期 |
| `quick_phrases.txt` | 快速片語 |
| `glyphs.txt` | 字形偏好，例如要用「臺」還是「台」 |
| `packs\` | 主題詞庫，包含你匯入的清單。移除的主題詞庫會留到你下次打開設定，方便復原 |
| `*.corrupt.*` | 讀不懂的檔案的備份 |
| `taskbar.ico` | 你選的工作列圖示 |

每筆學習紀錄只有一個詞和它的前一個詞，沒有整句話，而且只記在你手動選過字的地方。如果用 `UserFolder` 換過資料夾，前四個檔案會在那裡。

打開自動更新之後，下載的詞庫與模型，以及上次檢查的時間和結果，放在 `%LOCALAPPDATA%\Typin\updates`。

選項存在登錄檔的 `HKEY_CURRENT_USER\Software\Typin`。

設定視窗的畫面由 Windows 內建的 Microsoft Edge WebView2 顯示，它的工作檔案在 `%LOCALAPPDATA%\io.github.typin-ime.settings`。

這些檔案都沒有加密，用你的 Windows 帳號執行的程式都讀得到。

## 什麼時候會連網

**輸入法與引擎：永遠不會。** 裡面沒有連網的程式碼，引擎的每次改動都會自動檢查。

**設定視窗：** Typin 自己的程式碼也不連網，但有兩件事會：

- WebView2 是微軟的元件，設定視窗開著時會自己更新元件。那個視窗會顯示你的詞，但畫面不允許發出網路要求。詳情見微軟的[隱私權聲明](https://privacy.microsoft.com/privacystatement)。
- 按「原始碼」、「回報問題」或「前往下載」時，會用瀏覽器打開 GitHub。

**自動更新：** 預設關閉，由你在「Typin 設定」›「更新」打開。關著時不會連網，也沒有程式在背景等。

打開之後，另一個程式 `ime-updater.exe` 每天檢查一次，你按「檢查」時也會。它從我們在 GitHub 的發布頁下載詞庫、主題詞庫與模型，只用檔名要檔案，不會送出你的詞、設定、版本或任何識別碼。和一般下載一樣，GitHub 看得到你的 IP 位址，詳情見 [GitHub 的隱私權聲明](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)。簽章是我們的檔案才會使用。

## 怎麼刪除

- **學習紀錄**：「Typin 設定」›「學習紀錄」，可以刪一筆或全部忘記。
- **自訂詞與主題詞庫**：「Typin 設定」›「詞庫」。
- **全部**：移除 Typin，再刪掉 `%APPDATA%\Typin`、`%LOCALAPPDATA%\Typin`、`%LOCALAPPDATA%\io.github.typin-ime.settings` 與上面的登錄機碼。只移除 Typin 時會保留它們，重新安裝後你的詞還在。

## 回報問題時

GitHub 的 issue 是公開的。請不要附上這些檔案，並把私人內容換成編的。

程式當掉時，Windows 可能會依你的 Windows 設定，自己把當機報告傳給微軟。
