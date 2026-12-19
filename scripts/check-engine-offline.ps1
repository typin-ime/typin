# ADR 0007：引擎程序不得依賴任何網路 crate。列出 ime-engine 的所有正常依賴（所有平台），
# 碰到已知的網路相關 crate 就失敗。CI 每次都跑。
#
#   pwsh scripts/check-engine-offline.ps1

$ErrorActionPreference = 'Stop'

$banned = @(
    'reqwest', 'hyper', 'hyper-util', 'h2', 'h3', 'http', 'http-body', 'ureq', 'curl', 'curl-sys', 'isahc',
    'surf', 'attohttpc', 'tokio', 'async-std', 'mio', 'socket2', 'rustls', 'native-tls', 'openssl',
    'openssl-sys', 'tungstenite', 'tokio-tungstenite', 'quinn', 'trust-dns-resolver', 'hickory-resolver',
    'url', 'windows-sys-networking'
)

$lines = cargo tree -p ime-engine --target all -e normal,build --prefix none --format '{p}'
if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
$crates = $lines | ForEach-Object { ($_ -split ' ')[0] } | Sort-Object -Unique
$hits = $crates | Where-Object { $banned -contains $_ }
if ($hits) { throw "ime-engine 依賴了網路相關的 crate：$($hits -join ', ')" }
Write-Host "ime-engine 的 $($crates.Count) 個依賴都不涉及網路：$($crates -join ', ')"
