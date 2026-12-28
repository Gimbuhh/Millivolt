; Millivolt installer / uninstaller.
;
; Build with installer\build-installer.ps1 (it stages the files and passes VERSION, STAGE_DIR and
; OUT_FILE). Privileged steps live in Rust (`millivolt-hw-service.exe setup ...`) so the ACL and
; tuner logic is shared with the service and covered by its tests.
;
; Install:   quit app -> stop service -> copy files -> `setup storage` (protected DACL, stage the
;            bundled tuner) -> register service (automatic start, restart on failure) -> start it ->
;            optional components through the service (PresentMon on for fresh installs and for upgrades
;            where it is still installed, PawnIO off by default, matching versions skipped) ->
;            Start-menu shortcut. "Reset GPU to Stock" is a jump list task that millivolt.exe
;            registers itself at every start, not a second Start-menu entry.
; Uninstall: close the app, remove selected shared components through the running service,
; stop the service, reset to stock and remove Millivolt. Optional removals and data deletion
; default to off, including silent uninstall.

Unicode true
ManifestDPIAware true
RequestExecutionLevel admin
SetCompressor /SOLID lzma
AllowSkipFiles off

!ifndef VERSION
  !error "pass /DVERSION=x.y.z"
!endif
!ifndef STAGE_DIR
  !error "pass /DSTAGE_DIR=<staging folder>"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "Millivolt-Setup-v${VERSION}.exe"
!endif

!define APP_NAME "Millivolt"
!define SERVICE_NAME "MillivoltHwService"
!define SERVICE_DISPLAY "Millivolt Hardware Service"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Millivolt"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define PAWNIO_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "Sections.nsh"
!include "nsDialogs.nsh"

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\Millivolt"
BrandingText "${APP_NAME} v${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer"
VIAddVersionKey "LegalCopyright" "Millivolt contributors (MIT)"

!define MUI_ABORTWARNING
!define MUI_ICON "..\apps\desktop\icons\icon.ico"
!define MUI_UNICON "${MUI_ICON}"
!define MUI_COMPONENTSPAGE_SMALLDESC ; the box below the list fits two lines (~50 characters each)
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start Millivolt"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchAsUser

!insertmacro MUI_PAGE_WELCOME
SpaceTexts "Estimated space: "
!define MUI_COMPONENTSPAGE_TEXT_TOP "Installs to $INSTDIR (an admin-protected folder is required for the hardware service). Choose what to install below."
!insertmacro MUI_PAGE_COMPONENTS
; No directory page: the SYSTEM service runs from $INSTDIR, so it must stay in Program Files where
; only administrators can write (a user-writable folder would let users replace the service).
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; All uninstall questions are asked on this page, before anything is removed.
UninstPage custom un.OptionsShow un.OptionsLeave
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; Uninstall choices ("1" = do it). Defaults keep everything, which is also what /S does.
Var UnHasPawnIo
Var UnHasPresentMon
Var UnHasUserData
Var UnHasBenchData
Var UnRemovePresentMon
Var UnRemovePawnIo
Var UnDeleteLogs
Var UnDeleteUserData
Var UnDeleteBench
Var UnChkAll
Var UnChkPresentMon
Var UnChkPawnIo
Var UnChkLogs
Var UnChkUserData
Var UnChkBench

; ---------------------------------------------------------------------------
; Helpers
; ---------------------------------------------------------------------------

; Ask a running Millivolt to exit (it releases the overlay and PresentMon) and wait for it.
!macro QuitApp
  ${If} ${FileExists} "$INSTDIR\millivolt.exe"
    ${Do}
      nsExec::ExecToLog '"$INSTDIR\millivolt.exe" --quit'
      Pop $0
      ${If} $0 == 0
        ${ExitDo}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Millivolt could not be closed automatically (code $0). Close Millivolt and choose Retry, or Cancel to abort." /SD IDCANCEL IDRETRY +3
      SetErrorLevel 1
      Abort
    ${Loop}
  ${EndIf}
!macroend

; `net stop` waits for the service to stop (unlike `sc stop`). Exit 2 = not started.
!macro StopService
  nsExec::ExecToLog '"$SYSDIR\sc.exe" query ${SERVICE_NAME}'
  Pop $0
  ${If} $0 == 0
    ${Do}
      nsExec::ExecToLog '"$SYSDIR\net.exe" stop ${SERVICE_NAME}'
      Pop $0
      ${If} $0 == 0
      ${OrIf} $0 == 2
        ${ExitDo}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${SERVICE_DISPLAY} could not be stopped (code $0). Choose Retry, or Cancel to abort." /SD IDCANCEL IDRETRY +3
      SetErrorLevel 1
      Abort
    ${Loop}
  ${EndIf}
!macroend

; Start Millivolt as the signed-in user, never elevated: Explorer launches it for us.
Function LaunchAsUser
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\millivolt.exe"'
FunctionEnd

Function .onInit
  ${IfNot} ${IsNativeAMD64}
  ${OrIfNot} ${AtLeastBuild} 19045
    MessageBox MB_ICONSTOP "Millivolt needs 64-bit Windows 10 22H2 or Windows 11 (x64)." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; Keep the SYSTEM service in an admin-protected Program Files folder even if /D= was passed.
  StrCpy $INSTDIR "$PROGRAMFILES64\Millivolt"
  SetRegView 64
  Call SetComponentDefaults
FunctionEnd

Function un.onInit
  SetRegView 64
  StrCpy $UnRemovePawnIo "0"
  StrCpy $UnDeleteLogs "0"
  StrCpy $UnDeleteUserData "0"
  StrCpy $UnDeleteBench "0"
  StrCpy $UnRemovePresentMon "0"
  StrCpy $UnHasPawnIo "0"
  ReadRegStr $0 HKLM "${PAWNIO_UNINSTALL_KEY}" "DisplayVersion"
  ${If} $0 != ""
    StrCpy $UnHasPawnIo "1"
  ${EndIf}

  ; Match the service's 64-bit uninstall-entry probe. Only the service uses the MSI code.
  StrCpy $UnHasPresentMon "0"
  StrCpy $0 0
  ${DoWhile} $0 < 4096
    EnumRegKey $1 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall" $0
    ${If} $1 == ""
      ${ExitDo}
    ${EndIf}
    ReadRegStr $2 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$1" "DisplayName"
    ${If} $2 == "Intel(R) PresentMon"
      StrCpy $UnHasPresentMon "1"
      ${ExitDo}
    ${EndIf}
    IntOp $0 $0 + 1
  ${Loop}
  SetShellVarContext current
  StrCpy $UnHasUserData "0"
  ${If} ${FileExists} "$LOCALAPPDATA\Millivolt\*.*"
    StrCpy $UnHasUserData "1"
  ${EndIf}
  StrCpy $UnHasBenchData "0"
  ${If} ${FileExists} "$LOCALAPPDATA\Millivolt\benchmarks\*.*"
    StrCpy $UnHasBenchData "1"
  ${EndIf}
FunctionEnd

; One list keeps the controls, Back navigation and Select all in sync. Unavailable
; choices remain disabled so the layout is stable across machines.
!macro UnChoices APPLY
  !insertmacro ${APPLY} $UnChkPresentMon $UnRemovePresentMon $UnHasPresentMon 44u "Intel PresentMon (FPS and frame times)"
  !insertmacro ${APPLY} $UnChkPawnIo $UnRemovePawnIo $UnHasPawnIo 59u "PawnIO driver (CPU temperature and power)"
  !insertmacro ${APPLY} $UnChkUserData $UnDeleteUserData $UnHasUserData 91u "My settings, profiles and overlay layouts"
  !insertmacro ${APPLY} $UnChkBench $UnDeleteBench $UnHasBenchData 106u "My benchmark, stress and Auto-tune results"
  !insertmacro ${APPLY} $UnChkLogs $UnDeleteLogs 1 121u "Desktop and service logs"
!macroend

!macro UnCreateChoice CONTROL CHOICE AVAILABLE Y LABEL
  ${NSD_CreateCheckbox} 9u ${Y} 94% 12u "${LABEL}"
  Pop ${CONTROL}
  ${If} ${AVAILABLE} == 1
    ${NSD_SetState} ${CONTROL} ${CHOICE}
    ${NSD_OnClick} ${CONTROL} un.ChoiceChanged
  ${Else}
    EnableWindow ${CONTROL} 0
  ${EndIf}
!macroend

!macro UnSetChoice CONTROL CHOICE AVAILABLE Y LABEL
  ${If} ${AVAILABLE} == 1
    ${NSD_SetState} ${CONTROL} $1
  ${EndIf}
!macroend

!macro UnReadChoice CONTROL CHOICE AVAILABLE Y LABEL
  ${NSD_GetState} ${CONTROL} ${CHOICE}
  ${If} ${AVAILABLE} == 1
  ${AndIf} ${CHOICE} != ${BST_CHECKED}
    StrCpy $1 0
  ${EndIf}
!macroend

Function un.ReadChoices
  StrCpy $1 1
  !insertmacro UnChoices UnReadChoice
  ${NSD_SetState} $UnChkAll $1
FunctionEnd

Function un.ChoiceChanged
  Pop $0
  Call un.ReadChoices
FunctionEnd

Function un.ToggleAll
  Pop $0
  ${NSD_GetState} $UnChkAll $1
  !insertmacro UnChoices UnSetChoice
  Call un.ReadChoices
FunctionEnd

Function un.OptionsShow
  !insertmacro MUI_HEADER_TEXT "Uninstall options" "Millivolt resets the GPU to stock and removes its app, service and protected data."
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}

  ${If} ${FileExists} "$APPDATA\Elgato\StreamDeck\Plugins\io.github.gimbuhh.millivolt.sdPlugin\manifest.json"
    ${NSD_CreateLabel} 0 0 100% 11u "Remove the Millivolt plugin separately in Stream Deck > Preferences > Plugins."
  ${Else}
    ${NSD_CreateLabel} 0 0 100% 11u "Choose what else to remove. Unchecked items stay on this PC."
  ${EndIf}
  Pop $0
  ${NSD_CreateCheckbox} 0 14u 100% 12u "Select all"
  Pop $UnChkAll
  ${NSD_OnClick} $UnChkAll un.ToggleAll
  ${NSD_CreateGroupBox} 0 30u 100% 47u "Shared components — other apps may need these"
  Pop $0
  ${NSD_CreateGroupBox} 0 78u 100% 60u "Millivolt data"
  Pop $0
  !insertmacro UnChoices UnCreateChoice
  Call un.ReadChoices
  nsDialogs::Show
FunctionEnd

Function un.OptionsLeave
  Call un.ReadChoices
FunctionEnd

; Keep the service and its protected installer cache available until both requests finish.
; No registry command or user-supplied path is executed.
!macro UnRemoveShared CHOICE ID NAME
  ${If} ${CHOICE} == "1"
    DetailPrint "Removing ${NAME}..."
    nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components remove ${ID} --wait'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_ICONEXCLAMATION|MB_OK "Millivolt could not confirm removal of ${NAME}. If it is still installed, remove it in Windows Settings > Apps." /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend

; ---------------------------------------------------------------------------
; Sections
; ---------------------------------------------------------------------------

Section "Millivolt (required)" SecCore
  SectionIn RO
  SetShellVarContext all

  DetailPrint "Closing Millivolt if it is running..."
  !insertmacro QuitApp
  DetailPrint "Stopping ${SERVICE_DISPLAY} if it is installed..."
  !insertmacro StopService

  SetOutPath "$INSTDIR"
  File "${STAGE_DIR}\millivolt.exe"
  File "${STAGE_DIR}\io.github.gimbuhh.millivolt.streamDeckPlugin"
  File "${STAGE_DIR}\Millivolt-MK2.streamDeckPlugin"
  File "${STAGE_DIR}\Millivolt.streamDeckProfile"
  File "${STAGE_DIR}\millivolt-hw-service.exe"
  File "${STAGE_DIR}\millivolt-overlay.exe"
  File "${STAGE_DIR}\millivolt-bench.exe"
  File "${STAGE_DIR}\millivolt-cli.exe"
  ; Pinned fallback tuner; `setup storage` copies it into protected storage after a hash check.
  File "${STAGE_DIR}\simple-nvidia-undervolt.exe"
  ; Signed vetted-components list (verified by the service against its compiled-in key).
  File "${STAGE_DIR}\components-manifest.json"
  File "${STAGE_DIR}\components-manifest.json.minisig"
  File "${STAGE_DIR}\THIRD_PARTY_NOTICES.md"

  ; Write the uninstaller and its uninstall entry immediately after copying files so a failure
  ; in a later step never leaves a fresh install without an uninstaller (OPS-3).
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "Millivolt"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\millivolt.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1

  DetailPrint "Preparing protected storage in $COMMONPROGRAMDATA\Millivolt..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-hw-service.exe" setup storage'
  Pop $0
  ${If} $0 != 0
    nsExec::ExecToLog '"$SYSDIR\sc.exe" query ${SERVICE_NAME}'
    Pop $1
    ${If} $1 == 0
      nsExec::ExecToLog '"$SYSDIR\net.exe" start ${SERVICE_NAME}'
      Pop $1
    ${EndIf}
    MessageBox MB_ICONSTOP "Millivolt could not prepare its protected storage (code $0). Setup cannot continue. If an earlier service was installed, restarting Windows will bring it back." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}

  DetailPrint "Registering ${SERVICE_DISPLAY}..."
  nsExec::ExecToLog '"$SYSDIR\sc.exe" query ${SERVICE_NAME}'
  Pop $0
  ${If} $0 == 0
    nsExec::ExecToLog '"$SYSDIR\sc.exe" config ${SERVICE_NAME} binPath= "\"$INSTDIR\millivolt-hw-service.exe\"" start= auto obj= LocalSystem DisplayName= "${SERVICE_DISPLAY}"'
  ${Else}
    nsExec::ExecToLog '"$SYSDIR\sc.exe" create ${SERVICE_NAME} binPath= "\"$INSTDIR\millivolt-hw-service.exe\"" start= auto obj= LocalSystem DisplayName= "${SERVICE_DISPLAY}"'
  ${EndIf}
  Pop $0
  ${If} $0 != 0
    nsExec::ExecToLog '"$SYSDIR\sc.exe" query ${SERVICE_NAME}'
    Pop $1
    ${If} $1 == 0
      nsExec::ExecToLog '"$SYSDIR\net.exe" start ${SERVICE_NAME}'
      Pop $1
    ${EndIf}
    MessageBox MB_ICONSTOP "Registering ${SERVICE_DISPLAY} failed (code $0). If an earlier service was installed, restarting Windows will bring it back." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  nsExec::ExecToLog '"$SYSDIR\sc.exe" description ${SERVICE_NAME} "Millivolt GPU tuning, persistence, Safe Mode and vetted component updates."'
  Pop $0
  nsExec::ExecToLog '"$SYSDIR\sc.exe" failure ${SERVICE_NAME} reset= 86400 actions= restart/5000/restart/15000/none/0'
  Pop $0
  nsExec::ExecToLog '"$SYSDIR\net.exe" start ${SERVICE_NAME}'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "${SERVICE_DISPLAY} did not start (code $0). See $COMMONPROGRAMDATA\Millivolt\logs." /SD IDOK
  ${EndIf}

  ; A component may have been installed while the wizard was open.
  Call SkipInstalledComponents
  DetailPrint "Creating the Start-menu shortcut..."
  CreateShortCut "$SMPROGRAMS\Millivolt.lnk" "$INSTDIR\millivolt.exe"
  ; Builds before 2026-12-10 also created a separate reset shortcut; it is now a jump list task.
  Delete "$SMPROGRAMS\Millivolt — Reset GPU to Stock.lnk"
SectionEnd

Section "PresentMon Service (${PRESENTMON_MB} MB download)" SecPresentMon
  AddSize ${PRESENTMON_KB}
  DetailPrint "Installing the vetted PresentMon Service (download ${PRESENTMON_MB} MB)..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components install presentmon-service --wait'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "PresentMon could not be installed right now (code $0). You can install it later from Millivolt > Updates." /SD IDOK
  ${EndIf}
SectionEnd

Section /o "PawnIO CPU sensors (${PAWNIO_MB} MB download)" SecPawnIo
  AddSize ${PAWNIO_KB}
  DetailPrint "Installing the vetted PawnIO CPU sensors..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components install-cpu-sensors --wait'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "PawnIO could not be installed right now (code $0). You can install it later from Millivolt > Updates." /SD IDOK
  ${EndIf}
SectionEnd

!macro MarkInstalled SECTION NAME VERSION
  ; Clear selection even for silent installs. A read-only row cannot be selected again.
  SectionSetFlags ${SECTION} ${SF_RO}
  SectionSetText ${SECTION} "${NAME} (${VERSION} already installed)"
  SectionSetSize ${SECTION} 0
!macroend

Function SkipInstalledComponents
  ReadRegStr $0 HKLM "${PAWNIO_UNINSTALL_KEY}" "DisplayVersion"
  ${If} $0 == "${PAWN_IO_DRIVER_VERSION}"
  ${OrIf} $0 == "${PAWN_IO_DRIVER_VERSION}.0"
    !insertmacro MarkInstalled ${SecPawnIo} "PawnIO driver" "${PAWN_IO_DRIVER_VERSION}"
  ${EndIf}

  ; PresentMon's MSI uninstall key varies by release.
  StrCpy $0 0
  ${DoWhile} $0 < 4096
    EnumRegKey $1 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall" $0
    ${If} $1 == ""
      ${ExitDo}
    ${EndIf}
    ReadRegStr $2 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$1" "DisplayName"
    ${If} $2 == "Intel(R) PresentMon"
      ReadRegStr $2 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$1" "DisplayVersion"
      ${If} $2 == "${PRESENT_MON_SERVICE_VERSION}"
      ${OrIf} $2 == "${PRESENT_MON_SERVICE_VERSION}.0"
        !insertmacro MarkInstalled ${SecPresentMon} "PresentMon Service" "${PRESENT_MON_SERVICE_VERSION}"
        ${ExitDo}
      ${EndIf}
    ${EndIf}
    IntOp $0 $0 + 1
  ${Loop}
FunctionEnd

; An upgrade keeps the user's choice: PresentMon is preselected on a fresh install, but on an
; upgrade only when it is still installed, so a PresentMon removed on the Updates page doesn't come
; back with the next Millivolt update. (Defined after the sections so their IDs exist.)
Function SetComponentDefaults
  Call SkipInstalledComponents
  ReadRegStr $0 HKLM "${UNINSTALL_KEY}" "DisplayVersion"
  ${If} $0 != ""
    ReadRegStr $1 HKLM "SYSTEM\CurrentControlSet\Services\PresentMonSharedService" "ImagePath"
    ${If} $1 == ""
      !insertmacro UnselectSection ${SecPresentMon}
    ${EndIf}
  ${EndIf}
FunctionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "The app, the hardware service, the overlay and the command-line tool."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPresentMon} "Intel's service shows FPS, frame times and the frame graph."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPawnIo} "Optional driver for CPU temperature and power. Some games block it; skip if unsure."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller
; ---------------------------------------------------------------------------

Section "Uninstall"
  SetShellVarContext all

  DetailPrint "Closing Millivolt..."
  !insertmacro QuitApp
  !insertmacro UnRemoveShared $UnRemovePresentMon presentmon-service "Intel PresentMon"
  !insertmacro UnRemoveShared $UnRemovePawnIo pawnio-driver "PawnIO"
  DetailPrint "Stopping ${SERVICE_DISPLAY}..."
  !insertmacro StopService

  DetailPrint "Resetting the graphics card to stock..."
  ${If} ${FileExists} "$INSTDIR\millivolt-hw-service.exe"
    nsExec::ExecToLog '"$INSTDIR\millivolt-hw-service.exe" setup pre-uninstall'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_ICONEXCLAMATION|MB_OK "Millivolt could not confirm that your graphics card is back at stock. Restart Windows to be sure." /SD IDOK
    ${EndIf}
  ${EndIf}

  DetailPrint "Removing ${SERVICE_DISPLAY}..."
  nsExec::ExecToLog '"$SYSDIR\sc.exe" delete ${SERVICE_NAME}'
  Pop $0

  ; "Start Millivolt with Windows" lives in the signed-in user's HKCU Run key.
  DeleteRegValue HKCU "${RUN_KEY}" "Millivolt"

  ${If} ${FileExists} "$INSTDIR\millivolt-hw-service.exe"
    ${If} $UnDeleteLogs != "1"
      nsExec::ExecToLog '"$INSTDIR\millivolt-hw-service.exe" setup remove-data --keep-logs'
    ${Else}
      nsExec::ExecToLog '"$INSTDIR\millivolt-hw-service.exe" setup remove-data'
    ${EndIf}
    Pop $0
  ${EndIf}

  Delete "$SMPROGRAMS\Millivolt.lnk"
  Delete "$SMPROGRAMS\Millivolt — Reset GPU to Stock.lnk" ; left by builds before 2026-12-10
  ${If} ${FileExists} "$INSTDIR\millivolt.exe"
    nsExec::ExecToLog '"$INSTDIR\millivolt.exe" --clear-jump-list'
    Pop $0
  ${EndIf}
  Delete "$INSTDIR\millivolt.exe"
  Delete "$INSTDIR\io.github.gimbuhh.millivolt.streamDeckPlugin"
  Delete "$INSTDIR\Millivolt-MK2.streamDeckPlugin"
  Delete "$INSTDIR\Millivolt.streamDeckProfile"
  Delete "$INSTDIR\millivolt-hw-service.exe"
  Delete "$INSTDIR\millivolt-overlay.exe"
  Delete "$INSTDIR\millivolt-bench.exe"
  Delete "$INSTDIR\millivolt-cli.exe"
  Delete "$INSTDIR\simple-nvidia-undervolt.exe"
  Delete "$INSTDIR\components-manifest.json"
  Delete "$INSTDIR\components-manifest.json.minisig"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  ; The service's volatile "started this boot" marker lives under this key.
  DeleteRegKey HKLM "Software\Millivolt"

  ; Per-user settings and benchmark results are kept unless chosen on the options page
  ; (default: keep both). Deleting settings leaves `benchmarks\` alone, and the other way round.
  SetShellVarContext current
  ${If} $UnDeleteLogs == "1"
    RMDir /r "$LOCALAPPDATA\Millivolt\logs"
  ${EndIf}
  ${If} $UnDeleteBench == "1"
    DetailPrint "Deleting your benchmark results..."
    RMDir /r "$LOCALAPPDATA\Millivolt\benchmarks"
  ${EndIf}
  ${If} $UnDeleteUserData == "1"
    DetailPrint "Deleting your Millivolt settings..."
    FindFirst $0 $1 "$LOCALAPPDATA\Millivolt\*.*"
    ${DoWhile} $1 != ""
      ${If} $1 != "."
      ${AndIf} $1 != ".."
      ${AndIf} $1 != "benchmarks"
      ${AndIf} $1 != "logs"
        ${If} ${FileExists} "$LOCALAPPDATA\Millivolt\$1\*.*"
          RMDir /r "$LOCALAPPDATA\Millivolt\$1"
        ${Else}
          Delete "$LOCALAPPDATA\Millivolt\$1"
        ${EndIf}
      ${EndIf}
      FindNext $0 $1
    ${Loop}
    FindClose $0
  ${EndIf}
  ; Removed only when nothing is left in it.
  RMDir "$LOCALAPPDATA\Millivolt"
SectionEnd
