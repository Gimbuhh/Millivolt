# Millivolt — Instructions for AI Agents

Every AI coding agent working in this repository (Claude Code, Codex, Antigravity, Cursor and others) reads this file in full before planning or changing code. Claude Code loads it through `CLAUDE.md`.

This file holds only what agents need in every session: how to work, the scope and the few most important decisions. Everything else has one home, listed below. Don't copy it here, and keep this file short.

## Where things are written down

| Document | What it holds | How agents use it |
| :--- | :--- | :--- |
| [docs/architecture.md](docs/architecture.md) | Design rules, processes and trust boundaries, tuning, Safe Mode, updates, overlay, benchmark and stress test | **Binding.** Follow it. Propose a change in the plan, never deviate silently. |
| [docs/decisions.md](docs/decisions.md) | Why things are the way they are, by topic | Check it before changing behaviour (rule 11). |
| [docs/hardware-notes.md](docs/hardware-notes.md) | What was verified about upstream tools, Windows and NVIDIA hardware, with evidence | Code depends only on behaviour listed there as verified. |
| [docs/hardware-records.md](docs/hardware-records.md) | Run logs and measurement tables behind hardware-notes (live runs, milestone checks, installer checks), and what each release was tested on | Add long logs here and state the resulting fact in hardware-notes. Don't edit past entries. |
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
3. **Stay in scope.** Work only on what the maintainer asks for. Don't start extra features or later work unasked.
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
   - **Credit the agent.** A commit an AI agent writes has the agent as author, the maintainer (Gimbuhh) as committer, and a `Co-authored-by:` line for the maintainer. The approved agent emails are in the maintainer's Git identity rule: Claude `noreply@anthropic.com` and Codex `codex@openai.com`. An agent without a verified GitHub-linked email (Antigravity, for now) keeps the maintainer as author and adds a `Co-authored-by:` line naming the agent and model with `<noreply@google.com>` (for example, `Co-authored-by: Antigravity (Gemini 4 Neon) <noreply@google.com>`). Never invent a `@users.noreply.github.com` address for an agent, because GitHub maps `<username>@users.noreply.github.com` to whatever GitHub account owns that username.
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
- **After publishing.** Record what was tested, and what wasn't, in docs/hardware-records.md.
