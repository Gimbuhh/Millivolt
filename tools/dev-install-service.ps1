#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Developer installation script for Millivolt Milestone 1 (real installer is Milestone 5).
    Creates %ProgramData%\Millivolt with protected DACLs (AGENTS.md §4.C), stages the pinned
    simple-nvidia-undervolt v1.0.10 binary with SHA-256 verification (H6), and registers/starts
    MillivoltHwService as LocalSystem.
#>
[CmdletBinding()]
param(
    [string]$ServiceExe = "",
    [string]$TunerExe = "",
    [string]$PawnIoModulesDir = "",
    [string]$StorageRoot = "",
    [switch]$ForceRetargetedSession
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$ScriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
if (-not $ServiceExe) { $ServiceExe = Join-Path $ScriptDir "..\target\release\millivolt-hw-service.exe" }
if (-not $TunerExe) { $TunerExe = Join-Path $ScriptDir "..\spikes\s1-tuner\downloads\simple-nvidia-undervolt.exe" }
if (-not $StorageRoot) { $StorageRoot = Join-Path $env:ProgramData "Millivolt" }

$ServiceName = "MillivoltHwService"
$ServiceDisplayName = "Millivolt Hardware Service"
$PinnedVersion = "1.0.10"
$PinnedSha256 = "9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40"

$ServiceExe = (Resolve-Path $ServiceExe).Path
$TunerExe = (Resolve-Path $TunerExe).Path

Write-Host "[1/5] Verifying pinned simple-nvidia-undervolt v$PinnedVersion SHA-256 (H6)..."
$actualHash = (Get-FileHash -Path $TunerExe -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualHash -ne $PinnedSha256) {
    throw "SHA-256 mismatch for '$TunerExe'! Expected $PinnedSha256, got $actualHash."
}
Write-Host "      Verified SHA-256: $actualHash"

Write-Host "[2/5] Stopping existing $ServiceName if present..."
$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    if ($existing.Status -ne "Stopped") {
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
    }
    & sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 1
}

Write-Host "[3/5] Creating protected storage layout under $StorageRoot..."
$binDir = Join-Path $StorageRoot "bin"
$tunerDir = Join-Path $StorageRoot "tuner\$PinnedVersion"
$pawnIoDir = Join-Path $StorageRoot "pawnio-modules"
$stateDir = Join-Path $StorageRoot "state"
$logsDir = Join-Path $StorageRoot "logs"
New-Item -ItemType Directory -Force -Path $StorageRoot, $binDir, $tunerDir, $pawnIoDir, $stateDir, $logsDir | Out-Null

$stagedService = Join-Path $binDir "millivolt-hw-service.exe"
$stagedTuner = Join-Path $tunerDir "simple-nvidia-undervolt.exe"
Copy-Item -Force $ServiceExe $stagedService
Copy-Item -Force $TunerExe $stagedTuner

# Optional M2 PawnIO signed module staging with pinned SHA-256 verification (H6).
$PinnedPawnIoModules = @{
    "AMDFamily17.bin" = "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91"
    "IntelMSR.bin"    = "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12"
}
if ($PawnIoModulesDir) {
    $resolvedModDir = (Resolve-Path $PawnIoModulesDir).Path
    foreach ($modName in $PinnedPawnIoModules.Keys) {
        $src = Join-Path $resolvedModDir $modName
        if (Test-Path $src) {
            $h = (Get-FileHash -Path $src -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($h -ne $PinnedPawnIoModules[$modName]) {
                throw "SHA-256 mismatch for PawnIO module '$src'! Expected $($PinnedPawnIoModules[$modName]), got $h."
            }
            Copy-Item -Force $src (Join-Path $pawnIoDir $modName)
            Write-Host "      Staged vetted PawnIO module: $modName ($h)"
        }
    }
}

Write-Host "[4/5] Applying protected DACL (inheritance disabled, SYSTEM/Admins F, Users RX)..."
# Set owner to Builtin Administrators and disable inheritance across the entire tree (§4.C).
& icacls.exe $StorageRoot /setowner "*S-1-5-32-544" /t /q | Out-Null
if ($LASTEXITCODE -ne 0) { throw "icacls /setowner failed (exit $LASTEXITCODE)" }

& icacls.exe $StorageRoot /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX" /t /q | Out-Null
if ($LASTEXITCODE -ne 0) { throw "icacls protected DACL setup failed (exit $LASTEXITCODE)" }

# Ensure every child inside StorageRoot also has SE_DACL_PROTECTED explicitly set (no weak inherited ACEs).
Get-ChildItem -Path $StorageRoot -Recurse | ForEach-Object {
    if ($_.PSIsContainer) {
        & icacls.exe $_.FullName /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX" /q | Out-Null
    } else {
        & icacls.exe $_.FullName /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F" "*S-1-5-32-545:RX" /q | Out-Null
    }
}

Write-Host "[5/5] Registering and starting $ServiceName (LocalSystem, delayed-auto)..."
$binPath = "`"$stagedService`" --storage-root `"$StorageRoot`""
if ($ForceRetargetedSession) {
    $binPath += " --force-retargeted-session"
}

& sc.exe create $ServiceName binPath= $binPath start= delayed-auto obj= LocalSystem DisplayName= $ServiceDisplayName | Out-Null
if ($LASTEXITCODE -ne 0) { throw "sc.exe create failed (exit $LASTEXITCODE)" }

& sc.exe description $ServiceName "Millivolt GPU tuning, persistence, and Safe Mode hardware service." | Out-Null
& sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/15000/none/0 | Out-Null

Start-Service -Name $ServiceName
Start-Sleep -Seconds 2
$svc = Get-Service -Name $ServiceName
Write-Host "Service status: $($svc.Status)"
if ($svc.Status -ne "Running") {
    throw "$ServiceName did not reach Running state. Inspect $logsDir\hw-service.log.*"
}
Write-Host "Done! Run millivolt-cli (as a normal, non-elevated user) to interact with $ServiceName."
