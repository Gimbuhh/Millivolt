#![forbid(unsafe_code)]

//! Shared contracts, protocol framing, vetted preset catalog, sanity bounds,
//! traits, and deterministic mocks for Millivolt.

pub mod bounds;
pub mod mocks;
pub mod presets;
pub mod protocol;
pub mod telemetry;
pub mod traits;
pub mod types;

pub use bounds::*;
pub use mocks::*;
pub use presets::*;
pub use protocol::*;
pub use telemetry::*;
pub use traits::*;
pub use types::*;
