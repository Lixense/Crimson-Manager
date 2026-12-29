Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID zlib
CRCCheck force
!include "nsDialogs.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

!define PRODUCT "Crimson Manager"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\CrimsonManager"
!define LINK "$SMPROGRAMS\Crimson Manager.lnk"
Name "${PRODUCT}"
Caption "${PRODUCT} Setup"
BrandingText "Crimson Browser   /   ${VERSION}"
OutFile "crimson-manager-${VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Crimson Manager"
Icon "camellia.ico"
UninstallIcon "camellia.ico"
VIProductVersion "${NUMERIC}"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "CompanyName" "Crimson Browser"
VIAddVersionKey "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Crimson Manager contributors"
AutoCloseWindow true
ShowInstDetails nevershow
UninstallText "Remove Crimson Manager from this account? Saved profiles, settings and browser files will stay on this computer."
Page custom Welcome RememberLaunch
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles
Var Launch

!macro StopSetup text
    MessageBox MB_OK|MB_ICONSTOP "${text}" /SD IDOK
    Abort
!macroend

!macro CheckClosed binary
    ${If} ${FileExists} "$INSTDIR\${binary}"
        System::Call 'kernel32::CreateFileW(w "$INSTDIR\${binary}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r1'
        ${If} $1 == -1
            !insertmacro StopSetup "Close Crimson Manager and its assistant connections before continuing."
        ${EndIf}
        System::Call 'kernel32::CloseHandle(p r1)'
    ${EndIf}
!macroend

Function .onInit
    ${IfNot} ${IsNativeAMD64}
        !insertmacro StopSetup "This release requires Windows x64."
    ${EndIf}
    SetShellVarContext current
    ReadRegStr $0 HKCU "${UNINSTALL}" "InstallLocation"
    ${If} $0 == ""
        ${If} ${FileExists} "$INSTDIR\*.*"
        ${OrIf} ${FileExists} "${LINK}"
            !insertmacro StopSetup "The destination folder or Start menu shortcut is already in use."
        ${EndIf}
    ${ElseIf} $0 != "$INSTDIR"
        !insertmacro StopSetup "Remove the existing installation before changing its location."
    ${EndIf}
    !insertmacro CheckClosed "crimson-desktop.exe"
    !insertmacro CheckClosed "crimson-manager.exe"
FunctionEnd

Function Welcome
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
        Abort
    ${EndIf}
    SetCtlColors $0 19171E FFFFFF
    ${NSD_CreateIcon} 13u 13u 28u 28u ""
    Pop $1
    ${NSD_SetIconFromInstaller} $1 $2
    ${NSD_CreateLabel} 44u 13u 240u 23u "Crimson Manager"
    Pop $1
    CreateFont $3 "Segoe UI" 15 600
    SendMessage $1 ${WM_SETFONT} $3 1
    SetCtlColors $1 18161C FFFFFF
    ${NSD_CreateLabel} 15u 44u 270u 28u "Install for your Windows account. Open Crimson Manager from Start, then choose Continue with Crimson to sign in."
    Pop $1
    SetCtlColors $1 38343F FFFFFF
    ${NSD_CreateLabel} 15u 75u 270u 27u "Your profiles stay on this device. The app verifies the browser download during setup."
    Pop $1
    SetCtlColors $1 635E69 FFFFFF
    ${NSD_CreateCheckbox} 15u 108u 268u 18u "Open Crimson Manager after installation"
    Pop $Launch
    SetCtlColors $Launch BF0031 FFFFFF
    ${NSD_Check} $Launch
    nsDialogs::Show
FunctionEnd

Function RememberLaunch
    ${NSD_GetState} $Launch $Launch
FunctionEnd

Section
    SetOutPath "$INSTDIR"
    File /r "payload\*"
    SetOutPath "$INSTDIR"
    ClearErrors
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    CreateShortCut "${LINK}" "$INSTDIR\crimson-desktop.exe"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${PRODUCT}"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\crimson-desktop.exe"
    WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Crimson Browser"
    WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://www.crimsonbrowser.com/manager"
    WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" ${SIZE_KB}
    WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
    ${If} ${Errors}
        !insertmacro StopSetup "Windows could not register the app or its shortcut."
    ${EndIf}
    ${IfNot} ${Silent}
    ${AndIf} $Launch == ${BST_CHECKED}
        Exec '"$INSTDIR\crimson-desktop.exe"'
    ${EndIf}
SectionEnd

Function un.onInit
    SetShellVarContext current
    ReadRegStr $0 HKCU "${UNINSTALL}" "InstallLocation"
    ${If} $0 != "$INSTDIR"
        !insertmacro StopSetup "Run the uninstaller from the original installation folder."
    ${EndIf}
    !insertmacro CheckClosed "crimson-desktop.exe"
    !insertmacro CheckClosed "crimson-manager.exe"
FunctionEnd

Section "Uninstall"
    SetOutPath "$TEMP"
    !include "remove.nsh"
    Delete "${LINK}"
    DeleteRegKey HKCU "${UNINSTALL}"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
SectionEnd
