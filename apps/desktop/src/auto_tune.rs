//! Auto-tune is a view over the desktop job. Nothing here applies a trial directly.
use crate::{
    benchmark::{clock, millivolt_bench_time, step_text},
    theme::{
        AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, ca, cyan, faint, line, mint, muted, text,
        text_strong, white,
    },
    view::{MainView, NavTab, short_gpu_name},
    widgets::{
        Btn, badge, banner, banner_text, button, button_sm, centered_label, group, grouped, ico,
        icon_button, icons, page_header, section_label_with, segmented, star_button, switch,
    },
};
use gpui::{
    AnyElement, Context, Div, FontWeight, PathBuilder, SharedString, canvas, div, point,
    prelude::*, px, relative,
};
use millivolt_desktop_core::core::{
    AutoTuneDecision as Decision, AutoTuneGoal as Goal, AutoTuneRecommendation, AutoTuneRecord,
    AutoTuneStage as Stage, AutoTuneState as State, AutoTuneTrial as Trial, Review,
    SAME_POWER_AS_STOCK, Symptom, auto_tune_minutes, same_power_as_stock, saved_with_settings,
};
use millivolt_shared::{
    ActiveTuningState, CollectionView, CurveSpec, MemorySpec, SafetyState, SessionKind,
    StorageHealth, TuningProfile, tuning_fingerprint,
};

#[derive(Clone)]
pub enum Confirm {
    Start,
    Resume,
    Discard,
    ClearResults,
    Improve(TuningProfile),
    Reviewed(TuningProfile, Box<Review>),
}

fn line_up() -> Div {
    div().flex().items_center().justify_between().gap(px(10.))
}
fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c(muted()))
        .child(text.into())
}
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(text_strong()))
        .child(text.into())
}
fn panel() -> Div {
    group().p(px(17.)).gap(px(10.)).mt(px(16.))
}
fn metric(label: &'static str, value: String) -> Div {
    div().flex_1().child(note(label)).child(
        div()
            .mt(px(2.))
            .text_size(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(value),
    )
}
fn stage(t: &Trial) -> (usize, String) {
    let (index, text) = match t.stage {
        Stage::FindVoltage => (1, "Finding the voltage range"),
        Stage::CheckMargin => (1, "Checking the voltage margin"),
        Stage::ProbeClock => (2, "Testing higher clocks"),
        Stage::CheckBoost => (2, "Checking the clock margin"),
        Stage::TuneMemory => (3, "Testing memory speed"),
        Stage::Verify => (4, "Verifying stability"),
        Stage::Compare => (5, "Comparing performance"),
        Stage::Confirm => (5, "Confirming the result"),
    };
    let text = match (t.stage, t.goal) {
        (Stage::Verify, Some(g)) => format!("Verifying {}", g.name()),
        (Stage::Compare, Some(g)) => format!("Comparing {}", g.name()),
        (Stage::Confirm, Some(g)) => format!("Confirming {}", g.name()),
        _ => text.into(),
    };
    (index, text)
}
/// "About 35 minutes", "About 1 h 25 min", rounded to 5 minutes.
fn duration(minutes: u32) -> String {
    let m = (minutes + 2) / 5 * 5;
    match (m / 60, m % 60) {
        (0, m) => format!("About {m} minutes"),
        (h, 0) => format!("About {h} h"),
        (h, m) => format!("About {h} h {m} min"),
    }
}
fn format_run_duration(secs: u32) -> String {
    let mins = (secs + 30) / 60;
    if mins == 0 {
        "< 1 min".into()
    } else if mins < 60 {
        format!("{mins} min")
    } else if mins.is_multiple_of(60) {
        format!("{} h", mins / 60)
    } else {
        format!("{} h {} min", mins / 60, mins % 60)
    }
}
fn goals_heading(goals: &[Goal]) -> String {
    if goals.is_empty() {
        "More stable".to_owned()
    } else {
        goals
            .iter()
            .map(|g| g.name())
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }
}
fn goal_display_rank(g: Goal) -> usize {
    match g {
        Goal::Efficiency => 0,
        Goal::Balanced => 1,
        Goal::Performance => 2,
    }
}

/// Indices into `results` sorted in Efficiency -> Balanced -> Performance display order,
/// preserving original indices for archive actions and curve selection.
fn ordered_result_indices(results: &[AutoTuneRecommendation]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..results.len()).collect();
    order.sort_by_key(|&i| {
        results[i]
            .goals
            .iter()
            .map(|&g| goal_display_rank(g))
            .min()
            .unwrap_or(usize::MAX)
    });
    order
}

fn goal_note(g: Goal) -> &'static str {
    match g {
        Goal::Balanced => "Balances speed and power savings.",
        Goal::Efficiency => "Stock speed at the lowest power.",
        Goal::Performance => "The most speed within Stock's power.",
    }
}
fn target(p: &TuningProfile) -> Option<(u32, u32)> {
    if let CurveSpec::AdaptiveV1 {
        max_mv,
        mhz_at_max: mhz,
        ..
    }
    | CurveSpec::Custom {
        max_mv,
        mhz_at_max: Some(mhz),
    } = p.curve
    {
        Some((max_mv, mhz))
    } else {
        None
    }
}
fn signed(n: i64, unit: &str) -> String {
    if n < 0 {
        format!("\u{2212}{} {unit}", -n)
    } else {
        format!("+{n} {unit}")
    }
}

/// Settings-only comparison against the current everyday profile (never estimates FPS or watts).
fn everyday_diff(current: &TuningProfile, candidate: &TuningProfile) -> Option<String> {
    if current.is_stock() {
        return None;
    }
    if tuning_fingerprint(current) == tuning_fingerprint(candidate) {
        return Some(format!(
            "Matches your current everyday profile ({}).",
            current.name
        ));
    }
    let (Some((cur_mv, cur_mhz)), Some((cand_mv, cand_mhz))) = (target(current), target(candidate))
    else {
        return Some(format!(
            "Compared with Stock. Your current everyday profile is {}.",
            current.name
        ));
    };
    let mut parts = Vec::new();
    let d_mv = i64::from(cand_mv) - i64::from(cur_mv);
    let d_mhz = i64::from(cand_mhz) - i64::from(cur_mhz);
    if d_mv != 0 {
        parts.push(signed(d_mv, "mV"));
    }
    if d_mhz != 0 {
        parts.push(signed(d_mhz, "MHz"));
    }
    let cur_mem = match current.memory {
        MemorySpec::OffsetMhz(n) => n,
        _ => 0,
    };
    let cand_mem = match candidate.memory {
        MemorySpec::OffsetMhz(n) => n,
        _ => 0,
    };
    let d_mem = i64::from(cand_mem) - i64::from(cur_mem);
    if d_mem != 0 {
        if cand_mem == 0 {
            parts.push("Stock memory".into());
        } else {
            parts.push(format!("{} memory", signed(d_mem, "MHz")));
        }
    }
    if parts.is_empty() {
        return Some(format!(
            "Matches your current everyday profile ({}).",
            current.name
        ));
    }
    let summary = if d_mv == 0 && d_mhz == 0 {
        format!("Same core \u{b7} {}", parts.join(" \u{b7} "))
    } else {
        parts.join(" \u{b7} ")
    };
    Some(format!("vs everyday ({}): {summary}", current.name))
}

fn settings(p: &TuningProfile) -> Div {
    let (mv, mhz) = target(p).map_or(("Stock".into(), "Stock".into()), |(v, h)| {
        (format!("{v} mV"), format!("{h} MHz"))
    });
    let mem = match p.memory {
        MemorySpec::OffsetMhz(n) => format!("{n:+} MHz"),
        _ => "Stock".into(),
    };
    line_up()
        .child(metric("Voltage cap", mv))
        .child(metric("Target clock", mhz))
        .child(metric("Memory", mem))
}

// Normalized positions, with y increasing downwards. Shared by the small
// onboarding illustrations and the measured Stock plot.
type Stroke = (u32, Vec<(f32, f32)>);
fn plot(lines: Vec<Stroke>, marker: Option<(f32, f32)>, grid: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let pos = |x: f32, y: f32| {
                point(
                    bounds.origin.x + bounds.size.width * x,
                    bounds.origin.y + bounds.size.height * y,
                )
            };
            let mut draw = |pts: &[(f32, f32)], color: gpui::Hsla, width: f32| {
                if pts.len() < 2 {
                    return;
                }
                let mut path = PathBuilder::stroke(px(width));
                path.move_to(pos(pts[0].0, pts[0].1));
                for &(x, y) in &pts[1..] {
                    path.line_to(pos(x, y));
                }
                if let Ok(p) = path.build() {
                    window.paint_path(p, color);
                }
            };
            if grid {
                for i in 0..=4 {
                    let f = i as f32 / 4.;
                    draw(&[(0., f), (1., f)], white(0.08), 1.);
                    draw(&[(f, 0.), (f, 1.)], white(0.04), 1.);
                }
            }
            for (color, pts) in &lines {
                draw(pts, c(*color), if grid { 2. } else { 1.7 });
            }
            if let Some((x, y)) = marker {
                draw(&[(x, 1.), (x, y), (1., y)], ca(mint(), 0.65), 1.);
                let center = pos(x, y);
                for (r, alpha) in [(9., 0.17), (4., 1.)] {
                    let r = px(r);
                    let mut dot = PathBuilder::fill();
                    dot.move_to(point(center.x - r, center.y));
                    dot.arc_to(
                        point(r, r),
                        px(0.),
                        false,
                        true,
                        point(center.x + r, center.y),
                    );
                    dot.arc_to(
                        point(r, r),
                        px(0.),
                        false,
                        true,
                        point(center.x - r, center.y),
                    );
                    dot.close();
                    if let Ok(p) = dot.build() {
                        window.paint_path(p, ca(mint(), alpha));
                    }
                }
            }
        },
    )
    .size_full()
}
fn intro() -> Div {
    let steps = [
        (
            "Measure Stock",
            "Cold Current measures speed and power.",
            vec![(
                cyan(),
                vec![
                    (0., 0.8),
                    (0.1, 0.75),
                    (0.16, 0.35),
                    (0.25, 0.5),
                    (0.34, 0.12),
                    (0.43, 0.24),
                    (0.51, 0.08),
                    (0.64, 0.4),
                    (0.75, 0.15),
                    (0.86, 0.24),
                    (1., 0.13),
                ],
            )],
        ),
        (
            "Tune voltage and clock speed",
            "Millivolt varies the load to test each setting.",
            vec![
                (
                    SLATE,
                    vec![(0., 0.9), (0.4, 0.67), (0.76, 0.32), (1., 0.23)],
                ),
                (
                    mint(),
                    vec![(0., 0.78), (0.34, 0.32), (0.58, 0.11), (1., 0.11)],
                ),
            ],
        ),
        (
            "Verify and compare",
            "Compare FPS and watts with Stock.",
            vec![
                (SLATE, vec![(0., 0.1), (0.65, 0.1)]),
                (cyan(), vec![(0., 0.27), (0.8, 0.27)]),
                (SLATE, vec![(0., 0.65), (1., 0.65)]),
                (mint(), vec![(0., 0.82), (0.73, 0.82)]),
            ],
        ),
    ];
    grouped(
        steps
            .into_iter()
            .enumerate()
            .map(|(i, (label, desc, lines))| {
                line_up()
                    .px(px(18.))
                    .min_h(px(82.))
                    .py(px(6.))
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(ca(cyan(), 0.3))
                            .bg(ca(cyan(), 0.09))
                            .text_color(c(cyan()))
                            .text_size(px(13.))
                            .child(centered_label((i + 1).to_string(), 13., 26.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(title(label))
                            .child(note(desc).mt(px(3.))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(96.))
                            .h(px(36.))
                            .child(plot(lines, None, false)),
                    )
                    .into_any_element()
            })
            .collect(),
    )
    .debug_selector(|| "tune-steps".into())
}
/// `power` reads a change within the measurement noise as [`SAME_POWER_AS_STOCK`].
fn comparison(
    label: &'static str,
    unit: &'static str,
    stock: f64,
    result: f64,
    color: u32,
    power: bool,
) -> Div {
    let pct = if stock > 0.0 && stock.is_finite() && result.is_finite() {
        let change = (result / stock - 1.) * 100.;
        if power && same_power_as_stock(change) {
            SAME_POWER_AS_STOCK.into()
        } else {
            format!("{change:+.1}%")
        }
    } else {
        "—".into()
    };
    let max_val = stock.max(result);
    let mut block = div().flex().flex_col().gap(px(5.)).child(
        line_up()
            .child(
                title(label)
                    .h(px(22.))
                    .line_height(crate::theme::cap_centered_line_height(14., 22.)),
            )
            .child(badge(pct, color)),
    );
    for (name, value, tint) in [("Stock", stock, SLATE), ("Tuned", result, color)] {
        let ratio = if max_val > 0.0 && value.is_finite() {
            (value / max_val).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        block = block.child(
            line_up()
                .child(note(name).w(px(55.)))
                .child(
                    div().flex_1().child(
                        div()
                            .h(px(7.))
                            .rounded_full()
                            .bg(c(tint))
                            .w(relative(ratio)),
                    ),
                )
                .child(
                    div()
                        .w(px(80.))
                        .text_right()
                        .text_size(px(13.))
                        .child(format!("{value:.1} {unit}")),
                ),
        );
    }
    block
}

impl MainView {
    fn curve(&self, p: Option<&TuningProfile>) -> Div {
        panel().child(self.curve_body(p))
    }

    fn curve_body(&self, p: Option<&TuningProfile>) -> Div {
        let Some(reference) = &self.snapshot.reference_curve else {
            return div().child(note("Waiting for the Stock curve…"));
        };
        let mut points: Vec<_> = reference.curve.iter().map(|v| (v.mv, v.mhz)).collect();
        points.sort_unstable();
        if points.len() < 2 {
            return div().child(note("Stock curve unavailable."));
        }
        let selected = p.and_then(target);
        let (lo, hi) = (points[0].0, points.last().unwrap().0);
        let min = points
            .iter()
            .map(|v| v.1)
            .chain(selected.map(|v| v.1))
            .min()
            .unwrap()
            .saturating_sub(50);
        let max = points
            .iter()
            .map(|v| v.1)
            .chain(selected.map(|v| v.1))
            .max()
            .unwrap()
            .saturating_add(100);
        let normalize = |(mv, mhz): (u32, u32)| {
            (
                (mv.saturating_sub(lo) as f32 / (hi - lo).max(1) as f32).min(1.),
                (max - mhz) as f32 / (max - min) as f32,
            )
        };
        let data = points.into_iter().map(normalize).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                line_up()
                    .child(
                        title("Clock speed (MHz)")
                            .h(px(22.))
                            .line_height(crate::theme::cap_centered_line_height(14., 22.)),
                    )
                    .child(line_up().child(badge("Stock", SLATE)).when_some(
                        selected,
                        |d, (v, h)| {
                            d.child(badge(format!("Target  {v} mV \u{b7} {h} MHz"), mint()))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .text_right()
                            .w(px(48.))
                            .child(note(format!("{max}")))
                            .child(note(format!("{}", min.midpoint(max))))
                            .child(note(min.to_string())),
                    )
                    .child(div().flex_1().h(px(135.)).py(px(7.)).child(plot(
                        vec![(SLATE, data)],
                        selected.map(normalize),
                        true,
                    ))),
            )
            .child(
                line_up()
                    .ml(px(60.))
                    .child(note(format!("{lo} mV")))
                    .child(note(format!("{} mV", lo.midpoint(hi))))
                    .child(note(format!("{hi} mV"))),
            )
    }

    fn curve_for_results_body(
        &self,
        results: &[AutoTuneRecommendation],
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected_idx = self.tune_curve_goal.min(results.len().saturating_sub(1));
        let selected = results.get(selected_idx).map(|r| &r.profile);
        let mut body = self.curve_body(selected);
        if results.len() > 1 {
            let order = ordered_result_indices(results);
            let switcher =
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .mt(px(4.))
                    .children(order.into_iter().map(|orig_idx| {
                        let r = &results[orig_idx];
                        button_sm(
                            SharedString::from(format!("{id_prefix}-{orig_idx}")),
                            goals_heading(&r.goals),
                            if orig_idx == selected_idx {
                                Btn::Primary
                            } else {
                                Btn::Secondary
                            },
                            true,
                            cx.listener(move |this, _, _, cx| {
                                this.tune_curve_goal = orig_idx;
                                cx.notify();
                            }),
                        )
                    }));
            body = body.child(switcher);
        }
        body
    }

    fn curve_for_results(
        &self,
        results: &[AutoTuneRecommendation],
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        panel().child(self.curve_for_results_body(results, id_prefix, cx))
    }

    fn save_result_button(
        &self,
        index: usize,
        to_save: TuningProfile,
        is_saved: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        button(
            SharedString::from(format!("tune-save-{index}")),
            if is_saved { "Saved" } else { "Save profile" },
            Btn::Secondary,
            self.busy.is_none() && !is_saved,
            cx.listener(move |this, _, _, cx| {
                let profile = to_save.clone();
                this.background_action(
                    "save-auto-profile",
                    cx,
                    move |core| core.save_auto_tune_profile(&profile),
                    |this, message, cx| this.show_notice(message, cx),
                );
            }),
        )
    }
    /// Full visual results body for a verified Auto-tune recommendation (shared between
    /// standalone finished cards and sections inside an expanded **Past runs** card).
    fn tune_result_body(
        &self,
        result: &AutoTuneRecommendation,
        stock_fps: f64,
        stock_watts: f64,
        everyday: Option<&TuningProfile>,
        actions: Div,
    ) -> Div {
        let heading = goals_heading(&result.goals);
        let detail = result.goals.first().map_or(
            "This adjustment passed verification and comparison with Stock.",
            |&g| goal_note(g),
        );
        let diff = everyday.and_then(|d| everyday_diff(d, &result.profile));
        let goal_color = crate::theme::accent_color(
            crate::theme::active_theme(),
            match result.goals.first().copied().map_or(1, goal_display_rank) {
                0 => millivolt_shared::AppAccent::Jade,
                2 => millivolt_shared::AppAccent::Lavender,
                _ => millivolt_shared::AppAccent::Glacier,
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(ca(goal_color, 0.45))
                    .bg(ca(goal_color, 0.08))
                    .px(px(16.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(text_strong()))
                            .child(heading),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(mint()))
                            .child("Verification passed"),
                    ),
            )
            .child(note(detail))
            .child(settings(&result.profile))
            .when_some(
                result.measured.stock_memory_gbs.zip(result.measured.bandwidth_gbs),
                |d, (base, verified)| {
                    d.child(note(format!(
                        "Memory bandwidth rose from {base:.1} GB/s at Stock memory to {verified:.1} GB/s."
                    )))
                },
            )
            .when_some(diff, |d, text| d.child(note(text)))
            .child(comparison(
                "Performance",
                "FPS",
                stock_fps,
                result.measured.fps,
                cyan(),
                false,
            ))
            .child(comparison(
                "GPU power",
                "W",
                stock_watts,
                result.measured.watts,
                mint(),
                true,
            ))
            .child(line_up().child(div()).child(actions))
    }

    /// Step 2 of **Improve stability**: what the user saw. Each choice leads to a review of
    /// a temporary copy; nothing is applied yet.
    fn symptom_picker(&self, profile: &TuningProfile, cx: &mut Context<Self>) -> Div {
        const CHOICES: [(&str, &str, &str, Symptom); 6] = [
            (
                "heavy",
                "Heavy games",
                "Crashes or driver resets under full load.",
                Symptom::Heavy,
            ),
            (
                "menus",
                "Menus or light games",
                "Hangs at medium clocks, in menus or older games.",
                Symptom::Menus,
            ),
            (
                "launch",
                "Opening apps",
                "Problems when a game or app starts.",
                Symptom::Launch,
            ),
            (
                "artifacts",
                "Visual artifacts",
                "Flickering, dots or wrong colors.",
                Symptom::Artifacts,
            ),
            (
                "mixed",
                "Mixed or unsure",
                "A conservative change to voltage and memory.",
                Symptom::Mixed,
            ),
            (
                "stock-problem",
                "Also happens at Stock",
                "Check the PC and driver first. No tuning change is proposed.",
                Symptom::AtStock,
            ),
        ];
        let mut grid = div()
            .grid()
            .grid_cols(if self.narrow { 1 } else { 2 })
            .gap(px(8.))
            .mt(px(10.));
        for (id, label, detail, symptom) in CHOICES {
            let old = profile.clone();
            grid = grid.child(
                div()
                    .id(id)
                    .tab_index(0)
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(line())
                    .bg(white(0.02))
                    .cursor_pointer()
                    .hover(|st| st.bg(white(0.05)))
                    .focus_visible(crate::widgets::focus_ring)
                    .child(div().text_size(px(13.5)).text_color(c(text())).child(label))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(muted()))
                            .child(detail),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_symptom(&old, symptom, cx);
                    })),
            );
        }
        panel()
            .child(title(format!("Improve stability for {}", profile.name)))
            .child(note(
                "What did you notice? Symptoms guide the change but can't prove the cause. The \
                 original profile stays saved.",
            ))
            .child(grid)
            .child(line_up().mt(px(12.)).child(button(
                "cancel-symptom",
                "Cancel",
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| {
                    this.tune_confirm = None;
                    cx.notify();
                }),
            )))
    }

    fn choose_symptom(&mut self, old: &TuningProfile, symptom: Symptom, cx: &mut Context<Self>) {
        if symptom == Symptom::AtStock {
            match self.core.record_stability_report(
                millivolt_desktop_core::core::stock_profile(),
                symptom,
                None,
            ) {
                Ok(()) => {
                    self.tune_confirm = None;
                    self.show_notice(
                        "Noted. Run a Stock stress test and check the driver first. No tuning \
                         change is proposed.",
                        cx,
                    );
                }
                Err(e) => self.toast_error = Some(e),
            }
        } else {
            let old = old.clone();
            self.background_action("stability-review",cx,move |core| {
                core.review_stability(&old,symptom).map(|review|(old,review))
            },|this,(old,review),_| {
                if matches!(&this.tune_confirm,Some(Confirm::Improve(profile)) if profile == &old) {
                    this.tune_confirm=Some(Confirm::Reviewed(old,Box::new(review)));
                }
            });
        }
        cx.notify();
    }

    /// **Cards** or **Table** for finished results (remembered).
    fn results_view_toggle(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.entity().downgrade();
        segmented(
            "results-view",
            &[
                (CollectionView::Cards, "Cards".into()),
                (CollectionView::List, "Table".into()),
            ],
            self.snapshot.settings.results_view,
            true,
            move |v, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.edit_settings(cx, move |core| core.set_results_view(v));
                });
            },
        )
    }

    fn tune_result_card(
        &self,
        result: &AutoTuneRecommendation,
        stock_fps: f64,
        stock_watts: f64,
        everyday: Option<&TuningProfile>,
        actions: Div,
    ) -> Div {
        panel().child(self.tune_result_body(result, stock_fps, stock_watts, everyday, actions))
    }

    pub fn tune_notice(&self, cx: &mut Context<Self>) -> Div {
        banner(AMBER)
            .mt(px(16.))
            .child(banner_text(
                "Auto-tune is running",
                "Wait for it to finish before starting another test.",
                AMBER_TEXT,
            ))
            .child(button_sm(
                "show-tune",
                "Show Auto-tune",
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| this.switch_tab(NavTab::AutoTune, cx)),
            ))
    }

    fn tune_block(&self) -> Option<&'static str> {
        let Some(s) = &self.snapshot.service_state else {
            return Some("Waiting for the Millivolt service.");
        };
        if !self.snapshot.service_connected {
            return Some("The Millivolt service is unavailable.");
        }
        match s.safety {
            SafetyState::SafeMode { .. } => {
                return Some(
                    "Safe Mode is on. Review the recent crashes on the Tuning page before leaving Safe Mode.",
                );
            }
            SafetyState::AutoApplyPending { .. } => {
                return Some("Wait for your everyday profile to finish applying.");
            }
            _ => {}
        }
        if s.storage != StorageHealth::Healthy {
            return Some("The service cannot safely save settings.");
        }
        if s.pending_reboot {
            return Some("Restart Windows before tuning.");
        }
        if millivolt_shared::components::blocks_gpu_tests(s.component_activity.as_ref()) {
            return Some("Wait for the component update to finish.");
        }
        if self.snapshot.bench.paused.is_some() {
            return Some("Resume or finish the paused benchmark first.");
        }
        if !s.reference_curve_stored && s.active_tuning != ActiveTuningState::Stock {
            return Some("Return to Stock to capture your first reference curve.");
        }
        None
    }

    fn launch_tune(&mut self, action: Confirm, cx: &mut Context<Self>) {
        self.tune_confirm = None;
        self.tune_history_open = false;
        self.scroll_tab_to_top(NavTab::AutoTune);
        let result = match action {
            Confirm::Start => self.core.start_auto_tune(self.tune_goal_list(), false),
            Confirm::Resume => self.core.resume_auto_tune(),
            Confirm::Discard | Confirm::ClearResults => self.core.discard_auto_tune(),
            Confirm::Reviewed(p, review) => self.core.improve_auto_tune(p, *review),
            Confirm::Improve(_) => return,
        };
        if let Err(e) = result {
            self.toast_error = Some(e);
        }
        self.refresh(cx);
    }

    /// **Import** and **Export**, so a long search's results can be backed up and restored.
    fn tune_backup(
        &self,
        heading: &'static str,
        detail: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        panel()
            .child(
                line_up()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(title(heading))
                            .child(note(detail)),
                    )
                    .child(self.profile_backup_buttons(cx)),
            )
            .when_some(self.import_preview_note(), |d, preview| d.child(preview))
    }

    fn export_tune_record(&mut self, owner: isize, record: AutoTuneRecord, cx: &mut Context<Self>) {
        let suggested = self.core.default_auto_tune_record_export_path(&record);
        let record_id = record.id;
        self.pick_save_path(
            owner,
            suggested,
            "Millivolt profiles (*.json)",
            cx,
            move |this, path, cx| {
                this.export_result(this.core.export_auto_tune_record(&record_id, &path), cx)
            },
        );
    }

    /// Completed Auto-tune runs archived on disk. Each run expands to show the full verified
    /// comparison cards and Stock vs Target clock curve, with Save/Favorite and Export/Delete.
    fn tune_past_runs(&self, cx: &mut Context<Self>) -> Div {
        let imported = self.core.portable_history();
        if self.tune_history.is_empty() && imported.is_empty() {
            return panel()
                .child(title("No past runs yet"))
                .child(note(
                    "Completed Auto-tune runs are saved here automatically so you can review, save, favorite or export them later.",
                ));
        }
        let s = &self.snapshot;
        let favorites = &s.settings.favorite_profiles;
        let favorites_full = favorites.iter().all(Option::is_some);
        let everyday = s
            .service_state
            .as_ref()
            .and_then(|v| v.daily_profile.as_ref());
        let current_gpu =
            short_gpu_name(s.tuner_status.as_ref().and_then(|g| g.gpu_name.as_deref()));
        let count_label = if self.tune_history.len() == 1 {
            "1 saved".to_owned()
        } else {
            format!("{} saved", self.tune_history.len())
        };
        let mut list = div()
            .mt(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_label_with("Past runs", count_label));
        for record in &self.tune_history {
            let id = record.id.clone();
            let expanded = self.expanded_tune_run.as_deref() == Some(id.as_str());
            let when = millivolt_bench_time(record.created_unix_s);
            let gpu = short_gpu_name(Some(&record.gpu_name));
            let n = record.results.len();
            let count_txt = if n == 1 {
                "1 result".to_owned()
            } else {
                format!("{n} results")
            };
            let mut meta = vec![gpu.to_string(), count_txt];
            if let Some(secs) = record.duration_s {
                meta.push(format_run_duration(secs));
            }
            meta.push(millivolt_shared::app_version_label(
                record.app_version.as_deref(),
            ));
            let toggle_id = id.clone();
            let export_record = record.clone();
            let delete_id = id.clone();
            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .id(SharedString::from(format!("tune-history-toggle-{id}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(crate::widgets::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.expanded_tune_run.as_deref() == Some(toggle_id.as_str()) {
                                this.expanded_tune_run = None;
                            } else {
                                this.expanded_tune_run = Some(toggle_id.clone());
                                this.tune_curve_goal = 0;
                            }
                            cx.notify();
                        }))
                        .child(
                            ico(
                                if expanded {
                                    icons::CHEVRON_DOWN
                                } else {
                                    icons::CHEVRON_RIGHT
                                },
                                14.,
                            )
                            .text_color(c(muted())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(text_strong()))
                                        .truncate()
                                        .child(when),
                                )
                                .child(note(meta.join(" \u{b7} "))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(button_sm(
                            SharedString::from(format!("tune-history-export-{id}")),
                            "Export",
                            Btn::Secondary,
                            self.busy.is_none(),
                            cx.listener(move |this, _, window, cx| {
                                this.export_tune_record(
                                    crate::view::hwnd_of(window),
                                    export_record.clone(),
                                    cx,
                                )
                            }),
                        ))
                        .child(icon_button(
                            SharedString::from(format!("tune-history-delete-{id}")),
                            icons::TRASH,
                            self.busy.is_none(),
                            cx.listener(move |this, _, _, cx| {
                                this.request_delete(
                                    crate::view::DeleteItem::Search(delete_id.clone()),
                                    cx,
                                )
                            }),
                        )),
                );

            let mut card = group()
                .overflow_hidden()
                .child(div().px(px(16.)).py(px(13.)).child(header));
            if expanded {
                card = card.child(
                    div()
                        .px(px(17.))
                        .py(px(9.))
                        .border_t_1()
                        .border_color(line())
                        .bg(white(0.02))
                        .child(note(format!(
                            "Stock baseline: {:.1} FPS \u{b7} {:.1} W",
                            record.stock.fps, record.stock.watts
                        ))),
                );
                for index in ordered_result_indices(&record.results) {
                    let result = &record.results[index];
                    let saved = saved_with_settings(&s.settings.custom_profiles, &result.profile)
                        .map(|p| p.id.clone());
                    let is_saved = saved.is_some();
                    let starred = saved
                        .as_ref()
                        .is_some_and(|sid| favorites.iter().flatten().any(|f| f == sid));
                    let save_rec_id = id.clone();
                    let star_rec_id = id.clone();
                    let save_btn = button(
                        SharedString::from(format!("tune-hist-save-{id}-{index}")),
                        if is_saved { "Saved" } else { "Save profile" },
                        Btn::Secondary,
                        self.busy.is_none() && !is_saved,
                        cx.listener(move |this, _, _, cx| {
                            match this
                                .core
                                .save_archived_auto_tune_profile(&save_rec_id, index)
                            {
                                Ok(message) => this.show_notice(message, cx),
                                Err(e) => this.toast_error = Some(e),
                            }
                            this.refresh(cx);
                        }),
                    );
                    let fav_btn = star_button(
                        SharedString::from(format!("tune-hist-star-{id}-{index}")),
                        Some(if favorites_full && !starred {
                            "Favorites full"
                        } else {
                            "Favorite"
                        }),
                        starred,
                        self.busy.is_none() && (starred || !favorites_full),
                        cx.listener(move |this, _, _, cx| {
                            let star_rec_id = star_rec_id.clone();
                            let saved = saved.clone();
                            this.background_action(
                                "favorite-result",
                                cx,
                                move |core| match (&saved, starred) {
                                    (Some(sid), true) => core.toggle_favorite(sid).map(|_| None),
                                    _ => core
                                        .save_archived_auto_tune_favorite(&star_rec_id, index)
                                        .map(Some),
                                },
                                |this, message, cx| {
                                    if let Some(message) = message {
                                        this.show_notice(message, cx)
                                    }
                                },
                            );
                        }),
                    );
                    let actions = div().flex().gap(px(8.)).child(save_btn).child(fav_btn);
                    card = card.child(
                        div()
                            .px(px(17.))
                            .py(px(16.))
                            .border_t_1()
                            .border_color(line())
                            .child(self.tune_result_body(
                                result,
                                record.stock.fps,
                                record.stock.watts,
                                everyday,
                                actions,
                            )),
                    );
                }
                if !record.results.is_empty() {
                    let curve_section = if current_gpu == gpu {
                        self.curve_for_results_body(
                            &record.results,
                            &format!("tune-hist-curve-{id}"),
                            cx,
                        )
                    } else {
                        div().child(note(
                            "The Stock voltage curve is only shown for the graphics card currently installed.",
                        ))
                    };
                    card = card.child(
                        div()
                            .px(px(17.))
                            .py(px(16.))
                            .border_t_1()
                            .border_color(line())
                            .child(curve_section),
                    );
                }
            }
            list = list.child(card);
        }
        if !imported.is_empty() {
            let count_label = if imported.len() == 1 {
                "1 run".to_owned()
            } else {
                format!("{} runs", imported.len())
            };
            list = list
                .child(section_label_with("Imported", count_label))
                .child(note(
                    "Historical measurements only. These results do not verify settings on this PC.",
                ));
            for run in imported.iter().rev() {
                let mut card = panel().child(title(format!(
                    "{} \u{b7} {}",
                    millivolt_bench_time(run.created_unix_s),
                    run.gpu_name
                )));
                for result in &run.results {
                    card = card.child(note(format!(
                        "{} \u{b7} {} \u{b7} {:.1} FPS \u{b7} {:.1} W",
                        result
                            .goals
                            .iter()
                            .map(|g| g.name())
                            .collect::<Vec<_>>()
                            .join(", "),
                        crate::tuning::profile_settings(&result.profile),
                        result.measured.fps,
                        result.measured.watts
                    )));
                }
                list = list.child(card);
            }
        }
        list
    }

    /// The chosen results, in verification order.
    fn tune_goal_list(&self) -> Vec<Goal> {
        Goal::ALL
            .into_iter()
            .zip(self.tune_goals)
            .filter_map(|(g, on)| on.then_some(g))
            .collect()
    }

    /// One switch per result, in Efficiency -> Balanced -> Performance order, with what each
    /// gives and how long the search takes. Returns `(cards, summary)` so the caller can pair
    /// the cards with `How it works` in a shared row on wide windows.
    fn tune_goal_parts(&self, cx: &mut Context<Self>) -> (Div, Div) {
        let chosen = self.tune_goal_list();
        let mut goal_indices: Vec<usize> = (0..Goal::ALL.len()).collect();
        goal_indices.sort_by_key(|&i| goal_display_rank(Goal::ALL[i]));
        let mode = crate::theme::active_theme();
        let rows: Vec<gpui::AnyElement> = goal_indices
            .into_iter()
            .map(|i| {
                let g = Goal::ALL[i];
                let on = self.tune_goals[i];
                let (goal_accent, icon) = match g {
                    Goal::Efficiency => (millivolt_shared::AppAccent::Jade, icons::LEAF),
                    Goal::Balanced => (millivolt_shared::AppAccent::Glacier, icons::STOCK),
                    Goal::Performance => (millivolt_shared::AppAccent::Lavender, icons::TREND),
                };
                let goal_color = crate::theme::accent_color(mode, goal_accent);
                line_up()
                    .flex_1()
                    .min_h(px(76.))
                    .px(px(16.))
                    .py(px(10.))
                    .gap(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .when(on, |d| {
                        d.bg(ca(goal_color, 0.08))
                            .border_color(ca(goal_color, 0.45))
                    })
                    .when(!on, |d| {
                        d.bg(crate::widgets::card_bg()).border_color(line())
                    })
                    .child(ico(icon, 17.).text_color(if on {
                        c(goal_color)
                    } else {
                        ca(goal_color, 0.75)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(14.))
                                    .text_color(c(text_strong()))
                                    .child(g.name()),
                            )
                            .child(
                                div()
                                    .mt(px(3.))
                                    .text_size(px(12.))
                                    .text_color(c(muted()))
                                    .child(goal_note(g)),
                            ),
                    )
                    .child(switch(
                        SharedString::from(format!("tune-goal-{i}")),
                        on,
                        self.busy.is_none(),
                        cx.listener(move |this, _, _, cx| {
                            this.tune_goals[i] = !on;
                            cx.notify();
                        }),
                    ))
                    .into_any_element()
            })
            .collect();
        let summary = match chosen.len() {
            0 => "Choose at least one result.".to_owned(),
            n => format!(
                "{} for {}. Settings that fail add time.",
                duration(auto_tune_minutes(&chosen)),
                match n {
                    1 => "one result",
                    2 => "two results",
                    _ => "three results",
                }
            ),
        };
        let cards = div()
            .debug_selector(|| "tune-goals".into())
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(rows);
        let summary_el = div()
            .mt(px(10.))
            .text_size(px(12.))
            .text_color(c(if chosen.is_empty() {
                AMBER_TEXT
            } else {
                muted()
            }))
            .child(summary);
        (cards, summary_el)
    }

    fn tune_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: Confirm,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let discard = matches!(action, Confirm::Discard);
        let clear = matches!(action, Confirm::ClearResults);
        button(
            id,
            label,
            if discard {
                Btn::Danger
            } else if clear {
                Btn::Secondary
            } else {
                Btn::Primary
            },
            self.busy.is_none()
                && !self.core.bench_running()
                && (discard || clear || self.tune_block().is_none())
                && !(matches!(action, Confirm::Start) && self.tune_goal_list().is_empty()),
            cx.listener(move |this, _, _, cx| {
                this.tune_confirm = Some(action.clone());
                cx.notify();
            }),
        )
    }

    fn tune_live(
        &self,
        trial: Option<Trial>,
        memory_limit: Option<i32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &self.snapshot.bench;
        let (index, heading) = trial.as_ref().map_or((0, "Measuring Stock".into()), stage);
        let steps: Vec<_> = (0..6)
            .filter(|&i| i != 3 || memory_limit.is_some())
            .collect();
        let bars = div().flex().gap(px(5.)).children(steps.iter().map(|&i| {
            div().flex_1().h(px(5.)).rounded_full().bg(if i < index {
                c(mint())
            } else if i == index {
                c(AMBER)
            } else {
                white(0.1)
            })
        }));
        let gpu = self.snapshot.telemetry.as_ref().map(|s| &s.gpu);
        let mhz = gpu
            .and_then(|g| g.clock_mhz)
            .map_or("n/a".into(), |v| format!("{v} MHz"));
        let profile = trial.as_ref().map(|t| &t.profile);
        div()
            .flex()
            .flex_col()
            .child(
                panel()
                    .child(
                        line_up()
                            .child(badge("Cold Current \u{b7} Background", AMBER))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(
                                        note(format!(
                                            "Elapsed {}",
                                            clock(self.core.bench_elapsed().as_secs() as u32)
                                        ))
                                        .h(px(26.))
                                        .line_height(
                                            crate::theme::cap_centered_line_height(12., 26.),
                                        ),
                                    )
                                    .child(button_sm(
                                        "tune-stop",
                                        "Stop",
                                        Btn::Secondary,
                                        true,
                                        cx.listener(|this, _, _, cx| {
                                            this.core.abort_benchmark();
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(title(heading).text_size(px(19.)))
                    .child(bars)
                    .child(
                        line_up()
                            .child(note(format!(
                                "Stage {} of {}",
                                steps.iter().filter(|&&i| i <= index).count(),
                                steps.len()
                            )))
                            .child(note(step_text(p))),
                    )
                    .child(note(memory_limit.map_or_else(
                        || "Memory stays at Stock for this search.".to_owned(),
                        |mhz| format!("Memory offset limit: +{mhz} MHz"),
                    )))
                    .when_some(profile, |d, p| d.child(settings(p))),
            )
            .child(self.curve(profile))
            .child(panel().child(self.live_readings("GPU clock", mhz).pt(px(0.)).border_t_0()))
    }

    pub fn render_auto_tune(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let state = self.core.auto_tune_state();
        let can_show_history = !matches!(state, State::Preparing | State::Running { .. })
            && !self.core.bench_running()
            && !(s.bench.running && s.bench.kind != SessionKind::AutoTune);
        let history_btn = can_show_history.then(|| {
            let label = if self.tune_history_open {
                "Back".to_owned()
            } else if self.tune_history.is_empty() && s.settings.portable_runs.is_empty() {
                "Past runs".to_owned()
            } else {
                format!(
                    "Past runs ({})",
                    self.tune_history.len() + s.settings.portable_runs.len()
                )
            };
            button_sm(
                "tune-past-runs-btn",
                label,
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| {
                    this.tune_confirm = None;
                    this.tune_history_open = !this.tune_history_open;
                    this.scroll_tab_to_top(NavTab::AutoTune);
                    if this.tune_history_open {
                        this.reload_history(cx);
                        if this.expanded_tune_run.is_none() {
                            this.expanded_tune_run =
                                this.tune_history.first().map(|r| r.id.clone());
                            this.tune_curve_goal = 0;
                        }
                    }
                    cx.notify();
                }),
            )
        });
        let mut page = div()
            .w_full()
            .flex()
            .flex_col()
            .text_color(c(text()))
            .child(
                line_up().child(page_header("Auto-tune")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .when_some(history_btn, |d, b| d.child(b))
                        .child(note(short_gpu_name(
                            s.tuner_status.as_ref().and_then(|g| g.gpu_name.as_deref()),
                        ))),
                ),
            );
        if can_show_history && self.tune_history_open {
            return page.child(self.tune_past_runs(cx));
        }
        if s.bench.running && s.bench.kind != SessionKind::AutoTune {
            let tab = if s.bench.kind == SessionKind::StressTest {
                NavTab::StressTest
            } else {
                NavTab::Benchmark
            };
            return page.child(
                banner(AMBER)
                    .mt(px(16.))
                    .child(banner_text(
                        "Another test is running",
                        "Wait for it to finish before starting Auto-tune.",
                        AMBER_TEXT,
                    ))
                    .child(button(
                        "tune-show-job",
                        "Show test",
                        Btn::Secondary,
                        true,
                        cx.listener(move |this, _, _, cx| this.switch_tab(tab, cx)),
                    )),
            );
        }
        if matches!(state, State::Preparing)
            || self.core.bench_running() && !matches!(state, State::Running { .. })
        {
            return page.child(
                panel()
                    .child(title("Preparing Auto-tune"))
                    .child(note(step_text(&s.bench)))
                    .child(button(
                        "tune-abort",
                        "Stop",
                        Btn::Danger,
                        true,
                        cx.listener(|this, _, _, _| {
                            this.core.abort_benchmark();
                        }),
                    )),
            );
        }
        if let State::Running { verified, .. } | State::Paused { verified, .. } = &state {
            for (index, result) in verified.iter().enumerate() {
                page = page.child(
                    panel()
                        .child(badge(
                            format!("{} verified", goals_heading(&result.goals)),
                            mint(),
                        ))
                        .child(settings(&result.profile))
                        .child(note(format!(
                            "{:.1} FPS at {:.1} W",
                            result.measured.fps, result.measured.watts
                        )))
                        .when(matches!(state, State::Paused { .. }), |d| {
                            d.child(
                                self.save_result_button(
                                    index,
                                    result.profile.clone(),
                                    saved_with_settings(
                                        &s.settings.custom_profiles,
                                        &result.profile,
                                    )
                                    .is_some(),
                                    cx,
                                ),
                            )
                        }),
                );
            }
        }
        if let State::Running {
            trial,
            memory_limit,
            ..
        } = state
        {
            return page.child(self.tune_live(trial, memory_limit, cx));
        }
        let blocked = self.tune_block();
        if let Some(reason) = blocked {
            page = page.child(banner(AMBER).mt(px(14.)).child(banner_text(
                "Auto-tune unavailable",
                reason,
                AMBER_TEXT,
            )));
        }
        if let Some(action) = self.tune_confirm.clone() {
            if let Confirm::Improve(p) = &action {
                return page.child(self.symptom_picker(p, cx));
            }
            let proposed = if let Confirm::Reviewed(old, review) = &action {
                Some(
                    panel()
                        .child(title(format!("Test a copy of {}", old.name)))
                        .child(note(match review.symptom {
                            Symptom::Heavy => "Increase upper voltage headroom.",
                            Symptom::Menus => {
                                "Reduce the clock target to ease the load in menus."
                            }
                            Symptom::Launch => {
                                "Lower the clock target for application launches."
                            }
                            Symptom::Artifacts => "Test with Stock memory and the core settings shown below.",
                            _ => "Increase voltage headroom and use Stock memory.",
                        }))
                        .when_some(review.goal, |d, g| {
                            d.child(note(format!("Originally tuned for {}. This test compares the adjustment with Stock.", g.name())))
                        })
                        .child(settings(&review.candidate))
                        .child(note("The original stays saved. Testing ends at Stock.")),
                )
            } else {
                None
            };
            let discard = matches!(action, Confirm::Discard);
            let clear = matches!(action, Confirm::ClearResults);
            let (heading, body, label) = match &action {
                Confirm::Discard => (
                    "Discard this search?",
                    "This removes the saved search and its results. Your everyday profile stays the same.",
                    "Discard",
                ),
                Confirm::ClearResults => (
                    "Clear these results?",
                    if matches!(
                        &state,
                        State::Finished {
                            result: Decision::Recommend { results, .. }
                        } if !results.is_empty()
                    ) {
                        "This clears the finished search from the top of the Auto-tune page. The run stays in Past runs, profiles you saved or favorited stay in Custom profiles, and your everyday profile stays the same."
                    } else {
                        "This clears the finished search from the Auto-tune page. Your everyday profile stays the same."
                    },
                    "Clear results",
                ),
                _ if s.mock_mode => (
                    "Run the simulation?",
                    "Demo mode uses simulated readings. Your graphics card and real profiles stay unchanged.",
                    "Run simulation",
                ),
                _ => (
                    "Ready to test your graphics card?",
                    "Save your work and close games. Auto-tune tests settings that can reset the graphics driver or freeze your PC. You may need to restart Windows. Your progress is saved before each trial.",
                    "Begin testing",
                ),
            };
            let length = matches!(action, Confirm::Start).then(|| {
                format!(
                    "{} for {}.",
                    duration(auto_tune_minutes(&self.tune_goal_list())),
                    self.tune_goal_list()
                        .into_iter()
                        .map(Goal::name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
            return page.child(
                panel()
                    .child(title(heading))
                    .when_some(proposed, |d, p| d.child(p))
                    .child(note(body))
                    .when_some(length, |d, text| d.child(note(text)))
                    .child(
                        line_up()
                            .justify_end()
                            .child(button(
                                "tune-cancel",
                                "Cancel",
                                Btn::Secondary,
                                true,
                                cx.listener(|this, _, _, cx| {
                                    this.tune_confirm = None;
                                    cx.notify();
                                }),
                            ))
                            .child(button(
                                "tune-accept",
                                label,
                                if discard {
                                    Btn::Danger
                                } else if clear {
                                    Btn::Secondary
                                } else {
                                    Btn::Primary
                                },
                                discard || clear || blocked.is_none(),
                                cx.listener(move |this, _, _, cx| {
                                    this.launch_tune(action.clone(), cx)
                                }),
                            )),
                    ),
            );
        }
        let discard = self.tune_button("tune-discard", "Discard", Confirm::Discard, cx);
        let clear_results = self.tune_button(
            "tune-clear-results",
            "Clear results",
            Confirm::ClearResults,
            cx,
        );
        match state {
            State::Idle => {
                let warning = banner_text(
                    "Save your work and close games first.",
                    "Fans get loud, and the card may whine or buzz under load. Both are normal. Your displays can turn off, but Millivolt keeps the PC awake until the search ends. The screen may go black during a driver reset. If your PC restarts, reopen Millivolt and choose Resume.",
                    AMBER_TEXT,
                );
                let (goal_cards, goal_summary) = self.tune_goal_parts(cx);
                let intro_and_goals = if self.split_tuning {
                    div()
                        .mt(px(18.))
                        .flex()
                        .flex_col()
                        .child(crate::alpine::paired(
                            true,
                            crate::alpine::heading("How it works").mb(px(10.)),
                            crate::alpine::heading("Choose results").mb(px(10.)),
                        ))
                        .child(crate::alpine::paired(
                            true,
                            div().flex().flex_col().child(intro().flex_grow(1.)),
                            div().flex().flex_col().child(goal_cards.flex_grow(1.)),
                        ))
                        .child(crate::alpine::paired(true, div(), goal_summary))
                } else {
                    div()
                        .child(
                            div()
                                .mt(px(18.))
                                .child(crate::alpine::heading("How it works").mb(px(10.)))
                                .child(intro()),
                        )
                        .child(
                            div()
                                .mt(px(18.))
                                .child(crate::alpine::heading("Choose results").mb(px(10.)))
                                .child(goal_cards)
                                .child(goal_summary),
                        )
                };
                page = page
                    .child(intro_and_goals)
                    .child(
                        div()
                            .mt(px(16.))
                            .text_size(px(12.5))
                            .text_color(c(muted()))
                            .flex()
                            .gap(px(10.))
                            .child(ico(icons::WARNING, 17.).text_color(c(AMBER)))
                            .child(warning),
                    )
                    .child(
                        crate::alpine::action_bar()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(s.mock_mode, |d| {
                                        d.child(note("Demo mode uses simulated readings."))
                                    })
                                    .child(note("You choose whether to apply the result.")),
                            )
                            .child(self.tune_button(
                                "tune-start",
                                "Start Auto-tune",
                                Confirm::Start,
                                cx,
                            )),
                    );
                if let Some(p) = s
                    .service_state
                    .as_ref()
                    .and_then(|v| v.daily_profile.clone())
                    .filter(|p| !p.is_stock())
                {
                    page = page.child(
                        panel()
                            .child(title("Having crashes in games?"))
                            .child(note(format!(
                                "Review a temporary change to {} based on the symptom.",
                                p.name
                            )))
                            .child(line_up().child(self.tune_button(
                                "tune-improve",
                                "Improve stability",
                                Confirm::Improve(p),
                                cx,
                            ))),
                    );
                }
                page.child(self.tune_backup(
                    "Ran Auto-tune before?",
                    "Back up or restore saved profiles and favorites.",
                    cx,
                ))
            }
            State::Paused { next, reason, .. } => {
                let reason = reason.unwrap_or_else(|| {
                    "Your saved search is ready. Interrupted settings are skipped.".into()
                });
                page.child(
                    panel()
                        .child(badge("Progress saved", AMBER))
                        .child(title("Auto-tune paused"))
                        .child(note(reason))
                        .child(title(format!("Up next \u{b7} {}", stage(&next).1)))
                        .child(settings(&next.profile)),
                )
                .child(self.curve(Some(&next.profile)))
                .child(
                    line_up().mt(px(16.)).child(discard).child(self.tune_button(
                        "tune-resume",
                        "Resume",
                        Confirm::Resume,
                        cx,
                    )),
                )
            }
            State::Finished {
                result: Decision::Recommend { stock, results },
            } => {
                let info = "Each result passed a 3- to 5-minute stress test and a Cold Current comparison. Games can still expose instability. Save any result to Custom profiles or star it as a favorite.";
                let table_view = s.settings.results_view == CollectionView::List;
                page = page.child(
                    line_up()
                        .mt(px(5.))
                        .child(note(info).flex_1().min_w_0())
                        .child(self.results_view_toggle(cx)),
                );
                let mut table_rows: Vec<(usize, Div)> = Vec::new();
                let enabled = blocked.is_none() && self.busy.is_none();
                let favorites = &s.settings.favorite_profiles;
                let favorites_full = favorites.iter().all(Option::is_some);
                let everyday = s
                    .service_state
                    .as_ref()
                    .and_then(|v| v.daily_profile.as_ref());
                for index in ordered_result_indices(&results) {
                    let result = &results[index];
                    let shown = result.profile.clone();
                    let to_save = result.profile.clone();
                    let to_favorite = result.profile.clone();
                    let saved = saved_with_settings(&s.settings.custom_profiles, &result.profile)
                        .map(|p| p.id.clone());
                    let is_saved = saved.is_some();
                    let starred = saved
                        .as_ref()
                        .is_some_and(|id| favorites.iter().flatten().any(|f| f == id));
                    let save_btn = self.save_result_button(index, to_save, is_saved, cx);
                    let favorite = star_button(
                        SharedString::from(format!("tune-star-{index}")),
                        Some(if favorites_full && !starred {
                            "Favorites full"
                        } else {
                            "Favorite"
                        }),
                        starred,
                        self.busy.is_none() && (starred || !favorites_full),
                        cx.listener(move |this, _, _, cx| {
                            let to_favorite = to_favorite.clone();
                            let saved = saved.clone();
                            this.background_action(
                                "favorite-result",
                                cx,
                                move |core| match (&saved, starred) {
                                    (Some(id), true) => core.toggle_favorite(id).map(|_| None),
                                    _ => core.save_auto_tune_favorite(&to_favorite).map(Some),
                                },
                                |this, message, cx| {
                                    if let Some(message) = message {
                                        this.show_notice(message, cx)
                                    }
                                },
                            );
                        }),
                    );
                    let actions = div()
                        .flex()
                        .gap(px(8.))
                        .child(save_btn)
                        .child(favorite)
                        .child(button(
                            SharedString::from(format!("adopt-tune-{index}")),
                            "Make it my everyday profile",
                            // The three goals have equal weight: none is recommended.
                            Btn::Secondary,
                            enabled,
                            cx.listener(move |this, _, _, cx| {
                                if let Err(e) = this.core.make_auto_tune_everyday(shown.clone()) {
                                    this.toast_error = Some(e);
                                }
                                this.refresh(cx);
                            }),
                        ));
                    if table_view {
                        table_rows.push((index, actions));
                        continue;
                    }
                    page = page.child(self.tune_result_card(
                        result,
                        stock.fps,
                        stock.watts,
                        everyday,
                        actions,
                    ));
                }
                if table_view {
                    page = page.child(results_table(&results, stock.fps, stock.watts, table_rows));
                }
                let already_archived = self
                    .tune_history
                    .iter()
                    .any(|r| r.stock == stock && r.results == results);
                let footer =
                    line_up()
                        .mt(px(16.))
                        .child(clear_results)
                        .when(!already_archived, |d| {
                            d.child(button(
                                "tune-archive-now",
                                "Save to Past runs",
                                Btn::Secondary,
                                self.busy.is_none(),
                                cx.listener(|this, _, _, cx| {
                                    this.background_action(
                                        "archive-tune",
                                        cx,
                                        |core| core.archive_current_auto_tune(),
                                        |this, message, cx| {
                                            this.reload_history(cx);
                                            this.show_notice(message, cx);
                                        },
                                    );
                                    cx.notify();
                                }),
                            ))
                        });
                page.child(self.tune_backup(
                    "Keep your results",
                    "Save or star the results you want, then export them with your other profiles and favorites.",
                    cx,
                ))
                .child(self.curve_for_results(&results, "tune-curve", cx))
                .child(footer)
            }
            State::Finished { .. } => {
                let detail = "No tested profile met the performance and efficiency targets. Your everyday profile is unchanged.";
                page.child(
                    panel()
                        .child(title("Keep Stock"))
                        .child(note(detail))
                        .child(line_up().child(clear_results)),
                )
            }
            State::Error { message, saved } => {
                let actions = line_up().mt(px(16.));
                let actions = if saved {
                    actions.child(discard).child(self.tune_button(
                        "tune-retry",
                        "Resume saved search",
                        Confirm::Resume,
                        cx,
                    ))
                } else {
                    actions.child(button(
                        "tune-dismiss",
                        "Back to Auto-tune",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.dismiss_auto_tune_error();
                            this.refresh(cx);
                        }),
                    ))
                };
                page.child(banner(CORAL).mt(px(16.)).child(banner_text(
                    "Auto-tune could not continue",
                    message,
                    CORAL_SOFT,
                )))
                .child(actions)
            }
            _ => page,
        }
    }
}

/// The **Table** view of finished results: one row per goal with the settings, measured
/// values and changes against Stock always visible, and each row's actions beneath it.
fn results_table(
    results: &[AutoTuneRecommendation],
    stock_fps: f64,
    stock_watts: f64,
    rows: Vec<(usize, Div)>,
) -> Div {
    let pct = |v: f64, base: f64| {
        if base > 0.0 {
            format!("{:+.1} %", (v / base - 1.0) * 100.0)
        } else {
            "N/A".to_owned()
        }
    };
    let cell = |w: f32, content: SharedString, color: u32| {
        div()
            .w(px(w))
            .flex_none()
            .text_size(px(12.5))
            .text_color(c(color))
            .child(content)
    };
    let header = div()
        .flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(8.))
        .child(
            div()
                .flex_1()
                .min_w(px(90.))
                .text_size(px(11.))
                .text_color(c(faint()))
                .child("Goal"),
        )
        .child(cell(78., "Voltage".into(), faint()).text_size(px(11.)))
        .child(cell(86., "Core clock".into(), faint()).text_size(px(11.)))
        .child(cell(82., "Memory".into(), faint()).text_size(px(11.)))
        .child(cell(108., "FPS".into(), faint()).text_size(px(11.)))
        .child(cell(108., "Power".into(), faint()).text_size(px(11.)));
    let mut list: Vec<AnyElement> = vec![header.into_any_element()];
    for (index, actions) in rows {
        let Some(result) = results.get(index) else {
            continue;
        };
        let [voltage, clock, memory] = crate::tuning::spec_cells(&result.profile).map(|(_, v)| v);
        let m = &result.measured;
        list.push(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(90.))
                                .text_size(px(13.))
                                .text_color(c(text()))
                                .child(goals_heading(&result.goals)),
                        )
                        .child(cell(78., voltage.into(), text()))
                        .child(cell(86., clock.into(), text()))
                        .child(cell(82., memory.into(), text()))
                        .child(cell(
                            108.,
                            format!("{:.1} ({})", m.fps, pct(m.fps, stock_fps)).into(),
                            text(),
                        ))
                        .child(cell(
                            108.,
                            if stock_watts > 0.0
                                && same_power_as_stock((m.watts / stock_watts - 1.0) * 100.0)
                            {
                                format!("{:.0} W (same as Stock)", m.watts)
                            } else {
                                format!("{:.0} W ({})", m.watts, pct(m.watts, stock_watts))
                            }
                            .into(),
                            text(),
                        )),
                )
                .child(actions.flex_wrap().justify_end())
                .into_any_element(),
        );
    }
    list.push(
        div()
            .px(px(14.))
            .py(px(8.))
            .text_size(px(11.5))
            .text_color(c(muted()))
            .child(format!(
                "Stock measured {stock_fps:.1} FPS at {stock_watts:.0} W. Changes compare with Stock."
            ))
            .into_any_element(),
    );
    grouped(list).mt(px(12.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{GpuSelector, ProfileId};

    fn custom(name: &str, mv: u32, mhz: u32, mem: i32) -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("auto-tuned-1").unwrap(),
            name: name.into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: mv,
                mhz_at_max: Some(mhz),
            },
            memory: if mem > 0 {
                MemorySpec::OffsetMhz(mem)
            } else {
                MemorySpec::Stock
            },
        }
    }

    #[test]
    fn everyday_diff_formats_deltas_and_matches_cleanly() {
        let cur = custom("Auto-tuned 1 (Balanced)", 890, 2812, 2500);
        let same = custom("Auto-tuned", 890, 2812, 2500);
        assert_eq!(
            everyday_diff(&cur, &same).as_deref(),
            Some("Matches your current everyday profile (Auto-tuned 1 (Balanced)).")
        );
        let better = custom("Auto-tuned", 875, 2820, 3000);
        assert_eq!(
            everyday_diff(&cur, &better).as_deref(),
            Some(
                "vs everyday (Auto-tuned 1 (Balanced)): \u{2212}15 mV \u{b7} +8 MHz \u{b7} +500 MHz memory"
            )
        );
        let mem_only = custom("Auto-tuned", 890, 2812, 3000);
        assert_eq!(
            everyday_diff(&cur, &mem_only).as_deref(),
            Some("vs everyday (Auto-tuned 1 (Balanced)): Same core \u{b7} +500 MHz memory")
        );
        let stock_mem = custom("Auto-tuned", 815, 2700, 0);
        assert_eq!(
            everyday_diff(&cur, &stock_mem).as_deref(),
            Some(
                "vs everyday (Auto-tuned 1 (Balanced)): \u{2212}75 mV \u{b7} \u{2212}112 MHz \u{b7} Stock memory"
            )
        );
    }
}
