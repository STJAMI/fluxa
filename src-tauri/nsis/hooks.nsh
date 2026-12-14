; Fluxa Download Manager — Tauri 2 NSIS Installer Hooks (Windows 7 SP1 – Windows 11, x64 & x86)
; - Registers/unregisters Gecko (Firefox, LibreWolf) & Chromium (Chrome, Edge, Brave, Opera,
;   Vivaldi, Chromium) Native Messaging hosts (UTF-8 without BOM) via
;   `fluxa-host.exe --register-native-host` / `--unregister-native-host`.
; - Registers/unregisters the per-user `fluxa://` custom URI protocol handler under
;   HKCU\Software\Classes\fluxa.
; - Handles OS-aware WebView2 Runtime checks:
;   * Windows 10/11: downloads and runs the Evergreen bootstrapper via built-in `$SYSDIR\curl.exe -fsSL`.
;   * Windows 7 SP1 / 8 / 8.1: skips the incompatible Win10+ bootstrapper without aborting install,
;     and on interactive installs offers a 1-click link to Microsoft Update Catalog WebView2 v109.0.1518.140.
; - On interactive fresh installs only, offers user-consented 1-click installation of
;   the official signed Firefox add-on from Mozilla Add-ons (AMO).

!include "LogicLib.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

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

  ; OS-aware WebView2 Runtime check (replaces Tauri's default Win10-only NSISdl bootstrapper)
  ${If} $UpdateMode <> 1
    Push $R0
    Push $R1
    StrCpy $R0 ""

    ; Check HKLM (WOW6432Node on x64 OS, native on x86/WOW64 view) and per-user HKCU
    ${If} ${RunningX64}
      ReadRegStr $R0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${EndIf}
    ${If} $R0 == ""
    ${OrIf} $R0 == "0.0.0.0"
      ReadRegStr $R0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${EndIf}
    ${If} $R0 == ""
    ${OrIf} $R0 == "0.0.0.0"
      ReadRegStr $R0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${EndIf}

    ${If} $R0 == ""
    ${OrIf} $R0 == "0.0.0.0"
      ${If} ${AtLeastWin10}
        ${If} ${FileExists} "$SYSDIR\curl.exe"
          Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
          DetailPrint "Downloading Microsoft Edge WebView2 Evergreen Runtime..."
          nsExec::ExecToLog '"$SYSDIR\curl.exe" -fsSL -o "$TEMP\MicrosoftEdgeWebview2Setup.exe" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"'
          Pop $R1
          ${If} $R1 == 0
          ${AndIf} ${FileExists} "$TEMP\MicrosoftEdgeWebview2Setup.exe"
            DetailPrint "Installing Microsoft Edge WebView2 Evergreen Runtime..."
            ExecWait '"$TEMP\MicrosoftEdgeWebview2Setup.exe" /silent /install' $R1
            Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
            ${If} $R1 == 0
              DetailPrint "Microsoft Edge WebView2 Runtime installed successfully."
            ${Else}
              DetailPrint "WebView2 bootstrapper exited with code $R1."
            ${EndIf}
          ${Else}
            DetailPrint "Could not download WebView2 Evergreen bootstrapper (curl exit $R1)."
          ${EndIf}
        ${EndIf}
      ${Else}
        ; Windows 7 SP1 / 8 / 8.1: never run the Win10+ bootstrapper and never abort installation.
        DetailPrint "Windows 7/8.1 detected without WebView2 Runtime v109.0.1518.140."
        ${If} $PassiveMode <> 1
          IfSilent _fluxa_wv2_win7_done
          MessageBox MB_YESNO|MB_ICONINFORMATION "Microsoft Edge WebView2 Runtime was not detected.$\r$\n$\r$\nWindows 7 SP1 and Windows 8/8.1 require WebView2 Runtime v109.0.1518.140 to launch Fluxa.$\r$\n$\r$\nWould you like to open the official Microsoft Update Catalog download page now?" /SD IDNO IDNO _fluxa_wv2_win7_done
          ExecShell "open" "https://www.catalog.update.microsoft.com/Search.aspx?q=109.0.1518.140"
          _fluxa_wv2_win7_done:
        ${EndIf}
      ${EndIf}
    ${EndIf}

    Pop $R1
    Pop $R0
  ${EndIf}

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

    ; 3. Standard Program Files fallbacks (x64 when on 64-bit Windows, then x86)
    ${If} $R0 == ""
      ${If} ${RunningX64}
      ${AndIf} ${FileExists} "$PROGRAMFILES64\Mozilla Firefox\firefox.exe"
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
    DeleteRegKey HKCU "Software\LibreWolf\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Vivaldi\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\com.fluxa.host"
    DeleteRegKey HKCU "Software\Classes\fluxa"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Fluxa"
    Delete "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json"
    Delete "$APPDATA\Fluxa\native-messaging\com.fluxa.host.chromium.json"
    Delete "$APPDATA\Fluxa\native-messaging\chromium-extra-ids.json"
    RMDir "$APPDATA\Fluxa\native-messaging"
    ${If} $DeleteAppDataCheckboxState = 1
      RMDir /r "$APPDATA\Fluxa"
    ${Else}
      RMDir "$APPDATA\Fluxa"
    ${EndIf}
  ${EndIf}
!macroend
