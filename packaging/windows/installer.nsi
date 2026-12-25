; Installer for Windows, for the current user, without administrator rights.
;
; It is also what an installed copy downloads to update itself, version 4 (Electron) included.
; Both start it with "--updated --force-run"; see docs/releasing.md for the whole path.
; Build it with scripts/package.ps1, which passes VERSION, ARCH, SOURCE, OUT and APP_ID.
;
; Command line:
;   /S                     no windows
;   /D=C:\Some\Folder      where to install; must come last, without quotes
;   --updated              an update: no questions, wait for the app to close, start it again
;   --force-run            start the app at the end even with /S
;   --no-desktop-shortcut  for a silent first install
;
; Exit codes: 0 done, 1 cancelled, 2 failed. After 1 and 2 the version that was there still works.

Unicode true
SetCompressor /SOLID lzma
SetDateSave off
ManifestDPIAware true
RequestExecutionLevel user

; Everything that names the app or a place on the computer is a define, so that
; scripts/test-installer.ps1 can build a copy that never meets a real installation.
!define /ifndef PRODUCT "Network Doctor"
!define /ifndef PUBLISHER "CyberKird"
!define /ifndef WEBSITE "https://github.com/CyberKird/network-doctor"
; From electron-builder, for the app id com.cyberkird.networkdoctor. Version 4 is found by it,
; and Windows keeps showing one entry in the list of apps.
!define /ifndef GUID "56dfa660-e388-5b66-a139-7abf94ef84b8"
!define /ifndef DATA_FOLDER "NetworkDoctor"
!define /ifndef OLD_DATA_FOLDER "network-doctor"
!define /ifndef OLD_UPDATER_FOLDER "network-doctor-updater"
; The folder nd-core downloads an update to.
!define /ifndef UPDATE_FOLDER "network-doctor-update"
!define /ifndef MACHINE_ROOT "HKLM"
!define /ifndef MACHINE_GUID "${GUID}"
!define /ifndef MACHINE_VERB "runas"

!define EXE "${PRODUCT}.exe"
!define UNINSTALLER "Uninstall ${PRODUCT}.exe"
!define APP_KEY "Software\${GUID}"
!define UNINSTALL_KEYS "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define TASKBAR_PINS "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"

!include LogicLib.nsh
!include MUI2.nsh
!include WinCore.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh
!include nsDialogs.nsh
!include Integration.nsh
!include Win\COM.nsh
!include Win\Propkey.nsh
!include Win\RestartManager.nsh

Name "${PRODUCT}"
OutFile "${OUT}"
InstallDir ""
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${VERSION}.0"
VIFileVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${PRODUCT}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey /LANG=0 "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=0 "LegalCopyright" "Copyright (C) 2026 ${PUBLISHER}. GPL-3.0-or-later"

Var Updated
Var OldFolder    ; of the version for this user, "" when there is none
Var OldMachine   ; of a version 4 installed for everyone
Var RemoveData
Var RemoveDataBox

; Pages

!define MUI_ICON "..\..\build\icon.ico"
!define MUI_UNICON "..\..\build\icon.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "side.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_ABORTWARNING

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipWhenUpdating
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE FolderChosen
!define MUI_PAGE_HEADER_TEXT "$(FolderTitle)"
!define MUI_PAGE_HEADER_SUBTEXT "$(FolderNote)"
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(FolderText)"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipWhenUpdating
!define MUI_PAGE_CUSTOMFUNCTION_SHOW FinishShown
!define MUI_FINISHPAGE_TITLE "$(DoneTitle)"
!define MUI_FINISHPAGE_TEXT "$(DoneText)"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "$(DoneRun)"
!define MUI_FINISHPAGE_RUN_FUNCTION StartApp
; MUI has one spare check box, meant for a readme.
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(DoneDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!insertmacro MUI_PAGE_FINISH

UninstPage custom un.AskPage un.AskLeave
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Romanian"
!include "strings.nsh"

; Shared by the installer and the uninstaller

!macro Shared un
; Is the program at $R0 running? $R1 is 1 if so. Windows does not open a running program for writing.
Function ${un}IsRunning
  Push $0
  StrCpy $R1 0
  ${If} ${FileExists} "$R0"
    ClearErrors
    FileOpen $0 "$R0" a
    ${If} ${Errors}
      StrCpy $R1 1
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
  ClearErrors
  Pop $0
FunctionEnd

; Closes the program at $R0. $R1 is 0 once it is gone.
Function ${un}CloseApp
  Push $1
  Call ${un}IsRunning
  ; An app that is updating is on its way out already.
  ${If} $Updated == 1
    ${ForEach} $1 1 40 + 1
      ${If} $R1 = 0
        ${Break}
      ${EndIf}
      Sleep 250
      Call ${un}IsRunning
    ${Next}
  ${ElseIf} $R1 = 1
    MessageBox MB_OKCANCEL|MB_ICONINFORMATION "$(AppRuns)" /SD IDOK IDOK +2
    Goto done
  ${EndIf}
  ${While} $R1 = 1
    ; Asks like Windows does when it shuts down, and ends what does not react in half a minute.
    ; Works by file, so a copy somewhere else stays open.
    !insertmacro RestartManager_ShutdownFile "$R0" $1
    Sleep 300
    Call ${un}IsRunning
    ${If} $R1 = 1
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(AppStays)" /SD IDCANCEL IDRETRY +2
      Goto done
    ${EndIf}
  ${EndWhile}
  done:
  Pop $1
FunctionEnd
!macroend
!insertmacro Shared ""
!insertmacro Shared "un."

; Installer

; $R0 is 1 when the option on the stack is on the command line.
Function HasOption
  Exch $0
  Push $1
  ${GetParameters} $1
  ClearErrors
  ${GetOptions} $1 $0 $0
  StrCpy $R0 1
  ${If} ${Errors}
    StrCpy $R0 0
  ${EndIf}
  ClearErrors
  Pop $1
  Pop $0
FunctionEnd

Function .onInit
  SetShellVarContext current
  SetRegView 64

  !if "${ARCH}" == "arm64"
    ${IfNot} ${IsNativeARM64}
      MessageBox MB_OK|MB_ICONSTOP "$(WrongProcessor)" /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
  !else
    ${IfNot} ${RunningX64}
    ${AndIfNot} ${IsNativeARM64}
      MessageBox MB_OK|MB_ICONSTOP "$(OldWindows)" /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
  !endif
  ${IfNot} ${AtLeastBuild} 17763
    MessageBox MB_OK|MB_ICONSTOP "$(OldWindows)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}

  System::Call 'kernel32::CreateMutex(p0, i0, t"${GUID}.Setup")p.r0 ?e'
  Pop $1
  ${If} $1 = 183 ; ERROR_ALREADY_EXISTS
    SetErrorLevel 1
    Quit
  ${EndIf}

  Push "--updated"
  Call HasOption
  StrCpy $Updated $R0
  GetFullPathName $0 "$TEMP\${UPDATE_FOLDER}"
  ${If} $EXEDIR == $0
    StrCpy $Updated 1
  ${EndIf}
  ${If} $Updated = 1
    SetAutoClose true
  ${EndIf}

  ReadRegStr $OldFolder HKCU "${APP_KEY}" "InstallLocation"
  ${IfNot} ${FileExists} "$OldFolder\${EXE}"
    StrCpy $OldFolder ""
  ${EndIf}
  ReadRegStr $OldMachine ${MACHINE_ROOT} "Software\${MACHINE_GUID}" "InstallLocation"
  ${IfNot} ${FileExists} "$OldMachine\${UNINSTALLER}"
    StrCpy $OldMachine ""
  ${EndIf}

  ; Not empty: given with /D=
  ${If} $INSTDIR == ""
    StrCpy $INSTDIR $OldFolder
  ${EndIf}
  ${If} $INSTDIR == ""
    GetKnownFolderPath $INSTDIR ${FOLDERID_UserProgramFiles}
    ${If} $INSTDIR == ""
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs"
    ${EndIf}
    StrCpy $INSTDIR "$INSTDIR\${PRODUCT}"
  ${EndIf}
FunctionEnd

Function SkipWhenUpdating
  ${If} $Updated = 1
    Abort
  ${EndIf}
FunctionEnd

; A folder of its own, whatever was picked.
Function FolderChosen
  ${GetFileName} "$INSTDIR" $0
  ${If} $0 != "${PRODUCT}"
    StrCpy $1 $INSTDIR 1 -1
    ${If} $1 == "\"
      StrCpy $INSTDIR $INSTDIR -1
    ${EndIf}
    StrCpy $INSTDIR "$INSTDIR\${PRODUCT}"
  ${EndIf}
FunctionEnd

; Ties the shortcut at $R0 to the running app: without the same id, the window gets a second
; button on the taskbar and notifications lose their name.
Function MarkShortcut
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  Push $5
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("$R0",${STGM_READWRITE})'
      ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r2)'
      ${If} $2 P<> 0
        System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r3'
        System::Call 'SHLWAPI::SHStrDupW(w "${APP_ID}", *p.r4)'
        System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_LPWSTR},,r4)p.r5'
        ${IPropertyStore::SetValue} $2 '($3,$5)'
        ${IPropertyStore::Commit} $2 ""
        System::Free $5
        System::Call 'OLE32::CoTaskMemFree(p r4)'
        System::Free $3
        ${IUnknown::Release} $2 ""
        ${IPersistFile::Save} $1 '("$R0",1)'
      ${EndIf}
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
  Pop $5
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; Makes the shortcut at $R0.
Function MakeShortcut
  SetOutPath $INSTDIR
  CreateShortcut "$R0" "$INSTDIR\${EXE}"
  Call MarkShortcut
FunctionEnd

Function DesktopShortcut
  StrCpy $R0 "$DESKTOP\${PRODUCT}.lnk"
  Call MakeShortcut
FunctionEnd

; Somebody who deleted the shortcut does not want it back.
Function FinishShown
  ${If} $OldFolder != ""
  ${AndIfNot} ${FileExists} "$DESKTOP\${PRODUCT}.lnk"
    SendMessage $mui.FinishPage.ShowReadme ${BM_SETCHECK} ${BST_UNCHECKED} 0
  ${EndIf}
FunctionEnd

Function StartApp
  ; Not the install folder, or the app would keep it from being removed.
  SetOutPath $TEMP
  UserInfo::GetAccountType
  Pop $0
  ${If} $0 == "Admin"
    ; Explorer starts it with the rights of the user, not with ours.
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\${EXE}"'
  ${Else}
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
FunctionEnd

; Removes the version for this user, when it cannot simply be overwritten. $R1 is 0 if that worked.
Function RemoveOld
  StrCpy $R1 0
  ${If} $OldFolder == ""
    Return
  ${EndIf}
  ${IfNot} ${FileExists} "$OldFolder\resources\app.asar"
  ${AndIf} $OldFolder == $INSTDIR
    Return
  ${EndIf}
  ; It removes itself completely only when it runs from somewhere else.
  ; Both generations know these options: no questions, data and shortcuts stay.
  SetOutPath $PLUGINSDIR
  CopyFiles /SILENT "$OldFolder\${UNINSTALLER}" "$PLUGINSDIR\old-uninstaller.exe"
  again:
  ClearErrors
  ExecWait '"$PLUGINSDIR\old-uninstaller.exe" /S /KEEP_APP_DATA /currentuser --updated --keep-shortcuts _?=$OldFolder' $R1
  ${If} ${Errors}
    StrCpy $R1 2
  ${EndIf}
  ${If} $R1 <> 0
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(OldStays)" /SD IDCANCEL IDRETRY again
  ${EndIf}
FunctionEnd

; Version 4 could be installed for everyone. Only that removal needs an administrator; if it is
; refused, both versions stay and the next manual install asks again.
Function RemoveOldMachine
  ${If} $OldMachine == ""
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${APP_KEY}" "OldVersionKept"
  ${If} $Updated = 1
  ${AndIf} $0 == "true"
    Return
  ${EndIf}
  UserInfo::GetAccountType
  Pop $0
  ${If} ${Silent}
  ${AndIf} $0 != "Admin"
    Return
  ${EndIf}
  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "$(OldForEveryone)" /SD IDOK IDCANCEL kept
  StrCpy $2 0
  SetShellVarContext all
  ${If} ${FileExists} "$DESKTOP\${PRODUCT}.lnk"
    StrCpy $2 1
  ${EndIf}
  SetShellVarContext current
  ClearErrors
  ExecShell "${MACHINE_VERB}" "$OldMachine\${UNINSTALLER}" "/S /allusers --updated"
  ${If} ${Errors}
    Goto kept
  ${EndIf}
  ; It continues from a copy of itself, so there is no process to wait for.
  ${ForEach} $1 1 180 + 1
    Sleep 500
    ReadRegStr $0 ${MACHINE_ROOT} "Software\${MACHINE_GUID}" "InstallLocation"
    ${If} $0 == ""
      ${Break}
    ${EndIf}
  ${Next}
  ${If} $0 == ""
    DeleteRegValue HKCU "${APP_KEY}" "OldVersionKept"
    ${If} $2 = 1
      Call DesktopShortcut
    ${EndIf}
    Return
  ${EndIf}
  kept:
  WriteRegStr HKCU "${APP_KEY}" "OldVersionKept" "true"
FunctionEnd

Section "App" Main
  StrCpy $R0 "$INSTDIR\${EXE}"
  Call CloseApp
  ${If} $R1 = 0
  ${AndIf} $OldFolder != ""
    StrCpy $R0 "$OldFolder\${EXE}"
    Call CloseApp
  ${EndIf}
  ${If} $R1 <> 0
    SetErrorLevel 1
    Quit
  ${EndIf}
  Call RemoveOld
  ${If} $R1 <> 0
    SetErrorLevel 2
    Quit
  ${EndIf}

  SetOutPath $INSTDIR
  ; Under another name first: a full disk must not cost the version that works.
  write:
  ClearErrors
  SetOverwrite try
  File "/oname=${EXE}.new" "${SOURCE}\network-doctor.exe"
  File "${SOURCE}\LICENSE.txt"
  File "${SOURCE}\THIRD-PARTY.txt"
  WriteUninstaller "$INSTDIR\${UNINSTALLER}"
  Delete "$INSTDIR\${EXE}"
  Rename "$INSTDIR\${EXE}.new" "$INSTDIR\${EXE}"
  ${If} ${Errors}
    MessageBox MB_RETRYCANCEL|MB_ICONSTOP "$(CannotWrite)" /SD IDCANCEL IDRETRY write
    Delete "$INSTDIR\${EXE}.new"
    SetErrorLevel 2
    Quit
  ${EndIf}

  WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "KeepShortcuts" "true"
  WriteRegStr HKCU "${APP_KEY}" "ShortcutName" "${PRODUCT}"
  !define ENTRY "${UNINSTALL_KEYS}\${GUID}"
  WriteRegStr HKCU "${ENTRY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${ENTRY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ENTRY}" "DisplayIcon" "$INSTDIR\${EXE},0"
  WriteRegStr HKCU "${ENTRY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${ENTRY}" "URLInfoAbout" "${WEBSITE}"
  WriteRegStr HKCU "${ENTRY}" "HelpLink" "${WEBSITE}/issues"
  WriteRegStr HKCU "${ENTRY}" "URLUpdateInfo" "${WEBSITE}/releases"
  WriteRegStr HKCU "${ENTRY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ENTRY}" "UninstallString" '"$INSTDIR\${UNINSTALLER}" /currentuser'
  WriteRegStr HKCU "${ENTRY}" "QuietUninstallString" '"$INSTDIR\${UNINSTALLER}" /currentuser /S'
  WriteRegDWORD HKCU "${ENTRY}" "NoModify" 1
  WriteRegDWORD HKCU "${ENTRY}" "NoRepair" 1
  SectionGetSize ${Main} $0
  WriteRegDWORD HKCU "${ENTRY}" "EstimatedSize" $0

  Call RemoveOldMachine

  ; An update refreshes the shortcuts that are there and brings back none.
  StrCpy $R0 "$SMPROGRAMS\${PRODUCT}.lnk"
  ${If} ${FileExists} "$R0"
  ${OrIf} $Updated = 0
  ${OrIf} $OldFolder == ""
    Call MakeShortcut
  ${EndIf}
  StrCpy $R0 "$DESKTOP\${PRODUCT}.lnk"
  ${If} ${FileExists} "$R0"
    Call MakeShortcut
  ${ElseIf} ${Silent}
  ${AndIf} $OldFolder == ""
    Push "--no-desktop-shortcut"
    Call HasOption
    ${If} $R0 = 0
      Call DesktopShortcut
    ${EndIf}
  ${EndIf}
  StrCpy $R0 "${TASKBAR_PINS}\${PRODUCT}.lnk"
  ${If} ${FileExists} "$R0"
    Call MarkShortcut
  ${EndIf}
  ${NotifyShell_AssocChanged}

  ; What electron-updater kept, about 200 MB. When it started us, our own file is in there and
  ; stays until the next update.
  RMDir /r "$LOCALAPPDATA\${OLD_UPDATER_FOLDER}"
  SetOutPath $TEMP
  SetErrorLevel 0
SectionEnd

Function .onInstSuccess
  ${If} $Updated = 1
  ${AndIfNot} ${Silent}
    Call StartApp
  ${ElseIf} ${Silent}
    Push "--force-run"
    Call HasOption
    ${If} $R0 = 1
      Call StartApp
    ${EndIf}
  ${EndIf}
FunctionEnd

; Uninstaller

Function un.HasOption
  Exch $0
  Push $1
  ${un.GetParameters} $1
  ClearErrors
  ${un.GetOptions} $1 $0 $0
  StrCpy $R0 1
  ${If} ${Errors}
    StrCpy $R0 0
  ${EndIf}
  ClearErrors
  Pop $1
  Pop $0
FunctionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  Push "--updated"
  Call un.HasOption
  StrCpy $Updated $R0
  Push "--delete-app-data"
  Call un.HasOption
  StrCpy $RemoveData $R0
FunctionEnd

Function un.AskPage
  !insertmacro MUI_HEADER_TEXT "$(RemoveTitle)" "$(RemoveNote)"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 36u "$(RemoveText)"
  Pop $0
  ${NSD_CreateCheckbox} 0 44u 100% 12u "$(RemoveDataText)"
  Pop $RemoveDataBox
  ${NSD_CreateLabel} 12u 58u -12u 24u "$(RemoveDataNote)"
  Pop $0
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:$(RemoveButton)"
  nsDialogs::Show
FunctionEnd

Function un.AskLeave
  ${NSD_GetState} $RemoveDataBox $RemoveData
FunctionEnd

Section "Uninstall"
  StrCpy $R0 "$INSTDIR\${EXE}"
  Call un.CloseApp
  ${If} $R1 <> 0
    SetErrorLevel 1
    Quit
  ${EndIf}

  ClearErrors
  Delete "$INSTDIR\${EXE}"
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(CannotRemove)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ; By name, never the whole folder: somebody may keep other files there.
  Delete "$INSTDIR\${EXE}.new"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\${UNINSTALLER}"
  SetOutPath $TEMP
  RMDir "$INSTDIR"

  Push "--keep-shortcuts"
  Call un.HasOption
  ${If} $R0 = 0
    ${UnpinShortcut} "$SMPROGRAMS\${PRODUCT}.lnk"
    Delete "$SMPROGRAMS\${PRODUCT}.lnk"
    Delete "$DESKTOP\${PRODUCT}.lnk"
  ${EndIf}

  DeleteRegKey HKCU "${UNINSTALL_KEYS}\${GUID}"
  DeleteRegKey HKCU "${APP_KEY}"
  ${If} $Updated = 0
    ; Start with Windows, but only if the entry is for this copy.
    ReadRegStr $0 HKCU "${RUN_KEY}" "${PRODUCT}"
    ${If} $0 == '"$INSTDIR\${EXE}" --tray'
      DeleteRegValue HKCU "${RUN_KEY}" "${PRODUCT}"
    ${EndIf}
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\${APP_ID}"
    RMDir /r "$TEMP\${UPDATE_FOLDER}"
    ${If} $RemoveData = 1
      RMDir /r "$APPDATA\${DATA_FOLDER}"
      RMDir /r "$APPDATA\${OLD_DATA_FOLDER}"
    ${EndIf}
  ${EndIf}
  ${NotifyShell_AssocChanged}
  SetErrorLevel 0
SectionEnd
