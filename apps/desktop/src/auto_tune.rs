//! Auto-tune is a view over the desktop job. Nothing here applies a trial directly.
use crate::{
    benchmark::{clock, step_text},
    theme::{
        AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, ca, cyan, mint, muted, text, text_strong,
        white,
    },
    view::{MainView, NavTab, short_gpu_name},
    widgets::{
        Btn, badge, banner, banner_text, button, button_sm, centered_label, group, grouped, ico,
        icons, page_header, row, star_button, switch,
    },
};
use gpui::{
    Context, Div, FontWeight, PathBuilder, SharedString, canvas, div, point, prelude::*, px,
    relative,
};
use millivolt_desktop_core::core::{
    AutoTuneDecision as Decision, AutoTuneGoal as Goal, AutoTuneStage as Stage,
    AutoTuneState as State, AutoTuneTrial as Trial, auto_tune_minutes, saved_with_settings,
};
use millivolt_shared::{
    ActiveTuningState, CurveSpec, MemorySpec, SafetyState, SessionKind, StorageHealth,
    TuningProfile,
};

#[derive(Clone)]
pub enum Confirm {
    Start,
    Resume,
    Discard,
    Improve(TuningProfile),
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
fn goal_note(g: Goal) -> &'static str {
    match g {
        Goal::Balanced => "Faster than Stock at well below its power.",
        Goal::Efficiency => "Stock speed at the lowest power.",
        Goal::Performance => "The most speed within Stock's power.",
    }
}
fn target(p: &TuningProfile) -> Option<(u32, u32)> {
    if let CurveSpec::Custom {
        max_mv,
        mhz_at_max: Some(mhz),
    } = p.curve
    {
        Some((max_mv, mhz))
    } else {
        None
    }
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
            "Cold Current measures performance and power in the background.",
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
            "Millivolt tests different settings under changing loads.",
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
            "See how the tested profile compares with Stock in FPS and watts.",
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
                    .py(px(17.))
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
    .mt(px(18.))
}
fn comparison(label: &'static str, unit: &'static str, stock: f64, result: f64, color: u32) -> Div {
    let pct = if stock > 0.0 && stock.is_finite() && result.is_finite() {
        format!("{:+.1}%", (result / stock - 1.) * 100.)
    } else {
        "—".into()
    };
    let max_val = stock.max(result);
    let mut block = div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(line_up().child(title(label)).child(badge(pct, color)));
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
        let Some(reference) = &self.snapshot.reference_curve else {
            return panel().child(note("Waiting for the Stock curve…"));
        };
        let mut points: Vec<_> = reference.curve.iter().map(|v| (v.mv, v.mhz)).collect();
        points.sort_unstable();
        if points.len() < 2 {
            return panel().child(note("Stock curve unavailable."));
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
        panel()
            .child(
                line_up().child(title("Clock speed (MHz)")).child(
                    line_up()
                        .child(badge("Stock", SLATE))
                        .when_some(selected, |d, (v, h)| {
                            d.child(badge(format!("Target  {v} mV \u{b7} {h} MHz"), mint()))
                        }),
                ),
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
        if s.component_activity.is_some() {
            return Some("Wait for the component update to finish.");
        }
        if self.snapshot.bench.paused.is_some() {
            return Some("Finish or discard the paused benchmark first.");
        }
        if !s.reference_curve_stored && s.active_tuning != ActiveTuningState::Stock {
            return Some("Return to Stock to capture your first reference curve.");
        }
        None
    }

    fn launch_tune(&mut self, action: Confirm, cx: &mut Context<Self>) {
        self.tune_confirm = None;
        let result = match action {
            Confirm::Start => self.core.start_auto_tune(self.tune_goal_list()),
            Confirm::Resume => self.core.resume_auto_tune(),
            Confirm::Discard => self.core.discard_auto_tune(),
            Confirm::Improve(p) => self.core.improve_auto_tune(p),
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
                    .child(title(heading))
                    .child(self.profile_backup_buttons(cx)),
            )
            .child(note(detail))
    }

    /// The chosen results, in verification order.
    fn tune_goal_list(&self) -> Vec<Goal> {
        Goal::ALL
            .into_iter()
            .zip(self.tune_goals)
            .filter_map(|(g, on)| on.then_some(g))
            .collect()
    }

    /// One switch per result, with what each gives and how long the search takes.
    fn tune_goal_picker(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.tune_goal_list();
        let mut rows: Vec<gpui::AnyElement> = Goal::ALL
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                let on = self.tune_goals[i];
                let name = if g == Goal::Balanced {
                    "Balanced \u{b7} Recommended".to_owned()
                } else {
                    g.name().to_owned()
                };
                row(
                    name,
                    Some(goal_note(g).into()),
                    switch(
                        SharedString::from(format!("tune-goal-{i}")),
                        on,
                        self.busy.is_none(),
                        cx.listener(move |this, _, _, cx| {
                            this.tune_goals[i] = !on;
                            cx.notify();
                        }),
                    ),
                )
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
        rows.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .text_size(px(12.))
                .text_color(c(if chosen.is_empty() {
                    AMBER_TEXT
                } else {
                    muted()
                }))
                .child(summary)
                .into_any_element(),
        );
        div()
            .mt(px(18.))
            .child(title("Which results do you want?").mb(px(8.)))
            .child(grouped(rows))
    }

    fn tune_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: Confirm,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let discard = matches!(action, Confirm::Discard);
        button(
            id,
            label,
            if discard { Btn::Danger } else { Btn::Primary },
            self.busy.is_none()
                && !self.core.bench_running()
                && (discard || self.tune_block().is_none())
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
        let temp = gpu
            .and_then(|g| g.temp_c)
            .map_or("n/a".into(), |v| format!("{v:.0}\u{b0}C"));
        let power = gpu
            .and_then(|g| g.power_w)
            .map_or("n/a".into(), |v| format!("{v:.0} W"));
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
                            .child(note(format!(
                                "Elapsed {}",
                                clock(self.core.bench_elapsed().as_secs() as u32)
                            ))),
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
            .child(
                line_up()
                    .mt(px(16.))
                    .child(metric("GPU temperature", temp))
                    .child(metric("GPU power", power))
                    .child(metric("GPU clock", mhz))
                    .child(button(
                        "tune-stop",
                        "Stop",
                        Btn::Danger,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.abort_benchmark();
                            cx.notify();
                        }),
                    )),
            )
    }

    pub fn render_auto_tune(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let state = self.core.auto_tune_state();
        let mut page = div()
            .w_full()
            .flex()
            .flex_col()
            .text_color(c(text()))
            .child(
                line_up()
                    .child(page_header("Auto-tune"))
                    .child(note(short_gpu_name(
                        s.tuner_status.as_ref().and_then(|g| g.gpu_name.as_deref()),
                    ))),
            );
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
        if let State::Running {
            trial,
            memory_limit,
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
            let discard = matches!(action, Confirm::Discard);
            let (heading, body, label) = match &action {
                Confirm::Discard => (
                    "Discard this search?",
                    "This removes the saved search and its results. Your everyday profile stays the same.",
                    "Discard",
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
                    "{} on your PC for: {}.",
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
                    .child(note(body))
                    .when_some(length, |d, text| d.child(note(text)))
                    .child(
                        line_up()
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
                                if discard { Btn::Danger } else { Btn::Primary },
                                discard || blocked.is_none(),
                                cx.listener(move |this, _, _, cx| {
                                    this.launch_tune(action.clone(), cx)
                                }),
                            )),
                    ),
            );
        }
        let discard = self.tune_button("tune-discard", "Discard", Confirm::Discard, cx);
        match state {
            State::Idle => {
                let warning = banner_text(
                    "Save your work and close games first.",
                    "The screen may go black during a driver reset. If your PC restarts, reopen Millivolt and choose Resume.",
                    AMBER_TEXT,
                );
                let info = "Find a voltage and clock speed that balance performance and power use.";
                page = page
                    .child(note(info).mt(px(5.)))
                    .child(intro())
                    .child(self.tune_goal_picker(cx))
                    .child(
                        div()
                            .mt(px(17.))
                            .text_size(px(12.5))
                            .text_color(c(muted()))
                            .flex()
                            .gap(px(10.))
                            .child(ico(icons::WARNING, 17.).text_color(c(AMBER)))
                            .child(warning),
                    )
                    .child(
                        line_up()
                            .mt(px(18.))
                            .child(
                                div()
                                    .flex_1()
                                    .child(note(if s.mock_mode {
                                        "Demo mode uses simulated readings."
                                    } else {
                                        "Memory tuning depends on your card's reported limits."
                                    }))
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
                    .filter(|p| p.id.as_str().starts_with("auto-tuned-") && target(p).is_some())
                {
                    page = page.child(
                        panel()
                            .child(title("Having crashes in games?"))
                            .child(note(format!(
                                "Test {} with a larger voltage margin and Stock memory.",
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
                    "Import brings back profiles you exported, so you don't have to run it again. Export saves your profiles and favorites to a file you can back up.",
                    cx,
                ))
            }
            State::Paused { next, reason } => {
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
                let info = "Each result passed a 5-minute stress test and two Cold Current comparisons. Games can still expose instability. Favorites stay in Custom profiles on the Tuning page.";
                page = page.child(note(info).mt(px(5.)));
                let enabled = blocked.is_none() && self.busy.is_none();
                let favorites = &s.settings.favorite_profiles;
                let favorites_full = favorites.iter().all(Option::is_some);
                for (index, result) in results.iter().enumerate() {
                    let heading = if result.goals.is_empty() {
                        "More stable".to_owned()
                    } else {
                        result
                            .goals
                            .iter()
                            .map(|g| g.name())
                            .collect::<Vec<_>>()
                            .join(" \u{b7} ")
                    };
                    let detail = result
                        .goals
                        .first()
                        .map_or("A larger voltage margin with Stock memory.", |&g| {
                            goal_note(g)
                        });
                    let shown = result.profile.clone();
                    let to_save = result.profile.clone();
                    let saved = saved_with_settings(&s.settings.custom_profiles, &result.profile)
                        .map(|p| p.id.clone());
                    let starred = saved
                        .as_ref()
                        .is_some_and(|id| favorites.iter().flatten().any(|f| f == id));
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
                            let result = match (&saved, starred) {
                                (Some(id), true) => this.core.toggle_favorite(id).map(|_| None),
                                _ => this.core.save_auto_tune_favorite(&to_save).map(Some),
                            };
                            match result {
                                Ok(Some(message)) => this.show_notice(message, cx),
                                Ok(None) => {}
                                Err(e) => this.toast_error = Some(e),
                            }
                            this.refresh(cx);
                        }),
                    );
                    page = page.child(
                        panel()
                            .child(
                                line_up()
                                    .child(title(heading).text_size(px(19.)))
                                    .child(badge("Verification passed", mint())),
                            )
                            .child(note(detail))
                            .child(settings(&result.profile))
                            .child(comparison(
                                "Performance",
                                "FPS",
                                stock.fps,
                                result.measured.fps,
                                cyan(),
                            ))
                            .child(comparison(
                                "GPU power",
                                "W",
                                stock.watts,
                                result.measured.watts,
                                mint(),
                            ))
                            .child(line_up().child(div()).child(
                                div().flex().gap(px(8.)).child(favorite).child(button(
                                    SharedString::from(format!("adopt-tune-{index}")),
                                    "Make it my everyday profile",
                                    if index == 0 {
                                        Btn::Primary
                                    } else {
                                        Btn::Secondary
                                    },
                                    enabled,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Err(e) =
                                            this.core.make_auto_tune_everyday(shown.clone())
                                        {
                                            this.toast_error = Some(e);
                                        }
                                        this.refresh(cx);
                                    }),
                                )),
                            )),
                    );
                }
                let first = results.first().map(|r| &r.profile);
                page.child(self.tune_backup(
                    "Keep your results",
                    "Star the results you want, then Export saves them with your other profiles and favorites to a file you can back up. Import brings them back on this or another PC.",
                    cx,
                ))
                .child(self.curve(first))
                    .child(line_up().mt(px(16.)).child(discard))
            }
            State::Finished { .. } => {
                let detail = "No tested profile met the performance and efficiency targets. Your everyday profile is unchanged.";
                page.child(
                    panel()
                        .child(title("Keep Stock"))
                        .child(note(detail))
                        .child(line_up().child(discard)),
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
