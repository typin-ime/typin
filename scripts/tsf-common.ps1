# tsf-install.ps1、tsf-uninstall.ps1 與 smoke.ps1 共用的設定與函式（以 dot-source 載入）。

$Root = Resolve-Path (Join-Path $PSScriptRoot '..')
$InstallDir = Join-Path $env:ProgramFiles 'Typin Dev'
# 與 crates/tsf/src/lib.rs 的 CLSID、PROFILE 一致。
$Clsid = '{ACA3C062-7FD5-4018-9366-9AD488F2158E}'
$ProfileGuid = '{CBA806E1-1C14-48AB-B35D-5D1584AD0598}'
$Artifacts = @(
    (Join-Path $Root 'target\release\ime_tsf.dll'),
    (Join-Path $Root 'target\release\ime-engine.exe'),
    (Join-Path $Root 'settings\target\release\ime-settings.exe'),
    (Join-Path $Root 'data\base.dict'),
    # 詞庫散佈時必須附上授權與出處；設定介面的「關於」也從這裡讀。
    (Join-Path $Root 'data\base.dict.NOTICE.txt'),
    (Join-Path $Root 'data\symbols.txt'),
    (Join-Path $Root 'data\symbols.NOTICE.txt'),
    (Join-Path $Root 'data\emoji.txt'),
    (Join-Path $Root 'data\emoji-picks.txt'),
    (Join-Path $Root 'data\emoji.NOTICE.txt')
)
# 有就一起裝：重排模型。沒有時引擎只用 n-gram 選字。
# 每個檔案都附 `<檔名>.NOTICE.txt`（授權與出處），和檔案一起裝、一起移除。
$OptionalArtifacts = @(
    (Join-Path $Root 'data\reranker.bin')
)
# 開始功能表裡的設定介面，所有使用者共用。
$SettingsShortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'Typin 設定.lnk'
# 定名前的捷徑，安裝與移除時一併清掉。
$OldSettingsShortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) '輸入法設定.lnk'

function Invoke-Native {
    $exe, $rest = $args
    & $exe @rest
    if ($LASTEXITCODE -ne 0) { throw "$exe $rest failed ($LASTEXITCODE)" }
}

# regsvr32 是視窗程式，PowerShell 不會等它；用 Start-Process 等它結束並檢查結果。
function Invoke-Regsvr32([string]$Dll, [switch]$Unregister) {
    $argv = @('/s')
    if ($Unregister) { $argv += '/u' }
    $argv += "`"$Dll`""
    $p = Start-Process regsvr32 -ArgumentList $argv -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "regsvr32 $argv failed ($($p.ExitCode))" }
}

# 以系統管理員身分在新視窗重新執行目前的腳本，等它結束。
function Start-ElevatedSelf([string]$Script, [string[]]$Arguments) {
    $shell = (Get-Process -Id $PID).Path
    $argv = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$Script`"") + $Arguments
    $p = Start-Process $shell -Verb RunAs -Wait -PassThru -ArgumentList $argv
    if ($p.ExitCode -ne 0) { throw "系統管理員步驟失敗（$($p.ExitCode)），細節見剛才的視窗。" }
}

# 系統管理員視窗裡執行；失敗時停住讓使用者看得到錯誤。
function Invoke-Elevated([scriptblock]$Body) {
    try {
        & $Body
    } catch {
        Write-Host $_ -ForegroundColor Red
        Read-Host '失敗了，按 Enter 關閉'
        exit 1
    }
}

# 停掉從安裝目錄啟動的引擎與設定介面。只比對路徑：其他 worktree 的測試程式同名，不能一起關掉。
function Stop-Installed {
    $paths = 'ime-engine.exe', 'ime-settings.exe' | ForEach-Object { Join-Path $InstallDir $_ }
    Get-Process -Name ime-engine, ime-settings -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -in $paths } |
        Stop-Process -Force
}

# 還載著安裝目錄裡 ime_tsf.dll 的程式。DLL 被載入後無法在執行中替換，這些程式要重開才會用到
# 剛裝好的版本；在那之前它們用的是舊 DLL，和新引擎的協定版本不符時只能打英文。
# 讀不到模組清單的程式（例如以系統管理員身分執行的）會略過。
function Get-StaleHosts {
    $dll = Join-Path $InstallDir 'ime_tsf.dll'
    foreach ($p in Get-Process) {
        try {
            $loaded = $p.Modules | Where-Object { $_.FileName -like "$dll*" }
        } catch {
            continue
        }
        if ($loaded) {
            [pscustomobject]@{ 程式 = $p.ProcessName; PID = $p.Id; 視窗標題 = $p.MainWindowTitle }
        }
    }
}

# 把輸入法加進（或移出）目前使用者的輸入法清單。
function Set-InputMethod([switch]$Install, [switch]$Uninstall) {
    if (-not ('Typin.Input' -as [type])) {
        Add-Type -Namespace Typin -Name Input -MemberDefinition @'
[DllImport("input.dll", CharSet = CharSet.Unicode)]
public static extern bool InstallLayoutOrTip(string profile, uint flags);
'@
    }
    $ILOT_UNINSTALL = 0x1
    $flags = if ($Uninstall) { $ILOT_UNINSTALL } else { 0 }
    [Typin.Input]::InstallLayoutOrTip("0404:$Clsid$ProfileGuid", $flags)
}
