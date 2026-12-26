<#
.SYNOPSIS
    Checks the upstream projects for new releases and proposes them in components-manifest.json.

.DESCRIPTION
    For each upstream component (simple-nvidia-undervolt, PresentMon, PawnIO setup, PawnIO
    modules) this asks the GitHub API for the latest non-draft, non-prerelease release. When its
    version is newer than the manifest's, it:
      1. downloads the release asset with `gh release download`,
      2. checks the SHA-256 against the digest GitHub reports for the asset (when it has one)
         and the size against the API,
      3. checks the Authenticode signature (Valid + the signer pinned in the current manifest
         entry) for components that are signed,
      4. updates the entry with `millivolt-manifest-tool set-component` (typed and validated;
         PawnIO module files are re-hashed from the new archive).
    If anything changed, `manifest_version` is bumped once.

    The result is a PROPOSAL. It is not trusted until a human has read the upstream changes,
    merged it, and signed it offline with tools\publish-manifest.ps1. The
    existing .minisig no longer matches after a change, so the installer build refuses the
    manifest until it is signed again.

    Used by .github/workflows/upstream-watch.yml (daily) and runnable locally (needs `gh` and
    cargo). Exits 0 whether or not anything changed; see -SummaryPath and -StatusPath for what
    happened.

.PARAMETER Write
    Write the changes to the manifest. Without it, only reports what would change.

.PARAMETER SummaryPath
    Markdown summary of the run (used as the pull request body).

.PARAMETER StatusPath
    Optional JSON file recording `{ "changes": N, "problems": M }` for CI failure reporting.
#>
[CmdletBinding()]
param(
    [switch]$Write,
    [string]$Manifest,
    [string]$SummaryPath,
    [string]$StatusPath,
    [string]$WorkDir = (Join-Path ([IO.Path]::GetTempPath()) "millivolt-upstream")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if (-not $Manifest) { $Manifest = Join-Path $Root "components-manifest.json" }

# Upstream sources. The Authenticode signer comes from the current manifest entry, so there is
# one place to change it.
$Upstreams = @(
    @{ Id = "simple_nvidia_undervolt"; Repo = "vuplea/simple-nvidia-undervolt"; Asset = '^simple-nvidia-undervolt\.exe$' },
    @{ Id = "present_mon_service";     Repo = "GameTechDev/PresentMon";         Asset = '^PresentMon-v[0-9.]+\.msi$' },
    @{ Id = "pawn_io_driver";          Repo = "namazso/PawnIO.Setup";           Asset = '^PawnIO_setup\.exe$' },
    @{ Id = "pawn_io_modules";         Repo = "namazso/PawnIO.Modules";         Asset = '^release_[0-9_]+\.zip$' }
)

function Get-Sha256([string]$Path) {
    (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Invoke-ManifestTool {
    & cargo run -q -p millivolt-manifest-tool -- @args
    if ($LASTEXITCODE -ne 0) { throw "millivolt-manifest-tool $($args[0]) failed" }
}

function ConvertTo-Version([string]$Text) {
    $clean = $Text -replace '^v', ''
    if ($clean -notmatch '^[0-9]+(\.[0-9]+){1,3}$') { return $null }
    [version]$clean
}

$current = Get-Content $Manifest -Raw | ConvertFrom-Json
$changes = New-Object System.Collections.Generic.List[string]
$problems = New-Object System.Collections.Generic.List[string]

New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
Push-Location $Root
try {
    foreach ($u in $Upstreams) {
        $entry = $current.components | Where-Object { $_.id -eq $u.Id } | Select-Object -First 1
        if (-not $entry) { $problems.Add("$($u.Id): not in the manifest"); continue }

        $rawRelease = $null
        $apiOk = $false
        for ($attempt = 1; $attempt -le 2; $attempt++) {
            $prevPref = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            try {
                $rawRelease = (& gh api "repos/$($u.Repo)/releases/latest" 2>&1) -join "`n"
                $code = $LASTEXITCODE
            } finally {
                $ErrorActionPreference = $prevPref
            }
            if ($code -eq 0) { $apiOk = $true; break }
            if ($attempt -eq 1) { Start-Sleep -Seconds 2 }
        }
        if (-not $apiOk) { $problems.Add("$($u.Repo): GitHub API request failed"); continue }
        try {
            $release = $rawRelease | ConvertFrom-Json
        } catch {
            $problems.Add("$($u.Repo): could not parse GitHub API response"); continue
        }
        $latest = ConvertTo-Version $release.tag_name
        $vetted = ConvertTo-Version $entry.version
        if (-not $latest) { $problems.Add("$($u.Repo): unrecognised tag '$($release.tag_name)'"); continue }
        if ($latest -le $vetted) {
            Write-Host "$($u.Id): $($entry.version) is current (upstream $($release.tag_name))"
            continue
        }

        $asset = @($release.assets | Where-Object { $_.name -match $u.Asset })
        if ($asset.Count -ne 1) {
            $problems.Add("$($u.Repo) $($release.tag_name): expected one asset matching $($u.Asset), found $($asset.Count)")
            continue
        }
        $asset = $asset[0]
        $version = $release.tag_name -replace '^v', ''
        Write-Host "$($u.Id): $($entry.version) -> $version ($($asset.name))" -ForegroundColor Cyan

        $dir = Join-Path $WorkDir "$($u.Id)-$version"
        if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $prevPref = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & gh release download $release.tag_name -R $u.Repo -p $asset.name -D $dir 2>&1 | Out-Null
            $dlCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevPref
        }
        if ($dlCode -ne 0) { $problems.Add("$($u.Id) ${version}: download failed"); continue }
        $file = Join-Path $dir $asset.name

        $sha = Get-Sha256 $file
        $size = (Get-Item $file).Length
        if ($size -ne $asset.size) { $problems.Add("$($u.Id) ${version}: size $size, GitHub says $($asset.size)"); continue }
        $digest = $null
        if ($asset.PSObject.Properties.Name -contains "digest") { $digest = $asset.digest }
        if ($digest -and $digest -ne "sha256:$sha") {
            $problems.Add("$($u.Id) ${version}: SHA-256 $sha does not match GitHub's $digest")
            continue
        }

        $publisher = $null
        if ($entry.PSObject.Properties.Name -contains "authenticode_publisher") { $publisher = $entry.authenticode_publisher }
        $signerNote = "not signed upstream (SHA-256 pin only)"
        if ($publisher) {
            $sig = Get-AuthenticodeSignature -FilePath $file
            $signer = $null
            if ($sig.SignerCertificate) {
                $signer = $sig.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
            }
            if ($sig.Status -ne "Valid" -or $signer -ne $publisher) {
                $problems.Add("$($u.Id) ${version}: Authenticode $($sig.Status), signer '$signer', expected '$publisher'")
                continue
            }
            $signerNote = "Authenticode valid, signed by $signer"
        }

        $url = "https://github.com/$($u.Repo)/releases/download/$($release.tag_name)/$($asset.name)"
        if ($Write) {
            Invoke-ManifestTool set-component --manifest $Manifest --id $u.Id --version $version --url $url --file $file
        }
        $changes.Add("| ``$($u.Id)`` | $($entry.version) | **$version** | [release notes]($($release.html_url)) | ``$sha`` ($size bytes) | $signerNote |")
    }

    if ($Write -and $changes.Count -gt 0) {
        $now = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
        Invoke-ManifestTool bump --manifest $Manifest --published-at $now
        Invoke-ManifestTool validate --manifest $Manifest
    }
}
finally {
    Pop-Location
}

$summary = @()
if ($changes.Count -gt 0) {
    $summary += "New upstream releases, downloaded and checked by the upstream watcher:"
    $summary += ""
    $summary += "| Component | Vetted | Proposed | Upstream | SHA-256 (size) | Signature |"
    $summary += "| :--- | :--- | :--- | :--- | :--- | :--- |"
    $summary += $changes
    $summary += ""
    $summary += "**Not trusted yet.** Before merging, check upstream behaviour against its source or a live test:"
    $summary += ""
    $summary += "- [ ] Read each project's release notes and diff since the vetted version."
    $summary += "- [ ] simple-nvidia-undervolt: CLI flags, ``status --out-tuning-file`` JSON and the profile matrix are unchanged."
    $summary += "- [ ] simple-nvidia-undervolt: the version and hash built into the service change in the same pull request (DEVELOPMENT.md section 6)."
    $summary += "- [ ] PawnIO setup: same silent switches and exit codes."
    $summary += "- [ ] PresentMon: API major is still 3 with minor >= 4, and the MSI still installs silently."
    $summary += "- [ ] PawnIO modules: the listed ``.bin`` files still cover the supported CPUs."
    $summary += "- [ ] After merging: pull, then run ``tools\publish-manifest.ps1 -KeyPath <release key> -Tag v<latest>`` to sign offline and publish."
} else {
    $summary += "No new upstream releases."
}
if ($problems.Count -gt 0) {
    $summary += ""
    $summary += "Problems (nothing was proposed for these):"
    $summary += ""
    $summary += ($problems | ForEach-Object { "- $_" })
}
$text = $summary -join "`n"
Write-Host ""
Write-Host $text
if ($SummaryPath) { Set-Content -Path $SummaryPath -Value $text -Encoding UTF8 }
if ($StatusPath) {
    @{ changes = $changes.Count; problems = $problems.Count } | ConvertTo-Json -Compress |
        Set-Content -Path $StatusPath -Encoding UTF8
}
