Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Riff"
!define HOMEPAGE "https://github.com/arzenoxw8/riff-rust-port"

Name "Riff"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Riff"
BrandingText "Riff ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Riff"
VIAddVersionKey "FileDescription" "Riff - music player"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "rootscripts, arZenox"

!define MUI_ICON "${ROOT}/src-tauri/icons/icon.ico"
!define MUI_UNICON "${ROOT}/src-tauri/icons/icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\riff.exe"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ROOT}/LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Quiet
Var Restart
Var Old

!macro WaitForRiff
  StrCpy $1 0
  ${Do}
    ClearErrors
    ${IfNot} ${FileExists} "$INSTDIR\riff.exe"
      ${ExitDo}
    ${EndIf}
    FileOpen $0 "$INSTDIR\riff.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    IntOp $1 $1 + 1
    ${If} $1 > 40
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Riff is still running. Close it and try again." /SD IDCANCEL IDRETRY +2
      Abort
      StrCpy $1 0
    ${EndIf}
    Sleep 250
  ${Loop}
!macroend

Function .onInit
  ReadRegStr $Old HKCU "${UNINSTALL}" "InstallLocation"
  ${If} $Old != ""
    StrCpy $0 $Old 1
    ${If} $0 == '"'
      StrCpy $Old $Old -1 1
    ${EndIf}
    ${If} ${FileExists} "$Old\riff.exe"
      StrCpy $INSTDIR $Old
    ${EndIf}
  ${EndIf}
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/P" $1
  ${IfNot} ${Errors}
    StrCpy $Quiet 1
    SetSilent silent
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/R" $1
  ${IfNot} ${Errors}
    StrCpy $Restart 1
  ${EndIf}
FunctionEnd

Section
  !insertmacro WaitForRiff
  SetOutPath "$INSTDIR"
  File "/oname=riff.exe" "${BINARY}"
  File "/oname=LICENSE.txt" "${ROOT}\LICENSE"
  File "/oname=Inter-OFL.txt" "${ROOT}\crates\riff-gpui\assets\fonts\OFL.txt"
  ${If} ${FileExists} "$INSTDIR\app\src\renderer\*.*"
    RMDir /r "$INSTDIR\app"
  ${EndIf}
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Riff.lnk" "$INSTDIR\riff.exe"
  ${If} $Quiet != 1
    CreateShortcut "$DESKTOP\Riff.lnk" "$INSTDIR\riff.exe"
  ${EndIf}
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Riff"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" '"$INSTDIR\riff.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "rootscripts, arZenox"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" '"$INSTDIR"'
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "${HOMEPAGE}"
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" "$0"
  ${If} $Restart == 1
    Exec '"$INSTDIR\riff.exe"'
  ${EndIf}
SectionEnd

Section Uninstall
  !insertmacro WaitForRiff
  Delete "$INSTDIR\riff.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\Inter-OFL.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Riff.lnk"
  Delete "$DESKTOP\Riff.lnk"
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
