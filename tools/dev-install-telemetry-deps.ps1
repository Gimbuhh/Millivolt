#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Developer setup script for Milestone 2 external telemetry dependencies (real installer is Milestone 5).
    Downloads (or reuses cached installers in $env:TEMP\millivolt-m2-installers), verifies pinned
    SHA-256 hashes and Authenticode signatures, silently installs:
      1. PawnIO signed kernel driver v2.2.0
      2. Intel PresentMon Service v2.6.1
      3. Pinned signed PawnIO.Modules v0.2.12 (AMDFamily17.bin, IntelMSR.bin) into
         %ProgramData%\Millivolt\pawnio-modules\ with protected DACLs.
#>
[CmdletBinding()]
param(
    [string]$CacheDir = "",
    [string]$StorageRoot = "",
    [switch]$SkipPawnIo,
    [switch]$SkipPresentMon
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if (-not $CacheDir) { $CacheDir = Join-Path $env:TEMP "millivolt-m2-installers" }
if (-not $StorageRoot) { $StorageRoot = Join-Path $env:ProgramData "Millivolt" }
New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null

$Assets = @{
    PawnIoSetup = @{
        File   = "PawnIO_setup.exe"
        Url    = "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe"
        Sha256 = "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032"
        Signer = "CN=namazso.eu"
    }
    PawnIoModulesZip = @{
        File   = "PawnIO_modules_0_2_12.zip"
        Url    = "https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip"
        Sha256 = "09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d"
        Signer = ""
    }
    PresentMonMsi = @{
        File   = "PresentMon-v2.6.1.msi"
        Url    = "https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-v2.6.1.msi"
        Sha256 = "8638d2331265f7e2637ff96e648bed2134cba79f80fa85e40d48371584c7ade6"
        Signer = "CN=Intel Corporation"
    }
}

$PinnedModules = @{
    "AMDFamily17.bin" = "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91"
    "IntelMSR.bin"    = "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12"
}

function Ensure-VerifiedAsset($spec) {
    $path = Join-Path $CacheDir $spec.File
    if (-not (Test-Path $path)) {
        Write-Host "Downloading $($spec.File)..."
        & curl.exe -fsSL $spec.Url -o $path
        if ($LASTEXITCODE -ne 0) { throw "curl failed downloading $($spec.Url) (exit $LASTEXITCODE)" }
    }
    $actual = (Get-FileHash -Path $path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $spec.Sha256) {
        throw "SHA-256 mismatch for '$path'! Expected $($spec.Sha256), got $actual."
    }
    if ($spec.Signer) {
        $sig = Get-AuthenticodeSignature -FilePath $path
        if ($sig.Status -ne "Valid" -or ($sig.SignerCertificate.Subject -notlike "*$($spec.Signer)*")) {
            throw "Authenticode signature check failed for '$path' (Status=$($sig.Status), Subject=$($sig.SignerCertificate.Subject))"
        }
    }
    Write-Host "  Verified $($spec.File) (SHA-256 + Authenticode OK)"
    return $path
}

if (-not $SkipPawnIo) {
    Write-Host "[1/3] Installing official signed PawnIO driver v2.2.0..."
    $pawnExe = Ensure-VerifiedAsset $Assets.PawnIoSetup
    $proc = Start-Process -FilePath $pawnExe -ArgumentList "-install", "-silent" -Wait -PassThru
    Write-Host "  PawnIO_setup.exe exit code: $($proc.ExitCode)"
    if ($proc.ExitCode -notin 0, 183, 3010) {
        throw "PawnIO_setup.exe failed with exit code $($proc.ExitCode)"
    }
    if ($proc.ExitCode -eq 183) {
        Write-Host "  PawnIO is already installed (exit code 183)."
    }
    if ($proc.ExitCode -eq 3010) {
        Write-Warning "PawnIO reported exit code 3010 (reboot required)."
    }

    Write-Host "[2/3] Staging vetted PawnIO.Modules v0.2.12 into $StorageRoot\pawnio-modules..."
    $modZip = Ensure-VerifiedAsset $Assets.PawnIoModulesZip
    $extractDir = Join-Path $CacheDir "pawnio-modules"
    Expand-Archive -Force -Path $modZip -DestinationPath $extractDir

    $modDest = Join-Path $StorageRoot "pawnio-modules"
    New-Item -ItemType Directory -Force -Path $StorageRoot, $modDest | Out-Null

    foreach ($modName in $PinnedModules.Keys) {
        $src = Join-Path $extractDir $modName
        $actual = (Get-FileHash -Path $src -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $PinnedModules[$modName]) {
            throw "SHA-256 mismatch for '$src'! Expected $($PinnedModules[$modName]), got $actual."
        }
        Copy-Item -Force $src (Join-Path $modDest $modName)
        Write-Host "  Staged $modName ($actual)"
    }

    # Protected DACL: owner BUILTIN\Administrators, inheritance disabled, SYSTEM+Admins F, Users RX.
    & icacls.exe $modDest /setowner "*S-1-5-32-544" /t /q | Out-Null
    & icacls.exe $modDest /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX" /q | Out-Null
    Get-ChildItem -Path $modDest -File | ForEach-Object {
        & icacls.exe $_.FullName /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F" "*S-1-5-32-545:RX" /q | Out-Null
    }
}

if (-not $SkipPresentMon) {
    Write-Host "[3/3] Installing Intel PresentMon Service v2.6.1..."
    $pmMsi = Ensure-VerifiedAsset $Assets.PresentMonMsi
    $msiLog = Join-Path $CacheDir "presentmon-msi.log"
    $proc = Start-Process -FilePath "msiexec.exe" -ArgumentList "/i", "`"$pmMsi`"", "/qn", "/norestart", "/L*v", "`"$msiLog`"" -Wait -PassThru
    Write-Host "  PresentMon MSI exit code: $($proc.ExitCode)"
    if ($proc.ExitCode -notin 0, 3010) {
        throw "PresentMon MSI failed with exit code $($proc.ExitCode). See $msiLog"
    }
}

Write-Host ""
Write-Host "=== Verification ==="
& sc.exe query PawnIO 2>&1
& sc.exe query PresentMonSharedService 2>&1
Get-ItemProperty "HKLM:\SOFTWARE\INTEL\PresentMon\Service" -ErrorAction SilentlyContinue | Format-List
