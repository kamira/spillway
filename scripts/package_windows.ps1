# Windows 可攜式 zip(CHG-20261201-02 T14;決策 15)。從 Windows 呼叫;實際建置與打包在 WSL 執行
# (建置目標定案:WSL 交叉建置 x86_64-pc-windows-gnu),見 scripts/package_windows.py。
#
#   powershell -File scripts/package_windows.ps1 -Offline
#
# 產物:artifacts/m5-skel/spillway-windows-x64.zip
param([switch]$Offline, [string]$Distro = "Ubuntu")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$wslRoot = (wsl -d $Distro -- wslpath -a ($root -replace '\\', '/')).Trim()
$flag = if ($Offline) { "--offline" } else { "" }
wsl -d $Distro -- bash -lc "cd '$wslRoot' && python3 scripts/package_windows.py $flag"
exit $LASTEXITCODE
