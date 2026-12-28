; Installer of anr_bin for Windows. build.sh passes VERSION, NUMBER (four parts), FILES (folder) and OUT, and writes
; files.nsh, which deletes exactly the files that were installed.
Unicode true
!include MUI2.nsh
!include x64.nsh
!include WordFunc.nsh
!include LogicLib.nsh
!insertmacro VersionCompare

!define NAME "anr_bin"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\anr_bin"
!define VC_PAGE "https://aka.ms/vs/17/release/vc_redist.x64.exe"

Name "${NAME} ${VERSION}"
OutFile "${OUT}"
; For the current user only, so that no administrator rights are needed.
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\anr_bin"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${NUMBER}"
VIAddVersionKey ProductName "${NAME}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Installer of anr_bin"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

Var Old

!define MUI_ICON "${FILES}\anr_bin.ico"
!define MUI_UNICON "${FILES}\anr_bin.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TEXT "This installs anr_bin ${VERSION}, which installs and manages ANR frame generation for your games.$\r$\n$\r$\nIt is installed for your Windows account only and needs no administrator rights. Your games are not changed until you install ANR in them.$\r$\n$\r$\nClick Next to continue."
!define MUI_FINISHPAGE_RUN "$INSTDIR\bin\anr_bin.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start anr_bin"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "ANR stays in the games it is installed in. To take it out, cancel and remove it in anr_bin first."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Fails while the program in FOLDER runs, because Windows then keeps its files.
!macro CHECK_CLOSED FOLDER
  ${If} ${FileExists} "${FOLDER}\bin\anr_bin.exe"
    ${Do}
      ClearErrors
      FileOpen $0 "${FOLDER}\bin\anr_bin.exe" a
      ${IfNot} ${Errors}
        FileClose $0
        ${ExitDo}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "anr_bin is running. Close it, then try again." /SD IDCANCEL IDRETRY +3
        SetErrorLevel 2
        Abort "anr_bin is running."
    ${Loop}
  ${EndIf}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "anr_bin needs a 64-bit version of Windows." /SD IDOK
    SetErrorLevel 3
    Abort
  ${EndIf}
  ReadRegStr $Old HKCU "${KEY}" "DisplayVersion"
  ${If} $Old != ""
    ${VersionCompare} $Old "${VERSION}" $0
    ${If} $0 = 1
      MessageBox MB_YESNO|MB_ICONQUESTION "A newer version of anr_bin ($Old) is installed. Replace it with ${VERSION}?" /SD IDNO IDYES +3
        SetErrorLevel 4
        Abort
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "anr_bin" Main
  SectionIn RO
  ; Takes out the installed version first, wherever it is. Settings and recovery points stay.
  ReadRegStr $1 HKCU "${KEY}" "InstallLocation"
  ${If} $1 != ""
  ${AndIf} ${FileExists} "$1\uninstall.exe"
    !insertmacro CHECK_CLOSED "$1"
    DetailPrint "Removing version $Old"
    ExecWait '"$1\uninstall.exe" /S _?=$1' $0
    ${If} $0 <> 0
      SetErrorLevel 5
      Abort "The installed version could not be removed ($0)."
    ${EndIf}
    Delete "$1\uninstall.exe"
    ${If} $1 != $INSTDIR
      RMDir "$1"
    ${EndIf}
  ${EndIf}
  !insertmacro CHECK_CLOSED "$INSTDIR"

  SetOutPath "$INSTDIR"
  File /r "${FILES}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "anr_bin"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\anr_bin.ico"
  WriteRegStr HKCU "${KEY}" "Publisher" "haidrsalam1"
  WriteRegStr HKCU "${KEY}" "URLInfoAbout" "https://github.com/haidrsalam1/anr_bin"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  SectionGetSize ${Main} $0
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" $0
SectionEnd

Section "Start menu shortcut" StartMenu
  CreateShortcut "$SMPROGRAMS\anr_bin.lnk" "$INSTDIR\bin\anr_bin.exe" "" "$INSTDIR\anr_bin.ico"
SectionEnd

Section /o "Desktop shortcut" Desktop
  CreateShortcut "$DESKTOP\anr_bin.lnk" "$INSTDIR\bin\anr_bin.exe" "" "$INSTDIR\anr_bin.ico"
SectionEnd

; OptiScaler, which ANR brings into the games, needs the Visual C++ runtime. anr_bin itself does not.
Section "-Runtime"
  StrCpy $1 ""
  ${DisableX64FSRedirection}
  ${IfNot} ${FileExists} "$WINDIR\System32\msvcp140.dll"
    StrCpy $1 "missing"
  ${EndIf}
  ${IfNot} ${FileExists} "$WINDIR\System32\msvcp140_atomic_wait.dll"
    StrCpy $1 "missing"
  ${EndIf}
  ${IfNot} ${FileExists} "$WINDIR\System32\vcruntime140.dll"
    StrCpy $1 "missing"
  ${EndIf}
  ${IfNot} ${FileExists} "$WINDIR\System32\vcruntime140_1.dll"
    StrCpy $1 "missing"
  ${EndIf}
  ${EnableX64FSRedirection}
  ${If} $1 == "missing"
    DetailPrint "The Visual C++ 2015-2022 Redistributable (x64) is missing: ${VC_PAGE}"
    MessageBox MB_YESNO|MB_ICONQUESTION "ANR needs the Microsoft Visual C++ 2015-2022 Redistributable (x64) in your games, and this PC does not have it.$\r$\n$\r$\nDownload it from Microsoft in your browser now?" /SD IDNO IDNO +2
      ExecShell "open" "${VC_PAGE}"
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${Main} "The program."
  !insertmacro MUI_DESCRIPTION_TEXT ${StartMenu} "Adds anr_bin to the start menu."
  !insertmacro MUI_DESCRIPTION_TEXT ${Desktop} "Adds anr_bin to the desktop."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  !insertmacro CHECK_CLOSED "$INSTDIR"
  !include "${LIST}"
  Delete "$SMPROGRAMS\anr_bin.lnk"
  Delete "$DESKTOP\anr_bin.lnk"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
