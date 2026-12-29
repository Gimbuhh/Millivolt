# Hardware Records

Run-by-run logs and measurement tables from the reference machine, kept as evidence for [hardware-notes.md](hardware-notes.md). The facts that code depends on are stated there; this file keeps the detail behind them. Entries are moved here unchanged and are not updated afterwards.

Reference machine: RTX 5070 Ti (MSI, 300 W limit), Ryzen 7 9800X3D, Windows 11 build 26300, NVIDIA driver 621.47 (`32.0.16.2147`) unless noted.

## Auto-tune live runs

The v1.1 live Auto-tune runs on the reference card, each approved by the maintainer. The v1.2.0 runs are under [M1 live reference](#m1-live-reference-2026-12-16), [M12 live validation](#m12-live-validation-2026-12-18) and [M12 Adaptive search runs](#m12-adaptive-search-runs-2026-12-18).

**First run** (2026-12-12, reference RTX 5070 Ti, driver 621.47, the build before the changes below). It took about 55 minutes, left the card at Stock with the everyday profile unchanged, and Safe Mode stayed Normal. No reset counted against the everyday profile.

* **Stock:** 564.9 FPS at 297.8 W in the benchmark, sustained 2692 MHz. Detected memory limit +3000 MHz.
* **Voltage at 2692 MHz** (1-minute screening): 950 mV 602.5 FPS / 264.8 W, 900 mV 609.6 / 237.9, 850 mV 612.1 / 215.4, 825 mV 612.4 / 205.3, 800 mV 612.3 / 196.3. 775 mV failed, then 795 mV failed its margin check while 800 mV had passed: the boundary is noisy, which the margin covers. Both failures ended the workload within 15 s, and the service logged no driver reset for either. 815 mV passed.
* **The reading after a failure was off:** 815 mV right after the 795 mV failure drew 232.7 W, against 205.3 W at 825 mV, at the same FPS. Cause unknown. Auto-tune no longer ranks the margin point when earlier readings at that clock exist.
* **Clock search:** 815 mV / 2782 MHz failed with the run's only logged driver reset (22:34:43). Then each probe passed: 840/2782, 865/2842, 890/2902, 915/2962, 940/3022. Their margin points: 865 mV / 2752 MHz 627.1 FPS / 227.8 W, 890/2812 634.8 / 237.4, 915/2872 646.1 / 260.5, 940/2932 655.3 / 281.3, 965/2992 663.1 / 288.7. The search stopped at the 300 MHz boost limit.
* **Memory** at 965 mV / 2992 MHz: every offset from +500 to +3000 MHz passed, at 664.1–665.2 FPS, against 663.1 FPS at Stock memory. The offset was applied (`nvidia-smi` memory clock 15001 MHz at +1000, 14001 MHz at Stock). **Cold Current's frame rate doesn't follow the memory clock.**
* **Verification and comparisons** of 965 mV / 2992 MHz: 10 minutes passed at 661.2 FPS / 293.7 W, drawing up to 303 W at 2955 MHz. Benchmarks 605.2 FPS / 297.6 W and 604.8 / 297.8, against Stock 564.9 / 297.8. The second passed the old "no more power than Stock" rule by 0.06 W.
* **Screening reads higher than the benchmark:** the same profile scored 663 FPS in screening and 605 in the benchmark. The old ranking compared screening points with Stock's benchmark, which inflated every gain and made Balanced (four times the FPS gain plus the power saving) pick the point at the power limit.
* **Run-to-run spread:** six trials of one profile read 288.7–292.8 W (1.4 %) and 664.1–665.2 FPS (0.2 %); the two comparisons 297.6 and 297.8 W.

**Memory bandwidth load** (read-only at Stock, 2026-12-12, `bandwidth::tests::nvidia_bandwidth`): 769.9 and 770.0 GB/s in two 5-second rounds, about 86 % of the card's 896 GB/s (28 Gbps × 256 bit), and no data mismatch.

**Second run** (2026-12-12 about 23:47 to 2026-12-13 01:25, same card and driver, the search with three goals): about 1 h 40 min, of which about 7 minutes measured Stock (the checkpoint was written at 23:53). Each screening trial took about 70 seconds, each verification about 10 minutes and each benchmark comparison about 5 minutes 15 seconds. The card ended at Stock with the everyday profile unchanged, Safe Mode Normal and no incident counted against the everyday profile.

* **Stock:** benchmark 563.8 FPS / 297.7 W, screening 613.4 FPS / 291.9 W (2707 MHz median), sustained 2692 MHz.
* **Screening:** 825 mV 611.6 FPS / 206.7 W, 800 mV passed, 775 and 795 mV failed, 815 mV passed. The margin point again read **232.7 W**, the same to 0.1 W as in the first run, and 6 °C warmer than 800 mV: the jump right after a failure is systematic, cause unknown. 815 mV / 2782 MHz failed with the run's only logged driver reset (00:03:33). The clock search then climbed to 965 mV / 2992 MHz.
* **Bandwidth follows the memory clock** (at 965 mV / 2992 MHz): Stock 781.5 GB/s, +500 809.2, +1000 831.7, +1500 857.9, +2000 882.2, +2500 904.1, +3000 926.0 (+18.5 %). That is +2.4–3.5 % per 500 MHz step, so the reading follows the memory clock. Every data check matched and no step lost bandwidth up to the limit. The run-to-run spread at Stock is about 0.1 %. The sweep kept +2500 MHz because +3000 gained only 2.4 %, under the 3 % allowance it used then; the allowance is now 1 %. Cold Current's FPS stayed at 661–664 throughout.
* **Verification, per minute** (each started warm from the trials before it): Balanced 67 °C, 2790–2797 MHz, 182–184 W; Efficiency 66 → 62 °C, 2685–2692 MHz, 160 W; Performance 74–73 °C, 2932 MHz, 216–219 W. No minute drifted after the first two.
* **Results** (mean of two benchmarks, against Stock 563.8 FPS / 297.7 W):
  * Balanced, 890 mV / 2812 MHz, memory +2500 MHz: 585.6 FPS / 254.8 W (+3.9 % FPS, −14.4 % power). Its verification drew 245.7 W against 238.7 W in screening without the memory offset.
  * Efficiency, 825 mV / 2692 MHz, Stock memory: 566.3 FPS / 217.7 W (+0.4 %, −26.9 %).
  * Performance, 965 mV / 2992 MHz, memory +2500 MHz: 605.5 FPS / 298.1 W (+7.4 %, +0.1 %).
  * The two comparisons of each result agreed within 0.5 FPS and 0.3 W.

**Third run** (2026-12-13, 13:45 to 15:08, same card and driver, with 5-minute verification and the 1 % memory threshold): **1 h 22 min 43 s** total (against an 85-minute estimate; 6.3 min Stock, 9.5 min voltage search, 11.6 min clock search, 8.5 min memory sweep, 15.4 min for three 5-minute verifications, 31.3 min for six comparisons). The card ended at Stock with the everyday profile unchanged, Safe Mode Normal and no incident counted against the everyday profile.

* **Stock:** benchmark 564.4 FPS / 297.7 W (76 °C), screening 614.8 FPS / 292.2 W (2707 MHz median, 74 °C), sustained 2700 MHz.
* **Warm-up timeout on Cold Current:** all seven benchmarks (Stock plus six comparisons) ran for 310–315 s, hitting the full 240 s warm-up limit because the old `≤ 1 °C over 60 s` settling rule rarely triggered under Cold Current's fan hysteresis, even on a confirmation benchmark starting 7 s after the first comparison of the same profile. Benchmark warm-up now settles at `≤ 2 °C over 30 s` (30–120 s; 60 s cap for already-warm Auto-tune comparisons).
* **Pre-failure screening power spike:** during `FindVoltage`, 850 mV / 2700 MHz drew 220.3 W (61 °C), then **825 mV drew 233.9 W** (62 °C) and **800 mV drew 224.6 W** (62 °C) *before any failure occurred*, while `CheckMargin` at **815 mV** after the 775 / 795 mV failures drew **202.4 W** (58 °C, 615.9 FPS). That showed the +14–28 W screening jump is not limited to post-failure trials. Excluding 815 mV and ranking Efficiency purely by screening watts caused Run 3 to pick 850 mV (228.1 W) over 815–825 mV; Auto-tune now keeps an unmeasured lower margin anchor and prefers lowest safe voltage for Efficiency (with Balanced's budget anchored to the lowest measured wattage among eligible Efficiency points).
* **Memory +3000 MHz kept:** at 965 mV / 3000 MHz, bandwidth climbed monotonically from 781.3 GB/s (Stock) through 809.1, 832.0, 858.3, 882.8, 905.1 to **926.5 GB/s** (+18.6 %) at +3000 MHz, which the 1 % threshold kept.
* **5-minute verification per minute:** Balanced 66→67 °C / 2797 MHz / 184.4–185.3 W; Efficiency 66→64 °C / 2692 MHz / 168.5–168.8 W; Performance 74→73 °C / 2940 MHz / 216.3–218.8 W. Every goal was thermally flat from minute one.
* **Results** (mean of two comparisons against Stock 564.4 FPS / 297.7 W):
  * Balanced, 890 mV / 2820 MHz, memory +3000 MHz: 589.3 FPS / 258.6 W (+4.4 % FPS, −13.1 % power; spread 0.4 FPS / 0.01 W).
  * Efficiency, 850 mV / 2700 MHz, Stock memory: 566.2 FPS / 228.1 W (+0.3 % FPS, −23.4 % power; spread 1.1 FPS / 0.7 W).
  * Performance, 965 mV / 3000 MHz, memory +3000 MHz: 607.7 FPS / 297.6 W (+7.7 % FPS, −0.0 % power; spread 0.7 FPS / 1.3 W).

**Fourth run** (2026-12-13, 16:15 to 17:04, same card and driver, with coarse-to-fine voltage/memory sweeps, settled warm-ups, Efficiency voltage ranking, conditional confirmation and automatic **Past runs** archiving): **49 min 18 s** total (`duration_s = 2958`, against a 50-minute estimate — 33 min 25 s / 40 % faster than Run 3). The card ended at Stock with the everyday profile unchanged, Safe Mode Normal and no incident counted against the everyday profile.

* **Stock:** benchmark 565.3 FPS / 297.6 W (76 °C, finished in 3 min 10 s), screening 614.8 FPS / 290.6 W, sustained 2700 MHz.
* **Coarse-to-fine voltage sweep (~5 min):** 925 → 875 → 825 mV passed, 775 and 800 mV failed, `CheckMargin` passed at **820 mV / 2700 MHz** (615.7 FPS / 205.0 W / 58 °C).
* **Coarse-to-fine memory sweep (~3.5 min):** 5 s bandwidth-only Stock baseline read **781.3 GB/s** (matching Run 3), then +1000 (832.0 GB/s), +2000 (882.7 GB/s) and +3000 MHz (**926.4 GB/s**).
* **Conditional confirmation & warm-up settling:** Balanced and Efficiency cleared thresholds on their first `Compare` (~2 min 13 s each) and skipped `Confirm`; Performance's first `Compare` sat right on Stock's power ceiling (298.0 W vs 297.6 W) so it automatically ran `Confirm` (297.2 W).
* **Results** (against Stock 565.3 FPS / 297.6 W; archived automatically to `auto-tune-history\tune-1797177868.json`):
  * Balanced, 895 mV / 2820 MHz, memory +3000 MHz: 585.9 FPS / 256.6 W (+3.6 % FPS, −13.8 % power).
  * Efficiency, 820 mV / 2700 MHz, Stock memory: 571.4 FPS / 222.1 W (+1.1 % FPS, −25.4 % power — 30 mV lower, +5.2 FPS faster and 6.0 W lower than Run 3).
  * Performance, 970 mV / 3000 MHz, memory +3000 MHz: 605.5 FPS / 297.6 W (+7.1 % FPS, −0.0 % power).

## Windows Sandbox installer checks

* **Sandbox installer checks (2026-12-16).** Verified with the installed Windows Sandbox CLI (`wsb start --help`, `connect --help`, `stop --help`) and `tools/sandbox/Test-Installer.ps1` on the published v1.1.1 installer, fresh and over v1.1.0. `start --config <XML> --raw` returns the instance ID. Connecting with that ID starts the guest login and logon command. In the offline guest, NSIS `/S` still showed the PresentMon warning on fresh setup (see `SecPresentMon` in `installer/millivolt.nsi`). The upgrade skipped PresentMon. Both runs reported the five v1.1.1 programs, a running automatic service and both v1.0.1.0 plugins. Silent removal kept the seeded settings and removed the programs, service and uninstall entry. Stopping the two instances left `wsb list --raw` empty.
* **Sandbox installer checks for v1.1.2 (2026-12-18).** `tools/sandbox/Test-Installer.ps1` on the `release/1.1.2` build at 00f721c. The branch installer still carries 1.1.1 (SHA-256 `2495e811d3ba67e4362907d5aab9997bd68d6546b6039abd06fab317a10bfaae`) and passed a fresh install and an upgrade from v1.1.0. The runner refuses an upgrade to the same version, so a local build with the workspace version set to 1.1.2 (SHA-256 `97fc95748cfd2c8b79fc91346f986d00ff2483fb0f29b6e888f5329d5938f351`, not committed) passed a fresh install and an upgrade from v1.1.1. Every run reported the five programs at the candidate version, a running automatic service, both 1.0.1.0 plugins, the seeded settings kept across upgrade and default uninstall, and the programs, service and uninstall entry removed. PresentMon was unavailable offline, as expected. Shared components were not tested (see the next note).
* **Sandbox installer checks for v1.2.0 (2026-12-19).** `tools/sandbox/Test-Installer.ps1` on the `release/1.2.0` installer at 6a9da23 (SHA-256 `0598e4560a5c2b6eec09b81fb01ad93cb7dc6299b7f12a71a71eb5a594a75d55`): a fresh install and upgrades from the published v1.1.0, v1.1.1 and v1.1.2 installers all passed. Each showed the service running with automatic start, all five programs at 1.2.0 and both Stream Deck items at 1.0.1.0, kept the synthetic settings file across the upgrade and the default uninstall, and removed the programs, service and uninstall entry. PresentMon was unavailable offline, as expected. Settings migration inside the app, shared components and GPU behaviour are not covered (see the reference PC note in release-validation).

## Release status notes (v1.0.1 to v1.2.4)

Moved from the `AGENTS.md` roadmap on 2026-12-23. Only what the other entries here and hardware-notes don't cover. None of these releases is code-signed.

### v1.0.1 (2026-12-12)

* Windows Defender flagged its installer as `Trojan:Win32/Bearfoos.B!ml`, a machine-learning false positive; the installed programs scan clean. It hasn't been reported to Microsoft, because the next release follows soon.

### v1.1.0 (2026-12-16)

Status at release (branch `release/1.1.0`, started from `release/1.0.1` on 2026-12-12).

* **Done and confirmed by the maintainer on hardware:**
  * Stream Deck: both install paths, later import, reconnection, unavailable sensors, inline selectors, profile cycling and switching feedback, sensor history, upright gauge, Full graph and per-key colors.
  * Cold Current: the 60 Hz bake, its own window, and every load (heavy, light, game-like) through a full benchmark and stress test, after the load calibration on the reference card.
  * **Install PawnIO CPU sensors.**
  * Trace Glacial desktop redesign (including Tuning real V/F curve hero, measured vs-Stock delta pills, and Custom profiles drag-to-reorder).
* **Install, upgrade and uninstall checked in Windows Sandbox** (2026-12-16, no GPU access): a fresh install without the Visual C++ Redistributable (after the static runtime fix); upgrades from the published v1.0.0 and v1.0.1 keep custom profiles, favorites, shortcuts, overlay layout and visibility, ignored games and sensor settings; PresentMon stays unticked on an upgrade when it isn't installed; the default uninstall keeps settings and logs, and **Select all** leaves nothing behind. Codex Computer Use checked the setup and uninstall pages. Defender found nothing in the installer.
* **Software coverage only:**
  * Tuning only, overlay shutdown and restoration, and game interaction checks. See docs/anti-cheat.md for scope and remaining checks.
  * Installing the PawnIO modules after a restart.
  * The light frame's cost since the post-pass change.
  * Improve stability and recovery paths outside the completed live searches.
  * Auto-tune checkpoint replay, interrupted trial cleanup, explicit resume and Safe Mode isolation with mock services.
  * Auto-tune workload orchestration with simulated Cold Current events, including the Stock baseline, screening, verification, two comparisons, cancellation and prior-profile restoration.
  * Desktop Auto-tune jobs, GPU 0 identity checks, interrupted trial recovery, explicit resume, dismissal and everyday adoption with a mock service.
  * Auto-tune single-goal estimates and **Favorite** with simulated data.
  * Profile **Export** and **Import** (unit tests only).
* Trace Glacial was also checked on hardware in the live overlay.

### v1.1.2 (2026-12-18)

* Started because a maintainer's friend couldn't update Fan Control's PawnIO 2.0.1.
* The update from PawnIO 2.0.1 to 2.2.0 was confirmed on the reference PC, with a restart (see hardware-notes). **Repair** and rollback use the same path and have mock tests only.
* Windows Sandbox passed a fresh install and upgrades from v1.1.0 and v1.1.1 on the published installer.

### v1.2.4 (2026-12-21)

* Started after an audit of v1.2.0 to v1.2.3.

## v1.2.0 milestones

Checks made while building v1.2.0, by milestone. The plan and milestones are in [planning/v1.2.0](planning/v1.2.0/README.md).

## M1 counter check (2026-12-16)

On the reference PC, Windows CIM exposed process ID, start counter (ElapsedTime), private working set, processor time, write bytes and Timestamp_Sys100NS in Win32_PerfRawData_PerfProc_Process. Two observations 30.038 s apart matched the running Millivolt desktop (file version 1.1.0.0) and service. The formatted GPUPerformanceCounters GPUProcessMemory and GPUEngine instances used names beginning with `pid_<decimal PID>_` and exposed DedicatedUsage and UtilizationPercentage. The desktop had matching instances and the service had none. Missing readings stay null.

The [development sampler](../tools/baseline/resources.ps1) observed 0.0195% desktop and 0.0033% service CPU normalized to the whole machine, 50,577,408 and 7,254,016 bytes of private working set respectively, and 58,789,888 bytes of desktop dedicated GPU memory. Benchmark storage stayed at 76,475,519 bytes. Window, monitoring and overlay state were uncontrolled. Do not use this sample as a tray budget or acceptance baseline.

## M1 live reference (2026-12-16)

One approved three-goal run on the RTX 5070 Ti, Windows driver 32.0.16.2147. The isolated headless debug runner used the v1.1.0 desktop core and search at 1aeeeeb, the development timing patch, Tuning only, and the installed v1.1.0 service and background Cold Current workload. The installed desktop stayed open. The workload SHA-256 was AEE6198FA832B1BB179B2534F7EDDD858296C8EEFDA8E23886BDCE756C0819FA.

| Goal | Requested mV / MHz | Memory offset MHz | Median MHz | FPS | W |
|---|---|---:|---:|---:|---:|
| Stock | Factory | 0 | 2722 | 559.7 | 296.8 |
| Balanced | 910 / 2842 | +3000 | 2820 | 582.1 | 260.9 |
| Efficiency | 835 / 2722 | 0 | 2745 | 564.3 | 219.6 |
| Performance | 960 / 2962 | +3000 | 2902 | 595.8 | 292.7 |

All three goals passed five-minute verification and one comparison each. No additional confirmation ran. The three unstable trials (785/2722, 810/2722 and 835/2812) took 50.754 s combined. Memory bandwidth at 960/2962 rose from 772.5 GB/s to 830.0, 881.0 and 925.0 at +1000, +2000 and +3000 MHz.

The archive recorded 45:00. Recorded stages accounted for 2694.441 s, including 1808.740 s through the first verified result. Stock benchmark and screening took 255.105 s, voltage and margin 309.097 s, clock probes and boost checks 567.336 s, memory 234.889 s, verification 926.917 s and comparisons 401.097 s. Seven of the 25 trials revisited settings for margin, bandwidth, verification or comparison.

All four benchmark warm-ups reached their caps without meeting the settling criterion (120.009 s for Stock, 60.000, 60.005 and 60.004 s for the goals). These intervals are included in the stage times. The trace lacks the raw temperature series needed to establish why. Use this run for search replay and timing, exclude it from settled repeatability calibration.

A fresh extraction replayed the trace and produced the identical report. Local trace SHA-256 is 5BF1480CB992F916072FA4D138E81A7A33F241A0CC6C8B06E7456D71EFCBF33E. The service's last driver reset timestamp advanced during screening. Before and after service states otherwise matched, including Normal safety, zero everyday incidents and the paused everyday profile. Final tuner read-back showed Stock, no core anchors and +0 MHz memory.

## M1 Stock repeatability and resources (2026-12-16)

The System log for the earlier 19:13:25 to 19:58:30 reference search contains three nvlddmkm 153 events (19:21:18, 19:21:40 and 19:23:04 local time), one during each unstable trial. No Display 4101 was found. These are raw event counts, distinct from the service's debounced everyday incidents. The trace covered 18 distinct settings in 25 trials.

For repeatability, an isolated development runner called v1.1.0's measurement and scoring functions directly at Stock. The normal comparison queue requires a non-Stock profile. The runner requested no tuning changes, checked GPU identity and Stock read-back, performed the busy check and rejected resets. It used the same reference machine, driver and workload binary as above. The adapter reported RTX 5070 Ti (Dx12). Standard background Cold Current uses the 2560 x 1440 target, 20 s first phase and 45 s scored phase. The route restarts at each phase (bench-workload/src/gpu.rs and main.rs at 1aeeeeb). The installed desktop stayed in the tray with Tuning only on and no overlay child.

Five consecutive runs with the original 120 s warm-up limit took 979 s. Each scored interval had 174 to 176 telemetry samples. The final 30 s warm-up windows had 116 to 118 temperature samples each. Every run reached the limit without satisfying the 2 C range criterion.

| Run | Final warm-up range (C) | FPS | 1% low FPS | W | MHz | Mean scored temp (C) |
|---|---|---:|---:|---:|---:|---:|
| 1 | 69 to 74 | 560.17 | 268.15 | 296.40 | 2710.4 | 73.1 |
| 2 | 72 to 75 | 558.38 | 268.62 | 296.87 | 2709.1 | 74.2 |
| 3 | 72 to 75 | 555.20 | 262.95 | 296.31 | 2710.5 | 74.2 |
| 4 | 72 to 76 | 555.04 | 263.45 | 296.93 | 2707.8 | 74.7 |
| 5 | 72 to 76 | 555.00 | 263.35 | 296.56 | 2708.3 | 74.5 |

The complete series averaged 556.76 FPS, 265.30 FPS at the 1% low, 296.61 W and 2709.2 MHz. Sample coefficients of variation were 0.428%, 1.065%, 0.094% and 0.044% respectively. The legacy watts/FPS estimate varied by 0.447%. These measure the behavior of the original timeout path. There were zero settled runs. The first-to-last FPS decrease of 0.92% warrants balanced order and independent confirmation in M3. Keep the provisional limits unchanged pending that work.

**Resource observations.** CPU is normalized to all logical processors. Memory is decimal MB at the interval end. Windows raw GPUEngine RunningTime and Timestamp_Sys100NS deltas were taken per matching engine and process instance. The largest engine ratio is reported. The raw RunningTime and UtilizationPercentage values agreed on the desktop's active instances. The workload's 99.1% interval reading was consistent with a 100% formatted endpoint. Missing GPU instances stay unavailable.

| Process | Tray CPU over 120 s | Tray private MB | Active CPU over 27 s | Active private MB | Active dedicated GPU MB |
|---|---:|---:|---:|---:|---:|
| Desktop | 0.0154% | 50.57 | 0.0108% | 50.57 | 58.79 |
| Service | 0.0057% | 7.63 | 0.0036% | 7.74 | unavailable |
| Development runner | absent | absent | 0.0253% | 27.56 | 0 |
| Cold Current | absent | absent | 0.6860% | 150.81 | 796.67 |
| Stream Deck app | 0.0463% | 53.58 | 0.0325% | 53.66 | 100.58 |
| PresentMon service | 0% | 2.70 | 0% | 2.70 | 0 |

A second 60 s tray interval measured 0.0358% combined desktop and service CPU and 58.21 MB private working set. Both samples beat the 0.1% CPU target and exceeded the provisional 50 MB memory target. The desktop retained 58.79 MB dedicated GPU memory with zero observed engine time during the 60 s interval. Three warm-up samples (60, 45 and 60 s) measured 98.84 to 99.24% on the renderer's busiest engine. During scoring the renderer measured 99.05%, the desktop and controller 0%. This measures rendering demand, not the FPS cost of an overlay in a game. Installed benchmark storage stayed at 76,475,519 bytes. The isolated reference archive was 2,044 bytes and the private trace 12,917 bytes. Process write counters include non-disk I/O.

**Extended warm-up check.** A separate fixed series of three Stock runs raised only the warm-up ceiling to 300 s and took 1128 s. The last 30 s spanned 72 to 76, 73 to 76 and 73 to 76 C. All three reached the ceiling. Mean FPS was 556.19 (0.259% sample variation), mean 1% low was 264.88 FPS (0.865%) and mean power was 296.80 W (0.098%). Do not pool these with the five standard runs. A longer ceiling alone did not resolve settling. In M3 compare temperature and clock trends with matched longer measurements before changing the criterion. Both Stock series ended with the same service state as before, Stock read-back, zero memory offset and no remaining workload or controller process.

## M3 Stock calibration (2026-12-16)

The Stock-only runner used the M3 settling and integration code with the installed v1.1.0 background Cold Current Standard workload on the reference RTX 5070 Ti. The first series stopped during run 4. Runs 1 to 3 were preserved and runs 4 to 12 were collected in a separate block ending 2026-12-17. All 12 settled. The first run of each block took 73.659 and 88.802 s to settle respectively, the rest 39.276 to 40.829 s. In M1 all runs reached the warm-up limit. Retain the existing 4 Hz subscription for now. This does not establish accuracy against a higher-rate power meter. No tuned settings were applied. The service state before and after matched at Stock.

| Metric | Mean | Sample CV across all 12 | Largest absolute paired error |
|---|---:|---:|---:|
| FPS | 565.26 | 0.586% | 0.178% |
| 1% low FPS | 276.14 | 1.647% | 0.979% |
| GPU watts | 297.41 | 0.149% | 0.116% |
| Joules per frame | 0.5262 | 0.458% | 0.150% |
| GPU MHz | 2701.67 | 0.225% | 0.291% |

All four independent pairs met all five proposed limits. Compare one 45 s scored route against the mean of two other complete routes, alternating order. Singles 1, 6, 7 and 12 are compared with runs 2+3, 4+5, 8+9 and 10+11 respectively. The second block ran faster, so retain the between-block variation in the CV. Four pairs on one card cannot establish 95% agreement across workloads, absence of bias, winner selection across profiles or the accuracy of a truncated route. Keep complete scored routes and independent confirmation. Reproduce the analysis with [paired_stock.py](../tools/baseline/paired_stock.py) and the private local records.

The [NVIDIA go-nvml header](https://github.com/NVIDIA/go-nvml/blob/main/pkg/nvml/nvml.h) retrieved 2026-12-16 (SHA-256 `CDCF0865FA0ECA245FA155831F6D30AF9AF61380DB4201F745629B0FE63E6077`) declares `nvmlDeviceGetUUID(nvmlDevice_t, char *, unsigned int)` and `nvmlSystemGetDriverVersion(char *, unsigned int)` returning nvmlReturn_t. Both corresponding buffer constants are 80 bytes including the terminator. These optional read-only calls use the existing NVML loader. Only the SHA-256 digest of the UUID goes into measurement records. Missing identity disables historical comparison.

## M4 Cold Current II (2026-12-17)

Reference RTX 5070 Ti at Stock, DX12, release workload revision 2. A private pipe controller checked Stock and normal safety state before each child, without applying settings. The installed NVIDIA CLI help (`nvidia-smi --help` and `--help-query-gpu`) and a read-only query confirmed GPU 0 graphics clocks in MHz, board power in W, utilization and memory used with CSV output and a 250 ms loop. On this card `power.draw` is a one-second average. These are independent diagnostics, separate from the benchmark's timestamped NVML integration.

One 60 s background stress cycle passed 12 checks. The median reported clocks were 2752 MHz sustained, 2767 MHz in transitions and 2790 MHz in light boost. The three paced holds measured 2272, 1560 and 2741 MHz. The peak was 2820 MHz. Crediting consecutive samples to their starting band yielded 4.63 s below 60%, 5.99 s at 60 to below 90% and 49.23 s at or above 90%, with four crossings. The paced holds reached intermediate clocks. The short menu intervals reduced demand without taking this card down to idle clocks. Do not infer the reached clock from the requested pace.

The final build ran 16 visible Quick tests at 1280 by 720 window placement, with two checks each. Each mode occupied each position once in four blocks (hidden, Cinematic, Detailed, Compact / Cinematic, Compact, hidden, Detailed / Compact, Detailed, Cinematic, hidden / Detailed, hidden, Compact, Cinematic). The controller sent readings every 250 ms. Each test included 15 s of transitions and the full 30 s scored phase. Mean section rates in route order were 651.30, 460.73, 370.35, 675.44 and 317.55 FPS. These sections also differ in camera position. Compare the same section across tests.

| Layout | Mean workload FPS | Mean 1% low | Mean board W | FPS vs hidden | Low vs hidden | Power vs hidden |
|---|---:|---:|---:|---:|---:|---:|
| Hidden | 495.26 | 244.07 | 293.84 | baseline | baseline | baseline |
| Cinematic | 494.82 | 242.42 | 293.98 | -0.088% | -0.673% | +0.047% |
| Compact | 496.10 | 244.92 | 294.33 | +0.171% | +0.350% | +0.167% |
| Detailed | 494.17 | 243.57 | 293.74 | -0.220% | -0.205% | -0.034% |

The observed means meet the provisional HUD limits on this system. Four runs per mode do not establish equivalence across hardware. These direct workload tests omit the desktop warm-up and do not test live Auto-tune. All children exited and service state still reported Stock. Private measurements are in `_local/m4/final.jsonl`. The software DX12 check matched six individual and batched 1440p renders including the room transition and repeated first pose. Interactive resizing, shortcut handling and fullscreen transitions still need hands-on confirmation.

The unsigned installer measured 15,226,648 bytes (+0.31% versus the 15,179,003 bytes in the v1.1.0 manifest at c241942). Windows Sandbox Application Control blocked the candidate before fresh installation in two independent instances. Upgrade and removal were not reached. No policy changes or host installation were attempted.

## M5 adaptive replay (2026-12-17)

Inspected the pinned [v1.0.10 source](https://github.com/vuplea/simple-nvidia-undervolt/tree/4eebe99dcb132cd874c01ac169c88df5aa4658b4/src) in a shallow read-only clone.

* `TuneRequest.cs` lines 117 to 165 accepts `--in-tuning-file` with GPU selection, `--no-persist` and `--no-elevate`. Replay excludes other tuning flags. `Program.cs` lines 831 to 891 checks identity, live anchor matching and memory bounds before `ApplyExact`. `TuningDocuments.cs` lines 429 to 488 resolves integer MHz offsets into kHz. Explicit offsets take precedence over informational MHz. Unnamed offsets start at zero.
* `GpuTuning.cs` lines 432 to 457 and `TuningDocuments.cs` lines 216 to 259 export the contiguous range between nonzero deltas with interior zeros. Index zero has no control entry. Repeated truncated voltages are possible and matched from the top of a run. Adaptive V1 rejects those tables rather than assuming a unique point. `Program.cs` lines 427 to 455 builds status from applied deltas. Compare offsets, not instantaneous boost clocks.
* `GpuTuning.cs` lines 678 to 705 and 736 to 759 and `NvApi.cs` line 363 establish the 16-point minimum, 200 mV span, 850 mV upper anchor, 100 to 4000 MHz readable range and 1200 MHz boost threshold. Millivolt's additional shape limits are policy. A floor below the 200 MHz target minimum is valid. The local RTX 5070 Ti reference has 127 points, 450 to 1240 mV and 180 to 3202 MHz.
* The offline checker sampled every fourth target clock from each candidate voltage. It generated 305 plans on the stored reference and rejected 1775 candidate pairs. Across the 1000 synthetic regression tables it generated 92,200 plans and rejected 403,160 candidates. All accepted plans passed the structural checks. Repeated bins can produce the same plan. Mock verification covered changed intermediate and idle offsets, omitted edges, interior gaps, wrong identity and memory. No real adaptive profile was written. Actual acceptance and stability remain unverified.

The unsigned M5 installer measured 15,280,163 bytes (SHA-256 6224ff19120e3cb379cd72b14d84ee2c763175a19ac34a5d8c5562035254ef67). Windows Sandbox Application Control blocked setup in two fresh instances. Fresh installation, upgrade and removal remain unverified. No host installation or policy change was attempted.

## M6 adaptive search (2026-12-18)

The [offline regression record](../tools/simulation/README.md#m6-regression-record) covers the search, historical replay and remaining modeled faults. No adaptive trial was applied to hardware. Mock recovery reproduced the next trial after deletion of the guiding history and retained the completed recommendation.

The unsigned installer measured 15,288,447 bytes (SHA-256 5af67cd84f1e2eef67d7e304db87d3c2113d32fc4c08d8c2646bfa7fbb5107c4). Windows Sandbox Application Control blocked setup in two independent instances before fresh installation. Upgrade and removal were not reached. No host install or policy change was attempted.

## M7 adaptive memory search (2026-12-18)

The [memory regression record](../tools/simulation/README.md#m7-memory-regression-record) covers 1,000 simulated searches and repeats. The new thresholds are software policy. No live Auto-tune or GPU writes were performed. The mock runner used a 1250 MHz limit, verified +1000 MHz with a fresh bandwidth measurement and replayed the same recommendation.

The unsigned installer measured 15,299,440 bytes (SHA-256 afeddb6b44e197484ea143a76d429a885bd8e69617693fb0ee1426149319a2b7). Windows Sandbox passed fresh install, upgrade from v1.1.1 and default removal. The service ran automatically. PresentMon was unavailable offline. These checks do not cover GPU behavior.

## M8 Focus curve editor (2026-12-18)

The offline curve checker accepted all 12 RTX 50 GDDR7 proposals on the saved M1 reference. Standard selected 900 mV / 2505 MHz for Efficiency, 950 mV / 2662 MHz for Balanced and 1040 mV / 2925 MHz for Performance. These are generated requests only. No driver writes, live workload tests or interactive editor checks were performed.

The synthetic catalog test exercised all 144 entries. Desktop tests compared every preview point with shared regeneration and rejected unsupported bins, excessive memory and a changed GPU. A mock service test captured a reference, kept a classic everyday preset through a temporary adaptive trial, round-tripped the custom copy and favorites, and adopted the copy only through Daily. The demo reference now supplies dense synthetic bins for this path.

Windows Sandbox passed fresh installation, upgrade from v1.1.1 and default removal with the unsigned M8 installer (15,341,357 bytes, SHA-256 f1b4223ee579d0253ee8b1ffef295124aa4848b8bdb4c0340ebf24dd77fbc5a3). PresentMon was unavailable offline.

## M9 recovery and profiles (2026-12-18)

Software checks only. The workspace passed formatting and Clippy with warnings denied. All 515 enabled Rust tests passed. The 11 ignored hardware checks stayed disabled. The game interaction policy passed five tests and checked 169 sources and five release executables. Stream Deck type checking, lint, 19 tests and both package builds passed.

- Simulated process loss at each of the eight Auto-tune stages, from finding voltage through confirmation. Recovery retained completed results, skipped the pending trial, stopped at Stock in the owned session and waited for explicit resume. Separate tests cover manual changes, missing capabilities, failed writes, mismatched read-back, Safe Mode and interruption during the reviewed five-minute check.
- Tested the provisional budget of three interrupted trials across restarts. A counted everyday reset blocked reapplication on adapter arrival. Ordinary reloads still use the existing read-back rules. Safe Mode exit retained the paused everyday choice.
- Exercised symptom-specific candidates, rejection of a modified proposal, separate Stock handling, revision and favorite remapping, a changed source file after preview, duplicate IDs, orphan revisions and isolation of imported results. Local stress evidence allowed adoption with matching settings and rejected a different driver.
- Eight simulation harness tests passed. The 1,000-case regression checked 92,200 generated curves and rejected 403,160 targets. Thermal failures and median search time remain open release gates. These simulated results do not establish hardware stability.

The three-interruption budget, symptom choices and 100-report local history limit are implementation choices. Abandoned trial cleanup still requires desktop recovery. No live search, forced reset, or interactive desktop validation was performed for this milestone.

The unsigned M9 installer passed fresh installation, upgrade from v1.1.1 and default removal in Windows Sandbox. PresentMon was unavailable offline. Size 15,419,571 bytes. SHA-256 `e0b46e6766a0b46771c5ba0fdcf4fba88e69ebd23a666d695079cf1067cb877c`.

## M11 resources (2026-12-18)

Compared with the installed v1.1.1 on the reference PC (RTX 5070 Ti, driver 621.47). No tuning was applied and the service state stayed unchanged.

**Renderer.** Eight alternating trials of each build started background Cold Current (`--cold-current`), waited for `ready`, ran a 3 s warm-up, then sent `stop`. Every child exited with code 0 and none remained afterwards.

| Build | Mean start to `ready` | Stop to exit | Peak commit | Peak working set | Dedicated GPU memory (3 trials) |
|---|---:|---:|---:|---:|---:|
| v1.1.1 | 1.51 s (1.42–1.62) | 0.05–0.26 s | 991–994 MB | 221–227 MB | 796.6 MB |
| v1.2.0 | 1.52 s (1.46–1.75) | 0.05–0.19 s | 988–990 MB | 222–226 MB | 796.6 MB |

The 990 MB peak commit is the same in both builds. It counts reserved memory, so it isn't comparable with M1's 150.81 MB private working set. Start-up includes shader compilation, and its time is unchanged.

**NVML in the desktop.** The desktop's telemetry hub already holds an NVML session (the running v1.1.1 desktop had `nvml.dll` loaded). In a bare process, the first `nvmlInit_v2` added 21.6 MB private memory (21.4 MB after creating a D3D11 device), which stayed after `nvmlShutdown` and `FreeLibrary`; `nvml.dll` stayed mapped. Four more init and shutdown cycles added nothing. The v1.2.0 driver-change check therefore adds no lasting memory to the desktop.

**Storage.** Re-serializing the 89 benchmark JSON files on the reference PC compactly shrank them from 76,475,519 to 48,037,712 bytes (37.2 %). v1.2.0 writes new run sample files compactly, and older indented files still load. serde_json without `float_roundtrip` can change the last bit of an `f64` on reading, in either layout. Profile versions, imported runs and logs were unbounded in v1.1.1 and are now bounded (see architecture.md). tracing-appender 0.2.5 deletes the oldest files by prefix when the appender is created and at each rollover (`src/rolling.rs` lines 616 and 732). The user log folder held 452 KB in 13 files.

**Sizes.**

| File | v1.1.1 | v1.2.0 | Change |
|---|---:|---:|---:|
| Installer | 15,183,396 | 15,557,199 | +2.5 % |
| millivolt.exe | 24,820,736 | 26,449,920 | +6.6 % |
| millivolt-hw-service.exe | 4,527,616 | 4,573,696 | +1.0 % |
| millivolt-bench.exe | 10,519,040 | 10,534,400 | +0.1 % |
| millivolt-overlay.exe | 2,941,952 | 2,945,536 | +0.1 % |
| millivolt-cli.exe | 2,518,528 | 2,551,808 | +1.3 % |

**Background activity.** Since v1.1.1, the code adds no timers or polling loops. New threads are the one-time driver check (at start and when the window opens) and the emergency reset. The Stream Deck server and plugin are unchanged, and telemetry pushes stay throttled to 1 Hz from hub ticks.

**Installed idle (approved by the maintainer).** v1.2.0 replaced v1.1.1 on the reference PC after a backup of the settings and service state. Tuning only was on and no overlay ran, as in M1. The NVIDIA display ran at 359 Hz. CPU is normalized to 16 logical processors.

| Desktop in the tray | CPU | Private working set | Dedicated GPU memory |
|---|---:|---:|---:|
| v1.1.0 (M1, 120 s) | 0.0154 % | 50.57 MB | 58.79 MB |
| v1.2.0, GPUI windowed (two 120 s samples) | 0.0455 %, 0.0576 % | 41.0 MB | 13.1 MB |
| v1.2.0, headless tray (120 s) | 0.0049 % | 32.2 MB | 0 |
| v1.2.0, headless tray (1,800 s) | 0.0109 % | 35.7 MB | 0 |

Per-thread CPU over 60 s put 437 of 500 ms in GPUI's `VSyncProvider` thread with no window open. In gpui_platform_windows 0.3.0 the thread starts when graphics attach and loops on every vsync until `detach_gpu` (`src/platform.rs` lines 425 to 500). `App::request_windowing` switches modes only while no window is open, and the Windows switch completes immediately (lines 642 to 660). v1.1.1 used the same GPUI version, so it had the same thread; the higher refresh rate likely explains the gap to M1. The desktop now starts headless with `--tray`, attaches graphics before opening the window and detaches after it closes. With headless, the remaining 47 ms per minute came from the telemetry hub and the WebSocket thread.

The service measured 0.0024 % CPU and 7.59 MB over 120 s (M1: 0.0057 %, 7.63 MB) and 0.0043 % and 7.42 MB over 1,800 s.

Ten cycles of opening from a second launch, minimize, restore and close all completed. The window showed its first frame 114 to 123 ms after the request; the first open, which creates the device, took 152 ms. Windowed, it took about 60 ms. Private bytes read 118 to 127 MB open and 76.8 to 79.1 MB after each close, with no growth across cycles. Back in the tray, CPU measured 0.0065 % and the private working set 35.7 MB, with no GPU memory.

Over 30 minutes in the tray, sampled every minute, the desktop private working set stayed between 34.03 and 34.23 MB, committed memory between 43.21 and 43.48 MB and handles between 424 and 432. The service stayed between 7.08 and 7.29 MB. Benchmark storage did not change.

GPUI exposes no accessibility tree to drive the controls, so the maintainer switched **App theme** repeatedly by hand on the installed build and found no problems.

## M12 live validation (2026-12-18)

The maintainer approved unattended live runs overnight, including deliberate driver resets.

* **Adaptive replay refuses the lowest anchor.** On the reference RTX 5070 Ti every adaptive trial failed: "The tuning from the tuning file … tunes the curve's lowest anchor (450 mV), which has no control entry and cannot be offset." Adaptive V1 names every reference point, including the untouched 450 mV point with offset 0. Pinned `TuningDocuments.cs` lines 537 to 542 refuse any entry that maps to anchor index 0, whatever its offset, and `CURVE-FILES.md` line 80 says anchors a document doesn't name stay stock. The tuner now leaves out the leading zero-offset anchors when it writes the replay file (`replay_document`); the plan Millivolt stores and checks the read-back against is unchanged, so the applied curve is the same. Mock tests never caught it because the mock does not model upstream's anchor matching.
* After the fix, `millivolt-cli apply --adaptive --mv 1000 --mhz 2797 --mode session` (Stock clock at 1000 mV, so no overclock) applied on the reference card with a matching read-back: 38 named anchors, offsets -405 to -15 MHz. The card went back to Stock right after.
* **Desktop telemetry stops after a driver reset (open).** In three unattended default-search runs on 18 December, the 815 mV / 2737 MHz voltage trial reset the driver as intended. In the first two runs the service and tuner recovered (later applies and a 60-minute stress test in a new process worked), but in the same desktop process every later workload run ended its warm-up after 30 s without a GPU temperature, so each trial and the Stock baseline came back incomplete ("Cold Current did not return a complete measurement", "Stock did not pass with complete clock and power readings"). A readings log in the third run showed the backend's telemetry worker published its last reading 3 s before the driver reset and none after, so it is stuck rather than reading empty values. Reopening NVML when every core sensor fails does not help because no call returns. In that third run the driver itself did not recover: the workload, the service's tuner process, `nvidia-smi` and a WMI display-adapter query all hung and could not be ended, and the machine needed a restart. Auto-tune in v1.2.0 has not completed live since these changes.
* **Waiting on a process stuck in the driver.** In the third run the trial never ended: stopping the stuck workload called `kill` and then waited without a limit, and the service's tuner timeout did the same, while holding the engine lock (so `millivolt-cli status` hung too). Both paths, and the tuner launch in the console session, now wait at most 10 s after ending a process and never wait for its output readers, which a surviving process (or one it started) keeps open. A test showed the readers alone held a timed-out call for 29 s when `cmd.exe` had started `ping`.
* **Naming the stuck telemetry step.** The telemetry worker now marks each step (GPU sensors, CPU sensors, game watch, PresentMon and so on), and the service poller logs `telemetry worker is stuck in one step` with the step after 15 s. The telemetry code is unchanged since v1.1.0, whose live runs kept measuring after a logged driver reset (for example 815 mV / 2782 MHz in the first and second runs), so the blocking call is not yet known.
* **Supervised reproduction (12:58, maintainer present).** With the build above, the default search reset the driver at 815 mV / 2737 MHz as intended, and this time the driver and the telemetry worker both recovered (no stuck step was logged). The search still stopped: the next trial launched the workload 9 s after the reset and the workload's device creation failed with "Parent device is lost", and each resume within the next 12 s was refused because NVML read the card 100 % busy at about 86 W with the temperature flat at 46 °C. Two minutes later a fresh `nvidia-smi` read 0 %, 180 MHz and 13 W. v1.1.0 used the same 3 s settle and the same launch handling, so its live runs likely recovered in time by chance. After a failed trial (a failed workload or a driver reset the service saw since the trial began), Auto-tune and built-in benchmark queues now wait until fresh readings show the card idle (median usage at most 15 % over 10 s), for up to 2 minutes, before starting the next run; otherwise the job pauses and says whether the card stayed busy or the readings stopped.
* **Driver recovery does not always complete (13:12 run, maintainer present).** With the recovery wait in place, 790 mV / 2737 MHz failed at 13:19:30. The wait read the card at 100 % usage, 87 W and 2827 MHz for the full 2 minutes and paused the search, and a fresh `nvidia-smi` agreed: 100 % with 16,163 of 16,303 MiB in use and no process owning it, still unchanged 4 minutes later. The NVIDIA driver log (`nvlddmkm` events 14 and 153) shows the difference from a reset that recovers. At 13:05 it logged an error, "GPU recovery action changed from 0x0 (None) to 0x1 (PF FLR)", then GpuRcReset, Resetting, Reset and Restarting TDR within about 30 s, and the card recovered. At 13:19 it logged the error and the PF FLR change, then only GpuRcReset at 13:21:55, with no Resetting, Reset or Restarting, and no Display event 4101. The 08:12 hang logged UCodeReset and an error, with no completion either. So the driver's own recovery sometimes stops partway, which user-mode code cannot repair; the pause message now says the driver may not have recovered and suggests restarting Windows before **Resume**. Why recoveries escalate this way is below (A/B test, 14:10).
* **Restarting the display device does not recover it (13:29, maintainer approved).** With the card stuck as above, `pnputil /restart-device` on the RTX 5070 Ti returned "Device restarted successfully" after 88 s, but the driver then failed to start: Device Manager status Error, `CM_PROB_FAILED_POST_START`, `nvlddmkm` event 14 at 13:31:09, NVAPI `NVAPI_NVIDIA_DEVICE_NOT_FOUND`, and the displays on the card went black. Only a Windows restart recovers the card from a stalled driver recovery, so an unattended search cannot rely on a device restart.
* **A continuously drawing window keeps the driver's recovery light (14:10 to 14:24, maintainer present and approved).** Same card, driver 621.47 and Windows build 26300.10075 as the v1.1 runs; no driver, Windows or display adapter change since 2026-12-04, and no TDR overrides under `GraphicsDrivers`. In the System log, all 18 failed trials of the v1.1 searches (12 to 16 December, at the same points: 785 and 810 mV at 2722 MHz) logged only `nvlddmkm` 153 "Error occurred", with no TDR and no recovery action. Every failure on 18 December escalated: event 14 "GPU recovery action changed from 0x0 (None) to 0x1 (PF FLR)", or UCodeReset, then a TDR, and the card came back as a new device object (`\Device\Video3` became `\Device\000000c2`). The two stalls above were such escalations. Every v1.1 failure happened with the desktop app open, and every 18 December failure with it closed, because the development runner needs the app quit. A 60 s stress cycle at 790 mV / 2737 MHz through the development runner (`ab-790`, Custom profile, background Cold Current) gave:

  | Workload | Desktop app | Driver log | Card afterwards |
  | :--- | :--- | :--- | :--- |
  | v1.1.1 (from `main` 0a01d90, reporting revision 2 so the v1.2.0 engine accepts it) | Closed | Error, PF FLR, GpuRcReset, Resetting, Reset, Restarting (3 s) | Idle, 0 %, 778 MiB |
  | v1.1.1 | Open, window shown | Four "Error occurred", nothing else | Idle, 0 %, 827 MiB |
  | v1.1.1 | Running in the tray, window closed | UCodeReset, event 14, Resetting, Reset, Restarting (3 s) | Idle, 0 %, 722 MiB |
  | v1.1.1 (14:22, repeat) | Open, window shown | Six "Error occurred", nothing else | Idle, 1 %, 702 MiB |
  | v1.1.1, Cold Current window shown (`ab-790-visible`) | Running in the tray, window closed | Three "Error occurred", nothing else | Idle, 0 %, 693 MiB |
  | v1.1.1 | Closed, Task Manager window shown on the same display | Three errors, PF FLR, GpuRcReset, Resetting, Reset, Restarting (5 s) | Idle, 0 %, 703 MiB |
  | v1.1.1, Cold Current window shown, both monitors put to sleep 15 s before (`SC_MONITORPOWER` 2, 14:28:37) | Running in the tray, window closed | Error, PF FLR, five GpuRcReset at 14:29:05, then event 14 with only a code (14:29:33); no Resetting, Reset or Restarting | **Stalled**: 100 %, 16,163 MiB, 87 W, 2827 MHz, then Device Manager status Error and `nvidia-smi` unable to reach it. Needed a Windows restart |

  Both monitors (2560 × 1440 at 360 Hz and 120 Hz) run on the RTX 5070 Ti; the windows were on the first. So Cold Current II is not the cause: the v1.1.1 workload escalated too. The running app alone doesn't help, and neither does any visible window: Task Manager, which redraws about once a second, didn't. A shown Millivolt window or a shown Cold Current window, both of which draw continuously, kept the recovery light every time (two and one samples). Why an actively drawing window changes the driver's recovery action isn't known. With the monitors asleep the shown Cold Current window did not protect the recovery, and that failure stalled, so the protection depends on the displays being on. The first six recovered, and the card was at Stock after each.
* **Keeping the displays on (14:50, reference PC).** `millivolt_win32::power::DisplayRequest` (now `PowerRequest`, with the display part optional) calls `PowerCreateRequest` with a simple reason string, then `PowerSetRequest` for `PowerRequestDisplayRequired` and `PowerRequestSystemRequired` (`windows` 0.58 `Win32::System::Power`), and clears both and closes the handle on drop. A non-elevated `CallNtPowerInformation(SystemExecutionState)` read `0x1` (`ES_SYSTEM_REQUIRED`, already held by another program) before, `0x3` (`ES_DISPLAY_REQUIRED` added) while the request was held, and `0x1` again after it was released. An elevated `powercfg /requests` (14:52, maintainer approved the prompt; Millivolt itself never needs elevation for this) listed the test process under DISPLAY and SYSTEM with the reason "Millivolt Auto-tune is testing the graphics card". That build's Auto-tune jobs held this request and showed Cold Current in its own window (run below); the keepalive design that replaced it holds only the system-required part.
* **Supervised Auto-tune with the window shown and the displays kept on (14:49 to 15:38, maintainer present and approved).** Installed build `0dcc42bd…` (workload `D553E7E6…`), default search, all three goals, through the development runner with the desktop app closed. The Windows display-off timeout on AC power was 120 s, and the maintainer was asked not to use the PC, so without the power request the displays would have been off during every failure. The search tested 940, 890, 840 and 790 mV at 2730 MHz, then 815, the 835 mV margin and clock probes up to 3060 MHz, and the memory steps to +3000 MHz. Three trials failed (790 mV at 14:55:59, 815 mV at 14:57:09, 835 mV / 2820 MHz at 14:58:40). Each logged one `nvlddmkm` 153 "Error occurred" and nothing else: no PF FLR, no TDR, no Display 4101. Every later measurement was complete, and the search finished in 48 min 40 s with all three goals verified (Performance needed the second confirmation benchmark). Measured against Stock (475.6 FPS, 289.3 W, 2730 MHz):

  | Goal | Settings | FPS | W |
  | :--- | :--- | ---: | ---: |
  | Balanced | 910 mV / 2850 MHz, memory +3000 MHz | 496.1 (+4.3 %) | 256.5 (−11.3 %) |
  | Efficiency | 835 mV / 2730 MHz | 479.7 (+0.9 %) | 215.0 (−25.7 %) |
  | Performance | 985 mV / 3030 MHz, memory +3000 MHz | 510.0 (+7.2 %) | 292.8 (+1.2 %) |

  The card ended at Stock with the everyday profile unchanged (paused). Performance read 1.2 % above Stock's power in its comparison.
* **What keeps the recovery light (15:45 to 15:48, maintainer present and approved).** Three more 60 s stress cycles at 790 mV / 2737 MHz with the installed v1.2.0 workload (`D553E7E6…`), through the development runner:

  | Setup | Driver log | Card afterwards |
  | :--- | :--- | :--- |
  | Millivolt window shown; Cold Current window opened, then hidden after 5.9 s (`ab-790-hidden`); display request held | Two "Error occurred", nothing else | Idle |
  | Millivolt closed; Cold Current in the background; a PowerShell WinForms window, fullscreen on the main display, near black (RGB 4, 4, 6) with a small dot redrawn every 16 ms; display request held (`ab-790-lit`) | Three "Error occurred", nothing else | Idle |
  | Millivolt closed; Cold Current in the background; both monitors put to sleep (`SC_MONITORPOWER` 2) 15 s before; a separate process (a development example, since folded into `millivolt-bench.exe --keepalive`) clearing a 256 × 256 offscreen texture on the RTX 5070 Ti about 60 times a second, no window (`ab-790`) | One "Error occurred", nothing else. The helper's own wait timed out once at that moment | Idle, 0 %, 17 W |

  Together with the earlier rows, the recovery stayed light whenever another process was submitting GPU work continuously when the trial failed: the desktop compositor drawing a Millivolt, Cold Current or other window that changes every frame, or an offscreen renderer with the monitors asleep. It escalated when nothing else was drawing: no window, the app in the tray, Task Manager redrawing about once a second, or the monitors asleep with only the failing workload drawing. One sample per setup; the mechanism inside the driver is not known.
* **Supervised Auto-tune with the keepalive and the monitors asleep (15:57 to 16:46, maintainer present and approved).** Development runner with the desktop app closed, the freshly built workload (`millivolt-bench.exe --keepalive` beside background Cold Current, started by the desktop core for the job and gone afterwards) and the installed service. The Auto-tune job held only the system-required power request. Both monitors were put to sleep at 15:57:59 and `GetLastInputInfo` showed the last input at 15:45:33, so with the 120 s display timeout they stayed asleep for the whole search. Three trials failed (790 mV at 16:05:02, 815 mV at 16:05:36, 835 mV / 2827 MHz at 16:07:06); each logged one `nvlddmkm` 153 "Error occurred" and nothing else, with no PF FLR, TDR or Display 4101. The search finished in 48 min 32 s with all three goals verified (Performance needed the second confirmation benchmark). Measured against Stock (485.7 FPS, 289.8 W):

  | Goal | Settings | FPS | W |
  | :--- | :--- | ---: | ---: |
  | Balanced | 910 mV / 2857 MHz, memory +3000 MHz | 506.0 (+4.2 %) | 255.9 (−11.7 %) |
  | Efficiency | 835 mV / 2737 MHz | 490.5 (+1.0 %) | 213.1 (−26.5 %) |
  | Performance | 985 mV / 3037 MHz, memory +3000 MHz | 519.6 (+7.0 %) | 292.9 (+1.1 %) |

  The same settings as the run with the window shown, within one clock step. Performance again read about 1 % above Stock's power. The card ended at Stock with the everyday profile unchanged (paused).

## M12 Adaptive search runs (2026-12-18)

Runs B2 to B5 of the [release run sheet](planning/v1.2.0/release-validation.md#live-run-sheet), 18:06 to 19:24, unattended with the maintainer's approval, through the development runner with the desktop app closed and the installed v1.2.0 build (installer SHA-256 `a2b7080a5c39ef6e164066e09799e832f8c351938910d36cf36eb8f8da4563e0`), Adaptive search on, background Cold Current II with the keepalive. No trial failed and the service logged no driver reset. The card ended at Stock with the everyday profile unchanged (paused), Safe Mode Normal.

| Run | Goals | Length | Stock | Efficiency | Balanced |
| :--- | :--- | ---: | :--- | :--- | :--- |
| B2, no history | All three | 24 min 30 s | 487.0 FPS, 290.1 W | 935 mV / 2737 MHz: 483.6 FPS (−0.7 %), 251.8 W (−13.2 %) | 965 mV / 2797 MHz, Stock memory: 489.2 FPS (+0.5 %), 269.7 W (−7.0 %) |
| B3, with history | All three | 24 min 11 s | 486.2 FPS, 290.6 W | 935 / 2737: 484.0 (−0.5 %), 250.9 W (−13.6 %) | 965 / 2797: 489.7 (+0.7 %), 269.6 W (−7.2 %) |
| B4 | Efficiency | 14 min 26 s | 486.9 FPS, 289.7 W | 935 / 2737: 484.0 (−0.6 %), 251.3 W (−13.3 %) | |
| B5, an everyday-like profile applied first | Efficiency | 14 min 44 s | 486.4 FPS, 290.0 W | 935 / 2737: 484.2 (−0.5 %), 252.0 W (−13.1 %) | |

* **Trials.** B2: 915 mV / 2737 MHz, the 935 mV margin, 940 mV / 2827 MHz, 965 mV / 2797 MHz, then verification and comparisons. B3, B4 and B5 started at 935 mV from history, then 915 mV. No memory trial ran and no Performance result was found in either three-goal run. Efficiency needed the confirmation benchmark in every run.
* **B5** applied the `auto-tune` profile for the session before starting; the runner restored it when the search ended, then returned the card to Stock.
* **Why so high.** Replaying `crates/shared/src/adaptive.rs` against the stored Stock curve (`C:\ProgramData\Millivolt\state\reference-curve.gpu0.json`, 127 points) accepts no cap below 915 mV at 2737 MHz (see the tuner section of hardware-notes). The same day's default search found Efficiency at 835 mV / 2737 MHz (213.1 W, −26.5 %) and Balanced at 910 mV / 2857 MHz with +3000 MHz memory (+4.2 % FPS, −11.7 % power).
* **Decision.** Under the agreed rule (quality always wins), v1.2.0 ships the default search, and the Adaptive search stays development-only.

## M12.1 live run B6 (2026-12-18)

All three goals, default search with the M12.1 rules (45-second screening, power stop, settled verification), 20:00 to 20:34 local, unattended with the maintainer's approval, through the development runner built from the working tree with the desktop app closed. Driver 621.47, installed service from the v1.2.0 development build.

* **Length:** 33 min 43 s. Not comparable with the 48:32 baseline: two trials were skipped, so no memory sweep and no Performance verification ran.
* **Stock:** 486.9 FPS, 289.8 W, 74 °C, 2737 MHz.
* **Screening:** 45-second trials ran about 53 s apart (68 s before). 940, 890 and 840 mV passed at 2737 MHz; 790 and 815 mV failed; the 835 mV margin passed. Probe 835 mV / 2827 MHz failed (driver reset at 20:08:44), 860 mV / 2827 passed, 885 mV / 2797 passed, probe 885 mV / 2887 passed. The voltage search ended about 7 minutes in.
* **Incomplete trials:** the 910 mV / 2857 MHz check stopped about 25 to 30 s in (end of the sustained part), and the Balanced comparison at 885 mV / 2797 MHz stopped after 2 min 11 s. Both reported "Cold Current did not return a complete measurement"; neither had a driver reset, and the 5-second telemetry was normal until the workload ended. The runner logged no reason (fixed afterwards: every inconclusive trial now logs `auto-tune trial measurement incomplete` with its cause). The runner resumed after each, which skipped those trials.
* **Verification:** 885 mV / 2797 MHz (Balanced, 63 to 64 °C, 171 W on the stress mix), 840 mV / 2737 MHz (Balanced) and 835 mV / 2737 MHz (Efficiency) each ran all five minutes: none qualified for the early pass, because each was within two voltage steps of a failed or skipped trial at a similar clock.
* **Results:** Balanced 840 mV / 2737 MHz, 491.7 FPS (+1.0 %), 213.1 W (-26.5 %); Efficiency 835 mV / 2737 MHz, 491.4 FPS (+0.9 %), 212.8 W (-26.6 %). No Performance result.
* The card ended at Stock with the everyday profile `auto-tuned-5` unchanged (paused).

## M12.1 live run B6, rerun (2026-12-18)

The same run as B6, 22:32 to 23:12 local, unattended with the maintainer's approval, through the development runner rebuilt with the reason logging, with the desktop app closed. Driver 621.47, installed service from the v1.2.0 development build, background Cold Current II with the keepalive.

* **Length:** 40 min 5 s for all three goals, against 48:40 and 48:32 for the same search before M12.1 (17 % shorter).
* **Stock:** 483.7 FPS, 289.2 W, 75 °C, 2737 MHz.
* **Screening:** the same path as the 48:32 run. 940, 890 and 840 mV passed at 2737 MHz; 790 mV (22:38:40) and 815 mV (22:39:13) failed; the 835 mV margin passed; probe 835 mV / 2827 MHz failed (22:40:30); then 860 / 2827, 885 / 2797, 885 / 2887, 910 / 2857, 910 / 2947, 935 / 2917, 935 / 3007, 960 / 2977, 960 / 3067 and 985 / 3037 passed, and memory stepped to +3000 MHz. Trials ran about 53 s apart.
* **Failures:** each of the three logged one `nvlddmkm` 153 "Error occurred" and nothing else (no PF FLR, TDR or Display 4101), and the card was measured normally afterwards. In each the workload reported "The GPU stopped responding: The requested Wait timed out before the submission was completed" (its 5-second frame wait), which the runner logs as an incomplete measurement; the service saw the driver reset, so the search counted each as a failure, as intended. No other trial was incomplete.
* **Verification:** Balanced (910 / 2857) and Performance (985 / 3037) passed after three minutes, settled within 1 °C and 15 MHz; Efficiency (835 / 2737) ran all five. Performance needed the second confirmation benchmark.
* **Results** against Stock:

  | Goal | Settings | FPS | W |
  | :--- | :--- | ---: | ---: |
  | Balanced | 910 mV / 2857 MHz, memory +3000 MHz | 506.2 (+4.6 %) | 255.5 (−11.7 %) |
  | Efficiency | 835 mV / 2737 MHz | 490.8 (+1.5 %) | 213.5 (−26.2 %) |
  | Performance | 985 mV / 3037 MHz, memory +3000 MHz | 519.4 (+7.4 %) | 292.7 (+1.2 %) |

  The same settings as both runs before M12.1.
* **B6's incomplete trials are not explained.** 910 / 2857 passed here, and the Balanced comparison was at a different point. A 5-second frame wait without a driver reset the service sees would produce exactly that pause, but B6 logged no reason, so this is a hypothesis.
* The card ended at Stock with the everyday profile `auto-tuned-5` unchanged (paused), Safe Mode Normal.

## App-started Auto-tune with run D (2026-12-18 to 2026-12-19)

All three goals, started by the maintainer from the installed v1.2.0 app (installer SHA-256 `0598e4560a5c2b6eec09b81fb01ad93cb7dc6299b7f12a71a71eb5a594a75d55`, commit `6a9da23`), with the Millivolt window open. Right before it, the maintainer ran **Improve stability** from the app: the copy at adaptive 895 mV / 2625 MHz with memory +3000 MHz passed the five-minute verification (64 to 65 °C) and measured 470.2 FPS (−1.6 %) at 231.5 W (−20.1 %) against Stock, in 13 min 23 s.

* **Run D.** 20 s into the second test trial (23:52:43) the app was quit through the same shutdown path as the tray's **Quit** (`millivolt.exe --quit`). The job ended and the app shut down cleanly within 4 s; 15 s later the card read Stock and no workload process was left. Reopened at 23:53:03, the app kept the card at Stock and did not continue by itself. After **Resume** (23:55:23) the search went straight back to the interrupted trial on the same settings (73 curve points, offsets −465 to +139 MHz), without measuring Stock again.
* **Length:** 40 min 12 s of searching (3:31 before the quit, 36:41 after **Resume**), 42 min 48 s from start to finish. **Past runs** shows no length for a resumed run by design.
* **Failures:** three, at the same points as before (23:58:14, 23:58:49, 00:00:07), each one `nvlddmkm` 153 "Error occurred" and nothing else. No trial was incomplete.
* **Verification:** Balanced and Performance passed after three settled minutes; Efficiency ran all five.
* **Results** against Stock (472.5 FPS, 287.9 W, 75 °C, 2730 MHz; about 2 % lower FPS than the runner's runs, likely because the app window was drawing):

  | Goal | Settings | FPS | W |
  | :--- | :--- | ---: | ---: |
  | Balanced | 910 mV / 2850 MHz, memory +3000 MHz | 503.7 (+6.6 %) | 254.5 (−11.6 %) |
  | Efficiency | 835 mV / 2730 MHz | 490.3 (+3.8 %) | 212.9 (−26.1 %) |
  | Performance | 985 mV / 3030 MHz, memory +3000 MHz | 518.7 (+9.8 %) | 292.5 (+1.6 %) |

  The same settings as every default-search run, within one clock step. The result FPS matched the B6 rerun; only Stock read lower, so the percentages are larger.
* The card ended at Stock with the everyday profile `auto-tuned-5` unchanged (paused).

## Run C stress tests (2026-12-19)

60-minute **Stress test** (background Cold Current, all four loads) of each result of the app-started run above, unattended with the maintainer's approval, through the development runner (`c-early`, then `c-efficiency`) with the desktop app closed. Balanced and Performance came first because their verification ended after three minutes; Efficiency was added because it sits 20 mV above a failure.

| Result | Status | Checks | Minute 1 | Minute 60 |
| :--- | :--- | ---: | :--- | :--- |
| Balanced, 910 mV / 2850 MHz, memory +3000 MHz | Passed | 720 | 63 °C, 2558 MHz, 179 W, 551.8 FPS | 68 °C, 2560 MHz, 184 W, 551.3 FPS |
| Performance, 985 mV / 3030 MHz, memory +3000 MHz | Passed | 720 | 71 °C, 2723 MHz, 213 W, 574.3 FPS | 74 °C, 2721 MHz, 215 W, 570.5 FPS |
| Efficiency, 835 mV / 2730 MHz | Passed | 720 | 62 °C, 2488 MHz, 157 W, 534.6 FPS | 63 °C, 2488 MHz, 158 W, 534.7 FPS |

* No `nvlddmkm` or Display event from 00:59 to 04:02, and no driver reset. Clocks and frame rates held within 1 % for the full hour. The two results that passed verification after three minutes found nothing in 57 more.
* **A manifest refresh refuses a test.** The first Efficiency start (02:00:32 UTC) was refused with "A component update is running. Start the benchmark when it has finished." because the service's routine `RefreshManifest` ran from 02:00:32 to 02:00:34 ("Manifest v6 is already the newest"). The runner logged it as a finished test; the second start a minute later ran.
* The card ended at Stock with the everyday profile `auto-tuned-5` unchanged (paused), Safe Mode Normal.

## v1.2.0 release validation (2026-12-19)

Final state of the v1.2.0 release gates, moved from the archived [release validation](planning/v1.2.0/release-validation.md) when the plan was archived.

| Area | Status | Evidence |
| :--- | :--- | :--- |
| Auto-tune duration | Met | Three goals in 40:05 (B6 rerun) and 40:12 (app-started run), against 49:18 for v1.1.0's fourth live run. Memory limit first came afterwards and saves about 2 minutes in simulation; no live three-goal run measured it. |
| Safety rules | Met | Margins and shared verification unchanged; the three-minute settle applies only away from failures, and Efficiency always verifies for five minutes. |
| Result quality | Met for the default search | B6 rerun and app-started run matched v1.1.0's fourth live run within one voltage step. Adaptive search found much worse results and stays development-only. |
| Benchmark accuracy | Met | M3 Stock repeatability; each run measures Stock within itself. Run A (cold versus warm Stock) skipped by the maintainer's decision. |
| Verification | Met | Run C: all three results of the app-started run passed 60-minute stress tests. |
| Recovery and interruption | Met | Run D: quitting mid-trial left the card at Stock, and **Resume** retested the same trial. Operating system shutdown mid-search is not tested. |
| Simulation | Partly met | Regression and parity suites pass; modelled thermal failures stay open. |
| Historical learning | Not shipped | The default search starts fresh every time. |
| Cold Current II | Met on hardware | M4 records. The hands-on window checks planned for run A were not repeated. |
| Resources | Met | M11 records. |
| Backward compatibility | Met | Windows Sandbox: fresh install and upgrades from v1.1.0, v1.1.1 and v1.1.2. The reference PC kept its v1.1.1 settings. |
| User experience | Partly met | Keyboard and theme checks done. 100 to 200 % scaling, small windows and screen readers not tested (GPUI 0.3 exposes no accessibility tree). |
| Game compatibility and security | Met | Game interaction policy tests (5) and the release import check (175 sources, 5 executables) pass. |
| Release engineering | Met | Quality gates, Stream Deck checks, release notes check and installer build pass. Not code-signed. |

## M13 software validation

Release branch at aad3c86 with working-tree changes. The original run C, run D and M12.1 timing evidence above predates this policy; see the M13 supervised live Auto-tune record below for the new reference-card run.

The 100-case legacy check reproduced all timelines. The 1,000-case regression passed. The first 10,000-case comparison exposed a Balanced quality regression (770 near-optimal against 825 on the matched development split). Development traces showed that Performance's higher core power could eliminate a useful offset for Balanced. M13 now checks Balanced separately and retries one lower screened offset on a comparison miss. The new calibration command uses only development seeds 0 through 7999. The original held-out aggregates were visible on the first attempt, so the repeat is not a new blind sample. No held-out cases were used to choose parameters.

Final 10,000-case suite, 921,574 generated curves and 4,032,026 rejected targets. The comparison gates passed without threshold changes. Results below cover matched conclusive scenarios only. The other 2,000 scenarios remain inconclusive.

| Split and search | Cases | Median seconds | p95 seconds | Near-optimal Efficiency / Balanced / Performance | Scenarios with modeled faults |
| --- | ---: | ---: | ---: | ---: | ---: |
| Development, v1.1.0 | 6400 | 1574 | 3026 | 566 / 825 / 418 | 1190 |
| Development, M13 | 6400 | 1484 | 2833 | 576 / 835 / 498 | 1160 |
| Held out, v1.1.0 | 1600 | 1574 | 3026 | 131 / 193 / 93 | 323 |
| Held out, M13 | 1600 | 1454 | 2815 | 136 / 201 / 112 | 317 |

No selected setting had an observed failure in those traces. Independent model challenges still found faults, including thermal cases. The model also flags possible superior alternatives, including 18 held-out Balanced results. These are synthetic estimates. They do not establish live stability, exact hardware duration or global optimality.

Validation includes 568 passing Rust tests (12 ignored), formatting and Clippy, 9 simulation tests, 5 game interaction tests, 176 sources and five staged executable imports, manifest v6 verification, Stream Deck checks (19 tests) and both packages. Draft release notes match after substituting the date in an isolated copy. The Sandbox-verified installer is 15,617,287 bytes, SHA-256 `8bcf003e0ce4d58d2d89481fa4b6911d23297b187546b3b5f699bfba430bc8df`; after desktop UI, restored-copy name, and overlay preset cleanups (no installer, service, dependency or migration changes), the rebuilt unsigned installer is 15,616,630 bytes, SHA-256 `5490218fb711d4cdc60c5637744321c7ea5abffeb13499c344978f69957c9cfa`.

Windows Sandbox passed fresh install and upgrades from v1.1.0, v1.1.1 and v1.1.2 with `8bcf003e0ce4d58d2d89481fa4b6911d23297b187546b3b5f699bfba430bc8df` on 2026-12-20. Each scenario checked the automatic service, executable and plugin versions, and default removal with settings retained. PresentMon was unavailable offline as expected. No interactive optional cleanup check in this run.

## M13 supervised live Auto-tune (2026-12-20)

One supervised three-goal default search (`live_validation m13`, no automatic resume) on the reference RTX 5070 Ti (driver 621.47, idle 46 °C), run with maintainer approval using the installed service and the M13 release `millivolt-bench.exe` and keepalive, with the tray app closed during the run.

* **Prior state:** `auto-tuned-1` (**Auto-tuned 1 (Efficiency)**, 835 mV / 2730 MHz, Stock memory, 90 tuned anchors from −457 to +548 MHz), `auto_apply` enabled, `daily_paused` false, Safe Mode Normal, 0 resets in 24 h.
* **Length:** 42 min 37 s (2,557 s, 23:04:40 to 23:47:18 UTC on 2026-12-19; archived as `tune-1797724038`). No incomplete trials, no pauses, and continuous telemetry (512 samples at 5 s intervals).
* **Failures:** three screening failures (`790 mV / 2737 MHz`, `815 mV / 2737 MHz` and `835 mV / 2827 MHz`), each logging one `nvlddmkm` 153 Error (23:10:09, 23:10:41 and 23:11:57 UTC) and no `Display` 4101 or `nvlddmkm` 14 events.
* **Memory tuning:** at `960 mV / 2977 MHz`, the search screened Stock, `+3000 MHz` and `+2000 MHz`, selecting `+3000 MHz`.
* **Verification:** all three goals ran 5 full minutes (15 logged verification minutes total: Balanced and Performance ran 5 minutes because of the positive memory offset, and Efficiency always runs 5 minutes next to its failure boundary). Balanced held 66 °C / 2797 MHz / 172 W, Efficiency 65 to 62 °C / 2737 MHz / 156 to 157 W (followed by an extra confirmation benchmark), and Performance 72 to 73 °C / 2932 MHz / 202 to 205 W.
* **Results** against Stock (`476.3 FPS`, 1 % low `244.0`, `287.9 W`, `74 °C`, `2737 MHz`):

  | Goal | Settings | FPS | 1 % low | W | Clock / temp |
  | :--- | :--- | ---: | ---: | ---: | :--- |
  | Balanced | 885 mV / 2797 MHz, memory +3000 MHz | 496.0 (+4.2 %) | 251.8 (+3.2 %) | 238.4 (−17.2 %) | 2805 MHz, 69 °C |
  | Efficiency | 835 mV / 2737 MHz, Stock memory | 479.8 (+0.7 %) | 245.6 (+0.7 %) | 211.3 (−26.6 %) | 2752 MHz, 66 °C |
  | Performance | 960 mV / 2977 MHz, memory +3000 MHz | 513.8 (+7.9 %) | 265.6 (+8.8 %) | 284.9 (−1.1 %) | 2925 MHz, 76 °C |

* **Restoration:** after completion, the tuner read-back matched the pre-run `auto-tuned-1` snapshot identically except for `savedAt`; `daily_paused` stayed false, Safe Mode stayed Normal with `driver_resets_24h` at 0, the checkpoint was cleared and the installed tray app was restarted.
* **Not run in this pass:** independent 60-minute stress tests on these three M13 results and an OS-shutdown or Stop-during-settling interruption test.

## v1.2.1 release validation (2026-12-21)

* **Automated checks:** formatting, Clippy and `cargo test --workspace` pass, as do the game interaction tests and the release import check (176 sources, five executables). `tools/check-release-notes.ps1 -Version 1.2.1` reports the release notes and changelog match.
* **Windows Sandbox:** the unsigned installer (15,654,733 bytes, SHA-256 `b53a997c69906c677027773c4ae2516c39da7f2f3471e8f7d380c58d0797321d`) passed a fresh install and an upgrade from v1.2.0. Each scenario checked the automatic service, the five program versions (1.2.1), both Stream Deck packages (1.0.1.0) and default removal with settings kept. PresentMon was unavailable offline as expected. No interactive wizard check, because the installer didn't change.
* **Maintainer checks on the reference PC:**
  * Exporting with stress-test passes and importing on the same card made the profiles ready for **Every day**.
  * A file from before v1.2.1 still asked for a stress test.
  * The error banner stayed in view.
  * Single-profile export, the card buttons, reordering in **Cards**, the edit form placement and scroll, and the switch animation all worked.
* **Not checked on hardware:** a card match after a Windows reinstall with a file exported by v1.2.1.
* **Published installer (2026-12-21):** the release workflow's installer (15,650,017 bytes, SHA-256 `2d847dd05f2026c7f1f31eb9a3e2136c7aaf914ca167d4770e23b05e3268375c`) also passed a fresh install and an upgrade from v1.2.0 in Windows Sandbox before publication. Component list v8 lists it and verifies with the compiled-in key.

## v1.2.2: unsettled Efficiency comparison (2026-12-21)

An unattended v1.2.1 Auto-tune run with all three goals on the reference card (driver 610.88, after the maintainer's factory reset) paused at 03:15 local time with "Cold Current did not return a complete measurement." and waited about two hours for **Resume**. Times below are UTC, from `millivolt-desktop.log`.

* **Before the pause:** the search started at 01:43, Balanced 885 mV / 2782 MHz with +3000 MHz memory passed its five-minute verification (171 to 174 W on the stress mix, 63 to 64 °C) and its comparison (500.8 FPS, 241.2 W, 67 °C). Driver resets during the search were logged at 01:49:13, 01:49:39 and 01:51:03 (`nvlddmkm` event 153), all during screening.
* **Efficiency verification:** 835 mV / 2722 MHz (2737 MHz sustained) passed all five minutes at 155 to 156 W. The card cooled from 63 °C in minute 1 to 59 °C in minutes 4 and 5.
* **Efficiency comparison:** the benchmark started at 02:13:05. Its warm-up hit the 60 s cap for comparisons before the temperature settled, and at 02:15:11 the trial was logged as `comparison: settled=false interference=false sections=true power=true one_pct_low=true clock=true`. Every other reading was complete. No driver reset occurred after 01:51:03.
* **State afterwards:** the card was at Stock, the checkpoint kept the Efficiency comparison queued, and the Balanced result stayed available.
* **Change in v1.2.2:** comparisons use the full 120 s warm-up limit, and an incomplete measurement is measured again once before Auto-tune pauses. Mock tests cover both.
* **First v1.2.2 run on hardware (2026-12-21, run by the maintainer):** a new three-goal search with the local v1.2.2 build ran unattended from 03:50 to 04:29 UTC (39 min 28 s) and finished without a pause, an incomplete measurement or a second measurement. The Efficiency verification cooled the card again (63, 61, 60, 59, 59 °C at about 155 W), and its comparison then settled within the 120 s limit. Against Stock (485.0 FPS, 291.8 W): Balanced 885 mV / 2782 MHz with +3000 MHz memory, 502.6 FPS (+3.6 %) at 240.7 W (-17.5 %); Efficiency 835 mV / 2722 MHz, 493.4 FPS (+1.7 %) at 214.6 W (-26.5 %); Performance 960 mV / 2962 MHz with +3000 MHz memory, 517.4 FPS (+6.7 %) at 286.5 W (-1.8 %). Performance verified at 70 °C, 2910 MHz and about 205 W on the stress mix.
* **v1.2.2 candidate checks:** formatting, Clippy and `cargo test --workspace` pass. The unsigned installer (15,654,504 bytes, SHA-256 `d1b34664a14ead5c7a286385ee2f61536a3b8fe5ee71963642e08efba34e1d81`) passed a fresh install and an upgrade from v1.2.1 in Windows Sandbox: automatic service, five program versions (1.2.2), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected.
* **Published installer (2026-12-21):** the release workflow's installer (15,645,639 bytes, SHA-256 `63a98feea6f6fcd23677c7c9764b972e30e2e2fcc80cd56f60e6f367141c9e9a`) also passed a fresh install and an upgrade from v1.2.1 in Windows Sandbox before publication. Component list v9 lists it and verifies with the compiled-in key.

## v1.2.3 release validation (2026-12-21)

* **Change:** the note beside **Cards** / **Table** on the Auto-tune results could not shrink below its one-line width (`flex_1()` without `min_w_0()`), so it pushed the switch past the result cards. Layout only; the maintainer reported it from a screenshot. Not checked in the running app before release.
* **Candidate checks:** formatting, Clippy and `cargo test --workspace` pass. The local installer (15,645,811 bytes, SHA-256 `89011f0124b1d959d43a4c003315f7365fe031ace4d571c35049b760c711c174`) passed a fresh install and an upgrade from v1.2.2 in Windows Sandbox: automatic service, five program versions (1.2.3), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected.
* **Published installer:** the release workflow's installer (15,649,331 bytes, SHA-256 `478c6506be99757a56ca143f7477399b4d53a251b3c5c0d322127b86865eb6e9`) also passed a fresh install and an upgrade from v1.2.2 in Windows Sandbox before publication. Component list v10 lists it and verifies with the compiled-in key.

## v1.2.4 development checks (2026-12-21)

Reference card, driver 610.88, local test build of `fix/v1.2.4` with only the version set to 1.2.4 (15,679,091 bytes, SHA-256 `da2568ecf1fd490dcb8cd7e0b388063586d57257a8bcfac9bacb0267b8b86a4e`). The release installer will have another hash. Times are local.

* **Windows Sandbox:** a fresh install and an upgrade from the published v1.2.3 passed: automatic service, five program versions (1.2.4), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected.
* **Host upgrade:** a silent install over v1.2.3 kept the everyday profile, settings, track record and overlay layouts.
* **One deliberate driver reset, approved by the maintainer:** with the app open and the keepalive running, 810 mV / 2722 MHz (which had failed in that morning's Auto-tune) was made the everyday profile and background Cold Current started its stress mix at 21:57:03. `nvlddmkm` 153 was logged at 21:57:06.9, with no `Display` 4101 and no event 14. The service counted it at 21:57:08.5 and logged confirmed Stock at 21:57:09.8, 2.8 s after the event. An independent status read also showed Stock. The service reported 1 driver reset, no Safe Mode, the everyday profile still saved and paused by the reset.
* **Banner:** **Tuning** showed "The graphics driver reset, so Undervolt is off" with the profile's name, **Improve stability** and **Stay at Stock**, and **Undervolt** was off in the sidebar. Applying the earlier everyday profile again removed it.
* **State afterwards:** the maintainer's everyday profile (835 mV / 2722 MHz) active again, counters cleared, Safety normal.
* **Not checked:** the buttons in the banner, the retry after an unconfirmed reset (mock tests only), a reset with nothing else drawing, and **Rebuild** and the **Capture** confirmation in the running app (no adaptive profile was saved on this PC).

## v1.2.4 release validation (2026-12-21)

* **Published installer:** the release workflow's installer (15,680,744 bytes, SHA-256 `4609619a608ebc7fe74155d6da84adc005d3ba5b0a5b6cc9e9c4149886b2e17b`) passed a fresh install and an upgrade from v1.2.3 in Windows Sandbox before publication: automatic service, five program versions (1.2.4), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected. Component list v11 lists it and verifies with the compiled-in key.
* **After publication:** `releases/latest/download/` served that installer and the signed list, both identical to the checked copies.

## simple-nvidia-undervolt 1.0.11 comparison (2026-12-22)

RTX 5070 Ti, driver 610.88, everyday profile 835 mV / 2722 MHz active throughout. Not elevated, and nothing was written to the card: only `status` and `--dry-run`, which upstream's source shows as read-only, and refused calls. Each call ran with v1.0.10, v1.0.11 and v1.0.10 again. Compared: the exit code and the exported tuning file without its time and version. The console text was the same too, apart from the `--help` text for `--gpu`.

| Calls | Cases | Result |
| :--- | :--- | :--- |
| `status --gpu 0 --out-tuning-file` | 2 | Same, 90 points |
| Dry run of every preset of the two RTX 50 families | 16 distinct | Same, 32 to 83 points |
| Dry run of custom settings: 835 mV / 2722 MHz, 885 / 2782 and 960 / 2962 with +3000 MHz memory, 925 mV, 1000 / 2797, memory only at +1500 and -500 MHz | 7 | Same |
| Dry-run replay of the exported tuning (`--in-tuning-file`) | 2 | Same, 90 points |
| Refused: 5 mV, 99999 MHz, +90000 MHz memory, GPU 7, an unknown option, `status --no-persist` | 6 | Same, exit code 1 |

`--help` also returned 0 from both. The v1.0.11 executable (8,104,960 bytes, SHA-256 `f77b9fe089f128002543a89594efff1924826a12c0cc3caa6f831925117c661f`) matches GitHub's digest, isn't code-signed, like v1.0.10, and Windows Defender found nothing in it.

**Live calls with v1.0.11** (approved by the maintainer, same day at 01:37 local time, elevated, card idle at 37 °C, about 3 s in total). The saved reference curve was backed up first and restored byte for byte.

* **Apply** `--mv 835 --mhz 2722 --no-persist --no-elevate`: exit 0. The exported tuning, the read-back and the tuning v1.0.10 had written for the same settings hold the same 90 offsets.
* **`clear`:** exit 0, and `status` exported no offsets.
* **`set-reference-curve`:** exit 0, 127 points with the same fields and voltages as the saved v1.0.10 capture. Clocks differ by -15 to +22 MHz, at 37 °C against 50 °C.
* **Side effects:** no logon task, no other file in `Program Files\simple-nvidia-undervolt`, no driver event. The everyday profile was applied again through the service (v1.0.10) with a matching read-back.

## Games on Parsec's virtual display (2026-12-22)

RTX 5070 Ti, driver 610.88, Windows 11 26300, Millivolt v1.2.4, PresentMon 2.6.1. The PC was used through Parsec. No real monitor was active, and Parsec's virtual display (119 Hz) was the only one. Wuthering Waves (`Client-Win64-Shipping.exe`) ran in front but Millivolt showed no game.

| Check | Result |
| :--- | :--- |
| Process name with limited query access | Read normally. The game isn't on an exclusion list. |
| Installed v1.2.4 CLI, `telemetry --pid` on the game | Connected, no frames |
| Same, on a D3D11 test window presenting at 60 FPS | Connected, no frames |
| Events in PresentMon's trace session | 8,900 to 10,600 per second, none lost |
| Same two checks after restarting `PresentMonSharedService` | No frames |
| PresentMon console, elevated, frames tracked to the display | 0 frames in 4 s |
| PresentMon console, elevated, `--no_track_display --no_track_gpu --no_track_input` | 238 frames in 4 s |
| Raw `Microsoft-Windows-DXGI` events from the test window | 727 in 3 s |
| `MonitorFromWindow` of the game, new display query | Virtual |
| GPU usage | 18 to 34 % in total. Per process: the game 32 %, every other process below 2 % |

`--no_track_display` alone is ignored with a warning while GPU tracking is on, so a first elevated run measured the same thing twice. The game's anti-cheat driver (`ACE-BASE`) was running throughout and isn't the cause, because frames arrive as soon as display tracking is off. **Track a specific game** with the game's process ID worked, without FPS.

**The fix, live (same day at 03:10, branch build of `feat/virtual-display-games` installed over v1.2.4, no process ID set).** The maintainer switched to the game, which kept the graphics card 32 to 41 % busy. The installed app started its overlay about 4 s later. The same build's `telemetry` command, without `--pid`, went from no target to `Client-Win64-Shipping.exe` with "not available on a virtual display" for its frames. For the 2 min 20 s before that, with other windows in front and the game running behind them, neither detected a game. Installer: 15,682,779 bytes, SHA-256 `c42ba5ed155f20e56f6f5302a83027d4d27ef08acf66540820faf8f8feeba71a`.

Not checked: a real monitor on this build, other virtual displays, USB display adapters, and the text on the Overlay page and in an in-game benchmark in the running app.

**Live frames from PresentMon's console program (same day, elevated, test windows only, nothing in Millivolt uses this yet).** `PresentMon-2.6.1-x64.exe` streamed one process to standard output with `--no_track_display --no_track_gpu --no_track_input --output_stdout --qpc_time_ms`. The delay runs from the frame's start to its row being read. "Flush" is a separate elevated process calling `ControlTraceW` with `EVENT_TRACE_CONTROL_FLUSH` on the program's trace session.

| Window | Flush | Delay p50 / p95 / max | Longest gap between rows |
| :--- | :--- | :--- | :--- |
| 60 FPS | none | 1,645 / 2,183 / 2,383 ms | 1,093 ms |
| 240 FPS | none | 1,001 / 1,542 / 1,679 ms | 1,090 ms |
| 60 FPS | every 100 ms | 324 / 401 / 439 ms | 110 ms |
| 240 FPS | every 100 ms | 288 / 371 / 409 ms | 110 ms |
| 60 FPS | every 30 ms | 130 / 182 / 199 ms | 110 ms |

Without flushing the rows matched the windows' own rates (61.0 and 240.1 per second). The flush runs leave out rows read in the first 2.5 s, and all 306 flush calls succeeded. The program used at most 0.52 % of one core and 12 MB. The cost of flushing itself wasn't measured. Killing the program left its trace session running every time, and `--terminate_existing_session` removed it. Not measured: 240 FPS with a 30 ms flush, a real game, and the program started by the service.

**FPS through the service, live (same day at 03:48, installed branch build, 15,863,270 bytes, SHA-256 `81abc385c8cc5a05f2b17b242e20de8fef11b1c5858cfe271c5753225be5e7e9`).** The service detected Wuthering Waves for the app, copied the console program to protected storage with the pinned hash and started it for the game's process ID. Read for 20 s over the service pipe, without elevation, while the app and the CLI read the same game:

| Check | Result |
| :--- | :--- |
| Frames | 1,199 in 19,967 ms: 60.0 FPS, the same from the count and from the frame times. The frame times add up to the elapsed time, so none are missing. |
| Frame time p50 / p95 / p99 / max | 16.6 / 17.1 / 17.1 / 17.3 ms |
| Delay p50 / p95 / max | 143 / 198 / 226 ms |
| Time between deliveries p50 / p95 / max | 105 / 116 / 116 ms |
| `telemetry --pid` | 60.0 FPS, 1 % low 57.7 to 58.6 FPS, DXGI, present mode unknown |
| Programs running for the three readers | One |
| CPU, share of one core | Service 0.34 %, console program below 0.01 %. Windows' System process 6.2 % and 9.9 % in two runs with the app running and 6.0 % without, so the app's share there, the flushing included, is somewhere between 0 and 4 %. |
| Quitting the app | The console program was gone within 10 ms, its trace session was gone when checked a second later, and the undervolt stayed on. After the app was started again, the capture started again by itself. |

Not checked: a game above 60 FPS through the service, a move between a virtual and a real monitor, closing the game, a service that is killed, and Windows Sandbox.

**The same build over a longer session (03:50 to 06:18, same game).** From the service's log:

* **Closing the game:** the capture ended at 06:18:31 and didn't start again. The console program and its trace session were gone when checked 16 minutes later, and the undervolt was still on.
* **One drop:** after 2 h 23 min the capture ended at 06:14:06 while the game ran, and started again at 06:14:36, after the hub's 30 s wait. The cause is unknown: neither side logged a reason. A compile and an off-screen render of the overlay ran in the same second, but the same work at 06:11 caused no drop.
* **Change:** a capture that had been giving frames is asked for again after 1 s, at most once per 30 s, and the service logs why each capture ended, how long it ran, its frame count and the program's exit code. Mock tests only so far.

## v1.3.0 development checks (2026-12-22)

Local build of `feat/virtual-display-games` at `5e7add3` (`Millivolt-Setup-v1.3.0.exe`, 15,870,161 bytes, SHA-256 `ec94b460900da14277aada06cf183d40fe2fb0b9c3669a24d75ab718c836b8ba`).

* **Automated checks:** formatting, Clippy and `cargo test --workspace` pass (613 passed, 14 ignored). The import check passes on the five staged programs.
* **Host upgrade:** the maintainer installed it over an earlier test build. All five programs match the build, and the service restored the everyday profile.
* **Wuthering Waves on Parsec's display:** the capture started 36 s after the game process, while the game was loading, and ran without a break for 915 s with 53,950 frames. Measured over the service pipe:

| When | FPS | Longest frame | Delay p50 / p95 / max |
| :--- | :--- | :--- | :--- |
| Loading, 20 s | 38.1 | 439 ms | 149 / 212 / 561 ms |
| About 1 min after the detection, 20 s | 59.8 | 82 ms | 144 / 197 / 230 ms |
| Just before closing, 7 s | 60.0 | 38 ms | 140 / 194 / 218 ms |

* **Closing the game:** the capture ended while the game was still shutting down, logged as "no one reads it any more" with its run time and frame count. The console program was gone. No driver reset or program crash was logged in the session.
* **Windows Sandbox:** a fresh install and an upgrade from the published v1.2.4 passed: automatic service, five program versions (1.3.0), both Stream Deck packages (1.0.1.0), kept settings and default removal. PresentMon could not be downloaded in the offline guests, as expected.
* **Not checked:** the quick recovery on hardware, because no capture dropped; a session as long as the one with the drop; a real monitor; a game above 60 FPS; frame capture in Sandbox, which has no GPU or PresentMon.

## Frozen 9.8 FPS on Parsec's display (2026-12-22)

Installed v1.3.0 build of `5e7add3`, Wuthering Waves on Parsec's display (3440 x 1440, 60 Hz, the only active one). Parsec's display was created at 19:01:05 and the game started at 19:02:29. The maintainer reported 10 FPS on the overlay.

| Source, between 19:04 and 19:09 | Reading |
| :--- | :--- |
| Millivolt's local API, 10 s | The same 9.817304 FPS, 101.86 ms and 4.69 FPS 1 % low in every message; `composed_flip`; `virtual_display` false |
| A new PresentMon session for the game (CLI, `--no-service`), 9 s | No stats and no frames; `virtual_display` true |
| The service's capture, 20 s | 60.0 FPS, 1,186 frames, longest frame 17.2 ms, delay p50 138 ms, max 209 ms |

* **Cause:** PresentMon had completed a few of the game's frames while Millivolt was still checking whether it was a game, and none after tracking began. The 2-second limit for stale stats started only at the first frame after that, so the old stats stayed, counted as PresentMon having frames, and kept the service's capture from starting.
* **Fix:** the limit starts when tracking starts, and a stray PresentMon frame no longer ends a running capture. Both cases are covered by mock tests.
* **Installed build with the fix** (SHA-256 `562d19669c083aaaebe1e40e46a713d79b9ad53710b943cd765f60a8b0d8468d`, same game process): the capture started about 7 s after Millivolt restarted, and the local API gave 59.9 to 60.0 FPS with 1 % lows of 55 to 58 FPS for 25 s. The restart alone would probably have cleared the old stats, so this doesn't prove the fix on hardware.

## v1.3.0 long session at 120 FPS (2026-12-22)

The installed build with the fix above (SHA-256 `562d1966...`), Wuthering Waves capped at 120 FPS on Parsec's display, the everyday profile at 835 mV, 19:27 to 22:03 local time.

* **No dropped capture.** One capture of the game ran from 19:27:33 to the last check at 22:03, 2 h 35 min. The session that dropped earlier had run for 2 h 23 min. So the quick recovery had nothing to recover from and is still covered by mock tests only.
* **Delay at the end of the session, 20 s through the service:** 120.1 FPS, 2,398 frames, none out of order, frame time p50 8.3 ms, p99 9.1 ms, longest 10.5 ms. Delay p50 134 ms, p95 187 ms, max 218 ms, the same as at 60 FPS.
* **Local API:** 118 to 121 FPS in the samples taken (6 to 45 s each), with 1 % lows of 104 to 112 FPS in calm scenes and dips to 45 FPS in busier play.
* **Interruptions:** the maintainer turned off V-Sync in Parsec at about 20:54 and Parsec reconnected at about 21:30. The overlay logged waits for the screen of 0.2 to 0.4 s at 20:53:56, 21:30:57 and 21:46:18 and carried on; the capture was not affected. The cause of the last one is unknown.
* **Resources:** private memory of the app (43 MB), the overlay (64 to 66 MB) and the service (8 MB) and their handle counts stayed level from 20:39 to 22:03.
* **No driver event, crash or Safe Mode trigger** in the Windows and Millivolt logs.
* **User name in logs** (next installed build, SHA-256 `7c9e5155ae72bcd2f4b23687a7896fd7a0a2698ceafc09305fe1bb2654bf9393`): the service logged a client under the user's profile folder as `C:\\Users\\<user>\\...`, and none of the 49 log lines written since the install held the user name.

## v1.3.0 on a real monitor (2026-12-23)

The installed build that leaves the user name out of logs (SHA-256 `7c9e5155...`, all five programs identical to the staged build), after a restart of the PC. Wuthering Waves on a 2560x1440 DisplayPort monitor, capped at 120 FPS, the everyday profile at 835 mV. Parsec was disconnected.

* **Detected as before:** the local API reports the game with `virtual_display: false` and the present mode `hardware_composed_independent_flip`.
* **FPS from PresentMon's service:** 119.7 to 120.1 FPS in 39 samples over 40 s, about 7 minutes after the game started, with 1 % lows of 101 to 114 FPS. The overlay was shown.
* **No virtual display capture:** the service log has no capture start since the restart.
* **Everyday profile** applied at sign-in. No driver event or Millivolt error, apart from the refused older component list that this development build expects.

## v1.3.0 release validation (2026-12-23)

* **Published installer:** the release workflow's installer (15,869,041 bytes, SHA-256 `f97a935a2c8bc378146c43eb4dd75dcb0fd64ae8253e6e3cc438e6367f050b46`) passed a fresh install and an upgrade from v1.2.4 in Windows Sandbox before publication: automatic service, five program versions (1.3.0), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected. Component list v13 lists it and verifies with the compiled-in key.
* **After publication:** `releases/latest/download/` served that installer and the signed list, both identical to the checked copies.
* **Not tested:** quick recovery after a dropped capture on hardware (mock tests only), Vulkan and OpenGL games on a virtual display, and virtual displays other than Parsec's.

## v1.3.1 damaged files (2026-12-23)

Local release build, installer of 15,964,959 bytes, SHA-256 `322d044b0384e20525c56dc8700cb9351cac60bc25ff108909a1a0201f77bef5`, in Windows Sandbox (offline, vGPU off).

* **Regular suite:** fresh install and upgrade from v1.3.0 passed: automatic service, five program versions (1.3.1), both Stream Deck packages (1.0.1.0), unchanged settings file and default removal.
* **Before the fix:** the installed v1.3.0 service stopped with a `daily.json` that was empty, all zeros or cut off ("failed to initialize ServiceEngine; stopping service").
* **Upgrade from that state:** v1.3.1 installed over it and its service started. It reported the everyday profile as lost, kept the damaged file unchanged and counted the unreadable `applying.lock` as one unclean stop.
* **With copies:** `daily.json`, `journal.json` and `applying.lock` damaged together (empty, zeros, cut off). Each time the service ran, restored the profile and the crash history, left the profile paused and counted one unclean stop, also after another service restart.
* **Files and copies damaged, and a `daily.json` from a newer version:** the service ran and kept every file.
* **App:** `settings.json` with 900 zeros was restored from its copy with its custom profile. With the copy damaged too, the app started with defaults. The message showed the right text both times (screenshots reviewed).
* **Not tested:** a real freeze or power loss, a damaged file on the reference PC, and **Reset to Stock** and **Dismiss** in the service while files are damaged (the service refuses changes from a Sandbox session; mock tests cover both).

## v1.3.1 release validation (2026-12-23)

* **Published installer:** 15,970,461 bytes, SHA-256 `589cf627f4d2d1b9b3125ac6f7ee3922935adbbe2146cb617fc65505b8525603`, built by the release workflow from `70091da` (tag v1.3.1). Before publication it passed the workflow's fresh install and upgrade tests on GitHub.
* **Windows Sandbox, before publication:** a fresh install and an upgrade from v1.3.0 passed: automatic service, five program versions (1.3.1), both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected. The damaged-files test above passed again on this installer.
* **First attestation:** `gh attestation verify` with the command in DEVELOPMENT.md section 6 returned 0 on the draft's installer. The certificate names `release.yml`, tag v1.3.1 and commit `70091da`.
* **After publication:** `releases/latest/download/` served that installer and component list v14. The list verifies with the compiled-in key.
* **Not tested:** a real freeze or power loss, and v1.3.1 on a PC with a working card.

## v1.4.0 overlay checks (2026-12-23)

Before release, on the reference PC (2560x1440, 125 % scaling, used through Parsec). The app ran in demo mode with copies of the maintainer's three real layouts; the installed service and the real settings were not touched (same hashes before and after).

* **Layout tests** (DirectWrite only, both Windows fonts): every choice of hardware and frame readings, every order of the groups, every undervolt state, and usual, longest and missing readings. Nothing is cut off, nothing overlaps, texts on a line share a baseline, and the card's size never depends on its readings.
* **Memory line** (added after the demo run): about 690,000 more cards, every choice of readings next to VRAM, RAM and the undervolt, with rules for the columns and the space around each label. 240 pictures of the column choices (16 sets of readings, five undervolt states, with VRAM, RAM or both) were looked at. Fixed from them: RAM right up against the VRAM value, and an undervolt state too close to VRAM when it comes first.
* **Pictures:** 162 from the real renderer over a dark, a bright and a busy background. Fixed from them: thin texts that were weak on bright backgrounds, uneven gaps, and labels one pixel higher than their values (the maintainer noticed the last one).
* **Saved layouts:** Classic Compact (0.88, never changed) got the new card and 42 %. Top Bar (0.9, attached) and Minimal (0.9) got 80 % and kept everything else. The files stayed version 1 until the first change.
* **Every option, clicked:** all 23 switches and readings of the card and 19 of the top bar, one at a time, with the saved file and the real overlay window compared each time. Also Size, Opacity, Distance from edge, all positions, Shape, Bar style, Graph updates, scale and range, burn-in protection, two themes, order, save a copy, Delete and Reset. A restart brought the same overlay and preview back.
* **Found this way:**
  * **Sliders on the Overlay page didn't save on release, also in v1.3.1.** Every slider hears the mouse button go up, and the first one cleared the drag of another. The value was saved only with the next change. Fixed, with a test.
  * Turning **Frame rate** off and on left **1% lows** off. Fixed, with a test.
* **Open logs folder** opened both folders without administrator rights.
* **Time to paint and read back one picture** (three alternating runs, v1.3.1 against v1.4.0): card with unchanged readings 1,106 to 1,229 µs against 349 to 441; card when a reading changes 1,082 to 1,216 against 1,176 to 1,312; top bar with unchanged readings 700 to 820 against 390 to 432. Readings change twice a second, the graph up to 60 times.
* **Windows Sandbox:** the installer of this state (still numbered 1.3.1; 15,965,980 bytes, SHA-256 `63af49115a89b99dff0e200a62d6222ad67970c42c5879f77fb0c07093d3072d`) passed a fresh install and an upgrade from v1.3.0: automatic service, five programs, both Stream Deck packages (1.0.1.0), unchanged settings file and default removal. Only the place of VRAM, RAM and the logo changed after it, so Sandbox was not repeated.
* **Window order** (Windows Sandbox, the real overlay program, a borderless and a topmost test window as the game): 200 switches between the game and two windows, none in the wrong order. Another window covered the overlay after 1 ms (median; longest 37). Back in the game the overlay was behind it for 3 ms with the graph moving and 8 ms with it still (median; longest 15). The Start menu left it in view. Following a game cost 16 ms of processor time in 5 s. The desktop app's part, finding a real game's window, was not run there.
* **Window order, corrected on 2026-12-24.** The maintainer tried commit `fb4ff24` over Wuthering Waves: the overlay stayed above Millivolt and T3 Code. The game runs as administrator, and Windows refused the place next to it; the test windows above all had the same rights as the overlay. With the test game as administrator and the overlay as a normal program, that build was wrong in all 160 switches to another window. The corrected one had none wrong in 200: another window covered the overlay after 1 ms (median; longest 46), and back in the game the overlay was behind it for 6 ms with the graph moving and 10 ms with it still (median; longest 15). The maintainer then confirmed commit `3acf3ac` over Wuthering Waves on the reference PC: Millivolt and T3 Code cover the overlay.
* **Not tested:** other real games, a real monitor, how calm the steadier numbers look in a game, other displays and scalings on screen (100, 200 and 300 % only as pictures), Independent Flip and GPU load in a game, and the **Report a bug** button in a browser (its address was checked).

## v1.4.0 on a real monitor (2026-12-24)

The installed test build of commit `3acf3ac` (the same code as `970c07e` on `main`), on the reference PC. Wuthering Waves, full screen on the 2560x1440 monitor at 100 % scaling, capped at 120 FPS, with a second monitor on and Parsec disconnected. The everyday profile at 835 mV stayed applied. The game got no input.

* **Independent Flip:** the present mode was `hardware_composed_independent_flip` with the overlay shown and with it off, as with v1.3.0.
* **Steadier numbers** (45 readings about 1 s apart): 119.2 to 120.2 FPS. 1% low 108.3 to 113.1, changed in 30 % of the readings, by 2 at most (v1.3.0: 101 to 114). CPU usage 9.9 to 21.3 %, by 5 at most.
* **Virtual display** (Parsec's, the night before, 2 x 45 readings, same game and cap): 1% low 108.3 to 111.6 and 110.1 to 112.8, by 1 at most (before v1.4.0: 96 to 114). CPU usage 12.2 to 21.8 % and 11.5 to 22.8 %, by 6 at most.
* **Cost of the overlay** (eight alternating blocks of 20 s, 64 settled readings each way): GPU load 40.1 % with it and 39.3 % without, GPU power 104.0 and 104.2 W, 120.0 FPS both ways, 1% low 111.7 and 112.8. The power differs more between blocks of the same kind (102 to 106 W) than between the two.
* **Window order:** a test window opened over the game covered the overlay 10 of 10 times. After it closed, the overlay was back above the game 10 of 10 times.
* **Readable** over the game's own screen, and in **Always on** over full-screen white, light blue and black windows (cropped screenshots looked at).
* **Leaving with the game.** In that build the overlay stayed for 301 ms after the game's window was gone. The game hides its window first, closes it about 20 ms later, and its process ends 3 to 7 s after that. With the first version of the fix it was gone after 12 ms.
* **An extra window.** That first version also hid the overlay twice for 0.4 s while the game started. Reproduced with the real overlay program and test windows on a desktop of their own: it hid in 30 of 30 tries when an extra window of the game closed, and in none of 100 with the final version. The final version hid 5 ms after a closed window and 6 ms after a minimized one (median of 100 each; longest 16), and showed again 15 ms after the window came back.
* **The final version in the real game** (test build of 15,981,541 bytes, SHA-256 `70df26e5cf1094bdc88eeceed762b5aaf4d903112919c7c81bb7dd646ff78663`, installed over the first one): the overlay left 6 ms after the game's window. While starting, the game opened and closed three full-screen dialog windows of its own above its main one, and the overlay stayed shown the whole time.
* **Frame-time graph, before and after** (the start of Wuthering Waves recorded once through the PresentMon Service, then replayed through both versions' drawing code at 60 Hz, Classic Compact at 100 %). The recording has frames of up to 962 ms and deliveries up to 2.0 s late (half within 27 ms, 90 % within 335 ms). Shown 14 s after the first frame, the old graph stopped short of the left edge in 525 and of the right edge in 167 of 3,660 pictures; the new one in none. Moved back by whole pixels, 5.9 % of the old and 93 % of the new pictures were identical to the one before, and the average difference fell from 0.72 to 0.04 of 255 brightness steps. Drawing and reading back a picture took about 0.9 ms with both. The test build with the new graph (15,988,874 bytes, SHA-256 `f9295560c771fcb2de78275e13c5558041df6f4824f4792fb5439471d2fb3d87`) was installed on the reference PC, where the maintainer looked at the graph and approved it. Its effect on the game's frame rate and power was not measured again.
* **A blink when the game is clicked** (window order read about every 0.5 ms, Wuthering Waves on one monitor, the other window on the second). With the overlay just above the game's window, the game was above the overlay for 2 to 12 ms after 10 of 14 clicks. With the fix (test build of 15,994,426 bytes, SHA-256 `f100892c827e91cb7bed9ee1a1f0792be3b0139fd853885e3e680a20ee46f940`) the overlay stayed above the game after all 7 clicks, and the maintainer saw no blink. A window dragged over the overlay was not tried in the real game, only with test windows. Leaving with the game still works: 30 of 30 closed and 30 of 30 minimized test windows. The overlay used 0.8 % of one processor core over 10 s with the graph shown.
* **Cost of looking for a game** (reference PC, 200 looks at an ordinary app through the PresentMon Service): 0.03 ms per close look (median: 2 µs for the focused process, 16 µs for the frame rate, 12 µs for the frames). Reading the focused window's program name each time would have added 0.12 ms. At 20 looks per second that is less than 0.1 % of one processor core, for the few seconds it lasts.
* **Finding a real game** (test build of 15,998,035 bytes, SHA-256 `d6c3b87e8bbb37095312085d0435ebec010c90f7b269f94ab82ba5a574ecf3f6`, Wuthering Waves). Millivolt was restarted with the game open, then the game was clicked: the overlay showed after 1.2 s, against 2.2 s with the build before (one try each). About 1.0 s of it passed before the overlay program was started, which includes waiting for the next snapshot (up to 0.5 s); the program needed the rest. When the game itself was started, the overlay came 8.8 s after its window last got the focus. That includes the time the game loads, which was not measured.
* **An input every 50 s.** Windows reported one input exactly every 50.0 s while the game ran, with the pointer still, and none in the 73 s after it closed. Idle time alone doesn't show that nobody is at the PC while this game runs.
* **Not tested:** other real games, a bright scene in a real game, and how calm the numbers feel while playing.

## v1.4.0 games in a window (2026-12-24)

The real overlay program with a test window as the game, on a desktop of their own that nobody sees, on the reference PC (two 2560x1440 monitors at 100 % scaling). The desktop app wasn't part of it.

* **Place:** 6 px from the inner corner of the window when it was normal, maximized, without a border and on the second display. A borderless window over the whole display, and no game window (as in **Always on**), put it back in the display's corner.
* **Partly off the display:** with half of the window past the left edge, the overlay stayed at that edge. With about 30 px of the window left above the taskbar, it hid.
* **Small windows:** drawn smaller in a window with 200 px and with 124 px of inner width.
* **Leaving:** gone after the window was minimized and closed, back after it was restored.
* **Following** a window that moved 1,500 px/s in steps of 4 ms: one step behind (median 4.0 ms, 95 % within 4.7 ms, longest 6.0 ms), with and without the graph.
* **Processor time** (release build, no graph, 8 s each): 31 ms per second while the window moved. At rest none was counted, in a window and full screen. `DwmFlush` returned 361 times a second there.
* **In use** (test build of 15,994,482 bytes, SHA-256 `b5aefec38a7dcf98e9275312d02e82abc99cf856f1784dd502910d425f1f3b78`, installed by the maintainer, commit `3edd3e0`): the maintainer tried it with Simple Video Editor, an app that Millivolt takes for a game, and called it perfect. No real game was tried in a window yet.
* **Not measured:** the desktop app's choice of window, and other scalings. Microsoft doesn't document which pixels `GetWindowInfo` counts for a program that Windows scales up, so the code takes only the proportions of the window from it.

## v1.4.0 readability (2026-12-26)

The maintainer tried the build of `3edd3e0` over several games on the reference PC (a bright sky, two maps, a dark menu and a pixel-art game) and found the look good, but the numbers slightly hard to read with text of the game behind them. The new look was measured on their screenshots, with the old overlay taken off by reversing its blend and its text filled in, so the scenes are close to the game but not exact.

| | Before | Now |
| :--- | :--- | :--- |
| Card at 100 % | 232 x 122 | 242 x 115 |
| Game shining through, average of the card | 48 % | 38 % |
| Contrast of digits, Genshin Impact map | 3.5 | 5.9 |
| Contrast, bright sky | 2.5 | 3.8 |
| Contrast, plain white | 1.9 | 2.9 |

* **Contrast** is the digits against the brightest tenth of the pixels within 3 px of them, as a WCAG ratio, from the sketch with these settings.
* **Time to paint and read back one picture** (three alternating runs): 2.03 to 2.04 ms when a reading of the card changes, against 1.08 to 1.15 before. Unchanged readings 0.31 ms both ways. Readings change twice a second.
* **Pictures:** 403 from the real renderer. Found from them: **SAFE MODE** lost its last letters on the default card. Fixed, with a test. The top bar and Minimal kept their exact size.
* **In real games:** the maintainer installed this build, pressed **Reset** on Classic Compact and sent screenshots from Genshin Impact (map) and a pixel-art game with a large timer behind the card. The screenshots show the 50 % background and the lower graph. All readings are readable in both; the timer stays visible behind them, dimmer than the digits.
* **Windowed game and edited layouts:** the maintainer then tried a game in a window and layouts they had edited, and reported that everything works. Which game and which layouts were not noted.
* **Not measured:** what the shade costs the graphics card in a real game.

## v1.4.0 release validation (2026-12-26)

* **Published installer:** 16,012,125 bytes, SHA-256 `a5040513e45a131640d675b0471955c88ae1ac6beb0802f95a54ce79261cde18`, built by the release workflow from `805f6cf` (tag v1.4.0). Before publication it passed the workflow's fresh install and upgrade tests on GitHub.
* **Windows Sandbox, before publication:** a fresh install and an upgrade from v1.3.1 passed: automatic service, five program versions (1.4.0), storage and concurrent service clients, both Stream Deck packages (1.0.1.0) and default removal. PresentMon was unavailable offline as expected. The local release candidate (15,999,181 bytes, SHA-256 `e9230f976e6a97c360470d6e272b1417962b3b0f4663e04e6697196d9d463fcf`, same source) had passed the same tests.
* **Game test of the release candidate:** the maintainer was asked to check the everyday profile, clicks into the game, switching between windowed and fullscreen, a window over the game, and minimizing and closing. They reported that it works. The game was not noted.
* **Attestation:** `gh attestation verify` with the command in DEVELOPMENT.md section 6 returned 0 on the draft's installer and on the published one.
* **After publication:** `releases/latest/download/` served that installer and component list v15. The list verifies with the compiled-in key.
* **Not tested:** the published installer on a PC with a graphics card, the changes to sleep, Safe Mode and Auto-tune on a real card, and what the overlay's shade costs the graphics card in a game.

## v1.4.1 release validation (2026-12-26)

* [Release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/51995303867) built the installer from `a3a2788` (tag v1.4.1). Fresh installation and upgrade passed on GitHub. The downloaded draft passed `gh attestation verify` for the release workflow and tag.
* Windows Sandbox passed a fresh install, upgrade from v1.4.0 and default removal with that draft. The service started automatically, all five programs reported 1.4.1, storage and concurrent client checks passed and both Stream Deck packages reported 1.0.1.0.
* The [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.4.1) matched the tested draft at 16,072,779 bytes and SHA-256 `30cb214afb3937b4726d8d4382d9a2e67c0ad6932af95855c66dd18c6861dbaf`.
* The initial signed component list v16 still offered v1.4.0. The maintainer published v17 pointing to the tested v1.4.1 installer. The local manifest and signature match both asset digests on the latest release.
* These checks did not exercise a live GPU, a driver reset, Auto-tune or a game.

## v1.5.0 Sandbox check before the release candidate (2026-12-27)

* **Test installer:** 16,165,769 bytes, SHA-256 `883cdd8245cb74dc1cc86ae9ddc12d4afb3f39056c4228c8f2539d9a8f633041`, built from `211bbcc` with only the version changed to 1.5.0. It was not committed or published. The release candidate needs its own run.
* **Windows Sandbox:** a fresh install and an upgrade from the published v1.4.1 installer passed: automatic service, five program versions (1.5.0), storage and concurrent client checks, both Stream Deck packages (1.0.1.0) and default removal. The upgrade kept the trusted state and the settings file.
* **Settings from v1.4.1:** the v1.4.1 app opened with a prepared `settings.json` (Graphite theme, **List** view, the overlay always on, F7 and Ctrl+Alt+2 shortcuts, a custom profile as favorite). After the upgrade the new app opened twice in **Dark** with the profile, its star and the overlay in place (screenshots reviewed). No setting was lost and no damaged-file message appeared. The app did not rewrite the file, so the old theme name stayed in it.
* **Not tested:** changing and saving a setting after the upgrade, pressing the shortcuts, PresentMon, tuning, and Windows 10.

## v1.5.0 release candidate (2026-12-27)

* **Installer:** 16,167,909 bytes, SHA-256 `79e86e3131d4e6120536bfcfac4c241f2d329900e7d39b3c3eadc6ef7ee1b8e5`, built locally from `a366097`, which includes the service fixes from #84. Not code-signed and not published.
* **Quality gates:** formatting, Clippy, 763 workspace tests (14 hardware tests ignored), the desktop tests in a release build, the notices check and the game interaction checks passed. The Stream Deck checks and packaging (22 tests) passed on `4824b34`; the plugin didn't change after that.
* **Windows Sandbox:** a fresh install and an upgrade from the published v1.4.1 installer passed: automatic service, five program versions (1.5.0), storage and concurrent client checks, both Stream Deck packages (1.0.1.0) and default removal.
* **Reference machine** (RTX 5070 Ti, driver 610.88, the candidate installed over v1.4.1 by the maintainer): the service restored the everyday profile after the upgrade, and the profiles, favorites, shortcuts and 19 hours of track record were kept. **Try**, **Every day**, **Reset to Stock** and **Undervolt** back on worked with Auto-tune verified profiles, each confirmed by the service state. A **Quick** benchmark with one run each of Stock and the everyday profile finished with 495.8 FPS, 219 W and +35.8% efficiency for the profile, and the restore was confirmed. No driver reset was recorded. Every page was reviewed in **Dark** and **Light**.
* **Not tested:** removal with **Select all**, the everyday profile at a new sign-in, a driver reset, a stress test, Auto-tune, a game, and Windows 10.

### Second candidate, with the accent and card changes (2026-12-27)

* **Installer:** 16,180,055 bytes, SHA-256 `b6cc3c71c66b50be35ba3f356dae03e30932f2fbda5415c2c22b384ded854751`, built from the code in `9c5cf1c`. Not code-signed and not published.
* **Windows Sandbox:** the full suite passed again: a fresh install, an upgrade from the published v1.4.1 installer and default removal.
* **Select all removal:** a temporary copy of the guest script clicked through the uninstaller. The program, service, shortcut, uninstall entry, settings, benchmark data and logs were gone. The guest has no NVIDIA card, so the uninstaller showed its warning that Stock could not be confirmed, as intended.
* **Linked data folder:** with `C:\ProgramData\Millivolt` replaced by a junction, `setup remove-data` with and without `--keep-logs`, and a silent uninstall, removed only the link. The files it pointed to stayed.

### Third candidate, with function-key shortcuts (2026-12-27)

* **Installer:** 16,183,282 bytes, SHA-256 `b2869d659cf581c70b43fb27c6cd2b705e4bf67f41ea261e411558eef41eacc0`, built from `16cb663`. Not code-signed and not published.
* **Quality gates:** formatting, Clippy, 763 workspace tests (14 hardware tests ignored) and the game interaction checks passed.
* **Windows Sandbox:** a fresh install, an upgrade from the published v1.4.1 installer, default removal, **Select all** removal and removal with a linked data folder passed.
* **Not tested:** pressing a function-key shortcut in a game, and this build on the reference machine.

### Fourth candidate, with Voltage color and the new switches (2026-12-27)

* **Installer:** 16,189,937 bytes, SHA-256 `d7a2777582fb056ea9ee70ef92666fc9ac10a7bf6335449cd1c50e23e011bfdb`, built from `4004d11`. Not code-signed and not published.
* **Quality gates:** formatting, Clippy, 767 workspace tests (14 hardware tests ignored) and the game interaction checks passed.
* **Windows Sandbox:** a fresh install, an upgrade from the published v1.4.1 installer, default removal, **Select all** removal and removal with a linked data folder passed.
* **In a game:** the maintainer saw the overlay's voltage in the chosen color (Blorp) on the reference machine, with the build from `b5fe7e6`. The overlay code is the same in this candidate.
* **Not tested:** pressing a function-key shortcut in a game, and this build on the reference machine.

### Fifth candidate, without the accent line on selected buttons (2026-12-27)

* **Installer:** 16,190,560 bytes, SHA-256 `27f7c9d7e80980d0262673a1426dff2a38cd7b509447010e9d0539ec7f92362e`, built from `19afcff`. Not code-signed and not published.
* **Quality gates:** formatting, Clippy, 767 workspace tests (14 hardware tests ignored) and the game interaction checks passed.
* **Windows Sandbox:** a fresh install, an upgrade from the published v1.4.1 installer, default removal, **Select all** removal and removal with a linked data folder passed.
* **Not tested:** pressing a function-key shortcut in a game, and this build on the reference machine.

### Sixth candidate, with mV logo baseline alignment and updated notices (2026-12-27)

* **Installer:** 16,192,719 bytes, SHA-256 `70f86a6327b77c116a3384f020b292eaa3c3af2fbee887b493dd93b3b3655ba8`, built from `70556a8`. Not code-signed and not published.
* **Quality gates:** GitHub CI passed on `70556a8` (768 workspace tests passed locally on `9e0206f`; `70556a8` only updated docs, notices and the README overlay image).
* **Windows Sandbox:** a fresh install, an upgrade from the published v1.4.1 installer and default removal passed: automatic service, five program versions (1.5.0), storage and concurrent client checks, and both Stream Deck packages (1.0.1.0).
* **Not tested:** **Select all** removal and linked-folder removal were not re-run on this build (last passed on the fifth candidate; installer removal logic did not change); pressing a function-key shortcut in a game, and this build on the reference machine.

### Seventh candidate, with cleaner overlay shading, larger Top Bar text and matching stat order (2026-12-27)

* **Installer:** 16,192,533 bytes, SHA-256 `93d41ef43580d4f73fee7b77e0b5f6c875bce0dfa85e59050d2b4352eb2fccb6`, built from `d020253`. Not code-signed and not published.
* **Quality gates:** formatting, Clippy, all 769 workspace tests (14 hardware tests ignored), Stream Deck plugin checks and packaging (22 tests, `1.0.1.0`), release-notes check, third-party notices check, and game interaction policy and import checks passed.
* **Windows Sandbox:** a fresh install, an upgrade from the published v1.4.1 installer and default removal passed: automatic service, five program versions (1.5.0), storage and concurrent client checks, and both Stream Deck packages (1.0.1.0).
* **Not tested:** **Select all** removal and linked-folder removal were not re-run on this build (last passed on the fifth candidate; installer removal logic did not change); pressing a function-key shortcut in a game, and this build on the reference machine.

## v1.5.0 release validation (2026-12-27)

* [Release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/52119039950) built the installer from `059ff22` (tag `v1.5.0`). Quality gates, game interaction checks, fresh installation and upgrade from v1.4.1 passed on GitHub.
* **Attestation:** `gh attestation verify` with the command in DEVELOPMENT.md section 6 returned 0 on the downloaded draft installer for `release.yml` and `refs/tags/v1.5.0`.
* **Windows Sandbox, before publication:** a fresh install, an upgrade from the published v1.4.1 installer and default removal passed on the downloaded draft: automatic service, five program versions (`1.5.0`), storage and concurrent client checks, and both Stream Deck packages (`1.0.1.0`).
* **After publication:** the [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.5.0) matched the tested draft at 16,187,202 bytes and SHA-256 `77e3a631bace188608287fdf10e41c85c7fdefb6208dc04fbc0a80f551f83859`, served as latest alongside signed component list v18 (`components-manifest.json` and `components-manifest.json.minisig` match the local files and verify with the compiled-in key).
* **Not tested:** the published installer on a live NVIDIA card, a driver reset, a stress test, Auto-tune, pressing a function-key shortcut in a game, and Windows 10.

## v1.5.1 release validation (2026-12-27)

* [Release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/52134090924) built the installer from `54a3f68` (tag `v1.5.1`). Quality gates, game interaction checks, fresh installation and upgrade from v1.5.0 passed on GitHub.
* **Attestation:** `gh attestation verify` with the command in DEVELOPMENT.md section 6 returned 0 on the downloaded draft installer for `release.yml` and `refs/tags/v1.5.1`.
* **Windows Sandbox, before publication:** a fresh install, an upgrade from the published v1.5.0 installer and default removal passed on the downloaded draft: automatic service, five program versions (`1.5.1`), storage and concurrent client checks, and both Stream Deck packages (`1.0.1.0`).
* **After publication:** the [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.5.1) matched the tested draft at 16,192,708 bytes and SHA-256 `8ca72751aa88c2384bb5b2c032c1ac68c4335c163a1da203938abcc817b140b8`, served as latest alongside signed component list v19 (`components-manifest.json` and `components-manifest.json.minisig` verify with the compiled-in key via `repository_manifest_verifies_with_compiled_in_key`).
* **Not tested:** the published installer on a live NVIDIA card, a driver reset, a stress test, Auto-tune, removal with **Select all**, and Windows 10.

## v1.5.2 release validation (2026-12-27)

* The [release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/52169808348) built the installer from `cf044a1` (tag `v1.5.2`). Quality gates, game interaction checks, fresh installation and upgrade from v1.5.1 passed on GitHub.
* **Attestation.** The downloaded draft installer passed `gh attestation verify` for `release.yml` and `refs/tags/v1.5.2` using the command in DEVELOPMENT.md section 6.
* **Windows Sandbox.** Fresh installation, upgrade from v1.5.1 and default removal passed with the draft installer. Both runs verified automatic service startup, five program versions (`1.5.2`), storage, concurrent clients and both Stream Deck packages (`1.0.1.0`).
* **After publication.** The [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.5.2) matched the tested draft at 16,199,951 bytes and SHA-256 `1310627a999aa1bc2d40ecdb3e08519d8f641575a2fc514ca2705376bc08691b`. The latest download URLs served manifest v20 and its signature. Both matched the local files and passed `repository_manifest_verifies_with_compiled_in_key`.
* **Not tested.** Live NVIDIA hardware, driver resets, stress testing, Auto-tune, removal with **Select all** and Windows 10.

## v1.5.3 release validation (2026-12-28)

* The [release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/52350122284) built the installer from `bc1d0ab` (tag `v1.5.3`). Quality gates, game interaction checks, fresh installation and upgrade from v1.5.2 passed on GitHub.
* **Attestation.** The downloaded draft installer passed `gh attestation verify` for `release.yml` and `refs/tags/v1.5.3`.
* **Windows Sandbox.** Fresh installation, upgrade from v1.5.2 and default removal passed with the draft installer. Both scenarios verified automatic service startup, five program versions (`1.5.3`), storage, concurrent clients and both Stream Deck packages (`1.0.1.0`). A local candidate also showed disabled downloads for matching PresentMon and PawnIO driver versions and available downloads for older versions using test registry entries.
* **Overlay.** The rebuilt overlay stayed visible and topmost during a Win+Shift+S cancellation check with a temporary window. See [the window trace](hardware-notes.md#windows-screen-snips).
* **After publication.** The [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.5.3) matched the tested draft at 16,210,514 bytes and SHA-256 `d053db7d70f5cdde214e87e5c62f89ca92e75e3992b760b57711ac954a1f8e96`. The latest download URLs served the same installer and the local manifest v21 and signature. The downloaded pair passed verification with the compiled-in public key.
* **Not tested.** In-game screenshot capture with the released desktop app, live tuning, driver resets, stress testing, Auto-tune, removal with **Select all** and Windows 10.

## v1.5.4 release validation (2026-12-29)

* The [release workflow](https://github.com/Gimbuhh/Millivolt/actions/runs/52499288428) built the installer from `d3610fb` (tag `v1.5.4`). Quality gates, game interaction checks, fresh installation and upgrade from v1.5.3 passed on GitHub.
* **Attestation.** The downloaded draft installer passed `gh attestation verify` for `release.yml` and `refs/tags/v1.5.4`.
* **Windows Sandbox.** Fresh installation, upgrade from v1.5.3 and default removal passed with the draft installer. Both scenarios verified automatic service startup, five program versions (`1.5.4`), storage, concurrent clients and both Stream Deck packages (`1.0.1.0`).
* **Overlay.** Verified live on the reference machine (2560 × 1440, 100% scaling) over Megabonk for faster Alt-Tab switching, keeping the overlay visible while Alt+Tab is held down, and Top Bar / Minimal alignment across Size levels (75% to 175%), plus `OffscreenHud` pixel checks at 75% to 200%.
* **After publication.** The [published installer](https://github.com/Gimbuhh/Millivolt/releases/tag/v1.5.4) matched the tested draft at 16,206,718 bytes and SHA-256 `751c46a4cbc980f4ab55bea6c722993fbd11a682a32fe4a015ec3ef7143dee37`. The release serves manifest v22 and its signature, verified with the compiled-in public key via `repository_manifest_verifies_with_compiled_in_key`.
* **Not tested.** Live tuning, driver resets, stress testing, Auto-tune, removal with **Select all** and Windows 10.
