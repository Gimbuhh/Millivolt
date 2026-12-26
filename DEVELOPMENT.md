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
   * [`.cargo/config.toml`](.cargo/config.toml) links the C runtime statically (`+crt-static`), so the shipped programs run on a clean Windows without the Visual C++ Redistributable. Keep it: without it every program imports `VCRUNTIME140.dll`, and setup fails on PCs that lack the runtime (see hardware-notes).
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
4. **Node.js 24 or later (Stream Deck plugin and installer)**
   * Required for `apps/streamdeck-plugin` and the installer. The desktop app (`apps/desktop`) is pure Rust (GPUI) and builds with `cargo` alone.
   * Any Node.js from 24 on builds and tests the plugin (Node 26.15.1 passed `npm run check` on 2026-12-20). CI and the release workflow stay on Node 24, because Stream Deck runs the plugin on its own Node 24 (`"Nodejs": { "Version": "24" }` in the manifest; Stream Deck 8.0 ships Node 20 and 24). Keep the manifest and `@types/node` at 24 until Stream Deck ships a newer Node.

## 2. Build & Quality Gates (No GPU Required)

All unit tests run against deterministic mocks, so no GPU, driver or service is needed. These are the quality gates every change must pass:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
python -B -m unittest discover -s tools -p test_game_interaction.py
python tools/check_game_interaction.py
```

CI runs these gates on pull requests and pushes to `main`, building the five shipped executables for the import check. The release workflow checks `target/installer/stage` before uploading the installer. The checker uses Python 3.10+, Git and Visual Studio's x64 `dumpbin.exe` (on PATH or located through `vswhere.exe`). It reads the binaries without launching them.

If the [game interaction check](tools/check_game_interaction.py) fails, inspect the source line or trace the new import to the responsible crate and feature. Remove unnecessary access. For a legitimate dependency change, document the call path and why it complies in [the compatibility review](docs/anti-cheat.md), then request review of the narrow executable, DLL and symbol exception in the same PR. Never regenerate the baseline blindly. Keep direct game memory access, injection, hooks and simulated input out of Millivolt.

The Stream Deck gates run in CI and in the installer build. To run them separately:

```powershell
Push-Location apps/streamdeck-plugin
npm.cmd ci --ignore-scripts
npm.cmd run check:pack
Pop-Location
```

`check:pack` runs TypeScript, ESLint, one build and Node tests against mock loopback servers, then packages both variants. Use `check` for the checks alone. For a fresh build of just one package, `pack` writes the plugin to `dist/` and `pack:profile` writes the combined package to `dist/with-profile/`.

**Plugin version.** Both manifests and the desktop update check read `apps/streamdeck-plugin/version.txt`. The first public plugin is `1.0.0.0`. Increase the four-part version when shipping plugin changes, independently of Cargo. Check both packed manifests before release. Stream Deck skips equal or older versions, so a tester on `1.0.0.12` keeps that preview. Use a clean Windows account to test the first public package.

**Starter layout.** Export a new Millivolt profile from the MK.2 in Stream Deck, check that it contains only Millivolt actions and portable settings, then put it in `apps/streamdeck-plugin/profiles/Millivolt.streamDeckProfile`. Clear the device UUID and remove test titles. The installer stages both variants plus the same standalone profile. Verify the combined package on a clean install and **Import profile** after a plugin-only install. Upgrades use the plugin-only package.

Run the desktop app without the service or hardware (mock service + animated mock telemetry):

```powershell
.\target\release\millivolt.exe --mock
```

Mock mode keeps its own settings and layouts in `%LOCALAPPDATA%\Millivolt\mock\`, so it never changes your real configuration. Quit the regular app first: only one Millivolt runs at a time, and a second launch just shows the running one.

### Sharing build and review work

- Give each reviewer a distinct area. For a large audit, work in small batches and record findings, evidence and uncovered paths after each batch. If a usage limit interrupts the review, resume from that list.
- Use a focused test while iterating, for example `cargo test --locked -p millivolt-overlay --lib layout_tests`. Share the command, revision, local changes and result so another agent can tell what was tested.
- Choose one agent to run the full gates in order on the combined change. Cargo commands that share a build directory can wait on each other. Keep the warm target directory and avoid starting a second full build to get around a lock. If memory is tight, try `--jobs 4` on Clippy, test and build commands. This limits concurrent compilation, not test threads.
- Keep full logs under the ignored `target/` directory and share short summaries with the relevant failure lines. Check exit codes. Repeat checks affected by later edits and keep the installer rebuild and Sandbox requirements in AGENTS.md.

## 3. Local Hardware Service Testing

1. Build the service (`cargo build --release --workspace`). The install script downloads the pinned `simple-nvidia-undervolt.exe` (`v1.0.11`, SHA-256 `f77b9fe089f128002543a89594efff1924826a12c0cc3caa6f831925117c661f`) into `target\installer\cache\` (shared with the installer build) and refuses it if the hash differs; `-TunerExe <path>` uses a copy you already have.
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

1. Install portable NSIS 3.13 once (no admin; pinned SHA-256): `.\tools\dev-install-nsis.ps1`
2. Build: `.\installer\build-installer.ps1` → `target\installer\Millivolt-Setup-v<version>.exe`. The script builds the release binaries, fetches and hash-checks the pinned tuner, verifies the manifest, checks and packs the Stream Deck plugin, runs `makensis`, and prints the SHA-256 and size for a `millivolt_app` manifest entry.
3. The **Estimated space** total includes embedded files and selected downloads. The build reads PresentMon and both PawnIO sizes from the verified manifest. Installed packages may use additional space.
4. The installer is **not code-signed**, so Windows shows **Unknown publisher** and SmartScreen may warn.

Installer-side privileged steps are subcommands of the service binary (run elevated by the installer): `millivolt-hw-service setup storage | pre-uninstall | remove-data [--keep-logs]`. `millivolt.exe --quit` asks a running app to exit. Optional components install through the service: `millivolt-cli components status | install <id> [--wait] | install-cpu-sensors [--wait] | rollback <id> [--wait] | remove <id> [--wait] | refresh [--wait] | auto-update on|off` (`remove` takes `pawnio-modules`, `pawnio-driver` or `presentmon-service`; `install-cpu-sensors` installs the PawnIO driver if needed, then the modules). With auto-update on (the default), the service also checks for a newer signed list by itself (after start, logon and resume, at most hourly) and installs tuner and PawnIO-module updates without a click; with it off, it checks only when asked.

Uninstall closes the desktop and uses `millivolt-cli components remove <id> --wait` for selected shared components while the service is running. If removal fails, the wizard points to Windows Settings and continues removing Millivolt. Silent uninstall preserves shared components and optional data. To check the options page without removing anything, cancel before confirming **Uninstall**.

Every shipped `.exe` carries a Windows version resource (product name "Millivolt", file description, product and file version from `[workspace.package]`), written at build time by `crates/build-support`; Windows shows it in the file's Properties and in Task Manager. A new shipped binary calls `millivolt_build_support::embed_version_resource` from its `build.rs`.

### Installer tests in Windows Sandbox (default)

Use a Windows machine with Windows Sandbox enabled and `wsb.exe` available. In PowerShell from the repository root, set `$installer` to the local build or downloaded draft installer path. Compare the printed SHA-256 with the draft asset. If Sandbox is unavailable, record the skipped test and ask before installing on the host.

```powershell
# For an upcoming release, test a clean install and upgrade from GitHub Latest.
.\tools\sandbox\Test-Installer.ps1 -Installer $installer

# To repeat the v1.1.1 check after publication, specify its predecessor.
.\tools\sandbox\Test-Installer.ps1 -Installer $installer -UpgradeFrom v1.1.0
```

Use `-UpgradeFrom v1.0.0,v1.0.1` for several baselines or `-FreshOnly` for a quick check. The host verifies previous installers against GitHub's SHA-256 digests. The two v1.0 releases also need the x64 Visual C++ runtime, downloaded and signature-checked on the host and installed only in those guests.

Each scenario opens a new offline Sandbox with vGPU and clipboard disabled, read-only inputs and a separate writable results folder. The runner closes that instance on completion or after a ten-minute test timeout. Find each `report.txt` under `target\sandbox\<run>\<scenario>\`. Use `-PrepareOnly` to generate the configurations without starting Sandbox.

A pass checks the uninstall entry, five program versions on the candidate, automatic service startup, both plugin versions against this checkout, preservation of a synthetic settings file across upgrade and default uninstall, and removal of the programs, service and uninstall entry. The offline PresentMon warning is expected. This does not test settings migration inside the desktop app, shared components, or GPU behavior. Setup messages other than the PresentMon warning fail the test at once, with their text in the report.

For wizard changes, also run the installer interactively in a separate clean Sandbox. Check component defaults and size estimates, launch from Finish, inspect the upgraded settings in the app, and test **Select all** removal. Check that the program, service, shortcuts, settings, logs and benchmark data are gone. Use a separate guest for each upgrade baseline.

### Installer tests on GitHub (every release)

The release workflow runs the same checks on two clean GitHub runners, side by side: a fresh install, and an upgrade from the newest published release older than the candidate (`-UpgradeFrom previous`, which also works for Sandbox). Both end with a default uninstall. If either fails, nothing is attested or drafted. The report and, after a failure, the service log are in the job's output.

`Test-Installer.ps1 -OnRunner fresh|upgrade` installs directly on the PC it runs on, so it refuses to run anywhere except a GitHub-hosted runner.

| | GitHub runner | Windows Sandbox |
| :--- | :--- | :--- |
| Windows | Windows Server 2025, as an administrator with User Account Control off | Your Windows 11 |
| PresentMon | Downloaded and installed by setup, and its service has to run | Offline, only the warning |
| Visual C++ runtime | Preinstalled; the test hides it and checks that Windows can't load it | Not installed |

Neither has an NVIDIA card. The runner doesn't cover the wizard, the User Account Control prompt, SmartScreen, Windows 10 or the desktop app itself. Windows Sandbox stays required for a release.

## 6. Keeping Components Up to Date & Releasing

Everything except signing is automated. The signing key stays on your PC; no workflow ever sees it.

**Upstream updates** (simple-nvidia-undervolt, PresentMon, PawnIO setup, PawnIO modules):

1. `.github/workflows/upstream-watch.yml` runs daily (and on demand). [`tools/update-manifest.ps1`](tools/update-manifest.ps1) asks the GitHub API for each project's latest release, downloads the asset, checks its size and SHA-256 against GitHub's digest and its Authenticode signer against the current entry, then edits the manifest through `millivolt-manifest-tool` and bumps `manifest_version`. It opens (or updates) one pull request on `bot/upstream-manifest` with a review checklist. Run it locally with `.\tools\update-manifest.ps1` (report only) or `-Write`.
2. Review the upstream changes, merge, and pull. **A new simple-nvidia-undervolt can't go in alone:** the installer bundles the listed version, but the service accepts only the one built into it. Change `PINNED_TUNER_VERSION` and `PINNED_TUNER_SHA256` (`crates/tuner/src/lib.rs`), the copy in the `crates/shared/src/components.rs` test and both `tools/dev-*-service.ps1` scripts in the same pull request. CI doesn't run on the bot's pull request until you approve it there, so it doesn't show this. **A new PresentMon** needs its console program pinned too: change `CONSOLE_VERSION`, `CONSOLE_EXE`, `CONSOLE_SHA256` and `CONSOLE_SIZE` in `crates/hw-service/src/frame_capture.rs` (a test compares the version with the manifest), after checking the hash in the MSI against Intel's release and that its CSV columns are unchanged. Installed copies show no FPS on virtual displays between the PresentMon update and the Millivolt release with the new pin.
3. `.\tools\publish-manifest.ps1 -KeyPath <your key>`: validates, makes sure `manifest_version` is newer than the published one (if two merged pull requests used the same number, it raises it, as long as your checkout is not behind `origin/main`), signs (asks for the passphrase), verifies with the compiled-in key, uploads the pair to the newest release and reads it back. `-TestLocally` (elevated) first checks that the installed service adopts it. Commit the new `.minisig` through a pull request (the script prints the commands).
4. Users' services pick it up on their next check (after start, logon or resume, at most hourly). With auto-update on, tuner and module updates install by themselves; PresentMon and the PawnIO driver get a badge and wait for a click.

**Millivolt releases:**

1. **Archive the release plan** (releases with a `docs/planning/vX.Y.Z` folder), before the release branch merges into `main`:
   - Move what stays true into the documents that are kept current: design rules and behaviour into `docs/architecture.md`, verified facts into `docs/hardware-notes.md`, run evidence and the final state of the plan's release validation into `docs/hardware-records.md`, and decisions that exist only in the plan into `docs/decisions.md`.
   - Move the release to **Published** in the AGENTS.md roadmap in one or two lines. What was tested goes into `docs/hardware-records.md`.
   - Add a note at the top of the plan's README: `Archived at the vX.Y.Z release (YYYY-MM-DD). Not maintained; docs/architecture.md is binding.` Don't edit the folder after that.
   - Repoint links that send readers to the plan for rules or status (AGENTS.md, tool READMEs, code comments) to the current documents. Links that only give history can stay.
2. **Release notes.** Write `release-notes/X.Y.Z.md` (the GitHub release text) and the same text at the top of `CHANGELOG.md` under `## vX.Y.Z - YYYY-MM-DD`, with headings one level smaller (`###` instead of `##`). Use the patch-notes format: for a larger release a one-line summary, `Highlights`, sections by area, then `Fixes`; for a small one only the matching section(s). Each bullet is `**Title** — what it does`, in present tense, for users. The notes describe the change from the previous *published* version, not every commit in between. No `#` title: GitHub shows "Millivolt vX.Y.Z". `.\tools\check-release-notes.ps1 -Version X.Y.Z` checks that both exist and match. Until release day the changelog heading may say `## vX.Y.Z - Unreleased` (`new-release.ps1` fills in the date), and a `<!-- DRAFT … -->` line keeps unfinished notes from shipping. Read the README against the notes too: the script updates only its version line, not the text.
3. `.\tools\new-release.ps1 -Version X.Y.Z` (on `main`, notes may still be uncommitted): checks the notes again, sets `version` in `[workspace.package]` (Cargo.toml) and Cargo.lock, sets the version in the README's "This guide covers" line, and commits `chore(release): vX.Y.Z` on a new `release/vX.Y.Z` branch. Push it, open a pull request and merge it. Then, on an up-to-date `main`, `.\tools\new-release.ps1 -Version X.Y.Z -Tag` checks the merged version, README line and notes and creates the tag; `git push origin vX.Y.Z`.
4. `.github/workflows/release.yml` checks the tag matches the version and the notes match the changelog (a release without notes stops in seconds), runs the quality gates and the installer build side by side, tests the installer on GitHub (section 5), attests it, and once all of that passes creates a **draft** release with the installer, the current signed manifest pair and the notes as its text, and opens a pull request pointing the `millivolt_app` entry at the new installer. It restores the build cache that CI saves on `main`, so keep its build commands in step with `ci.yml`. To try a workflow change without publishing anything, start it by hand on the branch: `gh workflow run release.yml --ref <branch>`. That dry run tests the installer too, but skips the attestation, the release and the pull request.
5. Download the draft's installer and check its attestation: `gh attestation verify <installer> --repo Gimbuhh/Millivolt --signer-workflow Gimbuhh/Millivolt/.github/workflows/release.yml --source-ref refs/tags/vX.Y.Z` (exit code 0). Test it in Windows Sandbox (section 5), merge the PR, pull, then `.\tools\publish-manifest.ps1 -KeyPath <your key> -Tag vX.Y.Z -PublishRelease`: it signs, uploads the list to that draft and publishes it as latest. Always pass `-Tag`: without it the script picks the newest release, which can be a pre-release. Users' services download the installer and the app offers "Install now".

**Attestations** are signed, public and permanent: Sigstore's transparency log keeps them even if the release is deleted. Each one ties the installer's SHA-256 to this repository, the workflow, the commit and the tag. It isn't a code signature and says nothing about whether the program is safe. Releases up to v1.3.0 have none. If the workflow fails after the attestation, use **Re-run failed jobs**, which keeps the same installer.

**Workflow permissions and actions.** Every job across `ci.yml`, `release.yml` and `upstream-watch.yml` can only read the repository, except the dedicated writing jobs (`draft` and `attest` in `release.yml`, and `propose` in `upstream-watch.yml`). Those writing jobs compile nothing, run no third-party packages and use only GitHub's own actions. Keep it that way. Actions are pinned to a full commit SHA with the version in a comment on the same line. Dependabot proposes both together each month, but GitHub doesn't send vulnerability alerts for actions pinned this way, so don't leave its pull requests waiting. To add an action, take the SHA from its own repository: `gh api repos/<owner>/<repo>/commits/<tag> --jq .sha`.

`main` takes changes only through pull requests and can't be force-pushed or deleted (repository ruleset "main"; merging your own pull request needs no review). One-time repository setting for both workflows: Settings → Actions → General → Workflow permissions → "Allow GitHub Actions to create and approve pull requests". Releases are not code-signed.

## 7. Benchmark

The orchestrator (`crates/bench-engine`) runs inside the desktop backend; the Mode B workload is a separate process, `millivolt-bench.exe` (`crates/bench-workload`), running in its own Cold Current window by default or headless in background / Auto-tune mode, found next to `millivolt.exe` (dev fallback: `target\release` or `target\debug`).

```powershell
cargo build --release -p millivolt-desktop -p millivolt-bench-workload
.\target\release\millivolt.exe --mock      # Benchmark page with simulated telemetry and a simulated workload
```

In mock mode the workload never touches the GPU, the warm-up is capped at 20 s (the animated mock temperature never settles), and results go to `%LOCALAPPDATA%\Millivolt\mock\benchmarks\`. A mock in-game capture works too: the mock telemetry always "tracks" a game.

Mock jobs open no window. With a real job, check the Cold Current window:

- It follows the current profile, phase and readings. The scene keeps moving in every load, and light frames look slightly softer.
- `F11` and **Fullscreen** switch fullscreen, and `Esc` leaves it.
- Close (×) and **Hide window** hide the window without stopping the test. **Show window** on the Benchmark or Stress test page brings it back.
- **Stop** in the window ends the test and restores the previous settings.
- Between benchmark runs the window reopens where it was.

Repeat with **Run in background** enabled and check that history distinguishes the two runs.

Live checks on a real NVIDIA card (manual, `#[ignore]`):

```powershell
cargo test --release -p millivolt-bench-workload --bin millivolt-bench tests::live_workload_measures_and_passes_the_calculation_check -- --ignored --exact --nocapture
```

Real results live in `%LOCALAPPDATA%\Millivolt\benchmarks\`: `queue.json` exists only while a queue is unfinished (deleting it while the app is closed abandons the queue; the session stays as it was), `sessions\<id>\session.json` holds the results, `runs\<run>.json` the raw frames and 4 Hz telemetry of each run (compact JSON since v1.2.0; older indented files still load). Every apply during a benchmark is a `Session` apply through `hw-service`; the previous tuning comes back when the queue ends, is aborted, or is finished from the paused state.

### Cold Current scene prototypes

Blender 5.2.5 LTS is optional for development. Run these commands from the repository root in PowerShell to build the two sets, render their opening stills on the CPU and build the connected shot. The checks reopen each file to verify animation, shared geometry and the absence of external assets.

```powershell
$blender = "$env:LOCALAPPDATA\Programs\Blender Foundation\blender-5.2.5-windows-x64\blender.exe"
$hall = "target/cold-current/Induction Hall 02.blend"
$station = "target/cold-current/Glacier Station 02.blend"
$passage = "target/cold-current/Cold Current 01.blend"
& $blender -b --factory-startup --python-exit-code 1 -P tools/cold-current/hall.py -f 1
& $blender -b --factory-startup --python-exit-code 1 -P tools/cold-current/glacier.py -f 1
& $blender -b --factory-startup --python-exit-code 1 -P tools/cold-current/passage.py
foreach ($scene in @($hall, $station, $passage)) {
    & $blender -b --factory-startup $scene --python-exit-code 1 -P tools/cold-current/check_scene.py
}
```

Open a scene in Blender and press Space. The standalone shots run for eight seconds. The 16-second connected shot generates a station with a passable entrance and appends the local Induction Hall geometry. Rebuild the hall first after editing its generator. The combined file is self-contained once saved. Timeline markers flag the approach, transfer lock and hall reveal. F12 renders a frame with lighting and materials. Rebuilding replaces the generated scenes, so keep manual edits outside `target/`.

Put ffmpeg and ffprobe on PATH to render H.264 videos. The default preview uses 720p30 with up to 12 samples per frame. Use `--showcase` for 1080p60 at the scene's full sample count. Each showcase frame advances half a source frame. All editable scenes stay at 30 fps. Rendering uses OptiX when available and otherwise keeps the scene's CPU setting.

```powershell
& $blender -b --factory-startup $passage --python-exit-code 1 -P tools/cold-current/preview.py
& $blender -b --factory-startup $hall --python-exit-code 1 -P tools/cold-current/preview.py -- --showcase
```

Append `-- --check` to the first command or `--check` to the second to check frame times without rendering. Replace `--check` with `--verify` to recheck the finished file. The script checks resolution, frame timing and decoded frames before moving each video to `%USERPROFILE%\Downloads\Cold Current Demo Videos`. Rename an existing video before rendering the same preset again. After an interruption, repeat the command with the same scene, Blender version and preset to reuse completed one-second segments in the build folder. FFmpeg joins the segments without re-encoding.

### Cold Current on the DX12 software adapter

After building the connected shot, bake its evaluated meshes and inspect frames from the Rust example. Run from the repository root. The example uses only a DX12 CPU adapter and exits if one is unavailable.

```powershell
& $blender -b --factory-startup $passage --python-exit-code 1 -P tools/cold-current/export_scene.py
cargo test -p millivolt-bench-workload --example cold-current
cargo run -p millivolt-bench-workload --example cold-current -- 1 349 492 493 537 593 741 959
```

The exporter writes `target/cold-current/passage.ccz`. The example writes numbered 1280 by 720 PNGs alongside it. The route uses 960 poses at 60 Hz. Frames 492 and 493 straddle the room change. The lock remains visible throughout. The renderer records a 1536 by 1536 shadow map, four-sample HDR geometry and a final pass for contact shadows, glow and tone mapping. The lighting approximates the Blender scene. The hall shader integrates animated steam at the four vents instead of loading Blender volume meshes.

The example owns adapter selection, submission and image readback. The renderer takes a device, a decoded scene, a 16:9 extent and the output format. It records into a caller-owned encoder and target. Each frame copies its own camera and motion data in command order. Both rooms stay resident, with only the visible room and the transfer lock drawn. This keeps file I/O, decompression and image export outside the rendering passes.

Use `--1440p` for the benchmark resolution and `--batch` to submit up to four frames together. To check for stale camera or motion data, run the following from the root with Python 3. It compares all RGBA bytes via SHA-256 on the same adapter, including the room change, a short final batch and a return to the first frame.

```powershell
cargo build -p millivolt-bench-workload --example cold-current
python tools/cold-current/check_renderer.py
```

For a 16-second preview, run this from **Command Prompt**. Windows PowerShell 5.1 can corrupt a binary pipeline. The command streams RGBA directly to FFmpeg without saving intermediate frames. Create the demo folder first if needed.

```bat
cargo run -p millivolt-bench-workload --example cold-current -- --sequence --rgba | ffmpeg -n -f rawvideo -pixel_format rgba -video_size 1280x720 -framerate 60 -i pipe:0 -c:v libx264 -crf 15 -preset fast -pix_fmt yuv420p -movflags +faststart "%USERPROFILE%\Downloads\Cold Current Demo Videos\Cold Current 02 - wgpu 720p60.mp4"
```

#### Workload integration checks

The workload and its integration checks use the committed bake. Run the following check on the software adapter to exercise the workload's 1440p target and calculation counter with two intentionally incorrect reference words. It verifies the full, partial and skipped checks and clears the counter. It also draws the Cold Current window's picture off screen and checks that every load changes the scene, that a light-size frame looks like the full-size one and that the HUD is drawn. This check uses no NVIDIA adapter. The software-adapter checks take turns, because Microsoft's software renderer can crash when two of them render at once.

```powershell
cargo test --release -p millivolt-bench-workload --bin millivolt-bench route_check::software_route -- --ignored --exact --nocapture
```

The window check opens the real Cold Current window on the software adapter for about two seconds, presents into it, hides it and checks the reported window state. It uses no NVIDIA adapter.

```powershell
cargo test --release -p millivolt-bench-workload --bin millivolt-bench display::tests::software_window_presents_hides_and_reports -- --ignored --exact --nocapture
```

The load calibration runs on the NVIDIA card at its current settings and applies no tuning. For about four minutes it runs Classic's measured light and game-like loads for reference, then Cold Current's light sizes and game-like paces, and prints the settled clock, power and usage of each. Choose `LIGHT_DIVISOR` and `COLD_CURRENT_GAME_LIKE_US` so Cold Current matches Classic. `MILLIVOLT_LIGHT_DIVISORS` (default `4,3,2`) and `MILLIVOLT_GAME_LIKE_US` (default `6000,5000,4000,3000,2500`) change the candidates. Run it only with the maintainer's go-ahead.

```powershell
cargo test --release -p millivolt-bench-workload --bin millivolt-bench route_check::nvidia_loads -- --ignored --exact --nocapture
```

The following **manual NVIDIA check** uses the card's current settings. It runs a two-second warm-up and a single unscored 16-second route with the full integer check and 64 MiB copy on each frame. It never requests a tuning change. The reported intervals measure time between completed submissions, including CPU scheduling. No benchmark session is saved. Use the exact test filter to avoid starting other hardware tests.

```powershell
cargo test --release -p millivolt-bench-workload --bin millivolt-bench route_check::nvidia_route -- --ignored --exact --nocapture
```

The only generated scene asset in Git is `crates/bench-workload/src/cold_current/passage.ccz`. Rust embeds it in `millivolt-bench.exe`. A normal build needs no Blender installation or local bake. Keep editable Blender files, intermediate renders and videos outside Git. To update the bundled scene, review the exported preview, then copy `target/cold-current/passage.ccz` over the committed file and run the integration checks above. A change to the workload that materially affects scores needs a new scene identifier before release.
