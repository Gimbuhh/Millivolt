//! Pure display formatting for overlay view models.
//!
//! Never fakes sensor data: unavailable (`None`) sensors are rendered as `n/a` or omitted, never `0`.

use millivolt_shared::{
    OverlayLayout, SafetyState, TelemetrySnapshot, UndervoltIndicator, short_hardware_name,
};

use crate::scene::{MARK_LABEL_GAP, MARK_UNIT_GAP};

/// Accent state for the undervolt / safety vertical spine indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    /// Active undervolt (emerald).
    Undervolt,
    /// Stock or unknown/muted (slate).
    Neutral,
    /// Pending auto-apply countdown (amber).
    Pending,
    /// Safe Mode active (coral).
    SafeMode,
    /// Benchmark capture recording (coral).
    Recording,
    /// Benchmark run waiting for the user to start the capture (amber).
    CaptureReady,
}

/// Right-aligned vertical-spine undervolt status readout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderBadge {
    pub label: String,
    pub sublabel: String,
    pub tone: BadgeTone,
    /// The label is a voltage and the `mV` mark after it is its unit: it stands closer and is
    /// never left out.
    pub mark_is_unit: bool,
}

impl HeaderBadge {
    /// A benchmark capture is running or waiting for its start.
    pub fn is_capture(&self) -> bool {
        matches!(self.tone, BadgeTone::Recording | BadgeTone::CaptureReady)
    }

    /// Space between the label and the logo after it.
    pub fn mark_gap(&self) -> f32 {
        if self.mark_is_unit {
            MARK_UNIT_GAP
        } else {
            MARK_LABEL_GAP
        }
    }
}

/// Structured hardware telemetry row (GPU or CPU) with micro load-bar progress.
#[derive(Clone, Debug, PartialEq)]
pub struct HardwareRowModel {
    pub tag: &'static str,
    /// Short hardware name (`RTX 5070 Ti`) drawn above the row when the layout asks for it.
    pub name_text: Option<String>,
    pub temp_text: Option<String>,
    pub usage_text: Option<String>,
    /// Normalized utilization `0.0..=1.0`, or `None` when sensor is unavailable.
    pub usage_ratio: Option<f32>,
    pub power_text: Option<String>,
    pub clock_text: Option<String>,
    /// Fan speed (`1450 RPM`, or `n/a`).
    /// Only the GPU row has a fan (CPU fans are out of scope).
    pub fan_text: Option<String>,
}

/// Memory readout, such as `VRAM 7.2G`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryStat {
    pub label: &'static str,
    pub used: String,
}

/// Structured Corner HUD (Variant C + Matching Vertical Spine) view model.
#[derive(Clone, Debug, PartialEq)]
pub struct VerticalViewModel {
    pub fps_value: Option<String>,
    pub one_pct_low: Option<String>,
    pub frametime_text: Option<String>,
    pub badge: Option<HeaderBadge>,
    pub gpu: Option<HardwareRowModel>,
    pub cpu: Option<HardwareRowModel>,
    pub vram: Option<MemoryStat>,
    pub ram: Option<MemoryStat>,
}

/// Structured per-slot hardware metrics for the horizontal Top Bar (prevents horizontal jitter
/// when digit counts change between 1, 2, and 3 digits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HorizontalHwChip {
    pub temp: Option<String>,
    pub usage: Option<String>,
    pub power: Option<String>,
    pub clock: Option<String>,
    /// `1450 RPM` (or `n/a`); GPU only.
    pub fan: Option<String>,
}

impl HorizontalHwChip {
    pub fn is_empty(&self) -> bool {
        self.temp.is_none()
            && self.usage.is_none()
            && self.power.is_none()
            && self.clock.is_none()
            && self.fan.is_none()
    }
}

/// Structured single-row capsule Top Bar view model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HorizontalViewModel {
    pub fps_value: Option<String>,
    pub frametime_text: Option<String>,
    pub cpu: Option<HorizontalHwChip>,
    pub gpu: Option<HorizontalHwChip>,
    /// Compact `VRAM 4.2G` readout (label + used value, no total) for the Top Bar memory slot.
    pub vram: Option<MemoryStat>,
    /// Compact `RAM 12.3G` readout (label + used value, no total) for the Top Bar memory slot.
    pub ram: Option<MemoryStat>,
    pub badge: Option<HeaderBadge>,
}

pub fn format_badge(
    layout: &OverlayLayout,
    snap: Option<&TelemetrySnapshot>,
) -> Option<HeaderBadge> {
    if !layout.show_undervolt_indicator {
        return None;
    }
    let Some(snap) = snap else {
        return Some(HeaderBadge {
            label: "n/a".into(),
            sublabel: "UNDERVOLT".into(),
            tone: BadgeTone::Neutral,
            mark_is_unit: false,
        });
    };
    match &snap.safety {
        SafetyState::SafeMode { .. } => {
            return Some(HeaderBadge {
                label: "SAFE MODE".into(),
                sublabel: if snap.undervolt_indicator.is_none() {
                    "UNCONFIRMED".into()
                } else {
                    "UV REVERTED".into()
                },
                tone: BadgeTone::SafeMode,
                mark_is_unit: false,
            });
        }
        SafetyState::AutoApplyPending { seconds_left } => {
            return Some(HeaderBadge {
                label: format!("{seconds_left}s"),
                sublabel: "UV PENDING".into(),
                tone: BadgeTone::Pending,
                mark_is_unit: false,
            });
        }
        SafetyState::Normal => {}
    }

    // A benchmark capture (Mode A) takes the chip while it runs.
    if let Some(capture) = &snap.capture {
        return Some(capture_badge(capture));
    }

    match &snap.undervolt_indicator {
        Some(UndervoltIndicator::Stock) => Some(HeaderBadge {
            label: "Stock".into(),
            sublabel: "Factory settings".into(),
            tone: BadgeTone::Neutral,
            mark_is_unit: false,
        }),
        Some(UndervoltIndicator::CappedMv { mv }) => Some(HeaderBadge {
            label: mv.to_string(),
            sublabel: "UNDERVOLT".into(),
            tone: BadgeTone::Undervolt,
            mark_is_unit: true,
        }),
        Some(UndervoltIndicator::Profile { profile_id }) => Some(HeaderBadge {
            label: truncate_label(profile_id.as_str(), 12),
            sublabel: "UNDERVOLT".into(),
            tone: BadgeTone::Undervolt,
            mark_is_unit: false,
        }),
        None => {
            if let Some(ref pid) = snap.active_profile {
                Some(HeaderBadge {
                    label: truncate_label(pid.as_str(), 12),
                    sublabel: "UNDERVOLT".into(),
                    tone: BadgeTone::Undervolt,
                    mark_is_unit: false,
                })
            } else {
                Some(HeaderBadge {
                    label: "n/a".into(),
                    sublabel: "UNDERVOLT".into(),
                    tone: BadgeTone::Neutral,
                    mark_is_unit: false,
                })
            }
        }
    }
}

fn capture_badge(capture: &millivolt_shared::CaptureIndicator) -> HeaderBadge {
    let clock = |s: u32| format!("{}:{:02}", s / 60, s % 60);
    let sublabel = if capture.step.is_empty() {
        "BENCHMARK".to_string()
    } else {
        capture.step.to_uppercase()
    };
    if capture.recording {
        HeaderBadge {
            label: match capture.total_s {
                Some(total) => format!("REC {}/{}", clock(capture.elapsed_s), clock(total)),
                None => format!("REC {}", clock(capture.elapsed_s)),
            },
            sublabel,
            tone: BadgeTone::Recording,
            mark_is_unit: false,
        }
    } else {
        HeaderBadge {
            label: "READY".into(),
            sublabel,
            tone: BadgeTone::CaptureReady,
            mark_is_unit: false,
        }
    }
}

pub fn build_vertical_view(
    layout: &OverlayLayout,
    snap: Option<&TelemetrySnapshot>,
    latest_frametime_ms: Option<f32>,
) -> VerticalViewModel {
    let sec = &layout.sections;
    let frames = snap.and_then(|s| s.frames);

    let fps_value = sec.fps.then(|| match frames {
        Some(f) if f.fps.is_finite() && f.fps > 0.0 => format!("{:.0}", f.fps),
        _ => "--".into(),
    });

    let one_pct_low = sec
        .one_pct_low
        .then(|| match frames.and_then(|f| f.one_pct_low_fps) {
            Some(low) if low.is_finite() && low > 0.0 => format!("{low:.0}"),
            _ => "n/a".into(),
        });

    let frametime_text = sec.frametime_ms.then(|| {
        // Prefer the windowed snapshot average (matches the FPS cadence and avoids single-frame
        // jitter flickering at 20-60 Hz). When a snapshot exists, treat `snap.frames` as
        // authoritative so a hung game shows `n/a` instead of a stale ring sample.
        let ms = match snap {
            Some(_) => frames
                .map(|f| f.frametime_ms)
                .filter(|v| v.is_finite() && *v > 0.0),
            None => latest_frametime_ms,
        };
        match ms {
            Some(v) if v.is_finite() && v > 0.0 => format!("{} ms", fmt_ms(v)),
            _ => "n/a".into(),
        }
    });

    let gpu = sec.gpu.enabled.then(|| {
        let g = snap.map(|s| &s.gpu);
        let usage = g.and_then(|x| x.usage_pct).filter(|v| v.is_finite());
        HardwareRowModel {
            tag: "GPU",
            name_text: sec
                .gpu
                .show_name
                .then(|| fmt_hw_name(g.map(|x| x.name.as_str()))),
            temp_text: sec
                .gpu
                .show_temp
                .then(|| fmt_opt_temp(g.and_then(|x| x.temp_c))),
            usage_text: sec.gpu.show_usage.then(|| fmt_opt_pct(usage)),
            usage_ratio: sec
                .gpu
                .show_usage
                .then(|| usage.map(|u| (u / 100.0).clamp(0.0, 1.0)))
                .flatten(),
            power_text: sec
                .gpu
                .show_power
                .then(|| fmt_opt_watts(g.and_then(|x| x.power_w))),
            clock_text: sec
                .gpu
                .show_clock
                .then(|| fmt_opt_gpu_clock(g.and_then(|x| x.clock_mhz))),
            fan_text: sec
                .gpu
                .show_fan_rpm
                .then(|| fmt_opt_rpm(g.and_then(|x| x.fan_rpm))),
        }
    });

    let cpu = sec.cpu.enabled.then(|| {
        let c = snap.map(|s| &s.cpu);
        let usage = c.and_then(|x| x.usage_pct).filter(|v| v.is_finite());
        HardwareRowModel {
            tag: "CPU",
            name_text: sec
                .cpu
                .show_name
                .then(|| fmt_hw_name(c.map(|x| x.name.as_str()))),
            temp_text: sec
                .cpu
                .show_temp
                .then(|| fmt_opt_temp(c.and_then(|x| x.temp_c))),
            usage_text: sec.cpu.show_usage.then(|| fmt_opt_pct(usage)),
            usage_ratio: sec
                .cpu
                .show_usage
                .then(|| usage.map(|u| (u / 100.0).clamp(0.0, 1.0)))
                .flatten(),
            power_text: sec
                .cpu
                .show_power
                .then(|| fmt_opt_watts(c.and_then(|x| x.package_w))),
            clock_text: sec
                .cpu
                .show_clock
                .then(|| fmt_opt_cpu_clock(c.and_then(|x| x.clock_mhz))),
            fan_text: None,
        }
    });

    let vram = sec.gpu.show_vram.then(|| fmt_vram(snap));
    let ram = sec.ram.then(|| fmt_ram(snap));

    VerticalViewModel {
        fps_value,
        one_pct_low,
        frametime_text,
        badge: format_badge(layout, snap),
        gpu,
        cpu,
        vram,
        ram,
    }
}

/// Short hardware name, or `n/a` when the source didn't report one.
fn fmt_hw_name(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => short_hardware_name(name),
        None => "n/a".into(),
    }
}

pub fn build_horizontal_view(
    layout: &OverlayLayout,
    snap: Option<&TelemetrySnapshot>,
    latest_frametime_ms: Option<f32>,
) -> HorizontalViewModel {
    let sec = &layout.sections;
    let frames = snap.and_then(|s| s.frames);

    let fps_value = sec.fps.then(|| match frames {
        Some(f) if f.fps.is_finite() && f.fps > 0.0 => format!("{:.0}", f.fps),
        _ => "--".into(),
    });

    let frametime_text = sec.frametime_ms.then(|| {
        let ms = match snap {
            Some(_) => frames
                .map(|f| f.frametime_ms)
                .filter(|v| v.is_finite() && *v > 0.0),
            None => latest_frametime_ms,
        };
        match ms {
            Some(v) if v.is_finite() && v > 0.0 => format!("{}ms", fmt_ms(v)),
            _ => "n/a".into(),
        }
    });

    let gpu = sec
        .gpu
        .enabled
        .then(|| {
            let g = snap.map(|s| &s.gpu);
            HorizontalHwChip {
                temp: sec
                    .gpu
                    .show_temp
                    .then(|| fmt_opt_temp_short(g.and_then(|x| x.temp_c))),
                usage: sec
                    .gpu
                    .show_usage
                    .then(|| fmt_opt_pct(g.and_then(|x| x.usage_pct))),
                power: sec
                    .gpu
                    .show_power
                    .then(|| fmt_opt_watts(g.and_then(|x| x.power_w))),
                clock: sec
                    .gpu
                    .show_clock
                    .then(|| fmt_opt_gpu_clock(g.and_then(|x| x.clock_mhz))),
                fan: sec
                    .gpu
                    .show_fan_rpm
                    .then(|| fmt_opt_rpm(g.and_then(|x| x.fan_rpm))),
            }
        })
        .filter(|c| !c.is_empty());

    let cpu = sec
        .cpu
        .enabled
        .then(|| {
            let c = snap.map(|s| &s.cpu);
            HorizontalHwChip {
                temp: sec
                    .cpu
                    .show_temp
                    .then(|| fmt_opt_temp_short(c.and_then(|x| x.temp_c))),
                usage: sec
                    .cpu
                    .show_usage
                    .then(|| fmt_opt_pct(c.and_then(|x| x.usage_pct))),
                power: sec
                    .cpu
                    .show_power
                    .then(|| fmt_opt_watts(c.and_then(|x| x.package_w))),
                clock: sec
                    .cpu
                    .show_clock
                    .then(|| fmt_opt_cpu_clock(c.and_then(|x| x.clock_mhz))),
                fan: None,
            }
        })
        .filter(|c| !c.is_empty());

    let vram = sec.gpu.show_vram.then(|| fmt_vram(snap));
    let ram = sec.ram.then(|| fmt_ram(snap));

    HorizontalViewModel {
        fps_value,
        frametime_text,
        cpu,
        gpu,
        vram,
        ram,
        badge: format_badge(layout, snap),
    }
}

fn fmt_opt_temp(v: Option<f32>) -> String {
    match v {
        Some(t) if t.is_finite() => format!("{t:.0}°C"),
        _ => "n/a".into(),
    }
}

fn fmt_opt_temp_short(v: Option<f32>) -> String {
    match v {
        Some(t) if t.is_finite() => format!("{t:.0}°"),
        _ => "n/a".into(),
    }
}

fn fmt_opt_pct(v: Option<f32>) -> String {
    match v {
        Some(p) if p.is_finite() => format!("{p:.0}%"),
        _ => "n/a".into(),
    }
}

fn fmt_opt_gpu_clock(v: Option<u32>) -> String {
    match v {
        Some(m) => format!("{m} MHz"),
        None => "n/a".into(),
    }
}

fn fmt_opt_cpu_clock(v: Option<u32>) -> String {
    match v {
        Some(m) if m >= 1000 => format!("{:.2} GHz", m as f32 / 1000.0),
        Some(m) => format!("{m} MHz"),
        None => "n/a".into(),
    }
}

/// Milliseconds with one decimal, or none from 100 on, where it says nothing.
fn fmt_ms(v: f32) -> String {
    if v < 99.95 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    }
}

fn fmt_vram(snap: Option<&TelemetrySnapshot>) -> MemoryStat {
    MemoryStat {
        label: "VRAM",
        used: match snap.and_then(|s| s.gpu.vram_used_mb) {
            Some(u) => format!("{:.1}G", u as f32 / 1024.0),
            None => "n/a".into(),
        },
    }
}

fn fmt_ram(snap: Option<&TelemetrySnapshot>) -> MemoryStat {
    MemoryStat {
        label: "RAM",
        used: match snap {
            Some(s) if s.mem.ram_total_mb > 0 => {
                format!("{:.1}G", s.mem.ram_used_mb as f32 / 1024.0)
            }
            _ => "n/a".into(),
        },
    }
}

fn fmt_opt_rpm(v: Option<u32>) -> String {
    match v {
        Some(r) => format!("{r} RPM"),
        None => "n/a".into(),
    }
}

fn fmt_opt_watts(v: Option<f32>) -> String {
    match v {
        Some(w) if w.is_finite() => format!("{w:.0}W"),
        _ => "n/a".into(),
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let truncated: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{MockTelemetry, SafeModeReason, TelemetrySource};

    #[test]
    fn none_sensors_render_as_na_never_zero() {
        let mut mock = MockTelemetry::default();
        mock.snapshot.gpu.temp_c = None;
        mock.snapshot.gpu.usage_pct = None;
        mock.snapshot.cpu.temp_c = None;
        mock.snapshot.cpu.package_w = None;
        mock.snapshot.undervolt_indicator = None;
        let snap = mock.poll_snapshot();

        let vm = build_vertical_view(&OverlayLayout::classic_compact(), Some(&snap), None);
        assert_eq!(vm.badge.as_ref().unwrap().label, "n/a");
        let gpu = vm.gpu.as_ref().unwrap();
        assert_eq!(gpu.temp_text.as_deref(), Some("n/a"));
        assert_eq!(gpu.usage_text.as_deref(), Some("n/a"));
        assert_eq!(gpu.usage_ratio, None);
        let cpu = vm.cpu.as_ref().unwrap();
        assert_eq!(cpu.temp_text.as_deref(), Some("n/a"));
        assert_eq!(cpu.power_text.as_deref(), Some("n/a"));
    }

    #[test]
    fn gpu_fan_rpm_follows_toggle_and_h9() {
        let mut mock = MockTelemetry::default();
        mock.snapshot.gpu.fan_rpm = Some(1450);
        let snap = mock.poll_snapshot();

        let mut layout = OverlayLayout::classic_compact();
        layout.sections.gpu.show_fan_rpm = true;
        let vm = build_vertical_view(&layout, Some(&snap), None);
        assert_eq!(
            vm.gpu.as_ref().unwrap().fan_text.as_deref(),
            Some("1450 RPM")
        );
        assert_eq!(vm.cpu.as_ref().unwrap().fan_text, None);

        let mut bar = OverlayLayout::top_bar();
        bar.sections.gpu.show_fan_rpm = true;
        let hvm = build_horizontal_view(&bar, Some(&snap), None);
        assert_eq!(hvm.gpu.as_ref().unwrap().fan.as_deref(), Some("1450 RPM"));

        // A missing sensor renders as n/a, never 0.
        mock.snapshot.gpu.fan_rpm = None;
        let snap_none = mock.poll_snapshot();
        let vm_none = build_vertical_view(&layout, Some(&snap_none), None);
        assert_eq!(
            vm_none.gpu.as_ref().unwrap().fan_text.as_deref(),
            Some("n/a")
        );

        layout.sections.gpu.show_fan_rpm = false;
        let vm_off = build_vertical_view(&layout, Some(&snap), None);
        assert_eq!(vm_off.gpu.as_ref().unwrap().fan_text, None);
    }

    #[test]
    fn undervolt_and_safe_mode_badges_reflect_state() {
        let mut mock = MockTelemetry::default();
        let layout = OverlayLayout::top_bar();
        let snap = mock.poll_snapshot();
        let b = format_badge(&layout, Some(&snap)).unwrap();
        assert_eq!(b.label, "950");
        assert!(b.mark_is_unit);
        assert_eq!(b.sublabel, "UNDERVOLT");
        assert_eq!(b.tone, BadgeTone::Undervolt);

        mock.snapshot.undervolt_indicator = Some(UndervoltIndicator::Stock);
        let snap_stock = mock.poll_snapshot();
        let b_stock = format_badge(&layout, Some(&snap_stock)).unwrap();
        assert_eq!(b_stock.label, "Stock");
        assert!(!b_stock.mark_is_unit);
        assert_eq!(b_stock.sublabel, "Factory settings");
        assert_eq!(b_stock.tone, BadgeTone::Neutral);

        mock.snapshot.safety = SafetyState::SafeMode {
            reason: SafeModeReason::Manual,
            profile: None,
        };
        let snap_safe = mock.poll_snapshot();
        let b_safe = format_badge(&layout, Some(&snap_safe)).unwrap();
        assert_eq!(b_safe.label, "SAFE MODE");
        assert_eq!(b_safe.sublabel, "UV REVERTED");
        assert_eq!(b_safe.tone, BadgeTone::SafeMode);

        // Safe Mode with an unconfirmed reset must not claim UV REVERTED.
        mock.snapshot.undervolt_indicator = None;
        let snap_safe_unconfirmed = mock.poll_snapshot();
        let b_safe_unconfirmed = format_badge(&layout, Some(&snap_safe_unconfirmed)).unwrap();
        assert_eq!(b_safe_unconfirmed.label, "SAFE MODE");
        assert_eq!(b_safe_unconfirmed.sublabel, "UNCONFIRMED");
        assert_eq!(b_safe_unconfirmed.tone, BadgeTone::SafeMode);
    }

    #[test]
    fn benchmark_capture_takes_the_chip() {
        let layout = OverlayLayout::classic_compact();
        let mut mock = MockTelemetry::default();
        mock.snapshot.undervolt_indicator = Some(UndervoltIndicator::CappedMv { mv: 900 });
        mock.snapshot.capture = Some(millivolt_shared::CaptureIndicator {
            recording: false,
            elapsed_s: 0,
            total_s: None,
            step: "2/4 · run 1/3".into(),
        });
        let ready = format_badge(&layout, Some(&mock.poll_snapshot())).unwrap();
        assert_eq!(ready.label, "READY");
        assert_eq!(ready.sublabel, "2/4 · RUN 1/3");
        assert_eq!(ready.tone, BadgeTone::CaptureReady);

        mock.snapshot.capture = Some(millivolt_shared::CaptureIndicator {
            recording: true,
            elapsed_s: 83,
            total_s: Some(120),
            step: String::new(),
        });
        let rec = format_badge(&layout, Some(&mock.poll_snapshot())).unwrap();
        assert_eq!(rec.label, "REC 1:23/2:00");
        assert_eq!(rec.sublabel, "BENCHMARK");
        assert_eq!(rec.tone, BadgeTone::Recording);

        mock.snapshot.capture = None;
        let uv = format_badge(&layout, Some(&mock.poll_snapshot())).unwrap();
        assert_eq!(uv.label, "900");
    }

    #[test]
    fn frametime_text_prefers_windowed_snapshot_over_jittery_latest_sample() {
        let mut mock = MockTelemetry::default();
        mock.snapshot.frames = Some(millivolt_shared::FrameStats {
            fps: 226.0,
            frametime_ms: 4.42,
            one_pct_low_fps: Some(180.0),
        });
        let snap = mock.poll_snapshot();

        let hvm = build_horizontal_view(&OverlayLayout::top_bar(), Some(&snap), Some(0.3));
        assert_eq!(hvm.frametime_text.as_deref(), Some("4.4ms"));

        let vvm = build_vertical_view(&OverlayLayout::classic_compact(), Some(&snap), Some(0.3));
        assert_eq!(vvm.frametime_text.as_deref(), Some("4.4 ms"));

        // Falls back to the latest ring sample only before any snapshot arrives.
        let hvm_fallback = build_horizontal_view(&OverlayLayout::top_bar(), None, Some(6.2));
        assert_eq!(hvm_fallback.frametime_text.as_deref(), Some("6.2ms"));

        // With a live snapshot whose frames have expired (hung game), do not show a stale ring sample.
        mock.snapshot.frames = None;
        let hung = mock.poll_snapshot();
        let hvm_hung = build_horizontal_view(&OverlayLayout::top_bar(), Some(&hung), Some(8.3));
        assert_eq!(hvm_hung.fps_value.as_deref(), Some("--"));
        assert_eq!(hvm_hung.frametime_text.as_deref(), Some("n/a"));
        let vvm_hung =
            build_vertical_view(&OverlayLayout::classic_compact(), Some(&hung), Some(8.3));
        assert_eq!(vvm_hung.fps_value.as_deref(), Some("--"));
        assert_eq!(vvm_hung.frametime_text.as_deref(), Some("n/a"));
    }
}
