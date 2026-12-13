<p align="center">
  <img src="apps/desktop/icons/src/app-icon.svg" alt="Millivolt logo" width="112">
</p>

<h1 align="center">Millivolt</h1>

<p align="center">
  Tune your NVIDIA GPU, compare power and frame rates, and monitor games on Windows.
</p>

<p align="center">
  <a href="https://github.com/Gimbuhh/Millivolt/releases/latest">Download the latest release</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="DEVELOPMENT.md">Build from source</a>
</p>

![Millivolt’s Tuning page in Glacial with Stock active and Balanced selected](docs/images/tuning.webp)

Millivolt helps you find out how much power your graphics card can save while keeping the frame rate you care about. Try a preset, let [Auto-tune](#auto-tune) search your card, or create a custom profile.

> This guide covers **v1.1.0**. [Check the release notes](CHANGELOG.md) for what’s in your installed version. The images use simulated readings.

## Requirements

- Windows 11, or Windows 10 22H2, 64-bit
- A desktop NVIDIA graphics card supported by [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt)
- Laptops with switchable graphics are best effort.

## Install

1. Download the Millivolt installer from the [latest release](https://github.com/Gimbuhh/Millivolt/releases/latest).
2. Run it. **Choose Components** shows the fixed installation folder (`Program Files\Millivolt`) and optional download sizes. Keep Intel PresentMon selected for FPS and frame times. Select PawnIO for CPU temperature and power, or add it later with **Updates** → **Install PawnIO CPU sensors**. Millivolt isn't code-signed, so Windows shows **Unknown publisher** (see [Code signing](#code-signing)).
3. Open **Millivolt** from the Start menu. It keeps running in the tray when you close the window.

Uninstalling resets the GPU to stock. **Uninstall options** lets you remove Intel PresentMon, the PawnIO driver, your settings and profiles, logs, and results from benchmarks, stress tests and Auto-tune. **Select all** checks every available option. Other apps may use PresentMon or PawnIO, so leave those unchecked if you need them. All options start unchecked.

If you installed the Millivolt plugin, open **Stream Deck > Preferences > Plugins**, right-click **Millivolt** and choose **Uninstall**. Your Stream Deck profiles stay under your control.

## Your first undervolt

1. Open **Tuning**. **Balanced** aims for similar FPS with less power. **Efficiency** trades a little speed for lower power, and **Performance** favors higher FPS. **Strength** starts at **Standard**.
2. Choose **Try until reboot**. Play a game you know well. Use **Benchmark** to compare FPS, 1% lows, power and temperature against **Stock**.
3. Choose **Use every day** to reapply the profile at sign-in and after a graphics driver restart. **Track record** shows gaming time and crashes with that profile.

**Reset to Stock** pauses your everyday profile across restarts. Turn **Undervolt** back on to restore it. You can also reset from the tray, the taskbar jump list, Stream Deck or `millivolt-cli reset`. Safe Mode pauses automatic tuning if your everyday profile repeatedly crashes.

## Auto-tune

**Save your work and close games before testing.** Auto-tune deliberately searches for the limits of your card. The graphics driver can reset, and a freeze may require a restart. If testing is interrupted, open Millivolt and choose **Resume** when you’re ready.

Choose one, two or all three results before pressing **Start Auto-tune** → **Begin testing**. The estimate changes with your selection. On our RTX 5070 Ti, a run with all three took 49 minutes. Your card may take longer.

| Result | What Auto-tune looks for |
| --- | --- |
| **Balanced** | Higher FPS while keeping part of the power savings |
| **Efficiency** | The lowest tested voltage that keeps up with Stock and saves power |
| **Performance** | The highest FPS within Stock’s power budget |

Cold Current measures Stock in the background. Auto-tune tests voltage and clock speed together and leaves a margin above settings that fail. For Balanced and Performance it also tests memory bandwidth if it can verify the card’s memory limit. Each result passes a five-minute stress test and a benchmark comparison. Borderline results get a second comparison.

Review the results before applying anything. **Save profile** keeps a result under **Tuning** → **Custom profiles**. **Favorite** also adds it to your shortcuts. **Make it my everyday profile** applies it at sign-in. If a game later crashes, **Improve stability** tests a larger voltage margin.

**Past runs** lets you review completed searches and export the verified profiles from one run. Importing those profiles does not recreate the run history. Use **Export** on **Tuning** or **Auto-tune** to back up custom profiles and favorites. **Import** adds profiles without replacing existing ones. Test imported settings on the card you plan to use.

## Benchmark and stress test

Compare profiles in your own game or use **Cold Current**, Millivolt’s built-in graphics workload. The window shows up to 60 FPS. **Workload FPS** measures the test itself. Press **F11** for fullscreen and **Esc** to leave it.

Closing the window keeps the test running. **Show window** brings it back and **Stop** ends the test. Choose **Run in background** before starting to skip display work. Compare runs with the same display setting. Older results and unfinished queues keep the **Classic** workload.

**Stress test** checks Stock or a profile for 10, 30 or 60 minutes under changing loads. It stops on a driver reset, crash or incorrect calculation. A pass cannot guarantee stability in every game.

## In-game overlay

![Classic Compact and the slim bar shown together over Glacier Station in Cold Current](docs/images/overlay.webp)

*Two layouts shown together for comparison. Choose one at a time on the Overlay page.*

Use **Classic Compact** for detailed readings, a top bar to keep the middle of the screen clear, or **+ Minimal** for FPS, frame time and its graph. By default, **Ctrl+Shift+O** switches the overlay off or restores its previous mode. **Ctrl+Shift+P** cycles presets.

Under **Settings** → **Appearance**, pick **Glacial**, **Graphite**, **Obsidian** or **Classic** for the app. The overlay can follow the app or use its own palette. Classic pairs with Obsidian.

## Stream Deck

![Millivolt keys for a Balanced profile, overlay visibility, GPU temperature, CPU load, FPS and capture](docs/images/keys.webp)

*The plugin’s actual key artwork with sample readings. From left to right, the three sensor keys use Graph, Gauge and Full graph.*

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

Press a key or turn a Stream Deck + dial to change sensors. Each key remembers its own **Style** and **Color**. **Auto** uses blue for GPU readings, purple for CPU readings and amber for frame statistics.

- **Graph** puts the reading above, over or below the graph. Use **Key value** to choose **Top**, **Middle** or **Bottom**.
- **Full graph** fills the key with a soft graph behind the reading. The value stays in the center and the sensor name sits at the top.
- **Gauge** shows the reading inside an upright dial. **Gauge title** moves the sensor name above or below it.

Both graphs show 30 seconds by default. **History** also offers 15 and 60 seconds. To compare several keys on the same scale, enter **Bottom** and **Top** for each sensor, for example 30 and 100 for GPU temperature in °C. Only the drawing stops at the limits. The number still shows the actual reading. Missing readings show **n/a**.

### Overlay and capture

Set an overlay key to **Cycle visibility** to step through **Off**, **In games** and **Always on**. Under **Visibility modes**, keep any two or all three selected. Each key remembers its own choices. **Ctrl+Shift+O** hides the overlay and restores the last enabled mode by default. To choose a separate cycle for the shortcut, go to **Settings** > **Keyboard shortcuts** > **Overlay visibility** and select **Cycle modes**. Use **Cycle presets** on a separate key to switch layouts.

**Benchmark Capture Trigger** starts or stops an in-game capture.

## Designed to stay out of the game's way

Millivolt uses a separate click-through window. It does not inject code into games, hook graphics APIs or read game memory. It identifies game processes and uses Intel PresentMon for frame times. Game and tournament rules vary, even in single-player modes.

- Set the overlay to **Off** to stop its process. Game identification and frame readings continue. Visible overlays can appear in recordings, even with layouts that previously hid them.
- Finish any active test before turning on **Settings** > **Games** > **Tuning only** to stop game identification, frame monitoring, in-game capture and the overlay. You can still tune the GPU, read hardware sensors and run built-in tests. Overlay shortcuts and Stream Deck keys cannot turn the overlay back on until you disable **Tuning only**. Disabling it restores the previous overlay mode.
- Choose **Quit** from the tray to stop desktop monitoring entirely. Neither option stops shared services or unloads drivers.
- PawnIO is optional. [FACEIT's driver guidance](https://support.faceit.com/hc/en-us/articles/360014237259--Forbidden-driver-error-message-and-blocked-drivers) recommends updating PawnIO if it reports a conflict. You can skip it or remove it on **Updates** if you don't need CPU temperature and power.

See [Games and anti-cheat compatibility](docs/anti-cheat.md) for publisher guidance, technical findings and remaining checks. No review can guarantee that a game will accept every configuration.

## How it works

Millivolt is split into small programs, and only one of them has administrator rights:

- **Millivolt** (`millivolt.exe`) is the window and the tray icon. It runs as your normal user, collects the sensor readings and frame times, and starts the overlay and the benchmark.
- **The overlay** (`millivolt-overlay.exe`) is a separate click-through window. It only draws what the app sends it.
- **The benchmark load** (`millivolt-bench.exe`) draws the built-in graphics load for the benchmark and the stress test as your normal user, in its own Cold Current window by default or headless in background / Auto-tune mode.
- **The Millivolt service** (`MillivoltHwService`) is the only part that runs with full rights. It applies and resets undervolts, restores your everyday profile at sign-in when enabled, runs crash protection, reads the CPU sensors and installs vetted updates. The app can ask it only for a fixed set of actions, and it checks every value it receives.

Millivolt builds on these projects:

| Component | What Millivolt uses it for | How it gets there |
| :--- | :--- | :--- |
| [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) | Applies, reads back and resets the graphics card's voltage and clock curve. | Installed with Millivolt. The service runs only the exact copy named in Millivolt's signed component list and checks its SHA-256 before every run. |
| [Intel PresentMon](https://github.com/GameTechDev/PresentMon) | FPS and frame times for the overlay and the benchmark, read from Windows' own event tracing instead of from inside the game. | Selected by default on a fresh install. You can remove it on the **Updates** page; FPS, frame times and game benchmarks then stop working. |
| [PawnIO](https://github.com/namazso/PawnIO.Setup) and [its modules](https://github.com/namazso/PawnIO.Modules) | CPU temperature and package power on AMD Ryzen (Zen 1 to Zen 5) and Intel processors. PawnIO is a signed kernel driver that only runs signed modules, which read the processor's own sensor registers. | Optional: chosen in the installer, or added later with **Install PawnIO CPU sensors** on the **Updates** page, where it can also be removed. Without it, CPU temperature and power show as n/a; CPU usage and clock still come from Windows. |
| NVIDIA Management Library (NVML) | Graphics card temperature, usage, clocks, power, fan speed and memory use. | Comes with the NVIDIA driver. |

Millivolt checks the components it installs against a signed list. Every download is checked against the list's SHA-256, and PawnIO and PresentMon also against their publishers' signatures. The previous version is kept so an update can be rolled back. simple-nvidia-undervolt and the PawnIO modules update on their own while **Install vetted updates automatically** is on (Updates page, on by default); the PawnIO driver, PresentMon and Millivolt itself wait until you choose to update them there.

More detail is in [docs/architecture.md](docs/architecture.md) and [DEVELOPMENT.md](DEVELOPMENT.md).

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
