# Changelog

## 1.0.0 - Unreleased

<!-- DRAFT: add the Stream Deck (M7) section and update Highlights, then remove this line. -->
The first public release of Millivolt: one-click undervolting for NVIDIA graphics cards, an in-game overlay that never touches the game, and updates that install only versions Millivolt has checked.

### Highlights

- **One-click undervolting** — Choosing a goal and a strength for your card family applies a vetted undervolt curve that cuts power, heat and fan noise.
- **Injection-free overlay** — A lightweight in-game overlay shows FPS, frame times, a live frame time graph and GPU and CPU readings without injecting anything into the game.
- **Crash protection** — If an everyday profile keeps crashing, safe mode puts your card back to stock and pauses automatic tuning.
- **Profile benchmark** — A built-in benchmark compares your profiles with Stock, in your own games or with Millivolt's graphics load, and marks profiles that crash or misbehave as Unstable.
- **Vetted updates** — The undervolt tool, sensor driver and frame-time service install and update only to versions Millivolt has checked and signed.

### Undervolting

- **Goals and strengths** — Profiles for GTX 10 through RTX 50 series cards come in three goals (**More speed**, **Same speed, less heat** and **Coolest and quietest**) and up to four strengths, from **Gentle** to **Max**.
- **Custom profiles** — Your own profiles set a voltage cap, the clock at that cap and a memory offset, and can be saved and reused.
- **Try first, then every day** — **Try until reboot** applies a profile until Windows restarts, and **Use every day** applies it again each time you sign in.
  - **Wait before applying** gives you up to two minutes after sign-in to choose **Skip this time**, and holding `Shift` while Millivolt starts also skips it.
  - **Apply again after sleep** restores your everyday profile when the PC wakes up.
- **Favorites** — Up to three starred profiles sit in the sidebar and the tray menu, each with an optional keyboard shortcut.
- **Back to stock from anywhere** — The main window, the tray menu, **Reset GPU to Stock** in Millivolt's taskbar right-click menu (which works even while Millivolt is closed) and `millivolt-cli reset` all return the card to stock.
- **Confirmed settings** — Millivolt reads the curve back from the card after every change and tells you when it couldn't confirm the new settings.

### Crash Protection

- **Safe mode** — Two crashes or graphics driver resets within 24 hours of everyday use put the card back to stock and stop automatic tuning until you choose **Leave safe mode**.
  - Safe mode names the profile that caused it, shows in the main window and the tray, and can also be turned on by hand.
  - Profiles you are only trying until reboot never count toward safe mode.

### Overlay

- **Two layouts** — **Corner card** and **Top bar** (floating, or attached to the screen edge) switch with a keyboard shortcut, and each layout's groups can be shown, hidden and dragged into a new order.
- **Frame time graph** — The graph keeps single-frame spikes visible, and a lower update rate uses less GPU time.
- **Built to stay out of the way** — The overlay is designed to let borderless games keep Independent Flip, and the **Overlay** page warns you when it may be costing a game Independent Flip.
- **Display options** — Opacity, **OLED burn-in protection** (on by default), **Show it on my second screen** and **Hide from screen recordings** are all adjustable.
- **Game detection** — Games are found automatically, or you can track a specific game.

### Sensors

- **GPU and CPU readings** — Temperature, usage, clock, power, fan speed and video memory for the graphics card, and usage and clock for the processor.
  - Processor temperature and power come from the optional, signed PawnIO driver; without it they show as n/a.
  - FPS and frame times come from Intel PresentMon, which the installer sets up by default.
  - Readings a card doesn't report show as n/a, never as made-up numbers.

### App & Tray

- **Tray-first app** — Closing the window frees its memory while Millivolt keeps running in the tray, and **Open Millivolt when Windows starts** launches it at sign-in.
- **Keyboard shortcuts** — Shortcuts for the overlay, layouts, favorites and benchmark captures are recorded by pressing the keys you want.

### Updates & Installer

- **Components & Updates** — One page shows the installed and vetted versions of Millivolt, the undervolt tool, the PawnIO driver and its sensor modules, and Intel PresentMon.
  - **Install vetted updates automatically** (on by default) keeps the undervolt tool and sensor modules up to date and restores the previous version if a new one fails its check.
  - Driver and PresentMon updates wait for you to click **Install**, and a new Millivolt version is one click (**Install now**) away.
- **Updates keep your undervolt** — Updating Millivolt keeps your current profile active instead of reapplying or dropping it.
- **Installer and uninstaller** — The installer sets up Millivolt and Intel PresentMon, with PawnIO as an optional extra, and the uninstaller returns the card to stock and asks up front whether to remove PawnIO, logs, settings and benchmark results.

### Known Limitations

- **Supported systems** — Windows 11 and Windows 10 22H2 (64-bit) with a desktop NVIDIA card supported by the undervolt tool; laptops with switchable graphics are best effort.
- **Exclusive fullscreen** — Games running in true exclusive fullscreen don't show the overlay; use borderless fullscreen instead.
- **Graphics driver updates** — A driver update or reinstall returns the card to stock until your everyday profile is applied again at the next sign-in.
- **Anti-cheat** — Millivolt is designed to avoid known anti-cheat triggers: no injection, no hooks, no vulnerable drivers. Some anti-cheat systems may still react to any third-party kernel driver, including the optional PawnIO driver.

## 0.6.0 - Unreleased

<!-- DRAFT: finish when M6 is done (its gate checks pass), date the CHANGELOG entry with the v0.6.0 tag commit's date, then remove this line. -->
Millivolt 0.6.0 adds a profile benchmark, a stress test and a track record for your everyday profile, so you can see which undervolt is most efficient and how it holds up.

### Highlights

- **Profile benchmark** — A built-in benchmark compares your profiles with Stock, in your own games or with Millivolt's graphics load, and marks profiles that crash or misbehave as Unstable.
- **Stress test** — One profile runs for up to an hour under a punishing mix of loads and stops at the first sign of trouble.
- **Track record** — The **Tuning** page shows how many hours you have gamed with your everyday profile and what went wrong meanwhile.

### Benchmark

- **Compare profiles with Stock** — The **Benchmark** page measures up to seven profiles against Stock and shows the change in FPS, 1% lows, power, FPS per watt and temperature, so you can see which undervolt gives the best efficiency.
  - **In-game capture** measures a scene you play in your own game: Millivolt applies each profile, and the **Start or stop benchmark capture** shortcut (or **Start capture**) records it, with a REC chip in the overlay.
  - **Built-in workload** runs Millivolt's own two-phase graphics load without a window: peak boost with sudden load changes, then sustained heavy load.
  - Each profile runs one to five times, alternating with the others, and the results are averaged; the card warms up until its temperature settles before each measured run.
- **Screening, not a stability guarantee** — Results are labelled as an efficiency & screening benchmark. A crash, a graphics driver reset, wrong calculation results, a game crash or settings that don't stick mark a profile **Unstable**, and the benchmark moves on while keeping every finished result.
  - **Regression?** hints point out profiles that may be clock stretching or losing speed to a too-high memory offset.
  - Benchmark crashes never count toward safe mode.
- **Your settings come back** — Every profile is applied only while the benchmark runs. When it finishes, or when you choose **Abort** (also in the tray menu), your previous profile returns, and **Reset GPU to Stock** stops a running benchmark first.
- **Survives restarts** — A benchmark interrupted by closing Millivolt or restarting Windows waits on the **Benchmark** page with **Resume** and **Finish here**.
- **Results to keep** — Past results stay on the page with a frame time chart, **Set as everyday** turns the best stable profile into your everyday profile, and **Export JSON** and **Export CSV** save the numbers.
- **Quick capture** — Pressing the capture shortcut with no benchmark running records your current settings in the game you are playing.

### Stress Test

- **Stress test** — The **Stress test** page runs one profile for 10, 30 or 60 minutes under a mix of sustained full load, sudden load jumps and light load at the top boost clock, where undervolts often fail in menus and light games.
  - A graphics driver reset, a crashed or hung test, a wrong calculation result or settings that don't stick fail the test at once.
  - Each result shows how many checks passed, how steady the frame rate stayed and the clock, power and temperature minute by minute.
  - The test keeps running while the window is closed, the tray menu shows it with **Stop stress test**, and your previous settings come back when it ends.
  - A test interrupted by closing Millivolt or restarting Windows is closed at the next start: as failed if the card crashed or its driver reset, otherwise without a result.
  - Passing is a good sign, not a guarantee, and stress test crashes never count toward safe mode.
- **Failed settings stay off** — When a test fails, Millivolt doesn't put the failed settings back, even when they are your everyday profile; the card stays at stock.
  - While your everyday profile's newest test has failed, the **Tuning** and **Stress test** pages offer **Turn off everyday profile**.
- **Suggested for strong undervolts** — The **Tuning** page suggests a 30-minute test while your everyday profile is a Strong or Max preset that hasn't passed one.

### Track Record

- **Track record** — Under the status card, the **Tuning** page shows how long you have gamed with your everyday profile, the crashes and graphics driver resets seen meanwhile with the date of the last one, and the newest stress test of those settings.
  - Crashes and driver resets keep counting while Millivolt is closed, and the record starts over when you change the profile's settings.

### Undervolting

- **Editing custom profiles** — The pencil button opens a custom profile for editing, and pressing it again closes it.
  - Saving a profile that is in use applies the new settings right away, the same way it is used.
  - New profiles get their ID from the name, so there is no ID to fill in.
  - The text fields support selecting with the mouse or `Shift`+arrow keys, double-click to select a word, and `Tab` to move to the next field, and the number fields show their unit.
- **Try until reboot** — **Try until restart** is now called **Try until reboot**, to make clear it lasts until the PC restarts.
- **Sidebar** — Long profile names under the sidebar's **Undervolt** switch wrap to a second line instead of being cut off.

### Overlay

- **Overlay page** — The preview screen now has the 16:9 shape of a real screen, with **Show overlay**, the current status and the layouts beside it.

### Updates & Installer

- **Benchmark results** — The uninstaller's **Delete my benchmark results** (off by default) removes saved benchmark and stress test results; **Delete my settings** leaves them alone.
- **Sensor module reinstall** — Reinstalling the sensor modules at the version already installed no longer offers that same version as a rollback.
