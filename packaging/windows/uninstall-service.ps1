#requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$svc = Get-CimInstance Win32_Service -Filter "Name='NetSplitService'" -ErrorAction SilentlyContinue
if ($svc) {
    $exe = $svc.PathName.Trim('"')
    if (Test-Path -LiteralPath $exe) {
        Write-Host "卸载前安全回滚分流状态..."
        & $exe --disable-and-exit
    }
    Stop-Service -Name 'NetSplitService' -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 800
    sc.exe delete NetSplitService | Out-Null
    Write-Host "NetSplitService 已停止并卸载。" -ForegroundColor Green
} else {
    Write-Host "未检测到 NetSplitService。"
}
