//! Track record strip on the Tuning page: how long the everyday
//! profile has been used in games, the crashes and driver resets seen meanwhile, and its latest
//! stress test. Wording never claims the profile is "stable": it reports what was seen.

use gpui::{Context, Div, FontWeight, div, prelude::*, px};
use millivolt_desktop_core::track_record::TrackRecordView;
use millivolt_shared::{StressRecord, StressStatus, tuning_fingerprint};

use crate::benchmark::millivolt_bench_time;
use crate::theme::{AMBER, CORAL, SLATE, c, ca, faint, line, mint, muted, section, text_strong};
use crate::view::MainView;
use crate::widgets::{card_bg, ico, icons};

/// "45 min", "7.2 h", "128 h".
pub fn gaming_text(ms: u64) -> String {
    let min = ms / 60_000;
    if min < 60 {
        format!("{min} min")
    } else if min < 100 * 60 {
        format!("{:.1} h", ms as f64 / 3_600_000.0)
    } else {
        format!("{} h", min / 60)
    }
}

/// Value, caption and colour of the crashes cell.
pub fn incident_cell(view: &TrackRecordView) -> (String, String, u32) {
    let (Some(stops), Some(resets)) = (view.unclean_stops, view.driver_resets) else {
        return (
            "n/a".into(),
            "crash count needs the Millivolt service".into(),
            SLATE,
        );
    };
    if stops + resets == 0 {
        return ("None".into(), "crashes or driver resets".into(), mint());
    }
    let mut parts = Vec::new();
    if stops > 0 {
        parts.push(plural(stops, "crash", "crashes"));
    }
    if resets > 0 {
        parts.push(plural(resets, "driver reset", "driver resets"));
    }
    let caption = view.last_incident_unix_s.map_or_else(
        || "while it was in use".to_string(),
        |t| format!("last on {}", day(t)),
    );
    (parts.join(", "), caption, AMBER)
}

/// Value, caption and colour of the stress test cell: the newest finished test of exactly these
/// settings (an edited profile starts over, like the rest of the record).
pub fn stress_cell(view: &TrackRecordView, records: &[StressRecord]) -> (String, String, u32) {
    let fingerprint = tuning_fingerprint(&view.profile);
    let latest = records.iter().find(|r| {
        r.profile.id == view.profile.id
            && tuning_fingerprint(&r.profile) == fingerprint
            && matches!(r.status, StressStatus::Passed | StressStatus::Failed { .. })
    });
    match latest {
        Some(r) if r.status == StressStatus::Passed => (
            "Passed".into(),
            format!(
                "{} min · {}",
                r.minutes,
                r.scene.version_label(r.workload_revision)
            ),
            mint(),
        ),
        Some(r) => (
            "Failed".into(),
            format!(
                "{} min · {}",
                r.minutes,
                r.scene.version_label(r.workload_revision)
            ),
            CORAL,
        ),
        None => ("Not tested".into(), "stress test".into(), SLATE),
    }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// `YYYY-MM-DD` (local PC time).
fn day(unix_s: u64) -> String {
    millivolt_bench_time(unix_s).chars().take(10).collect()
}

fn cell(value: String, caption: String, color: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(color))
                .child(value),
        )
        .child(
            div()
                .mt(px(1.))
                .text_size(px(11.5))
                .text_color(c(muted()))
                .child(caption),
        )
}

impl MainView {
    /// The strip under the status card while an everyday profile is active.
    pub(crate) fn render_track_record(&self, cx: &mut Context<Self>) -> Option<Div> {
        let view = self.core.daily_track_record()?;
        let gaming_caption = match (view.playing, view.sessions) {
            (true, _) => "of gaming · counting now".to_string(),
            (false, 0) => "of gaming so far".to_string(),
            (false, n) => format!("of gaming · {}", plural(n, "session", "sessions")),
        };
        let (inc_value, inc_caption, inc_color) = incident_cell(&view);
        let (st_value, st_caption, st_color) = stress_cell(&view, &self.stress.records);
        let since = view
            .since_unix_s
            .map(|t| format!("Since {}", day(t)))
            .unwrap_or_default();
        let id = view.profile.id.clone();
        let running = self.snapshot.bench.running;

        Some(
            div()
                .mt(px(10.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(14.))
                .border_1()
                .border_color(line())
                .bg(card_bg())
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(ico(icons::CLOCK, 13.).text_color(c(section())))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(section()))
                                .child("TRACK RECORD"),
                        )
                        .child(div().flex_1())
                        .child(div().text_size(px(11.)).text_color(c(faint())).child(since)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(14.))
                        .child(cell(
                            gaming_text(view.gaming_ms),
                            gaming_caption,
                            text_strong(),
                        ))
                        .child(cell(inc_value, inc_caption, inc_color))
                        .child(
                            div()
                                .id("track-stress")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .rounded(px(8.))
                                .when(!running, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(ca(st_color, 0.06)))
                                        .tab_index(0)
                                        .focus_visible(crate::widgets::focus_ring)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_stress_for(id.clone(), cx)
                                        }))
                                })
                                .child(cell(st_value, st_caption, st_color)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        BENCH_SCHEMA_VERSION, CurveSpec, DailyIncidentTotals, GpuSelector, MemorySpec, PriorTuning,
        ProfileId, StressFailure, TuningProfile,
    };

    fn profile(mv: u32) -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("daily").unwrap(),
            name: "Daily".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: mv,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        }
    }

    fn view(incidents: Option<(u32, u32)>) -> TrackRecordView {
        TrackRecordView::combine(
            profile(900),
            None,
            incidents.map(|(unclean_stops, driver_resets)| DailyIncidentTotals {
                profile_id: ProfileId::new("daily").unwrap(),
                since_unix_s: 1_765_000_000,
                unclean_stops,
                driver_resets,
                last_incident_unix_s: (unclean_stops + driver_resets > 0).then_some(1_765_400_000),
            }),
        )
    }

    fn record(mv: u32, status: StressStatus) -> StressRecord {
        StressRecord {
            app_version: None,
            context: None,
            workload_revision: None,
            scene: Default::default(),
            schema_version: BENCH_SCHEMA_VERSION,
            id: "s".into(),
            created_unix_s: 0,
            finished_unix_s: None,
            profile: profile(mv),
            minutes: 30,
            status,
            elapsed_s: 0,
            checks_passed: 0,
            gpu_name: None,
            workload_adapter: None,
            minutes_log: Vec::new(),
            prior: PriorTuning::Stock,
            boot_time_unix_s: 0,
            started_unix_s: 0,
            prior_revision: None,
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: millivolt_shared::RestoreStatus::None,
            baseline_driver_reset_unix_s: None,
        }
    }

    #[test]
    fn gaming_time_wording() {
        assert_eq!(gaming_text(0), "0 min");
        assert_eq!(gaming_text(45 * 60_000), "45 min");
        assert_eq!(gaming_text(7 * 3_600_000 + 12 * 60_000), "7.2 h");
        assert_eq!(gaming_text(128 * 3_600_000), "128 h");
    }

    #[test]
    fn incidents_are_reported_never_judged() {
        let (v, cap, col) = incident_cell(&view(Some((0, 0))));
        assert_eq!(
            (v.as_str(), cap.as_str(), col),
            ("None", "crashes or driver resets", mint())
        );
        let (v, cap, col) = incident_cell(&view(Some((1, 2))));
        assert_eq!(v, "1 crash, 2 driver resets");
        assert!(cap.starts_with("last on 2025-"));
        assert_eq!(col, AMBER);
        // No service totals: shown as n/a, never as zero.
        assert_eq!(incident_cell(&view(None)).0, "n/a");
        for text in [v, cap] {
            assert!(!text.to_lowercase().contains("stable"));
        }
    }

    #[test]
    fn stress_cell_uses_the_newest_finished_test_of_these_settings() {
        let v = view(Some((0, 0)));
        assert_eq!(stress_cell(&v, &[]).0, "Not tested");
        let failed = StressStatus::Failed {
            reason: StressFailure::DriverReset,
            detail: None,
        };
        // Newest first: a stopped test is skipped, the failure before it counts.
        let records = [
            record(900, StressStatus::Stopped),
            record(900, failed),
            record(900, StressStatus::Passed),
        ];
        assert_eq!(stress_cell(&v, &records).0, "Failed");
        // A test of other settings doesn't count.
        assert_eq!(
            stress_cell(&v, &[record(875, StressStatus::Passed)]).0,
            "Not tested"
        );
        assert_eq!(
            stress_cell(&v, &[record(900, StressStatus::Passed)]).1,
            "30 min · Classic"
        );
    }

    #[test]
    fn failed_everyday_banner_follows_the_newest_finished_test() {
        use crate::stress::failed_test_of;
        let failed = || StressStatus::Failed {
            reason: StressFailure::DriverReset,
            detail: None,
        };
        let daily = profile(900);
        assert!(failed_test_of(&daily, &[]).is_none());
        assert!(
            failed_test_of(
                &daily,
                &[record(900, StressStatus::Stopped), record(900, failed())]
            )
            .is_some()
        );
        // A newer pass of the same settings clears it; other settings never count.
        assert!(
            failed_test_of(
                &daily,
                &[record(900, StressStatus::Passed), record(900, failed())]
            )
            .is_none()
        );
        assert!(failed_test_of(&daily, &[record(875, failed())]).is_none());
        // Same curve under another name is the same on the card.
        let mut renamed = record(900, failed());
        renamed.profile.id = ProfileId::new("crash-profile").unwrap();
        assert!(failed_test_of(&daily, &[renamed]).is_some());
    }
}
