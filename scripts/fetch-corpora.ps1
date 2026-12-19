# 取得評測用的開放授權語料（ADR 0009），固定在指定 commit 以便重現。
#
# 目前只有 Mozilla Common Voice 的 zh-TW 句子（CC0 1.0）。只做稀疏 checkout，不會下載整個 repo。
param(
    [string]$CommonVoiceCommit = 'eb757bc1ce32738596303261bf65d5d6e0c83624',
    [string]$Dest = (Join-Path $PSScriptRoot '..\data\corpora\common-voice')
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path (Join-Path $Dest '.git'))) {
    git clone --filter=blob:none --no-checkout https://github.com/common-voice/common-voice.git $Dest
}
git -C $Dest fetch --filter=blob:none origin $CommonVoiceCommit
git -C $Dest sparse-checkout set --no-cone 'server/data/zh-TW/' 'server/data/LICENSE'
git -C $Dest checkout --detach $CommonVoiceCommit

Write-Host "Common Voice zh-TW @ $CommonVoiceCommit -> $Dest"
Get-ChildItem (Join-Path $Dest 'server/data/zh-TW') | Format-Table Name, Length
