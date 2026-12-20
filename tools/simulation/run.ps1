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
try {
    $out=(New-Item -ItemType Directory -Force "target/simulation/$Suite").FullName
    $source=(New-Item -ItemType Directory "target/simulation/ref-$([guid]::NewGuid().ToString('N'))").FullName
    git archive -o "$out/reference.tar" $ref
    if ($LASTEXITCODE) { throw 'Fetch the v1.1.0 commit history first.' }
    tar -xf "$out/reference.tar" -C $source
    if ($LASTEXITCODE) { throw 'Cannot extract reference' }
    $example='crates/bench-engine/examples/search_adapter.rs'
    New-Item -ItemType Directory -Force "$source/crates/bench-engine/examples" | Out-Null
    Copy-Item tools/simulation/frozen.rs "$source/$example" -Force
    foreach ($side in 'frozen','current') {
        $base=if ($side -eq 'frozen') { $source } else { $root }
        cargo build --locked --manifest-path "$base/Cargo.toml" --target-dir "$root/target/simulation/$side" -p millivolt-bench-engine --example search_adapter
        if ($LASTEXITCODE) { throw "Cannot build $side policy" }
    }
    cargo build --locked -p millivolt-bench-engine --example curve_check
    if ($LASTEXITCODE) { throw 'Cannot build curve checker' }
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
} finally { Pop-Location }
