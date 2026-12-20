# Simulation and validation · M2

See the [offline harness, replay viewer and regression record](../../../tools/simulation/README.md) for the M2 baseline and M6 matched comparisons.

[Planning index](README.md) · [Evaluation thresholds](acceptance-criteria.md#5-simulation-and-algorithm-validation)

| Feature | Plan |
|---|---|
| Development-only virtual GPU simulator | Yes |
| Frozen v1.1.0 algorithm reference | Yes |
| Independent evaluation of best achievable results | Yes |
| Configurable silicon quality | Yes |
| Thermal simulation | Yes |
| Memory scaling and integrity simulation | Yes |
| Delayed and intermediate instability | Yes |
| Measurement noise and interference | Yes |
| Unrelated incident simulation | Yes |
| Reproducible random scenarios | Yes |
| Historical hardware replay | Yes |
| Automated interruption testing | Yes |
| Statistical benchmark validation | Yes |
| Automated algorithm comparison reports | Yes |
| Interactive search visualization | Yes |
| Dedicated extended validation suite | Yes |
| Hardware-independent CI regression tests | Yes |
| Include simulator in user installer | No |
| Rely exclusively on simulation for release approval | No |

Use the same deterministic inputs and virtual clock for both algorithm generations. Keep hidden GPU characteristics and the independent scoring model inaccessible to the search. Record seed, scenario version, algorithm revision, trial sequence, measurements, decisions and rejected candidates. Replay recorded observations only for settings that were actually measured.

Model immediate, delayed, temperature-dependent, intermediate-clock, transition and combined core/memory instability. Include silent bandwidth regressions, missing data, unrelated incidents at Stock, driver rounding, thermal hysteresis, difficult silicon and misleading imported history. Inject interruption at each persistence and apply boundary.

For tractable spaces, exhaustively identify the best eligible configuration for each goal. Report distance from that optimum, missed opportunities, false acceptance, rejected valid candidates, disruption, time to first verified result, median and tail duration. Investigate individual outliers. Keep the held-out scenarios separate from tuning and report inconclusive cases separately.

Use the [search replay](concepts/search-replay.html) as a development reference. The finished diagnostic should compare algorithms step by step, with voltage versus frequency and power versus performance. Keep the simulator and diagnostic assets out of the installer.
