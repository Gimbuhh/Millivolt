<#
.SYNOPSIS
    Installs portable NSIS 3.10 for building the Millivolt installer (no admin, no system changes).

.DESCRIPTION
    Downloads the official NSIS 3.10 zip from SourceForge, checks it against a pinned SHA-256 and
    extracts it to %LOCALAPPDATA%\Millivolt-dev\nsis-3.10. NSIS publishes no hashes, so the pin was
    recorded trust-on-first-use on 2026-12-10; replace it if you verify NSIS another way.
#>
[CmdletBinding()]
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA "Millivolt-dev")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Version = "3.10"
$Url = "https://sourceforge.net/projects/nsis/files/NSIS%203/$Version/nsis-$Version.zip/download"
$PinnedSha256 = "fcdce3229717a2a148e7cda0ab5bdb667f39d8fb33ede1da8dabc336bd5ad110"

$target = Join-Path $Destination "nsis-$Version"
$makensis = Join-Path $target "makensis.exe"
if (Test-Path $makensis) {
    Write-Host "NSIS $Version already installed: $makensis"
    return
}

New-Item -ItemType Directory -Force -Path $Destination | Out-Null
$zip = Join-Path $Destination "nsis-$Version.zip"
if (-not (Test-Path $zip)) {
    Write-Host "Downloading NSIS $Version..."
    # SourceForge redirects to a mirror; a browser-like agent avoids the HTML interstitial.
    Invoke-WebRequest -Uri $Url -OutFile $zip -UserAgent "Wget" -MaximumRedirection 10
}
$actual = (Get-FileHash -Path $zip -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $PinnedSha256) {
    Remove-Item -Force $zip
    throw "NSIS zip SHA-256 mismatch: expected $PinnedSha256, got $actual"
}
Expand-Archive -Path $zip -DestinationPath $Destination -Force
if (-not (Test-Path $makensis)) { throw "makensis.exe not found after extraction ($target)" }
Write-Host "NSIS $Version installed: $makensis"
