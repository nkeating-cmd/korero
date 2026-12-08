; Kōrero installer hooks, wired in through bundle.windows.nsis.installerHooks.
;
; Why: when the in-app updater (or a script) starts the installer, Kōrero is
; still shutting down. Tauri's stock check kills the process and waits 500 ms
; before copying files. If Windows still holds korero.exe after that, the copy
; of the new exe fails quietly in a silent or passive install and the old exe
; stays behind while the rest of the install looks successful. Seen on a test
; machine on 8 Dec 2026 (installer reported success, exe stayed on 1.54.1).
;
; This hook runs before that check. It waits for Kōrero to exit, stops it in
; unattended installs only (the interactive installer keeps its own prompt),
; then waits until the exe can be written. As a last resort it renames the old
; exe out of the way (Windows allows renaming a file that is in use) so the new
; one can always be copied in; the old copy is removed now or at next restart.

!macro KORERO_EXE_WRITABLE result
  ClearErrors
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    FileOpen $R9 "$INSTDIR\${MAINBINARYNAME}.exe" a
    ${If} ${Errors}
      StrCpy ${result} 0
    ${Else}
      FileClose $R9
      StrCpy ${result} 1
    ${EndIf}
  ${Else}
    StrCpy ${result} 1
  ${EndIf}
  ClearErrors
!macroend

!macro KORERO_FIND_APP result
  !if "${INSTALLMODE}" == "currentUser"
    nsis_tauri_utils::FindProcessCurrentUser "${MAINBINARYNAME}.exe"
  !else
    nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
  !endif
  Pop ${result}
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $R6
  Push $R7
  Push $R8
  Push $R9

  ; A copy renamed out of the way by an earlier install.
  Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"

  ; 1. Give a closing Kōrero up to 10 s to exit by itself.
  StrCpy $R6 0
  korero_wait_exit:
    !insertmacro KORERO_FIND_APP $R7
    ${If} $R7 = 0
    ${AndIf} $R6 < 20
      Sleep 500
      IntOp $R6 $R6 + 1
      Goto korero_wait_exit
    ${EndIf}

  ; 2. Still running: stop it, but only when nobody is there to be asked.
  ${If} $R7 = 0
    StrCpy $R8 0
    IfSilent 0 +2
      StrCpy $R8 1
    ${If} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
      StrCpy $R8 1
    ${EndIf}
    ${If} $R8 = 1
      !if "${INSTALLMODE}" == "currentUser"
        nsis_tauri_utils::KillProcessCurrentUser "${MAINBINARYNAME}.exe"
      !else
        nsis_tauri_utils::KillProcess "${MAINBINARYNAME}.exe"
      !endif
      Pop $R7
      !insertmacro KORERO_FIND_APP $R7
    ${EndIf}
  ${EndIf}

  ; 3. Once it is gone, wait up to 10 s for Windows to let go of the exe.
  ${If} $R7 <> 0
    StrCpy $R6 0
    korero_wait_unlock:
      !insertmacro KORERO_EXE_WRITABLE $R8
      ${If} $R8 = 0
      ${AndIf} $R6 < 20
        Sleep 500
        IntOp $R6 $R6 + 1
        Goto korero_wait_unlock
      ${EndIf}

    ; 4. Last resort: move the held exe aside so the new one can be copied.
    ${If} $R8 = 0
      DetailPrint "${MAINBINARYNAME}.exe is still in use; moving it aside"
      ClearErrors
      Rename "$INSTDIR\${MAINBINARYNAME}.exe" "$INSTDIR\${MAINBINARYNAME}.exe.old"
      ${IfNot} ${Errors}
        Delete /REBOOTOK "$INSTDIR\${MAINBINARYNAME}.exe.old"
      ${EndIf}
      ClearErrors
    ${EndIf}
  ${EndIf}

  Pop $R9
  Pop $R8
  Pop $R7
  Pop $R6
!macroend
