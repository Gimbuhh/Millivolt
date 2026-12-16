# Measurement methodology · M1 and M3

[Planning index](README.md) · [Release criteria](acceptance-criteria.md)

| Feature | Plan |
|---|---|
| Average FPS | Retain as primary performance measurement |
| 1% lows | Incorporate into Auto-tune as a safeguard |
| 0.1% lows | Advanced benchmark results |
| Frame-time spike detection | Add |
| Energy per frame | Add |
| Time-weighted power measurement | Add |
| Higher sensor sampling rate | Investigate |
| Adaptive thermal settling | Add |
| Balanced benchmark ordering | Add |
| Adaptive repetitions | Add after validation |
| Measurement confidence reporting | Add |
| Background interference detection | Improve |
| Cold Current workload diversity | Expand |
| Historical comparisons | Add |
| Separate Fast benchmark mode | Avoid introducing another mode |

## Matched measurement protocol

1. Record physical GPU, driver, profile fingerprint, workload and methodology versions, render settings, resolution, route, timing and presentation mode. Mark incompatible pairs before calculating deltas.
2. Establish Stock, track temperature and clock trends and exclude warm-up. Balance run order across repetitions to expose thermal drift. Keep identical scored routes and complete intervals.
3. Compute throughput from completed frames and elapsed measurement time. Preserve the existing percentile-based 1% low definition. Check the frame-time distribution for repeatable regressions even when throughput improves.
4. Integrate GPU power over the same interval using sample timestamps. Divide joules by seconds for mean watts and by completed frames for joules per frame. FPS per watt is the reciprocal of joules per frame. Avoid weighting both as independent gains.
5. Reject missing coverage, failed correctness checks and unconfirmed settings. Flag interference, keep rejection reasons and never substitute zeros for missing readings.
6. Extend uncertain comparisons with complete additional measurements. Validate sequential stopping or use independent fixed confirmation. An inconclusive comparison is insufficient evidence of equivalence.

Use economical screening during search. Finalists need matched comparisons and independent verification. Calibrate precision, sample cadence and stopping thresholds against longer references before freezing acceptance limits.
