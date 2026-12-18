# Millivolt v1.2.0 · Adaptive Tuning

[Planning index](README.md) · Planned work, based on v1.1.0. No live test is authorized by this document.

## 1. Release objectives

| Objective | Priority |
|---|---|
| Better or equivalent undervolting results | Critical |
| Faster Auto-tune | Critical |
| More accurate and repeatable benchmarks | Critical |
| Improved stability detection | Critical |
| Intelligent recovery | Critical |
| Preservation of existing profiles | Critical |
| Better manual undervolting | High |
| Improved profile management | High |
| Cold Current II | High |
| Consistent, polished user experience | High |
| Low resource consumption | High |

#### Target outcomes

- Reduce full Auto-tune duration from approximately 49 minutes to **30–40 minutes** on the reference machine.
- Investigate 25–30 minutes as a stretch target.
- Improve repeat searches through compatible historical measurements.
- Find better voltage-frequency combinations.
- Improve efficiency without meaningful performance loss.
- Detect instability across more operating conditions.
- Make advanced undervolting accessible without requiring technical expertise.

Quality and safety take precedence over duration.

---

## 2. Adaptive tuning engine

### 2.1 Individual GPU characteristics

Every GPU must be treated individually, including physically different cards of the same model.

The engine will consider:

- Factory voltage-frequency curve.
- Supported voltage and frequency points.
- Observed operating frequencies.
- Power limits.
- Thermal behavior.
- Memory offset limits.
- Measured performance.
- Previous instability.
- Previous tuning results.

GPU model-specific information can provide initial guidance, but individual measurements determine the final configuration.

### 2.2 Adaptive curve generation

Introduce a shared curve-generation engine used throughout Millivolt.

The generated curve consists of four logical regions.

| Region | Purpose |
|---|---|
| Low voltage | Preserve reliable idle and desktop behavior |
| Intermediate voltage | Optimize efficiency and stability under partial loads |
| Transition | Smooth the approach to the upper target |
| Upper target | Maintain the selected voltage and frequency constraints |

The engine must:

- Preserve appropriate portions of the factory curve.
- Avoid excessive intermediate offsets.
- Respect supported hardware points and service bounds.
- Prevent invalid curve shapes.
- Validate the requested configuration.
- Verify what the driver accepted.
- Distinguish requested settings from measured operating behavior.

Existing saved profiles retain their original curve definitions until the user explicitly changes them.

### 2.3 Shared implementation

All tuning features use the same underlying generation and validation logic.

```text
                  Adaptive curve engine
                           │
          ┌────────────────┼────────────────┐
          │                │                │
       Presets         Auto-tune        Manual tuning
                           │
                   Improve stability
                           │
                  Service validation
                           │
                    GPU application
                           │
                  Read-back verification
```

The hardware service remains the authority for applying and validating settings.

---

## 3. Auto-tune 2.0

This is the flagship feature of v1.2.0.

### 3.1 Optimization goals

Retain the three existing goals.

#### Efficiency

Find the lowest measured GPU power consumption while maintaining Stock performance within the agreed measurement tolerance.

Priorities:

1. Stability.
2. Stock-equivalent performance and frame consistency.
3. Minimum power consumption.
4. Lower temperatures and noise where observed.

#### Balanced

Find an attractive compromise between performance and power savings using the measured performance-power relationship and agreed power budget.

Priorities:

1. Stability.
2. Meaningful power savings.
3. Additional performance within the power budget.
4. Frame consistency.

#### Performance

Find the highest sustainable performance within Stock's measured power constraints.

Priorities:

1. Stability.
2. Maximum repeatable performance.
3. Frame consistency.
4. Lower power consumption when performance is equivalent.

No result receives an unconditional Recommended badge.

### 3.2 Adaptive search algorithm

The new algorithm will search voltage, frequency and memory settings using measured evidence.

#### Stage 1 · Preparation

- Verify GPU identity and compatibility.
- Read the reference curve.
- Determine supported tuning limits.
- Check relevant driver information.
- Inspect compatible previous search history.
- Confirm recovery readiness.
- Establish initial thermal conditions.

#### Stage 2 · Stock baseline

Measure Stock performance using Cold Current II.

Collect:

- Average FPS.
- 1% lows.
- Frame-time distribution.
- GPU power.
- Temperature.
- Operating frequency.
- Memory behavior.
- Energy per frame.
- Measurement uncertainty.

#### Stage 3 · Core exploration

- Establish promising operating regions.
- Explore voltage and frequency together.
- Use coarse exploration followed by adaptive refinement.
- Avoid equivalent configurations.
- Prioritize promising candidates.
- Account for thermal drift.
- Investigate unexpected measurements.

#### Stage 4 · Candidate refinement

- Refine the most promising regions.
- Establish suitable safety margins.
- Check intermediate curve behavior.
- Reject inferior configurations.
- Identify candidates for each selected goal.

#### Stage 5 · Memory optimization

- Establish memory scaling.
- Investigate beneficial offsets.
- Detect regressions.
- Refine around promising offsets.
- Verify interactions with core settings.

#### Stage 6 · Final verification

Each proposed result receives independent verification of its complete configuration.

- Sustained load.
- Intermediate load.
- Lightweight load.
- Load transitions.
- Memory-sensitive testing.
- Calculation correctness.
- Driver event monitoring.
- Applied-settings read-back.

The existing five-minute final verification remains the initial baseline. Any reduction requires evidence of equivalent or better instability detection.

#### Stage 7 · Final comparison

Measure each verified configuration against Stock under comparable conditions.

Report the results and preserve them for explicit adoption.

### 3.3 Progressive results

Fully verified results become available as they are completed.

An illustrative example:

| Goal | Status |
|---|---|
| Efficiency | ✓ Verified |
| Balanced | Verifying |
| Performance | Waiting |

If the user stops, completes only part of the search or experiences an interruption:

- Completed verified results remain available.
- Unfinished candidates remain unverified.
- Remaining work can be resumed explicitly.
- GPU settings are restored according to the recovery rules.

### 3.4 Goal consolidation

When multiple goals select the same configuration, or independently verified alternatives are effectively equivalent, Millivolt may consolidate their presentation.

For example:

**Efficiency + Balanced**

Both goals produced equivalent results on this GPU.

Consolidation must respect measurement uncertainty and the individual goal requirements. It must never conceal meaningful differences.

---

## 4. Historical learning

Millivolt will maintain a local history of useful Auto-tune observations.

#### Information retained

- GPU identity and compatibility information.
- Driver version.
- Search algorithm version.
- Workload and measurement versions.
- Reference curve fingerprint.
- Previously tested configurations.
- Successful and unsuccessful trials.
- Thermal conditions.
- Measured performance and power.
- Memory scaling.
- Previously verified profiles.
- Relevant failure evidence.

#### How history is used

| Situation | Behavior |
|---|---|
| Compatible GPU and driver | Prioritize promising regions |
| Driver changed | Reduce confidence and revalidate |
| Different physical GPU | Treat as unverified guidance |
| Imported history | Validate compatibility and trust boundaries |
| Incomplete previous trial | Never assume success |
| Missing history | Perform a complete independent search |

Historical information changes the investigation order. Every final result still requires fresh verification.

Users can inspect, export, import and clear relevant history.

All learning remains local.

---

## 5. Memory overclock optimization

Memory optimization becomes a dedicated part of the optimization engine.

### 5.1 Hardware-aware limits

- Detect the supported memory offset range.
- Verify GPU identity.
- Respect driver and service limits.
- Disable unsupported operations safely.

### 5.2 Adaptive exploration

- Establish a Stock memory baseline.
- Explore using larger initial steps.
- Refine around useful operating regions.
- Detect diminishing returns.
- Investigate unexpected performance changes.
- Avoid unnecessary exploration when gains have stopped.

### 5.3 Candidate evaluation

Consider:

- Effective memory bandwidth.
- Real rendering performance.
- Frame consistency.
- Power consumption.
- Calculation errors.
- Core and memory interaction.

Higher memory offsets are retained only when supported by meaningful measured benefits.

If memory optimization fails, Millivolt must be able to return to Stock memory and independently verify the remaining core configuration.

---

## 6. Benchmark 2.0

### 6.1 Measurement methodology

Benchmark and Auto-tune share the improved measurement engine.

| Measurement | Purpose |
|---|---|
| Average FPS | Overall rendering performance |
| 1% low FPS | Frame consistency |
| Frame times | Distribution and irregularities |
| Average GPU power | Power consumption |
| Energy per frame | Rendering energy cost |
| FPS per watt | Efficiency |
| Temperature | Thermal behavior |
| Operating clock | Actual GPU behavior |
| Memory bandwidth | Memory-sensitive performance |

### 6.2 Adaptive measurement duration

The benchmark will evaluate whether enough reliable evidence has been collected.

It can finish earlier when:

- Thermal conditions are sufficiently settled.
- Measurement variability is low.
- Workload coverage is complete.
- The result satisfies validated confidence requirements.

It extends measurements when:

- Results are borderline.
- Thermal conditions are changing.
- Performance is inconsistent.
- Background activity affects the measurements.
- Additional confirmation is required.

Adaptive stopping will use a validated statistical approach.

### 6.3 Historical comparisons

Each result records the context necessary to establish comparability.

Millivolt can explain differences such as:

> Average FPS increased by 2.4%. GPU power remained similar.
>
> The NVIDIA driver changed between these tests.

Results using incompatible workloads or measurement methodologies remain accessible, with inappropriate direct comparisons prevented.

### 6.4 Results presentation

The agreed interface is the compact graphical comparison.

- Two-column arrangement where space allows.
- Measured values always visible.
- Percentage changes always visible.
- Stock reference markers.
- Value bars and change bars.
- Profile highlighting across metrics.
- Expandable measurement details.
- Table alternative.
- Responsive single-column layout.

The primary results emphasize performance, power consumption and efficiency.

---

## 7. Cold Current II

Cold Current II becomes the shared workload for Benchmark, Stress test and Auto-tune.

### 7.1 Workload objectives

- Improve sustained load coverage.
- Improve intermediate-clock coverage.
- Improve transitions between operating states.
- Include lightweight high-clock workloads.
- Improve memory-sensitive testing.
- Maintain deterministic measurement sequences.
- Preserve continuous calculation checking.
- Maintain the original visual identity.
- Optimize geometry, assets and renderer resource consumption.

Existing Cold Current results remain available under their original workload version.

### 7.2 Visual direction

Continue the original industrial glacial environment, including Glacier Station and Induction Hall.

The visual quality should remain consistent throughout every workload phase.

Continue using original 3D geometry, materials and code-driven rendering without AI-generated imagery.

### 7.3 HUD

The approved layouts are:

| Layout | Purpose |
|---|---|
| **Cinematic** | Default, immersive presentation |
| Compact | Unobtrusive performance monitoring |
| Detailed | Additional hardware telemetry |

The HUD can also be hidden completely.

#### Controls

| Control | Behavior |
|---|---|
| F11 | Toggle fullscreen |
| Esc | Leave fullscreen |
| H | Cycle HUD layouts |
| Hide window | Continue the test without the visible window |
| Stop | Immediately request cancellation |
| Mouse movement | Reveal hidden controls |

Additional requirements:

- Remember preferences.
- Automatically hide controls during inactivity.
- Present at up to 60 FPS.
- Update telemetry independently.
- Clearly identify workload FPS.
- Preserve benchmark workload consistency.
- Avoid graphs over the rendered scene.

Auto-tune continues using background rendering, with a keepalive beside it and the PC kept awake (added 2026-12-18 after the M12 driver-reset tests; see hardware-notes).

---

## 8. Stress test

Stress test remains a focused tool for validating one configuration at a time.

### 8.1 Setup

- Current profile selected initially where appropriate.
- Stock always accessible.
- Other profiles selectable.
- 10, 30 and 60-minute durations.
- 30 minutes by default.
- Visible or background rendering.
- Expandable workload explanation.

### 8.2 Progress

- Current profile.
- Elapsed and remaining time.
- Current workload phase.
- Temperature, power and operating clock.
- Historical readings.
- Stop and window controls.

### 8.3 Outcomes

| Result | Meaning |
|---|---|
| Passed | Required checks completed successfully |
| Failed | A qualifying failure was observed |
| Stopped | The user ended testing |
| Interrupted | The test could not complete normally |
| Inconclusive | Insufficient reliable evidence |

Where available, identify the specific event responsible.

A passing stress test never guarantees stability in every game.

---

## 9. Regular Tuning and manual undervolting

### 9.1 Presets

Retain the familiar three goals.

- Efficiency
- Balanced
- Performance

Retain the four existing strengths, with Standard selected initially.

Presets benefit from the shared adaptive curve-generation engine.

Their estimates must remain clearly distinguishable from measured Auto-tune results.

### 9.2 Guided manual tuning

The main Tuning page remains compact and approachable.

Advanced users can open the dedicated **Focus curve editor**, based on our selected concept B.

The editor will include:

- Factory curve.
- Proposed curve.
- Voltage and frequency controls.
- Memory offset controls.
- Interactive curve inspection.
- Validation feedback.
- Clear operating bounds.
- Reset and cancellation.
- Temporary testing.
- Explicit saving and everyday adoption.

Users must be able to understand the effect of proposed changes before applying them.

---

## 10. Profile management

### 10.1 Custom profiles

Use the approved card-based interface with a list alternative.

Profiles can be:

- Saved.
- Renamed.
- Duplicated.
- Reordered.
- Favorited.
- Tested.
- Compared.
- Exported.
- Imported.
- Revised.
- Deleted.

Auto-tuned profiles retain their origin and relevant verification information.

### 10.2 Revision history

Profiles can retain previous revisions when settings change.

Each revision records applicable information about:

- Previous tuning settings.
- Creation date.
- Reason for adjustment.
- Verification status.
- Performance measurements.
- Stability evidence.
- Driver and workload versions.

Users can compare revisions and restore an earlier configuration after appropriate validation.

A new revision never silently replaces the original settings.

### 10.3 Backup and restore

Profile exports will support the new data while maintaining compatibility with older exports.

Optional settings backups may include:

- Custom profiles.
- Favorites.
- Profile revisions.
- Auto-tune history.
- Application preferences.
- Themes.
- Overlay layouts.
- Keyboard shortcuts.

Restoring a backup must never silently:

- Apply GPU settings.
- Replace existing profiles.
- Disable safety protections.
- Establish verification on incompatible hardware.
- Import credentials or machine-specific security state.

Users choose where backups are saved.

---

## 11. Improve stability

Replace the existing general adjustment approach with symptom-guided investigation.

| Reported problem | Adjustment to investigate |
|---|---|
| Heavy gaming crashes | Additional upper voltage headroom |
| Menus or lightweight games | Reduce intermediate frequency offsets |
| Opening applications | Restore more of the lower factory curve |
| Visual artifacts | Investigate memory settings |
| Uncertain or mixed symptoms | Conservative combined adjustment |
| Also occurs at Stock | Investigate baseline behavior separately |

Symptoms provide guidance. They do not establish the underlying cause.

#### Workflow

1. Select the affected profile.
2. Describe the observed problem.
3. Review proposed adjustments.
4. Confirm temporary testing.
5. Verify the adjusted configuration.
6. Compare measurements.
7. Save a revision or a separate profile.

The original profile remains available throughout.

Improve stability will be accessible from Auto-tune, custom profiles, relevant failed stress tests and appropriate recovery workflows.

---

## 12. Intelligent recovery and safety

### 12.1 Mandatory protections

These remain non-configurable.

- Tuning bounds.
- GPU identity verification.
- Driver read-back verification.
- Crash protection.
- Failed configuration recovery.
- Auto-tune safety margins.
- Privileged service validation.

### 12.2 Recovery rules

| Event | Required response |
|---|---|
| Driver reset during verification | Invalidate the affected verification |
| Failed profile | Never automatically restore it |
| Interrupted Auto-tune | Preserve verified results and require explicit resume |
| Repeated everyday incidents | Enter Safe Mode |
| Failure at Stock | Preserve uncertainty and investigate separately |
| Unconfirmed GPU settings | Block automatic tuning until verified |
| Failed adjustment | Preserve the original and maintain safe settings |
| External profile change | Respect the user's change |

### 12.3 Safe Mode

Retain the established crash protection mechanism.

Improve its presentation and recovery workflow.

- Explain why Safe Mode was entered.
- Show relevant incident information.
- Show confirmed active GPU settings.
- Explain what happens at sign-in.
- Allow users to remain at Stock.
- Leaving Safe Mode keeps automatic application paused.
- Require explicit profile reactivation.

### 12.4 Additional protections

- Optional emergency reset shortcut.
- Driver-change awareness.
- Imported profile verification.
- Review of automatic application behavior.
- Clear distinction between saved, active and paused profiles.

---

## 13. Desktop user experience

Continue the Trace Glacial design language across the application.

All existing application themes remain supported.

| Area | Approved direction |
|---|---|
| Tuning | Compact everyday screen |
| Manual tuning | Focus curve editor |
| Auto-tune | Guided start, progressive results |
| Auto-tune results | Cards with table alternative |
| Custom profiles | Cards with list alternative |
| Benchmark | Compact charts with persistent percentages |
| Stress test | Simple setup and informative outcomes |
| Improve stability | Symptom-guided adjustment workflow |
| Recovery | Explicit active and sign-in state |
| Settings | Four organized sections |
| Cold Current II | Cinematic HUD |

### 13.1 Settings organization

| Section | Contents |
|---|---|
| General | Appearance, startup, backup and restore |
| Safety | Everyday application, delay, recovery and Safe Mode |
| Games & sensors | Tuning only, game detection and hardware monitoring |
| Controls | Keyboard shortcuts and Stream Deck |

Updates remains a dedicated sidebar page.

### 13.2 Interface requirements

- Responsive window sizing.
- Correct Windows display scaling.
- Consistent typography and spacing.
- Keyboard accessibility.
- Clear disabled states.
- Explanatory unavailable readings.
- Remembered user preferences.
- Honest progress reporting.
- No unconditional profile recommendations.
- No unnecessary truncation.
- Clear destructive-action consequences.

---

## 14. Game compatibility and privacy

All existing anti-cheat compatibility restrictions remain in effect.

Tuning only continues to disable:

- Game identification.
- Frame monitoring.
- In-game capture.
- Overlay operation.

GPU tuning and hardware monitoring remain available.

The application continues to avoid game injection, game memory access, graphics hooks and interference with game input.

Optional shared drivers and services are explained clearly.

Additional requirements:

- No cloud-based optimization.
- No automatic sharing of GPU measurements.
- Local Auto-tune history.
- User-controlled exports.
- No additional background network activity.
- Continued automated game interaction regression checks.

No claims of guaranteed anti-cheat compatibility.

---

## 15. Performance and resource efficiency

Optimization applies throughout development.

#### Desktop application

- Event-driven updates.
- Minimal idle processing.
- Avoid unnecessary redraws.
- Cache reusable calculations.
- Release unused rendering resources.
- Bound historical data growth.

#### Optimization engine

- Avoid repeated equivalent candidates.
- Minimize unnecessary GPU configuration changes.
- Reuse compatible measurements within validated limits.
- Avoid unnecessary hardware queries.
- Preserve lightweight recovery checkpoints.

#### Cold Current II

- Efficient asset storage.
- Controlled shader compilation.
- Reusable GPU resources.
- Independent HUD updates.
- Reliable renderer shutdown.
- No rendering after completion.

#### Installer

- Avoid unnecessary dependencies.
- Exclude development-only assets.
- Preserve optional components.
- Keep installation size reasonable.

---

## 16. Simulation and validation framework

A development-only framework will evaluate both the v1.1.0 reference algorithm and the new implementation.

### 16.1 Simulation coverage

Include different combinations of:

- GPU characteristics.
- Silicon quality.
- Power constraints.
- Thermal behavior.
- Factory curves.
- Memory scaling.
- Intermediate instability.
- Measurement noise.
- Missing sensors.
- Driver behavior.
- Historical learning.
- Recovery interruptions.

### 16.2 Search visualization

Provide development tools for examining:

- Voltage-frequency exploration.
- Successful and unsuccessful candidates.
- Independently modeled stability boundaries.
- Unexplored configurations.
- Selected profiles.
- Power-performance trade-offs.
- Repeated work.
- Search duration.
- Algorithm comparisons.

These diagnostic tools remain outside the shipped application.

### 16.3 Test suites

| Suite | Initial planned size |
|---|---:|
| Development | 100 scenarios |
| Regression | 1,000 scenarios |
| Release | 10,000 scenarios |

Reserve at least 20% of release scenarios for independent evaluation.

Use exhaustive reference searches where practical.

---

## 17. Release acceptance criteria

The detailed acceptance criteria from our preceding planning session are locked in, subject to the agreed baseline calibration.

### 17.1 Numerical targets

| Measurement | Proposed target |
|---|---:|
| Full Auto-tune | 30–40 min |
| Full Auto-tune stretch | 25–30 min |
| Median full-search improvement | ≥ 20% |
| Median individual-goal improvement | ≥ 10% |
| Additional history-assisted improvement | 15–25% |
| Average FPS variation | ≤ 0.75% |
| 1% low variation | ≤ 3% |
| Average power variation | ≤ 1.5% |
| Memory bandwidth variation | ≤ 0.5% |
| HUD-related FPS difference | ≤ 0.5% |

### 17.2 Profile quality

| Requirement | Proposed threshold |
|---|---:|
| Average FPS regression tolerance | 1% |
| 1% low regression tolerance | 3% |
| Comparable profile power regression tolerance | 2% |
| Simulated Efficiency optimality | Within 3% |
| Simulated Balanced optimality | Within 2% |
| Simulated Performance optimality | Within 1.5% |

These apply according to the individual goal requirements established previously.

Final thresholds are calibrated during the baseline and measurement milestones, then frozen before final evaluation.

### 17.3 Absolute release blockers

- Safety-bound violations.
- Corrupted recovery states.
- Incorrect verification status.
- Automatic restoration of failed settings.
- Silent everyday profile replacement.
- Lost existing profiles.
- Bypassed Safe Mode.
- Unconfirmed Stock presented as confirmed.
- Known deterministic instability accepted by verification.
- Prohibited game interactions.
- Failed mandatory quality gates.

A single unresolved critical safety issue blocks release.

---

## 18. Backward compatibility

Validate upgrades from:

- v1.0.0
- v1.0.1
- v1.1.0

Preserve:

- Saved profiles and identifiers.
- Existing tuning configurations.
- Everyday settings.
- Paused undervolting.
- Favorites.
- Stream Deck assignments.
- Overlay layouts.
- Application preferences.
- Benchmark and stress-test history.
- Optional component selections.
- Safety state.

Older measurements remain available even where direct comparison is no longer appropriate.

Migration must be tested against representative copies of existing data.

---

## 19. Development roadmap

The agreed implementation sequence is:

| Milestone | Work |
|---|---|
| M1 | Baseline and instrumentation |
| M2 | Simulation and validation framework |
| M3 | Benchmark measurement engine |
| M4 | Cold Current II |
| M5 | Adaptive curve generation |
| M6 | Adaptive Auto-tune search |
| M7 | Memory overclock optimization |
| M8 | Presets and manual undervolting |
| M9 | Recovery, persistence and profile management |
| M10 | Desktop interface integration |
| M11 | Performance and resource optimization |
| M12 | Hardware validation and release |

Each milestone receives independently verifiable completion criteria.

Where practical, independent work continues during longer validation runs without interfering with measurements.

---

## 20. Testing builds and release strategy

Use identifiable private testing builds.

| Build | Purpose |
|---|---|
| `v1.2.0-alpha.1` | Initial optimization engine |
| `v1.2.0-alpha.2` | Integrated search, memory and recovery |
| `v1.2.0-beta.1` | Feature-complete application |
| `v1.2.0-beta.2` | Refinement and regression fixes, if needed |
| `v1.2.0-rc.1` | Release candidate |
| `v1.2.0` | Public release |

Only the alpha, beta and release candidate builds are private local builds.

Private builds must never accidentally replace the public update channel, become GitHub's latest release or distribute development-only diagnostics to ordinary users.

Testing records should identify the exact build and implementation revision that produced them.

---

## 21. Explicitly deferred features

To protect the scope of v1.2.0, the following remain deferred.

| Feature | Potential release |
|---|---|
| Passive real-game profile validation | v1.3.0 |
| Expanded long-term stability analytics | v1.3.0 |
| Community profile sharing | Future consideration |
| Cloud synchronization | Future consideration |
| Additional GPU vendors | Future consideration |
| Fan control | Future consideration |
| Microsoft Store distribution | Future consideration |
| Additional benchmark environments beyond Cold Current II | Future consideration |

---

## 22. Documentation and development continuity

Use the [planning index](README.md) for milestones, technical details and interactive references. Keep current behavior in the architecture and verified facts in hardware notes. Update both as implementations land.

## 23. Remaining work before v1.2.0

We should remember that v1.1.0 still needs to be completed first.

The remaining agreed items include:

- Dedicated Tuning only icon.
- Stream Deck pause indicators for affected actions.
- Removal of the unconditional Recommended labels.
- Remaining release validation.
- Upgrade-path verification.
- Final documentation and release notes.
- Stream Deck plugin release version `1.0.0.0`.
- Release naming and version-prefix checks.
- Final v1.1.0 release.

After v1.1.0 is published, create `release/1.2.0` from the updated `main`.
