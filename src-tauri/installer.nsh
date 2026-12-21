!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\winarter.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\winarter.exe" --cleanup'
!macroend
