# 取得新酷音 v4 詞庫資料（libchewing-data），鎖定在固定 commit 以便重現。
# 只抓 dict/chewing_v4，並拉下其中兩個 LFS 的 ARPA 檔。
# 授權：詞條（dictionary/*.rec、tsi_unigram.arpa）為 LGPL-2.1；bigram（static_lm.arpa）為 CC BY 4.0。
# 見 docs/adr/0002-separate-engine-and-data-licensing.md。

param(
    [string]$Commit = '6edeee888a5f555e5f3a8dd68ecfbd299d6b8591',
    [string]$Dest = (Join-Path $PSScriptRoot '..\data\libchewing-data')
)

$ErrorActionPreference = 'Stop'
$repo = 'https://codeberg.org/chewing/libchewing-data.git'

# codeberg.org 偶爾回 504 或中途斷線，所以失敗時等一下再試，最多四次。
function Invoke-Git {
    foreach ($wait in 10, 30, 60, 0) {
        git @args
        if ($LASTEXITCODE -eq 0) { return }
        $code = $LASTEXITCODE
        if ($wait) {
            Write-Warning "git $args failed ($code); retrying in $wait s"
            Start-Sleep -Seconds $wait
        }
    }
    throw "git $args failed ($code)"
}

$env:GIT_LFS_SKIP_SMUDGE = '1'
if (-not (Test-Path (Join-Path $Dest '.git'))) {
    Invoke-Git clone --filter=blob:none --no-checkout $repo $Dest
}
Invoke-Git -C $Dest fetch --filter=blob:none origin
Invoke-Git -C $Dest sparse-checkout set dict/chewing_v4
Invoke-Git -C $Dest checkout --detach $Commit
Invoke-Git -C $Dest lfs pull --include='dict/chewing_v4/*.arpa'

Write-Host "libchewing-data @ $Commit -> $Dest"
