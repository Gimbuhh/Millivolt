#![forbid(unsafe_code)]

//! Entry point for `millivolt-hw-service.exe`.
//!
//! Runs as a Windows `LocalSystem` service by default, or in foreground `--console` mode for local dev.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use millivolt_hw_service::cpu_sensors::PawnIoCpuSensorReader;
use millivolt_hw_service::engine::ServiceEngine;
use millivolt_hw_service::server::run_pipe_server;
use millivolt_hw_service::storage::StateStorage;
use millivolt_shared::{
    Clock, GpuTuner, MockAclVerifier, MockPrivilegedCpuReader, MockTdrEvents, MockTuner, PIPE_NAME,
    SERVICE_NAME, StorageAclVerifier, StorageHealth, SystemClock, TdrEventSource,
};
use millivolt_tuner::{ExecutionMode, SidecarTuner, SidecarTunerConfig};
use millivolt_win32::acl::verify_storage_paths;
use millivolt_win32::process::current_session_id;
use millivolt_win32::service::{ServiceControlEvent, run_windows_service};
use millivolt_win32::tdr::WindowsTdrWatcher;
use tracing::{error, info, warn};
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
}

struct RealAclVerifier {
    storage_root: PathBuf,
    tuner_exe: PathBuf,
}

impl StorageAclVerifier for RealAclVerifier {
    fn verify_storage_health(&self) -> StorageHealth {
        let state_dir = self.storage_root.join("state");
        let tuner_dir = self.storage_root.join("tuner");
        let mut paths: Vec<&Path> = vec![&state_dir, &tuner_dir];
        if self.tuner_exe.exists() {
            paths.push(&self.tuner_exe);
        }
        verify_storage_paths(&self.storage_root, &paths)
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
    let file_appender = tracing_appender::rolling::daily(log_dir, "hw-service.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(non_blocking);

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
) where
    T: GpuTuner + 'static,
    C: Clock + 'static,
    A: StorageAclVerifier + 'static,
    E: TdrEventSource + 'static,
{
    let shutdown = Arc::new(AtomicBool::new(false));

    let pipe_engine = Arc::clone(&engine);
    let pipe_shutdown = Arc::clone(&shutdown);
    let pipe_thread = std::thread::spawn(move || {
        run_pipe_server(&pipe_name, pipe_engine, pipe_shutdown);
    });

    let tick_engine = Arc::clone(&engine);
    let tick_shutdown = Arc::clone(&shutdown);
    let tick_thread = std::thread::spawn(move || {
        while !tick_shutdown.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
            if tick_shutdown.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(mut guard) = tick_engine.lock() {
                guard.tick();
            }
        }
    });

    for ev in ctrl_rx {
        match ev {
            ServiceControlEvent::SessionLogon => {
                info!("SCM event: WTS_SESSION_LOGON");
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
                if let Ok(mut guard) = engine.lock() {
                    guard.on_clean_shutdown();
                }
                shutdown.store(true, Ordering::SeqCst);
                break;
            }
            ServiceControlEvent::Stop => {
                info!("SCM event: SERVICE_CONTROL_STOP");
                if let Ok(mut guard) = engine.lock() {
                    guard.on_clean_shutdown();
                }
                shutdown.store(true, Ordering::SeqCst);
                break;
            }
        }
    }

    shutdown.store(true, Ordering::SeqCst);
    let _ = tick_thread.join();
    // Pipe listener may be blocked in ConnectNamedPipe; exit promptly after marking clean_shutdown.
    drop(pipe_thread);
}

fn build_real_tdr_source() -> Arc<dyn TdrEventSource> {
    match WindowsTdrWatcher::start() {
        Ok(w) => {
            info!("subscribed to System Event Log TDR watcher (Display 4101 + nvlddmkm 13/14/153)");
            Arc::new(w)
        }
        Err(e) => {
            warn!(error = %e, "EvtSubscribe TDR watcher failed to start; continuing with empty TDR source");
            Arc::new(MockTdrEvents::new())
        }
    }
}

struct DynTdrSource(Arc<dyn TdrEventSource>);

impl TdrEventSource for DynTdrSource {
    fn drain_events(&self) -> Vec<millivolt_shared::TdrEvent> {
        self.0.drain_events()
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let storage_root = args.storage_root.unwrap_or_else(default_storage_root);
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
            let engine =
                Arc::new(Mutex::new(
                    ServiceEngine::new(
                        Arc::new(MockTuner::new()),
                        Arc::new(SystemClock),
                        Arc::new(MockAclVerifier::healthy()),
                        Arc::new(MockTdrEvents::new()),
                        state_storage,
                    )?
                    .with_cpu_reader(Arc::new(
                        MockPrivilegedCpuReader::available(58.0, Some(68.5), Some(5225)),
                    )),
                ));
            run_engine_loop(engine, args.pipe, rx);
        } else {
            let mut tuner_cfg = SidecarTunerConfig::default_for_storage(&storage_root);
            if args.force_retargeted_session {
                tuner_cfg.execution_mode = ExecutionMode::RetargetedConsoleSessionOnly;
            }
            let acl = Arc::new(RealAclVerifier {
                storage_root: storage_root.clone(),
                tuner_exe: tuner_cfg.tuner_exe.clone(),
            });
            let tdr = Arc::new(DynTdrSource(build_real_tdr_source()));
            let clock = Arc::new(SystemClock);
            let cpu_reader = Arc::new(PawnIoCpuSensorReader::new(
                storage_root.clone(),
                Arc::clone(&clock),
            ));
            let engine = Arc::new(Mutex::new(
                ServiceEngine::new(
                    Arc::new(SidecarTuner::new(tuner_cfg)),
                    clock,
                    acl,
                    tdr,
                    state_storage,
                )?
                .with_cpu_reader(cpu_reader),
            ));
            run_engine_loop(engine, args.pipe, rx);
        }
        return Ok(());
    }

    let pipe_name = args.pipe;
    let force_retargeted = args.force_retargeted_session;
    run_windows_service(SERVICE_NAME, move |status_handle, ctrl_rx| {
        let mut tuner_cfg = SidecarTunerConfig::default_for_storage(&storage_root);
        if force_retargeted {
            tuner_cfg.execution_mode = ExecutionMode::RetargetedConsoleSessionOnly;
        }
        let acl = Arc::new(RealAclVerifier {
            storage_root: storage_root.clone(),
            tuner_exe: tuner_cfg.tuner_exe.clone(),
        });
        let tdr = Arc::new(DynTdrSource(build_real_tdr_source()));
        let state_storage = StateStorage::new(storage_root.join("state"));
        let clock = Arc::new(SystemClock);
        let cpu_reader = Arc::new(PawnIoCpuSensorReader::new(
            storage_root.clone(),
            Arc::clone(&clock),
        ));

        match ServiceEngine::new(
            Arc::new(SidecarTuner::new(tuner_cfg)),
            clock,
            acl,
            tdr,
            state_storage,
        ) {
            Ok(engine) => {
                let engine = engine.with_cpu_reader(cpu_reader);
                status_handle.set_running();
                run_engine_loop(Arc::new(Mutex::new(engine)), pipe_name, ctrl_rx);
                status_handle.set_stop_pending(3_000);
            }
            Err(e) => {
                error!(error = %e, "failed to initialize ServiceEngine; stopping service");
            }
        }
    })?;

    Ok(())
}
