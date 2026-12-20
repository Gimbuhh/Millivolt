$ErrorActionPreference = 'Stop'
$report = & "$PSScriptRoot/run.ps1" | Out-String | ConvertFrom-Json
$total = ($report.stage_ms.psobject.Properties.Value | Measure-Object -Sum).Sum
if ($report.stock_warmup.ms -ne 30000 -or $total -ne $report.accounted_ms -or $report.results.Count -ne 2 -or
    $report.first_verified_ms -le 0 -or $report.first_verified_ms -ge $total -or
    !($report.trials | Where-Object first_same_settings)) { throw 'Mock report mismatch' }

$root = (Resolve-Path "$PSScriptRoot/../../target").Path
$dir = New-Item -ItemType Directory -Path "$root/check-$([guid]::NewGuid().ToString('N'))"
$session = Join-Path $dir.FullName 'session.json'
@"
{
  "status":{"state":"completed"}, "definition":{"mode":"workload","scene":"cold_current"},
  "results":[{"profile":{"id":"stock"},"runs":[
    {"thermally_settled":true,"metrics":{"frames":99,"duration_s":1,"avg_fps":99,"avg_gpu_w":201}},
    {"thermally_settled":true,"metrics":{"frames":101,"duration_s":1,"avg_fps":101}},
    {"thermally_settled":false,"metrics":{"frames":1,"duration_s":1,"avg_fps":1}}
  ]}]
}
"@ | Set-Content $session -Encoding ascii
$row = (& "$PSScriptRoot/repeatability.ps1" $session | ConvertFrom-Json).profiles[0]
if ($row.included -ne 2 -or $row.excluded -ne 1 -or $null -ne $row.watts_cv_pct -or
    [math]::Abs($row.fps_cv_pct - [math]::Sqrt(2)) -gt 0.000001) { throw 'Variation mismatch' }
if ($row.diagnostic_including_unsettled.included -ne 3 -or
    $null -ne $row.estimated_joules_per_frame_cv_pct) { throw 'Diagnostic filter mismatch' }
$fixture = Get-Content -Raw $session | ConvertFrom-Json
$fixture.results[0].runs[1].metrics | Add-Member -NotePropertyName avg_gpu_w -NotePropertyValue 201
$fixture | ConvertTo-Json -Depth 8 | Set-Content $session -Encoding ascii
$row = (& "$PSScriptRoot/repeatability.ps1" $session | ConvertFrom-Json).profiles[0]
if ([math]::Abs($row.estimated_joules_per_frame_cv_pct - [math]::Sqrt(2)) -gt 0.000001) {
    throw 'Energy variation mismatch'
}
foreach ($run in $fixture.results[0].runs) { $run.thermally_settled = $false }
$fixture | ConvertTo-Json -Depth 8 | Set-Content $session -Encoding ascii
$row = (& "$PSScriptRoot/repeatability.ps1" $session | ConvertFrom-Json).profiles[0]
if ($row.included -ne 0 -or $null -ne $row.fps_cv_pct -or
    $row.diagnostic_including_unsettled.included -ne 3) { throw 'Unsettled runs leaked into calibration' }
Write-Host 'Reference replay and repeatability checks passed.'
