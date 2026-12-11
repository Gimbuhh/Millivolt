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

- **One-click undervolting**: pick a goal (**More speed**, **Same speed, less heat** or **Coolest and quietest**) and a strength for your card family. Profiles cover GTX 10 through RTX 50 series cards, and you can make your own.
- **Try first, then every day**: **Try until reboot** lasts until Windows restarts. **Use every day** applies the profile again at every sign-in.
- **Back to stock from anywhere**: the main window, the tray menu, the taskbar jump list (works even while Millivolt is closed) and `millivolt-cli reset`.
- **Crash protection**: if an everyday profile keeps crashing, safe mode returns the card to stock and pauses automatic tuning.
- **Profile benchmark**: compare profiles with Stock in your own games or with Millivolt's built-in graphics load. See FPS, 1% lows, power, FPS per watt and temperature side by side.
- **Stress test**: run one profile for 10, 30 or 60 minutes under heavy, changing, light and game-like loads. The test stops at the first driver reset, crash or wrong result. Passing is a good sign, not a guarantee: some undervolts fail only in certain games.
- **Track record**: see how many hours you have gamed with your everyday profile and which crashes happened meanwhile.
- **In-game overlay**: FPS, frame times, a live frame time graph, and GPU and CPU readings, as a corner card or a slim top bar.
- **Vetted updates**: the undervolt tool, sensor driver and frame-time service install only versions Millivolt has checked and signed.

## Designed to stay out of the game's way

Millivolt is designed to avoid known anti-cheat triggers: **no injection, no hooks, no vulnerable drivers**.

- The overlay is a separate click-through window. It never loads anything into a game.
- Frame times come from [Intel PresentMon](https://github.com/GameTechDev/PresentMon) and GPU readings from NVIDIA's own driver library.
- The only kernel driver is the optional, signed [PawnIO](https://github.com/namazso/PawnIO.Setup) driver, used for CPU temperature and power. Without it, those readings show as n/a.

Some anti-cheat systems may still react to any third-party kernel driver, including PawnIO.

## Requirements

- Windows 11, or Windows 10 22H2, 64-bit
- A desktop NVIDIA graphics card supported by [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt)
- Laptops with switchable graphics are best effort.

## Install

1. Download `Millivolt-Setup-<version>.exe` from the [latest release](https://github.com/Gimbuhh/Millivolt/releases/latest).
2. Run it. The installer sets up Millivolt and Intel PresentMon. PawnIO is an optional extra.
3. Open **Millivolt** from the Start menu. It keeps running in the tray when you close the window.

Uninstalling returns the card to stock first.

## How it works

Undervolts are applied by [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt), run as a pinned, hash-checked tool. A small Windows service applies profiles and re-applies your everyday profile. The app, overlay and benchmark run as your normal user. Details are in [docs/architecture.md](docs/architecture.md) and [DEVELOPMENT.md](DEVELOPMENT.md).

## Coming in 1.1

- **Stream Deck plugin**: profile switching, overlay control, live sensor keys and dials, and benchmark capture.
- **Auto-tune**: finds a good undervolt for your card on its own.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/). Signing starts with Millivolt 1.0.1; 1.0.0 and the earlier pre-releases are not code-signed.

- **What is signed:** the Millivolt installer and the programs it installs from this repository (the app, the service, the overlay, the benchmark and the CLI). Components from other projects keep their publishers' own signatures: PawnIO (namazso) and Intel PresentMon (Intel). simple-nvidia-undervolt is not signed upstream; Millivolt runs only the exact copy whose SHA-256 its signed component list names.
- **How builds are made:** every release is built by the [release workflow](.github/workflows/release.yml) on GitHub Actions from the tagged source in this repository. Each signing request is approved by hand.
- **Committers and reviewers:** [Gimbuhh](https://github.com/Gimbuhh)
- **Approvers:** [Gimbuhh](https://github.com/Gimbuhh)

## Privacy

Millivolt doesn't collect personal data, usage statistics or crash reports, and doesn't send anything about you or your PC anywhere. It connects only to GitHub, for updates:

- The Millivolt service checks Millivolt's [GitHub releases](https://github.com/Gimbuhh/Millivolt/releases) for a newer signed list of vetted components shortly after it starts, after you sign in and after the PC wakes up (at most once an hour), and when you choose **Check for updates**.
- It downloads the vetted versions named in that list (simple-nvidia-undervolt, PawnIO, Intel PresentMon and Millivolt's own installer) from GitHub.

These requests carry only what any download carries: your IP address and the Millivolt version. [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) applies to them. **Automatic updates** in Settings turns off automatic installs. Everything else stays on your PC: settings, profiles and benchmark results are stored locally, and Millivolt's local control interface (for the upcoming Stream Deck plugin) accepts connections only from this PC.

PawnIO and Intel PresentMon are separate programs that Millivolt installs with your consent; their own terms apply.

## License

Millivolt is released under the [MIT License](LICENSE). Third-party components and their licenses are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

To report a security issue, see [SECURITY.md](SECURITY.md).
