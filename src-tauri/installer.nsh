!macro NSIS_HOOK_PREINSTALL
  IfFileExists "$INSTDIR\winarter.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\winarter.exe" --stop-worker'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToStack '"$INSTDIR\winarter.exe" --sync-app-proxy'
  Pop $0
  Pop $1
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION|MB_OK "应用守护未更新，请在「安全保护」中重新检测。 / Retry app diagnostics in Protection." /SD IDOK
  ${EndIf}
  ; No service or identical image: no admin prompt. Update an existing
  ; installation in place, without re-registering the service.
  nsExec::ExecToStack '"$INSTDIR\winarter.exe" --sync-guard'
  Pop $0
  Pop $1
  ${If} $0 != 0
    DetailPrint "Winarter Guard update pending ($0)"
    MessageBox MB_ICONEXCLAMATION|MB_OK "Winarter 已安装，保护服务未同步。请在「安全保护」中重试更新服务。 / Winarter installed. Retry the Guard update in Protection." /SD IDOK
    SetErrorLevel 2
  ${EndIf}
  ; The per-user connector is opt-in. Never create it on a fresh install.
  nsExec::ExecToStack '"$INSTDIR\winarter.exe" --sync-mcp'
  Pop $0
  Pop $1
  ${If} $0 != 0
    DetailPrint "Winarter MCP update pending ($0)"
    MessageBox MB_ICONEXCLAMATION|MB_OK "MCP 服务未同步，请在设置中重试更新。 / Retry the MCP update in Settings." /SD IDOK
    SetErrorLevel 2
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\winarter.exe" 0 winarter_finished
  ${If} $UpdateMode = 1
    nsExec::ExecToLog '"$INSTDIR\winarter.exe" --stop-worker'
    Goto winarter_finished
  ${EndIf}
  nsExec::ExecToStack /TIMEOUT=65000 '"$INSTDIR\winarter.exe" --restore-for-uninstall'
  Pop $0
  Pop $1
  ${If} $0 != 0
    MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "无法自动恢复订阅脚本。建议取消卸载，切回原订阅并在 Winarter 中解除接入。仍然卸载？ / Unable to restore your Verge script. Continue uninstalling?" /SD IDNO IDYES winarter_cleanup
    Abort
  ${EndIf}
  winarter_cleanup:
  nsExec::ExecToLog '"$INSTDIR\winarter.exe" --cleanup'
  ReadRegStr $0 HKLM "SYSTEM\CurrentControlSet\Services\WinarterGuard" "ImagePath"
  ${If} $0 != ""
    MessageBox MB_YESNO|MB_ICONQUESTION "是否同时卸载 Windows 保护服务？需要管理员授权。 / Remove Winarter Guard as well?" /SD IDNO IDNO winarter_finished
    nsExec::ExecToStack '"$INSTDIR\winarter.exe" --remove-guard'
    Pop $0
    Pop $1
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "保护服务未卸载，请在安装该服务的账户中操作。 / Winarter Guard is still installed." /SD IDOK
    ${EndIf}
  ${EndIf}
  winarter_finished:
!macroend
