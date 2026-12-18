# Millivolt v1.2.0 · Release validation status

[Planning index](README.md) · [Acceptance criteria](acceptance-criteria.md) · [Roadmap M12](roadmap.md#m12-hardware-validation-and-release-preparation)

Status on 2026-12-18. **Met** has evidence in the linked notes. **Open** needs the live run named in the [run sheet](#live-run-sheet). **At risk** has evidence against the target. Every live run that can cause instability needs the maintainer's go-ahead, and the maintainer starts it from the app.

| Area | Status | Evidence or remaining work |
|---|---|---|
| 1. Auto-tune duration | **At risk** | In simulation, Adaptive search ran 13% longer at the median than v1.1.0 (1,777 s against 1,572 s) with fewer trials ([M6 record](../../../tools/simulation/README.md#m6-regression-record)). Live runs B1 to B4 measure the real durations against the 49:18 reference. |
| 1. Safety rules (no shorter margins or skipped verification) | Met | Shared verification and margins ([architecture](../../architecture.md#default-search-and-shared-verification)), tests in `bench-engine` |
| 2. Result quality (Efficiency, Balanced, Performance thresholds) | Open | Runs B1 to B3 against the fourth live run. Pareto rule covered by tests. |
| 3. Benchmark accuracy | Partly met | Stock repeatability met the provisional targets in M3 ([notes](../../hardware-notes.md#m3-stock-calibration-2026-12-16)). Wider paired accuracy needs run A. |
| 4.1 Verification rules | Met in tests | Mock and unit coverage ([M9](../../hardware-notes.md#m9-recovery-and-profiles-2026-12-18)). Live confirmation in runs B and C. |
| 4.3 Recovery and interruption | Met in tests | Eight simulated interruption stages. Manual interruption needs run D. Operating system shutdown is not tested. |
| 5. Simulation | Partly met | 1,000-case suite and held-in comparisons. Remaining modeled thermal failures stay open. |
| 6. Historical learning | Met in simulation | History-assisted runs matched fresh quality. Live repeat search is run B3. |
| 7. Cold Current II | Met on hardware | [M4 notes](../../hardware-notes.md#m4-cold-current-ii-2026-12-17). Hands-on window checks repeat in run A. |
| 8. Resources | Met | [M11 notes](../../hardware-notes.md#m11-resources-2026-12-18) |
| 9. Backward compatibility | See Sandbox | Installer suite below. On the reference PC, the app kept all 16 existing `settings.json` entries from v1.1.1 and added the new fields with defaults (the emergency shortcut unassigned). |
| 10. User experience | Partly met | Keyboard and theme checks done. 100 to 200% scaling, small windows and screen readers are open (GPUI 0.3 exposes no accessibility tree). |
| 11. Game compatibility and security | Met | [anti-cheat review](../../anti-cheat.md), policy tests and import check |
| 12. Physical hardware validation | **In progress** | Unattended runs on 18 December found two blockers ([M12 notes](../../hardware-notes.md#m12-live-validation-2026-12-18)). Adaptive replay named the lowest anchor, which upstream refuses (fixed, and applied on hardware). After a deliberate driver reset the search started the next trial before the driver had recovered (fixed: it now waits for an idle card, up to 2 minutes). In two of the resets on 18 December the NVIDIA driver's own recovery stopped partway, leaving the card busy or hung until a restart; the search now pauses and says to restart Windows. Tests at the failing point traced the escalation to nothing else being busy on the card when a trial fails (v1.1 runs always had the app open). A supervised default search with the Cold Current window shown and the displays kept on completed in 48 min 40 s with all three goals verified, each of its three failed trials recovering with a single driver error. Auto-tune now runs an offscreen keepalive instead, so the displays may sleep: a supervised search with the monitors asleep for its whole length completed in 48 min 32 s with all three goals verified and the same three light recoveries. Performance read 1.2 % and 1.1 % above Stock's power in those two runs, within the 2 % measurement noise the goal allows; results now show such power as "Same power as Stock". Still to run: Adaptive (b2 to b5), recovery (d), the benchmark comparison (a), stress tests of the new results (c), and the Sandbox suite for this build. The three v1.1.0 fourth-run results each passed a 60-minute stress test on Cold Current II. |
| 13. Release engineering | Met for this build | Quality gates, Stream Deck checks and installer build pass. Release notes are a draft until the live results are in. |

**Decision pending on B2 to B5** (2026-12-18): the **Adaptive search** switch does not ship. If Adaptive search matches or beats the default search on result quality and duration, it becomes the only search; otherwise v1.2.0 ships the default search with no switch. B1 is covered by the two supervised default runs of 2026-12-18 (48 min 40 s and 48 min 32 s, both on this build's search rules).

## Live run sheet

Reference RTX 5070 Ti. Close games and save work first. After each run, the card returns to Stock or to the profile it had before.

| Run | What to start | Instability expected | Time |
|---|---|---|---:|
| A | **Benchmark** > Cold Current, Stock only, five rounds: once after 30 minutes idle (cold) and once right after (warm) | No | 40 min |
| B1 | **Auto-tune**, all three goals, **Adaptive search** off | Yes | ~50 min |
| B2 | **Auto-tune**, all three goals, **Adaptive search** on (first adaptive run, no history) | Yes | ~50 min |
| B3 | Repeat B2 (history-assisted) | Yes | ~45 min |
| B4 | **Auto-tune**, **Efficiency** only, **Adaptive search** on | Yes | ~15 min |
| B5 | B4 again with an everyday profile active, to check that it is restored | Yes | ~15 min |
| C | **Stress test**, 60 minutes, for each distinct selected result | Possible | 60 min each |
| D | During B4 or B5: quit Millivolt from the tray mid-trial, reopen and choose **Resume** | Yes | included |

After the runs, the results go into hardware-notes, this table, the release notes and the README time estimate.
