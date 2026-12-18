param([string]$Replay)
$ErrorActionPreference = 'Stop'
$revision = '1aeeeeb2a5ce42647b4f482ed0344b9510eafb2a'
$root = (Resolve-Path "$PSScriptRoot/../..").Path
if ($Replay) { $Replay = (Resolve-Path -LiteralPath $Replay).Path }
$oldTrace = $env:MILLIVOLT_REFERENCE_TRACE
Push-Location $root
try {
    $relative = "target/baseline-$([guid]::NewGuid().ToString('N'))"
    $dir = (New-Item -ItemType Directory -Path $relative).FullName
    git archive -o "$dir/source.tar" $revision
    if ($LASTEXITCODE) { throw 'Fetch the v1.1.0 history first.' }
    tar -xf "$dir/source.tar" -C $dir
    if ($LASTEXITCODE) { throw 'Archive extraction failed.' }
    git apply --directory=$relative tools/baseline/timing.patch
    if ($LASTEXITCODE) { throw 'Instrumentation patch failed.' }
    $engine = "$dir/crates/bench-engine"
    New-Item -ItemType Directory "$engine/examples" | Out-Null
    Copy-Item "$PSScriptRoot/replay.rs" "$engine/examples/replay.rs"
    Copy-Item "$PSScriptRoot/diagnostic.rs" "$engine/src/auto_tune/diagnostic.rs"
    Add-Content "$engine/src/auto_tune/recovery.rs" '
#[path = "diagnostic.rs"] pub mod diagnostic;'
    $common = @('--locked','--manifest-path',"$engine/Cargo.toml",'--target-dir',"$root/target/baseline-build")
    if (!$Replay) {
        $Replay = "$dir/mock.json"
        $env:MILLIVOLT_REFERENCE_TRACE = $Replay
        cargo test @common --lib memory_trials_measure_bandwidth_and_efficiency_keeps_stock_memory | Out-Host
        if ($LASTEXITCODE -or !(Test-Path $Replay)) { throw 'Mock capture failed.' }
        Write-Host "Mock trace saved to $Replay"
    }
    cargo run @common --example replay -- $Replay
    if ($LASTEXITCODE) { throw 'Replay failed.' }
} finally {
    $env:MILLIVOLT_REFERENCE_TRACE = $oldTrace
    Pop-Location
}
