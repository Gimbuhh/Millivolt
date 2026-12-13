#![forbid(unsafe_code)]

//! Benchmark orchestrator, driven by the desktop backend.
//!
//! The engine is UI- and OS-agnostic: every apply/reset goes through [`BenchService`] (the
//! `hw-service` pipe, always `Session` for measured runs, so nothing persists), telemetry and user triggers
//! arrive as [`BenchEvent`]s from [`BenchEnv`], and the Mode B workload is a separate process
//! behind [`WorkloadHost`]. Deterministic mocks make every path unit-testable without a GPU.

pub mod analysis;
pub mod auto_tune;
pub mod engine;
pub mod export;
pub mod metrics;
pub mod store;
pub mod time;

pub use analysis::analyze_session;
pub use engine::{
    BenchEngine, BenchEnv, BenchEvent, BenchOutcome, BenchService, CHANGED_ELSEWHERE, EngineConfig,
    RecoveredQueue, TuneError, TuneRequest, TuningCheck, WorkloadHost, recover_interrupted,
    stock_profile,
};
pub use export::{session_to_csv, session_to_json};
pub use metrics::compute_run_metrics;
pub use store::{AutoTuneRecord, BenchStore, InFlightRun, PlannedRun, QueueFile, StoreError};
