# Millivolt — Instructions for AI Agents

Every AI coding agent working in this repository (Claude Code, Codex, Antigravity, Cursor and others) reads this file in full before planning or changing code. Claude Code loads it through `CLAUDE.md`.

This file holds only what agents need beyond the project docs: how to work, the roadmap and the decisions behind the design. Everything else has one home, listed below. Don't copy it here.

## Where things are written down

| Document | What it holds | How agents use it |
| :--- | :--- | :--- |
| [docs/architecture.md](docs/architecture.md) | Design rules, processes and trust boundaries, tuning, Safe Mode, updates, overlay, benchmark and stress test | **Binding.** Follow it. Propose a change in the plan, never deviate silently. |
| [docs/hardware-notes.md](docs/hardware-notes.md) | What was verified about upstream tools, Windows and NVIDIA hardware, with evidence | Code depends only on behaviour listed there as verified. |
| [docs/hardware-records.md](docs/hardware-records.md) | Run logs and measurement tables behind hardware-notes (live runs, milestone checks, installer checks) | Add long logs here and state the resulting fact in hardware-notes. Don't edit past entries. |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Building, quality gates, local service testing, manifest and signing keys, releasing | Follow its procedures. |
| [README.md](README.md) | What users are told, including code signing and the privacy statement | Keep it true when behaviour changes. |
| [CHANGELOG.md](CHANGELOG.md), [release-notes/](release-notes/) | Published release text | Written per release (see Releases below). |

When a design rule, a design point or a verified fact changes, update the matching document **in the same change**.

## Rules for agents

1. **The design rules in docs/architecture.md are non-negotiable.** These include no injection or hooks, least privilege, typed trust boundaries, never faking sensor data, and honest wording. If a task seems to need breaking one, stop and ask.
2. **Never guess upstream behaviour.** CLI flags, output formats, curve schemas, installer switches, register offsets and SDK semantics must be verified before code depends on them:
   - in the upstream source (shallow clones in the gitignored `_reference/` folder; see below);
   - in official documentation;
   - or on hardware.

   Record the result with its evidence in `docs/hardware-notes.md` (long run logs and tables go in `docs/hardware-records.md`). Anything not listed there as verified is a hypothesis. If reality differs from the design, stop and present options instead of inventing a workaround.
3. **Stay in scope.** Work on the release the maintainer names (see Roadmap). Don't start later items unasked.
4. **Quality gates** before reporting work as done:
   - `cargo fmt --all --check`;
   - `cargo clippy --workspace --all-targets -- -D warnings`;
   - `cargo test --workspace` (mocks only: no GPU, driver or service needed).

   Run the game interaction policy tests and release import check in DEVELOPMENT.md before release. Review new sensitive imports individually.

   For the Stream Deck plugin, also run `tsc --noEmit`, `eslint`, the plugin tests and `streamdeck pack`. Hardware tests are `#[ignore]` and run by the maintainer by hand. Report results honestly, including anything skipped or failing.
5. **Rebuild the installer** (`installer/build-installer.ps1`) after every change to shipped code, and report its path and SHA-256.
   **Run the full Windows Sandbox suite** for each release candidate, before every release, and whenever changes affect installation, upgrades, removal, service registration or permissions, runtime dependencies, or settings migration. Follow DEVELOPMENT.md section 5 for fresh install, upgrade and removal.
   Skip Sandbox for routine UI, application logic, tuning and benchmark changes that do not affect those areas. Documentation-only changes need neither an installer rebuild nor Sandbox. Keep the automated quality gates in rule 4.
   If a required Sandbox run is unavailable, report the gap. Always ask before testing on the host.

6. **Hardware safety.** Never deliberately cause a driver reset without the maintainer's go-ahead. That includes applying a profile expected to fail and running a stress test meant to fail. When you finish, leave the card at stock or at the profile it had before.
7. **Secrets.** Never handle the manifest signing keys or their passphrases. The maintainer signs with `tools/publish-manifest.ps1`, and the key never reaches CI. Never commit secrets, keys or personal data.
8. **Git.**
   - Commit, push or open pull requests only when asked.
   - `main` takes changes only through pull requests (repository ruleset). Work on a branch.
   - Never force-push or rewrite published history.
   - **Credit the agent.** A commit an AI agent writes has the agent as author, the maintainer (Gimbuhh) as committer, and a `Co-authored-by:` line for the maintainer. The approved agent emails are in the maintainer's Git identity rule: Claude `noreply@anthropic.com` and Codex `codex@openai.com`. An agent without a verified GitHub-linked email (Antigravity, for now) keeps the maintainer as author and adds a `Co-authored-by:` line naming the agent and model.
9. **Prefer event-driven code.** React to OS events, change notifications or user actions instead of adding timers or polling loops.
10. **Wording for users.** Short, plain, present tense. Name settings and buttons exactly as the UI shows them.

## Scope

- **Supported:** Windows 11 (primary) and Windows 10 22H2, x64, with a desktop NVIDIA graphics card supported by simple-nvidia-undervolt.
- **Best effort:** laptops with switchable graphics. The NVIDIA card may not drive the display, which affects the overlay and present-mode reporting.
- **Out of scope:** AMD or Intel GPU tuning, fan curves, Linux, ARM64.
- **Reference machine:** RTX 5070 Ti and Ryzen 7 9800X3D.
- **Visual language:**
  - Logo: a geometric `mV` ligature.
  - Palette: Trace Glacial uses near-black surfaces, ice blue for selection, mint (efficiency), amber `#F59E0B` (benchmark), coral `#F87171` (Safe Mode, errors). The overlay never uses pure `#FFFFFF` text (HDR/OLED).
  - Icon states: Stock = slate outline, undervolt active = cyan/mint, benchmark running = amber dot, Safe Mode = coral dot.

## Upstream reference clones

Shallow clones (`git clone --depth 1`) in the gitignored `_reference/` folder, for reading only. Never build from them or copy code without checking the license. LibreHardwareMonitor is MPL-2.0: ports keep its header in separate files.

| Repository | Inspect for |
| :--- | :--- |
| [vuplea/simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) | CLI commands and flags, curve and tuning files, persistence, release assets |
| [LibreHardwareMonitor/LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) | PawnIO usage, AMD/Intel sensor decoding |
| [namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) | Module interface and coverage |
| [namazso/PawnIO.Setup](https://github.com/namazso/PawnIO.Setup) | Installer behaviour |
| [GameTechDev/PresentMon](https://github.com/GameTechDev/PresentMon) | SDK headers, metric IDs, present modes, service install |

## Releases

The procedure is in [DEVELOPMENT.md](DEVELOPMENT.md). Points agents get wrong:

- **Release notes.** Every release has `release-notes/X.Y.Z.md` and the same text in `CHANGELOG.md`, in the patch-notes format. The notes describe the change from the previous *published* version.
- **Release command.** `tools/new-release.ps1 -Version X.Y.Z` creates a release branch for a pull request. After the merge, `-Tag` tags `main`.
- **Never "latest" for a pre-release.** A pre-release or older release must never become "latest". Installed services fetch `releases/latest/download/components-manifest.json`, so the wrong "latest" breaks every installed copy's update check. Run `tools/publish-manifest.ps1` with an explicit `-Tag vX.Y.Z`.
- **Re-sign the component list.** Changing `components-manifest.json` without a new signature fails the test `repository_manifest_verifies_with_compiled_in_key` until the maintainer re-signs it.
- **Versions carry a `v`.** From 1.1.0 on, every release is titled `Millivolt vX.Y.Z`, its CHANGELOG heading is `## vX.Y.Z - YYYY-MM-DD` and its installer is `Millivolt-Setup-vX.Y.Z.exe`. The tools and the release workflow do this; check the draft release's title and installer name before publishing.

## Roadmap

**Published:**
- 0.1.0–0.5.0: source-only pre-releases for the first five milestones (core plumbing, telemetry, overlay, desktop app, updater and installer).
- 1.0.0 (2026-12-11): the first public release, adding the benchmark, the stress test and the track record. It is not code-signed.
- 1.0.1 (2026-12-12): the everyday profile is applied again after a graphics driver restart; the optional components can be removed; automatic update checks can be turned off; every program has version details; labels are centred. It is not code-signed. Windows Defender flagged its installer as `Trojan:Win32/Bearfoos.B!ml`, a machine-learning false positive; the installed programs scan clean. It hasn't been reported to Microsoft, because the next release follows soon.
- 1.1.0 (2026-12-16): Auto-tune (Efficiency, Balanced and Performance, each verified with a stress test and Cold Current comparisons), the Cold Current workload for the benchmark and stress test, the Stream Deck plugin v1.0.0.0, the Trace Glacial redesign of the app and overlay, **Tuning only**, profile **Export** and **Import**, and **Install PawnIO CPU sensors**. It is not code-signed. What was checked on hardware, in Windows Sandbox and with mocks only is under "1.1.0: Stream Deck and Auto-tune" below.
- 1.1.1 (2026-12-16): the Stream Deck plugin v1.0.1.0, built with a newer version of its build tool; **Updates** offers **Update in Stream Deck** to users who added the plugin from v1.1.0. It is not code-signed.
- 1.1.2 (2026-12-18): **Update** replaces an older PawnIO, including one another app installed, after **Update PawnIO?** (2.0.1 to 2.2.0 confirmed on the reference PC, with a restart; Repair and rollback use the same path, mock tests only); a failed component change shows under its row on **Updates**; **Tuning only** says the PawnIO driver stays installed. Started because a maintainer's friend couldn't update Fan Control's PawnIO 2.0.1. Windows Sandbox passed fresh install and upgrades from v1.1.0 and v1.1.1 on the published installer. It is not code-signed. Not tested: Fan Control running during the update, and Fan Control on 2.2.0 afterwards.
- 1.2.0 (2026-12-20): adaptive curves with the **Focus curve editor**; a faster Auto-tune (42 min 37 s for all three goals on the reference card, from 49 min 18 s in v1.1.0) that counts a stalled frame as a failure, keeps the card lightly busy beside each trial, tries the memory limit first with a lower-offset check and verifies memory overclocks for five minutes; Cold Current II with statistical Stock comparisons; guided **Improve stability**; profile revisions with **History** and **Restore as copy**, **Cards** and **List**, **Back up** and **Restore** (preserving the emergency shortcut); **Past runs** imported history; the **Emergency reset to Stock** shortcut; four **Settings** tabs; **Overlay** opt-in **Minimal** edit/reset tracking, 6 px default edge distance and non-shifting **Preset** list; less memory and CPU in the tray; a component list check no longer holds up tests. It is not code-signed. See hardware-records under "M13 software validation" and "M13 supervised live Auto-tune (2026-12-20)" for the current checks. Not tested on M13: independent 60-minute stress tests on the M13 results, operating system shutdown mid-search, 100 to 200 % scaling, small windows and screen readers.
- 1.2.1 (2026-12-21): exports and backups carry each profile's latest full stress-test pass, tied to the card with a per-file salted key, so tested profiles come back ready for **Every day** after a Windows reinstall on the same card, whatever the driver; single-profile **Export**; larger card buttons beside the name; reordering in **Cards**; the edit form below its card; save dialogs with one file type; animated switches in one blue; the error banner stays in view. Started after the maintainer's factory reset. It is not code-signed. Windows Sandbox passed fresh install and an upgrade from v1.2.0 on the published installer. See hardware-records under "v1.2.1 release validation". Not tested on hardware: a card match after a Windows reinstall with a v1.2.1 export.
- 1.2.2 (2026-12-21): Auto-tune runs unattended: comparisons use the full 120 s warm-up limit, an incomplete measurement is measured again once before Auto-tune pauses, and the pause message names the reason. Started after an unattended run paused for about two hours following the Efficiency verification. The maintainer's next three-goal run finished unattended in 39 min 28 s on the reference card. It is not code-signed. Windows Sandbox passed fresh install and an upgrade from v1.2.1 on the published installer. See hardware-records under "v1.2.2: unsettled Efficiency comparison".
- 1.2.3 (2026-12-21): the **Cards** and **Table** switch on the Auto-tune results stays beside the result cards; the note next to it wraps instead of pushing the switch past them. It is not code-signed. Windows Sandbox passed fresh install and an upgrade from v1.2.2 on the published installer. See hardware-records under "v1.2.3 release validation". Not checked in the running app before release.
- 1.2.4 (2026-12-21): the first driver reset under the everyday profile puts the card back to Stock, and **Tuning** says why **Undervolt** is off; imported stress-test passes stay with their profiles and in later exports; adaptive profiles from another Stock curve offer **Rebuild**, and **Capture** asks first. Started after an audit of v1.2.0 to v1.2.3. It is not code-signed. One deliberate driver reset on the reference card put it back to Stock in 2.8 s. Windows Sandbox passed fresh install and an upgrade from v1.2.3 on the published installer. See hardware-records under "v1.2.4 development checks" and "v1.2.4 release validation". Not checked in the running app: **Rebuild**, the **Capture** confirmation and the buttons in the driver reset banner. Not tested on hardware: a reset with nothing else drawing.

### 1.1.0: Stream Deck and Auto-tune

Published as v1.1.0 on 2026-12-16. Status at release (branch `release/1.1.0`, started from `release/1.0.1` on 2026-12-12; details in hardware-notes):

- **Done and confirmed by the maintainer on hardware:**
  - Stream Deck: both install paths, later import, reconnection, unavailable sensors, inline selectors, profile cycling and switching feedback, sensor history, upright gauge, Full graph and per-key colors.
  - Cold Current: the 60 Hz bake, its own window, and every load (heavy, light, game-like) through a full benchmark and stress test, after the load calibration on the reference card.
  - **Install PawnIO CPU sensors.**
  - Trace Glacial desktop redesign (including Tuning real V/F curve hero, measured vs-Stock delta pills, and Custom profiles drag-to-reorder).
- **Install, upgrade and uninstall checked in Windows Sandbox** (2026-12-16, no GPU access): a fresh install without the Visual C++ Redistributable (after the static runtime fix); upgrades from the published v1.0.0 and v1.0.1 keep custom profiles, favorites, shortcuts, overlay layout and visibility, ignored games and sensor settings; PresentMon stays unticked on an upgrade when it isn't installed; the default uninstall keeps settings and logs, and **Select all** leaves nothing behind. Codex Computer Use checked the setup and uninstall pages. Defender found nothing in the installer.
- **Software coverage only:**
  - Tuning only, overlay shutdown and restoration, and game interaction checks. See docs/anti-cheat.md for scope and remaining checks.
  - Installing the PawnIO modules after a restart.
  - The light frame's cost since the post-pass change.
  - Improve stability and recovery paths outside the completed live searches.
  - Auto-tune checkpoint replay, interrupted trial cleanup, explicit resume and Safe Mode isolation with mock services.
  - Auto-tune workload orchestration with simulated Cold Current events, including the Stock baseline, screening, verification, two comparisons, cancellation and prior-profile restoration.
  - Desktop Auto-tune jobs, GPU 0 identity checks, interrupted trial recovery, explicit resume, dismissal and everyday adoption with a mock service.
  - Auto-tune single-goal estimates and **Favorite** with simulated data.
  - Profile **Export** and **Import** (unit tests only).
- **First live Auto-tune run** (2026-12-12, approved by the maintainer): completed with the earlier search, which picked 965 mV / 2992 MHz as Balanced; the card ended at Stock with the everyday profile unchanged. It exposed the issues fixed since (see hardware-notes).
- **Verified read-only:** Dynamic P0 memory limit detection on the reference RTX 5070 Ti, driver 621.47 (+3000 MHz). A mismatched GPU identity disables the sweep. See hardware-notes for the NVAPI and NVML unit discrepancy. The bandwidth load reads 770 GB/s at Stock.
- **Second live Auto-tune run** (2026-12-13, approved by the maintainer): completed with the three-goal search in about 1 h 40 min. Balanced 890 mV / 2812 MHz with memory +2500 MHz, Efficiency 825 mV / 2692 MHz, Performance 965 mV / 2992 MHz with memory +2500 MHz, all verified. The bandwidth load follows the memory offset, and the card was already warm when verification started.
- **Third live Auto-tune run** (2026-12-13, approved by the maintainer): completed in 1 h 22 min 43 s with 5-minute verification and the 1 % memory threshold. Balanced 890 mV / 2820 MHz (+3000 mem, 589.3 FPS / 258.6 W), Efficiency 850 mV / 2700 MHz (566.2 FPS / 228.1 W), Performance 965 mV / 3000 MHz (+3000 mem, 607.7 FPS / 297.6 W). Confirmed +3000 MHz memory scaling (926.5 GB/s) and thermally flat 5-minute verification, and exposed the 240 s benchmark warm-up timeout and a pre-failure 825 mV screening watt spike — both fixed afterwards along with coarse-to-fine voltage/memory sweeps, conditional confirmation, **Save profile**, the **Auto-tune** badge, everyday settings diffs and the **Past runs** archive.
- **Fourth live Auto-tune run** (2026-12-13, approved by the maintainer): completed in **49 min 18 s** (against a 50-minute estimate — 40 % faster than Run 3) with all three goals verified and archived automatically to **Past runs**. Balanced 895 mV / 2820 MHz (+3000 mem, 585.9 FPS / 256.6 W), Efficiency 820 mV / 2700 MHz (571.4 FPS / 222.1 W — 30 mV and 6 W lower than Run 3), Performance 970 mV / 3000 MHz (+3000 mem, 605.5 FPS / 297.6 W). Confirmed warm-up settling (~2 min 13 s per comparison), coarse-to-fine sweeps (781.3 → 926.4 GB/s), Efficiency floor selection, conditional confirmation (skipped on Balanced/Efficiency, ran on borderline Performance) and automatic **Past runs** archiving on hardware. Each live run requires the maintainer's go-ahead.

- **Stream Deck plugin.** `@elgato/streamdeck` with TypeScript, packed with `@elgato/cli`, in `apps/streamdeck-plugin`.
  - The first public plugin version is `1.0.0.0`. Keep `apps/streamdeck-plugin/version.txt` independent of the app version. See DEVELOPMENT.md.
  - Actions: Profile Switcher, Overlay Toggle & Preset Cycler, Live Sensor Readout (key plus Stream Deck+ dial), Benchmark Capture Trigger.
  - It auto-discovers `%LOCALAPPDATA%\Millivolt\api.json`, never sends an `Origin` header, reconnects with backoff, and shows "Millivolt Offline" when it can't connect.
  - **Effortless setup is a requirement.** Updates and Settings offer **Plugin only** and **Plugin + profile** on first install, then **Import profile**. Pairing is automatic. Without Stream Deck installed, the button says so and links to Elgato's download page.
  - **Verify first**, and record the results in hardware-notes:
    - the SDK major version and the minimum Stream Deck app version;
    - what opening a `.streamDeckPlugin` does (must Stream Deck be running? does it show its own prompt? does it upgrade in place?);
    - whether and how a plugin can bundle profiles per device type.
- **Auto-tune.** It finds a good undervolt with no human help.
  - It searches voltage and clock points with the stress test (and the benchmark for speed and efficiency), finds where the card fails, and settles on a nearby point that passes with a safety margin.
  - **Never settle on the last point that passed.** Step back a measured margin (for example 15–25 mV) above the voltage that failed. On the reference card, 840 mV / 2850 MHz, 5 mV above the stress-test failure point, passed 60 minutes of stress test but hung a game's menu within 33 s at medium clocks.
  - Test the band below the clock cap, not only the cap point.
  - Only an explicit everyday apply persists, so the start screen says the result becomes the everyday profile (or the result waits for one click).
  - The search causes driver resets on purpose, so it must resume after a reboot and never count towards Safe Mode.
  - It stays inside the service's bounds.
- **PawnIO from the Updates page.** When PawnIO was left out in the installer, the modules' Install button is greyed out with no reason while the driver is missing (`blocked_by_driver`, `apps/desktop/src/components.rs`).
  - Fix: one **Install PawnIO CPU sensors** action that installs the driver and then the modules, carrying on after a restart if the driver asks for one.
  - At the least, the disabled button says "Install the PawnIO driver first".
  - Done (2026-12-12; the maintainer removed PawnIO from Updates and installed it again with this action on the reference PC, and it worked): `InstallCpuSensors` (protocol v5) and `millivolt-cli components install-cpu-sensors`. The modules row offers the action while the driver is missing. A restart the driver asks for is recorded in `state\components\cpu-sensors-pending.json`; the modules install at the service's next event-driven check once the driver runs, and the service gives up (and says so) if the driver doesn't run after a restart.
- **Trace Glacial redesign** implemented and checked on hardware across the desktop and live overlay.

### 1.2.0: Adaptive Tuning

Published as v1.2.0 on 2026-12-20. The [M13 hardening plan](docs/planning/v1.2.0-m13.md) and [archived plan](docs/planning/v1.2.0/README.md) keep the specification, milestones, concepts, hardening checks and acceptance criteria as a frozen record. Adaptive search stays development-only (see the decision log). Every live Auto-tune run still requires explicit approval.

### 1.3.0: FPS on virtual displays (in preparation)

On `feat/virtual-display-games`. Started because the maintainer played through Parsec and Millivolt didn't detect the game. Release notes: [release-notes/1.3.0.md](release-notes/1.3.0.md).

- **Done:** detection and FPS on a virtual display (checked live with one game on Parsec's display, at 60 and 120 FPS and for 2 h 35 min without a drop), quick recovery after a dropped capture (mock tests), one mV in the overlay, simple-nvidia-undervolt 1.0.11 and the CSV export's version line.
- **Before the release:** Windows Sandbox on the draft release's installer. A game on a real monitor is still detected, with FPS from PresentMon's service. The local v1.3.0 build passed a fresh install and an upgrade from v1.2.4. See hardware-records under "v1.3.0 development checks", "v1.3.0 long session at 120 FPS" and "v1.3.0 on a real monitor".

### Later

- **v1.3.1: safer files.** A patch, so that protecting saved profiles doesn't wait for the overlay work. See the [plan](docs/planning/v1.3.1.md).
- **v1.4.0: a calmer overlay.** A slimmer **Classic Compact**, steadier numbers and **Open logs folder**, with every overlay option tested. See the [plan](docs/planning/v1.4.0.md).
- **Bug report form on GitHub**, not tied to a release: Millivolt and Windows versions, graphics card, driver, what happened and the logs. It asks people to look through the logs before they attach them, because an issue is public. Link to it from the README.
- **Release pipeline** (its own pull request, no app changes): run install, upgrade and uninstall tests on GitHub for each release (Windows Sandbox stays, for Windows 11); publish build provenance attestations for the installer; pin third-party actions to a commit, because `Swatinem/rust-cache` also runs in the release job that can write to the repository.
- **Layout tests for the app**, after v1.3.1: check pages at several window sizes and 100 to 200 % scaling, because layout bugs have reached releases (v1.2.3 fixed one).
- Smaller, not scheduled: move the README's details to a separate guide, and list Millivolt on winget.
- Deferred from v1.2.0, candidates for a later release: passive validation of profiles in real games, and longer-term stability analytics. Later, not planned: community profile sharing, cloud sync and benchmark scenes beyond Cold Current II (other GPU vendors and fan control stay out of scope).
- Re-check `minisign-verify` for upstream fixes (its SLH-DSA code was new when adopted).
- **Microsoft Store edition (not decided).** It would give a free Microsoft signature. A packaged SYSTEM service works when sideloaded, but Store policy blocks the PawnIO driver and PresentMon's service, and rarely approves SYSTEM services (see hardware-notes). Before any work:
  - ask Partner Center for pre-approval of `packagedServices` and `localSystemServices`;
  - check whether an individual account can show a chosen publisher name instead of the legal name.

## Decision log

Why things are the way they are. Add a line when the maintainer decides something that isn't obvious from the code.

- **FPS on a virtual display comes from PresentMon's console program** (2026-12-22, v1.3.0). PresentMon's service follows frames to the screen and counts none there. The service runs the pinned console program for that one game only, and real displays keep PresentMon's service. In-game benchmarks refuse a virtual display until the numbers have been compared with a real monitor. The overlay shows no virtual display label; the Overlay page does.
- **Usage stands before temperature in the overlay's GPU and CPU rows** (2026-12-22, v1.3.0). The bar below shows usage and starts on the left, so a temperature there looked like the bar's value. The clock speed stays quieter than the other values on purpose. Horizontal bars have no such bar and keep temperature first.
- **The mV logo is the overlay's unit** (2026-12-22, v1.3.0). It follows the voltage, like any unit, instead of standing before "835 mV". Stock and the other states keep the logo first.
- **One driver reset puts the card back to Stock** (2026-12-21, v1.2.4). Since v1.2.0 a counted reset only paused the everyday profile, but the curve survives a driver reset, so the settings that crashed stayed on the card until a second reset turned on Safe Mode. Now the first one resets to confirmed Stock and **Tuning** says why **Undervolt** is off. Two resets still turn on Safe Mode.
- **Adaptive profiles are rebuilt, not restored with their Stock curve** (2026-12-21, v1.2.4). A new capture, also after a Windows reinstall, makes them unusable. **Rebuild** makes them again from the saved curve and asks for a new stress test. Rejected: carrying the Stock curve in exports, because the SYSTEM service would then generate curves from a file.
- **Auto-tune must run unattended** (2026-12-21, v1.2.2). An unattended run paused after Efficiency's verification because the comparison's warm-up hit the 60 s cap for comparisons: the low-power verification had cooled the card from 63 to 59 °C. It waited about two hours for **Resume**. Comparisons now use the full 120 s warm-up limit (the warm-up still ends once the temperature settles), and an incomplete measurement, Stock's included, is measured again once while the trial stays applied. Only a second incomplete measurement pauses, and the pause message names the reason. This supersedes the 60 s cap in "Faster, more accurate Auto-tune and warm-up" below. A driver reset or failed check is still a failure, never retried.

- **Stress-test passes travel with exports, tied to the card** (2026-12-20, v1.2.1). After a factory reset the maintainer's imported profiles needed a stress test each, which costs about as much time as a new Auto-tune run. Exports now carry each profile's latest full pass with a per-file salted card key (never the card's hash), and a match on import counts as a local pass. The driver no longer matters for imported settings on the same card, because Millivolt keeps using its own profiles after driver updates; another card or a file from before v1.2.1 still needs a stress test. Rejected: matching the driver too (a driver update would undo it), and trusting an older file on the user's word.
- **Switches are one blue in every theme** (2026-12-21, v1.2.1). An on switch uses `#38BDF8` (Obsidian's and Classic's blue) in all themes, because Glacial's and Graphite's pale selection blue looked washed out on a filled track. Switches slide (160 ms) only when their state changes, not when a page opens.
- **Release plans are archived, not deleted** (2026-12-18). When a release with a `docs/planning/vX.Y.Z` folder is finished, its lasting content moves into architecture.md, hardware-notes, hardware-records and this decision log, and the folder stays as a frozen record with an "Archived" note (DEVELOPMENT.md section 6). The concepts and milestone reasoning help the next plan; the note keeps a stale plan from competing with the binding documents.
- **Tuning only leaves PawnIO installed** (2026-12-18). Windows keeps a kernel driver loaded and other apps may share it, so Tuning only says so next to the setting and links to **Remove** on **Updates** instead of stopping the driver.
- **Updating PawnIO replaces it for every app** (2026-12-18). PawnIO setup refuses to install over any installed version (exit 183), so **Update**, **Repair** and **Roll back** uninstall first after a confirmation that names the effect on other apps. A newer PawnIO than the vetted one is never replaced.
- **Game compatibility** (2026-12-13). Off stops the overlay process. Tuning only also stops game identification and frame monitoring while keeping tuning and hardware readings. Keep PawnIO optional and explain driver restrictions. Retire capture exclusion, including on saved layouts.
- **Trace Glacial** (2026-12-13). Use the three goals in Tuning with the second strength (Standard) selected initially. All four strengths stay available under **Strength**. Restyle the existing overlay layouts and previews together and keep saved settings. Minimal is opt-in.
- **Desktop and overlay themes and sidebar layout** (2026-12-13). Keep the ice-blue `mV` logo in Glacial and the original cyan-to-mint logo in Graphite, Obsidian, Classic and external branding. Put the active profile in the title bar and the GPU name beside the live readings in the footer, removing the repeated GPU name from the sidebar graph card. Sidebar quick controls use switches with short operating-mode subtitles (no status dots), and navigation uses 184 px width / 40 px rows with adaptive compacting. **Settings** > **Appearance** offers **App theme** (**Glacial** default, **Graphite**, **Obsidian**, and **Classic** for the pre-Glacial 1.0 look without the Tuning wire wave) and **Overlay theme** (**Match app** by default, or Glacial, Graphite or Obsidian independently. Classic uses Obsidian when matched).
- **Undervolt off / Reset to Stock persists across reboots** (2026-12-13). `ResetToStock` (including switching **Undervolt** off in the sidebar) sets `daily.paused = true` in `state\daily.json` while keeping the saved everyday profile remembered and `auto_apply` unchanged. Sign-in stays at Stock until the user flips **Undervolt** back on or applies an everyday profile. Benchmarks and Stock stress tests apply Stock in `Session` mode and do not pause the everyday profile.
- **Stock stress tests** (2026-12-12). Offer Stock above the tuned profiles for an independent factory baseline. Preserve the everyday profile.
- **Workload choice** (2026-12-12). Cold Current runs visibly by default for new built-in benchmarks and stress tests. Offer **Run in background**. Keep Classic only for old queues and results. Distinguish all three in history. Auto-tune will always use background Cold Current.
- **Cold Current** (2026-12-12). Build the game-like workload before Auto-tune. The camera travels from Glacier Station into Induction Hall. Use original 3D geometry and materials, with no AI-generated imagery. Keep the voltage margin and offer **Improve stability** because a benchmark pass cannot guarantee stability in every game.
- **Cold Current window** (2026-12-12). The workload presents from its own window straight from GPU memory at up to 60 FPS, replacing the frame pipe into a GPUI window. Fullscreen, **Hide window** (the test carries on) and **Stop** sit in the window. Hiding keeps the presentation work, so a benchmark's load never changes mid-run. **Run in background** is chosen before the start. The window shows no graph over the scene.
- **Cold Current in every load** (2026-12-12). The scene never pauses: light frames render it at a smaller size, and game-like frames render it at full size, with the pace setting the load. Both are calibrated on the reference card to match the clocks Classic's loads reached. Light frames keep the full-size look as far as possible (effects scaled to the size, bicubic upscaling) instead of holding the last full frame.
- **Profile Switcher modes** (2026-12-12). Keep fixed keys, add read-only Current profile and let Cycle profiles show the active profile and visit selected favorites, Stock, saved profiles and compatible presets in list order.
- **Full graph** (2026-12-13). Center the reading on the key and keep the sensor name at the top. All three styles share per-key colors. Auto uses blue for GPU, purple for CPU and amber for frames.
- **Gauge title** (2026-12-13). Offer Top and Bottom for the sensor name independently of the graph layout. Bottom stays the default. Keep the dial upright and shift it down for Top. Respect native custom titles.
- **Sensor history** (2026-12-12). Offer 15, 30 and 60 seconds per key.
- **Live Sensor Readout uses the Split layout** (2026-12-12, updated 2026-12-13). Top and Bottom put the graph between the name and value. Middle puts the value in the center, over a graph that reaches up to the name, sharing Full graph's 46 px reading size and y = 21 title baseline so adjacent keys align. All sensor labels use the GPU power label size, including FPS. Values shrink only to fit, and the graph stays aligned when flipped.
- **Overlay visibility cycles are independent** (2026-12-12). Each Stream Deck key starts with all three modes. The keyboard shortcut restores the last enabled mode by default. Each can cycle through any two or all three modes.

- **The tuner is not ported.** simple-nvidia-undervolt runs as a pinned, hash-checked tool from the service in Session 0, always with `--no-persist --no-elevate`. The service is the only persistence, so upstream's own logon task can never bypass Safe Mode.
- **1.0 tunes GPU 0 only.**
- **GPUI, not Tauri.** The maintainer chose GPUI over a Tauri + React shell after comparing memory, CPU and responsiveness side by side.
- **App updates go through the installer.** A user-level self-swap was rejected because the service and Program Files are admin-owned anyway.
- **The component list is signed with post-quantum SLH-DSA keys (minisign 2).** There are two keys, a primary and an offline backup, and either one is accepted, so losing the primary never strands installed copies.
- **Update checks are event-driven, never on a timer:** after start, sign-in and wake, at most hourly. The goal is "as automatic as possible" without polling.
- **The service starts automatically, not delayed.** With delayed start, a reboot left the app waiting about 2 minutes and the service missed the sign-in event.
- **"Reset GPU to Stock" is a taskbar jump list task**, so the Start menu lists only "Millivolt".
- **The benchmark's reference-curve wait is lenient:** median usage ≤ 15 % over 10 s, and ≤ 60 °C or no longer cooling, at most 3 minutes. A stricter first version kept ordinary desktops waiting for minutes.
- **An interrupted benchmark restores the previous tuning as soon as it's found.** A killed app once left the tested profile applied until Resume.
- **The stress test stays a simple screen.** It got a game-like part and says plainly that games can find what it misses. On the reference card, unstable profiles failed within seconds of heavy load, but one that passed 60 minutes still hung a game at medium clocks, which a wider sweep of the same shader didn't reproduce. Auto-tune handles margins its own way.
- **A failed stress test never puts the failed settings back.** The card is left at stock instead, and the Tuning page offers **Turn off everyday profile**.
- **Releases.**
  - 1.0.0 is the benchmark milestone; Stream Deck and Auto-tune ship in 1.1.0.
  - The earlier milestones are source-only pre-releases (0.n.0) that never become "latest".
  - Releases are not code-signed.
- **Versions are written with a `v`** (2026-12-12): release titles, CHANGELOG headings, release notes, the installer file name and Millivolt's version in the app and CLI read `v1.1.0`. The published releases v0.1.0–v1.0.1 were renamed the same day. Windows version properties and the uninstall entry's `DisplayVersion` stay numeric, as Windows expects. Other software keeps its own style (PresentMon 2.6.1).
- **No code signing for now** (2026-12-12). A publicly trusted certificate either costs money or shows the maintainer's legal name as publisher, and the maintainer wants neither. The README's **Code signing** section says so and explains how to check a download.
- **Repository rules:** the `main` ruleset blocks deletion and force-pushes and requires pull requests, with no review needed. Dependabot alerts and security updates are on, and GitHub Actions are updated monthly. Actions may open pull requests, because the release and upstream-watch workflows need to.
- **1.0.0 shows the Stream Deck plugin as "SOON"** instead of shipping it.
- **Removing PawnIO runs the vetted setup, not the registered uninstaller.** The service runs only hash-checked binaries from protected storage. PawnIO's `uninstall.exe` is byte-identical to the setup of the installed version, so the service runs its own verified copy with `-uninstall -silent`; without a vetted setup of that version it sends the user to Windows Settings.
- **Every optional component can be removed, PresentMon included** (2026-12-12). The confirmation names what stops working; simple-nvidia-undervolt is never removable.
- **One switch for automatic checks and installs.** **Install vetted updates automatically** keeps its name; when it is off, nothing contacts GitHub until the user chooses **Check for updates** (privacy). The switch's description says so.
- **Overlay shortcuts stay `Ctrl+Shift+O` and `Ctrl+Shift+P`** (2026-12-12). `F9`/`F10` were tried for 1.0.1 and dropped: `RegisterHotKey` takes a key from every app, and games use bare function keys (`F9` is often quick-load).
- **A driver reload re-applies only the everyday profile** (2026-12-12), and only when the read-back shows stock and auto-apply is on. A profile applied until reboot is not applied again; the app shows the card at stock.
- **Upgrades don't bring a removed PresentMon back** (2026-12-12): the installer preselects PresentMon on a fresh install, and on an upgrade only while it is still installed.
- **Auto-tune page** (2026-12-12). Use the revised A start screen with three illustrated steps, then B for progress and results. Plot the stored Stock curve and mark the requested target separately. Show stages instead of estimating a completion percentage for a variable search.
- **Auto-tune searches voltage and frequency together.** Stock is the baseline. Look for higher measured performance at lower power when the card allows it. Recommend **Balanced** first. The result waits for one click (**Make it my everyday profile**). After a reboot mid-search it waits for **Resume** and never continues by itself, because a reboot mid-search usually means a hard hang.
- **Auto-tune keepalive** (2026-12-18, after the M12 driver-reset tests). Auto-tune keeps using background Cold Current and runs `millivolt-bench.exe --keepalive` beside it, a tiny offscreen picture drawn about 60 times a second, and holds a Windows system-required power request so the PC stays awake while the displays may sleep. On the reference card a failed trial's driver recovery stayed light whenever another process was busy on the card (a drawing window, or the offscreen helper with the monitors asleep), and escalated to a full card reset, which sometimes stalled until a Windows restart, when nothing else was drawing. A visible Cold Current window and a display-required request were tried first and dropped: they need the monitors on.
- **No Adaptive search switch at release** (2026-12-18). Auto-tune is a one-click start, so v1.2.0 ships one search. Live runs B2 to B5 decide which: if Adaptive search matches or beats the default search on result quality and duration, it becomes the only search (with **Start fresh**, as planned); otherwise the switch is hidden, v1.2.0 ships the default search and Adaptive search stays development-only. The default-search baseline is the two supervised runs of 2026-12-18 (48:40 and 48:32). Outcome the same day: Adaptive search took about 24 minutes but stopped at 935 mV for Efficiency and 965 mV for Balanced and found no Performance result, because its curve shape limits accept no cap below 915 mV at Stock's clock, so v1.2.0 ships the default search.
- **A component list check never holds up a test** (2026-12-19, after run C). A test refused for 2 s because the service was checking for a newer component list ("A component update is running"), and the same check during a trial's end would have paused Auto-tune. Only installs, rollbacks and removals block benchmarks, stress tests and Auto-tune now.
- **Memory tries the card's limit first** (2026-12-19, the maintainer asked for the remaining speedups if accuracy holds). After the Stock-memory baseline the default search tests the verified memory limit directly and keeps it for a real bandwidth gain without an FPS loss; otherwise it steps up from +1000 MHz below the limit as before. On the reference card it saves two trials (about 2 minutes). Skipping the comparison warm-up after verification was dropped: between a verification and its comparison the card cooled from about 64 to 46-50 °C, and the benchmark heated it to 68-71 °C, so a shorter warm-up would measure a cooler card than Stock and overstate the gains.
- **A stalled frame is a failure** (2026-12-18, after the B6 runs). A Cold Current frame that doesn't finish within its 5-second frame timeout counts as instability in Auto-tune and benchmarks, even without a driver reset the service sees. Before, such a trial was incomplete and paused the search until **Resume**, as in the first B6; a 5-second freeze would ruin a game anyway. Retrying the trial was not chosen. The stress test already failed on it.
- **Faster default search, M12.1** (2026-12-18, the maintainer asked to finish Astra's M12.1 plan). Screening uses a 45-second mix with the same 25-second scored sustained part; the clock search stops above Stock's power plus the 2 % noise; a verification away from every observed failure passes after three full minutes once the last two sustained readings agree within 1 °C and 15 MHz. This supersedes "full 60 s screening cycles and 5-minute verification" below; Efficiency, Improve stability and Adaptive search keep five minutes. Not adopted: a coarse-to-fine clock search (each failed probe is a driver recovery, and Balanced loses its intermediate rung) and a history starting voltage for the default search (Balanced quality fell in the simulation), so there is no **Start fresh**. The B6 rerun took 40 min 5 s on the reference card with the same results, not the 30 aimed for; the comparisons (about 6 minutes) and Stock (about 4) are untouched until run A.
- **Performance keeps the power noise allowance** (2026-12-18, after the supervised M12 runs). Performance may read up to 2 % above Stock's power, the measurement noise; results show such a change as **Same power as Stock**. A strict at-or-below-Stock rule was tried and dropped: it rejected points over 0.1 W differences, cost about 1.5 % FPS on the third live run's data and lengthened searches. An uncapped Performance goal was not chosen.
- **Equal Auto-tune results** (2026-12-18, from the agreed v1.2.0 interface plan). The three results get equal prominence and none is marked as recommended or styled as the primary action, superseding "Recommend **Balanced** first" below. Results show as cards by default with a table alternative.
- **Auto-tune goals** (2026-12-12, after the first live run). **Efficiency** is the lowest power at Stock speed, **Performance** the most speed within Stock's power, and **Balanced** the most speed at no more than halfway between their powers. One run verifies all three, each with its own stress test and comparisons. Lowering power matters, and each option covers a different trade-off. The earlier rate (1 % FPS worth 4 % power) put Balanced at the power limit.
- **Auto-tune verification length** (2026-12-13). Five minutes per goal, with temperature and clock logged per minute. In the second live run the card was already warm from screening and every minute read the same; failures so far came within seconds, and 60 minutes found nothing more.
- **Auto-tune result choice** (2026-12-13). The start screen lets the user choose any of the three results, all three by default, and shows an estimated length, so a long run isn't a surprise. Efficiency alone skips the clock and memory search.
- **Saving results and profile files** (2026-12-13). Auto-tune results offer **Save profile** (to Custom profiles without using a favorite slot), **Favorite** (save and star) and **Make it my everyday profile**, plus a settings-only diff against any existing everyday profile. Saved Auto-tune profiles show an **Auto-tune** badge in **Custom profiles** on the Tuning page. **Export** and **Import** write custom profiles and favorites to a user-chosen file for backups (any cloud folder); Millivolt never uploads it, and an import never replaces a saved profile. Custom profiles has its own section on the Tuning page (not under Advanced), and the Auto-tune page offers Import and Export too, because that is where users look after a long search.
- **Faster, more accurate Auto-tune and warm-up** (2026-12-13, after the third live run). Benchmark warm-up settles at ≤ 2 °C over 30 s (30–120 s; 60 s cap on already-warm Auto-tune comparisons) so air-cooled fan hysteresis stops hitting the old 240 s cap. Auto-tune keeps full 60 s screening cycles and 5-minute verification, uses coarse-to-fine voltage (−50 / −25 mV) and memory (+1000 / +500 MHz, bandwidth-only Stock baseline) sweeps, runs a second confirmation benchmark only when the first is borderline, keeps an unmeasured lower margin anchor, and ranks Efficiency by lowest safe voltage at Stock clock.
- **Auto-tune memory gain** (2026-12-13). A memory step counts when bandwidth rises more than 1 %. The reading varies by about 0.1 %, and the 3 % FPS allowance stopped the second live run at +2500 MHz.
- **Auto-tune memory needs a memory-bound load** (2026-12-12). Cold Current's frame rate stayed flat from +500 to +3000 MHz, so memory trials measure a bandwidth load and keep an offset only for a real gain.
- **The first public Stream Deck plugin version is `1.0.0.0`** (2026-12-12). The plugin has its own version sequence.
- **The Stream Deck plugin's ID is `io.github.gimbuhh.millivolt`** (2026-12-12). It is permanent: Stream Deck matches upgrades and key settings by it.
- **The MK.2 starter profile is optional** (2026-12-12, updated 2026-12-13). Only the combined package sets `AutoInstall` and `DontAutoSwitchWhenInstalled`. Offer standalone import after installation. The six GPU and CPU load, temp and power keys use Gauge, the FPS key uses Full graph, and the Middle profile key follows Favorite 1 or Stock when empty.
- **AI agents are commit authors** (2026-12-12), so they show in GitHub's Contributors list. `Co-authored-by` lines alone don't count there: 20 Claude co-authored commits on `main` left Contributors showing only the maintainer. GitHub only; the maintainer's GitLab work keeps its own identity.
- **This file was trimmed on 2026-12-11 and is now part of the repository.** Architecture and verified facts live only in docs/; the milestone-by-milestone history stays with the maintainer.
