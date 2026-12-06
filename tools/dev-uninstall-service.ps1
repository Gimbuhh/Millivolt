#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Cleanly uninstalls MillivoltHwService (M1 dev script):
    1. Resets GPU to stock (H8)
    2. Stops and deletes MillivoltHwService
    3. Sweeps any leftover standalone simple-nvidia-undervolt logon task (§9 O-1)
    4. Optionally removes %ProgramData%\Millivolt (-PurgeData)
#>
[CmdletBinding()]
param(
    [string]$StorageRoot = "",
    [switch]$PurgeData
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if (-not $StorageRoot) { $StorageRoot = Join-Path $env:ProgramData "Millivolt" }

$ServiceName = "MillivoltHwService"
$PinnedVersion = "1.0.10"
$StagedTuner = Join-Path $StorageRoot "tuner\$PinnedVersion\simple-nvidia-undervolt.exe"

Write-Host "[1/4] Resetting GPU to stock..."
if (Test-Path $StagedTuner) {
    & $StagedTuner clear --no-elevate 2>&1 | Out-Host
}

Write-Host "[2/4] Stopping and removing $ServiceName..."
$svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($svc) {
    if ($svc.Status -ne "Stopped") {
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
    }
    & sc.exe delete $ServiceName | Out-Null
}

Write-Host "[3/4] Sweeping any leftover standalone 'simple-nvidia-undervolt' logon task (§9 O-1)..."
& schtasks.exe /Query /TN "simple-nvidia-undervolt" 2>$null | Out-Null
if ($LASTEXITCODE -eq 0) {
    & schtasks.exe /Delete /TN "simple-nvidia-undervolt" /F | Out-Host
    Write-Host "      Removed leftover standalone 'simple-nvidia-undervolt' scheduled task."
} else {
    Write-Host "      No standalone logon task present."
}

if ($PurgeData -and (Test-Path $StorageRoot)) {
    Write-Host "[4/4] Removing $StorageRoot..."
    Remove-Item -Recurse -Force $StorageRoot
} else {
    Write-Host "[4/4] Kept $StorageRoot (pass -PurgeData to delete logs/state)."
}

Write-Host "Uninstall complete."
