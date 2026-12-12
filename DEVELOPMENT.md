# Millivolt — Developer Setup Guide

One-time prerequisites and daily commands for building Millivolt on a fresh Windows 10/11 (x64) machine.

How the parts fit together and the rules every change keeps: [docs/architecture.md](docs/architecture.md). What was verified on real hardware and in upstream code (and what is still open): [docs/hardware-notes.md](docs/hardware-notes.md); add to it whenever you verify something new.

## 1. One-Time Machine Prerequisites

1. **Visual Studio Build Tools (MSVC C++ linker & Windows SDK)**
   * Install **Build Tools for Visual Studio** (or Visual Studio Community) and select the **Desktop development with C++** workload (with recommended components, including the Windows 10/11 SDK).
   * Quick CLI install (elevated PowerShell):
     ```powershell
     Start-Process -Wait -FilePath "C:\Program Files (x86)\Microsoft Visual Studio\Installer\setup.exe" -ArgumentList @(
       "install",
       "--channelUri", "https://aka.ms/vs/18/stable/channel",
       "--productId", "Microsoft.VisualStudio.Product.BuildTools",
       "--installPath", "C:\BuildTools",
       "--add", "Microsoft.VisualStudio.Workload.VCTools",
       "--includeRecommended",
       "--passive",
       "--norestart"
     )
     ```
   * This is required once per dev machine so Rust's `x86_64-pc-windows-msvc` target can link native Windows binaries (including the desktop app's embedded icon resource) and PresentMon `.lib` files. End users installing Millivolt do **not** need this.
2. **Rust (`rustup`)**
   * Install from https://rustup.rs/ (choose the default `x86_64-pc-windows-msvc` host).
   * The exact toolchain version and components (`rustfmt`, `clippy`) are pinned in [`rust-toolchain.toml`](rust-toolchain.toml) and auto-installed by `rustup` on the first `cargo` run.
3. **Git**
   * Configure repository-local identity (never rely on fallback identities):
     ```powershell
     git config --local user.name "<your-github-name>"
     git config --local user.email "<your-github-email>"
     git config --local user.useConfigOnly true
     ```
4. **Node.js 24 LTS (Stream Deck plugin and installer)**
   * Required for `apps/streamdeck-plugin` and the installer. The desktop app (`apps/desktop`) is pure Rust (GPUI) and builds with `cargo` alone.

## 2. Build & Quality Gates (No GPU Required)

All unit tests run against deterministic mocks, so no GPU, driver or service is needed. These are the quality gates every change must pass:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

`.github/workflows/ci.yml` runs the first three on every push to `main` and every pull request (Windows runner, no GPU).

The Stream Deck gates run in CI and in the installer build. To run them separately:

```powershell
Push-Location apps/streamdeck-plugin
npm.cmd ci --ignore-scripts
npm.cmd run check
npm.cmd run pack
npm.cmd run pack:profile
Pop-Location
```

`check` runs TypeScript, ESLint, the build and Node tests against mock loopback servers. `pack` writes the plugin to `dist/` and `pack:profile` writes the combined package to `dist/with-profile/`.

**Plugin version.** Both manifests and the desktop update check read `apps/streamdeck-plugin/version.txt`. The first public plugin is `1.0.0.0`. Increase the four-part version when shipping plugin changes, independently of Cargo. Check both packed manifests before release. Stream Deck skips equal or older versions, so a tester on `1.0.0.12` keeps that preview. Use a clean Windows account to test the first public package.

**Starter layout.** Export a new Millivolt profile from the MK.2 in Stream Deck, check that it contains only Millivolt actions and portable settings, then put it in `apps/streamdeck-plugin/profiles/Millivolt.streamDeckProfile`. Clear the device UUID and remove test titles. The installer stages both variants plus the same standalone profile. Verify the combined package on a clean install and **Import profile** after a plugin-only install. Upgrades use the plugin-only package.

Run the desktop app without the service or hardware (mock service + animated mock telemetry):

```powershell
.\target\release\millivolt.exe --mock
```

Mock mode keeps its own settings and layouts in `%LOCALAPPDATA%\Millivolt\mock\`, so it never changes your real configuration. Quit the regular app first: only one Millivolt runs at a time, and a second launch just shows the running one.

## 3. Local Hardware Service Testing

1. Build the service (`cargo build --release --workspace`). The install script downloads the pinned `simple-nvidia-undervolt.exe` (`v1.0.10`, SHA-256 `9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40`) into `target\installer\cache\` (shared with the installer build) and refuses it if the hash differs; `-TunerExe <path>` uses a copy you already have.
2. **Install & start the service (elevated PowerShell):**
   ```powershell
   .\tools\dev-install-service.ps1
   ```
   This creates `%ProgramData%\Millivolt` with protected DACLs (SYSTEM and Administrators full control, Users read and execute, inheritance off), verifies the tuner binary's SHA-256 (the service runs only vetted binaries), and registers `MillivoltHwService` as `LocalSystem`.
3. **Interact as a standard (non-elevated) user:**
   ```powershell
   .\target\release\millivolt-cli.exe service-state
   .\target\release\millivolt-cli.exe status
   .\target\release\millivolt-cli.exe presets --filter rtx50
   .\target\release\millivolt-cli.exe reset
   ```
4. **Clean uninstall (elevated PowerShell):**
   ```powershell
   .\tools\dev-uninstall-service.ps1
   ```

## 4. Components Manifest & Signing Key

`hw-service` installs only components listed in [`components-manifest.json`](components-manifest.json), and only when `components-manifest.json.minisig` verifies against the public key compiled into the service (`crates/shared/src/manifest_key.rs`).

* **Release keys (since 2026-12-10).** `MANIFEST_PUBLIC_KEYS` holds the two post-quantum SLH-DSA release keys (primary `3061EDD1B1013C1F`, backup `3759A8F846FCAD6B`) and `MANIFEST_KEY_IS_DEV = false`. The primary's private key is `%USERPROFILE%\.millivolt-release\millivolt-primary.key` (the default of `tools\publish-manifest.ps1`); the backup's is stored offline elsewhere. Both are passphrase-encrypted and never committed. The old development key (`%USERPROFILE%\.millivolt-dev\manifest-dev.key`) no longer verifies anything; `manifest-tool keygen` can still create one for experiments.
* **Creating release keys (done 2026-12-10; repeat only to replace a key):** create **two** release keypairs offline with the official minisign CLI (`winget install jedisct1.minisign`), each with its own strong passphrase:
  ```powershell
  minisign -G -p millivolt-primary.pub -s <offline folder>\millivolt-primary.key
  minisign -G -p millivolt-backup.pub  -s <another place, e.g. a USB stick>\millivolt-backup.key
  ```
  **Do not pass `-E`:** release keys are post-quantum **SLH-DSA-SHA2-128s** keys (minisign 2's default, public key starts with `U0`; decided 2026-12-10). `-E` would create a classic Ed25519 key (`RW…`), which a release build refuses (test `compiled_in_keys_parse_and_release_builds_carry_a_backup_key`). The signature file keeps the name `components-manifest.json.minisig` (minisign's CLI would default to `.minisig2`). The winget package registers no `minisign` command; run it by full path (`%LOCALAPPDATA%\Microsoft\WinGet\Packages\jedisct1.minisign_*\minisign-win64\x86_64\minisign.exe`).
  Keep the primary for every release and the backup in a different place (each `.key` file is scrypt-encrypted; store the passphrases in a password manager). Put the second line of both `.pub` files into `MANIFEST_PUBLIC_KEYS` (primary first), set `MANIFEST_KEY_IS_DEV = false`, and re-sign the manifest: `tools\publish-manifest.ps1 -KeyPath <primary .key> -SkipUpload`. The service accepts a manifest signed by either key, so if the primary is lost, sign with the backup and name a new backup in the next release. The tests `repository_manifest_verifies_with_compiled_in_key` and `compiled_in_keys_parse_and_release_builds_carry_a_backup_key` fail until the committed manifest is signed by a compiled-in key and a release build carries both keys.
* **Tool** (`tools/manifest-tool`, dev only, not shipped):
  ```powershell
  cargo run -p millivolt-manifest-tool -- keygen                      # new dev keypair in %USERPROFILE%\.millivolt-dev
  cargo run -p millivolt-manifest-tool -- hash <file>                 # SHA-256 + size for a manifest entry
  cargo run -p millivolt-manifest-tool -- sign --key $env:USERPROFILE\.millivolt-dev\manifest-dev.key --manifest components-manifest.json
  cargo run -p millivolt-manifest-tool -- verify --manifest components-manifest.json
  cargo run -p millivolt-manifest-tool -- validate --manifest components-manifest.json   # schema only, no signature
  cargo run -p millivolt-manifest-tool -- set-component --manifest components-manifest.json --id <id> --version <v> --url <https url> --file <downloaded copy>
  cargo run -p millivolt-manifest-tool -- bump --manifest components-manifest.json --published-at 2026-12-10T12:00:00Z
  ```
  Bump `manifest_version` on every change: the service refuses a manifest whose version is not strictly greater than the highest one it has accepted (anti-rollback). Published manifests go to Millivolt's GitHub Releases as `components-manifest.json` + `components-manifest.json.minisig` (`releases/latest/download/`).
* `.gitattributes` keeps both files byte-exact (`-text`); a CRLF conversion would break the signature.

## 5. Building the Installer

1. Install portable NSIS once (no admin; pinned SHA-256): `.\tools\dev-install-nsis.ps1`
2. Build: `.\installer\build-installer.ps1` → `target\installer\Millivolt-Setup-<version>.exe`. The script builds the release binaries, fetches and hash-checks the pinned tuner, verifies the manifest, checks and packs the Stream Deck plugin, runs `makensis`, and prints the SHA-256 and size for a `millivolt_app` manifest entry.
3. The **Estimated space** total includes embedded files and selected downloads. The build reads PresentMon and both PawnIO sizes from the verified manifest. Installed packages may use additional space.
4. The installer is **not code-signed**, so Windows shows **Unknown publisher** and SmartScreen may warn.

Installer-side privileged steps are subcommands of the service binary (run elevated by the installer): `millivolt-hw-service setup storage | pre-uninstall | remove-data [--keep-logs]`. `millivolt.exe --quit` asks a running app to exit. Optional components install through the service: `millivolt-cli components status | install <id> [--wait] | install-cpu-sensors [--wait] | rollback <id> [--wait] | remove <id> [--wait] | refresh [--wait] | auto-update on|off` (`remove` takes `pawnio-modules`, `pawnio-driver` or `presentmon-service`; `install-cpu-sensors` installs the PawnIO driver if needed, then the modules). With auto-update on (the default), the service also checks for a newer signed list by itself (after start, logon and resume, at most hourly) and installs tuner and PawnIO-module updates without a click; with it off, it checks only when asked.

Uninstall closes the desktop and uses `millivolt-cli components remove <id> --wait` for selected shared components while the service is running. If removal fails, the wizard points to Windows Settings and continues removing Millivolt. Silent uninstall preserves shared components and optional data. To check the options page without removing anything, cancel before confirming **Uninstall**.

Every shipped `.exe` carries a Windows version resource (product name "Millivolt", file description, product and file version from `[workspace.package]`), written at build time by `crates/build-support`; Windows shows it in the file's Properties and in Task Manager. A new shipped binary calls `millivolt_build_support::embed_version_resource` from its `build.rs`.

## 6. Keeping Components Up to Date & Releasing

Everything except signing is automated. The signing key stays on your PC; no workflow ever sees it.

**Upstream updates** (simple-nvidia-undervolt, PresentMon, PawnIO setup, PawnIO modules):

1. `.github/workflows/upstream-watch.yml` runs daily (and on demand). [`tools/update-manifest.ps1`](tools/update-manifest.ps1) asks the GitHub API for each project's latest release, downloads the asset, checks its size and SHA-256 against GitHub's digest and its Authenticode signer against the current entry, then edits the manifest through `millivolt-manifest-tool` and bumps `manifest_version`. It opens (or updates) one pull request on `bot/upstream-manifest` with a review checklist. Run it locally with `.\tools\update-manifest.ps1` (report only) or `-Write`.
2. Review the upstream changes, merge, and pull.
3. `.\tools\publish-manifest.ps1 -KeyPath <your key>`: validates, makes sure `manifest_version` is newer than the published one (if two merged pull requests used the same number, it raises it, as long as your checkout is not behind `origin/main`), signs (asks for the passphrase), verifies with the compiled-in key, uploads the pair to the newest release and reads it back. `-TestLocally` (elevated) first checks that the installed service adopts it. Commit the new `.minisig` through a pull request (the script prints the commands).
4. Users' services pick it up on their next check (after start, logon or resume, at most hourly). With auto-update on, tuner and module updates install by themselves; PresentMon and the PawnIO driver get a badge and wait for a click.

**Millivolt releases:**

1. **Release notes.** Write `release-notes/X.Y.Z.md` (the GitHub release text) and the same text at the top of `CHANGELOG.md` under `## X.Y.Z - YYYY-MM-DD`, with headings one level smaller (`###` instead of `##`). Use the patch-notes format: for a larger release a one-line summary, `Highlights`, sections by area, then `Fixes`; for a small one only the matching section(s). Each bullet is `**Title** — what it does`, in present tense, for users. The notes describe the change from the previous *published* version, not every commit in between. No `#` title: GitHub shows "Millivolt X.Y.Z". `.\tools\check-release-notes.ps1 -Version X.Y.Z` checks that both exist and match. Until release day the changelog heading may say `## X.Y.Z - Unreleased` (`new-release.ps1` fills in the date), and a `<!-- DRAFT … -->` line keeps unfinished notes from shipping.
2. `.\tools\new-release.ps1 -Version X.Y.Z` (on `main`, notes may still be uncommitted): checks the notes again, sets `version` in `[workspace.package]` (Cargo.toml) and Cargo.lock, and commits `chore(release): vX.Y.Z` on a new `release/vX.Y.Z` branch. Push it, open a pull request and merge it. Then, on an up-to-date `main`, `.\tools\new-release.ps1 -Version X.Y.Z -Tag` checks the merged version and notes and creates the tag; `git push origin vX.Y.Z`.
3. `.github/workflows/release.yml` checks the tag matches the version and the notes match the changelog (a release without notes stops in seconds), runs the quality gates, builds the installer, creates a **draft** release with the installer, the current signed manifest pair and the notes as its text, and opens a pull request pointing the `millivolt_app` entry at the new installer.
4. Test the draft's installer, merge the PR, pull, then `.\tools\publish-manifest.ps1 -KeyPath <your key> -Tag vX.Y.Z -PublishRelease`: it signs, uploads the list to that draft and publishes it as latest. Always pass `-Tag`: without it the script picks the newest release, which can be a pre-release. Users' services download the installer and the app offers "Install now".

`main` takes changes only through pull requests and can't be force-pushed or deleted (repository ruleset "main"; merging your own pull request needs no review). One-time repository setting for both workflows: Settings → Actions → General → Workflow permissions → "Allow GitHub Actions to create and approve pull requests". Releases are not code-signed.

## 7. Benchmark

The orchestrator (`crates/bench-engine`) runs inside the desktop backend; the Mode B workload is a separate headless process, `millivolt-bench.exe` (`crates/bench-workload`), that the app finds next to `millivolt.exe` (dev fallback: `target\release` or `target\debug`).

```powershell
cargo build --release -p millivolt-desktop -p millivolt-bench-workload
.\target\release\millivolt.exe --mock      # Benchmark page with simulated telemetry and a simulated workload
```

In mock mode the workload never touches the GPU, the warm-up is capped at 20 s (the animated mock temperature never settles), and results go to `%LOCALAPPDATA%\Millivolt\mock\benchmarks\`. A mock in-game capture works too: the mock telemetry always "tracks" a game.

Live checks on a real NVIDIA card (manual, `#[ignore]`):

```powershell
cargo test --release -p millivolt-bench-workload -- --ignored --nocapture   # 3 s of heavy frames + calculation check
```

Real results live in `%LOCALAPPDATA%\Millivolt\benchmarks\`: `queue.json` exists only while a queue is unfinished (deleting it while the app is closed abandons the queue; the session stays as it was), `sessions\<id>\session.json` holds the results, `runs\<run>.json` the raw frames and 4 Hz telemetry of each run. Every apply during a benchmark is a `Session` apply through `hw-service`; the previous tuning comes back when the queue ends, is aborted, or is finished from the paused state.
