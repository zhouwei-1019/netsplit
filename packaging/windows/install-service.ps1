#requires -RunAsAdministrator
param(
    [Parameter(Mandatory=$false)]
    [string]$BinaryPath = (Join-Path $PSScriptRoot '..\..\target\release\netsplit-service.exe')
)
$ErrorActionPreference = 'Stop'
$resolved = (Resolve-Path -LiteralPath $BinaryPath).Path

foreach ($old in @('CorpSplitService','NetSplitService')) {
    if (Get-Service -Name $old -ErrorAction SilentlyContinue) {
        Stop-Service -Name $old -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 600
        sc.exe delete $old | Out-Null
        Start-Sleep -Milliseconds 400
    }
}

sc.exe create NetSplitService binPath= "`"$resolved`"" start= auto DisplayName= "NetSplit 网络出口分流服务"
sc.exe description NetSplitService "管理 IPv4 临时路由与物理网络出口优先级（不修改 DNS/VPN/代理/IPv6）"
sc.exe failure NetSplitService reset= 86400 actions= restart/3000/restart/5000/restart/10000
sc.exe start NetSplitService
Write-Host "NetSplitService 已注册并启动：$resolved" -ForegroundColor Green
