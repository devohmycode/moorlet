; Moorlet's installer, built by scripts/package.ps1 with the NSIS that Tauri keeps in
; %LOCALAPPDATA%\tauri\NSIS. It installs for the current user only (no administrator rights):
; Windows blocks files dropped from Explorer on an elevated Moorlet, and Moorlet keeps its
; sign-in entry under HKCU.
;
; makensis /INPUTCHARSET UTF8 /DVERSION=x.y.z /DSOURCE=<folder of moorlet.exe>
;          /DNOTICES=<THIRD-PARTY-NOTICES.txt> /DOUTFILE=<setup.exe> [/DICON=<Moorlet.ico>]
;          installer\moorlet.nsi

Unicode true
ManifestDPIAware true

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WinMessages.nsh

!ifndef VERSION
  !error "VERSION is missing: makensis /DVERSION=x.y.z"
!endif
!ifndef SOURCE
  !error "SOURCE is missing: the folder of moorlet.exe"
!endif
!ifndef NOTICES
  !error "NOTICES is missing: the THIRD-PARTY-NOTICES.txt file"
!endif
!ifndef OUTFILE
  !error "OUTFILE is missing: the setup file to write"
!endif

!define PRODUCT "Moorlet"
!define PUBLISHER "devohmycode"
!define EXE "moorlet.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
; The class of Moorlet's bar and dock windows (see PLATE_CLASS in src/main.rs).
!define WINDOW_CLASS "MoorletWindow"

Name "${PRODUCT}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${PRODUCT}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${PRODUCT} ${VERSION}"

!ifdef ICON
  !define MUI_ICON "${ICON}"
  !define MUI_UNICON "${ICON}"
!endif
!define MUI_ABORTWARNING
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "${UNINSTALL_KEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Language"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "$(RunMoorlet)"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "French"
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_RESERVEFILE_LANGDLL

LangString RunMoorlet ${LANG_FRENCH} "Lancer Moorlet"
LangString RunMoorlet ${LANG_ENGLISH} "Run Moorlet"
LangString StillRunning ${LANG_FRENCH} "Moorlet est encore ouvert et ne se ferme pas. Quittez-le depuis son menu, puis relancez ce programme."
LangString StillRunning ${LANG_ENGLISH} "Moorlet is still open and does not close. Quit it from its menu, then run this program again."

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${PRODUCT}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "${PUBLISHER}"

; Closes a running Moorlet the way its own Quit does (WM_CLOSE), so that it gives the screen's
; top strip and Windows' taskbar back before its files are replaced or removed.
!macro CloseMoorlet
  StrCpy $1 0
  ${Do}
    FindWindow $0 "${WINDOW_CLASS}"
    ${If} $0 = 0
      ${Break}
    ${EndIf}
    SendMessage $0 ${WM_CLOSE} 0 0 /TIMEOUT=2000
    Sleep 200
    IntOp $1 $1 + 1
    ${If} $1 >= 25
      MessageBox MB_OK|MB_ICONSTOP "$(StillRunning)" /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${Loop}
  ; Its windows are gone; the process still releases its files.
  ${If} $1 > 0
    Sleep 800
  ${EndIf}
  ; A copy of this folder still running without windows (it could not open them, or is still
  ; starting) holds its file: it is stopped. A copy elsewhere, such as a developer's build, is left.
  ; The 64-bit PowerShell (Sysnative, seen from this 32-bit installer): a 32-bit one cannot read
  ; the path of 64-bit Moorlet.
  nsExec::Exec `"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Get-Process moorlet -ErrorAction SilentlyContinue | Where-Object { $$_.Path -eq '$INSTDIR\${EXE}' } | Stop-Process -Force; Start-Sleep -Milliseconds 500"`
  Pop $0
!macroend

Function .onInit
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Section "Moorlet" SecMain
  SectionIn RO
  !insertmacro CloseMoorlet

  SetOutPath "$INSTDIR"
  File "${SOURCE}\${EXE}"
  File "/oname=THIRD-PARTY-NOTICES.txt" "${NOTICES}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${PRODUCT}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\${EXE}"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  !insertmacro CloseMoorlet

  ; Moorlet's own "start at sign-in" entry, only when it points at this copy: a copy elsewhere
  ; keeps its own.
  ReadRegStr $0 HKCU "${RUN_KEY}" "${PRODUCT}"
  ${If} $0 == '"$INSTDIR\${EXE}"'
    DeleteRegValue HKCU "${RUN_KEY}" "${PRODUCT}"
  ${EndIf}

  Delete "$SMPROGRAMS\${PRODUCT}.lnk"
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; The options in %APPDATA%\moorlet stay, for a later installation.
SectionEnd
