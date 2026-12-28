; Nightfeed (Native Rust Beta) Windows NSIS Installer
; Installs to the exact same default directory as Stable (Electron):
;   %LOCALAPPDATA%\Programs\Nightfeed
; Preserves %APPDATA%\Nightfeed\torrent-data.json and all user data untouched.
; Compatible with electron-updater (--updated, --force-run, /S, /D=...).

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !define VERSION "3.0.0-beta.1"
!endif
!ifndef EXE_PATH
  !define EXE_PATH "..\target\release\Nightfeed.exe"
!endif
!ifndef ICON_PATH
  !define ICON_PATH "..\..\build\icon.ico"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\release\Nightfeed-Setup-${VERSION}.exe"
!endif

Name "Nightfeed ${VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Nightfeed"
InstallDirRegKey HKCU "Software\Nightfeed" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\Nightfeed.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Nightfeed"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Nightfeed" SecMain
  SectionIn RO

  ; Ensure any running Electron or Rust Nightfeed instance closes before replacing exe
  nsExec::ExecToLog 'taskkill /F /IM Nightfeed.exe'
  Sleep 800

  SetOutPath "$INSTDIR"
  File "/oname=Nightfeed.exe" "${EXE_PATH}"

  SetOutPath "$INSTDIR\resources"
  File "/oname=icon.ico" "${ICON_PATH}"

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall Nightfeed.exe"

  ; Start Menu & Desktop shortcuts
  CreateShortCut "$SMPROGRAMS\Nightfeed.lnk" "$INSTDIR\Nightfeed.exe" "" "$INSTDIR\resources\icon.ico" 0
  CreateShortCut "$DESKTOP\Nightfeed.lnk" "$INSTDIR\Nightfeed.exe" "" "$INSTDIR\resources\icon.ico" 0

  ; Registry entries (matches Electron per-user install)
  WriteRegStr HKCU "Software\Nightfeed" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "DisplayName" "Nightfeed ${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "Publisher" "HoffSoftware"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "DisplayIcon" "$INSTDIR\resources\icon.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "UninstallString" '"$INSTDIR\Uninstall Nightfeed.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed" "NoRepair" 1

  ; When launched by electron-updater with --force-run or --updated in silent mode, auto-relaunch
  ${GetParameters} $R0
  ${GetOptions} $R0 "--force-run" $R1
  IfErrors check_updated do_relaunch
  check_updated:
  ${GetOptions} $R0 "--updated" $R1
  IfErrors done_relaunch
  do_relaunch:
    IfSilent 0 done_relaunch
    Exec '"$INSTDIR\Nightfeed.exe"'
  done_relaunch:
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /F /IM Nightfeed.exe'
  Sleep 600
  Delete "$SMPROGRAMS\Nightfeed.lnk"
  Delete "$DESKTOP\Nightfeed.lnk"
  Delete "$INSTDIR\Nightfeed.exe"
  Delete "$INSTDIR\resources\icon.ico"
  RMDir "$INSTDIR\resources"
  Delete "$INSTDIR\Uninstall Nightfeed.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nightfeed"
  DeleteRegKey HKCU "Software\Nightfeed"
SectionEnd
