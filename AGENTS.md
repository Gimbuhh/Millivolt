# Millivolt — Instructions for AI Agents

Every AI coding agent working in this repository (Claude Code, Codex, Antigravity, Cursor and others) reads this file in full before planning or changing code. Claude Code loads it through `CLAUDE.md`.

This file holds only what agents need beyond the project docs: how to work, the roadmap and the decisions behind the design. Everything else has one home, listed below. Don't copy it here.

## Where things are written down

| Document | What it holds | How agents use it |
| :--- | :--- | :--- |
| [docs/architecture.md](docs/architecture.md) | Design rules, processes and trust boundaries, tuning, Safe Mode, updates, overlay, benchmark and stress test | **Binding.** Follow it. Propose a change in the plan, never deviate silently. |
| [docs/hardware-notes.md](docs/hardware-notes.md) | What was verified about upstream tools, Windows and NVIDIA hardware, with evidence | Code depends only on behaviour listed there as verified. |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Building, quality gates, local service testing, manifest and signing keys, releasing | Follow its procedures. |
| [README.md](README.md) | What users are told, including the code signing policy and privacy statement | Keep it true when behaviour changes. |
| [CHANGELOG.md](CHANGELOG.md), [release-notes/](release-notes/) | Published release text | Written per release (see Releases below). |

When a design rule, a design point or a verified fact changes, update the matching document **in the same change**.

## Rules for agents

1. **The design rules in docs/architecture.md are non-negotiable.** These include no injection or hooks, least privilege, typed trust boundaries, never faking sensor data, and honest wording. If a task seems to need breaking one, stop and ask.
2. **Never guess upstream behaviour.** CLI flags, output formats, curve schemas, installer switches, register offsets and SDK semantics must be verified before code depends on them:
   - in the upstream source (shallow clones in the gitignored `_reference/` folder; see below);
   - in official documentation;
   - or on hardware.

   Record the result with its evidence in `docs/hardware-notes.md`. Anything not listed there as verified is a hypothesis. If reality differs from the design, stop and present options instead of inventing a workaround.
3. **Stay in scope.** Work on the release the maintainer names (see Roadmap). Don't start later items unasked.
4. **Quality gates** before reporting work as done:
   - `cargo fmt --all --check`;
   - `cargo clippy --workspace --all-targets -- -D warnings`;
   - `cargo test --workspace` (mocks only: no GPU, driver or service needed).

   For the Stream Deck plugin, also run `tsc --noEmit`, `eslint`, the plugin tests and `streamdeck pack`. Hardware tests are `#[ignore]` and run by the maintainer by hand. Report results honestly, including anything skipped or failing.
5. **Rebuild the installer** (`installer/build-installer.ps1`) after every change to shipped code, and report its path and SHA-256.
6. **Hardware safety.** Never deliberately cause a driver reset without the maintainer's go-ahead. That includes applying a profile expected to fail and running a stress test meant to fail. When you finish, leave the card at stock or at the profile it had before.
7. **Secrets.** Never handle the manifest signing keys or their passphrases. The maintainer signs with `tools/publish-manifest.ps1`, and the key never reaches CI. Never commit secrets, keys or personal data.
8. **Git.**
   - Commit, push or open pull requests only when asked.
   - `main` takes changes only through pull requests (repository ruleset). Work on a branch.
   - Never force-push or rewrite published history.
9. **Prefer event-driven code.** React to OS events, change notifications or user actions instead of adding timers or polling loops.
10. **Wording for users.** Short, plain, present tense. Name settings and buttons exactly as the UI shows them.

## Scope

- **Supported:** Windows 11 (primary) and Windows 10 22H2, x64, with a desktop NVIDIA graphics card supported by simple-nvidia-undervolt.
- **Best effort:** laptops with switchable graphics. The NVIDIA card may not drive the display, which affects the overlay and present-mode reporting.
- **Out of scope:** AMD or Intel GPU tuning, fan curves, Linux, ARM64.
- **Reference machine:** RTX 5070 Ti and Ryzen 7 9800X3D.
- **Visual language:**
  - Logo: a geometric `mV` ligature.
  - Palette: obsidian base `#101318`, cyan `#38BDF8`, mint `#34D399` (efficiency), amber `#F59E0B` (benchmark), coral `#F87171` (Safe Mode, errors). The overlay never uses pure `#FFFFFF` text (HDR/OLED).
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

## Roadmap

**Published:**
- 0.1.0–0.5.0: source-only pre-releases for the first five milestones (core plumbing, telemetry, overlay, desktop app, updater and installer).
- 1.0.0 (2026-12-11): the first public release, adding the benchmark, the stress test and the track record. It is not code-signed.

### 1.0.1: first signed release

Status: application to SignPath Foundation submitted 2026-12-11, waiting for the reply. Items other than signing are built on branch `release/1.0.1` (2026-12-12; pushed to GitHub as a backup, no pull request until SignPath approves), with draft notes in `release-notes/1.0.1.md`. The live PawnIO removal check passed (see hardware-notes). Left: SignPath.

- **Signing.** SignPath Foundation signs only projects already released in the form to be signed, which is why 1.0.0 shipped unsigned.
  - Connect `release.yml` to SignPath once approved. Each signing request is approved by hand, and the publisher shows as "SignPath Foundation".
  - The README's "Code signing policy" lists who commits, reviews and approves; keep it current.
- **Version resources.** Every shipped `.exe` needs a product name and version (SignPath requires them). Done: `crates/build-support` writes them for all five binaries (none had them before, `millivolt.exe` included; only the NSIS installer did).
- **An off switch for update checks.** SignPath requires one for data sent to systems the user didn't choose. Done: with **Install vetted updates automatically** off, `hw-service` makes no automatic manifest checks, only the ones the user starts; the README's Privacy section says so.
- **Updates badge and centred labels.** Done: buttons, pills, chips, keycaps, segmented controls and the Updates badge use `centered_label` (`apps/desktop/src/widgets.rs`). Its box fills the control with a line height that puts the cap height's middle at the box's middle (`cap_centered_line_height` in `theme.rs`, from the font's metrics), and centres the text by alignment, because GPUI rounds a text box's width up to a whole pixel. GPUI snaps box edges and glyph baselines to whole pixels, so moving a label by a fraction of a pixel doesn't work. Measured within 0.5 px at 100 %; the badge also at 125/150 % before the final change.
- **Remove components.** Done for the PawnIO driver and modules and for PresentMon, through `hw-service` (typed `ComponentId`, no paths), from the Updates page and `millivolt-cli components remove`. The driver is removed with the service's own vetted copy of the setup of the installed version (see the decision log). Never offer Remove for simple-nvidia-undervolt.
  - Verified live 2026-12-12: `-uninstall -silent` exits 0 without a restart, and leaves the driver package and a stopped service entry behind, as PawnIO's own uninstaller does.
- **Version labels.** Done: four-part Windows versions are compared and shown normalised (`display_version` in `crates/shared/src/components.rs`).
- **Driver reload detection** (added 2026-12-12). Done: the service registers for NVIDIA display-adapter arrivals (`crates/win32/src/display_reload.rs`), reads the curve back and applies the everyday profile again only if the curve is gone and auto-apply is on; a **Try until reboot** profile is not applied again, and the state becomes Stock. Verified live (see hardware-notes); a real driver update is untested.

### 1.1.0: Stream Deck and Auto-tune

Status: work on branch `release/1.1.0` (from `release/1.0.1`, 2026-12-12). The Stream Deck "verify first" checks are recorded in hardware-notes (Stream Deck 8.0, MK.2). The four actions, API v2, desktop controls and installer packaging are implemented and mock-tested. The approved eight-key MK.2 starter layout is optional at install and available for later import. The maintainer verified both installation paths, later import, reconnection, unavailable sensors and the inline selectors. The maintainer confirmed profile cycling and switching feedback. Stream Deck is complete. Sensor history has automated coverage only. Auto-tune remains open.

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
  - Done (2026-12-12, mock-tested; not run live): `InstallCpuSensors` (protocol v5) and `millivolt-cli components install-cpu-sensors`. The modules row offers the action while the driver is missing. A restart the driver asks for is recorded in `state\components\cpu-sensors-pending.json`; the modules install at the service's next event-driven check once the driver runs, and the service gives up (and says so) if the driver doesn't run after a restart.
- **Under consideration (not decided):** a UI redesign of the desktop app.

### Later

- Record the workload and driver version in benchmark results.
- Re-check `minisign-verify` for upstream fixes (its SLH-DSA code was new when adopted).

## Decision log

Why things are the way they are. Add a line when the maintainer decides something that isn't obvious from the code.

- **Profile Switcher modes** (2026-12-12). Keep fixed keys, add read-only Current profile and let Cycle profiles show the active profile and visit selected favorites, Stock, saved profiles and compatible presets in list order.
- **Sensor history** (2026-12-12). Offer 15, 30 and 60 seconds per key.
- **Live Sensor Readout uses the Split layout** (2026-12-12). Top and Bottom put the graph between the name and value. Middle puts the value in the center and the graph below it. All sensor labels use the GPU power label size, including FPS. Values shrink only to fit, and the graph stays aligned when flipped.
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
  - 1.0.0 shipped unsigned because SignPath requires a released project; 1.0.1 is the first signed release.
- **Code signing comes from SignPath Foundation** (free for open-source projects). Azure Artifact Signing isn't open to individuals in the EU.
- **Repository rules:** the `main` ruleset blocks deletion and force-pushes and requires pull requests, with no review needed. Dependabot alerts and security updates are on, and GitHub Actions are updated monthly. Actions may open pull requests, because the release and upstream-watch workflows need to.
- **1.0.0 shows the Stream Deck plugin as "SOON"** instead of shipping it.
- **Removing PawnIO runs the vetted setup, not the registered uninstaller.** The service runs only hash-checked binaries from protected storage. PawnIO's `uninstall.exe` is byte-identical to the setup of the installed version, so the service runs its own verified copy with `-uninstall -silent`; without a vetted setup of that version it sends the user to Windows Settings.
- **Every optional component can be removed, PresentMon included** (2026-12-12). The confirmation names what stops working; simple-nvidia-undervolt is never removable.
- **One switch for automatic checks and installs.** **Install vetted updates automatically** keeps its name; when it is off, nothing contacts GitHub until the user chooses **Check for updates** (code signing policy). The switch's description says so.
- **Overlay shortcuts stay `Ctrl+Shift+O` and `Ctrl+Shift+P`** (2026-12-12). `F9`/`F10` were tried for 1.0.1 and dropped: `RegisterHotKey` takes a key from every app, and games use bare function keys (`F9` is often quick-load).
- **A driver reload re-applies only the everyday profile** (2026-12-12), and only when the read-back shows stock and auto-apply is on. A profile applied until reboot is not applied again; the app shows the card at stock.
- **Upgrades don't bring a removed PresentMon back** (2026-12-12): the installer preselects PresentMon on a fresh install, and on an upgrade only while it is still installed.
- **Auto-tune has one goal** (2026-12-12): stock clocks at the lowest voltage that passes, plus a memory overclock found the same way. There is no choice of goals. The result waits for one click (**Make it my everyday profile**). After a reboot mid-search it waits for **Resume** and never continues by itself, because a reboot mid-search usually means a hard hang. The final stress test is 10 minutes during development; its shipped length is decided before release.
- **The first public Stream Deck plugin version is `1.0.0.0`** (2026-12-12). The plugin has its own version sequence.
- **The Stream Deck plugin's ID is `io.github.gimbuhh.millivolt`** (2026-12-12). It is permanent: Stream Deck matches upgrades and key settings by it.
- **The MK.2 starter profile is optional** (2026-12-12). Only the combined package sets `AutoInstall` and `DontAutoSwitchWhenInstalled`. Offer standalone import after installation. The seven readings use Bottom and the Middle profile key follows Favorite 1 or Stock when empty.
- **This file was trimmed on 2026-12-11 and is now part of the repository.** Architecture and verified facts live only in docs/; the milestone-by-milestone history stays with the maintainer.
