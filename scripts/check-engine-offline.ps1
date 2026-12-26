# ADR 0007：引擎、薄殼與安裝時執行的動作不得連網。列出它們的所有正常依賴（所有平台），碰到已知的網路相關 crate，
# 或開了 Windows 的網路 API，就失敗。只有 ime-updater 可以連網。CI 每次都跑。
#
#   pwsh scripts/check-engine-offline.ps1

$ErrorActionPreference = 'Stop'

$banned = @(
    'reqwest', 'hyper', 'hyper-util', 'h2', 'h3', 'http', 'http-body', 'ureq', 'curl', 'curl-sys', 'isahc',
    'surf', 'attohttpc', 'tokio', 'async-std', 'mio', 'socket2', 'rustls', 'native-tls', 'openssl',
    'openssl-sys', 'tungstenite', 'tokio-tungstenite', 'quinn', 'trust-dns-resolver', 'hickory-resolver',
    'url', 'windows-sys-networking', 'ime-updater'
)

foreach ($package in 'ime-engine', 'ime-tsf', 'ime-setup') {
    $lines = cargo tree -p $package --target all -e features,normal,build --prefix none --format '{p}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $network = $lines | Where-Object { $_ -match 'feature "Win32_Networking' }
    if ($network) { throw "$package 開了 Windows 的網路 API：$(($network | Sort-Object -Unique) -join ', ')" }
    $crates = $lines | ForEach-Object { ($_ -split ' ')[0] } | Sort-Object -Unique
    $hits = $crates | Where-Object { $banned -contains $_ }
    if ($hits) { throw "$package 依賴了網路相關的 crate：$($hits -join ', ')" }
    Write-Host "$package 的 $($crates.Count) 個依賴都不涉及網路：$($crates -join ', ')"
}
