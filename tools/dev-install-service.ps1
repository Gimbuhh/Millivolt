#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Developer installation of the service only (the full installer is installer\build-installer.ps1).
    Creates %ProgramData%\Millivolt with protected DACLs, stages the pinned
    simple-nvidia-undervolt v1.0.10 binary with SHA-256 verification, and registers/starts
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
if (-not $StorageRoot) { $StorageRoot = Join-Path $env:ProgramData "Millivolt" }

$ServiceName = "MillivoltHwService"
$ServiceDisplayName = "Millivolt Hardware Service"
$PinnedVersion = "1.0.10"
$PinnedSha256 = "9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40"

$ServiceExe = (Resolve-Path $ServiceExe).Path
if (-not $TunerExe) {
    # Same cache as installer\build-installer.ps1; downloaded once, SHA-256 checked below.
    $cacheDir = Join-Path $ScriptDir "..\target\installer\cache"
    New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null
    $TunerExe = Join-Path $cacheDir "simple-nvidia-undervolt-$PinnedVersion.exe"
    if (-not (Test-Path $TunerExe)) {
        Write-Host "Downloading pinned simple-nvidia-undervolt v$PinnedVersion..."
        Invoke-WebRequest -Uri "https://github.com/vuplea/simple-nvidia-undervolt/releases/download/v$PinnedVersion/simple-nvidia-undervolt.exe" -OutFile $TunerExe
    }
}
$TunerExe = (Resolve-Path $TunerExe).Path

Write-Host "[1/5] Verifying pinned simple-nvidia-undervolt v$PinnedVersion SHA-256..."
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

Write-Host "[3/5] Staging the service, bundled tuner and signed manifest under $StorageRoot\bin..."
$binDir = Join-Path $StorageRoot "bin"
$pawnIoDir = Join-Path $StorageRoot "pawnio-modules"
$logsDir = Join-Path $StorageRoot "logs"
New-Item -ItemType Directory -Force -Path $StorageRoot, $binDir, $pawnIoDir | Out-Null

$stagedService = Join-Path $binDir "millivolt-hw-service.exe"
Copy-Item -Force $ServiceExe $stagedService
# `setup storage` copies this into tuner\$PinnedVersion\ after its own hash check.
Copy-Item -Force $TunerExe (Join-Path $binDir "simple-nvidia-undervolt.exe")
# The service reads the bundled manifest pair from its own folder .
$RepoRoot = Join-Path $ScriptDir ".."
foreach ($f in "components-manifest.json", "components-manifest.json.minisig") {
    Copy-Item -Force (Join-Path $RepoRoot $f) (Join-Path $binDir $f)
}

# Optional M2 PawnIO signed module staging with pinned SHA-256 verification.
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

Write-Host "[4/5] Applying the protected DACL and staging the tuner (millivolt-hw-service setup storage)..."
# Same code path as the real installer: owner Administrators, inheritance disabled,
# SYSTEM/Admins full control, Users read & execute, on every directory and file.
& $stagedService --storage-root $StorageRoot setup storage
if ($LASTEXITCODE -ne 0) { throw "setup storage failed (exit $LASTEXITCODE)" }

Write-Host "[5/5] Registering and starting $ServiceName (LocalSystem, automatic)..."
$binPath = "`"$stagedService`" --storage-root `"$StorageRoot`""
if ($ForceRetargetedSession) {
    $binPath += " --force-retargeted-session"
}

& sc.exe create $ServiceName binPath= $binPath start= auto obj= LocalSystem DisplayName= $ServiceDisplayName | Out-Null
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
