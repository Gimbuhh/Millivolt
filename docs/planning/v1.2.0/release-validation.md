# Millivolt v1.2.0 · Release validation status

[Planning index](README.md) · [Acceptance criteria](acceptance-criteria.md) · [Roadmap M12](roadmap.md#m12-hardware-validation-and-release-preparation)

Status on 2026-12-18. **Met** has evidence in the linked notes. **Open** needs the live run named in the [run sheet](#live-run-sheet). **At risk** has evidence against the target. Every live run that can cause instability needs the maintainer's go-ahead, and the maintainer starts it from the app.

| Area | Status | Evidence or remaining work |
|---|---|---|
| 1. Auto-tune duration | **Met** | The default search took 48:40 and 48:32 on 18 December, against the 49:18 reference and the 44:22 minimum. Adaptive search took 24:30 and 24:11 for three goals but found much worse results (row 2), so it doesn't ship. M12.1 (45-second screening, a stop at Stock's power, settled three-minute verification away from failures) cut the simulated median by 8 % and p95 by 13 % with no quality loss. The B6 rerun took **40:05** for three goals with the same settings as the earlier runs ([records](../../hardware-records.md#m121-live-run-b6-rerun-2026-12-18)): under the 44:22 minimum and at the top of the 30 to 40-minute target. The first B6 (33:43) is not comparable: two trials came back incomplete for an unlogged reason and were skipped, so Performance and the memory sweep never ran ([records](../../hardware-records.md#m121-live-run-b6-2026-12-18)). Every incomplete measurement now logs its reason. |
| 1. Safety rules (no shorter margins or skipped verification) | Met | Shared verification and margins ([architecture](../../architecture.md#default-search-and-shared-verification)), tests in `bench-engine` |
| 2. Result quality (Efficiency, Balanced, Performance thresholds) | Met for the default search | The two default runs of 18 December matched the fourth live run within one voltage step (Efficiency 835 mV, −26.5 % power; Balanced 910 mV, +4.2 % FPS at −11.7 %; Performance 985 mV, +7.0 %). Adaptive search (B2 to B5) stopped at 935 mV for Efficiency (−13.2 % power) and 965 mV for Balanced (+0.5 % FPS) and found no Performance result ([records](../../hardware-records.md#m12-adaptive-search-runs-2026-12-18)). The M12.1 search (B6 rerun) found the same settings: Efficiency 835 mV (−26.2 % power), Balanced 910 mV (+4.6 % FPS at −11.7 %), Performance 985 mV (+7.4 %). Pareto rule covered by tests. |
| 3. Benchmark accuracy | Partly met | Stock repeatability met the provisional targets in M3 ([notes](../../hardware-records.md#m3-stock-calibration-2026-12-16)). Wider paired accuracy needs run A. |
| 4.1 Verification rules | Met in tests | Mock and unit coverage ([M9](../../hardware-records.md#m9-recovery-and-profiles-2026-12-18)). Live confirmation in runs B and C. |
| 4.3 Recovery and interruption | Met | Eight simulated interruption stages. Run D passed on hardware: quitting the app mid-trial left the card at Stock, and **Resume** retested the interrupted setting ([records](../../hardware-records.md#app-started-auto-tune-with-run-d-2026-12-18-to-2026-12-19)). Operating system shutdown is not tested. |
| 5. Simulation | Partly met | 1,000-case suite and held-in comparisons ([M12.1 record](../../../tools/simulation/README.md#m121-regression-record)). Remaining modeled thermal failures stay open. |
| 6. Historical learning | Not shipped | History-assisted Adaptive runs matched fresh quality, and live B3 matched B2's results from a 935 mV start, but Adaptive search is development-only in v1.2.0. A history starting voltage for the default search cost Balanced quality in the simulation (51 instead of 96 near-optimal results starting at the old Efficiency voltage, 80 starting 50 mV above it), so the default search starts fresh every time. |
| 7. Cold Current II | Met on hardware | [M4 notes](../../hardware-records.md#m4-cold-current-ii-2026-12-17). Hands-on window checks repeat in run A. |
| 8. Resources | Met | [M11 notes](../../hardware-records.md#m11-resources-2026-12-18) |
| 9. Backward compatibility | Met | Windows Sandbox on 2026-12-19 passed a fresh install and upgrades from v1.1.0, v1.1.1 and v1.1.2, keeping settings across the upgrade and default uninstall ([records](../../hardware-records.md#windows-sandbox-installer-checks)). On the reference PC, the app kept all 16 existing `settings.json` entries from v1.1.1 and added the new fields with defaults (the emergency shortcut unassigned). |
| 10. User experience | Partly met | Keyboard and theme checks done. 100 to 200% scaling, small windows and screen readers are open (GPUI 0.3 exposes no accessibility tree). |
| 11. Game compatibility and security | Met | [anti-cheat review](../../anti-cheat.md), policy tests and import check |
| 12. Physical hardware validation | **In progress** | Unattended runs on 18 December found two blockers ([M12 notes](../../hardware-records.md#m12-live-validation-2026-12-18)). Adaptive replay named the lowest anchor, which upstream refuses (fixed, and applied on hardware). After a deliberate driver reset the search started the next trial before the driver had recovered (fixed: it now waits for an idle card, up to 2 minutes). In two of the resets on 18 December the NVIDIA driver's own recovery stopped partway, leaving the card busy or hung until a restart; the search now pauses and says to restart Windows. Tests at the failing point traced the escalation to nothing else being busy on the card when a trial fails (v1.1 runs always had the app open). A supervised default search with the Cold Current window shown and the displays kept on completed in 48 min 40 s with all three goals verified, each of its three failed trials recovering with a single driver error. Auto-tune now runs an offscreen keepalive instead, so the displays may sleep: a supervised search with the monitors asleep for its whole length completed in 48 min 32 s with all three goals verified and the same three light recoveries. Performance read 1.2 % and 1.1 % above Stock's power in those two runs, within the 2 % measurement noise the goal allows; results now show such power as "Same power as Stock". Adaptive search (B2 to B5, 18:06 to 19:24) ran unattended with no failed trial and ended at Stock. Its curve shape limits accept no cap below 915 mV at Stock's clock ([hardware-notes](../../hardware-notes.md#adaptive-v1-curves)). Still to run: recovery (d), the benchmark comparison (a), stress tests of the default search's results (c), and the Sandbox suite for this build. The three v1.1.0 fourth-run results each passed a 60-minute stress test on Cold Current II. |
| 13. Release engineering | Met for this build | Quality gates, Stream Deck checks and installer build pass. Release notes are a draft until the live results are in. |

**Decided after B2 to B5** (2026-12-18): v1.2.0 ships the default search with no **Adaptive search** switch, and Adaptive search stays development-only. It was twice as fast but found much worse results (row 2), and quality always wins. B1 is covered by the two supervised default runs of 2026-12-18 (48 min 40 s and 48 min 32 s, both on this build's search rules). Runs A and C use the default search's results.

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
| D | During B4 or B5: quit Millivolt from the tray mid-trial, reopen and choose **Resume** | Yes | included (done 2026-12-18 during an app-started three-goal run) |
| B6 | **Auto-tune**, all three goals, after M12.1 | Yes | ~40 min (done: 40:05 on the rerun) |

After the runs, the results go into hardware-notes, this table, the release notes and the README time estimate.
