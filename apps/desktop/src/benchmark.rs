//! Benchmark page: queue builder, live progress, results with Unstable and
//! Regression badges, charts, **Use every day**, and JSON/CSV export.
//!
//! The page only renders `AppCore` state and forwards actions; the orchestrator runs in the
//! desktop backend and keeps going while the window is closed.

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, SharedString, Stateful, div, prelude::*, px,
};
use millivolt_desktop_core::core::BenchExportFormat;
use millivolt_shared::{
    ApplyMode, BenchMode, BenchProgress, BenchQueueDefinition, BenchSession, BenchStep,
    CAPTURE_LENGTHS_S, DEFAULT_CAPTURE_S, DEFAULT_RUNS_PER_PROFILE, FrameSample,
    MAX_BENCH_PROFILES, MAX_RUNS_PER_PROFILE, MIN_RUNS_PER_PROFILE, PresetGoal, PresetRiskTier,
    ProfileId, ProfileResult, ReferenceWait, SessionKind, SessionStatus, TuningProfile,
    WorkloadPreset, WorkloadScene,
};

use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, c, ca, cyan, faint, inset, line, line_strong, mint,
    muted, section, text, text_strong, white,
};
use crate::tuning::{
    GOALS, STRENGTHS, find_preset, goal_copy, goal_icon, preset_for_id, risk_copy,
};
use crate::view::MainView;
use crate::widgets::{
    Btn, ICO_HOST, badge, banner, banner_text, button, button_sm, chip, dropdown, group, grouped,
    ico, ico_hover, icon_button, icons, keycaps, menu_item, menu_panel, page_header, row,
    section_label, section_label_with, segmented, select_trigger,
};

/// Show window or Hide window while a test shows Cold Current in its own window. Hiding keeps
/// the test's load the same.
pub(crate) fn window_button(
    core: &millivolt_desktop_core::core::AppCore,
    id: &'static str,
    cx: &mut Context<MainView>,
) -> Option<gpui::Stateful<Div>> {
    let show = !core.workload_window()?.visible;
    Some(button_sm(
        id,
        if show { "Show window" } else { "Hide window" },
        Btn::Secondary,
        true,
        cx.listener(move |this, _, _, cx| {
            this.core.set_workload_window_visible(show);
            this.refresh_bench(cx);
        }),
    ))
}

/// The caps the card runs at right now, from the tuner's read-back: "Clock cap 2857 MHz ·
/// Voltage cap 860 mV", "Stock clocks and voltage", or `None` while unknown.
pub(crate) fn caps_text(s: &millivolt_desktop_core::core::DesktopStateSnapshot) -> Option<String> {
    use millivolt_shared::ActiveTuningState;
    match s.service_state.as_ref().map(|v| &v.active_tuning)? {
        ActiveTuningState::Stock => Some("Stock clocks and voltage".into()),
        ActiveTuningState::ApplyMismatch { .. } => None,
        ActiveTuningState::SessionActive { .. } | ActiveTuningState::DailyActive { .. } => {
            let mv = s.active_cap_mv?;
            Some(match s.active_cap_mhz {
                Some(mhz) => format!("Clock cap {mhz} MHz · Voltage cap {mv} mV"),
                None => format!("Voltage cap {mv} mV"),
            })
        }
    }
}

pub(crate) fn scene_row(
    id: &'static str,
    scene: WorkloadScene,
    select: impl Fn(WorkloadScene, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let background = scene == WorkloadScene::ColdCurrent;
    row(
        "Run in background",
        Some("Run Cold Current without the live window.".into()),
        crate::widgets::switch(id, background, true, move |_, window, cx| {
            select(
                if background {
                    WorkloadScene::ColdCurrentVisible
                } else {
                    WorkloadScene::ColdCurrent
                },
                window,
                cx,
            );
        }),
    )
    .into_any_element()
}

/// Columns of the frame-time chart (min/max envelope per column, like the overlay graph).
const FRAME_CHART_COLUMNS: usize = 150;
const FRAME_CHART_HEIGHT: f32 = 96.;

/// Queue builder and results selection (lives in `MainView`, reset when the window is rebuilt).
pub struct BenchForm {
    pub mode: BenchMode,
    /// Profiles to compare with Stock, in queue order.
    pub selected: Vec<ProfileId>,
    pub runs: u32,
    /// Mode A capture length; `None` = until stopped.
    pub capture_s: Option<u32>,
    pub preset: WorkloadPreset,
    pub scene: WorkloadScene,
    /// Session shown in Results (`None` = newest).
    pub viewing: Option<String>,
    /// Profile index whose first run the frame-time chart shows.
    pub chart_profile: usize,
    pub sessions: Vec<BenchSession>,
    /// `(session id, run id, frames)` of the chart, loaded on demand.
    chart_cache: Option<(String, String, Vec<FrameSample>)>,
    pub(crate) last_completed: usize,
    /// Notice the user closed (shown again only when a different one arrives).
    dismissed_notice: Option<String>,
    /// **Presets** opened or closed by the user (`None` = automatic).
    pub(super) presets_open: Option<bool>,
    /// Whether the Results menu of earlier benchmarks is open.
    pub history_menu_open: bool,
}

impl BenchForm {
    fn effective_mode(&self, tuning_only: bool) -> BenchMode {
        if tuning_only {
            BenchMode::Workload
        } else {
            self.mode
        }
    }
}

impl Default for BenchForm {
    fn default() -> Self {
        Self {
            mode: BenchMode::Workload,
            scene: WorkloadScene::ColdCurrentVisible,
            selected: Vec::new(),
            runs: DEFAULT_RUNS_PER_PROFILE,
            capture_s: Some(DEFAULT_CAPTURE_S),
            preset: WorkloadPreset::Standard,
            viewing: None,
            chart_profile: 0,
            sessions: Vec::new(),
            chart_cache: None,
            last_completed: usize::MAX,
            dismissed_notice: None,
            presets_open: None,
            history_menu_open: false,
        }
    }
}

fn mins(seconds: u64) -> String {
    let m = seconds.div_ceil(60).max(1);
    if m == 1 {
        "about 1 minute".into()
    } else {
        format!("about {m} minutes")
    }
}

pub(crate) fn clock(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

pub(crate) fn opt(v: Option<f64>, digits: usize, unit: &str) -> String {
    v.map_or_else(|| "n/a".into(), |v| format!("{v:.digits$}{unit}"))
}

fn signed_pct(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".into(), |v| format!("{v:+.1}%"))
}

pub(crate) fn step_text(p: &BenchProgress) -> String {
    match &p.step {
        BenchStep::Idle => "Idle".into(),
        BenchStep::Preparing => "Preparing…".into(),
        BenchStep::ReferenceCurve {
            waited_s,
            waiting_for,
        } => {
            let what = match waiting_for {
                ReferenceWait::Checking => "Checking that the card is idle",
                ReferenceWait::Busy => "Waiting for games and other GPU-heavy apps to close",
                ReferenceWait::Cooling => "Letting the card cool down",
            };
            format!(
                "{what} before saving its stock curve (one time only) · {}",
                clock(*waited_s)
            )
        }
        BenchStep::Applying => "Applying the profile…".into(),
        BenchStep::WarmingUp { elapsed_s, max_s } => format!(
            "Warming up until the temperature settles ({} of at most {})",
            clock(*elapsed_s),
            clock(*max_s)
        ),
        BenchStep::WaitingForCapture => "Start your scene, then start the capture".into(),
        BenchStep::Capturing { elapsed_s, total_s } => match total_s {
            Some(t) => format!("Capturing {} / {}", clock(*elapsed_s), clock(*t)),
            None => format!("Capturing {} (until you stop it)", clock(*elapsed_s)),
        },
        BenchStep::Measuring {
            phase,
            elapsed_s,
            total_s,
        } => format!(
            "Phase {phase} of 2: {} · {} / {}",
            if *phase == 1 {
                "peak boost with load steps"
            } else {
                "sustained heavy load"
            },
            clock(*elapsed_s),
            clock(*total_s)
        ),
        BenchStep::Stressing {
            elapsed_s,
            total_s,
            load,
            ..
        } => format!(
            "{} · {} / {}",
            load.label(),
            clock(*elapsed_s),
            clock(*total_s)
        ),
        BenchStep::Checking => "Checking the result and the applied settings…".into(),
        BenchStep::AskGameCrashed => "The game closed during the capture".into(),
        BenchStep::Restoring => "Restoring your previous settings…".into(),
    }
}

/// How far the queue is, counting the part of the current run that is done. A run is a warm-up,
/// then two measured phases, so the bar moves during the minutes between finished runs.
fn run_fraction(p: &BenchProgress) -> f32 {
    if p.total_runs == 0 {
        return 0.;
    }
    let part = |done: u32, total: u32| (done as f32 / total.max(1) as f32).min(1.);
    let run = match p.step {
        BenchStep::WarmingUp { elapsed_s, max_s } => 0.3 * part(elapsed_s, max_s),
        BenchStep::Measuring {
            phase,
            elapsed_s,
            total_s,
        } if phase <= 1 => 0.3 + 0.2 * part(elapsed_s, total_s),
        BenchStep::Measuring {
            elapsed_s, total_s, ..
        } => 0.5 + 0.5 * part(elapsed_s, total_s),
        BenchStep::Capturing {
            elapsed_s,
            total_s: Some(total),
        } => part(elapsed_s, total),
        BenchStep::Checking => 1.,
        _ => 0.,
    };
    ((p.completed_runs as f32 + run) / p.total_runs as f32).clamp(0., 1.)
}

/// GPU temperature, power and FPS while a benchmark or stress test runs.
pub(crate) fn live_readings(p: &BenchProgress) -> Div {
    let mut tiles = div()
        .flex()
        .gap(px(12.))
        .pt(px(12.))
        .border_t_1()
        .border_color(line());
    for (name, value) in [
        ("Temperature", opt(p.gpu_temp_c.map(f64::from), 0, " °C")),
        ("GPU power", opt(p.gpu_w.map(f64::from), 0, " W")),
        ("Frame rate", opt(p.fps.map(f64::from), 0, " FPS")),
    ] {
        tiles = tiles.child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(12.)).text_color(c(muted())).child(name))
                .child(
                    div()
                        .text_size(px(19.))
                        .text_color(c(text_strong()))
                        .child(value),
                ),
        );
    }
    tiles
}

fn session_title(s: &BenchSession) -> String {
    let when = millivolt_bench_time(s.created_unix_s);
    let what = match (s.kind, s.definition.mode) {
        (SessionKind::QuickCapture, _) => "Quick capture".to_string(),
        (_, BenchMode::GameCapture) => format!("In-game · {} profiles", s.results.len()),
        (_, BenchMode::Workload) => format!(
            "{} · {} profiles",
            s.definition
                .scene
                .version_label(s.context.as_ref().map(|c| c.workload_revision)),
            s.results.len()
        ),
    };
    let status = match &s.status {
        SessionStatus::Running => " · running",
        SessionStatus::Paused { .. } => " · paused",
        SessionStatus::Aborted => " · stopped early",
        SessionStatus::Completed => "",
    };
    format!("{when} · {what}{status}")
}

/// `YYYY-MM-DD HH:MM` in the PC's local time zone, falling back to UTC if Windows
/// cannot convert the timestamp.
pub(crate) fn millivolt_bench_time(unix_s: u64) -> String {
    if let Some(t) = millivolt_win32::time::unix_to_local_time(unix_s) {
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute
        );
    }
    format_utc_time(unix_s)
}

fn format_utc_time(unix_s: u64) -> String {
    let days = unix_s / 86_400;
    let secs = unix_s % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        secs / 3_600,
        (secs % 3_600) / 60
    )
}

/// Min/max frame time per column.
fn frame_envelope(frames: &[FrameSample], columns: usize) -> Vec<(f32, f32)> {
    if frames.is_empty() || columns == 0 {
        return Vec::new();
    }
    let per = frames.len().div_ceil(columns).max(1);
    frames
        .chunks(per)
        .map(|chunk| {
            chunk.iter().fold((f32::INFINITY, 0.0f32), |(lo, hi), f| {
                (lo.min(f.frametime_ms), hi.max(f.frametime_ms))
            })
        })
        .collect()
}

/// Icon tile, title and one-line description at the top of a benchmark pick row.
pub(crate) fn goal_header(
    icon: &'static [u8],
    title: &'static str,
    body: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .size(px(30.))
                .rounded(px(9.))
                .border_1()
                .border_color(line())
                .flex()
                .items_center()
                .justify_center()
                .bg(white(0.05))
                .child(ico(icon, 15.).text_color(c(crate::theme::text_soft()))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(text_strong()))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(muted()))
                        .child(body.into()),
                ),
        )
}

/// Keep the indicator in the same position for Stock and saved profiles.
pub(crate) fn pick_indicator(on: bool, single: bool) -> Div {
    div()
        .size(px(17.))
        .flex_none()
        .rounded(px(if single { 9. } else { 5. }))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| {
            d.bg(c(cyan()))
                .child(ico(icons::CHECK, 12.).text_color(c(crate::theme::palette().primary_text)))
        })
        .when(!on, |d| {
            d.border_1().border_color(line_strong()).bg(c(inset()))
        })
}

pub(crate) fn pick_surface(id: SharedString, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .rounded(px(7.))
        .border_1()
        .tab_index(0)
        .focus_visible(crate::widgets::focus_ring)
        .cursor_pointer()
        .when(on, |d| d.bg(ca(cyan(), 0.11)).border_color(ca(cyan(), 0.5)))
        .when(!on, |d| {
            d.bg(white(0.025))
                .border_color(line())
                .hover(|s| s.bg(white(0.06)).border_color(line_strong()))
        })
}

impl MainView {
    /// Benchmark progress or results changed.
    pub fn refresh_bench(&mut self, cx: &mut Context<Self>) {
        let progress = self.core.bench_progress();
        // Reload results when a run was committed or the job ended (not on every 4 Hz tick).
        let reload = !progress.running || progress.completed_runs != self.bench.last_completed;
        // A routine ending ("Benchmark finished.") is a brief toast; problems stay on the page.
        if self.snapshot.bench.running
            && !progress.running
            && !progress.notice_warning
            && let Some(n) = progress.notice.clone()
        {
            self.show_notice(n, cx);
        }
        self.snapshot.bench = progress;
        if reload {
            self.reload_history(cx);
        }
        cx.notify();
    }

    /// Your own profiles to compare (the everyday profile and custom profiles that aren't vetted
    /// presets, which have their own rows). `true` marks the everyday profile.
    fn bench_own_profiles(&self) -> Vec<(TuningProfile, bool)> {
        let s = &self.snapshot;
        let is_preset =
            |p: &TuningProfile| preset_for_id(&s.vetted_presets, p.id.as_str()).is_some();
        let mut out: Vec<(TuningProfile, bool)> = Vec::new();
        if let Some(daily) = s
            .service_state
            .as_ref()
            .and_then(|v| v.daily_profile.clone())
            .filter(|d| !d.is_stock() && !is_preset(d))
        {
            let saved = s.settings.custom_profiles.iter().find(|p| p.id == daily.id);
            if saved.is_none_or(|p| p.same_tuning(&daily)) {
                out.push((daily, true));
            }
        }
        for p in &s.settings.custom_profiles {
            if !p.is_stock() && !is_preset(p) && !out.iter().any(|(o, _)| o.id == p.id) {
                out.push((p.clone(), false));
            }
        }
        out
    }

    fn toggle_bench_profile(&mut self, id: ProfileId, cx: &mut Context<Self>) {
        if let Some(pos) = self.bench.selected.iter().position(|p| *p == id) {
            self.bench.selected.remove(pos);
        } else if self.bench.selected.len() + 1 < MAX_BENCH_PROFILES {
            self.bench.selected.push(id);
        } else {
            self.show_notice(
                format!("Up to {} profiles besides Stock", MAX_BENCH_PROFILES - 1),
                cx,
            );
        }
        cx.notify();
    }

    fn start_bench_queue(&mut self, cx: &mut Context<Self>) {
        let profiles: Vec<TuningProfile> = self
            .bench
            .selected
            .iter()
            .filter_map(|id| self.core.profile_for_apply(id))
            .collect();
        let def = BenchQueueDefinition {
            mode: self
                .bench
                .effective_mode(self.snapshot.settings.tuning_only),
            profiles,
            runs_per_profile: self.bench.runs,
            capture_s: self.bench.capture_s,
            workload: self.bench.preset,
            scene: self.bench.scene,
        };
        let result = self.core.start_benchmark(def);
        self.bench.viewing = None;
        self.local_result(result, cx);
    }

    fn bench_job(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&std::sync::Arc<millivolt_desktop_core::core::AppCore>) -> Result<(), String>,
    ) {
        let result = job(&self.core);
        self.local_result(result, cx);
        self.refresh_bench(cx);
    }

    fn export_bench(
        &mut self,
        owner: isize,
        id: String,
        format: BenchExportFormat,
        cx: &mut Context<Self>,
    ) {
        let suggested = self.core.default_benchmark_export_path(&id, format);
        if let Some(dir) = suggested.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let type_name = match format {
            BenchExportFormat::Json => "JSON files (*.json)",
            BenchExportFormat::Csv => "CSV files (*.csv)",
        };
        self.pick_save_path(owner, suggested, type_name, cx, move |this, path, cx| {
            let result = this
                .core
                .export_benchmark_session(&id, format, &path)
                .map(|_| "Benchmark exported".to_string());
            this.export_result(result, cx)
        });
    }

    fn set_daily_from_bench(&mut self, profile: TuningProfile, cx: &mut Context<Self>) {
        self.apply(profile, ApplyMode::Daily, cx);
    }

    // -----------------------------------------------------------------------------------------
    // Render
    // -----------------------------------------------------------------------------------------

    pub fn render_benchmark(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.snapshot.bench.clone();
        let mut page = div()
            .flex()
            .flex_col()
            .child(page_header("Benchmark"))
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.5))
                    .text_color(c(muted()))
                    .child(
                        "Compare speed and power with Stock. Use Stress test to check stability.",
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
        if p.running && p.kind == SessionKind::AutoTune {
            return page.child(self.tune_notice(cx));
        }
        if p.running && p.kind == SessionKind::StressTest {
            // The stress test has its own page; the benchmark shares its job slot.
            return page
                .child(
                    banner(AMBER)
                        .mt(px(16.))
                        .child(ico(icons::PULSE, 16.).text_color(c(AMBER)))
                        .child(banner_text(
                            "A stress test is running",
                            "Benchmarks wait until it has finished, so the two can't disturb \
                             each other's results.",
                            AMBER_TEXT,
                        ))
                        .child(button_sm(
                            "bench-open-stress",
                            "Show stress test",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.switch_tab(crate::view::NavTab::StressTest, cx)
                            }),
                        )),
                )
                .child(self.render_bench_results(cx));
        }
        page = page.children(self.render_bench_banners(&p, cx));
        if p.running {
            page = page
                .child(section_label("Running"))
                .child(self.render_bench_progress(&p, cx));
        } else if p.paused.is_none() {
            let (profiles, settings, start) = self.render_bench_builder(cx);
            let mode = self
                .bench
                .effective_mode(self.snapshot.settings.tuning_only);
            let art = match mode {
                BenchMode::Workload => crate::alpine::banner(
                    2,
                    self.bench
                        .scene
                        .version_label(Some(self.bench.scene.revision())),
                    "Built-in benchmark",
                ),
                BenchMode::GameCapture => {
                    crate::alpine::banner(2, "In your game", "Play the same scene for each run.")
                }
            };
            if self.split_tuning {
                let (metrics, chart, history) = self.bench_overview(cx);
                let heading = if self.bench.viewing.is_some() {
                    "Selected result"
                } else {
                    "Latest result"
                };
                page = page
                    .child(crate::alpine::overview("Workload", art, heading, metrics))
                    .child(crate::alpine::paired(true, profiles, chart))
                    .child(crate::alpine::paired(true, settings, history))
                    .child(start);
                if self.bench.sessions.is_empty() {
                    return page;
                }
            } else {
                page = page.child(art).child(profiles).child(settings).child(start);
            }
        }
        page.child(self.render_bench_results(cx))
    }

    fn render_bench_banners(
        &mut self,
        p: &BenchProgress,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if p.running && p.step == BenchStep::AskGameCrashed {
            out.push(
                banner(AMBER)
                    .mt(px(16.))
                    .child(banner_text(
                        "Did the game crash?",
                        "The game closed during the capture. If it crashed, this profile is \
                         marked Unstable; if you closed it, the run is discarded and runs again.",
                        AMBER_TEXT,
                    ))
                    .child(button_sm(
                        "bench-crashed",
                        "It crashed",
                        Btn::Danger,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.answer_benchmark_game_crash(true);
                            this.refresh_bench(cx);
                        }),
                    ))
                    .child(button_sm(
                        "bench-closed",
                        "I closed it",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.answer_benchmark_game_crash(false);
                            this.refresh_bench(cx);
                        }),
                    ))
                    .into_any_element(),
            );
        }
        if !p.running
            && let Some(reason) = p.paused.clone()
        {
            out.push(
                banner(AMBER)
                    .mt(px(16.))
                    .child(banner_text(
                        "Benchmark paused",
                        format!("{reason} Completed results are kept."),
                        AMBER_TEXT,
                    ))
                    .child(button_sm(
                        "bench-resume",
                        "Resume",
                        Btn::Primary,
                        self.snapshot.service_connected,
                        cx.listener(|this, _, _, cx| {
                            this.bench_job(cx, |core| core.resume_benchmark());
                        }),
                    ))
                    .child(button_sm(
                        "bench-discard",
                        "Finish here",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.bench_job(cx, |core| core.discard_paused_benchmark());
                        }),
                    ))
                    .into_any_element(),
            );
        }
        // Notes during a run ("Profile X marked Unstable…") and problems after it; a routine
        // ending was a toast (`refresh_bench`).
        if let Some(notice) = p.notice.clone()
            && p.kind != SessionKind::StressTest
            && (p.running || p.notice_warning)
            && self.bench.dismissed_notice.as_ref() != Some(&notice)
        {
            let accent = if p.running { cyan() } else { AMBER };
            let dismissed = notice.clone();
            out.push(
                div()
                    .mt(px(12.))
                    .pl(px(14.))
                    .pr(px(6.))
                    .py(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(ca(accent, 0.3))
                    .bg(ca(accent, 0.06))
                    .text_size(px(12.))
                    .text_color(c(text()))
                    .child(div().flex_1().min_w_0().py(px(4.)).child(notice))
                    .child(icon_button(
                        "bench-notice-close",
                        icons::X,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.bench.dismissed_notice = Some(dismissed.clone());
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    fn render_bench_progress(&mut self, p: &BenchProgress, cx: &mut Context<Self>) -> Div {
        let headline = match (&p.profile_name, p.kind) {
            (Some(name), SessionKind::AutoTune) => format!("Auto-tune \u{b7} {name}"),
            (Some(name), SessionKind::QuickCapture) => format!("Quick capture · {name}"),
            (Some(name), SessionKind::StressTest) => format!("Stress test · {name}"),
            (Some(name), SessionKind::Queue) => format!(
                "{name} · profile {}/{} · run {}/{}",
                p.profile_index, p.profile_count, p.run_number, p.runs_per_profile
            ),
            (None, _) => "Getting ready".into(),
        };
        let hotkey = self
            .snapshot
            .settings
            .hotkeys
            .toggle_benchmark_capture
            .clone();
        let mut card = group()
            .p(px(16.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(badge(
                        if p.capturing() { "REC" } else { "Running" },
                        if p.capturing() { CORAL } else { AMBER },
                    ))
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
                                    .child(headline),
                            )
                            .children(caps_text(&self.snapshot).map(|caps| {
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(c(muted()))
                                    .child(caps)
                            })),
                    )
                    .children(window_button(&self.core, "bench-window", cx))
                    .child(button_sm(
                        "bench-abort",
                        "Stop",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.abort_benchmark();
                            this.refresh_bench(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(text()))
                    .child(step_text(p)),
            )
            .when(p.total_runs > 0, |d| {
                d.child(
                    div().h(px(6.)).rounded_full().bg(c(inset())).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(c(AMBER))
                            .w(gpui::relative(run_fraction(p))),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(c(muted()))
                    .child(if p.temperature_settled {
                        "Temperature settled"
                    } else {
                        ""
                    })
                    .when(p.total_runs > 0, |d| {
                        d.child(format!(
                            "{} of {} runs done",
                            p.completed_runs, p.total_runs
                        ))
                    }),
            )
            .child(live_readings(p));

        if p.mode == Some(BenchMode::GameCapture) {
            let waiting = p.step == BenchStep::WaitingForCapture;
            let open_ended = matches!(p.step, BenchStep::Capturing { total_s: None, .. });
            if waiting || open_ended {
                let mut hint = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c(muted()));
                if let Some(combo) = hotkey {
                    hint = hint
                        .child("Press")
                        .child(keycaps(&combo))
                        .child("in game, or");
                }
                hint = hint.child(button_sm(
                    "bench-capture",
                    if waiting {
                        "Start capture"
                    } else {
                        "Stop capture"
                    },
                    Btn::Primary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.core.toggle_benchmark_capture();
                        this.refresh_bench(cx);
                    }),
                ));
                card = card.child(hint);
            }
        }
        card
    }

    fn render_bench_builder(&mut self, cx: &mut Context<Self>) -> (Div, Div, Div) {
        let entity = cx.entity();
        let tuning_only = self.snapshot.settings.tuning_only;
        let f = &self.bench;
        let mode = f.effective_mode(tuning_only);

        // ---- What to compare: your own profiles, then one strength track per goal (the same
        // track as the Tuning page); tap the stops to test.
        let selected = f.selected.clone();
        let mut rows = self.profile_picker_rows(
            "bench",
            &|id| selected.contains(id),
            MainView::toggle_bench_profile,
            f.presets_open,
            |this, open, cx| {
                this.bench.presets_open = Some(open);
                cx.notify();
            },
            cx,
        );
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(9.))
                .text_size(px(11.5))
                .text_color(c(muted()))
                .child(ico(icons::STOCK, 13.).text_color(c(muted())))
                .child("Stock is always measured first, as the baseline.")
                .into_any_element(),
        );

        // ---- Test settings
        let mode_options = [
            (BenchMode::GameCapture, SharedString::from("In your game")),
            (BenchMode::Workload, SharedString::from("Built-in test")),
        ];
        let e_mode = entity.clone();
        let mode_row = row(
            "Mode",
            Some(if tuning_only {
                "Turn off Tuning only on Overlay, in Settings > Games, or from the tray for in-game capture.".into()
            } else {
                match mode {
                    BenchMode::GameCapture => "Play the same scene for every run.".into(),
                    BenchMode::Workload => "Hands-free GPU load. Close games first.".into(),
                }
            }),
            segmented(
                "bench-mode",
                &mode_options,
                mode,
                !tuning_only,
                move |m, _, cx| {
                    e_mode.update(cx, |this, cx| {
                        this.bench.mode = m;
                        cx.notify();
                    });
                },
            ),
        )
        .into_any_element();

        let runs_options: Vec<(u32, SharedString)> = (MIN_RUNS_PER_PROFILE..=MAX_RUNS_PER_PROFILE)
            .map(|n| (n, SharedString::from(n.to_string())))
            .collect();
        let e_runs = entity.clone();
        let mut options = vec![
            mode_row,
            row(
                "Runs per profile",
                Some("Averaged. Two or more give a steadier result.".into()),
                segmented(
                    "bench-runs",
                    &runs_options,
                    f.runs,
                    true,
                    move |n, _, cx| {
                        e_runs.update(cx, |this, cx| {
                            this.bench.runs = n;
                            cx.notify();
                        });
                    },
                ),
            )
            .into_any_element(),
        ];
        if mode == BenchMode::Workload {
            let e_scene = entity.clone();
            options.insert(
                1,
                scene_row("bench-scene", f.scene, move |scene, _, cx| {
                    e_scene.update(cx, |this, cx| {
                        this.bench.scene = scene;
                        cx.notify();
                    });
                }),
            );
        }
        options.push(match mode {
            BenchMode::GameCapture => {
                let mut length_options: Vec<(Option<u32>, SharedString)> = CAPTURE_LENGTHS_S
                    .iter()
                    .map(|s| (Some(*s), SharedString::from(format!("{s} s"))))
                    .collect();
                length_options.push((None, "Until I stop".into()));
                let e_len = entity;
                row(
                    "Capture length",
                    None,
                    segmented(
                        "bench-length",
                        &length_options,
                        f.capture_s,
                        true,
                        move |s, _, cx| {
                            e_len.update(cx, |this, cx| {
                                this.bench.capture_s = s;
                                cx.notify();
                            });
                        },
                    ),
                )
                .into_any_element()
            }
            BenchMode::Workload => {
                let preset_options = [
                    (WorkloadPreset::Standard, SharedString::from("Standard")),
                    (WorkloadPreset::Quick, SharedString::from("Quick")),
                ];
                let (p1, p2) = f.preset.phase_durations_ms();
                let e_preset = entity;
                row(
                    "Test length",
                    Some(format!("{} s per run, after a warm-up", (p1 + p2) / 1_000).into()),
                    segmented(
                        "bench-preset",
                        &preset_options,
                        f.preset,
                        true,
                        move |p, _, cx| {
                            e_preset.update(cx, |this, cx| {
                                this.bench.preset = p;
                                cx.notify();
                            });
                        },
                    ),
                )
                .into_any_element()
            }
        });

        // ---- Start: the run order and the estimate next to the button.
        let picked = f.selected.len();
        let total_runs = (1 + picked as u64) * u64::from(f.runs);
        let estimate = match mode {
            BenchMode::Workload => {
                let (p1, p2) = f.preset.phase_durations_ms();
                // Warm-up until settled (typically 1–2 minutes) plus the two phases and checks.
                let per_run = 90 + u64::from(p1 + p2) / 1_000 + 10;
                format!(
                    "{total_runs} runs · {}, hands-free",
                    mins(total_runs * per_run)
                )
            }
            BenchMode::GameCapture => match f.capture_s {
                Some(s) => format!(
                    "{total_runs} runs · {} of play",
                    mins(total_runs * u64::from(s))
                ),
                None => format!("{total_runs} runs, each as long as you play"),
            },
        };
        let pill = |text: SharedString, stock: bool| {
            div()
                .px(px(9.))
                .py(px(2.))
                .rounded_full()
                .border_1()
                .text_size(px(12.))
                .when(stock, |d| {
                    d.border_color(white(0.14))
                        .bg(white(0.05))
                        .text_color(c(crate::theme::text()))
                })
                .when(!stock, |d| {
                    d.border_color(ca(cyan(), 0.35))
                        .bg(ca(cyan(), 0.1))
                        .text_color(c(text_strong()))
                })
                .child(text)
        };
        let mut lineup = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(pill("Stock".into(), true));
        for id in &f.selected {
            lineup = lineup
                .child(div().text_color(c(faint())).child("›"))
                .child(pill(self.bench_short_name(id).into(), false));
        }
        if picked == 0 {
            lineup = lineup.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(muted()))
                    .child("Pick a profile above to compare"),
            );
        }
        let can_start = self.snapshot.service_connected && picked > 0;

        let profiles = crate::alpine::section(
            section_label_with(
                "Compare with Stock",
                format!("{picked} of {} picked", MAX_BENCH_PROFILES - 1),
            ),
            grouped(rows),
            "profile-picker",
        );
        let settings = crate::alpine::section(
            section_label("Test settings"),
            grouped(options),
            "test-options",
        );
        let start = crate::alpine::action_bar()
            .when(can_start, |d| d.border_color(ca(cyan(), 0.24)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(lineup)
                    .when(picked > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c(muted()))
                                .child(format!("{estimate} · your settings come back afterwards")),
                        )
                    }),
            )
            .child(button(
                "bench-start",
                "Start benchmark",
                Btn::Primary,
                can_start,
                cx.listener(|this, _, _, cx| this.start_bench_queue(cx)),
            ));
        (profiles, settings, start)
    }

    /// Saved profile rows and the goal-by-strength grid,
    /// shared by the benchmark builder (several picks) and the stress test (one pick). The
    /// presets fold away behind **Presets** while the user has their own profiles and none of
    /// the presets is picked; `presets_open` overrides that once the user opens or closes them.
    pub(crate) fn profile_picker_rows(
        &self,
        prefix: &'static str,
        is_on: &dyn Fn(&ProfileId) -> bool,
        on_pick: fn(&mut MainView, ProfileId, &mut Context<MainView>),
        presets_open: Option<bool>,
        on_toggle_presets: fn(&mut MainView, bool, &mut Context<MainView>),
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let family = self.active_family();
        let own = self.bench_own_profiles();
        let mut rows: Vec<AnyElement> = Vec::new();
        if !own.is_empty() {
            let mut profiles = div().flex().flex_col().gap(px(5.)).mt(px(10.));
            for (i, (p, daily)) in own.iter().enumerate() {
                let id = p.id.clone();
                let on = is_on(&id);
                let settings = crate::tuning::profile_settings(p);
                profiles = profiles.child(
                    pick_surface(format!("{prefix}-own-{i}").into(), on)
                        .when(i == 0, |d| d.debug_selector(|| "picker-first".into()))
                        .gap(px(10.))
                        .px(px(10.))
                        .py(px(6.))
                        .child(pick_indicator(on, prefix == "stress"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(text_strong()))
                                        .child(p.name.clone()),
                                )
                                .when(!settings.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(c(muted()))
                                            .child(settings),
                                    )
                                }),
                        )
                        .when(*daily, |d| d.child(badge("Every day", mint())))
                        .on_click(cx.listener(move |this, _, _, cx| on_pick(this, id.clone(), cx))),
                );
            }
            rows.push(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .child(section_label("Your profiles").mt_0().mb_0())
                    .child(profiles)
                    .into_any_element(),
            );
        }

        // Presets for the detected card family: goal by strength.
        let goals: Vec<(PresetGoal, Vec<(PresetRiskTier, ProfileId)>)> = GOALS
            .iter()
            .filter_map(|goal| {
                let stops: Vec<(PresetRiskTier, ProfileId)> = STRENGTHS
                    .iter()
                    .filter_map(|risk| {
                        let p = find_preset(&self.snapshot.vetted_presets, &family, *goal, *risk)?;
                        Some((*risk, ProfileId::new(&p.id).ok()?))
                    })
                    .collect();
                (!stops.is_empty()).then_some((*goal, stops))
            })
            .collect();
        if goals.is_empty() {
            return rows;
        }
        let picked = goals
            .iter()
            .flat_map(|(_, stops)| stops)
            .filter(|(_, id)| is_on(id))
            .count();
        let open = presets_open.unwrap_or(own.is_empty() || picked > 0);
        let summary = match picked {
            0 => "Choose a goal and strength".to_owned(),
            n => format!("{n} picked"),
        };
        let mut presets = div().px(px(14.)).py(px(12.)).child(
            div()
                .id(SharedString::from(format!("{prefix}-presets")))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .group(ICO_HOST)
                .tab_index(0)
                .focus_visible(crate::widgets::focus_ring)
                .on_click(cx.listener(move |this, _, _, cx| on_toggle_presets(this, !open, cx)))
                .child(section_label("Presets").mt_0().mb_0().flex_1())
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(muted()))
                        .child(summary),
                )
                .child(ico_hover(
                    if open {
                        icons::CHEVRON_DOWN
                    } else {
                        icons::CHEVRON_RIGHT
                    },
                    13.,
                    muted(),
                    c(text()),
                )),
        );
        if open {
            let mut grid = div().flex().flex_col().gap(px(8.)).mt(px(12.));
            for (row, (goal, stops)) in goals.into_iter().enumerate() {
                let (title, _) = goal_copy(goal);
                let mut line = div().flex().items_center().gap(px(5.)).child(
                    div()
                        .flex_none()
                        .w(px(96.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.5))
                        .text_color(c(text()))
                        .child(ico(goal_icon(goal), 13.).text_color(c(crate::theme::text_soft())))
                        .child(title),
                );
                // Reserve missing tiers so every strength keeps its column.
                for (col, risk) in STRENGTHS.into_iter().enumerate() {
                    let Some((_, id)) = stops.iter().find(|(tier, _)| *tier == risk) else {
                        line = line.child(div().flex_1().min_w_0());
                        continue;
                    };
                    let id = id.clone();
                    let on = is_on(&id);
                    line = line.child(
                        pick_surface(format!("{prefix}-stop-{}", id.as_str()).into(), on)
                            .when(row == 0 && col == 0, |d| {
                                d.debug_selector(|| "picker-gentle".into())
                            })
                            .when(row == 0 && col == 3, |d| {
                                d.debug_selector(|| "picker-max".into())
                            })
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .justify_center()
                            .gap(px(4.))
                            .text_size(px(11.5))
                            .text_color(c(text_strong()))
                            .child(
                                div()
                                    .w(px(10.))
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .when(on, |d| {
                                        d.child(ico(icons::CHECK, 10.).text_color(c(cyan())))
                                    })
                                    .when(!on, |d| {
                                        d.child(
                                            div()
                                                .size(px(6.))
                                                .rounded_full()
                                                .bg(c(risk_copy(risk).0)),
                                        )
                                    }),
                            )
                            .child(crate::tuning::strength_name(risk))
                            .on_click(
                                cx.listener(move |this, _, _, cx| on_pick(this, id.clone(), cx)),
                            ),
                    );
                }
                grid = grid.child(line);
            }
            presets = presets.child(grid).child(
                div()
                    .mt(px(10.))
                    .text_size(px(11.5))
                    .text_color(c(muted()))
                    .child("Stronger presets save more, but fewer cards can run them."),
            );
        }
        rows.push(presets.into_any_element());
        rows
    }

    /// Short name for the run-order pills: "Balanced Standard", or a custom profile's name.
    fn bench_short_name(&self, id: &ProfileId) -> String {
        if let Some(p) = preset_for_id(&self.snapshot.vetted_presets, id.as_str()) {
            return crate::tuning::human_preset_name(p);
        }
        self.core
            .profile_for_apply(id)
            .map_or_else(|| id.as_str().to_string(), |p| p.name)
    }

    fn bench_overview(&self, cx: &mut Context<Self>) -> (Div, Div, Div) {
        use crate::alpine::{empty, result_row, summary};
        let sessions = &self.bench.sessions;
        let selected = sessions
            .iter()
            .find(|s| Some(&s.id) == self.bench.viewing.as_ref())
            .or(sessions.first());
        let history =
            |card| crate::alpine::section(section_label("Previous runs"), card, "run-history");
        let mut list = group().py(px(8.));
        for (i, s) in sessions.iter().enumerate().take(4) {
            let id = s.id.clone();
            list = list.child(
                menu_item(
                    ("overview-run", i),
                    session_title(s),
                    selected.is_some_and(|v| v.id == id),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bench.viewing = Some(id.clone());
                    this.bench.chart_profile = 0;
                    cx.notify();
                })),
            );
        }
        let history = history(if sessions.is_empty() {
            empty("Completed runs will appear here.")
        } else {
            list
        });
        let chart = |card| {
            crate::alpine::section(section_label("Frames per watt"), card, "comparison-chart")
        };
        let Some(s) = selected else {
            return (
                empty("No benchmarks yet."),
                chart(empty("Run a benchmark to compare profiles.")),
                history,
            );
        };
        let stable = |r: &&ProfileResult| r.unstable.is_none() && r.summary.is_some();
        let chosen = s
            .results
            .iter()
            .filter(stable)
            .find(|r| !r.profile.is_stock())
            .or_else(|| s.results.iter().find(stable));
        let Some((r, m)) = chosen
            .and_then(|r| Some((r, &r.summary.as_ref()?.mean)))
            .filter(|_| s.status == SessionStatus::Completed)
        else {
            return (
                empty("No completed measurements for this run."),
                chart(empty("See Results below for details.")),
                history,
            );
        };
        let baseline = s
            .results
            .iter()
            .filter(stable)
            .find(|p| p.profile.is_stock())
            .and_then(|p| p.summary.as_ref()?.mean.fps_per_w)
            .filter(|v| *v > 0.);
        let efficiency = baseline
            .zip(m.fps_per_w)
            .filter(|_| {
                r.summary
                    .as_ref()
                    .is_some_and(|v| v.perf_vs_stock_pct.is_some())
                    && !r.profile.is_stock()
            })
            .map(|(base, current)| (current / base - 1.) * 100.)
            .filter(|v| v.is_finite());
        let metrics = summary(
            r.profile.name.clone(),
            [
                ("Frame rate", opt(Some(m.avg_fps), 1, " FPS")),
                ("GPU power", opt(m.avg_gpu_w, 0, " W")),
                if efficiency.is_some() {
                    ("Efficiency vs Stock", signed_pct(efficiency))
                } else {
                    ("FPS per watt", opt(m.fps_per_w, 3, ""))
                },
            ],
        );
        let max = s
            .results
            .iter()
            .filter(stable)
            .filter_map(|r| r.summary.as_ref()?.mean.fps_per_w)
            .fold(0., f64::max);
        let mut bars = group().px(px(16.)).py(px(10.));
        for result in s.results.iter().filter(stable) {
            let value = result.summary.as_ref().and_then(|s| s.mean.fps_per_w);
            let frac = if max > 0. {
                value.unwrap_or_default() / max
            } else {
                0.
            };
            bars = bars.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(34.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .w(px(144.))
                            .truncate()
                            .child(result.profile.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded_full()
                            .bg(c(inset()))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(c(if result.profile.is_stock() {
                                        muted()
                                    } else {
                                        mint()
                                    }))
                                    .w(gpui::relative(frac.clamp(0., 1.) as f32)),
                            ),
                    )
                    .child(div().text_right().w(px(50.)).child(opt(value, 3, ""))),
            );
        }
        bars = bars
            .child(result_row("1% low", opt(m.one_pct_low_fps, 1, " FPS")))
            .child(result_row(
                "Average GPU temperature",
                opt(m.avg_gpu_temp_c, 0, " °C"),
            ));
        (metrics, chart(bars), history)
    }

    fn render_bench_results(&mut self, cx: &mut Context<Self>) -> Div {
        let sessions = self.bench.sessions.clone();
        let mut out = div().flex().flex_col();
        if sessions.is_empty() {
            return out.child(section_label("Results")).child(
                div()
                    .mx(px(1.))
                    .text_size(px(12.))
                    .text_color(c(muted()))
                    .child("No benchmarks yet."),
            );
        }
        let viewing_id = self
            .bench
            .viewing
            .clone()
            .unwrap_or_else(|| sessions[0].id.clone());
        let Some(session) = sessions.iter().find(|s| s.id == viewing_id).cloned() else {
            return out;
        };
        let running_this = self.snapshot.bench.running
            && self.snapshot.bench.session_id.as_deref() == Some(&session.id);
        let paused_this = matches!(session.status, SessionStatus::Paused { .. });

        // History: earlier benchmarks in a menu beside the heading.
        let open = self.bench.history_menu_open;
        let mut menu = menu_panel()
            .w(px(420.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bench.history_menu_open = false;
                cx.notify();
            }));
        let mut history = div()
            .id("benchmark-history-scroll")
            .max_h(px(320.))
            .overflow_y_scroll();
        for (i, s) in sessions.iter().enumerate() {
            let id = s.id.clone();
            history = history.child(
                menu_item(("bench-history", i), session_title(s), s.id == viewing_id).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.bench.viewing = Some(id.clone());
                        this.bench.chart_profile = 0;
                        this.bench.history_menu_open = false;
                        cx.notify();
                    }),
                ),
            );
        }
        menu = menu.child(history);
        let picker = dropdown(
            select_trigger("bench-history-picker", session_title(&session), open)
                .max_w(px(420.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bench.history_menu_open = !open;
                    cx.notify();
                })),
            open,
            menu,
        );
        out = out.child(section_label("Results").items_center().child(picker));

        // Nothing to compare until the first run is in.
        if (running_this || paused_this)
            && session
                .results
                .iter()
                .all(|r| r.summary.is_none() && r.unstable.is_none())
        {
            return out.child(crate::alpine::empty(
                "Results appear here after the first run.",
            ));
        }

        // Summary line
        let mut facts: Vec<String> = Vec::new();
        if let Some(gpu) = &session.gpu_name {
            facts.push(gpu.clone());
        }
        if let Some(adapter) = &session.workload_adapter {
            facts.push(format!("workload on {adapter}"));
        }
        facts.push(millivolt_shared::app_version_label(
            session.app_version.as_deref(),
        ));
        if let Some(ctx) = &session.context {
            if let Some(driver) = &ctx.driver {
                facts.push(format!("driver {driver}"));
            }
            facts.push(format!("method {}", ctx.methodology));
            if let Some(stock) = session.results.iter().find(|r| r.profile.is_stock())
                && let Some(delta) = sessions
                    .iter()
                    .filter(|s| s.created_unix_s < session.created_unix_s)
                    .find_map(|s| {
                        millivolt_desktop_core::historical_fps_delta_pct(
                            s,
                            &session,
                            &stock.profile,
                        )
                    })
            {
                facts.push(format!("Stock {delta:+.1}% FPS vs previous matching test"));
            }
        } else if session.kind == SessionKind::Queue {
            facts.push(format!(
                "differences under {:.1}% count as noise{}",
                session.analysis.noise_threshold_pct,
                if session.analysis.low_confidence {
                    " (one run per profile, so this is a rough guess)"
                } else {
                    ""
                }
            ));
        }
        out = out.child(
            div()
                .mt(px(10.))
                .mx(px(1.))
                .text_size(px(11.5))
                .text_color(c(muted()))
                .child(facts.join(" · ")),
        );

        out = out
            .child(self.render_bench_table(&session, running_this, cx))
            .children(self.render_bench_flags(&session))
            .child(self.render_bench_bars(&session))
            .child(self.render_frame_chart(&session, cx));

        let export_id = session.id.clone();
        let csv_id = session.id.clone();
        let delete_id = session.id.clone();
        out.child(
            div()
                .mt(px(14.))
                .flex()
                .gap(px(8.))
                .child(button_sm(
                    "bench-export-json",
                    "Export JSON",
                    Btn::Secondary,
                    true,
                    cx.listener(move |this, _, window, cx| {
                        this.export_bench(
                            crate::view::hwnd_of(window),
                            export_id.clone(),
                            BenchExportFormat::Json,
                            cx,
                        );
                    }),
                ))
                .child(button_sm(
                    "bench-export-csv",
                    "Export CSV",
                    Btn::Secondary,
                    true,
                    cx.listener(move |this, _, window, cx| {
                        this.export_bench(
                            crate::view::hwnd_of(window),
                            csv_id.clone(),
                            BenchExportFormat::Csv,
                            cx,
                        );
                    }),
                ))
                .child(div().flex_1())
                .child(button_sm(
                    "bench-delete",
                    "Delete",
                    Btn::Danger,
                    !running_this && !paused_this,
                    cx.listener(move |this, _, _, cx| {
                        this.request_delete(
                            crate::view::DeleteItem::Benchmark(delete_id.clone()),
                            cx,
                        );
                    }),
                )),
        )
    }

    fn render_bench_table(
        &mut self,
        session: &BenchSession,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = |text: &'static str, w: f32| {
            div()
                .w(px(w))
                .flex_none()
                .text_size(px(11.))
                .text_color(c(faint()))
                .child(text)
        };
        let mut table = group().mt(px(10.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(8.))
                .border_b_1()
                .border_color(line())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(c(faint()))
                        .child("Profile"),
                )
                .child(header("vs Stock", 62.))
                .child(header("Avg FPS", 56.))
                .child(header("1% low", 52.))
                .child(header("GPU W", 70.))
                .child(header("FPS/W", 48.))
                .child(header("Temp", 44.))
                .child(header("", 112.)),
        );
        let can_set = !running
            && !self.core.bench_running()
            && session.kind == SessionKind::Queue
            && self.snapshot.service_connected
            && self.busy.is_none();
        for (i, r) in session.results.iter().enumerate() {
            table = table.child(self.render_bench_row(i, r, can_set, cx));
        }
        table
    }

    fn render_bench_row(
        &mut self,
        i: usize,
        r: &ProfileResult,
        can_set: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let cell = |text: String, w: f32, color: Hsla| {
            div()
                .w(px(w))
                .flex_none()
                .text_size(px(12.))
                .text_color(color)
                .child(text)
        };
        let m = r.summary.as_ref().map(|s| &s.mean);
        let perf = r.summary.as_ref().and_then(|s| s.perf_vs_stock_pct);
        let perf_color = match (perf, r.summary.as_ref().is_some_and(|s| s.within_noise)) {
            (Some(_), true) | (None, _) => c(muted()),
            (Some(v), false) if v >= 0.0 => c(mint()),
            (Some(_), false) => c(CORAL_SOFT),
        };
        let power = match (
            m.and_then(|m| m.avg_gpu_w),
            r.summary.as_ref().and_then(|s| s.power_delta_w),
        ) {
            (Some(w), Some(d)) if !r.profile.is_stock() => format!("{w:.0} ({d:+.0})"),
            (Some(w), _) => format!("{w:.0}"),
            _ => "n/a".into(),
        };
        let runs = r.summary.as_ref().map_or(0, |s| s.runs);
        let mut name = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(text()))
                    .child(r.profile.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(c(faint()))
                    .child(match runs {
                        0 => "no completed runs".to_string(),
                        1 => "1 run".to_string(),
                        n => format!(
                            "{n} runs{}",
                            r.summary
                                .as_ref()
                                .and_then(|s| s.fps_stddev)
                                .map(|sd| format!(" · ±{sd:.1} FPS"))
                                .unwrap_or_default()
                        ),
                    }),
            );
        let mut badges = div().flex().flex_wrap().gap(px(4.)).mt(px(3.));
        let mut any_badge = false;
        if let Some(reason) = &r.unstable {
            badges = badges.child(badge(format!("Unstable · {}", reason.describe()), CORAL));
            any_badge = true;
        }
        if let Some(summary) = &r.summary {
            use millivolt_shared::Comparison;
            if summary.mean.interference || r.runs.iter().any(|run| !run.thermally_settled) {
                badges = badges.child(badge("Unsettled or interrupted", AMBER));
                any_badge = true;
            } else if !r.profile.is_stock() && r.unstable.is_none() {
                let label = match summary.comparison {
                    Comparison::Improvement => "Faster",
                    Comparison::Regression => "Slower",
                    Comparison::Equivalent => "Within 1%",
                    Comparison::Inconclusive => "Inconclusive",
                };
                badges = badges.child(badge(label, muted()));
                any_badge = true;
            }
        }
        if !r.flags.is_empty() {
            badges = badges.child(badge("Regression?", AMBER));
            any_badge = true;
        }
        if let Some([general, shader, memory, geometry, mixed]) = m.and_then(|m| m.section_fps) {
            name=name.child(div().text_size(px(11.)).text_color(c(muted())).child(format!("FPS by load: general {general:.1}, shader {shader:.1}, memory {memory:.1}, geometry {geometry:.1}, mixed {mixed:.1}")));
        }
        if any_badge {
            name = name.child(badges);
        }

        let profile = r.profile.clone();
        let settable = can_set && !r.profile.is_stock() && r.unstable.is_none() && runs > 0;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(9.))
            .when(i > 0, |d| d.border_t_1().border_color(line()))
            .child(name)
            .child(cell(
                if r.profile.is_stock() {
                    "baseline".into()
                } else {
                    signed_pct(perf)
                },
                62.,
                perf_color,
            ))
            .child(cell(opt(m.map(|m| m.avg_fps), 1, ""), 56., c(text())))
            .child(cell(
                opt(m.and_then(|m| m.one_pct_low_fps), 1, ""),
                52.,
                c(text()),
            ))
            .child(cell(power, 70., c(text())))
            .child(cell(
                opt(m.and_then(|m| m.fps_per_w), 2, ""),
                48.,
                c(text()),
            ))
            .child(cell(
                opt(m.and_then(|m| m.avg_gpu_temp_c), 0, " °C"),
                44.,
                c(text()),
            ))
            .child(
                div()
                    .w(px(112.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(button_sm(
                        ("bench-daily", i),
                        "Use every day",
                        Btn::Secondary,
                        settable,
                        cx.listener(move |this, _, _, cx| {
                            this.set_daily_from_bench(profile.clone(), cx)
                        }),
                    )),
            )
    }

    fn render_bench_flags(&self, session: &BenchSession) -> Option<Div> {
        let lines: Vec<String> = session
            .results
            .iter()
            .flat_map(|r| {
                r.flags
                    .iter()
                    .map(move |f| format!("{}: {}", r.profile.name, f.describe()))
            })
            .collect();
        let mut notes = div()
            .mt(px(10.))
            .mx(px(1.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(11.5));
        for l in &lines {
            notes = notes.child(div().text_color(c(AMBER_TEXT)).child(l.clone()));
        }
        if session.kind == SessionKind::Queue {
            notes = notes.child(div().text_color(c(faint())).child(
                "NVIDIA cards don't report an effective clock, so clock stretching is estimated \
                 from FPS against the reported clock. Treat flags as hints to re-test, not proof.",
            ));
        }
        Some(notes)
    }

    /// Horizontal bars: average FPS, GPU power and FPS per watt per profile.
    fn render_bench_bars(&self, session: &BenchSession) -> Div {
        let metric = |title: &'static str,
                      unit: &'static str,
                      digits: usize,
                      get: &dyn Fn(&ProfileResult) -> Option<f64>,
                      color: u32| {
            let values: Vec<(String, Option<f64>)> = session
                .results
                .iter()
                .map(|r| (r.profile.name.clone(), get(r)))
                .collect();
            let max = values.iter().filter_map(|(_, v)| *v).fold(0.0f64, f64::max);
            let mut col = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(section()))
                        .child(title),
                );
            for (name, v) in values {
                let frac = match v {
                    Some(v) if max > 0.0 => (v / max) as f32,
                    _ => 0.0,
                };
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_size(px(10.5))
                                .text_color(c(muted()))
                                .child(div().truncate().child(name))
                                .child(opt(v, digits, unit)),
                        )
                        .child(
                            div().h(px(6.)).rounded_full().bg(c(inset())).child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(ca(color, 0.85))
                                    .w(gpui::relative(frac.clamp(0.0, 1.0))),
                            ),
                        ),
                );
            }
            col
        };
        group()
            .mt(px(12.))
            .p(px(14.))
            .flex_row()
            .gap(px(18.))
            .child(metric(
                "Average FPS",
                "",
                1,
                &|r| r.summary.as_ref().map(|s| s.mean.avg_fps),
                cyan(),
            ))
            .child(metric(
                "GPU power",
                " W",
                0,
                &|r| r.summary.as_ref().and_then(|s| s.mean.avg_gpu_w),
                AMBER,
            ))
            .child(metric(
                "FPS per watt",
                "",
                2,
                &|r| r.summary.as_ref().and_then(|s| s.mean.fps_per_w),
                mint(),
            ))
    }

    fn render_frame_chart(&mut self, session: &BenchSession, cx: &mut Context<Self>) -> Div {
        let with_runs: Vec<(usize, &ProfileResult)> = session
            .results
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.runs.is_empty())
            .collect();
        let mut out = div().flex().flex_col();
        if with_runs.is_empty() {
            return out;
        }
        let pick = with_runs
            .iter()
            .find(|(i, _)| *i == self.bench.chart_profile)
            .copied()
            .unwrap_or(with_runs[0]);
        let run_id = pick.1.runs[0].run_id.clone();
        let cached =
            matches!(&self.bench.chart_cache, Some((s, r, _)) if *s == session.id && *r == run_id);
        if !cached {
            let session_id = session.id.clone();
            self.bench.chart_cache = Some((session_id.clone(), run_id.clone(), Vec::new()));
            let core = self.core.clone();
            let task = cx.background_spawn(async move {
                let samples = core.benchmark_run_samples(&session_id, &run_id);
                (session_id, run_id, samples)
            });
            cx.spawn(async move |this, cx| {
                let (session_id, run_id, result) = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some((s, r, frames)) = &mut this.bench.chart_cache
                        && *s == session_id
                        && *r == run_id
                    {
                        match result {
                            Some(samples) => *frames = samples.frames,
                            None => {
                                this.toast_error = Some("Could not load the frame chart.".into())
                            }
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let frames = self
            .bench
            .chart_cache
            .as_ref()
            .map(|(_, _, f)| f.as_slice())
            .unwrap_or_default();
        let env = frame_envelope(frames, FRAME_CHART_COLUMNS);
        let top = env
            .iter()
            .map(|(_, hi)| *hi)
            .fold(0.0f32, f32::max)
            .max(1.0)
            * 1.1;

        let mut picker = div().flex().flex_wrap().gap(px(6.));
        for (i, r) in &with_runs {
            let i = *i;
            picker = picker.child(chip(
                ("bench-chart", i),
                r.profile.name.clone(),
                i == pick.0,
                cx.listener(move |this, _, _, cx| {
                    this.bench.chart_profile = i;
                    cx.notify();
                }),
            ));
        }
        let mut bars = div()
            .flex()
            .items_end()
            .gap(px(1.))
            .h(px(FRAME_CHART_HEIGHT))
            .px(px(2.));
        for (lo, hi) in &env {
            let h_hi = (hi / top * FRAME_CHART_HEIGHT).max(1.0);
            let h_lo = (lo / top * FRAME_CHART_HEIGHT).clamp(0.0, h_hi);
            bars = bars.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(div().h(px(h_hi - h_lo)).bg(ca(cyan(), 0.9)).rounded(px(1.)))
                    .child(div().h(px(h_lo))),
            );
        }
        out = out
            .child(section_label_with(
                "Frame times",
                format!("Run 1 · {} frames · peak {:.1} ms", frames.len(), top / 1.1),
            ))
            .child(
                group()
                    .p(px(12.))
                    .gap(px(10.))
                    .child(picker)
                    .child(bars)
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(faint()))
                            .child("Each column shows the fastest and slowest frame in its slice, so single spikes stay visible."),
                    ),
            );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_bar_moves_during_a_run_and_never_goes_back() {
        let mut p = BenchProgress {
            total_runs: 2,
            ..Default::default()
        };
        let measuring = |phase, elapsed_s, total_s| BenchStep::Measuring {
            phase,
            elapsed_s,
            total_s,
        };
        let mut last = 0.;
        for (done, step) in [
            (0, BenchStep::Applying),
            (
                0,
                BenchStep::WarmingUp {
                    elapsed_s: 20,
                    max_s: 35,
                },
            ),
            (0, measuring(1, 0, 20)),
            (0, measuring(1, 20, 20)),
            (0, measuring(2, 30, 45)),
            (0, BenchStep::Checking),
            (1, BenchStep::Applying),
            (1, measuring(2, 45, 45)),
            (2, BenchStep::Restoring),
        ] {
            p.completed_runs = done;
            p.step = step;
            let now = run_fraction(&p);
            assert!((last..=1.).contains(&now), "{now} after {last}");
            last = now;
        }
        assert_eq!(last, 1.);
        p.total_runs = 0;
        assert_eq!(run_fraction(&p), 0.);
    }

    #[test]
    fn envelope_keeps_single_spikes() {
        let mut frames: Vec<FrameSample> = (0..1_000)
            .map(|i| FrameSample {
                t_ms: f64::from(i) * 4.0,
                frametime_ms: 4.0,
            })
            .collect();
        frames[517].frametime_ms = 40.0;
        let env = frame_envelope(&frames, 100);
        assert_eq!(env.len(), 100);
        assert!(env.iter().any(|(_, hi)| (*hi - 40.0).abs() < f32::EPSILON));
        assert!(env.iter().all(|(lo, _)| (*lo - 4.0).abs() < f32::EPSILON));
    }

    #[test]
    fn session_time_uses_local_pc_time_with_utc_fallback() {
        assert_eq!(format_utc_time(1_796_906_096), "2026-12-10 12:34 UTC");
        let local = millivolt_bench_time(1_796_906_096);
        assert_eq!(local.len(), 16, "expected YYYY-MM-DD HH:MM, got {local}");
        assert!(!local.ends_with("UTC"));
        assert!(local.starts_with("2026-12-"));
    }
}

#[cfg(test)]
mod workload_defaults {
    use super::*;
    #[test]
    fn tuning_only_temporarily_overrides_game_capture() {
        let form = BenchForm {
            mode: BenchMode::GameCapture,
            ..Default::default()
        };
        assert_eq!(form.effective_mode(true), BenchMode::Workload);
        assert_eq!(form.effective_mode(false), BenchMode::GameCapture);
    }

    #[test]
    fn new_forms_start_with_cold_current() {
        let bench = BenchForm::default();
        assert_eq!(bench.mode, BenchMode::Workload);
        assert_eq!(bench.scene, WorkloadScene::ColdCurrentVisible);
        assert_eq!(
            crate::stress::StressForm::new(vec![]).scene,
            WorkloadScene::ColdCurrentVisible
        );
    }
}
