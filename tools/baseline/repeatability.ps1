param([Parameter(Mandatory)][string]$Session)
$ErrorActionPreference = 'Stop'
$data = Get-Content -LiteralPath $Session -Raw -Encoding UTF8 | ConvertFrom-Json
if ($data.status.state -ne 'completed' -or $data.definition.mode -ne 'workload') {
    throw 'Select a completed built-in benchmark session.'
}
function Get-SampleVariation($runs, $metric) {
    if ($runs.Count -lt 2) { return $null }
    $values = [Collections.Generic.List[double]]::new()
    foreach ($run in $runs) {
        if ($metric -eq 'joules_per_frame') {
            if (!($run.metrics.avg_gpu_w -gt 0) -or !($run.metrics.avg_fps -gt 0)) { return $null }
            # v1.1.0 stores an arithmetic sample mean. This is a legacy estimate.
            $value = $run.metrics.avg_gpu_w / $run.metrics.avg_fps
        } else {
            $value = $run.metrics.$metric
        }
        if (!($value -gt 0) -or [double]::IsInfinity($value)) { return $null }
        $values.Add($value)
    }
    $mean = ($values | Measure-Object -Average).Average
    $sum = 0.0
    foreach ($value in $values) { $sum += ($value - $mean) * ($value - $mean) }
    100 * [math]::Sqrt($sum / ($values.Count - 1)) / $mean
}
function Get-VariationReport($result, $runs) {
    [pscustomobject]@{
        profile = $result.profile.id
        unstable = [bool]$result.unstable
        excluded = $result.runs.Count - $runs.Count
        included = $runs.Count
        fps_cv_pct = Get-SampleVariation $runs avg_fps
        low_cv_pct = Get-SampleVariation $runs one_pct_low_fps
        watts_cv_pct = Get-SampleVariation $runs avg_gpu_w
        clock_cv_pct = Get-SampleVariation $runs avg_gpu_clock_mhz
        estimated_joules_per_frame_cv_pct = Get-SampleVariation $runs joules_per_frame
    }
}
$rows = foreach ($result in $data.results) {
    $complete = @($result.runs | Where-Object { $_.metrics.frames -gt 0 -and $_.metrics.duration_s -gt 0 })
    if ($result.unstable) { $complete = @() }
    $settled = @($complete | Where-Object { $_.thermally_settled -eq $true })
    $row = Get-VariationReport $result $settled
    # Keep the as-run distribution distinct from the thermal calibration set.
    $row | Add-Member -NotePropertyName diagnostic_including_unsettled -NotePropertyValue (Get-VariationReport $result $complete)
    $row
}
[pscustomobject]@{
    scene = $data.definition.scene
    workload = $data.definition.workload
    profiles = @($rows)
} | ConvertTo-Json -Depth 4
