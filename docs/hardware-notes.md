# Hardware & Upstream Notes

What Millivolt relies on about upstream tools, Windows and NVIDIA hardware, and how each point was verified. Code depends only on behaviour listed here as verified; when you verify something new (in upstream source, official docs or on hardware), add it here with the evidence. See [architecture.md](architecture.md) for the design.

Reference machine: RTX 5070 Ti (MSI, 300 W limit), Ryzen 7 9800X3D, Windows 11 build 26300, NVIDIA driver 621.47 (`32.0.16.2147`) unless noted.

## simple-nvidia-undervolt (tuner)

Upstream: [vuplea/simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt), MIT, pinned at v1.0.10. Supports RTX 50 (Blackwell).

* **Release assets:** `simple-nvidia-undervolt.exe` (SHA-256 `9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40`) and `simple-nvidia-undervolt-profiles.zip` (`0f26f9d62e5f1ed369765475cb51018c7be7e246aef639153ea870783899dc5c`). The exe is **not Authenticode-signed**, so its manifest entry relies on the SHA-256 pin.
* **CLI** (`src/Program.cs`): commands `status`, `set-reference-curve`, `clear`; curve flags `--mv`, `--mhz`, `--mv-pct`, `--mhz-pct`, `--mv-offset`, `--mhz-offset`, `--peak-mv`, `--cap-points`, `--gpu <index|all>`; memory `--mem <MHz>`, `--mem-offset <MHz>`, `--mem-pct <%>`; also `--dry-run`, `--no-persist`, `--no-elevate`, `--silent`, `--in/out-tuning-file`, `--in/out-curve-file`. Exit code 0/1.
* **Machine-readable output:** `status --out-tuning-file <path>` writes JSON (curve points with `mv`, `offset`, `mhz`, plus `memoryOffset` in MHz); `set-reference-curve --out-curve-file <path>` writes the stock curve. The human-readable `status` block is never parsed.
* **Persistence:** without `--no-persist` the tool installs itself and a logon scheduled task named `simple-nvidia-undervolt`. With `--no-persist --no-elevate` it applies cleanly and creates no task, no Program Files copy and no UAC prompt (checked live: `schtasks /Query /TN simple-nvidia-undervolt` → not found). Millivolt always passes both; uninstall still removes that task in case the tool was used standalone.
* **Runs from Session 0 as SYSTEM:** `status`, an apply, the read-back and `clear` all succeeded from a `LocalSystem` service in Session 0 (2026-12-06), so no token tricks are needed on this driver.
* **Curve shape of a voltage cap** (`src/GpuTuning.cs` `BuildCurvePlan`/`CapShapeMhz`, `src/TuneRequest.cs` `DefaultCapPoints = 25`): every point above the cap is flattened to one clock, and a band of `--cap-points` points **below** the cap (default 25) gets the cap point's clock offset, so the clock doesn't fall back down a steep curve when the boost settles lower. Example, 840 mV / 2850 MHz on the reference card: +638 MHz on every point from 690 to 840 mV (800 mV runs 2513 MHz instead of 1875). Under light game load the card runs inside that band (see [How unstable undervolts fail](#how-unstable-undervolts-fail)).

## When the curve resets

Checked 2026-12-10 (Fast Startup off):

* **Reboot:** resets to stock.
* **Sleep (S3):** the curve **survives**. The service still re-applies the everyday profile after resume as a safety net (hibernate is untested).
* **Driver reload** (`pnputil /restart-device` on the GPU): resets to stock, and Windows logs no `Display`, `nvlddmkm` or `UserPnp` event for it, so it can't be detected from the Event Log.
* **Driver reset (TDR) under an undervolt:** the curve **stays applied** (2026-12-11).
* **Driver install:** logs `Microsoft-Windows-UserPnp` 20003 ("…add Service nvlddmkm for Device Instance ID PCI\VEN_10DE…"). Whether a driver update resets the curve was not tested; it restarts the device like a reload, so the service handles it the same way (read-back first).
* **Detecting a reload** (2026-12-12): `CM_Register_Notification` for the display-adapter interface (`GUID_DEVINTERFACE_DISPLAY_ADAPTER`) reports it, both from a SYSTEM process in Session 0 (a scheduled task as SYSTEM, the service's context) and in the user session. Sequence for one `pnputil /restart-device` on the RTX 5070 Ti, which took about 1.1–1.8 s: the NVIDIA adapter interface (`\\?\PCI#VEN_10DE&DEV_2C05…`) is removed, Microsoft Basic Display arrives, the device instance is enumerated and started (`CM_NOTIFY_ACTION_DEVICEINSTANCESTARTED`), Basic Display is removed, and the NVIDIA adapter interface arrives again about 1.9–2.2 s after its removal. Registering reports no event for adapters already present. The integrated AMD GPU and the Parsec virtual display adapter sent nothing. Whether a TDR also raises the arrival is untested; the read-back makes that harmless, because the curve survives a TDR. Checked end to end the same day with the service: with the everyday profile active, a restart left the card tuned again within 15 s (read-back found stock, the service applied the profile again); with a profile applied until reboot, the service showed Stock and applied nothing. The service recorded no driver-reset event (`Display` 4101 or `nvlddmkm` 13/14/153) for either restart; its last driver reset stayed at the earlier one.

## Driver resets

* System log providers: `Display` event 4101 (WDDM TDR warning) and `nvlddmkm` (event 153 "Error occurred on GPUID", 13 graphics exception, 14). The service subscribes to both with a 30 s debounce, so one hang that logs several events counts once.
* Every undervolt failure seen on the reference card logged **one `nvlddmkm` 153 and no `Display` 4101**, so listening to `nvlddmkm` is essential.
* `Display` 4127 (an informational "turn on Auto HDR" notice logged when a game starts) is not a reset and is not counted.
* The track record was checked live: 5 minutes of Hades II with the Balanced preset as the everyday profile were saved as 5 min of gaming; making 840 mV / 2850 MHz the everyday profile with the game open reset the driver about 3 s later (`nvlddmkm` 153), which that profile's record showed as "1 driver reset" with the date, and the service counted 1 of the 2 resets that turn on Safe Mode.

## How unstable undervolts fail

Measured on the reference card with custom caps at 2850 MHz, with the first version of the stress test (sustained load, seeded load steps, light frames in 30/20 ms bursts; no game-like part yet).

* **The failure is a cliff, not a slope.** 825, 830 and 835 mV failed with a driver reset within 2–4 s of heavy load, before the first calculation check; 840, 850, 875 and 900 mV passed 30 minutes, and 840 mV passed 60 minutes (720/720 checks). The app and desktop survived every reset. No calculation mismatch and no "fails after minutes" profile has been seen.
* **Lower caps ran faster.** 900 mV held ~2830 MHz at ~182 W; 840 mV held ~2852 MHz at ~161 W (less heat, more boost headroom).
* **A passing stress test is not proof.** 840 mV / 2850 MHz, 5 mV above the cliff, passed 60 minutes but hung Hades II's pause menu twice (once after 33 s). In the game the card ran in P0 at 2445–2557 MHz, 74 W, 27 % utilization: inside the band below the cap (about 800 mV at 2513 MHz), which the stress test never visits.
* **Visiting that band with the stress test's shader did not reproduce it.** A probe held the 840 mV profile in P0 at 2070–2857 MHz (paced frames at 250 FPS plus a 64 MiB copy), 90 s each at 2310/2400/2497 MHz, and jumped 17 times from ~2512 MHz to the cap: about 15 minutes without a failure, at more power than the game drew. So the game exercises something this ALU-heavy workload doesn't (other GPU units, the display/present path). Treat the stress test as a screen for gross instability, and leave headroom above any failure point (10–25 mV).
* **Where the driver puts the clock** (useful when designing loads): evenly paced frames with little memory traffic stay in P8/P5 below ~35 % utilization (about 1000–2000 MHz) and jump to P0 at the cap above it; uncapped bursts behave the same; paced frames **with** memory traffic stay in P0 at medium clocks (29–38 % utilization → 2070–2677 MHz on the 840 mV profile). Uncapped light frames keep the GPU 99 % busy at almost full power; 30 ms bursts with 20 ms gaps hold the top clock at ~150–165 W and 58 % utilization.
* **The game-like part** added to the stress test afterwards (frames paced at 250 FPS with a 64 MiB copy, holds of 96, 112 and 128 steps) stays in P0 at medium clocks. At stock it walks the clock 2827 → 2437 MHz over the 8 s hold, then 2625 and 2775 MHz, at 106–132 W and 30–38 % utilization, the same in every minute. It covers the band where Hades II ran, but the probes above suggest it will not catch that particular failure.
* The first one or two minutes of a stress test run 2–3 % slower than the rest, even on an idle machine (cause unknown).

## Telemetry

* **PresentMon:** pin ≥ 2.6.1 (API ≥ 3.4). The official `PresentMon-v2.6.1.msi` (SHA-256 `8638d2331265f7e2637ff96e648bed2134cba79f80fa85e40d48371584c7ade6`, signed by `Intel Corporation`) installs `PresentMonSharedService` and `PresentMonAPI2.dll`, whose path is in `HKLM\SOFTWARE\INTEL\PresentMon\Service\sharedMiddlewarePath`. Millivolt loads that DLL directly (no bundled loader), requires API 3.x with x ≥ 4, uses `PM_METRIC_PRESENTED_FRAME_TIME` (87) in dynamic queries and `PM_METRIC_BETWEEN_PRESENTS` (78, frame event) in frame queries. MIT-licensed. Silent install: `msiexec /i PresentMon-v2.6.1.msi /qn /norestart` (exit 0). The MSI refuses downgrades (`MajorUpgrade AllowDowngrades="no"`), so rollback is `msiexec /x {7D3635BD-4731-4157-A8CB-EFB02E029522}` then install the kept MSI.
* **PresentMon keeps stale stats for a hung game.** After a driver reset hung Hades II (not responding, no CPU time, GPU at 1 %), the dynamic query still reported 240 FPS while the per-frame query delivered nothing. Millivolt therefore drops the frame stats once the per-frame stream has been silent for 2 s.
* **NVML:** `nvmlDeviceGetFanSpeedRPM` exists and works (`nvmlFanSpeedInfo_v1`, version `12 | (1 << 24)`; 0 RPM at idle zero-fan). There is **no effective-clock API** in NVML (440 exports checked) and PresentMon's NVIDIA providers don't report one either, so effective clock is always `None` on NVIDIA. Any non-success NVML return is `None`.
* **PawnIO (CPU sensors):** `PawnIO_setup.exe` 2.2.0 (SHA-256 `1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032`, signed by `namazso.eu`) with PawnIO.Modules 0.2.12 (`release_0_2_12.zip`, flat; `AMDFamily17.bin` covers Zen 5, LGPL-2.1-or-later; `IntelMSR.bin` for Intel). The driver rejects a 1-byte-tampered module (`0x80090006`). On the 9800X3D (family `0x1A`, model `0x44`) it reads Tctl/Tdie, RAPL package power (first sample `None`) and clock. Setup: `-install -silent` exits 0 on a fresh install, **183** (`ERROR_ALREADY_EXISTS`, nothing changed) when the same version is installed, 3010 when a restart is needed. Installed version and quiet uninstall are in `HKLM\…\Uninstall\PawnIO` (`DisplayVersion`, `QuietUninstallString … -uninstall -silent`). Whether an older setup downgrades in place is unverified, so a rollback checks the installed version afterwards. The setup's source isn't public. PawnIO's registered uninstaller `C:\Program Files\PawnIO\uninstall.exe` is byte-identical to the setup of the installed version (2.2.0: same SHA-256 `1f519a22…`, checked 2026-12-12 on the reference machine), so the service removes PawnIO by running its own vetted copy of that setup with `-uninstall -silent`. Live on the reference machine (2026-12-12, PawnIO 2.2.0, Windows 11 26300, through Millivolt's **Remove**): the setup exited **0** within about 0.1 s with no restart needed. It removed the PawnIO device node, `C:\Program Files\PawnIO\` and the `Uninstall\PawnIO` key. It left the signed driver package in the driver store (`oem111.inf`, `pawnio.inf` 2.2.0) and the `PawnIO` kernel-driver service entry (demand start, stopped, not marked for deletion; with no device it doesn't load). Reinstalling with `-install -silent` afterwards exited 0, reused that package and read CPU sensors again.

## Overlay

Checked over Hades II (borderless DXGI, 360 FPS), 2026-12-06:

* Cross-process click-through **needs `WS_EX_LAYERED`** with `WS_EX_TRANSPARENT` on a DirectComposition window (without it, clicks were swallowed even with `WM_NCHITTEST → HTTRANSPARENT`). Don't call `SetLayeredWindowAttributes`.
* With the full style set the game stayed at **100 % `Hardware Composed: Independent Flip`** at 60 Hz and 4 Hz, for both presets and with capture exclusion, with no VRR flicker and no frame-time cost (P99 3.07–3.11 ms vs 3.08 ms baseline).
* Dark Win32 popup menus: `uxtheme.dll` ordinals 135 (`SetPreferredAppMode`, ForceDark = 2) and 136 (`FlushMenuThemes`), exported by ordinal only, present since Windows 10 1903. If either is missing the menu simply stays light.

## Updates and signing

* GitHub release downloads redirect (`302`) to `release-assets.githubusercontent.com` with a short-lived signed query; `objects.githubusercontent.com` is the older host. Both are allowlisted.
* Authenticode signers (`WinVerifyTrust` with whole-chain revocation): PawnIO setup → `namazso.eu`, PresentMon MSI → `Intel Corporation`, tuner → unsigned.
* Manifest signatures: minisign CLI 2.0.1 creates SLH-DSA-SHA2-128s keys by default (`U0…`; `-E` makes Ed25519 `RW…`). `minisign-verify` 0.3.2 verifies them (a key accepts only signatures of its own algorithm; the signature covers the SHA-256 of the file and the trusted comment) and `minisign` 0.11 signs with them; signatures are about 10.6 KB (`MAX_SIGNATURE_BYTES` is 16 KiB). The verifier was brand new when adopted; check upstream for fixes before each release.

## Benchmark workload

* `wgpu` 31.0.1 with features `std`, `dx12`, `vulkan`, `wgsl`. Its DX12 shader compiler defaults to Auto (static DXC → `dxcompiler.dll` on `PATH` → FXC); Millivolt sets FXC so nothing beyond Windows' `d3dcompiler_47.dll` is needed and `PATH` is never searched.
* On the reference card: ≈ 314 heavy frames/s at 2560×1440, 212–262 W of the 300 W limit, 2767–2790 MHz at stock, 100 % utilization, 0 calculation errors. At stock the top of the curve is limited by voltage, not power (heavy load stays below the limit).
* GPUI rebuilds its D3D11 session after a device loss and notifies every window; the benchmark job lives in the backend, not the window, so a window lost to a driver reset doesn't stop the queue. Checked live: a built-in benchmark run at 825 mV / 2850 MHz reset the driver within 2 s with the window open; the same app process kept running and responding, the profile was marked Unstable and the queue went on. A Mode A run where a driver reset hung the game kept the desktop and app alive, and the profile was marked Unstable rather than retried.
* Quitting Millivolt mid-queue aborts it and restores the earlier tuning; killing the app mid-run leaves the queue paused, and the next start offers Resume (the interrupted run is discarded and re-run). In that test the tested profile stayed applied until Resume; the next start now puts the earlier tuning back first.

## Windows behaviour

* **Clean shutdown vs crash after a reboot:** the service sets `shutdown_clean = false` at every start and `true` only in `SERVICE_CONTROL_PRESHUTDOWN`/`SHUTDOWN` (a plain service stop doesn't count), and publishes the previous value on the first start of a boot. Same boot vs reboot is decided from the boot time (`now − GetTickCount64`, which includes sleep; 10 s tolerance). Untested: Fast Startup keeps the tick count running, so a Fast Startup shutdown looks like the same boot.
* The service is installed as automatic start (not delayed), so it is running before the user signs in and sees the logon event.
