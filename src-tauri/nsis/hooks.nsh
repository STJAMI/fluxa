; Fluxa Download Manager — Tauri 2 NSIS Installer Hooks
; Registers and unregisters the Firefox Native Messaging host manifest (UTF-8, no BOM)
; under HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host.

!macro FluxaEscapeJsonPath INPUT OUTPUT
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  StrCpy $0 "${INPUT}"
  StrCpy $1 ""
  StrLen $2 $0
  IntCmp $2 0 fluxa_esc_done
  StrCpy $3 0
fluxa_esc_loop:
  StrCpy $4 $0 1 $3
  StrCmp $4 "" fluxa_esc_done
  StrCmp $4 "\" 0 fluxa_esc_not_bs
    StrCpy $1 "$1\\"
    Goto fluxa_esc_next
fluxa_esc_not_bs:
  StrCpy $1 "$1$4"
fluxa_esc_next:
  IntOp $3 $3 + 1
  Goto fluxa_esc_loop
fluxa_esc_done:
  StrCpy ${OUTPUT} $1
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  CreateDirectory "$APPDATA\Fluxa"
  CreateDirectory "$APPDATA\Fluxa\native-messaging"

  Push $5
  Push $6
  !insertmacro FluxaEscapeJsonPath "$INSTDIR\fluxa-host.exe" $5

  FileOpen $6 "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json" w
  FileWrite $6 '{$\r$\n'
  FileWrite $6 '  "name": "com.fluxa.host",$\r$\n'
  FileWrite $6 '  "description": "Fluxa Download Manager Native Messaging Bridge",$\r$\n'
  FileWrite $6 '  "path": "$5",$\r$\n'
  FileWrite $6 '  "type": "stdio",$\r$\n'
  FileWrite $6 '  "allowed_extensions": [$\r$\n'
  FileWrite $6 '    "fluxa-extension@fluxa.app"$\r$\n'
  FileWrite $6 '  ]$\r$\n'
  FileWrite $6 '}$\r$\n'
  FileClose $6

  WriteRegStr HKCU "Software\Mozilla\NativeMessagingHosts\com.fluxa.host" "" "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json"

  Pop $6
  Pop $5
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\com.fluxa.host"
  Delete "$APPDATA\Fluxa\native-messaging\com.fluxa.host.json"
  RMDir "$APPDATA\Fluxa\native-messaging"
!macroend
