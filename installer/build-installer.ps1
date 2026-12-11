<#
.SYNOPSIS
    Builds the Millivolt installer (target\installer\Millivolt-Setup-<version>.exe).

.DESCRIPTION
    1. Builds the release binaries (unless -SkipBuild).
    2. Fetches the pinned simple-nvidia-undervolt.exe (cached) and checks its SHA-256.
    3. Verifies components-manifest.json against the compiled-in public key (manifest-tool).
    4. Stages everything and runs makensis (tools\dev-install-nsis.ps1 installs it).
    5. Prints the installer's SHA-256 and size for a `millivolt_app` manifest entry.

    The output is NOT code-signed yet (AGENTS.md §10.C); SmartScreen and AV will warn.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$Makensis = (Join-Path $env:LOCALAPPDATA "Millivolt-dev\nsis-3.10\makensis.exe")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = Resolve-Path (Join-Path $PSScriptRoot "..")
$Out = Join-Path $Root "target\installer"
$Stage = Join-Path $Out "stage"
$Cache = Join-Path $Out "cache"

$TunerVersion = "1.0.10"
$TunerUrl = "https://github.com/vuplea/simple-nvidia-undervolt/releases/download/v$TunerVersion/simple-nvidia-undervolt.exe"
$TunerSha256 = "9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40"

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
        Write-Host "[1/5] cargo build --release"
        & cargo build --release -p millivolt-desktop -p millivolt-hw-service -p millivolt-overlay -p millivolt-cli -p millivolt-bench-workload
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }

    Write-Host "[2/5] Pinned simple-nvidia-undervolt $TunerVersion"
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

    Write-Host "[3/5] Verifying the signed components manifest"
    & cargo run -q -p millivolt-manifest-tool -- verify --manifest (Join-Path $Root "components-manifest.json")
    if ($LASTEXITCODE -ne 0) { throw "components-manifest.json does not verify; re-sign it" }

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

    Write-Host "[5/5] makensis"
    $outFile = Join-Path $Out "Millivolt-Setup-$Version.exe"
    & $Makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$Version" "/DSTAGE_DIR=$Stage" "/DOUT_FILE=$outFile" (Join-Path $PSScriptRoot "millivolt.nsi")
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }

    $size = (Get-Item $outFile).Length
    Write-Host ""
    Write-Host "Installer : $outFile"
    Write-Host "Size      : $size bytes"
    Write-Host "SHA-256   : $(Get-Sha256 $outFile)"
    Write-Host "NOTE: not code-signed yet (AGENTS.md §10.C)."
}
finally {
    Pop-Location
}
