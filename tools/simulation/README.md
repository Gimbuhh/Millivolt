# M2 · Offline search comparison

Run from the repository root on Windows with the pinned Rust toolchain, Node 24, Git history containing v1.1.0 and the locked Cargo dependencies. No GPU, driver, installed service, installer or network service is involved. Cargo may need to populate its dependency cache.

```powershell
node --test tools/simulation/test.mjs
./tools/simulation/run.ps1 -Suite development -ExpectParity
./tools/simulation/run.ps1 -Suite regression -Seed 456
```

Open `target/simulation/regression/replay.html` locally. Pick one of the first 50 seeds or the requested extra seed. Scrub or replay synchronized trial numbers. Each side shows its own virtual time. The dots are available core settings. The dashed line joins the highest passing Stock-memory points at each voltage under both independent temperature checks. It is an envelope and can hide holes. Use the trial log to revisit individual settings, including memory offsets. The stars mark the final picks. The settings beside the result are the independently scored optimum.

## What runs

The runner builds the [frozen adapter](frozen.rs) and the [current adapter](../../crates/bench-engine/examples/search_adapter.rs). One build uses a fresh Git archive of 1aeeeeb2a5ce42647b4f482ed0344b9510eafb2a. The other uses the current workspace, including local edits. No search code is copied into the simulator. The Rust example only drives the real pure Search type. It validates profiles, anchor membership and memory bounds before returning a request. Node sends newline-delimited observations over anonymous pipes. It keeps scenario seeds, hidden behavior and evaluation results outside the policy inputs. The example is outside the installer payload.

Use `-ExpectParity` to check the retained legacy path: the current search replays with the rules of checkpoints written before v1.2.0 (`Search::legacy`) and must match v1.1.0 trial for trial. By default compare frozen v1.1.0 with the current default search, which ships in v1.2.0. Use `-Adaptive` to compare the development-only Adaptive search instead, fresh and history-assisted. The current adapter receives the expanded synthetic reference table for adaptive requests. The adaptive repeat starts with the fresh Efficiency voltage when available. Explicit stale and misleading history fixtures override it. With no compatible hint, reuse the deterministic fresh timeline. No archived measurement counts as evidence. CI checks the regression suite on all scenarios and the common conclusive subset for a shorter median and no longer p95 duration, no observed failures recommended, no increase in modeled instability, no decline in near-optimal results per goal, and eligible coverage per goal within 1 % of eligible scenarios (measurement noise flips picks between near-equal points). Every result must have passed its own verification, and no verification may pass early next to an earlier failure.

The development, regression and release suites use 100, 1,000 and 10,000 seeds respectively. Use `-Suite calibration` to check all 8,000 development seeds without opening the held-out split. Only `-Suite release` includes the 2,000 held-out seeds 8000 through 9999. Run it after the candidate and thresholds are frozen. Do not select or tune against the held-out cases. They are reported separately. Use the M1 trace with `-Trace <private-trace.json>` for an additional three-goal replay. A different goal, stage or setting ends historical comparison at the first unmeasured request. The [M1 verifier](../baseline/README.md) checks the original journal and exact final measurements.

The suite directory contains the following files, overwritten on each run of that suite.

| File | Contents |
|---|---|
| summary.json | Build revisions, executable hashes, harness hash, split statistics, largest eligible gaps, optional history comparison |
| trials.jsonl | Scenario parameters, inputs and both complete timelines, including evidence, failure causes, repeated settings, virtual seconds and decisions |
| scores.jsonl | Independent optima and per-search goal scores, disqualifications, disruptions and first verified result time |
| scenario.json | Selected seed, both traces, comparison and boundary |
| replay.html | Self-contained viewer with embedded simulated data only |

## Evaluation contract

The models are hypotheses for software tests. Their probabilities and timings do not predict real hardware. Each of 25 categories runs on both continuous voltage-squared and discrete boost-bin models. The simulated fan switches on above 73 °C and off below 64 °C. Work is integrated in one-second steps. Noise is keyed by seed, effective settings, stage and visit. Stock preparation costs 255 virtual seconds, each stress trial adds eight seconds of overhead to its requested length, a memory read adds five seconds and a comparison costs 134 seconds. A verification allowed to settle early ends at a full minute from three minutes on when the temperature moved at most 1 °C over the last minute. The model's delayed faults appear by 170 seconds, so it cannot show a fault that a real card would only reveal in minutes four or five. An unrelated Stock incident stops before the first request. A hang, missing power, driver change or contaminated measurement is inconclusive. Explicit resets and modeled faults are unstable. Disruptions count unstable observations, including faults without a reset.

The evaluator enumerates all supplied sub-Stock anchors, clock increments of 30 MHz from the sustained clock through +300 MHz and memory steps of 500 MHz through the device limit. This grid is a comparison reference. It does not model intermediate offset shapes or every supported driver bin. A point must pass the model at 70 and 80 °C and a 20 mV lower challenge at 80 °C. Scored throughput and low FPS must reach 99% and 97% of modeled Stock, with power no higher than Stock. A memory offset must also improve bandwidth by more than 1%. Efficiency minimizes watts, Performance maximizes FPS and Balanced maximizes FPS below the halfway power budget between those optima. These are development criteria, not changes to the shipped policy.

A missed opportunity means an eligible optimum exists but the search omitted that goal or selected an ineligible point. A rejected valid setting is a modeled eligible point reported unstable or compared and left out. A dominant alternative is another compared setting with no loss in FPS or power and over 1% more FPS or over 2% less power. The model flags unsafe selections separately from instability the search itself observed. Multiple goals can share a setting. Do not sum goal counts to estimate unique GPUs. Duration percentiles exclude inconclusive runs. The first-result median includes only runs with results. Paired quartiles use cases completed by both sides. A successful command means the harness ran and its assertions held. A release still evaluates search changes separately, as v1.2.0 did against its [acceptance criteria](../../docs/planning/v1.2.0/acceptance-criteria.md#5-simulation-and-algorithm-validation) (archived).

## M2 regression record

On 2026-12-16 both policies produced identical timelines for 1,000 seeds and reproduced all 25 recorded hardware requests and the same three selections. Of 800 conclusive scenarios, 717 returned results. Median duration was 1,572 virtual seconds and p95 was 3,026. Median time to the first result was 1,139 seconds. The 200 inconclusive cases stay separate. No recommendation repeated an effective configuration observed unstable. The independent model flagged 215 goal selections across 145 scenarios, including 181 selections failing only the hotter challenge. Nine selections had a dominant alternative. Those are findings against the existing search, not release passes.

| Case | Finding to revisit |
|---|---|
| 673 · Efficiency | A reset at 900 mV stopped descent. The 925 mV selection drew 15.73% more modeled power than the eligible 850 mV optimum. |
| 456 · Balanced | Two failed clock probes ended exploration without a memory sweep. The optimum at 900 mV with +3000 MHz memory delivered an 11.47% gap relative to its FPS. |
| 485 · Performance | Noisy comparisons and two failed probes left the search at 900 mV with Stock memory, 5.16% below the best eligible FPS. |
| 785 · Duration | The longest search took 4,216 seconds. It retried Balanced and Performance without memory and repeated comparisons. |

Hardware-independent recovery coverage lives in [the engine tests](../../crates/bench-engine/src/auto_tune/recovery_tests.rs). They exercise creation, a pending journal before apply, applied settings, restoration before commit, failed result persistence and committed evidence. A second recovery checks idempotence. These tests use a mock service and disposable directories.

## Adaptive V1 curve checks

The runner also sends `curves.mjs` output through the Rust `curve_check` example. The M2 anchors are sparse noisy search inputs. For M5, add synthetic low and high regions, preserve missing voltage anchors, quantize to the scenario clock step and make the synthetic Stock table nondecreasing. This preparation applies only to simulations. Real tables are never repaired. The checker requires at least one valid target per table, checks deterministic regeneration, supported bins, low-region preservation, monotonicity, lift limits and flattening. Counts refer to sampled target pairs, including repeated clock bins. No tuner is invoked.

## M6 regression record

The 1,000-case suite had 800 scenarios with conclusive outcomes under all three policies. The table uses only those matched scenarios. Goal columns count eligible selections within 3% of minimum power for Efficiency, 2% of best in-budget FPS for Balanced and 1.5% of best FPS for Performance. Faults count scenarios with any modeled unstable selection.

| Policy | Trials | Repeated settings | Efficiency | Balanced | Performance | Faults | Median seconds | p95 seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| v1.1.0 | 11,519 | 4,557 | 65 | 96 | 61 | 145 | 1,572 | 3,026 |
| Adaptive | 10,140 | 4,118 | 236 | 139 | 95 | 4 | 1,777 | 2,588 |
| Adaptive with history | 10,067 | 4,119 | 228 | 136 | 98 | 6 | 1,777 | 2,579 |

Repeated settings include mandatory verification and comparisons. None of the policies recommended a setting it had observed failing. The independent model still found thermal failures. Adaptive searches rejected more modeled valid settings (204 fresh and 202 assisted versus 84). Median duration rose 13% despite fewer trials. The 20% median reduction and zero deterministic failures remain open release goals. The 2,000 held-out release seeds were not used.

Both legacy paths reproduced the 25 recorded M1 trials. The adaptive replay stopped at the first new curve (915 mV, 2722 MHz, Stock memory). A legacy cap cannot establish evidence for a different intermediate curve.

## M7 memory regression record

On 2026-12-18, 574 of 1,000 fresh searches reached a memory sweep. Of those, 319 returned a verified positive offset. History-assisted searches reached 572 sweeps and returned 308 positive offsets. A repeat can use the earlier verified offset to guide spacing. Every retained offset had a five-minute verification and a fresh bandwidth measurement above the same core at Stock memory by more than 1%.

* All 29 fresh sweeps with flat bandwidth avoided an offset.
* In 27 fresh sweeps with a silent regression from +2000 MHz, 19 retained an offset. None exceeded +1500 MHz.
* In 32 fresh memory-sensitive sweeps, 18 retained an offset, up to +3000 MHz.
* Mock tests cover a disappearing borderline gain, increased bandwidth with worse rendering, instability, independent Stock-memory fallback and replay of the final result.

Across the same 800 conclusive scenarios, fresh adaptive search used 10,398 trials. Performance reached the target range in 116 cases, compared with 95 in M6 and 61 in v1.1.0. Median duration was 1,812.5 simulated seconds. Four scenarios still had modeled thermal failures. These are software comparisons only.

## M12.1 regression record

On 2026-12-18 the 1,000-case suite compared v1.1.0 with the v1.2.0 default search after M12.1: 45-second screening, the stop at Stock's power and settled three-minute verification away from failures. Both had the same 800 conclusive scenarios and 717 with results. The development parity suite (100 seeds) still matched v1.1.0 trial for trial with the legacy rules.

| Policy | Trials | Median seconds | p95 seconds | Worst | First result | Efficiency | Balanced | Performance | Faults |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1.1.0 | 11,519 | 1,572 | 3,026 | 4,216 | 1,139 | 65 (102) | 96 (297) | 61 (121) | 145 |
| v1.2.0 default | 11,541 | 1,445 | 2,636 | 3,616 | 1,070 | 68 (105) | 96 (293) | 62 (126) | 139 |

Goal columns count near-optimal results, with eligible scenarios covered in brackets. Faults count scenarios with a modeled unstable selection; neither policy recommended a setting it had seen fail. The paired duration reduction had quartiles of 4.5 %, 6.0 % and 10.3 %. Of 1,761 verifications, 407 settled early. Balanced coverage fell by four scenarios (six lost, two gained) where identical trial paths read within 0.4 % and about 1 °C and the pick flipped between near-equal Stock-clock points.

The model's runs are about half as long as the reference card's, with comparisons a larger share, so the reduction there is larger: about 8 to 10 minutes of the 48.5-minute default runs, mostly from screening (21 trials, 15 s each) and two of three verifications.

A history starting voltage for the default search was tried and dropped. Starting at the earlier Efficiency voltage cut the median to 973 seconds, but Balanced fell to 51 near-optimal results because the higher Stock-clock readings it falls back to were never measured. Starting 50 mV above it gave 1,334 seconds with Balanced at 80 and more modeled faults.

## Memory limit first record

On 2026-12-19 the same 1,000-case suite compared v1.1.0 with the default search after it started trying the card's memory limit first. Both had the same 800 conclusive scenarios; the development parity suite (100 seeds) still matched v1.1.0 trial for trial with the legacy rules.

| Policy | Trials | Median seconds | p95 seconds | Worst | First result | Efficiency | Balanced | Performance | Faults |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| v1.1.0 | 11,519 | 1,572 | 3,026 | 4,216 | 1,139 | 65 (102) | 96 (297) | 61 (121) | 145 |
| v1.2.0 after M12.1 | 11,541 | 1,445 | 2,636 | 3,616 | 1,070 | 68 (105) | 96 (293) | 62 (126) | 139 |
| v1.2.0, memory limit first | 11,124 | 1,451.5 | 2,534 | 3,458 | 1,060 | 68 (105) | 98 (293) | 62 (127) | 139 |

Memory ran in 272 scenarios and kept an offset in 197 (v1.1.0: 269 and 188). The change saved 417 trials, mostly in the long runs (p95 down 102 s, worst down 158 s); the median scenario has no memory sweep, so it moved by noise. No goal lost near-optimal results, Balanced gained two, and false acceptances fell (Balanced 61 instead of 66 in v1.1.0). The modeled silent memory regression above +2000 MHz falls back to the steps below the limit as intended. The paired reduction against v1.1.0 had quartiles of 4.2 %, 6.0 % and 12.9 %.

On the reference card the limit (+3000 MHz) has always gained, so the sweep takes the baseline and one stress trial instead of three, about 2 minutes less.
