; Per-user installer for Enquadre (no admin rights), built by the release workflow:
;   makensis -DVERSION=<x.y.z> -DARCH=<x64|arm64> -DEXE=<Enquadre.exe> -DLICENSE=<LICENSE> -DICON=<enquadre.ico> -DOUTPUT=<Setup.exe> installer.nsi
; The portable zip holds the same Enquadre.exe; settings live in %LOCALAPPDATA%\Enquadre either way
; and are kept on uninstall.
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "FileFunc.nsh"

Name "Enquadre"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Enquadre"
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Enquadre.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start Enquadre"
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "Enquadre"
VIAddVersionKey /LANG=1033 "FileDescription" "Enquadre installer"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright (c) 2026 Microck"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Enquadre"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Enquadre requires 64-bit Windows."
    Abort
  ${EndIf}
  ; The Arm64 build runs only on Windows on Arm; x64 Windows needs the x64 installer.
  !if "${ARCH}" == "arm64"
    ${IfNot} ${IsNativeARM64}
      MessageBox MB_OK|MB_ICONSTOP "This installer is for Windows on Arm. Download the x64 installer instead."
      Abort
    ${EndIf}
  !endif
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "Enquadre requires Windows 10 or newer."
    Abort
  ${EndIf}
FunctionEnd

; The tray keeps Enquadre.exe open; it saves its settings as they change, so it can be stopped.
!macro StopEnquadre
  nsExec::Exec 'taskkill /f /im Enquadre.exe'
  Pop $0
  Sleep 300
!macroend

Section "Enquadre"
  SetShellVarContext current
  SetRegView 64
  !insertmacro StopEnquadre
  SetOutPath "$INSTDIR"
  File "/oname=Enquadre.exe" "${EXE}"
  File "/oname=LICENSE.txt" "${LICENSE}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Enquadre.lnk" "$INSTDIR\Enquadre.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Enquadre"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Microck"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://enquadre.micr.dev"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\Enquadre.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ; Silent in-app updates pass /S /RELAUNCH /D=<dir> so the updated tray starts automatically.
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $R1
  ${IfNot} ${Errors}
    Exec '"$INSTDIR\Enquadre.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  !insertmacro StopEnquadre
  Delete "$INSTDIR\Enquadre.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Enquadre.lnk"
  ; Start with Windows points at the removed exe.
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Enquadre"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
