# Millivolt — Instructions for AI Agents

Every AI coding agent working in this repository (Claude Code, Codex, Antigravity, Cursor and others) reads this file in full before planning or changing code. Claude Code loads it through `CLAUDE.md`.

This file holds only what agents need in every session: how to work, the scope, the roadmap and the few most important decisions. Everything else has one home, listed below. Don't copy it here, and keep this file short.

## Where things are written down

| Document | What it holds | How agents use it |
| :--- | :--- | :--- |
| [docs/architecture.md](docs/architecture.md) | Design rules, processes and trust boundaries, tuning, Safe Mode, updates, overlay, benchmark and stress test | **Binding.** Follow it. Propose a change in the plan, never deviate silently. |
| [docs/decisions.md](docs/decisions.md) | Why things are the way they are, by topic | Check it before changing behaviour (rule 11). |
| [docs/hardware-notes.md](docs/hardware-notes.md) | What was verified about upstream tools, Windows and NVIDIA hardware, with evidence | Code depends only on behaviour listed there as verified. |
| [docs/hardware-records.md](docs/hardware-records.md) | Run logs and measurement tables behind hardware-notes (live runs, milestone checks, installer checks), and what each release was tested on | Add long logs here and state the resulting fact in hardware-notes. Don't edit past entries. |
| [docs/planning/](docs/planning/) | Plans for coming releases, and archived plans | Read the plan of the release you work on. Archived plans are history. |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Building, quality gates, local service testing, manifest and signing keys, releasing | Follow its procedures. |
| [README.md](README.md) | What users are told, including code signing and the privacy statement | Keep it true when behaviour changes. |
| [CHANGELOG.md](CHANGELOG.md), [release-notes/](release-notes/) | Published release text | Written per release (see Releases below). |

When a design rule, a design point or a verified fact changes, update the matching document **in the same change**.

## Rules for agents

1. **The design rules in docs/architecture.md are non-negotiable.** These include no injection or hooks, least privilege, typed trust boundaries, never faking sensor data, and honest wording. If a task seems to need breaking one, stop and ask.
2. **Never guess upstream behaviour.** CLI flags, output formats, curve schemas, installer switches, register offsets and SDK semantics must be verified before code depends on them:
   - in the upstream source (shallow clones in the gitignored `_reference/` folder; see below);
   - in official documentation;
   - or on hardware.

   Record the result with its evidence in `docs/hardware-notes.md` (long run logs and tables go in `docs/hardware-records.md`). Anything not listed there as verified is a hypothesis. If reality differs from the design, stop and present options instead of inventing a workaround.
3. **Stay in scope.** Work on the release the maintainer names (see Roadmap). Don't start later items unasked.
4. **Quality gates** before reporting work as done:
   - `cargo fmt --all --check`;
   - `cargo clippy --workspace --all-targets -- -D warnings`;
   - `cargo test --workspace` (mocks only: no GPU, driver or service needed).

   For work split across agents, follow [Sharing build and review work](DEVELOPMENT.md#sharing-build-and-review-work). One agent runs the full gates on the combined change.

   Run the game interaction policy tests and release import check in DEVELOPMENT.md before release. Review new sensitive imports individually.

   For the Stream Deck plugin, also run `tsc --noEmit`, `eslint`, the plugin tests and `streamdeck pack`. Hardware tests are `#[ignore]` and run by the maintainer by hand. Report results honestly, including anything skipped or failing.
5. **Rebuild the installer** (`installer/build-installer.ps1`) after every change to shipped code, and report its path and SHA-256.
   **Run the full Windows Sandbox suite** for each release candidate, before every release, and whenever changes affect installation, upgrades, removal, service registration or permissions, runtime dependencies, or settings migration. Follow DEVELOPMENT.md section 5 for fresh install, upgrade and removal.
   Skip Sandbox for routine UI, application logic, tuning and benchmark changes that do not affect those areas. Documentation-only changes need neither an installer rebuild nor Sandbox. Keep the automated quality gates in rule 4.
   If a required Sandbox run is unavailable, report the gap. Always ask before testing on the host.

6. **Hardware safety.** Never deliberately cause a driver reset without the maintainer's go-ahead. That includes applying a profile expected to fail and running a stress test meant to fail. Every live Auto-tune run needs the maintainer's explicit approval. When you finish, leave the card at stock or at the profile it had before.
7. **Secrets.** Never handle the manifest signing keys or their passphrases. The maintainer signs with `tools/publish-manifest.ps1`, and the key never reaches CI. Never commit secrets, keys or personal data.
8. **Git.**
   - Commit, push or open pull requests only when asked.
   - `main` takes changes only through pull requests (repository ruleset). Work on a branch.
   - Never force-push or rewrite published history.
   - **Credit the agent.** A commit an AI agent writes has the agent as author, the maintainer (Gimbuhh) as committer, and a `Co-authored-by:` line for the maintainer. The approved agent emails are in the maintainer's Git identity rule: Claude `noreply@anthropic.com` and Codex `codex@openai.com`. An agent without a verified GitHub-linked email (Antigravity, for now) keeps the maintainer as author and adds a `Co-authored-by:` line naming the agent and model.
9. **Prefer event-driven code.** React to OS events, change notifications or user actions instead of adding timers or polling loops.
10. **Wording for users.** Short, plain, present tense. Name settings and buttons exactly as the UI shows them.
11. **Check the decisions first.** Before you change behaviour, read the matching section of [docs/decisions.md](docs/decisions.md). If the task goes against a decision there, stop and ask. Add new maintainer decisions to it in the same change.

## Most important decisions

The reasons, and all other decisions, are in [docs/decisions.md](docs/decisions.md).

- **The tuner is not ported.** The service runs the pinned, hash-checked simple-nvidia-undervolt, always with `--no-persist --no-elevate`. The service is the only persistence.
- **One driver reset under the everyday profile puts the card back to Stock.** Two turn on Safe Mode. A failed stress test never puts the failed settings back.
- **Auto-tune never settles on the last point that passed.** It keeps a margin above the voltage that failed.
- **Auto-tune runs unattended, but its result waits for one click.** After a reboot mid-search it waits for **Resume**.
- **Adaptive search is development-only.** Released versions use the default search.
- **No contact with GitHub until the user asks** when **Install vetted updates automatically** is off.
- **Function keys work as global shortcuts without a modifier**, with a note that games don't receive the key. F12 and Shift+F12 are refused, because Windows reserves them. Default shortcuts keep **Ctrl+Shift**.
- **The Stream Deck plugin's ID is permanent**, and the plugin has its own version sequence.

## Scope

- **Supported:** Windows 11 (primary) and Windows 10 22H2, x64, with a desktop NVIDIA graphics card supported by simple-nvidia-undervolt.
- **Best effort:** laptops with switchable graphics. The NVIDIA card may not drive the display, which affects the overlay and present-mode reporting.
- **Out of scope:** AMD or Intel GPU tuning, fan curves, Linux, ARM64.
- **Reference machine:** RTX 5070 Ti and Ryzen 7 9800X3D.
- **Visual language:**
  - Logo: a geometric `mV` ligature.
  - Palette: Alpine uses neutral dark or ivory light surfaces, Glorp (green, default), Blorp (blue) or Plorp (purple) for desktop selection, efficiency and the overlay's voltage, amber `#F59E0B` (benchmark), coral `#F87171` (Safe Mode, errors). The overlay never uses pure `#FFFFFF` text (HDR/OLED).
  - Icon states: Stock = slate outline, undervolt active = cyan/mint, benchmark running = amber dot, Safe Mode = coral dot.

## Upstream reference clones

Shallow clones (`git clone --depth 1`) in the gitignored `_reference/` folder, for reading only. Never build from them or copy code without checking the license. LibreHardwareMonitor is MPL-2.0: ports keep its header in separate files.

| Repository | Inspect for |
| :--- | :--- |
| [vuplea/simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) | CLI commands and flags, curve and tuning files, persistence, release assets |
| [LibreHardwareMonitor/LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) | PawnIO usage, AMD/Intel sensor decoding |
| [namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) | Module interface and coverage |
| [namazso/PawnIO.Setup](https://github.com/namazso/PawnIO.Setup) | Installer behaviour |
| [GameTechDev/PresentMon](https://github.com/GameTechDev/PresentMon) | SDK headers, metric IDs, present modes, service install |

## Releases

The procedure is in [DEVELOPMENT.md](DEVELOPMENT.md). Points agents get wrong:

- **Release notes.** Every release has `release-notes/X.Y.Z.md` and the same text in `CHANGELOG.md`, in the patch-notes format. The notes describe the change from the previous *published* version.
- **Release command.** `tools/new-release.ps1 -Version X.Y.Z` creates a release branch for a pull request. After the merge, `-Tag` tags `main`.
- **Never "latest" for a pre-release.** A pre-release or older release must never become "latest". Installed services fetch `releases/latest/download/components-manifest.json`, so the wrong "latest" breaks every installed copy's update check. Run `tools/publish-manifest.ps1` with an explicit `-Tag vX.Y.Z`.
- **Re-sign the component list.** Changing `components-manifest.json` without a new signature fails the test `repository_manifest_verifies_with_compiled_in_key` until the maintainer re-signs it.
- **Versions carry a `v`.** From 1.1.0 on, every release is titled `Millivolt vX.Y.Z`, its CHANGELOG heading is `## vX.Y.Z - YYYY-MM-DD` and its installer is `Millivolt-Setup-vX.Y.Z.exe`. The tools and the release workflow do this; check the draft release's title and installer name before publishing.
- **After publishing.** Move the release to **Published** below in one or two lines. What was tested, and what wasn't, goes to docs/hardware-records.md.

## Roadmap

### Published

What changed is in [CHANGELOG.md](CHANGELOG.md), what was tested in [docs/hardware-records.md](docs/hardware-records.md). No release is code-signed.

- **0.1.0 to 0.5.0:** source-only pre-releases for the first five milestones (core plumbing, telemetry, overlay, desktop app, updater and installer).
- **1.0.0** (2026-12-11): the first public release, with the benchmark, the stress test and the track record.
- **1.0.1** (2026-12-12): the everyday profile returns after a graphics driver restart; optional components can be removed.
- **1.1.0** (2026-12-16): Auto-tune, Cold Current, the Stream Deck plugin, Trace Glacial, **Tuning only**, profile **Export** and **Import**.
- **1.1.1** (2026-12-16): Stream Deck plugin v1.0.1.0.
- **1.1.2** (2026-12-18): **Update** replaces an older PawnIO, including one another app installed.
- **1.2.0** (2026-12-20): adaptive curves with the **Focus curve editor**, a faster Auto-tune, Cold Current II, profile **History**, **Back up** and **Restore**. Its plans are a frozen record: [M0 to M12](docs/planning/v1.2.0/README.md) and [M13](docs/planning/v1.2.0-m13.md).
- **1.2.1** (2026-12-21): stress-test passes travel with exports, tied to the card.
- **1.2.2** (2026-12-21): Auto-tune runs unattended.
- **1.2.3** (2026-12-21): a layout fix on the Auto-tune results.
- **1.2.4** (2026-12-21): the first driver reset under the everyday profile puts the card back to Stock; **Rebuild** for adaptive profiles.
- **1.3.0** (2026-12-23): detection and FPS for games on a virtual display such as Parsec's; one mV in the overlay; simple-nvidia-undervolt 1.0.11.
- **1.3.1** (2026-12-23): saved profiles, settings and service state survive a damaged file; the first release with a build attestation.
- **1.4.0** (2026-12-26): a smaller, steadier overlay that follows the game and its window; stricter service security, Safe Mode and Auto-tune; **Open logs folder**.
- **1.4.1** (2026-12-26): safer recovery after interrupted tuning and tests, stale readings cleared, and fixes for overlay recovery, component rollback and installation.

### In development

- **1.5.0** includes measurement and profile fixes, settings and shortcut improvements, and Alpine with **Dark** and **Light** modes. Joint testing is pending.

### Later

- Extend desktop layout tests to cover more populated states and individual control bounds.
- **Not scheduled:** a separate guide for the README's details; Millivolt on winget; passive validation of profiles in real games and longer-term stability analytics (deferred from v1.2.0); upstream fixes for `minisign-verify` (its SLH-DSA code was new when adopted).
- **Later, not planned:** community profile sharing, cloud sync and benchmark scenes beyond Cold Current II (other GPU vendors and fan control stay out of scope).
- **Not decided:** a Microsoft Store edition. See docs/decisions.md for what to check before any work.
