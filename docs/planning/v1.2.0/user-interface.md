# Interface decisions · v1.2.0

[Planning index](README.md) · [Local gallery](concepts/index.html)

Download or check out this directory and open the gallery in a browser. GitHub’s source viewer does not run the demos. Keep the shared stylesheet and both JPEGs next to the HTML. The pages run independently, so switching examples or refreshing resets demo state. The browser approximates the native GPUI layout.

Use Trace Glacial as the reference and retain all existing themes. Give the three goals equal prominence. Use mint for Efficiency, ice blue for Balanced and amber for Performance. Never select, recommend or apply a winner automatically. Show verified results progressively. Preserve explicit everyday adoption and visible recovery paths.

## Tuning and profiles

- [Tuning](concepts/tuning.html) · Keep the compact preset preview. Use Focus for deeper editing.
- [Guided curve editor](concepts/focus.html) · B · Focus is the chosen editor. A is retained for comparison.
- [Auto-tune](concepts/auto-tune.html) · Select goals, review estimates and follow progress.
- [Auto-tune results](concepts/results.html) · Cards by default. Remember Table as an alternative.
- [Custom profiles](concepts/profiles.html) · Cards by default. Keep List and three independent favorite slots.

## Testing and safety

- [Benchmark setup](concepts/benchmark.html) · Stock baseline and profile selection. Use the later results and stress views below.
- [Benchmark results](concepts/comparison.html) · Compact graphs with measured values and percentages always visible.
- [Stress test](concepts/stress-test.html) · Setup, progress, pass, failure and cancellation. Default to the current eligible profile.
- [Improve stability](concepts/recovery.html) · Review symptoms, changes and recovery scenarios. Save revisions rather than numbered duplicates.
- [Settings](concepts/settings.html) · General, Safety, Games & sensors and Controls. Check active and startup states separately.

## Cold Current II

- [Cinematic HUD](concepts/cinematic.html) · Default. Switch to Compact and compare both scenes.
- [Compact and Detailed](concepts/hud-layouts.html) · Keep both alternatives. Replace the early Minimal option with complete HUD hiding.

## Supporting references

- [Early interaction study](concepts/overview.html) · Navigation and initial visual direction. Later individual views take precedence.
- [Profile list](concepts/profile-list.html) · Alternative management view. Cards remain the default.
- [Curve model](concepts/curve-model.html) · Illustrative curve generation study. Development only.
- [Search replay](concepts/search-replay.html) · Development-only search visualization.

## Interpretation

The demos preserve the design iterations. Some actions only illustrate navigation. They do not operate the GPU, import backups or provide evidence of stability. Historical examples use rounded reference measurements. The 1% lows example uses separate synthetic data. Missing measurements stay unavailable. The two scene images come from the project’s Cold Current 02 wgpu demo video.

The final [HUD controls](specification.md#73-hud), [outcome rules](specification.md#83-outcomes) and [recovery rules](profiles-and-recovery.md) override earlier variants. Keep the safety controls accessible even when the presentation changes.
