# 做出安裝檔：target/installer/TypinSetup-<版本>.exe（給使用者下載的）與 Typin.msi（可以單獨執行，功能用預設值）。
#
#   pwsh scripts/build-installer.ps1
#   pwsh scripts/build-installer.ps1 -Data target/update -Packs ../typin-data/packs -DataVersion 2026122601
#
# 需要 Node.js、Rust，以及 data/ 裡的詞庫與重排模型（見 docs/development.md）。打包用的是 Windows 內建的工具，
# 不必另外安裝。發布的步驟與簽章見 docs/releasing.md。

param(
    # 放著 base.dict、reranker.bin 等資料檔與授權說明的資料夾。
    [string]$Data = 'data',
    # 官方主題詞庫，一包一個資料夾；發布時用 typin-data 的 packs/。
    [string]$Packs = 'data/packs',
    # 資料的編號，和 build-update 的 --serial 相同。更新程序靠它判斷有沒有新的。
    [long]$DataVersion = 0,
    # 簽章用的憑證指紋；憑證要在這個帳號或這台電腦的憑證存放區。沒有給就不簽。
    [string]$SignWith,
    # 時間戳記伺服器。正式簽章一定要給，憑證過期後簽章才仍然有效。
    [string]$TimestampUrl
)

$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
# 參數裡的相對路徑是相對於使用者所在的位置。
$Data = Resolve-Path $Data
$Packs = Resolve-Path $Packs
$target = 'x86_64-pc-windows-msvc'
$out = Join-Path $root 'target/installer'
$files = Join-Path $out 'files'
$payload = Join-Path $out 'payload'

function Invoke-Native {
    $exe, $rest = $args
    & $exe @rest | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$exe $rest failed ($LASTEXITCODE)" }
}

function Find-SignTool {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    $found = Get-ChildItem $kits -Directory -Filter '10.*' -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64/signtool.exe' } |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $found) { throw '找不到 signtool.exe，請安裝 Windows SDK。' }
    $found
}

function Add-Signature([string[]]$Paths) {
    if (-not $SignWith) { return }
    $options = @('/sha1', $SignWith, '/fd', 'sha256', '/d', 'Typin')
    if (Test-Path "Cert:\LocalMachine\My\$SignWith") { $options += '/sm' }
    if ($TimestampUrl) { $options += '/tr', $TimestampUrl, '/td', 'sha256' }
    Invoke-Native $script:signTool sign /q @options @Paths
}

# 執行檔裡用到的每個 Rust 套件與它的授權全文；大多數授權要求散佈時附上。
function Write-ThirdPartyLicenses([string]$To) {
    $licenses = [ordered]@{}
    $missing, $mpl = @(), @()
    $groups = @(
        @('Cargo.toml', @('ime-engine', 'ime-tsf', 'ime-updater', 'ime-setup')),
        @('settings/Cargo.toml', @('ime-settings', 'ime-installer'))
    )
    foreach ($group in $groups) {
        $manifest, $packages = $group
        $metadata = cargo metadata --format-version 1 --locked --filter-platform $target --manifest-path $manifest
        if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
        $known = @{}
        foreach ($p in ($metadata | ConvertFrom-Json -AsHashtable).packages) { $known["$($p.name) v$($p.version)"] = $p }
        $used = foreach ($package in $packages) {
            cargo tree --locked --manifest-path $manifest -p $package --target $target -e normal --prefix none --format '{p}'
            if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
        }
        # `{p}` 後面可能有「(proc-macro)」或路徑。
        foreach ($name in $used | ForEach-Object { ($_ -split ' ')[0..1] -join ' ' } | Sort-Object -Unique) {
            $p = $known[$name]
            if (-not $p) { throw "cargo metadata 裡沒有 $name" }
            if (-not $p.source) { continue }
            $texts = Get-ChildItem (Split-Path $p.manifest_path) -File |
                Where-Object Name -Match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)' |
                ForEach-Object { (Get-Content $_ -Raw) -replace "`r`n", "`n" }
            # 有些套件沒附授權全文，從它們的 repo 抄在 scripts/licenses。
            $extra = switch -Regex ($p.name) {
                '^webview2-com' { 'webview2-com.txt' }
                '^alloc-stdlib$' { 'alloc-stdlib.txt' }
            }
            if ($extra) { $texts = @((Get-Content "scripts/licenses/$extra" -Raw) -replace "`r`n", "`n") }
            # MPL-2.0 的全文已經隨同一群套件（cssparser）附上，這裡只補名字。
            if (-not $texts -and $p.license -eq 'MPL-2.0') { $mpl += $name; continue }
            if (-not $texts) { $missing += "$name ($($p.license)) $($p.repository)" }
            foreach ($text in $texts) {
                $text = $text.Trim()
                if (-not $licenses.Contains($text)) { $licenses[$text] = [System.Collections.Generic.SortedSet[string]]::new() }
                [void]$licenses[$text].Add($name)
            }
        }
    }
    if ($missing) { throw "這些套件沒有授權全文，請放進 scripts/licenses：$($missing -join '、')" }
    foreach ($name in $mpl) {
        $text = @($licenses.Keys | Where-Object { $_ -match '^Mozilla Public License Version 2\.0' })[0]
        if (-not $text) { throw '找不到 MPL-2.0 的全文' }
        [void]$licenses[$text].Add($name)
    }
    $rule = '=' * 78
    $lines = @(
        'Typin includes the following Rust packages, the Microsoft WebView2 loader and a font.'
        'The unmodified source code of every Rust package is at https://crates.io/crates/<name>/<version>.'
        'The licenses of the Rust standard library are in RUST-LIBRARY-LICENSES.html.'
        ''
    )
    foreach ($entry in $licenses.GetEnumerator()) { $lines += $rule, ($entry.Value -join ', '), $rule, '', $entry.Key, '' }
    # 安裝與移除視窗的字型。
    $lines += $rule, 'Chiron GoRound TC (font)', $rule, '', ((Get-Content installer/web/fonts/OFL.txt -Raw) -replace "`r`n", "`n").Trim(), ''
    # webview2-com-sys 把它連結進執行檔。
    $lines += $rule, 'Microsoft WebView2 SDK (loader)', $rule, '', ((Get-Content scripts/licenses/webview2-sdk.txt -Raw) -replace "`r`n", "`n").Trim(), ''
    Set-Content $To ($lines -join "`n") -Encoding utf8NoBOM
}

$savedFlags, $savedPayload, $savedEncoding = $env:RUSTFLAGS, $env:TYPIN_PAYLOAD, [Console]::OutputEncoding
Push-Location $root
try {
    # cargo 的輸出是 UTF-8，中文 Windows 預設當成 Big5 讀。
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    if ($SignWith) { $script:signTool = Find-SignTool }
    if ($DataVersion -eq 0) { Write-Warning '沒有給 -DataVersion：只能自己試，不能發布。' }

    # 把 C 執行階段包進執行檔：乾淨的 Windows 沒有 vcruntime140.dll。
    # 指定 --target 之後輸出在另一個資料夾，不會讓平常的建置整個重來。
    $env:RUSTFLAGS = "$savedFlags -C target-feature=+crt-static".Trim()
    $env:TYPIN_PAYLOAD = $null
    Invoke-Native npm ci --prefix settings
    Invoke-Native npm run build --prefix settings
    Invoke-Native cargo build --release --locked --target $target -p ime-engine -p ime-tsf -p ime-updater -p ime-setup
    # 移除的視窗和安裝視窗是同一個套件；這時 TYPIN_PAYLOAD 是空的，裡面不會再包一份安裝檔。
    Invoke-Native cargo build --release --locked --target $target --manifest-path settings/Cargo.toml -p ime-settings -p ime-installer --bin ime-settings --bin ime-uninstaller
    $built = "target/$target/release"
    $builtSettings = "settings/target/$target/release"

    if (Test-Path $out) { Remove-Item $out -Recurse -Force }
    New-Item -ItemType Directory $files, $payload | Out-Null
    Copy-Item "$built/ime-engine.exe", "$built/ime_tsf.dll", "$built/ime-updater.exe", "$builtSettings/ime-settings.exe", "$builtSettings/ime-uninstaller.exe" $files
    foreach ($name in 'base.dict', 'base.dict.NOTICE.txt', 'reranker.bin', 'reranker.bin.NOTICE.txt', 'symbols.txt',
        'symbols.NOTICE.txt', 'emoji.txt', 'emoji-picks.txt', 'emoji.NOTICE.txt') {
        Copy-Item (Join-Path $Data $name) $files
    }
    Set-Content (Join-Path $files 'data-version') $DataVersion
    Copy-Item LICENSE-MIT, LICENSE-APACHE $files
    Write-ThirdPartyLicenses (Join-Path $files 'THIRD-PARTY-LICENSES.txt')
    Copy-Item (Join-Path (rustc --print sysroot) 'share/doc/rust/COPYRIGHT-library.html') (Join-Path $files 'RUST-LIBRARY-LICENSES.html')
    foreach ($pack in Get-ChildItem $Packs -Directory) {
        $to = New-Item -ItemType Directory (Join-Path $files 'packs' $pack.Name)
        Copy-Item (Join-Path $pack.FullName '*.txt') $to
    }

    $actions = Join-Path $out 'ime_setup.dll'
    Copy-Item "$built/ime_setup.dll" $actions
    # 先簽裡面的，再簽包著它們的。
    Add-Signature (@(Get-ChildItem $files -File | Where-Object Extension -In '.exe', '.dll').FullName + $actions)
    $msi = Join-Path $out 'Typin.msi'
    Invoke-Native cargo run --release --locked --target $target -p ime-tools -- build-msi --files $files --actions $actions --out $msi
    Add-Signature $msi

    Copy-Item $msi $payload
    Invoke-Native cargo run --release --locked --target $target -p ime-tools -- build-cab --files (Join-Path $files 'packs') --out (Join-Path $payload 'packs.cab')
    $env:TYPIN_PAYLOAD = $payload
    Invoke-Native cargo build --release --locked --target $target --manifest-path settings/Cargo.toml -p ime-installer --bin ime-installer
    $version = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).packages.Where({ $_.name -eq 'ime-setup' }).version
    $setup = Join-Path $out "TypinSetup-$version.exe"
    Copy-Item "$builtSettings/ime-installer.exe" $setup
    Add-Signature $setup
} finally {
    $env:RUSTFLAGS, $env:TYPIN_PAYLOAD = $savedFlags, $savedPayload
    [Console]::OutputEncoding = $savedEncoding
    Pop-Location
}

Get-Item $setup, $msi | Select-Object Name,
    @{ n = 'MB'; e = { [math]::Round($_.Length / 1e6, 1) } },
    @{ n = 'SHA256'; e = { (Get-FileHash $_).Hash } } | Format-List
