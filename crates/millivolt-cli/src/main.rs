#![forbid(unsafe_code)]

//! Millivolt developer & operator CLI (`millivolt-cli`).
//!
//! All service subcommands run as a standard (non-elevated) user and verify
//! the named-pipe server PID against SCM before sending any request.

mod overlay_test;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use millivolt_shared::{
    ApplyMode, ClientKind, ComponentId, ComponentState, ComponentsOverview, CurveSpec, GpuSelector,
    MemorySpec, PIPE_NAME, PROTOCOL_VERSION, PresentMonStatus, PresetId, ProfileId, SERVICE_NAME,
    ServiceClient, ServiceError, ServiceRequest, ServiceResponse, TelemetrySnapshot,
    TelemetrySource, TuningProfile, list_presets, read_frame, write_frame,
};
use millivolt_telemetry::{LiveTelemetryConfig, LiveTelemetryHub};
use millivolt_win32::pipe::VerifiedPipeStream;
use overlay_test::{OverlayTestArgs, run_overlay_test};

#[derive(Parser, Debug)]
#[command(
    name = "millivolt-cli",
    version,
    about = "Millivolt GPU undervolting CLI (non-elevated)"
)]
struct Cli {
    /// Emit raw JSON responses instead of human-readable summaries.
    #[arg(long, global = true)]
    json: bool,

    /// Override named pipe path (for local testing).
    #[arg(long, global = true, default_value = PIPE_NAME)]
    pipe: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Query live GPU tuning status from hw-service (read-only `status --out-tuning-file` JSON).
    Status {
        #[arg(long, default_value_t = 0)]
        gpu: u32,
    },
    /// Query hw-service state (active tuning, Daily profile, Safe Mode, storage ACL health).
    ServiceState,
    /// Apply a vetted preset or custom curve profile via hw-service.
    Apply(ApplyArgs),
    /// Reset the GPU back to stock clocks and cancel any pending auto-apply.
    Reset {
        #[arg(long, default_value_t = 0)]
        gpu: u32,
    },
    /// Capture the stock V/F reference curve (refused if GPU is not at stock).
    CaptureReference {
        #[arg(long, default_value_t = 0)]
        gpu: u32,
    },
    /// Manage Safe Mode (`status`, `enter`, `clear`).
    SafeMode {
        #[command(subcommand)]
        action: SafeModeAction,
    },
    /// Configure startup/resume auto-apply or skip the pending logon apply.
    AutoApply {
        #[command(subcommand)]
        action: AutoApplyAction,
    },
    /// List vetted built-in presets (offline, does not require hw-service).
    Presets {
        /// Optional case-insensitive substring filter on preset id or GPU family.
        #[arg(long)]
        filter: Option<String>,
    },
    /// Stream live GPU (NVML), CPU (PawnIO/PDH), RAM, and PresentMon telemetry (non-elevated).
    Telemetry(TelemetryArgs),
    /// Launch `millivolt-overlay.exe` with the CLI acting as telemetry hub, hotkey owner, and PresentMode monitor.
    OverlayTest(OverlayTestArgs),
    /// Vetted components: `status`, `install <id>`, `rollback <id>`, `refresh`.
    Components {
        #[command(subcommand)]
        action: ComponentsAction,
    },
}

#[derive(Subcommand, Debug)]
enum ComponentsAction {
    /// Show installed vs vetted versions and the accepted manifest.
    Status,
    /// Install or update a component to its manifest-pinned version.
    Install {
        /// One of: simple-nvidia-undervolt, pawnio-driver, pawnio-modules, presentmon-service,
        /// millivolt-app (downloads the installer for the desktop app to run).
        #[arg(value_parser = parse_component)]
        component: ComponentId,
        /// Wait for the operation to finish; exit non-zero if it fails.
        #[arg(long)]
        wait: bool,
    },
    /// Restore the previously installed vetted version.
    Rollback {
        #[arg(value_parser = parse_component)]
        component: ComponentId,
        #[arg(long)]
        wait: bool,
    },
    /// Uninstall an optional component: pawnio-modules, pawnio-driver (removes the modules
    /// first) or presentmon-service.
    Remove {
        #[arg(value_parser = parse_component)]
        component: ComponentId,
        #[arg(long)]
        wait: bool,
    },
    /// Install PawnIO CPU sensors: the PawnIO driver (when it is missing or not working), then
    /// the PawnIO modules. If the driver asks for a restart, the modules install after it.
    InstallCpuSensors {
        #[arg(long)]
        wait: bool,
    },
    /// Fetch the newest signed manifest from Millivolt's GitHub Releases.
    Refresh {
        #[arg(long)]
        wait: bool,
    },
    /// Turn automatic installs of vetted tuner / PawnIO-module updates on or off.
    AutoUpdate {
        #[arg(value_enum)]
        state: OnOff,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum OnOff {
    On,
    Off,
}

fn parse_component(raw: &str) -> Result<ComponentId, String> {
    ComponentId::from_slug(raw).ok_or_else(|| {
        let ids: Vec<_> = ComponentId::ALL.iter().map(|c| c.slug()).collect();
        format!(
            "unknown component '{raw}' (expected one of: {})",
            ids.join(", ")
        )
    })
}

#[derive(Args, Debug)]
struct TelemetryArgs {
    /// Poll interval in milliseconds (clamped 250..=5000, default 500 = 2 Hz).
    #[arg(long, default_value_t = 500)]
    interval_ms: u64,

    /// Optional manual PID override for PresentMon tracking (bypasses foreground-game watcher).
    #[arg(long)]
    pid: Option<u32>,

    /// NVIDIA GPU index for NVML polling (default 0).
    #[arg(long, default_value_t = 0)]
    gpu: u32,

    /// Optional finite number of samples to print before exiting (omit to run until Ctrl+C).
    #[arg(long)]
    count: Option<usize>,

    /// Don't ask hw-service for PawnIO CPU sensors (PDH only) or for a virtual display's frames.
    #[arg(long)]
    no_service: bool,

    /// Include per-frame ring-buffer min/max spike envelope summary on each tick.
    #[arg(long)]
    frames: bool,
}

#[derive(Args, Debug)]
struct ApplyArgs {
    /// Generate a tapered curve from the stored reference. Requires exact voltage and clock anchors.
    #[arg(long, requires_all=["mv","mhz"], conflicts_with_all=["preset","mem_pct"])]
    adaptive: bool,
    /// Apply a vetted preset ID (see `millivolt-cli presets`).
    #[arg(long, conflicts_with_all = ["mv", "mhz"])]
    preset: Option<String>,

    /// Custom cap voltage in mV (400..=1200).
    #[arg(long)]
    mv: Option<u32>,

    /// Optional custom core clock at cap voltage in MHz (200..=4000).
    #[arg(long, requires = "mv")]
    mhz: Option<u32>,

    /// Optional memory clock offset in MHz (-3500..=3500).
    #[arg(long, conflicts_with = "mem_pct", allow_hyphen_values = true)]
    mem_offset: Option<i32>,

    /// Optional memory clock offset in % of base (-25..=25).
    #[arg(long, conflicts_with = "mem_offset", allow_hyphen_values = true)]
    mem_pct: Option<f32>,

    /// Persistence mode: `session` (never persisted) or `daily` (persisted & re-applied by hw-service).
    #[arg(long, value_enum, default_value_t = CliApplyMode::Session)]
    mode: CliApplyMode,

    /// GPU index (default 0).
    #[arg(long, default_value_t = 0)]
    gpu: u32,

    /// Optional profile ID (`[a-z0-9-]{1,48}`). Auto-derived if omitted.
    #[arg(long)]
    id: Option<String>,

    /// Optional display name. Auto-derived if omitted.
    #[arg(long)]
    name: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliApplyMode {
    Session,
    Daily,
}

#[derive(Subcommand, Debug)]
enum SafeModeAction {
    /// Show current Safe Mode & crash counter status.
    Status,
    /// Manually enter Safe Mode and reset GPU to stock.
    Enter,
    /// Clear Safe Mode and reset crash counters.
    Clear,
}

#[derive(Subcommand, Debug)]
enum AutoApplyAction {
    /// Update auto-apply settings stored in hw-service.
    Set {
        #[arg(long, num_args=0..=1, default_missing_value="true")]
        enabled: Option<bool>,
        #[arg(long)]
        delay: Option<u32>,
        #[arg(long, num_args=0..=1, default_missing_value="true")]
        on_resume: Option<bool>,
    },
    /// Cancel a pending logon/resume auto-apply countdown once.
    SkipNext,
}

/// Real pipe-backed [`ServiceClient`] with mandatory SCM server-PID verification.
pub(crate) struct PipeServiceClient {
    stream: VerifiedPipeStream,
}

impl PipeServiceClient {
    pub(crate) fn connect(pipe_name: &str) -> Result<Self> {
        let mut stream = VerifiedPipeStream::connect_verified(pipe_name, SERVICE_NAME)
            .with_context(|| {
                format!(
                    "failed to connect to {pipe_name} (is {SERVICE_NAME} running and verified?)"
                )
            })?;

        let hello = ServiceRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: ClientKind::Cli,
        };
        write_frame(&mut stream, &hello).context("failed sending Hello frame")?;
        let ack: ServiceResponse =
            read_frame(&mut stream).context("failed reading HelloAck frame")?;
        match ack {
            ServiceResponse::HelloAck { .. } => Ok(Self { stream }),
            ServiceResponse::Error { error } => bail!("handshake rejected: {error}"),
            other => bail!("unexpected handshake response: {other:?}"),
        }
    }
}

impl ServiceClient for PipeServiceClient {
    fn send(&mut self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
        write_frame(&mut self.stream, &request).map_err(|e| ServiceError::Internal {
            message: format!("pipe write failed: {e}"),
        })?;
        read_frame(&mut self.stream).map_err(|e| ServiceError::Internal {
            message: format!("pipe read failed: {e}"),
        })
    }
}

fn build_apply_request(
    args: &ApplyArgs,
    reference: Option<&millivolt_shared::ReferenceCurveDocument>,
) -> Result<ServiceRequest> {
    let curve = if args.adaptive {
        millivolt_shared::adaptive::request(
            reference.ok_or_else(|| anyhow::anyhow!("No stored reference curve."))?,
            args.mv.ok_or_else(|| anyhow::anyhow!("Missing voltage"))?,
            args.mhz.ok_or_else(|| anyhow::anyhow!("Missing clock"))?,
        )?
    } else if let Some(ref preset_raw) = args.preset {
        let preset_id = PresetId::new(preset_raw.clone())
            .map_err(|e| anyhow::anyhow!("{e} (run `millivolt-cli presets` to list valid IDs)"))?;
        CurveSpec::Preset { preset_id }
    } else if let Some(max_mv) = args.mv {
        CurveSpec::Custom {
            max_mv,
            mhz_at_max: args.mhz,
        }
    } else if args.mem_offset.is_some() || args.mem_pct.is_some() {
        CurveSpec::Stock
    } else {
        bail!(
            "specify either --preset <id>, --mv <mV>, or a memory offset (--mem-offset / --mem-pct)"
        );
    };

    let memory = if let Some(delta) = args.mem_offset {
        MemorySpec::OffsetMhz(delta)
    } else if let Some(pct) = args.mem_pct {
        MemorySpec::OffsetPct(pct)
    } else {
        MemorySpec::Stock
    };

    let default_id = match &curve {
        CurveSpec::Preset { preset_id } => preset_id.as_str().to_string(),
        CurveSpec::AdaptiveV1 {
            max_mv, mhz_at_max, ..
        } => format!("adaptive-{max_mv}-{mhz_at_max}"),
        CurveSpec::Custom { max_mv, .. } => {
            format!("custom-{max_mv}mv")
        }
        CurveSpec::Stock => "memory-only".to_string(),
    };
    let id = ProfileId::new(args.id.clone().unwrap_or(default_id))?;
    // A preset keeps the name the app gives it (also when it becomes the everyday profile).
    let name = args.name.clone().unwrap_or_else(|| match &curve {
        CurveSpec::Preset { preset_id } => preset_id.definition().friendly_name(),
        _ => format!("CLI Profile ({id})"),
    });
    let mode = match args.mode {
        CliApplyMode::Session => ApplyMode::Session,
        CliApplyMode::Daily => ApplyMode::Daily,
    };

    Ok(ServiceRequest::ApplyProfile {
        profile: TuningProfile {
            id,
            name,
            description: String::new(),
            gpu: GpuSelector::Index(args.gpu),
            curve,
            memory,
        },
        mode,
    })
}

fn execute_with_client<C: ServiceClient>(
    client: &mut C,
    command: &Command,
) -> Result<ServiceResponse> {
    let request = match command {
        Command::Status { gpu } => ServiceRequest::GetTunerStatus {
            gpu: GpuSelector::Index(*gpu),
        },
        Command::ServiceState
        | Command::SafeMode {
            action: SafeModeAction::Status,
        } => ServiceRequest::GetState,
        Command::Apply(args) => {
            let reference = if args.adaptive {
                let ServiceResponse::ReferenceCurve { curve } =
                    client.send(ServiceRequest::GetReferenceCurve {
                        gpu: GpuSelector::Index(args.gpu),
                    })?
                else {
                    bail!("Cannot read the stored reference curve.")
                };
                Some(curve)
            } else {
                None
            };
            build_apply_request(args, reference.as_deref())?
        }
        Command::Reset { gpu } => ServiceRequest::ResetToStock {
            gpu: GpuSelector::Index(*gpu),
        },
        Command::CaptureReference { gpu } => ServiceRequest::CaptureReferenceCurve {
            gpu: GpuSelector::Index(*gpu),
        },
        Command::SafeMode {
            action: SafeModeAction::Enter,
        } => ServiceRequest::EnterSafeMode,
        Command::SafeMode {
            action: SafeModeAction::Clear,
        } => ServiceRequest::ClearSafeMode,
        Command::AutoApply {
            action:
                AutoApplyAction::Set {
                    enabled,
                    delay,
                    on_resume,
                },
        } => {
            if enabled.is_none() && delay.is_none() && on_resume.is_none() {
                bail!("Specify --enabled, --delay or --on-resume.");
            }
            let current = match client.send(ServiceRequest::GetState)? {
                ServiceResponse::State { state } => state.auto_apply,
                ServiceResponse::Error { error } => bail!("{error}"),
                _ => bail!("Could not read the current auto-apply settings."),
            };
            ServiceRequest::SetAutoApply {
                enabled: enabled.unwrap_or(current.enabled),
                logon_delay_s: delay.unwrap_or(current.logon_delay_s),
                on_resume: on_resume.unwrap_or(current.on_resume),
            }
        }
        Command::AutoApply {
            action: AutoApplyAction::SkipNext,
        } => ServiceRequest::SkipNextAutoApply,
        Command::Components { action } => match action {
            ComponentsAction::Status => ServiceRequest::GetComponentStatuses,
            ComponentsAction::Install { component, .. } => ServiceRequest::InstallComponent {
                component: *component,
            },
            ComponentsAction::Rollback { component, .. } => ServiceRequest::RollbackComponent {
                component: *component,
            },
            ComponentsAction::Remove { component, .. } => ServiceRequest::RemoveComponent {
                component: *component,
            },
            ComponentsAction::InstallCpuSensors { .. } => ServiceRequest::InstallCpuSensors {},
            ComponentsAction::Refresh { .. } => ServiceRequest::RefreshComponentManifest,
            ComponentsAction::AutoUpdate { state } => ServiceRequest::SetAutoUpdate {
                enabled: *state == OnOff::On,
            },
        },
        Command::Presets { .. } | Command::Telemetry(_) | Command::OverlayTest(_) => {
            unreachable!("handled locally before service pipe command dispatch")
        }
    };

    let resp = client.send(request)?;
    Ok(resp)
}

fn print_presets(filter: Option<&str>, json_out: bool) -> Result<()> {
    let needle = filter.map(|f| f.to_ascii_lowercase());
    let items: Vec<_> = list_presets()
        .iter()
        .filter(|p| match &needle {
            Some(n) => {
                p.id.to_ascii_lowercase().contains(n) || p.family.to_ascii_lowercase().contains(n)
            }
            None => true,
        })
        .collect();

    if json_out {
        let rows: Vec<_> = items
            .iter()
            .map(|p| {
                serde_json::json!({
                    "id": p.id,
                    "family": p.family,
                    "display_name": p.display_name,
                    "max_mv": p.max_mv,
                    "mhz_pct": p.mhz_pct,
                    "peak_mv": p.peak_mv,
                    "memory": p.memory,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }

    for p in items {
        println!("{:<34} | {:>4} mV | {}", p.id, p.max_mv, p.family);
    }
    Ok(())
}

fn print_response(resp: &ServiceResponse, json_out: bool) -> Result<()> {
    if json_out {
        println!("{}", serde_json::to_string_pretty(resp)?);
        if let ServiceResponse::Error { error } = resp {
            bail!("{error}");
        }
        return Ok(());
    }

    match resp {
        ServiceResponse::HelloAck {
            protocol_version,
            service_version,
        } => {
            println!(
                "Connected: millivolt-hw-service v{service_version} (protocol v{protocol_version})"
            );
        }
        ServiceResponse::State { state } | ServiceResponse::Ok { state } => {
            println!("Active tuning : {:?}", state.active_tuning);
            println!(
                "Daily profile : {}",
                state
                    .daily_profile
                    .as_ref()
                    .map(|p| if state.daily_paused {
                        format!("{} ({}) [paused]", p.id, p.name)
                    } else {
                        format!("{} ({})", p.id, p.name)
                    })
                    .unwrap_or_else(|| "none".into())
            );
            println!(
                "Auto-apply    : enabled={}, logon_delay={}s, on_resume={}",
                state.auto_apply.enabled,
                state.auto_apply.logon_delay_s,
                state.auto_apply.on_resume
            );
            println!("Safety state  : {:?}", state.safety);
            println!(
                "Incidents 24h : unclean_stops={}, driver_resets={}",
                state.unclean_stops_24h, state.driver_resets_24h
            );
            println!("Storage ACLs  : {:?}", state.storage);
            for r in &state.file_recovery {
                println!(
                    "State file    : {:?} {} ({:?}{})",
                    r.file,
                    if r.restored {
                        "restored from its copy"
                    } else {
                        "lost"
                    },
                    r.problem,
                    r.kept_as
                        .as_ref()
                        .map(|n| format!(", kept as {n}"))
                        .unwrap_or_default()
                );
            }
            if let Some(ts) = state.last_driver_reset_unix_s {
                println!("Driver reset  : last at unix {ts}");
            }
        }
        ServiceResponse::TuningVerified {
            matched, detail, ..
        } => {
            if *matched {
                println!("Read-back     : matches the applied tuning");
            } else {
                println!(
                    "Read-back     : MISMATCH ({})",
                    detail.as_deref().unwrap_or("no detail")
                );
            }
        }
        ServiceResponse::TunerStatus { status } => {
            println!(
                "GPU           : {}",
                status.gpu_name.as_deref().unwrap_or("Unknown NVIDIA GPU")
            );
            println!(
                "State         : {}",
                if status.is_stock { "Stock" } else { "Tuned" }
            );
            println!(
                "Core anchors  : {} (offset range: {:?}..={:?} MHz)",
                status.tuned_anchor_count, status.min_core_offset_mhz, status.max_core_offset_mhz
            );
            println!("Memory offset : {:+} MHz", status.memory_offset_mhz);
        }
        ServiceResponse::ApplyResult { result, state } => {
            println!(
                "Applied OK (read-back matched: {})",
                result.readback_matched
            );
            println!("Active tuning : {:?}", state.active_tuning);
            println!("Safety state  : {:?}", state.safety);
            println!(
                "Memory offset : {:+} MHz",
                result.verified_status.memory_offset_mhz
            );
        }
        ServiceResponse::ReferenceCurve { curve } => {
            println!(
                "Captured reference curve for {} ({} anchors, temp {:?} C)",
                curve.gpu_name.as_deref().unwrap_or("GPU"),
                curve.curve.len(),
                curve.temp_c
            );
            if let Some((min_mv, max_mv)) = curve.voltage_bounds_mv() {
                println!("Voltage range : {min_mv}..={max_mv} mV");
            }
        }
        ServiceResponse::CpuSensors { reading } => {
            println!("PawnIO active : {}", reading.pawnio_active);
            println!("CPU Temp      : {}", fmt_opt_f32(reading.temp_c, " °C", 1));
            println!(
                "CPU Package   : {}",
                fmt_opt_f32(reading.package_w, " W", 1)
            );
            println!("CPU Clock     : {}", fmt_opt_u32(reading.clock_mhz, " MHz"));
            if let Some(ref detail) = reading.status_detail {
                println!("Detail        : {detail}");
            }
        }
        ServiceResponse::GameFrames { frames } => {
            println!(
                "Frame capture : {:?}, {} frames",
                frames.state,
                frames.samples.len()
            );
        }
        ServiceResponse::ComponentStatuses { overview } => print_overview(overview),
        ServiceResponse::ComponentOperationStarted { overview } => {
            if let Some(a) = &overview.activity {
                println!(
                    "Started {:?}{} ({:?})",
                    a.operation,
                    a.component
                        .map(|c| format!(" of {}", c.display_name()))
                        .unwrap_or_default(),
                    a.phase
                );
            } else {
                print_outcome(overview);
            }
        }
        ServiceResponse::Error { error } => {
            bail!("service error: {error}");
        }
    }
    Ok(())
}

fn describe_state(state: &ComponentState) -> String {
    match state {
        ComponentState::NotInstalled => "not installed".into(),
        ComponentState::UpToDate => "up to date".into(),
        ComponentState::UpdateAvailable => "update available".into(),
        ComponentState::NewerThanVetted => "newer than vetted".into(),
        ComponentState::NotInManifest => "not in manifest".into(),
        ComponentState::RequiresNewerMillivolt { min_version } => {
            format!("requires Millivolt v{min_version}")
        }
        ComponentState::Unhealthy { reason } => format!("unhealthy: {reason}"),
        ComponentState::ManagedByDesktop => "managed by the desktop app".into(),
    }
}

fn print_overview(o: &ComponentsOverview) {
    match &o.manifest {
        Some(m) => println!(
            "Manifest      : v{} ({}, {:?}){}",
            m.manifest_version,
            m.published_at,
            m.source,
            if m.signing_key_is_dev {
                "  [DEV signing key]"
            } else {
                ""
            }
        ),
        None => println!("Manifest      : none accepted"),
    }
    if let Some(err) = &o.manifest_error {
        println!("Manifest error: {err}");
    }
    println!(
        "Auto-update   : {}",
        if o.auto_update {
            "on (undervolt tool + PawnIO modules)"
        } else {
            "off"
        }
    );
    for c in &o.components {
        println!(
            "{:<26}: installed {:<10} vetted {:<10} {}{}",
            c.id.display_name(),
            c.installed_version
                .as_deref()
                .map_or("-", millivolt_shared::display_version),
            c.vetted_version
                .as_deref()
                .map_or("-", millivolt_shared::display_version),
            describe_state(&c.state),
            c.rollback_version
                .as_deref()
                .map(|v| format!(" (can roll back to {v})"))
                .unwrap_or_default()
        );
    }
    if let Some(a) = &o.activity {
        println!(
            "Running       : {:?} {:?} ({:?})",
            a.operation, a.component, a.phase
        );
    }
    if o.pending_reboot {
        println!("Restart Windows to finish a component install.");
    }
    if o.cpu_sensors_after_restart {
        println!("Waiting       : the PawnIO modules install after Windows restarts");
    }
    if let Some(app) = &o.staged_app_installer {
        println!(
            "Ready         : Millivolt v{} installer downloaded",
            app.version
        );
    }
}

fn print_outcome(o: &ComponentsOverview) {
    if let Some(out) = &o.last_outcome {
        println!(
            "{} {}",
            if out.success { "OK:" } else { "FAILED:" },
            out.message
        );
    }
}

/// Wait for a started component operation by following `GetState` (the service has no push
/// channel in v1), then report the outcome. Returns whether it succeeded.
fn wait_for_component_operation<C: ServiceClient>(client: &mut C) -> Result<bool> {
    loop {
        let resp = client.send(ServiceRequest::GetState)?;
        let state = match resp {
            ServiceResponse::State { state } => state,
            ServiceResponse::Error { error } => bail!("service error: {error}"),
            other => bail!("unexpected response: {other:?}"),
        };
        match state.component_activity {
            Some(a) => {
                match a.bytes_total {
                    Some(total) if a.phase == millivolt_shared::InstallPhase::Downloading => {
                        eprintln!("  {:?} {}/{} bytes", a.phase, a.bytes_done, total)
                    }
                    _ => eprintln!("  {:?}", a.phase),
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            None => break,
        }
    }
    let ServiceResponse::ComponentStatuses { overview } =
        client.send(ServiceRequest::GetComponentStatuses)?
    else {
        bail!("unexpected response to GetComponentStatuses");
    };
    print_outcome(&overview);
    Ok(overview.last_outcome.is_some_and(|o| o.success))
}

fn fmt_opt_f32(val: Option<f32>, unit: &str, precision: usize) -> String {
    match val {
        Some(v) => format!("{v:.precision$}{unit}"),
        None => "n/a".into(),
    }
}

fn fmt_opt_u32(val: Option<u32>, unit: &str) -> String {
    match val {
        Some(v) => format!("{v}{unit}"),
        None => "n/a".into(),
    }
}

fn format_telemetry_block(
    snap: &TelemetrySnapshot,
    pm_status: &PresentMonStatus,
    ring_len: usize,
    ring_cap: usize,
    ring_min_max: Option<(f32, f32)>,
    new_frame_count: usize,
    show_frames: bool,
) -> String {
    let mut out = String::new();
    let vram = match (snap.gpu.vram_used_mb, snap.gpu.vram_total_mb) {
        (Some(u), Some(t)) => format!("{u} / {t} MB"),
        (Some(u), None) => format!("{u} MB"),
        _ => "n/a".into(),
    };
    let fan = format!(
        "{} ({})",
        fmt_opt_u32(snap.gpu.fan_pct, "%"),
        fmt_opt_u32(snap.gpu.fan_rpm, " RPM")
    );

    out.push_str(&format!(
        "=== Millivolt Telemetry (ts={} ms) ===\n",
        snap.timestamp_ms
    ));
    out.push_str(&format!("GPU [NVML]    : {}\n", snap.gpu.name));
    out.push_str(&format!(
        "  Temp / Util : {} | {}\n",
        fmt_opt_f32(snap.gpu.temp_c, " °C", 1),
        fmt_opt_f32(snap.gpu.usage_pct, "%", 0),
    ));
    out.push_str(&format!(
        "  Clock / Eff : {} | {}\n",
        fmt_opt_u32(snap.gpu.clock_mhz, " MHz"),
        fmt_opt_u32(snap.gpu.effective_clock_mhz, " MHz"),
    ));
    out.push_str(&format!(
        "  Power / Fan : {} | {}\n",
        fmt_opt_f32(snap.gpu.power_w, " W", 1),
        fan,
    ));
    out.push_str(&format!("  VRAM        : {vram}\n"));

    out.push_str(&format!(
        "CPU [{}]   : {}\n",
        snap.cpu.source, snap.cpu.name
    ));
    out.push_str(&format!(
        "  Temp / Util : {} | {}\n",
        fmt_opt_f32(snap.cpu.temp_c, " °C", 1),
        fmt_opt_f32(snap.cpu.usage_pct, "%", 1),
    ));
    out.push_str(&format!(
        "  Clock / Pwr : {} | {}\n",
        fmt_opt_u32(snap.cpu.clock_mhz, " MHz"),
        fmt_opt_f32(snap.cpu.package_w, " W", 1),
    ));
    out.push_str(&format!(
        "  System RAM  : {} / {} MB\n",
        snap.mem.ram_used_mb, snap.mem.ram_total_mb
    ));

    out.push_str(&format!("PresentMon    : {pm_status}\n"));
    match &snap.game {
        Some(g) => {
            out.push_str(&format!(
                "  Target      : {} (PID {}) | API: {} | Mode: {}\n",
                g.exe_name, g.pid, g.graphics_api, g.present_mode
            ));
        }
        None => {
            out.push_str("  Target      : none (no foreground game; pass --pid <PID> to lock)\n");
        }
    }
    match &snap.frames {
        Some(f) => {
            out.push_str(&format!(
                "  Frames      : {:.1} FPS | 1% Low: {} | Frametime: {:.2} ms\n",
                f.fps,
                fmt_opt_f32(f.one_pct_low_fps, " FPS", 1),
                f.frametime_ms
            ));
        }
        None if snap.frames_unavailable() => {
            out.push_str("  Frames      : n/a (not available on a virtual display)\n");
        }
        None => {
            out.push_str("  Frames      : n/a\n");
        }
    }
    if show_frames {
        let env = match ring_min_max {
            Some((mn, mx)) => format!("min {mn:.2} ms / max {mx:.2} ms"),
            None => "n/a".into(),
        };
        out.push_str(&format!(
            "  Frame Ring  : {ring_len}/{ring_cap} samples (+{new_frame_count} new) | {env}\n"
        ));
    }
    out
}

fn run_telemetry(args: &TelemetryArgs, pipe_name: &str, json_out: bool) -> Result<()> {
    let interval_ms = args.interval_ms.clamp(250, 5_000);
    let mut hub = LiveTelemetryHub::new_live(LiveTelemetryConfig {
        gpu_index: args.gpu,
        pipe_name: pipe_name.to_string(),
        client_kind: ClientKind::Cli,
        use_service_cpu_sensors: !args.no_service,
        use_service_frames: !args.no_service,
        override_pid: args.pid,
        ..Default::default()
    });

    // Brief warm-up sleep so PDH and RAPL delta counters can yield valid readings on sample #1.
    std::thread::sleep(Duration::from_millis(250));

    let mut iterations = 0usize;
    loop {
        let snap = hub.poll_snapshot();
        let batches = hub.drain_frame_batches();
        let new_frames: usize = batches.iter().map(|b| b.samples.len()).sum();
        let pm_status = hub.presentmon_status();
        let ring = hub.ring_buffer();

        if json_out {
            let line = serde_json::json!({
                "snapshot": snap,
                "presentmon_status": pm_status,
                "ring_len": ring.len(),
                "ring_capacity": ring.capacity(),
                "ring_min_max_ms": ring.min_max_frametime_ms(),
                "new_frames": new_frames,
            });
            println!("{}", serde_json::to_string(&line)?);
        } else {
            print!(
                "{}",
                format_telemetry_block(
                    &snap,
                    &pm_status,
                    ring.len(),
                    ring.capacity(),
                    ring.min_max_frametime_ms(),
                    new_frames,
                    args.frames,
                )
            );
        }

        iterations += 1;
        if let Some(max) = args.count
            && iterations >= max
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(interval_ms));
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Presets { ref filter } = cli.command {
        return print_presets(filter.as_deref(), cli.json);
    }
    if let Command::Telemetry(ref args) = cli.command {
        return run_telemetry(args, &cli.pipe, cli.json);
    }
    if let Command::OverlayTest(ref args) = cli.command {
        return run_overlay_test(args, &cli.pipe);
    }

    let mut client = PipeServiceClient::connect(&cli.pipe)?;
    let resp = execute_with_client(&mut client, &cli.command)?;
    let wait = matches!(
        cli.command,
        Command::Components {
            action: ComponentsAction::Install { wait: true, .. }
                | ComponentsAction::Rollback { wait: true, .. }
                | ComponentsAction::Remove { wait: true, .. }
                | ComponentsAction::InstallCpuSensors { wait: true }
                | ComponentsAction::Refresh { wait: true }
        }
    );
    print_response(&resp, cli.json)?;
    if wait
        && matches!(resp, ServiceResponse::ComponentOperationStarted { .. })
        && !wait_for_component_operation(&mut client)?
    {
        bail!("component operation failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        ActiveTuningState, AutoApplySettings, MockServiceClient, SafetyState, ServiceState,
        StorageHealth,
    };
    use millivolt_telemetry::FrameRingBuffer;

    #[test]
    fn auto_apply_accepts_explicit_false_without_defaulting_other_flags() {
        let cli = Cli::parse_from(["millivolt-cli", "auto-apply", "set", "--on-resume", "false"]);
        assert!(matches!(
            cli.command,
            Command::AutoApply {
                action: AutoApplyAction::Set {
                    enabled: None,
                    delay: None,
                    on_resume: Some(false)
                }
            }
        ));
    }

    #[test]
    fn cli_apply_builds_typed_request_and_uses_mock_client() {
        let cli = Cli::parse_from([
            "millivolt-cli",
            "apply",
            "--preset",
            "rtx50-gddr7-power-2-moderate",
            "--mode",
            "daily",
        ]);
        let mut client = MockServiceClient::new();
        client.push_response(Ok(ServiceResponse::Ok {
            state: Box::new(ServiceState {
                active_tuning: ActiveTuningState::Stock,
                daily_profile: None,
                auto_apply: AutoApplySettings::default(),
                safety: SafetyState::Normal,
                storage: StorageHealth::Healthy,
                unclean_stops_24h: 0,
                driver_resets_24h: 0,
                pending_reboot: false,
                component_activity: None,
                last_driver_reset_unix_s: None,
                previous_boot_clean: None,
                reference_curve_stored: false,
                daily_incidents: None,
                session_profile: None,
                daily_paused: false,
                daily_paused_by_reset: false,
                file_recovery: Vec::new(),
                tuning_revision: 1,
                tdr_monitoring_error: None,
            }),
        }));

        let resp = execute_with_client(&mut client, &cli.command).unwrap();
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        assert_eq!(client.sent.len(), 1);
        let ServiceRequest::ApplyProfile { profile, mode } = &client.sent[0] else {
            panic!("expected ApplyProfile, got {:?}", client.sent[0]);
        };
        assert_eq!(*mode, ApplyMode::Daily);
        // A preset keeps the app's name for it.
        assert_eq!(profile.name, "Balanced · Standard");

        let custom = Cli::parse_from(["millivolt-cli", "apply", "--mv", "900"]);
        let Command::Apply(args) = &custom.command else {
            panic!("expected apply");
        };
        let ServiceRequest::ApplyProfile { profile, .. } = build_apply_request(args, None).unwrap()
        else {
            panic!("expected ApplyProfile");
        };
        assert_eq!(profile.name, "CLI Profile (custom-900mv)");
    }

    #[test]
    fn cli_components_map_to_typed_requests_and_reject_unknown_ids() {
        let install = Cli::parse_from([
            "millivolt-cli",
            "components",
            "install",
            "presentmon-service",
            "--wait",
        ]);
        let mut client = MockServiceClient::new();
        client.push_response(Ok(ServiceResponse::Error {
            error: ServiceError::ComponentBusy,
        }));
        let _ = execute_with_client(&mut client, &install.command).unwrap();
        assert_eq!(
            client.sent,
            vec![ServiceRequest::InstallComponent {
                component: ComponentId::PresentMonService
            }]
        );
        assert!(
            Cli::try_parse_from(["millivolt-cli", "components", "install", "C:\\evil.exe"])
                .is_err()
        );
        let refresh = Cli::parse_from(["millivolt-cli", "components", "refresh"]);
        let mut client = MockServiceClient::new();
        client.push_response(Ok(ServiceResponse::Error {
            error: ServiceError::ComponentBusy,
        }));
        let _ = execute_with_client(&mut client, &refresh.command).unwrap();
        assert_eq!(client.sent, vec![ServiceRequest::RefreshComponentManifest]);

        let remove = Cli::parse_from(["millivolt-cli", "components", "remove", "pawnio-driver"]);
        let mut client = MockServiceClient::new();
        client.push_response(Ok(ServiceResponse::Error {
            error: ServiceError::ComponentBusy,
        }));
        let _ = execute_with_client(&mut client, &remove.command).unwrap();
        assert_eq!(
            client.sent,
            vec![ServiceRequest::RemoveComponent {
                component: ComponentId::PawnIoDriver
            }]
        );

        let off = Cli::parse_from(["millivolt-cli", "components", "auto-update", "off"]);
        let mut client = MockServiceClient::new();
        client.push_response(Ok(ServiceResponse::Error {
            error: ServiceError::ComponentBusy,
        }));
        let _ = execute_with_client(&mut client, &off.command).unwrap();
        assert_eq!(
            client.sent,
            vec![ServiceRequest::SetAutoUpdate { enabled: false }]
        );
    }

    #[test]
    fn cli_safe_mode_enter_and_clear_map_correctly() {
        let enter = Cli::parse_from(["millivolt-cli", "safe-mode", "enter"]);
        let clear = Cli::parse_from(["millivolt-cli", "safe-mode", "clear"]);
        let mut client = MockServiceClient::new();
        let dummy = ServiceState {
            active_tuning: ActiveTuningState::Stock,
            daily_profile: None,
            auto_apply: AutoApplySettings::default(),
            safety: SafetyState::Normal,
            storage: StorageHealth::Healthy,
            unclean_stops_24h: 0,
            driver_resets_24h: 0,
            pending_reboot: false,
            component_activity: None,
            last_driver_reset_unix_s: None,
            previous_boot_clean: None,
            reference_curve_stored: false,
            daily_incidents: None,
            session_profile: None,
            daily_paused: false,
            daily_paused_by_reset: false,
            file_recovery: Vec::new(),
            tuning_revision: 1,
            tdr_monitoring_error: None,
        };
        client.push_response(Ok(ServiceResponse::Ok {
            state: Box::new(dummy.clone()),
        }));
        client.push_response(Ok(ServiceResponse::Ok {
            state: Box::new(dummy),
        }));

        execute_with_client(&mut client, &enter.command).unwrap();
        execute_with_client(&mut client, &clear.command).unwrap();
        assert_eq!(
            client.sent,
            vec![ServiceRequest::EnterSafeMode, ServiceRequest::ClearSafeMode]
        );
    }

    #[test]
    fn telemetry_formatter_prints_na_for_unavailable_sensors() {
        let mut mock = millivolt_shared::MockTelemetry::default();
        mock.snapshot.gpu.effective_clock_mhz = None;
        mock.snapshot.cpu.temp_c = None;
        mock.snapshot.cpu.package_w = None;
        let snap = mock.poll_snapshot();
        let batches = mock.drain_frame_batches();
        let mut ring = FrameRingBuffer::new(300);
        for b in &batches {
            ring.push_slice(&b.samples);
        }
        let text = format_telemetry_block(
            &snap,
            &mock.presentmon_status(),
            ring.len(),
            ring.capacity(),
            ring.min_max_frametime_ms(),
            2,
            true,
        );
        assert!(text.contains("Mock NVIDIA GeForce RTX 5070 Ti"));
        assert!(text.contains("2745 MHz | n/a"));
        assert!(text.contains("Temp / Util : n/a | 38.5%"));
        assert!(text.contains("Clock / Pwr : 5225 MHz | n/a"));
        assert!(text.contains("Hardware Composed: Independent Flip"));
        assert!(text.contains("Frame Ring  : 2/300 samples (+2 new)"));
    }
}
