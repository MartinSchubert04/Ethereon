; Instalador de Etherm solo, sin Ethereon (Ethereon ya lo trae en el suyo). Lo arma
; .github/workflows/etherm.yml con cada tag etherm-vX.Y.Z:
;
;   makensis /DVERSION=0.3.0 /DSRCDIR=<carpeta> /DOUTFILE=<Etherm-0.3.0-setup.exe> etherm.nsi
;
; SRCDIR tiene lo mismo que el zip portable: etherm.exe, conpty.dll, OpenConsole.exe y
; conpty-LICENSE.txt.
;
; Se instala para el usuario, sin pedir administrador, en %LOCALAPPDATA%\Programs\Etherm (o donde
; quedo la instalacion anterior): acceso `Etherm` en el menu Inicio, App Paths (Win+R `etherm`) y
; desinstalador en Aplicaciones (HKCU). Pisa sin problema una copia puesta a mano en esa carpeta. Con
; un Etherm abierto desde ahi, aparta los archivos en uso en vez de cerrarlo (etherm-common.nsh).
; Opciones de linea de comandos: /S silencioso, /D=<carpeta> (al final) otra carpeta.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user
; Un archivo que no se puede escribir corta la instalacion: nunca un Etherm a medias.
AllowSkipFiles off

!ifndef VERSION
  !error "Falta /DVERSION=X.Y.Z"
!endif
!ifndef SRCDIR
  !error "Falta /DSRCDIR=<carpeta con etherm.exe>"
!endif
!ifndef OUTFILE
  !error "Falta /DOUTFILE=<instalador>"
!endif

!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Etherm"
!define APPPATHS "Software\Microsoft\Windows\CurrentVersion\App Paths\etherm.exe"

Name "Etherm"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Etherm"
InstallDirRegKey HKCU "${UNINSTKEY}" "InstallLocation"

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include "Win\COM.nsh"
; makensis trabaja en la carpeta de este script: las rutas relativas salen de aca.
!include "etherm-common.nsh"

!define MUI_ICON "..\etherm.ico"
!define MUI_UNICON "..\etherm.ico"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunEtherm
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; El primero es el de reserva; si Windows esta en castellano, sale en castellano.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

LangString ethermRunning ${LANG_ENGLISH} "Etherm is open. Close it to continue? Whatever is running in its terminals will stop."
LangString ethermRunning ${LANG_SPANISH} "Etherm está abierto. ¿Cerrarlo para seguir? Lo que esté corriendo en sus terminales se va a cortar."

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "Etherm"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "Etherm installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "MartinSchubert04"

; Si el acceso directo apunta a TARGET deja 1 en la pila, si no 0 (el de otra instalacion no se borra).
; Usa $0 a $3.
!macro ETHERM_SHORTCUT_IS SHORTCUT TARGET
  StrCpy $3 0
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}", .r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("${SHORTCUT}", ${STGM_READ})'
      System::Alloc 520
      Pop $2
      ${IShellLink::GetPath} $0 '(.r2, 260, 0, 4)' ; SLGP_RAWPATH
      ${If} $2 == "${TARGET}"
        StrCpy $3 1
      ${EndIf}
      System::Free $2
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
  Push $3
!macroend

Function RunEtherm
  ; En la carpeta del usuario, como desde el menu Inicio.
  SetOutPath "$PROFILE"
  Exec '"$INSTDIR\etherm.exe"'
FunctionEnd

Section "Etherm"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  !insertmacro ETHERM_PREINSTALL

  File "${SRCDIR}\etherm.exe"
  File "${SRCDIR}\conpty.dll"
  File "${SRCDIR}\OpenConsole.exe"
  File "${SRCDIR}\conpty-LICENSE.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Menu Inicio, arrancando en la carpeta del usuario (la de trabajo es $OUTDIR).
  SetOutPath "$PROFILE"
  CreateShortcut "$SMPROGRAMS\Etherm.lnk" "$INSTDIR\etherm.exe"
  SetOutPath "$INSTDIR"

  ; Win+R etherm
  WriteRegStr HKCU "${APPPATHS}" "" "$INSTDIR\etherm.exe"
  WriteRegStr HKCU "${APPPATHS}" "Path" "$INSTDIR"

  ; Aplicaciones instaladas
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "Etherm"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "MartinSchubert04"
  WriteRegStr HKCU "${UNINSTKEY}" "URLInfoAbout" "https://github.com/MartinSchubert04/Ethereon"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\etherm.exe$\",0"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" "$\"$INSTDIR\uninstall.exe$\" /S"
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/M=*.* /S=0K /G=0" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" $0

  !insertmacro ETHERM_POSTINSTALL
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro ETHERM_UNINSTALL "$(ethermRunning)"

  Delete "$INSTDIR\etherm.exe"
  Delete "$INSTDIR\conpty.dll"
  Delete "$INSTDIR\OpenConsole.exe"
  Delete "$INSTDIR\conpty-LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  !insertmacro ETHERM_SHORTCUT_IS "$SMPROGRAMS\Etherm.lnk" "$INSTDIR\etherm.exe"
  Pop $0
  ${If} $0 = 1
    Delete "$SMPROGRAMS\Etherm.lnk"
  ${EndIf}

  ReadRegStr $0 HKCU "${APPPATHS}" ""
  ${If} $0 == "$INSTDIR\etherm.exe"
    DeleteRegKey HKCU "${APPPATHS}"
  ${EndIf}

  DeleteRegKey HKCU "${UNINSTKEY}"
SectionEnd
