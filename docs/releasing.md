# 發布程式的新版本

這份文件寫給維護者：怎麼做出安裝檔、怎麼簽章。只更新詞庫、主題詞庫或模型時不必發布程式，見[發布資料更新](releasing-data.md)。

## 安裝檔裡有什麼

`scripts/build-installer.ps1` 做出兩個檔案，放在 `target/installer`：

- `Typin.msi`：全部的程式與資料。它負責複製檔案、註冊、更新、移除，中途失敗會復原。由 `ime-tools build-msi` 直接用 Windows 內建的 MSI 介面產生，各步驟寫在 [`crates/tools/src/msi.rs`](../crates/tools/src/msi.rs)。
- `TypinSetup-<版本>.exe`：使用者下載的那一個。它是[安裝視窗](development.md#安裝視窗)，裡面包著 MSI 與官方主題詞庫。

MSI 裡還有 `ime-uninstaller.exe`，Windows 的「解除安裝」會打開它。

為什麼這樣分工見 [ADR 0014](adr/0014-msi-behind-the-setup-window.md)。

## 步驟

1. 改 `Cargo.toml` 的 `workspace.package.version`，以及 `settings/` 與 `installer/` 的版本。更新時 Windows 靠版本判斷新舊，只看前三個數字。
2. 準備資料。照[發布資料更新](releasing-data.md#每次發布)做出 `target/update`，不必真的發布。
3. 做出安裝檔。`-DataVersion` 是上一步的編號：

   ```powershell
   pwsh scripts/build-installer.ps1 -Data target/update -Packs <typin-data>\packs -DataVersion 2026122601
   ```

4. 在自己的電腦安裝、更新一次，打幾句話，再跑[冒煙測試](smoke-tests.md)。
5. 把基礎詞庫的原始資料包成 `libchewing-data-<commit 前七碼>.zip`：LGPL-2.1 要求在同一個地方提供。用 [typin-data 的那一份](https://github.com/typin-ime/typin-data/releases/tag/libchewing-data-6edeee8)就好。換 commit 時才重新包 `dict/chewing_v4` 與授權檔，以 pre-release 放上 typin-data，再改 `scripts/fetch-libchewing-data.ps1` 裡的 SHA-256。
6. 把安裝檔、MSI 與上面的壓縮檔放上 Releases，說明用中文寫，列出它們的 SHA-256。

## 簽章

加上 `-SignWith <憑證指紋>`，就會依序簽裡面的程式、MSI、安裝檔。正式的憑證還要加 `-TimestampUrl <時間戳記伺服器>`，憑證到期後簽章才仍然有效。憑證要先裝在這台電腦或這個帳號，需要 Windows SDK 的 `signtool`。

Beta 沒有正式憑證，不加這兩個參數。CI 每次都用臨時的測試憑證簽一次，確認流程能用。

## 測試

CI 的 `installer` job 執行 [`scripts/test-installer.ps1`](../scripts/test-installer.ps1)，在用完就丟的機器上真的安裝：失敗時復原、更新時留著使用者的東西、移除後不留檔案、選擇刪除時使用者的東西都不見、一般帳號由系統管理員授權。它會改動整台電腦，不要在自己的電腦執行。
