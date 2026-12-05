; Fluxa Download Manager — Tauri 2 NSIS Installer Hooks
; Delegates Firefox Native Messaging host registration (UTF-8 without BOM) to
; `fluxa-host.exe --register-native-host` / `--unregister-native-host` under
; HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host.

!include "LogicLib.nsh"

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog '"$INSTDIR\fluxa-host.exe" --register-native-host'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\fluxa-host.exe" 0 +2
      nsExec::ExecToLog '"$INSTDIR\fluxa-host.exe" --unregister-native-host'
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\fluxa-host.exe" 0 +2
      nsExec::ExecToLog '"$INSTDIR\fluxa-host.exe" --unregister-native-host'
    DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\com.fluxa.host"
    Delete "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json"
    RMDir "$APPDATA\Fluxa\native-messaging"
    ${If} $DeleteAppDataCheckboxState = 1
      RMDir /r "$APPDATA\Fluxa"
    ${Else}
      RMDir "$APPDATA\Fluxa"
    ${EndIf}
  ${EndIf}
!macroend
