# 開發用安裝：建置 TSF 薄殼、引擎與設定介面，裝到 Program Files，註冊成「中文（台灣）」的輸入法，
# 並加進目前使用者的輸入法清單。複製與註冊需要系統管理員權限，會跳出一次 UAC。
#
#   pwsh scripts/tsf-install.ps1            # 建置 release 後安裝
#   pwsh scripts/tsf-install.ps1 -NoBuild   # 直接用現有的 target/release 產物
#
# 需要先有 data/base.dict（cargo run -p ime-tools --release -- build-dict），以及 Node.js（編譯設定介面的畫面）。
# 有 data/reranker.bin（重排模型，見 scripts/train-reranker）時一起裝，沒有就警告並只用 n-gram 選字。
# 只裝 64 位元 DLL：32 位元的程式暫時用不到這個輸入法。
# 移除：pwsh scripts/tsf-uninstall.ps1

param(
    [switch]$NoBuild,
    # 內部使用：以系統管理員身分重新執行自己，負責複製與註冊。
    [switch]$Elevated
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tsf-common.ps1')

if ($Elevated) {
    Invoke-Elevated {
        # 舊的引擎與設定介面還在跑的話先停掉，否則換不掉執行檔，新的 DLL 也會連到舊引擎。
        Stop-Installed
        New-Item -ItemType Directory -Force $InstallDir | Out-Null
        # 已載入的 DLL 不能覆蓋但可以改名：把舊的移開，下次安裝時再刪。
        Get-ChildItem $InstallDir -Filter 'ime_tsf.dll.old-*' | Remove-Item -ErrorAction SilentlyContinue
        $dll = Join-Path $InstallDir 'ime_tsf.dll'
        if (Test-Path $dll) {
            Rename-Item $dll "ime_tsf.dll.old-$(Get-Date -Format yyyyMMddHHmmss)"
        }
        foreach ($f in $Artifacts) { Copy-Item $f $InstallDir -Force }
        foreach ($f in $OptionalArtifacts) {
            $notice = "$f.NOTICE.txt"
            if (Test-Path $f) {
                Copy-Item $f, $notice $InstallDir -Force
            } else {
                # 不留下上次安裝的舊模型。
                $leaf = Split-Path $f -Leaf
                Remove-Item (Join-Path $InstallDir $leaf), (Join-Path $InstallDir "$leaf.NOTICE.txt") -ErrorAction SilentlyContinue
            }
        }
        Invoke-Regsvr32 $dll
        $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($SettingsShortcut)
        $shortcut.TargetPath = Join-Path $InstallDir 'ime-settings.exe'
        $shortcut.Save()
    }
    return
}

if (-not $NoBuild) {
    Invoke-Native cargo build --release -p ime-engine -p ime-tsf
    $settings = Join-Path $Root 'settings'
    Invoke-Native npm ci --prefix $settings
    Invoke-Native npm run build --prefix $settings
    Invoke-Native cargo build --release --manifest-path (Join-Path $settings 'Cargo.toml')
}
foreach ($f in $Artifacts) {
    if (-not (Test-Path $f)) { throw "找不到 $f" }
}
foreach ($f in $OptionalArtifacts) {
    if (-not (Test-Path $f)) {
        Write-Warning "找不到 $f：這次安裝沒有神經重排模型，只用 n-gram 選字，先前裝的模型也會移除。取得方式見 scripts/train-reranker。"
    }
}

# 註冊的圖示是使用者資料夾裡的檔案（crates/options/src/taskbar_icon.rs），註冊前就要有；之後由引擎補。
$icon = Join-Path $env:APPDATA 'Typin\taskbar.ico'
if (-not (Test-Path $icon)) {
    New-Item -ItemType Directory -Force (Split-Path $icon) | Out-Null
    $theme = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize' -ErrorAction SilentlyContinue
    $name = $theme.SystemUsesLightTheme -eq 0 ? 'zhuyin-dark.ico' : 'zhuyin-light.ico'
    Copy-Item (Join-Path $Root "crates\options\icons\$name") $icon
}

Start-ElevatedSelf -Script $PSCommandPath -Arguments @('-Elevated')
# 加進目前使用者的輸入法清單；必須以使用者本人（非系統管理員視窗）執行才會加到對的帳號。
if (-not (Set-InputMethod -Install)) { throw 'InstallLayoutOrTip 失敗' }

Write-Host "已安裝到 $InstallDir。"
Write-Host '在記事本按 Win+Space 切到「Typin 注音」即可打字；組字區按 Enter 送出。'
Write-Host '選項與主題詞庫在開始功能表的「Typin 設定」。'

# 剛換上新 DLL，所以現在還載著它的程式用的都是舊版（模組路徑不會因為改名而更新）。
$stale = @(Get-StaleHosts)
if ($stale.Count -gt 0) {
    Write-Host ''
    Write-Host '下列程式還在用舊版輸入法，請完全關閉後重開；在那之前它們可能只能打英文：' -ForegroundColor Yellow
    $stale | Format-Table -AutoSize | Out-Host
    Write-Host 'explorer、SearchHost 這類系統程式不好手動重開，登出再登入即可。'
}
