param(
    [ValidateSet('development','regression','calibration','release')][string]$Suite='development',
    [ValidateRange(0,7999)][int]$Seed=0,
    [switch]$ExpectParity,
    [switch]$Adaptive,
    [string]$Trace
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/../..").Path
$ref='1aeeeeb2a5ce42647b4f482ed0344b9510eafb2a'
if ($Trace) { $Trace=(Resolve-Path -LiteralPath $Trace).Path }
Push-Location $root
$source=$null
try {
    $out=(New-Item -ItemType Directory -Force "target/simulation/$Suite").FullName
    $source=(New-Item -ItemType Directory "target/simulation/ref-$([guid]::NewGuid().ToString('N'))").FullName
    git archive -o "$source/reference.tar" $ref
    if ($LASTEXITCODE) { throw 'Fetch the v1.1.0 commit history first.' }
    tar -xf "$source/reference.tar" -C $source
    if ($LASTEXITCODE) { throw 'Cannot extract reference' }
    $example='crates/bench-engine/examples/search_adapter.rs'
    New-Item -ItemType Directory -Force "$source/crates/bench-engine/examples" | Out-Null
    Copy-Item tools/simulation/frozen.rs "$source/$example" -Force
    cargo build --locked --manifest-path "$source/Cargo.toml" --target-dir "$root/target/simulation/frozen" -p millivolt-bench-engine --example search_adapter
    if ($LASTEXITCODE) { throw 'Cannot build frozen policy' }
    # Share the workspace build with the curve checker. Only the frozen policy needs isolation.
    cargo build --locked --target-dir "$root/target" -p millivolt-bench-engine --example search_adapter --example curve_check
    if ($LASTEXITCODE) { throw 'Cannot build current policy and curve checker' }
    node tools/simulation/curves.mjs $Suite | & "$root/target/debug/examples/curve_check.exe"
    if ($LASTEXITCODE) { throw 'Adaptive curve invariants failed' }
    $head=git rev-parse HEAD
    if ($LASTEXITCODE) { throw 'Missing working revision' }
    $options=@()
    if ($ExpectParity) { $options+='--parity' }
    if ($Adaptive) { $options+='--adaptive' }
    if ($Trace) { $options+=@('--trace',$Trace) }
    node tools/simulation/run.mjs $Suite $Seed $ref $head @options
    if ($LASTEXITCODE) { throw 'Comparison failed' }
    Write-Host "Reports in $out"
} finally {
    Pop-Location
    if ($source -and (Split-Path $source -Parent) -eq (Join-Path $root 'target\simulation') -and
        (Split-Path $source -Leaf) -match '^ref-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $source -Recurse -Force
    }
}
