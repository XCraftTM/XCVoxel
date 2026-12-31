; Installer for Windows. cargo-packager fills in the values in double braces and compiles it.
; Based on the template of cargo-packager, https://github.com/crabnebula-dev/cargo-packager
; (Copyright 2019-2023 Tauri Programme, 2023 CrabNebula Ltd., MIT or Apache-2.0).
;
; Arguments:
;   /S        shows nothing
;   /P        shows only the progress
;   /R        starts the launcher afterwards, together with /S or /P
;   /NS       creates no shortcuts, together with /S or /P
;   /UPDATE   the launcher started this and is about to end
;   /D=path   folder to install into, has to come last

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh

!define NAME "{{product_name}}"
!define VERSION "{{version}}"
!define PROGRAM "{{main_binary_name}}.exe"
!define COMMAND_LINE "xcvoxel-cli.exe"
!define OPEN_COMMAND '"$INSTDIR\${PROGRAM}" "%1"'
!define CLASSES "Software\Classes"
!define SETTINGS_KEY "Software\\{{manufacturer}}\${NAME}"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"
!define START_MENU_ENTRY "$SMPROGRAMS\${NAME}.lnk"
!define DESKTOP_ENTRY "$DESKTOP\${NAME}.lnk"
; The launcher keeps its data here, see LauncherPaths.
!define DATA_FOLDER "$LOCALAPPDATA\xcrafttm\XCVoxel"

Name "${NAME}"
BrandingText "${NAME} ${VERSION}"
OutFile "{{out_file}}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${SETTINGS_KEY}" ""

VIProductVersion "{{version_with_build}}"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "${NAME}"
VIAddVersionKey "LegalCopyright" "{{copyright}}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!if "{{uninstaller_sign_cmd}}" != ""
  !uninstfinalize '{{uninstaller_sign_cmd}}'
!endif

Var IsPassive
Var IsUpdate

; ---------------------------------------------------------------------------
; Pages
; ---------------------------------------------------------------------------

!define MUI_ICON "{{installer_icon}}"
!define MUI_UNICON "{{installer_icon}}"
!define MUI_WELCOMEFINISHPAGE_BITMAP "{{sidebar_image}}"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "{{sidebar_image}}"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "{{header_image}}"

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!define MUI_WELCOMEPAGE_TEXT "$(welcome)"
!insertmacro MUI_PAGE_WELCOME

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_DIRECTORY

!insertmacro MUI_PAGE_INSTFILES

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!define MUI_FINISHPAGE_RUN "$INSTDIR\${PROGRAM}"
; The box for a read-me file is used for the shortcut.
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createShortcut)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopEntry
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!define MUI_FINISHPAGE_TEXT "$(dataStays)"
!define MUI_FINISHPAGE_LINK "$(openData)"
!define MUI_FINISHPAGE_LINK_LOCATION "${DATA_FOLDER}"
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "English"
LangString welcome ${LANG_ENGLISH} "${NAME} ${VERSION} is installed for your user account only and needs no administrator rights."
LangString createShortcut ${LANG_ENGLISH} "Create a desktop shortcut"
LangString isRunning ${LANG_ENGLISH} "${NAME} is running. Click OK to close it. Games keep running."
LangString cannotClose ${LANG_ENGLISH} "${NAME} could not be closed. Close it yourself and try again."
LangString newerInstalled ${LANG_ENGLISH} "A newer version of ${NAME} is installed. Version ${VERSION} may not be able to read its data.$\n$\nInstall it anyway?"
LangString dataStays ${LANG_ENGLISH} "${NAME} was removed from your computer.$\r$\n$\r$\nYour instances, worlds and settings are still there. Delete their folder if you do not need them any more."
LangString openData ${LANG_ENGLISH} "Open the folder with your data"

!insertmacro MUI_LANGUAGE "German"
LangString welcome ${LANG_GERMAN} "${NAME} ${VERSION} wird nur für dein Benutzerkonto installiert und braucht keine Administratorrechte."
LangString createShortcut ${LANG_GERMAN} "Verknüpfung auf dem Desktop anlegen"
LangString isRunning ${LANG_GERMAN} "${NAME} läuft noch. Mit OK wird es beendet. Spiele laufen weiter."
LangString cannotClose ${LANG_GERMAN} "${NAME} ließ sich nicht beenden. Beende es selbst und versuche es erneut."
LangString newerInstalled ${LANG_GERMAN} "Eine neuere Version von ${NAME} ist installiert. Version ${VERSION} kann deren Daten vielleicht nicht lesen.$\n$\nTrotzdem installieren?"
LangString dataStays ${LANG_GERMAN} "${NAME} wurde von deinem Computer entfernt.$\r$\n$\r$\nDeine Instanzen, Welten und Einstellungen sind noch da. Lösche ihren Ordner, wenn du sie nicht mehr brauchst."
LangString openData ${LANG_GERMAN} "Ordner mit deinen Daten öffnen"

; ---------------------------------------------------------------------------
; Helpers
; ---------------------------------------------------------------------------

Function SkipIfPassive
  ${If} $IsPassive == 1
    Abort
  ${EndIf}
FunctionEnd

Function CreateDesktopEntry
  CreateShortcut "${DESKTOP_ENTRY}" "$INSTDIR\${PROGRAM}"
  ApplicationID::Set "${DESKTOP_ENTRY}" "{{identifier}}"
FunctionEnd

; Count the running programs of this folder whose name starts with NAME in $0, which includes those
; with ".oldN" behind it. ACTION is "count" or "end". Launchers in other folders, for example
; portable ones, are none of our business.
!macro OWN_PROCESSES ACTION NAME
  StrCpy $0 0
  StrLen $5 "$INSTDIR\${NAME}"
  System::Alloc 65536
  Pop $4
  System::Call "psapi::EnumProcesses(p r4, i 65536, *i .r6)"
  IntOp $6 $6 / 4
  ${For} $7 1 $6
    IntOp $8 $7 - 1
    IntOp $8 $8 * 4
    IntOp $8 $4 + $8
    System::Call "*$8(i .r8)"
    ; PROCESS_QUERY_LIMITED_INFORMATION
    System::Call "kernel32::OpenProcess(i 0x1000, i 0, i r8) p .R0"
    ${If} $R0 <> 0
      System::Call "kernel32::QueryFullProcessImageNameW(p R0, i 0, w .r9, *i ${NSIS_MAX_STRLEN})"
      System::Call "kernel32::CloseHandle(p R0)"
      StrCpy $9 $9 $5
      ${If} $9 == "$INSTDIR\${NAME}"
        IntOp $0 $0 + 1
        !if "${ACTION}" == "end"
          ; SYNCHRONIZE | PROCESS_TERMINATE
          System::Call "kernel32::OpenProcess(i 0x100001, i 0, i r8) p .R0"
          System::Call "kernel32::TerminateProcess(p R0, i 1)"
          System::Call "kernel32::WaitForSingleObject(p R0, i 3000)"
          System::Call "kernel32::CloseHandle(p R0)"
        !endif
      ${EndIf}
    ${EndIf}
  ${Next}
  System::Free $4
!macroend

; End them, also if something starts them again right away. $0 is 0 if that worked.
!macro END_PROCESSES NAME
  ${For} $2 1 10
    !insertmacro OWN_PROCESSES "end" "${NAME}"
    ${If} $0 = 0
      ${ExitFor}
    ${EndIf}
    Sleep 250
  ${Next}
!macroend

; The programs cannot be replaced or removed while they run.
!macro CLOSE_LAUNCHER
  !insertmacro OWN_PROCESSES "count" "${PROGRAM}"
  ${If} $0 > 0
    ${If} $IsPassive != 1
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "$(isRunning)" /SD IDOK IDOK +2
      Abort
    ${EndIf}
    !insertmacro END_PROCESSES "${PROGRAM}"
    ${If} $0 > 0
      SetErrorLevel 2
      Abort "$(cannotClose)"
    ${EndIf}
  ${EndIf}
!macroend

; Stop running command-line / MCP server processes and remove leftover .oldN binaries.
!macro CLOSE_COMMAND_LINE
  !insertmacro END_PROCESSES "${COMMAND_LINE}"
  Delete "$INSTDIR\${PROGRAM}.old?"
  Delete "$INSTDIR\${COMMAND_LINE}.old?"
!macroend

; Another program that opens such files already keeps them. XCVoxel then only shows up under
; "Open with".
!macro ADD_FILE_TYPE EXTENSION CLASS DESCRIPTION
  WriteRegStr HKCU "${CLASSES}\${CLASS}" "" "${DESCRIPTION}"
  WriteRegStr HKCU "${CLASSES}\${CLASS}\DefaultIcon" "" '"$INSTDIR\${PROGRAM}",0'
  WriteRegStr HKCU "${CLASSES}\${CLASS}\shell\open\command" "" '${OPEN_COMMAND}'
  WriteRegStr HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "${CLASS}" ""
  ReadRegStr $0 HKCR ".${EXTENSION}" ""
  ${If} $0 == ""
    WriteRegStr HKCU "${CLASSES}\.${EXTENSION}" "" "${CLASS}"
  ${EndIf}
!macroend

!macro DELETE_IF_EMPTY KEY
  EnumRegKey $0 HKCU "${KEY}" 0
  ClearErrors
  EnumRegValue $1 HKCU "${KEY}" 0
  ${If} ${Errors}
  ${AndIf} $0 == ""
    DeleteRegKey HKCU "${KEY}"
  ${EndIf}
!macroend

!macro REMOVE_FILE_TYPE EXTENSION CLASS
  DeleteRegValue HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "${CLASS}"
  !insertmacro DELETE_IF_EMPTY "${CLASSES}\.${EXTENSION}\OpenWithProgids"
  ReadRegStr $0 HKCU "${CLASSES}\.${EXTENSION}" ""
  ${If} $0 == "${CLASS}"
    DeleteRegValue HKCU "${CLASSES}\.${EXTENSION}" ""
  ${EndIf}
  !insertmacro DELETE_IF_EMPTY "${CLASSES}\.${EXTENSION}"
  DeleteRegKey HKCU "${CLASSES}\${CLASS}"
!macroend

; Links that the user opens with XCVoxel go back to the program that had them before. The
; launcher registers them, see links.rs.
!macro GIVE_LINKS_BACK SCHEME
  StrCpy $2 "${CLASSES}\${SCHEME}\shell\open\command"
  ReadRegStr $0 HKCU $2 ""
  ${If} $0 == '${OPEN_COMMAND}'
    ReadRegStr $1 HKCU $2 "XCVoxel_backup"
    ${If} $1 == ""
      DeleteRegKey HKCU "${CLASSES}\${SCHEME}"
    ${Else}
      WriteRegStr HKCU $2 "" $1
      DeleteRegValue HKCU $2 "XCVoxel_backup"
    ${EndIf}
  ${EndIf}
!macroend

; Lets Windows show the new icons and programs right away.
!macro FILE_TYPES_CHANGED
  System::Call "shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)"
!macroend

; ---------------------------------------------------------------------------
; Installation
; ---------------------------------------------------------------------------

Function .onInit
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/P" $1
  ${IfNot} ${Errors}
    StrCpy $IsPassive 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $IsUpdate 1
  ${EndIf}

  ; Verified self-updates (including Nightly <-> Stable channel switches) pass /UPDATE.
  ${If} $IsUpdate != 1
    ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "DisplayVersion"
    ${If} $0 != ""
      nsis_tauri_utils::SemverCompare "${VERSION}" $0
      Pop $1
      ${If} $1 == -1
        ${If} $IsPassive == 1
          SetErrorLevel 3
          Quit
        ${EndIf}
        MessageBox MB_YESNO|MB_ICONEXCLAMATION "$(newerInstalled)" /SD IDNO IDYES +3
        SetErrorLevel 3
        Quit
      ${EndIf}
    ${EndIf}
  ${EndIf}
FunctionEnd

Section Install
  ${GetParameters} $3
  ClearErrors
  ${GetOptions} $3 "/UPDATE" $0
  ${IfNot} ${Errors}
    ; Give the launcher ten seconds to end by itself.
    ${For} $1 1 50
      !insertmacro OWN_PROCESSES "count" "${PROGRAM}"
      ${If} $0 = 0
        ${ExitFor}
      ${EndIf}
      Sleep 200
    ${Next}
  ${EndIf}
  !insertmacro CLOSE_LAUNCHER
  !insertmacro CLOSE_COMMAND_LINE

  ; If the command line was respawned immediately (e.g. by an MCP host), move it aside so the
  ; new binary can still be written and the launcher removes the old file on its next start.
  ClearErrors
  Delete "$INSTDIR\${COMMAND_LINE}"
  ${If} ${FileExists} "$INSTDIR\${COMMAND_LINE}"
    ${For} $1 0 9
      Delete "$INSTDIR\${COMMAND_LINE}.old$1"
      ClearErrors
      Rename "$INSTDIR\${COMMAND_LINE}" "$INSTDIR\${COMMAND_LINE}.old$1"
      ${IfNot} ${Errors}
        Delete "$INSTDIR\${COMMAND_LINE}.old$1"
        ${ExitFor}
      ${EndIf}
    ${Next}
  ${EndIf}

  ; All files are in one folder.
  SetOutPath $INSTDIR
  File "{{main_binary_path}}"
  {{#each binaries}}
  File /a "/oname={{this}}" "{{@key}}"
  {{/each}}
  {{#each resources}}
  File /a "/oname={{this}}" "{{@key}}"
  {{/each}}
  WriteUninstaller "$INSTDIR\uninstall.exe"

  {{#each file_associations as |association| ~}}
    {{#each association.extensions as |extension| ~}}
  !insertmacro ADD_FILE_TYPE "{{extension}}" "{{association.name}}" "{{association.description}}"
    {{/each}}
  {{/each}}
  {{#each deep_link_protocols as |scheme| ~}}
  WriteRegStr HKCU "${CLASSES}\\{{scheme}}" "" "URL:${NAME}"
  WriteRegStr HKCU "${CLASSES}\\{{scheme}}" "URL Protocol" ""
  WriteRegStr HKCU "${CLASSES}\\{{scheme}}\DefaultIcon" "" '"$INSTDIR\${PROGRAM}",0'
  WriteRegStr HKCU "${CLASSES}\\{{scheme}}\shell\open\command" "" '${OPEN_COMMAND}'
  {{/each}}
  !insertmacro FILE_TYPES_CHANGED

  WriteRegStr HKCU "${SETTINGS_KEY}" "" $INSTDIR
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${PROGRAM}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "{{manufacturer}}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "{{estimated_size}}"

  ClearErrors
  ${GetOptions} $3 "/NS" $0
  ${If} ${Errors}
    CreateShortcut "${START_MENU_ENTRY}" "$INSTDIR\${PROGRAM}"
    ApplicationID::Set "${START_MENU_ENTRY}" "{{identifier}}"
  ${EndIf}

  ${If} $IsPassive == 1
    SetAutoClose true
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ; The last page has a box for this.
  ${If} ${Silent}
  ${OrIf} $IsPassive == 1
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/R" $1
    ${IfNot} ${Errors}
      ${If} $IsUpdate == 1
        Exec '"$INSTDIR\${PROGRAM}" --updated'
      ${Else}
        Exec '"$INSTDIR\${PROGRAM}"'
      ${EndIf}
    ${EndIf}
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------------------
; Removal
; ---------------------------------------------------------------------------

; Only removes what was installed. Instances and settings are in another folder and stay.
Section Uninstall
  !insertmacro CLOSE_LAUNCHER

  ; Takes the launcher out of AI assistants and the folders terminals know.
  nsExec::Exec '"$INSTDIR\${COMMAND_LINE}" disconnect'
  Pop $0

  !insertmacro CLOSE_COMMAND_LINE

  Delete /REBOOTOK "$INSTDIR\${PROGRAM}"
  {{#each binaries}}
  Delete /REBOOTOK "$INSTDIR\\{{this}}"
  {{/each}}
  {{#each resources}}
  Delete /REBOOTOK "$INSTDIR\\{{this}}"
  {{/each}}
  Delete "$INSTDIR\uninstall.exe"
  RMDir /REBOOTOK "$INSTDIR"
  Delete "${START_MENU_ENTRY}"
  Delete "${DESKTOP_ENTRY}"
  ; Shortcuts to instances, which the launcher puts here.
  Delete "$SMPROGRAMS\${NAME}\*.lnk"
  RMDir "$SMPROGRAMS\${NAME}"

  {{#each file_associations as |association| ~}}
    {{#each association.extensions as |extension| ~}}
  !insertmacro REMOVE_FILE_TYPE "{{extension}}" "{{association.name}}"
    {{/each}}
  {{/each}}
  {{#each deep_link_protocols as |scheme| ~}}
  DeleteRegKey HKCU "${CLASSES}\\{{scheme}}"
  {{/each}}
  !insertmacro GIVE_LINKS_BACK "modrinth"
  !insertmacro GIVE_LINKS_BACK "curseforge"
  !insertmacro FILE_TYPES_CHANGED

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${SETTINGS_KEY}"
SectionEnd
