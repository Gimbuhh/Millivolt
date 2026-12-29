<p align="center">
  <img src="apps/desktop/icons/src/app-icon.svg" alt="Millivolt logo" width="112">
</p>

<h1 align="center">Millivolt</h1>

<p align="center">
  Undervolt your NVIDIA GPU, compare FPS and power, and monitor games on Windows.
</p>

<p align="center">
  <a href="https://github.com/Gimbuhh/Millivolt/releases/latest">Download</a> ·
  <a href="#anti-cheat">Anti-cheat</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="https://github.com/Gimbuhh/Millivolt/issues/new?template=bug-report.yml">Report a bug</a>
</p>


Millivolt helps your NVIDIA graphics card run cooler and draw less power while keeping (or improving) your frame rate.

- **Undervolt safely:** Pick a preset, let [Auto-tune](#auto-tune) find settings for your card, or create a custom profile. Safe Mode catches repeated crashes automatically.
- **Measure real gains:** Compare FPS, 1% lows, power and temperature against **Stock** in your own games or in **Cold Current**, Millivolt’s built-in workload.
- **Stay out of your game’s way:** A separate click-through overlay with no DLL injection, graphics hooks or game memory reads.
- **Control from Stream Deck:** Switch profiles, toggle the overlay and watch live GPU, CPU and FPS stats on your keys or dials.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/tuning-light.webp">
  <img src="docs/images/tuning.webp" alt="The Tuning page with an everyday profile in use, the Efficiency, Balanced and Performance presets on the left and three custom profiles on the right">
</picture>

*The **Tuning** page. Millivolt has **Dark** and **Light** modes and three accent colors.*

> This guide covers **v1.5.4**. [Check the changelog](CHANGELOG.md) for what’s in your installed version. App pictures use demo mode (**Demo data**), and the overlay and Stream Deck pictures use sample readings.

---

## Getting started

Install Millivolt, start with a gentle preset and use **Try until reboot**. Run a stress test before choosing **Use every day**. You can always return to **Stock**. See [Troubleshooting](#troubleshooting) if the app cannot reach the service or show frame data.

### Requirements

- **OS:** Windows 11, or Windows 10 22H2 (64-bit)
- **GPU:** A desktop NVIDIA graphics card supported by [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt)
- **Laptops:** Switchable graphics are best effort

The preset catalog covers GTX 10, GTX 16 and RTX 20 through RTX 50 families. Hardware testing uses an RTX 5070 Ti. Check the memory type when choosing a family.

### Install

1. Download `Millivolt-Setup-v<version>.exe` from the [latest release](https://github.com/Gimbuhh/Millivolt/releases/latest).
2. Run the installer. Millivolt isn't code-signed, so Windows shows **Unknown publisher** (see [Code signing](#code-signing)).
   - **Choose Components** shows the fixed install folder (`Program Files\Millivolt`) and download sizes. Setup skips PresentMon and the PawnIO driver when their versions match. If you already have the driver and need the CPU sensor modules, install them under **Updates**.
   - Keep **Intel PresentMon** selected for FPS and frame times.
   - Select **PawnIO** for CPU temperature and power, or add it later under **Updates** → **Install PawnIO CPU sensors**.
3. Open **Millivolt** from the Start menu. Closing the window hides Millivolt to the system tray while it keeps running in the background.

### Your first undervolt

1. Open **Tuning** and choose a goal:
   - **Efficiency** trades a little speed for lower power.
   - **Balanced** aims for similar FPS with less power.
   - **Performance** favors higher FPS.
   - **Strength** starts at **Standard**; expand it if you want milder or stronger presets.
2. Click **Try until reboot** and play a game you know well. Use **Benchmark** to compare FPS, 1% lows, power and temperature against **Stock**.
3. When you’re happy with a profile, click **Use every day**. Millivolt normally reapplies it at sign-in and after a driver reload. If the graphics driver resets during everyday use, Millivolt goes back to Stock and keeps the profile saved until you turn **Undervolt** on again. **Track record** shows gaming time and crashes.

> **Quick reset to Stock:** Click **Reset to Stock** (or switch **Undervolt** off in the title bar) to pause your everyday profile across restarts. Turn **Undervolt** back on to restore it. You can also reset from the tray, the taskbar jump list, Stream Deck, PowerShell (`& "$env:ProgramFiles\Millivolt\millivolt-cli.exe" reset`) or an **Emergency reset to Stock** shortcut you assign under **Settings** → **Controls** (it works in games, in Safe Mode and with **Tuning only** on). **Settings** → **Safety** shows what is **Active now** and what happens at the **Next boot**. If your everyday profile crashes repeatedly, **Safe Mode** pauses automatic tuning and explains why until you review it.
>
> **Driver updates:** When the NVIDIA driver version changes, Millivolt says so on **Tuning** and suggests a stress test, because profiles and results were checked on the earlier driver.

---

## Around the window

- **Favorites:** Click the active profile in the title bar. Selecting a favorite makes it your everyday profile. To change the list, choose **+ Add favorite** (or **Edit favorites** when full), star or unstar profiles, then choose **Done**. Editing the list applies nothing.
- **Undervolt:** The switch in the title bar turns your everyday profile off and on.
- **Overlay:** The switch in the title bar beside **Undervolt** hides and restores the overlay.
- **Last minute:** Select **GPU** or **Power** in the footer for a graph with the minimum and maximum. Select it again or press **Esc** to close it.
- **Appearance:** Choose **Dark** or **Light** under **Settings** → **General** → **Appearance**, and **Glorp** (green), **Blorp** (blue) or **Plorp** (purple) under **Accent**. Themes from earlier versions open in **Dark** with **Glorp**. The overlay stays dark in both modes.

---

## Adaptive curves

You can still use saved adaptive profiles. Each fits only the Stock curve it was made from. If you need a new reference, return to Stock and choose **Tuning** > **Advanced** > **Stock reference** > **Capture** while the card is idle and cool. After a new capture, choose **Rebuild** on the profile and run a stress test again.

For a new profile, use **Auto-tune** or choose **New profile** on **Tuning** to enter a voltage cap, clock and memory settings.

The optional `--adaptive` flag on `millivolt-cli apply` uses the stored Stock curve. It requires both `--mv` and `--mhz` at supported values. Memory adjustments use `--mem-offset` in MHz. This command applies settings immediately. The default lasts until reboot. Use only settings you intend to test. A matching read-back does not guarantee stability.

Adaptive profiles keep low clocks at Stock and gradually increase the offset toward the target. A changed reference requires a new selection. Existing presets and custom profiles keep their original behavior.

## Auto-tune

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/auto-tune-light.webp">
  <img src="docs/images/auto-tune.webp" alt="Past runs on the Auto-tune page with an Efficiency result: 820 mV, 1.1% more FPS and 25.4% less GPU power than Stock">
</picture>

*A finished run under **Past runs**. The results are from an RTX 5070 Ti; the live readings in the footer are simulated. **Balanced** and **Performance** follow below: this run measured 3.6% more FPS at 13.8% less power, and 7.1% more FPS at the same power.*

Auto-tune searches your card for a stable undervolt automatically and verifies each result against **Stock**, so you don't have to guess voltage and clock values by hand.

> [!WARNING]
> **Save your work and close games before starting.** Auto-tune deliberately pushes your card to find its limit. Fans get loud, and the card may whine or buzz under load. Both are normal. Your displays can turn off, but Millivolt keeps the PC awake until the search ends. The screen may go black during a driver reset, and a freeze may require a restart. If interrupted, reopen Millivolt and choose **Resume** when you’re ready.

1. Open **Auto-tune** and pick one, two or all three results:

   | Result | What Auto-tune looks for |
   | :--- | :--- |
   | **Efficiency** | The lowest tested voltage that keeps up with Stock and saves the most power |
   | **Balanced** | Higher FPS while keeping solid power savings |
   | **Performance** | The highest FPS within Stock’s power budget |

2. Click **Start Auto-tune** → **Begin testing**. The time estimate adjusts to your selection. On my RTX 5070 Ti, all three goals took **43 minutes** (the start screen estimates about 45 minutes, and actual time varies by card).
3. Review the results before anything is applied:
   - **Save profile** saves a result under **Tuning** → **Custom profiles**.
   - **Favorite** also adds it to **Favorites** and to Stream Deck shortcuts.
   - **Make it my everyday profile** applies it now and at sign-in.
   - **Improve stability** lets you choose a symptom and review a temporary copy before testing. If the problem also happens at Stock, check the driver and run a separate Stock stress test first.

Completed searches are saved under **Past runs**, with the Millivolt version that ran them. Open one to see its comparisons and voltage curve again, save or favorite a result, or **Export** its profiles. Finished results can be shown as cards or a table, and Auto-tune remembers your choice.

### Custom profiles, export and backup

- **Custom profiles** on **Tuning** shows up to three cards at once. Scroll within the section for more. **Improve stability** opens from a profile, a failed stress test or Auto-tune.
- **History** in the profile editor lists earlier revisions. **Restore as copy** adds one as a new profile, which stays inactive until you apply it.
- **Export** and **Import** on **Tuning** or **Auto-tune** move profiles and favorites between installs. To save just one, choose **Edit** (the pencil) on the profile, then **Export**. **Delete** is there too. Imported profiles show faded with a **New** badge until you choose **Confirm import**. Existing profiles stay unchanged.
- **Back up** under **Settings** → **General** also includes profile revisions, Auto-tune results, light or dark mode, accent, overlay layouts, keyboard shortcuts and ignored games. It leaves out sign-in settings, Safe Mode, **Tuning only**, local verification and the Stream Deck apply mode.
- **Restore** shows what changes first. It never applies GPU settings, replaces a saved profile or changes automatic tuning, Safe Mode, verification or your **Emergency reset to Stock** shortcut. A v1.4.0 backup restored in v1.3.1 skips the saved overlay layouts. A backup with a fixed **Voltage color** needs v1.5.0 or later.
- **Imported settings need a full stress-test pass** on this graphics card before everyday use, with any driver. An export includes each profile's latest full pass, so importing it on the same card (after reinstalling Windows, for example) needs no new test. Adaptive profiles usually need **Capture** and **Rebuild** first, then a stress test. **Past runs** lists imported measurements separately.

After you leave Safe Mode, automatic tuning stays paused until you apply a profile again.

<details>
<summary>How Auto-tune tests your card</summary>

Cold Current measures **Stock** in the background first. Auto-tune then tests voltage and clock speed together, leaving a safety margin above settings that fail. For **Balanced** and **Performance**, it also tests memory bandwidth when it can verify your card’s memory limit. Every result passes a stress test and a benchmark comparison, with a second confirmation run for borderline results. The stress test lasts five minutes, or three at Stock memory when the card's readings have settled and nothing near the result failed. You can save a verified result while the search is paused. Imported results stay separate from local **Past runs** and cannot count as local verification.

</details>

---

## Benchmark and stress test

- **Benchmark:** Compare profiles in your own game or with **Cold Current**, Millivolt’s built-in graphics workload.
  - The Cold Current window previews at up to 60 FPS (**Workload FPS** shows the test’s real speed). Press **F11** for fullscreen and **Esc** to leave it.
  - Closing the window keeps the test running. Use **Show window** to bring it back or **Stop** to cancel.
  - **Cold Current II** reports FPS for general rendering, shader, memory, geometry and mixed loads. Older results keep their original workload name. The window shows workload FPS even when the display presents fewer frames.
  - Press **H** to cycle Cinematic, Compact and Detailed. **Hide HUD** clears the readings. Move the pointer to bring the controls back after three seconds of inactivity. **F11** toggles fullscreen and **Esc** returns to the window. Millivolt remembers the layout, HUD visibility and window placement.
  - Set **Runs per profile** to 2 or more for a built-in FPS comparison against Stock. **Within 1%** means the estimated range fits inside that margin. **Inconclusive** means the test could not establish a difference or a close match. History compares Stock only with compatible tests. Millivolt stores a hash of the GPU identifier and the driver version locally for this check.
  - Select **Run in background** before starting to skip window rendering. Only compare runs that used the same display setting. Older queues and results keep the **Classic** workload.
- **Stress test:** Test **Stock** or any profile for **10**, **30** or **60 minutes** under changing loads. It stops immediately on a driver reset, crash or calculation error. A pass catches obvious instability quickly, though games can still uncover edge cases.

While a benchmark, stress test or Auto-tune search runs, its page graphs GPU temperature and power from the start, up to the last 10 minutes.

*Fun fact: the **Cold Current** 3D scene used for the built-in benchmark and stress test was built in Blender by GPT-6.3 Astra.*

---

## In-game overlay

Use borderless or windowed mode. The overlay cannot appear over an exclusive fullscreen game.

![Classic Compact and the slim bar shown together over Glacier Station in Cold Current](docs/images/overlay.webp)

*Two layouts shown together for comparison. Choose one at a time on the **Overlay** page. Here Classic Compact has **Usage bars** on and **Opacity** at 70%.*

- **Layouts:** Pick **Classic Compact**, a small see-through card with GPU, CPU and frame readings, a slim **Top Bar** to keep the screen clear, or **+ Minimal** for just FPS, frame time and a graph.
- **Spacing:** Classic Compact narrows as you turn off readings. The GPU and CPU rows share columns. Top Bar keeps the other readings in place when a number changes width.
- **Preset cycle:** Use **×** to remove a layout from the cycle. Keep at least one. Removing the active layout selects the first one left. Use **+ Classic Compact**, **+ Top Bar** or **+ Minimal** to bring a built-in layout back with its default settings.
- **Make it yours:** On the **Overlay** page, choose the readings, their order, the size and the position. **Opacity** defaults to 50% for all presets and fades only the background. **Voltage color** follows your accent or stays on the one you pick, and **Usage bars** adds a bar under the GPU and CPU rows.
- **Games in a window:** With **In games**, the overlay sits inside the game’s window and moves with it. With **Always on**, or with a screen beside the game chosen under **Display**, it stays in the corner of that screen.
- **Steady numbers:** The 1% low covers the last 10 seconds and CPU usage the last 2, so they don’t jump with every frame. The graph shows each stutter as it happens.
- **Shortcuts:** Press **Ctrl+Shift+O** to hide or restore the overlay, and **Ctrl+Shift+P** to cycle presets. Change them under **Settings** → **Controls**. Function keys also work on their own, but games don’t receive that key while Millivolt is running. **F12** needs **Ctrl** or **Alt**, because Windows reserves it.
- **Playing remotely:** The overlay also shows FPS for a game that fills a virtual display, such as Parsec’s. It is the FPS your PC renders, not what the stream shows. In-game benchmarks need a real monitor.

---

## Stream Deck

![Millivolt keys for a Balanced profile, overlay visibility, GPU temperature, CPU load, FPS and capture](docs/images/keys.webp)

*Actual plugin artwork with sample readings. The three sensor keys show Graph, Gauge and Full graph.*

Requires **Stream Deck 7.1 or later** (**Get Stream Deck** opens Elgato’s download page). Keep Millivolt running in the tray. Keys show **Millivolt Offline** when disconnected and reconnect automatically.

**Setup:** Open **Updates** or **Settings**, choose **Plugin only** or **Plugin + profile** (Stream Deck MK.2), then click **Install** in Stream Deck. Pairing is automatic. If you already have the plugin installed, click **Import profile** to add the MK.2 starter layout (six GPU/CPU gauges, a Full graph FPS key and a **Favorite 1 or Stock** key), or **Update in Stream Deck** to upgrade an older version.

| Action | What it does |
| :--- | :--- |
| **Profile Switcher** | Apply a favorite, saved profile, preset or **Stock**, cycle through chosen profiles, or show the active profile |
| **Live Sensor Readout** | Show live GPU, CPU or FPS stats as a **Graph**, **Full graph** or **Gauge** (press a key or turn a Stream Deck + dial to switch sensors) |
| **Overlay Toggle & Preset Cycler** | Cycle overlay visibility (**Off**, **In games**, **Always on**) or switch overlay presets |
| **Benchmark Capture Trigger** | Start or stop an in-game benchmark capture |

<details>
<summary>Stream Deck action options and settings</summary>

#### Profile Switcher
- **Fixed profile** applies a favorite, saved profile, preset or **Stock**. New keys default to **Favorite 1 or Stock** (applies Favorite 1 if set, or resets to Stock if empty). An explicitly selected empty favorite shows a star and does nothing.
- **Current profile** shows the active profile (pressing does nothing).
- **Cycle profiles** shows the active profile and steps through any combination of favorites, **Stock**, saved profiles and compatible presets chosen under **Include** (at least two distinct available choices). Empty favorites, unavailable profiles and duplicates are skipped. Click **Refresh** after editing profiles in Millivolt. A spinner shows while switching and a checkmark confirms the change.
- Live modes show **Unknown** if Millivolt cannot confirm the active profile; update the desktop app and plugin together.
- Under **Settings → When a key applies a profile**, choose **Every day** (updates your sign-in profile; choosing Stock pauses it) or **Until reboot** (temporary changes; cycling through Stock keeps your sign-in profile).
- Select profiles and sensors directly in the scrollable lists; changing a selection only configures the key until you press it. Under **Profile name**, choose **Top**, **Middle** or **Bottom**. A visible custom title replaces the automatic label (enable title visibility in Stream Deck’s **T** menu if hidden).

#### Live Sensor Readout
- Each key remembers its own **Style** and **Color**. **Auto** uses blue for GPU readings, purple for CPU readings and amber for frame statistics.
- **Graph** places the reading at **Top**, **Middle** or **Bottom** (**Key value**). **Full graph** fills the key with a soft graph behind a centered reading and top sensor name. **Gauge** draws an upright dial with **Gauge title** above or below.
- Both graphs show **30 seconds** by default (**History** also offers **15** and **60 seconds**). Set custom **Bottom** and **Top** limits to keep multiple keys on the same scale. Only the drawing clips at the limits; the number always shows the real reading. Missing readings show **n/a**.

#### Overlay and capture
- **Cycle visibility** steps through any two or all three of **Off**, **In games** and **Always on** (**Visibility modes**). Each key keeps its own cycle.
- **Ctrl+Shift+O** hides and restores the last enabled mode by default; to cycle modes with the shortcut instead, open **Settings** → **Controls** → **Keyboard shortcuts** → **Overlay visibility** → **Cycle modes**.
- Use **Cycle presets** on a separate key to switch overlay layouts, and **Benchmark Capture Trigger** to start or stop an in-game capture.

</details>

---

## Anti-cheat

> [!TIP]
> **Playing a game with anti-cheat?** Turn on **Tuning only** mode (on **Overlay**, under **Settings** → **Games & sensors**, or from the tray menu). It disables the overlay, game detection, frame monitoring and in-game capture while keeping your GPU undervolt and hardware sensors active, making it the safest option when playing anti-cheat games.

Millivolt is built to stay out of games’ way: the overlay is a separate click-through window that **never injects code into games, hooks graphics APIs or reads game memory**. In normal mode, it detects running games and reads frame times through Intel PresentMon using Windows’ built-in event tracing (ETW).

Because game and tournament rules vary (even in some single-player modes), you can control how much runs:

- **Tuning only (safest option):** Stops the overlay process, game detection, frame monitoring and in-game capture while keeping GPU tuning, hardware sensors and built-in tests working. Finish any active test first. Affected Stream Deck keys (FPS/frame readings, overlay controls and capture) show **Tuning only** while paused; shortcuts and Stream Deck keys can’t re-enable the overlay until you turn **Tuning only** off, which restores your previous overlay mode.
- **Overlay → Off:** Stops the overlay process completely while leaving game detection and frame readings running. Visible overlays can appear in recordings, even with older layouts that previously tried to hide them.
- **Tray → Quit:** Closes the desktop app and monitoring completely (your applied undervolt stays active). Neither **Tuning only** nor **Quit** stops shared services or unloads drivers. If you don’t want PresentMon or PawnIO installed at all, you can skip them during setup or remove them anytime on **Updates**.
- **PawnIO is optional:** [FACEIT's driver guidance](https://support.faceit.com/hc-us/articles/360014237259--Forbidden-driver-error-message-and-blocked-drivers) recommends updating PawnIO if a conflict is reported. Skip it during setup or remove it on **Updates** if you don't need CPU temperature and power. **Update** on **Updates** also replaces an older PawnIO that another app installed, after asking, and a restart finishes it. **Settings** → **Games & sensors** notes that PawnIO stays installed when **Tuning only** is on.

Read [docs/anti-cheat.md](docs/anti-cheat.md) for publisher guidance, technical findings and remaining checks. No review can guarantee every game will accept every configuration.

---

## Code signing

Millivolt isn't code-signed. When you run the installer, Windows shows **Unknown publisher**, and SmartScreen may show **Windows protected your PC** (choose **More info**, then **Run anyway**). If **Smart App Control** is turned on (**Windows Security** → **App & browser control**), it may block unsigned installers without an override.

- **Verify your download:** Compare the release page’s SHA-256 hash with `Get-FileHash Millivolt-Setup-v<version>.exe` in PowerShell.
- **Public builds:** Every release is built from tagged source by the [release workflow](.github/workflows/release.yml) on GitHub Actions.
- **Build attestation:** Releases after v1.3.0 come with a signed public record that this repository’s release workflow built that exact file. To check it, sign in to the [GitHub CLI](https://cli.github.com) and run `gh attestation verify Millivolt-Setup-v<version>.exe --repo Gimbuhh/Millivolt`. v1.3.0 and older have no attestation, so the command fails for them: compare the SHA-256 hash instead. An attestation isn't a code signature, and Windows still shows **Unknown publisher**.
- **Verified updates:** Millivolt only installs updates whose SHA-256 matches its signed list of vetted components. PawnIO (namazso) and Intel PresentMon (Intel) are also checked against their publishers’ own signatures. `simple-nvidia-undervolt` is unsigned upstream; Millivolt runs only the exact SHA-256-verified copy named in the signed list.

---

## Privacy

Millivolt collects **no personal data, usage statistics or crash reports**, and sends nothing about you or your PC anywhere. Its only internet connection is to GitHub for updates:

- While **Install vetted updates automatically** (**Updates** page, on by default) is enabled, the service checks Millivolt’s [GitHub releases](https://github.com/Gimbuhh/Millivolt/releases) for a newer signed component list after startup, sign-in and wake, and the app checks on launch and when opening **Updates** (at most once per hour). With it off, Millivolt checks only when you click **Check for updates**.
- Downloads of vetted components (`simple-nvidia-undervolt`, PawnIO, Intel PresentMon and Millivolt’s installer) come from GitHub and carry only standard request metadata (IP address and Millivolt version), subject to [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
- Turning off **Install vetted updates automatically** stops both automatic checks and automatic installs.
- Settings, profiles and test results stay local on your PC. **Export** and **Back up** write your profiles, favorites, GPU name and (for a backup) app preferences only to the file you pick. For profiles that passed a stress test, the file also holds a check value made from your card's identifier and a random value new to each file: only the same card can match it, and two files can't be linked to each other. Millivolt reads the NVIDIA driver version locally to notice driver updates; it never leaves your PC. The local Stream Deck API accepts connections only from your PC.
- Logs stay on your PC in `%LOCALAPPDATA%\Millivolt\logs` and `C:\ProgramData\Millivolt\logs`, at most 14 daily files per program. They record what Millivolt does, such as applied profiles, updates and errors, and which programs connect to its service. They leave out your Windows user name. To see them, choose **Open logs folder** under **Settings** → **General** → **Help**. **Report a bug** next to it opens a form on GitHub in your browser; Millivolt fills in and sends nothing.
- PawnIO and Intel PresentMon are separate programs installed with your consent; their own terms apply.

---

## Uninstall

Uninstalling resets your GPU to **Stock**. On **Uninstall options**, everything starts unchecked so nothing shared is removed by surprise:

- Remove **Intel PresentMon**, the **PawnIO** driver, settings and profiles, logs, or saved test results (benchmarks, stress tests and Auto-tune) individually or with **Select all**. Leave PresentMon or PawnIO unchecked if other apps use them.
- To remove the Stream Deck plugin, open **Stream Deck → Preferences → Plugins**, right-click **Millivolt** and choose **Uninstall**. Your Stream Deck profiles stay untouched.

---

## Troubleshooting

| Problem | What to check |
| --- | --- |
| The app cannot reach the service | Check the Millivolt service in Windows Services. Use **Open logs folder** in **Settings** for details. |
| No FPS or overlay | Turn off **Tuning only**, check PresentMon and use a borderless or windowed game. In-game benchmark capture requires a physical display. |
| The display goes black after applying a profile | Once the desktop responds, choose **Reset to Stock**. Leave automatic tuning paused while you review the failure. |
| A settings file was recovered | Review the restored profile before turning **Undervolt** back on. |
| The app does not open at sign-in | Enable registration in Millivolt, then check **Startup apps** in Windows Settings. |

In PowerShell, run `& "$env:ProgramFiles\Millivolt\millivolt-cli.exe" --help` for commands. With `auto-apply set`, omitted settings keep their current values. For example, `auto-apply set --on-resume false` disables resume without changing the sign-in delay.

## Under the hood

<details>
<summary>Processes, third-party components and update verification</summary>

Millivolt splits its work into four small programs so only one runs with administrator rights:

- **`millivolt.exe`:** Desktop window and tray icon (normal user). Reads sensors and frame times and launches the overlay and benchmark.
- **`millivolt-overlay.exe`:** Click-through overlay window (normal user). Draws only what the app sends it.
- **`millivolt-bench.exe`:** Built-in graphics workload for benchmarks, stress tests and Auto-tune (normal user). Runs in its own Cold Current window by default, or headless in background / Auto-tune mode. During Auto-tune a second copy (`--keepalive`) draws a tiny offscreen picture, which keeps the graphics driver's recovery from a failed trial light.
- **`MillivoltHwService`:** Windows service (the only elevated part). Applies and resets undervolts, restores your everyday profile at sign-in, runs Safe Mode crash protection, reads CPU sensors and installs vetted updates. For a game on a virtual display, it also runs PresentMon’s own console program to count that game’s frames. It accepts only a fixed set of validated requests.

| Component | Used for | How it gets installed |
| :--- | :--- | :--- |
| [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) | Applies, reads back and resets the GPU voltage/clock curve | Bundled with Millivolt; SHA-256 verified against the signed list before every run |
| [Intel PresentMon](https://github.com/GameTechDev/PresentMon) | FPS and frame times via Windows’ built-in event tracing (ETW), with no game injection | Selected by default on fresh install; removable on **Updates** (disables FPS/frame times and game benchmarks) |
| [PawnIO](https://github.com/namazso/PawnIO.Setup) & [modules](https://github.com/namazso/PawnIO.Modules) | CPU temperature and package power on AMD Ryzen (Zen 1–5) and Intel CPUs via signed kernel modules | Optional during install or via **Updates** → **Install PawnIO CPU sensors**; removable on **Updates** (CPU usage and clock still come from Windows) |
| NVIDIA Management Library (NVML) | GPU temperature, usage, clocks, power, fan speed and VRAM | Included with the NVIDIA driver |

Millivolt verifies every download against its signed component list (SHA-256, plus publisher signatures for PawnIO and PresentMon) and keeps the previous version for rollback. While **Install vetted updates automatically** is on, `simple-nvidia-undervolt` and PawnIO modules update automatically; the PawnIO driver, PresentMon and Millivolt itself wait for you on **Updates**.

See [docs/architecture.md](docs/architecture.md) and [DEVELOPMENT.md](DEVELOPMENT.md) for full details.

</details>

---

## License

Released under the [MIT License](LICENSE). Third-party notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). To report a security issue, see [SECURITY.md](SECURITY.md).
