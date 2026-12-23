# Decisions

Why Millivolt is the way it is. Check the matching section before you change behaviour, so that a settled question isn't reopened by accident. How things work today is in [architecture.md](architecture.md), which wins when the two differ.

- Add an entry when the maintainer decides something that isn't obvious from the code. Put it at the top of its section, with the date.
- Don't rewrite or remove an old entry. When a later decision changes it, add a status line under it that names the new one.
- Entries without a date are from 2026-12-13 or earlier.

- [Tuning, safety and the service](#tuning-safety-and-the-service)
- [Auto-tune](#auto-tune)
- [Benchmark, stress test and Cold Current](#benchmark-stress-test-and-cold-current)
- [Profiles and exports](#profiles-and-exports)
- [Overlay and games](#overlay-and-games)
- [App and appearance](#app-and-appearance)
- [Stream Deck](#stream-deck)
- [Components and updates](#components-and-updates)
- [Releases and the repository](#releases-and-the-repository)

## Tuning, safety and the service

- **One driver reset puts the card back to Stock** (2026-12-21, v1.2.4). Since v1.2.0 a counted reset only paused the everyday profile, but the curve survives a driver reset, so the settings that crashed stayed on the card until a second reset turned on Safe Mode. Now the first one resets to confirmed Stock and **Tuning** says why **Undervolt** is off. Two resets still turn on Safe Mode.
- **Adaptive profiles are rebuilt, not restored with their Stock curve** (2026-12-21, v1.2.4). A new capture, also after a Windows reinstall, makes them unusable. **Rebuild** makes them again from the saved curve and asks for a new stress test. Rejected: carrying the Stock curve in exports, because the SYSTEM service would then generate curves from a file.
- **Undervolt off / Reset to Stock persists across reboots** (2026-12-13). `ResetToStock` (including switching **Undervolt** off in the sidebar) sets `daily.paused = true` in `state\daily.json` while keeping the saved everyday profile remembered and `auto_apply` unchanged. Sign-in stays at Stock until the user flips **Undervolt** back on or applies an everyday profile. Benchmarks and Stock stress tests apply Stock in `Session` mode and do not pause the everyday profile.
- **A driver reload re-applies only the everyday profile** (2026-12-12), and only when the read-back shows stock and auto-apply is on. A profile applied until reboot is not applied again; the app shows the card at stock.
- **The tuner is not ported.** simple-nvidia-undervolt runs as a pinned, hash-checked tool from the service in Session 0, always with `--no-persist --no-elevate`. The service is the only persistence, so upstream's own logon task can never bypass Safe Mode.
- **1.0 tunes GPU 0 only.**
  - *Still true:* one GPU is supported.
- **The service starts automatically, not delayed.** With delayed start, a reboot left the app waiting about 2 minutes and the service missed the sign-in event.
- **"Reset GPU to Stock" is a taskbar jump list task**, so the Start menu lists only "Millivolt".

## Auto-tune

- **Auto-tune must run unattended** (2026-12-21, v1.2.2). An unattended run paused after Efficiency's verification because the comparison's warm-up hit the 60 s cap for comparisons: the low-power verification had cooled the card from 63 to 59 °C. It waited about two hours for **Resume**. Comparisons now use the full 120 s warm-up limit (the warm-up still ends once the temperature settles), and an incomplete measurement, Stock's included, is measured again once while the trial stays applied. Only a second incomplete measurement pauses, and the pause message names the reason. This supersedes the 60 s cap in **Faster, more accurate Auto-tune and warm-up**. A driver reset or failed check is still a failure, never retried.
- **Memory tries the card's limit first** (2026-12-19, the maintainer asked for the remaining speedups if accuracy holds). After the Stock-memory baseline the default search tests the verified memory limit directly and keeps it for a real bandwidth gain without an FPS loss; otherwise it steps up from +1000 MHz below the limit as before. On the reference card it saves two trials (about 2 minutes). Skipping the comparison warm-up after verification was dropped: between a verification and its comparison the card cooled from about 64 to 46-50 °C, and the benchmark heated it to 68-71 °C, so a shorter warm-up would measure a cooler card than Stock and overstate the gains.
  - *Extended in v1.2.0:* a passing limit above +1000 MHz is compared with an offset 1000 MHz lower, and the smaller one wins within 1 % bandwidth.
- **Auto-tune keepalive** (2026-12-18, after the M12 driver-reset tests). Auto-tune keeps using background Cold Current and runs `millivolt-bench.exe --keepalive` beside it, a tiny offscreen picture drawn about 60 times a second, and holds a Windows system-required power request so the PC stays awake while the displays may sleep. On the reference card a failed trial's driver recovery stayed light whenever another process was busy on the card (a drawing window, or the offscreen helper with the monitors asleep), and escalated to a full card reset, which sometimes stalled until a Windows restart, when nothing else was drawing. A visible Cold Current window and a display-required request were tried first and dropped: they need the monitors on.
- **No Adaptive search switch at release** (2026-12-18). Auto-tune is a one-click start, so v1.2.0 ships one search. Live runs B2 to B5 decide which: if Adaptive search matches or beats the default search on result quality and duration, it becomes the only search (with **Start fresh**, as planned); otherwise the switch is hidden, v1.2.0 ships the default search and Adaptive search stays development-only. The default-search baseline is the two supervised runs of 2026-12-18 (48:40 and 48:32). Outcome the same day: Adaptive search took about 24 minutes but stopped at 935 mV for Efficiency and 965 mV for Balanced and found no Performance result, because its curve shape limits accept no cap below 915 mV at Stock's clock, so v1.2.0 ships the default search.
- **A stalled frame is a failure** (2026-12-18, after the B6 runs). A Cold Current frame that doesn't finish within its 5-second frame timeout counts as instability in Auto-tune and benchmarks, even without a driver reset the service sees. Before, such a trial was incomplete and paused the search until **Resume**, as in the first B6; a 5-second freeze would ruin a game anyway. Retrying the trial was not chosen. The stress test already failed on it.
- **Faster default search, M12.1** (2026-12-18, the maintainer asked to finish Astra's M12.1 plan). Screening uses a 45-second mix with the same 25-second scored sustained part; the clock search stops above Stock's power plus the 2 % noise; a verification away from every observed failure passes after three full minutes once the last two sustained readings agree within 1 °C and 15 MHz. This supersedes "full 60 s screening cycles and 5-minute verification" in **Faster, more accurate Auto-tune and warm-up**; Efficiency, Improve stability and Adaptive search keep five minutes. Not adopted: a coarse-to-fine clock search (each failed probe is a driver recovery, and Balanced loses its intermediate rung) and a history starting voltage for the default search (Balanced quality fell in the simulation), so there is no **Start fresh**. The B6 rerun took 40 min 5 s on the reference card with the same results, not the 30 aimed for; the comparisons (about 6 minutes) and Stock (about 4) are untouched until run A.
  - *Partly replaced:* since v1.2.0's M13 hardening, every positive memory offset is also verified for five full minutes.
- **Performance keeps the power noise allowance** (2026-12-18, after the supervised M12 runs). Performance may read up to 2 % above Stock's power, the measurement noise; results show such a change as **Same power as Stock**. A strict at-or-below-Stock rule was tried and dropped: it rejected points over 0.1 W differences, cost about 1.5 % FPS on the third live run's data and lengthened searches. An uncapped Performance goal was not chosen.
- **Equal Auto-tune results** (2026-12-18, from the agreed v1.2.0 interface plan). The three results get equal prominence and none is marked as recommended or styled as the primary action, superseding "Recommend **Balanced** first" in **Auto-tune searches voltage and frequency together**. Results show as cards by default with a table alternative.
- **Auto-tune verification length** (2026-12-13). Five minutes per goal, with temperature and clock logged per minute. In the second live run the card was already warm from screening and every minute read the same; failures so far came within seconds, and 60 minutes found nothing more.
  - *Partly replaced:* by **Faster default search, M12.1**. A check at Stock memory and away from every failure can pass after three settled minutes. Efficiency and every positive memory offset still get five.
- **Auto-tune result choice** (2026-12-13). The start screen lets the user choose any of the three results, all three by default, and shows an estimated length, so a long run isn't a surprise. Efficiency alone skips the clock and memory search.
- **Faster, more accurate Auto-tune and warm-up** (2026-12-13, after the third live run). Benchmark warm-up settles at ≤ 2 °C over 30 s (30–120 s; 60 s cap on already-warm Auto-tune comparisons) so air-cooled fan hysteresis stops hitting the old 240 s cap. Auto-tune keeps full 60 s screening cycles and 5-minute verification, uses coarse-to-fine voltage (−50 / −25 mV) and memory (+1000 / +500 MHz, bandwidth-only Stock baseline) sweeps, runs a second confirmation benchmark only when the first is borderline, keeps an unmeasured lower margin anchor, and ranks Efficiency by lowest safe voltage at Stock clock.
  - *Partly replaced:* the 60 s warm-up cap by **Auto-tune must run unattended**; the 60 s screening and the fixed five minutes by **Faster default search, M12.1**; the order of the memory steps by **Memory tries the card's limit first**. The current rule for a settled warm-up is under "Thermal equalization" in architecture.md.
- **Auto-tune memory gain** (2026-12-13). A memory step counts when bandwidth rises more than 1 %. The reading varies by about 0.1 %, and the 3 % FPS allowance stopped the second live run at +2500 MHz.
- **Auto-tune goals** (2026-12-12, after the first live run). **Efficiency** is the lowest power at Stock speed, **Performance** the most speed within Stock's power, and **Balanced** the most speed at no more than halfway between their powers. One run verifies all three, each with its own stress test and comparisons. Lowering power matters, and each option covers a different trade-off. The earlier rate (1 % FPS worth 4 % power) put Balanced at the power limit.
  - *Refined:* Performance may read up to 2 % above Stock's power (**Performance keeps the power noise allowance**), and the user chooses which goals to run (**Auto-tune result choice**).
- **Auto-tune memory needs a memory-bound load** (2026-12-12). Cold Current's frame rate stayed flat from +500 to +3000 MHz, so memory trials measure a bandwidth load and keep an offset only for a real gain.
- **Auto-tune page** (2026-12-12). Use the revised A start screen with three illustrated steps, then B for progress and results. Plot the stored Stock curve and mark the requested target separately. Show stages instead of estimating a completion percentage for a variable search.
- **Auto-tune searches voltage and frequency together.** Stock is the baseline. Look for higher measured performance at lower power when the card allows it. Recommend **Balanced** first. The result waits for one click (**Make it my everyday profile**). After a reboot mid-search it waits for **Resume** and never continues by itself, because a reboot mid-search usually means a hard hang.
  - *Partly replaced:* "Recommend **Balanced** first" by **Equal Auto-tune results**. The rest still holds.
- **Requirements for Auto-tune** (v1.1.0 plan, moved from the roadmap). It finds a good undervolt with no human help.
  - It searches voltage and clock points with the stress test (and the benchmark for speed and efficiency), finds where the card fails, and settles on a nearby point that passes with a safety margin.
  - **Never settle on the last point that passed.** Step back a measured margin (for example 15–25 mV) above the voltage that failed. On the reference card, 840 mV / 2850 MHz, 5 mV above the stress-test failure point, passed 60 minutes of stress test but hung a game's menu within 33 s at medium clocks. The default search uses at least 20 mV.
  - Test the band below the clock cap, not only the cap point.
  - Only an explicit everyday apply persists, so the result waits for one click.
  - The search causes driver resets on purpose, so it must resume after a reboot and never count towards Safe Mode.
  - It stays inside the service's bounds.

## Benchmark, stress test and Cold Current

- **A component list check never holds up a test** (2026-12-19, after run C). A test refused for 2 s because the service was checking for a newer component list ("A component update is running"), and the same check during a trial's end would have paused Auto-tune. Only installs, rollbacks and removals block benchmarks, stress tests and Auto-tune now.
- **Stock stress tests** (2026-12-12). Offer Stock above the tuned profiles for an independent factory baseline. Preserve the everyday profile.
- **Workload choice** (2026-12-12). Cold Current runs visibly by default for new built-in benchmarks and stress tests. Offer **Run in background**. Keep Classic only for old queues and results. Distinguish all three in history. Auto-tune will always use background Cold Current.
- **Cold Current** (2026-12-12). Build the game-like workload before Auto-tune. The camera travels from Glacier Station into Induction Hall. Use original 3D geometry and materials, with no AI-generated imagery. Keep the voltage margin and offer **Improve stability** because a benchmark pass cannot guarantee stability in every game.
- **Cold Current window** (2026-12-12). The workload presents from its own window straight from GPU memory at up to 60 FPS, replacing the frame pipe into a GPUI window. Fullscreen, **Hide window** (the test carries on) and **Stop** sit in the window. Hiding keeps the presentation work, so a benchmark's load never changes mid-run. **Run in background** is chosen before the start. The window shows no graph over the scene.
- **Cold Current in every load** (2026-12-12). The scene never pauses: light frames render it at a smaller size, and game-like frames render it at full size, with the pace setting the load. Both are calibrated on the reference card to match the clocks Classic's loads reached. Light frames keep the full-size look as far as possible (effects scaled to the size, bicubic upscaling) instead of holding the last full frame.
- **The benchmark's reference-curve wait is lenient:** median usage ≤ 15 % over 10 s, and ≤ 60 °C or no longer cooling, at most 3 minutes. A stricter first version kept ordinary desktops waiting for minutes.
- **An interrupted benchmark restores the previous tuning as soon as it's found.** A killed app once left the tested profile applied until Resume.
- **The stress test stays a simple screen.** It got a game-like part and says plainly that games can find what it misses. On the reference card, unstable profiles failed within seconds of heavy load, but one that passed 60 minutes still hung a game at medium clocks, which a wider sweep of the same shader didn't reproduce. Auto-tune handles margins its own way.
- **A failed stress test never puts the failed settings back.** The card is left at stock instead, and the Tuning page offers **Turn off everyday profile**.

## Profiles and exports

- **Stress-test passes travel with exports, tied to the card** (2026-12-20, v1.2.1). After a factory reset the maintainer's imported profiles needed a stress test each, which costs about as much time as a new Auto-tune run. Exports now carry each profile's latest full pass with a per-file salted card key (never the card's hash), and a match on import counts as a local pass. The driver no longer matters for imported settings on the same card, because Millivolt keeps using its own profiles after driver updates; another card or a file from before v1.2.1 still needs a stress test. Rejected: matching the driver too (a driver update would undo it), and trusting an older file on the user's word.
- **Saving results and profile files** (2026-12-13). Auto-tune results offer **Save profile** (to Custom profiles without using a favorite slot), **Favorite** (save and star) and **Make it my everyday profile**, plus a settings-only diff against any existing everyday profile. Saved Auto-tune profiles show an **Auto-tune** badge in **Custom profiles** on the Tuning page. **Export** and **Import** write custom profiles and favorites to a user-chosen file for backups (any cloud folder); Millivolt never uploads it, and an import never replaces a saved profile. Custom profiles has its own section on the Tuning page (not under Advanced), and the Auto-tune page offers Import and Export too, because that is where users look after a long search.

## Overlay and games

- **FPS on a virtual display comes from PresentMon's console program** (2026-12-22, v1.3.0). PresentMon's service follows frames to the screen and counts none there. The service runs the pinned console program for that one game only, and real displays keep PresentMon's service. In-game benchmarks refuse a virtual display until the numbers have been compared with a real monitor. The overlay shows no virtual display label; the Overlay page does.
- **Usage stands before temperature in the overlay's GPU and CPU rows** (2026-12-22, v1.3.0). The bar below shows usage and starts on the left, so a temperature there looked like the bar's value. The clock speed stays quieter than the other values on purpose. Horizontal bars have no such bar and keep temperature first.
- **The mV logo is the overlay's unit** (2026-12-22, v1.3.0). It follows the voltage, like any unit, instead of standing before "835 mV". Stock and the other states keep the logo first.
- **Game compatibility** (2026-12-13). Off stops the overlay process. Tuning only also stops game identification and frame monitoring while keeping tuning and hardware readings. Keep PawnIO optional and explain driver restrictions. Retire capture exclusion, including on saved layouts.
- **Overlay visibility cycles are independent** (2026-12-12). Each Stream Deck key starts with all three modes. The keyboard shortcut restores the last enabled mode by default. Each can cycle through any two or all three modes.
- **Overlay shortcuts stay `Ctrl+Shift+O` and `Ctrl+Shift+P`** (2026-12-12). `F9`/`F10` were tried for 1.0.1 and dropped: `RegisterHotKey` takes a key from every app, and games use bare function keys (`F9` is often quick-load).

## App and appearance

- **Switches are one blue in every theme** (2026-12-21, v1.2.1). An on switch uses `#38BDF8` (Obsidian's and Classic's blue) in all themes, because Glacial's and Graphite's pale selection blue looked washed out on a filled track. Switches slide (160 ms) only when their state changes, not when a page opens.
- **Trace Glacial** (2026-12-13). Use the three goals in Tuning with the second strength (Standard) selected initially. All four strengths stay available under **Strength**. Restyle the existing overlay layouts and previews together and keep saved settings. Minimal is opt-in.
- **Desktop and overlay themes and sidebar layout** (2026-12-13). Keep the ice-blue `mV` logo in Glacial and the original cyan-to-mint logo in Graphite, Obsidian, Classic and external branding. Put the active profile in the title bar and the GPU name beside the live readings in the footer, removing the repeated GPU name from the sidebar graph card. Sidebar quick controls use switches with short operating-mode subtitles (no status dots), and navigation uses 184 px width / 40 px rows with adaptive compacting. **Settings** > **Appearance** offers **App theme** (**Glacial** default, **Graphite**, **Obsidian**, and **Classic** for the pre-Glacial 1.0 look without the Tuning wire wave) and **Overlay theme** (**Match app** by default, or Glacial, Graphite or Obsidian independently. Classic uses Obsidian when matched).
  - *Moved:* since v1.2.0, **Appearance** is under **Settings** > **General**.
- **GPUI, not Tauri.** The maintainer chose GPUI over a Tauri + React shell after comparing memory, CPU and responsiveness side by side.

## Stream Deck

- **Full graph** (2026-12-13). Center the reading on the key and keep the sensor name at the top. All three styles share per-key colors. Auto uses blue for GPU, purple for CPU and amber for frames.
- **Gauge title** (2026-12-13). Offer Top and Bottom for the sensor name independently of the graph layout. Bottom stays the default. Keep the dial upright and shift it down for Top. Respect native custom titles.
- **Live Sensor Readout uses the Split layout** (2026-12-12, updated 2026-12-13). Top and Bottom put the graph between the name and value. Middle puts the value in the center, over a graph that reaches up to the name, sharing Full graph's 46 px reading size and y = 21 title baseline so adjacent keys align. All sensor labels use the GPU power label size, including FPS. Values shrink only to fit, and the graph stays aligned when flipped.
- **Sensor history** (2026-12-12). Offer 15, 30 and 60 seconds per key.
- **Profile Switcher modes** (2026-12-12). Keep fixed keys, add read-only Current profile and let Cycle profiles show the active profile and visit selected favorites, Stock, saved profiles and compatible presets in list order.
- **The first public Stream Deck plugin version is `1.0.0.0`** (2026-12-12). The plugin has its own version sequence.
- **The Stream Deck plugin's ID is `io.github.gimbuhh.millivolt`** (2026-12-12). It is permanent: Stream Deck matches upgrades and key settings by it.
- **The MK.2 starter profile is optional** (2026-12-12, updated 2026-12-13). Only the combined package sets `AutoInstall` and `DontAutoSwitchWhenInstalled`. Offer standalone import after installation. The six GPU and CPU load, temp and power keys use Gauge, the FPS key uses Full graph, and the Middle profile key follows Favorite 1 or Stock when empty.
- **Requirements for the plugin** (v1.1.0 plan, moved from the roadmap). `@elgato/streamdeck` with TypeScript, packed with `@elgato/cli`.
  - Actions: Profile Switcher, Overlay Toggle & Preset Cycler, Live Sensor Readout (key plus Stream Deck+ dial), Benchmark Capture Trigger.
  - **Effortless setup is a requirement.** Updates and Settings offer **Plugin only** and **Plugin + profile** on first install, then **Import profile**. Pairing is automatic. Without Stream Deck installed, the button says so and links to Elgato's download page.
- **1.0.0 shows the Stream Deck plugin as "SOON"** instead of shipping it.
  - *Done:* the plugin shipped in v1.1.0.

## Components and updates

- **Tuning only leaves PawnIO installed** (2026-12-18). Windows keeps a kernel driver loaded and other apps may share it, so Tuning only says so next to the setting and links to **Remove** on **Updates** instead of stopping the driver.
- **Updating PawnIO replaces it for every app** (2026-12-18). PawnIO setup refuses to install over any installed version (exit 183), so **Update**, **Repair** and **Roll back** uninstall first after a confirmation that names the effect on other apps. A newer PawnIO than the vetted one is never replaced.
- **Removing PawnIO runs the vetted setup, not the registered uninstaller.** The service runs only hash-checked binaries from protected storage. PawnIO's `uninstall.exe` is byte-identical to the setup of the installed version, so the service runs its own verified copy with `-uninstall -silent`; without a vetted setup of that version it sends the user to Windows Settings.
- **Every optional component can be removed, PresentMon included** (2026-12-12). The confirmation names what stops working; simple-nvidia-undervolt is never removable.
- **Upgrades don't bring a removed PresentMon back** (2026-12-12): the installer preselects PresentMon on a fresh install, and on an upgrade only while it is still installed.
- **One switch for automatic checks and installs.** **Install vetted updates automatically** keeps its name; when it is off, nothing contacts GitHub until the user chooses **Check for updates** (privacy). The switch's description says so.
- **Update checks are event-driven, never on a timer:** after start, sign-in and wake, at most hourly. The goal is "as automatic as possible" without polling.
- **App updates go through the installer.** A user-level self-swap was rejected because the service and Program Files are admin-owned anyway.
- **The component list is signed with post-quantum SLH-DSA keys (minisign 2).** There are two keys, a primary and an offline backup, and either one is accepted, so losing the primary never strands installed copies.

## Releases and the repository

- **Releases.**
  - 1.0.0 is the benchmark milestone; Stream Deck and Auto-tune ship in 1.1.0.
  - The earlier milestones are source-only pre-releases (0.n.0) that never become "latest".
  - Releases are not code-signed.
- **Versions are written with a `v`** (2026-12-12): release titles, CHANGELOG headings, release notes, the installer file name and Millivolt's version in the app and CLI read `v1.1.0`. The published releases v0.1.0–v1.0.1 were renamed the same day. Windows version properties and the uninstall entry's `DisplayVersion` stay numeric, as Windows expects. Other software keeps its own style (PresentMon 2.6.1).
- **No code signing for now** (2026-12-12). A publicly trusted certificate either costs money or shows the maintainer's legal name as publisher, and the maintainer wants neither. The README's **Code signing** section says so and explains how to check a download.
- **Microsoft Store edition (not decided).** It would give a free Microsoft signature. A packaged SYSTEM service works when sideloaded, but Store policy blocks the PawnIO driver and PresentMon's service, and rarely approves SYSTEM services (see hardware-notes). Before any work:
  - ask Partner Center for pre-approval of `packagedServices` and `localSystemServices`;
  - check whether an individual account can show a chosen publisher name instead of the legal name.
- **Release plans are archived, not deleted** (2026-12-18). When a release with a `docs/planning/vX.Y.Z` folder is finished, its lasting content moves into architecture.md, hardware-notes, hardware-records and this decision log, and the folder stays as a frozen record with an "Archived" note (DEVELOPMENT.md section 6). The concepts and milestone reasoning help the next plan; the note keeps a stale plan from competing with the binding documents.
- **AI agents are commit authors** (2026-12-12), so they show in GitHub's Contributors list. `Co-authored-by` lines alone don't count there: 20 Claude co-authored commits on `main` left Contributors showing only the maintainer. GitHub only; the maintainer's GitLab work keeps its own identity.
- **Repository rules:** the `main` ruleset blocks deletion and force-pushes and requires pull requests, with no review needed. Dependabot alerts and security updates are on, and GitHub Actions are updated monthly. Actions may open pull requests, because the release and upstream-watch workflows need to.
- **Decisions live in this file** (2026-12-23). They were the largest part of `AGENTS.md`, which every agent loads in full in every session. `AGENTS.md` keeps the few that matter most.
- **`AGENTS.md` was trimmed on 2026-12-11 and became part of the repository.** Architecture and verified facts live only in docs/; the milestone-by-milestone history stays with the maintainer.
