; Fluxa Download Manager — Tauri 2 NSIS Installer Hooks
; - Registers/unregisters the Firefox Native Messaging host (UTF-8 without BOM) via
;   `fluxa-host.exe --register-native-host` / `--unregister-native-host`.
; - Registers/unregisters the per-user `fluxa://` custom URI protocol handler under
;   HKCU\Software\Classes\fluxa.
; - On interactive fresh installs only, offers user-consented 1-click installation of
;   the official signed Firefox add-on from Mozilla Add-ons (AMO).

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

  ; Offer 1-click AMO Firefox add-on install on interactive fresh installs only
  ; (skip silent, passive, and update runs so unattended/Winget installs never block).
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
    IfSilent _fluxa_skip_firefox_amo
    Push $R0
    StrCpy $R0 ""

    ; 1. HKLM App Paths lookup
    ReadRegStr $R0 HKLM "SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\firefox.exe" ""
    ${If} $R0 != ""
    ${AndIfNot} ${FileExists} "$R0"
      StrCpy $R0 ""
    ${EndIf}

    ; 2. HKCU App Paths lookup
    ${If} $R0 == ""
      ReadRegStr $R0 HKCU "SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\firefox.exe" ""
      ${If} $R0 != ""
      ${AndIfNot} ${FileExists} "$R0"
        StrCpy $R0 ""
      ${EndIf}
    ${EndIf}

    ; 3. Standard Program Files fallbacks (x64, then x86)
    ${If} $R0 == ""
      ${If} ${FileExists} "$PROGRAMFILES64\Mozilla Firefox\firefox.exe"
        StrCpy $R0 "$PROGRAMFILES64\Mozilla Firefox\firefox.exe"
      ${ElseIf} ${FileExists} "$PROGRAMFILES\Mozilla Firefox\firefox.exe"
        StrCpy $R0 "$PROGRAMFILES\Mozilla Firefox\firefox.exe"
      ${EndIf}
    ${EndIf}

    ${If} $R0 != ""
    ${AndIf} ${FileExists} "$R0"
      MessageBox MB_YESNO|MB_ICONQUESTION "Mozilla Firefox was detected. Would you like to install the Fluxa Firefox extension now?" /SD IDNO IDNO _fluxa_firefox_amo_done
      Exec '"$R0" "https://addons.mozilla.org/firefox/downloads/latest/fluxa-integration/latest.xpi"'
      _fluxa_firefox_amo_done:
    ${EndIf}

    Pop $R0
    _fluxa_skip_firefox_amo:
  ${EndIf}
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
