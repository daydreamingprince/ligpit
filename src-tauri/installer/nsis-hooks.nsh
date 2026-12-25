; Remove the per-user "Start when I log in" entry when Ligpit is uninstalled.
; Tauri runs the old uninstaller with /UPDATE during an update too; the bundled
; installer template sets $UpdateMode from /UPDATE in un.onInit and keeps the
; autostart value in that case, so delete our values only on a real removal.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Ligpit"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Ligpit"
  ${EndIf}
!macroend
