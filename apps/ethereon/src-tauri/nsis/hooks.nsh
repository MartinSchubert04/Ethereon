; Hooks del instalador NSIS de Ethereon (tauri.conf.json, bundle > windows > nsis > installerHooks).
;
; En los releases el instalador trae Etherm (etherm.exe al lado de ethereon.exe, lo agrega
; .github/workflows/desktop.yml). El instalador de Tauri solo cierra ethereon.exe; un Etherm abierto
; desde esta carpeta (ventanas o el repuesto de `etherm --resident`) bloquea etherm.exe, conpty.dll y
; OpenConsole.exe, y la actualizacion silenciosa no podria reemplazarlos. Lo resuelve
; apps/etherm/installer/etherm-common.nsh, lo mismo que usa el instalador propio de Etherm: aparta los
; archivos en uso (las ventanas abiertas siguen andando) y reinicia el repuesto si el arranque con
; Windows es de esta carpeta. Al desinstalar cierra esos Etherm (preguntando) y saca su arranque.
; Sin etherm.exe (un build local sin Etherm) solo aparta conpty.dll y OpenConsole.exe si siguen en uso.

!include "${__FILEDIR__}\..\..\..\etherm\installer\etherm-common.nsh"

!macro NSIS_HOOK_PREINSTALL
  ; Ethereon cerrado antes de apartar nada (Tauri lo repite despues, ya sin efecto): si la persona
  ; cancela, la instalacion vieja queda entera.
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !insertmacro ETHERM_PREINSTALL
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro ETHERM_POSTINSTALL
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Ethereon primero: sus terminales usan la misma OpenConsole.exe, y lo que quede usandola despues
  ; es de Etherm.
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ; El aviso de Tauri ("... is running") con el nombre de Etherm, en el idioma del instalador.
  nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "Etherm"
  Pop $R6
  !insertmacro ETHERM_UNINSTALL "$R6"
!macroend
