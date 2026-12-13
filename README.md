<p align="center">
  <img src="apps/desktop/icons/src/app-icon.svg" alt="Millivolt logo" width="112">
</p>

<h1 align="center">Millivolt</h1>

<p align="center">
  One-click undervolting and an injection-free overlay for NVIDIA graphics cards on Windows.
</p>

<p align="center">
  <a href="https://github.com/Gimbuhh/Millivolt/releases/latest">Download</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="DEVELOPMENT.md">Build from source</a>
</p>

---

Millivolt is a modern alternative to MSI Afterburner + RTSS. It lowers your graphics card's voltage so it runs cooler, quieter and with less power, shows an in-game overlay without touching the game, and helps you check that an undervolt holds up.

## Features

- **One-click undervolting**: choose **Balanced**, **Efficiency** or **Performance**. Expand **Strength** to switch from **Standard** to **Gentle**, **Strong** or **Max**. The GPU power and FPS columns show goals until you have a matching Cold Current comparison with Stock. Profiles cover GTX 10 through RTX 50 series cards, and you can make your own. **Export** and **Import** under **Custom profiles** on the **Tuning** page, and on the **Auto-tune** page, save your profiles and favorites to a file you can back up anywhere, such as a cloud drive folder.
- **Try first, then every day**: **Try until reboot** lasts until Windows restarts. Confirm **Use every day** to apply the profile again at every sign-in and after a graphics driver restart.
- **Back to stock from anywhere**: the main window, the tray menu, the taskbar jump list (works even while Millivolt is closed), Stream Deck, and `millivolt-cli reset`. Turning **Undervolt** off or choosing **Reset to Stock** keeps the card at Stock across restarts while remembering your everyday profile until you turn it back on.
- **Crash protection**: if an everyday profile keeps crashing, safe mode returns the card to stock and pauses automatic tuning.
- **Profile benchmark**: compare profiles with Stock in your own games or with Millivolt's built-in graphics load. See FPS, 1% lows, power, FPS per watt and temperature side by side.
- **Cold Current** shows the built-in benchmark and stress test in its own window at full resolution, up to 60 FPS. **Workload FPS** shows how fast the test runs. Press **F11** for fullscreen and **Esc** to leave fullscreen. Closing the window or choosing **Hide window** keeps the test running, and **Show window** on the Benchmark or Stress test page brings it back. **Stop** ends the test. Choose **Run in background** before starting to skip the display work. Compare results with the same display setting. Results and unfinished queues from 1.0.1 keep **Classic**.
- **Stress test** lets you select **Stock** for factory GPU and memory settings or test a tuned profile for 10, 30 or 60 minutes under heavy, changing, light and game-like loads. The test stops at the first driver reset, crash or wrong result. Passing is a good sign, not a guarantee: some undervolts fail only in certain games.
- **Track record**: see how many hours you have gamed with your everyday profile and which crashes happened meanwhile.
- **In-game overlay**: FPS, frame times, a live frame time graph, and GPU and CPU readings, as a corner card or a slim top bar. Choose **+ Minimal** on the **Overlay** page to save a floating bar with just FPS, frame time and its graph.
- **Themes**: switch **App theme** (**Glacial**, **Graphite**, **Obsidian** or pre-Glacial **Classic**) and **Overlay theme** (**Match app**, **Glacial**, **Graphite** or **Obsidian**) under **Settings** > **Appearance**.
- **Auto-tune & Stream Deck**: automatically search and verify **Balanced**, **Efficiency** and **Performance** undervolts in the background, and control profiles, overlay modes, sensors and benchmark capture from an Elgato Stream Deck.
- **Vetted updates**: the undervolt tool, sensor driver and frame-time service install only versions Millivolt has checked and signed.

## Designed to stay out of the game's way

Millivolt is designed to avoid known anti-cheat triggers: **no injection, no hooks, no vulnerable drivers**.

- The overlay is a separate click-through window. It never loads anything into a game or reads game memory. Setting the overlay to **Off** stops the overlay process from running at all while keeping undervolting active. Leave **Hide from screen recordings** off in competitive games, as some anti-cheats flag capture-hidden overlays.
- Frame times come from [Intel PresentMon](https://github.com/GameTechDev/PresentMon) (ETW) and GPU readings from NVIDIA's own driver library.
- The only kernel driver is the optional, signed [PawnIO](https://github.com/namazso/PawnIO.Setup) driver, used for CPU temperature and power. Without it, those readings show as n/a.

Some anti-cheat systems still react to third-party kernel drivers — for example, **FACEIT Anti-Cheat** blocks PawnIO from loading (leave PawnIO uninstalled or remove it on the **Updates** page if you play on FACEIT). Millivolt's binaries are also unsigned (see [Code signing](#code-signing)).

## Requirements

- Windows 11, or Windows 10 22H2, 64-bit
- A desktop NVIDIA graphics card supported by [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt)
- Laptops with switchable graphics are best effort.

## Install

1. Download `Millivolt-Setup-v<version>.exe` from the [latest release](https://github.com/Gimbuhh/Millivolt/releases/latest).
2. Run it. The installer sets up Millivolt and Intel PresentMon. PawnIO is an optional extra. Millivolt isn't code-signed, so Windows shows **Unknown publisher** (see [Code signing](#code-signing)).
3. Open **Millivolt** from the Start menu. It keeps running in the tray when you close the window.

Uninstalling resets the GPU to stock. **Uninstall options** lets you remove Intel PresentMon, the PawnIO driver, your settings and profiles, benchmark results, and logs. **Select all** checks every available option. Other apps may use PresentMon or PawnIO, so leave those unchecked if you need them. All options start unchecked.

If you installed the Millivolt plugin, open **Stream Deck > Preferences > Plugins**, right-click **Millivolt** and choose **Uninstall**. Your Stream Deck profiles stay under your control.

## How it works

Millivolt is split into small programs, and only one of them has administrator rights:

- **Millivolt** (`millivolt.exe`) is the window and the tray icon. It runs as your normal user, collects the sensor readings and frame times, and starts the overlay and the benchmark.
- **The overlay** (`millivolt-overlay.exe`) is a separate click-through window. It only draws what the app sends it.
- **The benchmark load** (`millivolt-bench.exe`) draws the built-in graphics load for the benchmark and the stress test as your normal user, in its own Cold Current window by default or headless in background / Auto-tune mode.
- **The Millivolt service** (`MillivoltHwService`) is the only part that runs with full rights. It applies and resets undervolts, applies your everyday profile again at sign-in, runs crash protection, reads the CPU sensors and installs vetted updates. The app can ask it only for a fixed set of actions, and it checks every value it receives.

Millivolt builds on these projects:

| Component | What Millivolt uses it for | How it gets there |
| :--- | :--- | :--- |
| [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) | Applies, reads back and resets the graphics card's voltage and clock curve. | Installed with Millivolt. The service runs only the exact copy named in Millivolt's signed component list and checks its SHA-256 before every run. |
| [Intel PresentMon](https://github.com/GameTechDev/PresentMon) | FPS and frame times for the overlay and the benchmark, read from Windows' own event tracing instead of from inside the game. | Installed by the Millivolt installer. You can remove it on the **Updates** page; FPS, frame times and game benchmarks then stop working. |
| [PawnIO](https://github.com/namazso/PawnIO.Setup) and [its modules](https://github.com/namazso/PawnIO.Modules) | CPU temperature and package power on AMD Ryzen (Zen 1 to Zen 5) and Intel processors. PawnIO is a signed kernel driver that only runs signed modules, which read the processor's own sensor registers. | Optional: chosen in the installer, or added later with **Install PawnIO CPU sensors** on the **Updates** page, where it can also be removed. Without it, CPU temperature and power show as n/a; CPU usage and clock still come from Windows. |
| NVIDIA Management Library (NVML) | Graphics card temperature, usage, clocks, power, fan speed and memory use. | Comes with the NVIDIA driver. |

Millivolt installs these only in versions it has checked and listed in its signed component list. Every download is checked against the list's SHA-256, and PawnIO and PresentMon also against their publishers' signatures. The previous version is kept so an update can be rolled back. simple-nvidia-undervolt and the PawnIO modules update on their own while **Install vetted updates automatically** is on (Updates page, on by default); the PawnIO driver, PresentMon and Millivolt itself wait until you choose to update them there.

More detail is in [docs/architecture.md](docs/architecture.md) and [DEVELOPMENT.md](DEVELOPMENT.md).

## Stream Deck

You need Stream Deck 7.1 or later. **Get Stream Deck** opens Elgato’s download page. Keep Millivolt running in the tray. Keys show **Millivolt Offline** while disconnected and reconnect automatically.

Open **Updates** or **Settings**, choose **Plugin only** or **Plugin + profile** (Stream Deck MK.2), then click **Install** in Stream Deck. If the plugin is already installed, choose **Import profile** to add the MK.2 layout later. The layout has seven sensor keys and a **Favorite 1 or Stock** key. Pressing that key applies Favorite 1 if assigned or resets the GPU to Stock otherwise. To upgrade an older plugin, choose **Update in Stream Deck**.

### Profile Switcher

Drag **Profile Switcher** onto a key and choose a mode.

- **Fixed profile** applies a favorite, saved profile, preset or **Stock**. New keys default to **Favorite 1 or Stock**. An explicitly selected empty favorite shows a star and does nothing.
- **Current profile** shows the active profile. Pressing the key does nothing.
- **Cycle profiles** shows the active profile. Under **Include**, choose any combination of favorites, **Stock**, saved profiles and compatible presets. Each press advances in list order. You need two distinct available choices. Empty favorites, unavailable profiles and duplicates are skipped. Use **Refresh** after editing profiles in Millivolt. A spinner appears while switching. A checkmark confirms the new profile is active.

Live modes show **Unknown** when Millivolt cannot confirm the active profile. Update the desktop app and plugin together.

Under **Settings → When a key applies a profile**, **Every day** makes that profile your everyday profile. Use **Until reboot** for temporary changes. Cycling through Stock in this mode keeps your sign-in settings. With **Every day**, choosing Stock pauses your everyday profile.

Select profiles and sensors directly in the scrollable lists. Changing the selection only configures the key. Press the profile key to apply it. Under **Profile name**, choose **Top**, **Middle** or **Bottom**. A visible custom title replaces the automatic label. If an older key hides your title, enable title visibility in Stream Deck’s **T** menu.

### Live Sensor Readout

Press a sensor key or turn a Stream Deck + dial to cycle readings. Under **Style**, choose **Graph** (default) or **Gauge** (a rounded arc). In **Graph** mode, **History** sets **15 s**, **30 s** (default) or **60 s** for the trend, and **Key value** puts the reading at **Top**, **Middle** or **Bottom**. In **Gauge** mode, **Gauge title** puts the sensor name at **Top** or **Bottom** (default). The gauge stays upright and moves down for **Top**. A visible custom Stream Deck title uses its own position instead. On a key, enter **Bottom** and **Top** to fix the graph or gauge range for the selected sensor, or choose **Auto**. For example, enter 30 and 100 for GPU temperature. Values outside the range still appear in full. Missing readings show **n/a**.

### Overlay and capture

Set an overlay key to **Cycle visibility** to step through **Off**, **In games** and **Always on**. Under **Visibility modes**, keep any two or all three selected. Each key remembers its own choices. **Ctrl+Shift+O** hides the overlay and restores the last enabled mode by default. To choose a separate cycle for the shortcut, go to **Settings** > **Keyboard shortcuts** > **Overlay visibility** and select **Cycle modes**. Use **Cycle presets** on a separate key to switch layouts.

**Benchmark Capture Trigger** starts or stops an in-game capture.

## Auto-tune

**Auto-tune** measures Stock performance with Cold Current in the background. It tests voltage and clock speed together, then compares FPS and power use with Stock. When your card reports a usable memory offset limit, Auto-tune tests memory in 500 MHz steps within that limit. Otherwise memory stays at Stock. The limit tells you what the driver allows. Stability depends on your card.

Under **Which results do you want?**, choose any of **Balanced** (faster than Stock at well below its power), **Efficiency** (Stock speed at the lowest power) and **Performance** (the most speed within Stock's power). The page shows about how long the search takes: about 20 minutes for **Efficiency** alone and about 50 minutes for all three on an RTX 5070 Ti. Settings that fail add time.

**Save your work and close games first.** Testing can reset the graphics driver or freeze your PC. You may need to restart Windows. Choose **Start Auto-tune**, then **Begin testing**. Use **Stop** to end testing. If a trial is interrupted, reopen Millivolt and choose **Resume** to continue the saved search.

Each result passed a 5-minute stress test and Cold Current benchmark comparison against Stock (with a second confirmation benchmark whenever a result is close to the Stock threshold). Compare them — including the settings difference against any everyday profile you already have — then choose **Make it my everyday profile** for one. **Save profile** saves a result to **Custom profiles** (marked with an **Auto-tune** badge on the **Tuning** page, showing its voltage, clock, memory offset and FPS/power change vs Stock), and **Favorite** saves and stars it so you can switch between results later from the sidebar, the tray or Stream Deck. Completed runs are also kept under **Past runs** on the Auto-tune page so you can review, save, favorite or export an individual run later. **Export** backs up profiles to a file, and **Import** brings them back without running Auto-tune again. Games can still expose instability. If your Auto-tuned everyday profile crashes in a game, **Improve stability** tests it with a larger voltage margin.

## Code signing

Millivolt isn't code-signed. When you run the installer, Windows shows **Unknown publisher**, and SmartScreen may show **Windows protected your PC**; choose **More info**, then **Run anyway**. If Smart App Control is on (**Windows Security** → **App & browser control**), it may block the installer, and Windows offers no way to run it anyway.

- **Check your download:** the release page shows each file's SHA-256. Compare it with the output of `Get-FileHash Millivolt-Setup-v<version>.exe` in PowerShell.
- **How builds are made:** every release is built by the [release workflow](.github/workflows/release.yml) on GitHub Actions from the tagged source in this repository.
- **Updates are still checked:** Millivolt installs an update only when its SHA-256 matches the signed list of vetted components. PawnIO (namazso) and Intel PresentMon (Intel) keep their publishers' own signatures, and Millivolt checks those too. simple-nvidia-undervolt is not signed upstream; Millivolt runs only the exact copy the signed list names.

## Privacy

Millivolt doesn't collect personal data, usage statistics or crash reports, and doesn't send anything about you or your PC anywhere. It connects only to GitHub, for updates:

- While **Install vetted updates automatically** (Updates page, on by default) is on, the Millivolt service checks Millivolt's [GitHub releases](https://github.com/Gimbuhh/Millivolt/releases) for a newer signed list of vetted components shortly after it starts, after you sign in and after the PC wakes up, and the app checks when it starts and when you open the Updates page (at most once an hour). With it off, Millivolt checks only when you choose **Check for updates**.
- It downloads the vetted versions named in that list (simple-nvidia-undervolt, PawnIO, Intel PresentMon and Millivolt's own installer) from GitHub.

These requests carry only what any download carries: your IP address and the Millivolt version. [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) applies to them. Turning off **Install vetted updates automatically** stops both the automatic checks and the automatic installs. Everything else stays on your PC: settings, profiles and benchmark results are stored locally. **Export** writes your profiles, favorites and your graphics card's name to a file where you choose; Millivolt never uploads it. Millivolt's local control interface (for the Stream Deck plugin) accepts connections only from this PC.

PawnIO and Intel PresentMon are separate programs that Millivolt installs with your consent; their own terms apply.

## License

Millivolt is released under the [MIT License](LICENSE). Third-party components and their licenses are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

To report a security issue, see [SECURITY.md](SECURITY.md).
