# Run from the host. Never execute an installer here.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [string[]]$UpgradeFrom = @('latest'),
    [switch]$FreshOnly,
    [switch]$PrepareOnly
)
$ErrorActionPreference = 'Stop'
if (!$PrepareOnly) { Get-Command wsb.exe | Out-Null }
$root = [IO.Path]::GetFullPath("$PSScriptRoot\..\..\target\sandbox\$([guid]::NewGuid())")
$inputDir = (New-Item -ItemType Directory -Path "$root\input" -Force).FullName
Copy-Item "$PSScriptRoot\guest.ps1","$PSScriptRoot\seed-settings.json" $inputDir
Copy-Item "$PSScriptRoot\..\..\apps\streamdeck-plugin\version.txt" $inputDir
$setup = Get-Item -LiteralPath $Installer
if ($setup.Extension -ne '.exe' -or $setup.VersionInfo.ProductVersion -notmatch '^\d+\.\d+\.\d+$') {
    throw 'Expected a versioned Millivolt installer.'
}
Copy-Item -LiteralPath $setup.FullName -Destination "$inputDir\candidate.exe"
Write-Host "Candidate v$($setup.VersionInfo.ProductVersion) SHA256 $((Get-FileHash "$inputDir\candidate.exe").Hash)"
Write-Host "Sandbox files: $root"

function Invoke-Scenario([string]$Name) {
    $out = (New-Item -ItemType Directory -Path "$root\$Name").FullName
    $config = @"
<Configuration>
  <VGpu>Disable</VGpu>
  <Networking>Disable</Networking>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$([Security.SecurityElement]::Escape($inputDir))</HostFolder>
      <SandboxFolder>C:\Millivolt-test\input</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
    <MappedFolder>
      <HostFolder>$([Security.SecurityElement]::Escape($out))</HostFolder>
      <SandboxFolder>C:\Millivolt-test\results</SandboxFolder>
      <ReadOnly>false</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\Millivolt-test\input\guest.ps1 $Name</Command>
  </LogonCommand>
</Configuration>
"@
    $config | Set-Content "$root\$Name.wsb" -Encoding UTF8
    if ($PrepareOnly) { return }
    Write-Host "Testing $Name"
    $session = wsb.exe start --config ($config -replace '\r?\n','') --raw | ConvertFrom-Json
    if ($LASTEXITCODE -or !$session.Id) { throw 'Windows Sandbox failed to start.' }
    try {
        wsb.exe connect --id $session.Id
        if ($LASTEXITCODE) { throw 'Could not open the Sandbox session.' }
        $deadline = (Get-Date).AddMinutes(10)
        while (!(Test-Path "$out\done")) {
            if ((Get-Date) -gt $deadline) { throw "Sandbox timeout. See $out" }
            Start-Sleep -Seconds 1
        }
        Get-Content "$out\report.txt" | Write-Host
        if ((Get-Content "$out\done" -Raw).Trim() -ne 'PASS') { throw "Failed: $Name" }
    } finally {
        wsb.exe stop --id $session.Id
        if ($LASTEXITCODE) { Write-Warning "Check Sandbox $($session.Id) manually." }
    }
}

Invoke-Scenario fresh
if ($FreshOnly) { return }
foreach ($tag in $UpgradeFrom) {
    if ($tag -cnotmatch '^(latest|v\d+\.\d+\.\d+)$') { throw "Invalid release: $tag" }
    $endpoint = if ($tag -eq 'latest') { 'latest' } else { "tags/$tag" }
    $release = Invoke-RestMethod "https://api.github.com/repos/Gimbuhh/Millivolt/releases/$endpoint"
    $name = $release.tag_name
    if ($name -cnotmatch '^v\d+\.\d+\.\d+$') { throw "Unexpected tag: $name" }
    $version = $name.Substring(1)
    if ([version]$version -ge [version]$setup.VersionInfo.ProductVersion) {
        throw "Specify an older -UpgradeFrom tag. $name is not older than the candidate."
    }
    $assets = @($release.assets | Where-Object { $_.name -in "Millivolt-Setup-$version.exe","Millivolt-Setup-$name.exe" })
    if ($assets.Count -ne 1 -or $assets[0].digest -notmatch '^sha256:[a-f0-9]{64}$') {
        throw "Missing or ambiguous installer or SHA256 for $name"
    }
    $previous = "$inputDir\$name.exe"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest $assets[0].browser_download_url -UseBasicParsing -OutFile $previous
    if ("sha256:$((Get-FileHash $previous).Hash)" -ne $assets[0].digest) { throw "Digest mismatch for $name" }
    if ($version -in '1.0.0','1.0.1' -and !(Test-Path "$inputDir\vc.exe")) {
        Invoke-WebRequest https://aka.ms/vs/17/release/vc_redist.x64.exe -UseBasicParsing -OutFile "$inputDir\vc.exe"
        $sig = Get-AuthenticodeSignature "$inputDir\vc.exe"
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
            throw 'Invalid Microsoft runtime signature.'
        }
    }
    Invoke-Scenario $name
}
