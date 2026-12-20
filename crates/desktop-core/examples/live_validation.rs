//! Development-only M12 live validation runner. Never shipped.
//!
//! Drives the same desktop backend as the app, so Auto-tune runs, benchmarks and stress tests
//! land in the app's own history. Quit the desktop app first: only one backend may run jobs.
//! Every step can reset the graphics driver on purpose and needs the maintainer's go-ahead.
//!
//! ```text
//! cargo run --release -p millivolt-desktop-core --example live_validation -- <out-dir> <step>...
//! ```
//!
//! Steps, in the order of the archived v1.2.0 run sheet (`docs/planning/v1.2.0/release-validation.md`):
//! `m13` one supervised default search with no automatic resume. Only clear a newly archived completion.
//! `b1` all goals, default search; `b2` and `b3` all goals, Adaptive search (fresh, then with
//! history); `b4` Efficiency only, Adaptive; `b5` like `b4` with a session profile applied
//! first, which must come back afterwards; `d-start` quits abruptly during a trial and
//! `d-resume` recovers it in a new process; `a` benchmarks Stock against the newest three-goal
//! Adaptive results (five rounds); `c` runs a 60-minute stress test per distinct result of that
//! run; `c-early` does the same for the newest three-goal run of either search, Balanced and
//! Performance only, and `c-efficiency` for its Efficiency result; `final` leaves the card at Stock.
//!
//! `ab-stock` (20 s at Stock) and `ab-790` (790 mV / 2737 MHz, at most 150 s) compare driver
//! recovery between workloads: the runner uses the `millivolt-bench.exe` beside it.
//!
//! `MILLIVOLT_MOCK=1` makes a dry run against the mock service. Writes `events.jsonl` (one line per observation) and `runner.log` (backend tracing).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use millivolt_desktop_core::core::{
    AppCore, AppCoreConfig, AutoTuneDecision, AutoTuneGoal, AutoTuneRecord, AutoTuneState,
    CoreEvent, stock_profile,
};
use millivolt_shared::{
    ActiveTuningState, ApplyMode, BenchMode, BenchQueueDefinition, CurveSpec, ProfileId,
    ServiceState, StressDefinition, TuningProfile, WorkloadPreset, WorkloadScene,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::{Receiver, error::RecvError};

/// How often a paused search is resumed before the step gives up.
const MAX_RESUMES: u32 = 2;
/// Wait before `d-start` quits, so the interruption lands inside a trial.
const INTERRUPT_AFTER_S: u64 = 300;

struct Run {
    core: Arc<AppCore>,
    rx: Receiver<CoreEvent>,
    events: Mutex<File>,
    /// Searches restarted because a component update blocked their start.
    component_retries: u32,
}

fn unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Run {
    fn log(&self, step: &str, what: &str, data: Value) {
        let line = json!({ "unix_s": unix_s(), "step": step, "event": what, "data": data });
        println!("{line}");
        if let Ok(mut file) = self.events.lock() {
            let _ = writeln!(file, "{line}");
        }
    }

    /// Blocks on backend events until `check` returns a value.
    fn wait<T>(&mut self, mut check: impl FnMut(&AppCore) -> Option<T>) -> T {
        loop {
            if let Some(value) = check(&self.core) {
                return value;
            }
            match self.rx.blocking_recv() {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => panic!("the backend stopped sending events"),
            }
        }
    }

    fn service(&mut self) -> ServiceState {
        self.wait(|core| core.snapshot().service_state)
    }

    /// The service state the backend last polled (about once a second).
    fn service_summary(&self) -> Value {
        let Some(s) = self.core.snapshot().service_state else {
            return Value::Null;
        };
        json!({
            "active_tuning": format!("{:?}", s.active_tuning),
            "safety": format!("{:?}", s.safety),
            "driver_resets_24h": s.driver_resets_24h,
            "last_driver_reset_unix_s": s.last_driver_reset_unix_s,
            "daily_paused": s.daily_paused,
            "daily_profile": s.daily_profile.as_ref().map(|p| p.id.as_str().to_owned()),
        })
    }

    /// No job runs and the service accepts a new one (no component update in progress).
    fn idle(&mut self) {
        self.wait(|core| {
            let service_ready = core.snapshot().service_state.is_some_and(|s| {
                !millivolt_shared::components::blocks_gpu_tests(s.component_activity.as_ref())
            });
            (!core.bench_running() && service_ready).then_some(())
        });
    }

    /// Waits for the backend's startup recovery of a saved search. A checkpoint that recovery
    /// never picks up (for example a corrupt file) stops the wait after two minutes.
    fn settle_startup(&mut self) -> AutoTuneState {
        let checkpoint = std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("Millivolt/benchmarks/auto-tune.json"));
        let started = Instant::now();
        self.idle();
        self.wait(|core| {
            let state = core.auto_tune_state();
            let settled = !core.bench_running()
                && match state {
                    AutoTuneState::Paused { .. }
                    | AutoTuneState::Error { .. }
                    | AutoTuneState::Finished { .. } => true,
                    AutoTuneState::Idle => {
                        !checkpoint.as_ref().is_some_and(|p| p.is_file())
                            || started.elapsed().as_secs() >= 120
                    }
                    _ => false,
                };
            settled.then_some(state)
        })
    }

    /// One Auto-tune search, resumed at most [`MAX_RESUMES`] times. Returns the archived run.
    fn auto_tune(
        &mut self,
        step: &str,
        goals: Vec<AutoTuneGoal>,
        adaptive: bool,
        resume: bool,
        quit_after_s: Option<u64>,
    ) -> Option<AutoTuneRecord> {
        self.idle();
        let known: Vec<String> = self
            .core
            .auto_tune_history()
            .into_iter()
            .map(|r| r.id)
            .collect();
        let before = self.service_summary();
        self.log(
            step,
            "start",
            json!({ "goals": format!("{goals:?}"), "adaptive": adaptive, "resume": resume, "service": before }),
        );
        let started = Instant::now();
        let mut attempts = 0;
        let begun = loop {
            let begun = if resume {
                self.core.resume_auto_tune()
            } else {
                self.core.start_auto_tune(goals.clone(), adaptive)
            };
            // A component check can start between the idle check and the start.
            let retry = matches!(&begun, Err(e) if e.contains("component update"));
            if !retry || attempts >= 5 {
                break begun;
            }
            attempts += 1;
            self.log(step, "waiting for a component update", Value::Null);
            self.idle();
        };
        if let Err(err) = begun {
            self.log(step, "refused", json!({ "error": err }));
            return None;
        }
        let mut blocked = false;
        let mut last_trial = String::new();
        let mut verified = 0usize;
        let mut resumes = 0;
        loop {
            let state = self.wait(|core| {
                let state = core.auto_tune_state();
                let done = !core.bench_running()
                    && matches!(
                        state,
                        AutoTuneState::Finished { .. }
                            | AutoTuneState::Error { .. }
                            | AutoTuneState::Paused { .. }
                            | AutoTuneState::Idle
                    );
                let progress = match &state {
                    AutoTuneState::Running {
                        verified: v, trial, ..
                    } => v.len() != verified || format!("{trial:?}") != last_trial,
                    _ => false,
                };
                let quit = quit_after_s.is_some_and(|s| {
                    started.elapsed().as_secs() >= s
                        && matches!(state, AutoTuneState::Running { trial: Some(_), .. })
                });
                (done || progress || quit).then_some(state)
            });
            let elapsed_s = started.elapsed().as_secs();
            match &state {
                AutoTuneState::Running {
                    verified: v, trial, ..
                } => {
                    if quit_after_s.is_some_and(|s| elapsed_s >= s) && trial.is_some() {
                        self.log(
                            step,
                            "quitting during a trial",
                            json!({ "elapsed_s": elapsed_s, "trial": format!("{trial:?}") }),
                        );
                        // Abrupt, like a crash: no backend shutdown.
                        std::process::exit(3);
                    }
                    if v.len() != verified {
                        verified = v.len();
                        self.log(
                            step,
                            "verified",
                            json!({ "elapsed_s": elapsed_s, "count": verified, "latest": format!("{:?}", v.last()) }),
                        );
                    }
                    let trial = format!("{trial:?}");
                    if trial != last_trial {
                        last_trial = trial;
                        self.log(
                            step,
                            "trial",
                            json!({ "elapsed_s": elapsed_s, "trial": last_trial }),
                        );
                    }
                }
                AutoTuneState::Paused { reason, next, .. } => {
                    self.log(
                        step,
                        "paused",
                        json!({ "elapsed_s": elapsed_s, "reason": reason, "next": format!("{next:?}"), "service": self.service_summary() }),
                    );
                    if step == "m13" || resumes >= MAX_RESUMES {
                        break;
                    }
                    resumes += 1;
                    if let Err(err) = self.core.resume_auto_tune() {
                        self.log(step, "resume refused", json!({ "error": err }));
                        break;
                    }
                }
                AutoTuneState::Finished { result } => {
                    let kind = match result {
                        AutoTuneDecision::Recommend { results, .. } => {
                            format!("{} results", results.len())
                        }
                        other => format!("{other:?}"),
                    };
                    self.log(
                        step,
                        "finished",
                        json!({ "elapsed_s": elapsed_s, "result": kind }),
                    );
                    break;
                }
                AutoTuneState::Error { message, saved } => {
                    blocked = message.contains("component update");
                    self.log(
                        step,
                        "error",
                        json!({ "elapsed_s": elapsed_s, "message": message, "saved": saved }),
                    );
                    break;
                }
                AutoTuneState::Idle | AutoTuneState::Preparing => {
                    self.log(step, "idle", json!({ "elapsed_s": elapsed_s }));
                    break;
                }
            }
        }
        let record = self
            .core
            .auto_tune_history()
            .into_iter()
            .find(|r| !known.contains(&r.id));
        if let Some(record) = &record {
            self.log(
                step,
                "archived",
                serde_json::to_value(record).unwrap_or(Value::Null),
            );
        }
        // Clear the checkpoint so the next step starts fresh. The result is already archived.
        let archived_completion = record.is_some()
            && matches!(self.core.auto_tune_state(), AutoTuneState::Finished { .. });
        if (step != "m13" || archived_completion) && self.core.discard_auto_tune().is_ok() {
            self.wait(|core| {
                (!core.bench_running()
                    && !matches!(core.auto_tune_state(), AutoTuneState::Preparing))
                .then_some(())
            });
        }
        if step != "m13" && blocked && self.component_retries < 5 {
            self.component_retries += 1;
            self.idle();
            return self.auto_tune(step, goals, adaptive, resume, quit_after_s);
        }
        let after = self.service_summary();
        self.log(
            step,
            "end",
            json!({ "elapsed_s": started.elapsed().as_secs(), "state": format!("{:?}", self.core.auto_tune_state()), "service": after }),
        );
        record
    }

    /// The newest archived run that searched all three goals with Adaptive search.
    /// Each result gets its own id (`m12-1`, ...): every Auto-tune result is named `auto-tune`,
    /// and a benchmark queue refuses a repeated id.
    fn newest_three_goal_results(&self) -> Vec<TuningProfile> {
        self.newest_results(true, |_| true)
    }

    /// Results of the newest three-goal run of either search whose goals pass `keep`.
    fn newest_results(
        &self,
        adaptive: bool,
        keep: impl Fn(&[AutoTuneGoal]) -> bool,
    ) -> Vec<TuningProfile> {
        self.core
            .auto_tune_history()
            .into_iter()
            .find(|r| {
                r.results.iter().flat_map(|x| &x.goals).count() == 3
                    && (!adaptive
                        || r.results
                            .iter()
                            .all(|x| matches!(x.profile.curve, CurveSpec::AdaptiveV1 { .. })))
            })
            .map(|r| {
                r.results
                    .into_iter()
                    .enumerate()
                    .filter(|(_, x)| keep(&x.goals))
                    .filter_map(|(i, x)| {
                        let mut profile = x.profile;
                        profile.id = ProfileId::new(format!("m12-{}", i + 1)).ok()?;
                        profile.name = format!("M12 {:?}", x.goals);
                        Some(profile)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn benchmark(&mut self, step: &str, profiles: Vec<TuningProfile>) {
        self.idle();
        let def = BenchQueueDefinition {
            mode: BenchMode::Workload,
            profiles,
            runs_per_profile: 5,
            capture_s: None,
            workload: WorkloadPreset::Standard,
            scene: WorkloadScene::ColdCurrent,
        };
        self.log(
            step,
            "start",
            json!({ "profiles": def.profiles.iter().map(|p| p.id.as_str().to_owned()).collect::<Vec<_>>(), "service": self.service_summary() }),
        );
        let started = Instant::now();
        if let Err(err) = self.core.start_benchmark(def) {
            self.log(step, "refused", json!({ "error": err }));
            return;
        }
        self.idle();
        let session = self.core.benchmark_sessions().into_iter().next();
        self.log(
            step,
            "end",
            json!({ "elapsed_s": started.elapsed().as_secs(), "session": serde_json::to_value(&session).unwrap_or(Value::Null), "service": self.service_summary() }),
        );
    }

    fn stress(&mut self, step: &str, profile: TuningProfile) {
        self.idle();
        let id = profile.id.as_str().to_owned();
        self.log(
            step,
            "start",
            json!({ "profile": id, "service": self.service_summary() }),
        );
        let started = Instant::now();
        if let Err(err) = self.core.start_stress_test(StressDefinition {
            profile,
            minutes: 60,
            scene: WorkloadScene::ColdCurrent,
        }) {
            self.log(step, "refused", json!({ "error": err }));
            return;
        }
        self.idle();
        let record = self.core.stress_results().into_iter().next();
        self.log(
            step,
            "end",
            json!({ "elapsed_s": started.elapsed().as_secs(), "record": serde_json::to_value(&record).unwrap_or(Value::Null), "service": self.service_summary() }),
        );
    }

    /// A stress test of `profile` that is stopped after `max_s` seconds if it still runs.
    /// Driver recovery A/B: which workload `millivolt-bench.exe` beside this runner is used.
    fn stress_for(
        &mut self,
        step: &str,
        profile: TuningProfile,
        max_s: u64,
        scene: WorkloadScene,
        hide: bool,
    ) {
        self.idle();
        self.log(
            step,
            "start",
            json!({ "profile": format!("{:?}", profile.curve), "service": self.service_summary() }),
        );
        let started = Instant::now();
        if let Err(err) = self.core.start_stress_test(StressDefinition {
            profile,
            minutes: 10,
            scene,
        }) {
            self.log(step, "refused", json!({ "error": err }));
            return;
        }
        if hide {
            // Hide the Cold Current window as soon as it exists, before the load starts.
            let shown = self.wait(|core| {
                if !core.bench_running() {
                    Some(false)
                } else {
                    core.workload_window().map(|_| true)
                }
            });
            let hidden = shown && self.core.set_workload_window_visible(false);
            self.log(
                step,
                "window hidden",
                json!({ "ok": hidden, "after_ms": started.elapsed().as_millis() as u64 }),
            );
        }
        let finished = self.wait(|core| {
            if !core.bench_running() {
                Some(true)
            } else if started.elapsed().as_secs() >= max_s {
                Some(false)
            } else {
                None
            }
        });
        if !finished {
            let stopped = self.core.abort_benchmark_and_wait();
            self.log(step, "stopped", json!({ "ok": stopped }));
        }
        self.idle();
        let record = self.core.stress_results().into_iter().next();
        self.log(
            step,
            "end",
            json!({ "elapsed_s": started.elapsed().as_secs(), "record": serde_json::to_value(&record).unwrap_or(Value::Null), "service": self.service_summary() }),
        );
    }

    fn at_stock(&mut self, step: &str) {
        self.idle();
        if self.service().active_tuning != ActiveTuningState::Stock {
            // Session Stock keeps the everyday choice as it was (no pause).
            let result = self.core.apply_profile(stock_profile(), ApplyMode::Session);
            self.log(
                step,
                "returned to Stock",
                json!({ "ok": result.is_ok(), "error": result.err().map(|e| e.to_string()) }),
            );
        }
        let service = self.service_summary();
        self.log(step, "final", json!({ "service": service }));
    }
}

fn init_tracing(dir: &Path) {
    if let Ok(file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("runner.log"))
    {
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .with_env_filter("info")
            .try_init();
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(
        args.next()
            .expect("usage: live_validation <out-dir> <step>..."),
    );
    let steps: Vec<String> = args.collect();
    fs::create_dir_all(&dir).expect("output folder");
    init_tracing(&dir);
    let events = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .expect("events file");

    // `MILLIVOLT_MOCK=1` runs against the mock service and data folder, for a dry run.
    let mut config = AppCoreConfig::production(std::env::var_os("MILLIVOLT_MOCK").is_some());
    // The telemetry hub and service poller start only with the overlay or hotkeys enabled.
    // Keep the overlay off and the hotkeys on: the desktop app is closed while this runs.
    config.enable_overlay_process = false;
    let core = AppCore::new(config);
    let rx = core.subscribe();
    // Diagnostics: the backend's GPU readings, at most one line per 5 s, in `telemetry.jsonl`.
    // A gap between lines means the telemetry worker stopped publishing.
    {
        let mut readings = core.subscribe();
        let path = dir.join("telemetry.jsonl");
        std::thread::spawn(move || {
            let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
                return;
            };
            let mut last = 0u64;
            loop {
                match readings.blocking_recv() {
                    Ok(CoreEvent::Telemetry(snap)) => {
                        let now = unix_s();
                        if now >= last + 5 {
                            last = now;
                            let g = &snap.gpu;
                            let _ = writeln!(
                                file,
                                "{}",
                                json!({ "unix_s": now, "name": g.name, "temp_c": g.temp_c, "clock_mhz": g.clock_mhz, "power_w": g.power_w, "usage_pct": g.usage_pct })
                            );
                        }
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
    }
    let mut run = Run {
        core,
        rx,
        events: Mutex::new(events),
        component_retries: 0,
    };
    let all = || {
        vec![
            AutoTuneGoal::Efficiency,
            AutoTuneGoal::Balanced,
            AutoTuneGoal::Performance,
        ]
    };
    // Startup recovery runs in the background. Starting a step before it settles is refused.
    let startup = run.settle_startup();
    run.log(
        "startup",
        "recovery settled",
        json!({ "state": format!("{startup:?}"), "service": run.service_summary() }),
    );
    if steps.first().map(String::as_str) != Some("d-resume")
        && !matches!(startup, AutoTuneState::Idle)
    {
        if steps.iter().any(|s| s == "m13") {
            run.log("startup", "existing search preserved", Value::Null);
            run.core.shutdown();
            return;
        }
        // A search left over from an earlier attempt. Its results are already archived.
        let discarded = run.core.discard_auto_tune();
        run.log(
            "startup",
            "discarded leftover search",
            json!({ "ok": discarded.is_ok() }),
        );
        if discarded.is_ok() {
            run.wait(|core| {
                (!core.bench_running()
                    && !matches!(core.auto_tune_state(), AutoTuneState::Preparing))
                .then_some(())
            });
        }
    }
    for step in &steps {
        let step = step.as_str();
        match step {
            "b1" | "m13" => {
                run.auto_tune(step, all(), false, false, None);
            }
            "b2" | "b3" => {
                run.auto_tune(step, all(), true, false, None);
            }
            "b4" => {
                run.auto_tune(step, vec![AutoTuneGoal::Efficiency], true, false, None);
            }
            "b5" => {
                let Some(initial) = run
                    .core
                    .auto_tune_history()
                    .into_iter()
                    .flat_map(|r| r.results)
                    .find(|r| r.goals.contains(&AutoTuneGoal::Efficiency))
                    .map(|r| r.profile)
                else {
                    run.log(step, "skipped", json!({ "reason": "no Efficiency result" }));
                    continue;
                };
                run.idle();
                let applied = run.core.apply_profile(initial.clone(), ApplyMode::Session);
                run.log(
                    step,
                    "initial profile",
                    json!({ "profile": initial.id.as_str(), "ok": applied.is_ok() }),
                );
                run.auto_tune(step, vec![AutoTuneGoal::Efficiency], true, false, None);
                let restored = matches!(
                    run.service().active_tuning,
                    ActiveTuningState::SessionActive { ref profile_id } if *profile_id == initial.id
                );
                run.log(step, "initial profile restored", json!({ "ok": restored }));
                run.at_stock(step);
            }
            "d-start" => {
                run.auto_tune(
                    step,
                    vec![AutoTuneGoal::Efficiency],
                    true,
                    false,
                    Some(INTERRUPT_AFTER_S),
                );
            }
            "d-resume" => {
                // The new backend found the checkpoint and recovered it at startup.
                let recovered = startup.clone();
                let service = run.service_summary();
                run.log(
                    step,
                    "recovered",
                    json!({ "state": format!("{recovered:?}"), "service": service }),
                );
                if matches!(recovered, AutoTuneState::Paused { .. }) {
                    run.auto_tune(step, Vec::new(), true, true, None);
                }
            }
            "a" => {
                let profiles = run.newest_three_goal_results();
                run.benchmark(step, profiles);
            }
            "c" => {
                for profile in run.newest_three_goal_results() {
                    run.stress(step, profile);
                }
            }
            // Run C for the newest three-goal run of either search, limited to the results whose
            // verification may end after three minutes (Balanced and Performance).
            "c-early" => {
                let early =
                    |goals: &[AutoTuneGoal]| goals.iter().any(|g| *g != AutoTuneGoal::Efficiency);
                for profile in run.newest_results(false, early) {
                    run.stress(step, profile);
                }
            }
            // Run C for the newest three-goal run's Efficiency result, the closest to a failure.
            "c-efficiency" => {
                let efficiency = |goals: &[AutoTuneGoal]| goals.contains(&AutoTuneGoal::Efficiency);
                for profile in run.newest_results(false, efficiency) {
                    run.stress(step, profile);
                }
            }
            // Smoke test of the workload beside this runner, at Stock, for 20 s.
            "ab-stock" => {
                run.stress_for(step, stock_profile(), 20, WorkloadScene::ColdCurrent, false)
            }
            // The known failing point. Stopped after 150 s if it holds.
            // `ab-790-visible` shows the Cold Current window instead, and `ab-790-hidden` shows it
            // and hides it at once. `-hidden` and `-lit` (background) keep the displays on.
            "ab-790" | "ab-790-visible" | "ab-790-hidden" | "ab-790-lit" => {
                let profile = TuningProfile {
                    id: ProfileId::new("ab-790".to_owned()).expect("valid id"),
                    name: "A/B 790 mV".into(),
                    description: String::new(),
                    gpu: Default::default(),
                    curve: CurveSpec::Custom {
                        max_mv: 790,
                        mhz_at_max: Some(2737),
                    },
                    memory: Default::default(),
                };
                let scene = if matches!(step, "ab-790" | "ab-790-lit") {
                    WorkloadScene::ColdCurrent
                } else {
                    WorkloadScene::ColdCurrentVisible
                };
                let _displays = matches!(step, "ab-790-hidden" | "ab-790-lit")
                    .then(|| {
                        millivolt_win32::power::PowerRequest::new("Millivolt A/B test", true).ok()
                    })
                    .flatten();
                run.stress_for(step, profile, 150, scene, step == "ab-790-hidden");
            }
            "final" => run.at_stock(step),
            other => run.log(other, "unknown step", Value::Null),
        }
    }
    run.core.shutdown();
}
