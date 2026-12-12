<#
.SYNOPSIS
    Checks that a Millivolt release has its release notes and a matching CHANGELOG.md entry.

.DESCRIPTION
    Every release needs (DEVELOPMENT.md section 6):

      - release-notes\<version>.md: the GitHub release text, with "##" section headings and no
        "#" title (GitHub already shows "Millivolt v<version>" above it);
      - a "## v<version> - YYYY-MM-DD" entry at the top of CHANGELOG.md with the same text, its
        headings one level smaller ("###").

    Fails if a file or the entry is missing, the entry is not the newest one, appears twice, has
    no valid date (a draft entry says "Unreleased"; tools\new-release.ps1 fills in the date), its
    text differs from the notes file, or the notes still hold a "<!-- DRAFT" line. Used by
    tools\new-release.ps1 and the release workflow.

.EXAMPLE
    .\tools\check-release-notes.ps1 -Version 1.0.0
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Version
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$NotesFile = "release-notes\$Version.md"
$NotesPath = Join-Path $Root $NotesFile
$ChangelogPath = Join-Path $Root "CHANGELOG.md"

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "version must look like X.Y.Z (e.g. 1.0.0), got '$Version'" }

# Lines without trailing whitespace and without leading/trailing blank lines.
function Get-TrimmedLines([string[]]$Lines) {
    $Lines = @($Lines | ForEach-Object { $_.TrimEnd() })
    $first = 0
    while ($first -lt $Lines.Count -and $Lines[$first] -eq "") { $first++ }
    $last = $Lines.Count - 1
    while ($last -ge $first -and $Lines[$last] -eq "") { $last-- }
    if ($last -lt $first) { return , @() }
    return , @($Lines[$first..$last])
}

function Read-Lines([string]$Path) {
    # ReadAllText reads UTF-8 (with or without a BOM).
    return , @(([IO.File]::ReadAllText($Path) -replace "`r`n", "`n") -split "`n")
}

if (-not (Test-Path $NotesPath)) { throw "$NotesFile is missing; write the release notes first (DEVELOPMENT.md section 6)" }
if (-not (Test-Path $ChangelogPath)) { throw "CHANGELOG.md is missing" }

$notes = Get-TrimmedLines (Read-Lines $NotesPath)
if ($notes.Count -eq 0) { throw "$NotesFile is empty" }
if ($notes[0] -match '^# ') { throw "$NotesFile starts with a '#' title; leave it out, GitHub shows the release title" }
$draft = @($notes | Where-Object { $_ -match '^\s*<!--\s*DRAFT' })
if ($draft.Count -gt 0) { throw "$NotesFile is still marked as a draft; finish it and remove the line: $($draft[0])" }

$log = Read-Lines $ChangelogPath
$entryHeadings = @(for ($i = 0; $i -lt $log.Count; $i++) { if ($log[$i] -match '^## ') { $i } })
if ($entryHeadings.Count -eq 0) { throw "CHANGELOG.md has no '## v$Version - YYYY-MM-DD' entry" }

$pattern = '^## v' + [regex]::Escape($Version) + ' - (\S.*?)\s*$'
$matching = @($entryHeadings | Where-Object { $log[$_] -match $pattern })
if ($matching.Count -eq 0) { throw "CHANGELOG.md has no '## v$Version - YYYY-MM-DD' entry" }
if ($matching.Count -gt 1) { throw "CHANGELOG.md has $($matching.Count) entries for $Version" }
if ($entryHeadings[0] -ne $matching[0]) { throw "the $Version entry is not the newest (top) entry in CHANGELOG.md" }

$null = $log[$matching[0]] -match $pattern
$date = $Matches[1]
$parsed = [DateTime]::MinValue
if (-not [DateTime]::TryParseExact($date, "yyyy-MM-dd", [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$parsed)) {
    throw "the $Version entry's date '$date' is not a YYYY-MM-DD date (tools\new-release.ps1 replaces 'Unreleased' with today's date)"
}

$start = $matching[0] + 1
$end = if ($entryHeadings.Count -gt 1) { $entryHeadings[1] - 1 } else { $log.Count - 1 }
$body = if ($end -ge $start) { Get-TrimmedLines $log[$start..$end] } else { , @() }
# The changelog entry's headings are one level smaller than the notes file's.
$body = @($body | ForEach-Object { if ($_ -match '^###+ ') { $_.Substring(1) } else { $_ } })

$count = [Math]::Max($notes.Count, $body.Count)
for ($i = 0; $i -lt $count; $i++) {
    $a = if ($i -lt $notes.Count) { $notes[$i] } else { "<end of file>" }
    $b = if ($i -lt $body.Count) { $body[$i] } else { "<end of entry>" }
    if ($a -cne $b) {
        throw ("CHANGELOG.md's $Version entry differs from $NotesFile at line $($i + 1) of the text:`n" +
            "  notes    : $a`n  changelog: $b")
    }
}

Write-Host "OK: $NotesFile and the CHANGELOG.md entry ($date) match"
