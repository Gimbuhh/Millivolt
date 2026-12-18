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

Use `-ExpectParity` to check the retained legacy path. By default compare frozen v1.1.0, fresh adaptive and history-assisted adaptive. The current adapter receives the expanded synthetic reference table for adaptive requests. The repeat starts with the fresh Efficiency voltage when available. Explicit stale and misleading history fixtures override it. With no compatible hint, reuse the deterministic fresh timeline. No archived measurement counts as evidence. CI checks the regression suite on all scenarios and the common conclusive subset for fewer trials, no observed failures recommended, no increase in modeled instability and no decline in eligible coverage or near-optimal results per goal.

The development, regression and release suites use 100, 1,000 and 10,000 seeds respectively. Only `-Suite release` includes the 2,000 held-out seeds 8000 through 9999. Run it after the candidate and thresholds are frozen. Do not select or tune against the held-out cases. They are reported separately. Use the M1 trace with `-Trace <private-trace.json>` for an additional three-goal replay. A different goal, stage or setting ends historical comparison at the first unmeasured request. The [M1 verifier](../baseline/README.md) checks the original journal and exact final measurements.

The suite directory contains the following files, overwritten on each run of that suite.

| File | Contents |
|---|---|
| summary.json | Build revisions, executable hashes, harness hash, split statistics, largest eligible gaps, optional history comparison |
| trials.jsonl | Scenario parameters, inputs and both complete timelines, including evidence, failure causes, repeated settings, virtual seconds and decisions |
| scores.jsonl | Independent optima and per-search goal scores, disqualifications, disruptions and first verified result time |
| scenario.json | Selected seed, both traces, comparison and boundary |
| replay.html | Self-contained viewer with embedded simulated data only |

## Evaluation contract

The models are hypotheses for software tests. Their probabilities and timings do not predict real hardware. Each of 25 categories runs on both continuous voltage-squared and discrete boost-bin models. The simulated fan switches on above 73 °C and off below 64 °C. Work is integrated in one-second steps. Noise is keyed by seed, effective settings, stage and visit. Stock preparation costs 255 virtual seconds, each stress trial adds eight seconds of overhead, a memory read adds five seconds and a comparison costs 134 seconds. An unrelated Stock incident stops before the first request. A hang, missing power, driver change or contaminated measurement is inconclusive. Explicit resets and modeled faults are unstable. Disruptions count unstable observations, including faults without a reset.

The evaluator enumerates all supplied sub-Stock anchors, clock increments of 30 MHz from the sustained clock through +300 MHz and memory steps of 500 MHz through the device limit. This grid is a comparison reference. It does not model intermediate offset shapes or every supported driver bin. A point must pass the model at 70 and 80 °C and a 20 mV lower challenge at 80 °C. Scored throughput and low FPS must reach 99% and 97% of modeled Stock, with power no higher than Stock. A memory offset must also improve bandwidth by more than 1%. Efficiency minimizes watts, Performance maximizes FPS and Balanced maximizes FPS below the halfway power budget between those optima. These are development criteria, not changes to the shipped policy.

A missed opportunity means an eligible optimum exists but the search omitted that goal or selected an ineligible point. A rejected valid setting is a modeled eligible point reported unstable or compared and left out. A dominant alternative is another compared setting with no loss in FPS or power and over 1% more FPS or over 2% less power. The model flags unsafe selections separately from instability the search itself observed. Multiple goals can share a setting. Do not sum goal counts to estimate unique GPUs. Duration percentiles exclude inconclusive runs. The first-result median includes only runs with results. Paired quartiles use cases completed by both sides. A successful command means the harness ran and its assertions held. The [release requirements](../../docs/planning/v1.2.0/acceptance-criteria.md#5-simulation-and-algorithm-validation) still require separate evaluation.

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
