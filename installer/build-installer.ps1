<#
.SYNOPSIS
    Builds the Millivolt installer (target\installer\Millivolt-Setup-v<version>.exe).

.DESCRIPTION
    1. Builds the release binaries (unless -SkipBuild).
    2. Fetches the pinned simple-nvidia-undervolt.exe (cached) and checks its SHA-256.
    3. Verifies components-manifest.json against the compiled-in public key (manifest-tool).
    4. Stages everything and runs makensis (tools\dev-install-nsis.ps1 installs it).
    5. Prints the installer's SHA-256 and size for a `millivolt_app` manifest entry.

    The output is NOT code-signed; Windows shows Unknown publisher and SmartScreen may warn.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$Makensis = (Join-Path $env:LOCALAPPDATA "Millivolt-dev\nsis-3.13\makensis.exe")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = Resolve-Path (Join-Path $PSScriptRoot "..")
$Out = Join-Path $Root "target\installer"
$Stage = Join-Path $Out "stage"
$Cache = Join-Path $Out "cache"

function Get-Sha256([string]$Path) {
    (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

if (-not (Test-Path $Makensis)) {
    throw "makensis not found at $Makensis. Run tools\dev-install-nsis.ps1 first."
}

# Workspace version from [workspace.package].
$cargoToml = Get-Content (Join-Path $Root "Cargo.toml") -Raw
if ($cargoToml -notmatch '(?ms)\[workspace\.package\].*?^version\s*=\s*"([0-9][0-9A-Za-z.+-]*)"') {
    throw "could not read the workspace version from Cargo.toml"
}
$Version = $Matches[1]
Write-Host "Building Millivolt $Version installer"

Push-Location $Root
try {
    if (-not $SkipBuild) {
        Write-Host "[1/5] cargo build --locked --release"
        & cargo build --locked --release -p millivolt-desktop -p millivolt-hw-service -p millivolt-overlay -p millivolt-cli -p millivolt-bench-workload
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }

    Write-Host "[2/5] Verifying the signed components manifest"
    & cargo run --locked -q -p millivolt-manifest-tool -- verify --manifest (Join-Path $Root "components-manifest.json")
    if ($LASTEXITCODE -ne 0) { throw "components-manifest.json does not verify; re-sign it" }

    # NSIS counts embedded files itself. Optional packages download at install time.
    $manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "components-manifest.json") | ConvertFrom-Json
    $tunerEntry = @($manifest.components | Where-Object { $_.id -eq "simple_nvidia_undervolt" })
    if ($tunerEntry.Count -ne 1 -or $tunerEntry[0].artifacts.Count -ne 1) {
        throw "Expected one simple_nvidia_undervolt artifact in components-manifest.json"
    }
    $TunerVersion = $tunerEntry[0].version
    $TunerUrl = $tunerEntry[0].artifacts[0].url
    $TunerSha256 = $tunerEntry[0].artifacts[0].sha256.ToLowerInvariant()

    Write-Host "[3/5] Pinned simple-nvidia-undervolt $TunerVersion"
    New-Item -ItemType Directory -Force -Path $Cache | Out-Null
    $tuner = Join-Path $Cache "simple-nvidia-undervolt-$TunerVersion.exe"
    if (-not (Test-Path $tuner) -or (Get-Sha256 $tuner) -ne $TunerSha256) {
        Invoke-WebRequest -Uri $TunerUrl -OutFile $tuner
    }
    $h = Get-Sha256 $tuner
    if ($h -ne $TunerSha256) {
        Remove-Item -Force $tuner
        throw "tuner SHA-256 mismatch: expected $TunerSha256, got $h"
    }
    function Get-DownloadBytes([string]$Id) {
        $items = @($manifest.components | Where-Object { $_.id -eq $Id })
        if ($items.Count -ne 1) { throw "Expected one manifest component for $Id" }
        $bytes = 0L
        foreach ($artifact in $items[0].artifacts) {
            if ($artifact.size -le 0) { throw "Missing download size for $Id" }
            $bytes += [long]$artifact.size
        }
        if ($bytes -eq 0) { throw "No downloads for $Id" }
        return $bytes
    }
    # Keep setup's version checks tied to the same signed manifest as the downloads.
    $versionArgs = foreach ($id in 'present_mon_service', 'pawn_io_driver') {
        $entry = @($manifest.components | Where-Object { $_.id -eq $id })
        if ($entry.Count -ne 1 -or $entry[0].version -notmatch '^\d+\.\d+\.\d+$') {
            throw "Expected one three-part version for $id"
        }
        "/D$($id.ToUpperInvariant())_VERSION=$($entry[0].version)"
    }
    $sizes = @{
        PRESENTMON = Get-DownloadBytes "present_mon_service"
        PAWNIO = (Get-DownloadBytes "pawn_io_driver") + (Get-DownloadBytes "pawn_io_modules")
    }
    $sizeArgs = foreach ($name in $sizes.Keys) {
        $bytes = $sizes[$name]
        $mb = ($bytes / 1MB).ToString("0.0", [cultureinfo]::InvariantCulture)
        "/D$($name)_KB=$([Math]::Ceiling($bytes / 1KB))"
        "/D$($name)_MB=$mb"
        Write-Host "$name download: $mb MB ($bytes bytes)"
    }

    Write-Host "[4/5] Staging files"
    if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
    New-Item -ItemType Directory -Force -Path $Stage | Out-Null
    $release = Join-Path $Root "target\release"
    foreach ($exe in "millivolt.exe", "millivolt-hw-service.exe", "millivolt-overlay.exe", "millivolt-bench.exe", "millivolt-cli.exe") {
        $src = Join-Path $release $exe
        if (-not (Test-Path $src)) { throw "missing $src (build first or drop -SkipBuild)" }
        Copy-Item $src $Stage
    }
    Copy-Item $tuner (Join-Path $Stage "simple-nvidia-undervolt.exe")
    Copy-Item (Join-Path $Root "components-manifest.json") $Stage
    Copy-Item (Join-Path $Root "components-manifest.json.minisig") $Stage
    Copy-Item (Join-Path $Root "THIRD_PARTY_NOTICES.md") $Stage

    Write-Host "Building and checking the Stream Deck plugin"
    Push-Location (Join-Path $Root "apps\streamdeck-plugin")
    try {
        & npm.cmd ci --ignore-scripts --no-fund --no-audit
        if ($LASTEXITCODE -ne 0) { throw "Stream Deck dependency installation failed" }
        & npm.cmd run check:pack
        if ($LASTEXITCODE -ne 0) { throw "Stream Deck checks or packaging failed" }
        Copy-Item -LiteralPath "dist\io.github.gimbuhh.millivolt.streamDeckPlugin" -Destination $Stage
        Copy-Item -LiteralPath "dist\with-profile\io.github.gimbuhh.millivolt.streamDeckPlugin" -Destination (Join-Path $Stage "Millivolt-MK2.streamDeckPlugin")
        Copy-Item -LiteralPath "profiles\Millivolt.streamDeckProfile" -Destination $Stage
    } finally {
        Pop-Location
    }

    Write-Host "[5/5] makensis"
    $outFile = Join-Path $Out "Millivolt-Setup-v$Version.exe"
    & $Makensis /V2 /INPUTCHARSET UTF8 @sizeArgs @versionArgs "/DVERSION=$Version" "/DSTAGE_DIR=$Stage" "/DOUT_FILE=$outFile" (Join-Path $PSScriptRoot "millivolt.nsi")
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }

    $size = (Get-Item $outFile).Length
    Write-Host ""
    Write-Host "Installer : $outFile"
    Write-Host "Size      : $size bytes"
    Write-Host "SHA-256   : $(Get-Sha256 $outFile)"
    Write-Host "NOTE: not code-signed."
}
finally {
    Pop-Location
}
