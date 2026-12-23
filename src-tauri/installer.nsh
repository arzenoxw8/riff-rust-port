!macro RIFF_INSTALL_DIR
  ${If} $INSTDIR == "$LOCALAPPDATA\Riff"
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Riff"
  ${EndIf}
!macroend

Function RiffInstallDir
  !insertmacro RIFF_INSTALL_DIR
FunctionEnd
!define MUI_PAGE_CUSTOMFUNCTION_SHOW RiffInstallDir

!macro NSIS_HOOK_PREINSTALL
  !insertmacro RIFF_INSTALL_DIR
  SetOutPath $INSTDIR
!macroend
