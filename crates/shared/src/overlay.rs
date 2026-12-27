//! Overlay wire protocol, versioned layout JSON schema, built-in presets, MPO fallback diagnostics,
//! and typed `RegisterHotKey` hotkey specifications.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::desktop::{AppAccent, AppTheme};
use crate::telemetry::{FrameBatch, PresentMode, TelemetrySnapshot};

/// Anonymous-pipe protocol version between hub (desktop app or CLI) and `millivolt-overlay.exe`.
pub const OVERLAY_PROTOCOL_VERSION: u32 = 2;

/// Current JSON schema version for [`OverlayLayout`] documents.
///
/// Version 2 (v1.4.0): `opacity` is how solid the background is and no longer fades the text,
/// and `sections.usage_bars` exists.
pub const OVERLAY_LAYOUT_SCHEMA_VERSION: u32 = 2;

pub const PRESET_CLASSIC_COMPACT_ID: &str = "classic-compact";
pub const PRESET_TOP_BAR_ID: &str = "top-bar";
pub const PRESET_MINIMAL_ID: &str = "minimal";

// ---------------------------------------------------------------------------
// Anonymous-pipe protocol (Hub <-> Overlay)
// ---------------------------------------------------------------------------

/// Messages sent from the hub to `millivolt-overlay.exe` over inherited `stdin`
/// using length-prefixed JSON frames (`write_frame` / `read_frame`, max 64 KiB).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OverlayCommand {
    /// Must be the first message sent by the hub; version mismatch terminates the overlay.
    Hello { protocol_version: u32 },
    /// Apply or hot-swap the active overlay layout/preset.
    Layout { layout: Box<OverlayLayout> },
    /// Slow telemetry snapshot (2-4 Hz).
    Snapshot { snapshot: Box<TelemetrySnapshot> },
    /// Incremental per-frame frametime samples (up to graph cadence).
    FrameBatch {
        batch: FrameBatch,
        /// The graph starts again from this batch: what the overlay had is out of date.
        #[serde(default)]
        history: bool,
    },
    /// Show or hide the overlay window. Hidden => zero DXGI presents.
    Visibility { visible: bool },
    /// Which game window (`HWND`) the overlay belongs to: other windows cover both. `None` keeps
    /// it above every window.
    Stacking { game_window: Option<i64> },
    /// Request clean overlay shutdown.
    Shutdown,
}

/// Status and diagnostic events emitted by `millivolt-overlay.exe` to the hub over inherited `stdout`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum OverlayEvent {
    HelloAck {
        protocol_version: u32,
        overlay_version: String,
    },
    Ready {
        width: u32,
        height: u32,
        dpi: u32,
        monitor_index: u32,
    },
    GeometryChanged {
        width: u32,
        height: u32,
        dpi: u32,
        monitor_index: u32,
    },
    Error {
        code: OverlayErrorCode,
        message: String,
    },
    Exited {
        frames_presented: u64,
    },
}

/// Typed error codes reported from `millivolt-overlay.exe` back to the hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayErrorCode {
    ProtocolVersionMismatch,
    HandshakeRequired,
    InvalidLayout,
    GraphicsDeviceLost,
    GraphicsInitFailed,
    Internal,
}

// ---------------------------------------------------------------------------
// Versioned Overlay Layout Schema & Built-in Presets
// ---------------------------------------------------------------------------

/// Card vs Gamescope/SteamOS-style horizontal strip orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayOrientation {
    #[default]
    Vertical,
    Horizontal,
}

/// Screen edge/corner anchor on the chosen monitor rect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAnchor {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// Visual surface style for [`OverlayOrientation::Horizontal`] bars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarStyle {
    /// Floating Dynamic-Island style capsule pill tightly hugging visible content.
    #[default]
    FloatingPill,
    /// Compact content-sized rectangle sitting flush against the anchored monitor edge/corner.
    CompactFlush,
}

/// Target display selection, including second-monitor Dock Mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MonitorSelection {
    #[default]
    Primary,
    Index {
        index: u32,
    },
    /// Place the overlay on a secondary monitor's work area (`rcWork`), falling back to Primary
    /// if only one display is attached.
    Dock {
        #[serde(default)]
        monitor_index: Option<u32>,
    },
}

/// Allowed frametime-graph presentation cadences (60 / 30 / 15 / 4 Hz).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GraphCadenceHz {
    #[default]
    #[serde(rename = "60")]
    Hz60,
    #[serde(rename = "30")]
    Hz30,
    #[serde(rename = "15")]
    Hz15,
    #[serde(rename = "4")]
    Hz4,
}

impl GraphCadenceHz {
    pub fn as_hz(self) -> u32 {
        match self {
            Self::Hz60 => 60,
            Self::Hz30 => 30,
            Self::Hz15 => 15,
            Self::Hz4 => 4,
        }
    }

    pub fn from_u32(v: u32) -> Option<Self> {
        match v {
            60 => Some(Self::Hz60),
            30 => Some(Self::Hz30),
            15 => Some(Self::Hz15),
            4 => Some(Self::Hz4),
            _ => None,
        }
    }

    /// Next lower cadence suggested when DWM falls back to `Composed: Flip`.
    pub fn lower_step(self) -> Option<Self> {
        match self {
            Self::Hz60 => Some(Self::Hz15),
            Self::Hz30 => Some(Self::Hz15),
            Self::Hz15 => Some(Self::Hz4),
            Self::Hz4 => None,
        }
    }
}

impl fmt::Display for GraphCadenceHz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} Hz", self.as_hz())
    }
}

/// Y-axis scaling strategy for the frametime graph.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum GraphYAxisMode {
    Fixed {
        min_ms: f32,
        max_ms: f32,
    },
    Auto {
        /// Headroom multiplier above the observed peak (e.g. `1.20` = +20% headroom).
        #[serde(default = "default_auto_headroom")]
        headroom_factor: f32,
        /// Minimum ceiling in ms so flat 300 FPS frametimes remain readable (e.g. `16.7` or `20.0`).
        #[serde(default = "default_auto_min_ceiling_ms")]
        min_ceiling_ms: f32,
    },
}

fn default_auto_headroom() -> f32 {
    1.25
}

fn default_auto_min_ceiling_ms() -> f32 {
    10.0
}

impl Default for GraphYAxisMode {
    fn default() -> Self {
        Self::Auto {
            headroom_factor: default_auto_headroom(),
            min_ceiling_ms: default_auto_min_ceiling_ms(),
        }
    }
}

/// Toggleable GPU fields in the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuSectionConfig {
    pub enabled: bool,
    pub show_name: bool,
    pub show_temp: bool,
    pub show_usage: bool,
    pub show_clock: bool,
    pub show_power: bool,
    pub show_fan_rpm: bool,
    pub show_vram: bool,
}

impl Default for GpuSectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_name: true,
            show_temp: true,
            show_usage: true,
            show_clock: true,
            show_power: true,
            show_fan_rpm: true,
            show_vram: true,
        }
    }
}

/// Toggleable CPU fields in the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuSectionConfig {
    pub enabled: bool,
    pub show_name: bool,
    pub show_temp: bool,
    pub show_usage: bool,
    pub show_clock: bool,
    pub show_power: bool,
}

impl Default for CpuSectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_name: true,
            show_temp: true,
            show_usage: true,
            show_clock: true,
            show_power: true,
        }
    }
}

/// Frametime graph visual configuration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrametimeGraphConfig {
    pub enabled: bool,
    /// Graph width in DIPs (used for inline graph in `Horizontal`, or minimum width in `Vertical`).
    pub width_dip: u32,
    /// Graph height in DIPs.
    pub height_dip: u32,
    #[serde(default)]
    pub y_axis: GraphYAxisMode,
}

impl Default for FrametimeGraphConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            width_dip: 288,
            height_dip: 52,
            y_axis: GraphYAxisMode::default(),
        }
    }
}

/// Width and height of the corner card's graph (DIP).
pub const CARD_GRAPH_DIP: (u32, u32) = (222, 16);

/// Visibility of each metric block in an [`OverlayLayout`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlaySections {
    pub gpu: GpuSectionConfig,
    pub cpu: CpuSectionConfig,
    pub ram: bool,
    pub graphics_api: bool,
    pub fps: bool,
    pub one_pct_low: bool,
    pub frametime_ms: bool,
    pub frametime_graph: FrametimeGraphConfig,
    /// Thin usage bars under the GPU and CPU rows of the corner card.
    #[serde(default)]
    pub usage_bars: bool,
}

impl Default for OverlaySections {
    fn default() -> Self {
        Self {
            gpu: GpuSectionConfig::default(),
            cpu: CpuSectionConfig::default(),
            ram: true,
            graphics_api: true,
            fps: true,
            one_pct_low: true,
            frametime_ms: true,
            frametime_graph: FrametimeGraphConfig::default(),
            usage_bars: false,
        }
    }
}

/// Reorderable top-level HUD block identifiers for Overlay Builder drag-and-drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayBlockId {
    FpsHeader,
    FrametimeGraph,
    Cpu,
    Gpu,
    Memory,
    UndervoltBadge,
}

/// Default block order for Classic Compact / Top Bar. GPU comes before CPU because GPU
/// telemetry is the primary concern of a GPU-tuning overlay.
pub fn default_section_order() -> Vec<OverlayBlockId> {
    vec![
        OverlayBlockId::FpsHeader,
        OverlayBlockId::FrametimeGraph,
        OverlayBlockId::Gpu,
        OverlayBlockId::Cpu,
        OverlayBlockId::Memory,
        OverlayBlockId::UndervoltBadge,
    ]
}

/// Complete versioned overlay layout document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayLayout {
    pub schema_version: u32,
    pub preset_id: String,
    pub name: String,
    pub orientation: OverlayOrientation,
    pub anchor: OverlayAnchor,
    pub margin_x: i32,
    pub margin_y: i32,
    #[serde(default)]
    pub bar_style: BarStyle,
    #[serde(default)]
    pub monitor: MonitorSelection,
    #[serde(default)]
    pub graph_hz: GraphCadenceHz,
    /// Slow text/numeric redraw cadence when the frametime graph is hidden (2..=4 Hz).
    #[serde(default = "default_text_hz")]
    pub text_hz: u32,
    /// How solid the background is (`0.2..=1.0`). Text, logo and graph never fade.
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    /// UI scale factor applied on top of system DPI (`0.75..=2.0`).
    #[serde(default = "default_scale")]
    pub scale: f32,
    /// Periodically shift rendered pixels by +/- 2 DIPs to reduce OLED static burn-in. On by
    /// default: the shift is invisible in practice and protects OLED panels.
    #[serde(default = "default_true")]
    pub oled_pixel_shift: bool,
    /// Show the active undervolt indicator (the `mV` mark with e.g. `950` / `Stock` / `Safe Mode`).
    #[serde(default = "default_true")]
    pub show_undervolt_indicator: bool,
    /// Color of the voltage and its `mV` mark. `None` is **Auto**: the app's accent. **Auto** is left
    /// out of the file, so older versions can still read a layout that never chose a color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage_color: Option<AppAccent>,
    /// Not used since v1.5.0: the overlay has one palette. Kept because layouts reject unknown
    /// fields, so older layout files and backups still load, also in older versions.
    #[serde(default)]
    pub theme: AppTheme,
    /// Display order of top-level HUD blocks (populated with canonical defaults if omitted).
    #[serde(default = "default_section_order")]
    pub section_order: Vec<OverlayBlockId>,
    pub sections: OverlaySections,
}

fn default_text_hz() -> u32 {
    2
}

/// Default background of the corner card.
const CARD_OPACITY: f32 = 0.50;
/// Default background of the top bar and **Minimal**.
const BAR_OPACITY: f32 = 0.80;

fn default_opacity() -> f32 {
    CARD_OPACITY
}

fn default_scale() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

/// Validation or migration error when loading an [`OverlayLayout`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LayoutValidationError {
    #[error(
        "unsupported overlay layout schema_version {found} (supported: {OVERLAY_LAYOUT_SCHEMA_VERSION})"
    )]
    UnsupportedSchemaVersion { found: u32 },
    #[error("invalid layout JSON: {message}")]
    Json { message: String },
    #[error("invalid layout field '{field}': {message}")]
    InvalidField {
        field: &'static str,
        message: String,
    },
}

impl OverlayLayout {
    /// Built-in **Classic Compact** vertical preset.
    pub fn classic_compact() -> Self {
        Self {
            schema_version: OVERLAY_LAYOUT_SCHEMA_VERSION,
            preset_id: PRESET_CLASSIC_COMPACT_ID.to_string(),
            name: "Classic Compact".to_string(),
            orientation: OverlayOrientation::Vertical,
            anchor: OverlayAnchor::TopLeft,
            margin_x: 6,
            margin_y: 6,
            bar_style: BarStyle::FloatingPill,
            monitor: MonitorSelection::Primary,
            graph_hz: GraphCadenceHz::Hz60,
            text_hz: 2,
            opacity: CARD_OPACITY,
            scale: 1.0,
            oled_pixel_shift: true,
            show_undervolt_indicator: true,
            voltage_color: None,
            theme: AppTheme::default(),
            section_order: default_section_order(),
            sections: OverlaySections {
                gpu: GpuSectionConfig {
                    enabled: true,
                    show_name: false,
                    show_temp: true,
                    show_usage: true,
                    show_clock: true,
                    show_power: true,
                    show_fan_rpm: false,
                    show_vram: true,
                },
                cpu: CpuSectionConfig {
                    enabled: true,
                    show_name: false,
                    show_temp: true,
                    show_usage: true,
                    show_clock: true,
                    show_power: true,
                },
                ram: true,
                graphics_api: false,
                fps: true,
                one_pct_low: true,
                frametime_ms: true,
                frametime_graph: FrametimeGraphConfig {
                    enabled: true,
                    width_dip: CARD_GRAPH_DIP.0,
                    height_dip: CARD_GRAPH_DIP.1,
                    y_axis: GraphYAxisMode::default(),
                },
                usage_bars: false,
            },
        }
    }

    /// Built-in **Top Bar** (Gamescope / SteamOS-style horizontal strip) preset.
    /// Tightly bounded height (~32 DIPs, within the 28-36 px spec).
    pub fn top_bar() -> Self {
        Self {
            schema_version: OVERLAY_LAYOUT_SCHEMA_VERSION,
            preset_id: PRESET_TOP_BAR_ID.to_string(),
            name: "Top Bar".to_string(),
            orientation: OverlayOrientation::Horizontal,
            anchor: OverlayAnchor::TopCenter,
            margin_x: 6,
            margin_y: 6,
            bar_style: BarStyle::FloatingPill,
            monitor: MonitorSelection::Primary,
            graph_hz: GraphCadenceHz::Hz60,
            text_hz: 2,
            opacity: BAR_OPACITY,
            scale: 1.0,
            oled_pixel_shift: true,
            show_undervolt_indicator: true,
            voltage_color: None,
            theme: AppTheme::default(),
            section_order: default_section_order(),
            sections: OverlaySections {
                gpu: GpuSectionConfig {
                    enabled: true,
                    show_name: false,
                    show_temp: true,
                    show_usage: true,
                    show_clock: false,
                    show_power: true,
                    show_fan_rpm: false,
                    show_vram: true,
                },
                cpu: CpuSectionConfig {
                    enabled: true,
                    show_name: false,
                    show_temp: true,
                    show_usage: true,
                    show_clock: false,
                    show_power: true,
                },
                ram: true,
                graphics_api: false,
                fps: true,
                one_pct_low: false,
                frametime_ms: true,
                frametime_graph: FrametimeGraphConfig {
                    enabled: true,
                    width_dip: 88,
                    height_dip: 18,
                    y_axis: GraphYAxisMode::default(),
                },
                usage_bars: false,
            },
        }
    }

    /// Opt-in **Minimal** preset (frame rate and frame-time graph in the top-left corner).
    pub fn minimal() -> Self {
        let mut layout = Self::top_bar();
        layout.name = "Minimal".to_string();
        layout.preset_id = PRESET_MINIMAL_ID.to_string();
        layout.anchor = OverlayAnchor::TopLeft;
        layout.margin_x = 6;
        layout.margin_y = 6;
        layout.sections.gpu.enabled = false;
        layout.sections.gpu.show_vram = false;
        layout.sections.cpu.enabled = false;
        layout.sections.ram = false;
        layout.show_undervolt_indicator = false;
        layout
    }

    /// Validate all fields and numeric bounds.
    pub fn validate(&self) -> Result<(), LayoutValidationError> {
        if self.schema_version != OVERLAY_LAYOUT_SCHEMA_VERSION {
            return Err(LayoutValidationError::UnsupportedSchemaVersion {
                found: self.schema_version,
            });
        }
        if self.preset_id.is_empty()
            || self.preset_id.len() > 48
            || !self
                .preset_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(LayoutValidationError::InvalidField {
                field: "preset_id",
                message: "must match [a-z0-9-]{1,48}".into(),
            });
        }
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return Err(LayoutValidationError::InvalidField {
                field: "name",
                message: "must be 1..=64 characters".into(),
            });
        }
        if !(2..=4).contains(&self.text_hz) {
            return Err(LayoutValidationError::InvalidField {
                field: "text_hz",
                message: format!("{} outside 2..=4 Hz", self.text_hz),
            });
        }
        if !self.opacity.is_finite() || !(0.2..=1.0).contains(&self.opacity) {
            return Err(LayoutValidationError::InvalidField {
                field: "opacity",
                message: "must be finite and within 0.2..=1.0".into(),
            });
        }
        if !self.scale.is_finite() || !(0.75..=2.0).contains(&self.scale) {
            return Err(LayoutValidationError::InvalidField {
                field: "scale",
                message: "must be finite and within 0.75..=2.0".into(),
            });
        }
        if !(-2000..=2000).contains(&self.margin_x) || !(-2000..=2000).contains(&self.margin_y) {
            return Err(LayoutValidationError::InvalidField {
                field: "margin",
                message: "margin_x and margin_y must be within -2000..=2000 DIPs".into(),
            });
        }
        let g = self.sections.frametime_graph;
        if !(60..=1200).contains(&g.width_dip) || !(14..=300).contains(&g.height_dip) {
            return Err(LayoutValidationError::InvalidField {
                field: "frametime_graph",
                message: "width_dip must be 60..=1200 and height_dip 14..=300".into(),
            });
        }
        match g.y_axis {
            GraphYAxisMode::Fixed { min_ms, max_ms } => {
                if !min_ms.is_finite()
                    || !max_ms.is_finite()
                    || min_ms < 0.0
                    || max_ms <= min_ms
                    || max_ms > 500.0
                {
                    return Err(LayoutValidationError::InvalidField {
                        field: "frametime_graph.y_axis",
                        message: "fixed Y-axis requires 0 <= min_ms < max_ms <= 500".into(),
                    });
                }
            }
            GraphYAxisMode::Auto {
                headroom_factor,
                min_ceiling_ms,
            } => {
                if !headroom_factor.is_finite()
                    || !(1.0..=3.0).contains(&headroom_factor)
                    || !min_ceiling_ms.is_finite()
                    || !(4.0..=250.0).contains(&min_ceiling_ms)
                {
                    return Err(LayoutValidationError::InvalidField {
                        field: "frametime_graph.y_axis",
                        message:
                            "auto headroom_factor must be 1.0..=3.0 and min_ceiling_ms 4..=250"
                                .into(),
                    });
                }
            }
        }
        if self.section_order.len() > 6 {
            return Err(LayoutValidationError::InvalidField {
                field: "section_order",
                message: "cannot contain more than 6 blocks".into(),
            });
        }
        for (i, block) in self.section_order.iter().enumerate() {
            if self.section_order[i + 1..].contains(block) {
                return Err(LayoutValidationError::InvalidField {
                    field: "section_order",
                    message: "contains duplicate block entries".into(),
                });
            }
        }
        Ok(())
    }

    /// The layout to draw while the app uses `accent`, with **Auto** replaced by that color. Never
    /// save it: the saved layout keeps **Auto**.
    pub fn with_accent(&self, accent: AppAccent) -> Self {
        Self {
            voltage_color: self.voltage_color.or(Some(accent)),
            ..self.clone()
        }
    }

    /// Turn the layout into a corner card or a top bar. The graph takes the size that suits the
    /// new shape, and so does an **Opacity** the user never changed.
    pub fn set_shape(&mut self, orientation: OverlayOrientation) {
        if self.orientation == orientation {
            return;
        }
        let default_opacity = |o| match o {
            OverlayOrientation::Vertical => CARD_OPACITY,
            OverlayOrientation::Horizontal => BAR_OPACITY,
        };
        if (self.opacity - default_opacity(self.orientation)).abs() < 1e-4 {
            self.opacity = default_opacity(orientation);
        }
        let graph = &mut self.sections.frametime_graph;
        match orientation {
            OverlayOrientation::Horizontal => {
                graph.width_dip = graph.width_dip.min(120);
                graph.height_dip = 18;
            }
            OverlayOrientation::Vertical => {
                graph.width_dip = graph.width_dip.max(CARD_GRAPH_DIP.0);
                graph.height_dip = CARD_GRAPH_DIP.1;
                if !self.sections.fps && !self.sections.frametime_ms {
                    self.sections.one_pct_low = false;
                }
            }
        }
        self.orientation = orientation;
    }

    /// Returns a complete, deduplicated block order: all entries in `self.section_order`
    /// followed by any omitted canonical blocks so no enabled section is ever silently dropped.
    pub fn effective_section_order(&self) -> Vec<OverlayBlockId> {
        let mut order = Vec::with_capacity(6);
        for &b in &self.section_order {
            if !order.contains(&b) {
                order.push(b);
            }
        }
        for b in default_section_order() {
            if !order.contains(&b) {
                order.push(b);
            }
        }
        order
    }

    /// Parse, migrate if needed, and validate a JSON overlay layout document.
    pub fn from_json_str(raw: &str) -> Result<Self, LayoutValidationError> {
        let value: Value = serde_json::from_str(raw).map_err(|e| LayoutValidationError::Json {
            message: e.to_string(),
        })?;
        Self::from_json_value(value)
    }

    /// [`Self::from_json_str`] for a document that is part of a larger one.
    fn from_json_value(mut value: Value) -> Result<Self, LayoutValidationError> {
        migrate_layout_json(&mut value)?;
        let layout: Self =
            serde_json::from_value(value).map_err(|e| LayoutValidationError::Json {
                message: e.to_string(),
            })?;
        layout.validate()?;
        Ok(layout)
    }

    /// Serialize this layout to pretty UTF-8 JSON.
    pub fn to_json_pretty(&self) -> Result<String, LayoutValidationError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| LayoutValidationError::Json {
            message: e.to_string(),
        })
    }

    /// Effective presentation rate when the overlay is visible:
    /// `graph_hz` while the frametime graph is visible, dropping to `text_hz` (2-4 Hz) when hidden.
    pub fn effective_visible_hz(&self) -> u32 {
        if self.sections.frametime_graph.enabled {
            self.graph_hz.as_hz()
        } else {
            self.text_hz.clamp(2, 4)
        }
    }
}

/// Migrate older overlay layout JSON versions forward to [`OVERLAY_LAYOUT_SCHEMA_VERSION`].
fn migrate_layout_json(value: &mut Value) -> Result<(), LayoutValidationError> {
    let Some(obj) = value.as_object_mut() else {
        return Err(LayoutValidationError::Json {
            message: "layout document must be a JSON object".into(),
        });
    };

    // Pre-1.1 presets may request capture exclusion. Never apply or re-save it.
    obj.remove("exclude_capture");
    let version = match obj.get("schema_version") {
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| LayoutValidationError::InvalidField {
                field: "schema_version",
                message: "must be an unsigned integer".into(),
            })?,
        None => {
            // Pre-v1 (unversioned draft): migrate to schema_version 1 with safe defaults.
            0
        }
    };

    match version {
        0 | 1 => {
            if version == 0 {
                obj.entry("show_undervolt_indicator")
                    .or_insert_with(|| Value::Bool(true));
                obj.entry("bar_style")
                    .or_insert_with(|| Value::String("floating_pill".into()));
            }
            migrate_look_to_v2(obj);
            obj.insert(
                "schema_version".into(),
                Value::from(OVERLAY_LAYOUT_SCHEMA_VERSION),
            );
            Ok(())
        }
        OVERLAY_LAYOUT_SCHEMA_VERSION => Ok(()),
        other => Err(LayoutValidationError::UnsupportedSchemaVersion { found: other }),
    }
}

/// Version 1 to 2. Before v1.4.0, **Opacity** faded everything on top of a background that was
/// 88 % solid. A value the user never changed becomes the new default; a changed one keeps the
/// background as solid as it was, and the slider shows that. Position, size, readings and order
/// stay. The corner card's graph gets its new size.
fn migrate_look_to_v2(obj: &mut serde_json::Map<String, Value>) {
    const OLD_BACKGROUND: f64 = 0.88;
    const OLD_DEFAULTS: (f64, f64) = (0.88, 0.90);
    let is = |a: f64, b: f64| (a - b).abs() < 1e-4;

    let card = obj.get("orientation").and_then(Value::as_str) == Some("vertical");
    let new_default = if card { CARD_OPACITY } else { BAR_OPACITY };
    let old = obj.get("opacity").and_then(Value::as_f64);
    let opacity = match old {
        None => Some(f64::from(new_default)),
        // 88 % was never a position of the slider, so no one chose it. 90 % was the top bar's
        // default, but on a corner card it is a choice.
        Some(v) if is(v, OLD_DEFAULTS.0) || (!card && is(v, OLD_DEFAULTS.1)) => {
            Some(f64::from(new_default))
        }
        Some(v) if (0.2..=1.0).contains(&v) => {
            Some(((v * OLD_BACKGROUND * 100.0).round() / 100.0).max(0.25))
        }
        // Out of range: validation reports it.
        Some(_) => None,
    };
    if let Some(opacity) = opacity {
        obj.insert("opacity".into(), Value::from(opacity));
    }

    if card
        && let Some(graph) = obj
            .get_mut("sections")
            .and_then(|s| s.get_mut("frametime_graph"))
            .and_then(Value::as_object_mut)
        && graph.get("width_dip").and_then(Value::as_u64) == Some(234)
        && graph.get("height_dip").and_then(Value::as_u64) == Some(34)
    {
        graph.insert("width_dip".into(), Value::from(CARD_GRAPH_DIP.0));
        graph.insert("height_dip".into(), Value::from(CARD_GRAPH_DIP.1));
    }
}

/// Reads a list of layouts inside another document (a settings backup), migrating each one.
pub fn deserialize_layouts<'de, D>(deserializer: D) -> Result<Vec<OverlayLayout>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<Value>::deserialize(deserializer)?
        .into_iter()
        .map(|value| OverlayLayout::from_json_value(value).map_err(serde::de::Error::custom))
        .collect()
}

/// Return all built-in overlay presets in cycle order.
pub fn built_in_overlay_presets() -> Vec<OverlayLayout> {
    vec![OverlayLayout::classic_compact(), OverlayLayout::top_bar()]
}

/// Return the shipped default for a built-in or opt-in preset (`classic-compact`, `top-bar`,
/// or `minimal`), used to detect edits and reset back to defaults.
pub fn shipped_overlay_preset(id: &str) -> Option<OverlayLayout> {
    match id {
        PRESET_CLASSIC_COMPACT_ID => Some(OverlayLayout::classic_compact()),
        PRESET_TOP_BAR_ID => Some(OverlayLayout::top_bar()),
        PRESET_MINIMAL_ID => Some(OverlayLayout::minimal()),
        _ => None,
    }
}

/// Look up a built-in overlay preset by ID (case-insensitive, accepts `"classic"`, `"vertical"`,
/// `"classic-compact"`, `"top-bar"`, `"topbar"`, `"horizontal"`).
pub fn find_built_in_overlay_preset(id: &str) -> Option<OverlayLayout> {
    match id.trim().to_ascii_lowercase().as_str() {
        PRESET_CLASSIC_COMPACT_ID | "classic" | "vertical" => {
            Some(OverlayLayout::classic_compact())
        }
        PRESET_TOP_BAR_ID | "topbar" | "horizontal" => Some(OverlayLayout::top_bar()),
        _ => None,
    }
}

/// Return the next built-in preset when cycling via hotkey / Stream Deck.
pub fn next_built_in_overlay_preset(current_preset_id: &str) -> OverlayLayout {
    if current_preset_id == PRESET_CLASSIC_COMPACT_ID {
        OverlayLayout::top_bar()
    } else {
        OverlayLayout::classic_compact()
    }
}

// ---------------------------------------------------------------------------
// Composed: Flip Fallback UX Data Path
// ---------------------------------------------------------------------------

/// Concrete remediation suggestion surfaced in CLI output and the M4 Overlay Builder UI when
/// DWM composition fallback (`Composed: Flip`, etc.) is detected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum MpoFallbackSuggestion {
    SwitchToDockMode,
    LowerGraphCadence { suggested_hz: GraphCadenceHz },
    HideFrametimeGraph,
}

impl fmt::Display for MpoFallbackSuggestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SwitchToDockMode => f.write_str("Enable second-monitor Dock Mode"),
            Self::LowerGraphCadence { suggested_hz } => {
                write!(f, "Lower frametime graph cadence to {suggested_hz}")
            }
            Self::HideFrametimeGraph => f.write_str("Hide frametime graph (drops HUD to 2-4 Hz)"),
        }
    }
}

/// Where the tracked game's window sits, which decides whether a composed present mode can be
/// blamed on the overlay at all.
///
/// DWM always composes windowed swapchains and games covered by a focused window, with or without
/// an overlay; only a fullscreen/borderless game in front is eligible for Independent Flip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameWindowState {
    /// Not determined (no game, or the window could not be inspected).
    #[default]
    Unknown,
    /// No visible window of the game covers a whole monitor.
    Windowed,
    /// Fullscreen/borderless, but another window is in front of it on its monitor.
    Background,
    /// Fullscreen/borderless and in front: eligible for Independent Flip.
    FullscreenInFront,
}

impl GameWindowState {
    /// Classify from the foreground window (`(pid, monitor)`) and the monitors the game's visible
    /// windows fully cover. A fullscreen game counts as in front when it owns the foreground
    /// window, or when the focused window is on a different monitor.
    pub fn classify(
        game_pid: u32,
        foreground: Option<(u32, isize)>,
        game_fullscreen_monitors: &[isize],
    ) -> Self {
        if game_fullscreen_monitors.is_empty() {
            return Self::Windowed;
        }
        match foreground {
            Some((pid, _)) if pid == game_pid => Self::FullscreenInFront,
            Some((_, fg_monitor)) if game_fullscreen_monitors.iter().any(|m| *m != fg_monitor) => {
                Self::FullscreenInFront
            }
            _ => Self::Background,
        }
    }
}

/// Present-mode telemetry and MPO fallback advice owned by the hub (CLI in M3, Desktop backend in M4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayPresentModeStatus {
    pub game_exe: Option<String>,
    pub game_pid: Option<u32>,
    pub present_mode: PresentMode,
    #[serde(default)]
    pub game_window: GameWindowState,
    /// See [`crate::GameInfo::virtual_display`].
    #[serde(default)]
    pub virtual_display: bool,
    /// See [`crate::TelemetrySnapshot::frames_unavailable`].
    #[serde(default)]
    pub frames_unavailable: bool,
    pub overlay_visible: bool,
    pub mpo_active: bool,
    pub fallback_detected: bool,
    pub warning: Option<String>,
    pub suggestions: Vec<MpoFallbackSuggestion>,
}

impl Default for OverlayPresentModeStatus {
    fn default() -> Self {
        Self {
            game_exe: None,
            game_pid: None,
            present_mode: PresentMode::Unknown,
            game_window: GameWindowState::Unknown,
            virtual_display: false,
            frames_unavailable: false,
            overlay_visible: false,
            mpo_active: false,
            fallback_detected: false,
            warning: None,
            suggestions: Vec::new(),
        }
    }
}

/// Stateful debounced tracker producing [`OverlayPresentModeStatus`] from live snapshots.
///
/// Requires `debounce_samples` consecutive composed snapshots (default `2`) while the overlay is
/// visible over a fullscreen game that is in front before raising `fallback_detected = true`.
/// Windowed or backgrounded games are composed by DWM regardless of the overlay, so they never
/// raise the warning (that would blame the overlay for something it does not cause).
#[derive(Clone, Debug)]
pub struct PresentModeMonitor {
    debounce_samples: u32,
    consecutive_composed: u32,
    last_pid: Option<u32>,
    current: OverlayPresentModeStatus,
}

impl Default for PresentModeMonitor {
    fn default() -> Self {
        Self::new(2)
    }
}

impl PresentModeMonitor {
    pub fn new(debounce_samples: u32) -> Self {
        Self {
            debounce_samples: debounce_samples.max(1),
            consecutive_composed: 0,
            last_pid: None,
            current: OverlayPresentModeStatus::default(),
        }
    }

    pub fn current(&self) -> &OverlayPresentModeStatus {
        &self.current
    }

    /// Observe the latest snapshot, current overlay visibility, the game's window state, and the
    /// active layout. Returns `true` if the reported present mode, window state, frame
    /// availability, or fallback state changed.
    pub fn observe(
        &mut self,
        snapshot: &TelemetrySnapshot,
        overlay_visible: bool,
        game_window: GameWindowState,
        layout: &OverlayLayout,
    ) -> bool {
        let prev_mode = self.current.present_mode;
        let prev_fallback = self.current.fallback_detected;
        let prev_pid = self.current.game_pid;
        let prev_window = self.current.game_window;
        let prev_virtual = (
            self.current.virtual_display,
            self.current.frames_unavailable,
        );
        let virtual_display = snapshot.game.as_ref().is_some_and(|g| g.virtual_display);
        let frames_unavailable = snapshot.frames_unavailable();

        let (game_pid, game_exe, present_mode, game_window) = match &snapshot.game {
            Some(g) => (
                Some(g.pid),
                Some(g.exe_name.clone()),
                g.present_mode,
                game_window,
            ),
            None => (None, None, PresentMode::Unknown, GameWindowState::Unknown),
        };

        if game_pid != self.last_pid {
            self.consecutive_composed = 0;
            self.last_pid = game_pid;
        }

        let mpo_active = present_mode.is_independent_flip();
        let is_composed = overlay_visible
            && game_pid.is_some()
            && game_window == GameWindowState::FullscreenInFront
            && !matches!(present_mode, PresentMode::Unknown)
            && !mpo_active;

        if is_composed {
            self.consecutive_composed = self.consecutive_composed.saturating_add(1);
        } else {
            self.consecutive_composed = 0;
        }

        let fallback_detected = self.consecutive_composed >= self.debounce_samples;
        let (warning, suggestions) = if fallback_detected {
            let mut suggestions = Vec::new();
            if !matches!(layout.monitor, MonitorSelection::Dock { .. }) {
                suggestions.push(MpoFallbackSuggestion::SwitchToDockMode);
            }
            if layout.sections.frametime_graph.enabled {
                if let Some(lower) = layout.graph_hz.lower_step() {
                    suggestions.push(MpoFallbackSuggestion::LowerGraphCadence {
                        suggested_hz: lower,
                    });
                }
                suggestions.push(MpoFallbackSuggestion::HideFrametimeGraph);
            }
            let target = game_exe.as_deref().unwrap_or("active game");
            let warning = format!(
                "{present_mode} detected for {target} while overlay is visible — Windows DWM is composing the game instead of hardware MPO. Try second-monitor Dock Mode or a lower graph cadence."
            );
            (Some(warning), suggestions)
        } else {
            (None, Vec::new())
        };

        self.current = OverlayPresentModeStatus {
            game_exe,
            game_pid,
            present_mode,
            game_window,
            virtual_display,
            frames_unavailable,
            overlay_visible,
            mpo_active,
            fallback_detected,
            warning,
            suggestions,
        };

        self.current.present_mode != prev_mode
            || self.current.fallback_detected != prev_fallback
            || self.current.game_pid != prev_pid
            || self.current.game_window != prev_window
            || (
                self.current.virtual_display,
                self.current.frames_unavailable,
            ) != prev_virtual
    }
}

// ---------------------------------------------------------------------------
// Global Hotkey Specification (Win32 RegisterHotKey only, no low-level hooks)
// ---------------------------------------------------------------------------

/// Modifier bitmask for Win32 `RegisterHotKey` (`MOD_CONTROL`, `MOD_SHIFT`, `MOD_ALT`, `MOD_WIN`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl HotkeyModifiers {
    pub fn any(self) -> bool {
        self.ctrl || self.shift || self.alt || self.win
    }
}

/// Parsed global hotkey ready for Win32 `RegisterHotKey`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub modifiers: HotkeyModifiers,
    /// Win32 Virtual-Key code (`VK_*`, e.g. `0x4F` for `'O'`, `0x7B` for `F12`).
    pub vk: u32,
    /// Canonical human-readable string (e.g. `"Ctrl+Shift+O"`).
    pub display: String,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyParseError {
    #[error("hotkey string is empty")]
    Empty,
    #[error("hotkey '{0}' must specify a non-modifier key")]
    MissingKey(String),
    #[error("hotkey '{0}' specifies more than one primary key")]
    MultipleKeys(String),
    #[error("unknown key or modifier '{token}' in hotkey '{raw}'")]
    UnknownToken { raw: String, token: String },
    #[error(
        "hotkey '{0}' needs at least one modifier (Ctrl/Shift/Alt/Win) unless using a function key F1-F24"
    )]
    ModifierRequired(String),
}

impl HotkeySpec {
    /// F12 and Shift+F12, which Windows keeps for debuggers: `RegisterHotKey` refuses both.
    pub fn reserved_by_windows(&self) -> bool {
        self.vk == 0x7B && !self.modifiers.ctrl && !self.modifiers.alt && !self.modifiers.win
    }

    /// F1 through F11 without a modifier. Games use these keys, and `RegisterHotKey` keeps them.
    pub fn takes_key_from_games(&self) -> bool {
        (0x70..0x7B).contains(&self.vk) && !self.modifiers.any()
    }

    /// Parse an optional hotkey string (`"none"` / `"off"` / `""` => `Ok(None)`).
    pub fn parse_optional(raw: &str) -> Result<Option<Self>, HotkeyParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("off")
        {
            return Ok(None);
        }
        Self::parse(trimmed).map(Some)
    }

    /// Parse a combo such as `"Ctrl+Shift+O"`, `"Alt+F12"`, or `"F10"`.
    pub fn parse(raw: &str) -> Result<Self, HotkeyParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(HotkeyParseError::Empty);
        }

        let mut mods = HotkeyModifiers::default();
        let mut key: Option<(u32, String, bool)> = None; // (vk, canonical_label, is_fn_key)

        for part in trimmed.split('+') {
            let tok = part.trim();
            if tok.is_empty() {
                return Err(HotkeyParseError::UnknownToken {
                    raw: raw.to_string(),
                    token: tok.to_string(),
                });
            }
            let lower = tok.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => mods.ctrl = true,
                "shift" => mods.shift = true,
                "alt" => mods.alt = true,
                "win" | "super" | "meta" => mods.win = true,
                _ => {
                    if key.is_some() {
                        return Err(HotkeyParseError::MultipleKeys(raw.to_string()));
                    }
                    let parsed =
                        parse_vk_token(&lower).ok_or_else(|| HotkeyParseError::UnknownToken {
                            raw: raw.to_string(),
                            token: tok.to_string(),
                        })?;
                    key = Some(parsed);
                }
            }
        }

        let Some((vk, key_label, is_fn_key)) = key else {
            return Err(HotkeyParseError::MissingKey(raw.to_string()));
        };
        if !mods.any() && !is_fn_key {
            return Err(HotkeyParseError::ModifierRequired(raw.to_string()));
        }

        let mut parts = Vec::new();
        if mods.ctrl {
            parts.push("Ctrl".to_string());
        }
        if mods.shift {
            parts.push("Shift".to_string());
        }
        if mods.alt {
            parts.push("Alt".to_string());
        }
        if mods.win {
            parts.push("Win".to_string());
        }
        parts.push(key_label);

        Ok(Self {
            modifiers: mods,
            vk,
            display: parts.join("+"),
        })
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display)
    }
}

fn parse_vk_token(lower: &str) -> Option<(u32, String, bool)> {
    // Single ASCII letter A-Z -> 0x41..=0x5A
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            let upper = b.to_ascii_uppercase();
            return Some((upper as u32, (upper as char).to_string(), false));
        }
        if b.is_ascii_digit() {
            return Some((b as u32, (b as char).to_string(), false));
        }
    }

    // Function keys F1..=F24 -> 0x70..=0x87
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(num) = rest.parse::<u32>()
        && (1..=24).contains(&num)
    {
        return Some((0x70 + (num - 1), format!("F{num}"), true));
    }

    // Common named keys
    match lower {
        "insert" | "ins" => Some((0x2D, "Insert".into(), false)),
        "delete" | "del" => Some((0x2E, "Delete".into(), false)),
        "home" => Some((0x24, "Home".into(), false)),
        "end" => Some((0x23, "End".into(), false)),
        "pageup" | "pgup" => Some((0x21, "PageUp".into(), false)),
        "pagedown" | "pgdn" => Some((0x22, "PageDown".into(), false)),
        "space" => Some((0x20, "Space".into(), false)),
        "tab" => Some((0x09, "Tab".into(), false)),
        "tilde" | "grave" | "`" => Some((0xC0, "`".into(), false)),
        "numpad0" => Some((0x60, "Numpad0".into(), false)),
        "numpad1" => Some((0x61, "Numpad1".into(), false)),
        "numpad2" => Some((0x62, "Numpad2".into(), false)),
        "numpad3" => Some((0x63, "Numpad3".into(), false)),
        "numpad4" => Some((0x64, "Numpad4".into(), false)),
        "numpad5" => Some((0x65, "Numpad5".into(), false)),
        "numpad6" => Some((0x66, "Numpad6".into(), false)),
        "numpad7" => Some((0x67, "Numpad7".into(), false)),
        "numpad8" => Some((0x68, "Numpad8".into(), false)),
        "numpad9" => Some((0x69, "Numpad9".into(), false)),
        _ => None,
    }
}

/// Global hotkey bindings owned by the hub.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub toggle_overlay: Option<String>,
    pub cycle_overlay_preset: Option<String>,
    pub toggle_benchmark_capture: Option<String>,
    /// Apply the favorite tuning profile in slot 1/2/3 (unbound by default).
    #[serde(default)]
    pub apply_favorite_1: Option<String>,
    #[serde(default)]
    pub apply_favorite_2: Option<String>,
    #[serde(default)]
    pub apply_favorite_3: Option<String>,
    /// Emergency reset: put the GPU at Stock and pause the everyday profile (unbound by
    /// default).
    #[serde(default)]
    pub reset_to_stock: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mocks::MockTelemetry;
    use crate::protocol::{read_frame, write_frame};
    use crate::telemetry::FrameSample;
    use crate::traits::TelemetrySource;
    use std::io::Cursor;

    #[test]
    fn legacy_capture_exclusion_is_discarded() {
        let layout = OverlayLayout::classic_compact();
        let mut old = serde_json::to_value(&layout).unwrap();
        old["exclude_capture"] = true.into();
        let loaded = OverlayLayout::from_json_str(&old.to_string()).unwrap();
        assert_eq!(loaded, layout);
        assert!(!loaded.to_json_pretty().unwrap().contains("exclude_capture"));
    }

    #[test]
    fn overlay_commands_and_events_round_trip_over_framed_pipe() {
        let cmds = vec![
            OverlayCommand::Hello {
                protocol_version: OVERLAY_PROTOCOL_VERSION,
            },
            OverlayCommand::Layout {
                layout: Box::new(OverlayLayout::classic_compact()),
            },
            OverlayCommand::Layout {
                layout: Box::new(OverlayLayout::top_bar()),
            },
            OverlayCommand::FrameBatch {
                batch: FrameBatch {
                    pid: 7,
                    samples: vec![FrameSample {
                        t_ms: 1_000.25,
                        frametime_ms: 8.25,
                    }],
                },
                history: true,
            },
            OverlayCommand::Visibility { visible: false },
            OverlayCommand::Stacking {
                game_window: Some(0x5_0A2C),
            },
            OverlayCommand::Stacking { game_window: None },
            OverlayCommand::Shutdown,
        ];

        let mut buf = Vec::new();
        for cmd in &cmds {
            write_frame(&mut buf, cmd).unwrap();
        }
        let mut cursor = Cursor::new(buf);
        for expected in &cmds {
            let decoded: OverlayCommand = read_frame(&mut cursor).unwrap();
            assert_eq!(&decoded, expected);
        }

        let ev = OverlayEvent::Ready {
            width: 312,
            height: 184,
            dpi: 144,
            monitor_index: 0,
        };
        let mut ev_buf = Vec::new();
        write_frame(&mut ev_buf, &ev).unwrap();
        let decoded_ev: OverlayEvent = read_frame(&mut Cursor::new(ev_buf)).unwrap();
        assert_eq!(decoded_ev, ev);
    }

    #[test]
    fn built_in_presets_are_valid_and_cycle() {
        let classic = OverlayLayout::classic_compact();
        let top_bar = OverlayLayout::top_bar();
        classic.validate().unwrap();
        top_bar.validate().unwrap();

        assert_eq!(classic.orientation, OverlayOrientation::Vertical);
        assert_eq!(top_bar.orientation, OverlayOrientation::Horizontal);
        assert_eq!(classic.effective_visible_hz(), 60);

        let mut no_graph = classic;
        no_graph.sections.frametime_graph.enabled = false;
        assert_eq!(no_graph.effective_visible_hz(), 2);

        let round_trip = OverlayLayout::from_json_str(&top_bar.to_json_pretty().unwrap()).unwrap();
        assert_eq!(round_trip, top_bar);

        assert_eq!(
            next_built_in_overlay_preset(PRESET_CLASSIC_COMPACT_ID).preset_id,
            PRESET_TOP_BAR_ID
        );
        assert_eq!(
            next_built_in_overlay_preset(PRESET_TOP_BAR_ID).preset_id,
            PRESET_CLASSIC_COMPACT_ID
        );
    }

    #[test]
    fn layout_migration_upgrades_unversioned_draft_and_rejects_future_version() {
        let mut val = serde_json::to_value(OverlayLayout::classic_compact()).unwrap();
        {
            let obj = val.as_object_mut().unwrap();
            obj.remove("schema_version");
            obj.remove("show_undervolt_indicator");
            obj.remove("bar_style");
        }

        let migrated = OverlayLayout::from_json_str(&val.to_string()).unwrap();
        assert_eq!(migrated.schema_version, OVERLAY_LAYOUT_SCHEMA_VERSION);
        assert!(migrated.show_undervolt_indicator);

        val.as_object_mut()
            .unwrap()
            .insert("schema_version".into(), Value::from(99u32));
        let err = OverlayLayout::from_json_str(&val.to_string()).unwrap_err();
        assert_eq!(
            err,
            LayoutValidationError::UnsupportedSchemaVersion { found: 99 }
        );
    }

    /// `layout` as a version before v1.4.0 stored it.
    fn as_v1(layout: &OverlayLayout, opacity: f32) -> Value {
        let mut old = serde_json::to_value(layout).unwrap();
        old["schema_version"] = 1.into();
        old["opacity"] = serde_json::from_str(&opacity.to_string()).unwrap();
        old["sections"]
            .as_object_mut()
            .unwrap()
            .remove("usage_bars");
        if layout.orientation == OverlayOrientation::Vertical {
            old["sections"]["frametime_graph"]["width_dip"] = 234.into();
            old["sections"]["frametime_graph"]["height_dip"] = 34.into();
        }
        old
    }

    #[test]
    fn untouched_saved_presets_become_the_new_presets() {
        for (preset, opacity) in [
            (OverlayLayout::classic_compact(), 0.88),
            (OverlayLayout::top_bar(), 0.90),
            (OverlayLayout::minimal(), 0.90),
        ] {
            let old = as_v1(&preset, opacity);
            let loaded = OverlayLayout::from_json_str(&old.to_string()).unwrap();
            assert_eq!(loaded, preset);
        }
    }

    #[test]
    fn an_edited_layout_keeps_the_users_choices() {
        let mut edited = OverlayLayout::classic_compact();
        edited.preset_id = "mine".into();
        edited.anchor = OverlayAnchor::BottomRight;
        edited.margin_x = 40;
        edited.scale = 1.25;
        edited.sections.gpu.show_fan_rpm = true;
        edited.sections.ram = false;
        edited.section_order = vec![OverlayBlockId::Memory, OverlayBlockId::Gpu];

        // Opacity never moved: the new light background.
        let loaded = OverlayLayout::from_json_str(&as_v1(&edited, 0.88).to_string()).unwrap();
        assert_eq!(loaded, edited);

        // Opacity moved: as solid as it was, which is 88 % of the old value.
        for (old, new) in [(1.0, 0.88), (0.90, 0.79), (0.60, 0.53), (0.25, 0.25)] {
            let loaded = OverlayLayout::from_json_str(&as_v1(&edited, old).to_string()).unwrap();
            assert_eq!(loaded.opacity, new, "old value {old}");
            edited.opacity = new;
            assert_eq!(loaded, edited);
        }

        // Loading what was saved after that changes nothing more.
        let again = OverlayLayout::from_json_str(&edited.to_json_pretty().unwrap()).unwrap();
        assert_eq!(again, edited);
        // A value out of range is still refused.
        assert!(OverlayLayout::from_json_str(&as_v1(&edited, 1.5).to_string()).is_err());
    }

    #[test]
    fn switching_the_shape_keeps_a_chosen_opacity() {
        let mut layout = OverlayLayout::classic_compact();
        layout.set_shape(OverlayOrientation::Horizontal);
        assert_eq!(layout.opacity, BAR_OPACITY);
        assert_eq!(layout.sections.frametime_graph.height_dip, 18);
        layout.set_shape(OverlayOrientation::Vertical);
        assert_eq!(layout, OverlayLayout::classic_compact());

        layout.opacity = 0.6;
        layout.set_shape(OverlayOrientation::Horizontal);
        assert_eq!(layout.opacity, 0.6);
        layout.validate().unwrap();
    }

    #[test]
    fn the_voltage_color_follows_the_accent_until_one_is_chosen() {
        let auto = OverlayLayout::classic_compact();
        assert_eq!(auto.voltage_color, None);
        // Older versions reject unknown fields.
        let json = auto.to_json_pretty().unwrap();
        assert!(!json.contains("voltage_color"));
        assert_eq!(OverlayLayout::from_json_str(&json).unwrap(), auto);

        let mut chosen = auto.clone();
        chosen.voltage_color = Some(AppAccent::Glacier);
        let json = chosen.to_json_pretty().unwrap();
        assert_eq!(OverlayLayout::from_json_str(&json).unwrap(), chosen);

        for accent in AppAccent::ALL {
            assert_eq!(auto.with_accent(accent).voltage_color, Some(accent));
            assert_eq!(chosen.with_accent(accent), chosen);
        }
    }

    #[test]
    fn layout_rejects_out_of_bounds_fields() {
        let mut bad = OverlayLayout::classic_compact();
        bad.opacity = 1.5;
        assert!(bad.validate().is_err());

        let mut bad_hz = OverlayLayout::classic_compact();
        bad_hz.text_hz = 10;
        assert!(bad_hz.validate().is_err());

        let mut bad_axis = OverlayLayout::classic_compact();
        bad_axis.sections.frametime_graph.y_axis = GraphYAxisMode::Fixed {
            min_ms: 20.0,
            max_ms: 10.0,
        };
        assert!(bad_axis.validate().is_err());

        let mut dup_order = OverlayLayout::classic_compact();
        dup_order.section_order = vec![OverlayBlockId::Cpu, OverlayBlockId::Cpu];
        assert!(dup_order.validate().is_err());

        // Partial order fills remaining canonical blocks via `effective_section_order`.
        let mut partial = OverlayLayout::classic_compact();
        partial.section_order = vec![OverlayBlockId::Gpu, OverlayBlockId::Cpu];
        assert!(partial.validate().is_ok());
        let eff = partial.effective_section_order();
        assert_eq!(eff[0], OverlayBlockId::Gpu);
        assert_eq!(eff[1], OverlayBlockId::Cpu);
        assert_eq!(eff.len(), 6);

        // Canonical default lists GPU before CPU.
        let def = default_section_order();
        let gpu_idx = def.iter().position(|b| *b == OverlayBlockId::Gpu);
        let cpu_idx = def.iter().position(|b| *b == OverlayBlockId::Cpu);
        assert!(gpu_idx < cpu_idx);

        // Top Bar shows VRAM and system RAM by default.
        let top = OverlayLayout::top_bar();
        assert!(top.sections.ram && top.sections.gpu.show_vram);
    }

    #[test]
    fn present_mode_monitor_debounces_composed_flip_and_emits_suggestions() {
        let mut monitor = PresentModeMonitor::new(2);
        let mut mock = MockTelemetry::default();
        let layout = OverlayLayout::classic_compact();
        let fs = GameWindowState::FullscreenInFront;

        // Independent Flip => MPO active, no warning.
        let snap_mpo = mock.poll_snapshot();
        assert!(monitor.observe(&snap_mpo, true, fs, &layout));
        assert!(monitor.current().mpo_active);
        assert!(!monitor.current().fallback_detected);
        assert!(monitor.current().warning.is_none());

        // Single Composed: Flip sample => debounced (no warning yet).
        mock.snapshot.game.as_mut().unwrap().present_mode = PresentMode::ComposedFlip;
        let snap_comp = mock.poll_snapshot();
        assert!(monitor.observe(&snap_comp, true, fs, &layout));
        assert!(!monitor.current().fallback_detected);

        // Second consecutive Composed: Flip => warning + Dock/Cadence/HideGraph suggestions.
        assert!(monitor.observe(&snap_comp, true, fs, &layout));
        assert!(monitor.current().fallback_detected);
        assert!(
            monitor
                .current()
                .warning
                .as_deref()
                .unwrap()
                .contains("Composed: Flip")
        );
        assert!(
            monitor
                .current()
                .suggestions
                .contains(&MpoFallbackSuggestion::SwitchToDockMode)
        );
        assert!(monitor.current().suggestions.contains(
            &MpoFallbackSuggestion::LowerGraphCadence {
                suggested_hz: GraphCadenceHz::Hz15
            }
        ));

        // When overlay is hidden, fallback warning clears.
        monitor.observe(&snap_comp, false, fs, &layout);
        assert!(!monitor.current().fallback_detected);
    }

    #[test]
    fn game_window_state_classification() {
        use GameWindowState::*;
        // No monitor-covering window => windowed, whatever has focus.
        assert_eq!(GameWindowState::classify(7, Some((7, 1)), &[]), Windowed);
        // Fullscreen and focused.
        assert_eq!(
            GameWindowState::classify(7, Some((7, 1)), &[1]),
            FullscreenInFront
        );
        // Fullscreen on monitor 1, user focused a window on monitor 2.
        assert_eq!(
            GameWindowState::classify(7, Some((9, 2)), &[1]),
            FullscreenInFront
        );
        // Fullscreen on monitor 1, another window focused on the same monitor.
        assert_eq!(GameWindowState::classify(7, Some((9, 1)), &[1]), Background);
        assert_eq!(GameWindowState::classify(7, None, &[1]), Background);
    }

    #[test]
    fn composed_windowed_or_background_game_is_not_blamed_on_overlay() {
        let layout = OverlayLayout::classic_compact();
        let mut mock = MockTelemetry::default();
        mock.snapshot.game.as_mut().unwrap().present_mode = PresentMode::ComposedFlip;
        let snap = mock.poll_snapshot();

        for state in [
            GameWindowState::Windowed,
            GameWindowState::Background,
            GameWindowState::Unknown,
        ] {
            let mut monitor = PresentModeMonitor::new(1);
            for _ in 0..3 {
                monitor.observe(&snap, true, state, &layout);
            }
            assert!(!monitor.current().fallback_detected, "{state:?}");
            assert!(monitor.current().warning.is_none());
            assert_eq!(monitor.current().game_window, state);
        }

        // The window state changing (e.g. windowed -> borderless) is reported as a change.
        let mut monitor = PresentModeMonitor::new(1);
        monitor.observe(&snap, true, GameWindowState::Windowed, &layout);
        assert!(monitor.observe(&snap, true, GameWindowState::FullscreenInFront, &layout));
        assert!(monitor.current().fallback_detected);

        // So is a game on a virtual display, and whether its frames can be measured there.
        let mut on_virtual = snap.clone();
        on_virtual.game.as_mut().unwrap().virtual_display = true;
        assert!(monitor.observe(
            &on_virtual,
            true,
            GameWindowState::FullscreenInFront,
            &layout
        ));
        assert!(monitor.current().virtual_display && !monitor.current().frames_unavailable);
        on_virtual.frames = None;
        assert!(monitor.observe(
            &on_virtual,
            true,
            GameWindowState::FullscreenInFront,
            &layout
        ));
        assert!(monitor.current().frames_unavailable);
    }

    #[test]
    fn hotkey_parser_handles_valid_and_invalid_combos() {
        let hk = HotkeySpec::parse("ctrl+shift+o").unwrap();
        assert!(hk.modifiers.ctrl && hk.modifiers.shift && !hk.modifiers.alt);
        assert_eq!(hk.vk, b'O' as u32);
        assert_eq!(hk.display, "Ctrl+Shift+O");

        let f12 = HotkeySpec::parse("F12").unwrap();
        assert!(!f12.modifiers.any());
        assert_eq!(f12.vk, 0x7B);
        for (combo, reserved, game_key) in [
            ("F12", true, false),
            ("Shift+F12", true, false),
            ("Ctrl+F12", false, false),
            ("Ctrl+Shift+F12", false, false),
            ("F1", false, true),
            ("F11", false, true),
            ("Alt+F9", false, false),
            ("F13", false, false),
        ] {
            let spec = HotkeySpec::parse(combo).unwrap();
            assert_eq!(spec.reserved_by_windows(), reserved, "{combo}");
            assert_eq!(spec.takes_key_from_games(), game_key, "{combo}");
        }

        assert_eq!(HotkeySpec::parse_optional("none").unwrap(), None);
        assert!(HotkeySpec::parse("O").is_err()); // non-Fn key without modifier
        assert!(HotkeySpec::parse("Ctrl+Shift").is_err()); // no primary key
        assert!(HotkeySpec::parse("Ctrl+A+B").is_err()); // multiple keys
    }

    #[test]
    fn set_shape_keeps_frame_rate_off_when_switching_bar_to_card() {
        let mut layout = OverlayLayout::top_bar();
        layout.sections.fps = false;
        layout.sections.frametime_ms = false;
        layout.sections.one_pct_low = true;

        layout.set_shape(OverlayOrientation::Vertical);
        assert!(!layout.sections.fps);
        assert!(!layout.sections.frametime_ms);
        assert!(!layout.sections.one_pct_low);
    }
}
