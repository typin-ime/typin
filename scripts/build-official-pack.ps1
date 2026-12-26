# 產生官方主題詞庫「動漫與遊戲」的小詞庫到 data/packs/anime-games/（ADR 0012）。說明見 docs/official-packs.md。
#
# 已經有來源快照時直接使用，結果可重現；-Refresh 重新抓最新的資料。
param([switch]$Refresh)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

Push-Location $root
try {
    if ($Refresh -or -not (Test-Path 'data/corpora/anime-games/source.tsv')) {
        python scripts/fetch-pack-sources.py
        if ($LASTEXITCODE -ne 0) { throw "抓取來源失敗 ($LASTEXITCODE)" }
    }
    cargo run --release -p ime-tools -- build-pack
    if ($LASTEXITCODE -ne 0) { throw "build-pack 失敗 ($LASTEXITCODE)" }
}
finally {
    Pop-Location
}
