# Millivolt Architecture

How Millivolt is put together, and the rules every change has to keep. For building, testing and releasing see [DEVELOPMENT.md](../DEVELOPMENT.md); for what was verified on real hardware and in upstream code see [hardware-notes.md](hardware-notes.md).

## Design rules

These hold for every change. If a change seems to need breaking one, discuss it first.

* **No injection or hooking.** Never inject DLLs into other processes, hook DirectX/Vulkan/OpenGL/DXGI, read or write game memory, or depend on RTSS. The overlay is a separate click-through window.
* **No low-level input hooks.** No `WH_KEYBOARD_LL`, `WH_MOUSE_LL` or Raw Input sniffing. Global hotkeys use `RegisterHotKey` only, owned by exactly one process (the desktop backend, or the CLI in test mode).
* **No unsafe kernel access.** No `WinRing0`, `inpoutx64` or any unsigned, test-signed or known-vulnerable driver. The only kernel component is the official signed PawnIO driver with its signed modules, and it is optional.
* **Least privilege.** `millivolt.exe`, `millivolt-overlay.exe`, `millivolt-bench.exe`, the Stream Deck plugin and the CLI's non-admin commands run as the standard user, never elevated. Only `millivolt-hw-service` runs as `SYSTEM`.
* **Typed trust boundaries.** Nothing that crosses into the service (named pipe) or the desktop app (WebSocket) carries file paths, URLs, shell strings, command-line arguments or free-form identifiers that end up in a command line. Requests use typed enums and IDs checked against hardcoded allowlists; the service bounds-checks every number.
* **SYSTEM runs only vetted binaries.** The service launches or installs only binaries that live in protected storage **and** whose SHA-256 matches the signed components manifest, re-checked immediately before every launch or install.
* **Verify upstream behaviour, don't guess.** CLI flags, output formats, curve schemas, installer switches and SDK semantics are checked in the upstream source, official docs or on hardware before code depends on them, and recorded in [hardware-notes.md](hardware-notes.md).
* **The GPU can always go back to stock** from every surface: the app, the tray, the CLI, the Stream Deck plugin and the "Reset GPU to Stock" jump list task, which works while the app is closed. Only an explicit everyday apply persists, and only the service re-applies it.
* **Never fake sensor data.** A reading that isn't available is `None` and is hidden or shown as "n/a", never as a zero or a placeholder.
* **License hygiene.** Don't copy upstream code without checking its license. Ports of LibreHardwareMonitor logic (MPL-2.0) live in separate files that keep the MPL-2.0 header and attribution; otherwise reimplement from vendor documentation. Third-party licenses are listed in [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
* **Honest wording.** Never write "ban-proof", "100% safe" or "zero-ban"; say "designed to avoid known anti-cheat triggers: no injection, no hooks, no vulnerable drivers". Never call a profile "stable" or "guaranteed"; report what was seen ("passed a 30-minute stress test", "7 h of gaming, no crashes").

Code conventions:

* Rust stable, pinned in `rust-toolchain.toml`, edition 2024; Windows APIs through the `windows` crate.
* `unsafe` only in `crates/win32` (Win32 APIs, PawnIO IOCTLs), `crates/overlay` (DirectComposition/DXGI/D2D) and the PresentMon FFI in `crates/telemetry`, each block with a `// SAFETY:` comment.
* `thiserror` in libraries, `anyhow` in binaries. No `unwrap()`/`expect()` on runtime data in the service or the overlay.
* `tracing` with rotating files: the service logs to `%ProgramData%\Millivolt\logs`, user processes to `%LOCALAPPDATA%\Millivolt\logs`. Never log the WebSocket token.
* Config and state files carry `schema_version` and have tested migrations.
* Time-dependent logic takes the `Clock` trait. Every hardware-facing trait (`GpuTuner`, `TelemetrySource`, `CpuSensorProvider`, `ComponentManager`, `ServiceClient`) has a deterministic mock, so `cargo test --workspace` needs no GPU, driver or service. Hardware tests are `#[ignore]` and run by hand.

## Processes and trust boundaries

```text
┌──────────────────────────── Interactive user session (unprivileged) ────────────────────────────┐
│                                                                                                  │
│  Stream Deck app ── plugin (Node) ──ws://127.0.0.1 + bearer token──┐                             │
│                                                                    ▼                             │
│  millivolt-overlay.exe  ◄──anonymous pipes (stdin/stdout)──  Millivolt desktop (GPUI, Rust)      │
│  (renderer only: no logic,                                   • telemetry hub (crates/telemetry)  │
│   no hotkeys, no network)                                    • hotkey owner (RegisterHotKey)     │
│  millivolt-bench.exe    ◄──anonymous pipes (stdin/stdout)──  • WebSocket API server              │
│  (headless GPU workload)                                     • benchmark / stress test jobs      │
│                                                              • tray + window (destroyable)       │
│                                      PresentMon Service ◄────┤ (PresentMon SDK client)           │
│                                      NVML (nvml.dll)    ◄────┤                                   │
└──────────────────────────────────────────────────────────────┼───────────────────────────────────┘
                                                               │ \\.\pipe\Millivolt.Service
                                                               │ (typed requests, DACL, session check)
┌──────────────────────────── Session 0 (SYSTEM) ──────────────▼───────────────────────────────────┐
│  millivolt-hw-service: tuner execution · everyday profile & safety · PawnIO CPU sensors ·        │
│  component install · sole writer of %ProgramData%\Millivolt\                                     │
│        └─► simple-nvidia-undervolt.exe (Session 0)                                               │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

| Crate / app | Binary | Role |
| :--- | :--- | :--- |
| `apps/desktop` | `millivolt.exe` | GPUI window (Tuning, Overlay, Benchmark, Stress test, Updates, Settings) and tray, on top of `desktop-core` |
| `crates/desktop-core` | (library) | UI-agnostic backend: telemetry hub, overlay supervisor, hotkeys, WebSocket API, storage, tray model, benchmark and stress-test jobs, track record |
| `crates/hw-service` | `millivolt-hw-service.exe` | SYSTEM service: pipe server, tuning, everyday profile and Safe Mode, PawnIO reader, component manager; also the installer's privileged `setup` subcommands |
| `crates/overlay` | `millivolt-overlay.exe` | DirectComposition + Direct2D HUD |
| `crates/bench-workload` | `millivolt-bench.exe` | Headless `wgpu` workload for benchmark Mode B and the stress test |
| `crates/bench-engine` | (library) | Benchmark and stress-test state machines, storage, analysis, export |
| `crates/telemetry` | (library) | PresentMon client, NVML, CPU sensor tiers, game watcher, frame ring buffer |
| `crates/tuner` | (library) | Typed `simple-nvidia-undervolt` wrapper: typed specs → argv, output parsing |
| `crates/shared` | (library) | Serde contracts, pipe framing, bounds, traits and mocks |
| `crates/win32` | (library) | Thin safe wrappers over the `windows` crate (DACLs, tokens, pipes, services, IOCTLs, Authenticode, tray menu, jump list) |
| `crates/millivolt-cli` | `millivolt-cli.exe` | Developer and validation CLI; links the same crates, so `overlay-test` can act as the hub without the app |

### Who owns what

| Concern | Sole owner | Everyone else |
| :--- | :--- | :--- |
| Applying and resetting GPU tuning | Service | Request it over the pipe |
| Everyday profile, Safe Mode state | Service | Read it with `GetState` |
| Writing `%ProgramData%\Millivolt\` | Service (and the installer) | Read only |
| PresentMon and NVML sessions | Desktop backend (or the CLI in test mode) | The overlay receives frames |
| Global hotkeys | Desktop backend (or the CLI in test mode) | The overlay registers none |
| WebSocket API | Desktop backend | The Stream Deck plugin is a client |
| User settings, overlay layouts, benchmark results | Desktop backend (`%LOCALAPPDATA%\Millivolt\`) | The overlay gets its layout over its pipe |

### Data flow

* **Telemetry hub = desktop backend.** `desktop-core` runs the telemetry crate (PresentMon, NVML, CPU sensors from the service or PDH, foreground-game watcher). It keeps running while the window is closed to the tray; telemetry is not forwarded to the UI thread while no window exists.
* **Two telemetry streams.** `TelemetrySnapshot` holds the slow stats (2–4 Hz). `FrameBatch` holds per-frame frame times since the last batch. Never put a growing sample `Vec` in the snapshot.
* **Frame stats go stale with the frame stream.** Once a tracked game has delivered frames, its FPS, frame time and 1 % lows are reported as unavailable while no new frame has arrived for 2 s (a hung or stalled game), because PresentMon keeps returning its last window's stats.
* **Overlay and workload are children on inherited anonymous pipes** (length-prefixed JSON frames on stdin/stdout, which avoids pipe-name squatting), both in a kill-on-close job. Overlay messages: `Layout` (on change), `Snapshot` (2–4 Hz), `FrameBatch` (at most graph cadence), `Visibility`, `Shutdown`. Workload messages: `WorkloadCommand` in, `WorkloadEvent` out. Neither child talks to the service, the network or PresentMon, and the workload applies nothing.
* **UI ↔ service** is request/response over the pipe; the desktop polls `GetState` about once a second (no server push).

## Service pipe

* `\\.\pipe\Millivolt.Service`, created with `FILE_FLAG_FIRST_PIPE_INSTANCE` and `PIPE_REJECT_REMOTE_CLIENTS`.
* DACL: SYSTEM and Administrators full control, `INTERACTIVE` (S-1-5-4) read/write, nothing for `Everyone`, `NETWORK` or anonymous.
* Mutating requests are accepted only from the active console session (`GetNamedPipeClientSessionId`); the client's PID and image path are logged.
* Clients verify the server before sending anything: `GetNamedPipeServerProcessId` must equal the PID the SCM reports for the service.
* Framing: u32 little-endian length + JSON body, at most 64 KiB, one request → one response. `Hello { protocol_version }` comes first; a version mismatch, an oversized frame, an unknown variant or an out-of-bounds value gets a typed error.

## Storage and permissions

| Path | Permissions | Contents |
| :--- | :--- | :--- |
| `%ProgramFiles%\Millivolt\` | Installer; Administrators/SYSTEM write, Users read | App, service, overlay, workload, CLI, bundled tuner fallback, signed manifest |
| `%ProgramData%\Millivolt\` | **Protected DACL, inheritance off:** SYSTEM + Administrators full control, Users read & execute (the default `%ProgramData%` ACL lets Users create files, so inheriting it is not safe) | `tuner\`, `pawnio-modules\`, `downloads\` (staging), `state\`, `logs\` |
| `%LOCALAPPDATA%\Millivolt\` | User | `settings.json`, `layouts\`, `api.json`, logs, `benchmarks\` (`queue.json` while a queue is unfinished, `sessions\<id>\`, `stress\<id>.json`), `track-record.json`; `mock\` for mock mode |

The service checks the DACL and owner of `%ProgramData%\Millivolt\` and of each executable path at startup and before every launch. If they are weak it runs nothing from there, logs why and reports `StorageInsecure`. It never "fixes" ACLs by itself; only the installer's explicit `setup storage` does.

## Tuning

* All tuning goes through `crates/tuner`, called only by the service. It maps typed `CurveSpec` / `MemorySpec` values to argv and never takes strings from callers.
* **Apply modes.** `Session` ("until reboot" in the UI) is applied now and never re-applied; benchmarks and stress tests always use it. `Daily` (the "everyday profile") is applied now, stored in `state\daily.json` and re-applied by the service.
* The tuner always gets `--no-persist --no-elevate` (and `--no-elevate` for `clear` and `set-reference-curve`), so the service is the only persistence mechanism. Uninstall also removes a leftover `simple-nvidia-undervolt` logon task from standalone use.
* Every apply is read back with `status --out-tuning-file <temp>` (JSON) and compared; a mismatch is reported as `ApplyMismatch` and never retried in a loop.
* A reset to stock counts only when the read-back shows stock. If the tuner fails or the card still carries a curve, the service reports `ApplyMismatch` for the profile that was active instead of claiming Stock (Reset to Stock, applying Stock, both Safe Mode paths and uninstall all use the same check).
* `GetState` carries the exact profile behind a `Session` apply (`session_profile`), so benchmarks restore and label what is really on the card even when the saved profile with that id was edited, deleted or applied from the CLI.
* One GPU: 1.0 tunes the first NVIDIA GPU (index 0); systems with several NVIDIA GPUs are not supported yet.
* Bounds: hardcoded limits in `crates/shared/src/bounds.rs` (each with its source) **and** the GPU's own range from the reference curve.
* The reference curve (`set-reference-curve`) is captured only at stock, idle and cool; the service refuses it while a non-stock profile is active.

### When the service re-applies the everyday profile

* Never at service start: every boot starts at stock (the driver resets the curve on reboot).
* On the first interactive console logon (the session that signed in must be the console session), after a delay the user sets (default 20 s, 0–120 s) so it can be skipped. If the service's first start of a boot comes within 10 minutes of boot and a user is already signed in (a fast automatic sign-in beat it), that start counts as the logon. A volatile registry key (`HKLM\SOFTWARE\Millivolt\ServiceStartedThisBoot`, gone after every reboot) marks the first start, so later starts in the same boot (updates, reinstalls, failure recovery) never re-apply, and a later logon in that boot (a user switch) doesn't either.
* A service restart within a boot restores the recorded tuning (`state\active-tuning.json`) only after a read-only read-back confirms the GPU still carries it.
* On resume from sleep or hibernate, after 5 s (a safety net: on the reference machine the curve survives sleep).
* After a display-driver reload or update, which resets the curve. The service registers for arrivals of the NVIDIA display adapter (`CM_Register_Notification`, see [hardware-notes.md](hardware-notes.md)) and reads the curve back 3 s after the last one (up to 3 more tries 5 s apart while the driver starts). Only when the read-back shows stock does it apply the everyday profile again, and only with auto-apply on and Safe Mode off; the run journal closes the run before the reload cleanly and opens a new one. A `Session` profile is never applied again: the state becomes Stock. A changed curve, or no read-back after every try, is `ApplyMismatch`.
* "Start Millivolt with Windows" (HKCU Run key, never elevated) only starts the tray app; auto-apply works without it.

### Safe Mode

Stops an unstable everyday profile from causing repeated crashes. Undervolts rarely fail at idle right after boot; they fail under load later, so the service counts crashes **while the everyday profile is active**.

1. **Run journal** (`state\journal.json`): when the everyday profile becomes active, the service records it with `clean_shutdown: false` and sets `true` on `SERVICE_CONTROL_PRESHUTDOWN`/`SHUTDOWN`. An entry still `false` at the next start is one **unclean stop**.
2. **Driver resets:** an `EvtSubscribe` subscription to display-driver reset events (provider IDs in [hardware-notes.md](hardware-notes.md)), debounced over 30 s, counts one **driver reset** while the everyday profile is active. Each event carries the time Windows logged it, so a reset read late belongs to the tuning that was active when it happened.
3. **Apply lock:** `state\applying.lock` is written before an apply and removed after the read-back plus a 15 s settle; a leftover lock at startup is an unclean stop. An orderly service stop or Windows shutdown during the settle removes it first.
4. **Trip rule:** 2 unclean stops + driver resets within 24 h of everyday-profile uptime enter Safe Mode: the GPU stays at stock, auto-apply stops, the tray shows a coral badge and the app a banner naming the profile, until the user clears it. The counters reset after 8 h without incidents.
5. **Benchmarks and stress tests don't count.** Their crashes mark the tested profile instead.
6. **Escapes:** "Skip auto-apply this time" in the tray during the logon delay; "Reset GPU to Stock" in the tray, the app and the jump list task (`millivolt.exe --reset-to-stock`, re-registered at every start, works while the app is closed); `millivolt-cli reset` and `millivolt-cli safe-mode enter`; holding **Shift** while the tray app starts at logon skips the next auto-apply; Windows Safe Mode doesn't start the service.

The service also keeps a **track record** per everyday profile (`RunJournal.track`, newest 16): unclean stops and driver resets counted by the same code, kept beyond the 24 h window and Safe Mode. The desktop adds the gaming time (a stretch opens while a game is tracked with the everyday profile active and no benchmark or stress test running, saved every 5 minutes of play; the clock holds while a game that delivered frames stops delivering them, e.g. a hung game). Both start over when the profile's curve or memory settings change (`tuning_fingerprint`).

## Component updates

* `components-manifest.json` lists each component's version, HTTPS download URL, SHA-256, size, expected Authenticode publisher (if signed), install method and minimum Millivolt version (`crates/shared/src/components.rs`). Download hosts are allowlisted (`github.com`, `release-assets.githubusercontent.com`, `objects.githubusercontent.com`) and every redirect hop is re-checked; at most 5 redirects.
* The manifest is signed offline with a post-quantum SLH-DSA-SHA2-128s key (minisign 2 format). Release builds trust two keys, a primary and an offline backup, and accept either. Newer manifests come from Millivolt's GitHub Releases and are accepted only if the signature verifies and `manifest_version` increases; the highest accepted version is kept in `state\components\manifest-meta.json` (anti-rollback across restarts). Key handling and publishing: [DEVELOPMENT.md](../DEVELOPMENT.md), sections 4 and 6.
* A hash published in an upstream release is **not** a trust anchor. The service installs only manifest entries; the UI may show "upstream has vX, not yet vetted" but never installs it.
* **Checks are event-driven, never on a timer:** 60 s after the service starts, 60 s after each console logon and 30 s after resume, plus when the app starts or the Updates page opens; at most once an hour after the last successful check. A check the service scheduled that comes due while another operation runs (for example the CPU sensor modules installing after a restart) waits and starts once that operation finishes. "Check for updates" in the UI is never rate-limited.
* **Automatic checks follow the automatic-updates switch.** With **Install vetted updates automatically** off, neither the service nor the app checks on its own (`ComponentsOverview::check_due` is false); Millivolt contacts GitHub only when the user chooses **Check for updates** or installs a component. This is the off switch for data sent to systems the user didn't choose (README, Privacy).
* **Automatic updates** (on by default): the service installs vetted updates of `simple-nvidia-undervolt` and the PawnIO modules when an earlier version is installed, and pre-downloads a vetted Millivolt installer. A version the user rolled back from is skipped (`state\components\settings.json`) until a newer one is vetted or the user installs it by hand. The PawnIO driver, the PresentMon Service and the Millivolt installer always wait for the user (kernel driver, MSI, UAC).
* Flow: download to `downloads\` → verify size, SHA-256 (+ Authenticode publisher) → stop dependants → swap/install → smoke test → keep the previous version for rollback. Operations run one at a time; progress is in `GetState`.
* **Install PawnIO CPU sensors** (`InstallCpuSensors`, protocol v5; the modules row offers it while the driver is missing): the PawnIO driver when it is missing or not working (a working driver of any version is kept), then the modules, as one operation. When the driver's setup asks for a restart, the service records it in `state\components\cpu-sensors-pending.json` with the boot it happened in. At each event-driven check (after start, logon and resume, whatever the automatic-updates switch says, because the user asked for it) it installs the modules once the driver runs; in the same boot it keeps waiting, and if the driver still doesn't run after a restart it gives up and reports why. Removing the driver or the modules, or installing the modules, clears the record.
* **Remove** (`RemoveComponent`, typed `ComponentId`, protocol v4) uninstalls the optional components only: the PawnIO modules, the PawnIO driver and the PresentMon Service. simple-nvidia-undervolt is never removable (Millivolt needs it). The Updates page asks first and says what stops working. Removal clears the kept rollback copy, so nothing is left to roll back to, automatic updates never reinstall a component that isn't installed, and on an upgrade the installer preselects PresentMon only while it is still installed.

| Component | Install | Checks and rollback |
| :--- | :--- | :--- |
| `simple-nvidia-undervolt` | Copy to `tuner\<version>\`, switch `state\components\tuner-active.json` | Read-only `status` smoke test through the normal launch path; automatic rollback; the bundled pinned copy is the fallback |
| PawnIO driver | Official setup, `-install -silent` | Publisher `namazso.eu`; reader suspended first; `3010` → "restart Windows"; skipped when the same version is installed and healthy; manual rollback. **Remove:** the modules first, then the vetted, hash- and signer-checked setup **of the installed version** (a kept download, or the manifest's entry when it vets that version) with `-uninstall -silent`; never the uninstaller path from the registry, which is a copy of the same setup. Without a matching vetted setup the user is sent to Windows Settings |
| PawnIO modules | Extract only the listed `.bin` files (each size + hash checked) to `pawnio-modules\`, previous set kept | Sensor-read smoke test, automatic restore. **Remove:** reader suspended, module files, kept set and record deleted; CPU temperature and power fall back to `None` |
| PresentMon Service | `msiexec /i <msi> /qn /norestart` | Publisher `Intel Corporation`; the desktop unloads its PresentMon client meanwhile; rollback is uninstall + install of the kept MSI (the MSI refuses downgrades). **Remove:** `msiexec /x {ProductCode} /qn /norestart` (product code from the registry, format-checked) |
| Millivolt app | The service downloads and verifies the installer; the desktop re-checks path, ACL and SHA-256 through a deny-write handle, starts it with UAC and exits | The app never runs elevated; the installer quits the app, stops the service, replaces files and restarts it |
| Stream Deck plugin (1.1.0) | Choose **Plugin only** or **Plugin + profile** (MK.2). **Import profile** is available after installation. Pairing is automatic. | Only when Stream Deck is installed; otherwise the button points to Elgato's download page |

CPU sensors have two tiers: PawnIO (opt-in at install; the service loads the signed module for the CPU family and serves `ReadCpuSensors`) and PDH (always available: usage, clock, RAM; temperature and power are `None`).

During uninstall the desktop quits before any selected shared components are removed. The uninstaller sends the same typed removal requests through the CLI with `--wait` before stopping the service. Only the service chooses and verifies the installer or MSI identity. Other apps can share these components, including installations that predate Millivolt, so both removals require explicit selection. Silent uninstall keeps them. Millivolt removes its own bundled tuner, modules, plugin packages, starter file and protected state. Stream Deck manages its installed plugin and profiles separately.

## Desktop app and loopback API

* Tray-first. Closing or minimizing **destroys** the window and its UI state; the backend keeps running.
* Single instance: a second launch signals the running app (named mutex + event in `Local\`) to show its window and exits. `--reset-to-stock` runs before that check.
* Own title bar with native caption hit-testing (Snap Layouts keep working), Mica on Windows 11 22H2+ (build ≥ 22621), dark DWM frame regardless of the system theme. The tray menu is a Win32 popup owned by an activatable window (so it stays above the taskbar over borderless games), positioned inside the monitor's work area and themed dark.
* **WebSocket API:** `127.0.0.1` only, ephemeral port; any handshake with an `Origin` header is rejected; `Authorization: Bearer <token>` with a constant-time compare (256-bit token, new at every start, written with the port to `api.json`); 64 KiB messages; per-connection rate limit; allowlisted actions only (`subscribe_telemetry`, `apply_profile` by id, `reset_to_stock`, `toggle_overlay`, `cycle_overlay_mode`, `cycle_overlay_preset`, `start_benchmark_capture`, `stop_benchmark_capture`, `toggle_benchmark_capture`, `list_profiles`). `state_sync` carries `profiles_rev`, which changes whenever `list_profiles` would return a different list (the card's family becomes known, a profile is saved or deleted); the plugin asks for the list again when it changes. A client that falls behind the event stream gets the current `state_sync`. Later protocol versions only add to version 2, so the plugin accepts any version from 2.
* **Stream Deck.** The installer places two packages with the same plugin ID and version beside the desktop executable, plus a standalone MK.2 profile. Both packages and the desktop update check use the independent version in `apps/streamdeck-plugin/version.txt`. Only the combined package declares an auto-installed profile. Upgrades use the plain package. Later imports open the standalone file with Stream Deck.
  * **Profile keys.** New fixed keys and the starter profile resolve Favorite 1 on each press and request Stock if the slot is empty. Regular favorite keys stay inactive when unassigned. Current profile is read-only. Cycle profiles advances from the active ID in list order through selected favorites, Stock, saved profiles and compatible presets. It resolves direct selections against the latest profile list, skips unavailable IDs and duplicates, and requires two distinct available choices. It does nothing during benchmark or stress jobs.
  * **Switching feedback.** While a cycle request is pending, the plugin ignores further profile presses and animates the pressed key locally. Success requires both a positive reply and a confirmed matching active ID (including Stock). Errors, disconnects, unknown state and a 30-second timeout end the animation without success. Both live modes require the additive API v2 `profile_known` flag. Missing service state and apply mismatch show Unknown and block cycling.
  * **Connection.** The app checks the Windows file association and the installed plugin manifest on page entry and client changes. Only Stream Deck installs or upgrades the plugin, after confirmation. The plugin reads the port and token from `api.json` on each connection attempt, uses API v2 without Origin or redirects, and retries with backoff. It drops outstanding actions on disconnect. The server pushes overlay mode and layout, active profile, favorites and capture state.
  * **Overlay.** The visibility key requests `cycle_overlay_mode` (Off → In games → Always on → Off). Each key can pass one optional `skip` value of type `OverlayVisibilityMode`. The backend advances from its current mode under the settings lock, skipping the excluded mode even when another control changed visibility. The keyboard shortcut stores its own cycle in `overlay_shortcut` and defaults to switching between Off and the last enabled mode. The tray, sidebar and `toggle_overlay` always use that default.
  * **Sensors.** The sensor key defaults to Bottom. Top and Bottom place the graph between the name and value at the same height. Middle centers the value over the graph, which reaches from under the name to the bottom; the value has a dark outline where the graph passes behind it. All three share the same sensor label size. Values share a maximum size and shrink to fit longer readings. A visible custom title takes precedence. The sensor key retains up to 60 seconds of timestamped telemetry, plots the selected 15, 30 (default) or 60 second window and stores optional graph limits by sensor in its own Stream Deck settings. Only the graph is clipped. Auto uses the recent sample range with a minimum span, or 0 to 100 for percentages.
  * **Configuration.** The inspectors use inline choices. Editing a setting never triggers tuning. Only a profile key press requests an apply or reset. The profile picker requests custom profiles and the same preset family as Tuning. The desktop setting controls session or everyday apply. Stock is a separate reset.
* Sensor keys keep up to 32 real samples per visible key. A change of reading, missing sample or disconnect clears the trend. Percentages use 0–100 and other graphs scale to recent values. Native titles take precedence over automatic labels. The category mark comes from the desktop app icon.
* Overlay visibility, the active profile and capture state are owned by the backend and broadcast to the UI, tray and WebSocket clients; hotkeys, tray, UI and Stream Deck call the same backend actions.
* Favorites: up to 3 starred profiles in fixed slots (sidebar, tray menu, optional hotkeys). Choosing one is an explicit everyday apply.

## Overlay

* Window styles `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, without `SetLayeredWindowAttributes` (DirectComposition owns alpha; `WS_EX_LAYERED` is needed for cross-process click-through). Per-Monitor DPI Aware v2; the window is sized tightly around the HUD, never full screen.
* Swapchain: `IDCompositionDevice` + `CreateSwapChainForComposition`, `FLIP_DISCARD`, premultiplied alpha, 2 buffers, frame-latency waitable object with max latency 1; Direct2D/DirectWrite drawing.
* Independent Flip (MPO) is a goal, not a guarantee. When the game falls back to `Composed: Flip`, the Overlay page shows the measured mode and suggests dock mode or a lower graph cadence, but only when the game could have had Independent Flip (a game window covering a whole monitor, in front). Exclusive-fullscreen games don't show the overlay.
* Cadence: text 2–4 Hz; frame-time graph 60/30/15/4 Hz while visible; the present loop drops to 2–4 Hz with the graph hidden and stops with the HUD hidden. The graph keeps about 300 samples and draws a per-column min/max envelope so single-frame spikes survive.
* Presets: "Classic Compact" (vertical corner card) and "Top Bar" (horizontal strip, floating pill or flush). No pure white text (HDR/OLED); OLED pixel shift on by default; capture exclusion (`WDA_EXCLUDEFROMCAPTURE`) is opt-in. Every Overlay-page change edits the selected layout; a built-in preset that differs from the shipped one shows **Edited** with a **Reset** button beside the layout choices.

## Benchmark and stress test

The orchestrator (`crates/bench-engine`) is straight-line code over three traits (`BenchService`, `BenchEnv`, `WorkloadHost`), so the whole state machine runs in tests on a virtual clock. The desktop backend runs one job at a time on its own thread; while it runs, applies from the UI, WebSocket, hotkeys and tray are refused, "Reset GPU to Stock" aborts the job and then resets (the job may apply nothing after the reset was chosen, its restore included), and quitting aborts and restores first. If the tuning changes behind the job's back (the jump list task or the CLI), the run's read-back notices that the service no longer records the profile under test: the run is discarded and the queue pauses (a stress test ends without a result) without restoring anything over the user's change.

* **Modes.** A: in-game capture (PresentMon frames of the tracked game + 4 Hz telemetry), started by hotkey, WebSocket or button; 30/60/120 s or until stopped. Without a queue the same trigger records a quick capture of whatever is applied. B: `millivolt-bench.exe` (DX12 first with Vulkan fallback, NVIDIA adapter only, renders 2560×1440 off-screen at an uncapped rate, FXC shader compiler, fixed seed): Phase 1 seeded 100–800 ms load steps, Phase 2 sustained heavy load (selected scene, compute pass, 64 MiB copy per frame), each with a deterministic integer calculation check against a CPU reference. It's an efficiency and screening benchmark, not proof of stability.
* **Workload selection.** The desktop starts the child with `--cold-current-visible` by default, `--cold-current` for background runs and no arguments for legacy Classic queues. It never passes an asset path. The child's `Ready` event identifies the scene. The engine refuses a mismatch before warm-up or measurement. Missing scene fields in old messages, queue definitions and stress records mean Classic. Each queue compares profiles within one scene. Session history, stress records and built-in benchmark exports identify it.
* **Cold Current.** The child unpacks the embedded route once before reporting ready. Heavy frames render a 16-second loop with 960 camera poses, a shadow pass, four-sample HDR geometry and post-processing. The renderer selects the pose by elapsed time and renders uncapped. The route restarts at each measured phase and at the start of each stress minute. Cold Current draws every frame of every load, so the scene never pauses. Light frames (benchmark load steps, the stress test's load steps and light load) render it at a third of the width and height (`LIGHT_DIVISOR`, 853×480), each size with its own render targets, so a light frame costs a fraction of a heavy one. Game-like frames render it at full size, evenly paced, and each hold sets the pace (`COLD_CURRENT_GAME_LIKE_US`) instead of a raymarch step count. Classic keeps the original raymarched SDF for every load. Both keep the same check kernel, memory transfers and light bursts. Both were measured on the reference card against Classic's loads (`route_check::nvidia_loads`, see hardware-notes). Auto-tune will use background Cold Current.
* **Cold Current window.** In visible mode the child opens its own window (`millivolt-win32::bench_window`, a plain top-level window on its own message thread) and presents into it with a wgpu surface, straight from GPU memory. Nothing is copied back to the CPU or sent over a pipe.
  * Presentation runs at up to 60 frames per second between workload frames, independent of the uncapped load. It prefers Mailbox, then Immediate, then Fifo, with a maximum frame latency of 2. One pass letterboxes the latest Cold Current picture (full or light size, scaled to fit) into the window and encodes it to sRGB.
  * The scene moves in every load. Light frames render at the light size, so they show it softer. To keep the switch between sizes small, the post pass measures its ambient-occlusion and bloom reach in full-size pixels (full-size frames read the same texels as before), and the window scales the light-size picture up with a Catmull-Rom bicubic filter.
  * The header (logo, scene, profile, **Fullscreen**, **Hide window**, **Stop**), the status strip (Workload FPS, GPU temp, Power, Clock, Voltage cap, progress, phase, time left) are painted by `millivolt-overlay::bench_hud` with Direct2D and DirectWrite on a WARP (software) device, on their own thread, at most four times a second plus on hover and resize. The image is premultiplied BGRA, uploaded as one texture and blended in sRGB. Software drawing keeps the text independent of the card under test.
  * Millivolt sends the readings and progress as `WorkloadCommand::Hud` and the window state as `WorkloadCommand::Window`; the child reports `WorkloadEvent::Window` and `WorkloadEvent::StopRequested`. The stdin reader hands window and HUD commands to the display beside the load. The desktop keeps the window's position, size, fullscreen and visibility across the per-run processes of a job, and opens each new job's window shown.
  * Close (×) and **Hide window** hide the window; the test carries on, and Millivolt's **Show window** brings it back. A hidden or minimized window keeps drawing the same picture off screen, so hiding never changes the load a benchmark measures. **Stop** in the window ends the test like **Stop** in Millivolt. `F11` switches borderless fullscreen and `Esc` leaves it.
  * Display problems never fail a test: the presentation work runs in wgpu error scopes, and a failure only stops the picture. **Run in background** (chosen before the start) creates no window and no presentation work. The display adds work, so compare like modes; history and exports name the mode.
* **Order.** Round-robin by run (`Stock, A, B, Stock, A, B, …`) so drift spreads over all profiles; Stock is always measured first.
* **Reference curve** captured once if the service has none: reset to stock, wait until idle (median usage ≤ 15 % over 10 s) and cool (≤ 60 °C or no longer falling); an idle card is captured after 3 minutes even if warm, a busy one pauses the queue.
* **Thermal equalization** (Mode B): unscored heavy warm-up until the temperature moves ≤ 1 °C over 60 s (45–240 s; runs that hit the cap are marked "not settled").
* **Run lifecycle:** in-flight marker in `queue.json` (before the apply, so a crash during the apply belongs to the run) → apply as `Session` → measure → 3 s settle → driver-reset check → read-back (`VerifyActiveTuning`) → commit. A failed read-back retries the run once, then marks the profile Unstable; data from a run whose read-back failed is never stored.
* **Unstable:** lost device, a calculation mismatch, a driver reset since the run started (also when the run produced no frames because the game hung), a crashed game (the user confirms), two runs without a result, or an unexpected restart. The profile's remaining runs are skipped; every completed result is kept. A run without data and without a sign of instability is discarded and repeated; so is a game capture whose frames stop for more than 2 s or cover less than 80 % of it. When a queue ends, the earlier tuning is not put back if it has the same curve and memory as a profile the queue marked Unstable: the card stays at stock and the notice says why.
* **Restarts.** An unfinished queue becomes a paused session at the next start. A run whose result was already saved is kept once and the queue moves on. Same boot → discard the in-flight run, or Unstable if the service saw a driver reset since. After a reboot → discard if the previous boot ended in a clean Windows shutdown, otherwise Unstable. The tuning from before the queue is put back right away, so a tested profile never stays on the card while the queue waits; Resume applies each run's profile again, Finish keeps the results.
* **Analysis:** means over runs; noise threshold max(1.5 %, 2 × pooled run-to-run CV), or 3 % with a "low confidence" note when no profile has two runs. Clock stretching (clock ≥ Stock − 1 % but FPS below Stock beyond noise) and memory regressions (higher memory offset scoring lower on the same curve) are hints, never verdicts. NVIDIA has no effective-clock reading, so it is always `None`.
* **Export:** JSON (session plus every run's frames and telemetry) and CSV (formula-guarded cells), default `Documents\Millivolt Benchmarks\`.
* **Stress test:** one profile as `Session` for 10, 30 or 60 minutes, including the benchmark Stock baseline. A Stock session resets the curve and memory without clearing the saved everyday profile. Stock results have no **Use as everyday profile** action. Every minute repeats 25 s sustained load, 10 s seeded load steps, 10 s light frames in 30 ms bursts with 20 ms gaps (holds the top clock at well below full power) and 15 s of game-like load: frames paced at 250 FPS that also copy 64 MiB, in rising holds of 96, 112 and 128 raymarch steps (8, 3.5 and 3.5 s), so the driver walks the clock down from the top into the medium range, where an undervolt's lower curve points run, and back up; the minute then starts again with a jump to full load. The calculation check is read every 5 s, driver resets are checked every minute and at the end, then a read-back. Fails on a lost device, a workload crash or hang, a driver reset, a calculation mismatch or a failed read-back. A failed test never puts the failed settings back: if the everyday or until-reboot profile has the same curve and memory, the card is left at stock, and the app offers **Turn off everyday profile**. It screens for profiles that fail quickly; it does not prove a profile will survive every game, and the page says so (see [hardware-notes.md](hardware-notes.md#how-unstable-undervolts-fail)).
