; rpd for Windows: installer + uninstaller (NSIS 3, Modern UI 2)
; built by winbuild/build.sh, which passes VERSION and STAGE (the folder of files to install)

Unicode true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"

!define APP "rpd"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP}"
InstallDirRegKey HKLM "Software\${APP}" "InstallDir"
RequestExecutionLevel admin
BrandingText "rpd ${VERSION} -- Pure Data in Rust"

VIProductVersion "${VERNUM}.0"
VIAddVersionKey "ProductName" "rpd"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "rpd installer"
VIAddVersionKey "LegalCopyright" "GPLv3 (see COPYING.txt)"

!define MUI_ICON "${STAGE}\rpd.ico"
!define MUI_UNICON "${STAGE}\rpd.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TEXT "This installs rpd ${VERSION}, a Pure Data engine and patch editor written in Rust, with ASIO and WASAPI audio.$\r$\n$\r$\nClick Next to continue."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\COPYING.txt"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\rpd.exe"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README-windows.txt"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "rpd needs 64-bit Windows."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

Section "rpd (required)" SecCore
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${STAGE}\rpd.exe"
  File "${STAGE}\SDL2.dll"
  File "${STAGE}\LiberationMono-Regular.ttf"
  File "${STAGE}\DejaVuSansMono.ttf"
  File "${STAGE}\rpd.ico"
  File "${STAGE}\README-windows.txt"
  File "${STAGE}\COPYING.txt"
  File "${STAGE}\LICENSES.txt"
  SetOutPath "$INSTDIR\examples"
  File "${STAGE}\examples\*.pd"
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "rpd"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "s.tonus"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\rpd.ico"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" ${SIZE_KB}
SectionEnd

Section "Start menu shortcuts" SecMenu
  SetShellVarContext all
  CreateDirectory "$SMPROGRAMS\rpd"
  ; start in the user's Documents; the console window opens minimized
  SetOutPath "$DOCUMENTS"
  CreateShortcut "$SMPROGRAMS\rpd\rpd.lnk" "$INSTDIR\rpd.exe" "" "$INSTDIR\rpd.ico" 0 SW_SHOWMINIMIZED
  CreateShortcut "$SMPROGRAMS\rpd\rpd (ASIO).lnk" "$INSTDIR\rpd.exe" "-asio" "$INSTDIR\rpd.ico" 0 SW_SHOWMINIMIZED
  CreateShortcut "$SMPROGRAMS\rpd\Uninstall rpd.lnk" "$INSTDIR\uninstall.exe"
  SetOutPath "$INSTDIR"
SectionEnd

Section /o "Desktop shortcut" SecDesk
  SetShellVarContext all
  SetOutPath "$DOCUMENTS"
  CreateShortcut "$DESKTOP\rpd.lnk" "$INSTDIR\rpd.exe" "" "$INSTDIR\rpd.ico" 0 SW_SHOWMINIMIZED
  SetOutPath "$INSTDIR"
SectionEnd

Section /o "Open .pd files with rpd" SecAssoc
  ; keep what .pd opened with before, for the uninstaller to put back
  ReadRegStr $0 HKCR ".pd" ""
  ${If} $0 != "rpd.patch"
    WriteRegStr HKLM "Software\${APP}" "PrevPdAssoc" "$0"
  ${EndIf}
  WriteRegStr HKCR ".pd" "" "rpd.patch"
  WriteRegStr HKCR "rpd.patch" "" "Pure Data patch"
  WriteRegStr HKCR "rpd.patch\DefaultIcon" "" "$INSTDIR\rpd.ico"
  WriteRegStr HKCR "rpd.patch\shell\open\command" "" '"$INSTDIR\rpd.exe" "%1"'
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "rpd.exe, SDL2.dll, the editor font and the licenses."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMenu} "rpd, rpd (ASIO) and Uninstall in the Start menu."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesk} "An rpd shortcut on the desktop."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssoc} "Double-clicking a .pd file opens it in rpd (the previous program is restored on uninstall)."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  SetShellVarContext all
  Delete "$INSTDIR\rpd.exe"
  Delete "$INSTDIR\SDL2.dll"
  Delete "$INSTDIR\LiberationMono-Regular.ttf"
  Delete "$INSTDIR\DejaVuSansMono.ttf"
  Delete "$INSTDIR\rpd.ico"
  Delete "$INSTDIR\README-windows.txt"
  Delete "$INSTDIR\COPYING.txt"
  Delete "$INSTDIR\LICENSES.txt"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\examples\*.pd"
  RMDir "$INSTDIR\examples"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\rpd\rpd.lnk"
  Delete "$SMPROGRAMS\rpd\rpd (ASIO).lnk"
  Delete "$SMPROGRAMS\rpd\Uninstall rpd.lnk"
  RMDir "$SMPROGRAMS\rpd"
  Delete "$DESKTOP\rpd.lnk"

  ; the .pd association, only if it is still ours
  ReadRegStr $0 HKCR ".pd" ""
  ${If} $0 == "rpd.patch"
    ReadRegStr $1 HKLM "Software\${APP}" "PrevPdAssoc"
    ${If} $1 != ""
      WriteRegStr HKCR ".pd" "" "$1"
    ${Else}
      DeleteRegKey HKCR ".pd"
    ${EndIf}
  ${EndIf}
  DeleteRegKey HKCR "rpd.patch"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  DeleteRegKey HKLM "${UNINST_KEY}"
  DeleteRegKey HKLM "Software\${APP}"
  ; settings in %APPDATA%\rpd are the user's: left in place
SectionEnd
