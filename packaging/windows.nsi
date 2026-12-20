Unicode true
!include "MUI2.nsh"
!include "WordFunc.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"

!define APP "Skills Sync"
!define ID "dev.skills-sync.desktop"
!define MUI_ICON "..\assets\app-icon.ico"
!define MUI_UNICON "${MUI_ICON}"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ID}"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${APP}"
Caption "${APP} v${VERSION}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
RequestExecutionLevel user
SetCompressor /SOLID lzma
AllowSkipFiles off
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Skills Sync contributors"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\skills-sync.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Japanese"

LangString Require64 ${LANG_ENGLISH} "Skills Sync requires 64-bit Windows."
LangString Require64 ${LANG_JAPANESE} "Skills Sync には 64 ビット版の Windows が必要です。"
LangString NewerInstalled ${LANG_ENGLISH} "A newer version of Skills Sync is installed."
LangString NewerInstalled ${LANG_JAPANESE} "新しいバージョンの Skills Sync がすでにインストールされています。"
LangString CloseApp ${LANG_ENGLISH} "Quit Skills Sync from the notification area and retry."
LangString CloseApp ${LANG_JAPANESE} "通知領域から Skills Sync を終了して、もう一度お試しください。"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "$(Require64)" /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  ReadRegStr $0 HKCU "${UNINSTALL}" "DisplayVersion"
  ${If} $0 != ""
    ${VersionCompare} "$0" "${VERSION}" $1
    ${If} $1 == 1
      MessageBox MB_OK|MB_ICONSTOP "$(NewerInstalled)" /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}
FunctionEnd

!macro CheckClosed mode
  check:
    IfFileExists "$INSTDIR\skills-sync.exe" 0 done
    ClearErrors
    FileOpen $0 "$INSTDIR\skills-sync.exe" a
    IfErrors locked
    FileClose $0
    Goto done
  locked:
    !if "${mode}" == "install"
      InitPluginsDir
      File /oname=$PLUGINSDIR\stop-windows.ps1 "stop-windows.ps1"
      nsExec::ExecToLog '"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "$PLUGINSDIR\stop-windows.ps1" -Executable "$INSTDIR\skills-sync.exe"'
      Pop $0
      ClearErrors
      FileOpen $0 "$INSTDIR\skills-sync.exe" a
      IfErrors retry
      FileClose $0
      Goto done
    retry:
    !endif
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(CloseApp)" /SD IDCANCEL IDRETRY check
    Abort
  done:
!macroend

Section "Install"
  !insertmacro CheckClosed install
  SetOutPath "$INSTDIR"
  File /oname=skills-sync.exe "${BINARY}"
  File "..\LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortCut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\skills-sync.exe"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\skills-sync.exe"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetRegView 64
  !insertmacro CheckClosed uninstall
  ClearErrors
  Delete "$INSTDIR\skills-sync.exe"
  IfErrors 0 +2
  Abort
  Delete "$INSTDIR\LICENSE"
  ReadRegStr $0 HKCU "${RUNKEY}" "${ID}"
  ${If} $0 == '"$INSTDIR\skills-sync.exe" --login'
    DeleteRegValue HKCU "${RUNKEY}" "${ID}"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL}"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
