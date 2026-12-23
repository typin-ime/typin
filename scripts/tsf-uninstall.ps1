# 移除開發用安裝：從使用者的輸入法清單拿掉、取消 TSF 與 COM 註冊、停掉引擎與設定介面、刪除安裝目錄。
# 取消註冊需要系統管理員權限，會跳出一次 UAC。
#
#   pwsh scripts/tsf-uninstall.ps1

param(
    # 內部使用：以系統管理員身分重新執行自己。
    [switch]$Elevated
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tsf-common.ps1')

if ($Elevated) {
    Invoke-Elevated {
        $dll = Join-Path $InstallDir 'ime_tsf.dll'
        if (Test-Path $dll) { Invoke-Regsvr32 $dll -Unregister }
        Remove-Item $SettingsShortcut, $OldSettingsShortcut -ErrorAction SilentlyContinue
        Get-Process -Name ime-engine, ime-settings -ErrorAction SilentlyContinue | Stop-Process -Force
        if (Test-Path $InstallDir) {
            # 還有程式載入著 DLL 時刪不掉；註冊已取消，新開的程式不會再載入它。
            Remove-Item $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
            if (Test-Path $InstallDir) {
                Write-Warning "$InstallDir 有檔案正在使用中，關閉相關程式（或登出）後再刪除即可。"
            }
        }
    }
    return
}

# 先從使用者的清單拿掉，免得取消註冊後清單裡留下壞掉的項目。
[void](Set-InputMethod -Uninstall)
Start-ElevatedSelf -Script $PSCommandPath -Arguments @('-Elevated')

$left = Get-ChildItem "Registry::HKEY_CLASSES_ROOT\CLSID\$Clsid" -ErrorAction SilentlyContinue
if ($left) { throw "COM 註冊仍在：HKCR\CLSID\$Clsid" }
Write-Host '已移除。'
