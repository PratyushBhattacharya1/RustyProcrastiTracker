; The installer for the Rust app, from the C++ app's pt.nsi (upstream commit 6400c8f).
; Build it with build-installer.ps1, which passes VERSION, EXE and OUTFILE. It ships
; upstream's README and its images from readme\.
;
; It installs under the same name, registry keys and shortcuts as the C++ app, so it
; replaces an installed C++ ProcrastiTracker in place (in its folder, if it has one).
; The databases in %APPDATA%\procrastitrackerdbs stay where they are: the first run
; imports db.PT into db.sqlite and leaves db.PT as it is.
;
; Differences from pt.nsi, all deliberate:
; - 64-bit Windows 10 or newer only, like the app; a new install goes to Program Files,
;   not Program Files (x86).
; - The app started from the finish page runs as the user, not elevated like the
;   installer: elevated, its hooks and window title reads behave differently.
; - Starting with Windows is an option of its own (on by default). Unticking it removes
;   the startup shortcut an earlier install made.
; - Uninstalling deletes the files it installed and then the folder if it is empty,
;   rather than the whole folder with whatever else ended up in it.

Unicode true

!include "LogicLib.nsh"
!include "MUI2.nsh"
!include "Sections.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

!ifndef VERSION
  !error "Pass the version: /DVERSION=x.y.z"
!endif
!ifndef EXE
  !error "Pass the app: /DEXE=path\to\procrastitracker.exe"
!endif
!ifndef OUTFILE
  !define OUTFILE "ProcrastiTracker_Setup.exe"
!endif

; The main window's class; the C++ app uses the same one.
!define WINDOW_CLASS "PROCRASTITRACKER"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ProcrastiTracker"

Name "ProcrastiTracker"
OutFile "${OUTFILE}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
InstallDir "$PROGRAMFILES64\ProcrastiTracker"
; The C++ app's installer wrote this, so an upgrade goes where it is.
InstallDirRegKey HKLM "Software\ProcrastiTracker" "Install_Dir"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "ProcrastiTracker"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "ProcrastiTracker installer"
VIAddVersionKey "LegalCopyright" "zlib license"

!define MUI_ICON "..\crates\pt-win\res\procrastitracker.ico"
!define MUI_UNICON "..\crates\pt-win\res\procrastitracker.ico"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start ProcrastiTracker"
!define MUI_FINISHPAGE_RUN_FUNCTION StartUnelevated

!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP|MB_OK "ProcrastiTracker needs 64-bit Windows 10 or newer."
    Abort
  ${EndIf}
  FindWindow $0 "${WINDOW_CLASS}" ""
  ${If} $0 <> 0
    MessageBox MB_ICONSTOP|MB_OK "ProcrastiTracker is running. Exit it from its tray icon and try again."
    Abort
  ${EndIf}
FunctionEnd

Function un.onInit
  FindWindow $0 "${WINDOW_CLASS}" ""
  ${If} $0 <> 0
    MessageBox MB_ICONSTOP|MB_OK "ProcrastiTracker is still running. Exit it from its tray icon and try again."
    Abort
  ${EndIf}
FunctionEnd

; Explorer starts programs as the signed-in user, whatever this installer runs as.
Function StartUnelevated
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\procrastitracker.exe"'
FunctionEnd

Section "ProcrastiTracker (required)"
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "/oname=procrastitracker.exe" "${EXE}"
  File "readme\README.html"
  SetOutPath "$INSTDIR\images"
  File "readme\images\*.jpg"
  SetOutPath "$INSTDIR"
  CreateDirectory "$APPDATA\procrastitrackerdbs"

  WriteRegStr HKLM "Software\ProcrastiTracker" "Install_Dir" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "ProcrastiTracker"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\procrastitracker.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Start Menu Shortcuts"
  CreateDirectory "$SMPROGRAMS\ProcrastiTracker"
  CreateShortCut "$SMPROGRAMS\ProcrastiTracker\ProcrastiTracker.lnk" "$INSTDIR\procrastitracker.exe"
  CreateShortCut "$SMPROGRAMS\ProcrastiTracker\Uninstall.lnk" "$INSTDIR\uninstall.exe"
  CreateShortCut "$SMPROGRAMS\ProcrastiTracker\README.lnk" "$INSTDIR\README.html"
  CreateShortCut "$SMPROGRAMS\ProcrastiTracker\Database Files.lnk" "$APPDATA\procrastitrackerdbs\"
SectionEnd

Section "Start with Windows" SecStartup
  CreateShortCut "$SMSTARTUP\ProcrastiTracker.lnk" "$INSTDIR\procrastitracker.exe"
SectionEnd

; Unticked, it also removes the startup shortcut an earlier install (this one's or the
; C++ app's) made, which would otherwise go on starting the app.
Section "-Not starting with Windows"
  SectionGetFlags ${SecStartup} $0
  IntOp $0 $0 & ${SF_SELECTED}
  ${If} $0 = 0
    Delete "$SMSTARTUP\ProcrastiTracker.lnk"
  ${EndIf}
SectionEnd

Section "Uninstall"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  DeleteRegKey HKLM "Software\ProcrastiTracker"
  RMDir /r "$SMPROGRAMS\ProcrastiTracker"
  Delete "$SMSTARTUP\ProcrastiTracker.lnk"

  Delete "$INSTDIR\procrastitracker.exe"
  Delete "$INSTDIR\README.html"
  Delete "$INSTDIR\images\*.jpg"
  RMDir "$INSTDIR\images"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
