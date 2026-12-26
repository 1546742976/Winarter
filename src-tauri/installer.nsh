; Tauri's interactive reinstall page can invoke the OLD uninstaller before
; PREINSTALL. Its shutdown command did not check Guard or its return code.
; Use Tauri's in-place update mode for an existing installation instead.
!define MUI_CUSTOMFUNCTION_GUIINIT WinarterBeforeReinstall
Var WinarterInteractiveUpgrade
!macro NSIS_HOOK_PREFINISHPAGE
  Function WinarterBeforeReinstall
    ReadRegStr $0 SHCTX "${UNINSTKEY}" "UninstallString"
    ${If} $0 != ""
      ${If} $PassiveMode != 1
        MessageBox MB_OKCANCEL|MB_ICONINFORMATION "将保留现有规则和服务，在原位置更新 Winarter。单独卸载请使用系统设置。 / Update Winarter in place and keep existing settings?" /SD IDOK IDOK +2
        Quit
        StrCpy $WinarterInteractiveUpgrade 1
        StrCpy $PassiveMode 1
      ${EndIf}
      StrCpy $UpdateMode 1
    ${EndIf}
  FunctionEnd
!macroend

; Never allow Tauri's Restart Manager to force-close the worker after a
; failed restore. Silent and passive runs must also return a nonzero code.
!macro WinarterStop Executable Mode Label
  ${Label}_retry:
  nsExec::ExecToStack /TIMEOUT=75000 '"${Executable}" ${Mode}'
  Pop $0
  Pop $1
  ${If} $0 != 0
    DetailPrint "Winarter: ${Mode} failed ($0), installation paused"
    ${If} $PassiveMode != 1
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "保护正在生效、状态未确认或后台退出失败。请恢复连接、检查 Clash 后重试。 / Guard is active or unconfirmed, or the worker could not exit. Retry after recovery." /SD IDCANCEL IDRETRY ${Label}_retry
    ${EndIf}
    SetErrorLevel 3
    Abort
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ${If} $WinarterInteractiveUpgrade = 1
    StrCpy $PassiveMode 0
  ${EndIf}
  ; Use the new protocol even when upgrading an old application. This copy
  ; runs in the temporary plugin directory without overwriting the live EXE.
  InitPluginsDir
  File "/oname=$PLUGINSDIR\winarter-preflight.exe" "${MAINBINARYSRCPATH}"
  !insertmacro WinarterStop "$PLUGINSDIR\winarter-preflight.exe" "--prepare-upgrade" winarter_install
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
  ; All extension files have been copied. Older unpacked Edge builds need a
  ; one-time handoff. Only the next live heartbeat can confirm the version.
  nsExec::ExecToStack /TIMEOUT=30000 '"$INSTDIR\winarter.exe" --sync-edge'
  Pop $0
  Pop $1
  ${If} $0 != 0
    DetailPrint "Winarter Edge sync pending ($0). Retry in Settings."
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\winarter.exe" 0 winarter_finished
  ${If} $UpdateMode = 1
    !insertmacro WinarterStop "$INSTDIR\winarter.exe" "--prepare-upgrade" winarter_upgrade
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
  !insertmacro WinarterStop "$INSTDIR\winarter.exe" "--cleanup" winarter_remove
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
