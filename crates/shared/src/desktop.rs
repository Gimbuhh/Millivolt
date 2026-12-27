//! Desktop application settings, WebSocket loopback API contracts, and UI sync models
//!.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bench::CaptureIndicator;
use crate::bounds::validate_profile;
use crate::overlay::{HotkeyConfig, HotkeySpec, PRESET_CLASSIC_COMPACT_ID};
use crate::telemetry::TelemetrySnapshot;
use crate::types::{ApplyMode, ProfileId, SafetyState, TuningProfile};

/// Current JSON schema version for `%LOCALAPPDATA%\Millivolt\settings.json`.
pub const APP_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Loopback WebSocket API protocol version written into `%LOCALAPPDATA%\Millivolt\api.json`.
///
/// v2 (1.1.0, Stream Deck plugin): `list_profiles` and `toggle_benchmark_capture`, the
/// `profile_list` reply, and more state in `state_sync` (overlay mode and layout name, profile
/// label, favorites, capture progress). v1 clients keep working: nothing was removed.
pub const WS_API_PROTOCOL_VERSION: u32 = 2;

/// Maximum incoming WebSocket text/binary frame size (64 KiB).
pub const WS_MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Desktop application colour and surface theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    #[serde(
        alias = "glacial",
        alias = "graphite",
        alias = "classic",
        alias = "obsidian"
    )]
    Dark,
    Light,
}

impl AppTheme {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];
}

/// Alpine accent, independent of the desktop brightness. In the overlay it colors only the voltage
/// (see [`crate::OverlayLayout::voltage_color`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAccent {
    #[default]
    Jade,
    Glacier,
    Lavender,
}
impl AppAccent {
    pub const ALL: [Self; 3] = [Self::Jade, Self::Glacier, Self::Lavender];

    /// The name the app shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Jade => "Glorp",
            Self::Glacier => "Blorp",
            Self::Lavender => "Plorp",
        }
    }

    /// The shade (`0xRRGGBB`) for dark surfaces: **Dark** mode and the overlay.
    pub const fn on_dark(self) -> u32 {
        match self {
            Self::Jade => 0x86D9BC,
            Self::Glacier => 0xA5D4E8,
            Self::Lavender => 0xBDB2EF,
        }
    }
}

/// User preference for CPU sensor backend tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuSensorBackendPreference {
    /// Prefer Tier 1 PawnIO via `hw-service`, falling back cleanly to Tier 2 PDH.
    #[default]
    AutoPawnIo,
    /// Force unprivileged Tier 2 PDH only (CPU temp/power remain `None`, never faked).
    PdhOnly,
}

/// When the native DirectComposition HUD should be displayed on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayVisibilityMode {
    /// Show only while the tracked game is in view: focused, or on a monitor the focused window
    /// doesn't fill. Hidden (0 presents) without a game and behind other apps.
    #[default]
    InGamesOnly,
    /// Keep visible on both desktop and in games.
    AlwaysOn,
    /// Disabled (0 presents everywhere).
    Off,
}

/// Skipping at most one mode guarantees a useful cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayShortcut {
    #[default]
    RestoreLast,
    Cycle {
        skip: Option<OverlayVisibilityMode>,
    },
}

impl OverlayShortcut {
    pub fn next(
        self,
        current: OverlayVisibilityMode,
        last: OverlayVisibilityMode,
    ) -> OverlayVisibilityMode {
        use OverlayVisibilityMode::*;
        let advance = |mode| match mode {
            Off => InGamesOnly,
            InGamesOnly => AlwaysOn,
            AlwaysOn => Off,
        };
        match self {
            Self::RestoreLast => {
                if current == Off {
                    last
                } else {
                    Off
                }
            }
            Self::Cycle { skip } => {
                let next = advance(current);
                if skip == Some(next) {
                    advance(next)
                } else {
                    next
                }
            }
        }
    }
}

/// Remembered desktop window position, size, and maximized state in GPUI logical pixels
/// (in the coordinate space of the display it was last shown on).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedWindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
    /// Platform display UUID so multi-monitor setups restore on the same monitor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum StabilitySymptom {
    Heavy,
    Menus,
    Launch,
    Artifacts,
    Mixed,
    AtStock,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StabilityReport {
    pub observed_unix_s: u64,
    pub profile: TuningProfile,
    pub symptom: StabilitySymptom,
    pub proposal: Option<TuningProfile>,
}

/// A full stress-test pass that came with an imported file and was made on this card. Kept so it
/// still counts after the next export, like a local stress test.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedPass {
    /// [`crate::tuning_fingerprint`] of the settings that passed.
    pub settings: String,
    /// The card's identity hash, as in [`crate::MeasurementContext`]. Never exported.
    pub gpu_hash: String,
    /// When the test ran; 0 for a file from v1.2.1 to v1.2.3, which didn't record it.
    #[serde(default)]
    pub passed_unix_s: u64,
}

/// Persisted user-session desktop settings stored at `%LOCALAPPDATA%\Millivolt\settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettings {
    pub schema_version: u32,
    #[serde(default)]
    pub theme: AppTheme,
    #[serde(default)]
    pub accent: AppAccent,
    /// Read old files without relaxing the unknown-field check. Alpine ignores this override.
    #[serde(default, rename = "overlay_theme", skip_serializing)]
    pub legacy_overlay_theme: Option<AppTheme>,
    #[serde(default = "default_hotkeys")]
    pub hotkeys: HotkeyConfig,
    #[serde(default)]
    pub overlay_shortcut: OverlayShortcut,
    #[serde(default)]
    pub cpu_sensor_backend: CpuSensorBackendPreference,
    /// Transient manual PID override; kept readable for older settings.json files but never written.
    #[serde(default, skip_serializing)]
    pub manual_pid: Option<u32>,
    /// Persistence mode used when WebSocket clients invoke `apply_profile`.
    /// Defaults to `Session` (safest: nothing persists).
    #[serde(default = "default_ws_apply_mode")]
    pub ws_apply_mode: ApplyMode,
    #[serde(default = "default_active_overlay_preset")]
    pub active_overlay_preset_id: String,
    /// Built-in overlay presets (`classic-compact`, `top-bar`) removed from the user's preset
    /// list; kept hidden across restarts until added back.
    #[serde(default)]
    pub hidden_overlay_presets: Vec<String>,
    #[serde(default)]
    pub overlay_visibility_mode: OverlayVisibilityMode,
    /// Suspend game tracking without overwriting the preferred overlay mode.
    #[serde(default)]
    pub tuning_only: bool,
    /// Legacy boolean kept for backward-compatible migration of existing v1 settings files.
    #[serde(default = "default_true")]
    pub overlay_visible_on_start: bool,
    #[serde(default)]
    pub custom_profiles: Vec<TuningProfile>,
    #[serde(default)]
    pub profile_revisions: Vec<TuningProfile>,
    #[serde(default)]
    pub imported_settings: Vec<String>,
    /// Stress-test passes from imported files that were made on this card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported_passes: Vec<ImportedPass>,
    #[serde(default)]
    pub stability_reports: Vec<StabilityReport>,
    #[serde(default)]
    pub portable_runs: Vec<serde_json::Value>,
    /// Executables the user marked "Not a game" (lowercase basenames, e.g. `recomplauncher.exe`).
    /// Automatic game detection skips them; a manual PID still works.
    #[serde(default)]
    pub ignored_game_exes: Vec<String>,
    /// Starred tuning profiles (vetted preset or custom profile ids) in fixed slots, so a
    /// favorite's hotkey keeps pointing at it when another favorite is removed.
    #[serde(default)]
    pub favorite_profiles: [Option<ProfileId>; MAX_FAVORITE_PROFILES],
    /// Remembered desktop window size, position, and maximized state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_bounds: Option<SavedWindowBounds>,
    /// Accept the retired profile selector without allowing arbitrary unknown settings.
    #[serde(default, rename = "profiles_view", skip_serializing)]
    pub legacy_profiles_view: Option<CollectionView>,
    /// How finished Auto-tune results are shown (List is the table).
    #[serde(default)]
    pub results_view: CollectionView,
    /// The NVIDIA driver version the user last saw. A different version at start-up shows the
    /// driver-change notice until the user dismisses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_driver: Option<String>,
}

/// Cards or a compact list or table. Older files without a preference retain Cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionView {
    #[default]
    Cards,
    List,
}

/// Number of favorite-profile slots (sidebar quick-select, tray menu, hotkeys).
pub const MAX_FAVORITE_PROFILES: usize = 3;

/// Maximum number of entries in [`AppSettings::ignored_game_exes`].
pub const MAX_IGNORED_GAME_EXES: usize = 128;

/// Normalize a user-supplied executable basename for the "Not a game" list.
///
/// Accepts only a bare `*.exe` file name (no directories, drive letters, or control characters),
/// 5..=128 characters, and returns it lowercased so comparisons are case-insensitive.
pub fn normalize_game_exe(raw: &str) -> Result<String, SettingsValidationError> {
    let name = raw.trim();
    let invalid = |message: &str| SettingsValidationError::InvalidField {
        field: "ignored_game_exes",
        message: message.into(),
    };
    if name.len() < 5 || name.len() > 128 {
        return Err(invalid("must be 5..=128 characters"));
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(invalid("must be a bare executable file name"));
    }
    let lower = name.to_lowercase();
    if !lower.ends_with(".exe") {
        return Err(invalid("must end with .exe"));
    }
    Ok(lower)
}

fn default_hotkeys() -> HotkeyConfig {
    HotkeyConfig {
        toggle_overlay: Some("Ctrl+Shift+O".into()),
        cycle_overlay_preset: Some("Ctrl+Shift+P".into()),
        toggle_benchmark_capture: Some("Ctrl+Shift+B".into()),
        apply_favorite_1: None,
        apply_favorite_2: None,
        apply_favorite_3: None,
        reset_to_stock: None,
    }
}

fn default_ws_apply_mode() -> ApplyMode {
    ApplyMode::Session
}

fn default_active_overlay_preset() -> String {
    PRESET_CLASSIC_COMPACT_ID.to_string()
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: APP_SETTINGS_SCHEMA_VERSION,
            theme: AppTheme::default(),
            accent: AppAccent::default(),
            legacy_overlay_theme: None,
            hotkeys: default_hotkeys(),
            overlay_shortcut: OverlayShortcut::default(),
            cpu_sensor_backend: CpuSensorBackendPreference::AutoPawnIo,
            manual_pid: None,
            ws_apply_mode: ApplyMode::Session,
            active_overlay_preset_id: default_active_overlay_preset(),
            hidden_overlay_presets: Vec::new(),
            overlay_visibility_mode: OverlayVisibilityMode::InGamesOnly,
            tuning_only: false,
            overlay_visible_on_start: true,
            custom_profiles: Vec::new(),
            profile_revisions: vec![],
            imported_settings: vec![],
            imported_passes: vec![],
            stability_reports: vec![],
            portable_runs: vec![],
            ignored_game_exes: Vec::new(),
            favorite_profiles: Default::default(),
            window_bounds: None,
            legacy_profiles_view: None,
            results_view: CollectionView::Cards,
            known_driver: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SettingsValidationError {
    #[error("unsupported settings schema_version {found} (supported: 1)")]
    UnsupportedSchemaVersion { found: u32 },
    #[error("invalid settings JSON: {message}")]
    Json { message: String },
    #[error("invalid setting '{field}': {message}")]
    InvalidField {
        field: &'static str,
        message: String,
    },
}

impl AppSettings {
    /// Tuning only suspends the overlay without changing the saved visibility preference.
    pub fn effective_overlay_mode(&self) -> OverlayVisibilityMode {
        if self.tuning_only {
            OverlayVisibilityMode::Off
        } else {
            self.overlay_visibility_mode
        }
    }

    /// Validate every field in [`AppSettings`].
    pub fn validate(&self) -> Result<(), SettingsValidationError> {
        if self.schema_version != APP_SETTINGS_SCHEMA_VERSION {
            return Err(SettingsValidationError::UnsupportedSchemaVersion {
                found: self.schema_version,
            });
        }

        for action in HotkeyAction::ALL {
            if let Some(raw) = self.hotkeys.binding(action) {
                HotkeySpec::parse(raw).map_err(|e| SettingsValidationError::InvalidField {
                    field: action.settings_field(),
                    message: e.to_string(),
                })?;
            }
        }

        let favorites: Vec<&ProfileId> = self.favorite_profiles.iter().flatten().collect();
        if favorites
            .iter()
            .enumerate()
            .any(|(i, id)| favorites[..i].contains(id))
        {
            return Err(SettingsValidationError::InvalidField {
                field: "favorite_profiles",
                message: "a profile can only be starred once".into(),
            });
        }

        if let Some(pid) = self.manual_pid
            && pid == 0
        {
            return Err(SettingsValidationError::InvalidField {
                field: "manual_pid",
                message: "PID must be greater than 0".into(),
            });
        }

        if self.active_overlay_preset_id.is_empty()
            || self.active_overlay_preset_id.len() > 48
            || !self
                .active_overlay_preset_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(SettingsValidationError::InvalidField {
                field: "active_overlay_preset_id",
                message: "must match [a-z0-9-]{1,48}".into(),
            });
        }

        if self.ignored_game_exes.len() > MAX_IGNORED_GAME_EXES {
            return Err(SettingsValidationError::InvalidField {
                field: "ignored_game_exes",
                message: format!("at most {MAX_IGNORED_GAME_EXES} entries"),
            });
        }
        for exe in &self.ignored_game_exes {
            if normalize_game_exe(exe)? != *exe {
                return Err(SettingsValidationError::InvalidField {
                    field: "ignored_game_exes",
                    message: "entries must be lowercase executable names".into(),
                });
            }
        }

        for profile in &self.custom_profiles {
            validate_profile(profile, None).map_err(|e| SettingsValidationError::InvalidField {
                field: "custom_profiles",
                message: e.to_string(),
            })?;
        }

        if let Some(bounds) = &self.window_bounds {
            if !(1..=16_384).contains(&bounds.width) || !(1..=16_384).contains(&bounds.height) {
                return Err(SettingsValidationError::InvalidField {
                    field: "window_bounds",
                    message: "width and height must be 1..=16384".into(),
                });
            }
            if !(-65_536..=65_536).contains(&bounds.x) || !(-65_536..=65_536).contains(&bounds.y) {
                return Err(SettingsValidationError::InvalidField {
                    field: "window_bounds",
                    message: "x and y must be -65536..=65536".into(),
                });
            }
            if let Some(uuid) = &bounds.display_uuid
                && (uuid.is_empty()
                    || uuid.len() > 64
                    || !uuid.bytes().all(|b| b.is_ascii_graphic()))
            {
                return Err(SettingsValidationError::InvalidField {
                    field: "window_bounds",
                    message: "display_uuid must be 1..=64 printable ASCII characters".into(),
                });
            }
        }

        Ok(())
    }

    /// Parse, migrate older schema versions, and validate settings JSON.
    pub fn from_json_str(raw: &str) -> Result<Self, SettingsValidationError> {
        let mut value: Value =
            serde_json::from_str(raw).map_err(|e| SettingsValidationError::Json {
                message: e.to_string(),
            })?;
        migrate_settings_json(&mut value)?;
        let settings: Self =
            serde_json::from_value(value).map_err(|e| SettingsValidationError::Json {
                message: e.to_string(),
            })?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn to_json_pretty(&self) -> Result<String, SettingsValidationError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| SettingsValidationError::Json {
            message: e.to_string(),
        })
    }
}

fn migrate_settings_json(value: &mut Value) -> Result<(), SettingsValidationError> {
    let Some(obj) = value.as_object_mut() else {
        return Err(SettingsValidationError::Json {
            message: "settings document must be a JSON object".into(),
        });
    };

    let version = match obj.get("schema_version") {
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| SettingsValidationError::InvalidField {
                field: "schema_version",
                message: "must be an unsigned integer".into(),
            })?,
        None => 0,
    };

    match version {
        0 => {
            obj.insert(
                "schema_version".into(),
                Value::from(APP_SETTINGS_SCHEMA_VERSION),
            );
            Ok(())
        }
        APP_SETTINGS_SCHEMA_VERSION => {
            // Migrate v1 files written before `overlay_visibility_mode` existed.
            if !obj.contains_key("overlay_visibility_mode") {
                let enabled = obj
                    .get("overlay_visible_on_start")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                obj.insert(
                    "overlay_visibility_mode".into(),
                    Value::String(if enabled { "in_games_only" } else { "off" }.into()),
                );
            }
            Ok(())
        }
        other => Err(SettingsValidationError::UnsupportedSchemaVersion { found: other }),
    }
}

/// Global hotkey actions registered via Win32 `RegisterHotKey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    ToggleOverlay,
    CycleOverlayPreset,
    ToggleBenchmarkCapture,
    ApplyFavorite1,
    ApplyFavorite2,
    ApplyFavorite3,
    ResetToStock,
}

impl HotkeyAction {
    pub const ALL: [Self; 7] = [
        Self::ToggleOverlay,
        Self::CycleOverlayPreset,
        Self::ToggleBenchmarkCapture,
        Self::ApplyFavorite1,
        Self::ApplyFavorite2,
        Self::ApplyFavorite3,
        Self::ResetToStock,
    ];

    /// The favorite slot (0-based) this action applies, if it is a favorite hotkey.
    pub fn favorite_slot(self) -> Option<usize> {
        match self {
            Self::ApplyFavorite1 => Some(0),
            Self::ApplyFavorite2 => Some(1),
            Self::ApplyFavorite3 => Some(2),
            _ => None,
        }
    }

    pub fn win32_id(self) -> i32 {
        match self {
            Self::ToggleOverlay => 1,
            Self::CycleOverlayPreset => 2,
            Self::ToggleBenchmarkCapture => 3,
            Self::ApplyFavorite1 => 4,
            Self::ApplyFavorite2 => 5,
            Self::ApplyFavorite3 => 6,
            Self::ResetToStock => 7,
        }
    }

    pub fn from_win32_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.win32_id() == id)
    }

    /// Settings field name used in validation errors.
    fn settings_field(self) -> &'static str {
        match self {
            Self::ToggleOverlay => "hotkeys.toggle_overlay",
            Self::CycleOverlayPreset => "hotkeys.cycle_overlay_preset",
            Self::ToggleBenchmarkCapture => "hotkeys.toggle_benchmark_capture",
            Self::ApplyFavorite1 => "hotkeys.apply_favorite_1",
            Self::ApplyFavorite2 => "hotkeys.apply_favorite_2",
            Self::ApplyFavorite3 => "hotkeys.apply_favorite_3",
            Self::ResetToStock => "hotkeys.reset_to_stock",
        }
    }
}

impl HotkeyConfig {
    /// The shortcut bound to `action`, if any.
    pub fn binding(&self, action: HotkeyAction) -> Option<&String> {
        match action {
            HotkeyAction::ToggleOverlay => self.toggle_overlay.as_ref(),
            HotkeyAction::CycleOverlayPreset => self.cycle_overlay_preset.as_ref(),
            HotkeyAction::ToggleBenchmarkCapture => self.toggle_benchmark_capture.as_ref(),
            HotkeyAction::ApplyFavorite1 => self.apply_favorite_1.as_ref(),
            HotkeyAction::ApplyFavorite2 => self.apply_favorite_2.as_ref(),
            HotkeyAction::ApplyFavorite3 => self.apply_favorite_3.as_ref(),
            HotkeyAction::ResetToStock => self.reset_to_stock.as_ref(),
        }
    }

    /// Mutable slot for `action`'s shortcut.
    pub fn binding_mut(&mut self, action: HotkeyAction) -> &mut Option<String> {
        match action {
            HotkeyAction::ToggleOverlay => &mut self.toggle_overlay,
            HotkeyAction::CycleOverlayPreset => &mut self.cycle_overlay_preset,
            HotkeyAction::ToggleBenchmarkCapture => &mut self.toggle_benchmark_capture,
            HotkeyAction::ApplyFavorite1 => &mut self.apply_favorite_1,
            HotkeyAction::ApplyFavorite2 => &mut self.apply_favorite_2,
            HotkeyAction::ApplyFavorite3 => &mut self.apply_favorite_3,
            HotkeyAction::ResetToStock => &mut self.reset_to_stock,
        }
    }
}

/// Live registration status for a single hotkey action (for Settings conflict UI).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBindingStatus {
    pub action: HotkeyAction,
    pub shortcut: Option<String>,
    pub registered: bool,
    pub conflict: Option<String>,
}

/// Attached display summary sent to the Overlay Builder monitor selector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: u32,
    pub is_primary: bool,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

/// Discovery file written to `%LOCALAPPDATA%\Millivolt\api.json` on desktop startup.
/// Never log the `token` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WsApiFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub protocol_version: u32,
}

/// Strictly allowlisted WebSocket client messages.
/// Empty struct variants `{}` ensure `#[serde(deny_unknown_fields)]` rejects any extra keys on
/// parameterless actions as well.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WsClientMessage {
    SubscribeTelemetry {
        #[serde(default = "default_true")]
        enabled: bool,
    },
    ApplyProfile {
        profile_id: ProfileId,
    },
    ResetToStock {},
    ToggleOverlay {},
    CycleOverlayMode {
        #[serde(default)]
        skip: Option<OverlayVisibilityMode>,
    },
    CycleOverlayPreset {},
    StartBenchmarkCapture {},
    StopBenchmarkCapture {},
    /// v2: the profiles a key can apply, answered with `profile_list`.
    ListProfiles {},
    /// v2: the same as the benchmark-capture shortcut (start or stop).
    ToggleBenchmarkCapture {},
}

/// One starred profile, in slot order (`slot` 0 is "Favorite 1").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WsFavorite {
    pub slot: usize,
    pub profile_id: ProfileId,
    pub label: String,
}

/// A profile a client can apply by id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WsProfileEntry {
    pub profile_id: ProfileId,
    pub label: String,
}

/// A titled group of profiles ("Your profiles", or the card family's presets).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WsProfileGroup {
    pub label: String,
    pub profiles: Vec<WsProfileEntry>,
}

/// Typed WebSocket error codes returned to loopback clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WsErrorCode {
    InvalidMessage,
    UnknownAction,
    RateLimited,
    UnknownProfile,
    ServiceUnavailable,
    ActionFailed,
}

/// Final result of a quick capture. An action acknowledgement only indicates acceptance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickCaptureResult {
    Saved,
    Cancelled,
    Failed,
}

/// Outbound WebSocket messages pushed from the desktop backend to authenticated clients.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsServerMessage {
    Ack {
        action: String,
        ok: bool,
    },
    Error {
        code: WsErrorCode,
        message: String,
    },
    StateSync {
        #[serde(default)]
        tuning_only: bool,
        overlay_visible: bool,
        active_overlay_preset_id: String,
        active_profile: Option<ProfileId>,
        /// A benchmark or stress-test job is running.
        capture_active: bool,
        safety: SafetyState,
        /// v2: "In games", "Always" or "Off".
        #[serde(default)]
        overlay_visibility_mode: OverlayVisibilityMode,
        /// v2: the active overlay layout's name.
        #[serde(default)]
        active_overlay_preset_name: String,
        /// False when the service is unreachable or the profile failed read-back.
        #[serde(default)]
        profile_known: bool,
        /// v2: short name of `active_profile` ("Balanced", or a custom profile's name).
        #[serde(default)]
        active_profile_label: Option<String>,
        /// v2: starred profiles that still resolve, in slot order.
        #[serde(default)]
        favorites: Vec<WsFavorite>,
        /// v2: an in-game capture waiting to start or recording; `None` otherwise.
        #[serde(default)]
        capture: Option<CaptureIndicator>,
        #[serde(default)]
        capture_result: Option<QuickCaptureResult>,
        /// v2: the running job is a stress test.
        #[serde(default)]
        stress_active: bool,
        /// v2: changes whenever `list_profiles` would return a different list (the card's
        /// family became known, a profile was saved or deleted). Clients ask again when it
        /// changes.
        #[serde(default)]
        profiles_rev: u32,
    },
    Telemetry {
        snapshot: Box<TelemetrySnapshot>,
    },
    /// v2: reply to `list_profiles`. Favorites and Stock aren't listed; `state_sync` carries
    /// the favorites and `reset_to_stock` is its own action.
    ProfileList {
        groups: Vec<WsProfileGroup>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_profile_view_does_not_change_results() {
        let settings = AppSettings::from_json_str(
            r#"{"schema_version":1,"profiles_view":"list","results_view":"cards"}"#,
        )
        .unwrap();
        assert_eq!(settings.results_view, CollectionView::Cards);
        assert!(
            serde_json::to_value(settings)
                .unwrap()
                .get("profiles_view")
                .is_none()
        );
    }

    #[test]
    fn overlay_shortcut_cycles_from_every_mode_and_loads_old_settings() {
        use OverlayVisibilityMode::*;
        let legacy = AppSettings::from_json_str(r#"{"schema_version":1}"#).unwrap();
        assert_eq!(legacy.theme, AppTheme::Dark);
        for name in ["glacial", "graphite", "obsidian", "classic"] {
            let mut old = serde_json::to_value(AppSettings::default()).unwrap();
            old.as_object_mut().unwrap().remove("accent");
            old["theme"] = name.into();
            old["tuning_only"] = true.into();
            old["overlay_theme"] = "graphite".into();
            let migrated: AppSettings = serde_json::from_value(old).unwrap();
            assert_eq!(migrated.theme, AppTheme::Dark);
            assert!(migrated.tuning_only);
            assert_eq!(migrated.accent, AppAccent::Jade);
            assert!(
                serde_json::to_value(migrated)
                    .unwrap()
                    .get("overlay_theme")
                    .is_none()
            );
        }
        for theme in AppTheme::ALL {
            let settings = AppSettings {
                theme,
                ..Default::default()
            };
            assert_eq!(
                AppSettings::from_json_str(&serde_json::to_string(&settings).unwrap())
                    .unwrap()
                    .theme,
                theme
            );
        }
        assert_eq!(legacy.overlay_shortcut, OverlayShortcut::RestoreLast);
        for (skip, expected) in [
            (None, [InGamesOnly, AlwaysOn, Off]),
            (Some(Off), [InGamesOnly, AlwaysOn, InGamesOnly]),
            (Some(InGamesOnly), [AlwaysOn, AlwaysOn, Off]),
            (Some(AlwaysOn), [InGamesOnly, Off, Off]),
        ] {
            let shortcut = OverlayShortcut::Cycle { skip };
            assert_eq!(
                [Off, InGamesOnly, AlwaysOn].map(|mode| shortcut.next(mode, AlwaysOn)),
                expected
            );
            let settings = AppSettings {
                overlay_shortcut: shortcut,
                ..Default::default()
            };
            assert_eq!(
                AppSettings::from_json_str(&serde_json::to_string(&settings).unwrap())
                    .unwrap()
                    .overlay_shortcut,
                shortcut
            );
        }
    }

    #[test]
    fn ignored_game_exes_are_normalized_and_validated() {
        assert_eq!(
            normalize_game_exe("  RecompLauncher.exe ").unwrap(),
            "recomplauncher.exe"
        );
        assert!(normalize_game_exe("C:\\Games\\x.exe").is_err());
        assert!(normalize_game_exe("../x.exe").is_err());
        assert!(normalize_game_exe("launcher").is_err());
        assert!(normalize_game_exe("a\u{0}.exe").is_err());

        // Old settings files without the field still load.
        let legacy = serde_json::json!({ "schema_version": 1 });
        let loaded = AppSettings::from_json_str(&legacy.to_string()).unwrap();
        assert!(loaded.ignored_game_exes.is_empty());

        let mut bad = AppSettings {
            ignored_game_exes: vec!["Upper.exe".into()],
            ..AppSettings::default()
        };
        assert!(bad.validate().is_err());
        bad.ignored_game_exes = vec!["upper.exe".into()];
        assert!(bad.validate().is_ok());
    }

    #[test]
    fn settings_migration_upgrades_unversioned_and_rejects_future() {
        let mut val = serde_json::to_value(AppSettings::default()).unwrap();
        val.as_object_mut().unwrap().remove("schema_version");

        let migrated = AppSettings::from_json_str(&val.to_string()).unwrap();
        assert_eq!(migrated.schema_version, APP_SETTINGS_SCHEMA_VERSION);
        assert_eq!(migrated.ws_apply_mode, ApplyMode::Session);

        val.as_object_mut()
            .unwrap()
            .insert("schema_version".into(), Value::from(42u32));
        assert_eq!(
            AppSettings::from_json_str(&val.to_string()).unwrap_err(),
            SettingsValidationError::UnsupportedSchemaVersion { found: 42 }
        );
    }

    #[test]
    fn ws_client_message_enforces_allowlist_and_denies_unknown_fields() {
        let ok: WsClientMessage = serde_json::from_str(
            r#"{"action":"apply_profile","profile_id":"rtx50-gddr7-power-2-moderate"}"#,
        )
        .unwrap();
        assert!(matches!(ok, WsClientMessage::ApplyProfile { .. }));

        let sub: WsClientMessage =
            serde_json::from_str(r#"{"action":"subscribe_telemetry"}"#).unwrap();
        assert_eq!(sub, WsClientMessage::SubscribeTelemetry { enabled: true });

        // Unknown action rejected.
        assert!(
            serde_json::from_str::<WsClientMessage>(r#"{"action":"run_shell","cmd":"calc"}"#)
                .is_err()
        );
        // Unknown field on known action rejected.
        assert!(
            serde_json::from_str::<WsClientMessage>(
                r#"{"action":"reset_to_stock","extra_arg":"--evil"}"#
            )
            .is_err()
        );
        // Invalid ProfileId rejected.
        assert!(
            serde_json::from_str::<WsClientMessage>(
                r#"{"action":"apply_profile","profile_id":"../evil;cmd"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn saved_window_bounds_round_trip_and_validate() {
        let s = AppSettings {
            window_bounds: Some(SavedWindowBounds {
                x: -1200,
                y: 120,
                width: 1320,
                height: 860,
                maximized: true,
                display_uuid: Some("12345678-1234-1234-1234-123456789abc".into()),
            }),
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let parsed = AppSettings::from_json_str(&json).unwrap();
        assert_eq!(parsed.window_bounds, s.window_bounds);

        // Zero width rejected.
        let mut bad = s.clone();
        bad.window_bounds.as_mut().unwrap().width = 0;
        assert!(bad.validate().is_err());

        // Legacy settings JSON without window_bounds still loads.
        let legacy = serde_json::json!({ "schema_version": 1 });
        let loaded = AppSettings::from_json_str(&legacy.to_string()).unwrap();
        assert_eq!(loaded.window_bounds, None);
    }
}
