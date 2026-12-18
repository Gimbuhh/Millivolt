# Millivolt v1.2.0 · Development roadmap

[Planning index](README.md) · Planned work, based on v1.1.0. No live test is authorized by this document.

## Phase 1 · Foundations

Establish how we measure success before changing how Millivolt tunes a GPU.

### M1. Baseline and instrumentation

Completed 2026-12-16. The [live search](../../hardware-records.md#m1-live-reference-2026-12-16) replayed identically. The [Stock and resource measurements](../../hardware-records.md#m1-stock-repeatability-and-resources-2026-12-16) establish the v1.1.0 timeout behavior and the tray memory gap. Carry thermal calibration into M3 and memory optimization into M11.

Capture the behavior of v1.1.0 so we have a reliable reference throughout development.

- Preserve the existing Auto-tune algorithm as a development reference.
- Record the time spent in every search stage.
- Record candidate selection, rejection reasons and repeated work.
- Measure CPU usage, GPU overhead, RAM, VRAM and storage consumption.
- Establish benchmark repeatability.
- Document the reference card's existing results.

Our fourth Auto-tune run provides a particularly useful starting point.

| Profile | Voltage | Clock | FPS | Power |
|---|---:|---:|---:|---:|
| Stock | · | · | 565.3 | 297.6 W |
| Efficiency | 820 mV | 2700 MHz | 571.4 | 222.1 W |
| Balanced | 895 mV | 2820 MHz | 585.9 | 256.6 W |
| Performance | 970 mV | 3000 MHz | 605.5 | 297.6 W |

**Reference duration: 49 minutes and 18 seconds.**

These measurements remain historical references. We'll need fresh, matched comparisons when the workload and measurement methodology change.

**Completion criterion:** We can explain where the existing algorithm spends its time and reproduce its decisions from recorded inputs.

### M2. Simulation and validation framework

Completed 2026-12-16. The [comparison harness and findings](../../../tools/simulation/README.md) cover 1,000 regression cases and the M1 hardware trace. M2 established legacy parity. M6 adds fresh and history-assisted comparisons. Held-out assessment remains a release task.

This is arguably the most important development milestone.

Build a development-only environment capable of representing different GPU characteristics without touching physical hardware.

- Individual voltage-frequency curves.
- Different silicon quality and power limits.
- Thermal behavior and fan hysteresis.
- Memory scaling and performance regression.
- Measurement noise and background interference.
- Intermediate-clock instability.
- Driver resets, hangs and interrupted workloads.
- Missing or unreliable sensor readings.
- Driver changes and stale historical data.

Include the search visualization we discussed, with side-by-side algorithm comparisons, voltage-frequency exploration and power-versus-performance trade-offs.

Use independent simulation models and held-out scenarios so the optimizer cannot simply learn to perform well against its own assumptions.

**Completion criterion:** Both Auto-tune generations can be evaluated against identical, reproducible scenarios, including scenarios the new algorithm was not developed against.

### M3. Benchmark measurement engine

Implemented with [initial calibration](../../hardware-records.md#m3-stock-calibration-2026-12-16). Keep full scored routes and fixed confirmation for borderline passes. The wider paired accuracy and winner-selection gates remain open before shortening scored routes.

Before making Auto-tune faster, improve the quality of the information it receives.

- Adaptive thermal settling.
- Time-weighted power measurements.
- Consistent frame-time collection.
- Average FPS and 1% lows.
- Energy per frame and FPS per watt.
- Measurement uncertainty.
- Adaptive measurement duration.
- Detection of contaminated or incomplete measurements.
- Comparable historical results.
- GPU, driver, workload and methodology version tracking.

The measurement engine should be shared between Benchmark and Auto-tune.

**Completion criterion:** Repeated tests can distinguish meaningful performance differences from ordinary measurement variation. Shorter measurements must demonstrate comparable accuracy against longer reference measurements.

---

## Phase 2 · The optimization engine

This is where most of the technical improvements happen.

### M4. Cold Current II

Implemented 2026-12-17. [Stock telemetry and balanced HUD comparisons](../../hardware-records.md#m4-cold-current-ii-2026-12-17) met the provisional mean overhead targets on the reference card. Keep per-card calibration, hands-on presentation checks and the Sandbox setup block visible for release validation.

Develop the improved workload and renderer before using them to make optimization decisions.

- Implement the agreed workload and scene improvements.
- Improve coverage of sustained, transitional, intermediate and lightweight loads.
- Improve memory-sensitive testing.
- Preserve deterministic benchmark sequences.
- Validate workload coverage using telemetry.
- Optimize geometry, assets, shaders and resource allocation.
- Implement the renderer-owned HUD.

The HUD decisions are now settled.

| Feature | Decision |
|---|---|
| Default layout | Cinematic |
| Alternative layouts | Compact and Detailed |
| HUD visibility | Can be hidden entirely |
| Controls | Automatically hide during inactivity |
| Fullscreen | F11 |
| HUD cycling | H |
| Windowed mode | Esc from fullscreen |
| Auto-tune | Background rendering, with a keepalive (added 2026-12-18, M12) |
| Preferences | Remember between runs |

Cold Current II results will have their own workload version so older results remain accessible without misleading direct comparisons.

**Completion criterion:** The new workload demonstrates the intended coverage, behaves consistently between runs and meets the resource budget. HUD changes must have no meaningful impact on scoring.

### M5. Adaptive curve generation

Implemented 2026-12-17 with a shared generator, protected replay, full offset verification and [offline evidence](../../hardware-records.md#m5-adaptive-replay-2026-12-17). Adaptive V1 is explicit. Retain the old defaults until live validation. Integration with automatic target selection and preset generation belongs to the later milestones.

Replace assumptions about individual cards with GPU-specific curve generation.

- Read and validate the GPU's actual reference curve.
- Preserve appropriate low-voltage behavior.
- Adapt intermediate frequency offsets.
- Shape the transition into the selected upper target.
- Respect supported voltage and frequency points.
- Reject invalid or excessively aggressive curves.
- Verify what the driver accepted.
- Retain compatibility with existing saved profiles.

This engine should support Auto-tune, regular presets, manual tuning and Improve stability.

Build it as a shared library with deterministic inputs and outputs so it can be tested independently of NVIDIA hardware.

**Completion criterion:** Generated curves satisfy all safety constraints across the simulation suite, and existing profiles retain their original meaning.

### M6. Adaptive Auto-tune search

Implemented as the opt-in **Adaptive search** switch. The [matched regression comparison](../../../tools/simulation/README.md#m6-regression-record) met the M6 criteria for trial count, goal quality and modeled instability. Median duration, remaining thermal failures and live hardware validation remain open for release.

Implement the new search using the measurement engine, Cold Current II and adaptive curve generator.

- Joint voltage and frequency optimization.
- Intelligent candidate prioritization.
- Elimination of equivalent configurations.
- Adaptive search resolution.
- Early rejection of uncompetitive candidates.
- Independent goal evaluation.
- Temperature-aware decisions.
- Historical search guidance.
- Adaptive verification where validated.
- Progressive completion and checkpointing.
- Consolidation of effectively equivalent results.

The three goals remain distinct.

| Goal | Objective |
|---|---|
| Efficiency | Lowest measured power while maintaining Stock performance within measurement uncertainty |
| Balanced | A meaningful compromise between performance and power savings |
| Performance | Highest sustainable performance within the agreed power constraints |

Frame consistency must influence candidate acceptance and ranking.

Previous Auto-tune runs can help choose where to search, but they must never replace fresh verification.

**Completion criterion:** The new algorithm demonstrates equal or better result quality across the validation suite, with fewer unnecessary trials and no increased acceptance of unstable candidates.

### M7. Memory overclock optimization

Implemented 2026-12-18 for Adaptive search with Performance selected. [Regression results](../../../tools/simulation/README.md#m7-memory-regression-record) cover scaling, regressions, combined verification and Stock fallback. Live GPU validation remains open.

- Dynamic hardware-specific limits.
- Adaptive coarse-to-fine exploration.
- Bandwidth-sensitive measurements.
- Performance regression detection.
- Confirmation of borderline gains.
- Core and memory interaction testing.
- Conservative margins.
- Stock-memory fallback.
- Historical scaling information.

The algorithm must recognize that the highest available memory offset isn't necessarily the best setting.

**Completion criterion:** Memory tuning consistently identifies useful gains, rejects regressions and verifies the final combined configuration.

### M8. Presets and manual undervolting

Implemented 2026-12-18. **Focus curve editor** offers an explicit adaptive draft alongside unchanged classic presets. See [offline and mock checks](../../hardware-records.md#m8-focus-curve-editor-2026-12-18). Interactive and live validation remain open.

- GPU-adaptive presets.
- Existing three goals and four strength levels.
- Guided manual tuning.
- The dedicated Focus curve editor we selected.
- Curve previews and validation.
- Clear distinction between requested and applied settings.
- Compatibility with existing profiles and favorites.

An important restriction here is that upgrading Millivolt must never silently change an existing user's applied curve.

**Completion criterion:** Every supported tuning path uses the shared safety rules, and upgrading preserves existing configurations.

---

## Phase 3 · Recovery, persistence and user experience

### M9. Intelligent recovery and profile management

Implemented 2026-12-18. See [M9 recovery checks](../../hardware-records.md#m9-recovery-and-profiles-2026-12-18). The supporting systems and review steps are in place. M10 covers the remaining presentation work. Cleanup of abandoned trials remains desktop-owned pending an architecture decision.

##### Improve stability

- Symptom-guided investigation.
- Targeted curve adjustments.
- Memory-specific troubleshooting.
- Explicit review before testing.
- Verification of revised configurations.
- Separate handling of incidents at Stock.

##### Recovery

- Progressive Auto-tune checkpoints.
- Preservation of completed results.
- Explicit resume after interruption.
- Safe Mode integration.
- Protection against restoring failed settings.
- Driver-change awareness.

##### Profile management

- Revision history.
- Revision comparisons.
- Favorites.
- Backup and restore.
- Portable Auto-tune search history.
- Import validation.
- Reverification of imported settings before everyday adoption.

**Completion criterion:** Simulated interruptions at every meaningful stage recover safely without losing verified results, silently applying settings or corrupting saved profiles.

### M10. Desktop interface

Implemented 2026-12-18 with mock-service and unit tests. Settings has four tabs with **Active now** and **Next boot**, Safe Mode explains its reason and what leaving it does, **Back up** and **Restore** carry preferences without protective state, an optional emergency reset shortcut and driver-change notice are added, Custom profiles and Auto-tune results offer cards with list and table alternatives, **Improve stability** opens from profiles, failed stress tests and Auto-tune, and every control is reachable with the keyboard. Still open: an interactive visual pass across the four themes, 100–200 % scaling and small windows, and screen-reader support (GPUI 0.3 exposes no accessibility tree).

Implement the interface concepts we've agreed on.

| Area | Agreed direction |
|---|---|
| Tuning | Compact everyday interface |
| Curve editor | Dedicated Focus view, concept B |
| Auto-tune | Card-based results with table alternative |
| Custom profiles | Cards with optional list view |
| Benchmark | Compact graphical comparisons with measured values and percentages |
| Stress test | Simple setup, informative progress and clear outcomes |
| Improve stability | Guided investigation and adjustment review |
| Recovery | Explicit active and sign-in state |
| Settings | General, Safety, Games & sensors, Controls |
| Cold Current II | Cinematic HUD by default |

This milestone also includes:

- Emergency reset shortcut.
- Settings backup and restore.
- Driver-change notifications.
- Responsive layouts.
- Keyboard navigation and accessibility.
- All existing themes.
- Updated empty, loading, error and disconnected states.
- Stream Deck compatibility with revised profiles and states.

Implement individual screens alongside their corresponding backend milestones where useful, then use M10 for full integration and visual consistency.

**Completion criterion:** Every major workflow is usable through the desktop application, including failure and recovery scenarios, without needing developer tools.

---

## Phase 4 · Optimization and release

### M11. Performance and resource optimization

Completed 2026-12-18. See [M11 resources](../../hardware-records.md#m11-resources-2026-12-18). The renderer's start-up, shutdown, memory and GPU memory match v1.1.1. The installer grew 2.5 %. Logs keep 14 daily files, profile history and imported runs are bounded, and new benchmark run files are a third smaller. The tray now runs GPUI headless, which brought tray CPU from 0.0154 % (v1.1.0) to 0.0109 % over 30 minutes and desktop plus service memory to about 43 MB, under the 50 MB budget. Opening the window takes about 120 ms instead of 60 ms. No new timers or polling, and the game interaction review found no new imports. The maintainer checked theme-switch cycles by hand.

Performance should be monitored throughout development, with a dedicated final pass once everything is integrated.

- Desktop idle CPU usage.
- Service overhead.
- RAM consumption.
- GPU memory usage.
- Renderer startup and shutdown.
- Shader compilation.
- Auto-tune orchestration overhead.
- Storage consumption.
- History retention.
- Installer size.
- Stream Deck communication overhead.
- Event-driven updates and unnecessary background activity.

Perform another game compatibility and anti-cheat review, including the existing automated policy checks.

**Completion criterion:** Any measurable resource regression against v1.1.0 is understood and justified. Unnecessary regressions are removed.

### M12. Hardware validation and release preparation

This is where we establish whether the release actually delivers what we intended.

- Repeated reference-card measurements.
- Matched v1.1.0 and v1.2.0 comparisons.
- Cold and warm GPU starting conditions.
- Single-goal and three-goal Auto-tune runs.
- Different initial profiles.
- Verification of historical search guidance.
- Manual and automatic recovery.
- Profile migration and backup restoration.
- Installer upgrades and complete uninstallation.
- Documentation, README, screenshots and release notes.
- Full quality gates.

Every live run that could deliberately trigger instability still requires explicit maintainer approval.

**Completion criterion:** All release acceptance criteria pass, with unresolved limitations documented honestly.

### M12.1. Faster default search

Added on 2026-12-18 after B2 to B5, when the default search became the only one that ships and still took about 49 minutes against the 30-minute goal. Result quality and safety margins stay as they are.

- Remove the **Adaptive search** switch; the desktop always starts the default search.
- Screen with a 45-second mix (the same 25-second sustained part, shorter steps, light boost and game-like holds) instead of the full minute, for Stock and every trial.
- End the clock search at the first boosted point above Stock's power plus the 2 % noise allowance.
- Let a verification away from every observed failure pass after three full minutes when the last two sustained readings agree within 1 °C and 15 MHz; Efficiency, next to its failure, keeps all five.
- Checkpoint v8; earlier checkpoints replay with their own rules.
- Compare with v1.1.0 on the 1,000-case simulation, then validate on hardware with the maintainer's approval.

Considered and not adopted: a coarse-to-fine clock search (a failed probe costs a driver recovery, and Balanced loses its intermediate rung), a history-assisted starting voltage for the default search (the simulation showed Balanced quality loss), and shorter comparisons (waits for run A).

**Completion criterion:** The simulation shows a shorter search with no loss of quality or safety, and a live run on the reference card confirms the duration and results.

---

## Development dependencies

Structure development so the measurement and tuning systems can evolve independently.

```text
M1   Baseline and instrumentation
                 │
M2   Simulation and validation
                 │
        ┌────────┴────────┐
        │                 │
M3   Measurements    M5   Adaptive curves
        │                 │
M4   Cold Current II      │
        │                 │
        └────────┬────────┘
                 │
M6   Adaptive Auto-tune
                 │
M7   Memory optimization
                 │
M8   Presets and manual tuning
                 │
M9   Recovery and profiles
                 │
M10  Desktop integration
                 │
M11  Resource optimization
                 │
M12  Validation and release
                 │
M12.1 Faster default search
```

M5 can progress independently while the new renderer and measurement engine are being developed.

During hardware measurements, avoid concurrent builds or other work on the test PC that could affect the results.

## Performance targets

These are proposed development targets, subject to validation.

| Measurement | v1.1.0 reference | v1.2.0 target |
|---|---:|---:|
| All three Auto-tune goals | 49 min 18 s | 30–40 min |
| Stretch target | | 25–30 min |
| Auto-tune result quality | Baseline | Equal or better |
| Benchmark repeatability | Establish in M1 | Equal or better |
| Stability verification | Baseline | Equal or better |
| Unnecessary repeated trials | Establish in M1 | Substantially fewer |
| Idle resource usage | Establish in M1 | Equal or lower |

Avoid a hard time limit for Auto-tune. Some GPUs will need additional investigation, and noisy measurements should take longer when necessary.

**A 38-minute search producing better profiles is preferable to a 25-minute search producing worse ones.**

## Branch and release strategy

1. Finish the remaining agreed v1.1.0 changes.
2. Validate and release v1.1.0.
3. Create `release/1.2.0` from the updated `main`.
4. Preserve v1.1.0 as the development comparison reference.
5. Work through the milestones with independently testable checkpoints.
6. Keep v1.2.0 unpublished until the acceptance criteria are satisfied.
