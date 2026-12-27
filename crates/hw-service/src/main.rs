#![forbid(unsafe_code)]

//! Entry point for `millivolt-hw-service.exe`.
//!
//! Runs as a Windows `LocalSystem` service by default, or in foreground `--console` mode for local dev.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use millivolt_hw_service::components::deps::{
    ComponentDeps, PawnIoDependants, ProcessInstallerRunner, SidecarTunerSmoke, WinAuthenticode,
    WinHttpFetcher, WinProtectedFs, WinSystemProbe,
};
use millivolt_hw_service::components::download::sha256_file;
use millivolt_hw_service::components::{ComponentManagerConfig, RealComponentManager};
use millivolt_hw_service::cpu_sensors::PawnIoCpuSensorReader;
use millivolt_hw_service::engine::ServiceEngine;
use millivolt_hw_service::frame_capture::{
    FrameCaptures, PresentMonConsole, stop_leftover_session,
};
use millivolt_hw_service::server::run_pipe_server;
use millivolt_hw_service::storage::StateStorage;
use millivolt_shared::{
    Clock, ComponentManager, DisplayReloadSource, GpuSelector, GpuTuner, MockAclVerifier,
    MockComponentManager, MockPrivilegedCpuReader, MockTdrEvents, MockTuner, PIPE_NAME,
    SERVICE_NAME, StorageAclVerifier, StorageHealth, TdrEventSource,
};
use millivolt_tuner::{
    ExecutionMode, PINNED_TUNER_SHA256, PINNED_TUNER_VERSION, SidecarTuner, SidecarTunerConfig,
    TUNER_EXE_NAME, resolve_active_tuner, tuner_exe_path,
};
use millivolt_win32::acl::{
    apply_protected_dacl, create_protected_dir_all, prepare_storage_root, verify_storage_paths,
};
use millivolt_win32::display_reload::DisplayReloadWatcher;
use millivolt_win32::power::WindowsClock;
use millivolt_win32::process::current_session_id;
use millivolt_win32::service::{ServiceControlEvent, run_windows_service};
use millivolt_win32::tdr::RecoverableTdrWatcher;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Parser, Debug)]
#[command(
    name = "millivolt-hw-service",
    version,
    about = "Millivolt privileged hardware service"
)]
struct Args {
    /// Run in foreground console mode instead of attaching to Windows SCM.
    #[arg(long)]
    console: bool,

    /// Protected storage root directory (default: %ProgramData%\Millivolt).
    #[arg(long)]
    storage_root: Option<PathBuf>,

    /// Named pipe path (default: \\.\pipe\Millivolt.Service).
    #[arg(long, default_value = PIPE_NAME)]
    pipe: String,

    /// Use deterministic mock tuner and mock ACL verifier (console dev mode only).
    #[arg(long)]
    mock: bool,

    /// Force retargeted SYSTEM token execution in the active console session instead of direct Session 0.
    #[arg(long)]
    force_retargeted_session: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Installer/uninstaller steps (run elevated by the installer).
    Setup {
        #[arg(value_enum)]
        step: SetupStep,
        /// With `remove-data`: keep `logs\`.
        #[arg(long)]
        keep_logs: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SetupStep {
    /// Create `%ProgramData%\Millivolt` with the protected DACL and stage the bundled tuner.
    Storage,
    /// Reset the GPU to stock with the active vetted tuner and remove any upstream logon task.
    PreUninstall,
    /// Delete `%ProgramData%\Millivolt` (optionally keeping `logs\`).
    RemoveData,
}

/// Subdirectories of the storage root created by `setup storage`.
const STORAGE_SUBDIRS: [&str; 5] = ["state", "tuner", "pawnio-modules", "downloads", "logs"];

struct RealAclVerifier {
    storage_root: PathBuf,
}

impl StorageAclVerifier for RealAclVerifier {
    fn verify_storage_health(&self) -> StorageHealth {
        let state_dir = self.storage_root.join("state");
        let tuner_dir = self.storage_root.join("tuner");
        let downloads_dir = self.storage_root.join("downloads");
        // The active tuner can change after a vetted update, so resolve it on every check.
        let tuner_exe = resolve_active_tuner(&self.storage_root).exe;
        let mut paths: Vec<&Path> = vec![&state_dir, &tuner_dir];
        if downloads_dir.exists() {
            paths.push(&downloads_dir);
        }
        if tuner_exe.exists() {
            paths.push(&tuner_exe);
        }
        verify_storage_paths(&self.storage_root, &paths)
    }
}

/// Directory of the running executable (holds the installer-bundled manifest and tuner).
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn build_component_manager(
    storage_root: &Path,
    clock: Arc<WindowsClock>,
    cpu_reader: Arc<PawnIoCpuSensorReader<WindowsClock>>,
) -> Arc<dyn ComponentManager> {
    let deps = ComponentDeps {
        http: Arc::new(WinHttpFetcher),
        authenticode: Arc::new(WinAuthenticode),
        installer: Arc::new(ProcessInstallerRunner),
        probe: Arc::new(WinSystemProbe),
        dependants: Arc::new(PawnIoDependants { reader: cpu_reader }),
        tuner_smoke: Arc::new(SidecarTunerSmoke {
            storage_root: storage_root.to_path_buf(),
        }),
        fs: Arc::new(WinProtectedFs),
        clock,
    };
    let cfg = ComponentManagerConfig::production(storage_root.to_path_buf(), exe_dir());
    Arc::new(RealComponentManager::new(cfg, deps))
}

/// Frame capture for games on a virtual display. Also clears a trace session that a service
/// which didn't stop cleanly left running.
fn build_frame_captures(storage_root: &Path) -> Arc<FrameCaptures> {
    stop_leftover_session();
    Arc::new(FrameCaptures::new(Arc::new(PresentMonConsole::new(
        storage_root.to_path_buf(),
    ))))
}

fn build_tuner_config(storage_root: &Path, force_retargeted: bool) -> SidecarTunerConfig {
    let mut cfg = SidecarTunerConfig::default_for_storage(storage_root);
    if force_retargeted {
        cfg.execution_mode = ExecutionMode::RetargetedConsoleSessionOnly;
    }
    cfg
}

// ---------------------------------------------------------------------------
// Installer steps
// ---------------------------------------------------------------------------

fn setup_storage(root: &Path) -> Result<()> {
    prepare_storage_root(root)?;
    for sub in STORAGE_SUBDIRS {
        create_protected_dir_all(root, &root.join(sub))?;
    }
    info!(root = %root.display(), "protected storage ready");

    // Stage the installer-bundled tuner (pinned version + hash) as the fallback binary.
    let Some(src) = exe_dir().map(|d| d.join(TUNER_EXE_NAME)) else {
        return Ok(());
    };
    if !src.is_file() {
        warn!(path = %src.display(), "no bundled tuner next to the service; skipping");
        return Ok(());
    }
    let actual = sha256_file(&src).map_err(anyhow::Error::msg)?;
    if actual != PINNED_TUNER_SHA256 {
        anyhow::bail!(
            "bundled tuner hash {actual} does not match the pinned {PINNED_TUNER_SHA256}"
        );
    }
    let dest = tuner_exe_path(root, PINNED_TUNER_VERSION);
    if sha256_file(&dest).is_ok_and(|h| h == PINNED_TUNER_SHA256) {
        apply_protected_dacl(&dest)?;
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        create_protected_dir_all(root, dir)?;
    }
    millivolt_hw_service::components::copy_atomic(&src, &dest).map_err(anyhow::Error::msg)?;
    apply_protected_dacl(&dest)?;
    info!(dest = %dest.display(), "staged bundled simple-nvidia-undervolt {PINNED_TUNER_VERSION}");
    Ok(())
}

/// Returns `Ok(false)` when the GPU could not be confirmed at stock (uninstall continues).
fn setup_pre_uninstall(root: &Path) -> Result<bool> {
    let tuner = SidecarTuner::new(build_tuner_config(root, false));
    let reset_ok =
        match millivolt_hw_service::engine::reset_and_confirm(&tuner, GpuSelector::Index(0)) {
            Ok(_) => {
                info!("GPU reset to stock");
                true
            }
            Err(e) => {
                warn!(error = %e, "could not reset the GPU to stock during uninstall");
                false
            }
        };
    match tuner.cleanup_legacy_logon_task() {
        Ok(true) => info!("removed upstream simple-nvidia-undervolt logon task"),
        Ok(false) => {}
        Err(e) => warn!(error = %e, "could not remove the upstream logon task"),
    }
    Ok(reset_ok)
}

/// Delete the storage tree without following reparse points.
fn remove_tree_no_follow(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // Remove the link itself, never its target.
        return std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            remove_tree_no_follow(&entry?.path())?;
        }
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn setup_remove_data(root: &Path, keep_logs: bool) -> Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return Ok(());
    };
    // A root that is itself a link holds no data of ours: only the link goes.
    if keep_logs && !meta.file_type().is_symlink() {
        for entry in std::fs::read_dir(root)? {
            let path = entry?.path();
            if path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("logs"))
            {
                continue;
            }
            remove_tree_no_follow(&path)?;
        }
    } else {
        remove_tree_no_follow(root)?;
    }
    Ok(())
}

fn run_setup(step: SetupStep, root: &Path, keep_logs: bool) -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::new("info"))
        .try_init();
    match step {
        SetupStep::Storage => setup_storage(root),
        SetupStep::PreUninstall => {
            if setup_pre_uninstall(root)? {
                Ok(())
            } else {
                // Distinct exit code so the uninstaller can tell the user to restart.
                std::process::exit(2);
            }
        }
        SetupStep::RemoveData => setup_remove_data(root, keep_logs),
    }
}

fn default_storage_root() -> PathBuf {
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    program_data.join("Millivolt")
}

fn init_logging(
    log_dir: &Path,
    echo_stderr: bool,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let _ = std::fs::create_dir_all(log_dir);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let file_appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("hw-service.log")
        // Two weeks of daily files; older ones are deleted at start and at each rollover.
        .max_log_files(14)
        .build(log_dir)
        .ok()?;
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(move || millivolt_shared::log_privacy::LogWriter(non_blocking.clone()));

    if echo_stderr {
        let stderr_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .with(stderr_layer)
            .try_init();
    } else {
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .try_init();
    }
    Some(guard)
}

fn run_engine_loop<T, C, A, E>(
    engine: Arc<Mutex<ServiceEngine<T, C, A, E>>>,
    pipe_name: String,
    ctrl_rx: mpsc::Receiver<ServiceControlEvent>,
    on_stopping: impl Fn(),
) where
    T: GpuTuner + 'static,
    C: Clock + 'static,
    A: StorageAclVerifier + 'static,
    E: TdrEventSource + 'static,
{
    let shutdown = Arc::new(AtomicBool::new(false));
    let (tick_stop_tx, tick_stop_rx) = mpsc::channel::<()>();

    let pipe_engine = Arc::clone(&engine);
    let pipe_shutdown = Arc::clone(&shutdown);
    let pipe_thread = std::thread::spawn(move || {
        run_pipe_server(&pipe_name, pipe_engine, pipe_shutdown);
    });

    let tick_engine = Arc::clone(&engine);
    let tick_shutdown = Arc::clone(&shutdown);
    let tick_thread = std::thread::spawn(move || {
        while !tick_shutdown.load(Ordering::SeqCst) {
            if tick_stop_rx.recv_timeout(Duration::from_secs(1)).is_ok()
                || tick_shutdown.load(Ordering::SeqCst)
            {
                break;
            }
            if let Ok(mut guard) = tick_engine.lock() {
                guard.tick();
            }
        }
    });

    for ev in ctrl_rx {
        match ev {
            ServiceControlEvent::SessionLogon { session_id } => {
                let console = millivolt_win32::process::active_console_session_id();
                info!(?session_id, ?console, "SCM event: WTS_SESSION_LOGON");
                // Only the interactive console logon may auto-apply (not a remote session or
                // another user's session started in the background).
                if session_id.is_some() && session_id != console {
                    info!("logon in a session other than the console; not auto-applying");
                    continue;
                }
                if let Ok(mut guard) = engine.lock() {
                    guard.on_session_logon();
                }
            }
            ServiceControlEvent::PowerResumeAutomatic => {
                info!("SCM event: PBT_APMRESUMEAUTOMATIC");
                if let Ok(mut guard) = engine.lock() {
                    guard.on_power_resume();
                }
            }
            ServiceControlEvent::PreShutdown | ServiceControlEvent::Shutdown => {
                info!(?ev, "SCM event: system shutdown; recording clean_shutdown");
                on_stopping();
                if let Ok(mut guard) = engine.lock() {
                    guard.on_system_shutdown();
                }
                shutdown.store(true, Ordering::SeqCst);
                break;
            }
            ServiceControlEvent::Stop => {
                info!("SCM event: SERVICE_CONTROL_STOP");
                on_stopping();
                if let Ok(mut guard) = engine.lock() {
                    guard.on_clean_shutdown();
                }
                shutdown.store(true, Ordering::SeqCst);
                break;
            }
        }
    }

    shutdown.store(true, Ordering::SeqCst);
    let _ = tick_stop_tx.send(());
    let _ = tick_thread.join();
    // Pipe listener may be blocked in ConnectNamedPipe; exit promptly after marking clean_shutdown.
    drop(pipe_thread);
}

fn build_real_tdr_source() -> Arc<RecoverableTdrWatcher> {
    let watcher = RecoverableTdrWatcher::new();
    if let Some(err) = watcher.monitoring_error() {
        warn!(error = %err, "EvtSubscribe TDR watcher failed to start; automatic apply paused until monitoring recovers");
    } else {
        info!("subscribed to System Event Log TDR watcher (Display 4101 + nvlddmkm 13/14/153)");
    }
    Arc::new(watcher)
}

/// Display-driver reload notifications. Without them a reload still shows in the app's read-back,
/// but the everyday profile isn't applied again.
fn with_display_reloads<T, C, A, E>(engine: ServiceEngine<T, C, A, E>) -> ServiceEngine<T, C, A, E>
where
    T: GpuTuner,
    C: Clock,
    A: StorageAclVerifier,
    E: TdrEventSource,
{
    match DisplayReloadWatcher::start() {
        Ok(w) => {
            info!("registered for NVIDIA display-adapter arrivals (driver reloads)");
            engine.with_display_reloads(Arc::new(w) as Arc<dyn DisplayReloadSource>)
        }
        Err(e) => {
            warn!(error = %e, "display-adapter notifications failed to start; driver reloads are not detected");
            engine
        }
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let storage_root = args.storage_root.unwrap_or_else(default_storage_root);
    if let Some(Command::Setup { step, keep_logs }) = args.command {
        return run_setup(step, &storage_root, keep_logs);
    }
    let log_dir = storage_root.join("logs");
    let _log_guard = init_logging(&log_dir, args.console);

    info!(
        version = env!("CARGO_PKG_VERSION"),
        session_id = current_session_id(),
        storage_root = %storage_root.display(),
        console_mode = args.console,
        "starting millivolt-hw-service"
    );

    if args.console {
        let (_tx, rx) = mpsc::channel::<ServiceControlEvent>();
        let state_storage = StateStorage::new(storage_root.join("state"));
        if args.mock {
            let engine = Arc::new(Mutex::new(
                ServiceEngine::new(
                    Arc::new(MockTuner::new()),
                    Arc::new(WindowsClock),
                    Arc::new(MockAclVerifier::healthy()),
                    Arc::new(MockTdrEvents::new()),
                    state_storage,
                )
                .with_cpu_reader(Arc::new(MockPrivilegedCpuReader::available(
                    58.0,
                    Some(68.5),
                    Some(5225),
                )))
                .with_component_manager(Arc::new(MockComponentManager::instant())),
            ));
            run_engine_loop(engine, args.pipe, rx, || {});
        } else {
            let tuner_cfg = build_tuner_config(&storage_root, args.force_retargeted_session);
            let acl = Arc::new(RealAclVerifier {
                storage_root: storage_root.clone(),
            });
            let tdr = build_real_tdr_source();
            let clock = Arc::new(WindowsClock);
            let cpu_reader = Arc::new(PawnIoCpuSensorReader::new(
                storage_root.clone(),
                Arc::clone(&clock),
            ));
            let components =
                build_component_manager(&storage_root, Arc::clone(&clock), Arc::clone(&cpu_reader));
            let frames = build_frame_captures(&storage_root);
            let engine = Arc::new(Mutex::new(with_display_reloads(
                ServiceEngine::new(
                    Arc::new(SidecarTuner::new(tuner_cfg)),
                    clock,
                    acl,
                    tdr,
                    state_storage,
                )
                .with_cpu_reader(cpu_reader)
                .with_component_manager(components)
                .with_frame_captures(Arc::clone(&frames)),
            )));
            run_engine_loop(engine, args.pipe, rx, || frames.shutdown());
        }
        return Ok(());
    }

    let pipe_name = args.pipe;
    let force_retargeted = args.force_retargeted_session;
    run_windows_service(SERVICE_NAME, move |status_handle, ctrl_rx| {
        let tuner_cfg = build_tuner_config(&storage_root, force_retargeted);
        let acl = Arc::new(RealAclVerifier {
            storage_root: storage_root.clone(),
        });
        let tdr = build_real_tdr_source();
        let state_storage = StateStorage::new(storage_root.join("state"));
        let clock = Arc::new(WindowsClock);
        let cpu_reader = Arc::new(PawnIoCpuSensorReader::new(
            storage_root.clone(),
            Arc::clone(&clock),
        ));
        let components =
            build_component_manager(&storage_root, Arc::clone(&clock), Arc::clone(&cpu_reader));

        let frames = build_frame_captures(&storage_root);

        let mut engine = with_display_reloads(
            ServiceEngine::new(
                Arc::new(SidecarTuner::new(tuner_cfg)),
                clock,
                acl,
                tdr,
                state_storage,
            )
            .with_cpu_reader(cpu_reader)
            .with_component_manager(components)
            .with_frame_captures(Arc::clone(&frames)),
        );
        // Marked at every start; only the first start since boot may stand in for a
        // missed logon. If the marker fails, skip it: a missed auto-apply is the safe side.
        let first_start = match millivolt_win32::registry::mark_service_started_this_boot() {
            Ok(first) => first,
            Err(e) => {
                warn!(error = %e, "could not mark the service start; not treating it as a logon");
                false
            }
        };
        // A restart this boot restores (read-back confirmed) the tuning recorded before it.
        engine.on_service_start(first_start);
        let signed_in = millivolt_win32::process::console_user_signed_in();
        let uptime_s = millivolt_win32::process::system_uptime_s();
        if millivolt_hw_service::engine::missed_boot_logon(first_start, signed_in, uptime_s) {
            info!(
                uptime_s,
                "a user signed in before the service started; handling it as the console logon"
            );
            engine.on_session_logon();
        } else if signed_in && !first_start {
            // The console logon of this boot already happened under the earlier service
            // process; a later logon (user switch) must not apply the Daily profile.
            info!(
                uptime_s,
                "service restarted this boot; not handling it as a logon"
            );
            engine.mark_logon_handled();
        }
        status_handle.set_running();
        run_engine_loop(Arc::new(Mutex::new(engine)), pipe_name, ctrl_rx, || {
            status_handle.set_stop_pending(5_000);
            frames.shutdown();
        });
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_data_never_follows_a_linked_root() {
        let base = std::env::temp_dir().join(format!("mv-remove-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (target, root) = (base.join("target"), base.join("root"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        for keep_logs in [true, false] {
            // A junction needs no special rights, unlike a symbolic link.
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .args([&root, &target])
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
            setup_remove_data(&root, keep_logs).unwrap();
            assert!(std::fs::symlink_metadata(&root).is_err());
            assert!(target.join("keep.txt").is_file());
        }

        // A normal root keeps only its logs.
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        setup_remove_data(&root, true).unwrap();
        assert!(root.join("logs").is_dir() && !root.join("state").exists());
        setup_remove_data(&root, false).unwrap();
        assert!(!root.exists());
        setup_remove_data(&root, false).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
