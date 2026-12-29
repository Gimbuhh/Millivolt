//! Authoritative single-owner backend state & action dispatcher (`AppCore`) shared across
//! the desktop UI, system tray, Win32 `RegisterHotKey` hotkeys, overlay supervisor, and loopback
//! WebSocket API.

mod bench;
mod components;
mod driver;
mod profiles;
mod stream_deck;

pub use bench::{
    AutoTuneDecision, AutoTuneGoal, AutoTuneRecommendation, AutoTuneRecord, AutoTuneStage,
    AutoTuneState, AutoTuneTrial, BenchExportFormat, auto_tune_minutes,
};
pub use components::AppInstallerLaunch;
pub use driver::{DriverChange, driver_change};
pub use millivolt_bench_engine::auto_tune::stability::{Review, Symptom};
pub use millivolt_bench_engine::auto_tune::{SAME_POWER_AS_STOCK, same_power_as_stock};
pub use millivolt_bench_engine::stock_profile;
pub use profiles::{
    ImportPreview, IncomingProfile, RevisionComparison, StressEvidence, free_profile_id,
    same_settings, saved_with_settings, stress_evidence, taken_profile_ids,
};

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use millivolt_bench_engine::BenchEvent;
use millivolt_shared::{
    ActiveTuningState, AppSettings, ApplyMode, AutoApplySettings, BenchProgress, CaptureIndicator,
    ClientKind, ComponentsOverview, CpuSensorBackendPreference, CurveSpec, FileRecovery,
    FrameBatch, FrameRingBuffer, FrameSample, FrameStats, GameWindowState, GpuSelector,
    HotkeyAction, HotkeyBindingStatus, HotkeyConfig, HotkeySpec, MAX_FAVORITE_PROFILES,
    MAX_IGNORED_GAME_EXES, MemorySpec, MonitorInfo, OverlayLayout, OverlayPresentModeStatus,
    OverlayShortcut, OverlayVisibilityMode, PIPE_NAME, PRESET_CLASSIC_COMPACT_ID,
    PRESET_TOP_BAR_ID, PresentModeMonitor, PresentMonStatus, PresetGoal, PresetId, PresetRiskTier,
    ProfileId, ReferenceCurveDocument, SafetyState, SavedWindowBounds, ServiceError,
    ServiceRequest, ServiceResponse, ServiceState, TelemetrySnapshot, TelemetrySource, TunerStatus,
    TuningProfile, UndervoltIndicator, WsProfileEntry, WsProfileGroup, find_preset, list_presets,
    normalize_game_exe, shipped_overlay_preset, validate_auto_apply, validate_profile,
};
use millivolt_telemetry::hub::GameSearch;
use millivolt_telemetry::stall::{HUB_STAGE, Stage};
use millivolt_telemetry::{LiveTelemetryConfig, LiveTelemetryHub};

use crate::track_record::{GamingTracker, TRACK_RECORD_FILE, TrackRecordView};
use crate::trend::GpuTrend;
use millivolt_win32::autostart::{
    MILLIVOLT_RUN_VALUE, format_autostart_command, is_hkcu_autostart_enabled, set_hkcu_autostart,
};
use millivolt_win32::hotkey::{HotkeyBinding, HotkeyListener};
use millivolt_win32::monitor::enumerate_monitors;
use millivolt_win32::window::{
    ForegroundPlacement, foreground_placement, is_snipping_surface, is_task_switcher,
    windows_of_process,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::overlay_supervisor::OverlaySupervisor;
use crate::preset_families::{guess_family_for_gpu, preset_families, short_family_label};
use crate::service_bridge::{LiveServiceBridge, MockServiceBridge, ServiceBackend};
use crate::storage::DesktopPaths;
use crate::streamdeck::StreamDeckStatus;

/// Visual state mapped to the 4 borderless system tray icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayVisualState {
    Stock,
    Undervolt,
    Benchmark,
    SafeMode,
}

/// Serializable projection of a vetted preset from `VETTED_PRESETS` for the frontend UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VettedPresetDto {
    pub id: String,
    pub family: String,
    pub display_name: String,
    pub goal: PresetGoal,
    pub risk: PresetRiskTier,
    pub max_mv: u32,
    pub mhz_pct: Option<i32>,
    pub peak_mv: Option<u32>,
    pub memory: MemorySpec,
}

impl VettedPresetDto {
    pub fn all() -> Vec<Self> {
        static CACHE: OnceLock<Vec<VettedPresetDto>> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                list_presets()
                    .iter()
                    .map(|p| Self {
                        id: p.id.to_string(),
                        family: p.family.to_string(),
                        display_name: p.display_name.to_string(),
                        goal: p.goal,
                        risk: p.risk,
                        max_mv: p.max_mv,
                        mhz_pct: p.mhz_pct,
                        peak_mv: p.peak_mv,
                        memory: p.memory,
                    })
                    .collect()
            })
            .clone()
    }
}

/// Complete state snapshot used to populate a newly opened/recreated window or sync state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopStateSnapshot {
    pub mock_mode: bool,
    pub service_connected: bool,
    pub service_error: Option<String>,
    /// Set when the installed `hw-service` speaks a different protocol version than this
    /// app (`server` version), i.e. the service and the app come from different builds.
    #[serde(default)]
    pub service_protocol_mismatch: Option<u32>,
    pub service_state: Option<ServiceState>,
    pub tuner_status: Option<TunerStatus>,
    /// Resolved cap voltage in mV for the active non-stock profile (never `curve[0].mv`).
    pub active_cap_mv: Option<u32>,
    /// The clock cap the tuner read back for the active non-stock profile (the curve's highest
    /// clock), in MHz.
    pub active_cap_mhz: Option<u32>,
    pub reference_curve_captured: bool,
    pub reference_curve: Option<ReferenceCurveDocument>,
    pub settings: AppSettings,
    pub autostart_enabled: bool,
    pub vetted_presets: Vec<VettedPresetDto>,
    pub layouts: Vec<OverlayLayout>,
    pub active_layout: OverlayLayout,
    pub overlay_visible: bool,
    pub overlay_visibility_mode: OverlayVisibilityMode,
    pub overlay_showing_now: bool,
    pub overlay_running: bool,
    pub overlay_error: Option<String>,
    pub present_mode: OverlayPresentModeStatus,
    pub telemetry: Option<TelemetrySnapshot>,
    pub presentmon_status: PresentMonStatus,
    pub monitors: Vec<MonitorInfo>,
    pub hotkey_statuses: Vec<HotkeyBindingStatus>,
    /// Factory default shortcuts, so the UI can offer "Reset to default" per action.
    pub default_hotkeys: HotkeyConfig,
    /// A benchmark job (queue or quick capture) is running (amber tray icon).
    pub capture_active: bool,
    /// Benchmark progress, or the paused queue's reason while idle.
    pub bench: BenchProgress,
    pub tray_state: TrayVisualState,
    pub ws_port: u16,
    pub ws_client_count: usize,
    pub api_json_path: String,
    /// Components & Updates: last overview from `hw-service`, if fetched.
    pub components: Option<ComponentsOverview>,
    pub components_error: Option<String>,
    /// Stream Deck and the Millivolt plugin (Updates and Settings pages).
    #[serde(default)]
    pub stream_deck: StreamDeckStatus,
    /// The NVIDIA driver changed since the user last saw it (notice until dismissed).
    #[serde(default)]
    pub driver_change: Option<DriverChange>,
    /// NVIDIA driver version read at start-up, if known.
    #[serde(default)]
    pub driver_version: Option<String>,
    pub measurement_context: Option<millivolt_shared::MeasurementContext>,
    /// The app's and the service's files that were restored from a copy or lost.
    #[serde(default)]
    pub file_recovery: Vec<FileRecovery>,
    /// Folder of `settings.json`, where unreadable files are kept.
    #[serde(default)]
    pub settings_dir: String,
}

/// Compact state-sync payload broadcast to UI, tray, and WebSocket clients.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StateSyncSummary {
    #[serde(default)]
    pub tuning_only: bool,
    pub overlay_visible: bool,
    pub overlay_visibility_mode: OverlayVisibilityMode,
    pub active_overlay_preset_id: String,
    /// The active overlay layout's name.
    #[serde(default)]
    pub active_overlay_preset_name: String,
    pub active_profile: Option<ProfileId>,
    #[serde(default)]
    pub profile_known: bool,
    #[serde(skip)]
    pub service_connected: bool,
    /// Short display name of `active_profile` ("Balanced", or a custom profile's name).
    #[serde(default)]
    pub active_profile_label: Option<String>,
    pub capture_active: bool,
    /// An in-game capture waiting to start or recording (Stream Deck capture key).
    #[serde(default)]
    pub capture: Option<CaptureIndicator>,
    pub capture_result: Option<millivolt_shared::QuickCaptureResult>,
    /// The running job is a stress test (tray wording; `capture_active` is also set).
    #[serde(default)]
    pub stress_active: bool,
    pub safety: SafetyState,
    pub tray_state: TrayVisualState,
    /// Starred profiles that still resolve, in slot order (sidebar and tray menu).
    #[serde(default)]
    pub favorites: Vec<FavoriteEntry>,
    /// Vetted updates waiting for a click (tray "Updates ready" item, Updates badge).
    #[serde(default)]
    pub updates_waiting: usize,
    /// Changes whenever [`AppCore::ws_profile_groups`] would return a different list.
    #[serde(default)]
    pub profiles_rev: u32,
}

/// One starred profile as the tray and other surfaces show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteEntry {
    /// 0-based slot (matches the "Favorite 1/2/3" hotkeys).
    pub slot: usize,
    pub profile_id: ProfileId,
    /// Short display name ("Less heat · Balanced", or a custom profile's name).
    pub label: String,
}

/// Broadcast events pushed from [`AppCore`] to UI, tray, and WS clients.
#[derive(Clone, Debug)]
pub enum CoreEvent {
    ActionFailed(String),
    StateChanged(StateSyncSummary),
    Telemetry(Box<TelemetrySnapshot>),
    PresentModeChanged(OverlayPresentModeStatus),
    /// Component Manager overview or progress changed (UI only).
    ComponentsChanged,
    /// Benchmark progress or saved results changed (UI only).
    BenchChanged,
}

/// Control messages sent from `AppCore` to the dedicated hub/overlay worker thread.
enum HubControl {
    /// The saved layout. The hub loop gives it the accent before it goes to the overlay.
    UpdateLayout(Box<OverlayLayout>),
    RefreshMonitoring,
    SetCpuBackend(CpuSensorBackendPreference),
    SetManualPid(Option<u32>),
    SetIgnoredGames(Vec<String>),
    SetPresentMonPaused(bool),
    Hotkey(i32),
    Shutdown,
}

struct MutableState {
    service_connected: bool,
    service_error: Option<String>,
    service_protocol_mismatch: Option<u32>,
    /// `ServiceBackend::connection_generation` seen by the last successful poll.
    service_generation: u64,
    service_state: Option<ServiceState>,
    tuner_status: Option<TunerStatus>,
    reference_curve: Option<ReferenceCurveDocument>,
    settings: AppSettings,
    autostart_enabled: bool,
    layouts: Vec<OverlayLayout>,
    active_layout: OverlayLayout,
    last_enabled_overlay_mode: OverlayVisibilityMode,
    overlay_showing_now: bool,
    overlay_running: bool,
    overlay_error: Option<String>,
    present_mode: OverlayPresentModeStatus,
    telemetry: Option<TelemetrySnapshot>,
    telemetry_received_at: Option<Instant>,
    gpu_trend: GpuTrend,
    /// Recent frame times of the tracked game (what the overlay graph draws), for the preview.
    preview_frames: FrameRingBuffer,
    presentmon_status: PresentMonStatus,
    hotkey_statuses: Vec<HotkeyBindingStatus>,
    hotkeys_suspended: bool,
    components: Option<ComponentsOverview>,
    components_error: Option<String>,
    /// PresentMon client released while the PresentMon Service is updated.
    presentmon_paused: bool,
    stream_deck: StreamDeckStatus,
    /// NVIDIA driver version read through NVML at start-up or when the window opened.
    current_driver: Option<String>,
    current_context: Option<millivolt_shared::MeasurementContext>,
    /// The app's own files that were restored or lost, until the user dismisses it.
    file_recovery: Vec<FileRecovery>,
}

/// Configuration for initializing [`AppCore`].
#[derive(Clone, Debug)]
pub struct AppCoreConfig {
    pub mock_mode: bool,
    pub enable_overlay_process: bool,
    pub enable_global_hotkeys: bool,
    pub paths: DesktopPaths,
}

impl AppCoreConfig {
    pub fn production(mock_mode: bool) -> Self {
        Self {
            mock_mode,
            enable_overlay_process: true,
            enable_global_hotkeys: true,
            paths: if mock_mode {
                DesktopPaths::mock_user_dir()
            } else {
                DesktopPaths::default_user_dir()
            },
        }
    }

    pub fn headless_test(paths: DesktopPaths) -> Self {
        Self {
            mock_mode: true,
            enable_overlay_process: false,
            enable_global_hotkeys: false,
            paths,
        }
    }
}

pub struct AppCore {
    mock_mode: bool,
    paths: DesktopPaths,
    service: Arc<dyn ServiceBackend>,
    state: RwLock<MutableState>,
    events_tx: broadcast::Sender<CoreEvent>,
    on_hotkey: Arc<dyn Fn(i32) + Send + Sync>,
    hub_tx: Mutex<Option<std::sync::mpsc::Sender<HubControl>>>,
    hotkey_listener: Mutex<Option<HotkeyListener>>,
    enable_global_hotkeys: bool,
    ws_port: AtomicU16,
    ws_client_count: AtomicUsize,
    stop_flag: Arc<AtomicBool>,
    workers: Mutex<Vec<thread::JoinHandle<()>>>,
    /// Set while a hotkey/tray favorite apply runs, so repeated presses don't queue applies.
    favorite_apply_running: AtomicBool,
    bench: bench::BenchController,
    /// Gaming hours per everyday profile (track record).
    gaming: Mutex<GamingTracker>,
    gaming_clock: Arc<dyn millivolt_shared::Clock>,
    /// PID of the tracked game once it has delivered frame stats (a later `None` means stalled).
    frames_seen_pid: Mutex<Option<u32>>,
}

impl AppCore {
    pub fn new(config: AppCoreConfig) -> Arc<Self> {
        let service: Arc<dyn ServiceBackend> = if config.mock_mode {
            Arc::new(MockServiceBridge::new())
        } else {
            Arc::new(LiveServiceBridge::default_pipe())
        };
        Self::with_service(config, service)
    }

    pub fn with_service(config: AppCoreConfig, service: Arc<dyn ServiceBackend>) -> Arc<Self> {
        Self::with_clock(
            config,
            service,
            Arc::new(millivolt_win32::power::WindowsClock),
        )
    }

    fn with_clock(
        config: AppCoreConfig,
        service: Arc<dyn ServiceBackend>,
        gaming_clock: Arc<dyn millivolt_shared::Clock>,
    ) -> Arc<Self> {
        let settings = config.paths.load_settings();
        let mut layouts = config.paths.load_layouts();
        layouts.retain(|l| {
            !settings
                .hidden_overlay_presets
                .iter()
                .any(|h| h == &l.preset_id)
        });
        if layouts.is_empty() {
            layouts.push(OverlayLayout::classic_compact());
        }
        let active_layout = layouts
            .iter()
            .find(|l| l.preset_id == settings.active_overlay_preset_id)
            .cloned()
            .unwrap_or_else(|| layouts[0].clone());
        let last_enabled_overlay_mode = match settings.overlay_visibility_mode {
            OverlayVisibilityMode::Off => OverlayVisibilityMode::InGamesOnly,
            enabled => enabled,
        };
        let autostart_enabled = if config.mock_mode {
            false
        } else {
            is_hkcu_autostart_enabled(MILLIVOLT_RUN_VALUE).unwrap_or(false)
        };

        let (events_tx, _) = broadcast::channel(128);
        let bench = bench::BenchController::new(&config.paths.root);
        let mut gaming = GamingTracker::load(config.paths.data.join(TRACK_RECORD_FILE));
        config.paths.note_file_recovery(gaming.take_recovery());
        let file_recovery = config.paths.file_recovery();
        let mut settings = settings;
        // Transient PID override never persists across restarts (TEL-6 / CORE-5).
        settings.manual_pid = None;
        let core = Arc::new_cyclic(|weak: &std::sync::Weak<Self>| Self {
            on_hotkey: {
                let weak = weak.clone();
                Arc::new(move |id| {
                    if let Some(core) = weak.upgrade() {
                        core.dispatch_hotkey(id);
                    }
                })
            },
            mock_mode: config.mock_mode,
            paths: config.paths,
            service,
            state: RwLock::new(MutableState {
                service_connected: false,
                service_error: None,
                service_protocol_mismatch: None,
                service_generation: 0,
                service_state: None,
                tuner_status: None,
                reference_curve: None,
                settings,
                autostart_enabled,
                layouts,
                active_layout,
                last_enabled_overlay_mode,
                overlay_showing_now: false,
                overlay_running: false,
                overlay_error: None,
                present_mode: OverlayPresentModeStatus::default(),
                telemetry: None,
                telemetry_received_at: None,
                gpu_trend: GpuTrend::default(),
                preview_frames: FrameRingBuffer::default(),
                presentmon_status: PresentMonStatus::default(),
                hotkey_statuses: Vec::new(),
                hotkeys_suspended: false,
                components: None,
                components_error: None,
                presentmon_paused: false,
                stream_deck: crate::streamdeck::detect(),
                current_driver: None,
                current_context: None,
                file_recovery,
            }),
            events_tx,
            hub_tx: Mutex::new(None),
            hotkey_listener: Mutex::new(None),
            enable_global_hotkeys: config.enable_global_hotkeys,
            ws_port: AtomicU16::new(0),
            ws_client_count: AtomicUsize::new(0),
            stop_flag: Arc::new(AtomicBool::new(false)),
            workers: Mutex::new(Vec::new()),
            favorite_apply_running: AtomicBool::new(false),
            bench,
            gaming: Mutex::new(gaming),
            gaming_clock,
            frames_seen_pid: Mutex::new(None),
        });

        // Initial synchronous service refresh so first UI render has state immediately.
        core.refresh_service_state(true);
        core.recover_stress_if_needed();
        core.restore_paused_queue_if_needed();
        core.recover_auto_tune_if_needed();

        // Register global hotkeys (RegisterHotKey only, no low-level input hooks) if enabled.
        core.reapply_hotkeys();

        // Start background hub + service poller + hotkey dispatcher when running interactively.
        if config.enable_overlay_process || config.enable_global_hotkeys {
            core.start_background_workers(config.enable_overlay_process);
            // At app start, if the last check is over an hour old: fetch the newest signed manifest.
            core.refresh_manifest_if_due_in_background();
        }

        core
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events_tx.subscribe()
    }

    pub fn paths(&self) -> &DesktopPaths {
        &self.paths
    }

    pub fn set_ws_port(&self, port: u16) {
        self.ws_port.store(port, Ordering::Relaxed);
    }

    pub fn ws_port(&self) -> u16 {
        self.ws_port.load(Ordering::Relaxed)
    }

    pub fn adjust_ws_clients(&self, delta: isize) {
        if delta >= 0 {
            self.ws_client_count
                .fetch_add(delta as usize, Ordering::Relaxed);
        } else {
            let sub = (-delta) as usize;
            let _ = self
                .ws_client_count
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                    Some(v.saturating_sub(sub))
                });
        }
        self.refresh_stream_deck();
        self.emit_state_changed();
    }

    pub fn snapshot(&self) -> DesktopStateSnapshot {
        let monitors: Vec<MonitorInfo> = enumerate_monitors()
            .into_iter()
            .map(|m| MonitorInfo {
                index: m.index,
                is_primary: m.is_primary,
                width: m.monitor_rect.width(),
                height: m.monitor_rect.height(),
                dpi: m.dpi,
            })
            .collect();

        let g = match self.state.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let capture_active = self.bench.is_running();
        let tray_state = compute_tray_state(g.service_state.as_ref(), capture_active);
        let active_cap_mv = resolve_active_cap_mv(
            g.service_state.as_ref(),
            g.tuner_status.as_ref(),
            &g.settings.custom_profiles,
        );

        DesktopStateSnapshot {
            mock_mode: self.mock_mode,
            service_connected: g.service_connected,
            service_error: g.service_error.clone(),
            service_protocol_mismatch: g.service_protocol_mismatch,
            service_state: g.service_state.clone(),
            tuner_status: g.tuner_status.clone(),
            active_cap_mv,
            active_cap_mhz: resolve_active_cap_mhz(
                g.service_state.as_ref(),
                g.tuner_status.as_ref(),
            ),
            reference_curve_captured: g.reference_curve.is_some()
                || g.service_state
                    .as_ref()
                    .is_some_and(|st| st.reference_curve_stored),
            reference_curve: g.reference_curve.clone(),
            settings: g.settings.clone(),
            autostart_enabled: g.autostart_enabled,
            vetted_presets: VettedPresetDto::all(),
            layouts: g.layouts.clone(),
            active_layout: g.active_layout.clone(),
            overlay_visible: g.settings.effective_overlay_mode() != OverlayVisibilityMode::Off,
            overlay_visibility_mode: g.settings.effective_overlay_mode(),
            default_hotkeys: AppSettings::default().hotkeys,
            overlay_showing_now: g.overlay_showing_now,
            overlay_running: g.overlay_running,
            overlay_error: g.overlay_error.clone(),
            present_mode: g.present_mode.clone(),
            telemetry: g.telemetry.clone(),
            presentmon_status: g.presentmon_status.clone(),
            monitors,
            hotkey_statuses: g.hotkey_statuses.clone(),
            capture_active,
            bench: self.bench.progress(),
            tray_state,
            ws_port: self.ws_port.load(Ordering::Relaxed),
            ws_client_count: self.ws_client_count.load(Ordering::Relaxed),
            api_json_path: self.paths.api_json_path().display().to_string(),
            components: g.components.clone(),
            components_error: g.components_error.clone(),
            stream_deck: g.stream_deck.clone(),
            driver_change: driver_change(
                g.settings.known_driver.as_deref(),
                g.current_driver.as_deref(),
            ),
            driver_version: g.current_driver.clone(),
            measurement_context: g.current_context.clone(),
            settings_dir: self.paths.data.display().to_string(),
            file_recovery: g
                .file_recovery
                .iter()
                .chain(g.service_state.iter().flat_map(|s| &s.file_recovery))
                .cloned()
                .collect(),
        }
    }

    pub fn state_sync_summary(&self) -> StateSyncSummary {
        let g = match self.state.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let connected_state = g.service_state.as_ref().filter(|_| g.service_connected);
        let active_profile = connected_state.and_then(active_profile_from_state);
        let safety = connected_state
            .map(|s| s.safety.clone())
            .unwrap_or(SafetyState::Normal);
        let capture_active = self.bench.is_running();
        let tray_state = compute_tray_state(connected_state, capture_active);
        let active_profile_label = active_profile
            .as_ref()
            .map(|id| profile_label(&g.settings.custom_profiles, id));
        let favorites = favorite_entries(&g.settings);
        let updates_waiting = g
            .components
            .as_ref()
            .map_or(0, ComponentsOverview::updates_waiting);
        StateSyncSummary {
            tuning_only: g.settings.tuning_only,
            overlay_visible: g.settings.effective_overlay_mode() != OverlayVisibilityMode::Off,
            overlay_visibility_mode: g.settings.effective_overlay_mode(),
            active_overlay_preset_id: g.active_layout.preset_id.clone(),
            active_overlay_preset_name: g.active_layout.name.clone(),
            active_profile,
            profile_known: connected_state.is_some_and(|s| {
                !matches!(s.active_tuning, ActiveTuningState::ApplyMismatch { .. })
            }),
            service_connected: g.service_connected,
            active_profile_label,
            capture_active,
            capture: self.bench_capture_indicator(),
            capture_result: *self
                .bench
                .capture_result
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            stress_active: capture_active
                && self.bench.progress().kind == millivolt_shared::SessionKind::StressTest,
            safety,
            tray_state,
            favorites,
            updates_waiting,
            profiles_rev: profiles_rev(&profile_groups(&g)),
        }
    }

    /// The profiles a Stream Deck key can apply: the user's own, then the vetted presets of the
    /// detected card's family (in Tuning page order: goal, then strength).
    pub fn ws_profile_groups(&self) -> Vec<WsProfileGroup> {
        let g = match self.state.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        profile_groups(&g)
    }

    /// Call while holding the state guard so an older snapshot cannot overtake a new one.
    fn persist_settings(&self, settings: &AppSettings) -> Result<(), String> {
        self.paths.save_settings(settings).map_err(|e| {
            warn!(error = %e, "couldn't save settings.json");
            format!("Could not save settings. {e}")
        })
    }

    fn persist_live_settings(&self, settings: &AppSettings) -> Result<(), String> {
        self.persist_settings(settings)
            .map_err(|e| format!("{e} The change is active until Millivolt closes."))
    }

    /// [`Self::persist_settings`] for actions that report no error (hotkeys, tray).
    fn persist_settings_logged(&self, settings: &AppSettings) {
        let _ = self.persist_live_settings(settings);
    }

    /// Last remembered desktop window bounds, if any.
    pub fn window_bounds(&self) -> Option<SavedWindowBounds> {
        let g = match self.state.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        g.settings.window_bounds.clone()
    }

    /// Persist the desktop window's position, size, and maximized state when it changed.
    /// Does not emit a state-changed broadcast because nothing in the UI depends on it.
    pub fn save_window_bounds(&self, bounds: SavedWindowBounds) {
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        if g.settings.window_bounds.as_ref() != Some(&bounds) {
            g.settings.window_bounds = Some(bounds);
            self.persist_settings_logged(&g.settings);
        }
    }

    fn persist_layout(&self, layout: &OverlayLayout) -> Result<(), String> {
        self.paths.save_layout(layout).map_err(|e| {
            warn!(error = %e, preset = %layout.preset_id, "couldn't save the overlay layout");
            format!("The layout works until Millivolt closes, but it couldn't be saved: {e}")
        })
    }

    pub fn resolve_profile(&self, profile_id: &ProfileId) -> Option<TuningProfile> {
        let g = match self.state.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(applied) = g
            .service_state
            .as_ref()
            .and_then(ServiceState::applied_profile)
            .filter(|p| &p.id == profile_id)
        {
            return Some(applied.clone());
        }
        if let Some(custom) = g
            .settings
            .custom_profiles
            .iter()
            .find(|p| &p.id == profile_id)
        {
            return Some(custom.clone());
        }
        if let Some(ref daily) = g
            .service_state
            .as_ref()
            .and_then(|s| s.daily_profile.clone())
            && &daily.id == profile_id
        {
            return Some(daily.clone());
        }
        drop(g);

        if profile_id.as_str() == "stock" {
            return Some(TuningProfile {
                id: profile_id.clone(),
                name: "Stock".into(),
                description: "Factory stock curve and memory".into(),
                gpu: GpuSelector::Index(0),
                curve: CurveSpec::Stock,
                memory: MemorySpec::Stock,
            });
        }

        let preset = find_preset(profile_id.as_str())?;
        let preset_id = PresetId::new(preset.id).ok()?;
        Some(TuningProfile {
            id: profile_id.clone(),
            name: preset.friendly_name(),
            description: format!("{} ({} mV cap)", preset.family, preset.max_mv),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Preset { preset_id },
            memory: preset.memory,
        })
    }

    // -----------------------------------------------------------------------
    // Unified Action Handlers (called identically by UI, Tray, Hotkeys, WS)
    // -----------------------------------------------------------------------

    pub fn apply_profile(
        &self,
        profile: TuningProfile,
        mode: ApplyMode,
    ) -> Result<ServiceState, ServiceError> {
        self.refuse_while_benchmarking()?;
        self.apply_profile_unchecked(profile, mode)
    }

    /// While a benchmark runs it owns the tuning; other surfaces must abort it first.
    fn refuse_while_benchmarking(&self) -> Result<(), ServiceError> {
        if self.bench.is_running() {
            return Err(ServiceError::Validation {
                message: "A test or Auto-tune is running. Stop it first.".into(),
            });
        }
        Ok(())
    }

    fn apply_profile_unchecked(
        &self,
        profile: TuningProfile,
        mode: ApplyMode,
    ) -> Result<ServiceState, ServiceError> {
        validate_profile(&profile, None).map_err(|e| ServiceError::Validation {
            message: e.to_string(),
        })?;
        self.check_imported(&profile, mode == ApplyMode::Daily)
            .map_err(|message| ServiceError::Validation { message })?;
        match self
            .service
            .send(ServiceRequest::ApplyProfile { profile, mode })?
        {
            ServiceResponse::ApplyResult { result, state } => {
                self.update_service_cache(*state.clone(), Some(result.verified_status));
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected ApplyProfile response: {other:?}"),
            }),
        }
    }

    fn apply_profile_if_revision_unchecked(
        &self,
        profile: TuningProfile,
        mode: ApplyMode,
        expected_revision: u64,
    ) -> Result<ServiceState, ServiceError> {
        validate_profile(&profile, None).map_err(|e| ServiceError::Validation {
            message: e.to_string(),
        })?;
        // A guarded restore may only return to the exact everyday profile the service
        // still remembers. Keep all curve and memory checks, and the atomic revision guard.
        let restoring = mode == ApplyMode::Daily
            && matches!(
                self.service.send(ServiceRequest::GetState)?,
                ServiceResponse::State { state } if state.tuning_revision == expected_revision
                    && !state.daily_paused && state.daily_profile.as_ref() == Some(&profile)
            );
        self.check_imported(&profile, mode == ApplyMode::Daily && !restoring)
            .map_err(|message| ServiceError::Validation { message })?;
        match self.service.send(ServiceRequest::ApplyProfileIfRevision {
            profile: Box::new(profile),
            mode,
            expected_revision,
        })? {
            ServiceResponse::ApplyResult { result, state } => {
                self.update_service_cache(*state.clone(), Some(result.verified_status));
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected ApplyProfileIfRevision response: {other:?}"),
            }),
        }
    }

    /// A shortcut requests the latest saved settings. A service-only profile can still be applied.
    pub fn profile_for_apply(&self, id: &ProfileId) -> Option<TuningProfile> {
        let saved = self
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .settings
            .custom_profiles
            .iter()
            .find(|p| &p.id == id)
            .cloned();
        saved.or_else(|| self.resolve_profile(id))
    }

    /// Apply a profile by `ProfileId` using the user's configured WS persistence mode.
    pub fn apply_profile_by_id_for_ws(
        &self,
        profile_id: &ProfileId,
    ) -> Result<ServiceState, ServiceError> {
        let profile =
            self.profile_for_apply(profile_id)
                .ok_or_else(|| ServiceError::Validation {
                    message: format!("unknown profile_id '{}'", profile_id.as_str()),
                })?;
        let mode = match self.state.read() {
            Ok(g) => g.settings.ws_apply_mode,
            Err(p) => p.into_inner().settings.ws_apply_mode,
        };
        self.apply_profile(profile, mode)
    }

    /// Reset to Stock for a WebSocket client (Stream Deck).
    ///
    /// When `ws_apply_mode` is `Session` ("Until reboot"), applies Stock for the current session
    /// without pausing the saved everyday profile across reboots, so cycling past Stock never
    /// silently disables sign-in auto-apply. When `ws_apply_mode` is `Daily`, uses the full
    /// `reset_to_stock` escape hatch (which also pauses sign-in auto-apply).
    pub fn reset_to_stock_for_ws(&self, gpu: GpuSelector) -> Result<ServiceState, ServiceError> {
        let mode = match self.state.read() {
            Ok(g) => g.settings.ws_apply_mode,
            Err(p) => p.into_inner().settings.ws_apply_mode,
        };
        if mode == ApplyMode::Session {
            self.stop_benchmark_for_stock();
            let stock = TuningProfile {
                id: ProfileId::new("stock").map_err(|e| ServiceError::Internal {
                    message: e.to_string(),
                })?,
                name: "Stock".into(),
                description: "Factory stock curve and memory".into(),
                gpu,
                curve: CurveSpec::Stock,
                memory: MemorySpec::Stock,
            };
            match self.apply_profile_unchecked(stock, ApplyMode::Session) {
                Ok(state) => Ok(state),
                Err(ServiceError::SafeModeActive) => self.reset_to_stock_unchecked(gpu),
                Err(err) => Err(err),
            }
        } else {
            self.reset_to_stock(gpu)
        }
    }

    /// Turns the everyday profile off for good: the card goes to stock and the service forgets
    /// the profile, so it isn't applied again at the next sign-in. This is the service's
    /// "apply Stock as Daily"; "Reset GPU to Stock" keeps the everyday profile remembered
    /// (paused across reboots) so flipping the title bar's Undervolt switch back on restores it.
    pub fn clear_everyday_profile(&self) -> Result<ServiceState, ServiceError> {
        let stock = TuningProfile {
            id: ProfileId::new("stock").map_err(|e| ServiceError::Internal {
                message: e.to_string(),
            })?,
            name: "Stock".into(),
            description: "Factory stock curve and memory".into(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Stock,
            memory: MemorySpec::Stock,
        };
        self.apply_profile(stock, ApplyMode::Daily)
    }

    /// "Reset GPU to Stock" always works: a running benchmark is aborted first (it restores
    /// the prior tuning), then the GPU goes to stock.
    pub fn reset_to_stock(&self, gpu: GpuSelector) -> Result<ServiceState, ServiceError> {
        self.stop_benchmark_for_stock();
        self.reset_to_stock_unchecked(gpu)
    }

    fn reset_to_stock_unchecked(&self, gpu: GpuSelector) -> Result<ServiceState, ServiceError> {
        match self.service.send(ServiceRequest::ResetToStock { gpu })? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.refresh_tuner_status_only(gpu);
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected ResetToStock response: {other:?}"),
            }),
        }
    }

    fn reset_to_stock_if_revision_unchecked(
        &self,
        gpu: GpuSelector,
        expected_revision: u64,
    ) -> Result<ServiceState, ServiceError> {
        match self.service.send(ServiceRequest::ResetToStockIfRevision {
            gpu,
            expected_revision,
        })? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.refresh_tuner_status_only(gpu);
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected ResetToStockIfRevision response: {other:?}"),
            }),
        }
    }

    pub fn capture_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError> {
        self.refuse_while_benchmarking()?;
        self.capture_reference_curve_unchecked(gpu)
    }

    fn capture_reference_curve_unchecked(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError> {
        match self
            .service
            .send(ServiceRequest::CaptureReferenceCurve { gpu })?
        {
            ServiceResponse::ReferenceCurve { curve } => {
                if let Ok(mut g) = self.state.write() {
                    g.reference_curve = Some(*curve.clone());
                }
                self.emit_state_changed();
                Ok(*curve)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected CaptureReferenceCurve response: {other:?}"),
            }),
        }
    }

    pub fn skip_next_auto_apply(&self) -> Result<ServiceState, ServiceError> {
        match self.service.send(ServiceRequest::SkipNextAutoApply)? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected SkipNextAutoApply response: {other:?}"),
            }),
        }
    }

    pub fn set_auto_apply(
        &self,
        settings: AutoApplySettings,
    ) -> Result<ServiceState, ServiceError> {
        validate_auto_apply(&settings).map_err(|e| ServiceError::Validation {
            message: e.to_string(),
        })?;
        match self.service.send(ServiceRequest::SetAutoApply {
            enabled: settings.enabled,
            logon_delay_s: settings.logon_delay_s,
            on_resume: settings.on_resume,
        })? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected SetAutoApply response: {other:?}"),
            }),
        }
    }

    pub fn enter_safe_mode(&self) -> Result<ServiceState, ServiceError> {
        match self.service.send(ServiceRequest::EnterSafeMode)? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.refresh_tuner_status_only(GpuSelector::Index(0));
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected EnterSafeMode response: {other:?}"),
            }),
        }
    }

    pub fn clear_safe_mode(&self) -> Result<ServiceState, ServiceError> {
        match self.service.send(ServiceRequest::ClearSafeMode)? {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state.clone(), None);
                self.emit_state_changed();
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected ClearSafeMode response: {other:?}"),
            }),
        }
    }

    /// Forget which files were restored or lost, in the app and in the service.
    pub fn dismiss_file_recovery(&self) -> Result<(), String> {
        self.paths
            .dismiss_file_recovery()
            .map_err(|e| e.to_string())?;
        let ask_service = {
            let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
            g.file_recovery.clear();
            g.service_state
                .as_ref()
                .is_some_and(|s| !s.file_recovery.is_empty())
        };
        self.emit_state_changed();
        if !ask_service {
            return Ok(());
        }
        match self
            .service
            .send(ServiceRequest::DismissFileRecovery {})
            .map_err(|e| e.to_string())?
        {
            ServiceResponse::Ok { state } => {
                self.update_service_cache(*state, None);
                self.emit_state_changed();
                Ok(())
            }
            ServiceResponse::Error { error } => Err(error.to_string()),
            other => Err(format!(
                "unexpected DismissFileRecovery response: {other:?}"
            )),
        }
    }

    pub fn save_custom_profile(
        &self,
        profile: TuningProfile,
    ) -> Result<Vec<TuningProfile>, String> {
        validate_profile(&profile, None).map_err(|e| e.to_string())?;
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let mut settings = g.settings.clone();
        if let Some(existing) = settings
            .custom_profiles
            .iter_mut()
            .find(|p| p.id == profile.id)
        {
            if !profiles::same_settings(existing, &profile) {
                settings.profile_revisions.push(existing.clone());
            }
            *existing = profile;
        } else {
            settings.custom_profiles.push(profile);
        }
        profiles::bound_history(&mut settings);
        self.persist_settings(&settings)?;
        let updated = settings.custom_profiles.clone();
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(updated)
    }

    /// Move `dragged_id` to the position currently occupied by `target_id` and persist the new
    /// order. No-op when the IDs match or either profile is missing.
    pub fn reorder_custom_profile(
        &self,
        dragged_id: &ProfileId,
        target_id: &ProfileId,
    ) -> Result<Vec<TuningProfile>, String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        if dragged_id == target_id {
            return Ok(g.settings.custom_profiles.clone());
        }
        let Some(from) = g
            .settings
            .custom_profiles
            .iter()
            .position(|p| &p.id == dragged_id)
        else {
            return Ok(g.settings.custom_profiles.clone());
        };
        let Some(to) = g
            .settings
            .custom_profiles
            .iter()
            .position(|p| &p.id == target_id)
        else {
            return Ok(g.settings.custom_profiles.clone());
        };
        let moved = g.settings.custom_profiles.remove(from);
        g.settings.custom_profiles.insert(to, moved);
        let updated = g.settings.custom_profiles.clone();
        let saved = self.persist_live_settings(&g.settings);
        drop(g);
        self.emit_state_changed();
        saved?;
        Ok(updated)
    }

    pub fn delete_custom_profile(
        &self,
        profile_id: &ProfileId,
    ) -> Result<Vec<TuningProfile>, String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        g.settings.custom_profiles.retain(|p| &p.id != profile_id);
        g.settings.profile_revisions.retain(|p| &p.id != profile_id);
        for slot in &mut g.settings.favorite_profiles {
            if slot.as_ref() == Some(profile_id) {
                *slot = None;
            }
        }
        let updated = g.settings.custom_profiles.clone();
        let saved = self.persist_live_settings(&g.settings);
        drop(g);
        self.emit_state_changed();
        saved?;
        Ok(updated)
    }

    /// Star or unstar a profile. Starring takes the first empty slot; with all
    /// [`MAX_FAVORITE_PROFILES`] slots taken it fails. Returns the new slots.
    pub fn toggle_favorite(
        &self,
        profile_id: &ProfileId,
    ) -> Result<[Option<ProfileId>; MAX_FAVORITE_PROFILES], String> {
        if self.resolve_profile(profile_id).is_none() {
            return Err(format!("unknown profile '{}'", profile_id.as_str()));
        }
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let slots = &mut g.settings.favorite_profiles;
        if let Some(slot) = slots.iter_mut().find(|s| s.as_ref() == Some(profile_id)) {
            *slot = None;
        } else if let Some(slot) = slots.iter_mut().find(|s| s.is_none()) {
            *slot = Some(profile_id.clone());
        } else {
            return Err(format!(
                "You can star up to {MAX_FAVORITE_PROFILES} profiles. Remove one first."
            ));
        }
        let updated = g.settings.favorite_profiles.clone();
        let saved = self.persist_live_settings(&g.settings);
        drop(g);
        self.emit_state_changed();
        saved?;
        Ok(updated)
    }

    /// The profile starred in `slot` (0-based), resolved to a full profile.
    pub fn favorite_profile(&self, slot: usize) -> Option<TuningProfile> {
        let id = match self.state.read() {
            Ok(g) => g.settings.favorite_profiles.get(slot).cloned().flatten(),
            Err(p) => p
                .into_inner()
                .settings
                .favorite_profiles
                .get(slot)
                .cloned()
                .flatten(),
        }?;
        self.profile_for_apply(&id)
    }

    /// Apply the favorite in `slot` as the everyday profile, on a worker thread so the hotkey
    /// pump and the tray stay responsive. Ignored while a previous favorite apply still runs.
    pub fn apply_favorite_in_background(self: &Arc<Self>, slot: usize) {
        let Some(profile) = self.favorite_profile(slot) else {
            return;
        };
        if self.favorite_apply_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let core = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("millivolt-favorite-apply".into())
            .spawn(move || {
                if let Err(err) = core.apply_profile(profile, ApplyMode::Daily) {
                    warn!(error = %err, slot, "applying favorite profile failed");
                    let _ = core.events_tx.send(CoreEvent::ActionFailed(format!(
                        "Could not apply the favorite. {err}"
                    )));
                }
                core.favorite_apply_running.store(false, Ordering::Release);
            });
        if let Err(err) = spawned {
            warn!(error = %err, "failed to spawn favorite apply thread");
            let _ = self.events_tx.send(CoreEvent::ActionFailed(format!(
                "Could not start applying the favorite. {err}"
            )));
            self.favorite_apply_running.store(false, Ordering::Release);
        }
    }

    /// Emergency reset shortcut: the same as **Reset GPU to Stock** (a running test stops
    /// first, and the everyday profile is paused across reboots), on a worker thread so the
    /// hotkey pump stays responsive. It works in Safe Mode and with Tuning only on.
    pub fn reset_to_stock_in_background(self: &Arc<Self>) {
        let core = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("millivolt-emergency-reset".into())
            .spawn(move || {
                if let Err(err) = core.reset_to_stock(GpuSelector::Index(0)) {
                    warn!(error = %err, "emergency reset to Stock failed");
                    let _ = core.events_tx.send(CoreEvent::ActionFailed(format!(
                        "Could not confirm Stock. {err}"
                    )));
                }
            });
        if let Err(err) = spawned {
            warn!(error = %err, "failed to spawn emergency reset thread");
            let _ = self.events_tx.send(CoreEvent::ActionFailed(format!(
                "Could not start the reset to Stock. {err}"
            )));
        }
    }

    /// Recent frame times of the tracked game, as the overlay's graph has them.
    pub fn preview_frames(&self) -> FrameRingBuffer {
        match self.state.read() {
            Ok(g) => g.preview_frames.clone(),
            Err(p) => p.into_inner().preview_frames.clone(),
        }
    }

    /// Recent GPU temperature and power, for the graphs of a newly opened window.
    pub fn gpu_trend(&self) -> GpuTrend {
        match self.state.read() {
            Ok(g) => g.gpu_trend.clone(),
            Err(p) => p.into_inner().gpu_trend.clone(),
        }
    }

    pub fn toggle_overlay(&self) -> bool {
        self.apply_overlay_shortcut(|_| OverlayShortcut::RestoreLast) != OverlayVisibilityMode::Off
    }

    pub fn cycle_overlay_mode(&self, skip: Option<OverlayVisibilityMode>) -> OverlayVisibilityMode {
        self.apply_overlay_shortcut(|_| OverlayShortcut::Cycle { skip })
    }

    pub(crate) fn press_overlay_shortcut(&self) -> OverlayVisibilityMode {
        self.apply_overlay_shortcut(|settings| settings.overlay_shortcut)
    }

    pub fn tuning_only(&self) -> bool {
        self.state
            .read()
            .map(|g| g.settings.tuning_only)
            .unwrap_or(true)
    }

    pub fn set_overlay_shortcut(&self, shortcut: OverlayShortcut) -> Result<(), String> {
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            let mut settings = g.settings.clone();
            settings.overlay_shortcut = shortcut;
            self.persist_settings(&settings)?;
            g.settings = settings;
        }
        self.emit_state_changed();
        Ok(())
    }

    pub fn set_theme(&self, theme: millivolt_shared::AppTheme) -> Result<(), String> {
        self.edit_appearance(|s| s.theme = theme)
    }

    pub fn set_accent(&self, accent: millivolt_shared::AppAccent) -> Result<(), String> {
        self.edit_appearance(|s| s.accent = accent)?;
        // The overlay's voltage follows the accent.
        let layout = self
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .active_layout
            .clone();
        self.send_hub_control(HubControl::UpdateLayout(Box::new(layout)));
        Ok(())
    }

    fn edit_appearance(
        &self,
        edit: impl FnOnce(&mut millivolt_shared::AppSettings),
    ) -> Result<(), String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let mut settings = g.settings.clone();
        edit(&mut settings);
        self.persist_settings(&settings)?;
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(())
    }

    pub fn set_overlay_visibility_mode(
        &self,
        mode: OverlayVisibilityMode,
    ) -> OverlayVisibilityMode {
        self.change_overlay_mode(|_| mode)
    }

    fn apply_overlay_shortcut(
        &self,
        choose: impl FnOnce(&AppSettings) -> OverlayShortcut,
    ) -> OverlayVisibilityMode {
        self.change_overlay_mode(|g| {
            choose(&g.settings).next(
                g.settings.effective_overlay_mode(),
                g.last_enabled_overlay_mode,
            )
        })
    }

    fn change_overlay_mode(
        &self,
        choose: impl FnOnce(&MutableState) -> OverlayVisibilityMode,
    ) -> OverlayVisibilityMode {
        let mode = {
            let mut g = match self.state.write() {
                Ok(guard) => guard,
                Err(p) => p.into_inner(),
            };
            if g.settings.tuning_only {
                return OverlayVisibilityMode::Off;
            }
            let mode = choose(&g);
            if mode != OverlayVisibilityMode::Off {
                g.last_enabled_overlay_mode = mode;
            }
            g.settings.overlay_visibility_mode = mode;
            g.settings.overlay_visible_on_start = mode != OverlayVisibilityMode::Off;
            self.persist_settings_logged(&g.settings);
            mode
        };
        self.send_hub_control(HubControl::RefreshMonitoring);
        self.emit_state_changed();
        mode
    }

    /// Show `layout` and save it.
    pub fn update_overlay_layout(&self, layout: OverlayLayout) -> Result<OverlayLayout, String> {
        self.show_overlay_layout(layout.clone())?;
        self.persist_shown_layout(&layout)?;
        Ok(layout)
    }

    /// Save a preview without reapplying a stale slider position or recreating a deleted preset.
    pub fn persist_shown_layout(&self, layout: &OverlayLayout) -> Result<(), String> {
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        if g.layouts.contains(layout) {
            self.persist_layout(layout)?;
            self.persist_live_settings(&g.settings)?;
        }
        Ok(())
    }

    /// Show `layout` without saving it.
    pub fn show_overlay_layout(&self, layout: OverlayLayout) -> Result<(), String> {
        layout.validate().map_err(|e| e.to_string())?;
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            if let Some(existing) = g
                .layouts
                .iter_mut()
                .find(|l| l.preset_id == layout.preset_id)
            {
                *existing = layout.clone();
            } else {
                g.layouts.push(layout.clone());
            }
            g.active_layout = layout.clone();
            g.settings.active_overlay_preset_id = layout.preset_id.clone();
            g.settings
                .hidden_overlay_presets
                .retain(|h| h != &layout.preset_id);
        }

        self.send_hub_control(HubControl::UpdateLayout(Box::new(layout)));
        self.emit_state_changed();
        Ok(())
    }

    pub fn select_overlay_preset(&self, preset_id: &str) -> Result<OverlayLayout, String> {
        let save_error;
        let chosen = {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            let found = g
                .layouts
                .iter()
                .find(|l| l.preset_id == preset_id)
                .cloned()
                .ok_or_else(|| format!("unknown overlay preset '{preset_id}'"))?;
            g.active_layout = found.clone();
            g.settings.active_overlay_preset_id = found.preset_id.clone();
            save_error = self.persist_live_settings(&g.settings).err();
            found
        };
        self.send_hub_control(HubControl::UpdateLayout(Box::new(chosen.clone())));
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(chosen)
    }

    pub fn reset_overlay_preset(&self, preset_id: &str) -> Result<OverlayLayout, String> {
        let fresh = shipped_overlay_preset(preset_id)
            .ok_or_else(|| format!("'{preset_id}' is not a built-in preset"))?;
        if preset_id == PRESET_CLASSIC_COMPACT_ID || preset_id == PRESET_TOP_BAR_ID {
            let _ = self.paths.delete_layout(preset_id);
        }
        self.update_overlay_layout(fresh)
    }

    pub fn delete_overlay_layout(&self, preset_id: &str) -> Result<Vec<OverlayLayout>, String> {
        let mut save_error = None;
        let (layouts, next_active) = {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            if g.layouts.len() <= 1 || !g.layouts.iter().any(|l| l.preset_id == preset_id) {
                return Err("Keep at least one overlay preset.".into());
            }
            let _ = self.paths.delete_layout(preset_id);
            g.layouts.retain(|l| l.preset_id != preset_id);
            let mut settings_dirty = false;
            if (preset_id == PRESET_CLASSIC_COMPACT_ID || preset_id == PRESET_TOP_BAR_ID)
                && !g
                    .settings
                    .hidden_overlay_presets
                    .iter()
                    .any(|h| h == preset_id)
            {
                g.settings.hidden_overlay_presets.push(preset_id.to_owned());
                settings_dirty = true;
            }
            let mut switched = None;
            if g.active_layout.preset_id == preset_id {
                let fallback = g
                    .layouts
                    .first()
                    .cloned()
                    .unwrap_or_else(OverlayLayout::classic_compact);
                g.active_layout = fallback.clone();
                g.settings.active_overlay_preset_id = fallback.preset_id.clone();
                settings_dirty = true;
                switched = Some(fallback);
            }
            if settings_dirty {
                save_error = self.persist_live_settings(&g.settings).err();
            }
            (g.layouts.clone(), switched)
        };
        if let Some(layout) = next_active {
            self.send_hub_control(HubControl::UpdateLayout(Box::new(layout)));
        }
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(layouts)
    }

    pub fn cycle_overlay_preset(&self) -> OverlayLayout {
        let next = {
            let mut g = match self.state.write() {
                Ok(guard) => guard,
                Err(p) => p.into_inner(),
            };
            let idx = g
                .layouts
                .iter()
                .position(|l| l.preset_id == g.active_layout.preset_id)
                .map(|i| (i + 1) % g.layouts.len().max(1))
                .unwrap_or(0);
            let chosen = g
                .layouts
                .get(idx)
                .cloned()
                .unwrap_or_else(OverlayLayout::classic_compact);
            g.active_layout = chosen.clone();
            g.settings.active_overlay_preset_id = chosen.preset_id.clone();
            self.persist_settings_logged(&g.settings);
            chosen
        };
        self.send_hub_control(HubControl::UpdateLayout(Box::new(next.clone())));
        self.emit_state_changed();
        next
    }

    pub fn update_hotkeys(
        &self,
        hotkeys: HotkeyConfig,
    ) -> Result<Vec<HotkeyBindingStatus>, String> {
        let save_error;
        // Validate every non-empty binding via `HotkeySpec::parse` and canonicalize display text.
        let mut canonical = HotkeyConfig::default();
        for action in HotkeyAction::ALL {
            *canonical.binding_mut(action) =
                canonicalize_hotkey(&hotkeys.binding(action).cloned())?;
        }
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            for action in HotkeyAction::ALL {
                if let Some(binding) = canonical.binding(action)
                    && g.settings.hotkeys.binding(action) != Some(binding)
                    && reserved_by_windows(binding)
                {
                    return Err("Windows reserves F12 and Shift+F12. Add Ctrl or Alt.".into());
                }
            }
            g.settings.hotkeys = canonical;
            save_error = self.persist_live_settings(&g.settings).err();
        }
        let statuses = self.reapply_hotkeys();
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(statuses)
    }

    /// Temporarily pause global `RegisterHotKey` while the user records a shortcut in Settings.
    pub fn set_hotkeys_suspended(&self, suspended: bool) {
        {
            let mut g = match self.state.write() {
                Ok(guard) => guard,
                Err(p) => p.into_inner(),
            };
            if g.hotkeys_suspended == suspended {
                return;
            }
            g.hotkeys_suspended = suspended;
        }
        if suspended {
            if let Ok(mut guard) = self.hotkey_listener.lock() {
                *guard = None;
            }
        } else {
            self.reapply_hotkeys();
        }
    }

    pub fn set_cpu_sensor_backend(
        &self,
        backend: CpuSensorBackendPreference,
    ) -> Result<(), String> {
        let save_error;
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            g.settings.cpu_sensor_backend = backend;
            save_error = self.persist_live_settings(&g.settings).err();
        }
        self.send_hub_control(HubControl::SetCpuBackend(backend));
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(())
    }

    pub fn set_manual_pid(&self, pid: Option<u32>) -> Result<(), String> {
        if let Some(0) = pid {
            return Err("PID must be greater than 0".into());
        }
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            // Kept in memory only (TEL-6 / CORE-5) so a stale PID never blocks detection after restart.
            g.settings.manual_pid = pid;
        }
        self.send_hub_control(HubControl::SetManualPid(pid));
        self.emit_state_changed();
        Ok(())
    }

    /// Clear cached telemetry once no fresh snapshot has arrived for 5 seconds (TEL-2),
    /// so the app never shows frozen readings as live when the telemetry worker stalls.
    pub(crate) fn expire_stale_telemetry(&self) {
        const TELEMETRY_STALE_TIMEOUT: Duration = Duration::from_secs(5);
        let expired = if let Ok(mut g) = self.state.write() {
            if g.telemetry.is_some()
                && g.telemetry_received_at
                    .is_some_and(|at| at.elapsed() >= TELEMETRY_STALE_TIMEOUT)
            {
                g.telemetry = None;
                g.telemetry_received_at = None;
                true
            } else {
                false
            }
        } else {
            false
        };
        if expired {
            self.emit_state_changed();
        }
    }

    /// Mark an executable as "Not a game": automatic detection skips it from now on, and if it
    /// is the currently tracked game it is dropped immediately.
    pub fn ignore_game_exe(&self, exe: &str) -> Result<Vec<String>, String> {
        let name = normalize_game_exe(exe).map_err(|e| e.to_string())?;
        self.update_ignored_games(|list| {
            if list.contains(&name) {
                return Ok(());
            }
            if list.len() >= MAX_IGNORED_GAME_EXES {
                return Err(format!(
                    "You can ignore at most {MAX_IGNORED_GAME_EXES} apps."
                ));
            }
            list.push(name);
            list.sort();
            Ok(())
        })
    }

    /// Remove an executable from the "Not a game" list.
    pub fn unignore_game_exe(&self, exe: &str) -> Result<Vec<String>, String> {
        let name = normalize_game_exe(exe).map_err(|e| e.to_string())?;
        self.update_ignored_games(|list| {
            list.retain(|e| *e != name);
            Ok(())
        })
    }

    fn update_ignored_games(
        &self,
        edit: impl FnOnce(&mut Vec<String>) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        let save_error;
        let updated = {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            edit(&mut g.settings.ignored_game_exes)?;
            save_error = self.persist_live_settings(&g.settings).err();
            g.settings.ignored_game_exes.clone()
        };
        self.send_hub_control(HubControl::SetIgnoredGames(updated.clone()));
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(updated)
    }

    pub fn set_ws_apply_mode(&self, mode: ApplyMode) -> Result<(), String> {
        let save_error;
        {
            let mut g = self
                .state
                .write()
                .map_err(|_| "state lock poisoned".to_string())?;
            g.settings.ws_apply_mode = mode;
            save_error = self.persist_live_settings(&g.settings).err();
        }
        self.emit_state_changed();
        if let Some(e) = save_error {
            return Err(e);
        }
        Ok(())
    }

    pub fn set_windows_autostart(&self, enabled: bool) -> Result<bool, String> {
        if self.mock_mode {
            if let Ok(mut g) = self.state.write() {
                g.autostart_enabled = enabled;
            }
            self.emit_state_changed();
            return Ok(enabled);
        }
        let cmd = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Some(format_autostart_command(&exe))
        } else {
            None
        };
        set_hkcu_autostart(MILLIVOLT_RUN_VALUE, cmd.as_deref()).map_err(|e| e.to_string())?;
        if let Ok(mut g) = self.state.write() {
            g.autostart_enabled = enabled;
        }
        self.emit_state_changed();
        Ok(enabled)
    }

    // -----------------------------------------------------------------------
    // Service polling, Hotkey registration & Background Hub
    // -----------------------------------------------------------------------

    pub fn refresh_service_state(&self, include_tuner_status: bool) {
        match self.service.send(ServiceRequest::GetState) {
            Ok(ServiceResponse::State { state }) => {
                let prev_state = self.state.read().ok().and_then(|g| g.service_state.clone());
                let tuning_changed =
                    prev_state.as_ref().map(|s| &s.active_tuning) != Some(&state.active_tuning);
                let state_changed = prev_state.as_ref() != Some(state.as_ref());
                let activity = state.component_activity.clone();
                self.recover_benchmark_if_needed(&state);
                // Back after being unreachable, or silently reconnected to a restarted service:
                // its component list may have changed (e.g. a newer bundled manifest).
                let generation = self.service.connection_generation();
                let reconnected = self
                    .state
                    .write()
                    .map(|mut g| {
                        let fresh = !g.service_connected || g.service_generation != generation;
                        g.service_generation = generation;
                        fresh
                    })
                    .unwrap_or(false);

                let ref_stored = state.reference_curve_stored;
                self.update_service_cache(*state, None);
                self.on_component_activity(activity.as_ref());
                if reconnected {
                    let _ = self.refresh_components();
                    self.emit_state_changed();
                }

                let need_ref_curve = ref_stored
                    && (reconnected
                        || self
                            .state
                            .read()
                            .ok()
                            .is_some_and(|g| g.reference_curve.is_none()));
                if need_ref_curve
                    && let Ok(ServiceResponse::ReferenceCurve { curve }) =
                        self.service.send(ServiceRequest::GetReferenceCurve {
                            gpu: GpuSelector::Index(0),
                        })
                    && let Ok(mut g) = self.state.write()
                {
                    g.reference_curve = Some(*curve);
                }

                if include_tuner_status || tuning_changed {
                    self.refresh_tuner_status_only(GpuSelector::Index(0));
                }
                if state_changed || need_ref_curve {
                    self.emit_state_changed();
                }
            }
            Ok(ServiceResponse::Error { error }) => {
                let mut disconnected = false;
                if let Ok(mut g) = self.state.write() {
                    disconnected = g.service_connected;
                    g.service_connected = false;
                    g.service_error = Some(error.to_string());
                }
                if disconnected {
                    self.emit_state_changed();
                }
            }
            Err(err) => {
                let was_connected = self
                    .state
                    .read()
                    .map(|g| g.service_connected)
                    .unwrap_or(false);
                if let Ok(mut g) = self.state.write() {
                    g.service_connected = false;
                    g.service_protocol_mismatch = match &err {
                        ServiceError::ProtocolVersionMismatch { server, .. } => Some(*server),
                        _ => None,
                    };
                    g.service_error = Some(err.to_string());
                }
                if was_connected {
                    self.emit_state_changed();
                }
            }
            _ => {}
        }
    }

    fn refresh_tuner_status_only(&self, gpu: GpuSelector) {
        if let Ok(ServiceResponse::TunerStatus { status }) =
            self.service.send(ServiceRequest::GetTunerStatus { gpu })
            && let Ok(mut g) = self.state.write()
        {
            g.tuner_status = Some(*status);
        }
    }

    fn update_service_cache(&self, state: ServiceState, status: Option<TunerStatus>) {
        if let Ok(mut g) = self.state.write() {
            g.service_connected = true;
            g.service_error = None;
            g.service_protocol_mismatch = None;
            g.service_state = Some(state);
            if let Some(st) = status {
                g.tuner_status = Some(st);
            }
        }
    }

    fn dispatch_hotkey(self: &Arc<Self>, id: i32) {
        if HotkeyAction::from_win32_id(id) == Some(HotkeyAction::ResetToStock) {
            self.reset_to_stock_in_background();
        } else {
            self.send_hub_control(HubControl::Hotkey(id));
        }
    }

    fn reapply_hotkeys(&self) -> Vec<HotkeyBindingStatus> {
        let (cfg, suspended) = {
            let g = match self.state.read() {
                Ok(guard) => guard,
                Err(p) => p.into_inner(),
            };
            (g.settings.hotkeys.clone(), g.hotkeys_suspended)
        };

        // Always drop old listener first so we never conflict with our own previous bindings.
        if let Ok(mut guard) = self.hotkey_listener.lock() {
            *guard = None;
        }

        let pairs = HotkeyAction::ALL.map(|action| (action, cfg.binding(action).cloned()));

        let mut seen_combos: HashSet<(u32, u8)> = HashSet::new();
        let mut to_register = Vec::new();
        let mut statuses = Vec::with_capacity(pairs.len());

        for (action, raw_opt) in pairs {
            let Some(raw) = raw_opt else {
                statuses.push(HotkeyBindingStatus {
                    action,
                    shortcut: None,
                    registered: false,
                    conflict: None,
                });
                continue;
            };
            match HotkeySpec::parse(&raw) {
                Ok(spec) => {
                    let mod_bits = u8::from(spec.modifiers.ctrl)
                        | (u8::from(spec.modifiers.shift) << 1)
                        | (u8::from(spec.modifiers.alt) << 2)
                        | (u8::from(spec.modifiers.win) << 3);
                    if !seen_combos.insert((spec.vk, mod_bits)) {
                        statuses.push(HotkeyBindingStatus {
                            action,
                            shortcut: Some(spec.display.clone()),
                            registered: false,
                            conflict: Some(format!(
                                "{} is already used by another Millivolt shortcut.",
                                spec.display
                            )),
                        });
                        continue;
                    }
                    to_register.push(HotkeyBinding {
                        id: action.win32_id(),
                        spec: spec.clone(),
                    });
                    statuses.push(HotkeyBindingStatus {
                        action,
                        shortcut: Some(spec.display),
                        registered: !self.enable_global_hotkeys || !suspended,
                        conflict: None,
                    });
                }
                Err(err) => {
                    statuses.push(HotkeyBindingStatus {
                        action,
                        shortcut: Some(raw),
                        registered: false,
                        conflict: Some(err.to_string()),
                    });
                }
            }
        }

        if self.enable_global_hotkeys && !suspended && !to_register.is_empty() {
            match HotkeyListener::start_partial_with_notify(
                to_register,
                Some(self.on_hotkey.clone()),
            ) {
                Ok((listener, failures)) => {
                    for fail in failures {
                        if let Some(action) = HotkeyAction::from_win32_id(fail.id)
                            && let Some(st) = statuses.iter_mut().find(|s| s.action == action)
                        {
                            st.registered = false;
                            st.conflict = Some(fail.message);
                        }
                    }
                    if let Ok(mut guard) = self.hotkey_listener.lock() {
                        *guard = Some(listener);
                    }
                }
                Err(err) => {
                    warn!(error = %err, "HotkeyListener failed to start");
                    for st in &mut statuses {
                        if st.shortcut.is_some() && st.conflict.is_none() {
                            st.registered = false;
                            st.conflict = Some(err.to_string());
                        }
                    }
                }
            }
        }

        if let Ok(mut g) = self.state.write() {
            g.hotkey_statuses = statuses.clone();
        }
        statuses
    }

    fn start_background_workers(self: &Arc<Self>, enable_overlay: bool) {
        let (tx, rx) = std::sync::mpsc::channel::<HubControl>();
        if let Ok(mut guard) = self.hub_tx.lock() {
            *guard = Some(tx);
        }

        // 1. Telemetry + Overlay + Hotkey pump thread (runs continuously even with the window destroyed).
        let core_hub = Arc::clone(self);
        let stop_hub = Arc::clone(&self.stop_flag);
        if let Ok(handle) = thread::Builder::new()
            .name("millivolt-desktop-hub".into())
            .spawn(move || {
                run_hub_loop(core_hub, stop_hub, rx, enable_overlay);
            })
            && let Ok(mut w) = self.workers.lock()
        {
            w.push(handle);
        }

        // 2. Service poller thread (~1 Hz `GetState`).
        let core_svc = Arc::clone(self);
        let stop_svc = Arc::clone(&self.stop_flag);
        if let Ok(handle) = thread::Builder::new()
            .name("millivolt-svc-poller".into())
            .spawn(move || {
                let mut reported_stall = None;
                while !stop_svc.load(Ordering::Relaxed) {
                    for _ in 0..10 {
                        if stop_svc.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    report_hub_stall(&mut reported_stall);
                    core_svc.expire_stale_telemetry();
                    core_svc.refresh_service_state(false);
                    core_svc.recover_stress_if_needed();
                    core_svc.restore_paused_queue_if_needed();
                    core_svc.recover_auto_tune_if_needed();
                }
            })
            && let Ok(mut w) = self.workers.lock()
        {
            w.push(handle);
        }
    }

    fn send_hub_control(&self, msg: HubControl) {
        if let Ok(guard) = self.hub_tx.lock()
            && let Some(ref tx) = *guard
        {
            let _ = tx.send(msg);
        }
    }

    /// The everyday profile while it is active and nothing else (a benchmark or stress test)
    /// holds the GPU.
    fn active_daily_profile(&self) -> Option<TuningProfile> {
        if self.bench_running() {
            return None;
        }
        let g = self.state.read().ok()?;
        let state = g.service_state.as_ref()?;
        let ActiveTuningState::DailyActive { profile_id } = &state.active_tuning else {
            return None;
        };
        state
            .daily_profile
            .as_ref()
            .filter(|p| p.id == *profile_id)
            .cloned()
    }

    /// The tracked game delivered frame stats before and now has none: hung, or not presenting.
    /// A game whose capture never delivers frame stats is never called stalled.
    fn frames_stalled(&self, snap: &TelemetrySnapshot) -> bool {
        let Ok(mut seen) = self.frames_seen_pid.lock() else {
            return false;
        };
        match &snap.game {
            None => {
                *seen = None;
                false
            }
            Some(game) if snap.frames.is_some() => {
                *seen = Some(game.pid);
                false
            }
            // On a virtual display missing frames say nothing about the game: the capture may
            // have ended while the game runs on.
            Some(game) if game.virtual_display => false,
            Some(game) => *seen == Some(game.pid),
        }
    }

    /// Called with every telemetry snapshot; the tracker only acts on changes.
    fn observe_gaming(&self, game_tracked: bool, frames_stalled: bool) {
        let counting = if game_tracked {
            self.active_daily_profile()
        } else {
            None
        };
        let Some(now_ms) = self.gaming_clock.awake_ms() else {
            return;
        };
        if let Ok(mut gaming) = self.gaming.lock() {
            gaming.observe(now_ms, unix_now_s(), counting.as_ref(), frames_stalled);
        }
    }

    /// The everyday profile's track record: gaming time recorded here plus the crashes and
    /// driver resets `hw-service` saw while it was active. `None` without an active everyday
    /// profile.
    pub fn daily_track_record(&self) -> Option<TrackRecordView> {
        let (profile, incidents) = {
            let g = self.state.read().ok()?;
            let state = g.service_state.as_ref()?;
            let ActiveTuningState::DailyActive { profile_id } = &state.active_tuning else {
                return None;
            };
            let profile = state
                .daily_profile
                .as_ref()
                .filter(|p| p.id == *profile_id)?
                .clone();
            let incidents = state
                .daily_incidents
                .clone()
                .filter(|i| i.profile_id == profile.id);
            (profile, incidents)
        };
        let gaming = self
            .gaming
            .lock()
            .ok()
            .and_then(|t| t.totals(&profile, self.gaming_clock.awake_ms().unwrap_or_default()));
        Some(TrackRecordView::combine(profile, gaming, incidents))
    }

    fn emit_state_changed(&self) {
        let summary = self.state_sync_summary();
        let _ = self.events_tx.send(CoreEvent::StateChanged(summary));
    }

    pub fn shutdown(&self) {
        self.shutdown_with_timeout(Duration::from_secs(5));
    }

    fn shutdown_with_timeout(&self, timeout: Duration) {
        // Quitting during a benchmark aborts it and restores the prior tuning first.
        self.abort_benchmark_and_wait();
        if let Ok(mut gaming) = self.gaming.lock() {
            gaming.close(self.gaming_clock.awake_ms().unwrap_or_default());
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        self.send_hub_control(HubControl::Shutdown);
        if let Ok(mut guard) = self.hotkey_listener.lock() {
            *guard = None;
        }
        let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        if !workers.is_empty() {
            let names: Vec<_> = workers
                .iter()
                .map(|w| w.thread().name().unwrap_or("unnamed").to_owned())
                .collect();
            let (done, completion) = std::sync::mpsc::channel();
            let deadline = Instant::now() + timeout;
            if let Err(error) = thread::Builder::new()
                .name("millivolt-shutdown".into())
                .spawn(move || {
                    for worker in workers {
                        let _ = done.send(worker.join().is_ok());
                    }
                })
            {
                warn!(%error, "could not start shutdown worker");
            } else {
                for name in names {
                    match completion
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    {
                        Ok(true) => {}
                        Ok(false) => warn!(%name, "desktop worker panicked"),
                        Err(_) => {
                            warn!(%name, "Quit stopped waiting for desktop worker");
                            break;
                        }
                    }
                }
            }
        }
        self.paths.remove_api_file();
        info!("Millivolt AppCore shutdown complete");
    }
}

fn unix_now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn reserved_by_windows(binding: &str) -> bool {
    HotkeySpec::parse(binding).is_ok_and(|key| key.reserved_by_windows())
}

fn canonicalize_hotkey(raw: &Option<String>) -> Result<Option<String>, String> {
    let Some(s) = raw else {
        return Ok(None);
    };
    HotkeySpec::parse_optional(s)
        .map(|opt| opt.map(|spec| spec.display))
        .map_err(|e| e.to_string())
}

fn active_profile_from_state(state: &ServiceState) -> Option<ProfileId> {
    match &state.active_tuning {
        ActiveTuningState::Stock | ActiveTuningState::ApplyMismatch { .. } => None,
        ActiveTuningState::SessionActive { profile_id }
        | ActiveTuningState::DailyActive { profile_id } => Some(profile_id.clone()),
    }
}

/// Starred profiles that resolve to a custom profile or a vetted preset, in slot order.
pub fn favorite_entries(settings: &AppSettings) -> Vec<FavoriteEntry> {
    settings
        .favorite_profiles
        .iter()
        .enumerate()
        .filter_map(|(slot, id)| {
            let id = id.as_ref()?;
            let label = if let Some(p) = settings.custom_profiles.iter().find(|p| &p.id == id) {
                p.name.clone()
            } else {
                find_preset(id.as_str())?.short_name()
            };
            Some(FavoriteEntry {
                slot,
                profile_id: id.clone(),
                label,
            })
        })
        .collect()
}

/// A custom name, preset strength or the ID when the profile no longer resolves.
fn profile_label(custom: &[TuningProfile], id: &ProfileId) -> String {
    if let Some(p) = custom.iter().find(|p| &p.id == id) {
        return p.name.clone();
    }
    match find_preset(id.as_str()) {
        Some(p) => p.risk.strength_label().to_string(),
        None => id.as_str().to_string(),
    }
}

pub fn compute_tray_state(
    service_state: Option<&ServiceState>,
    capture_active: bool,
) -> TrayVisualState {
    if let Some(state) = service_state {
        if matches!(state.safety, SafetyState::SafeMode { .. }) {
            return TrayVisualState::SafeMode;
        }
        if capture_active || matches!(state.safety, SafetyState::AutoApplyPending { .. }) {
            return TrayVisualState::Benchmark;
        }
        if matches!(state.active_tuning, ActiveTuningState::ApplyMismatch { .. }) {
            return TrayVisualState::SafeMode;
        }
        if matches!(
            state.active_tuning,
            ActiveTuningState::SessionActive { .. } | ActiveTuningState::DailyActive { .. }
        ) {
            return TrayVisualState::Undervolt;
        }
    } else if capture_active {
        return TrayVisualState::Benchmark;
    }
    TrayVisualState::Stock
}

fn undervolt_indicator_from_core(
    state: Option<&ServiceState>,
    tuner_status: Option<&TunerStatus>,
) -> (Option<ProfileId>, Option<UndervoltIndicator>, SafetyState) {
    let Some(state) = state else {
        return (None, None, SafetyState::Normal);
    };
    let safety = state.safety.clone();
    match &state.active_tuning {
        ActiveTuningState::Stock => (None, Some(UndervoltIndicator::Stock), safety),
        ActiveTuningState::SessionActive { profile_id }
        | ActiveTuningState::DailyActive { profile_id } => {
            let ind = if let Some(applied) = state.applied_profile() {
                indicator_from_curve(&applied.curve)
            } else if let Some(st) = tuner_status
                && let Some((mv, _)) = st.tuning.operating_point()
            {
                UndervoltIndicator::CappedMv { mv }
            } else if let Some(preset) = find_preset(profile_id.as_str()) {
                UndervoltIndicator::CappedMv { mv: preset.max_mv }
            } else {
                UndervoltIndicator::Profile {
                    profile_id: profile_id.clone(),
                }
            };
            (Some(profile_id.clone()), Some(ind), safety)
        }
        ActiveTuningState::ApplyMismatch { .. } => (None, None, safety),
    }
}

fn indicator_from_curve(curve: &CurveSpec) -> UndervoltIndicator {
    match curve {
        CurveSpec::Stock => UndervoltIndicator::Stock,
        CurveSpec::Preset { preset_id } => UndervoltIndicator::CappedMv {
            mv: preset_id.definition().max_mv,
        },
        CurveSpec::AdaptiveV1 { max_mv, .. } | CurveSpec::Custom { max_mv, .. } => {
            UndervoltIndicator::CappedMv { mv: *max_mv }
        }
    }
}

/// The clock cap of the active non-stock profile, from the tuner's read-back of the applied curve.
fn resolve_active_cap_mhz(
    state: Option<&ServiceState>,
    tuner_status: Option<&TunerStatus>,
) -> Option<u32> {
    if matches!(state?.active_tuning, ActiveTuningState::Stock) {
        return None;
    }
    tuner_status?.tuning.operating_point()?.1
}

/// What [`AppCore::ws_profile_groups`] returns, for a held state lock.
fn profile_groups(g: &MutableState) -> Vec<WsProfileGroup> {
    let mut groups = Vec::new();

    let custom: Vec<WsProfileEntry> = g
        .settings
        .custom_profiles
        .iter()
        .map(|p| WsProfileEntry {
            profile_id: p.id.clone(),
            label: p.name.clone(),
        })
        .collect();
    if !custom.is_empty() {
        groups.push(WsProfileGroup {
            label: "Your profiles".into(),
            profiles: custom,
        });
    }
    let presets = VettedPresetDto::all();
    let families = preset_families(&presets);
    let detected = g
        .telemetry
        .as_ref()
        .map(|t| t.gpu.name.clone())
        .or_else(|| g.tuner_status.as_ref().and_then(|t| t.gpu_name.clone()));
    let family = guess_family_for_gpu(detected.as_deref(), &families);
    let mut entries: Vec<(usize, usize, WsProfileEntry)> = list_presets()
        .iter()
        .filter(|p| p.family == family)
        .filter_map(|p| {
            let goal_order = match p.goal {
                PresetGoal::DeepPowerCut => 0,
                PresetGoal::PowerCutSamePerf => 1,
                PresetGoal::PerfBoost => 2,
            };
            Some((
                goal_order,
                p.risk as usize,
                WsProfileEntry {
                    profile_id: ProfileId::new(p.id).ok()?,
                    label: p.short_name(),
                },
            ))
        })
        .collect();
    entries.sort_by_key(|(goal, risk, _)| (*goal, *risk));
    if !entries.is_empty() {
        groups.push(WsProfileGroup {
            label: short_family_label(&family).to_string(),
            profiles: entries.into_iter().map(|(_, _, e)| e).collect(),
        });
    }
    groups
}

/// A short fingerprint of the profile list for `state_sync` (`profiles_rev`).
fn profiles_rev(groups: &[WsProfileGroup]) -> u32 {
    let mut h = DefaultHasher::new();
    groups.hash(&mut h);
    h.finish() as u32
}

/// Resolve the active undervolt cap voltage in mV without mistakenly reading the lowest curve anchor.
fn resolve_active_cap_mv(
    state: Option<&ServiceState>,
    tuner_status: Option<&TunerStatus>,
    custom_profiles: &[TuningProfile],
) -> Option<u32> {
    let state = state?;
    let profile_id = match &state.active_tuning {
        ActiveTuningState::Stock => return None,
        ActiveTuningState::SessionActive { profile_id }
        | ActiveTuningState::DailyActive { profile_id }
        | ActiveTuningState::ApplyMismatch { profile_id, .. } => profile_id,
    };

    if let Some(active) = state
        .applied_profile()
        .or_else(|| custom_profiles.iter().find(|p| &p.id == profile_id))
    {
        return match indicator_from_curve(&active.curve) {
            UndervoltIndicator::CappedMv { mv } => Some(mv),
            _ => None,
        };
    }

    if let Some(preset) = find_preset(profile_id.as_str()) {
        return Some(preset.max_mv);
    }

    tuner_status
        .and_then(|st| st.tuning.operating_point())
        .map(|(mv, _)| mv)
}

struct AnimatedMockSource {
    base: millivolt_shared::MockTelemetry,
    started: Instant,
    frame_idx: u64,
    t_ms: f64,
}

impl AnimatedMockSource {
    fn new() -> Self {
        Self {
            base: millivolt_shared::MockTelemetry::default(),
            started: Instant::now(),
            frame_idx: 0,
            t_ms: 0.0,
        }
    }

    fn poll_snapshot(
        &mut self,
        cpu_backend: CpuSensorBackendPreference,
        active_profile: Option<ProfileId>,
        indicator: Option<UndervoltIndicator>,
        safety: SafetyState,
    ) -> TelemetrySnapshot {
        let secs = self.started.elapsed().as_secs_f32();
        let wave = (secs * 0.7).sin();
        self.base.snapshot.timestamp_ms = self.started.elapsed().as_millis() as u64;
        self.base.snapshot.gpu.temp_c = Some(57.0 + wave * 3.0);
        self.base.snapshot.gpu.usage_pct = Some(93.0 + wave * 4.0);
        self.base.snapshot.gpu.clock_mhz = Some((2745.0 + wave * 25.0) as u32);
        self.base.snapshot.gpu.power_w = Some(if active_profile.is_some() {
            208.0 + wave * 10.0
        } else {
            262.0 + wave * 12.0
        });
        self.base.snapshot.cpu.usage_pct = Some(33.0 + wave * 5.0);
        self.base.snapshot.cpu.clock_mhz = Some((5225.0 + wave * 50.0) as u32);
        match cpu_backend {
            CpuSensorBackendPreference::AutoPawnIo => {
                self.base.snapshot.cpu.source = millivolt_shared::CpuSensorTier::Mock;
                self.base.snapshot.cpu.temp_c = Some(59.0 + (secs * 0.5).cos() * 2.5);
                self.base.snapshot.cpu.package_w = Some(66.0 + wave * 4.0);
            }
            CpuSensorBackendPreference::PdhOnly => {
                self.base.snapshot.cpu.source = millivolt_shared::CpuSensorTier::PdhFallback;
                self.base.snapshot.cpu.temp_c = None;
                self.base.snapshot.cpu.package_w = None;
            }
        }
        let fps = 180.0 + wave * 8.0;
        self.base.snapshot.frames = Some(FrameStats {
            fps,
            frametime_ms: 1000.0 / fps,
            one_pct_low_fps: Some(fps * 0.82),
        });
        self.base.snapshot.active_profile = active_profile;
        self.base.snapshot.undervolt_indicator = indicator;
        self.base.snapshot.safety = safety;
        self.base.poll_snapshot()
    }

    fn next_frame_batch(&mut self) -> FrameBatch {
        let target_t = self.started.elapsed().as_secs_f64() * 1_000.0;
        let mut samples = Vec::new();
        while self.t_ms < target_t && samples.len() < 32 {
            let phase = (self.frame_idx as f32) * 0.17;
            let ft = if self.frame_idx > 0 && self.frame_idx.is_multiple_of(180) {
                21.5
            } else {
                5.55 + phase.sin() * 0.5
            };
            self.t_ms += f64::from(ft);
            samples.push(FrameSample {
                t_ms: self.t_ms,
                frametime_ms: ft,
            });
            self.frame_idx = self.frame_idx.saturating_add(1);
        }
        FrameBatch { pid: 4242, samples }
    }
}

/// Whether the tracked game is visible enough for In Games visibility.
///
/// * `foreground`: the focused window, if any.
/// * `game_monitors`: monitors the game is seen on
///   ([`millivolt_win32::window::ProcessWindows::monitors`]).
///
/// True when the game itself is focused, or when it is on a monitor that the focused window
/// doesn't fill: the Start menu, search, a chat window or a second screen leave the game
/// in view, a maximized browser on top of it doesn't.
fn game_in_front(
    game_pid: u32,
    foreground: Option<ForegroundPlacement>,
    game_monitors: &[isize],
) -> bool {
    match foreground {
        Some(fg) if fg.pid == game_pid => true,
        Some(fg) => game_monitors
            .iter()
            .any(|m| !(*m == fg.monitor && fg.fills_monitor)),
        None => !game_monitors.is_empty(),
    }
}

/// Keep the previous visibility through a screen snip, including a snip of a
/// different fullscreen app. Closing or minimizing the game still wins.
fn overlay_game_visible(
    game_pid: u32,
    foreground: Option<ForegroundPlacement>,
    monitors: &[isize],
    snipping: bool,
    was_visible: bool,
) -> bool {
    if snipping {
        was_visible && !monitors.is_empty()
    } else {
        game_in_front(game_pid, foreground, monitors)
    }
}

fn compute_effective_overlay_visible(mode: OverlayVisibilityMode, game_active: bool) -> bool {
    match mode {
        OverlayVisibilityMode::Off => false,
        OverlayVisibilityMode::AlwaysOn => true,
        OverlayVisibilityMode::InGamesOnly => game_active,
    }
}

/// Time between two looks at an app that may be a game, and between focus checks while a game
/// is tracked.
const GAME_LOOK_PERIOD: Duration = Duration::from_millis(50);

/// Focus check interval when no game is tracked (idle on desktop), cutting idle wakeups in half
/// while still reacting quickly when a game is focused.
const IDLE_FOCUS_CHECK_PERIOD: Duration = Duration::from_millis(100);

/// Follow-up snapshot delay right after switching to a game whose dynamic FPS isn't ready yet,
/// so the numeric readout fills in quickly without waiting a full slow snapshot.
const SWITCH_FPS_FOLLOWUP_PERIOD: Duration = Duration::from_millis(150);

/// How long one telemetry step may run before the log names it. A pass normally takes
/// milliseconds; a driver call can block much longer while the driver resets.
const HUB_STALL_REPORT_MS: u64 = 15_000;

/// Feed the same frame batch to both the overlay and the desktop app's preview graph (OVL-11 / TEL-13),
/// clearing the preview ring when the tracked process changes.
fn push_graph_batch(
    core: &AppCore,
    overlay: &mut OverlaySupervisor,
    preview_pid: &mut Option<u32>,
    batch: &FrameBatch,
) {
    if let Ok(mut g) = core.state.write() {
        if *preview_pid != Some(batch.pid) {
            g.preview_frames.clear();
            *preview_pid = Some(batch.pid);
        }
        g.preview_frames.push_slice(&batch.samples);
    }
    overlay.send_frame_batch(batch);
}

/// Logs the step the telemetry worker is stuck in, once per stall, and when it moves on.
fn report_hub_stall(reported: &mut Option<Stage>) {
    match HUB_STAGE.stalled(HUB_STALL_REPORT_MS) {
        Some((stage, held_ms)) if *reported != Some(stage) => {
            warn!(
                ?stage,
                held_s = held_ms / 1_000,
                "telemetry worker is stuck in one step"
            );
            *reported = Some(stage);
        }
        Some(_) => {}
        None => {
            if let Some(stage) = reported.take() {
                info!(?stage, "telemetry worker moved on");
            }
        }
    }
}

/// Fills the overlay's graph when it appears: while it was hidden, or not running, it got no frames.
#[derive(Default)]
struct GraphHistory {
    /// The overlay process that has them ([`OverlaySupervisor::running_start`]).
    sent_to: Option<u64>,
}

impl GraphHistory {
    /// The graph's width in time and the longest it runs behind.
    const SPAN_MS: f64 = 7_000.0;

    fn send(
        &mut self,
        overlay: &mut OverlaySupervisor,
        hub: Option<&LiveTelemetryHub>,
        layout: &OverlayLayout,
    ) {
        let running = overlay.running_start();
        if running == self.sent_to || running.is_none() || !layout.sections.frametime_graph.enabled
        {
            return;
        }
        self.sent_to = running;
        if let Some(frames) = hub.and_then(|hub| hub.recent_frames(Self::SPAN_MS)) {
            overlay.send_frame_history(&frames);
        }
    }
}

fn run_hub_loop(
    core: Arc<AppCore>,
    stop: Arc<AtomicBool>,
    rx: std::sync::mpsc::Receiver<HubControl>,
    enable_overlay: bool,
) {
    let (mut layout, mut overlay_mode, mut cpu_backend, manual_pid, ignored_exes, mut tuning_only) = {
        let g = match core.state.read() {
            Ok(guard) => guard,
            Err(p) => p.into_inner(),
        };
        (
            g.active_layout.with_accent(g.settings.accent),
            g.settings.effective_overlay_mode(),
            g.settings.cpu_sensor_backend,
            g.settings.manual_pid,
            g.settings.ignored_game_exes.clone(),
            g.settings.tuning_only,
        )
    };

    let mut live_hub = (!core.mock_mode).then(|| {
        LiveTelemetryHub::new_live(LiveTelemetryConfig {
            gpu_index: 0,
            pipe_name: PIPE_NAME.to_string(),
            client_kind: ClientKind::DesktopApp,
            use_service_cpu_sensors: cpu_backend == CpuSensorBackendPreference::AutoPawnIo,
            override_pid: manual_pid,
            ignored_exes,
            ..Default::default()
        })
    });
    if let Some(hub) = &mut live_hub {
        hub.set_tuning_only(tuning_only);
    }
    let mut mock_src = core.mock_mode.then(AnimatedMockSource::new);
    let mut overlay = OverlaySupervisor::new(!enable_overlay);
    let mut graph_history = GraphHistory::default();
    let mut pm_monitor = PresentModeMonitor::default();
    let mut game_active = false;
    let mut transient_overlay = None;
    let mut effective_visible = compute_effective_overlay_visible(overlay_mode, game_active);

    if effective_visible {
        overlay.ensure_started(&layout, true);
    }

    let mut last_overlay_running = overlay.is_running();
    let mut last_overlay_showing = effective_visible && last_overlay_running;
    let mut last_overlay_error = overlay.last_error().map(ToString::to_string);
    if let Ok(mut g) = core.state.write() {
        g.overlay_running = last_overlay_running;
        g.overlay_showing_now = last_overlay_showing;
        g.overlay_error = last_overlay_error.clone();
    }

    let mut next_snapshot = Instant::now();
    let mut next_frame = Instant::now();
    let mut next_game_look: Option<Instant> = None;
    let mut next_focus_check: Option<Instant> = None;
    let mut last_focused_pid: Option<u32> = None;
    let mut last_tracked_game_pid: Option<u32> = None;
    let mut pending_ctrl: Option<HubControl> = None;
    let mut preview_frames_pid: Option<u32> = None;

    while !stop.load(Ordering::Relaxed) {
        // A running benchmark gets every snapshot (4 Hz) and every frame batch, whatever the
        // overlay shows.
        HUB_STAGE.enter(Stage::Controls);
        let bench_tx = core.bench_sender();

        // 1. Process control updates and instant hotkey wakeups from AppCore.
        let mut vis_dirty = false;
        let mut fired_actions = Vec::new();
        while let Some(ctrl) = pending_ctrl.take().or_else(|| rx.try_recv().ok()) {
            match ctrl {
                HubControl::UpdateLayout(new_layout) => {
                    let accent = core
                        .state
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .settings
                        .accent;
                    layout = new_layout.with_accent(accent);
                    if effective_visible {
                        overlay.ensure_started(&layout, true);
                    }
                    overlay.send_layout(&layout);
                }
                HubControl::RefreshMonitoring => {
                    let g = core.state.read().unwrap_or_else(|e| e.into_inner());
                    overlay_mode = g.settings.effective_overlay_mode();
                    tuning_only = g.settings.tuning_only;
                    drop(g);
                    if let Some(hub) = &mut live_hub {
                        hub.set_tuning_only(tuning_only);
                    }
                    if tuning_only {
                        game_active = false;
                    }
                    if overlay_mode == OverlayVisibilityMode::Off {
                        overlay.shutdown();
                        effective_visible = false;
                    }
                    next_snapshot = Instant::now();
                    vis_dirty = true;
                }
                HubControl::SetCpuBackend(pref) => {
                    cpu_backend = pref;
                    if let Some(ref hub) = live_hub {
                        hub.set_use_service_cpu_sensors(
                            pref == CpuSensorBackendPreference::AutoPawnIo,
                        );
                    }
                }
                HubControl::SetManualPid(pid) => {
                    if let Some(ref mut hub) = live_hub {
                        hub.set_override_pid(pid);
                    }
                }
                HubControl::SetIgnoredGames(list) => {
                    if let Some(ref mut hub) = live_hub {
                        hub.set_ignored_exes(list);
                    }
                }
                HubControl::SetPresentMonPaused(paused) => {
                    if let Some(ref mut hub) = live_hub {
                        hub.set_presentmon_paused(paused);
                    }
                }
                HubControl::Hotkey(id) => {
                    if let Some(action) = HotkeyAction::from_win32_id(id) {
                        fired_actions.push(action);
                    }
                }
                HubControl::Shutdown => {
                    overlay.shutdown();
                    return;
                }
            }
        }

        if vis_dirty {
            let next_vis = compute_effective_overlay_visible(overlay_mode, game_active);
            if next_vis != effective_visible {
                effective_visible = next_vis;
                if effective_visible {
                    overlay.ensure_started(&layout, true);
                    graph_history.send(&mut overlay, live_hub.as_ref(), &layout);
                }
                overlay.send_visibility(effective_visible);
            }
        }

        // 2. Handle shortcuts forwarded by the listener.
        for action in fired_actions {
            match action {
                HotkeyAction::ToggleOverlay => {
                    core.press_overlay_shortcut();
                }
                HotkeyAction::CycleOverlayPreset => {
                    core.cycle_overlay_preset();
                }
                HotkeyAction::ToggleBenchmarkCapture => {
                    core.toggle_benchmark_capture();
                }
                HotkeyAction::ApplyFavorite1
                | HotkeyAction::ApplyFavorite2
                | HotkeyAction::ApplyFavorite3 => {
                    if let Some(slot) = action.favorite_slot() {
                        core.apply_favorite_in_background(slot);
                    }
                }
                HotkeyAction::ResetToStock => {
                    core.reset_to_stock_in_background();
                }
            }
        }

        // 3. Supervise overlay child health (only auto-spawn when overlay should actually show).
        HUB_STAGE.enter(Stage::Overlay);
        overlay.poll_events();
        if effective_visible && !overlay.is_running() {
            overlay.ensure_started(&layout, true);
        }
        let now_running = overlay.is_running();
        let now_showing = effective_visible && now_running;
        let now_error = overlay.last_error().map(ToString::to_string);
        if now_running != last_overlay_running
            || now_showing != last_overlay_showing
            || now_error != last_overlay_error
        {
            last_overlay_running = now_running;
            last_overlay_showing = now_showing;
            last_overlay_error = now_error.clone();
            if let Ok(mut g) = core.state.write() {
                g.overlay_running = now_running;
                g.overlay_showing_now = now_showing;
                g.overlay_error = now_error;
            }
            core.emit_state_changed();
        }

        let now = Instant::now();
        // Compute graph_streaming after step 1 control/visibility updates (TEL-13).
        let graph_streaming = effective_visible && layout.sections.frametime_graph.enabled;

        // 4. Slow telemetry snapshot (2-4 Hz).
        if now >= next_snapshot {
            HUB_STAGE.enter(Stage::ServiceState);
            let (active_profile, indicator, safety) = {
                let g = match core.state.read() {
                    Ok(guard) => guard,
                    Err(p) => p.into_inner(),
                };
                undervolt_indicator_from_core(g.service_state.as_ref(), g.tuner_status.as_ref())
            };

            let (snap, pm_status) = if let Some(ref mut hub) = live_hub {
                hub.set_service_state(active_profile, indicator, safety);
                let s = hub.poll_snapshot();
                for batch in hub.drain_frame_batches() {
                    // A capture that runs while its game moves to a virtual display must not
                    // mix both sources' frames.
                    if let Some(ref tx) = bench_tx
                        && !hub.on_virtual_display()
                    {
                        let _ = tx.send(BenchEvent::Frames(batch.clone()));
                    }
                    if graph_streaming {
                        push_graph_batch(&core, &mut overlay, &mut preview_frames_pid, &batch);
                    }
                }
                (s, hub.presentmon_status())
            } else if let Some(ref mut m) = mock_src {
                let mut s = m.poll_snapshot(cpu_backend, active_profile, indicator, safety);
                // The pretend card idles while a benchmark waits to save the reference curve.
                if matches!(
                    core.bench_progress().step,
                    millivolt_shared::BenchStep::ReferenceCurve { .. }
                ) {
                    s.gpu.usage_pct = Some(3.0);
                    s.gpu.power_w = Some(24.0);
                }
                (
                    s,
                    PresentMonStatus::Connected {
                        api_version: "3.4.0-mock".into(),
                    },
                )
            } else {
                break;
            };
            HUB_STAGE.enter(Stage::Publish);
            let mut snap = snap;
            let pm_status = if tuning_only {
                snap.game = None;
                snap.frames = None;
                PresentMonStatus::Unavailable {
                    reason: "Tuning only".into(),
                }
            } else {
                pm_status
            };
            snap.capture = core.bench_capture_indicator();
            if let Some(ref tx) = bench_tx {
                let mut sample = snap.clone();
                sample.timestamp_ms = bench::capture_ms();
                let _ = tx.send(BenchEvent::Telemetry(Box::new(sample)));
            }
            let stalled = core.frames_stalled(&snap);
            let playing = snap.game.as_ref().is_some_and(|game| {
                game.virtual_display
                    || (snap.frames.as_ref().is_some_and(|f| f.fps >= 20.)
                        && snap.gpu.usage_pct.is_some_and(|usage| usage >= 30.))
            });
            core.observe_gaming(playing, stalled);

            // "In Games" shows the overlay only while the tracked game is actually in view:
            // focused, or on a monitor the focused window doesn't fill (see `game_in_front`). The
            // overlay stays with the game's window, so other windows cover both and a game (or a
            // launcher detected as one) never pins the overlay on the desktop. Tracking itself
            // stays sticky so telemetry/graphs keep running.
            // The same window inspection classifies the game's window so a composed present mode
            // is only blamed on the overlay when the game could have had Independent Flip.
            let mut stack_with = None;
            let (game_in_front_now, game_window) = match snap.game.as_ref() {
                None => (false, GameWindowState::Unknown),
                Some(_) if core.mock_mode => (true, GameWindowState::FullscreenInFront),
                Some(_) if overlay_mode == OverlayVisibilityMode::Off => {
                    (false, GameWindowState::Unknown)
                }
                Some(game) => {
                    let fg = foreground_placement();
                    let windows = windows_of_process(game.pid);
                    // Always on stays above every window.
                    stack_with = windows
                        .main
                        .map(|main| main.window)
                        .or(fg.filter(|f| f.pid == game.pid).map(|f| f.window))
                        .filter(|_| overlay_mode == OverlayVisibilityMode::InGamesOnly);
                    let focus = fg
                        .filter(|f| {
                            f.pid != game.pid && overlay_mode == OverlayVisibilityMode::InGamesOnly
                        })
                        .map(|f| (f.window, f.pid));
                    // Keep previous visibility through transient shell overlays (Win+Shift+S
                    // snipping and Alt+Tab task switcher). The snipping companion surface can
                    // close before its focused window, so keep matching until focus changes.
                    transient_overlay = focus.filter(|&(window, pid)| {
                        transient_overlay == Some((window, pid))
                            || is_snipping_surface(window)
                            || is_task_switcher(window)
                    });
                    (
                        overlay_game_visible(
                            game.pid,
                            fg,
                            windows.monitors(),
                            transient_overlay.is_some(),
                            game_active,
                        ),
                        GameWindowState::classify(
                            game.pid,
                            fg.map(|f| (f.pid, f.monitor)),
                            &windows.fullscreen_monitors,
                        ),
                    )
                }
            };
            game_active = snap.game.is_some()
                && (overlay_mode != OverlayVisibilityMode::InGamesOnly || game_in_front_now);
            let next_vis = compute_effective_overlay_visible(overlay_mode, game_active);
            // Hide before the game's window is forgotten: the overlay has hidden itself if that
            // window is gone, and without one it would show again.
            if next_vis {
                overlay.set_game_window(stack_with);
            }
            if next_vis != effective_visible {
                effective_visible = next_vis;
                if effective_visible {
                    overlay.ensure_started(&layout, true);
                    graph_history.send(&mut overlay, live_hub.as_ref(), &layout);
                }
                overlay.send_visibility(effective_visible);
            }
            if !next_vis {
                overlay.set_game_window(stack_with);
            }

            let pm_changed = pm_monitor.observe(&snap, effective_visible, game_window, &layout);
            let pm_current = pm_monitor.current().clone();
            if effective_visible {
                overlay.send_snapshot(&snap);
            }

            // A PresentMon connect/disconnect is a state change the UI shows; the reason text
            // inside a variant may vary per tick, so only the variant counts.
            let mut pm_state_changed = false;
            if let Ok(mut g) = core.state.write() {
                g.gpu_trend.push(&snap);
                if snap.game.is_none() {
                    g.preview_frames.clear();
                    preview_frames_pid = None;
                }
                // The first GPU name (or a new one) can change the Stream Deck's preset list.
                let gpu_changed = g.telemetry.as_ref().map(|t| &t.gpu.name) != Some(&snap.gpu.name);
                g.telemetry = Some(snap.clone());
                g.telemetry_received_at = Some(Instant::now());
                // If GameWatcher cleared an exited manual PID, reflect that in the UI state.
                let mut manual_pid_cleared = false;
                if let Some(hub) = live_hub.as_ref()
                    && g.settings.manual_pid.is_some()
                    && hub.override_pid().is_none()
                {
                    g.settings.manual_pid = None;
                    manual_pid_cleared = true;
                }
                pm_state_changed = gpu_changed
                    || manual_pid_cleared
                    || std::mem::discriminant(&g.presentmon_status)
                        != std::mem::discriminant(&pm_status);
                g.presentmon_status = pm_status;
                g.present_mode = pm_current.clone();
                let now_showing = effective_visible && overlay.is_running();
                if g.overlay_showing_now != now_showing {
                    g.overlay_showing_now = now_showing;
                    last_overlay_showing = now_showing;
                    pm_state_changed = true;
                }
            }

            let snap_game_pid = snap.game.as_ref().map(|g| g.pid);
            let game_switched = snap_game_pid != last_tracked_game_pid;
            last_tracked_game_pid = snap_game_pid;
            let awaiting_switch_fps =
                game_switched && snap_game_pid.is_some() && snap.frames.is_none();

            let _ = core.events_tx.send(CoreEvent::Telemetry(Box::new(snap)));
            if pm_state_changed {
                core.emit_state_changed();
            }
            if pm_changed {
                let _ = core
                    .events_tx
                    .send(CoreEvent::PresentModeChanged(pm_current));
            }

            let snap_hz = if bench_tx.is_some() {
                4
            } else {
                u64::from(layout.text_hz.clamp(2, 4))
            };
            let snap_period = Duration::from_millis((1_000 / snap_hz).max(250));
            let snap_delay = if awaiting_switch_fps {
                snap_period.min(SWITCH_FPS_FOLLOWUP_PERIOD)
            } else {
                snap_period
            };
            next_snapshot = now + snap_delay;
            if let Some(hub) = live_hub.as_ref() {
                last_focused_pid = if tuning_only { None } else { hub.focused_pid() };
            }
            next_game_look = live_hub
                .as_ref()
                .is_some_and(LiveTelemetryHub::is_looking_for_game)
                .then_some(now + GAME_LOOK_PERIOD);
            next_focus_check = None;
        }

        // Closer looks at a newly focused app, for a few seconds at most, so a game that starts
        // doesn't wait for several snapshots.
        if let Some(hub) = &mut live_hub
            && next_game_look.is_some_and(|at| now >= at)
        {
            HUB_STAGE.enter(Stage::GameWatch);
            // If focus moved to a different real process mid-search, trigger a snapshot right
            // away if it matters instead of waiting for the next slow snapshot.
            let switched_to_other = hub
                .focused_pid()
                .filter(|&pid| Some(pid) != last_focused_pid);
            if let Some(pid) = switched_to_other {
                last_focused_pid = Some(pid);
                if effective_visible
                    || last_tracked_game_pid == Some(pid)
                    || hub.is_focused_eligible()
                {
                    next_snapshot = now;
                    next_game_look = None;
                }
            }
            if next_game_look.is_some() {
                let search = hub.look_for_game();
                if matches!(search, GameSearch::Likely | GameSearch::Found)
                    && compute_effective_overlay_visible(overlay_mode, true)
                {
                    // It takes a moment to start and stays hidden until the snapshot shows it.
                    HUB_STAGE.enter(Stage::Overlay);
                    overlay.ensure_started(&layout, effective_visible);
                }
                next_game_look = match search {
                    GameSearch::Looking | GameSearch::Likely => Some(now + GAME_LOOK_PERIOD),
                    GameSearch::Idle | GameSearch::Found => None,
                };
                if search == GameSearch::Found {
                    next_snapshot = now;
                }
            }
        }

        // Lightweight focus check between snapshots (reads only the foreground PID, never opens
        // any process while steady) so Alt-Tabbing to another game or back to the tracked game
        // triggers a snapshot right away. Skips full snapshots on desktop-to-desktop switches.
        let watch_focus = !tuning_only
            && overlay_mode != OverlayVisibilityMode::Off
            && live_hub.is_some()
            && next_game_look.is_none();
        let focus_period = if last_tracked_game_pid.is_some() {
            GAME_LOOK_PERIOD
        } else {
            IDLE_FOCUS_CHECK_PERIOD
        };
        if !watch_focus {
            next_focus_check = None;
        } else if next_focus_check.is_none() {
            next_focus_check = Some(now + focus_period);
        }
        if let Some(hub) = live_hub.as_ref()
            && next_focus_check.is_some_and(|at| now >= at)
        {
            if let Some(focused) = hub.focused_pid()
                && Some(focused) != last_focused_pid
            {
                last_focused_pid = Some(focused);
                if effective_visible
                    || last_tracked_game_pid == Some(focused)
                    || hub.is_focused_eligible()
                {
                    next_snapshot = now;
                    next_focus_check = None;
                } else {
                    next_focus_check = Some(now + focus_period);
                }
            } else {
                next_focus_check = Some(now + focus_period);
            }
        }

        // 5. Fast frametime batch streaming (up to graph_hz) while overlay & graph are visible.
        let graph_streaming = effective_visible && layout.sections.frametime_graph.enabled;
        let frames_wanted = !tuning_only && (graph_streaming || bench_tx.is_some());
        if graph_streaming {
            graph_history.send(&mut overlay, live_hub.as_ref(), &layout);
        } else {
            graph_history.sent_to = None;
        }
        if frames_wanted && now >= next_frame {
            HUB_STAGE.enter(Stage::Frames);
            let batch_opt = if let Some(ref mut hub) = live_hub {
                hub.poll_frames_only()
            } else {
                mock_src.as_mut().map(|m| m.next_frame_batch())
            };
            if let Some(batch) = batch_opt
                && !batch.samples.is_empty()
            {
                let virtual_display = live_hub.as_ref().is_some_and(|h| h.on_virtual_display());
                if let Some(ref tx) = bench_tx
                    && !virtual_display
                {
                    let _ = tx.send(BenchEvent::Frames(batch.clone()));
                }
                if graph_streaming {
                    push_graph_batch(&core, &mut overlay, &mut preview_frames_pid, &batch);
                }
            }
            let frame_hz = if graph_streaming {
                u64::from(layout.graph_hz.as_hz())
            } else {
                // Benchmark only: PresentMon buffers frames, 15 Hz drains are plenty.
                15
            };
            let frame_period = Duration::from_millis((1_000 / frame_hz).max(16));
            next_frame = now + frame_period;
        }

        let mut wake_at = next_snapshot;
        if frames_wanted && next_frame < wake_at {
            wake_at = next_frame;
        }
        if let Some(at) = next_game_look {
            wake_at = wake_at.min(at);
        }
        if let Some(at) = next_focus_check {
            wake_at = wake_at.min(at);
        }
        let wait_dur = wake_at.saturating_duration_since(Instant::now());
        HUB_STAGE.enter(Stage::Idle);
        if !wait_dur.is_zero() {
            match rx.recv_timeout(wait_dur) {
                Ok(ctrl) => pending_ctrl = Some(ctrl),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    overlay.shutdown();
}

/// A test's own folder, empty at first and removed at the end.
#[cfg(test)]
pub(crate) struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    pub(crate) fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

#[cfg(test)]
impl std::ops::Deref for TestDir {
    type Target = std::path::PathBuf;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::SafeModeReason;

    fn temp_core(tag: &str) -> (Arc<AppCore>, Arc<MockServiceBridge>, TestDir) {
        let dir = TestDir::new(&format!("millivolt-core-test-{tag}"));
        let mock_svc = Arc::new(MockServiceBridge::new());
        let core = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            mock_svc.clone(),
        );
        (core, mock_svc, dir)
    }

    #[test]
    fn recovered_files_are_shown_until_dismissed_in_app_and_service() {
        let (core, mock_svc, dir) = temp_core("file-recovery");
        core.set_theme(millivolt_shared::AppTheme::Light).unwrap();
        drop(core);
        std::fs::write(dir.join("settings.json"), []).unwrap();
        mock_svc.set_file_recovery(vec![FileRecovery {
            file: millivolt_shared::StateFileKind::EverydayProfile,
            problem: millivolt_shared::FileProblem::Damaged,
            restored: true,
            kept_as: None,
        }]);
        let start = || {
            AppCore::with_service(
                AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
                mock_svc.clone(),
            )
        };
        assert_eq!(start().snapshot().file_recovery.len(), 2);
        // Still there after a restart nobody looked at.
        let core = start();
        assert_eq!(core.snapshot().file_recovery.len(), 2);
        assert_eq!(
            core.snapshot().settings.theme,
            millivolt_shared::AppTheme::Light
        );
        core.dismiss_file_recovery().unwrap();
        assert!(core.snapshot().file_recovery.is_empty());
        assert!(start().snapshot().file_recovery.is_empty());
    }

    #[test]
    fn the_profile_list_fingerprint_follows_the_card_and_saved_profiles() {
        let (core, _mock_svc, _dir) = temp_core("profiles-rev");
        let rev = || core.state_sync_summary().profiles_rev;
        // Telemetry and the tuner may not know the card yet: the first family is listed.
        if let Ok(mut g) = core.state.write() {
            g.telemetry = None;
            g.tuner_status = None;
        }
        let unknown = rev();
        assert_eq!(rev(), unknown, "the fingerprint is stable");
        let mut snap = millivolt_shared::MockTelemetry::default().snapshot;
        snap.gpu.name = "NVIDIA GeForce RTX 4070".into();
        if let Ok(mut g) = core.state.write() {
            g.telemetry = Some(snap);
        }
        let rtx40 = rev();
        assert_ne!(rtx40, unknown, "the card's family became known");
        assert!(
            core.ws_profile_groups()
                .iter()
                .any(|g| g.label.contains("40"))
        );
        core.save_custom_profile(TuningProfile {
            id: ProfileId::new("mine").unwrap(),
            name: "Mine".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        })
        .unwrap();
        assert_ne!(rev(), rtx40, "a saved profile changes the list");
    }

    #[test]
    fn a_revised_profile_keeps_one_stream_deck_entry_under_its_id() {
        let (core, _mock_svc, _dir) = temp_core("deck-revision");
        let mut profile = TuningProfile {
            id: ProfileId::new("daily-uv").unwrap(),
            name: "Daily UV".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 880,
                mhz_at_max: Some(2800),
            },
            memory: MemorySpec::Stock,
        };
        core.save_custom_profile(profile.clone()).unwrap();
        profile.curve = CurveSpec::Custom {
            max_mv: 895,
            mhz_at_max: Some(2800),
        };
        let mut applied = profile.clone();
        applied.curve = CurveSpec::Custom {
            max_mv: 880,
            mhz_at_max: Some(2800),
        };
        core.apply_profile(applied.clone(), ApplyMode::Session)
            .unwrap();
        core.toggle_favorite(&profile.id).unwrap();
        core.save_custom_profile(profile.clone()).unwrap();
        assert_eq!(core.favorite_profile(0), Some(profile.clone()));
        assert_eq!(core.resolve_profile(&profile.id), Some(applied));
        assert_eq!(core.snapshot().active_cap_mv, Some(880));
        assert_eq!(core.snapshot().settings.profile_revisions.len(), 1);
        let entries: Vec<_> = core
            .ws_profile_groups()
            .into_iter()
            .flat_map(|g| g.profiles)
            .filter(|p| p.profile_id.as_str() == "daily-uv")
            .collect();
        assert_eq!(entries.len(), 1, "a key bound to the profile keeps working");
    }

    #[test]
    fn a_new_driver_shows_a_notice_until_dismissed() {
        let (core, _mock_svc, dir) = temp_core("driver-change");
        core.note_driver("621.47".into());
        assert_eq!(
            core.snapshot().driver_change,
            None,
            "the first version is silent"
        );
        core.note_driver("622.10".into());
        let change = core
            .snapshot()
            .driver_change
            .expect("a changed driver is noticed");
        assert_eq!(
            (change.previous.as_str(), change.current.as_str()),
            ("621.47", "622.10")
        );
        core.acknowledge_driver().unwrap();
        assert_eq!(core.snapshot().driver_change, None);
        let saved = DesktopPaths::from_root(dir.clone()).load_settings();
        assert_eq!(saved.known_driver.as_deref(), Some("622.10"));
    }

    #[test]
    fn the_emergency_shortcut_is_unassigned_by_default_and_can_be_bound() {
        let (core, _mock_svc, _dir) = temp_core("emergency-hotkey");
        let s = core.snapshot();
        assert_eq!(s.settings.hotkeys.binding(HotkeyAction::ResetToStock), None);
        let mut hotkeys = s.settings.hotkeys.clone();
        *hotkeys.binding_mut(HotkeyAction::ResetToStock) = Some("ctrl+alt+shift+s".into());
        core.update_hotkeys(hotkeys).unwrap();
        assert_eq!(
            core.snapshot()
                .settings
                .hotkeys
                .binding(HotkeyAction::ResetToStock)
                .map(String::as_str),
            Some("Ctrl+Shift+Alt+S")
        );
    }

    #[test]
    fn clearing_the_everyday_profile_forgets_it_and_goes_to_stock() {
        let (core, _mock_svc, _dir) = temp_core("clear-daily");
        let profile = TuningProfile {
            id: ProfileId::new("my-daily").unwrap(),
            name: "My daily".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        };
        core.apply_profile(profile, ApplyMode::Daily).unwrap();
        assert!(
            core.snapshot()
                .service_state
                .unwrap()
                .daily_profile
                .is_some()
        );
        let st = core.clear_everyday_profile().unwrap();
        assert!(st.daily_profile.is_none());
        assert_eq!(st.active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn a_game_moved_to_a_virtual_display_is_not_stalled() {
        let (core, _mock_svc, dir) = temp_core("virtual-display");
        let mut snap = millivolt_shared::MockTelemetry::default().snapshot;
        assert!(!core.frames_stalled(&snap));
        snap.frames = None;
        assert!(core.frames_stalled(&snap), "frames stopped: hung");
        snap.game.as_mut().unwrap().virtual_display = true;
        assert!(!core.frames_stalled(&snap));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn emergency_reset_and_quit_work_with_stalled_telemetry() {
        let (core, svc, _dir) = temp_core("stalled");
        let profile = TuningProfile {
            id: ProfileId::new("my-daily").unwrap(),
            name: "My daily".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        };
        core.apply_profile(profile, ApplyMode::Daily).unwrap();
        assert_ne!(svc.state().unwrap().active_tuning, ActiveTuningState::Stock);
        let (hub, _unread) = std::sync::mpsc::channel();
        *core.hub_tx.lock().unwrap() = Some(hub);
        let (release, stalled) = std::sync::mpsc::channel();
        core.workers.lock().unwrap().push(thread::spawn(move || {
            let _ = stalled.recv_timeout(Duration::from_secs(5));
        }));
        (core.on_hotkey)(HotkeyAction::ResetToStock.win32_id());
        let start = Instant::now();
        while svc.state().unwrap().active_tuning != ActiveTuningState::Stock {
            assert!(start.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        core.shutdown_with_timeout(Duration::from_millis(30));
        assert!(start.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
    }

    #[test]
    fn track_record_counts_gaming_on_the_everyday_profile_only() {
        let dir = TestDir::new("millivolt-core-test-track");
        let clock = Arc::new(millivolt_shared::MockClock::new(1000));
        let core = AppCore::with_clock(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            Arc::new(MockServiceBridge::new()),
            clock.clone(),
        );
        let profile = TuningProfile {
            id: ProfileId::new("my-daily").unwrap(),
            name: "My daily".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        };
        // Not counting before an everyday profile exists.
        core.observe_gaming(true, false);
        assert!(core.daily_track_record().is_none());

        core.apply_profile(profile.clone(), ApplyMode::Session)
            .unwrap();
        core.observe_gaming(true, false);
        assert!(
            core.daily_track_record().is_none(),
            "Session applies don't count"
        );

        core.apply_profile(profile.clone(), ApplyMode::Daily)
            .unwrap();
        let fresh = core.daily_track_record().unwrap();
        assert_eq!(fresh.gaming_ms, 0);
        assert_eq!(fresh.incidents(), Some(0), "service totals start at zero");
        core.observe_gaming(true, false);
        clock.advance_secs(10);
        clock.set_unix_s(1010 + 9 * 3600);
        let playing = core.daily_track_record().unwrap();
        assert_eq!(playing.gaming_ms, 10_000);
        assert!(playing.playing);
        assert_eq!(playing.sessions, 1);
        core.observe_gaming(false, false);
        assert!(!core.daily_track_record().unwrap().playing);

        // Quitting saves; a new backend reads the same record back.
        core.shutdown();
        let saved = GamingTracker::load(dir.join(TRACK_RECORD_FILE));
        assert_eq!(saved.totals(&profile, 0).unwrap().sessions, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn component_install_pauses_presentmon_and_picks_up_outcome_from_poll() {
        use millivolt_shared::{ComponentId, ComponentState};
        let (core, _mock_svc, dir) = temp_core("components");
        let ov = core.refresh_components().unwrap();
        assert_eq!(
            ov.status(ComponentId::PresentMonService).unwrap().state,
            ComponentState::UpdateAvailable
        );

        let started = core
            .install_component(ComponentId::PresentMonService)
            .unwrap();
        assert!(started.activity.is_some());
        assert!(core.state.read().unwrap().presentmon_paused);
        assert!(matches!(
            core.install_component(ComponentId::PawnIoDriver),
            Err(ServiceError::ComponentBusy)
        ));

        // The ~1 Hz GetState poll advances the mock one phase at a time.
        for _ in 0..20 {
            core.refresh_service_state(false);
            if core
                .component_overview()
                .is_some_and(|o| o.activity.is_none())
            {
                break;
            }
        }
        let done = core.component_overview().unwrap();
        assert!(done.activity.is_none());
        assert!(done.last_outcome.as_ref().is_some_and(|o| o.success));
        assert_eq!(
            done.status(ComponentId::PresentMonService).unwrap().state,
            ComponentState::UpToDate
        );
        assert!(!core.state.read().unwrap().presentmon_paused);

        // Stream Deck is never service-managed.
        assert!(matches!(
            core.install_component(ComponentId::StreamDeckPlugin),
            Err(ServiceError::ComponentNotServiceManaged { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Backend whose handshake is refused the way an older `hw-service` build refuses it.
    struct OutdatedService;
    impl ServiceBackend for OutdatedService {
        fn send(&self, _request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
            Err(ServiceError::ProtocolVersionMismatch {
                client: millivolt_shared::PROTOCOL_VERSION,
                server: 1,
            })
        }
    }

    #[test]
    fn outdated_service_is_reported_as_protocol_mismatch_not_offline() {
        let dir = std::env::temp_dir().join(format!(
            "millivolt-core-test-outdated-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let core = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            Arc::new(OutdatedService),
        );
        core.refresh_service_state(false);
        let snap = core.snapshot();
        assert!(!snap.service_connected);
        assert_eq!(snap.service_protocol_mismatch, Some(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Mock service that can be "down" and counts reconnections like the live pipe client.
    struct FlakyService {
        inner: Arc<MockServiceBridge>,
        down: std::sync::atomic::AtomicBool,
        generation: std::sync::atomic::AtomicU64,
    }
    impl ServiceBackend for FlakyService {
        fn send(&self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
            if self.down.load(Ordering::SeqCst) {
                return Err(ServiceError::Internal {
                    message: "hw-service unavailable".into(),
                });
            }
            self.inner.send(request)
        }
        fn connection_generation(&self) -> u64 {
            self.generation.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn reconnect_refreshes_window_and_component_list() {
        use millivolt_shared::{ComponentId, ComponentState, ComponentStatus};
        let dir = std::env::temp_dir().join(format!(
            "millivolt-core-test-reconnect-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mock = Arc::new(MockServiceBridge::new());
        let svc = Arc::new(FlakyService {
            inner: Arc::clone(&mock),
            down: true.into(),
            generation: 0.into(),
        });
        let core = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc.clone(),
        );
        core.refresh_service_state(false);
        assert!(!core.snapshot().service_connected);

        // The service comes back: the window is told, and the list is fetched without a click.
        let mut events = core.subscribe();
        svc.down.store(false, Ordering::SeqCst);
        svc.generation.store(1, Ordering::SeqCst);
        core.refresh_service_state(false);
        assert!(core.snapshot().service_connected);
        assert!(core.component_overview().is_some());
        let mut saw_state = false;
        while let Ok(ev) = events.try_recv() {
            saw_state |= matches!(ev, CoreEvent::StateChanged(_));
        }
        assert!(saw_state, "reconnect must redraw the window");

        // Restarted between two polls (never seen down) with a changed component list.
        let tuner = |v: &str| ComponentStatus {
            id: ComponentId::SimpleNvidiaUndervolt,
            installed_version: Some(v.into()),
            vetted_version: Some("1.0.10".into()),
            state: ComponentState::UpdateAvailable,
            rollback_version: None,
            download_bytes: None,
        };
        mock.components().set_status(tuner("1.0.9"));
        core.refresh_service_state(false);
        let unchanged = core.component_overview().unwrap();
        assert_ne!(
            unchanged
                .status(ComponentId::SimpleNvidiaUndervolt)
                .and_then(|s| s.installed_version.clone())
                .as_deref(),
            Some("1.0.9"),
            "no reconnect, no refetch"
        );
        svc.generation.store(2, Ordering::SeqCst);
        core.refresh_service_state(false);
        assert_eq!(
            core.component_overview()
                .unwrap()
                .status(ComponentId::SimpleNvidiaUndervolt)
                .and_then(|s| s.installed_version.clone())
                .as_deref(),
            Some("1.0.9")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn staged_app_installer_is_simulated_in_mock_mode() {
        use millivolt_shared::ComponentId;
        let (core, _mock_svc, dir) = temp_core("app-installer");
        assert!(core.launch_staged_app_installer().is_err());
        core.install_component(ComponentId::MillivoltApp).unwrap();
        for _ in 0..20 {
            core.refresh_service_state(false);
        }
        assert_eq!(
            core.launch_staged_app_installer(),
            Ok(AppInstallerLaunch::Simulated)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tray_visual_state_prioritizes_safe_mode_then_capture_then_undervolt() {
        let (core, mock_svc, dir) = temp_core("tray-state");
        assert_eq!(core.snapshot().tray_state, TrayVisualState::Stock);

        let pid = ProfileId::new("rtx50-gddr7-power-2-moderate").unwrap();
        let profile = core.resolve_profile(&pid).unwrap();
        core.apply_profile(profile, ApplyMode::Session).unwrap();
        assert_eq!(core.snapshot().tray_state, TrayVisualState::Undervolt);

        assert_eq!(
            compute_tray_state(core.snapshot().service_state.as_ref(), true),
            TrayVisualState::Benchmark
        );

        mock_svc.set_safe_mode(SafeModeReason::Manual, Some(pid));
        core.refresh_service_state(false);
        assert_eq!(core.snapshot().tray_state, TrayVisualState::SafeMode);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn function_keys_work_alone_except_the_ones_windows_reserves() {
        let (core, _svc, _dir) = temp_core("function-keys");
        core.update_hotkeys(HotkeyConfig {
            toggle_overlay: Some("F9".into()),
            cycle_overlay_preset: Some("Ctrl+F12".into()),
            ..Default::default()
        })
        .unwrap();
        let mut cfg = HotkeyConfig {
            toggle_overlay: Some("F12".into()),
            ..Default::default()
        };
        assert!(core.update_hotkeys(cfg.clone()).is_err());
        // One saved by an earlier version stays and doesn't block other edits.
        core.state.write().unwrap().settings.hotkeys = cfg.clone();
        cfg.cycle_overlay_preset = Some("F24".into());
        core.update_hotkeys(cfg).unwrap();
    }

    #[test]
    fn duplicate_hotkeys_report_conflict_without_crashing() {
        let (core, _svc, dir) = temp_core("hotkey-dup");
        let statuses = core
            .update_hotkeys(HotkeyConfig {
                toggle_overlay: Some("Ctrl+Shift+O".into()),
                cycle_overlay_preset: Some("ctrl+shift+o".into()),
                toggle_benchmark_capture: Some("F13".into()),
                ..Default::default()
            })
            .unwrap();

        assert!(statuses[0].conflict.is_none());
        assert!(
            statuses[1]
                .conflict
                .as_deref()
                .unwrap()
                .contains("already used by another Millivolt shortcut")
        );
        assert!(statuses[2].conflict.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn favorites_keep_their_slot_and_cap_at_three() {
        let (core, _svc, dir) = temp_core("favorites");
        let ids: Vec<ProfileId> = list_presets()
            .iter()
            .take(4)
            .map(|p| ProfileId::new(p.id).unwrap())
            .collect();
        for id in &ids[..3] {
            core.toggle_favorite(id).unwrap();
        }
        assert!(
            core.toggle_favorite(&ids[3]).is_err(),
            "a fourth star fails"
        );

        // Unstarring slot 1 leaves slots 0 and 2 where they were; the next star refills slot 1.
        let slots = core.toggle_favorite(&ids[1]).unwrap();
        assert_eq!(slots, [Some(ids[0].clone()), None, Some(ids[2].clone())]);
        let slots = core.toggle_favorite(&ids[3]).unwrap();
        assert_eq!(slots[1], Some(ids[3].clone()));

        let fav = core.favorite_profile(2).unwrap();
        assert_eq!(fav.id, ids[2]);
        assert!(fav.name.contains(" · "), "friendly name: {}", fav.name);
        let labels: Vec<usize> = core
            .state_sync_summary()
            .favorites
            .iter()
            .map(|f| f.slot)
            .collect();
        assert_eq!(labels, vec![0, 1, 2]);

        // Stars survive a restart (settings.json).
        assert_eq!(
            core.paths().load_settings().favorite_profiles[1],
            Some(ids[3].clone())
        );
        assert!(
            core.toggle_favorite(&ProfileId::new("no-such-profile").unwrap())
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_custom_profile_removes_its_star() {
        let (core, _svc, dir) = temp_core("favorites-custom");
        let profile = TuningProfile {
            id: ProfileId::new("quiet-925").unwrap(),
            name: "Quiet 925".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 925,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        };
        core.save_custom_profile(profile.clone()).unwrap();
        core.toggle_favorite(&profile.id).unwrap();
        assert_eq!(core.state_sync_summary().favorites[0].label, "Quiet 925");
        core.delete_custom_profile(&profile.id).unwrap();
        assert!(core.state_sync_summary().favorites.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reordering_custom_profiles_persists_and_updates_profiles_rev() {
        let (core, _svc, dir) = temp_core("reorder-custom");
        let make = |id: &str, name: &str| TuningProfile {
            id: ProfileId::new(id).unwrap(),
            name: name.into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: Some(2800),
            },
            memory: MemorySpec::Stock,
        };
        let a = make("alpha", "Alpha");
        let b = make("beta", "Beta");
        let c = make("gamma", "Gamma");
        for p in [&a, &b, &c] {
            core.save_custom_profile(p.clone()).unwrap();
        }
        let rev_before = core.state_sync_summary().profiles_rev;

        // Move last to first.
        let moved = core.reorder_custom_profile(&c.id, &a.id).unwrap();
        let ids: Vec<&str> = moved.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["gamma", "alpha", "beta"]);
        assert_ne!(
            core.state_sync_summary().profiles_rev,
            rev_before,
            "Stream Deck profile list revision should reflect custom profile order"
        );

        // Move first to middle.
        let moved = core.reorder_custom_profile(&c.id, &a.id).unwrap();
        let ids: Vec<&str> = moved.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "gamma", "beta"]);

        // Persisted in settings.json.
        let persisted: Vec<String> = core
            .paths()
            .load_settings()
            .custom_profiles
            .into_iter()
            .map(|p| p.id.as_str().to_owned())
            .collect();
        assert_eq!(persisted, vec!["alpha", "gamma", "beta"]);

        // Same ID or unknown ID is a safe no-op.
        let same = core.reorder_custom_profile(&a.id, &a.id).unwrap();
        assert_eq!(same.len(), 3);
        let unknown = ProfileId::new("missing").unwrap();
        let unchanged = core.reorder_custom_profile(&unknown, &a.id).unwrap();
        assert_eq!(unchanged[0].id, a.id);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn screen_snips_preserve_visibility_only_while_the_game_remains_in_view() {
        let surface = Some(ForegroundPlacement {
            window: 12,
            pid: 7,
            monitor: 1,
            fills_monitor: true,
        });
        assert!(overlay_game_visible(100, surface, &[1], true, true));
        assert!(!overlay_game_visible(100, surface, &[1], true, false));
        assert!(!overlay_game_visible(100, surface, &[], true, true));
        assert!(!overlay_game_visible(100, surface, &[1], false, true));
    }

    #[test]
    fn overlay_follows_game_focus_not_just_running_process() {
        const GAME: u32 = 100;
        const MON_A: isize = 1;
        const MON_B: isize = 2;
        let fg = |pid, monitor, fills_monitor| {
            Some(ForegroundPlacement {
                window: 9,
                pid,
                monitor,
                fills_monitor,
            })
        };
        // Game focused.
        assert!(game_in_front(GAME, fg(GAME, MON_A, true), &[]));
        // Another app focused, and no window of the game in view.
        assert!(!game_in_front(GAME, fg(7, MON_A, false), &[]));
        // Start menu / search / a small window over the game or beside it -> keep.
        assert!(game_in_front(GAME, fg(7, MON_A, false), &[MON_A]));
        // A maximized app on the game's monitor -> hide.
        assert!(!game_in_front(GAME, fg(7, MON_A, true), &[MON_A]));
        // Another app maximized on a second monitor while the game stays in view -> keep.
        assert!(game_in_front(GAME, fg(7, MON_B, true), &[MON_A]));
        // No foreground window (e.g. mid-switch): keep while the game is in view.
        assert!(game_in_front(GAME, None, &[MON_A]));
        assert!(!game_in_front(GAME, None, &[]));
    }

    #[test]
    fn ignored_game_list_is_normalized_persisted_and_deduplicated() {
        let (core, _svc, dir) = temp_core("ignore-games");
        assert_eq!(
            core.ignore_game_exe("RecompLauncher.exe").unwrap(),
            vec!["recomplauncher.exe".to_string()]
        );
        // Duplicate (different case) is not added twice.
        assert_eq!(core.ignore_game_exe("RECOMPLAUNCHER.EXE").unwrap().len(), 1);
        assert!(core.ignore_game_exe("C:\\evil\\x.exe").is_err());
        assert_eq!(
            core.paths().load_settings().ignored_game_exes,
            vec!["recomplauncher.exe".to_string()]
        );
        assert!(
            core.unignore_game_exe("RecompLauncher.exe")
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_games_only_overlay_stays_hidden_on_desktop_and_resolves_true_cap_mv() {
        assert!(!compute_effective_overlay_visible(
            OverlayVisibilityMode::InGamesOnly,
            false
        ));
        assert!(compute_effective_overlay_visible(
            OverlayVisibilityMode::InGamesOnly,
            true
        ));
        assert!(compute_effective_overlay_visible(
            OverlayVisibilityMode::AlwaysOn,
            false
        ));
        assert!(!compute_effective_overlay_visible(
            OverlayVisibilityMode::Off,
            true
        ));

        let (core, _svc, dir) = temp_core("cap-mv");
        assert_eq!(core.snapshot().active_cap_mv, None);
        assert_eq!(core.snapshot().active_cap_mhz, None);
        assert_eq!(
            core.snapshot().overlay_visibility_mode,
            OverlayVisibilityMode::InGamesOnly
        );

        let pid = ProfileId::new("rtx50-gddr7-power-1-low").unwrap();
        let profile = core.resolve_profile(&pid).unwrap();
        core.apply_profile(profile, ApplyMode::Daily).unwrap();
        assert_eq!(core.snapshot().active_cap_mv, Some(975));
        // The mock tuner's read-back curve tops out at 2745 MHz.
        assert_eq!(core.snapshot().active_cap_mhz, Some(2745));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tuning_only_preserves_the_previous_mode_and_blocks_capture_after_restart() {
        let (core, svc, dir) = temp_core("tuning-only");
        core.set_overlay_visibility_mode(OverlayVisibilityMode::AlwaysOn);
        core.set_tuning_only(true).unwrap();
        assert!(!core.toggle_overlay());
        assert!(!core.state_sync_summary().overlay_visible);
        let reloaded = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc,
        );
        assert!(reloaded.tuning_only());
        assert_eq!(
            reloaded.cycle_overlay_mode(None),
            OverlayVisibilityMode::Off
        );
        assert!(
            reloaded
                .start_quick_capture()
                .unwrap_err()
                .contains("Tuning only")
        );
        reloaded.set_tuning_only(false).unwrap();
        assert!(!reloaded.toggle_overlay());
        assert!(reloaded.toggle_overlay());
        assert_eq!(
            reloaded.snapshot().overlay_visibility_mode,
            OverlayVisibilityMode::AlwaysOn
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_accent_reaches_the_overlay_without_changing_the_saved_layout() {
        let (core, _svc, dir) = temp_core("accent-overlay");
        let (hub, sent) = std::sync::mpsc::channel();
        *core.hub_tx.lock().unwrap() = Some(hub);
        core.set_accent(millivolt_shared::AppAccent::Lavender)
            .unwrap();
        let Ok(HubControl::UpdateLayout(layout)) = sent.try_recv() else {
            panic!("the overlay gets the layout again");
        };
        assert_eq!(layout.voltage_color, None);
        assert_eq!(core.snapshot().active_layout.voltage_color, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_theme_persists_across_reloads() {
        let (core, svc, dir) = temp_core("theme-persist");
        assert_eq!(
            core.snapshot().settings.theme,
            millivolt_shared::AppTheme::Dark
        );
        core.set_accent(millivolt_shared::AppAccent::Glacier)
            .unwrap();
        core.set_theme(millivolt_shared::AppTheme::Light).unwrap();
        let reloaded = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc,
        );
        assert_eq!(
            reloaded.snapshot().settings.theme,
            millivolt_shared::AppTheme::Light
        );
        assert_eq!(
            reloaded.snapshot().settings.accent,
            millivolt_shared::AppAccent::Glacier
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn built_in_overlay_presets_can_be_removed_and_restored_with_one_kept() {
        let (core, svc, dir) = temp_core("removable-presets");
        let ids = |c: &AppCore| -> Vec<String> {
            c.snapshot()
                .layouts
                .into_iter()
                .map(|l| l.preset_id)
                .collect()
        };
        assert_eq!(
            ids(&core),
            vec![PRESET_CLASSIC_COMPACT_ID, PRESET_TOP_BAR_ID]
        );

        // Removing the active built-in switches to the remaining one and hides it across reloads.
        core.delete_overlay_layout(PRESET_CLASSIC_COMPACT_ID)
            .unwrap();
        assert_eq!(ids(&core), vec![PRESET_TOP_BAR_ID]);
        assert_eq!(core.snapshot().active_layout.preset_id, PRESET_TOP_BAR_ID);

        // The last remaining preset cannot be removed.
        assert!(core.delete_overlay_layout(PRESET_TOP_BAR_ID).is_err());
        assert_eq!(ids(&core), vec![PRESET_TOP_BAR_ID]);

        // Reloading preserves the hidden built-in preset.
        let reloaded = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc,
        );
        assert_eq!(ids(&reloaded), vec![PRESET_TOP_BAR_ID]);
        assert_eq!(
            reloaded.snapshot().active_layout.preset_id,
            PRESET_TOP_BAR_ID
        );

        // Adding the built-in back un-hides it and selects it.
        reloaded
            .update_overlay_layout(OverlayLayout::classic_compact())
            .unwrap();
        assert_eq!(
            ids(&reloaded),
            vec![PRESET_TOP_BAR_ID, PRESET_CLASSIC_COMPACT_ID]
        );
        assert_eq!(
            reloaded.snapshot().active_layout.preset_id,
            PRESET_CLASSIC_COMPACT_ID
        );
        assert!(
            reloaded
                .snapshot()
                .settings
                .hidden_overlay_presets
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
