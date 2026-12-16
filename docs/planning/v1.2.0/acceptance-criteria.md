# Millivolt v1.2.0 · Release acceptance criteria

[Planning index](README.md) · Planned work, based on v1.1.0. No live test is authorized by this document.



| Priority | Meaning |
|---|---|
| 🔴 Release blocker | Must pass before release |
| 🟠 Performance target | Expected improvement. Investigate and explicitly review any misses |
| 🔵 Stretch target | Desirable improvement that doesn't delay release |

Calibrate numerical thresholds during M1 and M3. Freeze them before final comparisons. Safety requirements are mandatory throughout.

---

## 1. Auto-tune duration

Our fourth Auto-tune run completed in **49 minutes and 18 seconds**.

That gives us a useful historical reference.

| All three goals | Duration | Reduction |
|---|---:|---:|
| v1.1.0 reference | 49:18 | |
| Minimum improvement | 44:22 | 10% |
| Target | 35:00 | 29% |
| Excellent | 30:00 | 39% |
| Stretch | 25:00 | 49% |

Establish separate targets for individual goals.

| Selection | Target | Stretch |
|---|---:|---:|
| Efficiency | 12–18 min | 10 min |
| Balanced | 18–25 min | 15 min |
| Performance | 18–25 min | 15 min |
| All three | 30–40 min | 25–30 min |

These are research targets for the reference machine. Individual GPUs, thermal conditions and measurement noise will affect duration.

#### Acceptance criteria

- 🔴 No reduction in required safety margins to achieve faster completion.
- 🔴 No skipping mandatory verification simply because a search is taking too long.
- 🔴 Uncertain measurements receive additional investigation.
- 🔴 History-assisted searches must satisfy the same quality requirements as fresh searches.
- 🟠 At least 20% lower median duration for all three goals in matched reference-card comparisons.
- 🟠 At least 10% lower median duration for individual goals.
- 🔵 At least 40% lower median duration for all three goals.

Measure:

- Time until the first verified profile.
- Time spent waiting for thermal stabilization.
- Time spent on unsuccessful candidates.
- Number of driver resets.
- Number of equivalent configurations tested.
- Worst-case and 95th-percentile simulated search duration.

**Time until the first verified profile** could be particularly meaningful to users thanks to our progressive results system.

---

## 2. Auto-tune result quality

This is the most important performance-related acceptance category.

We need to establish whether v1.2.0 actually produces better undervolts.

### 2.1 Reference results

Reference RTX 5070 Ti, fourth Auto-tune run

| Metric | Stock | Efficiency | Balanced | Performance |
|---|---:|---:|---:|---:|
| Voltage | Stock | 820 mV | 895 mV | 970 mV |
| Clock | Stock | 2700 MHz | 2820 MHz | 3000 MHz |
| Memory offset | 0 | 0 | +3000 MHz | +3000 MHz |
| Average FPS | 565.3 | 571.4 | 585.9 | 605.5 |
| GPU power | 297.6 W | 222.1 W | 256.6 W | 297.6 W |
| Performance change | | +1.1% | +3.6% | +7.1% |
| Power change | | −25.4% | −13.8% | 0% |
| FPS per watt | 1.90 | 2.57 | 2.28 | 2.03 |
| Efficiency improvement | | +35.4% | +20.2% | +7.1% |

These are already very good results. We shouldn't assume that the new algorithm will dramatically improve every one of them.

However, we should expect it to find comparable or better solutions more efficiently.

### 2.2 Efficiency

**Objective:** Minimize measured GPU power while maintaining Stock performance within a defined tolerance.

| Metric | Proposed acceptance threshold |
|---|---:|
| Average FPS vs Stock | No more than 1% lower |
| 1% low vs Stock | No more than 3% lower |
| Power vs v1.1.0 Efficiency | No more than 2% higher |
| Stability | All required verification passes |
| Memory overclock | Only retained when beneficial |

The algorithm should prefer the lower-power candidate when performance differences are insignificant.

For example, consider these hypothetical results.

| Candidate | FPS | Power |
|---|---:|---:|
| Stock | 565 | 298 W |
| A | 571 | 222 W |
| B | 567 | 209 W |
| C | 560 | 198 W |
| D | 550 | 185 W |

Candidate C deserves investigation because its average FPS is within 1% of Stock. Whether it qualifies depends on repeat measurements, frame consistency and the uncertainty around that difference.

Candidate D would miss the Efficiency performance requirement.

This is where adaptive searching could outperform the current algorithm considerably.

### 2.3 Balanced

**Objective:** Find the most attractive compromise between performance and power savings.

Retain the agreed power-budget approach while adding explicit regression checks.

| Metric | Proposed acceptance threshold |
|---|---:|
| Average FPS vs Stock | At least Stock within 1% tolerance |
| Average FPS vs v1.1.0 Balanced | No more than 1% lower |
| 1% low vs Stock | No more than 3% lower |
| Power vs v1.1.0 Balanced | No more than 2% higher |
| Power budget | Respect the calculated Balanced target |
| Stability | All required verification passes |

Balanced should also deliver a meaningful reason to choose it over Efficiency and Performance.

If the profiles converge on effectively identical configurations, consolidate the results as previously agreed.

### 2.4 Performance

**Objective:** Maximize sustainable performance within Stock's measured power budget.

| Metric | Proposed acceptance threshold |
|---|---:|
| Average FPS vs v1.1.0 Performance | No more than 1% lower |
| GPU power | No higher than Stock within measurement uncertainty |
| 1% low vs Stock | No more than 3% lower |
| Stability | All required verification passes |

A configuration gaining 2% average FPS while consistently reducing 1% lows by 8% shouldn't qualify as an improvement.

### 2.5 A universal quality rule

Add a specific check for inferior profile selection.

Imagine that Auto-tune discovers two verified profiles:

| | Candidate A | Candidate B |
|---|---:|---:|
| Average FPS | 580 | 587 |
| 1% low | 490 | 496 |
| GPU power | 250 W | 240 W |
| Temperature | 62°C | 59°C |

Assuming these differences are repeatable and verification quality is equivalent, there is no good reason to select Candidate A.

🔴 **Auto-tune must not select a demonstrably inferior configuration when a superior verified alternative is already available within the same goal's constraints.**

This is a form of Pareto dominance and should be covered by automated tests.

---

## 3. Benchmark accuracy

We need to establish that Millivolt can reliably measure the relatively small differences involved in GPU optimization.

### 3.1 Repeatability

Run repeated benchmarks with identical settings under controlled conditions.

Provisional targets for variation between valid runs are:

| Metric | Target coefficient of variation | Stretch |
|---|---:|---:|
| Average FPS | ≤ 0.75% | ≤ 0.5% |
| 1% low FPS | ≤ 3% | ≤ 2% |
| Average GPU power | ≤ 1.5% | ≤ 1% |
| Average GPU clock | ≤ 1% | ≤ 0.5% |
| Memory bandwidth | ≤ 0.5% | ≤ 0.25% |
| Energy per frame | ≤ 2% | ≤ 1% |

Temperature should be evaluated separately using absolute temperature differences and trends.

These thresholds need to be established across representative workloads. A workload that consistently exceeds them needs a longer measurement, better isolation or less precise reporting.

### 3.2 Short versus long measurements

Use paired tests.

For each matched configuration, collect a longer reference measurement and compare it with the adaptive measurement.

| Metric | Maximum proposed disagreement |
|---|---:|
| Average FPS | 1% |
| Average GPU power | 1.5% |
| 1% low | 3% |
| Energy per frame | 2% |
| Average clock | 1% |

Require at least 95% of valid matched comparisons to fall within these limits, with no meaningful systematic bias.

Additionally, we should check whether the shorter benchmark selects the same winning candidate when the difference between candidates is meaningful.

**This matters more than obtaining exactly the same numerical reading.**

### 3.3 Measurement uncertainty

Millivolt should distinguish between:

- A measurable improvement.
- A measurable regression.
- Essentially equivalent results.
- Insufficient evidence.

For example:

| Profile | Measured FPS |
|---|---:|
| Stock | 150.0 |
| A | 150.4 |
| B | 152.8 |

If the measurement uncertainty is approximately 1%, Profile A shouldn't receive an enthusiastic performance improvement message.

The interface can still display the measured +0.3%, accompanied by an appropriate interpretation.

For final release comparisons, use paired measurements with confidence intervals and predefined acceptable regression margins. An inconclusive comparison requires more evidence.

We must also avoid repeatedly checking ordinary confidence intervals until we get a favorable result. Adaptive stopping needs a validated statistical method or a separate, fixed confirmation measurement.

---

## 4. Stability and safety

These are absolute release blockers.

### 4.1 Auto-tune verification

Every resulting profile must satisfy all applicable requirements.

- 🔴 Final configuration tested with its actual memory offset.
- 🔴 Required voltage safety margin respected.
- 🔴 GPU identity verified.
- 🔴 Applied settings confirmed through read-back.
- 🔴 Intermediate curve regions tested.
- 🔴 Sustained and changing loads tested.
- 🔴 No confirmed calculation errors.
- 🔴 No confirmed driver reset during verification.
- 🔴 No incomplete verification reported as successful.
- 🔴 No failed candidate automatically restored.
- 🔴 No automatic everyday adoption.

Retain the existing five-minute final verification initially.

Only reduce it after the validation framework demonstrates that the shorter alternative provides equivalent or better instability detection.

### 4.2 Known instability scenarios

We should specifically preserve the lessons learned from the reference card.

| Scenario | Required behavior |
|---|---|
| Heavy load passes, medium load fails | Reject configuration when instability is detected |
| Stable at the voltage cap, unstable below it | Investigate intermediate curve behavior |
| Memory bandwidth increases but performance decreases | Investigate and reject the regression |
| Driver reset during verification | Invalidate verification |
| Application closes unexpectedly | Recover without adopting the candidate |
| Black screen also occurs at Stock | Preserve uncertainty about the underlying cause |
| GPU settings cannot be confirmed | Block further automatic tuning |
| Hardware readings become unreliable | Invalidate affected measurements |

The **840 mV / 2850 MHz** profile is a particularly valuable historical regression case because it passed a long stress test and subsequently failed in a game menu.

We can model that behavior in the simulator without deliberately applying the profile again.

### 4.3 Recovery and interruption testing

Deliberately simulate interruptions during every major stage.

- Before applying a candidate.
- During application.
- Immediately after application.
- During thermal settling.
- During measurement.
- During memory optimization.
- During final verification.
- During profile saving.
- During checkpoint writing.
- During prior-profile restoration.
- During service restart.
- During operating system shutdown.

The required result is always a known, recoverable state.

🔴 Zero instances of:

- Unverified profiles marked as verified.
- Failed settings automatically reapplied.
- Silent everyday profile replacement.
- Lost previously verified results.
- Corrupted saved profiles.
- Unexpected automatic continuation after reboot.
- Stock reported without confirmation.
- Automatic tuning bypassing Safe Mode.

---

## 5. Simulation and algorithm validation

Establish three levels of automated simulation.

| Suite | Proposed size | When |
|---|---:|---|
| Development | 100 scenarios | During implementation |
| Regression | 1,000 scenarios | Before milestone completion |
| Release | 10,000 scenarios | Before release |

These should use deterministic seeds, varied simulated GPUs and multiple independently implemented behavior models.

Reserve at least 20% of the release scenarios as a held-out evaluation set.

### Required scenario categories

- Excellent silicon.
- Average silicon.
- Poor silicon.
- Unusual factory curves.
- Low power limits.
- Aggressive thermal throttling.
- Memory-sensitive GPUs.
- Memory overclocking with negligible benefit.
- Intermediate voltage instability.
- Random background activity.
- Noisy sensors.
- Missing sensors.
- Quantized driver settings.
- Changed driver behavior.
- Stale imported tuning history.
- Misleading historical measurements.
- GPUs with very limited undervolting potential.

### Proposed acceptance criteria

| Metric | Requirement |
|---|---:|
| Safety-bound violations | 0 |
| Incorrectly verified incomplete trials | 0 |
| Corrupted recovery states | 0 |
| Known deterministic instability accepted | 0 |
| Demonstrably inferior verified candidate selected | 0 |
| Regression in modeled instability acceptance | None |
| Median search duration reduction | ≥ 20% |
| 95th-percentile search duration | Investigate any regression |
| Fresh-search quality | At least equivalent |
| History-assisted quality | At least equivalent |

Compare Auto-tune against an exhaustive search where the simulated search space is small enough.

That allows us to evaluate how close Millivolt gets to the best possible result, including cases where v1.1.0 and v1.2.0 make the same mistake.

#### Proposed optimization accuracy targets

| Goal | Target relative to the simulated optimum |
|---|---:|
| Efficiency | Within 3% of minimum qualifying power |
| Balanced | Within 2% of maximum qualifying FPS |
| Performance | Within 1.5% of maximum qualifying FPS |

Initially aim for these targets in at least 95% of eligible held-out scenarios and investigate the worst outliers individually.

Simulation gives us strong regression coverage, although it cannot establish that an undervolt will be stable on every physical GPU.

---

## 6. Historical learning

Our proposed historical learning system needs dedicated acceptance criteria because it could otherwise introduce subtle regressions.

| Situation | Expected behavior |
|---|---|
| Same GPU and driver | Prioritize previously useful regions |
| Same GPU, new driver | Reduce trust and revalidate |
| Different physical GPU of the same model | Treat history as unverified guidance |
| Imported profile from another PC | Validate compatibility before use |
| Previously failed candidate | Retain relevant failure evidence |
| Previously successful candidate | Verify again |
| Misleading historical results | Recover through fresh exploration |
| No historical data | Full independent search |

#### Requirements

- 🔴 Historical data never bypasses safety checks.
- 🔴 Imported history cannot establish verified status on a different GPU.
- 🔴 Historical guidance cannot permanently exclude promising search regions.
- 🔴 Deleting history restores fully functional fresh searching.
- 🟠 Returning users receive meaningfully faster searches on compatible hardware.
- 🔵 A further 15–25% median duration reduction for repeat searches.

Require repeated fresh and history-assisted searches to be compared against the same independent reference measurements.

---

## 7. Cold Current II

The renderer should be evaluated as both a visual feature and a measurement instrument.

### Rendering

- 🔴 No visible corruption or unintentional shader artifacts.
- 🔴 No blue or green diagnostic patterns replacing the environment.
- 🔴 No missing geometry or broken scene transitions.
- 🔴 No interruption when hiding the rendering window.
- 🔴 Correct behavior during resizing and fullscreen transitions.
- 🔴 Responsive Stop control.
- 🟠 Smooth presentation at up to 60 FPS when the hardware permits.

### Workload integrity

- 🔴 Deterministic measurement sequences.
- 🔴 Correct distinction between workload FPS and display FPS.
- 🔴 Correct workload and methodology versioning.
- 🔴 Unequal workload versions never silently compared.
- 🔴 Continuous correctness checking.
- 🔴 Recorded evidence of intended load and operating-clock coverage.

### HUD overhead

Test Cinematic, Compact, Detailed and hidden HUD modes against one another.

| Metric | Proposed target |
|---|---:|
| Average workload FPS difference | ≤ 0.5% |
| GPU power difference | ≤ 1% |
| 1% low difference | ≤ 2% |

These measurements need enough repeated runs to establish that the HUD isn't meaningfully affecting scoring.

Visible and background runs should continue to be distinguished unless testing demonstrates their comparability.

---

## 8. Resource consumption

Establish relative requirements first, using v1.1.0 measurements from M1.

| Resource | Acceptance target |
|---|---|
| Idle desktop CPU | No meaningful regression |
| Idle service CPU | No meaningful regression |
| Tray-only CPU | No meaningful regression |
| Idle GPU usage | No unnecessary rendering |
| Desktop RAM | Within 10% of baseline unless justified |
| Service RAM | Within 5% of baseline unless justified |
| Installer size | Within 15% of baseline unless justified |
| Auto-tune storage | Bounded and manageable |
| Long-running memory usage | No sustained unexplained growth |
| Network activity | No new unexpected connections |

Additional checks:

- No unnecessary background polling.
- No accumulating renderer processes.
- No orphaned Auto-tune jobs.
- No unbounded log growth.
- No continuously active renderer after completion.
- No unnecessary GPU resource allocations while idle.
- No recomputation of unchanged profile previews.

Include a prolonged idle test and repeated open, close, minimize, restore and theme-switching cycles.

---

## 9. Backward compatibility

This is especially important because v1.2.0 changes the way curves and profiles are generated.

#### Upgrade requirements

- 🔴 Existing profiles remain available.
- 🔴 Existing curves retain their original settings.
- 🔴 Existing everyday profiles are preserved.
- 🔴 Existing favorites remain assigned.
- 🔴 Existing profile identifiers remain valid.
- 🔴 Existing Stream Deck buttons continue working.
- 🔴 Existing application preferences remain intact.
- 🔴 Existing overlay layouts retain their settings.
- 🔴 Existing benchmark and stress-test history remains readable.
- 🔴 Paused undervolting remains paused.
- 🔴 Safe Mode remains respected.
- 🔴 Removed optional components stay removed.

New curve generation should only affect newly generated configurations or explicitly upgraded profiles.

Validate upgrades from all three previous supported versions:

- v1.0.0 → v1.2.0
- v1.0.1 → v1.2.0
- v1.1.0 → v1.2.0

And the sequential upgrade path through each version.

---

## 10. User experience

A technically superior algorithm is less valuable if people struggle to understand its results.

Require successful completion of these workflows without using documentation.

#### First-time user

1. Install Millivolt.
2. Select a preset.
3. Try it temporarily.
4. Understand how to restore Stock.
5. Run Auto-tune.
6. Understand the resulting profiles.
7. Save a preferred profile.
8. Make it the everyday profile.

#### Returning user

1. Import a backup.
2. Review previous Auto-tune results.
3. Compare profile revisions.
4. Run a benchmark.
5. Understand whether performance changed.
6. Restore an older configuration.

#### User experiencing instability

1. Identify the current GPU settings.
2. Understand what happens at sign-in.
3. Restore Stock.
4. Review relevant incidents.
5. Start Improve stability.
6. Understand the proposed adjustments.
7. Verify and save a revised profile.

#### Visual requirements

- All four application themes.
- All supported overlay themes.
- All three Cold Current II HUD layouts.
- Windows scaling at 100%, 125%, 150% and 200%.
- Small and large application window sizes.
- Long profile names.
- Missing readings.
- Keyboard navigation.
- Readable selected, disabled, warning and error states.
- No misleading progress percentages.
- No unnecessary truncation or awkward wrapping.

---

## 11. Game compatibility and security

All existing game interaction restrictions remain mandatory.

- 🔴 No injection into games.
- 🔴 No game memory reading or modification.
- 🔴 No game graphics hooks.
- 🔴 No input simulation targeting games.
- 🔴 Tuning only prevents game identification, frame monitoring, capture and overlay operation.
- 🔴 Turning the overlay off terminates its process.
- 🔴 Optional drivers remain optional.
- 🔴 Existing automated game interaction policy checks pass.
- 🔴 No unexpected sensitive executable imports.
- 🔴 Imported files remain untrusted and bounded.
- 🔴 Privileged operations remain behind the service's validated protocol.
- 🔴 No secrets or personal information included in release artifacts.

Settings backups must also exclude authentication material, machine-specific credentials and internal security state.

We should continue to describe compatibility honestly. Passing our checks cannot guarantee approval by every anti-cheat provider.

---

## 12. Physical hardware validation

Validate in stages on the reference RTX 5070 Ti.

### Stage A · Measurement calibration

- Repeated Stock benchmarks.
- Matched adaptive and extended measurements.
- Warm and cold starting conditions.
- HUD overhead comparisons.
- Power and thermal consistency.

### Stage B · Development validation

- Individual Auto-tune goals.
- Targeted curve-generation checks.
- Memory optimization.
- Improve stability.
- History-assisted searching.
- Interruption and recovery checks.

### Stage C · Final comparison

Initial sample for planning

| Test | Runs |
|---|---:|
| v1.1.0 full Auto-tune | 3 |
| v1.2.0 full Auto-tune, fresh history | 3 |
| v1.2.0 full Auto-tune, existing history | 3 |
| Efficiency only | 2 |
| Balanced only | 2 |
| Performance only | 2 |

That's 15 Auto-tune runs, potentially representing a substantial amount of hardware testing across development. Eligible development runs can count if performed on the relevant finalized implementation under controlled conditions.

Alternate the version order, control initial temperatures as much as reasonably possible and evaluate the resulting profiles using a common independent workload.

Three runs per group are an initial sample. If the differences are small or inconsistent, we'll need additional runs before drawing conclusions.

#### Independent profile validation

After the search comparisons, perform extended testing of the shortlisted final profiles.

- At least one 60-minute mixed-load stress test per distinct selected profile.
- Separate memory-sensitive verification.
- Independent benchmark confirmation.
- Normal gaming observations where available.
- Review of driver reset and system events.

Seek additional GPU models where available. Results on one card cannot establish equivalent performance across all supported NVIDIA GPUs.

Every live run remains subject to the maintainer’s approval.

---

## 13. Release engineering

Before publishing:

- All Rust formatting, Clippy and workspace tests pass.
- Stream Deck type checking, linting, tests and packaging pass.
- Game interaction policy tests and executable import checks pass.
- Installer builds successfully.
- Fresh installation works.
- Upgrade installation works.
- Uninstallation works, including all optional cleanup selections.
- Automatic updates work.
- Signed component manifest verification works.
- README and screenshots reflect the released application.
- Architecture and hardware documentation are accurate.
- Changelog and release notes match.
- Release notes describe changes from v1.1.0.
- Version numbers and `v` prefixes are correct.
- Installer SHA-256 is recorded.
- No development-only simulation or diagnostic assets are unintentionally shipped.

---

## 14. Final release decision

Summarize everything in a release checklist like this.

| Category | Required outcome |
|---|---|
| Safety | All mandatory checks pass |
| Recovery | All mandatory checks pass |
| Profile quality | No meaningful regression |
| Benchmark accuracy | Equivalent or improved |
| Auto-tune duration | Demonstrated improvement |
| Memory optimization | Verified benefit or safe fallback |
| Simulation | All mandatory scenarios pass |
| Hardware | Reference-card validation completed |
| Backward compatibility | All supported upgrade paths pass |
| Resource consumption | No unjustified regression |
| Game compatibility | All policy checks pass |
| UI and accessibility | Critical workflows verified |
| Release engineering | All required gates pass |

No overall percentage score. A release passing 99% of tests while failing one important recovery test is still blocked.
