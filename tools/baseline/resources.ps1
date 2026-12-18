# Two observations of processes that are already running. Never start a workload.
param([ValidateRange(1,3600)][int]$Seconds = 30)
$ErrorActionPreference = 'Stop'
function Read-MillivoltCounters {
    Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "Name like 'millivolt%' OR Name like 'StreamDeck%' OR Name like 'PresentMon%' OR Name = 'm1_stock'"
}
function Get-MillivoltStorage {
    $path = Join-Path $env:LOCALAPPDATA 'Millivolt/benchmarks'
    if (Test-Path -LiteralPath $path) {
        (Get-ChildItem -LiteralPath $path -File -Recurse | Measure-Object Length -Sum).Sum
    }
}
$logical = (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors
$storage = Get-MillivoltStorage
$initial = @{}
foreach ($engine in Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine) {
    $initial[$engine.Name] = $engine
}
$before = @(Read-MillivoltCounters)
Start-Sleep -Seconds $Seconds
$after = @(Read-MillivoltCounters)
$final = Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine
$memory = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory)
$engines = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine)
$rows = foreach ($process in $after) {
    $previous = @($before | Where-Object { $_.IDProcess -eq $process.IDProcess -and $_.ElapsedTime -eq $process.ElapsedTime })
    $cpu = $io = $interval = $null
    if ($previous.Count -eq 1) {
        $interval = [long]$process.Timestamp_Sys100NS - [long]$previous[0].Timestamp_Sys100NS
        if ($interval -gt 0) {
            $cpu = 100.0 * ($process.PercentProcessorTime - $previous[0].PercentProcessorTime) / $interval / $logical
            $io = $process.IOWriteBytesPersec - $previous[0].IOWriteBytesPersec
        }
    }
    $pattern = "pid_$($process.IDProcess)_*"
    $peak = $null
    if ($interval -gt 0) {
        foreach ($engine in $final | Where-Object Name -Like $pattern) {
            $start = $initial[$engine.Name]
            if (!$start -or $engine.RunningTime -lt $start.RunningTime) { continue }
            $elapsed = [long]$engine.Timestamp_Sys100NS - [long]$start.Timestamp_Sys100NS
            if ($elapsed -le 0) { continue }
            $busy = 100.0 * ($engine.RunningTime - $start.RunningTime) / $elapsed
            if ($null -eq $peak -or $busy -gt $peak) { $peak = $busy }
        }
    }
    $gpu = $engines | Where-Object Name -Like $pattern | Measure-Object UtilizationPercentage -Maximum
    $vram = $memory | Where-Object Name -Like $pattern | Measure-Object DedicatedUsage -Sum
    [pscustomobject]@{
        'process' = $process.Name
        interval_s = $(if ($interval -gt 0) { $interval / 10000000.0 } else { $null })
        cpu_pct = $cpu
        busiest_gpu_engine_mean_pct = $peak
        private_working_set_bytes = $process.WorkingSetPrivate
        io_write_bytes = $io
        busiest_gpu_engine_pct_at_end = $(if ($gpu.Count) { $gpu.Maximum } else { $null })
        dedicated_gpu_bytes_at_end = $(if ($vram.Count) { $vram.Sum } else { $null })
    }
}
[pscustomobject]@{
    benchmark_bytes_before = $storage
    benchmark_bytes_after = Get-MillivoltStorage
    processes = @($rows)
} | ConvertTo-Json -Depth 4
