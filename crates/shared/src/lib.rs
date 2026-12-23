#![forbid(unsafe_code)]

//! Shared contracts, protocol framing, vetted preset catalog, sanity bounds,
//! traits, and deterministic mocks for Millivolt.

pub mod adaptive;
pub mod atomic_write;
pub mod bench;
pub mod bounds;
pub mod components;
pub mod desktop;
pub mod log_privacy;
pub mod manifest_key;
pub mod mocks;
pub mod overlay;
pub mod presets;
pub mod protocol;
pub mod ring_buffer;
pub mod state_file;
pub mod stress;
pub mod telemetry;
pub mod traits;
pub mod types;

pub use atomic_write::atomic_write_bytes;
pub use bench::*;
pub use bounds::*;
pub use components::*;
pub use desktop::*;
pub use manifest_key::*;
pub use mocks::*;
pub use overlay::*;
pub use presets::*;
pub use protocol::*;
pub use ring_buffer::*;
pub use state_file::*;
pub use stress::*;
pub use telemetry::*;
pub use traits::*;
pub use types::*;
