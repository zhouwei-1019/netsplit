; NetSplit NSIS Installer Lifecycle Hooks
; Registers NetSplitService on install (single UAC prompt at install time)
; and safely rolls back active split routes before uninstalling.

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "安装前正在停止旧版后台分流服务..."
  nsExec::ExecToLog 'sc.exe stop NetSplitService'
  nsExec::ExecToLog 'sc.exe stop CorpSplitService'
  Sleep 800
  nsExec::ExecToLog 'sc.exe delete CorpSplitService'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "正在注册 NetSplit 后台分流服务..."
  nsExec::ExecToLog 'sc.exe stop NetSplitService'
  Sleep 600
  nsExec::ExecToLog 'sc.exe delete NetSplitService'
  Sleep 400
  nsExec::ExecToLog 'sc.exe create NetSplitService binPath= "\"$INSTDIR\netsplit-service.exe\"" start= auto DisplayName= "NetSplit 网络出口分流服务"'
  nsExec::ExecToLog 'sc.exe description NetSplitService "管理 IPv4 临时路由与物理网络出口优先级（不修改 DNS/VPN/代理/IPv6）"'
  nsExec::ExecToLog 'sc.exe failure NetSplitService reset= 86400 actions= restart/3000/restart/5000/restart/10000'
  nsExec::ExecToLog 'sc.exe start NetSplitService'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "卸载前正在安全回滚临时路由与网卡优先级..."
  nsExec::ExecToLog '"$INSTDIR\netsplit-service.exe" --disable-and-exit'
  DetailPrint "正在停止并卸载 NetSplit 后台分流服务..."
  nsExec::ExecToLog 'sc.exe stop NetSplitService'
  Sleep 1000
  nsExec::ExecToLog 'sc.exe delete NetSplitService'
!macroend
