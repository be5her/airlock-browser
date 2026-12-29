; What Airlock adds to Tauri's installer.
!include LogicLib.nsh

; Tauri proposes %LOCALAPPDATA%\Airlock, where Airlock keeps the user's accounts and history.
!macro AIRLOCK_OWN_FOLDER
  ${If} $INSTDIR == "$LOCALAPPDATA\Airlock"
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Airlock"
  ${EndIf}
!macroend

; For the page that shows the folder. Silent installs have no pages, so it is done again below.
!define MUI_CUSTOMFUNCTION_GUIINIT AirlockFolder
Function AirlockFolder
  !insertmacro AIRLOCK_OWN_FOLDER
FunctionEnd

; Every connected agent runs airlock.exe, so it cannot be overwritten. Windows lets a running
; program be renamed: agents go on with the old one, which finds the new app by itself. Old
; ones are deleted by the next update.
!macro AIRLOCK_MOVE_CLI
  Delete "$INSTDIR\airlock-old-*.exe"
  Delete "$INSTDIR\airlock.exe"
  ${If} ${FileExists} "$INSTDIR\airlock.exe"
    StrCpy $R8 1
    ${While} ${FileExists} "$INSTDIR\airlock-old-$R8.exe"
      IntOp $R8 $R8 + 1
    ${EndWhile}
    Rename "$INSTDIR\airlock.exe" "$INSTDIR\airlock-old-$R8.exe"
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro AIRLOCK_OWN_FOLDER
  SetOutPath $INSTDIR
  !insertmacro AIRLOCK_MOVE_CLI
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro AIRLOCK_MOVE_CLI
!macroend
