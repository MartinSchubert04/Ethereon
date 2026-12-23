; Lo que comparten el instalador de Etherm (etherm.nsi) y el de Ethereon, que trae etherm.exe al
; lado de ethereon.exe (apps/ethereon/src-tauri/nsis/hooks.nsh): como reemplazar los archivos de Etherm
; con un Etherm abierto desde esa carpeta, el repuesto (`etherm --resident`) y su arranque con Windows.
;
; Archivos en uso: cada ventana de Etherm bloquea etherm.exe, conpty.dll y OpenConsole.exe (una
; OpenConsole por pestana). No se pueden borrar ni sobrescribir, pero Windows deja renombrar un exe o
; una dll cargados. Entonces se apartan como `<archivo>.<n>.old`, se escriben los nuevos y las ventanas
; abiertas siguen con los viejos hasta que se cierran. La instalacion siguiente (o la desinstalacion)
; borra los .old que ya nadie usa. Asi una actualizacion (la de Ethereon es silenciosa) nunca cierra una
; terminal con trabajo adentro ni falla en silencio dejando el exe viejo.
;
; El repuesto: si el arranque con Windows (HKCU Run "Etherm") apunta al etherm.exe de esta carpeta, se
; cierra con `--resident=off` antes de copiar y se relanza con el exe nuevo al terminar. Si apunta a
; otra carpeta (otra instalacion de Etherm) no se toca: el pipe del repuesto es uno por usuario, y
; `--resident=off` cerraria el de la otra.
;
; Usan $R7 a $R9 y $0 a $7.

!ifndef ETHERM_COMMON_NSH
!define ETHERM_COMMON_NSH

!include LogicLib.nsh
!include "Win\RestartManager.nsh"

!define ETHERM_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; 1 = se cerro el repuesto de esta carpeta y hay que relanzarlo.
Var EthermSpare

; Lo que escribe `etherm --autostart=on` (hotkey.rs, autostart_command); la comparacion de LogicLib
; no distingue mayusculas.
!macro ETHERM_AUTOSTART_IS_HERE
  ReadRegStr $R9 HKCU "${ETHERM_RUN_KEY}" "Etherm"
!macroend

; Borra el archivo; si esta en uso, lo renombra a <archivo>.<n>.old.
!macro ETHERM_SET_ASIDE FILE
  ClearErrors
  Delete "$INSTDIR\${FILE}"
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    System::Call 'kernel32::GetTickCount() i .R8'
    Rename "$INSTDIR\${FILE}" "$INSTDIR\${FILE}.$R8.old"
  ${EndIf}
!macroend

; Antes de copiar los archivos de Etherm a $INSTDIR.
!macro ETHERM_PREINSTALL
  StrCpy $EthermSpare 0
  !insertmacro ETHERM_AUTOSTART_IS_HERE
  ${If} $R9 == '"$INSTDIR\etherm.exe" --resident'
  ${AndIf} ${FileExists} "$INSTDIR\etherm.exe"
    ExecWait '"$INSTDIR\etherm.exe" --resident=off'
    StrCpy $EthermSpare 1
  ${EndIf}
  Delete "$INSTDIR\*.old"
  !insertmacro ETHERM_SET_ASIDE etherm.exe
  !insertmacro ETHERM_SET_ASIDE conpty.dll
  !insertmacro ETHERM_SET_ASIDE OpenConsole.exe
!macroend

; Despues de copiarlos: el repuesto otra vez, ya con el exe nuevo. Arranca en la carpeta del usuario,
; no en la del programa.
!macro ETHERM_POSTINSTALL
  ${If} $EthermSpare = 1
    SetOutPath "$PROFILE"
    Exec '"$INSTDIR\etherm.exe" --resident'
    SetOutPath "$INSTDIR"
  ${EndIf}
!macroend

; Cierra los Etherm abiertos desde $INSTDIR y sus OpenConsole: los procesos que ejecutan etherm.exe,
; OpenConsole.exe o un archivo apartado (.old). La OpenConsole del repuesto sigue viva un rato despues
; de `--resident=off` (hasta que sale su PowerShell), y bloquearia el borrado. El Restart Manager los
; encuentra por archivo, no por nombre: un Etherm de otra carpeta sigue abierto, y un exe renombrado
; se sigue encontrando. No se usa RmShutdown, que tambien cerraria el Explorador si en ese momento
; tiene el exe abierto (por el icono): se terminan solo los procesos que no son el Explorador,
; servicios ni criticos. Con interfaz pregunta MSG (Aceptar / Cancelar, Cancelar aborta); en modo
; silencioso los cierra. En Ethereon, ethereon.exe ya tiene que estar cerrado (sus terminales usan la
; misma OpenConsole). Usa $R7, $R8, $R9 y $0 a $7.
!macro ETHERM_CLOSE_RUNNING MSG
  !insertmacro RestartManager_StartSession $R7
  ${If} $R7 != ""
    ${If} ${FileExists} "$INSTDIR\etherm.exe"
      !insertmacro RestartManager_RegisterFile $R7 "$INSTDIR\etherm.exe"
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\OpenConsole.exe"
      !insertmacro RestartManager_RegisterFile $R7 "$INSTDIR\OpenConsole.exe"
    ${EndIf}
    FindFirst $R8 $R9 "$INSTDIR\*.old"
    ${DoWhile} $R9 != ""
      !insertmacro RestartManager_RegisterFile $R7 "$INSTDIR\$R9"
      FindNext $R8 $R9
    ${Loop}
    FindClose $R8
    ; Primero cuantos son ($1); ERROR_MORE_DATA (234) = hay alguno.
    System::Call 'RSTRTMGR::RmGetList(i R7, *i .r1, *i 0 r2, p 0, *i .r3) i .r0'
    ${If} $0 = 234
    ${AndIf} $1 > 0
      ; RM_PROCESS_INFO: 668 bytes; el pid en el byte 0, ApplicationType en el 652.
      IntOp $2 $1 * 668
      System::Alloc $2
      Pop $R8
      StrCpy $2 $1
      System::Call 'RSTRTMGR::RmGetList(i R7, *i .r1, *i r2 r2, p R8, *i .r3) i .r0'
      ${If} $0 = 0
      ${AndIf} $2 > 0
        ${If} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "${MSG}" /SD IDOK IDCANCEL`
          System::Free $R8
          !insertmacro RestartManager_EndSession $R7
          Abort
        ${EndIf}
        IntOp $2 $2 - 1
        ${For} $3 0 $2
          IntOp $4 $3 * 668
          IntOp $4 $4 + $R8
          System::Call '*$4(i .r5)'
          IntOp $4 $4 + 652
          System::Call '*$4(i .r6)'
          ; 3 servicio, 4 Explorador, 1000 critico
          ${If} $6 <> 3
          ${AndIf} $6 <> 4
          ${AndIf} $6 <> 1000
            ; PROCESS_TERMINATE | SYNCHRONIZE
            System::Call 'kernel32::OpenProcess(i 0x100001, i 0, i r5) p .r7'
            ${If} $7 P<> 0
              System::Call 'kernel32::TerminateProcess(p r7, i 1)'
              System::Call 'kernel32::WaitForSingleObject(p r7, i 5000)'
              System::Call 'kernel32::CloseHandle(p r7)'
            ${EndIf}
          ${EndIf}
        ${Next}
      ${EndIf}
      System::Free $R8
    ${EndIf}
    !insertmacro RestartManager_EndSession $R7
  ${EndIf}
!macroend

; Al desinstalar, antes de borrar los archivos: saca el arranque con Windows si es de esta carpeta
; (cerrando su repuesto), cierra los Etherm abiertos desde aca (preguntando MSG) y borra los .old.
!macro ETHERM_UNINSTALL MSG
  !insertmacro ETHERM_AUTOSTART_IS_HERE
  ${If} $R9 == '"$INSTDIR\etherm.exe" --resident'
    ${If} ${FileExists} "$INSTDIR\etherm.exe"
      ExecWait '"$INSTDIR\etherm.exe" --resident=off'
    ${EndIf}
    DeleteRegValue HKCU "${ETHERM_RUN_KEY}" "Etherm"
  ${EndIf}
  !insertmacro ETHERM_CLOSE_RUNNING "${MSG}"
  Delete "$INSTDIR\*.old"
!macroend

!endif
