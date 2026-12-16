Unicode true
!include "MUI2.nsh"

!define PRODUCT_ID "Software\Microsoft\Windows\CurrentVersion\Uninstall\SevenArchive"
!define SHELL_ROOT "Software\Classes\*\shell"
!define ARCHIVE_FILTER 'System.FileExtension:=".zip" OR System.FileExtension:=".7z" OR System.FileExtension:=".tar" OR System.FileExtension:=".gz" OR System.FileExtension:=".tgz" OR System.FileExtension:=".rar" OR System.FileName:~"*.zip.???*" OR System.FileName:~"*.7z.???*"'

Name "CrateZip"
OutFile "${INSTALLER_OUT}"
InstallDir "$LOCALAPPDATA\Programs\CrateZip"
InstallDirRegKey HKCU "${PRODUCT_ID}" "InstallLocation"
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "CrateZip" AppSection
    SetShellVarContext current
    SetOutPath "$INSTDIR"
    File "${BIN_DIR}\seven-rust.exe"
    File "${BIN_DIR}\seven-gui.exe"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    CreateShortcut "$SMPROGRAMS\CrateZip.lnk" "$INSTDIR\seven-gui.exe"
    ReadRegStr $0 HKCU "${PRODUCT_ID}" "DisplayName"
    StrCmp $0 "Seven" 0 +4
    ReadRegStr $0 HKCU "${PRODUCT_ID}" "InstallLocation"
    StrCmp $0 "$INSTDIR" 0 +2
    Delete "$SMPROGRAMS\Seven.lnk"

    WriteRegStr HKCU "${PRODUCT_ID}" "DisplayName" "CrateZip"
    WriteRegStr HKCU "${PRODUCT_ID}" "DisplayVersion" "${SEVEN_VERSION}"
    WriteRegStr HKCU "${PRODUCT_ID}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${PRODUCT_ID}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${PRODUCT_ID}" "NoModify" 1
    WriteRegDWORD HKCU "${PRODUCT_ID}" "NoRepair" 1

    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "MUIVerb" "Open Archive in CrateZip"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "MultiSelectModel" "Single"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "AppliesTo" '${ARCHIVE_FILTER}'
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive\command" "" '"$INSTDIR\seven-gui.exe" open "%1"'

    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "MUIVerb" "Extract Here with CrateZip"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "MultiSelectModel" "Single"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "AppliesTo" '${ARCHIVE_FILTER}'
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere\command" "" '"$INSTDIR\seven-gui.exe" extract-here "%1"'
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    DeleteRegKey HKCU "${SHELL_ROOT}\Seven.ExtractHere"
    DeleteRegKey HKCU "${SHELL_ROOT}\Seven.OpenArchive"
    DeleteRegKey HKCU "${PRODUCT_ID}"
    Delete "$SMPROGRAMS\CrateZip.lnk"
    Delete "$INSTDIR\seven-rust.exe"
    Delete "$INSTDIR\seven-gui.exe"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
