# 真的安裝、更新、移除一次，檢查每一步之後電腦的樣子。會改到這台電腦的輸入法清單，還會建立一個測試帳號，
# 所以只給 CI 或用完就丟的虛擬機使用；需要系統管理員權限。
#
#   pwsh scripts/build-installer.ps1
#   pwsh scripts/test-installer.ps1 -ThisComputerIsDisposable

param([switch]$ThisComputerIsDisposable)

$ErrorActionPreference = 'Stop'
if (-not $ThisComputerIsDisposable) { throw '這個測試會改動整台電腦；確定可以的話加上 -ThisComputerIsDisposable。' }

# cargo 的輸出是 UTF-8，中文 Windows 預設當成 Big5 讀。
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
# 和 build-installer.ps1 相同，才不會全部重新編譯。
$env:RUSTFLAGS = "$env:RUSTFLAGS -C target-feature=+crt-static".Trim()
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
$out = Join-Path $root 'target/installer'
$files = Join-Path $out 'files'
$msi = Join-Path $out 'Typin.msi'
$target = 'x86_64-pc-windows-msvc'
$installed = Join-Path $env:ProgramFiles 'Typin'
$roaming = Join-Path $env:APPDATA 'Typin'
$local = Join-Path $env:LOCALAPPDATA 'Typin'
$clsid = '{ACA3C062-7FD5-4018-9366-9AD488F2158E}'
$tip = "0404:$clsid{CBA806E1-1C14-48AB-B35D-5D1584AD0598}"
$shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'Typin.lnk'
$optionsKey = 'HKCU:\Software\Typin'

$script:failures = 0
function Assert([string]$What, [bool]$Ok) {
    Write-Host "$($Ok ? '  ok  ' : ' FAIL ') $What" -ForegroundColor ($Ok ? 'Green' : 'Red')
    if (-not $Ok) { $script:failures++ }
}

function Invoke-Msi([string]$Verb, [string]$Package, [int]$Expected = 0) {
    $script:log = Join-Path $out "msi-$((Get-ChildItem $out -Filter 'msi-*.log').Count + 1).log"
    $p = Start-Process msiexec -ArgumentList $Verb, "`"$Package`"", '/qn', '/l*v', "`"$log`"" -Wait -PassThru
    Assert "msiexec $Verb $(Split-Path $Package -Leaf)：$($p.ExitCode)，預期 $Expected" ($p.ExitCode -eq $Expected)
    if ($p.ExitCode -ne $Expected) {
        Select-String $log -Pattern 'return value 3|Error \d{4}|^(StopRunning|WriteUserIcon|AddForUser|RemoveForUser):' -Context 8, 1 | Out-Host
    }
    Select-String $log -Pattern '^(StopRunning|WriteUserIcon|AddForUser|RemoveForUser): ' | ForEach-Object { Write-Host "       $($_.Line)" }
}

function New-Package([string]$Name, [string]$Version, [string]$Fail = '') {
    $to = Join-Path $out $Name
    cargo run -q --release --locked --target $target -p ime-tools -- build-msi --files $files --actions (Join-Path $out 'ime_setup.dll') --out $to --version $Version --fail $Fail | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'build-msi failed' }
    $to
}

function Get-Entry {
    Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
        Where-Object {
            # Windows 不會列出 SystemComponent 是 1 的，MSI 自己的那一項就是。
            $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Typin' -and
            -not ($_.PSObject.Properties['SystemComponent'] -and $_.SystemComponent -eq 1)
        }
}

function Test-InList {
    $all = Get-WinUserLanguageList
    Write-Host "       $(@($all | ForEach-Object { "$($_.LanguageTag)：$($_.InputMethodTips -join ' ')" }) -join '；')"
    @($all | ForEach-Object InputMethodTips) -contains $tip
}

# 安裝時不讓別的程式把引擎叫起來的記號；留著的話，會有幾分鐘不能打字。
function Assert-NoMark { Assert '安裝中的記號拿掉了' (-not (Test-Path 'HKLM:\SOFTWARE\Typin Installing')) }

function Assert-Installed([string]$Version) {
    Assert-NoMark
    $same = Get-ChildItem $files -Recurse -File | Where-Object {
        $there = Join-Path $installed ([IO.Path]::GetRelativePath($files, $_.FullName))
        -not (Test-Path $there) -or (Get-FileHash $there).Hash -ne (Get-FileHash $_).Hash
    }
    Assert "$installed 裡的檔案都對（不同的有 $(@($same).Count) 個：$(@($same).Name -join '、')）" (@($same).Count -eq 0)
    $server = "HKLM:\SOFTWARE\Classes\CLSID\$clsid\InprocServer32"
    Assert '註冊的 DLL 在安裝資料夾' ((Test-Path $server) -and (Get-Item $server).GetValue('') -eq (Join-Path $installed 'ime_tsf.dll'))
    Assert '輸入法設定檔註冊了' (Test-Path "HKLM:\SOFTWARE\Microsoft\CTF\TIP\$clsid\LanguageProfile")
    Assert '在使用者的輸入法清單裡' (Test-InList)
    Assert '有工作列圖示' (Test-Path (Join-Path $roaming 'taskbar.ico'))
    Assert '官方主題詞庫放好了' (@(Get-ChildItem (Join-Path $roaming 'packs') -Filter *.txt).Count -eq @(Get-ChildItem (Join-Path $files 'packs') -Recurse -Filter *.txt).Count)
    Assert '開始功能表有設定' (Test-Path $shortcut)
    Assert "「已安裝的應用程式」裡有一項，版本 $Version" (@(Get-Entry).Count -eq 1 -and (Get-Entry).DisplayVersion -eq $Version)
    $uninstaller = Join-Path $installed 'ime-uninstaller.exe'
    Assert '「解除安裝」會打開我們的視窗' ((Get-Entry).UninstallString -eq "`"$uninstaller`"" -and (Get-Entry).DisplayIcon -eq $uninstaller)
}

function Assert-Removed {
    Assert "$installed 不見了" (-not (Test-Path $installed))
    foreach ($key in "HKLM:\SOFTWARE\Classes\CLSID\$clsid", "HKLM:\SOFTWARE\Microsoft\CTF\TIP\$clsid") {
        Assert "沒有留下 $key" (-not (Test-Path $key))
    }
    Assert '不在使用者的輸入法清單裡' (-not (Test-InList))
    Assert '沒有工作列圖示' (-not (Test-Path (Join-Path $roaming 'taskbar.ico')))
    Assert '沒有下載的資料' (-not (Test-Path $local))
    Assert '開始功能表沒有設定' (-not (Test-Path $shortcut))
    Assert '「已安裝的應用程式」裡沒有' (@(Get-Entry).Count -eq 0)
    Assert-NoMark
    if (Test-Path $installed) { Get-ChildItem $installed -Recurse | ForEach-Object { Write-Host "       留下 $($_.FullName)" } }
}

function Assert-Types {
    Start-Process (Join-Path $installed 'ime-engine.exe') -WindowStyle Hidden
    Start-Sleep 2
    $typed = cargo run -q --release --locked --target $target -p ime-tsf --example real_host -- dry 'su3cl3{enter}' | Out-String
    Write-Host $typed
    Assert '裝好的引擎打得出「你好」' ($typed -match '你好')
    $com = [Activator]::CreateInstance([Type]::GetTypeFromCLSID($clsid))
    Assert '載得到輸入法的 DLL' ($null -ne $com)
    # 開一個視窗，按鍵經過 Windows 送到輸入法。有的 CI 機器不讓視窗到前景，那就測不了。
    $typed = cargo run -q --release --locked --target $target -p ime-tsf --example real_host -- mode 2>&1 | Out-String
    $ok = $LASTEXITCODE -eq 0
    Write-Host $typed
    if ($typed -match '拿不到前景視窗') { Write-Warning '沒有測到在視窗裡打字' } else { Assert '在視窗裡打得出中文' $ok }
}

Push-Location $root
try {
    Assert '測試前沒有裝過' (-not (Test-Path $installed) -and @(Get-Entry).Count -eq 0)
    $version = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).packages.Where({ $_.name -eq 'ime-setup' }).version
    $next = New-Package 'next.msi' '99.0.0'
    $broken = New-Package 'broken.msi' '98.0.0' 'true'

    Write-Host "`n第一次安裝失敗：什麼都不留下"
    Invoke-Msi '/i' $broken 1603
    Assert-Removed

    Write-Host "`n安裝視窗用的那條路：停止、安裝、重新安裝"
    $env:TYPIN_MSI = $msi
    cargo test --release --locked --target $target --manifest-path settings/Cargo.toml -p ime-installer the_window_installs -- --ignored --nocapture | Out-Host
    Assert '安裝視窗的測試通過' ($LASTEXITCODE -eq 0)
    Assert-Installed $version
    Assert '第一次安裝就打開所有主題詞庫' (@(Get-Content (Join-Path $roaming 'packs/enabled.list')).Count -eq @(Get-ChildItem (Join-Path $roaming 'packs') -Filter *.txt).Count)
    Assert-Types

    Write-Host "`n使用者用了一陣子"
    $mine = "我的詞`tㄨㄛˇ ㄉㄜ˙ ㄘˊ`n"
    Set-Content (Join-Path $roaming 'user_dict.txt') $mine -Encoding utf8NoBOM -NoNewline
    New-Item $optionsKey -Force | Out-Null
    Set-ItemProperty $optionsKey FuzzySounds 1 -Type DWord
    $pack = (Get-ChildItem (Join-Path $roaming 'packs') -Filter *.txt | Select-Object -First 1).BaseName
    Set-Content (Join-Path $roaming 'packs/enabled.list') "$pack`n" -Encoding utf8NoBOM -NoNewline
    function Assert-Kept {
        Assert '使用者的詞還在' ((Get-Content (Join-Path $roaming 'user_dict.txt') -Raw -Encoding utf8).StartsWith('我的詞'))
        Assert '選項還在' ((Get-ItemProperty $optionsKey).FuzzySounds -eq 1)
        Assert '主題詞庫的開關還在' ((Get-Content (Join-Path $roaming 'packs/enabled.list') -Raw).Trim() -eq $pack)
    }
    # 像瀏覽器或 Word 一樣，載著輸入法的 DLL 一直開著。
    $holder = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-Command',
        "`"[void][Activator]::CreateInstance([Type]::GetTypeFromCLSID('$clsid')); Start-Sleep 600`""
    Start-Sleep 3
    Assert '有程式載著 DLL' (@($holder.Modules | Where-Object ModuleName -EQ 'ime_tsf.dll').Count -eq 1)
    Assert '引擎開著' ($null -ne (Get-Process ime-engine -ErrorAction SilentlyContinue))

    Write-Host "`n更新失敗：原本的還能用"
    Invoke-Msi '/i' $broken 1603
    Assert-Installed $version
    Assert-Kept

    Write-Host "`n更新"
    Invoke-Msi '/i' $next
    Assert-Installed '99.0.0'
    Assert-Kept
    Assert '載著舊 DLL 的程式沒有被關掉' (-not $holder.HasExited)
    Assert-Types
    Invoke-Msi '/i' $msi 1603
    Assert-Installed '99.0.0'

    Write-Host "`n移除，DLL 和引擎都還開著"
    schtasks /Create /F /TN 'Typin Updater' /SC DAILY /TR 'cmd /c exit' | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $local 'updates/2026010101-1') | Out-Null
    Invoke-Msi '/x' $next
    Assert-Removed
    Assert-Kept
    schtasks /Query /TN 'Typin Updater' 2>&1 | Out-Null
    Assert '更新的排程工作不見了' ($LASTEXITCODE -ne 0)
    $holder | Stop-Process

    Write-Host "`n移除視窗用的那條路，視窗開著"
    Invoke-Msi '/i' $next
    Assert-Installed '99.0.0'
    $window = Start-Process (Join-Path $installed 'ime-uninstaller.exe') -PassThru
    Start-Sleep 5
    Assert '移除的視窗打得開' (-not $window.HasExited)
    cargo test --release --locked --target $target --manifest-path settings/Cargo.toml -p ime-installer the_window_removes -- --ignored --nocapture | Out-Host
    Assert '移除視窗的測試通過' ($LASTEXITCODE -eq 0)
    Assert '移除的視窗沒有被關掉' (-not $window.HasExited)
    $window | Stop-Process -ErrorAction SilentlyContinue
    Assert-Removed
    Assert-Kept

    Write-Host "`n選了刪除：使用者的東西都不見，自選資料夾裡別的檔案還在"
    Invoke-Msi '/i' $next
    $folder = New-Item -ItemType Directory -Force (Join-Path $out '同步')
    foreach ($name in 'user_dict.txt', 'user_dict.learned.txt', 'quick_phrases.txt', 'glyphs.txt', 'photo.jpg') { Set-Content (Join-Path $folder $name) 'x' }
    Set-ItemProperty $optionsKey UserFolder $folder.FullName
    cargo test --release --locked --target $target --manifest-path settings/Cargo.toml -p ime-installer the_window_erases -- --ignored --nocapture | Out-Host
    Assert '刪除的測試通過' ($LASTEXITCODE -eq 0)
    Assert-Removed
    Assert '使用者的資料夾不見了' (-not (Test-Path $roaming))
    Assert '選項不見了' (-not (Test-Path $optionsKey))
    Assert '自選資料夾只剩別的檔案' (@(Get-ChildItem $folder).Name -join ',' -eq 'photo.jpg')

    Write-Host "`n一般帳號安裝，由系統管理員授權"
    # CI 不能按 UAC 的「是」，改用同樣效果的做法：系統管理員先核准這個 MSI，再由一般帳號安裝。
    $name = 'typin-test'
    $password = ConvertTo-SecureString "T-$([guid]::NewGuid())" -AsPlainText -Force
    New-LocalUser $name -Password $password | Out-Null
    try {
        $shared = New-Item -ItemType Directory -Force (Join-Path $env:PUBLIC 'typin-test')
        Copy-Item $msi $shared
        $sharedMsi = Join-Path $shared 'Typin.msi'
        icacls $shared /grant "${name}:(OI)(CI)M" /T | Out-Null
        Invoke-Msi '/jm' $sharedMsi
        if (Test-Path $roaming) { Remove-Item (Join-Path $roaming 'packs') -Recurse }
        $login = [pscredential]::new($name, $password)
        $userLog = Join-Path $shared 'user.log'
        $p = Start-Process msiexec -Credential $login -LoadUserProfile -WorkingDirectory $shared -Wait -PassThru -ArgumentList '/i', "`"$sharedMsi`"", '/qn', '/l*v', "`"$userLog`""
        Assert "一般帳號安裝：$($p.ExitCode)" ($p.ExitCode -eq 0)
        Select-String $userLog -Pattern '^(WriteUserIcon|AddForUser): ' -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "       $($_.Line)" }
        if ($p.ExitCode -ne 0 -and (Test-Path $userLog)) { Get-Content $userLog -Tail 60 | Out-Host }
        Assert '程式檔裝好了' (Test-Path (Join-Path $installed 'ime_tsf.dll'))
        $theirs = Join-Path (Split-Path $env:USERPROFILE) "$name/AppData/Roaming/Typin"
        Assert '圖示與主題詞庫在一般帳號那邊' ((Test-Path (Join-Path $theirs 'taskbar.ico')) -and (Test-Path (Join-Path $theirs 'packs')))
        Assert '沒有寫到系統管理員這邊' (-not (Test-Path (Join-Path $roaming 'packs')))
        $check = Join-Path $shared 'list.txt'
        # 這個指令把整份清單當成一個物件送出來，要先存進變數才會一項一項處理。
        $command = "`$all = Get-WinUserLanguageList; `$all | ForEach-Object InputMethodTips | Set-Content '$check'"
        Start-Process powershell -Credential $login -LoadUserProfile -WorkingDirectory $shared -Wait -ArgumentList '-NoProfile', '-Command', "`"$command`""
        if (Test-Path $check) { Write-Host "       $(@(Get-Content $check) -join ' ')" }
        Assert '在一般帳號的輸入法清單裡' ((Test-Path $check) -and @(Get-Content $check) -contains $tip)
        Invoke-Msi '/x' $sharedMsi
        Assert "$installed 不見了" (-not (Test-Path $installed))
    } finally {
        Remove-LocalUser $name
        Remove-Item $shared -Recurse -Force -ErrorAction SilentlyContinue
    }
} finally {
    Pop-Location
}
if ($failures) { throw "$failures 項不對" }
Write-Host "`n全部通過" -ForegroundColor Green
