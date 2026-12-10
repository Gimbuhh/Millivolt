# Changelog

## 1.0.0 - Unreleased

<!-- DRAFT: add the Benchmark (M6) and Stream Deck (M7) sections and update Highlights, then remove this line. -->
The first public release of Millivolt: one-click undervolting for NVIDIA graphics cards, an in-game overlay that never touches the game, and updates that install only versions Millivolt has checked.

### Highlights

- **One-click undervolting** — Choosing a goal and a strength for your card family applies a vetted undervolt curve that cuts power, heat and fan noise.
- **Injection-free overlay** — A lightweight in-game overlay shows FPS, frame times, a live frame time graph and GPU and CPU readings without injecting anything into the game.
- **Crash protection** — If an everyday profile keeps crashing, safe mode puts your card back to stock and pauses automatic tuning.
- **Vetted updates** — The undervolt tool, sensor driver and frame-time service install and update only to versions Millivolt has checked and signed.

### Undervolting

- **Goals and strengths** — Profiles for GTX 10 through RTX 50 series cards come in three goals (**More speed**, **Same speed, less heat** and **Coolest and quietest**) and up to four strengths, from **Gentle** to **Max**.
- **Custom profiles** — Your own profiles set a voltage cap, the clock at that cap and a memory offset, and can be saved and reused.
- **Try first, then every day** — **Try until restart** applies a profile until Windows restarts, and **Use every day** applies it again each time you sign in.
  - **Wait before applying** gives you up to two minutes after sign-in to choose **Skip this time**, and holding `Shift` while Millivolt starts also skips it.
  - **Apply again after sleep** restores your everyday profile when the PC wakes up.
- **Favorites** — Up to three starred profiles sit in the sidebar and the tray menu, each with an optional keyboard shortcut.
- **Back to stock from anywhere** — The main window, the tray menu, **Reset GPU to Stock** in Millivolt's taskbar right-click menu (which works even while Millivolt is closed) and `millivolt-cli reset` all return the card to stock.
- **Confirmed settings** — Millivolt reads the curve back from the card after every change and tells you when it couldn't confirm the new settings.

### Crash Protection

- **Safe mode** — Two crashes or graphics driver resets within 24 hours of everyday use put the card back to stock and stop automatic tuning until you choose **Leave safe mode**.
  - Safe mode names the profile that caused it, shows in the main window and the tray, and can also be turned on by hand.
  - Profiles you are only trying until restart never count toward safe mode.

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
- **Keyboard shortcuts** — Shortcuts for the overlay, layouts and favorites are recorded by pressing the keys you want.

### Updates & Installer

- **Components & Updates** — One page shows the installed and vetted versions of Millivolt, the undervolt tool, the PawnIO driver and its sensor modules, and Intel PresentMon.
  - **Install vetted updates automatically** (on by default) keeps the undervolt tool and sensor modules up to date and restores the previous version if a new one fails its check.
  - Driver and PresentMon updates wait for you to click **Install**, and a new Millivolt version is one click (**Install now**) away.
- **Updates keep your undervolt** — Updating Millivolt keeps your current profile active instead of reapplying or dropping it.
- **Installer and uninstaller** — The installer sets up Millivolt and Intel PresentMon, with PawnIO as an optional extra, and the uninstaller returns the card to stock and asks up front whether to remove PawnIO, logs and settings.

### Known Limitations

- **Supported systems** — Windows 11 and Windows 10 22H2 (64-bit) with a desktop NVIDIA card supported by the undervolt tool; laptops with switchable graphics are best effort.
- **Exclusive fullscreen** — Games running in true exclusive fullscreen don't show the overlay; use borderless fullscreen instead.
- **Graphics driver updates** — A driver update or reinstall returns the card to stock until your everyday profile is applied again at the next sign-in.
- **Anti-cheat** — Millivolt is designed to avoid known anti-cheat triggers: no injection, no hooks, no vulnerable drivers. Some anti-cheat systems may still react to any third-party kernel driver, including the optional PawnIO driver.
