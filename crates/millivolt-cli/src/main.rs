#![forbid(unsafe_code)]

//! Millivolt developer & operator CLI (`millivolt-cli`).
//!
//! All service subcommands run as a standard (non-elevated) user (H4) and verify
//! the named-pipe server PID against SCM before sending any request (§7.A).

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use millivolt_shared::{
    ApplyMode, ClientKind, CurveSpec, GpuSelector, MemorySpec, PIPE_NAME, PROTOCOL_VERSION,
    PresetId, ProfileId, SERVICE_NAME, ServiceClient, ServiceError, ServiceRequest,
    ServiceResponse, TuningProfile, list_presets, read_frame, write_frame,
};
use millivolt_win32::pipe::VerifiedPipeStream;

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
    /// Query live GPU tuning status from hw-service (read-only O-2 JSON).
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
}

#[derive(Args, Debug)]
struct ApplyArgs {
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
        #[arg(long)]
        enabled: bool,
        #[arg(long, default_value_t = 20)]
        delay: u32,
        #[arg(long, default_value_t = true)]
        on_resume: bool,
    },
    /// Cancel a pending logon/resume auto-apply countdown once.
    SkipNext,
}

/// Real pipe-backed [`ServiceClient`] with mandatory SCM server-PID verification (§7.A).
struct PipeServiceClient {
    stream: VerifiedPipeStream,
}

impl PipeServiceClient {
    fn connect(pipe_name: &str) -> Result<Self> {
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

fn build_apply_request(args: &ApplyArgs) -> Result<ServiceRequest> {
    let curve = if let Some(ref preset_raw) = args.preset {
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
        CurveSpec::Custom { max_mv, .. } => format!("custom-{max_mv}mv"),
        CurveSpec::Stock => "memory-only".to_string(),
    };
    let id = ProfileId::new(args.id.clone().unwrap_or(default_id))?;
    let name = args
        .name
        .clone()
        .unwrap_or_else(|| format!("CLI Profile ({id})"));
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
        Command::Apply(apply_args) => build_apply_request(apply_args)?,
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
        } => ServiceRequest::SetAutoApply {
            enabled: *enabled,
            logon_delay_s: *delay,
            on_resume: *on_resume,
        },
        Command::AutoApply {
            action: AutoApplyAction::SkipNext,
        } => ServiceRequest::SkipNextAutoApply,
        Command::Presets { .. } => unreachable!("presets is handled locally"),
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
                    .map(|p| format!("{} ({})", p.id, p.name))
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
        ServiceResponse::Error { error } => {
            bail!("service error: {error}");
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Presets { ref filter } = cli.command {
        return print_presets(filter.as_deref(), cli.json);
    }

    let mut client = PipeServiceClient::connect(&cli.pipe)?;
    let resp = execute_with_client(&mut client, &cli.command)?;
    print_response(&resp, cli.json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        ActiveTuningState, AutoApplySettings, MockServiceClient, SafetyState, ServiceState,
        StorageHealth,
    };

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
            }),
        }));

        let resp = execute_with_client(&mut client, &cli.command).unwrap();
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        assert_eq!(client.sent.len(), 1);
        assert!(matches!(
            client.sent[0],
            ServiceRequest::ApplyProfile {
                mode: ApplyMode::Daily,
                ..
            }
        ));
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
}
