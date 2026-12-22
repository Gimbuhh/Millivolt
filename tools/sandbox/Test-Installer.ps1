# Run from the host. Never execute an installer here.
# The exception is -OnRunner, for release.yml: a GitHub-hosted runner is a throwaway PC, so the
# scenario runs directly on it, once per runner.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [string[]]$UpgradeFrom = @('latest'),
    [switch]$FreshOnly,
    [switch]$PrepareOnly,
    [ValidateSet('fresh', 'upgrade')][string]$OnRunner
)
$ErrorActionPreference = 'Stop'
if ($OnRunner) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
        throw '-OnRunner installs Millivolt on this PC. It is only for GitHub-hosted runners.'
    }
    if ($OnRunner -eq 'upgrade' -and $UpgradeFrom.Count -ne 1) { throw 'A runner tests one upgrade.' }
    $root = 'C:\Millivolt-test'
} else {
    if (!$PrepareOnly) { Get-Command wsb.exe | Out-Null }
    $root = [IO.Path]::GetFullPath("$PSScriptRoot\..\..\target\sandbox\$([guid]::NewGuid())")
}
$inputDir = (New-Item -ItemType Directory -Path "$root\input" -Force).FullName
Copy-Item "$PSScriptRoot\guest.ps1","$PSScriptRoot\seed-settings.json" $inputDir
Copy-Item "$PSScriptRoot\..\..\apps\streamdeck-plugin\version.txt" $inputDir
$setup = Get-Item -LiteralPath $Installer
if ($setup.Extension -ne '.exe' -or $setup.VersionInfo.ProductVersion -notmatch '^\d+\.\d+\.\d+$') {
    throw 'Expected a versioned Millivolt installer.'
}
Copy-Item -LiteralPath $setup.FullName -Destination "$inputDir\candidate.exe"
Write-Host "Candidate v$($setup.VersionInfo.ProductVersion) SHA256 $((Get-FileHash "$inputDir\candidate.exe").Hash)"
Write-Host "Test files: $root"

# Runners have the Visual C++ runtime, which hides a program that needs it (as v1.0.0 and v1.0.1
# did). Take it away, and check that Windows can't find it. The *_clr0400 files belong to .NET.
function Hide-VisualCppRuntime {
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot;$env:SystemRoot\System32\Wbem;$PSHOME"
    Get-ChildItem "$env:SystemRoot\System32\*" -Include vcruntime140*.dll,msvcp140*.dll,concrt140*.dll,vccorlib140*.dll -Exclude *clr0400* |
        Rename-Item -NewName { "$($_.Name).hidden" }
    $kernel = Add-Type -PassThru -Namespace Millivolt -Name Kernel -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibrary(string name);
'@
    if ($kernel::LoadLibrary('vcruntime140.dll') -ne [IntPtr]::Zero) { throw 'The Visual C++ runtime is still available.' }
}

function Invoke-OnRunner([string]$Name) {
    $out = (New-Item -ItemType Directory -Path "$root\results").FullName
    Hide-VisualCppRuntime
    Remove-Item Env:GH_TOKEN -ErrorAction SilentlyContinue
    Write-Host "Testing $Name on $((Get-CimInstance Win32_OperatingSystem).Caption)"
    $guest = Start-Process powershell.exe -PassThru -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File $inputDir\guest.ps1 $Name"
    $finished = $guest.WaitForExit(600000)
    if (Test-Path "$out\report.txt") { Get-Content "$out\report.txt" -Encoding UTF8 | Write-Host }
    if ($finished -and (Test-Path "$out\done") -and (Get-Content "$out\done" -Raw).Trim() -eq 'PASS') { return }
    foreach ($log in Get-ChildItem "$env:ProgramData\Millivolt\logs" -File -ErrorAction SilentlyContinue) {
        Write-Host "--- $($log.Name)"
        Get-Content $log.FullName -Tail 40 | Write-Host
    }
    if (!$finished) { throw "Timeout: $Name" }
    throw "Failed: $Name"
}

function Invoke-Scenario([string]$Name) {
    if ($OnRunner) { Invoke-OnRunner $Name; return }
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

if ($OnRunner -ne 'upgrade') { Invoke-Scenario fresh }
if ($FreshOnly -or $OnRunner -eq 'fresh') { return }
$api = 'https://api.github.com/repos/Gimbuhh/Millivolt/releases'
# Runners share IP addresses, and with them GitHub's limit for requests without a token.
$headers = if ($env:GH_TOKEN) { @{ Authorization = "Bearer $env:GH_TOKEN" } } else { @{} }
foreach ($tag in $UpgradeFrom) {
    if ($tag -cnotmatch '^(latest|previous|v\d+\.\d+\.\d+)$') { throw "Invalid release: $tag" }
    if ($tag -eq 'previous') {
        # The newest published release older than the candidate, even when the candidate is out.
        $release = (Invoke-RestMethod "${api}?per_page=100" -Headers $headers) |
            Where-Object { !$_.draft -and !$_.prerelease -and $_.tag_name -cmatch '^v\d+\.\d+\.\d+$' } |
            Where-Object { [version]$_.tag_name.Substring(1) -lt [version]$setup.VersionInfo.ProductVersion } |
            Sort-Object { [version]$_.tag_name.Substring(1) } | Select-Object -Last 1
        if (!$release) { throw 'No older release to upgrade from.' }
    } else {
        $endpoint = if ($tag -eq 'latest') { 'latest' } else { "tags/$tag" }
        $release = Invoke-RestMethod "$api/$endpoint" -Headers $headers
    }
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
