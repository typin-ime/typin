# 宿主冒煙測試（Seam C，ADR 0013）：安裝開發版輸入法，在真的宿主程式裡打字比對，再移除。
#
#   pwsh scripts/smoke.ps1                  # 建置、安裝、測全部宿主、移除（跳三次 UAC）
#   pwsh scripts/smoke.ps1 -KeepInstalled   # 測完留著開發版輸入法
#   pwsh scripts/smoke.ps1 -SkipInstall     # 直接測已安裝的版本，不安裝也不移除（只有 admin 宿主跳 UAC）
#   pwsh scripts/smoke.ps1 -HostName notepad
#
# 執行期間會模擬按鍵，別操作電腦。說明與新增宿主的方法：docs/smoke-tests.md

param(
    [string[]]$HostName = @(),
    # 用現有的 target/release 產物安裝，不重新建置輸入法。
    [switch]$NoBuild,
    [switch]$SkipInstall,
    [switch]$KeepInstalled
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tsf-common.ps1')

$smoke = Join-Path $Root 'target\release\ime-smoke.exe'
$engine = Join-Path $InstallDir 'ime-engine.exe'
$out = Join-Path $Root "target\smoke\$(Get-Date -Format yyyyMMdd-HHmmss)"
# 以 pwsh -File 執行時，逗號分開的名稱會是一整個字串。
$hostArgs = @($HostName -split ',' | Where-Object { $_ } | ForEach-Object { '--host', $_ })

Push-Location $Root
try {
    Invoke-Native cargo build --release -p ime-smoke
} finally {
    Pop-Location
}
# 先確認宿主能測，免得白跳 UAC。
& $smoke check @hostArgs
if ($LASTEXITCODE -ne 0) { exit 1 }

if ($SkipInstall) {
    if (-not (Test-Path $engine)) { throw "還沒安裝：找不到 $engine" }
} else {
    if ((Test-Path $engine) -and -not $KeepInstalled) {
        Write-Host '這台電腦已經裝了開發版輸入法；測完會移除。要留著請加 -KeepInstalled。' -ForegroundColor Yellow
    }
    Push-Location $Root
    try {
        & (Join-Path $PSScriptRoot 'tsf-install.ps1') -NoBuild:$NoBuild
    } finally {
        Pop-Location
    }
}

# 安裝成功後，不管測試結果如何都要移除。
try {
    & $smoke run --engine $engine --out $out @hostArgs
    $code = $LASTEXITCODE
} finally {
    if (-not $SkipInstall -and -not $KeepInstalled) {
        & (Join-Path $PSScriptRoot 'tsf-uninstall.ps1')
    }
}
exit $code
