# Millivolt v1.2.0 · Adaptive Tuning

**M1 through M9 implemented.** See the [recovery and profile checks](../../hardware-records.md#m9-recovery-and-profiles-2026-12-18). See the [Focus checks](../../hardware-records.md#m8-focus-curve-editor-2026-12-18). See the [memory regression results](../../../tools/simulation/README.md#m7-memory-regression-record). [Adaptive search](../../../tools/simulation/README.md#m6-regression-record) used fewer trials but took longer at the median in simulation. [Adaptive V1](../../hardware-records.md#m5-adaptive-replay-2026-12-17) is opt-in pending hardware validation. [Cold Current II measurements](../../hardware-records.md#m4-cold-current-ii-2026-12-17) cover the reference card. The M8 installer passed fresh installation, upgrade from v1.1.1 and removal in Windows Sandbox. Hands-on window checks remain open. The [baseline](../../../tools/baseline/README.md) and [simulation tools](../../../tools/simulation/README.md) cover hardware measurements, replay and independent evaluation. The [12 completed Stock tests](../../hardware-records.md#m3-stock-calibration-2026-12-16) settled within the limit. Broader validation remains open. See [architecture](../../architecture.md) and [hardware notes](../../hardware-notes.md) for what exists and what has been verified.

## Start here

1. Read the [consolidated specification](specification.md) for the complete scope, safety rules, private builds and deferred work.
2. Follow the [12-milestone roadmap](roadmap.md) and its completion criteria.
3. Use the [release acceptance criteria](acceptance-criteria.md) to plan comparisons against v1.1.0. Calibrate provisional numbers in M1 and M3, then freeze them before final evaluation.
4. Review the [UI decisions](user-interface.md). Open [the gallery](concepts/index.html) locally in a browser to try the interactive examples offline.

The main research target is 30–40 minutes for all three goals on the reference GPU, with 25–30 minutes as a stretch target. Protect profile quality and stability even if a run takes longer. Historical run 4 is context only. Use matched measurements for release decisions.

## Engineering references

| Milestones | Design notes |
|---|---|
| M1, M11 | [Resource budgets](resources.md) |
| M2 | [Simulation and replay](simulation.md) |
| M3 | [Measurement methodology](measurement-methodology.md) |
| M4 | [Cold Current II](cold-current-ii.md) |
| M5–M8 | [Curves, search, memory and presets](adaptive-tuning.md) |
| M9 | [Profiles and recovery](profiles-and-recovery.md) |
| M10 | [Interface and prototypes](user-interface.md) |
| M12 | [Validation and release gates](acceptance-criteria.md), [current status and live run sheet](release-validation.md) |

## Working rules

The written specification governs product decisions. The acceptance document governs evaluation. Topic notes fill in details. Prototype copy, simulated measurements and experimental work are illustrative. Investigations require evidence before adoption. Resolve any conflict with the binding architecture before changing implementation.

Keep the development references out of installer payloads. Update current documentation as each feature lands. Follow [development procedures](../../../DEVELOPMENT.md) and [project rules](../../../AGENTS.md). Each live Auto-tune run requires separate maintainer approval. This plan grants no hardware or publication authorization.
