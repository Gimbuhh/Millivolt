# Millivolt — Developer Setup Guide

One-time prerequisites and daily commands for building Millivolt on a fresh Windows 10/11 (x64) machine.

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
4. **Node.js LTS (Milestone 7 / Stream Deck Plugin)**
   * Required only when building `apps/streamdeck-plugin`. The desktop app (`apps/desktop`) is pure Rust (GPUI) and builds with `cargo` alone.

## 2. Build & Quality Gates (No GPU Required)

All unit tests run against deterministic mocks (`AGENTS.md` §10.A):

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

Run the desktop app without the service or hardware (mock service + animated mock telemetry):

```powershell
.\target\release\millivolt.exe --mock
```

Mock mode keeps its own settings and layouts in `%LOCALAPPDATA%\Millivolt\mock\`, so it never changes your real configuration. Quit the regular app first: only one Millivolt runs at a time, and a second launch just shows the running one.

## 3. Local Hardware Service Testing (Milestone 1+)

1. Obtain the pinned `simple-nvidia-undervolt.exe` (`v1.0.10`, SHA-256 recorded in [`AGENTS.md`](AGENTS.md) §9 `V-6`) if not already present at `spikes\s1-tuner\downloads\simple-nvidia-undervolt.exe`.
2. **Install & start the service (elevated PowerShell):**
   ```powershell
   .\tools\dev-install-service.ps1
   ```
   This creates `%ProgramData%\Millivolt` with protected DACLs (`AGENTS.md` §4.C), verifies the tuner binary's SHA-256 (`H6`), and registers `MillivoltHwService` as `LocalSystem`.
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
