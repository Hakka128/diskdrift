; Hooks for the Windows installer that Tauri builds with NSIS
; (bundle.windows.nsis.installerHooks in tauri.conf.json).

; The scheduled task for automatic snapshots starts the installed program.
; Once the program is removed the task would point at nothing, so it goes
; with it. An update keeps the task: the program comes right back.
;
; The start-up entry is removed by Tauri's own uninstaller. The snapshot
; database (%APPDATA%\diskdrift) is left alone: the command-line tool shares
; it, and removing a program should not silently delete its user's records.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    nsExec::Exec 'schtasks.exe /Delete /TN "DiskDrift Automatic Snapshot" /F'
    Pop $0
  ${EndIf}
!macroend
