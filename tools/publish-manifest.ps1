<#
.SYNOPSIS
    Signs components-manifest.json offline and publishes the pair on Millivolt's GitHub Releases.

.DESCRIPTION
    Run on the PC that holds the private key, after reviewing and merging an upstream-watch or
    release pull request (and pulling it):

      1. Validates the manifest against the schema.
      2. Makes sure manifest_version is higher than the one already on the target release (the
         service refuses an older one). If two merged pull requests used
         the same number, it raises it (only when this checkout is not behind origin/main).
      3. Signs it with your minisign key. The passphrase is asked for here and handed only to the
         signing process. The key never leaves this PC.
      4. Verifies the signature with the public key the service has compiled in (or -PublicKey).
      5. -TestLocally: copies the pair next to the installed service, restarts it and shows
         whether it adopted the list (needs an elevated PowerShell and an installed Millivolt).
      6. Uploads the pair to the release (gh release upload --clobber), downloads it again and
         compares hashes.
      7. -PublishRelease: publishes a draft release (made by the release workflow) and marks it
         latest, so users' services find it at releases/latest/download/.

    Afterwards, commit the new components-manifest.json.minisig so the repository and the
    installer build carry the signed list.

.PARAMETER KeyPath
    minisign secret key. Defaults to the primary release key in
    %USERPROFILE%\.millivolt-release\millivolt-primary.key (post-quantum SLH-DSA). Pass the backup
    key here only if the primary is lost (DEVELOPMENT.md section 4).

.PARAMETER Tag
    Release to publish to. Defaults to the newest release, drafts included.
#>
[CmdletBinding()]
param(
    [string]$KeyPath = (Join-Path $env:USERPROFILE ".millivolt-release\millivolt-primary.key"),
    [string]$Tag,
    [string]$PublicKey,
    [switch]$TestLocally,
    [switch]$PublishRelease,
    [switch]$SkipUpload
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Manifest = Join-Path $Root "components-manifest.json"
$Signature = "$Manifest.minisig"
$Name = "components-manifest.json"

function Get-Sha256([string]$Path) {
    (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Invoke-ManifestTool {
    & cargo run -q -p millivolt-manifest-tool -- @args
    if ($LASTEXITCODE -ne 0) { throw "millivolt-manifest-tool $($args[0]) failed" }
}

if (-not (Test-Path $KeyPath)) { throw "secret key not found: $KeyPath" }
if (-not (Get-Command gh -ErrorAction SilentlyContinue) -and -not $SkipUpload) {
    throw "GitHub CLI (gh) is required to upload; install it or pass -SkipUpload"
}

Push-Location $Root
try {
    Write-Host "[1/6] Validating $Name"
    Invoke-ManifestTool validate --manifest $Manifest
    $local = Get-Content $Manifest -Raw | ConvertFrom-Json

    if (-not $SkipUpload) {
        if (-not $Tag) {
            $Tag = (gh release list --limit 1 --json tagName --jq ".[0].tagName")
            if ($LASTEXITCODE -ne 0 -or -not $Tag) { throw "no release found; create one first (push a vX.Y.Z tag)" }
        }
        Write-Host "[2/6] Comparing with the list on release $Tag"
        $remoteDir = Join-Path ([IO.Path]::GetTempPath()) "millivolt-publish-$([guid]::NewGuid())"
        New-Item -ItemType Directory -Path $remoteDir | Out-Null
        gh release download $Tag -p $Name -D $remoteDir 2>$null
        $remoteFile = Join-Path $remoteDir $Name
        if (Test-Path $remoteFile) {
            $remote = Get-Content $remoteFile -Raw | ConvertFrom-Json
            if ($local.manifest_version -le $remote.manifest_version) {
                # Two pull requests (upstream-watch and release) can each raise the number from the
                # same base. Give this list a fresh one, but only when this checkout has everything
                # on main: the published list must not hold entries that this one lacks.
                git fetch -q origin
                if ($LASTEXITCODE -ne 0) { throw "git fetch failed" }
                $behind = (git rev-list --count HEAD..origin/main).Trim()
                if ($behind -ne "0") {
                    throw "manifest_version $($local.manifest_version) is not newer than v$($remote.manifest_version) on $Tag, and this checkout is $behind commit(s) behind origin/main; pull first"
                }
                $now = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
                Invoke-ManifestTool bump --manifest $Manifest --published-at $now --above $remote.manifest_version
                $local = Get-Content $Manifest -Raw | ConvertFrom-Json
                Write-Host "      v$($remote.manifest_version) is already published; raised this list to v$($local.manifest_version)"
            }
            Write-Host "      v$($remote.manifest_version) -> v$($local.manifest_version)"
        } else {
            Write-Host "      $Tag has no list yet; publishing v$($local.manifest_version)"
        }
        Remove-Item -Recurse -Force $remoteDir
    } else {
        Write-Host "[2/6] Release comparison skipped (-SkipUpload)"
    }

    Write-Host "[3/6] Signing with $KeyPath"
    $devKey = (Split-Path $KeyPath -Leaf) -eq "manifest-dev.key"
    $hadEnv = Test-Path Env:MILLIVOLT_MANIFEST_KEY_PASSWORD
    if (-not $devKey -and -not $hadEnv) {
        $secure = Read-Host "Passphrase for $KeyPath" -AsSecureString
        $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
        try {
            $env:MILLIVOLT_MANIFEST_KEY_PASSWORD = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
        } finally {
            [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
        }
    }
    try {
        Invoke-ManifestTool sign --key $KeyPath --manifest $Manifest
    } finally {
        if (-not $hadEnv) { Remove-Item Env:MILLIVOLT_MANIFEST_KEY_PASSWORD -ErrorAction SilentlyContinue }
    }

    Write-Host "[4/6] Verifying the signature"
    if ($PublicKey) {
        Invoke-ManifestTool verify --manifest $Manifest --public-key $PublicKey
    } else {
        & cargo run -q -p millivolt-manifest-tool -- verify --manifest $Manifest
        if ($LASTEXITCODE -ne 0) {
            throw "the signature does not verify with the public keys compiled into crates\shared\src\manifest_key.rs; check -KeyPath (DEVELOPMENT.md section 4), or pass -PublicKey"
        }
    }

    if ($TestLocally) {
        Write-Host "[5/6] Testing with the installed service"
        $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        if (-not $admin) { throw "-TestLocally needs an elevated (Administrator) PowerShell" }
        $installDir = Join-Path $env:ProgramFiles "Millivolt"
        if (-not (Test-Path (Join-Path $installDir "millivolt-hw-service.exe"))) { throw "Millivolt is not installed in $installDir" }
        $started = [DateTime]::UtcNow
        Copy-Item $Manifest (Join-Path $installDir $Name) -Force
        Copy-Item $Signature (Join-Path $installDir "$Name.minisig") -Force
        Restart-Service MillivoltHwService
        $log = Get-ChildItem (Join-Path $env:ProgramData "Millivolt\logs\hw-service.log*") | Sort-Object LastWriteTime | Select-Object -Last 1
        $lines = Get-Content $log.FullName -Tail 200 | Where-Object { $_ -match "manifest" } | Where-Object {
            $ts = ($_ -split '\s+')[0]
            try { [DateTime]::Parse($ts).ToUniversalTime() -ge $started.AddSeconds(-1) } catch { $false }
        }
        $lines | ForEach-Object { "      $_" }
        if (-not ($lines -match "Accepted manifest v$($local.manifest_version)")) {
            throw "the installed service did not adopt v$($local.manifest_version); see the log lines above"
        }
    } else {
        Write-Host "[5/6] Local service test skipped (-TestLocally to run it)"
    }

    if ($SkipUpload) {
        Write-Host "[6/6] Upload skipped (-SkipUpload)"
    } else {
        Write-Host "[6/6] Uploading to release $Tag"
        gh release upload $Tag $Manifest $Signature --clobber
        if ($LASTEXITCODE -ne 0) { throw "gh release upload failed" }
        $check = Join-Path ([IO.Path]::GetTempPath()) "millivolt-publish-check-$([guid]::NewGuid())"
        New-Item -ItemType Directory -Path $check | Out-Null
        gh release download $Tag -p $Name -p "$Name.minisig" -D $check
        if ($LASTEXITCODE -ne 0) { throw "could not download the uploaded files back" }
        foreach ($f in @($Name, "$Name.minisig")) {
            if ((Get-Sha256 (Join-Path $check $f)) -ne (Get-Sha256 (Join-Path $Root $f))) {
                throw "$f on the release differs from the local file"
            }
        }
        Remove-Item -Recurse -Force $check
        Write-Host "      Uploaded and read back: hashes match"
        if ($PublishRelease) {
            gh release edit $Tag --draft=false --latest
            if ($LASTEXITCODE -ne 0) { throw "could not publish release $Tag" }
            Write-Host "      Release $Tag is published and marked latest"
        }
    }

    Write-Host ""
    Write-Host "Done. Commit the signed pair through a pull request (main takes no direct pushes) so" -ForegroundColor Green
    Write-Host "installers and the repository carry it:" -ForegroundColor Green
    Write-Host "  git switch -c manifest/v$($local.manifest_version)"
    Write-Host "  git add components-manifest.json components-manifest.json.minisig"
    Write-Host "  git commit -m `"chore(manifest): sign v$($local.manifest_version)`""
    Write-Host "  git push -u origin manifest/v$($local.manifest_version)"
    Write-Host "  gh pr create --base main --fill"
}
finally {
    Pop-Location
}
