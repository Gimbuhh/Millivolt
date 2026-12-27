//! Stress test page: pick one profile and a length, watch the
//! load mix run, and keep the results. Wording never claims stability: a pass is "passed a
//! 30-minute stress test", a good sign rather than a guarantee.
//!
//! Like the benchmark, the test runs in the desktop backend and keeps going while the window is
//! closed; this page only renders `AppCore` state and forwards actions.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*,
    px, relative,
};
use millivolt_shared::{
    ApplyMode, BenchStep, DEFAULT_STRESS_MIN, PresetRiskTier, ProfileId, STRESS_CHECK_INTERVAL_MS,
    STRESS_CYCLE, STRESS_LENGTHS_MIN, SessionKind, StressDefinition, StressLoad, StressRecord,
    StressStatus, TuningProfile, tuning_fingerprint,
};

use crate::benchmark::{
    caps_text, clock, goal_header, millivolt_bench_time, step_text, window_button,
};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, ca, cyan, faint, inset, line_strong, mint,
    muted, text, text_strong, white,
};
use crate::tuning::preset_for_id;
use crate::view::{MainView, NavTab};
use crate::widgets::{
    Btn, badge, banner, banner_text, button, button_sm, disclosure, group, grouped, ico,
    icon_button, icons, page_header, row, section_label, section_label_with, segmented,
};

// Keep Stock distinct from any user profile that happens to have the same ID.
enum StressTarget {
    Everyday,
    Stock,
    Profile(ProfileId),
}

/// Stress test choices and results (lives in `MainView`).
pub struct StressForm {
    target: StressTarget,
    pub minutes: u32,
    pub scene: millivolt_shared::WorkloadScene,
    pub records: Vec<StressRecord>,
    /// Result whose per-minute chart is shown (`None` = newest).
    pub viewing: Option<String>,
    /// Warning notice the user closed.
    dismissed_notice: Option<String>,
    /// Everyday profile whose "run a stress test" suggestion was dismissed this session.
    pub offer_dismissed_for: Option<ProfileId>,
    /// Whether the collapsible "What it runs" explanation is expanded.
    details_open: bool,
    /// **Presets** opened or closed by the user (`None` = automatic).
    presets_open: Option<bool>,
}

impl StressForm {
    pub fn new(records: Vec<StressRecord>) -> Self {
        Self {
            target: StressTarget::Everyday,
            minutes: DEFAULT_STRESS_MIN,
            scene: millivolt_shared::WorkloadScene::ColdCurrentVisible,
            records,
            viewing: None,
            dismissed_notice: None,
            offer_dismissed_for: None,
            details_open: false,
            presets_open: None,
        }
    }
}

fn load_icon(load: StressLoad) -> &'static [u8] {
    match load {
        StressLoad::Sustained => icons::BENCHMARK,
        StressLoad::Steps => icons::PULSE,
        StressLoad::LightBoost => icons::BOLT,
        StressLoad::GameLike => icons::GAMEPAD,
    }
}

/// Few words on what a part of the mix does (running card tiles).
fn load_short(load: StressLoad) -> &'static str {
    match load {
        StressLoad::Sustained => "full power",
        StressLoad::Steps => "sudden jumps",
        StressLoad::LightBoost => "top clock, low power",
        StressLoad::GameLike => "medium clocks",
    }
}

/// Seconds per block of the running card's bar: one block per minute, or per 5 minutes for
/// tests longer than 30 minutes (so a 60-minute test shows 12 blocks, not 60 slivers).
fn block_seconds(total_s: u32) -> u32 {
    if total_s > 30 * 60 { 300 } else { 60 }
}

/// How full each block of the bar is (0.0 to 1.0).
fn block_fill(elapsed_s: u32, total_s: u32) -> Vec<f32> {
    let block = block_seconds(total_s);
    let blocks = total_s.div_ceil(block).max(1);
    (0..blocks)
        .map(|i| {
            let start = i * block;
            (elapsed_s.saturating_sub(start) as f32 / block as f32).clamp(0.0, 1.0)
        })
        .collect()
}

/// A cyan fill that grows from `from` to `to` over the next second. Progress arrives once a
/// second; keying the animation on that second restarts it with every update, so the fill moves
/// smoothly instead of jumping (capped at 30 redraws a second while the window is open).
fn growing_fill(key: String, from: f32, to: f32) -> impl IntoElement {
    div()
        .h_full()
        .bg(c(cyan()))
        .w(relative(from))
        .with_animation(
            SharedString::from(key),
            Animation::new(Duration::from_secs(1)).with_max_fps(30.),
            move |fill, t| fill.w(relative(from + (to - from) * t)),
        )
}

/// The whole test as solid blocks: done ones soft cyan, the current one filling in.
fn minute_bar(elapsed_s: u32, total_s: u32) -> Div {
    let now = block_fill(elapsed_s, total_s);
    let next = block_fill((elapsed_s + 1).min(total_s), total_s);
    let mut bar = div().flex().gap(px(4.));
    for (i, (fill, fill_next)) in now.into_iter().zip(next).enumerate() {
        let block = div()
            .flex_basis(px(0.))
            .flex_grow(1.)
            .h(px(6.))
            .rounded(px(3.))
            .overflow_hidden();
        bar = bar.child(if fill >= 1.0 {
            block.bg(ca(cyan(), 0.55))
        } else if fill_next > fill {
            block.bg(white(0.06)).child(growing_fill(
                format!("stress-block-{i}-{elapsed_s}"),
                fill,
                fill_next,
            ))
        } else {
            block.bg(white(0.06))
        });
    }
    bar
}

/// The parts of the one-minute mix at equal width; the running one is tinted and shows
/// how far it has got.
fn load_tiles(load: StressLoad, elapsed_s: u32) -> Div {
    let into_minute_ms = u64::from(elapsed_s % 60) * 1_000;
    // Where the running part will be in a second (not wrapped, so the last second of a part
    // grows to the end instead of back to the start).
    let next_ms = into_minute_ms + 1_000;
    let mut start_ms = 0u64;
    let mut tiles = div().flex().gap(px(6.));
    for (part, ms) in STRESS_CYCLE {
        let on = part == load;
        let part_ms = u64::from(ms);
        let share =
            |at_ms: u64| (at_ms.saturating_sub(start_ms) as f32 / part_ms as f32).clamp(0.0, 1.0);
        let (done, done_next) = (share(into_minute_ms), share(next_ms));
        start_ms += part_ms;
        tiles = tiles.child(
            div()
                .flex_basis(px(0.))
                .flex_grow(1.)
                .min_w_0()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .when(on, |d| d.bg(ca(cyan(), 0.07)))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.5))
                        .when(on, |d| {
                            d.text_color(c(text_strong()))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!on, |d| d.text_color(c(muted())))
                        .child(part.label()),
                )
                .child(
                    div()
                        .mt(px(3.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(c(if on { muted() } else { faint() }))
                        .child(format!("{} s · {}", ms / 1_000, load_short(part))),
                )
                .when(on, |d| {
                    d.child(
                        div()
                            .mt(px(8.))
                            .h(px(2.))
                            .rounded(px(1.))
                            .bg(white(0.06))
                            .overflow_hidden()
                            .child(growing_fill(
                                format!("stress-part-{elapsed_s}"),
                                done,
                                done_next,
                            )),
                    )
                }),
        );
    }
    tiles
}

fn length_help(minutes: u32) -> &'static str {
    match minutes {
        10 => "A quick first check. Many unstable undervolts fail within minutes.",
        60 => "The most thorough. Leave the PC alone while it runs.",
        _ => "Recommended before you rely on a new everyday profile.",
    }
}

/// Badge text and colour of a result.
fn verdict_badge(status: &StressStatus) -> (&'static str, u32) {
    match status {
        StressStatus::Running => ("Running", AMBER),
        StressStatus::Passed => ("Passed", mint()),
        StressStatus::Failed { .. } => ("Failed", CORAL),
        StressStatus::Stopped => ("Stopped", SLATE),
        StressStatus::Interrupted { .. } => ("Interrupted", AMBER),
    }
}

/// One sentence on what happened, plus an optional detail line.
fn verdict_text(r: &StressRecord) -> (String, Option<String>) {
    let at = clock(r.elapsed_s);
    match &r.status {
        StressStatus::Running => (format!("Running · {at} so far"), None),
        StressStatus::Passed => (
            format!(
                "Passed a {}-minute stress test with no crashes or errors",
                r.minutes
            ),
            None,
        ),
        StressStatus::Failed { reason, detail } => (
            format!("Failed after {at}: {}", reason.describe()),
            detail.clone(),
        ),
        StressStatus::Stopped => (
            format!(
                "Stopped after {at} of {}:00, so there is no result",
                r.minutes
            ),
            None,
        ),
        StressStatus::Interrupted { detail } => (
            format!("Interrupted after {at}, so there is no result"),
            detail.clone(),
        ),
    }
}

/// Measured values that exist (missing sensors are left out, never shown as zero).
fn stats_text(r: &StressRecord) -> String {
    let mut parts = Vec::new();
    if let Some(pct) = r.fps_consistency_pct() {
        parts.push(format!("Frame rate held {pct:.1}%"));
    }
    if let Some(mhz) = r.avg_clock_mhz() {
        parts.push(format!("{mhz:.0} MHz average"));
    }
    if let Some(w) = r.avg_gpu_w() {
        parts.push(format!("{w:.0} W average"));
    }
    if let Some(t) = r.max_temp_c() {
        parts.push(format!("{t:.0} °C max"));
    }
    parts.push(match r.checks_passed {
        1 => "1 calculation check passed".to_string(),
        n => format!("{n} calculation checks passed"),
    });
    parts.join(" · ")
}

/// The newest finished stress test (passed or failed) of `daily`'s current curve and memory,
/// if it failed. Any profile with the same settings counts: they are the same on the card.
pub fn failed_test_of<'a>(
    daily: &TuningProfile,
    records: &'a [StressRecord],
) -> Option<&'a StressRecord> {
    let fingerprint = tuning_fingerprint(daily);
    records
        .iter()
        .filter(|r| matches!(r.status, StressStatus::Passed | StressStatus::Failed { .. }))
        .find(|r| tuning_fingerprint(&r.profile) == fingerprint)
        .filter(|r| matches!(r.status, StressStatus::Failed { .. }))
}

impl MainView {
    /// The profile the form would test: the user's pick, else the everyday profile.
    fn stress_profile(&self) -> Option<TuningProfile> {
        match &self.stress.target {
            StressTarget::Stock => Some(millivolt_desktop_core::core::stock_profile()),
            StressTarget::Profile(id) => self.core.profile_for_apply(id),
            StressTarget::Everyday => self
                .snapshot
                .service_state
                .as_ref()
                .and_then(|s| s.daily_profile.clone())
                .filter(|p| !p.is_stock()),
        }
    }

    fn pick_stress_profile(&mut self, id: ProfileId, cx: &mut Context<Self>) {
        self.stress.target = StressTarget::Profile(id);
        cx.notify();
    }

    fn start_stress(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.stress_profile() else {
            return;
        };
        let def = StressDefinition {
            profile,
            minutes: self.stress.minutes,
            scene: self.stress.scene,
        };
        let result = self.core.start_stress_test(def);
        self.stress.viewing = None;
        self.local_result(result, cx);
        self.refresh_bench(cx);
    }

    /// Opens the Stress test page with `profile` picked (Tuning page suggestion).
    pub fn open_stress_for(&mut self, profile: ProfileId, cx: &mut Context<Self>) {
        self.stress.target = StressTarget::Profile(profile);
        self.stress.minutes = DEFAULT_STRESS_MIN;
        self.switch_tab(NavTab::StressTest, cx);
    }

    /// The everyday profile is a Strong or Max preset that hasn't passed a stress test yet:
    /// the Tuning page suggests one.
    pub fn stress_offer(&self) -> Option<TuningProfile> {
        let daily = self
            .snapshot
            .service_state
            .as_ref()?
            .daily_profile
            .clone()?;
        let preset = preset_for_id(&self.snapshot.vetted_presets, daily.id.as_str())?;
        let strong = matches!(preset.risk, PresetRiskTier::High | PresetRiskTier::VeryHigh);
        let passed = self
            .stress
            .records
            .iter()
            .any(|r| r.profile.same_tuning(&daily) && r.full_pass());
        let dismissed = self.stress.offer_dismissed_for.as_ref() == Some(&daily.id);
        let running = self.snapshot.bench.running;
        let failed = failed_test_of(&daily, &self.stress.records).is_some();
        (strong && !passed && !failed && !dismissed && !running).then_some(daily)
    }

    /// Coral banner while the everyday profile's newest stress test of its current settings
    /// failed, with a way to turn the profile off for good. Shown on the
    /// Tuning and Stress test pages.
    pub fn render_failed_everyday_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let st = self.snapshot.service_state.as_ref()?;
        let daily = st.daily_profile.as_ref()?;
        if self.snapshot.bench.running {
            return None;
        }
        let record = failed_test_of(daily, &self.stress.records)?;
        let StressStatus::Failed { reason, .. } = &record.status else {
            return None;
        };
        let now = failed_everyday_now_sentence(
            self.snapshot.service_connected,
            &st.active_tuning,
            &daily.id,
        );
        let body = match now {
            Some(sentence) => format!(
                "{} failed a {}-minute stress test: {}. {sentence} Turn it off so Millivolt \
                 won't apply it again when you sign in.",
                daily.name,
                record.minutes,
                reason.describe()
            ),
            None => format!(
                "{} failed a {}-minute stress test: {}. Turn it off so Millivolt won't apply \
                 it again when you sign in.",
                daily.name,
                record.minutes,
                reason.describe()
            ),
        };
        let busy = self.busy == Some("clear-daily");
        Some(
            banner(CORAL)
                .mt(px(16.))
                .child(ico(icons::WARNING, 16.).text_color(c(CORAL)))
                .child(banner_text(
                    "Your everyday profile failed a stress test",
                    body,
                    CORAL_SOFT,
                ))
                .child({
                    let profile = daily.clone();
                    button_sm(
                        "failed-improve",
                        "Improve stability",
                        Btn::Secondary,
                        self.snapshot.service_connected && self.busy.is_none(),
                        cx.listener(move |this, _, _, cx| {
                            this.improve_stability(profile.clone(), cx)
                        }),
                    )
                })
                .child(button_sm(
                    "clear-daily",
                    if busy {
                        "Turning off…"
                    } else {
                        "Turn off everyday profile"
                    },
                    Btn::Danger,
                    self.snapshot.service_connected && self.busy.is_none(),
                    cx.listener(|this, _, _, cx| this.clear_everyday_profile(cx)),
                ))
                .into_any_element(),
        )
    }

    fn clear_everyday_profile(&mut self, cx: &mut Context<Self>) {
        self.run_action(
            "clear-daily",
            Some("Everyday profile turned off. Your card is at stock."),
            cx,
            |core| {
                core.clear_everyday_profile()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn set_daily_from_stress(&mut self, profile: TuningProfile, cx: &mut Context<Self>) {
        self.apply(profile, ApplyMode::Daily, cx);
    }

    // -----------------------------------------------------------------------------------------
    // Render
    // -----------------------------------------------------------------------------------------

    pub fn render_stress(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.snapshot.bench.clone();
        let mut page = div()
            .flex()
            .flex_col()
            .child(page_header("Stress test"))
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.5))
                    .text_color(c(muted()))
                    .child(
                        "Runs one profile under a punishing mix of loads and stops at the first \
                         sign of trouble. Passing is a good sign, not a guarantee.",
                    ),
            );
        if !self.snapshot.service_connected {
            let (_, title, body) = crate::widgets::service_unavailable_text(&self.snapshot);
            page = page.child(
                banner(CORAL)
                    .mt(px(16.))
                    .child(banner_text(title, body, CORAL_SOFT)),
            );
        }
        page = page.children(self.render_failed_everyday_banner(cx));
        let stress_job = p.kind == SessionKind::StressTest;
        if let Some(notice) = p.notice.clone()
            && stress_job
            && !p.running
            && p.notice_warning
            && self.stress.dismissed_notice.as_ref() != Some(&notice)
        {
            let dismissed = notice.clone();
            page = page.child(
                div()
                    .mt(px(12.))
                    .pl(px(14.))
                    .pr(px(6.))
                    .py(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(crate::theme::card_radius())
                    .border_1()
                    .border_color(ca(AMBER, 0.3))
                    .bg(ca(AMBER, 0.06))
                    .text_size(px(12.))
                    .text_color(c(text()))
                    .child(div().flex_1().min_w_0().py(px(4.)).child(notice))
                    .child(icon_button(
                        "stress-notice-close",
                        icons::X,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.stress.dismissed_notice = Some(dismissed.clone());
                            cx.notify();
                        }),
                    )),
            );
        }
        if p.running && p.kind == SessionKind::AutoTune {
            return page.child(self.tune_notice(cx));
        }
        if p.running && stress_job {
            page = page
                .child(section_label("Running"))
                .child(self.render_stress_progress(cx));
        } else if p.running {
            page = page.child(
                banner(AMBER)
                    .mt(px(16.))
                    .child(ico(icons::BENCHMARK, 16.).text_color(c(AMBER)))
                    .child(banner_text(
                        "A benchmark is running",
                        "Start a stress test when it has finished, so the two can't disturb \
                         each other's results.",
                        AMBER_TEXT,
                    ))
                    .child(button_sm(
                        "stress-open-bench",
                        "Show benchmark",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| this.switch_tab(NavTab::Benchmark, cx)),
                    )),
            );
        } else {
            let (profiles, settings, start) = self.render_stress_builder(cx);
            let art = crate::alpine::banner(
                0,
                "Stability check",
                self.stress
                    .scene
                    .version_label(Some(self.stress.scene.revision())),
            );
            if self.split_tuning {
                let (metrics, chart, history) = self.stress_overview(cx);
                let heading = if self.stress.viewing.is_some() {
                    "Selected result"
                } else {
                    "Latest result"
                };
                page = page
                    .child(crate::alpine::overview("Test setup", art, heading, metrics))
                    .child(crate::alpine::paired(true, profiles, chart))
                    .child(crate::alpine::paired(true, settings, history))
                    .child(start);
            } else {
                page = page.child(art).child(profiles).child(settings).child(start);
            }
        }
        page.child(self.render_stress_results(cx))
    }

    fn render_stress_progress(&mut self, cx: &mut Context<Self>) -> Div {
        let p = &self.snapshot.bench;
        let name = p.profile_name.clone().unwrap_or_default();
        let readings = format!(
            "GPU {} · {}{}",
            p.gpu_temp_c
                .map_or_else(|| "n/a".into(), |t| format!("{t:.0} °C")),
            p.gpu_w
                .map_or_else(|| "n/a".into(), |w| format!("{w:.0} W")),
            p.fps.map(|f| format!(" · {f:.0} FPS")).unwrap_or_default(),
        );
        let mut card = group().p(px(18.)).gap(px(14.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(text_strong()))
                                .child(name),
                        )
                        .children(caps_text(&self.snapshot).map(|caps| {
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(c(muted()))
                                .child(caps)
                        })),
                )
                .children(window_button(&self.core, "stress-window", cx))
                .child(button_sm(
                    "stress-stop",
                    "Stop",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.core.abort_benchmark();
                        this.refresh_bench(cx);
                    }),
                )),
        );

        match p.step {
            BenchStep::Stressing {
                elapsed_s,
                total_s,
                load,
                checks_passed,
            } => {
                card = card
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(text_strong()))
                                    .child(clock(elapsed_s)),
                            )
                            .child(
                                div()
                                    .pb(px(5.))
                                    .text_size(px(13.))
                                    .text_color(c(faint()))
                                    .child(format!("of {}", clock(total_s))),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .pb(px(5.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(12.))
                                    .text_color(c(muted()))
                                    .child(ico(icons::CHECK, 13.).text_color(c(mint())))
                                    .child(match checks_passed {
                                        1 => "1 check passed".to_string(),
                                        n => format!("{n} checks passed"),
                                    }),
                            ),
                    )
                    .child(minute_bar(elapsed_s, total_s))
                    .child(load_tiles(load, elapsed_s));
            }
            _ => {
                card = card.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(c(text()))
                        .child(step_text(p)),
                );
            }
        }
        card.child(
            div()
                .flex()
                .justify_between()
                .gap(px(12.))
                .text_size(px(11.5))
                .text_color(c(muted()))
                .child(readings)
                .child(
                    div()
                        .text_color(c(faint()))
                        .child("Keeps running if you close this window"),
                ),
        )
    }

    fn render_stress_builder(&mut self, cx: &mut Context<Self>) -> (Div, Div, Div) {
        let entity = cx.entity();
        let chosen = self.stress_profile();
        let stock = chosen.as_ref().is_some_and(TuningProfile::is_stock);
        let chosen_id = chosen.as_ref().filter(|p| !p.is_stock()).map(|p| &p.id);
        let mut rows = self.profile_picker_rows(
            "stress",
            &|id| chosen_id == Some(id),
            MainView::pick_stress_profile,
            self.stress.presets_open,
            |this, open, cx| {
                this.stress.presets_open = Some(open);
                cx.notify();
            },
            cx,
        );
        rows.insert(
            0,
            div()
                .id("stress-stock")
                .flex()
                .items_center()
                .justify_between()
                .px(px(14.))
                .py(px(12.))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.03)))
                .child(goal_header(
                    icons::STOCK,
                    "Stock",
                    "Test the factory GPU and memory settings",
                ))
                .child(
                    div()
                        .size(px(24.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(stock, |d| {
                            d.bg(c(cyan())).child(
                                ico(icons::CHECK, 12.)
                                    .text_color(c(crate::theme::palette().primary_text)),
                            )
                        })
                        .when(!stock, |d| {
                            d.border_2().border_color(line_strong()).bg(c(inset()))
                        }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stress.target = StressTarget::Stock;
                    cx.notify();
                }))
                .into_any_element(),
        );
        let length_options: Vec<(u32, SharedString)> = STRESS_LENGTHS_MIN
            .iter()
            .map(|m| (*m, SharedString::from(format!("{m} min"))))
            .collect();
        let e_scene = cx.entity();
        let workload =
            crate::benchmark::scene_row("stress-scene", self.stress.scene, move |scene, _, cx| {
                e_scene.update(cx, |this, cx| {
                    this.stress.scene = scene;
                    cx.notify();
                });
            });
        let length = row(
            "Test length",
            Some(length_help(self.stress.minutes).into()),
            segmented(
                "stress-length",
                &length_options,
                self.stress.minutes,
                true,
                move |m, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.stress.minutes = m;
                        cx.notify();
                    });
                },
            ),
        )
        .into_any_element();

        // What it runs: the one-minute mix and the checks, so a result can be understood.
        let mut mix: Vec<AnyElement> = vec![
            div()
                .px(px(14.))
                .py(px(10.))
                .text_size(px(12.))
                .text_color(c(muted()))
                .child(
                    "Every minute repeats the same mix, so the minutes can be compared as the \
                     card warms up.",
                )
                .into_any_element(),
        ];
        for (load, ms) in STRESS_CYCLE {
            mix.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .child(div().flex_1().min_w_0().child(goal_header(
                        load_icon(load),
                        load.label(),
                        load.purpose(),
                    )))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(muted()))
                            .child(format!("{} s", ms / 1_000)),
                    )
                    .into_any_element(),
            );
        }
        mix.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .child(goal_header(
                    icons::SHIELD,
                    "Stops at the first sign of trouble",
                    format!(
                        "Checks GPU results every {} s and stops on a driver reset, crash, or error.",
                        STRESS_CHECK_INTERVAL_MS / 1_000
                    ),
                ))
                .into_any_element(),
        );
        mix.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .child(goal_header(
                    icons::WARNING,
                    "Games can still find what it misses",
                    "Catches profiles that fail quickly; games can still uncover edge cases.",
                ))
                .into_any_element(),
        );

        let can_start = self.snapshot.service_connected && chosen.is_some();
        let summary = match &chosen {
            Some(p) => format!("{} · {} minutes, hands-free", p.name, self.stress.minutes),
            None => "Pick a profile above".to_string(),
        };
        let details_open = self.stress.details_open;
        let profiles = crate::alpine::section(
            section_label_with(
                "Profile to test",
                chosen
                    .as_ref()
                    .map_or_else(|| "None picked".to_string(), |p| p.name.clone()),
            ),
            grouped(rows),
            "profile-picker",
        );
        let settings = crate::alpine::section(
            section_label("Test settings"),
            grouped(vec![workload, length]),
            "test-options",
        );
        let start =
            div()
                .flex()
                .flex_col()
                .child(
                    group()
                        .mt(px(16.))
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(14.))
                        .when(can_start, |d| d.border_color(ca(cyan(), 0.24)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(text_strong()))
                                        .child(summary),
                                )
                                .child(div().text_size(px(11.5)).text_color(c(muted())).child(
                                    "Close games first · your settings come back afterwards",
                                )),
                        )
                        .child(button(
                            "stress-start",
                            "Start stress test",
                            Btn::Primary,
                            can_start,
                            cx.listener(|this, _, _, cx| this.start_stress(cx)),
                        )),
                )
                .child(disclosure(
                    "stress-what-it-runs",
                    "What it runs",
                    details_open,
                    cx.listener(|this, _, _, cx| {
                        this.stress.details_open = !this.stress.details_open;
                        cx.notify();
                    }),
                ))
                .when(details_open, |d| d.child(grouped(mix)));
        (profiles, settings, start)
    }

    fn stress_overview(&self, cx: &mut Context<Self>) -> (Div, Div, Div) {
        use crate::alpine::{empty, summary};
        use crate::benchmark::opt;
        let records = &self.stress.records;
        let history =
            |card| crate::alpine::section(section_label("Previous runs"), card, "run-history");
        let chart = |card| {
            crate::alpine::section(
                section_label("Sustained frame rate"),
                card,
                "comparison-chart",
            )
        };
        let Some(r) = records
            .iter()
            .find(|r| Some(&r.id) == self.stress.viewing.as_ref())
            .or(records.first())
        else {
            return (
                empty("No stress tests yet."),
                chart(empty("Minute readings will appear here.")),
                history(empty("Completed tests will appear here.")),
            );
        };
        let metrics = summary(
            format!("{} · {}", r.profile.name, clock(r.elapsed_s)),
            [
                ("Result", verdict_badge(&r.status).0.into()),
                ("Average power", opt(r.avg_gpu_w(), 0, " W")),
                ("Peak temperature", opt(r.max_temp_c(), 0, " °C")),
            ],
        );
        let mut plot = group().justify_center().p(px(14.)).gap(px(8.));
        if r.minutes_log.iter().any(|m| m.sustained_fps.is_some()) {
            plot = plot.child(self.render_stress_minutes(r));
        }
        plot = plot.child(div().text_size(px(13.)).child(verdict_text(r).0));
        let mut list = group().px(px(12.));
        for (i, record) in records.iter().take(4).enumerate() {
            let id = record.id.clone();
            list = list.child(
                crate::widgets::menu_item(
                    ("stress-overview", i),
                    format!(
                        "{} · {} · {}",
                        record.profile.name,
                        millivolt_bench_time(record.created_unix_s),
                        verdict_badge(&record.status).0
                    ),
                    r.id == id,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stress.viewing = Some(id.clone());
                    cx.notify();
                })),
            );
        }
        (metrics, chart(plot), history(list))
    }

    fn render_stress_results(&mut self, cx: &mut Context<Self>) -> Div {
        let records = self.stress.records.clone();
        let mut out = div().flex().flex_col().child(section_label_with(
            "Results",
            match records.len() {
                0 => String::new(),
                1 => "1 test".into(),
                n => format!("{n} tests"),
            },
        ));
        if records.is_empty() {
            return out.child(
                group().px(px(14.)).py(px(14.)).child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(muted()))
                        .child("No stress tests yet."),
                ),
            );
        }
        let daily = self
            .snapshot
            .service_state
            .as_ref()
            .and_then(|s| s.daily_profile.clone());
        let shown = self
            .stress
            .viewing
            .clone()
            .or_else(|| records.first().map(|r| r.id.clone()));
        let mut list = div().flex().flex_col().gap(px(8.));
        for r in records {
            let expanded = shown.as_deref() == Some(r.id.as_str());
            list = list.child(self.render_stress_record(&r, expanded, daily.as_ref(), cx));
        }
        out = out.child(list);
        out
    }

    fn render_stress_record(
        &mut self,
        r: &StressRecord,
        expanded: bool,
        daily: Option<&TuningProfile>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (badge_text, badge_color) = verdict_badge(&r.status);
        let (verdict, detail) = verdict_text(r);
        let id = r.id.clone();
        let select_id = r.id.clone();
        let delete_id = r.id.clone();
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(badge(badge_text, badge_color))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(text_strong()))
                            .truncate()
                            .child(r.profile.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(muted()))
                            .child(format!(
                                "{} · {} · {} minutes · {}",
                                millivolt_bench_time(r.created_unix_s),
                                r.scene.version_label(r.workload_revision),
                                r.minutes,
                                millivolt_shared::app_version_label(r.app_version.as_deref()),
                            )),
                    ),
            );
        let can_use = !r.profile.is_stock()
            && r.full_pass()
            && !daily.is_some_and(|p| p.same_tuning(&r.profile));
        if can_use {
            let profile = r.profile.clone();
            header = header.child(button_sm(
                SharedString::from(format!("stress-daily-{id}")),
                "Use as everyday profile",
                Btn::Secondary,
                self.snapshot.service_connected && self.busy.is_none(),
                cx.listener(move |this, _, _, cx| this.set_daily_from_stress(profile.clone(), cx)),
            ));
        }
        if !r.profile.is_stock() && matches!(r.status, StressStatus::Failed { .. }) {
            let profile = r.profile.clone();
            header = header.child(button_sm(
                SharedString::from(format!("stress-improve-{id}")),
                "Improve stability",
                Btn::Secondary,
                self.snapshot.service_connected
                    && self.busy.is_none()
                    && !self.snapshot.bench.running,
                cx.listener(move |this, _, _, cx| this.improve_stability(profile.clone(), cx)),
            ));
        }
        if r.status != StressStatus::Running {
            header = header.child(icon_button(
                SharedString::from(format!("stress-delete-{id}")),
                icons::TRASH,
                true,
                cx.listener(move |this, _, _, cx| {
                    this.request_delete(crate::view::DeleteItem::Stress(delete_id.clone()), cx)
                }),
            ));
        }

        let verdict_color = match r.status {
            StressStatus::Passed => c(mint()),
            StressStatus::Failed { .. } => c(CORAL_SOFT),
            _ => c(text()),
        };
        let mut card = group()
            .id(SharedString::from(format!("stress-record-{id}")))
            .px(px(14.))
            .py(px(12.))
            .gap(px(8.))
            .when(!expanded, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(white(0.035)))
                    .tab_index(0)
                    .focus_visible(crate::widgets::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stress.viewing = Some(select_id.clone());
                        cx.notify();
                    }))
            })
            .child(header)
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(verdict_color)
                    .child(verdict),
            );
        if let Some(d) = detail {
            card = card.child(div().text_size(px(11.5)).text_color(c(muted())).child(d));
        }
        if !r.minutes_log.is_empty() {
            card = card.child(
                div()
                    .text_size(px(11.5))
                    .text_color(c(muted()))
                    .child(stats_text(r)),
            );
        }
        if expanded && r.minutes_log.iter().any(|m| m.sustained_fps.is_some()) {
            card = card.child(self.render_stress_minutes(r));
        }
        card.into_any_element()
    }

    /// Sustained-load frame rate per minute: even bars mean the card held its clock as it
    /// warmed up; a falling row shows heat, power or clock limits biting.
    fn render_stress_minutes(&self, r: &StressRecord) -> Div {
        let best = r
            .minutes_log
            .iter()
            .filter_map(|m| m.sustained_fps)
            .fold(0.0f64, f64::max);
        let color = match r.status {
            StressStatus::Passed => mint(),
            StressStatus::Failed { .. } => CORAL,
            _ => cyan(),
        };
        let mut bars = div().flex().items_end().gap(px(3.)).h(px(44.));
        for m in &r.minutes_log {
            // A floor of 60 % of the best minute keeps small differences visible.
            let h = m
                .sustained_fps
                .filter(|_| best > 0.0)
                .map_or(0.0, |f| ((f / best - 0.6) / 0.4).clamp(0.04, 1.0));
            bars = bars.child(
                div()
                    .flex_1()
                    .max_w(px(18.))
                    .h(relative(h as f32))
                    .rounded_t(px(2.))
                    .bg(ca(color, 0.7)),
            );
        }
        div()
            .mt(px(4.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(c(inset()))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(bars)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(c(faint()))
                    .child("Sustained-load frame rate, minute by minute"),
            )
    }
}

/// Truthful sentence for the failed-everyday banner about what is currently on the GPU.
fn failed_everyday_now_sentence(
    service_connected: bool,
    active_tuning: &millivolt_shared::ActiveTuningState,
    daily_id: &millivolt_shared::ProfileId,
) -> Option<&'static str> {
    if !service_connected {
        return None;
    }
    match active_tuning {
        millivolt_shared::ActiveTuningState::DailyActive { profile_id }
            if profile_id == daily_id =>
        {
            Some("It's applied right now.")
        }
        millivolt_shared::ActiveTuningState::Stock => Some("Your card is at Stock."),
        millivolt_shared::ActiveTuningState::ApplyMismatch { .. } => {
            Some("Current GPU settings are unconfirmed.")
        }
        millivolt_shared::ActiveTuningState::SessionActive { .. }
        | millivolt_shared::ActiveTuningState::DailyActive { .. } => {
            Some("It isn't applied right now.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_everyday_banner_never_claims_stock_when_card_is_not_confirmed_stock() {
        let daily = millivolt_shared::ProfileId::new("daily-1").unwrap();
        let other = millivolt_shared::ProfileId::new("other-1").unwrap();
        assert_eq!(
            failed_everyday_now_sentence(true, &millivolt_shared::ActiveTuningState::Stock, &daily,),
            Some("Your card is at Stock.")
        );
        assert_eq!(
            failed_everyday_now_sentence(
                false,
                &millivolt_shared::ActiveTuningState::Stock,
                &daily,
            ),
            None
        );
        assert_eq!(
            failed_everyday_now_sentence(
                true,
                &millivolt_shared::ActiveTuningState::SessionActive {
                    profile_id: other.clone(),
                },
                &daily,
            ),
            Some("It isn't applied right now.")
        );
        assert_eq!(
            failed_everyday_now_sentence(
                true,
                &millivolt_shared::ActiveTuningState::ApplyMismatch {
                    profile_id: daily.clone(),
                    detail: "reset failed".into(),
                },
                &daily,
            ),
            Some("Current GPU settings are unconfirmed.")
        );
    }

    #[test]
    fn bar_uses_minutes_up_to_30_and_five_minute_blocks_above() {
        assert_eq!(block_fill(0, 10 * 60).len(), 10);
        assert_eq!(block_fill(0, 30 * 60).len(), 30);
        assert_eq!(block_fill(0, 60 * 60).len(), 12);
        // 3:18 into a 10-minute test: three full minutes, the fourth 30 % done.
        let fill = block_fill(198, 600);
        assert_eq!(&fill[..3], &[1.0, 1.0, 1.0]);
        assert!((fill[3] - 0.3).abs() < 1e-6);
        assert!(fill[4..].iter().all(|f| *f == 0.0));
        // Finished: every block full.
        assert!(block_fill(3_600, 3_600).iter().all(|f| *f == 1.0));
    }
}
