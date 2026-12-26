param([Parameter(Mandatory)][string]$Scenario)
$ErrorActionPreference = 'Stop'
$onRunner = $env:GITHUB_ACTIONS -eq 'true' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted'
if (($env:USERNAME -ne 'WDAGUtilityAccount' -and !$onRunner) -or $PSScriptRoot -ne 'C:\Millivolt-test\input') {
    throw 'Only run this inside the generated Windows Sandbox or on a GitHub-hosted runner.'
}
$out = 'C:\Millivolt-test\results'
$dir = "$env:ProgramFiles\Millivolt"
$key = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Millivolt'
$data = "$env:LOCALAPPDATA\Millivolt"
$settings = "$data\settings.json"
function Report($line) { Add-Content "$out\report.txt" $line -Encoding UTF8 }

function Install-Setup($file) {
    $version = (Get-Item $file).VersionInfo.ProductVersion
    Report "Installing $file ($version)"
    $p = Start-Process $file -ArgumentList '/S' -PassThru
    while (!$p.WaitForExit(500)) {
        if (!$onRunner -and [SetupDialog]::DismissPresentMon($p.Id)) { Report 'PresentMon unavailable offline (expected)' }
        $message = [SetupDialog]::Message($p.Id)
        if ($message -and ($onRunner -or !$message.StartsWith('PresentMon could not'))) { throw "Setup stopped: $message" }
    }
    if ($p.ExitCode) { throw "Setup failed ($($p.ExitCode))" }
    if ((Get-ItemProperty $key).DisplayVersion -ne $version) { throw 'Incorrect installed version' }
    $service = Get-Service MillivoltHwService
    Report "Service: $($service.Status) ($($service.StartType))"
    if ($service.Status -ne 'Running' -or $service.StartType -ne 'Automatic') { throw 'Service failure' }
    foreach ($exe in 'millivolt','millivolt-cli','millivolt-bench','millivolt-hw-service','millivolt-overlay') {
        $product = (Get-Item "$dir\$exe.exe").VersionInfo.ProductVersion
        Report "$exe $product"
        if ($version -ne '1.0.0' -and $product -ne $version) { throw "Version mismatch: $exe" }
    }
    # A runner is online, so setup's PresentMon download has to work there.
    if ($onRunner) {
        $presentMon = Get-Service PresentMonSharedService -ErrorAction SilentlyContinue
        Report "PresentMon service: $($presentMon.Status)"
        if ($presentMon.Status -ne 'Running') { throw 'PresentMon is not running' }
    }
}

try {
    Report "Scenario: $Scenario"
    if ((Test-Path $dir) -or (Test-Path $key) -or (Test-Path $data)) { throw 'Expected a clean guest' }
    # NSIS shows messages even with /S. Accept only the known offline warning
    # from this setup process. Any other message fails the test.
    Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class SetupDialog {
    delegate bool Callback(IntPtr window, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr window, Callback callback, IntPtr param);
    [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr window, out int pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint msg, IntPtr w, IntPtr l);
    public static bool DismissPresentMon(int pid) {
        bool clicked = false;
        EnumWindows((window, param) => {
            int owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != pid) return true;
            IntPtr ok = IntPtr.Zero;
            bool expected = false;
            EnumChildWindows(window, (child, data) => {
                var text = new StringBuilder(512);
                GetWindowText(child, text, text.Capacity);
                if (text.ToString() == "OK") ok = child;
                if (text.ToString().StartsWith("PresentMon could not be installed right now")) expected = true;
                return true;
            }, IntPtr.Zero);
            if (expected && ok != IntPtr.Zero) clicked = PostMessage(ok, 0x00F5, IntPtr.Zero, IntPtr.Zero);
            return !clicked;
        }, IntPtr.Zero);
        return clicked;
    }
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int length);
    // The text of a message box this process shows, or null.
    public static string Message(int pid) {
        string message = null;
        EnumWindows((window, param) => {
            int owner;
            GetWindowThreadProcessId(window, out owner);
            var name = new StringBuilder(32);
            GetClassName(window, name, name.Capacity);
            if (owner != pid || !IsWindowVisible(window) || name.ToString() != "#32770") return true;
            EnumChildWindows(window, (child, data) => {
                var text = new StringBuilder(1024);
                GetWindowText(child, text, text.Capacity);
                if (message == null || text.Length > message.Length) message = text.ToString();
                return true;
            }, IntPtr.Zero);
            return false;
        }, IntPtr.Zero);
        return message;
    }
}
"@
    if ($Scenario -ne 'fresh') {
        if ($Scenario -in 'v1.0.0','v1.0.1') {
            $vc = Start-Process "$PSScriptRoot\vc.exe" -ArgumentList '/install /quiet /norestart' -Wait -PassThru
            if ($vc.ExitCode -notin 0,3010) { throw "Runtime failed ($($vc.ExitCode))" }
        }
        Install-Setup "$PSScriptRoot\$Scenario.exe"
    } else {
        $storage = "$env:ProgramData\Millivolt"
        $record = "$storage\state\components\tuner-active.json"
        New-Item -ItemType Directory -Path (Split-Path $record) -Force | Out-Null
        $fake = '{"schema_version":1,"active":{"version":"9.9.9","sha256":"' + ('a' * 64) + '"}}'
        Set-Content -LiteralPath $record -Value $fake -Encoding ASCII
        Install-Setup "$PSScriptRoot\candidate.exe"
        if ((Test-Path $record) -and (Get-Content $record -Raw).Contains('9.9.9')) { throw 'Untrusted tuner record survived setup' }
        if (!(Get-ChildItem "$env:ProgramData\Millivolt.untrusted.*" -Directory)) { throw 'Original storage was not preserved' }
    }
    New-Item -ItemType Directory -Force $data | Out-Null
    Copy-Item "$PSScriptRoot\seed-settings.json" $settings
    $hash = (Get-FileHash $settings).Hash
    if ($Scenario -ne 'fresh') {
        $marker = "$env:ProgramData\Millivolt\state\upgrade-check.txt"
        Set-Content $marker 'preserve' -Encoding ASCII
        & icacls.exe $marker /setowner '*S-1-5-32-544' | Out-Null
        if ($LASTEXITCODE) { throw 'Could not prepare upgrade check' }
        Install-Setup "$PSScriptRoot\candidate.exe"
        if ((Get-Content $marker -Raw).Trim() -ne 'preserve') { throw 'Trusted state lost on upgrade' }
    }
    $clients = 1..2 | ForEach-Object {
        Start-Process "$dir\millivolt-cli.exe" -ArgumentList 'service-state' -PassThru -WindowStyle Hidden
    }
    foreach ($client in $clients) {
        if (!$client.WaitForExit(15000) -or $client.ExitCode) { throw 'Concurrent service-state request failed' }
    }
    Report 'Storage and concurrent service clients passed'
    if ((Get-FileHash $settings).Hash -ne $hash) { throw 'Setup changed settings' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    foreach ($plugin in 'io.github.gimbuhh.millivolt','Millivolt-MK2') {
        $zip = [IO.Compression.ZipFile]::OpenRead("$dir\$plugin.streamDeckPlugin")
        try {
            $entry = $zip.Entries | Where-Object FullName -like '*.sdPlugin/manifest.json'
            $reader = [IO.StreamReader]::new($entry.Open())
            try { $actual = ($reader.ReadToEnd() | ConvertFrom-Json).Version } finally { $reader.Dispose() }
            Report "$plugin $actual"
            if ($actual -ne (Get-Content "$PSScriptRoot\version.txt" -Raw).Trim()) { throw 'Plugin version mismatch' }
        } finally { $zip.Dispose() }
    }
    Report 'Removing Millivolt with default options'
    $un = Start-Process "$dir\uninstall.exe" -ArgumentList '/S' -Wait -PassThru
    if ($un.ExitCode -or (Test-Path $key) -or (Test-Path $dir) -or (Get-Service MillivoltHwService -ErrorAction SilentlyContinue)) {
        throw 'Uninstall failed or left app files, registration or service behind'
    }
    if ((Get-FileHash $settings).Hash -ne $hash) { throw 'Uninstall changed settings' }
    Report 'PASS'
    $status = 'PASS'
} catch {
    Report "$_ $($_.ScriptStackTrace)"
    $status = 'FAIL'
}
Set-Content "$out\status.tmp" $status
Rename-Item "$out\status.tmp" done
