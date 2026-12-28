# 發布資料更新

使用者打開「自動更新」之後，更新程序 `ime-updater` 每天下載一次新的詞庫、主題詞庫與模型（[ADR 0007](adr/0007-engine-never-touches-network.md)）。這份文件寫給維護者：怎麼準備金鑰、怎麼發布。程式本身的新版本不走這裡。

## 運作方式

- 資料放在 [typin-data 的 Releases](https://github.com/typin-ime/typin-data/releases)，更新程序只看標成 Latest 的那一次。所以那個 repo 的正式 release 都必須是資料更新；基礎詞庫的原始資料也放在那裡，但標成 pre-release，更新程序看不到。
- `manifest.txt` 列出每個檔案的大小與 SHA-256，用專案自己的金鑰簽章（ECDSA P-256）。更新程序先驗簽章，再下載和電腦上不一樣的檔案；全部對得上才安裝，少一個或錯一個就全部不裝。
- 下載的資料放在 `%LOCALAPPDATA%\Typin\updates`，主題詞庫放進使用者的主題詞庫資料夾。已經有的主題詞庫維持原本的開關，新的群組是關著的。
- 裝好後通知引擎，正在打的字送出之後就換成新的，不必重新登入。新的詞庫讀不懂時，引擎繼續用原本的。
- 每次發布有一個編號。比電腦上舊的不會裝，所以不能靠重新發布舊的來撤回，要用新的編號發布修好的資料。

## 第一次：產生金鑰

```powershell
cargo run --release -p ime-tools -- update-key --out <repo 以外的位置>\typin-update-key.txt
```

把印出來的公鑰加進 `crates/update/src/lib.rs` 的 `RELEASE_KEYS`。公鑰可以公開。

私鑰只有維護者能有，不進任何 repo，也不放進 CI：

- 備份到另一個安全的地方，例如密碼管理程式。遺失了就不能再發布更新，要等使用者裝新版的程式才能換金鑰。
- 外流時，別人簽的資料也會被接受。立刻產生新的金鑰，發布只認得新公鑰的程式。

平常要換金鑰時，先發布同時列出新舊兩把公鑰的程式，等大家都更新了，再改用新的簽。

## 每次發布

1. 準備好 `data/`：用 `build-dict` 產生 `base.dict` 與它的授權說明（見[開發說明](development.md)），放好 `reranker.bin`。換了模型時，把 `reranker.bin.NOTICE.txt` 裡 `Neural reranker v1.0.0` 的版本號往上加：換了模型結構加第一個數字，重新訓練加第二個，只修小問題加第三個。設定的「更新」頁顯示的版本就是從那裡讀的。換了詞庫或模型時，先確認評測分數沒有下降。
2. 主題詞庫從 typin-data 的 `packs/` 拿，用已經合併的版本。
3. 做出要上傳的檔案。編號是年月日加兩位數，表示當天第幾次：

   ```powershell
   cargo run --release -p ime-tools -- build-update --key <私鑰檔> --serial 2026122601 --packs <typin-data>\packs
   ```

   輸出在 `target/update`。少了任何一個檔案或授權說明都會失敗。
4. 上傳全部檔案，標籤用編號：

   ```powershell
   gh release create 2026122601 --repo typin-ime/typin-data --title "Data 2026122601" --notes-file <說明檔> (Get-Item target\update\*)
   ```

5. 打開「自動更新」檢查一次，確認裝得起來。

安裝檔附的資料也用同一個指令的輸出，做安裝檔時把編號交給 `-DataVersion`（見[發布程式的新版本](releasing.md)），更新程序才知道附的是第幾號，不會換成更舊的。

資料檔的格式改到舊程式讀不懂時，把 `crates/update/src/manifest.rs` 的 `FORMAT` 加一。舊程式看到之後不會下載，只會請使用者更新程式。

## 測試

`crates/updater/tests` 對著這台電腦上的假伺服器執行真的更新程序，檢查關著時沒有任何連線、送出的請求裡只有檔名、竄改過的檔案不會安裝。要自己試時，用測試金鑰簽一份，再加上 `--from`、`--key`、`--options-key` 與各個位置的參數，才不會動到自己的設定：參數寫在 `crates/updater/src/main.rs` 開頭。
