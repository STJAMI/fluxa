; Fluxa Download Manager — Tauri 2 NSIS Installer Hooks
; - Registers/unregisters the Firefox Native Messaging host (UTF-8 without BOM) via
;   `fluxa-host.exe --register-native-host` / `--unregister-native-host`.
; - Registers/unregisters the per-user `fluxa://` custom URI protocol handler under
;   HKCU\Software\Classes\fluxa.

!include "LogicLib.nsh"

!macro NSIS_HOOK_POSTINSTALL
  ${If} ${FileExists} "$INSTDIR\fluxa-host.exe"
    nsExec::ExecToLog '"$INSTDIR\fluxa-host.exe" --register-native-host'
    Pop $0
  ${EndIf}

  ; Register fluxa:// protocol handler for the current user
  WriteRegStr HKCU "Software\Classes\fluxa" "" "URL:Fluxa Protocol"
  WriteRegStr HKCU "Software\Classes\fluxa" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\fluxa\DefaultIcon" "" '"$INSTDIR\fluxa.exe",0'
  WriteRegStr HKCU "Software\Classes\fluxa\shell\open\command" "" '"$INSTDIR\fluxa.exe" "%1"'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Do not mutate registry or native-host manifest before the user confirms uninstall.
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ${If} ${FileExists} "$INSTDIR\fluxa-host.exe"
      nsExec::ExecToLog '"$INSTDIR\fluxa-host.exe" --unregister-native-host'
      Pop $0
    ${EndIf}
    DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Classes\fluxa"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Fluxa"
    Delete "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json"
    RMDir "$APPDATA\Fluxa\native-messaging"
    ${If} $DeleteAppDataCheckboxState = 1
      RMDir /r "$APPDATA\Fluxa"
    ${Else}
      RMDir "$APPDATA\Fluxa"
    ${EndIf}
  ${EndIf}
!macroend
