<#
.SYNOPSIS
    Prepares a Millivolt release: checks the release notes, sets the version, commits and tags.

.DESCRIPTION
    Run on main once release-notes\<version>.md and its CHANGELOG.md entry are written and
    reviewed (DEVELOPMENT.md section 6). They may still be uncommitted; any other change stops it.

      1. Checks the branch (main, not behind origin/main), the working tree and that the tag is new.
      2. Replaces "Unreleased" in the version's CHANGELOG.md heading with today's date, then
         checks the release notes (tools\check-release-notes.ps1).
      3. Sets [workspace.package] version in Cargo.toml and updates Cargo.lock.
      4. Commits "chore(release): v<version>" with the notes and the version change.
      5. Creates the annotated tag v<version>.

    It does not push. Pushing the tag starts .github/workflows/release.yml, which builds the
    installer and creates the draft release with the notes as its text.

.PARAMETER Version
    The new version, X.Y.Z. Must be higher than the current one, or equal to it while that
    version has never been tagged (the first release).

.PARAMETER Trailer
    Optional extra paragraph for the commit message (e.g. a Co-Authored-By line).

.EXAMPLE
    .\tools\new-release.ps1 -Version 1.0.0
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Version,
    [string]$Trailer
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Tag = "v$Version"
$NotesFile = "release-notes/$Version.md"

function Invoke-Git {
    & git @args
    if ($LASTEXITCODE -ne 0) { throw "git $($args -join ' ') failed" }
}

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "version must look like X.Y.Z (e.g. 1.0.0), got '$Version'" }

Push-Location $Root
try {
    Write-Host "[1/5] Checking the repository"
    $branch = (git rev-parse --abbrev-ref HEAD).Trim()
    if ($branch -ne "main") { throw "releases are made from main (current branch: $branch)" }
    Invoke-Git fetch -q origin
    $behind = (git rev-list --count HEAD..origin/main).Trim()
    if ($behind -ne "0") { throw "main is $behind commit(s) behind origin/main; pull first" }

    $allowed = @("CHANGELOG.md", $NotesFile)
    $other = @(git status --porcelain --untracked-files=all | ForEach-Object { $_.Substring(3).Trim('"') } |
        Where-Object { $allowed -notcontains $_ })
    if ($other.Count -gt 0) { throw "commit or stash other changes first:`n  $($other -join "`n  ")" }

    git rev-parse -q --verify "refs/tags/$Tag" *> $null
    if ($LASTEXITCODE -eq 0) { throw "tag $Tag already exists locally" }
    $remoteTag = git ls-remote --tags origin "refs/tags/$Tag"
    if ($LASTEXITCODE -ne 0) { throw "could not list the tags on origin" }
    if ($remoteTag) { throw "tag $Tag already exists on origin" }

    $cargoPath = Join-Path $Root "Cargo.toml"
    $toml = [IO.File]::ReadAllText($cargoPath)
    $versionPattern = '(?ms)(\[workspace\.package\].*?^version\s*=\s*")([^"]+)(")'
    $found = [regex]::Match($toml, $versionPattern)
    if (-not $found.Success) { throw "could not read [workspace.package] version from Cargo.toml" }
    $current = $found.Groups[2].Value
    if ([version]$Version -lt [version]$current) { throw "$Version is lower than the current version $current" }
    if ([version]$Version -eq [version]$current) {
        $previous = git tag --list "v$current"
        if ($previous) { throw "$Version is already released; pick a higher version" }
    }

    Write-Host "[2/5] Checking the release notes"
    $changelogPath = Join-Path $Root "CHANGELOG.md"
    if (Test-Path $changelogPath) {
        $changelog = [IO.File]::ReadAllText($changelogPath)
        # The lookahead keeps a Windows line ending (\r) out of the match and in the file.
        $unreleased = '(?m)^## ' + [regex]::Escape($Version) + ' - Unreleased(?=[ \t]*\r?$)'
        if ($changelog -match $unreleased) {
            $today = [DateTime]::Now.ToString("yyyy-MM-dd")
            $changelog = [regex]::new($unreleased).Replace($changelog, "## $Version - $today", 1)
            [IO.File]::WriteAllText($changelogPath, $changelog, (New-Object Text.UTF8Encoding $false))
            Write-Host "      CHANGELOG.md: $Version dated $today"
        }
    }
    & (Join-Path $PSScriptRoot "check-release-notes.ps1") -Version $Version

    if ($current -ne $Version) {
        Write-Host "[3/5] Version $current -> $Version"
        $updated = [regex]::new($versionPattern).Replace($toml, "`${1}$Version`${3}", 1)
        [IO.File]::WriteAllText($cargoPath, $updated, (New-Object Text.UTF8Encoding $false))
        & cargo update --workspace --offline -q
        if ($LASTEXITCODE -ne 0) { throw "cargo update --workspace failed" }
    } else {
        Write-Host "[3/5] Version is already $Version"
    }

    Write-Host "[4/5] Committing"
    Invoke-Git add -- Cargo.toml Cargo.lock CHANGELOG.md $NotesFile
    $committed = $false
    git diff --cached --quiet
    if ($LASTEXITCODE -ne 0) {
        $message = @("-m", "chore(release): $Tag")
        if ($Trailer) { $message += @("-m", $Trailer) }
        Invoke-Git commit -q @message
        $committed = $true
    } else {
        Write-Host "      Nothing to commit (notes and version already committed)"
    }

    Write-Host "[5/5] Tagging $Tag"
    Invoke-Git tag -a $Tag -m "Millivolt $Version"

    Write-Host ""
    Write-Host "Ready. Push to start the release workflow (draft release with $NotesFile as its text):" -ForegroundColor Green
    Write-Host "  git push origin main $Tag"
    if ($committed) {
        Write-Host "To undo before pushing: git tag -d $Tag; git reset --soft HEAD~1"
    } else {
        Write-Host "To undo before pushing: git tag -d $Tag"
    }
}
finally {
    Pop-Location
}
