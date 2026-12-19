# Millivolt v1.2.0 · Adaptive Tuning

> Archived at the v1.2.0 release (2026-12-19). Not maintained; [docs/architecture.md](../../architecture.md) is binding.

**M0 to M12 complete.** v1.2.0 ships the default search (Adaptive search stays development-only) and the M12.1 speedups. The [final release validation](release-validation.md) and the [records](../../hardware-records.md#v120-release-validation-2026-12-19) hold the evidence. See [architecture](../../architecture.md) and [hardware notes](../../hardware-notes.md) for what exists and what has been verified.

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
