; Millivolt installer / uninstaller.
;
; Build with installer\build-installer.ps1 (it stages the files and passes VERSION, STAGE_DIR and
; OUT_FILE). Privileged steps live in Rust (`millivolt-hw-service.exe setup ...`) so the ACL and
; tuner logic is shared with the service and covered by its tests.
;
; Install:   quit app -> stop service -> copy files -> `setup storage` (protected DACL, stage the
;            bundled tuner) -> register service (automatic start, restart on failure) -> start it ->
;            optional components through the service (PresentMon on for fresh installs and for upgrades
;            where it is still installed, PawnIO off by default) ->
;            Start-menu shortcut. "Reset GPU to Stock" is a jump list task that millivolt.exe
;            registers itself at every start, not a second Start-menu entry.
; Uninstall: an "Uninstall options" page asks every question up front (remove PawnIO, delete
;            logs, delete per-user settings, delete benchmark results; all off by default, also
;            with /S) -> quit app -> stop
;            service -> `setup pre-uninstall` (reset GPU to stock, remove any upstream logon task) ->
;            delete service -> remove autostart value -> PawnIO removal if chosen -> remove
;            ProgramData (logs kept unless chosen) -> remove files and shortcuts -> per-user
;            settings and benchmark results if chosen (each kept unless ticked).

Unicode true
ManifestDPIAware true
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!ifndef VERSION
  !error "pass /DVERSION=x.y.z"
!endif
!ifndef STAGE_DIR
  !error "pass /DSTAGE_DIR=<staging folder>"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "Millivolt-Setup-${VERSION}.exe"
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
!include "Sections.nsh"
!include "nsDialogs.nsh"

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\Millivolt"
BrandingText "${APP_NAME} ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer"
VIAddVersionKey "LegalCopyright" "Millivolt contributors (MIT)"

!define MUI_ABORTWARNING
!define MUI_ICON "${NSISDIR}\Contrib\Graphics\Icons\modern-install.ico"
!define MUI_UNICON "${NSISDIR}\Contrib\Graphics\Icons\modern-uninstall.ico"
!define MUI_COMPONENTSPAGE_SMALLDESC ; the box below the list fits two lines (~50 characters each)
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start Millivolt"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchAsUser

!insertmacro MUI_PAGE_WELCOME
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
Var UnPawnIoUninstall   ; PawnIO's QuietUninstallString, empty when PawnIO is not installed
Var UnHasUserData       ; "1" when %LOCALAPPDATA%\Millivolt exists
Var UnRemovePawnIo
Var UnDeleteLogs
Var UnDeleteUserData
Var UnHasBenchData      ; "1" when %LOCALAPPDATA%\Millivolt\benchmarks exists
Var UnDeleteBench
Var UnChkBench
Var UnChkPawnIo
Var UnChkLogs
Var UnChkUserData

; ---------------------------------------------------------------------------
; Helpers
; ---------------------------------------------------------------------------

; Ask a running Millivolt to exit (it releases the overlay and PresentMon) and wait for it.
!macro QuitApp
  ${If} ${FileExists} "$INSTDIR\millivolt.exe"
    nsExec::ExecToLog '"$INSTDIR\millivolt.exe" --quit'
    Pop $0
  ${EndIf}
!macroend

; `net stop` waits for the service to stop (unlike `sc stop`). Exit 2 = not started.
!macro StopService
  nsExec::ExecToLog '"$SYSDIR\net.exe" stop ${SERVICE_NAME}'
  Pop $0
!macroend

; Start Millivolt as the signed-in user, never elevated: Explorer launches it for us.
Function LaunchAsUser
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\millivolt.exe"'
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Millivolt needs 64-bit Windows 10 22H2 or Windows 11."
    Abort
  ${EndIf}
  SetRegView 64
  Call SetComponentDefaults
FunctionEnd

Function un.onInit
  SetRegView 64
  StrCpy $UnRemovePawnIo "0"
  StrCpy $UnDeleteLogs "0"
  StrCpy $UnDeleteUserData "0"
  StrCpy $UnDeleteBench "0"
  ReadRegStr $UnPawnIoUninstall HKLM "${PAWNIO_UNINSTALL_KEY}" "QuietUninstallString"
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

; Ticks one checkbox from a "0"/"1" choice (keeps the choices when the user goes Back).
!macro UnRestoreCheck CHOICE CONTROL
  ${If} ${CHOICE} == "1"
    ${NSD_Check} ${CONTROL}
  ${EndIf}
!macroend

; Reads one checkbox into a "0"/"1" choice.
!macro UnReadCheck CONTROL CHOICE
  ${NSD_GetState} ${CONTROL} $0
  ${If} $0 == ${BST_CHECKED}
    StrCpy ${CHOICE} "1"
  ${Else}
    StrCpy ${CHOICE} "0"
  ${EndIf}
!macroend

Function un.OptionsShow
  !insertmacro MUI_HEADER_TEXT "Uninstall options" "Choose what else to remove along with Millivolt."
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}

  ${NSD_CreateLabel} 0 0 100% 28u "Millivolt will reset your graphics card to stock and remove its service, files and protected data. Anything below is kept unless you tick it."
  Pop $0

  StrCpy $1 34 ; next row, in dialog units
  ${If} $UnPawnIoUninstall != ""
    ${NSD_CreateCheckbox} 0 $1u 100% 12u "Remove the PawnIO driver"
    Pop $UnChkPawnIo
    !insertmacro UnRestoreCheck $UnRemovePawnIo $UnChkPawnIo
    IntOp $2 $1 + 13
    ${NSD_CreateLabel} 12u $2u -12u 12u "Other apps, for example LibreHardwareMonitor, may use it."
    Pop $0
    IntOp $1 $1 + 32
  ${EndIf}

  ${NSD_CreateCheckbox} 0 $1u 100% 12u "Delete Millivolt's logs"
  Pop $UnChkLogs
  !insertmacro UnRestoreCheck $UnDeleteLogs $UnChkLogs
  IntOp $2 $1 + 13
  ${NSD_CreateLabel} 12u $2u -12u 12u "$COMMONPROGRAMDATA\Millivolt\logs"
  Pop $0
  IntOp $1 $1 + 32

  ${If} $UnHasUserData == "1"
    ${NSD_CreateCheckbox} 0 $1u 100% 12u "Delete my settings, profiles and overlay layouts"
    Pop $UnChkUserData
    !insertmacro UnRestoreCheck $UnDeleteUserData $UnChkUserData
    IntOp $2 $1 + 13
    ${NSD_CreateLabel} 12u $2u -12u 12u "$LOCALAPPDATA\Millivolt"
    Pop $0
    IntOp $1 $1 + 32
  ${EndIf}

  ${If} $UnHasBenchData == "1"
    ${NSD_CreateCheckbox} 0 $1u 100% 12u "Delete my benchmark results"
    Pop $UnChkBench
    !insertmacro UnRestoreCheck $UnDeleteBench $UnChkBench
    IntOp $2 $1 + 13
    ${NSD_CreateLabel} 12u $2u -12u 12u "$LOCALAPPDATA\Millivolt\benchmarks"
    Pop $0
  ${EndIf}

  nsDialogs::Show
FunctionEnd

Function un.OptionsLeave
  ${If} $UnPawnIoUninstall != ""
    !insertmacro UnReadCheck $UnChkPawnIo $UnRemovePawnIo
  ${EndIf}
  !insertmacro UnReadCheck $UnChkLogs $UnDeleteLogs
  ${If} $UnHasUserData == "1"
    !insertmacro UnReadCheck $UnChkUserData $UnDeleteUserData
  ${EndIf}
  ${If} $UnHasBenchData == "1"
    !insertmacro UnReadCheck $UnChkBench $UnDeleteBench
  ${EndIf}
FunctionEnd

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

  DetailPrint "Preparing protected storage in $COMMONPROGRAMDATA\Millivolt..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-hw-service.exe" setup storage'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "Millivolt could not prepare its protected storage (code $0). Setup cannot continue."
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
    MessageBox MB_ICONSTOP "Registering ${SERVICE_DISPLAY} failed (code $0)."
    Abort
  ${EndIf}
  nsExec::ExecToLog '"$SYSDIR\sc.exe" description ${SERVICE_NAME} "Millivolt GPU tuning, persistence, Safe Mode and vetted component updates."'
  Pop $0
  nsExec::ExecToLog '"$SYSDIR\sc.exe" failure ${SERVICE_NAME} reset= 86400 actions= restart/5000/restart/15000/none/0'
  Pop $0
  nsExec::ExecToLog '"$SYSDIR\net.exe" start ${SERVICE_NAME}'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "${SERVICE_DISPLAY} did not start (code $0). See $COMMONPROGRAMDATA\Millivolt\logs."
  ${EndIf}

  DetailPrint "Creating the Start-menu shortcut..."
  CreateShortCut "$SMPROGRAMS\Millivolt.lnk" "$INSTDIR\millivolt.exe"
  ; Builds before 2026-12-10 also created a separate reset shortcut; it is now a jump list task.
  Delete "$SMPROGRAMS\Millivolt — Reset GPU to Stock.lnk"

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
SectionEnd

Section "PresentMon Service (FPS and frame times)" SecPresentMon
  DetailPrint "Installing the vetted PresentMon Service (download ~170 MB)..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components install presentmon-service --wait'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "PresentMon could not be installed right now (code $0). You can install it later from Millivolt > Updates."
  ${EndIf}
SectionEnd

Section /o "PawnIO CPU sensors (optional signed driver)" SecPawnIo
  DetailPrint "Installing the vetted PawnIO driver..."
  nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components install pawnio-driver --wait'
  Pop $0
  ${If} $0 == 0
    DetailPrint "Installing the vetted PawnIO modules..."
    nsExec::ExecToLog '"$INSTDIR\millivolt-cli.exe" components install pawnio-modules --wait'
    Pop $0
  ${EndIf}
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "PawnIO could not be installed right now (code $0). You can install it later from Millivolt > Updates."
  ${EndIf}
SectionEnd

; An upgrade keeps the user's choice: PresentMon is preselected on a fresh install, but on an
; upgrade only when it is still installed, so a PresentMon removed on the Updates page doesn't come
; back with the next Millivolt update. (Defined after the sections so their IDs exist.)
Function SetComponentDefaults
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
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPresentMon} "Intel's service behind FPS, frame times and the frame graph. Downloaded and checked first."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPawnIo} "Signed driver for CPU temperature and power. Some anti-cheats are wary of third-party drivers."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller
; ---------------------------------------------------------------------------

Section "Uninstall"
  SetShellVarContext all

  DetailPrint "Closing Millivolt..."
  !insertmacro QuitApp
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

  ; PawnIO may be used by other tools, so removing it is opt-in (options page, default: keep).
  ${If} $UnRemovePawnIo == "1"
  ${AndIf} $UnPawnIoUninstall != ""
    DetailPrint "Removing PawnIO..."
    nsExec::ExecToLog '$UnPawnIoUninstall'
    Pop $0
  ${EndIf}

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
  Delete "$INSTDIR\millivolt.exe"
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
