<#
.SYNOPSIS
    Prepares a Millivolt release: checks the release notes, sets the version, commits on a release
    branch, and (after its pull request is merged) tags main.

.DESCRIPTION
    main only takes changes through pull requests, so a release takes two runs.

    Without -Tag, run on main once release-notes\<version>.md and its CHANGELOG.md entry are
    written and reviewed (DEVELOPMENT.md section 6). They may still be uncommitted; any other
    change stops it.

      1. Checks the branch (main, not behind origin/main), the working tree, and that the tag and
         the release branch are new.
      2. Replaces "Unreleased" in the version's CHANGELOG.md heading with today's date, then
         checks the release notes (tools\check-release-notes.ps1).
      3. Sets [workspace.package] version in Cargo.toml, updates Cargo.lock and sets the version in
         README.md's "This guide covers" line.
      4. Commits "chore(release): v<version>" with the notes and the version change on a new
         branch, release/v<version>.

    It does not push. Push the branch, open a pull request and merge it.

    With -Tag, run on main after that pull request is merged and pulled:

      1. Checks the branch (main, equal to origin/main), a clean working tree and that the tag is
         new.
      2. Checks that Cargo.toml and README.md carry the version and the notes are dated and match.
      3. Creates the annotated tag v<version> on main.

    It does not push. Pushing the tag starts .github/workflows/release.yml, which builds the
    installer and creates the draft release with the notes as its text.

.PARAMETER Version
    The new version, X.Y.Z. Must be higher than the current one, or equal to it while that
    version has never been tagged (the first release).

.PARAMETER Tag
    Tag the merged release commit on main instead of preparing the release branch.

.PARAMETER Trailer
    Optional extra paragraph for the commit message (e.g. a Co-Authored-By line).

.EXAMPLE
    .\tools\new-release.ps1 -Version 1.1.0
    .\tools\new-release.ps1 -Version 1.1.0 -Tag
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Version,
    [switch]$Tag,
    [string]$Trailer
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TagName = "v$Version"
$Branch = "release/$TagName"
$NotesFile = "release-notes/$Version.md"

function Invoke-Git {
    & git @args
    if ($LASTEXITCODE -ne 0) { throw "git $($args -join ' ') failed" }
}

function Assert-TagIsNew {
    git rev-parse -q --verify "refs/tags/$TagName" *> $null
    if ($LASTEXITCODE -eq 0) { throw "tag $TagName already exists locally" }
    $remoteTag = git ls-remote --tags origin "refs/tags/$TagName"
    if ($LASTEXITCODE -ne 0) { throw "could not list the tags on origin" }
    if ($remoteTag) { throw "tag $TagName already exists on origin" }
}

function Get-CargoVersion {
    $toml = [IO.File]::ReadAllText((Join-Path $Root "Cargo.toml"))
    $found = [regex]::Match($toml, $script:versionPattern)
    if (-not $found.Success) { throw "could not read [workspace.package] version from Cargo.toml" }
    return $found.Groups[2].Value
}

function Get-GuideVersion([string]$Readme) {
    $found = [regex]::Matches($Readme, $script:guidePattern)
    if ($found.Count -ne 1) { throw "README.md must have one 'This guide covers **vX.Y.Z**' line, found $($found.Count)" }
    return $found[0].Groups[2].Value
}

$guidePattern = '(This guide covers \*\*v)(\d+\.\d+\.\d+)(\*\*)'
$versionPattern = '(?ms)(\[workspace\.package\].*?^version\s*=\s*")([^"]+)(")'

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "version must look like X.Y.Z (e.g. 1.0.0), got '$Version'" }

Push-Location $Root
try {
    $current = (git rev-parse --abbrev-ref HEAD).Trim()
    if ($current -ne "main") { throw "run this on main (current branch: $current)" }
    Invoke-Git fetch -q origin
    $behind = (git rev-list --count HEAD..origin/main).Trim()
    if ($behind -ne "0") { throw "main is $behind commit(s) behind origin/main; pull first" }

    if ($Tag) {
        Write-Host "[1/3] Checking the repository"
        $ahead = (git rev-list --count origin/main..HEAD).Trim()
        if ($ahead -ne "0") { throw "main has $ahead commit(s) that are not on origin/main; tag only what was merged" }
        $dirty = @(git status --porcelain --untracked-files=all)
        if ($dirty.Count -gt 0) { throw "the working tree has changes; tag a clean checkout of main" }
        Assert-TagIsNew

        Write-Host "[2/3] Checking the version and release notes"
        $cargo = Get-CargoVersion
        if ($cargo -ne $Version) { throw "Cargo.toml says $cargo, not $Version; merge the release pull request first" }
        $guide = Get-GuideVersion ([IO.File]::ReadAllText((Join-Path $Root "README.md")))
        if ($guide -ne $Version) { throw "README.md says the guide covers v$guide, not v$Version" }
        $changelog = [IO.File]::ReadAllText((Join-Path $Root "CHANGELOG.md"))
        if ($changelog -match ('(?m)^## v' + [regex]::Escape($Version) + ' - Unreleased')) {
            throw "the $Version changelog entry still says Unreleased"
        }
        & (Join-Path $PSScriptRoot "check-release-notes.ps1") -Version $Version

        Write-Host "[3/3] Tagging $TagName"
        Invoke-Git tag -a $TagName -m "Millivolt v$Version"

        Write-Host ""
        Write-Host "Ready. Push the tag to start the release workflow (draft release with $NotesFile as its text):" -ForegroundColor Green
        Write-Host "  git push origin $TagName"
        Write-Host "To undo before pushing: git tag -d $TagName"
        return
    }

    Write-Host "[1/4] Checking the repository"
    $allowed = @("CHANGELOG.md", $NotesFile)
    $other = @(git status --porcelain --untracked-files=all | ForEach-Object { $_.Substring(3).Trim('"') } |
        Where-Object { $allowed -notcontains $_ })
    if ($other.Count -gt 0) { throw "commit or stash other changes first:`n  $($other -join "`n  ")" }
    Assert-TagIsNew
    git rev-parse -q --verify "refs/heads/$Branch" *> $null
    if ($LASTEXITCODE -eq 0) { throw "branch $Branch already exists locally" }
    $remoteBranch = git ls-remote --heads origin "refs/heads/$Branch"
    if ($LASTEXITCODE -ne 0) { throw "could not list the branches on origin" }
    if ($remoteBranch) { throw "branch $Branch already exists on origin" }

    $cargoPath = Join-Path $Root "Cargo.toml"
    $toml = [IO.File]::ReadAllText($cargoPath)
    $currentVersion = Get-CargoVersion
    if ([version]$Version -lt [version]$currentVersion) { throw "$Version is lower than the current version $currentVersion" }
    if ([version]$Version -eq [version]$currentVersion) {
        $previous = git tag --list "v$currentVersion"
        if ($previous) { throw "$Version is already released; pick a higher version" }
    }

    $readmePath = Join-Path $Root "README.md"
    $readme = [IO.File]::ReadAllText($readmePath)
    $guideVersion = Get-GuideVersion $readme

    Write-Host "[2/4] Checking the release notes"
    $changelogPath = Join-Path $Root "CHANGELOG.md"
    if (Test-Path $changelogPath) {
        $changelog = [IO.File]::ReadAllText($changelogPath)
        # The lookahead keeps a Windows line ending (\r) out of the match and in the file.
        $unreleased = '(?m)^## v' + [regex]::Escape($Version) + ' - Unreleased(?=[ \t]*\r?$)'
        if ($changelog -match $unreleased) {
            $today = [DateTime]::Now.ToString("yyyy-MM-dd")
            $changelog = [regex]::new($unreleased).Replace($changelog, "## v$Version - $today", 1)
            [IO.File]::WriteAllText($changelogPath, $changelog, (New-Object Text.UTF8Encoding $false))
            Write-Host "      CHANGELOG.md: $Version dated $today"
        }
    }
    & (Join-Path $PSScriptRoot "check-release-notes.ps1") -Version $Version

    if ($currentVersion -ne $Version) {
        Write-Host "[3/4] Version $currentVersion -> $Version"
        $updated = [regex]::new($versionPattern).Replace($toml, "`${1}$Version`${3}", 1)
        [IO.File]::WriteAllText($cargoPath, $updated, (New-Object Text.UTF8Encoding $false))
        & cargo update --workspace --offline -q
        if ($LASTEXITCODE -ne 0) { throw "cargo update --workspace failed" }
    } else {
        Write-Host "[3/4] Version is already $Version"
    }
    if ($guideVersion -ne $Version) {
        $readme = [regex]::new($guidePattern).Replace($readme, "`${1}$Version`${3}", 1)
        [IO.File]::WriteAllText($readmePath, $readme, (New-Object Text.UTF8Encoding $false))
        Write-Host "      README.md: the guide covers v$Version (was v$guideVersion)"
    }

    Write-Host "[4/4] Committing on $Branch"
    Invoke-Git switch -q -c $Branch
    Invoke-Git add -- Cargo.toml Cargo.lock CHANGELOG.md README.md $NotesFile
    git diff --cached --quiet
    if ($LASTEXITCODE -eq 0) {
        Invoke-Git switch -q main
        Invoke-Git branch -q -D $Branch
        throw "nothing to commit: the notes and version are already on main; run with -Tag"
    }
    $message = @("-m", "chore(release): $TagName")
    if ($Trailer) { $message += @("-m", $Trailer) }
    Invoke-Git commit -q @message

    Write-Host ""
    Write-Host "Ready. Push the branch and open the release pull request:" -ForegroundColor Green
    Write-Host "  git push -u origin $Branch"
    Write-Host "  gh pr create --base main --head $Branch --title `"chore(release): $TagName`" --body-file $NotesFile"
    Write-Host "After merging it:"
    Write-Host "  git switch main; git pull; .\tools\new-release.ps1 -Version $Version -Tag"
    Write-Host "To undo before pushing (keeps the changes, uncommitted, on main):"
    Write-Host "  git reset -q --soft HEAD~1; git switch main; git branch -D $Branch"
}
finally {
    Pop-Location
}
