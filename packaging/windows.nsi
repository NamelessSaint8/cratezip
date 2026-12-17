Unicode true
!include "MUI2.nsh"

!define PRODUCT_ID "Software\Microsoft\Windows\CurrentVersion\Uninstall\SevenArchive"
!define SHELL_ROOT "Software\Classes\*\shell"
!define DIRECTORY_SHELL "Software\Classes\Directory\shell"
!define ARCHIVE_FILTER 'System.FileExtension:=".zip" OR System.FileExtension:=".7z" OR System.FileExtension:=".tar" OR System.FileExtension:=".gz" OR System.FileExtension:=".tgz" OR System.FileExtension:=".rar" OR System.FileName:~"*.zip.???*" OR System.FileName:~"*.7z.???*"'
!define MUI_ICON "${__FILEDIR__}\CrateZip.ico"
!define MUI_UNICON "${__FILEDIR__}\CrateZip.ico"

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
    ReadRegStr $0 HKCU "${PRODUCT_ID}" "InstallLocation"
    ReadRegStr $1 HKCU "${PRODUCT_ID}" "DisplayName"
    File "${BIN_DIR}\cratezip.exe"
    File "${BIN_DIR}\cratezip-gui.exe"
    SetOutPath "$INSTDIR\licenses"
    File "${__FILEDIR__}\..\LICENSE"
    File "${__FILEDIR__}\..\NOTICE"
    File /oname=CrateZip-MIT.txt "${__FILEDIR__}\..\LICENSE-MIT"
    File "${__FILEDIR__}\licenses\*.txt"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\CrateZip-uninstall.exe"
    CreateShortcut "$SMPROGRAMS\CrateZip.lnk" "$INSTDIR\cratezip-gui.exe"

    WriteRegStr HKCU "${PRODUCT_ID}" "DisplayName" "CrateZip"
    WriteRegStr HKCU "${PRODUCT_ID}" "DisplayVersion" "${CRATEZIP_VERSION}"
    WriteRegStr HKCU "${PRODUCT_ID}" "DisplayIcon" "$INSTDIR\cratezip-gui.exe,0"
    WriteRegStr HKCU "${PRODUCT_ID}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${PRODUCT_ID}" "UninstallString" '"$INSTDIR\CrateZip-uninstall.exe"'
    WriteRegDWORD HKCU "${PRODUCT_ID}" "NoModify" 1
    WriteRegDWORD HKCU "${PRODUCT_ID}" "NoRepair" 1

    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "MUIVerb" "Open Archive in CrateZip"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "Icon" "$INSTDIR\cratezip-gui.exe,0"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "MultiSelectModel" "Document"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive" "AppliesTo" '${ARCHIVE_FILTER}'
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.OpenArchive\command" "" '"$INSTDIR\cratezip-gui.exe" open "%1"'

    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "MUIVerb" "Extract Here with CrateZip"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "Icon" "$INSTDIR\cratezip-gui.exe,0"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "MultiSelectModel" "Document"
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere" "AppliesTo" '${ARCHIVE_FILTER}'
    WriteRegStr HKCU "${SHELL_ROOT}\Seven.ExtractHere\command" "" '"$INSTDIR\cratezip-gui.exe" extract-here "%1"'

    WriteRegStr HKCU "${SHELL_ROOT}\CrateZip.ExtractTo" "MUIVerb" "Extract To with CrateZip..."
    WriteRegStr HKCU "${SHELL_ROOT}\CrateZip.ExtractTo" "Icon" "$INSTDIR\cratezip-gui.exe,0"
    WriteRegStr HKCU "${SHELL_ROOT}\CrateZip.ExtractTo" "MultiSelectModel" "Single"
    WriteRegStr HKCU "${SHELL_ROOT}\CrateZip.ExtractTo" "AppliesTo" '${ARCHIVE_FILTER}'
    WriteRegStr HKCU "${SHELL_ROOT}\CrateZip.ExtractTo\command" "" '"$INSTDIR\cratezip-gui.exe" extract-to "%1"'

    !macro RegisterCompress ROOT
        WriteRegStr HKCU "${ROOT}\CrateZip.Compress" "MUIVerb" "Compress with CrateZip..."
        WriteRegStr HKCU "${ROOT}\CrateZip.Compress" "Icon" "$INSTDIR\cratezip-gui.exe,0"
        WriteRegStr HKCU "${ROOT}\CrateZip.Compress" "MultiSelectModel" "Single"
        WriteRegStr HKCU "${ROOT}\CrateZip.Compress\command" "" '"$INSTDIR\cratezip-gui.exe" compress "%1"'
    !macroend
    !insertmacro RegisterCompress "${SHELL_ROOT}"
    !insertmacro RegisterCompress "${DIRECTORY_SHELL}"

    StrCmp $0 "$INSTDIR" 0 refresh_shell
    StrCmp $1 "Seven" 0 +2
    Delete "$SMPROGRAMS\Seven.lnk"
    Delete "$INSTDIR\seven-rust.exe"
    Delete "$INSTDIR\seven-gui.exe"
    Delete "$INSTDIR\Uninstall.exe"
    refresh_shell:
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    DeleteRegKey HKCU "${SHELL_ROOT}\Seven.ExtractHere"
    DeleteRegKey HKCU "${SHELL_ROOT}\Seven.OpenArchive"
    DeleteRegKey HKCU "${SHELL_ROOT}\CrateZip.ExtractTo"
    DeleteRegKey HKCU "${SHELL_ROOT}\CrateZip.Compress"
    DeleteRegKey HKCU "${DIRECTORY_SHELL}\CrateZip.Compress"
    DeleteRegKey HKCU "${PRODUCT_ID}"
    Delete "$SMPROGRAMS\CrateZip.lnk"
    Delete "$INSTDIR\cratezip.exe"
    Delete "$INSTDIR\cratezip-gui.exe"
    Delete "$INSTDIR\CrateZip-uninstall.exe"
    Delete "$INSTDIR\licenses\ARCHIVE-READERS-NOTICES.txt"
    Delete "$INSTDIR\licenses\Apache-2.0.txt"
    Delete "$INSTDIR\licenses\CrateZip-MIT.txt"
    Delete "$INSTDIR\licenses\DMG-NOTICES.txt"
    Delete "$INSTDIR\licenses\LICENSE"
    Delete "$INSTDIR\licenses\MPL-2.0.txt"
    Delete "$INSTDIR\licenses\NOTICE"
    Delete "$INSTDIR\licenses\atlas-MIT.txt"
    Delete "$INSTDIR\licenses\burnout-MIT.txt"
    Delete "$INSTDIR\licenses\deflate64-MIT.txt"
    Delete "$INSTDIR\licenses\disk-core-MIT.txt"
    Delete "$INSTDIR\licenses\dsk-dmg-MIT.txt"
    Delete "$INSTDIR\licenses\nsis-NOTICE.txt"
    RMDir "$INSTDIR\licenses"
    RMDir "$INSTDIR"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
