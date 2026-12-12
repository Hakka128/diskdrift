; Hooks for the Windows installer that Tauri builds with NSIS
; (bundle.windows.nsis.installerHooks in tauri.conf.json).

; Fast scans (desktop/src/fastscan.rs) put a helper in
; "Program Files\DiskDrift Fast Scan" and register a task that runs it with
; administrator rights. Neither is inside the install folder, and only an
; elevated run may remove them, so when they exist Windows asks once here.
; The program does the removal itself (--fast-scan-remove), before Tauri
; deletes it. An update keeps them: the new version keeps using the helper.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    nsExec::Exec 'schtasks.exe /Query /TN "DiskDrift Fast Scan"'
    Pop $0
    ${If} $0 == 0
    ${OrIf} ${FileExists} "$PROGRAMFILES64\DiskDrift Fast Scan\*.*"
      ExecShellWait "runas" "$INSTDIR\${MAINBINARYNAME}.exe" "--fast-scan-remove" SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend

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
