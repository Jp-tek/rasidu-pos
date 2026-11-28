; Rasidu POS installer for Windows (NSIS 3).
; The installer installs for the current user only. It does not need admin rights.
; The uninstaller keeps the app data in %APPDATA% and %LOCALAPPDATA%.
;
; Build it with scripts/package-windows.sh, or by hand:
;   makensis -DVERSION=0.1.0 -DSRC_EXE=path/to/rasidu.exe -DOUT_FILE=dist/Rasidu-Setup-x64.exe packaging/windows/rasidu.nsi

Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!ifndef VERSION
  !error "Define VERSION, for example -DVERSION=0.1.0"
!endif
!ifndef SRC_EXE
  !error "Define SRC_EXE, the path to rasidu.exe"
!endif
; NUMVER is VERSION without a pre-release suffix, for example 0.1.0.
!ifndef NUMVER
  !define NUMVER "${VERSION}"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "Rasidu-Setup-x64.exe"
!endif
!ifndef ARCH_LABEL
  !define ARCH_LABEL "x64"
!endif

!define APP_NAME "Rasidu POS"
!define APP_EXE "rasidu.exe"
!define APP_ID "Rasidu"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"

!include "MUI2.nsh"

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"

VIProductVersion "${NUMVER}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer (${ARCH_LABEL})"
VIAddVersionKey "LegalCopyright" "AGPL-3.0-only"

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File "/oname=${APP_EXE}" "${SRC_EXE}"
  ; The Windows 7 build adds two compatibility DLLs next to the program.
  !ifdef EXTRA_DIR
    File "${EXTRA_DIR}\combase.dll"
    File "${EXTRA_DIR}\api-ms-win-core-winrt-error-l1-1-0.dll"
  !endif
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"

  WriteRegStr HKCU "Software\${APP_ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Rasidu"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ; Remove only the program files and shortcuts.
  ; Do not remove the app data. The shop database stays for a later install.
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\combase.dll"
  Delete "$INSTDIR\api-ms-win-core-winrt-error-l1-1-0.dll"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\${APP_ID}"
SectionEnd
