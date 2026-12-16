param([Parameter(Mandatory)][string]$Scenario)
$ErrorActionPreference = 'Stop'
if ($env:USERNAME -ne 'WDAGUtilityAccount' -or $PSScriptRoot -ne 'C:\Millivolt-test\input') {
    throw 'Only run this inside the generated Windows Sandbox.'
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
        if ([SetupDialog]::DismissPresentMon($p.Id)) { Report 'PresentMon unavailable offline (expected)' }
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
}

try {
    Report "Scenario: $Scenario"
    if ((Test-Path $dir) -or (Test-Path $key) -or (Test-Path $data)) { throw 'Expected a clean guest' }
    # NSIS shows a warning even with /S. Accept only the known offline warning
    # from this setup process. Leave all other dialogs to fail the timeout.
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
}
"@
    if ($Scenario -ne 'fresh') {
        if ($Scenario -in 'v1.0.0','v1.0.1') {
            $vc = Start-Process "$PSScriptRoot\vc.exe" -ArgumentList '/install /quiet /norestart' -Wait -PassThru
            if ($vc.ExitCode -notin 0,3010) { throw "Runtime failed ($($vc.ExitCode))" }
        }
        Install-Setup "$PSScriptRoot\$Scenario.exe"
    } else {
        Install-Setup "$PSScriptRoot\candidate.exe"
    }
    New-Item -ItemType Directory -Force $data | Out-Null
    Copy-Item "$PSScriptRoot\seed-settings.json" $settings
    $hash = (Get-FileHash $settings).Hash
    if ($Scenario -ne 'fresh') { Install-Setup "$PSScriptRoot\candidate.exe" }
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
