# 取得新酷音 v4 詞庫資料（libchewing-data），鎖定在固定 commit 以便重現。
# 平常用的 commit 從 typin-data 的 Releases 下載一份原封不動的副本，Codeberg 連不上時也能編譯。
# 換成別的 commit 時才從 Codeberg 抓 dict/chewing_v4，並拉下其中兩個 LFS 的 ARPA 檔。
# 授權：詞條（dictionary/*.rec、tsi_unigram.arpa）為 LGPL-2.1；bigram（static_lm.arpa）為 CC BY 4.0。
# 見 docs/adr/0002-separate-engine-and-data-licensing.md。

param(
    [string]$Commit = '6edeee888a5f555e5f3a8dd68ecfbd299d6b8591',
    [string]$Dest = (Join-Path $PSScriptRoot '..\data\libchewing-data')
)

$ErrorActionPreference = 'Stop'
$repo = 'https://codeberg.org/chewing/libchewing-data.git'

# 副本的 SHA-256。換 commit 時要一起放上新的副本，做法見 docs/releasing.md。
$copies = @{ '6edeee888a5f555e5f3a8dd68ecfbd299d6b8591' = '23ab9d7eb2832ead991a47f44501865f4c08720892834f9c47bdcb8997d5970c' }

$cloned = Test-Path (Join-Path $Dest '.git')
if ($copies[$Commit] -and -not $cloned) {
    $name = "libchewing-data-$($Commit.Substring(0, 7))"
    $temp = Join-Path ([IO.Path]::GetTempPath()) "$name-$PID"
    New-Item -ItemType Directory $temp | Out-Null
    try {
        $zip = Join-Path $temp "$name.zip"
        Invoke-WebRequest "https://github.com/typin-ime/typin-data/releases/download/$name/$name.zip" -OutFile $zip -MaximumRetryCount 4 -RetryIntervalSec 10
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $copies[$Commit]) { throw "$name.zip 的 SHA-256 不對" }
        Expand-Archive $zip $temp
        New-Item -ItemType Directory -Force $Dest | Out-Null
        Copy-Item (Join-Path $temp "$name/*") $Dest -Recurse -Force
    }
    finally { Remove-Item $temp -Recurse -Force }
    Write-Host "libchewing-data @ $Commit -> $Dest"
    return
}
if (-not $cloned -and (Test-Path $Dest)) { throw "$Dest 是下載的副本，不能換 commit；先刪掉它再執行一次" }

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
if (-not $cloned) {
    Invoke-Git clone --filter=blob:none --no-checkout $repo $Dest
}
Invoke-Git -C $Dest fetch --filter=blob:none origin
Invoke-Git -C $Dest sparse-checkout set dict/chewing_v4
Invoke-Git -C $Dest checkout --detach $Commit
Invoke-Git -C $Dest lfs pull --include='dict/chewing_v4/*.arpa'

Write-Host "libchewing-data @ $Commit -> $Dest"
