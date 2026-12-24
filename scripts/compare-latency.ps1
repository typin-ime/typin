# 資源閘門（ADR 0013）加上同機比較：在同一台機器上輪流量基準版本與目前的程式，
# 每鍵 p99 比基準慢超過 $Tolerance 就失敗。記憶體、冷啟動與等不到重排的按鍵仍然和固定上限比。
# CI 的 resources job 用它，因為 GitHub 每次分到的機器快慢差到兩倍。說明見 docs/resource-gates.md。
#
#   pwsh scripts/compare-latency.ps1                    # 和上一個 commit 比
#   pwsh scripts/compare-latency.ps1 -Base origin/main

param(
    [string]$Base = 'HEAD^1',
    [double]$Tolerance = 0.2
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot
$tree = Join-Path ([IO.Path]::GetTempPath()) "ime-latency-base-$PID"
# 先量兩組；看起來變慢或每次都超過固定上限時再量一組，免得剛好碰上別的程式在忙。
$pairs = 2
$morePairs = 1

# 編譯 $Source 的資源測試，回傳執行檔的路徑。兩個版本的 target 要分開，不然會蓋掉彼此的引擎。
function Build-Gate([string]$Source, [string]$Target) {
    $manifest = Join-Path $Source 'Cargo.toml'
    $messages = cargo test --release --manifest-path $manifest --target-dir $Target -p ime-engine --test resources --no-run --message-format json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { return $null }
    $built = $messages | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'resources' -and $_.executable }
    $built.executable
}

# 跑一次，回傳報告、每鍵 p99（毫秒；沒有量到時是 $null）與有沒有通過固定上限。
function Measure-Gate([string]$Exe) {
    $lines = & $Exe --ignored --nocapture
    $passed = $LASTEXITCODE -eq 0
    $text = $lines -join "`n"
    $p99 = if ($text -match '(?m)^\| 每鍵 p99 \| ([\d.]+) ms \|') { [double]$Matches[1] }
    $table = $text.IndexOf('### ')
    $report = if ($table -ge 0) { ($text.Substring($table) -split '\n(?!\||\n|重排模型|CPU)')[0] } else { $text }
    Write-Host $text
    [pscustomobject]@{ Report = $report; P99 = $p99; Passed = $passed }
}

function Get-Best($Runs) { ($Runs.P99 | Measure-Object -Minimum).Minimum }

function Write-Summary([string]$Text) {
    Write-Host $Text
    if ($summary) { Add-Content -Path $summary -Value $Text -Encoding utf8 }
}

# 測試自己也會寫摘要；這裡會跑好幾次，改由這支腳本寫一份。
$summary = $env:GITHUB_STEP_SUMMARY
$env:GITHUB_STEP_SUMMARY = $null
$env:IME_P99_REPORT_ONLY = '1'
try {
    $baseCommit = git -C $root rev-parse --verify "$Base^{commit}"
    if ($LASTEXITCODE -ne 0) { throw "找不到基準版本 $Base" }

    $headExe = Build-Gate $root (Join-Path $root 'target')
    if (-not $headExe) { throw '編譯失敗' }

    git -C $root worktree add --detach $tree $baseCommit
    if ($LASTEXITCODE -ne 0) { throw '無法取出基準版本' }
    # 兩邊打一樣的句子、用一樣的詞庫與模型，只有程式不同。
    New-Item -ItemType Directory -Force (Join-Path $tree 'data') | Out-Null
    foreach ($file in 'data/base.dict', 'data/reranker.bin', 'gold/verified.tsv') {
        $from = Join-Path $root $file
        if (Test-Path $from) { Copy-Item $from (Join-Path $tree $file) -Force }
    }
    $baseExe = Build-Gate $tree (Join-Path $root 'target/latency-base')

    $heads = @()
    $bases = @()
    $comparable = [bool]$baseExe
    $limit = 1 + $Tolerance
    for ($i = 0; $i -lt $pairs + $morePairs; $i++) {
        if ($i -ge $pairs) {
            $slower = $comparable -and (Get-Best $heads) -gt (Get-Best $bases) * $limit
            if (-not $slower -and $heads.Passed -contains $true) { break }
        }
        # 每組對調先後，機器中途變快或變慢時不會只影響一邊。
        foreach ($side in $(if ($i % 2) { 'head', 'base' } else { 'base', 'head' })) {
            if ($side -eq 'head') {
                $heads += Measure-Gate $headExe
                if ($null -eq $heads[-1].P99) { throw '沒有量到每鍵 p99' }
            }
            elseif ($comparable) {
                $run = Measure-Gate $baseExe
                # 基準版本自己有沒有通過固定上限不重要，量到數字就能比。
                if ($null -eq $run.P99) { $comparable = $false } else { $bases += $run }
            }
        }
    }

    # 摘要放有通過固定上限的那次，都沒通過才放最快的一次。
    $shown = $heads | Sort-Object @{ Expression = 'Passed'; Descending = $true }, P99 | Select-Object -First 1
    Write-Summary $shown.Report
    $failures = @()
    # 機器受干擾時偶爾會有一次超過；程式真的退步則每次都會。
    if ($heads.Passed -notcontains $true) { $failures += '每次都超過 ADR 0013 的固定上限，見各次的表格' }

    if ($comparable) {
        $old = Get-Best $bases
        $new = Get-Best $heads
        $change = $new / $old - 1
        $slower = $change -gt $Tolerance
        $verdict = if ($slower) { '**變慢**' } else { '通過' }
        $list = { param($Runs) ($Runs | ForEach-Object { '{0:F2}' -f $_.P99 }) -join '、' }
        Write-Summary @"

### 每鍵 p99 和基準版本比（同一台機器）

| 版本 | 最好的一次 | 每次（ms） |
|---|---|---|
| 基準 $($baseCommit.Substring(0, 7)) | $('{0:F2}' -f $old) ms | $(& $list $bases) |
| 目前 | $('{0:F2}' -f $new) ms | $(& $list $heads) |

變化 $('{0:+0.0%;-0.0%;0.0%}' -f $change)，上限 $('{0:+0%}' -f $Tolerance)：$verdict
"@
        if ($slower) { $failures += '每鍵 p99 比基準版本慢太多' }
    }
    else {
        # 例如詞庫格式改了，舊程式讀不了新詞庫。不擋，但要看得到這次沒有比。
        $note = "基準版本 $($baseCommit.Substring(0, 7)) 跑不起來，這次沒有比較每鍵 p99；請在本機跑資源閘門確認"
        Write-Summary "`n$note"
        if ($env:GITHUB_ACTIONS) { Write-Host "::warning::$note" }
    }
    if ($failures) { throw ($failures -join '；') }
}
finally {
    $env:GITHUB_STEP_SUMMARY = $summary
    $env:IME_P99_REPORT_ONLY = $null
    if (Test-Path $tree) { git -C $root worktree remove --force $tree }
}
