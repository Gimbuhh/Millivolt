#![forbid(unsafe_code)]

//! Shared contracts, protocol framing, vetted preset catalog, sanity bounds,
//! traits, and deterministic mocks for Millivolt.

pub mod bounds;
pub mod desktop;
pub mod mocks;
pub mod overlay;
pub mod presets;
pub mod protocol;
pub mod ring_buffer;
pub mod telemetry;
pub mod traits;
pub mod types;

pub use bounds::*;
pub use desktop::*;
pub use mocks::*;
pub use overlay::*;
pub use presets::*;
pub use protocol::*;
pub use ring_buffer::*;
pub use telemetry::*;
pub use traits::*;
pub use types::*;
