# M1 development reference

The [roadmap](../../docs/planning/v1.2.0/roadmap.md) uses published v1.1.0 for comparisons. Its bench-engine tree matches main at 82eb049, including the v1.1.1 fixes elsewhere. Keep the release tag history available locally. No script here starts a GPU workload, changes profiles or installs software.

## Reproduce the search

Run from the repository root in PowerShell.

```powershell
./tools/baseline/check.ps1
./tools/baseline/run.ps1
./tools/baseline/run.ps1 -Replay <path-to-mock.json>
```

Each invocation extracts commit 1aeeeeb2a5ce42647b4f482ed0344b9510eafb2a into a fresh ignored target directory. Only that copy receives the timing patch and diagnostic module. Build products share target/baseline-build. The default mock uses the original memory sweep test, including Stock, all three goals and a virtual clock. Keep traces local because they include device information and profile settings.

The recorder writes a new file at MILLIVOLT_REFERENCE_TRACE for a completed uninterrupted search. The wrapper sets this variable only for the mock and restores it afterwards. Replay reconstructs the original search from its Stock measurements, curve and goal selection. It checks each requested trial before consuming evidence and requires the same final recommendations. It cannot infer unmeasured settings from Past runs.

Stage times include trial setup and cleanup. Stock benchmark and screening are separate. Warm-up is included in benchmark time and reported separately with its settling flag. A null warm-up means there is no completed warm-up interval. Accounted time excludes work outside those intervals, including final restoration. The first matching settings index is one-based. Verification and comparison may deliberately revisit the same settings. The mock clock accounted for 1,996,001 ms with the first verified result at 1,593,751 ms. These are regression observations only.

## Measure the baseline

```powershell
./tools/baseline/resources.ps1 -Seconds 30
./tools/baseline/repeatability.ps1 -Session <path-to-session.json>
```

The sampler separates processes, normalizes CPU to logical processors and reports process I/O writes, which can include pipes. It reports the largest interval mean across matching GPU engines and a separate endpoint reading. Memory readings are endpoint samples. Engines without both observations are omitted. Record the state and build separately. Follow the [resource matrix](../../docs/planning/v1.2.0/resources.md) for controlled comparisons.

The session tool calculates sample standard deviation divided by mean as a percentage per profile within one completed built-in session. It excludes unstable profiles, unsettled runs and empty measurements. A missing metric or fewer than two included runs leaves that coefficient null. Verify driver, build and test conditions separately. Two saved Standard visible Cold Current sessions had only 2 eligible runs out of 33, both for one tuned profile. Neither supplied a settled Stock pair. Do not calibrate against these sessions.

The nested `diagnostic_including_unsettled` report measures the complete series including timeouts. Keep it separate from calibration. Energy per frame uses the v1.1.0 mean watts divided by FPS. M3 uses time-integrated power.

## M1 outcome

The [approved live reference](../../docs/hardware-records.md#m1-live-reference-2026-12-16) replayed successfully. See [Stock repeatability and resources](../../docs/hardware-records.md#m1-stock-repeatability-and-resources-2026-12-16) for the two Stock series and resource observations. Keep the historical 49:18 run separate. No thresholds are frozen.

The private evidence is under `_local/m1`. The reference directory contains the original trace and replay. The Stock directory contains the controller source, the patch against the instrumented extraction, the Stock measurement module, raw samples and reports. The extended subdirectory changes the run count and warm-up ceiling. These files stay local. The offline checks never launch the controller.

## M3 paired Stock calibration

Run `python tools/baseline/paired_stock.py _local/m3` from the repository root. This offline analysis reads the two private runner logs, metric files and scored telemetry for runs 1 to 3 in that directory and 4 to 12 in its `continued` subdirectory. It preserves the preselected groups of three even if a member fails validation. A null verdict means the comparison lacks usable evidence. See [the results](../../docs/hardware-records.md#m3-stock-calibration-2026-12-16).
