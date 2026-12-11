; Folio installer (design 0007 §"安装").
;
; Per-user install: no UAC, so the in-app updater can start this wizard without elevation.
; Silent install is deliberately not supported by the app (it always spawns the UI).
Unicode true
!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.0.0"
!endif

Name "Folio"
OutFile "Folio_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Folio"
InstallDirRegKey HKCU "Software\Folio" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
; Shared with the exe: `crates/folio/folio.rc` embeds the same file as resource id 1.
!define MUI_ICON "..\crates\folio\icon\folio.ico"
!define MUI_UNICON "..\crates\folio\icon\folio.ico"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetOutPath "$INSTDIR"
  File "..\target\release\folio.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Folio"
  CreateShortcut "$SMPROGRAMS\Folio\Folio.lnk" "$INSTDIR\folio.exe"

  WriteRegStr HKCU "Software\Folio" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio" "DisplayName" "Folio"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio" "Publisher" "tansen87"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio" "DisplayIcon" "$INSTDIR\folio.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio" "UninstallString" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Folio\Folio.lnk"
  RMDir "$SMPROGRAMS\Folio"
  Delete "$INSTDIR\folio.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Folio"
  DeleteRegKey HKCU "Software\Folio"
SectionEnd
