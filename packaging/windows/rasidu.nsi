; Rasidu POS installer for Windows (NSIS 3).
; The installer installs for the current user only. It does not need admin rights.
; The uninstaller keeps the app data in %APPDATA% and %LOCALAPPDATA%.
;
;
; Command line switches (the app updater uses them):
;   /S          Silent install (NSIS standard).
;   /RELAUNCH   Start rasidu.exe after a successful install. When the files cannot be
;               replaced (the app does not stop), the old rasidu.exe starts again.
; Before the copy, the installer waits until rasidu.exe stops (up to 2 minutes).
; It does not wait for rasidu-mcp.exe: see the function InstallMcp.
;
; Build it with scripts/package-windows.sh, or by hand:
;   makensis -DVERSION=0.1.0 -DSRC_EXE=path/to/rasidu.exe -DSRC_MCP=path/to/rasidu-mcp.exe -DOUT_FILE=dist/Rasidu-Setup-x64.exe packaging/windows/rasidu.nsi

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
!ifndef SRC_MCP
  !error "Define SRC_MCP, the path to rasidu-mcp.exe"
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
!define MCP_NAME "rasidu-mcp"
!define APP_ID "Rasidu"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

; 1 when the command line has /RELAUNCH.
Var Relaunch

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"

VIProductVersion "${NUMVER}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer (${ARCH_LABEL})"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 Jp-tek. MIT License."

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

Function .onInit
  StrCpy $Relaunch 0
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $R1
  ${IfNot} ${Errors}
    StrCpy $Relaunch 1
  ${EndIf}
FunctionEnd

; Waits until rasidu.exe stops. Windows does not let a program open a running exe for
; writing, so a successful open for append means that the app stopped.
; The wait is 240 x 0.5 s = 2 minutes. After that, a silent install stops (and starts the
; old app again with /RELAUNCH). An interactive install asks the user to close the app.
Function WaitForApp
  ${IfNot} ${FileExists} "$INSTDIR\${APP_EXE}"
    Return
  ${EndIf}
  StrCpy $R2 0
  wait_loop:
    ClearErrors
    FileOpen $R3 "$INSTDIR\${APP_EXE}" a
    ${IfNot} ${Errors}
      FileClose $R3
      Return
    ${EndIf}
    IntOp $R2 $R2 + 1
    ${If} $R2 < 240
      Sleep 500
      Goto wait_loop
    ${EndIf}
    ${If} ${Silent}
      ${If} $Relaunch == 1
        Exec '"$INSTDIR\${APP_EXE}"'
      ${EndIf}
      SetErrorLevel 2
      Quit
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close ${APP_NAME}, then click Retry." /SD IDCANCEL IDRETRY retry
    Abort
  retry:
    StrCpy $R2 0
    Goto wait_loop
FunctionEnd

; Installs rasidu-mcp.exe, the server for AI apps (Claude, ChatGPT). An AI app keeps this
; program open for hours, so the installer must not wait for it. Windows does not let a program
; replace a running exe, but it lets a program rename it. The steps:
;   1. Delete the old copies that do not run now.
;   2. Write the new file with a temporary name.
;   3. Rename the present file to rasidu-mcp-old-N.exe. A running process continues with it.
;   4. Rename the new file to rasidu-mcp.exe. The next start of the AI app uses it.
; A problem here never stops the install of rasidu.exe.
Function InstallMcp
  Delete "$INSTDIR\${MCP_NAME}-old-*.exe"
  SetOverwrite try
  File "/oname=${MCP_NAME}-new.exe" "${SRC_MCP}"
  SetOverwrite on
  ${IfNot} ${FileExists} "$INSTDIR\${MCP_NAME}-new.exe"
    Return
  ${EndIf}
  ClearErrors
  Delete "$INSTDIR\${MCP_NAME}.exe"
  ${If} ${FileExists} "$INSTDIR\${MCP_NAME}.exe"
    StrCpy $R4 1
    ${While} ${FileExists} "$INSTDIR\${MCP_NAME}-old-$R4.exe"
      IntOp $R4 $R4 + 1
    ${EndWhile}
    Rename "$INSTDIR\${MCP_NAME}.exe" "$INSTDIR\${MCP_NAME}-old-$R4.exe"
  ${EndIf}
  Rename "$INSTDIR\${MCP_NAME}-new.exe" "$INSTDIR\${MCP_NAME}.exe"
  ClearErrors
FunctionEnd

; Starts the app after a silent update (/S /RELAUNCH). An interactive install has the
; "Start Rasidu POS" check box on the last page instead.
Function .onInstSuccess
  ${If} $Relaunch == 1
    Exec '"$INSTDIR\${APP_EXE}"'
  ${EndIf}
FunctionEnd

Section "Install"
  SetShellVarContext current
  Call WaitForApp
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

  ; Last, so that a problem with this file cannot stop the steps above.
  Call InstallMcp
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ; Remove only the program files and shortcuts.
  ; Do not remove the app data. The shop database stays for a later install.
  ; rasidu-mcp.exe is ours and keeps no data in memory, so stop it before the delete.
  nsExec::Exec 'taskkill /F /IM ${MCP_NAME}.exe'
  Pop $0
  Sleep 500
  Delete "$INSTDIR\${MCP_NAME}.exe"
  Delete "$INSTDIR\${MCP_NAME}-new.exe"
  Delete /REBOOTOK "$INSTDIR\${MCP_NAME}-old-*.exe"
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
