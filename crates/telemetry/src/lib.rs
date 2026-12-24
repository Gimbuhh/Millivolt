//! Millivolt telemetry crate: Intel PresentMon 2.x SDK client, NVML GPU reader,
//! two-tier CPU sensor provider (PawnIO via `hw-service` + PDH fallback), foreground-game watcher,
//! and fixed-capacity frame ring buffer with min/max envelope downsampler.

pub mod cpu;
pub mod game_watcher;
pub mod hub;
pub mod nvml;
pub mod presentmon;
pub mod ring_buffer;
pub mod stall;
mod steady;
pub mod virtual_frames;

pub use cpu::{
    PdhCpuSensorProvider, PipeServiceCpuClient, ServiceCpuClient, TieredCpuSensorProvider,
};
pub use game_watcher::{
    DEFAULT_DWELL_MS, DEFAULT_LOST_FOCUS_GRACE_MS, ForegroundWindowProvider, GameWatcher,
    GameWatcherConfig, WatchedGame, Win32ForegroundProvider,
};
pub use hub::{GraphicsApiEnricher, LiveTelemetryConfig, LiveTelemetryHub, TelemetryHub};
pub use nvml::{GpuTelemetryReader, MockGpuReader, NvmlGpuReader};
pub use presentmon::{
    DynamicPollSample, PresentMonBackend, PresentMonClient, PresentMonError, PresentMonPollOutput,
};
pub use ring_buffer::{DEFAULT_RING_CAPACITY, EnvelopeBucket, FrameRingBuffer, downsample_min_max};
